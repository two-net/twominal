//! The standard panels for choosing where to save a file and which file to open, shown on a
//! window: for exporting and importing settings (SET-06). As a sheet on macOS, a portal or GTK
//! dialog on Linux, and the common item dialog on Windows.

use std::path::PathBuf;

use super::window::WindowHandle;

/// What the panel asks for.
pub enum Choose {
    /// Where to save, suggesting this file name.
    Save(String),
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

/// Shows the panel for the active window and returns at once. `done` gets the chosen path, or
/// `None` when the user cancels, or at once off the main thread. GTK gives no way from a window
/// handle to its window, so the active one, the one the user asked from, is the dialog's parent.
#[cfg(target_os = "linux")]
pub fn choose(
    _window: WindowHandle<'_>,
    what: Choose,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    use std::cell::{Cell, RefCell};

    use gtk::prelude::*;
    use gtk::{FileChooserAction, FileChooserNative, ResponseType};

    if !gtk::is_initialized_main_thread() {
        done(None);
        return;
    }
    let parent = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
        .find(|window| window.is_active());
    let (title, action) = match what {
        Choose::Save(_) => ("Save", FileChooserAction::Save),
        Choose::Open => ("Open", FileChooserAction::Open),
    };
    let dialog = FileChooserNative::new(Some(title), parent.as_ref(), action, None, None);
    dialog.set_modal(true);
    dialog.set_select_multiple(false);
    if let Choose::Save(name) = what {
        dialog.set_current_name(&name);
        dialog.set_do_overwrite_confirmation(true);
        dialog.set_create_folders(true);
    }
    // GTK keeps no native dialog alive: the handler does, until it answers.
    let shown = RefCell::new(Some(dialog.clone()));
    let done = Cell::new(Some(done));
    dialog.connect_response(move |dialog, response| {
        let path = (response == ResponseType::Accept)
            .then(|| dialog.file())
            .flatten()
            .and_then(|file| file.path());
        if let Some(done) = done.take() {
            done(path);
        }
        shown.borrow_mut().take();
    });
    dialog.show();
}

/// Shows the dialog on `window`, which it keeps from input until the user chooses, and calls
/// `done` with the chosen path before returning, or with `None` when the user cancels or off
/// the main thread.
#[cfg(target_os = "windows")]
pub fn choose(
    window: WindowHandle<'_>,
    what: Choose,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    let path = super::window::hwnd(window).and_then(|owner| win::show(owner, what));
    done(path);
}

/// A thread's COM apartment, for the shell's dialogs and file handlers: entered with
/// [`Apartment::enter`], left when dropped if entering started it.
#[cfg(target_os = "windows")]
pub(super) struct Apartment {
    started: bool,
    /// Left on the thread that entered it.
    _thread: std::marker::PhantomData<*const ()>,
}

#[cfg(target_os = "windows")]
impl Apartment {
    /// Enters a single-threaded apartment, as the shell's objects need. `None` when COM can't
    /// start on this thread; a thread already in a multithreaded one stays there.
    pub(super) fn enter() -> Option<Self> {
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{
            CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };

        // SAFETY: balanced by `CoUninitialize` in `drop` when it succeeds, S_FALSE included.
        let result =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let started = result.is_ok();
        (started || result == RPC_E_CHANGED_MODE).then_some(Self {
            started,
            _thread: std::marker::PhantomData,
        })
    }
}

#[cfg(target_os = "windows")]
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: balances the successful `CoInitializeEx` in `enter`, on the same thread,
            // as `Apartment` isn't `Send`.
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::path::PathBuf;

    use windows::core::HSTRING;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{
        FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog,
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
        SIGDN_FILESYSPATH,
    };

    use super::{Apartment, Choose};

    /// Shows the dialog, owned by `owner`, and gives the chosen path: `None` when the user
    /// cancels or the dialog can't be shown.
    pub fn show(owner: HWND, what: Choose) -> Option<PathBuf> {
        let _com = Apartment::enter()?;
        // SAFETY: COM is ready on this thread, the dialogs are used on it alone, and `owner`
        // is a live window of this thread.
        unsafe {
            match what {
                Choose::Save(name) => {
                    let dialog: IFileSaveDialog =
                        CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                    dialog.SetFileName(&HSTRING::from(name)).ok()?;
                    run(&dialog, owner, FOS_OVERWRITEPROMPT)
                }
                Choose::Open => {
                    let dialog: IFileOpenDialog =
                        CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                    run(&dialog, owner, FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST)
                }
            }
        }
    }

    /// Shows `dialog` until the user chooses, and gives the chosen file's path.
    ///
    /// # Safety
    /// On the thread whose apartment made `dialog`, with `owner` a live window of that thread.
    unsafe fn run(
        dialog: &IFileDialog,
        owner: HWND,
        options: windows::Win32::UI::Shell::FILEOPENDIALOGOPTIONS,
    ) -> Option<PathBuf> {
        // SAFETY: as the caller vouches.
        unsafe {
            let current = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(current | options | FOS_FORCEFILESYSTEM)
                .ok()?;
            // Fails when the user cancels.
            dialog.Show(Some(owner)).ok()?;
            let name = dialog
                .GetResult()
                .ok()?
                .GetDisplayName(SIGDN_FILESYSPATH)
                .ok()?;
            let path = name.to_string().ok();
            CoTaskMemFree(Some(name.0 as *const _));
            path.map(PathBuf::from)
        }
    }
}
