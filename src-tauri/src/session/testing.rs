//! What tests of sessions share, here and in the components that plug into a session through
//! its hook: sessions started as the page starts them, and a shell started like the login shell
//! in a home of its own.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::hook::{Hook, NoHook};
use super::shell::prompt::State as LineState;
use super::shell::Scripts;
use super::*;
use crate::settings::theme::TerminalColors;
use crate::term_core::{self, Palette};

pub fn options(launch: Launch) -> SpawnOptions {
    SpawnOptions {
        size: window_size(40, 5, 8.0, 16.0),
        cwd: std::env::temp_dir(),
        launch,
        scrollback: 100,
        allow_clipboard_writes: true,
        clipboard: Box::new(|_| panic!("unexpected clipboard write")),
        app_name: "Twominal".into(),
        app_version: "0.0.0".into(),
        palette: test_palette(),
        dark: true,
        integration: None,
        on_command: None,
        private: false,
        hook: Box::new(NoHook),
    }
}

pub fn test_colors() -> TerminalColors {
    TerminalColors {
        fg: [0xd9, 0xdc, 0xe3],
        bg: [0x16, 0x18, 0x1d],
        cursor: [0xe8, 0xb0, 0x4a],
        ansi: std::array::from_fn(|n| [n as u8 * 16, 0x80, 0x40]),
    }
}

pub fn test_palette() -> Palette {
    palette(&test_colors())
}

pub fn program(program: &str, args: &[&str]) -> Launch {
    Launch::Program(
        program.into(),
        args.iter().map(|arg| arg.to_string()).collect(),
    )
}

/// Starts a session whose frames are taken in as soon as they come, as the page takes them.
pub fn spawn_with(sessions: &Sessions, options: SpawnOptions) -> Receiver<SessionEvent> {
    let (tx, rx) = mpsc::channel();
    let worker: Arc<std::sync::OnceLock<Sender<WorkerMsg>>> = Arc::default();
    let acknowledge = worker.clone();
    let sink: Sink = Arc::new(move |event| {
        if let (SessionEvent::Frame(_), Some(worker)) = (&event, acknowledge.get()) {
            let _ = worker.send(WorkerMsg::FrameShown);
        }
        let _ = tx.send(event);
    });
    let id = sessions.spawn("win-test", options, sink).unwrap();
    // A frame before this goes unacknowledged; the next comes after `FRAME_ACK_TIMEOUT`.
    let _ = worker.set(sessions.worker(id).unwrap());
    rx
}


pub fn spawn(sessions: &Sessions, program_name: &str, args: &[&str]) -> Receiver<SessionEvent> {
    spawn_with(sessions, options(program(program_name, args)))
}

pub fn collect_until_exit(rx: &Receiver<SessionEvent>) -> (String, Option<i32>) {
    collect_until_exit_with(rx, |_| {})
}

/// As `collect_until_exit`, handing `other` every event but the frames and the end.
pub fn collect_until_exit_with(
    rx: &Receiver<SessionEvent>,
    mut other: impl FnMut(SessionEvent),
) -> (String, Option<i32>) {
    let mut text = String::new();
    loop {
        match rx
            .recv_timeout(Duration::from_secs(10))
            .expect("session should exit")
        {
            SessionEvent::Frame(frame) => {
                for row in frame.screen.lines {
                    text.extend(row.1.into_iter().map(|run| run.1));
                    text.push('\n');
                }
            }
            SessionEvent::Exited { code } => return (text, code),
            SessionEvent::Failed => panic!("the session failed"),
            event @ (SessionEvent::Title(_)
            | SessionEvent::Bell
            | SessionEvent::Ready
            | SessionEvent::CommandLine { .. }
            | SessionEvent::ConfirmPaste { .. }) => other(event),
        }
    }
}

/// Waits for a frame from `rx` that shows `text`.
pub fn shows(rx: &Receiver<SessionEvent>, text: &str) -> Frame {
    frame_where(rx, |frame| {
        frame.lines.iter().any(|row| {
            row.1
                .iter()
                .map(|run| run.1.as_str())
                .collect::<String>()
                .contains(text)
        })
    })
}

/// The next frame that `matches`, within 10 s.
pub fn frame_where(rx: &Receiver<SessionEvent>, matches: impl Fn(&Frame) -> bool) -> Frame {
    loop {
        match rx
            .recv_timeout(Duration::from_secs(10))
            .expect("a matching frame should arrive")
        {
            SessionEvent::Frame(frame) if matches(&frame) => return *frame,
            SessionEvent::Exited { .. } => panic!("the session exited first"),
            _ => {}
        }
    }
}

/// A shell started like the login shell, in a home of its own, as the smart command line
/// sees it.
pub struct ShellSession {
    pub sessions: Sessions,
    pub rx: Receiver<SessionEvent>,
    pub home: PathBuf,
    pub screen: Vec<String>,
    pub line: (LineState, u32),
    /// Copy mode as the last frame showed it.
    pub overlays: serde_json::Map<String, serde_json::Value>,
    /// The commands the smart command line ran, with the shell's directory.
    pub ran: Receiver<(String, Option<PathBuf>)>,
}

impl ShellSession {
    /// Starts `shell` in a new home holding `files`, with integration or without.
    pub fn start(shell: &str, name: &str, files: &[(&str, &str)], integrated: bool) -> Self {
        Self::start_with(shell, name, files, integrated, false)
    }

    /// The same, with integration and `hook` (§6 rule 6).
    pub fn start_hooked(
        shell: &str,
        name: &str,
        files: &[(&str, &str)],
        hook: Box<dyn Hook>,
    ) -> Self {
        Self::launch(shell, name, files, true, false, hook)
    }

    /// The same, in a private tab or not (SCL-45).
    pub fn start_with(
        shell: &str,
        name: &str,
        files: &[(&str, &str)],
        integrated: bool,
        private: bool,
    ) -> Self {
        Self::launch(shell, name, files, integrated, private, Box::new(NoHook))
    }

    /// Starts `shell` as `start_with` does, with `hook`.
    pub fn launch(
        shell: &str,
        name: &str,
        files: &[(&str, &str)],
        integrated: bool,
        private: bool,
        hook: Box<dyn Hook>,
    ) -> Self {
        let base =
            std::env::temp_dir().join(format!("twominal-scl-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        for (file, text) in files {
            std::fs::write(home.join(file), text).unwrap();
        }
        let home_text = home.to_string_lossy().into_owned();
        let mut env = vec![("HOME".into(), home_text.clone())];
        // zsh reads its files from ZDOTDIR; with integration, Twominal's own comes first.
        if shell.ends_with("zsh") {
            let zdotdir = if integrated {
                "TWOMINAL_ZDOTDIR"
            } else {
                "ZDOTDIR"
            };
            env.push((zdotdir.into(), home_text));
        }
        let launch = Launch::Direct {
            shell: shell.into(),
            env,
        };
        let mut options = options(launch);
        options.size = window_size(100, 24, 8.0, 16.0);
        options.cwd = home.clone();
        options.integration =
            integrated.then(|| Arc::new(Scripts::install(base.join("scripts")).unwrap()));
        let (ran_tx, ran) = mpsc::channel();
        options.on_command = Some(Arc::new(move |_, text, cwd| {
            let _ = ran_tx.send((text.to_owned(), cwd));
        }));
        options.private = private;
        options.hook = hook;
        let sessions = Sessions::default();
        let rx = spawn_with(&sessions, options);
        Self {
            sessions,
            rx,
            home,
            screen: Vec::new(),
            line: (LineState::Starting, 0),
            overlays: serde_json::Map::new(),
            ran,
        }
    }

    /// Takes events, keeping the screen and the line, until `done`; fails after 10 s.
    pub fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(SessionEvent::Frame(frame)) => self.apply(&frame),
                Ok(SessionEvent::CommandLine { state, seq }) => self.line = (state, seq),
                Ok(SessionEvent::Exited { .. }) => {
                    panic!("exited waiting for {what}:\n{}", self.text())
                }
                Ok(_) => {}
                Err(_) => panic!(
                    "no {what}; the line is {:?}, the screen:\n{}",
                    self.line,
                    self.text()
                ),
            }
        }
    }

    /// Takes the events of the next `time`.
    pub fn wait(&mut self, time: Duration) {
        let until = Instant::now() + time;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(left) {
                Ok(SessionEvent::Frame(frame)) => self.apply(&frame),
                Ok(SessionEvent::CommandLine { state, seq }) => self.line = (state, seq),
                Ok(_) | Err(_) => {}
            }
        }
    }

    pub fn apply(&mut self, frame: &Frame) {
        self.overlays = frame.overlays.clone();
        self.screen.resize(frame.rows, String::new());
        if frame.full {
            self.screen.iter_mut().for_each(String::clear);
        }
        for term_core::Row(row, runs) in &frame.lines {
            let mut text = String::new();
            for run in runs {
                while text.chars().count() < run.0 {
                    text.push(' ');
                }
                text.push_str(&run.1);
            }
            self.screen[*row] = text;
        }
    }

    pub fn text(&self) -> String {
        let rows: Vec<&str> = self.screen.iter().map(|row| row.trim_end()).collect();
        rows.join("\n").trim_end().to_owned()
    }

    /// Waits for a prompt numbered after `seq` and returns its number.
    pub fn prompt_after(&mut self, seq: u32) -> u32 {
        self.until("prompt", |s| {
            s.line.0 == LineState::Prompt && s.line.1 > seq
        });
        self.line.1
    }

    /// Acts at the prompt last heard of.
    pub fn act(&self, action: LineAction) -> Result<(), String> {
        self.act_at(self.line.1, action)
    }

    pub fn act_at(&self, seq: u32, action: LineAction) -> Result<(), String> {
        self.sessions
            .request(1, |reply| WorkerMsg::CommandLine {
                seq,
                action,
                reply: Some(reply),
            })
            .unwrap()
    }

    /// Runs `text` from the smart command line and waits for the next prompt.
    pub fn run(&mut self, text: &str) {
        let seq = self.line.1;
        self.act(LineAction::Run { text: text.into() }).unwrap();
        self.prompt_after(seq);
    }

    pub fn type_keys(&self, bytes: &[u8]) {
        self.sessions
            .send(1, WorkerMsg::Input(bytes.to_vec()))
            .unwrap();
    }

    pub fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.home.join(file)).unwrap_or_default()
    }

    /// The command the smart command line ran last, and where, if it ran one since asked.
    pub fn last_ran(&self) -> Option<(String, Option<PathBuf>)> {
        self.ran.try_iter().last()
    }

    /// The session's `PATH` as the shell reported it.
    pub fn shell_path(&self) -> String {
        self.sessions.shell_path(1).unwrap_or_default()
    }

    /// The session's aliases, functions, builtins and options as the shell reported them.
    pub fn names(&self) -> Arc<ShellNames> {
        self.sessions.shell_names(1).expect("the shell's names")
    }

    pub fn exit(self) {
        self.type_keys(b"exit\r");
        collect_until_exit(&self.rx);
    }

}

pub const ZSHRC: &str = r#"
PS1=$'first line\n%# '
RPROMPT='[right]'
path=($HOME/bin $path)
HISTFILE=$HOME/history
HISTSIZE=100
SAVEHIST=100
setopt inc_append_history
# Stands in for an autosuggestion plugin: a suggestion after any text on the line.
alias ll='ls -l'
mkcd() { mkdir -p $1 && cd $1 }
setopt autocd
__suggest() { POSTDISPLAY=${BUFFER:+ (suggestion)} }
__unsuggest() { POSTDISPLAY= }
autoload -Uz add-zle-hook-widget
add-zle-hook-widget line-pre-redraw __suggest
add-zle-hook-widget line-finish __unsuggest
"#;

pub const BASH_PROFILE: &str = r#"
PS1='first line\n\$ '
PATH=$HOME/bin:$PATH
HISTFILE=$HOME/history
# Ends with `;`, as many do.
PROMPT_COMMAND='history -a;'
alias ll='ls -l'
mkcd() { mkdir -p "$1" && cd "$1"; }
"#;
