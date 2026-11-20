//! The app that dictated text goes into, and the writing style it gets.
//! Windows names an app by its program file ("slack.exe"), macOS by its
//! bundle id ("com.tinyspeck.slackmacgap"). Apps Yapp has typed into are
//! remembered in `apps.json`, so Settings can list them.
//!
//! In a browser, chat sites (Slack, Discord, WhatsApp...) count as their own
//! app ("web:slack"), told apart by the window title. Only the matched site
//! is kept, never the title.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use yapp_core::style::Style;

/// The app in front, which receives the paste.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
}

/// Apps with a style other than sentences, and the names to show for them.
const KNOWN: &[(&str, &str, Style)] = &[
    // Chat
    ("slack.exe", "Slack", Style::Casual),
    ("com.tinyspeck.slackmacgap", "Slack", Style::Casual),
    ("discord.exe", "Discord", Style::Casual),
    ("com.hnc.discord", "Discord", Style::Casual),
    ("ms-teams.exe", "Microsoft Teams", Style::Casual),
    ("teams.exe", "Microsoft Teams", Style::Casual),
    ("com.microsoft.teams2", "Microsoft Teams", Style::Casual),
    ("com.microsoft.teams", "Microsoft Teams", Style::Casual),
    ("whatsapp.exe", "WhatsApp", Style::Casual),
    ("whatsapp.root.exe", "WhatsApp", Style::Casual),
    ("net.whatsapp.whatsapp", "WhatsApp", Style::Casual),
    ("telegram.exe", "Telegram", Style::Casual),
    ("ru.keepcoder.telegram", "Telegram", Style::Casual),
    ("org.telegram.desktop", "Telegram", Style::Casual),
    ("signal.exe", "Signal", Style::Casual),
    ("org.whispersystems.signal-desktop", "Signal", Style::Casual),
    ("com.apple.mobilesms", "Messages", Style::Casual),
    ("messenger.exe", "Messenger", Style::Casual),
    ("com.facebook.archon", "Messenger", Style::Casual),
    // Code editors and terminals
    ("code.exe", "Visual Studio Code", Style::Plain),
    ("com.microsoft.vscode", "Visual Studio Code", Style::Plain),
    ("cursor.exe", "Cursor", Style::Plain),
    ("com.todesktop.230313mzl4w4u92", "Cursor", Style::Plain),
    ("zed.exe", "Zed", Style::Plain),
    ("dev.zed.zed", "Zed", Style::Plain),
    ("sublime_text.exe", "Sublime Text", Style::Plain),
    ("com.sublimetext.4", "Sublime Text", Style::Plain),
    ("idea64.exe", "IntelliJ IDEA", Style::Plain),
    ("com.jetbrains.intellij", "IntelliJ IDEA", Style::Plain),
    ("pycharm64.exe", "PyCharm", Style::Plain),
    ("com.jetbrains.pycharm", "PyCharm", Style::Plain),
    ("com.apple.dt.xcode", "Xcode", Style::Plain),
    ("windowsterminal.exe", "Windows Terminal", Style::Plain),
    ("cmd.exe", "Command Prompt", Style::Plain),
    ("powershell.exe", "PowerShell", Style::Plain),
    ("pwsh.exe", "PowerShell", Style::Plain),
    ("conhost.exe", "Console", Style::Plain),
    ("com.apple.terminal", "Terminal", Style::Plain),
    ("com.googlecode.iterm2", "iTerm", Style::Plain),
    ("dev.warp.warp-stable", "Warp", Style::Plain),
    ("com.mitchellh.ghostty", "Ghostty", Style::Plain),
    ("org.alacritty", "Alacritty", Style::Plain),
    ("com.github.wez.wezterm", "WezTerm", Style::Plain),
    ("net.kovidgoyal.kitty", "kitty", Style::Plain),
    // Chat sites in a browser
    ("web:slack", "Slack (web)", Style::Casual),
    ("web:discord", "Discord (web)", Style::Casual),
    ("web:whatsapp", "WhatsApp (web)", Style::Casual),
    ("web:teams", "Microsoft Teams (web)", Style::Casual),
    ("web:messenger", "Messenger (web)", Style::Casual),
    ("web:telegram", "Telegram (web)", Style::Casual),
    ("web:googlechat", "Google Chat", Style::Casual),
];

/// Browsers, whose window title names the site.
const BROWSERS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "arc.exe",
    "com.google.chrome",
    "com.microsoft.edgemac",
    "org.mozilla.firefox",
    "com.brave.browser",
    "com.apple.safari",
    "company.thebrowser.browser",
    "com.operasoftware.opera",
    "com.vivaldi.vivaldi",
];

/// A part of a browser title that names a site, and the site's id.
const SITES: &[(&str, &str)] = &[
    ("slack", "web:slack"),
    ("discord", "web:discord"),
    ("whatsapp", "web:whatsapp"),
    ("microsoft teams", "web:teams"),
    ("messenger", "web:messenger"),
    ("telegram", "web:telegram"),
    ("telegram web", "web:telegram"),
    ("google chat", "web:googlechat"),
];

fn is_browser(id: &str) -> bool {
    BROWSERS.contains(&id)
}

/// The chat site a browser title belongs to. Titles are parts joined by
/// " - " or " | " ("general (Channel) - Acme - Slack - Google Chrome"), and
/// a site matches only a whole part, so a page that merely mentions Slack
/// doesn't count.
fn site(title: &str) -> Option<&'static str> {
    let mut t = title.to_lowercase();
    for sep in [" - ", " | ", " – ", " — "] {
        t = t.replace(sep, "\u{1}");
    }
    t.split('\u{1}').find_map(|part| {
        let mut part = part.trim().trim_start_matches(['•', '*']).trim();
        // An unread count: "(3) WhatsApp".
        if let Some(rest) = part.strip_prefix('(').and_then(|p| p.split_once(") ")) {
            if rest.0.chars().all(|c| c.is_ascii_digit() || c == '+') {
                part = rest.1.trim();
            }
        }
        SITES.iter().find(|s| s.0 == part).map(|s| s.1)
    })
}

fn known(id: &str) -> Option<&'static (&'static str, &'static str, Style)> {
    let id = id.to_lowercase();
    KNOWN.iter().find(|k| k.0 == id)
}

/// The style an app gets unless the user picked one.
pub fn default_style(id: &str) -> Style {
    known(id).map_or(Style::Sentences, |k| k.2)
}

/// The app in front now, if it can be told.
pub fn foreground() -> Option<App> {
    let (app, title) = imp::foreground(is_browser)?;
    let app = match title.as_deref().and_then(site) {
        Some(id) => App { id: id.to_string(), name: id.to_string() },
        None => app,
    };
    Some(match known(&app.id) {
        Some(k) => App { name: k.1.to_string(), ..app },
        None => app,
    })
}

#[cfg(windows)]
mod imp {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};

    use super::App;

    /// The app in front, and its window title when `want_title` says so.
    pub fn foreground(want_title: fn(&str) -> bool) -> Option<(App, Option<String>)> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_invalid() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 {
                return None;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
            let _ = CloseHandle(process);
            ok.ok()?;
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let file = path.rsplit(['\\', '/']).next()?.to_string();
            let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(&file);
            let mut name: Vec<char> = stem.chars().collect();
            if let Some(c) = name.first_mut() {
                *c = c.to_ascii_uppercase();
            }
            let id = file.to_lowercase();
            let title = want_title(&id).then(|| {
                let mut buf = [0u16; 512];
                let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
                String::from_utf16_lossy(&buf[..n])
            });
            Some((App { id, name: name.into_iter().collect() }, title))
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;

    use core_foundation::base::{CFRelease, CFTypeRef, TCFType};
    use core_foundation::string::{CFString, CFStringRef};
    use objc2_app_kit::NSWorkspace;

    use super::App;

    type AXUIElementRef = *const c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
        fn AXUIElementCopyAttributeValue(element: AXUIElementRef, attribute: CFStringRef, value: *mut CFTypeRef) -> i32;
        fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, seconds: f32) -> i32;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
    }

    /// The app in front, and its window title when `want_title` says so.
    pub fn foreground(want_title: fn(&str) -> bool) -> Option<(App, Option<String>)> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let id = app.bundleIdentifier()?.to_string().to_lowercase();
        let name = app.localizedName().map(|n| n.to_string()).unwrap_or_else(|| id.clone());
        let title = if want_title(&id) { window_title(app.processIdentifier()) } else { None };
        Some((App { id, name }, title))
    }

    /// The title of the app's focused window, through Accessibility, which
    /// Yapp already has on macOS.
    fn window_title(pid: i32) -> Option<String> {
        unsafe {
            let app = AXUIElementCreateApplication(pid);
            if app.is_null() {
                return None;
            }
            // A busy app must not hold up the dictation.
            AXUIElementSetMessagingTimeout(app, 0.1);
            let window = copy(app, "AXFocusedWindow");
            CFRelease(app as CFTypeRef);
            let window = window?;
            let title = copy(window as AXUIElementRef, "AXTitle");
            CFRelease(window);
            let title = title?;
            let text = (CFGetTypeID(title) == CFStringGetTypeID())
                .then(|| CFString::wrap_under_get_rule(title as CFStringRef).to_string());
            CFRelease(title);
            text
        }
    }

    unsafe fn copy(element: AXUIElementRef, attribute: &str) -> Option<CFTypeRef> {
        let attribute = CFString::new(attribute);
        let mut value: CFTypeRef = std::ptr::null();
        let err = AXUIElementCopyAttributeValue(element, attribute.as_concrete_TypeRef(), &mut value);
        (err == 0 && !value.is_null()).then_some(value)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn foreground(_want_title: fn(&str) -> bool) -> Option<(super::App, Option<String>)> {
        None
    }
}

/// An app Yapp has typed into.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    pub id: String,
    pub name: String,
    /// Unix milliseconds of the latest dictation into it.
    pub last_used: u64,
}

/// How many apps are remembered.
const KEEP: usize = 40;

fn path(config_dir: &Path) -> PathBuf {
    config_dir.join("apps.json")
}

pub fn load(config_dir: &Path) -> Vec<Seen> {
    std::fs::read_to_string(path(config_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Records a dictation into `app`, newest first.
pub fn remember(config_dir: &Path, app: &App) -> anyhow::Result<()> {
    let mut seen = load(config_dir);
    let changed = add(&mut seen, app);
    if changed {
        std::fs::create_dir_all(config_dir)?;
        std::fs::write(path(config_dir), serde_json::to_vec_pretty(&seen)?)?;
    }
    Ok(())
}

/// Moves `app` to the front. False when nothing worth saving changed: the
/// app was already first and used within the last hour.
fn add(seen: &mut Vec<Seen>, app: &App) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    if seen.first().is_some_and(|s| s.id == app.id && s.name == app.name && now.saturating_sub(s.last_used) < 3_600_000) {
        return false;
    }
    seen.retain(|s| s.id != app.id);
    seen.insert(0, Seen { id: app.id.clone(), name: app.name.clone(), last_used: now });
    seen.truncate(KEEP);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_apps_get_their_style_and_others_get_sentences() {
        assert_eq!(default_style("slack.exe"), Style::Casual);
        assert_eq!(default_style("com.apple.Terminal"), Style::Plain);
        assert_eq!(default_style("outlook.exe"), Style::Sentences);
    }

    #[test]
    fn browser_titles_name_chat_sites() {
        assert_eq!(site("general (Channel) - Acme - Slack - Google Chrome"), Some("web:slack"));
        assert_eq!(site("(3) WhatsApp - Personal - Microsoft\u{200b} Edge"), Some("web:whatsapp"));
        assert_eq!(site("#general | Friends - Discord"), Some("web:discord"));
        assert_eq!(site("Chat | Microsoft Teams"), Some("web:teams"));
        assert_eq!(site("Slack pricing - Google Docs - Google Chrome"), None);
        assert_eq!(site("Inbox (3) - me@example.com - Gmail"), None);
        assert_eq!(default_style("web:slack"), Style::Casual);
    }

    #[test]
    fn remembers_apps_newest_first_without_duplicates() {
        let mut seen = Vec::new();
        let app = |id: &str| App { id: id.into(), name: id.into() };
        assert!(add(&mut seen, &app("a")));
        assert!(add(&mut seen, &app("b")));
        assert!(!add(&mut seen, &app("b")));
        assert!(add(&mut seen, &app("a")));
        let ids: Vec<&str> = seen.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
    }
}
