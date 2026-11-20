//! macOS listener: a Quartz event tap on keyboard events. Needs Accessibility
//! permission. Retries until the permission is granted.
//!
//! macOS disables a tap whose callback is slow and stops delivering to it
//! when Accessibility is revoked. The callback re-enables it on the disable
//! events, and a checker asks CGEventTapIsEnabled on wake, unlock, session
//! activate and every few seconds: a disabled tap is re-enabled, or recreated
//! when it won't come back. With Accessibility off, the health reads failed
//! with that reason and the tap waits for the permission.

use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::mach_port::CFMachPortRef;
use core_foundation::runloop::{kCFRunLoopCommonModes, CFRunLoop, CFRunLoopRef, CFRunLoopStop};
use core_graphics::event::{
    CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType,
    CallbackResult, EventField,
};

use super::{Backoff, Feed, Status, Step};
use crate::permissions;
use crate::system_events::SystemEvent;

extern "C" {
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventTapIsEnabled(tap: CFMachPortRef) -> bool;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
}

/// kCGEventSourceStateHIDSystemState: the hardware's view of the keyboard.
const HID_SYSTEM_STATE: i32 = 1;

/// How often the checker looks at the tap when nothing else asks it to.
const CHECK_EVERY: Duration = Duration::from_secs(5);
/// How often tap creation retries while Accessibility is off.
const PERMISSION_POLL: Duration = Duration::from_secs(2);

const NO_PERMISSION: &str = "Accessibility permission is off. Allow Yapp in System Settings.";

/// Whether the key is physically held now.
pub fn is_down(name: &str) -> Option<bool> {
    let code = (0u16..=0x7F).find(|&c| key_name(c) == Some(name))?;
    Some(unsafe { CGEventSourceKeyState(HID_SYSTEM_STATE, code) })
}

/// The live tap's mach port and the run loop it runs on, as addresses. Both
/// are cleared under the lock before the tap is released, so the checker
/// never uses a freed port.
#[derive(Default)]
struct Live {
    port: usize,
    run_loop: usize,
}

static LIVE: Mutex<Live> = Mutex::new(Live { port: 0, run_loop: 0 });
static STATUS: OnceLock<Arc<Status>> = OnceLock::new();
static CHECKS: OnceLock<Mutex<Sender<&'static str>>> = OnceLock::new();

fn report(step: Step) {
    if let Some(s) = STATUS.get() {
        s.report(step);
    }
}

pub fn spawn(feed: Feed, status: Arc<Status>) {
    let _ = STATUS.set(status);
    std::thread::Builder::new()
        .name("yapp-hotkey".into())
        .spawn(move || {
            let mut backoff = Backoff::default();
            loop {
                let reason = if permissions::accessibility_granted() {
                    let started = Instant::now();
                    match run_tap(feed.clone()) {
                        Ok(()) => {
                            log::info!("event tap stopped; recreating");
                            report(Step::Reinstalling);
                            // A tap that dies at once must not spin the loop.
                            if started.elapsed() < Duration::from_secs(1) {
                                std::thread::sleep(backoff.failed());
                            } else {
                                backoff.reset();
                            }
                            continue;
                        }
                        Err(reason) => reason,
                    }
                } else {
                    NO_PERMISSION
                };
                report(Step::Failed(reason.into()));
                // Tap creation fails until Accessibility is granted; check
                // again soon so a grant takes effect quickly.
                let delay = if reason == NO_PERMISSION { PERMISSION_POLL } else { backoff.failed() };
                if reason != NO_PERMISSION {
                    log::error!("{reason}; retrying in {}s", delay.as_secs());
                }
                std::thread::sleep(delay);
            }
        })
        .expect("spawn hotkey thread");

    let (tx, rx) = channel::<&'static str>();
    let _ = CHECKS.set(Mutex::new(tx));
    std::thread::Builder::new()
        .name("yapp-hotkey-check".into())
        .spawn(move || loop {
            let trigger = match rx.recv_timeout(CHECK_EVERY) {
                Ok(trigger) => trigger,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => "idle check",
                Err(_) => return,
            };
            check(trigger);
        })
        .expect("spawn hotkey check thread");

    // Debug builds can disable the tap on purpose, the way macOS does after a
    // timeout, to prove the checker notices.
    #[cfg(debug_assertions)]
    if std::env::args().any(|a| a == "--debug-disable-tap") {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(10));
            let live = LIVE.lock().unwrap();
            if live.port != 0 {
                unsafe { CGEventTapEnable(live.port as CFMachPortRef, false) };
                log::warn!("debug: event tap disabled on purpose (--debug-disable-tap)");
            }
        });
    }
}

/// Checks the tap when the user comes back to the session.
pub fn on_system_event(event: SystemEvent) {
    let trigger = match event {
        SystemEvent::Wake => "wake from sleep",
        SystemEvent::Unlock => "unlock",
        SystemEvent::SessionActive => "session switched back",
        _ => return,
    };
    if let Some(tx) = CHECKS.get() {
        let _ = tx.lock().unwrap().send(trigger);
    }
}

/// Re-enables a disabled tap, or stops its run loop so the tap thread makes
/// a new one.
fn check(trigger: &str) {
    let live = LIVE.lock().unwrap();
    if live.port == 0 {
        // No tap: the tap thread is already retrying and reporting why.
        return;
    }
    let port = live.port as CFMachPortRef;
    if !permissions::accessibility_granted() {
        // A tap can still read as enabled after the permission is revoked,
        // but it hears nothing. Drop it and wait for the permission.
        log::warn!("event tap unusable ({trigger}): Accessibility permission was revoked");
        report(Step::Failed(NO_PERMISSION.into()));
        unsafe { CFRunLoopStop(live.run_loop as CFRunLoopRef) };
        return;
    }
    if unsafe { CGEventTapIsEnabled(port) } {
        if trigger != "idle check" {
            log::info!("event tap checked ({trigger}): enabled");
        }
        return;
    }
    report(Step::Reinstalling);
    unsafe { CGEventTapEnable(port, true) };
    if unsafe { CGEventTapIsEnabled(port) } {
        log::info!("event tap was disabled; re-enabled ({trigger})");
        report(Step::Installed);
    } else {
        log::warn!("event tap was disabled and won't re-enable ({trigger}); recreating");
        unsafe { CFRunLoopStop(live.run_loop as CFRunLoopRef) };
    }
}

/// Runs one tap until its run loop stops. Err when the tap can't be made.
fn run_tap(feed: Feed) -> Result<(), &'static str> {
    let own_pid = std::process::id() as i64;
    let tap = CGEventTap::new(
        CGEventTapLocation::HID,
        CGEventTapPlacement::HeadInsertEventTap,
        CGEventTapOptions::Default,
        vec![CGEventType::KeyDown, CGEventType::KeyUp, CGEventType::FlagsChanged],
        move |_proxy, etype, event| {
            match etype {
                CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
                    let port = LIVE.lock().unwrap().port;
                    if port != 0 {
                        unsafe { CGEventTapEnable(port as CFMachPortRef, true) };
                        log::warn!("event tap disabled by the system ({etype:?}); re-enabled");
                    }
                    return CallbackResult::Keep;
                }
                _ => {}
            }
            // Ignore keystrokes Yapp posts itself (the paste shortcut).
            if event.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID) == own_pid {
                return CallbackResult::Keep;
            }
            let code = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
            let Some(name) = key_name(code) else {
                return CallbackResult::Keep;
            };
            let pressed = match etype {
                CGEventType::KeyDown => true,
                CGEventType::KeyUp => false,
                CGEventType::FlagsChanged => match modifier_mask(code) {
                    Some(mask) => event.get_flags().bits() & mask != 0,
                    None => return CallbackResult::Keep,
                },
                _ => return CallbackResult::Keep,
            };
            if feed.key(name, pressed) {
                CallbackResult::Drop
            } else {
                CallbackResult::Keep
            }
        },
    );
    let Ok(tap) = tap else {
        return Err("Couldn't create the keyboard event tap");
    };
    let Ok(source) = tap.mach_port().create_runloop_source(0) else {
        return Err("Couldn't attach the keyboard event tap");
    };
    let run_loop = CFRunLoop::get_current();
    run_loop.add_source(&source, unsafe { kCFRunLoopCommonModes });
    tap.enable();
    *LIVE.lock().unwrap() = Live {
        port: tap.mach_port().as_concrete_TypeRef() as usize,
        run_loop: run_loop.as_concrete_TypeRef() as usize,
    };
    log::info!("event tap installed");
    report(Step::Installed);
    CFRunLoop::run_current();
    *LIVE.lock().unwrap() = Live::default();
    run_loop.remove_source(&source, unsafe { kCFRunLoopCommonModes });
    Ok(())
}

/// Device-specific modifier bits in CGEventFlags (from IOKit's NX_DEVICE* masks).
fn modifier_mask(code: u16) -> Option<u64> {
    Some(match code {
        0x3B => 0x0000_0001, // ControlLeft
        0x38 => 0x0000_0002, // ShiftLeft
        0x3C => 0x0000_0004, // ShiftRight
        0x37 => 0x0000_0008, // MetaLeft
        0x36 => 0x0000_0010, // MetaRight
        0x3A => 0x0000_0020, // AltLeft
        0x3D => 0x0000_0040, // AltRight
        0x3E => 0x0000_2000, // ControlRight
        _ => return None,
    })
}

/// macOS virtual key code to `KeyboardEvent.code` name.
pub fn key_name(code: u16) -> Option<&'static str> {
    Some(match code {
        0x00 => "KeyA",
        0x01 => "KeyS",
        0x02 => "KeyD",
        0x03 => "KeyF",
        0x04 => "KeyH",
        0x05 => "KeyG",
        0x06 => "KeyZ",
        0x07 => "KeyX",
        0x08 => "KeyC",
        0x09 => "KeyV",
        0x0B => "KeyB",
        0x0C => "KeyQ",
        0x0D => "KeyW",
        0x0E => "KeyE",
        0x0F => "KeyR",
        0x10 => "KeyY",
        0x11 => "KeyT",
        0x12 => "Digit1",
        0x13 => "Digit2",
        0x14 => "Digit3",
        0x15 => "Digit4",
        0x16 => "Digit6",
        0x17 => "Digit5",
        0x18 => "Equal",
        0x19 => "Digit9",
        0x1A => "Digit7",
        0x1B => "Minus",
        0x1C => "Digit8",
        0x1D => "Digit0",
        0x1E => "BracketRight",
        0x1F => "KeyO",
        0x20 => "KeyU",
        0x21 => "BracketLeft",
        0x22 => "KeyI",
        0x23 => "KeyP",
        0x24 => "Enter",
        0x25 => "KeyL",
        0x26 => "KeyJ",
        0x27 => "Quote",
        0x28 => "KeyK",
        0x29 => "Semicolon",
        0x2A => "Backslash",
        0x2B => "Comma",
        0x2C => "Slash",
        0x2D => "KeyN",
        0x2E => "KeyM",
        0x2F => "Period",
        0x30 => "Tab",
        0x31 => "Space",
        0x32 => "Backquote",
        0x33 => "Backspace",
        0x35 => "Escape",
        0x36 => "MetaRight",
        0x37 => "MetaLeft",
        0x38 => "ShiftLeft",
        0x3A => "AltLeft",
        0x3B => "ControlLeft",
        0x3C => "ShiftRight",
        0x3D => "AltRight",
        0x3E => "ControlRight",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x63 => "F3",
        0x64 => "F8",
        0x65 => "F9",
        0x67 => "F11",
        0x69 => "F13",
        0x6A => "F16",
        0x6B => "F14",
        0x6D => "F10",
        0x6F => "F12",
        0x71 => "F15",
        0x40 => "F17",
        0x4F => "F18",
        0x50 => "F19",
        0x5A => "F20",
        0x73 => "Home",
        0x74 => "PageUp",
        0x75 => "Delete",
        0x76 => "F4",
        0x77 => "End",
        0x78 => "F2",
        0x79 => "PageDown",
        0x7A => "F1",
        0x7B => "ArrowLeft",
        0x7C => "ArrowRight",
        0x7D => "ArrowDown",
        0x7E => "ArrowUp",
        _ => return None,
    })
}
