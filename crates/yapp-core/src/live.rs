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

use std::ops::DerefMut;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::file::{self, MAX_CHUNK_SECS};
use crate::pipeline::{self, Options, Timings, Trace};
use crate::{audio, snippet, Engine, SAMPLE_RATE};

/// Least speech, in milliseconds, in a chunk worth sending to the model.
const MIN_SPEECH_MS: u32 = 200;

/// Audio needed after the end of a chunk's window before it counts as
/// finished, so the quiet stretch it is cut in has been heard to its end.
const LOOKAHEAD_SECS: f32 = 1.0;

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
        let mut out = Vec::new();
        for &(loud, secs) in parts {
            let n = (secs * RATE as f32) as usize;
            out.extend((0..n).map(|i| {
                let t = i as f32 / RATE as f32;
                if loud { 0.3 * (std::f32::consts::PI * 4.0 * t).sin().abs() * (i as f32 * 0.02).sin() } else { 0.0 }
            }));
        }
        out
    }

    fn opts() -> Options<'static> {
        Options { remove_fillers: true, spoken_commands: true, rules: &[], snippets: &[], style: None, tidy: None }
    }

    /// Feeds `recorded` to a live dictation the way the recorder grows,
    /// half a second at a time, transcribing chunk `n` as `texts[n]`.
    fn record(recorded: &[f32], texts: &[&str]) -> Live {
        let mut live = Live::new(RATE);
        let mut n = 0;
        for end in (0..=recorded.len()).step_by(RATE as usize / 2) {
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
}
