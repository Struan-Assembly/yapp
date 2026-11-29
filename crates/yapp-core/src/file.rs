//! Transcribes long recordings: audio is cut into chunks at quiet points, each
//! chunk goes through the engine, and the text is grouped into paragraphs with
//! their start time in the file.

use std::ops::{DerefMut, Range};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;

use crate::{audio, cleanup, vocab, Engine, SAMPLE_RATE};

/// Longest chunk sent to the engine, in seconds. See [`Options::max_chunk_secs`].
///
/// Measured on a 30 minute file on an M4: 20 s caps (chunks of 10 to 20 s)
/// were the fastest and as accurate as 30 s; 45 s took 1.3x and 60 s 2.9x as
/// long. Shorter chunks also hold the engine for less time per call.
pub const MAX_CHUNK_SECS: f32 = 20.0;

/// A pause at least this long between chunks starts a new paragraph.
const PARAGRAPH_PAUSE_SECS: f32 = 1.5;

/// A paragraph holds at most this many chunks.
const PARAGRAPH_CHUNKS: usize = 3;

/// Level frames for finding quiet points, in samples (20 ms).
const FRAME: usize = SAMPLE_RATE as usize / 50;

pub struct Options<'a> {
    /// Vocabulary rules applied to each paragraph; their written forms also
    /// steer the decoder.
    pub rules: &'a [vocab::Rule],
    /// Longest chunk in seconds; chunks are cut at the quietest point between
    /// half this and this.
    pub max_chunk_secs: f32,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self { rules: &[], max_chunk_secs: MAX_CHUNK_SECS }
    }
}

/// Audio processed so far, reported after each chunk.
#[derive(Clone, Copy, Debug)]
pub struct Progress {
    pub done_secs: f32,
    pub total_secs: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    /// Where the paragraph starts in the file, in seconds.
    pub start_secs: f32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    pub paragraphs: Vec<Paragraph>,
    /// Length of the audio, in seconds.
    pub duration_secs: f32,
}

#[derive(Debug)]
pub enum Outcome {
    Done(Transcript),
    /// The cancel flag was set; nothing more was transcribed.
    Cancelled,
}

/// A stretch of audio sent to the engine on its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    /// Samples of the 16 kHz audio.
    pub range: Range<usize>,
    /// Length of the quiet the chunk ends in, in seconds; 0 when it had to be
    /// cut without one, and for the last chunk.
    pub pause_after: f32,
}

/// Transcribes mono 16 kHz audio chunk by chunk.
///
/// `engine` is called once per chunk and its guard dropped right after, so a
/// caller holding the engine behind a lock lets a dictation in between chunks.
/// `progress` is called after each chunk, with that chunk's cleaned text
/// (empty when it held no speech). `cancel` is checked before each
/// chunk; once set, this returns [`Outcome::Cancelled`].
pub fn transcribe<E: DerefMut<Target = Engine>>(
    samples: &[f32],
    opts: &Options,
    mut engine: impl FnMut() -> Result<E>,
    mut progress: impl FnMut(Progress, &str),
    cancel: &AtomicBool,
) -> Result<Outcome> {
    let rate = SAMPLE_RATE as f32;
    let total_secs = samples.len() as f32 / rate;
    let max_len = (opts.max_chunk_secs * rate) as usize;
    let phrases = vocab::phrases(opts.rules);
    let mut texts = Vec::new();
    for chunk in chunks(samples, max_len) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Outcome::Cancelled);
        }
        let piece = &samples[chunk.range.clone()];
        // A chunk with no speech is not sent to the model, which can invent a
        // word or two from noise.
        let text = if audio::trim_silence(piece, SAMPLE_RATE, 200).is_some() {
            let mut e = engine()?;
            e.transcribe_timed(piece, &phrases, &mut Default::default())?
        } else {
            String::new()
        };
        // A recording is not dictation: "new line" and "scratch that" are
        // words someone said, not commands.
        let text = cleanup::clean(&text, true, false);
        progress(Progress { done_secs: chunk.range.end as f32 / rate, total_secs }, &text);
        texts.push(ChunkText { start_secs: chunk.range.start as f32 / rate, pause_after: chunk.pause_after, text });
    }
    let mut paragraphs = group(&texts);
    for p in &mut paragraphs {
        p.text = vocab::apply(&p.text, opts.rules);
    }
    Ok(Outcome::Done(Transcript { paragraphs, duration_secs: total_secs }))
}

/// Splits audio into chunks of at most `max_len` samples that cover it end to
/// end. Each cut is in the longest quiet stretch between half of `max_len` and
/// `max_len` from the chunk's start, so no word is split; with no quiet there
/// it goes at the quietest moment.
pub fn chunks(samples: &[f32], max_len: usize) -> Vec<Chunk> {
    let max_frames = (max_len / FRAME).max(2);
    let levels: Vec<f32> = samples.chunks(FRAME).map(audio::rms).collect();
    let quiet = quiet_level(&levels);
    let is_quiet = |f: usize| levels[f] <= quiet;

    let mut out = Vec::new();
    let mut start = 0usize; // in frames
    while (levels.len() - start) > max_frames {
        let (lo, hi) = (start + max_frames / 2, start + max_frames);
        // Longest run of quiet frames that touches the window, the latest on a tie.
        let mut best: Option<(usize, usize)> = None; // (run start, run end), whole run
        let mut f = lo;
        while f < hi {
            if !is_quiet(f) {
                f += 1;
                continue;
            }
            let mut a = f;
            while a > start && is_quiet(a - 1) {
                a -= 1;
            }
            let mut b = f;
            while b < levels.len() && is_quiet(b) {
                b += 1;
            }
            if best.is_none_or(|(ba, bb)| b - a >= bb - ba) {
                best = Some((a, b));
            }
            f = b.max(f + 1);
        }
        let (cut, pause) = match best {
            Some((a, b)) => (((a + b) / 2).clamp(lo, hi), (b - a) as f32 * FRAME as f32 / SAMPLE_RATE as f32),
            None => {
                // No quiet: the frame with the lowest level around it.
                let smooth = |f: usize| levels[f.saturating_sub(2)..(f + 3).min(levels.len())].iter().sum::<f32>();
                let cut = (lo..hi).min_by(|&x, &y| smooth(x).total_cmp(&smooth(y))).unwrap_or(hi);
                (cut, 0.0)
            }
        };
        out.push(Chunk { range: start * FRAME..cut * FRAME, pause_after: pause });
        start = cut;
    }
    if start * FRAME < samples.len() || out.is_empty() {
        out.push(Chunk { range: start * FRAME..samples.len(), pause_after: 0.0 });
    }
    out
}

/// Frame level at or under which audio counts as a pause: 6 dB over the
/// file's noise floor (its 10th percentile level), between -66 and -40 dBFS.
fn quiet_level(levels: &[f32]) -> f32 {
    if levels.is_empty() {
        return 0.0;
    }
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    (sorted[sorted.len() / 10] * 2.0).clamp(0.0005, 0.01)
}

/// One chunk's text and where it sits in the file.
#[derive(Clone, Debug)]
pub struct ChunkText {
    pub start_secs: f32,
    pub pause_after: f32,
    pub text: String,
}

/// Groups chunk texts into paragraphs. A new paragraph starts after a pause of
/// at least [`PARAGRAPH_PAUSE_SECS`], or once one holds [`PARAGRAPH_CHUNKS`]
/// chunks. Chunks with no text are skipped, and a paragraph starts where its
/// first chunk with text starts.
///
/// The model ends every chunk as if it ended a sentence. When the next chunk
/// starts with a small letter the sentence went on, so that full stop is
/// dropped ("has seen. but as" becomes "has seen but as"); a paragraph that
/// starts with a small letter gets a capital.
pub fn group(chunks: &[ChunkText]) -> Vec<Paragraph> {
    let mut out: Vec<Paragraph> = Vec::new();
    let mut in_current = 0usize;
    let mut break_next = true;
    for c in chunks {
        let text = c.text.trim();
        if !text.is_empty() {
            match out.last_mut() {
                Some(p) if !break_next && in_current < PARAGRAPH_CHUNKS => {
                    append(&mut p.text, text);
                    in_current += 1;
                }
                _ => {
                    let mut chars = text.chars();
                    let first = chars.next().map(|f| f.to_uppercase().collect::<String>()).unwrap_or_default();
                    out.push(Paragraph { start_secs: c.start_secs, text: first + chars.as_str() });
                    in_current = 1;
                }
            }
            break_next = false;
        }
        if c.pause_after >= PARAGRAPH_PAUSE_SECS {
            break_next = true;
        }
    }
    out
}

/// Adds the next chunk's text after `joined`. The model ends every chunk as if
/// it ended a sentence; when the next chunk starts with a small letter the
/// sentence went on, so that full stop is dropped.
pub fn append(joined: &mut String, next: &str) {
    let next = next.trim();
    if next.is_empty() {
        return;
    }
    if joined.ends_with('.') && !joined.ends_with("..") && starts_lowercase(next) {
        joined.pop();
    }
    if !joined.is_empty() {
        joined.push(' ');
    }
    joined.push_str(next);
}

fn starts_lowercase(text: &str) -> bool {
    text.chars().next().is_some_and(char::is_lowercase)
}

/// A time in the file as m:ss, or h:mm:ss when `hours` (files of an hour or more).
pub fn timestamp(secs: f32, hours: bool) -> String {
    let s = secs.max(0.0) as u64;
    if hours {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The transcript as Markdown: a title with the file name, then each paragraph
/// after its start time.
pub fn to_markdown(t: &Transcript, file_name: &str) -> String {
    let hours = Duration::from_secs_f32(t.duration_secs.max(0.0)) >= Duration::from_secs(3600);
    let mut md = format!("# {file_name}\n");
    for p in &t.paragraphs {
        md.push_str(&format!("\n**{}** {}\n", timestamp(p.start_secs, hours), p.text));
    }
    md
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Speech" (a loud tone) and silence, in seconds, at 16 kHz.
    fn audio(parts: &[(bool, f32)]) -> Vec<f32> {
        let mut out = Vec::new();
        for &(loud, secs) in parts {
            let n = (secs * SAMPLE_RATE as f32) as usize;
            out.extend((0..n).map(|i| if loud { 0.3 * (i as f32 * 0.07).sin() } else { 0.0 }));
        }
        out
    }

    fn secs(samples: usize) -> f32 {
        samples as f32 / SAMPLE_RATE as f32
    }

    #[test]
    fn cuts_in_the_longest_pause_within_the_cap() {
        // Speech with a short pause at 18 s and a long one at 24 s, cap 30 s.
        let a = audio(&[(true, 18.0), (false, 0.3), (true, 5.7), (false, 1.0), (true, 20.0)]);
        let c = chunks(&a, 30 * SAMPLE_RATE as usize);
        assert_eq!(c.len(), 2);
        let cut = secs(c[0].range.end);
        assert!((24.0..25.0).contains(&cut), "cut at {cut}");
        assert!((c[0].pause_after - 1.0).abs() < 0.05, "pause {}", c[0].pause_after);
        assert_eq!((c[0].range.start, c[1].range.start, c[1].range.end), (0, c[0].range.end, a.len()));
    }

    #[test]
    fn never_passes_the_cap_without_quiet() {
        let a = audio(&[(true, 95.0)]);
        let max = 20 * SAMPLE_RATE as usize;
        let c = chunks(&a, max);
        assert!(c.iter().all(|c| c.range.len() <= max && c.pause_after == 0.0));
        assert!(c.windows(2).all(|w| w[0].range.end == w[1].range.start));
        assert_eq!(c.last().unwrap().range.end, a.len());
    }

    #[test]
    fn short_audio_is_one_chunk() {
        let a = audio(&[(true, 4.0)]);
        assert_eq!(chunks(&a, 30 * SAMPLE_RATE as usize), vec![Chunk { range: 0..a.len(), pause_after: 0.0 }]);
    }

    #[test]
    fn groups_at_long_pauses_and_every_few_chunks() {
        let c = |start: f32, pause: f32, text: &str| ChunkText { start_secs: start, pause_after: pause, text: text.into() };
        let paras = group(&[
            c(0.0, 0.2, "One."),
            c(25.0, 2.0, "Two."),
            c(50.0, 0.2, ""),
            c(70.0, 0.2, "Three."),
            c(95.0, 0.2, "Four."),
            c(120.0, 0.2, "Five."),
            c(145.0, 0.0, "Six."),
        ]);
        let got: Vec<(f32, &str)> = paras.iter().map(|p| (p.start_secs, p.text.as_str())).collect();
        assert_eq!(got, [(0.0, "One. Two."), (70.0, "Three. Four. Five."), (145.0, "Six.")]);
    }

    #[test]
    fn joins_a_sentence_split_between_chunks() {
        let c = |start: f32, text: &str| ChunkText { start_secs: start, pause_after: 0.0, text: text.into() };
        let paras = group(&[c(0.0, "The world has seen."), c(15.0, "but as a lover."), c(30.0, "He never spoke.")]);
        assert_eq!(paras[0].text, "The world has seen but as a lover. He never spoke.");
        let paras = group(&[c(0.0, "and so it went.")]);
        assert_eq!(paras[0].text, "And so it went.");
    }

    #[test]
    fn cancel_stops_before_the_next_chunk() {
        let a = audio(&[(true, 50.0)]);
        let cancel = AtomicBool::new(true);
        let never = || -> Result<Box<Engine>> { panic!("engine used after cancel") };
        let out = transcribe(&a, &Options::default(), never, |_, _| panic!("progress after cancel"), &cancel).unwrap();
        assert!(matches!(out, Outcome::Cancelled));
    }

    #[test]
    fn formats_timestamps() {
        assert_eq!(timestamp(0.0, false), "0:00");
        assert_eq!(timestamp(83.9, false), "1:23");
        assert_eq!(timestamp(3599.0, false), "59:59");
        assert_eq!(timestamp(83.0, true), "0:01:23");
        assert_eq!(timestamp(3725.0, true), "1:02:05");
    }

    #[test]
    fn renders_markdown_with_title_and_times() {
        let p = |s: f32, t: &str| Paragraph { start_secs: s, text: t.into() };
        let t = Transcript { paragraphs: vec![p(0.0, "Hello there."), p(75.0, "Next part.")], duration_secs: 120.0 };
        assert_eq!(to_markdown(&t, "talk.m4a"), "# talk.m4a\n\n**0:00** Hello there.\n\n**1:15** Next part.\n");
        let long = Transcript { duration_secs: 4000.0, ..t };
        assert!(to_markdown(&long, "x.mp3").contains("**0:01:15** Next part."));
    }
}
