//! Microphone capture. Audio streams aren't `Send` on every platform, so a
//! dedicated thread owns the stream and takes commands over a channel.
//!
//! Opening a microphone can take half a second, so the stream stays open
//! ("warm") for a while after each recording, or permanently when instant
//! start is on. While warm, the last moments of audio are kept in a short
//! pre-roll buffer, so a recording also catches speech that began just before
//! the shortcut was pressed.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};

/// How long the microphone stays open after a recording.
const WARM_FOR: Duration = Duration::from_secs(5 * 60);
/// Audio kept from just before the shortcut is pressed.
const PRE_ROLL_SECS: f32 = 0.4;

/// Captured mono audio and its sample rate.
pub struct Recording {
    pub samples: Vec<f32>,
    pub rate: u32,
}

enum Command {
    Start(Option<String>, Sender<Result<()>>),
    Stop(Sender<Recording>),
    /// Keep the microphone open permanently (instant start) or not.
    KeepOpen(bool, Option<String>),
}

#[derive(Default)]
struct Buffers {
    capturing: bool,
    samples: Vec<f32>,
    pre_roll: VecDeque<f32>,
}

struct Shared {
    buffers: Mutex<Buffers>,
    failed: AtomicBool,
    pre_roll_len: usize,
}

struct Live {
    _stream: cpal::Stream,
    device: Option<String>,
    rate: u32,
    shared: Arc<Shared>,
}

impl Live {
    fn capturing(&self) -> bool {
        self.shared.buffers.lock().map(|b| b.capturing).unwrap_or(false)
    }
}

#[derive(Clone)]
pub struct Recorder {
    tx: Sender<Command>,
    level: Arc<AtomicU32>,
}

impl Recorder {
    pub fn new() -> Self {
        let (tx, rx) = channel::<Command>();
        let level = Arc::new(AtomicU32::new(0));
        let lvl = level.clone();
        std::thread::Builder::new()
            .name("yapp-recorder".into())
            .spawn(move || {
                let mut live: Option<Live> = None;
                let mut keep_open = false;
                let mut close_at: Option<Instant> = None;
                loop {
                    let next = match close_at {
                        Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
                        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };
                    let cmd = match next {
                        Ok(c) => c,
                        Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            // Warm period over.
                            if !keep_open && !live.as_ref().is_some_and(Live::capturing) {
                                live = None;
                                lvl.store(0, Ordering::Relaxed);
                            }
                            close_at = None;
                            continue;
                        }
                    };
                    match cmd {
                        Command::Start(device, reply) => {
                            close_at = None;
                            let reusable = live.as_ref().is_some_and(|l| {
                                l.device == device && !l.shared.failed.load(Ordering::Relaxed)
                            });
                            if !reusable {
                                live = None;
                                match open(device, lvl.clone()) {
                                    Ok(l) => live = Some(l),
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                        continue;
                                    }
                                }
                            }
                            if let Some(l) = &live {
                                let mut b = l.shared.buffers.lock().unwrap();
                                let pre: Vec<f32> = b.pre_roll.drain(..).collect();
                                b.samples = pre;
                                b.capturing = true;
                            }
                            let _ = reply.send(Ok(()));
                        }
                        Command::Stop(reply) => {
                            let rec = match &live {
                                Some(l) => {
                                    let mut b = l.shared.buffers.lock().unwrap();
                                    b.capturing = false;
                                    Recording { samples: std::mem::take(&mut b.samples), rate: l.rate }
                                }
                                None => Recording { samples: Vec::new(), rate: 16_000 },
                            };
                            if !keep_open {
                                close_at = Some(Instant::now() + WARM_FOR);
                            }
                            let _ = reply.send(rec);
                        }
                        Command::KeepOpen(on, device) => {
                            keep_open = on;
                            let capturing = live.as_ref().is_some_and(Live::capturing);
                            let stale = live.as_ref().is_some_and(|l| {
                                l.device != device || l.shared.failed.load(Ordering::Relaxed)
                            });
                            if stale && !capturing {
                                live = None;
                            }
                            if on {
                                close_at = None;
                                if live.is_none() {
                                    match open(device, lvl.clone()) {
                                        Ok(l) => live = Some(l),
                                        Err(e) => log::warn!("couldn't keep microphone open: {e:#}"),
                                    }
                                }
                            } else if live.is_some() && !capturing {
                                close_at = Some(Instant::now() + WARM_FOR);
                            }
                        }
                    }
                }
            })
            .expect("spawn recorder thread");
        Self { tx, level }
    }

    /// Starts capturing. Instant when the microphone is already warm.
    pub fn start(&self, device: Option<String>) -> Result<()> {
        let (tx, rx) = channel();
        self.tx.send(Command::Start(device, tx)).map_err(|_| anyhow!("recorder stopped"))?;
        rx.recv().map_err(|_| anyhow!("recorder stopped"))?
    }

    pub fn stop(&self) -> Recording {
        let (tx, rx) = channel();
        if self.tx.send(Command::Stop(tx)).is_err() {
            return Recording { samples: Vec::new(), rate: 16_000 };
        }
        rx.recv().unwrap_or(Recording { samples: Vec::new(), rate: 16_000 })
    }

    /// Keeps the microphone open permanently (instant start) or lets it
    /// close after the warm period.
    pub fn keep_open(&self, on: bool, device: Option<String>) {
        let _ = self.tx.send(Command::KeepOpen(on, device));
    }

    /// Recent input level, 0.0 to 1.0.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

/// Names of available input devices.
pub fn list_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.input_devices()
        .map(|devs| devs.filter_map(|d| d.description().ok().map(|x| x.name().to_string())).collect())
        .unwrap_or_default()
}

fn find_device(name: Option<&str>) -> Result<cpal::Device> {
    let host = cpal::default_host();
    if let Some(name) = name {
        if let Ok(mut devs) = host.input_devices() {
            if let Some(d) = devs.find(|d| d.description().map(|x| x.name() == name).unwrap_or(false)) {
                return Ok(d);
            }
        }
        log::warn!("microphone {name:?} not found, using default");
    }
    host.default_input_device().context("no microphone found")
}

fn open(name: Option<String>, level: Arc<AtomicU32>) -> Result<Live> {
    let device = find_device(name.as_deref())?;
    let supported = device.default_input_config().context("microphone config")?;
    let rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let config = supported.config();
    let shared = Arc::new(Shared {
        buffers: Mutex::new(Buffers::default()),
        failed: AtomicBool::new(false),
        pre_roll_len: (rate as f32 * PRE_ROLL_SECS) as usize,
    });

    use cpal::SampleFormat as F;
    let s = shared.clone();
    let stream = match supported.sample_format() {
        F::F32 => build::<f32>(&device, config, channels, s, level),
        F::I16 => build::<i16>(&device, config, channels, s, level),
        F::I32 => build::<i32>(&device, config, channels, s, level),
        F::U16 => build::<u16>(&device, config, channels, s, level),
        F::U8 => build::<u8>(&device, config, channels, s, level),
        other => Err(anyhow!("unsupported sample format {other:?}")),
    }?;
    stream.play().context("starting microphone")?;
    Ok(Live { _stream: stream, device: name, rate, shared })
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    shared: Arc<Shared>,
    level: Arc<AtomicU32>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let on_error = shared.clone();
    let stream = device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _| {
                let ch = channels.max(1);
                let mut sum = 0.0f32;
                let mut mono = Vec::with_capacity(data.len() / ch);
                for frame in data.chunks(ch) {
                    let s = frame.iter().map(|&x| x.to_sample::<f32>()).sum::<f32>() / frame.len() as f32;
                    sum += s * s;
                    mono.push(s);
                }
                if mono.is_empty() {
                    return;
                }
                let rms = (sum / mono.len() as f32).sqrt();
                level.store((rms * 4.0).min(1.0).to_bits(), Ordering::Relaxed);
                if let Ok(mut b) = shared.buffers.lock() {
                    if b.capturing {
                        b.samples.extend_from_slice(&mono);
                    } else {
                        b.pre_roll.extend(mono);
                        let excess = b.pre_roll.len().saturating_sub(shared.pre_roll_len);
                        b.pre_roll.drain(..excess);
                    }
                }
            },
            move |e| {
                log::error!("microphone stream error: {e}");
                on_error.failed.store(true, Ordering::Relaxed);
            },
            None,
        )
        .context("opening microphone")?;
    Ok(stream)
}
