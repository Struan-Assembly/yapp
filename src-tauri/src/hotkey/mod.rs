//! Global hotkey listener. Each platform feeds raw key transitions into a
//! [`Matcher`], which turns them into press, release and cancel events for the
//! configured shortcut. Supports modifier-only shortcuts such as Right Option.
//!
//! The operating system can drop the listener without telling Yapp (Windows
//! removes a slow keyboard hook, macOS disables a slow event tap or loses it
//! with the Accessibility permission). Each platform watches for that and
//! reinstalls it, reporting a [`Health`] the controller can show.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

use crate::system_events::{self, SystemEvent};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed,
    Released,
    /// Another key was pressed during a modifier-only shortcut, so the user
    /// is typing rather than dictating, or Esc was pressed while recording.
    Cancelled,
}

pub type Handler = Arc<dyn Fn(HotkeyEvent) + Send + Sync>;

/// Whether the shortcut can be heard right now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "reason", rename_all = "lowercase")]
pub enum Health {
    Working,
    /// The listener is being installed or reinstalled.
    Reinstalling,
    /// The listener could not be installed, with a reason for the user.
    Failed(String),
}

/// What a platform listener just did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Reinstalling,
    Installed,
    Failed(String),
}

impl Health {
    pub fn next(&self, step: &Step) -> Health {
        match (self, step) {
            (_, Step::Installed) => Health::Working,
            (_, Step::Failed(reason)) => Health::Failed(reason.clone()),
            // Retries after a failure keep the failure on show until one
            // works, so the state doesn't flicker on every attempt.
            (Health::Failed(reason), Step::Reinstalling) => Health::Failed(reason.clone()),
            (_, Step::Reinstalling) => Health::Reinstalling,
        }
    }
}

pub type HealthHandler = Arc<dyn Fn(Health) + Send + Sync>;

/// The listener's health, shared by the platform code that reports steps.
pub struct Status {
    health: Mutex<Health>,
    on_change: HealthHandler,
}

impl Status {
    fn new(on_change: HealthHandler) -> Self {
        Self { health: Mutex::new(Health::Reinstalling), on_change }
    }

    pub fn report(&self, step: Step) {
        let changed = {
            let mut health = self.health.lock().unwrap();
            let next = health.next(&step);
            if next == *health {
                None
            } else {
                *health = next.clone();
                Some(next)
            }
        };
        if let Some(h) = changed {
            log::info!("shortcut health: {h:?}");
            (self.on_change)(h);
        }
    }
}

/// Delays between retries after the listener fails to install: doubling
/// from one second, capped at a minute.
#[derive(Default)]
pub struct Backoff {
    failures: u32,
}

impl Backoff {
    const FIRST: Duration = Duration::from_secs(1);
    const MAX: Duration = Duration::from_secs(60);

    /// Records a failure and returns how long to wait before the next try.
    pub fn failed(&mut self) -> Duration {
        let delay = Self::FIRST.saturating_mul(1 << self.failures.min(16)).min(Self::MAX);
        self.failures = self.failures.saturating_add(1);
        delay
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }
}

const MODIFIERS: [&str; 8] = [
    "ShiftLeft",
    "ShiftRight",
    "ControlLeft",
    "ControlRight",
    "AltLeft",
    "AltRight",
    "MetaLeft",
    "MetaRight",
];

/// Discards a recording in progress, whatever the shortcut and mode.
const CANCEL_KEY: &str = "Escape";

fn is_modifier(key: &str) -> bool {
    MODIFIERS.contains(&key)
}

/// Asks the system whether a key is physically down right now. `None` when
/// the platform can't tell.
pub type Probe = fn(&str) -> Option<bool>;

/// Tracks held keys and decides when the shortcut fires.
pub struct Matcher {
    combo: Vec<String>,
    down: HashSet<String>,
    active: bool,
    paused: bool,
    /// A recording is in progress, so Esc cancels it. Set by the controller.
    recording: bool,
    /// Esc cancelled a recording and is still held: its repeats and release
    /// are swallowed too, so the focused app sees none of it.
    cancel_held: bool,
    handler: Handler,
    probe: Probe,
}

impl Matcher {
    fn new(handler: Handler, probe: Probe) -> Self {
        Self {
            combo: Vec::new(),
            down: HashSet::new(),
            active: false,
            paused: false,
            recording: false,
            cancel_held: false,
            handler,
            probe,
        }
    }

    /// Feeds one key transition. Returns true when the event should be
    /// swallowed so it doesn't reach the focused app.
    pub fn on_key(&mut self, key: &str, pressed: bool) -> bool {
        let already_down = self.down.contains(key);
        if pressed {
            self.down.insert(key.to_string());
        } else {
            self.down.remove(key);
        }
        if self.paused || self.combo.is_empty() {
            return false;
        }
        let in_combo = self.combo.iter().any(|k| k == key);

        if key == CANCEL_KEY && !in_combo {
            if self.cancel_held {
                self.cancel_held = pressed;
                return true;
            }
            if pressed && self.recording {
                self.recording = false;
                self.active = false;
                self.cancel_held = true;
                (self.handler)(HotkeyEvent::Cancelled);
                return true;
            }
        }

        if self.active {
            if !pressed && in_combo {
                self.active = false;
                (self.handler)(HotkeyEvent::Released);
                return !is_modifier(key);
            }
            if pressed && !in_combo && self.combo.iter().all(|k| is_modifier(k)) {
                self.active = false;
                (self.handler)(HotkeyEvent::Cancelled);
                return false;
            }
            // Key repeat of a non-modifier combo key.
            return pressed && in_combo && !is_modifier(key);
        }

        if pressed && in_combo && !already_down {
            // Key releases can go missing, for example when Win+L or
            // Ctrl+Alt+Del hands the keyboard to the lock screen. A key left
            // in `down` would block the shortcut until restart, so drop any
            // the system says are no longer held.
            let probe = self.probe;
            self.down.retain(|k| k == key || probe(k) != Some(false));
        }
        if pressed && in_combo && !already_down && self.combo.iter().all(|k| self.down.contains(k)) {
            // Only fire when no unrelated keys are held, so Ctrl+Shift+Space
            // doesn't trigger a Ctrl+Space shortcut.
            if self.down.len() == self.combo.len() {
                self.active = true;
                (self.handler)(HotkeyEvent::Pressed);
                return !is_modifier(key);
            }
        }
        false
    }

    /// Forgets every held key and ends a press in progress without firing
    /// events. For when the user leaves the session: lock, sleep or a user
    /// switch hand the keyboard elsewhere, and the releases never arrive.
    pub fn reset(&mut self) {
        self.down.clear();
        self.active = false;
        self.cancel_held = false;
    }
}

/// Handle to the running listener.
#[derive(Clone)]
pub struct Hotkey {
    matcher: Arc<Mutex<Matcher>>,
}

impl Hotkey {
    /// Starts the platform listener on its own thread. `on_health` is called
    /// whenever the listener's health changes.
    pub fn start(handler: Handler, on_health: HealthHandler) -> Self {
        #[cfg(target_os = "macos")]
        let probe: Probe = macos::is_down;
        #[cfg(windows)]
        let probe: Probe = windows::is_down;
        #[cfg(not(any(target_os = "macos", windows)))]
        let probe: Probe = |_| None;
        let matcher = Arc::new(Mutex::new(Matcher::new(handler, probe)));
        let status = Arc::new(Status::new(on_health));
        let feed = Feed(matcher.clone());
        {
            let matcher = matcher.clone();
            system_events::subscribe(move |event: SystemEvent| {
                // Keys pressed on the lock screen or in another session are
                // never seen here, so start clean both ways.
                if let Ok(mut m) = matcher.lock() {
                    m.reset();
                }
                #[cfg(target_os = "macos")]
                macos::on_system_event(event);
                #[cfg(windows)]
                windows::on_system_event(event);
                #[cfg(not(any(target_os = "macos", windows)))]
                let _ = event;
            });
        }
        #[cfg(target_os = "macos")]
        macos::spawn(feed, status.clone());
        #[cfg(windows)]
        windows::spawn(feed, status.clone());
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = feed;
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = status;
        Self { matcher }
    }

    pub fn set_shortcut(&self, combo: Vec<String>) {
        if let Ok(mut m) = self.matcher.lock() {
            m.combo = combo;
            m.active = false;
        }
    }

    /// Tells the listener whether a recording is in progress, so Esc cancels
    /// it. Esc reaches the focused app at all other times.
    pub fn set_recording(&self, recording: bool) {
        if let Ok(mut m) = self.matcher.lock() {
            m.recording = recording;
        }
    }

    /// Ignores the shortcut while the settings window records a new one.
    pub fn set_paused(&self, paused: bool) {
        if let Ok(mut m) = self.matcher.lock() {
            m.paused = paused;
            m.active = false;
        }
    }
}

/// What platform listeners feed key transitions into.
#[derive(Clone)]
pub struct Feed(Arc<Mutex<Matcher>>);

impl Feed {
    /// Feeds one key transition (key code name, pressed). Returns true when
    /// the event should be swallowed.
    pub fn key(&self, key: &str, pressed: bool) -> bool {
        self.0.lock().map(|mut m| m.on_key(key, pressed)).unwrap_or(false)
    }

    /// Like [`Feed::key`], but returns None instead of waiting when the
    /// matcher is busy on another thread.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn try_key(&self, key: &str, pressed: bool) -> Option<bool> {
        self.0.try_lock().ok().map(|mut m| m.on_key(key, pressed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matcher(combo: &[&str]) -> (Matcher, Arc<Mutex<Vec<HotkeyEvent>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let mut m = Matcher::new(Arc::new(move |e| l.lock().unwrap().push(e)), |_| None);
        m.combo = combo.iter().map(|s| s.to_string()).collect();
        (m, log)
    }

    #[test]
    fn modifier_only_press_release() {
        let (mut m, log) = matcher(&["AltRight"]);
        assert!(!m.on_key("AltRight", true));
        assert!(!m.on_key("AltRight", false));
        assert_eq!(*log.lock().unwrap(), vec![HotkeyEvent::Pressed, HotkeyEvent::Released]);
    }

    #[test]
    fn modifier_only_cancels_when_typing() {
        let (mut m, log) = matcher(&["AltRight"]);
        m.on_key("AltRight", true);
        m.on_key("KeyE", true);
        m.on_key("KeyE", false);
        m.on_key("AltRight", false);
        assert_eq!(*log.lock().unwrap(), vec![HotkeyEvent::Pressed, HotkeyEvent::Cancelled]);
    }

    #[test]
    fn combo_swallows_main_key_and_needs_exact_modifiers() {
        let (mut m, log) = matcher(&["ControlLeft", "Space"]);
        m.on_key("ShiftLeft", true);
        m.on_key("ControlLeft", true);
        assert!(!m.on_key("Space", true));
        m.on_key("Space", false);
        m.on_key("ShiftLeft", false);
        assert!(log.lock().unwrap().is_empty());

        assert!(m.on_key("Space", true));
        assert!(m.on_key("Space", true)); // repeat stays swallowed
        assert!(m.on_key("Space", false));
        assert_eq!(*log.lock().unwrap(), vec![HotkeyEvent::Pressed, HotkeyEvent::Released]);
    }

    #[test]
    fn stale_keys_are_dropped_when_the_system_says_they_are_up() {
        let (mut m, log) = matcher(&["ControlRight"]);
        // Win+L: the releases never arrive.
        m.on_key("MetaLeft", true);
        m.on_key("KeyL", true);
        m.on_key("ControlRight", true);
        m.on_key("ControlRight", false);
        assert!(log.lock().unwrap().is_empty());

        m.probe = |k| Some(k == "ControlRight");
        m.on_key("ControlRight", true);
        m.on_key("ControlRight", false);
        assert_eq!(*log.lock().unwrap(), vec![HotkeyEvent::Pressed, HotkeyEvent::Released]);
    }

    #[test]
    fn held_keys_still_block_when_the_system_agrees() {
        let (mut m, log) = matcher(&["ControlRight"]);
        m.probe = |_| Some(true);
        m.on_key("ShiftLeft", true);
        m.on_key("ControlRight", true);
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn reset_drops_held_keys_the_system_cannot_vouch_for() {
        let (mut m, log) = matcher(&["ControlRight"]);
        // Held when the session locked; the probe can't tell (None).
        m.on_key("ShiftLeft", true);
        m.on_key("ControlRight", true);
        m.reset();
        m.on_key("ControlRight", true);
        m.on_key("ControlRight", false);
        assert_eq!(*log.lock().unwrap(), vec![HotkeyEvent::Pressed, HotkeyEvent::Released]);
    }

    #[test]
    fn reset_ends_a_press_in_progress() {
        let (mut m, log) = matcher(&["ControlLeft", "Space"]);
        m.on_key("ControlLeft", true);
        m.on_key("Space", true);
        m.reset();
        // The next press starts a new dictation instead of reading as a repeat.
        m.on_key("ControlLeft", true);
        m.on_key("Space", true);
        assert_eq!(*log.lock().unwrap(), vec![HotkeyEvent::Pressed, HotkeyEvent::Pressed]);
    }

    #[test]
    fn health_keeps_a_failure_on_show_while_retrying() {
        let failed = Health::Failed("no hook".into());
        assert_eq!(failed.next(&Step::Reinstalling), failed);
        assert_eq!(failed.next(&Step::Installed), Health::Working);
        assert_eq!(Health::Working.next(&Step::Reinstalling), Health::Reinstalling);
        assert_eq!(Health::Reinstalling.next(&Step::Failed("x".into())), Health::Failed("x".into()));
    }

    #[test]
    fn backoff_doubles_up_to_a_minute_and_resets() {
        let mut b = Backoff::default();
        let delays: Vec<u64> = (0..8).map(|_| b.failed().as_secs()).collect();
        assert_eq!(delays, vec![1, 2, 4, 8, 16, 32, 60, 60]);
        b.reset();
        assert_eq!(b.failed().as_secs(), 1);
    }

    #[test]
    fn esc_cancels_a_toggle_recording_with_a_single_key_shortcut() {
        let (mut m, log) = matcher(&["F5"]);
        // Toggle: press and release F5 start the recording; the key is up.
        assert!(m.on_key("F5", true));
        assert!(m.on_key("F5", false));
        m.recording = true;
        assert!(m.on_key("Escape", true));
        assert!(m.on_key("Escape", true)); // repeat
        assert!(m.on_key("Escape", false));
        assert_eq!(*log.lock().unwrap(), vec![HotkeyEvent::Pressed, HotkeyEvent::Released, HotkeyEvent::Cancelled]);
    }

    #[test]
    fn esc_passes_through_when_not_recording() {
        let (mut m, log) = matcher(&["F5"]);
        assert!(!m.on_key("Escape", true));
        assert!(!m.on_key("Escape", false));
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn paused_ignores_shortcut() {
        let (mut m, log) = matcher(&["AltRight"]);
        m.paused = true;
        m.on_key("AltRight", true);
        m.on_key("AltRight", false);
        assert!(log.lock().unwrap().is_empty());
    }
}
