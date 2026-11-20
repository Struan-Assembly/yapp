//! Sleep and wake, screen lock and unlock, and user session switches, from
//! the operating system. Parts of Yapp that hold device or keyboard state
//! subscribe so they can reset or recheck it when the user comes back.
//!
//! Windows: WTS session notifications and power broadcasts on a hidden window.
//! macOS: NSWorkspace sleep, wake and session notifications, and the screen
//! lock notifications from the distributed notification center.

use std::sync::{Arc, Mutex, Once};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemEvent {
    Sleep,
    Wake,
    Lock,
    Unlock,
    /// Another user took the console, or this session disconnected.
    SessionInactive,
    /// This session is on the console again.
    SessionActive,
}

impl SystemEvent {
    /// The user left the session: keys held now will not see their release.
    pub fn is_away(self) -> bool {
        matches!(self, Self::Sleep | Self::Lock | Self::SessionInactive)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sleep => "sleep",
            Self::Wake => "wake",
            Self::Lock => "lock",
            Self::Unlock => "unlock",
            Self::SessionInactive => "session switched away",
            Self::SessionActive => "session active",
        }
    }
}

type Listener = Arc<dyn Fn(SystemEvent) + Send + Sync>;

static LISTENERS: Mutex<Vec<Listener>> = Mutex::new(Vec::new());

/// Calls `f` on every system event. Listeners run on the thread that receives
/// the notification, so they must return quickly.
pub fn subscribe(f: impl Fn(SystemEvent) + Send + Sync + 'static) {
    LISTENERS.lock().unwrap().push(Arc::new(f));
}

fn dispatch(event: SystemEvent) {
    log::info!("system event: {}", event.label());
    let listeners = LISTENERS.lock().unwrap().clone();
    for l in listeners {
        l(event);
    }
}

/// Starts listening. On macOS call this on the main thread.
pub fn start() {
    static START: Once = Once::new();
    START.call_once(imp::start);
}

#[cfg(windows)]
mod imp {
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, MSG,
        PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, WINDOW_EX_STYLE, WINDOW_STYLE, WM_POWERBROADCAST,
        WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT,
        WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    };

    use super::{dispatch, SystemEvent};

    pub fn start() {
        std::thread::Builder::new()
            .name("yapp-system-events".into())
            .spawn(|| unsafe {
                let Ok(module) = GetModuleHandleW(None) else { return };
                let class = w!("YappSystemEvents");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: module.into(),
                    lpszClassName: class,
                    ..Default::default()
                };
                RegisterClassW(&wc);
                // A hidden top-level window: message-only windows don't get
                // power broadcasts.
                let hwnd = match CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    w!("Yapp system events"),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(module.into()),
                    None,
                ) {
                    Ok(hwnd) => hwnd,
                    Err(e) => return log::error!("system events window failed: {e}"),
                };
                if let Err(e) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                    log::error!("session notifications unavailable: {e}");
                }
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&msg);
                }
            })
            .expect("spawn system events thread");
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let event = match (msg, wparam.0 as u32) {
            (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => Some(SystemEvent::Lock),
            (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => Some(SystemEvent::Unlock),
            (WM_WTSSESSION_CHANGE, WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT) => {
                Some(SystemEvent::SessionInactive)
            }
            (WM_WTSSESSION_CHANGE, WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT) => Some(SystemEvent::SessionActive),
            (WM_POWERBROADCAST, PBT_APMSUSPEND) => Some(SystemEvent::Sleep),
            // Sent on every resume, with or without the user at the keyboard.
            (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC) => Some(SystemEvent::Wake),
            _ => None,
        };
        if let Some(e) = event {
            dispatch(e);
        }
        if msg == WM_POWERBROADCAST {
            return LRESULT(1);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{define_class, msg_send, sel, ClassType};
    use objc2_app_kit::{
        NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceSessionDidBecomeActiveNotification,
        NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSString};

    use super::{dispatch, SystemEvent};

    const SCREEN_LOCKED: &str = "com.apple.screenIsLocked";
    const SCREEN_UNLOCKED: &str = "com.apple.screenIsUnlocked";

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and Observer has no Drop.
        #[unsafe(super(NSObject))]
        #[name = "YappSystemEventsObserver"]
        struct Observer;

        impl Observer {
            #[unsafe(method(onNotification:))]
            fn on_notification(&self, note: &NSNotification) {
                let name = note.name().to_string();
                let event = match name.as_str() {
                    "NSWorkspaceWillSleepNotification" => SystemEvent::Sleep,
                    "NSWorkspaceDidWakeNotification" => SystemEvent::Wake,
                    "NSWorkspaceSessionDidResignActiveNotification" => SystemEvent::SessionInactive,
                    "NSWorkspaceSessionDidBecomeActiveNotification" => SystemEvent::SessionActive,
                    SCREEN_LOCKED => SystemEvent::Lock,
                    SCREEN_UNLOCKED => SystemEvent::Unlock,
                    _ => return,
                };
                dispatch(event);
            }
        }
    );

    pub fn start() {
        let observer: Retained<Observer> = unsafe { msg_send![Observer::class(), new] };
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        let names = unsafe {
            [
                NSWorkspaceWillSleepNotification,
                NSWorkspaceDidWakeNotification,
                NSWorkspaceSessionDidResignActiveNotification,
                NSWorkspaceSessionDidBecomeActiveNotification,
            ]
        };
        for name in names {
            unsafe { workspace.addObserver_selector_name_object(&observer, sel!(onNotification:), Some(name), None) };
        }
        let distributed = NSDistributedNotificationCenter::defaultCenter();
        for name in [SCREEN_LOCKED, SCREEN_UNLOCKED] {
            let name = NSString::from_str(name);
            unsafe {
                distributed.addObserver_selector_name_object(&observer, sel!(onNotification:), Some(&name), None)
            };
        }
        // Observes for the life of the app.
        std::mem::forget(observer);
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn start() {}
}
