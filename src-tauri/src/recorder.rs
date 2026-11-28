//! Microphone capture. Audio streams aren't `Send` on every platform, so a
//! dedicated thread owns the stream and takes commands over a channel.
//!
//! Opening a microphone can take half a second, so the stream stays open
//! ("warm") for a while after each recording, or permanently when instant
//! start is on. While warm, the last moments of audio are kept in a short
//! pre-roll buffer, so a recording also catches speech that began just before
//! the shortcut was pressed.
//!
//! A warm stream is dropped on sleep, wake, unlock and session switches, since
//! the device handle it holds may not survive them. Bluetooth headsets can
//! take seconds to deliver their first audio while they switch profile, so the
//! wait for first audio is learned per device instead of fixed.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use serde::Serialize;

use crate::system_events::{self, SystemEvent};

/// How long the microphone stays open after a recording.
const WARM_FOR: Duration = Duration::from_secs(60);
/// Audio kept from just before the shortcut is pressed.
const PRE_ROLL_SECS: f32 = 0.4;
/// A stream with no audio callback for this long counts as dead: an unplugged
/// microphone often goes silent without reporting an error.
const STALL_MS: u64 = 300;
/// A freshly opened stream gets longer to deliver its first audio: at least
/// this long, more for a device that was slow before.
const FIRST_AUDIO_MS: u64 = 2_000;
/// The longest wait for first audio, also used during a recording, so a slow
/// Bluetooth open isn't taken for a lost microphone.
const MAX_FIRST_AUDIO_MS: u64 = 15_000;
/// How long a recording may wait for the microphone to open and deliver its
/// first audio: longer than the longest first-audio wait plus the retries.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// The level meter closes the microphone by itself after this long.
const MONITOR_FOR: Duration = Duration::from_secs(30);
/// How often the microphone's presence is checked while idle.
const HEALTH_CHECK: Duration = Duration::from_secs(2);
/// Callback level (RMS) above which audio may be speech: -40 dBFS, the bar
/// the silence trim uses for where speech starts and ends.
const SPEECH_RMS: f32 = 0.01;

static CLOCK: OnceLock<Instant> = OnceLock::new();
/// When the microphone last heard sound at speech level, in ms since CLOCK.
static LOUD_AT: AtomicU64 = AtomicU64::new(0);

fn clock_ms() -> u64 {
    CLOCK.get_or_init(Instant::now).elapsed().as_millis() as u64
}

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
    /// The microphone it came from.
    pub device: String,
}

enum Command {
    Start(Option<String>, Sender<Result<()>>),
    Stop(Sender<Recording>),
    /// The samples captured so far from this index on, and their rate.
    Captured(usize, Sender<Option<(Vec<f32>, u32)>>),
    /// Keep the microphone open permanently (instant start) or not.
    KeepOpen(bool, Option<String>),
    /// Open the microphone for the level meter in Settings, or stop.
    Monitor(bool),
    System(SystemEvent),
}

/// Whether Yapp can record right now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "reason", rename_all = "camelCase")]
pub enum MicHealth {
    Working,
    /// No input device is connected.
    NoDevice,
    /// The microphone couldn't be opened, with the reason.
    Failed(String),
}

impl MicHealth {
    /// The health a failed open leaves behind.
    pub fn from_error(e: &anyhow::Error) -> Self {
        if e.downcast_ref::<NoDevice>().is_some() {
            Self::NoDevice
        } else {
            Self::Failed(format!("{e:#}"))
        }
    }

    /// A sentence for the user.
    pub fn message(&self) -> String {
        match self {
            Self::Working => "The microphone is working.".into(),
            Self::NoDevice => "No microphone found. Connect one, or check your sound settings.".into(),
            Self::Failed(reason) => format!("Couldn't open the microphone: {reason}"),
        }
    }
}

pub type HealthHandler = Arc<dyn Fn(MicHealth) + Send + Sync>;

/// No input device exists.
#[derive(Debug)]
struct NoDevice;

impl fmt::Display for NoDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("no microphone found")
    }
}

impl std::error::Error for NoDevice {}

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
    /// Milliseconds after `opened` of the first audio callback, 0 before it.
    first_audio: AtomicU64,
    /// How long this stream may take to deliver its first audio while idle.
    grace_ms: u64,
}

impl Shared {
    fn dead(&self, capturing: bool) -> bool {
        let now = self.opened.elapsed().as_millis() as u64;
        // A recording waits the longest: ending it early loses the user's words.
        let grace = if capturing { MAX_FIRST_AUDIO_MS } else { self.grace_ms };
        is_dead(self.failed.load(Ordering::Relaxed), self.last_audio.load(Ordering::Relaxed), now, grace)
    }
}

/// Whether a stream is dead: its error callback fired, its first audio didn't
/// arrive within `grace_ms`, or its audio stopped.
fn is_dead(failed: bool, last_audio_ms: u64, now_ms: u64, grace_ms: u64) -> bool {
    if failed {
        return true;
    }
    if last_audio_ms == 0 {
        now_ms > grace_ms
    } else {
        now_ms.saturating_sub(last_audio_ms) > STALL_MS
    }
}

/// How long a device's next stream may wait for its first audio. A device
/// that delivered audio gets twice what it took; one that gave none in time
/// gets twice as long as before, so a slow Bluetooth open is reopened a few
/// times at most instead of in a loop.
fn next_grace(current_ms: u64, first_audio_ms: Option<u64>) -> u64 {
    match first_audio_ms {
        Some(t) => t.saturating_mul(2).clamp(FIRST_AUDIO_MS, MAX_FIRST_AUDIO_MS),
        None => current_ms.saturating_mul(2).clamp(FIRST_AUDIO_MS, MAX_FIRST_AUDIO_MS),
    }
}

/// Whether the warm stream can serve a recording: alive, bound to the device
/// the recording should use, and opened since the last sleep, wake, unlock or
/// session switch, whose device handles may be stale.
fn can_reuse(alive: bool, bound_to: &str, opened_in: u64, target: &str, epoch: u64) -> bool {
    alive && bound_to == target && opened_in == epoch
}

/// System events after which a warm stream is not trusted. Locking leaves
/// the devices alone.
fn invalidates_stream(e: SystemEvent) -> bool {
    e != SystemEvent::Lock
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
    /// The system event epoch the stream was opened in.
    epoch: u64,
    /// The first-audio time (or its absence) was logged and learned.
    measured: bool,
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
    health: Arc<Mutex<MicHealth>>,
    on_health: Arc<OnceLock<HealthHandler>>,
}

impl Recorder {
    pub fn new() -> Self {
        clock_ms();
        let (tx, rx) = channel::<Command>();
        let level = Arc::new(AtomicU32::new(0));
        let lost = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let health = Arc::new(Mutex::new(MicHealth::Working));
        let on_health = Arc::new(OnceLock::new());
        let worker = Worker {
            live: None,
            keep_open: false,
            wanted: None,
            close_at: None,
            level: level.clone(),
            lost: lost.clone(),
            reopen_failing: false,
            monitor_until: None,
            epoch: epoch.clone(),
            grace: HashMap::new(),
            health: health.clone(),
            on_health: on_health.clone(),
        };
        std::thread::Builder::new()
            .name("yapp-recorder".into())
            .spawn(move || worker.run(rx))
            .expect("spawn recorder thread");
        let events = Mutex::new(tx.clone());
        system_events::subscribe(move |e| {
            if invalidates_stream(e) {
                // Bumped here, before the worker sees the command, so a
                // recording that starts in between still reopens.
                epoch.fetch_add(1, Ordering::Relaxed);
                let _ = events.lock().unwrap().send(Command::System(e));
            }
        });
        Self { tx, level, lost, health, on_health }
    }

    /// Calls `f` whenever the microphone's health changes.
    pub fn on_health(&self, f: HealthHandler) {
        let _ = self.on_health.set(f);
    }

    /// Whether Yapp can record right now.
    pub fn health(&self) -> MicHealth {
        self.health.lock().unwrap().clone()
    }

    /// Starts capturing. Instant when the microphone is already warm. Fails
    /// with [`NoDevice`] when no microphone exists (see [`MicHealth::from_error`]).
    pub fn start(&self, device: Option<String>) -> Result<()> {
        let (tx, rx) = channel();
        self.tx.send(Command::Start(device, tx)).map_err(|_| anyhow!("recorder stopped"))?;
        match rx.recv_timeout(START_TIMEOUT) {
            Ok(result) => result,
            // The worker drops the capture when it finds no one waiting.
            Err(RecvTimeoutError::Timeout) => Err(anyhow!("the microphone took too long to open")),
            Err(RecvTimeoutError::Disconnected) => Err(anyhow!("recorder stopped")),
        }
    }

    pub fn stop(&self) -> Recording {
        let (tx, rx) = channel();
        if self.tx.send(Command::Stop(tx)).is_err() {
            return Recording { samples: Vec::new(), rate: 16_000, device: String::new() };
        }
        rx.recv().unwrap_or(Recording { samples: Vec::new(), rate: 16_000, device: String::new() })
    }

    /// What the current recording has captured from sample `from` on, with
    /// its sample rate. None when nothing is being recorded.
    pub fn captured(&self, from: usize) -> Option<(Vec<f32>, u32)> {
        let (tx, rx) = channel();
        self.tx.send(Command::Captured(from, tx)).ok()?;
        rx.recv().ok().flatten()
    }

    /// Keeps the microphone open permanently (instant start) or lets it
    /// close after the warm period.
    pub fn keep_open(&self, on: bool, device: Option<String>) {
        let _ = self.tx.send(Command::KeepOpen(on, device));
    }

    /// Opens the microphone for the level meter, or stops. It stops by itself
    /// after 30 seconds.
    pub fn monitor(&self, on: bool) {
        let _ = self.tx.send(Command::Monitor(on));
    }

    /// Recent input level, 0.0 to 1.0.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// How long the microphone has heard nothing at speech level.
    pub fn quiet_for(&self) -> Duration {
        Duration::from_millis(clock_ms().saturating_sub(LOUD_AT.load(Ordering::Relaxed)))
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
    /// The level meter holds the microphone open until then.
    monitor_until: Option<Instant>,
    /// Bumped on every system event that invalidates streams.
    epoch: Arc<AtomicU64>,
    /// Learned first-audio wait per device name.
    grace: HashMap<String, u64>,
    health: Arc<Mutex<MicHealth>>,
    on_health: Arc<OnceLock<HealthHandler>>,
}

impl Worker {
    fn run(mut self, rx: Receiver<Command>) {
        self.check_health();
        loop {
            let capturing = self.capturing();
            let check_at = if capturing {
                Instant::now() + CAPTURE_CHECK
            } else if self.keep_open || self.monitoring() {
                Instant::now() + KEEP_OPEN_CHECK
            } else {
                Instant::now() + HEALTH_CHECK
            };
            let at = self.close_at.map_or(check_at, |t| t.min(check_at));
            match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(Command::Start(device, reply)) => {
                    let result = self.start(device);
                    let ok = result.is_ok();
                    if reply.send(result).is_err() && ok {
                        // The caller gave up waiting: nobody will stop this.
                        self.stop();
                    }
                }
                Ok(Command::Stop(reply)) => {
                    let _ = reply.send(self.stop());
                }
                Ok(Command::Captured(from, reply)) => {
                    let _ = reply.send(self.captured(from));
                }
                Ok(Command::KeepOpen(on, device)) => self.set_keep_open(on, device),
                Ok(Command::Monitor(on)) => self.set_monitor(on),
                Ok(Command::System(e)) => self.on_system(e),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => self.tick(),
            }
        }
    }

    fn capturing(&self) -> bool {
        self.live.as_ref().is_some_and(Live::capturing)
    }

    fn monitoring(&self) -> bool {
        self.monitor_until.is_some_and(|t| t > Instant::now())
    }

    /// The level meter: opens the microphone the next recording would use,
    /// or lets it go unless instant start or a recording still needs it.
    fn set_monitor(&mut self, on: bool) {
        if on {
            self.monitor_until = Some(Instant::now() + MONITOR_FOR);
            self.close_at = None;
            self.reopen_failing = false;
            self.keep_alive();
        } else {
            self.monitor_until = None;
            if !self.keep_open && !self.capturing() {
                self.close();
            }
        }
    }

    fn dead(&self) -> bool {
        self.live.as_ref().is_none_or(|l| l.shared.dead(l.capturing()))
    }

    /// The warm stream was opened before the latest sleep, wake, unlock or
    /// session switch.
    fn stale(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.epoch != self.epoch.load(Ordering::Relaxed))
    }

    fn close(&mut self) {
        self.observe();
        self.live = None;
        self.level.store(0, Ordering::Relaxed);
    }

    fn set_health(&mut self, h: MicHealth) {
        {
            let mut cur = self.health.lock().unwrap();
            if *cur == h {
                return;
            }
            *cur = h.clone();
        }
        log::info!("microphone health: {h:?}");
        if let Some(f) = self.on_health.get() {
            f(h);
        }
    }

    /// Notices a microphone appearing or disappearing while nothing records.
    /// With instant start on, a failure stays on show until a reopen works.
    /// With it off, nothing reopens the microphone until the next dictation,
    /// which reports its own failure, so a past failure is cleared.
    fn check_health(&mut self) {
        // The default input device can exist with no inputs (seen on a Mac
        // with no microphone), so count the devices that have inputs.
        let present = cpal::default_host().input_devices().is_ok_and(|mut d| d.next().is_some());
        let cur = self.health.lock().unwrap().clone();
        match (present, cur) {
            (false, _) => self.set_health(MicHealth::NoDevice),
            (true, MicHealth::NoDevice) => self.set_health(MicHealth::Working),
            (true, MicHealth::Failed(_)) if !self.keep_open && !self.capturing() => {
                self.set_health(MicHealth::Working)
            }
            _ => {}
        }
    }

    /// Logs when the stream's first audio arrived, or that it never did, and
    /// learns the device's first-audio wait from it. Runs once per stream.
    fn observe(&mut self) {
        let Some(l) = &mut self.live else { return };
        if l.measured {
            return;
        }
        let first = l.shared.first_audio.load(Ordering::Relaxed);
        let current = self.grace.get(&l.device).copied().unwrap_or(FIRST_AUDIO_MS);
        let outcome = if first > 0 {
            log::info!("microphone {:?}: first audio after {first} ms", l.device);
            Some(first)
        } else if l.shared.dead(false) && !l.shared.failed.load(Ordering::Relaxed) {
            log::warn!("microphone {:?}: no audio within {} ms", l.device, l.shared.grace_ms);
            None
        } else {
            return;
        };
        l.measured = true;
        let device = l.device.clone();
        self.grace.insert(device, next_grace(current, outcome));
    }

    fn open(&mut self, target: Result<(String, cpal::Device)>) -> Result<Live> {
        let grace = &self.grace;
        let epoch = self.epoch.load(Ordering::Relaxed);
        let result = open_with_retry(target, self.level.clone(), |name| {
            grace.get(name).copied().unwrap_or(FIRST_AUDIO_MS)
        });
        match &result {
            Ok(_) => self.set_health(MicHealth::Working),
            Err(e) => self.set_health(MicHealth::from_error(e)),
        }
        result.map(|mut l| {
            l.epoch = epoch;
            l
        })
    }

    fn start(&mut self, device: Option<String>) -> Result<()> {
        self.close_at = None;
        self.lost.store(false, Ordering::Relaxed);
        self.observe();
        // Reuse the warm stream only while it is alive, still bound to the
        // device this recording should use (which follows the system default),
        // and opened since the last sleep or session change.
        let target = resolve(device.as_deref());
        let epoch = self.epoch.load(Ordering::Relaxed);
        let alive = !self.dead();
        let reusable = matches!((&self.live, &target),
            (Some(l), Ok((name, _))) if can_reuse(alive, &l.device, l.epoch, name, epoch));
        if !reusable {
            if self.stale() {
                log::info!("microphone reopened: system event since it was opened");
            }
            self.close();
            let t = Instant::now();
            let live = self.open(target)?;
            let opened = t.elapsed().as_millis();
            // Speech before the first callback is lost, so the caller stays in
            // Starting (no start sound) until audio flows, up to the device's
            // learned first-audio wait.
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
                Recording { samples: std::mem::take(&mut b.samples), rate: l.rate, device: l.device.clone() }
            }
            None => Recording { samples: Vec::new(), rate: 16_000, device: String::new() },
        };
        if !self.keep_open && !self.monitoring() {
            self.close_at = Some(Instant::now() + WARM_FOR);
        }
        rec
    }

    fn captured(&self, from: usize) -> Option<(Vec<f32>, u32)> {
        let l = self.live.as_ref()?;
        let b = l.shared.buffers.lock().ok()?;
        if !b.capturing {
            return None;
        }
        Some((b.samples.get(from..).unwrap_or(&[]).to_vec(), l.rate))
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
        if self.monitor_until.is_some() && !self.monitoring() {
            self.set_monitor(false);
        }
        let capturing = self.capturing();
        if self.close_at.is_some_and(|t| t <= Instant::now()) {
            // Warm period over.
            if !self.keep_open && !capturing && !self.monitoring() {
                self.close();
            }
            self.close_at = None;
        }
        if capturing {
            self.observe();
            if self.dead() && !self.lost.swap(true, Ordering::Relaxed) {
                log::warn!("microphone lost during recording");
                self.level.store(0, Ordering::Relaxed);
                self.check_health();
            }
        } else if self.keep_open || self.monitoring() {
            self.observe();
            self.keep_alive();
        } else {
            self.observe();
            self.check_health();
        }
    }

    /// Sleep, wake, unlock or a session switch: the warm stream's device
    /// handle may be stale, so it is dropped. Instant start reopens right
    /// away, except going to sleep. A recording in progress keeps its stream;
    /// the epoch makes the next recording reopen.
    fn on_system(&mut self, e: SystemEvent) {
        if self.capturing() {
            return;
        }
        if self.live.is_some() {
            log::info!("microphone closed: {}", e.label());
            self.close();
        }
        if self.keep_open && e != SystemEvent::Sleep {
            self.reopen_failing = false;
            self.keep_alive();
        } else {
            self.check_health();
        }
    }

    /// Instant start: reopens a dead or stale stream, on the default
    /// microphone when the one in settings is gone.
    fn keep_alive(&mut self) {
        if self.live.is_some() && !self.dead() && !self.stale() {
            return;
        }
        self.close();
        let target = resolve(self.wanted.as_deref());
        let grace = &self.grace;
        let epoch = self.epoch.load(Ordering::Relaxed);
        let result = target.and_then(|(name, d)| {
            let g = grace.get(&name).copied().unwrap_or(FIRST_AUDIO_MS);
            open(name, d, self.level.clone(), g)
        });
        match &result {
            Ok(_) => self.set_health(MicHealth::Working),
            Err(e) => self.set_health(MicHealth::from_error(e)),
        }
        match result {
            Ok(mut l) => {
                l.epoch = epoch;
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
        if shared.opened.elapsed() >= Duration::from_millis(shared.grace_ms) {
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

/// Finds the device a recording should use and its name. Fails with
/// [`NoDevice`] when there is none.
fn resolve(wanted: Option<&str>) -> Result<(String, cpal::Device)> {
    let host = cpal::default_host();
    let mut devices: Vec<(String, cpal::Device)> = host
        .input_devices()
        .map(|devs| devs.filter_map(|d| Some((device_name(&d)?, d))).collect())
        .unwrap_or_default();
    if devices.is_empty() {
        return Err(NoDevice.into());
    }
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
            let i = devices.iter().position(|(n, _)| *n == name).ok_or(NoDevice)?;
            Ok(devices.swap_remove(i))
        }
        _ => Ok((default_name.unwrap_or_default(), default.ok_or(NoDevice)?)),
    }
}

/// Opens the target device, then retries on the current default device.
/// `grace` gives a device's first-audio wait by name.
fn open_with_retry(
    target: Result<(String, cpal::Device)>,
    level: Arc<AtomicU32>,
    grace: impl Fn(&str) -> u64,
) -> Result<Live> {
    let open_named = |(name, d): (String, cpal::Device)| {
        let g = grace(&name);
        open(name, d, level.clone(), g)
    };
    let mut result = target.and_then(open_named);
    for _ in 0..RETRIES {
        let Err(e) = &result else { break };
        log::warn!("couldn't open microphone, retrying on the default: {e:#}");
        std::thread::sleep(RETRY_DELAY);
        result = resolve(None).and_then(open_named);
    }
    result
}

fn open(name: String, device: cpal::Device, level: Arc<AtomicU32>, grace_ms: u64) -> Result<Live> {
    let opened = Instant::now();
    let supported = device.default_input_config().context("microphone config")?;
    let rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let config = supported.config();
    let shared = Arc::new(Shared {
        buffers: Mutex::new(Buffers::default()),
        failed: AtomicBool::new(false),
        pre_roll_len: (rate as f32 * PRE_ROLL_SECS) as usize,
        opened,
        last_audio: AtomicU64::new(0),
        first_audio: AtomicU64::new(0),
        grace_ms,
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
    log::info!("microphone opened: {name:?} in {} ms", opened.elapsed().as_millis());
    Ok(Live { _stream: stream, device: name, rate, shared, epoch: 0, measured: false })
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
                let since_open = shared.opened.elapsed().as_millis().max(1) as u64;
                shared.last_audio.store(since_open, Ordering::Relaxed);
                if shared.first_audio.load(Ordering::Relaxed) == 0 {
                    shared.first_audio.store(since_open, Ordering::Relaxed);
                }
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
                if rms > SPEECH_RMS {
                    LOUD_AT.store(clock_ms().max(1), Ordering::Relaxed);
                }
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
                // A buffer overrun, a refused real-time priority or a reroute
                // to the new default device leave the stream running; only
                // the other errors end it.
                use cpal::ErrorKind as K;
                if matches!(e.kind(), K::Xrun | K::RealtimeDenied | K::DeviceChanged) {
                    log::warn!("microphone stream glitch: {e}");
                    return;
                }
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
        let g = FIRST_AUDIO_MS;
        assert!(is_dead(true, 1_000, 1_010, g));
        assert!(!is_dead(false, 1_000, 1_000 + STALL_MS, g));
        assert!(is_dead(false, 1_000, 1_001 + STALL_MS, g));
        // No audio yet: a fresh stream gets a grace period.
        assert!(!is_dead(false, 0, g, g));
        assert!(is_dead(false, 0, g + 1, g));
        // A slow device's longer grace keeps its stream alive meanwhile.
        assert!(!is_dead(false, 0, 6_000, 8_000));
    }

    #[test]
    fn slow_first_audio_lengthens_the_wait_up_to_a_cap() {
        // A Bluetooth mic that took 3 s gets 6 s next time; a fast mic keeps the floor.
        assert_eq!(next_grace(FIRST_AUDIO_MS, Some(3_000)), 6_000);
        assert_eq!(next_grace(6_000, Some(50)), FIRST_AUDIO_MS);
        // No audio in time: wait twice as long, so reopening backs off.
        assert_eq!(next_grace(FIRST_AUDIO_MS, None), 2 * FIRST_AUDIO_MS);
        assert_eq!(next_grace(MAX_FIRST_AUDIO_MS, None), MAX_FIRST_AUDIO_MS);
        assert_eq!(next_grace(FIRST_AUDIO_MS, Some(60_000)), MAX_FIRST_AUDIO_MS);
    }

    #[test]
    fn warm_stream_reopens_after_a_system_event() {
        assert!(can_reuse(true, "Mic", 3, "Mic", 3));
        // Opened before sleep, wake, unlock or a session switch.
        assert!(!can_reuse(true, "Mic", 2, "Mic", 3));
        assert!(!can_reuse(true, "Mic", 3, "Headset", 3));
        assert!(!can_reuse(false, "Mic", 3, "Mic", 3));
        assert!(invalidates_stream(SystemEvent::Wake));
        assert!(!invalidates_stream(SystemEvent::Lock));
    }

    #[test]
    fn no_device_is_its_own_health() {
        let e = anyhow::Error::new(NoDevice).context("opening");
        assert_eq!(MicHealth::from_error(&e), MicHealth::NoDevice);
        let e = anyhow!("device busy");
        assert_eq!(MicHealth::from_error(&e), MicHealth::Failed("device busy".into()));
    }
}
