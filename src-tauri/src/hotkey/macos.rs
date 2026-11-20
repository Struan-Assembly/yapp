//! macOS listener: a Quartz event tap on keyboard events. Needs Accessibility
//! permission. Retries until the permission is granted.

use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Duration;

use core_foundation::base::TCFType;
use core_foundation::mach_port::CFMachPortRef;
use core_foundation::runloop::{kCFRunLoopCommonModes, CFRunLoop};
use core_graphics::event::{
    CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType,
    CallbackResult, EventField,
};

use super::Feed;

extern "C" {
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
}

/// kCGEventSourceStateHIDSystemState: the hardware's view of the keyboard.
const HID_SYSTEM_STATE: i32 = 1;

/// Whether the key is physically held now.
pub fn is_down(name: &str) -> Option<bool> {
    let code = (0u16..=0x7F).find(|&c| key_name(c) == Some(name))?;
    Some(unsafe { CGEventSourceKeyState(HID_SYSTEM_STATE, code) })
}

/// The live tap, so the callback can re-enable it after a timeout.
static TAP_PORT: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

pub fn spawn(feed: Feed) {
    std::thread::Builder::new()
        .name("yapp-hotkey".into())
        .spawn(move || loop {
            run_tap(feed.clone());
            // Tap creation fails until Accessibility is granted.
            std::thread::sleep(Duration::from_secs(2));
        })
        .expect("spawn hotkey thread");
}

fn run_tap(feed: Feed) {
    let own_pid = std::process::id() as i64;
    let tap = CGEventTap::new(
        CGEventTapLocation::HID,
        CGEventTapPlacement::HeadInsertEventTap,
        CGEventTapOptions::Default,
        vec![CGEventType::KeyDown, CGEventType::KeyUp, CGEventType::FlagsChanged],
        move |_proxy, etype, event| {
            match etype {
                CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
                    let port = TAP_PORT.load(Ordering::SeqCst);
                    if !port.is_null() {
                        unsafe { CGEventTapEnable(port as CFMachPortRef, true) };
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
            if feed(name, pressed) {
                CallbackResult::Drop
            } else {
                CallbackResult::Keep
            }
        },
    );
    let Ok(tap) = tap else {
        return;
    };
    let Ok(source) = tap.mach_port().create_runloop_source(0) else {
        return;
    };
    TAP_PORT.store(tap.mach_port().as_concrete_TypeRef() as *mut _, Ordering::SeqCst);
    CFRunLoop::get_current().add_source(&source, unsafe { kCFRunLoopCommonModes });
    tap.enable();
    CFRunLoop::run_current();
    TAP_PORT.store(std::ptr::null_mut(), Ordering::SeqCst);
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
