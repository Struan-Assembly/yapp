//! Global hotkey listener. Each platform feeds raw key transitions into a
//! [`Matcher`], which turns them into press, release and cancel events for the
//! configured shortcut. Supports modifier-only shortcuts such as Right Option.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed,
    Released,
    /// Another key was pressed during a modifier-only shortcut, so the user
    /// is typing rather than dictating.
    Cancelled,
}

pub type Handler = Arc<dyn Fn(HotkeyEvent) + Send + Sync>;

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
    handler: Handler,
    probe: Probe,
}

impl Matcher {
    fn new(handler: Handler, probe: Probe) -> Self {
        Self { combo: Vec::new(), down: HashSet::new(), active: false, paused: false, handler, probe }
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
}

/// Handle to the running listener.
#[derive(Clone)]
pub struct Hotkey {
    matcher: Arc<Mutex<Matcher>>,
}

impl Hotkey {
    /// Starts the platform listener on its own thread.
    pub fn start(handler: Handler) -> Self {
        #[cfg(target_os = "macos")]
        let probe: Probe = macos::is_down;
        #[cfg(windows)]
        let probe: Probe = windows::is_down;
        #[cfg(not(any(target_os = "macos", windows)))]
        let probe: Probe = |_| None;
        let matcher = Arc::new(Mutex::new(Matcher::new(handler, probe)));
        let feed = {
            let matcher = matcher.clone();
            Arc::new(move |key: &str, pressed: bool| -> bool {
                matcher.lock().map(|mut m| m.on_key(key, pressed)).unwrap_or(false)
            })
        };
        #[cfg(target_os = "macos")]
        macos::spawn(feed);
        #[cfg(windows)]
        windows::spawn(feed);
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = feed;
        Self { matcher }
    }

    pub fn set_shortcut(&self, combo: Vec<String>) {
        if let Ok(mut m) = self.matcher.lock() {
            m.combo = combo;
            m.active = false;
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

/// Signature for platform listeners: (key code name, pressed) -> swallow.
pub type Feed = Arc<dyn Fn(&str, bool) -> bool + Send + Sync>;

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
    fn paused_ignores_shortcut() {
        let (mut m, log) = matcher(&["AltRight"]);
        m.paused = true;
        m.on_key("AltRight", true);
        m.on_key("AltRight", false);
        assert!(log.lock().unwrap().is_empty());
    }
}
