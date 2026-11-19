//! Microphone capture. Audio streams aren't `Send` on every platform, so a
//! dedicated thread owns the stream and takes commands over a channel.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};

/// Captured mono audio and its sample rate.
pub struct Recording {
    pub samples: Vec<f32>,
    pub rate: u32,
}

enum Command {
    Start(Option<String>, Sender<Result<()>>),
    Stop(Sender<Recording>),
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
                let mut active: Option<(cpal::Stream, Arc<Mutex<Vec<f32>>>, u32)> = None;
                for cmd in rx {
                    match cmd {
                        Command::Start(device, reply) => {
                            active = None;
                            let result = open(device.as_deref(), lvl.clone());
                            let _ = reply.send(result.map(|s| {
                                active = Some(s);
                            }));
                        }
                        Command::Stop(reply) => {
                            let rec = match active.take() {
                                Some((stream, buf, rate)) => {
                                    drop(stream);
                                    let samples = std::mem::take(&mut *buf.lock().unwrap());
                                    Recording { samples, rate }
                                }
                                None => Recording { samples: Vec::new(), rate: 16_000 },
                            };
                            lvl.store(0, Ordering::Relaxed);
                            let _ = reply.send(rec);
                        }
                    }
                }
            })
            .expect("spawn recorder thread");
        Self { tx, level }
    }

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

type Open = (cpal::Stream, Arc<Mutex<Vec<f32>>>, u32);

fn open(name: Option<&str>, level: Arc<AtomicU32>) -> Result<Open> {
    let device = find_device(name)?;
    let supported = device.default_input_config().context("microphone config")?;
    let rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let config = supported.config();
    let buf = Arc::new(Mutex::new(Vec::<f32>::with_capacity(rate as usize * 30)));

    use cpal::SampleFormat as F;
    let stream = match supported.sample_format() {
        F::F32 => build::<f32>(&device, config, channels, buf.clone(), level),
        F::I16 => build::<i16>(&device, config, channels, buf.clone(), level),
        F::I32 => build::<i32>(&device, config, channels, buf.clone(), level),
        F::U16 => build::<u16>(&device, config, channels, buf.clone(), level),
        F::U8 => build::<u8>(&device, config, channels, buf.clone(), level),
        other => Err(anyhow!("unsupported sample format {other:?}")),
    }?;
    stream.play().context("starting microphone")?;
    Ok((stream, buf, rate))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    buf: Arc<Mutex<Vec<f32>>>,
    level: Arc<AtomicU32>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let stream = device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _| {
                let mut sum = 0.0f32;
                let mut mono = Vec::with_capacity(data.len() / channels.max(1));
                for frame in data.chunks(channels.max(1)) {
                    let s = frame.iter().map(|&x| x.to_sample::<f32>()).sum::<f32>() / frame.len() as f32;
                    sum += s * s;
                    mono.push(s);
                }
                if !mono.is_empty() {
                    let rms = (sum / mono.len() as f32).sqrt();
                    level.store((rms * 4.0).min(1.0).to_bits(), Ordering::Relaxed);
                }
                if let Ok(mut b) = buf.lock() {
                    b.extend_from_slice(&mono);
                }
            },
            |e| log::error!("microphone stream error: {e}"),
            None,
        )
        .context("opening microphone")?;
    Ok(stream)
}
