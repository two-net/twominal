//! The Session's hook (§6 rule 6): how the parts of App and UI and the Smart Command Line that
//! work on a tab's screen or shell, such as copy mode and the external editor, run on the
//! session's thread, in order with its output and input, while the Session names none of them.
//!
//! Each session owns one `Hook`, given at spawn. The session calls it at fixed points: before it
//! reads or moves the view (`follow`), around a resize and a scroll, when something else takes
//! the view (`release`), as it builds a frame (`decorate`), and when the shell reaches a prompt or
//! finishes a program at it (`shell`). Work asked from elsewhere arrives as a closure through
//! `Sessions::call` and `Sessions::ask_hook`, and gets the hook and a `Ctx`. The session calls
//! it per message and per frame, never per byte of output.

use std::any::Any;
use std::path::{Path, PathBuf};

use alacritty_terminal::Term;

use super::{Frame, Listener, Terminal, Worker};

/// The session's terminal, as the hook reads and changes it.
pub type SessionTerm = Term<Listener>;

/// What the shell did, for the hook to follow.
#[derive(Debug)]
pub enum ShellEvent {
    /// A prompt starts: a program run at the last one never draws a new one.
    PromptStart,
    /// The shell waits at a new prompt, in `cwd` if it is known.
    Prompted { cwd: Option<PathBuf> },
    /// The program run at the prompt finished, and the shell took its line back.
    ProgramFinished,
    /// The shell has exited.
    Exited,
}

/// Work on a tab's screen or shell, done on the session's thread.
pub trait Hook: Send + 'static {
    /// Keeps up with the screen before the session reads or moves the view, as output may have
    /// moved what the hook shows.
    fn follow(&mut self, _ctx: &mut Ctx, _term: &mut SessionTerm) {}

    /// Whether the hook holds the view where it is: typing leaves it there (TERM-07), and
    /// frames read the scrollback.
    fn holds_view(&self) -> bool {
        false
    }

    /// The view is about to change size.
    fn resizing(&mut self, _ctx: &mut Ctx, _term: &mut SessionTerm) {}

    /// The view changed size.
    fn resized(&mut self, _ctx: &mut Ctx, _term: &mut SessionTerm) {}

    /// The user scrolled the view.
    fn scrolled(&mut self, _ctx: &mut Ctx, _term: &mut SessionTerm) {}

    /// Something else takes the view, such as a selection with the mouse, Find, or a new limit
    /// on the history: what holds it lets go.
    fn release(&mut self, _ctx: &mut Ctx, _term: &mut SessionTerm) {}

    /// Adds the hook's marks and its overlays (`Frame::overlays`) to a frame about to go to the
    /// tab.
    fn decorate(&mut self, _term: &SessionTerm, _frame: &mut Frame) {}

    /// What the shell did.
    fn shell(&mut self, _ctx: &mut Ctx, _event: ShellEvent) {}

    /// The hook as itself, for work that knows its type.
    fn as_any(&mut self) -> &mut dyn Any;
}

/// A session without work of others on it, as in tests of the session alone.
#[cfg(test)]
#[derive(Default)]
pub struct NoHook;

#[cfg(test)]
impl Hook for NoHook {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

/// What a hook may use of its session.
pub struct Ctx<'a> {
    pub(super) worker: &'a mut Worker,
}

impl Ctx<'_> {
    /// The session's terminal, to lock: `terminal().all()`. Only for work sent through
    /// `Sessions::call`: the hook's other methods are given the terminal already locked, and
    /// would wait forever on locking it again.
    pub fn terminal(&self) -> Terminal {
        self.worker.term.clone()
    }

    /// How many lines of history the settings keep.
    pub fn scrollback(&self) -> usize {
        self.worker.scrollback
    }

    /// Puts `text` on the clipboard.
    pub fn copy_to_clipboard(&self, text: String) {
        (self.worker.clipboard)(text);
    }

    /// The directory of the program in front, else the shell's last known one.
    pub fn current_dir(&self) -> Option<PathBuf> {
        self.worker.current_dir()
    }

    /// The user's home folder.
    pub fn home(&self) -> &Path {
        &self.worker.home
    }

    /// The tab is to be drawn again.
    pub fn redraw(&mut self) {
        self.worker.dirty = true;
    }

    /// Output went into the history while the view held still (TERM-07).
    pub fn output_pushed(&mut self) {
        self.worker.new_output = true;
    }

    /// Closes Find, as copy mode takes over its marks.
    pub fn close_find(&mut self) {
        self.worker.find = None;
    }

    /// The editor the shell's `VISUAL`, else its `EDITOR`, names, as it last reported (SI-08).
    pub fn editor(&self) -> Option<&str> {
        self.worker.editor.as_deref()
    }

    /// The name of the shell, when it runs with integration.
    pub fn shell_name(&self) -> Option<&'static str> {
        Some(self.worker.integration.as_ref()?.adapter.name())
    }

    /// Has the shell run `command` at its prompt, with the terminal, then take back the smart
    /// command line's line as it was (SCL-63, SCL-64). `ShellEvent::ProgramFinished` follows.
    pub fn run_at_prompt(&mut self, command: &str) -> Result<(), String> {
        self.worker.run_at_prompt(command)
    }
}
