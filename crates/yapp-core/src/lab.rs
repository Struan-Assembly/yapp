//! Test lab clips: a folder per dictation holding `recording.wav` (what the
//! microphone delivered) and `clip.json` (what Yapp wrote, and what was really
//! said once someone marks it). Yapp saves them when Save recordings is on,
//! the `lab` example runs them, and `testdata/clips` holds a starter set.

use std::ops::DerefMut;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::pipeline::{self, Options, Timings, Trace};
use crate::style::Style;
use crate::{score, wav, Engine};

pub const RECORDING: &str = "recording.wav";
/// The 16 kHz audio sent to the model, after trimming silence.
pub const MODEL_AUDIO: &str = "model.wav";
pub const INFO: &str = "clip.json";

/// What `clip.json` holds. Every field is optional, so a hand-made clip needs
/// only `expected`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ClipInfo {
    /// Unix milliseconds of the dictation.
    pub at: u64,
    /// The words actually said. None until marked; empty means nobody spoke.
    pub expected: Option<String>,
    /// What Yapp delivered. None when it found no speech.
    pub output: Option<String>,
    /// What the model wrote, before cleanup, style and vocabulary.
    pub transcript: String,
    pub mic: String,
    /// The app the text went into: its id and display name.
    pub app: String,
    pub app_name: String,
    pub style: Option<Style>,
    /// Loudest 20 ms of the recording, in dBFS.
    pub loudest_db: f32,
    pub audio_secs: f32,
    /// Audio left after trimming silence.
    pub speech_secs: f32,
    /// The dictation's timing line, as logged.
    pub timings: String,
    pub note: String,
}

impl ClipInfo {
    /// Errors and words against `expected`, when it is marked. A clip marked
    /// as nobody speaking counts each word Yapp wrote as an error.
    pub fn score(&self) -> Option<(usize, usize)> {
        let expected = self.expected.as_ref()?;
        Some(score::errors(expected, self.output.as_deref().unwrap_or("")))
    }
}

pub fn load(dir: &Path) -> Result<ClipInfo> {
    let path = dir.join(INFO);
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

pub fn save(dir: &Path, info: &ClipInfo) -> Result<()> {
    let tmp = dir.join("clip.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(info)?)?;
    std::fs::rename(tmp, dir.join(INFO))?;
    Ok(())
}

/// Saves a new clip under `root`, in a folder named after `info.at`.
pub fn save_new(root: &Path, info: &ClipInfo, recording: &[f32], rate: u32, trace: &Trace) -> Result<PathBuf> {
    let dir = root.join(info.at.to_string());
    std::fs::create_dir_all(&dir)?;
    wav::write_mono16(&dir.join(RECORDING), recording, rate)?;
    if !trace.speech.is_empty() {
        wav::write_mono16(&dir.join(MODEL_AUDIO), &trace.speech, crate::SAMPLE_RATE)?;
    }
    save(&dir, info)?;
    Ok(dir)
}

/// The clip folders under `root` with their info, newest first by folder
/// name. Folders without a readable `clip.json` are skipped.
pub fn list(root: &Path) -> Vec<(String, ClipInfo)> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut clips: Vec<(String, ClipInfo)> = entries
        .filter_map(|e| {
            let e = e.ok()?;
            let id = e.file_name().to_str()?.to_string();
            let info = load(&e.path()).ok()?;
            Some((id, info))
        })
        .collect();
    clips.sort_by(|a, b| b.1.at.cmp(&a.1.at).then(b.0.cmp(&a.0)));
    clips
}

/// Runs a clip's recording through the pipeline again, with `opts`.
pub fn rerun<E: DerefMut<Target = Engine>>(
    dir: &Path,
    opts: &Options,
    engine: impl FnOnce() -> Result<E>,
) -> Result<(Option<String>, Timings)> {
    let (samples, rate) = wav::read_mono(&dir.join(RECORDING))?;
    let mut t = Timings::default();
    let out = pipeline::run(&samples, rate, opts, engine, &mut t)?;
    Ok((out, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audio, SAMPLE_RATE};

    // Read when the test runs: checkouts that share a target folder can reuse a
    // test binary built elsewhere, and a compiled-in path points there.
    fn testdata() -> PathBuf {
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("testdata/clips")
    }

    /// The silence trim, on every starter clip, without the model: speech is
    /// kept nearly whole, and room noise alone is dropped.
    #[test]
    fn starter_clips_trim_as_expected() {
        let clips = list(&testdata());
        assert!(clips.len() >= 5, "found {} clips", clips.len());
        for (id, info) in clips {
            let (samples, rate) = wav::read_mono(&testdata().join(&id).join(RECORDING)).unwrap();
            let audio16 = audio::resample(&samples, rate, SAMPLE_RATE);
            let kept = audio::trim_silence(&audio16, SAMPLE_RATE, 200).map(|s| s.len() as f32 / SAMPLE_RATE as f32);
            match info.expected.as_deref() {
                Some("") => assert_eq!(kept, None, "{id}: noise kept as speech"),
                _ => assert!(kept.is_some_and(|k| k >= 10.0), "{id}: kept {kept:?}s of 11s"),
            }
        }
    }

    #[test]
    fn saves_and_lists_clips_newest_first() {
        let root = std::env::temp_dir().join(format!("yapp-lab-{}", std::process::id()));
        let trace = Trace { speech: vec![0.1; 1600], transcript: "hi".into(), ..Default::default() };
        for at in [1_000, 3_000, 2_000] {
            let info = ClipInfo { at, output: Some("Hi.".into()), ..Default::default() };
            save_new(&root, &info, &[0.0; 800], 8_000, &trace).unwrap();
        }
        let clips = list(&root);
        let ats: Vec<u64> = clips.iter().map(|c| c.1.at).collect();
        assert_eq!(ats, [3_000, 2_000, 1_000]);
        assert!(root.join("1000").join(MODEL_AUDIO).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn scores_marked_clips_only() {
        let mut info = ClipInfo { output: Some("Testing one.".into()), ..Default::default() };
        assert_eq!(info.score(), None);
        info.expected = Some("testing one two three".into());
        assert_eq!(info.score(), Some((2, 4)));
        info.expected = Some(String::new());
        assert_eq!(info.score(), Some((2, 0)));
    }
}
