//! Times the after-release pipeline on a WAV, the same work a dictation does
//! minus the microphone and the paste:
//! `cargo run --release -p yapp-core --example bench -- <model dir> <file.wav> [runs]`
//!
//! Prints the model load and warm-up, then the first run on the fresh engine
//! (cold: the first dictation after launch) and the median of `runs` more
//! (warm, default 5). Run it once per WAV so each gets its own cold run.
//!
//! `bench <model dir> <file.wav> [runs] whole|live` instead compares what the
//! user waits for after release, on the first run after warm-up and `runs` - 1
//! more: `whole` sends the whole recording to the model (the path before
//! transcribing while recording), `live` feeds the WAV in one second at a
//! time, as the app polls the recorder, transcribes the chunks that finish
//! before "release", and times only the rest ([`yapp_core::live`]). This
//! assumes the background keeps up with speech, which holds when a chunk takes
//! less time to transcribe than it lasts; the background time is printed. Run
//! each mode in its own process, so neither inherits the other's memory.
//!
//! `bench <model dir> <file.wav> 1 preview` feeds the WAV in half a second at
//! a time and calls [`Live::preview`] after each step, as the overlay would:
//! it prints each preview that changed with the time its decode took, then
//! checks that the text at release matches a live run with no previews.
//!
//! `--word W` (repeated) or `--words FILE` (one per line) adds Vocabulary
//! words that steer the decoder, to time the decode with them.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use yapp_core::live::{self, Live};
use yapp_core::pipeline::{self, ms, Options, Timings, Trace};

fn main() -> anyhow::Result<()> {
    let mut it = std::env::args();
    let (mut args, mut words) = (Vec::new(), Vec::new());
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow::anyhow!("{a} needs a value"));
        match a.as_str() {
            "--word" => words.push(value()?),
            "--words" => words.extend(std::fs::read_to_string(value()?)?.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from)),
            _ => args.push(a),
        }
    }
    // Each word as a rule, so the run takes the app's path from rules to phrases.
    let rules: Vec<yapp_core::vocab::Rule> =
        words.iter().map(|w| yapp_core::vocab::Rule { heard: w.to_lowercase(), written: w.clone() }).collect();
    println!("words {}", yapp_core::vocab::phrases(&rules).len());
    if args.len() < 3 {
        anyhow::bail!("usage: bench <model dir> <file.wav> [runs] [whole|live|preview]");
    }
    let runs: usize = args.get(3).map(|r| r.parse()).transpose()?.unwrap_or(5);
    let mode = args.get(4).map(String::as_str);
    let (samples, rate) = yapp_core::wav::read_mono(args[2].as_ref())?;

    let clock = Instant::now();
    let mut e = yapp_core::Engine::load(args[1].as_ref())?;
    println!("load {}", ms(clock.elapsed()));
    // The app warms the engine up right after loading it, before any dictation.
    let clock = Instant::now();
    e.warm_up()?;
    println!("warm-up {}", ms(clock.elapsed()));
    let engine = Mutex::new(e);

    let opts = Options { remove_fillers: true, spoken_commands: true, rules: &rules, snippets: &[], style: None, tidy: None, project: None };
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

    if mode == Some("preview") {
        let phrases = yapp_core::vocab::phrases(&rules);
        let on_engine = || live::on_engine(phrases.clone(), || Ok(engine.lock().unwrap()));
        let release = |l: Live| -> anyhow::Result<Option<String>> {
            let (mut t, mut trace) = (Timings::default(), Trace::default());
            l.finish(&samples, &opts, on_engine(), &mut t, &mut trace)
        };
        let half = rate as usize / 2;
        let ends = || (0..=samples.len()).step_by(half).chain([samples.len()]);

        let mut plain = Live::new(rate);
        for end in ends() {
            while plain.step(&samples[..end], on_engine())? {}
        }
        let plain = release(plain)?;

        let mut l = Live::new(rate);
        let mut times = Vec::new();
        for end in ends() {
            while l.step(&samples[..end], on_engine())? {}
            let clock = Instant::now();
            let mut called = false;
            let mut f = on_engine();
            let p = l.preview(&samples[..end], |s, t| {
                called = true;
                f(s, t)
            })?;
            let took = clock.elapsed();
            if called {
                times.push(took);
            }
            if let Some(p) = p {
                let p = live::shape_preview(&p, &rules);
                println!("{:6.2}s decode {:>7} settled: {:?} tail: {:?}", end as f32 / rate as f32, ms(took), p.settled, p.tail);
            }
        }
        let with = release(l)?;
        times.sort();
        if let (Some(first), Some(last)) = (times.first(), times.last()) {
            println!("previews decoded {}, fastest {}, median {}, slowest {}", times.len(), ms(*first), ms(times[times.len() / 2]), ms(*last));
        }
        println!("final with previews: {}", with.as_deref().unwrap_or_default());
        println!("final without:       {}", plain.as_deref().unwrap_or_default());
        println!("finish identical: {}", with == plain);
        return Ok(());
    }

    if let Some(mode) = mode {
        for i in 0..runs.max(1) {
            let cut = (run.get() * step).min(samples.len() / 2);
            run.set(run.get() + 1);
            let audio = &samples[..samples.len() - cut];
            let (mut t, mut trace) = (Timings::default(), Trace::default());
            let (text, after, before) = match mode {
                "whole" => {
                    let clock = Instant::now();
                    let text = pipeline::run(audio, rate, &opts, || Ok(engine.lock().unwrap()), &mut t)?;
                    (text, clock.elapsed(), Duration::ZERO)
                }
                "live" => {
                    // Each chunk's raw text, to check the words at its edges.
                    let pieces = std::cell::RefCell::new(Vec::new());
                    let chunk = || {
                        let mut f = live::on_engine(yapp_core::vocab::phrases(&rules), || Ok(engine.lock().unwrap()));
                        let pieces = &pieces;
                        move |s: &[f32], t: &mut Timings| {
                            let text = f(s, t)?;
                            pieces.borrow_mut().push(text.clone());
                            Ok(text)
                        }
                    };
                    let mut l = Live::new(rate);
                    let clock = Instant::now();
                    for end in (0..=audio.len()).step_by(rate as usize).chain([audio.len()]) {
                        while l.step(&audio[..end], chunk())? {}
                    }
                    let before = clock.elapsed();
                    let clock = Instant::now();
                    let text = l.finish(audio, &opts, chunk(), &mut t, &mut trace)?;
                    let after = clock.elapsed();
                    if i == 0 {
                        for (n, p) in pieces.borrow().iter().enumerate() {
                            println!("chunk {}: {p}", n + 1);
                        }
                    }
                    (text, after, before)
                }
                other => anyhow::bail!("unknown mode {other}: use whole or live"),
            };
            if i == 0 {
                println!("text: {}", text.unwrap_or_default());
            }
            println!(
                "{mode} run {}: audio {:.2}s, after release {}, chunks {}, model work before release {}",
                i + 1,
                t.audio.as_secs_f32(),
                ms(after),
                t.chunks,
                ms(before)
            );
        }
        return Ok(());
    }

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
        tidy: median(|t| t.tidy),
        vocab: median(|t| t.vocab),
        chunks: warm[0].chunks,
        background: Duration::ZERO,
    };
    println!("warm median of {runs}: {m}, total {}", ms(median(|t| t.total())));
    Ok(())
}
