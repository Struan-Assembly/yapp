//! Transcribes a dictation while it is still being recorded, so a long one
//! pastes about as fast as a short one.
//!
//! While the user talks, [`Live::step`] cuts finished stretches of speech at
//! quiet points (the same cutting as [`file::chunks`]) and sends each to the
//! model. At release [`Live::finish`] transcribes only what is left, joins the
//! chunk texts and runs cleanup, style and vocabulary once on the whole text,
//! so "scratch that", "new line" and capitals work across chunk boundaries, and a
//! key phrase counts only at the end of the whole dictation.
//! A recording too short to hold a finished chunk goes through
//! [`pipeline::run_traced`]'s path unchanged.
//!
//! [`Live::preview`] shows the dictation so far while it records: the text of
//! the finished chunks and a guess at the rest. It only reads the dictation's
//! state, so it never changes the chunks or what [`Live::finish`] pastes.

use std::ops::DerefMut;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::file::{self, MAX_CHUNK_SECS};
use crate::pipeline::{self, Options, Timings, Trace};
use crate::{audio, project, snippet, vocab, Engine, SAMPLE_RATE};

/// Least speech, in milliseconds, in a chunk worth sending to the model.
const MIN_SPEECH_MS: u32 = 200;

/// Audio needed after the end of a chunk's window before it counts as
/// finished, so the quiet stretch it is cut in has been heard to its end.
const LOOKAHEAD_SECS: f32 = 1.0;

/// New audio needed before the preview is decoded again, unless a chunk
/// finished meanwhile.
const PREVIEW_EVERY_SECS: f32 = 0.8;

/// The dictation so far, for showing while it records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    /// Text of the chunks already transcribed; it no longer changes.
    pub settled: String,
    /// The model's guess at the speech after them; the next preview may change it.
    pub tail: String,
}

/// A dictation being transcribed while it records.
pub struct Live {
    /// Sample rate of the recording.
    rate: u32,
    /// Longest chunk, in 16 kHz samples.
    max_len: usize,
    /// Recorded samples (at `rate`) already transcribed in finished chunks.
    start: usize,
    texts: Vec<String>,
    speech: Vec<f32>,
    loudest_db: f32,
    chunks: usize,
    background: Duration,
    /// A chunk failed; the rest waits for release.
    stalled: bool,
    /// Recorded samples (at `rate`) seen by the last preview.
    preview_at: usize,
    /// Chunks transcribed when the last preview was made.
    preview_chunks: usize,
    /// The last preview returned.
    shown: Option<Preview>,
}

impl Live {
    pub fn new(rate: u32) -> Self {
        Self::with_max(rate, MAX_CHUNK_SECS)
    }

    /// With chunks of at most `max_chunk_secs`.
    pub fn with_max(rate: u32, max_chunk_secs: f32) -> Self {
        Self {
            rate: rate.max(1),
            max_len: (max_chunk_secs * SAMPLE_RATE as f32) as usize,
            start: 0,
            texts: Vec::new(),
            speech: Vec::new(),
            loudest_db: f32::NEG_INFINITY,
            chunks: 0,
            background: Duration::ZERO,
            stalled: false,
            preview_at: 0,
            preview_chunks: 0,
            shown: None,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Chunks transcribed while recording.
    pub fn chunks(&self) -> usize {
        self.chunks
    }

    /// The next finished stretch of `recorded` (all audio so far, at this
    /// recording's rate) as 16 kHz audio, and the recorded sample it ends at.
    /// None while what is left is shorter than one chunk plus the lookahead.
    fn next_chunk(&self, recorded: &[f32]) -> Option<(Vec<f32>, usize)> {
        let pending = recorded.get(self.start..)?;
        let need = (self.max_len as f64 + LOOKAHEAD_SECS as f64 * SAMPLE_RATE as f64) * self.rate as f64
            / SAMPLE_RATE as f64;
        if self.stalled || (pending.len() as f64) < need {
            return None;
        }
        let audio16 = audio::resample(pending, self.rate, SAMPLE_RATE);
        let cut = file::chunks(&audio16, self.max_len).first()?.range.end;
        let end = self.start + (cut as f64 * self.rate as f64 / SAMPLE_RATE as f64).round() as usize;
        Some((audio16[..cut].to_vec(), end.min(recorded.len())))
    }

    /// Transcribes the next finished chunk of `recorded`, if there is one.
    /// Returns whether it did. On an error the chunk is left for
    /// [`Live::finish`] and no more are cut.
    pub fn step(
        &mut self,
        recorded: &[f32],
        mut transcribe: impl FnMut(&[f32], &mut Timings) -> Result<String>,
    ) -> Result<bool> {
        let Some((piece, end)) = self.next_chunk(recorded) else {
            return Ok(false);
        };
        let clock = Instant::now();
        let mut t = Timings::default();
        let text = match audio::trim_silence(&piece, SAMPLE_RATE, MIN_SPEECH_MS) {
            Some(speech) => match transcribe(&speech, &mut t) {
                Ok(text) => {
                    self.speech.extend_from_slice(&speech);
                    text
                }
                Err(e) => {
                    self.stalled = true;
                    return Err(e);
                }
            },
            None => String::new(),
        };
        self.loudest_db = self.loudest_db.max(audio::loudest_db(&piece, SAMPLE_RATE));
        self.texts.push(text);
        self.chunks += 1;
        self.start = end;
        self.background += clock.elapsed();
        Ok(true)
    }

    /// The dictation so far: the finished chunks' text and the model's text
    /// for the audio after them. `None` when nothing new is worth showing:
    /// no chunk finished and less than [`PREVIEW_EVERY_SECS`] of audio
    /// arrived, the new audio is silent, or the text is the same as the last
    /// preview's. `transcribe` is called at most once. Only the preview's own
    /// bookkeeping changes, so an error here never holds up [`Live::step`]
    /// or [`Live::finish`].
    pub fn preview(
        &mut self,
        recorded: &[f32],
        mut transcribe: impl FnMut(&[f32], &mut Timings) -> Result<String>,
    ) -> Result<Option<Preview>> {
        let settled_new = self.chunks != self.preview_chunks;
        let new = recorded.get(self.preview_at..).unwrap_or(&[]);
        let every = (PREVIEW_EVERY_SECS as f64 * self.rate as f64) as usize;
        if !settled_new && new.len() < every {
            return Ok(None);
        }
        let silent = !audio::has_sound(new, self.rate);
        self.preview_at = recorded.len();
        self.preview_chunks = self.chunks;
        if !settled_new && silent {
            return Ok(None);
        }
        let pending = audio::resample(recorded.get(self.start..).unwrap_or(&[]), self.rate, SAMPLE_RATE);
        let tail = match audio::trim_silence(&pending, SAMPLE_RATE, MIN_SPEECH_MS) {
            Some(speech) => transcribe(&speech, &mut Timings::default())?.trim().to_string(),
            None => String::new(),
        };
        let preview = Preview { settled: join(&self.texts), tail };
        if self.shown.as_ref() == Some(&preview) {
            return Ok(None);
        }
        self.shown = Some(preview.clone());
        Ok(Some(preview))
    }

    /// Transcribes what is left of the whole `recorded` audio after release
    /// and returns the text to paste, like [`pipeline::run_traced`]. `None`
    /// when there was no speech or nothing was left after cleanup.
    pub fn finish(
        self,
        recorded: &[f32],
        opts: &Options,
        mut transcribe: impl FnMut(&[f32], &mut Timings) -> Result<String>,
        t: &mut Timings,
        trace: &mut Trace,
    ) -> Result<Option<String>> {
        if self.chunks == 0 {
            return pipeline::run_with(recorded, self.rate, opts, transcribe, t, trace);
        }
        t.audio = Duration::from_secs_f64(recorded.len() as f64 / self.rate as f64);
        t.background = self.background;
        let clock = Instant::now();
        let rest = audio::resample(recorded.get(self.start..).unwrap_or(&[]), self.rate, SAMPLE_RATE);
        t.resample = clock.elapsed();
        t.loudest_db = self.loudest_db.max(audio::loudest_db(&rest, SAMPLE_RATE));

        let (mut texts, mut speech, mut chunks) = (self.texts, self.speech, self.chunks);
        for c in file::chunks(&rest, self.max_len) {
            let clock = Instant::now();
            let trimmed = audio::trim_silence(&rest[c.range], SAMPLE_RATE, MIN_SPEECH_MS);
            t.trim += clock.elapsed();
            if let Some(piece) = trimmed {
                texts.push(transcribe(&piece, t)?);
                speech.extend_from_slice(&piece);
            }
            chunks += 1;
        }
        t.chunks = chunks;
        t.speech = Duration::from_secs_f64(speech.len() as f64 / SAMPLE_RATE as f64);
        if speech.is_empty() {
            return Ok(None);
        }
        let text = join(&texts);
        trace.speech = speech;
        trace.transcript = text.clone();
        trace.snippet = snippet::find(&text, opts.snippets).is_some();
        Ok(pipeline::shape(&text, opts, t, &mut trace.action))
    }
}

/// The chunk texts as one transcript, with the model's full stop at a chunk's
/// end dropped when the next chunk goes on with a small letter.
pub fn join(texts: &[String]) -> String {
    let mut out = String::new();
    for text in texts {
        file::append(&mut out, text);
    }
    out
}

/// `preview` with the Vocabulary `rules` applied, for display. Nothing else
/// from the paste path runs: no snippet is expanded, no cleanup, style or tidy,
/// and no key is pressed, since the words may still change.
pub fn shape_preview(preview: &Preview, rules: &[vocab::Rule]) -> Preview {
    shape_preview_with(preview, rules, None)
}

/// [`shape_preview`] that also writes spoken file and code names from the
/// linked `project`, as the pasted text will have them.
pub fn shape_preview_with(preview: &Preview, rules: &[vocab::Rule], project: Option<&project::Index>) -> Preview {
    let shape = |text: &str| {
        let heard: Vec<&str> = rules.iter().map(|r| r.heard.as_str()).collect();
        let text = match project {
            Some(index) => project::apply_except(text, index, &heard),
            None => text.to_string(),
        };
        vocab::apply_with(&text, rules, true)
    };
    Preview { settled: shape(&preview.settled), tail: shape(&preview.tail) }
}

/// A transcribe function for [`Live`] that takes the engine through `engine`
/// for each piece, so a lock around it is held for one piece at a time. Adds
/// the lock wait and the model stages to the timings. `phrases` steer the
/// decoder, as [`crate::vocab::phrases`] gives them for the dictation's rules.
pub fn on_engine<E: DerefMut<Target = Engine>>(
    phrases: Vec<String>,
    mut engine: impl FnMut() -> Result<E>,
) -> impl FnMut(&[f32], &mut Timings) -> Result<String> {
    move |speech, t| {
        let clock = Instant::now();
        let mut e = engine()?;
        t.engine += clock.elapsed();
        let mut s = Timings::default();
        let text = e.transcribe_timed(speech, &phrases, &mut s)?;
        t.preprocess += s.preprocess;
        t.encode += s.encode;
        t.decode += s.decode;
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup;

    const RATE: u32 = 48_000;

    /// "Speech" (a tone rising and falling four times a second, like
    /// syllables) and silence, in seconds, at the recording rate.
    fn audio(parts: &[(bool, f32)]) -> Vec<f32> {
        audio_at(RATE, parts)
    }

    fn audio_at(rate: u32, parts: &[(bool, f32)]) -> Vec<f32> {
        let mut out = Vec::new();
        for &(loud, secs) in parts {
            let n = (secs * rate as f32) as usize;
            out.extend((0..n).map(|i| {
                let t = i as f32 / rate as f32;
                if loud { 0.3 * (std::f32::consts::PI * 4.0 * t).sin().abs() * (i as f32 * 0.02).sin() } else { 0.0 }
            }));
        }
        out
    }

    fn opts() -> Options<'static> {
        Options { remove_fillers: true, spoken_commands: true, rules: &[], snippets: &[], style: None, tidy: None, project: None }
    }

    /// Feeds `recorded` to a live dictation the way the recorder grows,
    /// half a second at a time, transcribing chunk `n` as `texts[n]`.
    fn record(recorded: &[f32], texts: &[&str]) -> Live {
        record_at(RATE, recorded, texts)
    }

    fn record_at(rate: u32, recorded: &[f32], texts: &[&str]) -> Live {
        let mut live = Live::new(rate);
        let mut n = 0;
        for end in (0..=recorded.len()).step_by(rate as usize / 2) {
            while live
                .step(&recorded[..end], |_, _| {
                    n += 1;
                    Ok(texts[n - 1].to_string())
                })
                .unwrap()
            {}
        }
        live
    }

    #[test]
    fn a_recording_shorter_than_one_chunk_is_transcribed_whole_at_release() {
        let a = audio(&[(false, 0.5), (true, 12.0), (false, 0.5)]);
        let live = record(&a, &[]);
        assert_eq!(live.chunks(), 0);
        let mut calls = Vec::new();
        let (mut t, mut trace) = (Timings::default(), Trace::default());
        let out = live
            .finish(&a, &opts(), |s, _| {
                calls.push(s.len());
                Ok("hello there.".into())
            }, &mut t, &mut trace)
            .unwrap();
        // One call with the same audio the whole-recording path trims and sends.
        let whole = audio::trim_silence(&audio::resample(&a, RATE, SAMPLE_RATE), SAMPLE_RATE, 200).unwrap();
        assert_eq!(calls, [whole.len()]);
        assert_eq!(out.as_deref(), Some("hello there."));
    }

    #[test]
    fn chunks_cut_while_recording_cover_the_audio_once() {
        // 48.6 s of talk and 2.4 s of pauses; every sample goes to the model once.
        let a = audio(&[(true, 14.0), (false, 1.0), (true, 12.0), (false, 0.8), (true, 15.0), (false, 0.6), (true, 7.6)]);
        let live = record(&a, &["one.", "two.", "three."]);
        assert!(live.chunks() >= 2, "{} chunks", live.chunks());
        let background = live.speech.len();
        let mut sent = Vec::new();
        let (mut t, mut trace) = (Timings::default(), Trace::default());
        live.finish(&a, &opts(), |s, _| {
            sent.push(s.len());
            Ok("end.".into())
        }, &mut t, &mut trace)
        .unwrap();
        let total = (background + sent.iter().sum::<usize>()) as f32 / SAMPLE_RATE as f32;
        // Only pauses are trimmed at chunk edges, and nothing is sent twice.
        assert!((48.6..=51.0).contains(&total), "sent {total} s of 51 s");
    }

    fn finish_with(texts: &[&str]) -> Option<String> {
        finish_traced(texts).0
    }

    fn finish_traced(texts: &[&str]) -> (Option<String>, Trace) {
        // Speech with pauses, long enough for two finished chunks.
        let a = audio(&[(true, 14.0), (false, 1.0), (true, 14.0), (false, 1.0), (true, 10.0)]);
        let live = record(&a, texts);
        let done = live.chunks();
        let rest = texts[done..].iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut rest = rest.into_iter();
        let (mut t, mut trace) = (Timings::default(), Trace::default());
        let out = live.finish(&a, &opts(), |_, _| Ok(rest.next().unwrap_or_default()), &mut t, &mut trace).unwrap();
        (out, trace)
    }

    #[test]
    fn a_key_phrase_counts_only_at_the_end_of_the_joined_text() {
        let (out, trace) = finish_traced(&["Type the name. Press enter.", "Then wait.", "Press tab."]);
        assert_eq!(out.as_deref(), Some("Type the name. Press enter. Then wait."));
        assert_eq!(trace.action, Some(cleanup::KeyAction::Tab));
    }

    #[test]
    fn a_sentence_cut_at_a_boundary_reads_as_one() {
        let out = finish_with(&["The world has seen.", "but as a lover.", "He never spoke."]);
        assert_eq!(out.as_deref(), Some("The world has seen but as a lover. He never spoke."));
    }

    #[test]
    fn scratch_that_works_across_a_boundary() {
        let out = finish_with(&["Buy some milk. And a loaf of white.", "Scratch that, brown bread.", "Then go home."]);
        assert_eq!(out.as_deref(), Some("Buy some milk. Brown bread. Then go home."));
    }

    /// Like `record`, at 16 kHz (resampling every preview is slow in a debug
    /// build), with a preview after every step. `preview` gives the
    /// tail text for the speech it is sent. Returns the dictation, the
    /// previews returned and how many times the preview called the model.
    fn record_previewing(
        recorded: &[f32],
        texts: &[&str],
        mut preview: impl FnMut(&[f32]) -> Result<String>,
    ) -> (Live, Vec<Preview>, usize) {
        let mut live = Live::new(SAMPLE_RATE);
        let (mut n, mut calls, mut shown) = (0, 0, Vec::new());
        for end in (0..=recorded.len()).step_by(SAMPLE_RATE as usize / 2) {
            while live
                .step(&recorded[..end], |_, _| {
                    n += 1;
                    Ok(texts[n - 1].to_string())
                })
                .unwrap()
            {}
            let got = live.preview(&recorded[..end], |s, _| {
                calls += 1;
                preview(s)
            });
            if let Ok(Some(p)) = got {
                shown.push(p);
            }
        }
        (live, shown, calls)
    }

    fn two_chunks() -> Vec<f32> {
        audio_at(SAMPLE_RATE, &[(true, 14.0), (false, 1.0), (true, 14.0), (false, 1.0), (true, 10.0)])
    }

    fn finish_of(live: Live, a: &[f32]) -> (Option<String>, String) {
        let (mut t, mut trace) = (Timings::default(), Trace::default());
        let out = live.finish(a, &opts(), |_, _| Ok("The end.".into()), &mut t, &mut trace).unwrap();
        (out, trace.transcript)
    }

    #[test]
    fn silence_never_calls_the_model_for_a_preview() {
        let (_, shown, calls) = record_previewing(&audio_at(SAMPLE_RATE, &[(false, 6.0)]), &[], |_| Ok("ghost".into()));
        assert_eq!((shown.len(), calls), (0, 0));
        // After speech, a pause adds no model calls.
        let a = audio_at(SAMPLE_RATE, &[(true, 2.0), (false, 6.0)]);
        let (_, _, calls) = record_previewing(&a, &[], |_| Ok("hello".into()));
        let (_, _, talking) = record_previewing(&a[..2 * SAMPLE_RATE as usize], &[], |_| Ok("hello".into()));
        assert_eq!(calls, talking);
        assert!(calls >= 1);
    }

    #[test]
    fn previews_show_settled_chunks_and_a_changing_tail() {
        let a = two_chunks();
        let (live, shown, _) =
            record_previewing(&a, &["One.", "Two."], |s| Ok(format!("{} ms", s.len() * 1000 / SAMPLE_RATE as usize)));
        assert_eq!(live.chunks(), 2);
        let settled: Vec<&str> = shown.iter().map(|p| p.settled.as_str()).collect();
        assert!(settled.contains(&""), "{settled:?}");
        assert!(settled.contains(&"One."));
        assert_eq!(*settled.last().unwrap(), "One. Two.");
        // No two previews in a row are the same, and the tail grows with the audio.
        assert!(shown.windows(2).all(|w| w[0] != w[1]));
        let first: Vec<&Preview> = shown.iter().filter(|p| p.settled.is_empty()).collect();
        assert!(first.len() > 3 && first.iter().all(|p| p.tail.ends_with(" ms")));
    }

    #[test]
    fn a_failing_preview_does_not_hold_up_chunks_or_release() {
        let a = two_chunks();
        let plain = finish_of(record_at(SAMPLE_RATE, &a, &["One.", "Two."]), &a);
        let (live, shown, calls) = record_previewing(&a, &["One.", "Two."], |_| anyhow::bail!("engine busy"));
        assert!(calls > 0 && shown.is_empty());
        assert_eq!(live.chunks(), 2);
        assert_eq!(finish_of(live, &a), plain);
    }

    #[test]
    fn previews_leave_the_final_text_unchanged() {
        let a = two_chunks();
        let plain = finish_of(record_at(SAMPLE_RATE, &a, &["One.", "Two."]), &a);
        let (live, _, _) = record_previewing(&a, &["One.", "Two."], |_| Ok("guess".into()));
        assert_eq!(finish_of(live, &a), plain);
        assert_eq!(plain.1, "One. Two. The end.");
    }

    #[test]
    fn a_preview_gets_vocabulary_but_never_a_snippet() {
        let rules = [vocab::Rule { heard: "tory".into(), written: "Tauri".into() }];
        let raw = Preview { settled: "i use tory.".into(), tail: "my address".into() };
        let shaped = shape_preview(&raw, &rules);
        assert_eq!(shaped, Preview { settled: "i use Tauri.".into(), tail: "my address".into() });
    }
}
