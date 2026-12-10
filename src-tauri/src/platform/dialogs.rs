//! The standard panels for choosing where to save a file and which file to open, shown as a sheet
//! on a window: for exporting and importing settings (SET-06).

use std::path::PathBuf;

use super::window::WindowHandle;

/// What the panel asks for.
pub enum Choose {
    /// Where to save, suggesting this file name.
    Save(#[cfg_attr(not(target_os = "macos"), allow(dead_code))] String),
    /// A file to open.
    Open,
}

/// Shows the panel as a sheet on `window` and returns at once. `done` gets the chosen path, or
/// `None` when the user cancels, or at once off the main thread.
#[cfg(target_os = "macos")]
pub fn choose(
    window: WindowHandle<'_>,
    what: Choose,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    use std::cell::Cell;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel, NSSavePanel};
    use objc2_foundation::NSString;

    let (Some(mtm), Some(window)) = (MainThreadMarker::new(), super::window::ns_window(window))
    else {
        done(None);
        return;
    };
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
    panel.beginSheetModalForWindow_completionHandler(&window, &handler);
}

#[cfg(not(target_os = "macos"))]
pub fn choose(
    _window: WindowHandle<'_>,
    _what: Choose,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    done(None);
}
