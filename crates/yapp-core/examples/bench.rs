//! Times the after-release pipeline on a WAV, the same work a dictation does
//! minus the microphone and the paste:
//! `cargo run --release -p yapp-core --example bench -- <model dir> <file.wav> [runs]`
//!
//! Prints the model load and warm-up, then the first run on the fresh engine
//! (cold: the first dictation after launch) and the median of `runs` more
//! (warm, default 5). Run it once per WAV so each gets its own cold run.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use yapp_core::pipeline::{self, ms, Options, Timings};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        anyhow::bail!("usage: bench <model dir> <file.wav> [runs]");
    }
    let runs: usize = args.get(3).map(|r| r.parse()).transpose()?.unwrap_or(5);
    let (samples, rate) = yapp_core::wav::read_mono(args[2].as_ref())?;

    let clock = Instant::now();
    let mut e = yapp_core::Engine::load(args[1].as_ref())?;
    println!("load {}", ms(clock.elapsed()));
    // The app warms the engine up right after loading it, before any dictation.
    let clock = Instant::now();
    e.warm_up()?;
    println!("warm-up {}", ms(clock.elapsed()));
    let engine = Mutex::new(e);

    let opts = Options { remove_fillers: true, spoken_commands: true, rules: &[], snippets: &[], style: None };
    // Each run is 0.1 s shorter than the one before: real dictations never
    // repeat a length, and ONNX Runtime does extra work on a shape it has not seen.
    let step = rate as usize / 10;
    let run = std::cell::Cell::new(0usize);
    let once = || -> anyhow::Result<(Timings, Option<String>)> {
        let mut t = Timings::default();
        let cut = (run.get() * step).min(samples.len() / 2);
        run.set(run.get() + 1);
        let audio = &samples[..samples.len() - cut];
        let text = pipeline::run(audio, rate, &opts, || Ok(engine.lock().unwrap()), &mut t)?;
        Ok((t, text))
    };

    let (cold, text) = once()?;
    println!("text: {}", text.unwrap_or_default());
    println!("cold: {cold}, total {}", ms(cold.total()));

    let warm: Vec<Timings> = (0..runs).map(|_| once().map(|r| r.0)).collect::<anyhow::Result<_>>()?;
    if warm.is_empty() {
        return Ok(());
    }
    let median = |f: fn(&Timings) -> Duration| {
        let mut v: Vec<Duration> = warm.iter().map(f).collect();
        v.sort();
        v[v.len() / 2]
    };
    let m = Timings {
        audio: median(|t| t.audio),
        speech: median(|t| t.speech),
        loudest_db: warm[0].loudest_db,
        resample: median(|t| t.resample),
        trim: median(|t| t.trim),
        engine: median(|t| t.engine),
        preprocess: median(|t| t.preprocess),
        encode: median(|t| t.encode),
        decode: median(|t| t.decode),
        cleanup: median(|t| t.cleanup),
        vocab: median(|t| t.vocab),
    };
    println!("warm median of {runs}: {m}, total {}", ms(median(|t| t.total())));
    Ok(())
}
