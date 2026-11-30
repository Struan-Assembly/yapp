//! Puts text into the active app: copy to the clipboard, send the system paste
//! shortcut, press the key the dictation ends with, then restore what was on
//! the clipboard before.

use std::time::{Duration, Instant};

use tauri::AppHandle;
use tauri_plugin_clipboard_manager::ClipboardExt;
use yapp_core::cleanup::KeyAction;

use crate::clipboard::{change_token, mark_ours, should_restore, Saved};
use crate::settings::Output;

/// Pause between writing the clipboard and sending the paste shortcut. On
/// Windows, clipboard history and clipboard managers open the clipboard as soon
/// as it changes, and a paste that arrives while they hold it can fail. macOS
/// pasteboard writes are complete when the call returns and readers never lock
/// it, so the paste goes out at once.
#[cfg(windows)]
const PASTE_WAIT: Duration = Duration::from_millis(60);
#[cfg(not(windows))]
const PASTE_WAIT: Duration = Duration::ZERO;

/// Pause between the paste shortcut and the key that follows it, so an app
/// that reads the clipboard late has the text in place before Enter or Tab.
/// In Windows Terminal the whole line arrived before Enter even with no pause;
/// the pause is a margin for slower apps, which were not measured. Nothing was
/// measured on macOS.
const KEY_WAIT: Duration = Duration::from_millis(100);

/// How long each part of delivering the text took.
#[derive(Default)]
pub struct Timings {
    /// Saving what was on the clipboard (Paste mode only).
    pub save: Duration,
    pub write: Duration,
    /// Pause between writing the clipboard and sending the paste shortcut.
    pub wait: Duration,
    pub key: Duration,
    /// The pause and the key after the paste, when the dictation ends in one.
    pub press: Duration,
}

impl std::fmt::Display for Timings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use yapp_core::pipeline::ms;
        write!(
            f,
            "save {}, write {}, wait {}, key {}, press {}",
            ms(self.save),
            ms(self.write),
            ms(self.wait),
            ms(self.key),
            ms(self.press)
        )
    }
}

/// Copies or pastes `text`. `then` is pressed after a paste, never after a copy.
pub fn deliver(
    app: &AppHandle,
    text: &str,
    output: Output,
    then: Option<KeyAction>,
    t: &mut Timings,
) -> anyhow::Result<()> {
    let clipboard = app.clipboard();
    match output {
        Output::Copy => {
            let clock = Instant::now();
            clipboard.write_text(text)?;
            mark_ours();
            t.write = clock.elapsed();
        }
        Output::Paste => {
            let clock = Instant::now();
            let previous = Saved::capture();
            t.save = clock.elapsed();
            let clock = Instant::now();
            clipboard.write_text(text)?;
            mark_ours();
            let written = change_token();
            t.write = clock.elapsed();
            let clock = Instant::now();
            std::thread::sleep(PASTE_WAIT);
            t.wait = clock.elapsed();
            let clock = Instant::now();
            send_paste_shortcut()?;
            t.key = clock.elapsed();
            // Give the target app time to read the clipboard before restoring.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(800));
                // Leave the clipboard alone if the copy failed or the user copied
                // something new meanwhile.
                if should_restore(previous.is_ok(), change_token() != written) {
                    previous.restore();
                    mark_ours();
                }
            });
            if let Some(key) = then {
                let clock = Instant::now();
                std::thread::sleep(KEY_WAIT);
                press(key)?;
                t.press = clock.elapsed();
            }
        }
    }
    Ok(())
}

/// Presses Enter or Tab in the active app, and logs which.
pub fn press(key: KeyAction) -> anyhow::Result<()> {
    send_key(key)?;
    log::info!("sent key: {key:?}");
    Ok(())
}

#[cfg(target_os = "macos")]
fn send_key(key: KeyAction) -> anyhow::Result<()> {
    use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

    let code: u16 = match key {
        KeyAction::Enter => 0x24,
        KeyAction::Tab => 0x30,
    };
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|_| anyhow::anyhow!("no event source"))?;
    let down = CGEvent::new_keyboard_event(source.clone(), code, true)
        .map_err(|_| anyhow::anyhow!("key event"))?;
    let up = CGEvent::new_keyboard_event(source, code, false).map_err(|_| anyhow::anyhow!("key event"))?;
    // No modifiers, so a key the user still holds does not turn Enter into a
    // different command.
    down.set_flags(CGEventFlags::CGEventFlagNull);
    up.set_flags(CGEventFlags::CGEventFlagNull);
    down.post(CGEventTapLocation::HID);
    up.post(CGEventTapLocation::HID);
    Ok(())
}

#[cfg(windows)]
fn send_key(key: KeyAction) -> anyhow::Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_RETURN, VK_TAB};
    let vk = match key {
        KeyAction::Enter => VK_RETURN,
        KeyAction::Tab => VK_TAB,
    };
    send_inputs(&[key_input(vk, false), key_input(vk, true)])
}

#[cfg(not(any(target_os = "macos", windows)))]
fn send_key(_key: KeyAction) -> anyhow::Result<()> {
    anyhow::bail!("key presses are not supported on this platform")
}

#[cfg(target_os = "macos")]
fn send_paste_shortcut() -> anyhow::Result<()> {
    use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

    const KEY_V: u16 = 0x09;
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|_| anyhow::anyhow!("no event source"))?;
    let down = CGEvent::new_keyboard_event(source.clone(), KEY_V, true)
        .map_err(|_| anyhow::anyhow!("key event"))?;
    let up = CGEvent::new_keyboard_event(source, KEY_V, false).map_err(|_| anyhow::anyhow!("key event"))?;
    down.set_flags(CGEventFlags::CGEventFlagCommand);
    up.set_flags(CGEventFlags::CGEventFlagCommand);
    down.post(CGEventTapLocation::HID);
    up.post(CGEventTapLocation::HID);
    Ok(())
}

#[cfg(windows)]
fn key_input(
    vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY,
    up: bool,
) -> windows::Win32::UI::Input::KeyboardAndMouse::INPUT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(windows)]
fn send_inputs(inputs: &[windows::Win32::UI::Input::KeyboardAndMouse::INPUT]) -> anyhow::Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        anyhow::bail!("Windows blocked the keystroke");
    }
    Ok(())
}

#[cfg(windows)]
fn send_paste_shortcut() -> anyhow::Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_CONTROL};
    let v = VIRTUAL_KEY(0x56);
    send_inputs(&[key_input(VK_CONTROL, false), key_input(v, false), key_input(v, true), key_input(VK_CONTROL, true)])
}

#[cfg(not(any(target_os = "macos", windows)))]
fn send_paste_shortcut() -> anyhow::Result<()> {
    anyhow::bail!("paste is not supported on this platform")
}
