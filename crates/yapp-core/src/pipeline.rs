//! What happens to a recording after the key is released, up to the text that
//! gets pasted: resample, trim silence, transcribe, clean up, apply vocabulary.
//! The app and the `bench` example both run it, so the benchmark measures the
//! same work as a real dictation. Each stage is timed; the timings hold no text.

use std::fmt;
use std::ops::DerefMut;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::{audio, cleanup, vocab, Engine, SAMPLE_RATE};

/// Least speech, in milliseconds, that counts as a dictation.
const MIN_SPEECH_MS: u32 = 200;

/// Cleanup and vocabulary settings for one dictation.
pub struct Options<'a> {
    pub remove_fillers: bool,
    pub spoken_commands: bool,
    pub rules: &'a [vocab::Rule],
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
    pub vocab: Duration,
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
            + self.vocab
    }
}

impl fmt::Display for Timings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "audio {:.2}s, loudest {:.0}dB, speech {:.2}s, resample {}, trim {}, engine {}, preprocess {}, encode {}, decode {}, cleanup {}, vocab {}",
            self.audio.as_secs_f32(),
            self.loudest_db,
            self.speech.as_secs_f32(),
            ms(self.resample),
            ms(self.trim),
            ms(self.engine),
            ms(self.preprocess),
            ms(self.encode),
            ms(self.decode),
            ms(self.cleanup),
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
    t.audio = Duration::from_secs_f64(samples.len() as f64 / rate.max(1) as f64);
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

    let clock = Instant::now();
    let mut engine = engine()?;
    t.engine = clock.elapsed();
    let text = engine.transcribe_timed(&speech, t)?;
    drop(engine);

    let clock = Instant::now();
    let text = cleanup::clean(&text, opts.remove_fillers, opts.spoken_commands);
    t.cleanup = clock.elapsed();
    if text.trim().is_empty() {
        return Ok(None);
    }
    let clock = Instant::now();
    let text = vocab::apply(&text, opts.rules);
    t.vocab = clock.elapsed();
    Ok(Some(text))
}
