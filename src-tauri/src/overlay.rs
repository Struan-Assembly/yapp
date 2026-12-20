//! The recording overlay: where its window sits, and keeping it working
//! while Yapp runs for days.
//!
//! The overlay window is placed once at launch and then only ever told what
//! to show. Screens change (a display is unplugged, the machine sleeps),
//! another window can push it out of the top layer, and its web page can
//! stop running. Any of these left the indicator missing until a restart,
//! so every recording start puts the window back and checks that its page
//! still answers.

use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, PhysicalPosition};

/// Space under the pill inside the overlay window, kept in step with
/// `.pill-wrap` padding in styles.css.
const OVERLAY_BOTTOM_PAD: f64 = 24.0;

/// How far the pill's bottom sits above the bottom of the work area.
const PILL_GAP: f64 = 24.0;

/// How long the page may take to answer a recording start before it is
/// reloaded. Chosen, not measured: a working page answers at once, and a
/// reload only costs the overlay a blink.
pub const ANSWER_WAIT: Duration = Duration::from_secs(2);

/// Puts the overlay at the bottom center of the primary screen, above other
/// windows, without taking focus. The window is tall enough for the preview
/// card, which grows upward inside it, so the window never moves or resizes
/// during a dictation. Safe to call again at any time.
pub fn place(app: &AppHandle) {
    let Some(overlay) = app.get_webview_window("overlay") else { return };
    let monitor = overlay.primary_monitor().ok().flatten();
    if let (Some(m), Ok(size)) = (monitor, overlay.outer_size()) {
        let area = m.work_area();
        let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
        let below = ((PILL_GAP - OVERLAY_BOTTOM_PAD) * m.scale_factor()) as i32;
        let y = area.position.y + area.size.height as i32 - size.height as i32 - below;
        let _ = overlay.set_position(PhysicalPosition::new(x, y));
    }
    let _ = overlay.set_ignore_cursor_events(true);
    // A window joins only the Space it opened on; this keeps the overlay on
    // whichever Space the user records from.
    #[cfg(target_os = "macos")]
    let _ = overlay.set_visible_on_all_workspaces(true);
    #[cfg(windows)]
    if let Ok(hwnd) = overlay.hwnd() {
        raise(hwnd);
    }
}

/// Puts the window back in the topmost layer and shows it, without
/// activating it. Asking Tauri for always on top again does nothing when its
/// own flag is already set, even after Windows dropped the window lower.
#[cfg(windows)]
fn raise(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    if let Err(e) = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) } {
        log::warn!("overlay: could not raise the window: {e}");
    }
}

/// Places the overlay from the main thread, so the caller never waits on it.
pub fn place_soon(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || place(&handle));
}

/// Reloads the overlay page. It asks for the current state once loaded.
pub fn reload(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        if let Err(e) = overlay.reload() {
            log::warn!("overlay: reload failed: {e}");
        }
    }
}

/// Whether the overlay page answers what it is sent.
#[derive(Default)]
pub struct Watch {
    /// When the oldest unanswered request was made.
    asked: Option<Instant>,
}

impl Watch {
    /// A request the page should answer. A request already waiting keeps its
    /// time, so a stream of requests cannot hide a page that never answers.
    pub fn ask(&mut self, now: Instant) {
        self.asked.get_or_insert(now);
    }

    /// The page answered: everything asked so far is answered. Returns how
    /// long the oldest request waited, when one did.
    pub fn answered(&mut self, now: Instant) -> Option<Duration> {
        self.asked.take().map(|t| now.duration_since(t))
    }

    /// True once a request has gone unanswered for `wait`. Clears it, so one
    /// silence leads to one reload.
    pub fn take_silent(&mut self, now: Instant, wait: Duration) -> bool {
        match self.asked {
            Some(t) if now.duration_since(t) >= wait => {
                self.asked = None;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_is_silent_only_when_the_oldest_request_goes_unanswered() {
        let t = Instant::now();
        let wait = Duration::from_secs(2);
        let mut w = Watch::default();
        w.ask(t);
        w.ask(t + Duration::from_secs(1));
        assert!(!w.take_silent(t + Duration::from_millis(1900), wait));
        assert!(w.take_silent(t + wait, wait), "a later request must not restart the clock");
        assert!(!w.take_silent(t + wait * 3, wait), "one silence, one reload");

        w.ask(t);
        w.answered(t);
        assert!(!w.take_silent(t + wait * 3, wait));
    }
}
