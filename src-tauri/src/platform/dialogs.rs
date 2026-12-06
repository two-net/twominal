//! The standard panels for choosing where to save a file and which file to open, shown as a sheet
//! on a window: for exporting and importing settings (SET-06).

use std::ffi::c_void;
use std::path::PathBuf;

/// What the panel asks for.
pub enum Choose {
    /// Where to save, suggesting this file name.
    Save(String),
    /// A file to open.
    Open,
}

/// Shows the panel as a sheet on `ns_window` and returns at once. `done` gets the chosen path,
/// or `None` when the user cancels.
///
/// # Safety
///
/// Call on the main thread, with a live `NSWindow`.
#[cfg(target_os = "macos")]
pub unsafe fn choose(
    ns_window: *mut c_void,
    what: Choose,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    use std::cell::Cell;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel, NSSavePanel, NSWindow};
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else {
        done(None);
        return;
    };
    if ns_window.is_null() {
        done(None);
        return;
    }
    let panel: Retained<NSSavePanel> = match what {
        Choose::Save(name) => {
            let panel = NSSavePanel::savePanel(mtm);
            panel.setNameFieldStringValue(&NSString::from_str(&name));
            panel.setCanCreateDirectories(true);
            panel
        }
        Choose::Open => {
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(false);
            Retained::into_super(panel)
        }
    };
    let done = Cell::new(Some(done));
    let chosen = panel.clone();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        let path = (response == NSModalResponseOK)
            .then(|| chosen.URL())
            .flatten()
            .and_then(|url| url.path())
            .map(|path| PathBuf::from(path.to_string()));
        if let Some(done) = done.take() {
            done(path);
        }
    });
    // SAFETY: the caller vouches for the window pointer.
    let window = unsafe { &*ns_window.cast::<NSWindow>() };
    panel.beginSheetModalForWindow_completionHandler(window, &handler);
}

/// # Safety
///
/// Nothing to uphold: there are no panels on other platforms yet.
#[cfg(not(target_os = "macos"))]
pub unsafe fn choose(
    _ns_window: *mut c_void,
    _what: Choose,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    done(None);
}
