//! One plain sentence for whatever stops dictation from working, built from
//! the shortcut, the microphone, macOS Accessibility and the speech model.

use std::time::Duration;

use serde::Serialize;

use crate::hotkey::Health;
use crate::recorder::MicHealth;

/// How long the shortcut or the microphone must stay unhealthy before it is
/// shown. Wake from sleep, a lock or a Bluetooth switch reinstalls the
/// listener or reopens the mic and normally recovers on its own; the mic is
/// polled every 2 s, so 5 s means two polls agree. Chosen, not measured.
pub const SHOW_AFTER: Duration = Duration::from_secs(5);

/// A problem to show. `setup` marks the ones Settings' Get started card
/// already explains, so Home doesn't say it twice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub text: String,
    pub setup: bool,
}

impl Problem {
    fn new(text: &str, setup: bool) -> Option<Self> {
        Some(Self { text: text.into(), setup })
    }
}

/// What the sources say now, and for how long the shortcut and the mic have
/// been in their current state.
pub struct Inputs<'a> {
    pub model_installed: bool,
    pub accessibility_granted: bool,
    pub hotkey: &'a Health,
    pub hotkey_for: Duration,
    pub mic: &'a MicHealth,
    pub mic_for: Duration,
}

/// The microphone's problem, if it has one, whatever its age. A start that
/// just failed shows it at once.
pub fn mic_problem(mic: &MicHealth) -> Option<Problem> {
    match mic {
        MicHealth::NoDevice => Problem::new("No microphone found. Connect one.", false),
        MicHealth::Failed(_) => Problem::new("Microphone not working. Check your sound settings.", false),
        MicHealth::Working => None,
    }
}

/// The sentence to show, or None when dictation should work. Setup comes
/// first, since the shortcut and the mic can't be fixed before it.
pub fn find(i: &Inputs) -> Option<Problem> {
    if !i.model_installed {
        return Problem::new("Speech model missing. Open Settings to download it.", true);
    }
    if !i.accessibility_granted {
        return Problem::new("Accessibility is off. Open Settings to allow it.", true);
    }
    match i.hotkey {
        // Both keep retrying on their own.
        Health::Failed(_) => return Problem::new("Shortcut not working. Reconnecting.", false),
        Health::Reinstalling if i.hotkey_for >= SHOW_AFTER => {
            return Problem::new("Shortcut not working. Reconnecting.", false)
        }
        _ => {}
    }
    if i.mic_for >= SHOW_AFTER {
        return mic_problem(i.mic);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    fn ok<'a>() -> Inputs<'a> {
        Inputs {
            model_installed: true,
            accessibility_granted: true,
            hotkey: &Health::Working,
            hotkey_for: LONG,
            mic: &MicHealth::Working,
            mic_for: LONG,
        }
    }

    #[test]
    fn healthy_has_no_message() {
        assert_eq!(find(&ok()), None);
    }

    #[test]
    fn quick_recoveries_are_not_shown() {
        let i = Inputs { hotkey: &Health::Reinstalling, hotkey_for: Duration::from_secs(1), ..ok() };
        assert_eq!(find(&i), None);
        let i = Inputs { mic: &MicHealth::NoDevice, mic_for: Duration::from_secs(1), ..ok() };
        assert_eq!(find(&i), None);
    }

    #[test]
    fn lasting_problems_are_named() {
        let i = Inputs { hotkey: &Health::Reinstalling, ..ok() };
        assert_eq!(find(&i).unwrap().text, "Shortcut not working. Reconnecting.");
        let i = Inputs { mic: &MicHealth::NoDevice, ..ok() };
        assert_eq!(find(&i).unwrap().text, "No microphone found. Connect one.");
    }

    #[test]
    fn a_failed_shortcut_shows_at_once() {
        let failed = Health::Failed("x".into());
        let i = Inputs { hotkey: &failed, hotkey_for: Duration::ZERO, ..ok() };
        assert!(find(&i).unwrap().text.starts_with("Shortcut not working"));
    }

    #[test]
    fn setup_problems_win_over_the_shortcut_and_mic() {
        let failed = Health::Failed("x".into());
        let i = Inputs { model_installed: false, accessibility_granted: false, hotkey: &failed, ..ok() };
        assert!(find(&i).unwrap().text.starts_with("Speech model missing"));
        let i = Inputs { accessibility_granted: false, hotkey: &failed, mic: &MicHealth::NoDevice, ..ok() };
        assert!(find(&i).unwrap().text.starts_with("Accessibility"));
    }

    #[test]
    fn the_shortcut_wins_over_the_mic() {
        let i = Inputs { hotkey: &Health::Reinstalling, mic: &MicHealth::NoDevice, ..ok() };
        assert!(find(&i).unwrap().text.starts_with("Shortcut"));
    }
}

/// For pictures: the problem a debug build is told to show.
#[cfg(debug_assertions)]
pub fn forced(kind: &str) -> Option<Problem> {
    let (hotkey, mic) = match kind {
        "shortcut" => (Health::Reinstalling, MicHealth::Working),
        "mic" => (Health::Working, MicHealth::NoDevice),
        _ => (Health::Working, MicHealth::Working),
    };
    find(&Inputs {
        model_installed: kind != "model",
        accessibility_granted: kind != "accessibility",
        hotkey: &hotkey,
        hotkey_for: SHOW_AFTER,
        mic: &mic,
        mic_for: SHOW_AFTER,
    })
}
