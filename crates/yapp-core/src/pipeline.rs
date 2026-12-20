//! What happens to a recording after the key is released, up to the text that
//! gets pasted: resample, trim silence, transcribe, clean up, apply vocabulary.
//! The app and the `bench` example both run it, so the benchmark measures the
//! same work as a real dictation. Each stage is timed; the timings hold no text.

use std::fmt;
use std::ops::DerefMut;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::cleanup::KeyAction;
use crate::style::{self, Style};
use crate::tidy::Tidy;
use crate::{audio, cleanup, numbers, project, snippet, vocab, Engine, SAMPLE_RATE};

/// Least speech, in milliseconds, that counts as a dictation.
const MIN_SPEECH_MS: u32 = 200;

/// Cleanup and vocabulary settings for one dictation.
pub struct Options<'a> {
    pub remove_fillers: bool,
    pub spoken_commands: bool,
    /// Applied after transcription; their written forms also steer the
    /// decoder ([`vocab::phrases`]).
    pub rules: &'a [vocab::Rule],
    /// Saying only a snippet's cue pastes its text, unchanged.
    pub snippets: &'a [snippet::Snippet],
    /// How to shape the text for the app it goes into. None leaves it as transcribed.
    pub style: Option<Style>,
    /// The tidy model, which removes false starts, repeats and corrected
    /// words. None skips it.
    pub tidy: Option<&'a Mutex<Tidy>>,
    /// File and code names from the folders the user linked: they steer the
    /// decoder and spoken names are written as in the folder. None skips it.
    pub project: Option<&'a project::Index>,
}

/// The phrases that steer the decoder: the Vocabulary words first, then the
/// names from the latest copy, then a few words from the linked project, each
/// once.
pub fn steering(rules: &[vocab::Rule], copied: &[String], project: Option<&project::Index>) -> Vec<String> {
    let mut phrases = vocab::phrases(rules);
    let from_project = project.map(|p| p.steering_phrases(project::STEERING)).unwrap_or_default();
    for p in copied.iter().chain(&from_project) {
        if !phrases.contains(p) {
            phrases.push(p.clone());
        }
    }
    phrases
}

/// What a dictation produced along the way, for the test lab. Holds text and
/// audio, so it is only kept when the user asks for that.
#[derive(Clone, Debug, Default)]
pub struct Trace {
    /// 16 kHz audio sent to the model, after trimming silence. Empty when
    /// there was no speech.
    pub speech: Vec<f32>,
    /// What the model wrote, before cleanup, style and vocabulary.
    pub transcript: String,
    /// The output is a snippet's saved text, which must not be kept on disk.
    pub snippet: bool,
    /// The key the dictation asked for at its end. Set even when no text is
    /// left to paste.
    pub action: Option<KeyAction>,
}

/// How long each stage took. Never holds transcript text.
#[derive(Clone, Debug, Default)]
pub struct Timings {
    /// Length of the recording.
    pub audio: Duration,
    /// Length left after trimming silence.
    pub speech: Duration,
    /// Loudest 20 ms of the recording, in dBFS.
    pub loudest_db: f32,
    pub resample: Duration,
    pub trim: Duration,
    /// Waiting for the engine lock, plus loading the model when it was not loaded.
    pub engine: Duration,
    pub preprocess: Duration,
    pub encode: Duration,
    pub decode: Duration,
    pub cleanup: Duration,
    pub tidy: Duration,
    pub vocab: Duration,
    /// Pieces of speech sent to the model, during the recording and after it.
    pub chunks: usize,
    /// Model time spent on finished speech while still recording, which the
    /// user never waits for. Not part of [`Timings::total`].
    pub background: Duration,
}

impl Timings {
    /// Wall time of all the stages together.
    pub fn total(&self) -> Duration {
        self.resample
            + self.trim
            + self.engine
            + self.preprocess
            + self.encode
            + self.decode
            + self.cleanup
            + self.tidy
            + self.vocab
    }
}

impl fmt::Display for Timings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "audio {:.2}s, loudest {:.0}dB, speech {:.2}s, chunks {}, background {}, resample {}, trim {}, engine {}, preprocess {}, encode {}, decode {}, cleanup {}, tidy {}, vocab {}",
            self.audio.as_secs_f32(),
            self.loudest_db,
            self.speech.as_secs_f32(),
            self.chunks,
            ms(self.background),
            ms(self.resample),
            ms(self.trim),
            ms(self.engine),
            ms(self.preprocess),
            ms(self.encode),
            ms(self.decode),
            ms(self.cleanup),
            ms(self.tidy),
            ms(self.vocab),
        )
    }
}

/// A duration as whole milliseconds, for log lines.
pub fn ms(d: Duration) -> String {
    format!("{}ms", d.as_millis())
}

/// Turns a recording into the text to paste. `None` when there was no speech
/// or nothing was left after cleanup. `engine` returns the loaded engine
/// (taking its lock and loading it when needed); its time counts as `engine`.
pub fn run<E: DerefMut<Target = Engine>>(
    samples: &[f32],
    rate: u32,
    opts: &Options,
    engine: impl FnOnce() -> Result<E>,
    t: &mut Timings,
) -> Result<Option<String>> {
    run_traced(samples, rate, opts, engine, t, &mut Trace::default())
}

/// Like [`run`], and also fills `trace` with the audio sent to the model and
/// the raw transcript.
pub fn run_traced<E: DerefMut<Target = Engine>>(
    samples: &[f32],
    rate: u32,
    opts: &Options,
    engine: impl FnOnce() -> Result<E>,
    t: &mut Timings,
    trace: &mut Trace,
) -> Result<Option<String>> {
    let phrases = steering(opts.rules, &[], opts.project);
    let transcribe = |speech: &[f32], t: &mut Timings| {
        let clock = Instant::now();
        let mut engine = engine()?;
        t.engine = clock.elapsed();
        engine.transcribe_timed(speech, &phrases, t)
    };
    run_with(samples, rate, opts, transcribe, t, trace)
}

/// The whole recording through `transcribe` in one piece: what [`run_traced`]
/// does, with the engine call left to the caller.
pub(crate) fn run_with(
    samples: &[f32],
    rate: u32,
    opts: &Options,
    transcribe: impl FnOnce(&[f32], &mut Timings) -> Result<String>,
    t: &mut Timings,
    trace: &mut Trace,
) -> Result<Option<String>> {
    t.audio = Duration::from_secs_f64(samples.len() as f64 / rate.max(1) as f64);
    t.chunks = 0;
    let clock = Instant::now();
    let audio16 = audio::resample(samples, rate, SAMPLE_RATE);
    t.resample = clock.elapsed();
    t.loudest_db = audio::loudest_db(&audio16, SAMPLE_RATE);

    let clock = Instant::now();
    let speech = audio::trim_silence(&audio16, SAMPLE_RATE, MIN_SPEECH_MS);
    t.trim = clock.elapsed();
    let Some(speech) = speech else {
        return Ok(None);
    };
    t.speech = Duration::from_secs_f64(speech.len() as f64 / SAMPLE_RATE as f64);

    let text = transcribe(&speech, t)?;
    t.chunks = 1;
    trace.speech = speech;
    trace.transcript = text.clone();
    trace.snippet = snippet::find(&text, opts.snippets).is_some();
    Ok(shape(&text, opts, t, &mut trace.action))
}

/// Turns the model's transcript into the text to paste: a snippet when the
/// whole dictation is its cue, otherwise cleanup, style and vocabulary.
/// `None` when nothing is left. `action` gets the key cleanup took from the
/// end of the transcript; a snippet leaves it unset.
pub fn shape(transcript: &str, opts: &Options, t: &mut Timings, action: &mut Option<KeyAction>) -> Option<String> {
    // Matched on the raw transcript; the saved text skips everything below.
    if let Some(saved) = snippet::find(transcript, opts.snippets) {
        return Some(saved.to_string());
    }

    // The model reads the transcript as the recognizer wrote it, fillers and
    // all, as it was trained; the filler and command rules run after it.
    // Spoken commands are protected from it. On any failure the transcript
    // stays as is.
    let clock = Instant::now();
    let tidied = match opts.tidy.and_then(|m| m.lock().ok()) {
        Some(mut tidy) => tidy.run_with(transcript, !opts.remove_fillers, opts.style != Some(Style::Plain)).ok(),
        None => None,
    };
    let transcript = tidied.as_deref().unwrap_or(transcript);
    t.tidy = clock.elapsed();

    let clock = Instant::now();
    let (text, key) = cleanup::clean_with_action(transcript, opts.remove_fillers, opts.spoken_commands);
    *action = key;
    t.cleanup = clock.elapsed();
    if text.trim().is_empty() {
        return None;
    }
    // Spoken numbers become digits where unambiguous, except in the plain
    // style for code and terminals, which keeps words as said. Words a
    // vocabulary rule listens for stay words, so the rule still matches.
    let text = if opts.style == Some(Style::Plain) {
        text
    } else {
        let heard: Vec<String> = opts.rules.iter().map(|r| r.heard.clone()).collect();
        numbers::convert(&text, &heard)
    };
    // Style comes before vocabulary, so a name written with capitals is
    // never lowercased by the plain style.
    let text = match opts.style {
        Some(s) => style::apply(&text, s),
        None => text,
    };
    let clock = Instant::now();
    // Project names come before vocabulary, so the user's own rules win.
    let text = match opts.project {
        Some(index) => {
            let heard: Vec<&str> = opts.rules.iter().map(|r| r.heard.as_str()).collect();
            project::apply_except(&text, index, &heard)
        }
        None => text,
    };
    let text = vocab::apply_with(&text, opts.rules, opts.style != Some(Style::Plain));
    t.vocab = clock.elapsed();
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(said: &str, style: Option<Style>) -> Option<String> {
        run_keyed(said, style).0
    }

    fn run_keyed(said: &str, style: Option<Style>) -> (Option<String>, Option<KeyAction>) {
        let snippets = [snippet::Snippet { cue: "my address".into(), text: "12 high st,\nLeeds".into() }];
        let rules = [vocab::Rule { heard: "leeds".into(), written: "LEEDS".into() }];
        let opts = Options { remove_fillers: true, spoken_commands: true, rules: &rules, snippets: &snippets, style, tidy: None, project: None };
        let mut action = None;
        let text = shape(said, &opts, &mut Timings::default(), &mut action);
        (text, action)
    }

    #[test]
    fn only_a_key_phrase_pastes_nothing_and_keeps_the_action() {
        assert_eq!(run_keyed("Press enter.", None), (None, Some(KeyAction::Enter)));
    }

    #[test]
    fn a_snippet_yields_no_key_action() {
        // Even a cue that is itself a key phrase pastes the snippet only.
        let snippets = [snippet::Snippet { cue: "press enter".into(), text: "saved".into() }];
        let opts = Options { remove_fillers: true, spoken_commands: true, rules: &[], snippets: &snippets, style: None, tidy: None, project: None };
        let mut action = None;
        let text = shape("Press enter.", &opts, &mut Timings::default(), &mut action);
        assert_eq!((text.as_deref(), action), (Some("saved"), None));
    }

    #[test]
    fn plain_style_leaves_snippet_text_unchanged() {
        assert_eq!(run("Um, my address.", Some(Style::Plain)).as_deref(), Some("12 high st,\nLeeds"));
        assert_eq!(run("my address", Some(Style::Sentences)).as_deref(), Some("12 high st,\nLeeds"));
    }

    #[test]
    fn numbers_become_digits_except_in_plain_style() {
        let said = "Um, revenue in Q four was up eleven percent on twenty twenty.";
        assert_eq!(run(said, Some(Style::Sentences)).as_deref(), Some("Revenue in Q4 was up 11% on 2020."));
        assert_eq!(run(said, Some(Style::Casual)).as_deref(), Some("Revenue in Q4 was up 11% on 2020"));
        assert_eq!(run(said, Some(Style::Plain)).as_deref(), Some("revenue in Q four was up eleven percent on twenty twenty"));
    }

    #[test]
    fn a_vocabulary_rule_with_number_words_still_matches() {
        let rules = [
            vocab::Rule { heard: "twenty one pilots".into(), written: "Twenty One Pilots".into() },
            vocab::Rule { heard: "q four okrs".into(), written: "Q4 OKRs".into() },
        ];
        let opts = Options { remove_fillers: true, spoken_commands: true, rules: &rules, snippets: &[], style: Some(Style::Sentences), tidy: None, project: None };
        let text = shape("i saw twenty one pilots, then wrote the q four okrs for twenty one teams", &opts, &mut Timings::default(), &mut None);
        assert_eq!(text.as_deref(), Some("I saw Twenty One Pilots, then wrote the Q4 OKRs for 21 teams."));
    }

    #[test]
    fn cue_in_longer_dictation_is_pasted_as_dictation() {
        assert_eq!(run("Send it to my address.", None).as_deref(), Some("Send it to my address."));
    }

    /// A small project: controller.rs, App.tsx and code names in them.
    fn project_index(tag: &str) -> (std::path::PathBuf, project::Index) {
        let root = std::env::temp_dir().join(format!("yapp-pipeline-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/controller.rs"), "fn key_after() {} fn transcribe_timed() {}").unwrap();
        std::fs::write(root.join("src/App.tsx"), "").unwrap();
        let index = project::scan(&root);
        (root, index)
    }

    #[test]
    fn every_style_writes_project_names() {
        let (root, index) = project_index("styles");
        let said = "Open controller dot rs and app dot tsx, then call key underscore after from transcribe timed.";
        for (style, want) in [
            (None, "Open controller.rs and App.tsx, then call key_after from transcribe_timed."),
            (Some(Style::Sentences), "Open controller.rs and App.tsx, then call key_after from transcribe_timed."),
            (Some(Style::Casual), "Open controller.rs and App.tsx, then call key_after from transcribe_timed"),
            (Some(Style::Plain), "open controller.rs and App.tsx then call key_after from transcribe_timed"),
        ] {
            let opts = Options { remove_fillers: true, spoken_commands: true, rules: &[], snippets: &[], style, tidy: None, project: Some(&index) };
            assert_eq!(shape(said, &opts, &mut Timings::default(), &mut None).as_deref(), Some(want), "{style:?}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn vocabulary_wins_over_project_names_and_snippets_skip_them() {
        let (root, index) = project_index("vocab");
        let rules = [vocab::Rule { heard: "transcribe timed".into(), written: "TranscribeTimed".into() }];
        let snippets = [snippet::Snippet { cue: "controller dot rs".into(), text: "saved text".into() }];
        let opts = Options { remove_fillers: true, spoken_commands: true, rules: &rules, snippets: &snippets, style: None, tidy: None, project: Some(&index) };
        let shaped = |said: &str| shape(said, &opts, &mut Timings::default(), &mut None);
        assert_eq!(shaped("Call transcribe timed in controller dot rs.").as_deref(), Some("Call TranscribeTimed in controller.rs."));
        assert_eq!(shaped("Controller dot rs.").as_deref(), Some("saved text"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tidys_paragraphs_and_lists_survive_every_stage() {
        let (root, index) = project_index("lists");
        let rules = [vocab::Rule { heard: "cooper netties".into(), written: "kubernetes".into() }];
        let opts = |style| Options { remove_fillers: true, spoken_commands: true, rules: &rules, snippets: &[], style, tidy: None, project: Some(&index) };
        let shaped = |said: &str, style| shape(said, &opts(style), &mut Timings::default(), &mut None);
        // As Tidy writes a dictation with a paragraph and two lists.
        let said = "Hi all.\n\nUm, two things\n- cooper netties is down\n- fix controller dot rs\n\nSteps\n1. buy three hundred servers\n2. uh restart them. Press enter.";
        assert_eq!(
            shaped(said, Some(Style::Sentences)).as_deref(),
            Some("Hi all.\n\nTwo things\n- Kubernetes is down\n- fix controller.rs\n\nSteps\n1. buy 300 servers\n2. Restart them.")
        );
        assert_eq!(
            shaped(said, Some(Style::Casual)).as_deref(),
            Some("Hi all.\n\nTwo things\n- Kubernetes is down\n- fix controller.rs\n\nSteps\n1. buy 300 servers\n2. Restart them")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
