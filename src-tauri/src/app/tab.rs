//! A tab's work on its session's thread (§6 rule 6): the session's hook, which holds copy mode
//! (VIM-10 – VIM-14) and the smart command line's state of the tab (`LineTab`). The page's
//! commands reach it through `Sessions::call`, and `tab` finds it in the hook they are lent.

use std::any::Any;
use std::sync::Arc;

use alacritty_terminal::term::TermMode;

use super::copy_mode::{CopyCommand, CopyMode, Follow, Outcome};
use super::links::{check_link, Link};
use crate::command_line::line::LineTab;
use crate::platform;
use crate::session::hook::{Ctx, Hook, SessionTerm, ShellEvent};
use crate::session::shell::Scripts;
use crate::session::{FoundLink, Frame};
use crate::settings::Settings;

/// What App and UI and the smart command line keep of a tab, on its session's thread.
#[derive(Default)]
pub struct Tab {
    copy: Option<CopyMode>,
    /// Copy mode ended while the alternate screen showed: history's usual limit is put back once
    /// the main screen is back.
    restore_history: bool,
    /// Copy mode's cell in the view, kept across a resize.
    resizing_at: Option<(usize, usize)>,
    pub line: LineTab,
}

/// The shell integration a new tab's session gets from `scripts`: none while the smart command
/// line is off, so the shell starts as in any terminal (SCL-06, ARC-04), without waiting for the
/// scripts to be installed.
pub fn integration_for(
    settings: &Settings,
    scripts: impl FnOnce() -> Option<Arc<Scripts>>,
) -> Option<Arc<Scripts>> {
    settings.smart_command_line.then(scripts).flatten()
}

/// The tab in a session's hook: every session App starts has one.
pub fn tab(hook: &mut dyn Hook) -> &mut Tab {
    hook.as_any()
        .downcast_mut()
        .expect("every session App starts has a Tab for its hook")
}

impl Tab {
    /// Runs a copy mode command (VIM-10 – VIM-14).
    pub fn copy_mode(&mut self, ctx: &mut Ctx, command: CopyCommand) {
        let terminal = ctx.terminal();
        let mut term = terminal.all();
        if let CopyCommand::Enter { seq } = command {
            self.leave_copy(ctx, &mut term);
            ctx.close_find();
            self.copy = Some(CopyMode::enter(&mut term, seq, ctx.scrollback()));
            return;
        }
        if !self.follow_copy(ctx, &mut term) {
            return;
        }
        let Some(copy) = &mut self.copy else { return };
        match copy.apply(&mut term, command) {
            Outcome::Stay => {}
            Outcome::Leave => self.leave_copy(ctx, &mut term),
            Outcome::Yank(text) => {
                self.leave_copy(ctx, &mut term);
                if let Some(text) = text {
                    ctx.copy_to_clipboard(text);
                }
            }
            // `gx` shows what the link opens first (SEC-06).
            Outcome::Found { found, explicit } => {
                let link = FoundLink {
                    explicit,
                    text: found.text.clone(),
                    span: None,
                };
                let checked = check_link(link, ctx.current_dir(), ctx.home().to_owned());
                match checked {
                    Some(Link {
                        target,
                        refused: None,
                        ..
                    }) => copy.show_link(target, &found),
                    Some(Link {
                        refused: Some(err), ..
                    }) => copy.set_message(err),
                    None => copy.set_message(format!("Nothing to open at {}", found.text)),
                }
            }
            Outcome::Open(target) => {
                let home = ctx.home().to_owned();
                let cwd = ctx.current_dir().unwrap_or_else(|| home.clone());
                let _ = std::thread::Builder::new()
                    .name("open-link".into())
                    .spawn(move || {
                        if let Err(err) = platform::open::open(&target, &cwd, &home) {
                            eprintln!("{err}");
                        }
                    });
            }
        }
    }

    /// Keeps copy mode on its text as output arrives, or ends it when the screen it showed is
    /// gone. Returns whether copy mode is on.
    fn follow_copy(&mut self, ctx: &mut Ctx, term: &mut SessionTerm) -> bool {
        self.settle_history(ctx, term);
        let Some(copy) = &mut self.copy else {
            return false;
        };
        match copy.follow(term) {
            Follow::Stay(pushed) => {
                if pushed > 0 {
                    ctx.output_pushed();
                }
                true
            }
            Follow::Leave => {
                self.leave_copy(ctx, term);
                false
            }
        }
    }

    fn leave_copy(&mut self, ctx: &mut Ctx, term: &mut SessionTerm) {
        if let Some(copy) = self.copy.take() {
            self.restore_history |= copy.leave(term);
            ctx.redraw();
        }
        self.settle_history(ctx, term);
    }

    /// Puts history's usual limit back once the main screen copy mode raised it on shows again.
    fn settle_history(&mut self, ctx: &Ctx, term: &mut SessionTerm) {
        if self.restore_history && !term.mode().contains(TermMode::ALT_SCREEN) {
            term.grid_mut().update_history(ctx.scrollback());
            self.restore_history = false;
        }
    }
}

impl Hook for Tab {
    fn follow(&mut self, ctx: &mut Ctx, term: &mut SessionTerm) {
        self.follow_copy(ctx, term);
    }

    fn holds_view(&self) -> bool {
        self.copy.is_some()
    }

    fn resizing(&mut self, _ctx: &mut Ctx, term: &mut SessionTerm) {
        self.resizing_at = self.copy.as_ref().map(|copy| copy.view_cell(term));
    }

    fn resized(&mut self, _ctx: &mut Ctx, term: &mut SessionTerm) {
        if let (Some(copy), Some(cell)) = (&mut self.copy, self.resizing_at.take()) {
            copy.resized(term, cell);
        }
    }

    fn scrolled(&mut self, _ctx: &mut Ctx, term: &mut SessionTerm) {
        if let Some(copy) = &mut self.copy {
            copy.scrolled(term);
        }
    }

    fn release(&mut self, ctx: &mut Ctx, term: &mut SessionTerm) {
        self.leave_copy(ctx, term);
    }

    fn decorate(&mut self, term: &SessionTerm, frame: &mut Frame) {
        if let Some(copy) = &mut self.copy {
            if let Ok(status) = serde_json::to_value(copy.status(term)) {
                frame.overlays.insert("copy".into(), status);
            }
            (frame.matches, frame.focused) = copy.matches(term);
        }
    }

    fn shell(&mut self, _ctx: &mut Ctx, event: ShellEvent) {
        self.line.shell(&event);
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::super::copy_mode::Motion;
    use super::*;
    use crate::session::shell::prompt::State as LineState;
    use crate::session::testing::*;
    use crate::session::{window_size, Sessions};
    use crate::term_core::select::SelectionKind;

    /// Copy mode's `seq` and cursor, as the frame's overlay shows them.
    fn copy_status(overlays: &serde_json::Map<String, serde_json::Value>) -> Option<(u64, [usize; 2])> {
        let copy = overlays.get("copy")?;
        let at = |n: usize| copy["cursor"][n].as_u64().unwrap() as usize;
        Some((copy["seq"].as_u64().unwrap(), [at(0), at(1)]))
    }

    fn copy(session: &ShellSession, command: CopyCommand) {
        session
            .sessions
            .call(1, move |hook, ctx| tab(hook).copy_mode(ctx, command))
            .unwrap();
    }

    /// After two commands, `[[` goes back to the prompts they were typed at and `]]` comes back
    /// down (VIM-13).
    fn reaches_prompts_in_copy_mode(shell: &str, name: &str, files: &[(&str, &str)], prompt: &str) {
        let mut s = ShellSession::start_hooked(shell, name, files, Box::<Tab>::default());
        s.prompt_after(0);
        s.run("echo one");
        s.run("echo two");
        copy(&s, CopyCommand::Enter { seq: 1 });
        let back = || CopyCommand::Move {
            motion: Motion::PromptBack,
            count: 0,
        };
        copy(&s, back());
        copy(&s, back());
        // The row's text, without zsh's right prompt.
        let at = |s: &ShellSession, text: &str| {
            copy_status(&s.overlays).is_some_and(|(_, [row, col])| {
                let shown = s.screen[row].trim_end().trim_end_matches("[right]");
                col == prompt.len() && shown.trim_end() == text.trim_end()
            })
        };
        let first = format!("{prompt}echo one");
        s.until("the cursor on the first prompt", |s| at(s, &first));
        copy(
            &s,
            CopyCommand::Move {
                motion: Motion::PromptForward,
                count: 2,
            },
        );
        s.until("the cursor on the last prompt", |s| at(s, prompt));
        copy(&s, CopyCommand::Leave);
        s.until("copy mode to end", |s| copy_status(&s.overlays).is_none());
        s.exit();
    }

    /// AT-18 below the page: with the smart command line off, and Vim mode with it, a new tab's
    /// shell gets no integration and the tab is a plain terminal. Typing, editing keys, a paste,
    /// ⌃C, a full-screen program's own screen and a resize reach the shell and its programs as
    /// in any terminal; nothing is recorded; and the shell exits as usual.
    fn plain_terminal(shell: &str, files: &[(&str, &str)], prompt: &str) {
        let off = Settings {
            smart_command_line: false,
            ..Settings::default()
        };
        assert!(integration_for(&off, || panic!("no scripts are asked for")).is_none());
        let name = format!("{}-at-18", shell.rsplit('/').next().unwrap());
        let mut s = ShellSession::launch(shell, &name, files, false, false, Box::<Tab>::default());
        let shows_line = |s: &ShellSession, line: &str| s.text().lines().any(|l| l == line);
        s.until("the prompt", |s| s.text().ends_with(prompt));

        s.type_keys(b"echo $((6*7))\r");
        s.until("the answer", |s| shows_line(s, "42"));
        s.type_keys(b"echo wrong\x15echo right\r");
        s.until("the line typed after ⌃U", |s| shows_line(s, "right"));
        assert!(!shows_line(&s, "wrong"), "{}", s.text());

        s.sessions.paste(1, "echo pasted".into(), true).unwrap();
        s.type_keys(b"\r");
        s.until("the paste's output", |s| shows_line(s, "pasted"));

        // Well within the 10 s `until` allows, so ⌃C stopped it.
        s.type_keys(b"sleep 30\r");
        s.wait(Duration::from_millis(500));
        s.type_keys(b"\x03");
        s.type_keys(b"echo stopped\r");
        s.until("⌃C to stop sleep", |s| shows_line(s, "stopped"));

        s.type_keys(b"printf '\\033[?1049h\\033[Hfull screen'; read x; printf '\\033[?1049l'\r");
        s.until("the alternate screen", |s| s.text() == "full screen");
        s.type_keys(b"\r");
        s.until("the shell's own screen back", |s| shows_line(s, "stopped"));

        s.sessions.resize(1, window_size(60, 20, 8.0, 16.0)).unwrap();
        s.type_keys(b"stty size\r");
        s.until("the new size", |s| shows_line(s, "20 60"));

        assert_eq!(s.last_ran(), None, "nothing is recorded");
        assert_eq!(s.line.0, LineState::Unavailable, "the shell reports no prompts");
        s.exit();
    }

    #[test]
    fn at_18_zsh_is_a_plain_terminal_with_every_feature_off() {
        plain_terminal("/bin/zsh", &[(".zshrc", "PROMPT='plain%# '\n")], "plain%");
    }

    #[test]
    fn at_18_bash_is_a_plain_terminal_with_every_feature_off() {
        plain_terminal("/bin/bash", &[(".bash_profile", "PS1='plain$ '\n")], "plain$");
    }

    #[test]
    fn the_smart_command_line_on_asks_for_the_scripts() {
        let on = Settings::default();
        assert!(integration_for(&on, || None).is_none());
        let scripts = std::env::temp_dir().join(format!("twominal-tab-{}", std::process::id()));
        let installed = Arc::new(Scripts::install(scripts).unwrap());
        let given = integration_for(&on, || Some(installed.clone()));
        assert!(given.is_some_and(|given| Arc::ptr_eq(&given, &installed)));
    }

    #[test]
    fn zsh_prompts_are_reached_in_copy_mode() {
        reaches_prompts_in_copy_mode("/bin/zsh", "zsh-copy", &[(".zshrc", ZSHRC)], "% ");
    }

    #[test]
    fn bash_prompts_are_reached_in_copy_mode() {
        let files = [(".bash_profile", BASH_PROFILE), ("history", "earlier\n")];
        reaches_prompts_in_copy_mode("/bin/bash", "bash-copy", &files, "$ ");
    }

    /// Runs programs at `shell`'s prompt as ⌥H and ⌥E do (SCL-63, SCL-64): each has the terminal
    /// and its keys, then the shell gives back the same line, at the same prompt. The editor is
    /// the one the shell's `VISUAL` names, and what it leaves comes back. The directories the
    /// prompt was in can be gone back through (SCL-66).
    fn programs_run_beside_the_line(shell: &str, files: &[(&str, &str)]) {
        let name = format!("{}-program", shell.rsplit('/').next().unwrap());
        let edit = "#!/bin/sh\ncp \"$1\" \"$HOME/seen\"\nprintf 'echo edited' > \"$1\"\n";
        let files: Vec<(&str, &str)> = files.iter().copied().chain([("edit", edit)]).collect();
        let mut session = ShellSession::start_hooked(shell, &name, &files, Box::<Tab>::default());
        session.prompt_after(0);
        session.run("chmod +x edit; export VISUAL=\"$HOME/edit\" EDITOR=nowhere; mkdir sub");
        session.last_ran();
        let seq = session.line.1;
        // A quick program may be done before the line was ever seen to go: what it did shows it
        // ran, then the same line is back, and stays.
        let back = |session: &mut ShellSession, what: &str, ran: &dyn Fn(&ShellSession) -> bool| {
            session.until(what, |s| ran(s));
            session.until("the line back", |s| s.line == (LineState::Prompt, seq));
            session.wait(Duration::from_millis(200));
            assert_eq!(session.line, (LineState::Prompt, seq), "{}", session.text());
        };

        // The keys typed meanwhile are the program's.
        let read = "printf x > started; read -r typed; printf %s \"$typed\" > typed";
        session.sessions.run_at_prompt(1, read.into()).unwrap();
        if !cfg!(target_os = "macos") {
            // An Enter typed before the program set the terminal to read lines stays a CR on
            // Linux, where macOS reads what waits again, so `read` would wait on. No one types
            // that fast: here the keys come once it has started.
            session.until("the program to start", |s| s.read("started") == "x");
        }
        session.type_keys(b"to the program\r");
        back(&mut session, "the program to read", &|s| {
            s.read("typed") == "to the program"
        });

        let (done, edited) = mpsc::channel();
        let text = "echo one\necho 'two'".to_owned();
        session
            .sessions
            .ask_hook(1, move |hook, ctx| tab(hook).line.edit(ctx, &text, done))
            .unwrap()
            .unwrap();
        back(&mut session, "the editor", &|s| !s.read("seen").is_empty());
        let edited = edited
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(edited, "echo edited");
        assert_eq!(session.read("seen").trim_end(), "echo one\necho 'two'");
        assert_eq!(session.last_ran(), None, "nothing went into the history");

        // Back through the directories, and forth.
        let step = |session: &ShellSession, back: bool| {
            session
                .sessions
                .ask_hook(1, move |hook, _| tab(hook).line.directory_step(back))
        };
        let home = session.home.canonicalize().unwrap();
        session.run("cd sub");
        assert_eq!(step(&session, true), Ok(Some(home.clone())));
        session.run("cd ..");
        assert_eq!(step(&session, false), Ok(Some(home.join("sub"))));
        assert_eq!(step(&session, false), Ok(None));
        session.exit();
    }

    #[test]
    fn zsh_runs_programs_beside_the_line() {
        programs_run_beside_the_line("/bin/zsh", &[(".zshrc", ZSHRC)]);
    }

    #[test]
    fn bash_runs_programs_beside_the_line() {
        let files = [(".bash_profile", BASH_PROFILE), ("history", "earlier\n")];
        programs_run_beside_the_line("/bin/bash", &files);
    }

    /// AT-13 through the session: what a search found is copied by line, and copy mode ends. All
    /// the while, output goes on and the view stays on the text (VIM-10).
    #[test]
    fn at_13_copy_mode_copies_the_line_a_search_found() {
        let sessions = Sessions::default();
        let (clip_tx, clipboard) = mpsc::channel();
        let script =
            "printf 'make\\nmain.c:3: error: boom\\n1 warning\\n'; read x; seq 1 50; sleep 5";
        let mut options = options(program("/bin/sh", &["-c", script]));
        options.clipboard = Box::new(move |text| {
            let _ = clip_tx.send(text);
        });
        options.hook = Box::<Tab>::default();
        let rx = spawn_with(&sessions, options);
        let row = |frame: &Frame, n: usize| {
            frame
                .lines
                .iter()
                .find(|row| row.0 == n)
                .map(|row| row.1.iter().map(|run| run.1.as_str()).collect::<String>())
        };
        frame_where(&rx, |frame| row(frame, 2).as_deref() == Some("1 warning"));
        let copy = |command: CopyCommand| {
            sessions
                .call(1, move |hook, ctx| tab(hook).copy_mode(ctx, command))
                .unwrap()
        };
        copy(CopyCommand::Enter { seq: 7 });
        let frame = frame_where(&rx, |frame| copy_status(&frame.overlays).is_some());
        assert_eq!(copy_status(&frame.overlays), Some((7, [3, 0])));

        sessions.input(1, b"\r".to_vec()).unwrap();
        frame_where(&rx, |frame| frame.new_output);
        sessions.set_visible(1, true).unwrap();
        let frame = frame_where(&rx, |frame| frame.full);
        assert_eq!(
            row(&frame, 0).as_deref(),
            Some("make"),
            "the view held still"
        );
        assert!(frame.offset > 0 && copy_status(&frame.overlays).is_some());

        copy(CopyCommand::Search {
            pattern: "error".into(),
            backward: true,
            count: 0,
        });
        copy(CopyCommand::Visual {
            kind: SelectionKind::Line,
        });
        copy(CopyCommand::Yank {
            motion: None,
            count: 0,
        });
        let copied = clipboard.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(copied, "main.c:3: error: boom");
        let frame = frame_where(&rx, |frame| copy_status(&frame.overlays).is_none());
        assert_eq!(frame.selection, None);
        sessions.close(1);
    }

    /// Half a wide character deleted, then copy mode searching for it and a resize to one column
    /// and back: nothing panics, and the session goes on.
    #[test]
    fn copy_mode_survives_half_a_wide_character_and_a_narrow_window() {
        let sessions = Sessions::default();
        let mut options = options(program(
            "/bin/sh",
            &["-c", "printf '\\033[H中\\033[H\\033[Pok\\033[H'; sleep 30"],
        ));
        options.hook = Box::<Tab>::default();
        let rx = spawn_with(&sessions, options);
        shows(&rx, "ok");
        let copy = |command: CopyCommand| {
            sessions
                .call(1, move |hook, ctx| tab(hook).copy_mode(ctx, command))
                .unwrap()
        };
        copy(CopyCommand::Enter { seq: 1 });
        copy(CopyCommand::Search {
            pattern: "中".into(),
            backward: true,
            count: 2,
        });
        sessions.resize(1, window_size(1, 3, 8.0, 16.0)).unwrap();
        sessions.resize(1, window_size(40, 5, 8.0, 16.0)).unwrap();
        let alive = sessions.ask_hook(1, |hook, _| tab(hook).holds_view());
        assert!(alive.is_ok());
        while let Ok(event) = rx.try_recv() {
            assert!(!matches!(event, crate::session::SessionEvent::Failed));
        }
        sessions.close(1);
    }
}
