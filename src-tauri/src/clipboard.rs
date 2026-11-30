//! Saves and restores the whole system clipboard (every format the platform
//! offers), and tells whether the clipboard changed since a point in time.
//! Paste mode uses it so a copied image, file list or formatted text survives
//! a dictation.

/// A copy of everything that was on the clipboard.
pub struct Saved {
    /// False when the clipboard could not be read, so the copy cannot be told
    /// apart from a clipboard that really was empty.
    ok: bool,
    #[cfg(target_os = "macos")]
    items: Vec<Vec<(String, Vec<u8>)>>,
    #[cfg(windows)]
    formats: Vec<(u32, Vec<u8>)>,
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSData, NSString};

    use super::Saved;

    pub fn save() -> Saved {
        let pb = NSPasteboard::generalPasteboard();
        let mut items = Vec::new();
        let mut ok = false;
        if let Some(list) = pb.pasteboardItems() {
            // Items that exist but yield no data were unreadable, not empty.
            ok = list.is_empty();
            for item in list.iter() {
                let mut entries = Vec::new();
                for kind in item.types().iter() {
                    if let Some(data) = item.dataForType(&kind) {
                        entries.push((kind.to_string(), data.to_vec()));
                    }
                }
                if !entries.is_empty() {
                    items.push(entries);
                    ok = true;
                }
            }
        }
        Saved { ok, items }
    }

    pub fn restore(saved: &Saved) {
        let pb = NSPasteboard::generalPasteboard();
        let objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = saved
            .items
            .iter()
            .map(|entries| {
                let item = NSPasteboardItem::new();
                for (kind, bytes) in entries {
                    item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(kind));
                }
                ProtocolObject::from_retained(item)
            })
            .collect();
        pb.clearContents();
        if !objects.is_empty() {
            pb.writeObjects(&NSArray::from_retained_slice(&objects));
        }
    }

    pub fn change_token() -> u64 {
        NSPasteboard::generalPasteboard().changeCount() as u64
    }
}

#[cfg(windows)]
mod imp {
    use std::time::Duration;

    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
        GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};

    use super::Saved;

    /// Formats whose handle is not global memory (bitmaps, palettes, metafiles,
    /// display formats, private formats whose handle can be any type, GDI objects). Windows rebuilds bitmaps from CF_DIB.
    pub(super) fn is_memory_format(f: u32) -> bool {
        !matches!(f, 2 | 3 | 9 | 14 | 0x80..=0x8F | 0x0200..=0x02FF | 0x0300..=0x03FF)
    }

    /// Opens the clipboard, retrying briefly because another app may hold it.
    fn open() -> bool {
        for _ in 0..10 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    pub fn save() -> Saved {
        let mut formats = Vec::new();
        let mut opened = false;
        let mut seen = false;
        if open() {
            opened = true;
            let mut f = 0u32;
            loop {
                f = unsafe { EnumClipboardFormats(f) };
                if f == 0 {
                    break;
                }
                seen = true;
                if !is_memory_format(f) {
                    continue;
                }
                let Ok(handle) = (unsafe { GetClipboardData(f) }) else { continue };
                let hg = HGLOBAL(handle.0);
                let size = unsafe { GlobalSize(hg) };
                if size == 0 {
                    continue;
                }
                let ptr = unsafe { GlobalLock(hg) } as *const u8;
                if ptr.is_null() {
                    continue;
                }
                let bytes = unsafe { std::slice::from_raw_parts(ptr, size) }.to_vec();
                let _ = unsafe { GlobalUnlock(hg) };
                formats.push((f, bytes));
            }
            let _ = unsafe { CloseClipboard() };
        }
        // Formats were listed but none could be copied: unreadable, not empty.
        Saved { ok: opened && (!formats.is_empty() || !seen), formats }
    }

    pub fn restore(saved: &Saved) {
        if !open() {
            return;
        }
        unsafe {
            if EmptyClipboard().is_ok() {
                for (f, bytes) in &saved.formats {
                    let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { continue };
                    let ptr = GlobalLock(hg) as *mut u8;
                    if ptr.is_null() {
                        let _ = GlobalFree(Some(hg));
                        continue;
                    }
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                    let _ = GlobalUnlock(hg);
                    // On success the clipboard owns the memory; on failure
                    // it is still ours to free.
                    if SetClipboardData(*f, Some(HANDLE(hg.0))).is_err() {
                        let _ = GlobalFree(Some(hg));
                    }
                }
            }
            let _ = CloseClipboard();
        }
    }

    pub fn change_token() -> u64 {
        unsafe { GetClipboardSequenceNumber() as u64 }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use super::Saved;

    pub fn save() -> Saved {
        Saved { ok: true }
    }
    pub fn restore(_: &Saved) {}
    pub fn change_token() -> u64 {
        0
    }
}

impl Saved {
    /// Copies every item and format currently on the clipboard.
    pub fn capture() -> Saved {
        imp::save()
    }

    /// Puts the saved contents back, replacing what is there. An empty copy
    /// leaves the clipboard empty.
    pub fn restore(&self) {
        imp::restore(self)
    }

    /// Whether the copy is trustworthy enough to put back.
    pub fn is_ok(&self) -> bool {
        self.ok
    }
}

/// Restore only when the copy worked and nothing else wrote to the clipboard
/// since the transcript was put there. A failed copy leaves the transcript.
pub fn should_restore(capture_ok: bool, clipboard_changed: bool) -> bool {
    capture_ok && !clipboard_changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_capture_is_not_restored() {
        assert!(!should_restore(false, false));
    }

    #[test]
    fn successful_capture_is_restored_even_when_it_was_empty() {
        // An empty but successful copy restores as an empty clipboard.
        assert!(should_restore(true, false));
    }

    #[test]
    fn newer_user_copy_is_not_overwritten() {
        assert!(!should_restore(true, true));
    }

    #[cfg(windows)]
    #[test]
    fn private_formats_are_not_memory() {
        assert!(!imp::is_memory_format(0x0200));
        assert!(!imp::is_memory_format(0x02FF));
        assert!(imp::is_memory_format(13));
    }
}

/// A number that changes whenever anything writes to the clipboard.
pub fn change_token() -> u64 {
    imp::change_token()
}
