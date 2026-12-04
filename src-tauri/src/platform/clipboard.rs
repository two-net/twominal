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

#[cfg(not(target_os = "macos"))]
pub fn write_text(_text: &str) -> bool {
    false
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

#[cfg(not(target_os = "macos"))]
pub fn read_text() -> Option<String> {
    None
}
