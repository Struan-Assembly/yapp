//! Windows listener: a low-level keyboard hook on a thread with its own
//! message loop.
//!
//! Windows removes a low-level hook without telling the app when a callback
//! runs past LowLevelHooksTimeout, so `hook_proc` only decides whether to
//! swallow the key and never waits: when the matcher is busy, the key goes to
//! a worker thread and passes through. The hook is reinstalled on wake,
//! unlock and session switch, after a failed install (with backoff), and when
//! the watchdog sees it is gone.
//!
//! Watchdog evidence: every two seconds it asks GetAsyncKeyState whether any
//! key was pressed since the last check. Keys pressed while the hook saw no
//! callback at all, on two checks in a row, mean the hook is gone. That reads
//! the keyboard only, so mouse use never looks like a lost hook. After a
//! watchdog reinstall it waits for one hook callback before it can fire
//! again: a hook that hears nothing cannot time out, so a second reinstall
//! would only mean the keys go somewhere the hook can't follow.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, OnceLock};

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer,
    PostMessageW, RegisterClassW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK,
    HWND_MESSAGE, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, WH_KEYBOARD_LL, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WNDCLASSW,
};

use super::{Backoff, Feed, Status, Step};
use crate::system_events::SystemEvent;

static FEED: OnceLock<Feed> = OnceLock::new();
static STATUS: OnceLock<Arc<Status>> = OnceLock::new();
/// Keys waiting for the worker, in order.
static QUEUE: OnceLock<Sender<(&'static str, bool)>> = OnceLock::new();
/// How many keys the worker has not fed yet. While any wait, later keys
/// queue too so the matcher sees them in order.
static PENDING: AtomicUsize = AtomicUsize::new(0);
/// GetTickCount64 at the last hook callback of any kind.
static LAST_CALLBACK: AtomicU64 = AtomicU64::new(0);
/// The hook thread's message window, for requests from other threads.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Asks the hook thread to reinstall; wparam is a [`Trigger`].
const WM_REINSTALL: u32 = WM_APP + 1;
const TIMER_WATCHDOG: usize = 1;
const TIMER_RETRY: usize = 2;
/// Debug builds only: removes the hook without telling the watchdog.
#[cfg(debug_assertions)]
const WM_DEBUG_UNHOOK: u32 = WM_APP + 2;
const WATCHDOG_MS: u32 = 2000;
/// Checks in a row that must see keys without callbacks.
const WATCHDOG_MISSES: u32 = 2;

/// Why the hook is being installed. The order matches [`Trigger::ALL`].
#[derive(Clone, Copy, Debug)]
enum Trigger {
    Start,
    Wake,
    Unlock,
    SessionActive,
    Retry,
    Watchdog,
}

impl Trigger {
    const ALL: [Trigger; 6] =
        [Self::Start, Self::Wake, Self::Unlock, Self::SessionActive, Self::Retry, Self::Watchdog];

    fn label(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Wake => "wake from sleep",
            Self::Unlock => "unlock",
            Self::SessionActive => "session switched back",
            Self::Retry => "retry after failure",
            Self::Watchdog => "watchdog: keys pressed but the hook saw none",
        }
    }
}

/// State owned by the hook thread.
#[derive(Default)]
struct HookThread {
    hook: Option<HHOOK>,
    backoff: Backoff,
    /// Tick of the previous watchdog check.
    last_check: u64,
    misses: u32,
    /// False after a watchdog reinstall until the next hook callback.
    armed: bool,
}

thread_local! {
    static THREAD: RefCell<HookThread> = RefCell::new(HookThread::default());
    static HWND_CELL: Cell<HWND> = Cell::new(HWND::default());
}

pub fn spawn(feed: Feed, status: Arc<Status>) {
    if FEED.set(feed.clone()).is_err() {
        return;
    }
    let _ = STATUS.set(status);
    let (tx, rx) = channel::<(&'static str, bool)>();
    let _ = QUEUE.set(tx);
    std::thread::Builder::new()
        .name("yapp-hotkey-feed".into())
        .spawn(move || {
            for (key, pressed) in rx {
                // The hook already let this key through.
                feed.key(key, pressed);
                PENDING.fetch_sub(1, Ordering::SeqCst);
            }
        })
        .expect("spawn hotkey feed thread");
    std::thread::Builder::new()
        .name("yapp-hotkey".into())
        .spawn(|| unsafe {
            let Ok(module) = GetModuleHandleW(None) else { return };
            let class = w!("YappHotkey");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: module.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("Yapp hotkey"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(module.into()),
                None,
            ) {
                Ok(hwnd) => hwnd,
                Err(e) => {
                    log::error!("hotkey window failed: {e}");
                    report(Step::Failed(format!("Couldn't start the shortcut listener: {e}")));
                    return;
                }
            };
            HWND_CELL.set(hwnd);
            WINDOW.store(hwnd.0 as isize, Ordering::SeqCst);
            reinstall(Trigger::Start);
            let _ = SetTimer(Some(hwnd), TIMER_WATCHDOG, WATCHDOG_MS, None);
            #[cfg(debug_assertions)]
            if debug_unhook() {
                spawn_debug_unhook();
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        })
        .expect("spawn hotkey thread");
}

/// Reinstalls the hook when the user comes back to the session.
pub fn on_system_event(event: SystemEvent) {
    let trigger = match event {
        SystemEvent::Wake => Trigger::Wake,
        SystemEvent::Unlock => Trigger::Unlock,
        SystemEvent::SessionActive => Trigger::SessionActive,
        _ => return,
    };
    let hwnd = WINDOW.load(Ordering::SeqCst);
    if hwnd != 0 {
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_REINSTALL, WPARAM(trigger as usize), LPARAM(0)) };
    }
}

fn report(step: Step) {
    if let Some(s) = STATUS.get() {
        s.report(step);
    }
}

fn now() -> u64 {
    unsafe { GetTickCount64() }
}

unsafe fn reinstall(trigger: Trigger) {
    report(Step::Reinstalling);
    let hwnd = HWND_CELL.get();
    let _ = KillTimer(Some(hwnd), TIMER_RETRY);
    let old = THREAD.with_borrow_mut(|t| t.hook.take());
    if let Some(old) = old {
        // Fails harmlessly when Windows already removed it.
        let _ = UnhookWindowsHookEx(old);
    }
    let module = GetModuleHandleW(None).ok();
    match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), module.map(Into::into), 0) {
        Ok(hook) => {
            THREAD.with_borrow_mut(|t| {
                t.hook = Some(hook);
                t.backoff.reset();
                // The watchdog counts silence from here.
                t.last_check = now();
                t.misses = 0;
                t.armed = !matches!(trigger, Trigger::Watchdog);
            });
            log::info!("keyboard hook installed ({})", trigger.label());
            report(Step::Installed);
        }
        Err(e) => {
            let delay = THREAD.with_borrow_mut(|t| t.backoff.failed());
            log::error!("keyboard hook failed ({}): {e}; retrying in {}s", trigger.label(), delay.as_secs());
            report(Step::Failed(format!("Couldn't install the keyboard hook: {e}")));
            let _ = SetTimer(Some(hwnd), TIMER_RETRY, delay.as_millis() as u32, None);
        }
    }
}

/// Whether any key went down since the previous call.
fn keys_pressed_since_last_check() -> bool {
    let mut any = false;
    for vk in 0x08..=0xFE {
        // Read every key so each one's "pressed since" bit is cleared.
        if unsafe { GetAsyncKeyState(vk) } & 1 != 0 {
            any = true;
        }
    }
    any
}

unsafe fn watchdog() {
    let tick = now();
    let pressed = keys_pressed_since_last_check();
    let last_callback = LAST_CALLBACK.load(Ordering::SeqCst);
    #[cfg(debug_assertions)]
    if debug_unhook() {
        let callback = last_callback >= THREAD.with_borrow(|t| t.last_check);
        log::info!("debug: watchdog check: keys pressed {pressed}, hook callback {callback}");
    }
    let fire = THREAD.with_borrow_mut(|t| {
        let silent = last_callback < t.last_check;
        t.last_check = tick;
        if !silent {
            t.armed = true;
        }
        if t.hook.is_none() || !(pressed && silent) {
            t.misses = 0;
            return false;
        }
        t.misses += 1;
        if t.misses < WATCHDOG_MISSES || !t.armed {
            return false;
        }
        t.armed = false;
        true
    });
    if fire {
        log::warn!("keyboard hook lost: keys were pressed with no hook callback");
        reinstall(Trigger::Watchdog);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_REINSTALL => {
            let trigger = Trigger::ALL.get(wparam.0).copied().unwrap_or(Trigger::Start);
            reinstall(trigger);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_WATCHDOG => {
            watchdog();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_RETRY => {
            reinstall(Trigger::Retry);
            LRESULT(0)
        }
        #[cfg(debug_assertions)]
        WM_DEBUG_UNHOOK => {
            // Keep the handle so the hook thread still thinks it is installed.
            if let Some(hook) = THREAD.with_borrow(|t| t.hook) {
                let _ = UnhookWindowsHookEx(hook);
                log::warn!("debug: keyboard hook removed on purpose (--debug-unhook)");
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    LAST_CALLBACK.store(now(), Ordering::Relaxed);
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        // Skip injected input (our own paste) and the fake Left Ctrl that
        // AltGr sends on some layouts.
        let injected = info.flags.0 & LLKHF_INJECTED.0 != 0;
        let altgr_ctrl = info.vkCode == 0xA2 && info.scanCode == 0x21D;
        if !injected && !altgr_ctrl {
            let msg = wparam.0 as u32;
            let pressed = match msg {
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                WM_KEYUP | WM_SYSKEYUP => Some(false),
                _ => None,
            };
            if let (Some(pressed), Some(name)) = (pressed, key_name(info.vkCode)) {
                if swallow(name, pressed) {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Feeds the key when the matcher is free; otherwise hands it to the worker
/// and lets it through, so the hook never waits on a lock.
fn swallow(name: &'static str, pressed: bool) -> bool {
    let Some(feed) = FEED.get() else { return false };
    if PENDING.load(Ordering::SeqCst) == 0 {
        if let Some(swallow) = feed.try_key(name, pressed) {
            return swallow;
        }
    }
    if let Some(queue) = QUEUE.get() {
        PENDING.fetch_add(1, Ordering::SeqCst);
        if queue.send((name, pressed)).is_err() {
            PENDING.fetch_sub(1, Ordering::SeqCst);
        }
    }
    false
}

/// `--debug-unhook` (debug builds): drops the hook on purpose, the way
/// Windows does after a timeout, to prove the watchdog notices. Input the
/// picture tools inject never reaches the hook, so Yapp presses F24 itself
/// once a second: first with the hook in place, then after removing it.
#[cfg(debug_assertions)]
fn debug_unhook() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().any(|a| a == "--debug-unhook"))
}

#[cfg(debug_assertions)]
fn spawn_debug_unhook() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_F24,
    };
    fn key(up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_F24,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(4));
        for i in 0..14 {
            if i == 5 {
                let hwnd = WINDOW.load(Ordering::SeqCst);
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_DEBUG_UNHOOK, WPARAM(0), LPARAM(0)) };
            }
            unsafe { SendInput(&[key(false), key(true)], std::mem::size_of::<INPUT>() as i32) };
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
}

/// Whether the key is physically held now.
pub fn is_down(name: &str) -> Option<bool> {
    let vk = (0u32..=0xFE).find(|&vk| key_name(vk) == Some(name))?;
    Some(unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0)
}

/// Windows virtual-key code to `KeyboardEvent.code` name.
pub fn key_name(vk: u32) -> Option<&'static str> {
    const LETTERS: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK",
        "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV",
        "KeyW", "KeyX", "KeyY", "KeyZ",
    ];
    const DIGITS: [&str; 10] =
        ["Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9"];
    const FKEYS: [&str; 24] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14",
        "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
    ];
    Some(match vk {
        0x41..=0x5A => LETTERS[(vk - 0x41) as usize],
        0x30..=0x39 => DIGITS[(vk - 0x30) as usize],
        0x70..=0x87 => FKEYS[(vk - 0x70) as usize],
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x14 => "CapsLock",
        0x1B => "Escape",
        0x20 => "Space",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "ArrowLeft",
        0x26 => "ArrowUp",
        0x27 => "ArrowRight",
        0x28 => "ArrowDown",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5B => "MetaLeft",
        0x5C => "MetaRight",
        0xA0 => "ShiftLeft",
        0xA1 => "ShiftRight",
        0xA2 => "ControlLeft",
        0xA3 => "ControlRight",
        0xA4 => "AltLeft",
        0xA5 => "AltRight",
        0xBA => "Semicolon",
        0xBB => "Equal",
        0xBC => "Comma",
        0xBD => "Minus",
        0xBE => "Period",
        0xBF => "Slash",
        0xC0 => "Backquote",
        0xDB => "BracketLeft",
        0xDC => "Backslash",
        0xDD => "BracketRight",
        0xDE => "Quote",
        _ => return None,
    })
}
