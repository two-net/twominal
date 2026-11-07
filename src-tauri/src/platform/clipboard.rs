//! The system clipboard (SI-05). Plain text only, and write-only: nothing here reads the
//! clipboard, so no program can (SEC-05). Pasting reads it through the webview's paste event,
//! which only the user can trigger.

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

#[cfg(not(target_os = "macos"))]
pub fn write_text(_text: &str) -> bool {
    false
}
