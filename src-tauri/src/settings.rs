//! User settings, stored as JSON in the app config directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
    /// Keep the microphone open so recording starts with no delay.
    pub instant_start: bool,
    /// Play a short tone when the microphone is live.
    pub start_sound: bool,
    /// Replacements applied to every transcript before it is delivered.
    pub vocabulary: Vec<VocabRule>,
    /// Keep recent dictations in memory so they can be copied again.
    pub keep_history: bool,
    /// Drop um, uh and er from the transcript.
    pub remove_fillers: bool,
    /// Act on spoken "new line", "new paragraph" and "scratch that".
    pub spoken_commands: bool,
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

impl Default for Settings {
    fn default() -> Self {
        Self {
            shortcut: default_shortcut(),
            mode: Mode::Hold,
            microphone: None,
            output: Output::Paste,
            start_at_login: false,
            show_overlay: true,
            instant_start: false,
            start_sound: false,
            vocabulary: Vec::new(),
            keep_history: true,
            remove_fillers: true,
            spoken_commands: true,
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
    std::fs::read_to_string(path(config_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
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
        assert!(s.vocabulary.is_empty());
        assert!(s.remove_fillers && s.spoken_commands);
    }
}
