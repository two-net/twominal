//! The system clipboard (SI-05). Plain text only. Programs can never read it (SEC-05): output
//! reaches nothing here, and OSC 52 may only write. Pasting reads it through the webview's paste
//! event, and Vim mode's put keys through `read_text`, both only on the user's own key press.

/// Replaces the clipboard's contents with `text` as plain text. Returns whether it worked.
#[cfg(target_os = "macos")]
pub fn write_text(text: &str) -> bool {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit static.
    pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
}

/// Replaces the clipboard's contents with `text` as plain text. GTK's clipboard is set on its main
/// loop, wherever this is called from, so this can only say that it will be.
#[cfg(target_os = "linux")]
pub fn write_text(text: &str) -> bool {
    let text = text.to_owned();
    glib::MainContext::default().invoke(move || {
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text(&text);
    });
    true
}

/// Replaces the clipboard's contents with `text` as plain text. Returns whether it worked.
#[cfg(target_os = "windows")]
pub fn write_text(text: &str) -> bool {
    win::write_text(text)
}

/// The clipboard's plain text, or None when it holds none. Only for a key the user pressed to
/// put it (VIM-07); programs have no way here.
#[cfg(target_os = "macos")]
pub fn read_text() -> Option<String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit static.
    let text = pasteboard.stringForType(unsafe { NSPasteboardTypeString })?;
    Some(text.to_string())
}

/// The clipboard's plain text, or None when it holds none. Read on GTK's main loop, waiting at
/// most a second for it from another thread.
#[cfg(target_os = "linux")]
pub fn read_text() -> Option<String> {
    use std::time::Duration;

    fn read() -> Option<String> {
        let text = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).wait_for_text()?;
        Some(text.to_string())
    }

    let context = glib::MainContext::default();
    if context.is_owner() {
        return read();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    context.invoke(move || {
        let _ = tx.send(read());
    });
    rx.recv_timeout(Duration::from_secs(1)).ok().flatten()
}

/// The clipboard's plain text, or None when it holds none.
#[cfg(target_os = "windows")]
pub fn read_text() -> Option<String> {
    win::read_text()
}

#[cfg(target_os = "windows")]
mod win {
    use std::time::Duration;

    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    /// The clipboard, open to this thread until dropped.
    struct Open;

    impl Open {
        /// Opens the clipboard, trying a few times: another app may hold it for a moment.
        fn new() -> Option<Self> {
            for _ in 0..5 {
                // SAFETY: opening needs no window; `Open` closes it again.
                if unsafe { OpenClipboard(None) }.is_ok() {
                    return Some(Open);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            None
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: this thread opened the clipboard in `Open::new`.
            let _ = unsafe { CloseClipboard() };
        }
    }

    pub fn write_text(text: &str) -> bool {
        let units: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let Some(memory) = global_copy(&units) else {
            return false;
        };
        let written = Open::new().is_some_and(|_open| {
            // SAFETY: the clipboard is open, and the clipboard owns `memory` once it is set.
            unsafe {
                EmptyClipboard().is_ok()
                    && SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))).is_ok()
            }
        });
        if !written {
            // SAFETY: the clipboard didn't take `memory`, so it is still this function's.
            let _ = unsafe { GlobalFree(Some(memory)) };
        }
        written
    }

    /// Movable global memory holding `units`, as the clipboard takes it.
    fn global_copy(units: &[u16]) -> Option<HGLOBAL> {
        // SAFETY: the memory is allocated as large as `units`, written while locked, and freed
        // when locking fails.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(units)).ok()?;
            let data = GlobalLock(memory).cast::<u16>();
            if data.is_null() {
                let _ = GlobalFree(Some(memory));
                return None;
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
            // Fails, with no error, once the memory is unlocked: as it should be.
            let _ = GlobalUnlock(memory);
            Some(memory)
        }
    }

    pub fn read_text() -> Option<String> {
        let _open = Open::new()?;
        // SAFETY: the clipboard is open, so its data stays valid until it closes; the text is
        // read within the locked memory's size, up to its NUL.
        unsafe {
            let handle = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok()?;
            let memory = HGLOBAL(handle.0);
            let data = GlobalLock(memory).cast::<u16>();
            if data.is_null() {
                return None;
            }
            let units = std::slice::from_raw_parts(data, GlobalSize(memory) / 2);
            let end = units
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(memory);
            Some(text)
        }
    }
}
