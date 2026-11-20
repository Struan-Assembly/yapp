//! A short, soft tone that marks the moment the microphone is live.
//!
//! Opening an audio output can take longer than the tone itself (Windows
//! often needs 100ms or more), so a freshly opened stream would swallow it.
//! One thread owns an output stream: `prepare` opens it when a recording
//! starts, the tone plays once the stream has run briefly, and the stream
//! closes after a minute without use.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// How long the output stays open after the last tone.
const KEEP_FOR: Duration = Duration::from_secs(60);
/// Silence played before a tone on a stream that just opened.
const LEAD_IN_SECS: f32 = 0.08;
const TONE_SECS: f32 = 0.14;

enum Command {
    Prepare,
    Play,
}

fn player() -> &'static Sender<Command> {
    static TX: OnceLock<Sender<Command>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Command>();
        std::thread::Builder::new()
            .name("yapp-sound".into())
            .spawn(move || {
                let mut out: Option<Output> = None;
                let mut close_at: Option<Instant> = None;
                loop {
                    let cmd = match close_at {
                        Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
                        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };
                    match cmd {
                        Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            out = None;
                            close_at = None;
                        }
                        Ok(cmd) => {
                            if out.as_ref().is_some_and(|o| o.failed.load(Ordering::Relaxed)) {
                                out = None;
                            }
                            if out.is_none() {
                                match Output::open() {
                                    Ok(o) => out = Some(o),
                                    Err(e) => log::warn!("start sound unavailable: {e:#}"),
                                }
                            }
                            if let (Command::Play, Some(o)) = (cmd, &out) {
                                o.play.store(true, Ordering::Relaxed);
                            }
                            close_at = Some(Instant::now() + KEEP_FOR);
                        }
                    }
                }
            })
            .expect("spawn sound thread");
        tx
    })
}

/// Opens the output ahead of a tone that may follow soon.
pub fn prepare() {
    let _ = player().send(Command::Prepare);
}

/// Plays the start tone. Failures are only logged.
pub fn play_start() {
    let _ = player().send(Command::Play);
}

struct Output {
    _stream: cpal::Stream,
    play: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl Output {
    fn open() -> anyhow::Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| anyhow::anyhow!("no output device"))?;
        let supported = device.default_output_config()?;
        let format = supported.sample_format();
        let rate = supported.sample_rate() as f32;
        let channels = supported.channels() as usize;
        let config = supported.config();
        let play = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));

        // Samples since the stream started, and since the current tone began.
        let mut elapsed = 0usize;
        let mut tone: Option<usize> = None;
        let lead_in = (LEAD_IN_SECS * rate) as usize;
        let flag = play.clone();
        let mut next = move || -> f32 {
            elapsed += 1;
            if tone.is_none() && elapsed > lead_in && flag.swap(false, Ordering::Relaxed) {
                tone = Some(0);
            }
            let Some(n) = tone.as_mut() else { return 0.0 };
            let t = *n as f32 / rate;
            *n += 1;
            if t >= TONE_SECS {
                tone = None;
                return 0.0;
            }
            // Two quick notes rising a fifth, each with a fast decay.
            let (freq, start) = if t < 0.045 { (880.0, 0.0) } else { (1318.5, 0.045) };
            let local = t - start;
            let env = (-local * 55.0).exp() * (local * 900.0).min(1.0);
            0.09 * env * (2.0 * std::f32::consts::PI * freq * t).sin()
        };

        let on_error = failed.clone();
        let err = move |e| {
            log::warn!("output stream error: {e}");
            on_error.store(true, Ordering::Relaxed);
        };
        let stream = match format {
            cpal::SampleFormat::F32 => device.build_output_stream::<f32, _, _>(
                config,
                move |out: &mut [f32], _| {
                    for frame in out.chunks_mut(channels.max(1)) {
                        frame.fill(next());
                    }
                },
                err,
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_output_stream::<i16, _, _>(
                config,
                move |out: &mut [i16], _| {
                    for frame in out.chunks_mut(channels.max(1)) {
                        frame.fill((next() * i16::MAX as f32) as i16);
                    }
                },
                err,
                None,
            )?,
            other => anyhow::bail!("output format {other:?} not supported"),
        };
        stream.play()?;
        Ok(Self { _stream: stream, play, failed })
    }
}
