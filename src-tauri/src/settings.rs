//! User settings, stored as JSON in the app config directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use yapp_core::style::Style;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Record while the shortcut is held.
    Hold,
    /// Press once to start, again to stop.
    Toggle,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    /// Paste into the active app, then restore the clipboard.
    Paste,
    /// Only copy to the clipboard.
    Copy,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Keys in the shortcut, named like `KeyboardEvent.code` ("AltRight", "Space").
    pub shortcut: Vec<String>,
    pub mode: Mode,
    /// Input device name. `None` uses the system default.
    pub microphone: Option<String>,
    pub output: Output,
    pub start_at_login: bool,
    pub show_overlay: bool,
    /// Show the words heard so far in the indicator while recording. Only
    /// takes effect with the indicator on.
    pub live_preview: bool,
    /// Keep the microphone open so recording starts with no delay.
    pub instant_start: bool,
    /// Play a short tone when the microphone is live.
    pub start_sound: bool,
    /// Replacements applied to every transcript before it is delivered.
    pub vocabulary: Vec<VocabRule>,
    /// Saying only a cue pastes its text. Never logged.
    pub snippets: Vec<SnippetRow>,
    /// Keep recent dictations in memory so they can be copied again.
    pub keep_history: bool,
    /// Drop um, uh and er from the transcript.
    pub remove_fillers: bool,
    /// Remove false starts, repeats and corrected words with the tidy model.
    pub tidy: bool,
    /// Act on spoken "new line", "new paragraph" and "scratch that".
    pub spoken_commands: bool,
    /// Shape the text for the app it goes into (sentences, casual, plain).
    pub match_app_style: bool,
    /// Styles the user picked for apps, over the built-in ones.
    pub app_styles: Vec<AppStyle>,
    /// Keep each recording and its text in the test lab folder.
    pub save_recordings: bool,
    /// The microphone check in Get started is done or skipped.
    pub mic_checked: bool,
    /// Code folders linked for project-aware dictation. Paths never logged.
    pub projects: Vec<ProjectFolder>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFolder {
    pub path: String,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppStyle {
    /// The app's id: its program file on Windows, its bundle id on macOS.
    pub app: String,
    pub style: Style,
    /// Press Enter after every dictation pasted into the app.
    #[serde(default, rename = "autoSend")]
    pub auto_send: bool,
}

impl Settings {
    /// Whether dictations into `app` end with Enter. Holds with style
    /// matching off too: it is not part of how the text is written.
    pub fn auto_send(&self, app: Option<&str>) -> bool {
        app.is_some_and(|id| self.app_styles.iter().any(|a| a.app == id && a.auto_send))
    }

    /// The style for text going into `app`, or None to leave it as
    /// transcribed.
    pub fn style_for(&self, app: Option<&str>) -> Option<Style> {
        if !self.match_app_style {
            return None;
        }
        let Some(id) = app else { return Some(Style::Sentences) };
        Some(self.app_styles.iter().find(|a| a.app == id).map_or_else(|| crate::apps::default_style(id), |a| a.style))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct VocabRule {
    pub heard: String,
    pub written: String,
}

impl From<&VocabRule> for yapp_core::vocab::Rule {
    fn from(r: &VocabRule) -> Self {
        Self { heard: r.heard.clone(), written: r.written.clone() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct SnippetRow {
    pub cue: String,
    pub text: String,
}

impl From<&SnippetRow> for yapp_core::snippet::Snippet {
    fn from(r: &SnippetRow) -> Self {
        Self { cue: r.cue.clone(), text: r.text.clone() }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shortcut: default_shortcut(),
            mode: Mode::Hold,
            microphone: None,
            output: Output::Paste,
            start_at_login: false,
            show_overlay: true,
            live_preview: true,
            instant_start: false,
            start_sound: false,
            vocabulary: Vec::new(),
            snippets: Vec::new(),
            keep_history: true,
            remove_fillers: true,
            tidy: true,
            spoken_commands: true,
            match_app_style: true,
            app_styles: Vec::new(),
            save_recordings: false,
            mic_checked: false,
            projects: Vec::new(),
        }
    }
}

fn default_shortcut() -> Vec<String> {
    if cfg!(target_os = "macos") {
        vec!["AltRight".into()]
    } else {
        vec!["ControlRight".into()]
    }
}

pub fn path(config_dir: &Path) -> PathBuf {
    config_dir.join("settings.json")
}

pub fn load(config_dir: &Path) -> Settings {
    let Ok(text) = std::fs::read_to_string(path(config_dir)) else { return Settings::default() };
    let (settings, problems) = parse(&text);
    if let Some(w) = warning(&problems) {
        log::warn!("{w}");
    }
    settings
}

/// What went wrong while reading the file. Holds names only, never values.
#[derive(Debug, PartialEq)]
enum Problem {
    NotJson,
    /// The field fell back to its default.
    Defaulted(String),
    /// Some rows of the list were dropped.
    RowsDropped(String),
}

fn warning(problems: &[Problem]) -> Option<String> {
    if problems.is_empty() {
        return None;
    }
    if problems.contains(&Problem::NotJson) {
        return Some("settings.json is not valid JSON; using defaults".into());
    }
    let names = |want_rows: bool| -> Vec<&str> {
        problems
            .iter()
            .filter_map(|p| match p {
                Problem::Defaulted(n) if !want_rows => Some(n.as_str()),
                Problem::RowsDropped(n) if want_rows => Some(n.as_str()),
                _ => None,
            })
            .collect()
    };
    let mut parts = Vec::new();
    let d = names(false);
    if !d.is_empty() {
        parts.push(format!("fields reset to default: {}", d.join(", ")));
    }
    let r = names(true);
    if !r.is_empty() {
        parts.push(format!("rows dropped in: {}", r.join(", ")));
    }
    Some(format!("settings.json had problems; {}", parts.join("; ")))
}

fn keep_good_rows<T: serde::de::DeserializeOwned>(rows: &mut Vec<serde_json::Value>) -> bool {
    let before = rows.len();
    rows.retain(|r| serde_json::from_value::<T>(r.clone()).is_ok());
    rows.len() != before
}

/// Reads each field on its own, so a bad value costs only that field (or,
/// in a list, only that row).
fn parse(text: &str) -> (Settings, Vec<Problem>) {
    use serde_json::{Map, Value};
    let Ok(Value::Object(file)) = serde_json::from_str::<Value>(text) else {
        return (Settings::default(), vec![Problem::NotJson]);
    };
    let Ok(Value::Object(mut merged)) = serde_json::to_value(Settings::default()) else {
        return (Settings::default(), Vec::new());
    };
    let mut problems = Vec::new();
    for (key, mut value) in file {
        if !merged.contains_key(&key) {
            continue;
        }
        if let Value::Array(rows) = &mut value {
            let dropped = match key.as_str() {
                "vocabulary" => keep_good_rows::<VocabRule>(rows),
                "snippets" => keep_good_rows::<SnippetRow>(rows),
                "appStyles" => keep_good_rows::<AppStyle>(rows),
                "projects" => keep_good_rows::<ProjectFolder>(rows),
                _ => false,
            };
            if dropped {
                problems.push(Problem::RowsDropped(key.clone()));
            }
        }
        let mut candidate: Map<String, Value> = merged.clone();
        candidate.insert(key.clone(), value);
        if serde_json::from_value::<Settings>(Value::Object(candidate.clone())).is_ok() {
            merged = candidate;
        } else {
            problems.push(Problem::Defaulted(key));
        }
    }
    let settings = serde_json::from_value(Value::Object(merged)).unwrap_or_default();
    (settings, problems)
}

pub fn save(config_dir: &Path, settings: &Settings) -> anyhow::Result<()> {
    std::fs::create_dir_all(config_dir)?;
    let tmp = config_dir.join("settings.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(settings)?)?;
    std::fs::rename(tmp, path(config_dir))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_settings_saved_before_vocabulary() {
        let dir = std::env::temp_dir().join(format!("yapp-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(path(&dir), r#"{"shortcut":["F5"],"mode":"toggle","output":"copy"}"#).unwrap();
        let s = load(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(s.shortcut, ["F5"]);
        assert_eq!(s.mode, Mode::Toggle);
        assert!(s.vocabulary.is_empty() && s.snippets.is_empty());
        assert!(s.remove_fillers && s.spoken_commands);
        assert!(s.match_app_style && !s.save_recordings);
    }

    #[test]
    fn live_preview_is_on_unless_saved_off() {
        assert!(parse(r#"{"showOverlay":true}"#).0.live_preview);
        let (s, problems) = parse(r#"{"livePreview":"yes","showOverlay":false}"#);
        assert!(s.live_preview && !s.show_overlay);
        assert_eq!(problems, [Problem::Defaulted("livePreview".into())]);
        assert!(!parse(r#"{"livePreview":false}"#).0.live_preview);
    }

    #[test]
    fn a_word_without_a_heard_form_is_kept() {
        let (s, problems) = parse(r#"{"vocabulary":[{"heard":"","written":"Kubernetes"},{"heard":"jason","written":"Jayson"}]}"#);
        let rows: Vec<_> = s.vocabulary.iter().map(|r| (r.heard.as_str(), r.written.as_str())).collect();
        assert_eq!(rows, [("", "Kubernetes"), ("jason", "Jayson")]);
        assert!(problems.is_empty());
    }

    #[test]
    fn a_bad_app_style_row_drops_only_that_row() {
        let (s, problems) = parse(
            r#"{"shortcut":["F5"],"vocabulary":[{"heard":"a","written":"b"}],
            "snippets":[{"cue":"sig","text":"Best, Me"}],
            "appStyles":[{"app":"x.exe","style":"shouting"},{"app":"y.exe","style":"casual"}]}"#,
        );
        assert_eq!(s.shortcut, ["F5"]);
        assert_eq!(s.vocabulary.len(), 1);
        assert_eq!(s.snippets.len(), 1);
        assert_eq!(s.app_styles, [AppStyle { app: "y.exe".into(), style: Style::Casual, auto_send: false }]);
        assert_eq!(problems, [Problem::RowsDropped("appStyles".into())]);
    }

    #[test]
    fn a_bad_project_row_drops_only_that_row() {
        let (s, problems) = parse(
            r#"{"shortcut":["F5"],"projects":[{"path":"/a/b","enabled":true},{"path":7,"enabled":true},{"path":"/c","enabled":false},"x"]}"#,
        );
        assert_eq!(s.shortcut, ["F5"]);
        let rows: Vec<_> = s.projects.iter().map(|p| (p.path.as_str(), p.enabled)).collect();
        assert_eq!(rows, [("/a/b", true), ("/c", false)]);
        assert_eq!(problems, [Problem::RowsDropped("projects".into())]);
        assert!(parse("{}").0.projects.is_empty());
    }

    #[test]
    fn an_unknown_mode_defaults_and_keeps_the_rest() {
        let (s, problems) = parse(r#"{"mode":"hover","output":"copy","shortcut":["F6"],"snippets":[{"cue":"c","text":"t"}]}"#);
        assert_eq!(s.mode, Mode::Hold);
        assert_eq!((s.output, s.shortcut, s.snippets.len()), (Output::Copy, vec!["F6".to_string()], 1));
        assert_eq!(problems, [Problem::Defaulted("mode".into())]);
    }

    #[test]
    fn the_warning_names_fields_and_holds_no_values() {
        let (_, problems) = parse(
            r#"{"mode":"SECRETMODE","snippets":[{"cue":"c","text":"SECRETTEXT"},7],"appStyles":[{"app":"SECRETAPP","style":"x"}]}"#,
        );
        let w = warning(&problems).unwrap();
        assert!(w.contains("mode") && w.contains("snippets") && w.contains("appStyles"));
        assert!(!w.contains("SECRET"));
        let (_, bad) = parse("not json SECRET");
        assert!(!warning(&bad).unwrap().contains("SECRET"));
    }

    #[test]
    fn auto_send_is_off_unless_a_row_turns_it_on() {
        let (s, problems) = parse(
            r#"{"appStyles":[{"app":"old.exe","style":"casual"},{"app":"on.exe","style":"plain","autoSend":true}]}"#,
        );
        assert_eq!(problems, []);
        assert!(!s.auto_send(Some("old.exe")));
        assert!(s.auto_send(Some("on.exe")));
        let (kept, _) = parse(&serde_json::to_string(&s).unwrap());
        assert!(kept.auto_send(Some("on.exe")));
    }

    #[test]
    fn picked_styles_win_over_built_in_ones() {
        let mut s = Settings::default();
        assert_eq!(s.style_for(Some("slack.exe")), Some(Style::Casual));
        assert_eq!(s.style_for(None), Some(Style::Sentences));
        s.app_styles.push(AppStyle { app: "slack.exe".into(), style: Style::Sentences, auto_send: false });
        assert_eq!(s.style_for(Some("slack.exe")), Some(Style::Sentences));
        s.match_app_style = false;
        assert_eq!(s.style_for(Some("slack.exe")), None);
    }
}
