//! Microphone capture. Audio streams aren't `Send` on every platform, so a
//! dedicated thread owns the stream and takes commands over a channel.
//!
//! Opening a microphone can take half a second, so the stream stays open
//! ("warm") for a while after each recording, or permanently when instant
//! start is on. While warm, the last moments of audio are kept in a short
//! pre-roll buffer, so a recording also catches speech that began just before
//! the shortcut was pressed.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};

/// How long the microphone stays open after a recording.
const WARM_FOR: Duration = Duration::from_secs(60);
/// Audio kept from just before the shortcut is pressed.
const PRE_ROLL_SECS: f32 = 0.4;
/// A stream with no audio callback for this long counts as dead: an unplugged
/// microphone often goes silent without reporting an error.
const STALL_MS: u64 = 300;
/// A freshly opened stream gets longer to deliver its first audio.
const FIRST_AUDIO_MS: u64 = 2_000;
/// Extra tries on the default microphone when opening fails, for example
/// while the system is still switching devices after a disconnect.
const RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(150);
/// How often a recording is checked for a lost microphone.
const CAPTURE_CHECK: Duration = Duration::from_millis(100);
/// How often instant start checks that its stream is still alive.
const KEEP_OPEN_CHECK: Duration = Duration::from_secs(1);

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
    opened: Instant,
    /// Milliseconds after `opened` of the latest audio callback, 0 before the first.
    last_audio: AtomicU64,
}

impl Shared {
    fn dead(&self) -> bool {
        let now = self.opened.elapsed().as_millis() as u64;
        is_dead(self.failed.load(Ordering::Relaxed), self.last_audio.load(Ordering::Relaxed), now)
    }
}

/// Whether a stream is dead: its error callback fired, or its audio stopped.
fn is_dead(failed: bool, last_audio_ms: u64, now_ms: u64) -> bool {
    if failed {
        return true;
    }
    if last_audio_ms == 0 {
        now_ms > FIRST_AUDIO_MS
    } else {
        now_ms.saturating_sub(last_audio_ms) > STALL_MS
    }
}

/// The microphone to record from: the one named in settings while it is
/// plugged in, otherwise the system default.
fn choose_device(wanted: Option<&str>, available: &[String], default: Option<&str>) -> Option<String> {
    match wanted {
        Some(name) if available.iter().any(|a| a == name) => Some(name.to_string()),
        _ => default.map(str::to_string),
    }
}

struct Live {
    _stream: cpal::Stream,
    /// Name of the device the stream is bound to.
    device: String,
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
    lost: Arc<AtomicBool>,
}

impl Recorder {
    pub fn new() -> Self {
        let (tx, rx) = channel::<Command>();
        let level = Arc::new(AtomicU32::new(0));
        let lost = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            live: None,
            keep_open: false,
            wanted: None,
            close_at: None,
            level: level.clone(),
            lost: lost.clone(),
            reopen_failing: false,
        };
        std::thread::Builder::new()
            .name("yapp-recorder".into())
            .spawn(move || worker.run(rx))
            .expect("spawn recorder thread");
        Self { tx, level, lost }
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

    /// True once if the microphone was lost during the current recording.
    pub fn take_lost(&self) -> bool {
        self.lost.swap(false, Ordering::Relaxed)
    }
}

/// Owns the stream on the recorder thread.
struct Worker {
    live: Option<Live>,
    keep_open: bool,
    /// Microphone setting for instant start.
    wanted: Option<String>,
    close_at: Option<Instant>,
    level: Arc<AtomicU32>,
    lost: Arc<AtomicBool>,
    /// Instant start couldn't reopen the microphone; logged once.
    reopen_failing: bool,
}

impl Worker {
    fn run(mut self, rx: Receiver<Command>) {
        loop {
            let capturing = self.capturing();
            let check_at = if capturing {
                Some(Instant::now() + CAPTURE_CHECK)
            } else if self.keep_open {
                Some(Instant::now() + KEEP_OPEN_CHECK)
            } else {
                None
            };
            let next = match self.close_at.into_iter().chain(check_at).min() {
                Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(Command::Start(device, reply)) => {
                    let _ = reply.send(self.start(device));
                }
                Ok(Command::Stop(reply)) => {
                    let _ = reply.send(self.stop());
                }
                Ok(Command::KeepOpen(on, device)) => self.set_keep_open(on, device),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => self.tick(),
            }
        }
    }

    fn capturing(&self) -> bool {
        self.live.as_ref().is_some_and(Live::capturing)
    }

    fn dead(&self) -> bool {
        self.live.as_ref().is_none_or(|l| l.shared.dead())
    }

    fn close(&mut self) {
        self.live = None;
        self.level.store(0, Ordering::Relaxed);
    }

    fn start(&mut self, device: Option<String>) -> Result<()> {
        self.close_at = None;
        self.lost.store(false, Ordering::Relaxed);
        // Reuse the warm stream only while it is alive and still bound to the
        // device this recording should use, which follows the system default.
        let target = resolve(device.as_deref());
        let reusable = !self.dead()
            && matches!((&self.live, &target), (Some(l), Ok((name, _))) if &l.device == name);
        if !reusable {
            self.close();
            let t = Instant::now();
            let live = open_with_retry(target, self.level.clone())?;
            let opened = t.elapsed().as_millis();
            // Speech before the first callback is lost, so the caller stays in
            // Starting (no start sound) until audio flows.
            let flowing = wait_for_audio(&live.shared);
            log::info!(
                "microphone {:?} cold start: opened in {opened} ms, audio {} after {} ms",
                live.device,
                if flowing { "flowing" } else { "not flowing" },
                t.elapsed().as_millis()
            );
            self.live = Some(live);
        }
        if let Some(l) = &self.live {
            let mut b = l.shared.buffers.lock().unwrap();
            let pre: Vec<f32> = b.pre_roll.drain(..).collect();
            b.samples = pre;
            b.capturing = true;
        }
        Ok(())
    }

    fn stop(&mut self) -> Recording {
        let rec = match &self.live {
            Some(l) => {
                let mut b = l.shared.buffers.lock().unwrap();
                b.capturing = false;
                Recording { samples: std::mem::take(&mut b.samples), rate: l.rate }
            }
            None => Recording { samples: Vec::new(), rate: 16_000 },
        };
        if !self.keep_open {
            self.close_at = Some(Instant::now() + WARM_FOR);
        }
        rec
    }

    fn set_keep_open(&mut self, on: bool, device: Option<String>) {
        self.keep_open = on;
        let changed = self.wanted != device;
        self.wanted = device;
        if self.capturing() {
            return;
        }
        if changed {
            self.close();
        }
        if on {
            self.close_at = None;
            self.reopen_failing = false;
            self.keep_alive();
        } else if self.live.is_some() {
            self.close_at = Some(Instant::now() + WARM_FOR);
        }
    }

    fn tick(&mut self) {
        let capturing = self.capturing();
        if self.close_at.is_some_and(|t| t <= Instant::now()) {
            // Warm period over.
            if !self.keep_open && !capturing {
                self.close();
            }
            self.close_at = None;
        }
        if capturing {
            if self.dead() && !self.lost.swap(true, Ordering::Relaxed) {
                log::warn!("microphone lost during recording");
                self.level.store(0, Ordering::Relaxed);
            }
        } else if self.keep_open {
            self.keep_alive();
        }
    }

    /// Instant start: reopens a dead stream, on the default microphone when
    /// the one in settings is gone.
    fn keep_alive(&mut self) {
        if !self.dead() {
            return;
        }
        self.close();
        match resolve(self.wanted.as_deref()).and_then(|(name, d)| open(name, d, self.level.clone())) {
            Ok(l) => {
                if self.reopen_failing {
                    log::info!("microphone reopened on {:?}", l.device);
                }
                self.reopen_failing = false;
                self.live = Some(l);
            }
            Err(e) => {
                if !self.reopen_failing {
                    log::warn!("couldn't keep microphone open: {e:#}");
                }
                self.reopen_failing = true;
            }
        }
    }
}

/// Waits for the first audio callback of a fresh stream, up to the grace
/// period after which it counts as dead. True once audio arrives.
fn wait_for_audio(shared: &Shared) -> bool {
    while shared.last_audio.load(Ordering::Relaxed) == 0 {
        if shared.opened.elapsed() >= Duration::from_millis(FIRST_AUDIO_MS) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

fn device_name(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|x| x.name().to_string())
}

/// Names of available input devices.
pub fn list_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.input_devices().map(|devs| devs.filter_map(|d| device_name(&d)).collect()).unwrap_or_default()
}

/// Finds the device a recording should use and its name.
fn resolve(wanted: Option<&str>) -> Result<(String, cpal::Device)> {
    let host = cpal::default_host();
    let mut devices: Vec<(String, cpal::Device)> = host
        .input_devices()
        .map(|devs| devs.filter_map(|d| Some((device_name(&d)?, d))).collect())
        .unwrap_or_default();
    let default = host.default_input_device();
    let default_name = default.as_ref().and_then(device_name);
    let names: Vec<String> = devices.iter().map(|(n, _)| n.clone()).collect();
    let chosen = choose_device(wanted, &names, default_name.as_deref());
    if let Some(name) = wanted {
        if chosen.as_deref() != Some(name) {
            log::info!("microphone {name:?} not found, using default");
        }
    }
    match chosen {
        Some(name) if Some(&name) != default_name.as_ref() => {
            let i = devices.iter().position(|(n, _)| *n == name).context("no microphone found")?;
            Ok(devices.swap_remove(i))
        }
        _ => Ok((default_name.unwrap_or_default(), default.context("no microphone found")?)),
    }
}

/// Opens the target device, then retries on the current default device.
fn open_with_retry(target: Result<(String, cpal::Device)>, level: Arc<AtomicU32>) -> Result<Live> {
    let mut result = target.and_then(|(name, d)| open(name, d, level.clone()));
    for _ in 0..RETRIES {
        let Err(e) = &result else { break };
        log::warn!("couldn't open microphone, retrying on the default: {e:#}");
        std::thread::sleep(RETRY_DELAY);
        result = resolve(None).and_then(|(name, d)| open(name, d, level.clone()));
    }
    result
}

fn open(name: String, device: cpal::Device, level: Arc<AtomicU32>) -> Result<Live> {
    let supported = device.default_input_config().context("microphone config")?;
    let rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let config = supported.config();
    let shared = Arc::new(Shared {
        buffers: Mutex::new(Buffers::default()),
        failed: AtomicBool::new(false),
        pre_roll_len: (rate as f32 * PRE_ROLL_SECS) as usize,
        opened: Instant::now(),
        last_audio: AtomicU64::new(0),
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
                let since_open = shared.opened.elapsed().as_millis() as u64;
                shared.last_audio.store(since_open.max(1), Ordering::Relaxed);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_mic_used_while_plugged_in_else_default() {
        let mics = ["Desk".to_string(), "Laptop".to_string()];
        assert_eq!(choose_device(Some("Desk"), &mics, Some("Laptop")).as_deref(), Some("Desk"));
        assert_eq!(choose_device(Some("Gone"), &mics, Some("Laptop")).as_deref(), Some("Laptop"));
        assert_eq!(choose_device(None, &mics, Some("Laptop")).as_deref(), Some("Laptop"));
        assert_eq!(choose_device(Some("Gone"), &[], None), None);
    }

    #[test]
    fn stream_is_dead_when_failed_or_silent() {
        assert!(is_dead(true, 1_000, 1_010));
        assert!(!is_dead(false, 1_000, 1_000 + STALL_MS));
        assert!(is_dead(false, 1_000, 1_001 + STALL_MS));
        // No audio yet: a fresh stream gets a grace period.
        assert!(!is_dead(false, 0, FIRST_AUDIO_MS));
        assert!(is_dead(false, 0, FIRST_AUDIO_MS + 1));
    }
}
