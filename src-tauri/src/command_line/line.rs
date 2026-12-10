//! The smart command line's work on a tab, done on its session's thread through the session's
//! hook (§6 rule 6): the command line in the user's editor (⌥E, SCL-63), and the directories the
//! tab's prompts were in (⌥← and ⌥→, SCL-66).

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

use super::directories::DirHistory;
use super::editor::{editor_line, EditBuffer};
use crate::platform;
use crate::session::hook::{Ctx, ShellEvent};

/// How long looking at a directory ⌥← or ⌥→ might go to may take (SCL-66).
const DIRECTORY_TIMEOUT: Duration = Duration::from_millis(200);

/// What the smart command line keeps of a tab.
#[derive(Default)]
pub struct LineTab {
    /// The command line in the user's editor, and where its text goes once the editor exits.
    editing: Option<(EditBuffer, Sender<io::Result<String>>)>,
    /// The directories the shell's prompts were in.
    directories: DirHistory,
}

impl LineTab {
    /// Edits `text` in the editor the shell names, run at its prompt (SCL-63). The edited text
    /// comes on `done` once the editor exits; the sender goes unused if the shell's prompt or
    /// the shell itself goes first.
    pub fn edit(
        &mut self,
        ctx: &mut Ctx,
        text: &str,
        done: Sender<io::Result<String>>,
    ) -> Result<(), String> {
        let shell = ctx
            .shell_name()
            .ok_or("The shell runs without integration.")?;
        let buffer = EditBuffer::create(text, Some(shell)).map_err(|e| e.to_string())?;
        let command = editor_line(ctx.editor(), buffer.path());
        ctx.run_at_prompt(&command)?;
        self.editing = Some((buffer, done));
        Ok(())
    }

    /// Moves through the directories the prompts were in, back or forth, and returns the one to
    /// go to; `None` when there is none (SCL-66). A directory on a slow file system counts as
    /// gone rather than hold up the terminal (SCL-09).
    pub fn directory_step(&mut self, back: bool) -> Option<PathBuf> {
        self.directories.step(back, |dir| {
            let dir = dir.to_owned();
            platform::fs::with_deadline(DIRECTORY_TIMEOUT, move || platform::fs::is_dir(&dir))
                .unwrap_or(false)
        })
    }

    /// Follows the shell: the edited line goes back once the editor exits, and each prompt's
    /// directory joins those visited.
    pub fn shell(&mut self, event: &ShellEvent) {
        match event {
            ShellEvent::ProgramFinished => {
                if let Some((buffer, done)) = self.editing.take() {
                    let _ = done.send(buffer.finish());
                }
            }
            ShellEvent::PromptStart | ShellEvent::Exited => self.editing = None,
            ShellEvent::Prompted { cwd: Some(cwd) } => self.directories.visit(cwd.clone()),
            ShellEvent::Prompted { cwd: None } => {}
        }
    }
}
