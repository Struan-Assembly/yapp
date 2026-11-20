//! The app that dictated text goes into, and the writing style it gets.
//! Windows names an app by its program file ("slack.exe"), macOS by its
//! bundle id ("com.tinyspeck.slackmacgap"). Apps Yapp has typed into are
//! remembered in `apps.json`, so Settings can list them.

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
];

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
    let app = imp::foreground()?;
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
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    use super::App;

    pub fn foreground() -> Option<App> {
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
            Some(App { id: file.to_lowercase(), name: name.into_iter().collect() })
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2_app_kit::NSWorkspace;

    use super::App;

    pub fn foreground() -> Option<App> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let id = app.bundleIdentifier()?.to_string();
        let name = app.localizedName().map(|n| n.to_string()).unwrap_or_else(|| id.clone());
        Some(App { id: id.to_lowercase(), name })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn foreground() -> Option<super::App> {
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
