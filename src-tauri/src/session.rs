//! Sessions: one shell on a pseudo-terminal per tab.
//!
//! Each session has two threads. alacritty's event loop does the PTY I/O and parsing. A worker
//! owns everything else: it is the only thread that locks the terminal on our side, paces frames
//! to the renderer, answers terminal queries, keeps the title up to date, and holds the
//! selection and Find state. Commands only send messages to the worker, so they never block on
//! the terminal lock and keep their order; the few that need an answer wait for the worker's
//! reply.
//!
//! Between the pseudo-terminal and the parser sit the query filter (THM-07, VIM-20, VIM-22) and the
//! prompt-marker filter (A-02), whose findings reach the worker ahead of anything the parser
//! makes of the same output. The worker follows the shell from prompt to prompt, and hands it
//! what the smart command line finished (§4.6).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::ops::DerefMut;
use std::os::fd::{AsRawFd, RawFd};
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, State as LoopState};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Line, Point};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::search::{Match, RegexSearch};
use alacritty_terminal::term::{Config, Osc52, TermMode};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle};
use alacritty_terminal::Term;
use polling::{Event as PollEvent, PollMode, Poller};
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, State, WebviewWindow};

use crate::copy_mode::{CopyCommand, CopyMode, Follow, Outcome};
use crate::directories::DirHistory;
use crate::editor::{editor_line, EditBuffer};
use crate::perf;
use crate::platform::{self, Command, PtySpec};
use crate::settings::SettingsStore;
use crate::shell::markers::{Marker, MarkerFilter};
use crate::shell::names::ShellNames;
use crate::shell::prompt::{PromptTracker, State as LineState};
use crate::shell::{self, Adapter, Scripts};
use crate::term_core::find::{self, FindStatus};
use crate::term_core::keyboard::{self, KeyboardModes};
use crate::term_core::links::{self, Target};
use crate::term_core::osc::OscLimit;
use crate::term_core::queries::{self, QueryFilter, Request};
use crate::term_core::select::{self, SelectionKind};
use crate::term_core::{self, Frame, Palette, Size, Span};
use crate::title::{TitleState, Titles};

/// Minimum time between two frames of one session.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
/// How long a frame may go unacknowledged before the next is sent all the same. The page says
/// when it has taken each frame in, and the next waits for that, so frames never queue up in
/// the page ahead of typing (PERF-05, PERF-06); this covers a page that stops saying.
const FRAME_ACK_TIMEOUT: Duration = Duration::from_millis(250);
/// How soon after output the foreground process and directory are checked again.
const ACTIVE_POLL: Duration = Duration::from_millis(250);
/// How often they are checked while the session is quiet.
const IDLE_POLL: Duration = Duration::from_secs(1);
/// Find counts its matches again once output has stopped for this long…
const RECOUNT_QUIET: Duration = Duration::from_millis(250);
/// …or has gone on for this long since the count went out of date.
const RECOUNT_STALE: Duration = Duration::from_secs(1);
/// How long a new search counts before it answers; it counts on afterwards (PERF-09).
const FIND_REPLY_BUDGET: Duration = Duration::from_millis(10);
/// How long a command waits for the worker to answer.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long looking at a directory ⌥← or ⌥→ might go to may take (SCL-66).
const DIRECTORY_TIMEOUT: Duration = Duration::from_millis(200);
/// How often a starting session checks whether its shell waits at the prompt.
const READY_POLL: Duration = Duration::from_millis(25);
/// A shell without a line editor counts as ready once it holds the terminal and has printed
/// nothing for this long.
const READY_QUIET: Duration = Duration::from_secs(1);
/// Any session counts as ready this long after it started, so typed keys are never held for long.
const READY_AT_LATEST: Duration = Duration::from_secs(5);
/// A shell started with integration that waits this long at its first prompt without a marker
/// runs without it: a startup file must have undone it (SCL-03).
const CONFIRM_GRACE: Duration = Duration::from_secs(1);
/// Bells closer together than this ring once, as the tab rings no faster: a flood of them can't
/// keep the main thread, which every window shares, busy (REL-01).
const BELL_INTERVAL: Duration = Duration::from_millis(100);
/// Titles a program sets go to the tab at most this often, the latest winning (REL-01).
const TITLE_INTERVAL: Duration = Duration::from_millis(50);
/// Answers to a program's queries are dropped while more than this many bytes for it wait to be
/// written, as when it asks without reading the answers: they would pile up without end
/// (REL-01). What the user types is never dropped.
const MAX_UNWRITTEN: u64 = 1 << 20;

/// What a new session runs.
pub enum Launch {
    /// The user's login shell, or this shell instead when Settings override it (SI-01).
    LoginShell(Option<PathBuf>),
    /// A program and its arguments, run as they are.
    #[cfg_attr(not(test), allow(dead_code))]
    Program(String, Vec<String>),
    /// A shell set up like the login shell, but run directly with variables of its own, such as
    /// a home of its own.
    #[cfg(test)]
    Direct {
        shell: PathBuf,
        env: Vec<(String, String)>,
    },
}

/// Messages from a session to its tab.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SessionEvent {
    /// Boxed: a frame is far bigger than the other events.
    Frame(Box<Frame>),
    Title(Titles),
    Bell,
    /// The shell waits for input, once per session and never after `Exited` (SPL-03). Keys typed
    /// before this are held by the tab, so they reach the prompt instead of being echoed ahead of
    /// it (SPL-04).
    Ready,
    Exited {
        code: Option<i32>,
    },
    /// The session stopped on a failure of Twominal's own, such as a bug its output met, and
    /// its shell was hung up. Other sessions go on (REL-02); a report was kept (REL-05).
    Failed,
    /// Where the shell stands for the smart command line, sent after the frame that shows it
    /// whenever it changes. `seq` numbers the prompts the smart command line edits.
    CommandLine {
        state: LineState,
        seq: u32,
    },
    /// A paste of `lines` lines waits for the user's word: the program would run each line as it
    /// arrived, having never asked for bracketed paste (SEC-04).
    ConfirmPaste {
        text: String,
        lines: usize,
    },
}

/// What the smart command line asks of the shell waiting at its prompt.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LineAction {
    /// Run this command (SCL-04).
    Run { text: String },
    /// Put this line on the shell's own line editor, the cursor between `before` and `after`,
    /// then send `key`: the shell edits the rest of this line (REL-04).
    HandOff {
        before: String,
        after: String,
        key: String,
    },
    /// Send a key that leaves the line alone, such as ⌃L.
    Key { key: String },
}

/// Where a tab takes in its session's events.
type Sink = Arc<dyn Fn(SessionEvent) + Send + Sync>;

/// Where a session's events go: to its tab, or nowhere while the tab moves to another window
/// (USA-02). Shared by the worker and what watches over it, which tells the tab if the worker
/// fails. Each event is sent under the lock, so none slips past a move as it starts or ends.
struct Outlet(Mutex<Route>);

enum Route {
    /// To the tab. A tab that has just moved takes no frame until a full one, which draws all
    /// of the screen in its new view.
    Live { sink: Sink, full_only: bool },
    /// The tab is on its way to another window; `prior` is where it was. Of what happens
    /// meanwhile, only whether the session failed, or rang, is kept to tell the tab; the worker
    /// gives the rest again once the tab arrives.
    Parked {
        prior: Sink,
        failed: bool,
        rang: bool,
    },
}

impl Outlet {
    fn new(sink: Sink) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Route::Live {
            sink,
            full_only: false,
        })))
    }

    fn send(&self, event: SessionEvent) {
        let mut route = lock(&self.0);
        match &mut *route {
            Route::Live { sink, full_only } => {
                if let SessionEvent::Frame(frame) = &event {
                    if *full_only && !frame.full {
                        return;
                    }
                    *full_only = false;
                }
                sink(event);
            }
            Route::Parked { failed, rang, .. } => match event {
                SessionEvent::Failed => *failed = true,
                SessionEvent::Bell => *rang = true,
                _ => {}
            },
        }
    }

    fn park(&self) {
        let mut route = lock(&self.0);
        if let Route::Live { sink, .. } = &*route {
            *route = Route::Parked {
                prior: sink.clone(),
                failed: false,
                rang: false,
            };
        }
    }

    /// Ends a move: events go to `sink`, or to where they went before. Whether the session
    /// failed, and whether it rang, meanwhile.
    fn resume(&self, sink: Option<Sink>) -> (bool, bool) {
        let mut route = lock(&self.0);
        let Route::Parked {
            prior,
            failed,
            rang,
        } = &*route
        else {
            return (false, false);
        };
        let (failed, rang) = (*failed, *rang);
        *route = Route::Live {
            full_only: sink.is_some(),
            sink: sink.unwrap_or_else(|| prior.clone()),
        };
        (failed, rang)
    }
}
/// Receives text that a program put on the clipboard (OSC 52).
type ClipboardSink = Box<dyn Fn(String) + Send>;
/// Told of each command the smart command line runs, with the shell's directory.
pub type CommandSink = Arc<dyn Fn(&str, Option<PathBuf>) + Send + Sync>;

/// Where every session tells of the commands the smart command line runs: the history, as the
/// app wires it up, so sessions need not know of it.
pub struct CommandLog(pub CommandSink);

enum WorkerMsg {
    Term(Event),
    Input(Vec<u8>),
    /// Bytes for the program that are not typing, such as mouse reports: the view stays put.
    Report(Vec<u8>),
    /// Text the user pasted, `confirmed` once they said a paste that would run line by line
    /// may go (SEC-04).
    Paste {
        text: String,
        confirmed: bool,
    },
    Resize(WindowSize),
    /// A scroll on the user's behalf, numbered by the page when it wants to see it applied.
    Scroll(Scroll, Option<u32>),
    Visible(bool),
    /// The page has taken in the last frame sent.
    FrameShown,
    Focus(bool),
    Select {
        kind: SelectionKind,
        row: usize,
        col: usize,
        right: bool,
    },
    ExtendSelection {
        row: usize,
        col: usize,
        right: bool,
    },
    ClearSelection,
    SelectAll,
    Copy(Sender<Option<String>>),
    /// A copy mode key, as the page read it (VIM-10 – VIM-14).
    CopyMode(CopyCommand),
    Find {
        query: String,
        case_sensitive: bool,
        reply: Sender<FindStatus>,
    },
    FindStep {
        up: bool,
        reply: Sender<FindStatus>,
    },
    FindClose,
    LinkAt {
        row: usize,
        col: usize,
        reply: Sender<Option<FoundLink>>,
    },
    /// The effective theme changed (THM-02): the colours programs see, and whether it is dark.
    Palette {
        palette: Palette,
        dark: bool,
    },
    /// The settings changed how much scrollback to keep (TERM-07), or whether programs may write
    /// the clipboard (SEC-05).
    Options {
        scrollback: usize,
        clipboard_writes: bool,
    },
    /// A program asked something the session answers itself, or changed a mode it follows
    /// (THM-07, VIM-20, VIM-22). A query that reads the terminal holds up the output after it
    /// until the worker drops the `Resume`.
    Query(Request, Option<Resume>),
    /// The shell marked a prompt or command (A-02).
    Marker(Marker),
    /// The smart command line finished with its line. Only tests wait for the answer.
    CommandLine {
        /// The prompt the action is for: at any other, it does nothing.
        seq: u32,
        action: LineAction,
        reply: Option<Sender<Result<(), String>>>,
    },
    /// The smart command line has the shell run a program at its prompt (SCL-63, SCL-64).
    Program {
        program: Program,
        reply: Sender<Result<(), String>>,
    },
    /// ⌥← or ⌥→ on an empty line: the directory to go to (SCL-66).
    DirectoryStep {
        back: bool,
        reply: Sender<Option<PathBuf>>,
    },
    /// The event loop's thread is ending on a panic: the session has failed.
    PtyFailed,
    Close,
    /// The session's tab has moved to another window, whose view shows it at `size` (USA-02):
    /// what the tab knew is told again, as the old window's channel may have swallowed some.
    Attached {
        size: WindowSize,
        visible: bool,
    },
    /// A bug in the worker, for tests of what one does.
    #[cfg(test)]
    Panic,
    /// Lets a test look into the worker.
    #[cfg(test)]
    Peek(Box<dyn FnOnce(&mut Worker) + Send>),
}

/// The lock's data, even if a thread panicked while holding it: what each lock here guards is a
/// plain value, never left half changed, and a panic in one session must not spread to the
/// others through a lock they share (REL-02).
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tells the tab, once, that its session failed (REL-02), and hangs up its shell: the event
/// loop stops, and the pseudo-terminal goes with it. Kept apart from the worker, so it works
/// when the worker itself is what panicked.
#[derive(Clone)]
struct Failure {
    outlet: Arc<Outlet>,
    pty: EventLoopSender,
    exited: Arc<AtomicBool>,
    reported: Arc<AtomicBool>,
}

impl Failure {
    fn report(&self) {
        if self.reported.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.pty.send(Msg::Shutdown);
        self.exited.store(true, Ordering::SeqCst);
        self.outlet.send(SessionEvent::Failed);
    }
}

/// The terminal, shared with the event loop's thread. The worker reaches it only through locks
/// that first repair what alacritty_terminal's own code can't take (REL-01): the screen on every
/// lock, and the whole grid, scrollback included, for what may read that.
#[derive(Clone)]
struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    /// Counts the reads that handed output on to the parser.
    output: Arc<AtomicU64>,
    /// The count when the whole grid was last repaired.
    repaired: Arc<AtomicU64>,
}

impl Terminal {
    /// Locked, for what reads or changes the screen alone.
    fn screen(&self) -> impl DerefMut<Target = Term<Listener>> + '_ {
        self.lock(|_| false)
    }

    /// Locked, for what may read the scrollback.
    fn all(&self) -> impl DerefMut<Target = Term<Listener>> + '_ {
        self.lock(|_| true)
    }

    /// Locked, with the whole grid repaired too if `whole` says the lock reads the scrollback.
    fn lock(
        &self,
        whole: impl FnOnce(&Term<Listener>) -> bool,
    ) -> impl DerefMut<Target = Term<Listener>> + '_ {
        // Output counted by now has been parsed once the lock is ours: the event loop's thread
        // holds the terminal's lease from before it reads until it has parsed what it read.
        let before = self.output.load(Ordering::SeqCst);
        let mut term = self.term.lock();
        term_core::repair::screen(&mut term);
        if whole(&term)
            && self.output.load(Ordering::SeqCst) != self.repaired.load(Ordering::SeqCst)
        {
            term_core::repair::all(&mut term);
            // Output counted since may be parsed only later: it is repaired at the next look.
            self.repaired.store(before, Ordering::SeqCst);
        }
        term
    }
}

/// The thread of alacritty's event loop, which reads the pseudo-terminal and parses its output.
type PtyThread = JoinHandle<(EventLoop<FilteredPty, Listener>, LoopState)>;

/// Lets go of the event loop's thread without waiting on it. What it returns owns the
/// pseudo-terminal, which waits for the shell to end as it is dropped: that is done on a thread
/// of its own, as it would have been on the event loop's.
fn let_go(thread: PtyThread) {
    let _ = std::thread::Builder::new()
        .name("pty-reaper".into())
        .spawn(move || drop(thread.join()));
}

/// A program the smart command line has the shell run at its prompt, with the terminal, after
/// which it takes back its line as it was (SCL-63, SCL-64).
pub enum Program {
    /// A command Twominal made, such as `man ls`.
    Run(String),
    /// The user's editor on `text`. The edited text comes on `done` once the editor exits; the
    /// sender goes unused if the shell's prompt or the shell itself goes first.
    Edit {
        text: String,
        done: Sender<io::Result<String>>,
    },
}

/// Forwards terminal events to the worker. alacritty sends some of them while holding the
/// terminal lock, so this must never lock the terminal itself.
#[derive(Clone)]
struct Listener(Sender<WorkerMsg>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(WorkerMsg::Term(event));
    }
}

/// The pseudo-terminal as alacritty's event loop sees it: the same, except that its output
/// passes the query and prompt-marker filters on the way to the parser, and that what can't reach
/// a program that has gone is dropped.
struct FilteredPty {
    /// First, so that on a panic, the worker hears of it before `pty` waits for the shell.
    reader: FilteredReader,
    pty: Pty,
    writer: PtyWriter,
}

/// Writes to the master side. Once no program has the terminal open, as when one exits just after
/// a query, a write fails, and alacritty's event loop would stop on that before it reports the
/// exit: the bytes, which have nowhere to go, are dropped instead.
struct PtyWriter {
    file: File,
    /// Counts the bytes written, or dropped, for the worker to tell how many still wait.
    written: Arc<AtomicU64>,
}

impl Write for PtyWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let wrote = match self.file.write(buf) {
            Err(err) if platform::terminal_closed(&err) => Ok(buf.len()),
            result => result,
        };
        if let Ok(n) = wrote {
            self.written.fetch_add(n as u64, Ordering::SeqCst);
        }
        wrote
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// The key alacritty's event loop reads the pseudo-terminal under, its private
/// `PTY_READ_WRITE_TOKEN`: any readable event under it has the loop read.
const PTY_KEY: usize = 0;

/// Reads the pseudo-terminal's output through the filters, and sends what they find to the
/// worker before handing the output on. Replies keep their order with those to queries later in
/// the output, and the worker draws a marker with the output before it, since parsing holds the
/// terminal until the output read is parsed.
///
/// A query that reads the terminal (DECRQSS) is answered from the output before it alone: the
/// reader hands that on, then pauses, and alacritty's event loop goes back to polling. Once the
/// worker has answered, it wakes the loop through `wake`, which the loop polls with the
/// pseudo-terminal, and the reader goes on with the output after the query.
struct FilteredReader {
    /// The master side, shared with the pseudo-terminal.
    file: File,
    filters: Filters,
    /// Filtered output not yet handed on, from `pos`.
    out: Vec<u8>,
    pos: usize,
    requests: Vec<Request>,
    found: Vec<Marker>,
    worker: Sender<WorkerMsg>,
    /// Counts the reads that hand output on, for the worker to tell when the grid may have
    /// changed since it last looked.
    output: Arc<AtomicU64>,
    /// Output after a query that reads the terminal, not filtered yet.
    rest: Vec<u8>,
    /// Whether the worker is answering such a query.
    paused: bool,
    /// Readable once the worker has, and never blocks.
    wake: PipeReader,
    waker: Arc<PipeWriter>,
}

/// Output that makes the event loop's thread panic, for tests of what a bug there does.
#[cfg(test)]
const PANIC_IN_PTY_THREAD: &str = "twominal-test:panic-in-the-pty-thread";

/// Lets a filtered reader paused for a query go on once dropped, when the worker has answered
/// the query or never will.
struct Resume(Arc<PipeWriter>);

impl Drop for Resume {
    fn drop(&mut self) {
        let _ = (&*self.0).write(&[0]);
    }
}

/// The filters a pseudo-terminal's output passes on its way to the parser, in order: the queries
/// the session answers itself, the shell's prompt markers, and the limit on how long an OSC may
/// be (REL-01), which sees the output exactly as the parser will.
pub(crate) struct Filters {
    queries: QueryFilter,
    /// Only with shell integration.
    markers: Option<MarkerFilter>,
    osc: OscLimit,
    /// Output between filters.
    between: Vec<u8>,
    marked: Vec<u8>,
}

impl Filters {
    pub(crate) fn new(token: Option<&str>) -> Self {
        Self {
            queries: QueryFilter::default(),
            markers: token.map(MarkerFilter::new),
            osc: OscLimit::default(),
            between: Vec::new(),
            marked: Vec::new(),
        }
    }

    /// Whether output with no `ESC` in it must pass the filters, rather than go on as it is.
    pub(crate) fn holding(&self) -> bool {
        self.queries.holding()
            || self.markers.as_ref().is_some_and(MarkerFilter::holding)
            || self.osc.holding()
    }

    /// Appends to `out` what of `input` goes on to the parser, and adds what the filters found
    /// to `requests` and `found`. Returns how much of `input` was taken: all of it, unless the
    /// filters stopped after a query that reads the terminal.
    pub(crate) fn filter(
        &mut self,
        input: &[u8],
        out: &mut Vec<u8>,
        requests: &mut Vec<Request>,
        found: &mut Vec<Marker>,
    ) -> usize {
        self.between.clear();
        let took = self.queries.filter(input, &mut self.between, requests);
        let marked = match &mut self.markers {
            Some(markers) => {
                self.marked.clear();
                markers.filter(&self.between, &mut self.marked, found);
                &self.marked
            }
            None => &self.between,
        };
        self.osc.filter(marked, out);
        took
    }
}

impl FilteredPty {
    fn new(
        pty: Pty,
        worker: Sender<WorkerMsg>,
        token: Option<&str>,
        output: Arc<AtomicU64>,
        written: Arc<AtomicU64>,
    ) -> io::Result<Self> {
        let (wake, waker) = io::pipe()?;
        platform::set_nonblocking(wake.as_raw_fd())?;
        let reader = FilteredReader {
            file: pty.file().try_clone()?,
            filters: Filters::new(token),
            out: Vec::new(),
            pos: 0,
            requests: Vec::new(),
            found: Vec::new(),
            worker,
            output,
            rest: Vec::new(),
            paused: false,
            wake,
            waker: Arc::new(waker),
        };
        let writer = PtyWriter {
            file: pty.file().try_clone()?,
            written,
        };
        Ok(Self {
            pty,
            reader,
            writer,
        })
    }
}

/// The event loop's thread drops the reader as it unwinds from a panic: the worker hears of it
/// at once, rather than at its next look at the thread (REL-02).
impl Drop for FilteredReader {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = self.worker.send(WorkerMsg::PtyFailed);
        }
    }
}

impl FilteredReader {
    /// Filters `input` into `out`, and sends the worker what the filters found. The output after
    /// a query that reads the terminal waits in `rest` until the worker has answered it.
    fn take_in(&mut self, input: &[u8]) {
        self.out.clear();
        self.pos = 0;
        let took = self
            .filters
            .filter(input, &mut self.out, &mut self.requests, &mut self.found);
        self.rest.extend_from_slice(&input[took..]);
        // The filter stops after such a query, so it is the last.
        let paused = self.requests.last().is_some_and(Request::reads_terminal);
        let count = self.requests.len();
        for (i, request) in self.requests.drain(..).enumerate() {
            // The worker locks the terminal to answer, which waits until the event loop has
            // parsed the output handed on before the reader paused, and no more.
            let resume = (paused && i + 1 == count).then(|| Resume(Arc::clone(&self.waker)));
            let _ = self.worker.send(WorkerMsg::Query(request, resume));
        }
        self.paused = paused;
        for marker in self.found.drain(..) {
            let _ = self.worker.send(WorkerMsg::Marker(marker));
        }
    }
}

impl Read for FilteredReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.read_filtered(buf);
        if read.as_ref().is_ok_and(|&n| n > 0) {
            self.output.fetch_add(1, Ordering::SeqCst);
        }
        read
    }
}

impl FilteredReader {
    fn read_filtered(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.out.len() {
                let len = buf.len().min(self.out.len() - self.pos);
                buf[..len].copy_from_slice(&self.out[self.pos..self.pos + len]);
                self.pos += len;
                return Ok(len);
            }
            if self.paused {
                // Ending the read lets the worker lock the terminal and answer.
                match self.wake.read(&mut [0; 8]) {
                    Ok(n) if n > 0 => self.paused = false,
                    _ => return Err(io::ErrorKind::WouldBlock.into()),
                }
            }
            if !self.rest.is_empty() {
                let rest = std::mem::take(&mut self.rest);
                self.take_in(&rest);
                continue;
            }
            let got = self.file.read(buf)?;
            if got == 0 {
                return Ok(0);
            }
            #[cfg(test)]
            if buf[..got]
                .windows(PANIC_IN_PTY_THREAD.len())
                .any(|found| found == PANIC_IN_PTY_THREAD.as_bytes())
            {
                panic!("a bug in the event loop's thread, for a test");
            }
            // Most output has no escape at all and goes on as it is.
            if !self.filters.holding() && !buf[..got].contains(&0x1b) {
                return Ok(got);
            }
            self.take_in(&buf[..got]);
            // Output that was all requests leaves nothing to hand on: read again.
        }
    }
}

impl EventedReadWrite for FilteredPty {
    type Reader = FilteredReader;
    type Writer = PtyWriter;

    unsafe fn register(
        &mut self,
        poll: &Arc<Poller>,
        interest: PollEvent,
        mode: PollMode,
    ) -> io::Result<()> {
        // SAFETY: the pseudo-terminal and the pipe live in `self`, as long as the caller keeps
        // them registered.
        unsafe {
            self.pty.register(poll, interest, mode)?;
            poll.add_with_mode(&self.reader.wake, PollEvent::readable(PTY_KEY), mode)
        }
    }

    fn reregister(
        &mut self,
        poll: &Arc<Poller>,
        mut interest: PollEvent,
        mode: PollMode,
    ) -> io::Result<()> {
        // A paused reader reads nothing: more output can wait for the pipe without the loop
        // spinning on it.
        interest.readable &= !self.reader.paused;
        self.pty.reregister(poll, interest, mode)?;
        poll.modify_with_mode(&self.reader.wake, PollEvent::readable(PTY_KEY), mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poll)?;
        poll.delete(&self.reader.wake)
    }

    fn reader(&mut self) -> &mut FilteredReader {
        &mut self.reader
    }

    fn writer(&mut self) -> &mut PtyWriter {
        &mut self.writer
    }
}

impl EventedPty for FilteredPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        let event = self.pty.next_child_event();
        if self.reader.paused && matches!(event, Some(ChildEvent::Exited(_))) {
            // The event loop reads what is left once, then stops: with the answer first, the
            // output after the query is in that read. Nothing holds the terminal meanwhile.
            platform::wait_readable(self.reader.wake.as_raw_fd(), Duration::from_secs(1));
        }
        event
    }
}

impl OnResize for FilteredPty {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size)
    }
}

struct Session {
    window: String,
    /// The window the session's tab is on its way to (USA-02).
    moving: Option<String>,
    outlet: Arc<Outlet>,
    tx: Sender<WorkerMsg>,
    master: Arc<File>,
    cwd: Arc<Mutex<Option<PathBuf>>>,
    /// The shell's `PATH`, as its integration last reported it.
    path_env: Arc<Mutex<Option<String>>>,
    /// The shell's aliases, functions, builtins and options, as its integration last reported
    /// them.
    names: SharedNames,
    /// The shell's adapter, when it runs with integration.
    adapter: Option<Adapter>,
    /// The first process on the terminal: `login`, or the program itself.
    child: i32,
    exited: Arc<AtomicBool>,
}

type SharedNames = Arc<Mutex<Option<Arc<ShellNames>>>>;

/// What a new session runs and how big it starts.
pub struct SpawnOptions {
    pub size: WindowSize,
    pub cwd: PathBuf,
    pub launch: Launch,
    pub scrollback: usize,
    /// Whether programs may write the clipboard (SEC-05).
    pub allow_clipboard_writes: bool,
    pub clipboard: ClipboardSink,
    pub app_name: String,
    pub app_version: String,
    /// The colours programs see when they ask (THM-06), and whether the theme is dark (THM-07).
    pub palette: Palette,
    pub dark: bool,
    /// The shell integration scripts, when the smart command line is on (SCL-06).
    pub integration: Option<Arc<Scripts>>,
    /// Told of the commands the smart command line runs, for the history.
    pub on_command: Option<CommandSink>,
    /// A private tab's session: nothing typed in it is stored, by Twominal or by the shell
    /// (SCL-45). `on_command` is never told.
    pub private: bool,
}

/// The terminal's configuration. Programs may at most write the clipboard, never read it
/// (SEC-05). The cursor is a blinking block until a program asks otherwise (Appendix C).
pub(crate) fn term_config(scrollback: usize, allow_clipboard_writes: bool) -> Config {
    Config {
        scrolling_history: scrollback,
        default_cursor_style: CursorStyle {
            shape: CursorShape::Block,
            blinking: true,
        },
        // The kitty keyboard protocol's flags are kept by the session (`term_core::keyboard`):
        // alacritty_terminal 0.26 can panic when its own stack of them overflows.
        kitty_keyboard: false,
        osc52: if allow_clipboard_writes {
            Osc52::OnlyCopy
        } else {
            Osc52::Disabled
        },
        ..Config::default()
    }
}

/// A link or path under the pointer, as found in the grid, before it is checked.
struct FoundLink {
    /// An explicit OSC 8 hyperlink, rather than text that looks like one.
    explicit: bool,
    text: String,
    span: Option<Span>,
}

/// A link the user can ⌘-click: what opens, the cells to underline, and what opening it does,
/// decided before it is shown so what is shown is what opens (SEC-06).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub target: String,
    pub span: Option<Span>,
    /// It is shown in the Finder rather than opened: an app, or a program that would run.
    pub reveals: bool,
    /// Why it doesn't open, when it doesn't.
    pub refused: Option<String>,
}

/// All sessions of the app, keyed by an id that is never reused.
#[derive(Default)]
pub struct Sessions {
    next_id: AtomicU64,
    sessions: Mutex<HashMap<u64, Session>>,
}

impl Sessions {
    fn spawn(&self, window: &str, options: SpawnOptions, sink: Sink) -> io::Result<u64> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let size = options.size;

        let (command, integration, off) = match options.launch {
            Launch::Program(program, args) => (Command::Program(program, args), None, false),
            Launch::LoginShell(custom) => {
                let shell = platform::login_shell(custom.as_deref())?;
                let setup = shell::setup(shell, options.integration.as_deref(), options.private);
                (Command::Shell(setup.command), setup.integration, setup.off)
            }
            #[cfg(test)]
            Launch::Direct { shell, env } => {
                let mut setup =
                    shell::setup(shell, options.integration.as_deref(), options.private);
                setup.command.env.extend(env);
                (Command::Direct(setup.command), setup.integration, setup.off)
            }
        };
        let pty = platform::spawn_pty(
            PtySpec {
                command,
                cwd: options.cwd.clone(),
                size,
                app_version: options.app_version,
            },
            id,
        )?;
        // Our own handle on the master side, for `tcgetpgrp`, that outlives the event loop's.
        let master = Arc::new(pty.file().try_clone()?);
        let child = pty.child().id() as i32;

        let (tx, rx) = mpsc::channel();
        let listener = Listener(tx.clone());
        let config = term_config(options.scrollback, options.allow_clipboard_writes);
        let grid = Size {
            cols: usize::from(size.num_cols),
            rows: usize::from(size.num_lines),
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &grid, listener.clone())));

        let token = integration
            .as_ref()
            .map(|integration| integration.token.clone());
        let program_file = integration
            .as_ref()
            .and_then(|integration| integration.program_file.clone());
        let output = Arc::new(AtomicU64::new(0));
        let written = Arc::new(AtomicU64::new(0));
        let pty = FilteredPty::new(
            pty,
            tx.clone(),
            token.as_deref(),
            output.clone(),
            written.clone(),
        )?;
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let pty_tx = event_loop.channel();
        let pty_thread = event_loop.spawn();

        let cwd = Arc::new(Mutex::new(Some(options.cwd)));
        let path_env = Arc::new(Mutex::new(None));
        let names = SharedNames::default();
        let adapter = integration.as_ref().map(|integration| integration.adapter);
        let exited = Arc::new(AtomicBool::new(false));
        let outlet = Outlet::new(sink);
        let failure = Failure {
            outlet: outlet.clone(),
            pty: pty_tx.clone(),
            exited: exited.clone(),
            reported: Arc::default(),
        };
        let worker = Worker {
            rx,
            term: Terminal {
                term,
                output,
                repaired: Arc::default(),
            },
            trimmed: 0,
            sent: 0,
            written,
            last_bell: None,
            titles_sent: None,
            titles_due: None,
            pty: pty_tx,
            pty_thread: Some(pty_thread),
            failure: failure.clone(),
            master: master.clone(),
            outlet: outlet.clone(),
            clipboard: options.clipboard,
            size,
            visible: true,
            dirty: false,
            force_full: true,
            offset: 0,
            new_output: false,
            scroll_seq: 0,
            find: None,
            copy: None,
            scrollback: options.scrollback,
            restore_history: false,
            last_frame: Instant::now() - FRAME_INTERVAL,
            frame_in_flight: None,
            next_poll: Instant::now() + ACTIVE_POLL,
            titles: TitleState::default(),
            published: None,
            exit_code: None,
            exited: exited.clone(),
            home: platform::home_dir(),
            app_name: options.app_name,
            cwd: cwd.clone(),
            path_env: path_env.clone(),
            names: names.clone(),
            on_command: options.on_command.filter(|_| !options.private),
            child,
            startup: Some(Startup::new(Instant::now())),
            announced_ready: false,
            palette: options.palette,
            dark: options.dark,
            scheme_subscribed: false,
            keyboard: KeyboardModes::default(),
            clipboard_writes: options.allow_clipboard_writes,
            adapter,
            tracker: PromptTracker::new(token.is_some(), off),
            editor: None,
            program_file,
            editing: None,
            directories: DirHistory::default(),
            published_line: None,
            confirm_by: None,
            shell_group: None,
            turns: perf::Turns::new(id),
            running: true,
        };
        std::thread::Builder::new()
            .name(format!("session-{id}"))
            .spawn(move || {
                // A bug this session meets stops this session alone, its tab told (REL-02). The
                // panic hook has kept a report (REL-05).
                if panic::catch_unwind(AssertUnwindSafe(|| worker.run())).is_err() {
                    failure.report();
                }
            })?;

        let session = Session {
            window: window.to_owned(),
            moving: None,
            outlet,
            tx,
            master,
            cwd,
            path_env,
            names,
            adapter,
            child,
            exited,
        };
        lock(&self.sessions).insert(id, session);
        Ok(id)
    }

    /// Session `id`'s worker, for tests to talk to as the page does.
    #[cfg(test)]
    fn worker(&self, id: u64) -> Option<Sender<WorkerMsg>> {
        Some(lock(&self.sessions).get(&id)?.tx.clone())
    }

    fn send(&self, id: u64, msg: WorkerMsg) -> Result<(), String> {
        let sessions = lock(&self.sessions);
        let session = sessions
            .get(&id)
            .ok_or_else(|| format!("no session {id}"))?;
        // The worker has stopped if the tab is closing; nothing is left to do then.
        let _ = session.tx.send(msg);
        Ok(())
    }

    /// Hands the shell what the smart command line finished at prompt `seq`, in order with what
    /// was sent before and after it. A shell no longer waiting at that prompt gets nothing, so of
    /// a run and a hand-off for one prompt only the first acts (REL-04).
    pub fn command_line(&self, id: u64, seq: u32, action: LineAction) -> Result<(), String> {
        self.send(
            id,
            WorkerMsg::CommandLine {
                seq,
                action,
                reply: None,
            },
        )
    }

    /// Has the shell run `program` at its prompt, then take back the smart command line's line as
    /// it was (SCL-63, SCL-64). A shell no longer waiting at its prompt runs nothing.
    pub async fn program(&self, id: u64, program: Program) -> Result<(), String> {
        let asked = self.ask(id, |reply| WorkerMsg::Program { program, reply })?;
        answer(id, asked).await?
    }

    /// Moves through the directories the session's prompts were in, back or forth, and returns
    /// the one to go to; `None` when there is none (SCL-66).
    pub async fn directory_step(&self, id: u64, back: bool) -> Result<Option<PathBuf>, String> {
        let asked = self.ask(id, |reply| WorkerMsg::DirectoryStep { back, reply })?;
        answer(id, asked).await
    }

    /// Sends a message that carries a reply channel: where the worker's answer comes.
    fn ask<R>(
        &self,
        id: u64,
        msg: impl FnOnce(Sender<R>) -> WorkerMsg,
    ) -> Result<Receiver<R>, String> {
        let (tx, rx) = mpsc::channel();
        self.send(id, msg(tx))?;
        Ok(rx)
    }

    /// Sends a message that carries a reply channel and waits for the worker's answer, here.
    #[cfg(test)]
    fn request<R>(&self, id: u64, msg: impl FnOnce(Sender<R>) -> WorkerMsg) -> Result<R, String> {
        self.ask(id, msg)?
            .recv_timeout(REPLY_TIMEOUT)
            .map_err(|_| format!("session {id} did not answer"))
    }

    /// The working directory of the session's foreground process, or the last one known.
    pub fn cwd(&self, id: u64) -> Option<PathBuf> {
        let sessions = lock(&self.sessions);
        let session = sessions.get(&id)?;
        if session.exited.load(Ordering::Relaxed) {
            return lock(&session.cwd).clone();
        }
        platform::foreground_pgid(session.master.as_raw_fd())
            .and_then(platform::process_cwd)
            .or_else(|| lock(&session.cwd).clone())
    }

    /// The shell's `PATH`, once its integration reported it.
    pub fn shell_path(&self, id: u64) -> Option<String> {
        let sessions = lock(&self.sessions);
        let path_env = lock(&sessions.get(&id)?.path_env).clone();
        path_env
    }

    /// The shell's aliases, functions, builtins and options, once its integration reported
    /// them.
    pub fn shell_names(&self, id: u64) -> Option<Arc<ShellNames>> {
        let sessions = lock(&self.sessions);
        let names = lock(&sessions.get(&id)?.names).clone();
        names
    }

    /// The adapter of the session's shell, if it runs with integration.
    pub fn adapter(&self, id: u64) -> Option<Adapter> {
        lock(&self.sessions).get(&id)?.adapter
    }

    /// The name of the program running in the session, or `None` while the shell is idle at
    /// its prompt or has exited (TERM-13).
    pub fn busy_program(&self, id: u64) -> Option<String> {
        let (master, child) = {
            let sessions = lock(&self.sessions);
            let session = sessions.get(&id)?;
            if session.exited.load(Ordering::Relaxed) {
                return None;
            }
            (session.master.clone(), session.child)
        };
        let foreground = platform::foreground_pgid(master.as_raw_fd())?;
        // Before the shell takes the terminal, `login` holds it.
        if foreground == child
            || Some(foreground) == platform::process_group(platform::shell_pid(child))
        {
            return None;
        }
        Some(platform::process_name(foreground).unwrap_or_else(|| "a program".into()))
    }

    /// The programs running in any session, for confirming a quit.
    pub fn busy_programs(&self) -> Vec<String> {
        let ids: Vec<u64> = lock(&self.sessions).keys().copied().collect();
        ids.into_iter()
            .filter_map(|id| self.busy_program(id))
            .collect()
    }

    fn close(&self, id: u64) {
        if let Some(session) = lock(&self.sessions).remove(&id) {
            let _ = session.tx.send(WorkerMsg::Close);
        }
    }

    /// Gives every session the colours of the effective theme (THM-02, THM-06).
    pub fn set_palette(&self, palette: Palette, dark: bool) {
        for session in lock(&self.sessions).values() {
            let _ = session.tx.send(WorkerMsg::Palette { palette, dark });
        }
    }

    /// Gives every running session the settings' scrollback length and clipboard access, as new
    /// ones get them (SET-02).
    pub fn set_options(&self, scrollback: usize, clipboard_writes: bool) {
        for session in lock(&self.sessions).values() {
            let _ = session.tx.send(WorkerMsg::Options {
                scrollback,
                clipboard_writes,
            });
        }
    }

    /// Ends every session of a window, e.g. when it closes or its page reloads. A session whose
    /// tab is moving to another window is spared: it belongs to neither until it arrives.
    pub fn close_window(&self, window: &str) {
        let mut sessions = lock(&self.sessions);
        sessions.retain(|_, session| {
            let keep = session.window != window || session.moving.is_some();
            if !keep {
                let _ = session.tx.send(WorkerMsg::Close);
            }
            keep
        });
    }
}

/// Moving tabs between windows (USA-02). A session's tab leaves one window and arrives in
/// another, its shell running on: the session is parked, its events held back, until the new
/// tab attaches to it.
impl Sessions {
    /// Parks sessions `ids` of window `from` for a move to window `to`. All or none: each must
    /// be `from`'s and not moving already.
    pub fn park(&self, ids: &[u64], from: &str, to: &str) -> Result<(), String> {
        let mut sessions = lock(&self.sessions);
        for id in ids {
            let session = sessions.get(id).ok_or_else(|| format!("no session {id}"))?;
            if session.window != from || session.moving.is_some() {
                return Err(format!("session {id} can’t move from this window"));
            }
        }
        for id in ids {
            let session = sessions.get_mut(id).expect("checked above");
            session.outlet.park();
            session.moving = Some(to.to_owned());
        }
        Ok(())
    }

    /// Sends parked sessions to window `to` instead, as when the window they were going to
    /// never took them.
    pub fn redirect(&self, ids: &[u64], to: &str) {
        let mut sessions = lock(&self.sessions);
        for id in ids {
            if let Some(session) = sessions.get_mut(id).filter(|s| s.moving.is_some()) {
                session.moving = Some(to.to_owned());
            }
        }
    }

    /// Ends the moves of `ids` that haven't arrived: each session stays where it was, its
    /// events going to its old tab again.
    pub fn unpark(&self, ids: &[u64]) {
        let mut sessions = lock(&self.sessions);
        for id in ids {
            if let Some(session) = sessions.get_mut(id).filter(|s| s.moving.is_some()) {
                session.moving = None;
                let (failed, _) = session.outlet.resume(None);
                if failed {
                    session.outlet.send(SessionEvent::Failed);
                }
            }
        }
    }

    /// Of `ids`, those still on their way to window `to`.
    pub fn unclaimed(&self, ids: &[u64], to: &str) -> Vec<u64> {
        let sessions = lock(&self.sessions);
        ids.iter()
            .copied()
            .filter(|id| {
                sessions
                    .get(id)
                    .is_some_and(|session| session.moving.as_deref() == Some(to))
            })
            .collect()
    }

    /// Closes sessions `ids`: their tabs are gone.
    pub fn close_all(&self, ids: &[u64]) {
        for &id in ids {
            self.close(id);
        }
    }

    /// The tab of parked session `id` has arrived in window `window`, whose view shows it at
    /// `size`: its events go to `sink` from now on, and it is told what it needs to know.
    pub fn attach(
        &self,
        id: u64,
        window: &str,
        sink: Sink,
        size: WindowSize,
        visible: bool,
    ) -> Result<(), String> {
        let mut sessions = lock(&self.sessions);
        let session = sessions
            .get_mut(&id)
            .ok_or_else(|| format!("no session {id}"))?;
        if session.moving.as_deref() != Some(window) {
            return Err(format!("session {id} isn’t moving to this window"));
        }
        session.moving = None;
        session.window = window.to_owned();
        let (failed, rang) = session.outlet.resume(Some(sink));
        if failed {
            session.outlet.send(SessionEvent::Failed);
            return Ok(());
        }
        if rang {
            session.outlet.send(SessionEvent::Bell);
        }
        let _ = session.tx.send(WorkerMsg::Attached { size, visible });
        Ok(())
    }
}

/// Waits for session `id`'s worker to answer. Never on the main thread or the async runtime's
/// threads, which every session's commands share: a session whose worker is stuck or gone holds
/// up only the command waiting on it, and that for [`REPLY_TIMEOUT`] at most (REL-02).
async fn answer<R: Send + 'static>(id: u64, answer: Receiver<R>) -> Result<R, String> {
    tauri::async_runtime::spawn_blocking(move || answer.recv_timeout(REPLY_TIMEOUT))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|_| format!("session {id} did not answer"))
}

/// Find's state while the find bar is open.
struct FindState {
    regex: RegexSearch,
    /// Every match, top to bottom, as of the last count.
    matches: Vec<Match>,
    capped: bool,
    /// The focused match, kept in step with output, and its place in `matches` once counted.
    focused: Option<(Match, Option<usize>)>,
    /// The count under way, a chunk of lines at a time.
    count: Option<find::Count>,
    /// A count has finished since the search began.
    counted: bool,
    /// Output arrived since the count began: when it last did, and when it first did.
    stale: Option<(Instant, Instant)>,
}

impl FindState {
    fn new(regex: RegexSearch, count: find::Count) -> Self {
        Self {
            regex,
            matches: Vec::new(),
            capped: false,
            focused: None,
            count: Some(count),
            counted: false,
            stale: None,
        }
    }

    /// Until the first count finishes, the matches found so far; then the last count's, which
    /// a count under way replaces once it finishes, so the numbers don't jump about.
    fn status(&self) -> FindStatus {
        match (&self.count, self.counted) {
            (Some(count), false) => {
                let (found, capped) = count.found();
                FindStatus {
                    index: None,
                    count: found,
                    capped,
                    counting: true,
                }
            }
            _ => FindStatus {
                index: self
                    .focused
                    .as_ref()
                    .and_then(|(_, index)| index.map(|index| index + 1)),
                count: self.matches.len(),
                capped: self.capped,
                counting: false,
            },
        }
    }

    /// Output arrived: the count goes out of date.
    fn output(&mut self, now: Instant) {
        let first = self.stale.map_or(now, |(_, first)| first);
        self.stale = Some((now, first));
    }

    /// When the matches should be counted again, if they are out of date and not being counted.
    fn recount_due(&self) -> Option<Instant> {
        let (last, first) = self.stale.filter(|_| self.count.is_none())?;
        Some((last + RECOUNT_QUIET).min(first + RECOUNT_STALE))
    }

    /// Counts the next chunk. In a new search, the match nearest above the bottom of the view is
    /// focused as the count comes to it, or the first match if all are below: what it returns,
    /// to scroll to. Once the count is done, its matches replace the last count's, the focus on
    /// the same text or the match nearest to where it was.
    fn count_step<T>(&mut self, term: &Term<T>) -> Option<Match> {
        let count = self.count.as_mut()?;
        let bottom = Line(term.screen_lines() as i32 - 1 - term.grid().display_offset() as i32);
        let found = count.step(term, &mut self.regex);
        let mut newly = None;
        if !self.counted && self.focused.is_none() {
            if let Some(nearest) = found
                .iter()
                .rev()
                .find(|found| found.start().line <= bottom)
            {
                self.focused = Some((nearest.clone(), None));
                newly = Some(nearest.clone());
            }
        }
        if count.done() {
            let (matches, capped) = self.count.take().unwrap().finish();
            self.focused = match self.focused.take() {
                Some((old, _)) => {
                    let index = matches.iter().rposition(|found| *found == old).or_else(|| {
                        (0..matches.len())
                            .min_by_key(|&i| (matches[i].start().line.0 - old.start().line.0).abs())
                    });
                    index.map(|index| (matches[index].clone(), Some(index)))
                }
                // Every match is below the view: the first of them.
                None if !self.counted => matches.first().map(|found| {
                    newly = Some(found.clone());
                    (found.clone(), Some(0))
                }),
                None => None,
            };
            self.matches = matches;
            self.capped = capped;
            self.counted = true;
        }
        newly
    }

    /// Moves the focused match up by `lines`, as output pushed its text into history.
    fn shift(&mut self, lines: i32) {
        if let Some((found, _)) = &mut self.focused {
            let up = |point: &Point| Point::new(Line(point.line.0 - lines), point.column);
            *found = up(found.start())..=up(found.end());
        }
    }
}

/// The worker lets go of the event loop's thread as it ends, a panic included.
impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(thread) = self.pty_thread.take() {
            let_go(thread);
        }
    }
}

struct Worker {
    rx: Receiver<WorkerMsg>,
    term: Terminal,
    /// How many reads of output had been counted when combining marks were last trimmed.
    trimmed: u64,
    /// Bytes sent to the program, and those of them written, or dropped as it had gone.
    sent: u64,
    written: Arc<AtomicU64>,
    last_bell: Option<Instant>,
    /// When titles last went to the tab, and when the latest is due to, if it waits.
    titles_sent: Option<Instant>,
    titles_due: Option<Instant>,
    pty: EventLoopSender,
    /// Until it has ended and been looked at.
    pty_thread: Option<PtyThread>,
    failure: Failure,
    master: Arc<File>,
    outlet: Arc<Outlet>,
    clipboard: ClipboardSink,
    size: WindowSize,
    /// Hidden tabs get no frames; they get a full one when shown again.
    visible: bool,
    dirty: bool,
    force_full: bool,
    /// Display offset of the last frame, or as left by our own scrolling since; non-zero while
    /// scrolled back.
    offset: usize,
    /// Output arrived while scrolled back (TERM-07).
    new_output: bool,
    /// The number of the last scroll the page asked for, echoed in frames so it knows which
    /// frame first shows it (smooth scrolling, ANI-01).
    scroll_seq: u32,
    find: Option<FindState>,
    copy: Option<CopyMode>,
    /// History's usual limit, which copy mode raises while it is on.
    scrollback: usize,
    /// Copy mode ended while the alternate screen showed: history's usual limit is put back once
    /// the main screen is back.
    restore_history: bool,
    last_frame: Instant,
    /// When the last frame was sent, until the page says it has taken it in.
    frame_in_flight: Option<Instant>,
    next_poll: Instant,
    titles: TitleState,
    published: Option<Titles>,
    exit_code: Option<i32>,
    /// The shell has exited. The worker keeps serving the tab, which may stay open (TERM-14).
    exited: Arc<AtomicBool>,
    home: PathBuf,
    app_name: String,
    cwd: Arc<Mutex<Option<PathBuf>>>,
    path_env: Arc<Mutex<Option<String>>>,
    names: SharedNames,
    on_command: Option<CommandSink>,
    /// The first process on the terminal: `login`, or the program itself.
    child: i32,
    /// Until the shell waits for input; `None` once the tab was told, or the shell exited.
    startup: Option<Startup>,
    /// The tab was told the shell waits for input.
    announced_ready: bool,
    /// The colours programs see when they ask, unless they set their own.
    palette: Palette,
    dark: bool,
    /// A program asked to hear when the colour scheme changes (mode 2031).
    scheme_subscribed: bool,
    /// The kitty keyboard protocol's flags, for each screen (VIM-22).
    keyboard: KeyboardModes,
    /// Whether programs may write the clipboard (SEC-05), as XTGETTCAP tells them (VIM-23).
    clipboard_writes: bool,
    /// How to hand the shell a command, when it runs with integration.
    adapter: Option<Adapter>,
    /// Whether the shell waits at its prompt for the smart command line (SCL-02).
    tracker: PromptTracker,
    /// The editor the shell's `VISUAL`, else its `EDITOR`, names, as it last reported (SI-08).
    editor: Option<String>,
    /// Where bash finds a program to run at its prompt.
    program_file: Option<PathBuf>,
    /// The command line in the user's editor, and where its text goes once the editor exits
    /// (SCL-63).
    editing: Option<(EditBuffer, Sender<io::Result<String>>)>,
    /// The directories the shell's prompts were in (SCL-66).
    directories: DirHistory,
    /// What the tab was last told of the tracker.
    published_line: Option<(LineState, u32)>,
    /// When to stop waiting for a marker from a shell started with integration.
    confirm_by: Option<Instant>,
    /// The shell's process group, once the shell runs.
    shell_group: Option<i32>,
    /// How long turns take, while measurements are being recorded.
    turns: Option<perf::Turns>,
    running: bool,
}

/// A session's start, until its shell waits for input (SPL-03).
struct Startup {
    began: Instant,
    last_output: Option<Instant>,
    next_check: Instant,
}

impl Startup {
    fn new(now: Instant) -> Self {
        Self {
            began: now,
            last_output: None,
            next_check: now + READY_POLL,
        }
    }

    /// Whether the shell counts as ready: its line editor is reading; or, for a shell without
    /// one, it holds the terminal and has been quiet for a while, rather than `login` or a program
    /// its startup files run; or it has been starting for too long.
    fn is_ready(
        &self,
        now: Instant,
        line_editing: bool,
        shell_holds_terminal: impl FnOnce() -> bool,
    ) -> bool {
        line_editing
            || now >= self.began + READY_AT_LATEST
            || now >= self.last_output.unwrap_or(self.began) + READY_QUIET && shell_holds_terminal()
    }
}

/// Whether the shell itself is in the foreground of the terminal whose master side is `fd`.
/// `child` is the first process on the terminal: `login`, or the shell or program itself.
fn shell_holds_terminal(fd: RawFd, child: i32) -> bool {
    let Some(foreground) = platform::foreground_pgid(fd) else {
        return false;
    };
    let shell = platform::shell_pid(child);
    if shell == child && platform::process_name(child).as_deref() == Some("login") {
        // `login` hasn't started the shell yet.
        return false;
    }
    platform::process_group(shell) == Some(foreground)
}

impl Worker {
    fn run(mut self) {
        while self.running {
            let timeout = self
                .next_deadline()
                .saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(timeout) {
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let turn = Instant::now();
            let frames_before = self.last_frame;
            // Looked at before taking what is queued: an event loop that ends as it should has
            // sent `Exit` by then.
            let pty_ended = self
                .pty_thread
                .as_ref()
                .is_some_and(JoinHandle::is_finished);
            // Take everything already queued before drawing, so bursts become one frame.
            while self.running {
                match self.rx.try_recv() {
                    Ok(msg) => self.handle(msg),
                    Err(_) => break,
                }
            }
            if self.running && pty_ended && !self.exited.load(Ordering::SeqCst) {
                self.pty_thread_ended();
            }
            if self.running {
                // A hidden tab draws no frames; copy mode keeps to its text all the same.
                if self.copy.is_some() && self.dirty && !self.visible {
                    let shared = self.term.clone();
                    self.follow_copy(&mut shared.all());
                }
                self.trim_marks();
                self.titles_if_due();
                self.recount_if_due();
                self.confirm_if_due();
                self.render_if_due();
                self.ready_if_due();
                self.poll_if_due();
            }
            if let Some(turns) = &mut self.turns {
                turns.add(turn.elapsed(), self.last_frame != frames_before);
            }
        }
    }

    /// The event loop's thread ended without `Exit`, and without being told to stop. An error
    /// reading or writing the pseudo-terminal ends it, which counts as the shell exiting; or
    /// else a panic did, and the session has failed.
    fn pty_thread_ended(&mut self) {
        let Some(thread) = self.pty_thread.take() else {
            return;
        };
        match thread.join() {
            Ok(ended) => {
                // The pseudo-terminal waits for the shell to end as it is dropped.
                let _ = std::thread::Builder::new()
                    .name("pty-reaper".into())
                    .spawn(move || drop(ended));
                self.handle_term_event(Event::Exit);
            }
            Err(_) => self.fail(),
        }
    }

    fn resize(&mut self, size: WindowSize) {
        self.size = size;
        let grid = Size {
            cols: usize::from(size.num_cols),
            rows: usize::from(size.num_lines),
        };
        let shared = self.term.clone();
        let mut term = shared.all();
        let cell = match self.follow_copy(&mut term) {
            true => self.copy.as_ref().map(|copy| copy.view_cell(&term)),
            false => None,
        };
        term.resize(grid);
        // Narrowing can move a wide character's spacer to the start of a line.
        term_core::repair::all(&mut term);
        if let (Some(copy), Some(cell)) = (&mut self.copy, cell) {
            copy.resized(&mut term, cell);
        }
        self.offset = term.grid().display_offset();
        drop(term);
        let _ = self.pty.send(Msg::Resize(size));
        self.dirty = true;
    }

    /// The tab has moved to another window (USA-02). Its new view starts with nothing: it is
    /// sent all it needs, in the order the tab first heard it. The screen, whole; where the
    /// shell stands; the titles; that the shell waits for input; and that it has exited.
    fn attached(&mut self, size: WindowSize, visible: bool) {
        let same = |a: WindowSize, b: WindowSize| {
            (a.num_lines, a.num_cols, a.cell_width, a.cell_height)
                == (b.num_lines, b.num_cols, b.cell_width, b.cell_height)
        };
        if !same(size, self.size) {
            self.resize(size);
        }
        self.visible = visible;
        self.frame_in_flight = None;
        self.force_full = true;
        self.dirty = true;
        self.scroll_seq = 0;
        self.published_line = None;
        self.published = None;
        self.titles_sent = None;
        self.titles_due = None;
        if self.visible {
            self.render();
        } else {
            self.publish_line();
        }
        self.send_titles(Instant::now());
        if self.announced_ready {
            self.outlet.send(SessionEvent::Ready);
        }
        if self.exited.load(Ordering::SeqCst) {
            self.outlet.send(SessionEvent::Exited {
                code: self.exit_code,
            });
        }
    }

    /// The session has failed: the tab is told, the shell hung up, and the worker stops.
    fn fail(&mut self) {
        self.failure.report();
        self.running = false;
    }

    fn next_deadline(&self) -> Instant {
        let mut deadline = if self.exited.load(Ordering::Relaxed) {
            Instant::now() + Duration::from_secs(3600)
        } else {
            self.next_poll
        };
        if self.dirty && self.visible {
            deadline = deadline.min(self.frame_due());
        }
        if let Some(find) = &self.find {
            if find.count.is_some() {
                // A chunk a turn, between whatever else comes.
                deadline = Instant::now();
            } else if let Some(due) = find.recount_due() {
                deadline = deadline.min(due);
            }
        }
        if let Some(startup) = &self.startup {
            deadline = deadline.min(startup.next_check);
        }
        if let Some(confirm_by) = self.confirm_by {
            deadline = deadline.min(confirm_by);
        }
        if let Some(due) = self.titles_due {
            deadline = deadline.min(due);
        }
        deadline
    }

    fn handle(&mut self, msg: WorkerMsg) {
        match msg {
            WorkerMsg::Term(event) => self.handle_term_event(event),
            WorkerMsg::Input(bytes) => {
                self.typed(&bytes);
                self.write(bytes);
            }
            WorkerMsg::Report(bytes) => self.input(bytes),
            WorkerMsg::Paste { text, confirmed } => {
                let bracketed = self
                    .term
                    .screen()
                    .mode()
                    .contains(TermMode::BRACKETED_PASTE);
                // A program that never asked for bracketed paste takes each line as it comes,
                // and runs it: the user says so first (SEC-04). Decided here, by the mode at
                // the moment of writing.
                if !bracketed && !confirmed && text.contains(['\n', '\r']) {
                    let lines = pasted_lines(&text);
                    self.outlet.send(SessionEvent::ConfirmPaste { text, lines });
                    return;
                }
                let bytes = paste_bytes(&text, bracketed);
                self.typed(&bytes);
                self.write(bytes);
            }
            WorkerMsg::Resize(size) => self.resize(size),
            WorkerMsg::Scroll(scroll, seq) => {
                self.scroll(scroll);
                if let Some(seq) = seq {
                    self.scroll_seq = seq;
                }
            }
            WorkerMsg::Visible(visible) => {
                self.visible = visible;
                // A tab coming into view shows at once, whatever became of the last frame.
                self.frame_in_flight = None;
                if visible {
                    self.force_full = true;
                    self.dirty = true;
                }
            }
            WorkerMsg::FrameShown => self.frame_in_flight = None,
            WorkerMsg::Focus(focused) => {
                let report = term_core::focus_report(&self.term.screen(), focused);
                if let Some(report) = report {
                    self.input(report.into());
                }
            }
            WorkerMsg::Select {
                kind,
                row,
                col,
                right,
            } => {
                self.end_copy();
                select::start(&mut self.term.all(), kind, row, col, right);
                self.dirty = true;
            }
            WorkerMsg::ExtendSelection { row, col, right } => {
                select::extend(&mut self.term.all(), row, col, right);
                self.dirty = true;
            }
            WorkerMsg::ClearSelection => {
                select::clear(&mut self.term.screen());
                self.dirty = true;
            }
            WorkerMsg::SelectAll => {
                self.end_copy();
                select::select_all(&mut self.term.all());
                self.dirty = true;
            }
            WorkerMsg::Copy(reply) => {
                let _ = reply.send(select::text(&self.term.all()));
            }
            WorkerMsg::CopyMode(command) => self.copy_mode(command),
            WorkerMsg::Find {
                query,
                case_sensitive,
                reply,
            } => {
                let status = self.find(&query, case_sensitive);
                let _ = reply.send(status);
            }
            WorkerMsg::FindStep { up, reply } => {
                let status = self.find_step(up);
                let _ = reply.send(status);
            }
            WorkerMsg::FindClose => {
                self.find = None;
                self.dirty = true;
            }
            WorkerMsg::LinkAt { row, col, reply } => {
                let _ = reply.send(self.link_at(row, col));
            }
            WorkerMsg::Palette { palette, dark } => {
                self.palette = palette;
                // Only the scheme is reported; programs that care about colours ask again.
                if dark != self.dark {
                    self.dark = dark;
                    if self.scheme_subscribed {
                        self.reply(queries::scheme_report(dark));
                    }
                }
            }
            WorkerMsg::Options {
                scrollback,
                clipboard_writes,
            } => {
                let shared = self.term.clone();
                let mut term = shared.all();
                // Copy mode keeps more history while it is on; it ends here, as the limit
                // changes under it.
                self.leave_copy(&mut term);
                self.scrollback = scrollback;
                self.clipboard_writes = clipboard_writes;
                term.set_options(term_config(scrollback, clipboard_writes));
                self.dirty = true;
            }
            WorkerMsg::Query(request, resume) => {
                self.answer(request);
                // The reader goes on only once the answer is on its way.
                drop(resume);
            }
            WorkerMsg::Marker(Marker::Path(path)) => {
                *lock(&self.path_env) = Some(path);
            }
            WorkerMsg::Marker(Marker::Names(names)) => {
                *lock(&self.names) = Some(Arc::from(names));
            }
            WorkerMsg::Marker(Marker::Editor(editor)) => self.editor = Some(editor),
            WorkerMsg::Marker(marker) => {
                let seq = self.tracker.seq();
                match marker {
                    Marker::Resumed => self.program_finished(),
                    Marker::PromptStart => {
                        // A program at the prompt never draws a new one.
                        self.editing = None;
                        // The command may have changed files completion has read.
                        platform::fs::forget_listings();
                    }
                    _ => {}
                }
                let mut tracker = self.tracker;
                tracker.marker(marker, || self.shell_in_front());
                self.tracker = tracker;
                if self.tracker.seq() != seq {
                    self.prompted();
                }
                self.dirty = true;
            }
            WorkerMsg::CommandLine { seq, action, reply } => {
                let result = self.command_line(seq, action);
                match reply {
                    Some(reply) => {
                        let _ = reply.send(result);
                    }
                    // The tab learns where the shell stands from the next `CommandLine` event.
                    None => {
                        if let Err(err) = result {
                            eprintln!("The smart command line's line was not sent: {err}");
                        }
                    }
                }
            }
            WorkerMsg::Program { program, reply } => {
                let _ = reply.send(self.program(program));
            }
            WorkerMsg::DirectoryStep { back, reply } => {
                // A directory on a slow file system counts as gone rather than hold up the
                // terminal (SCL-09).
                let found = self.directories.step(back, |dir| {
                    let dir = dir.to_owned();
                    platform::fs::with_deadline(DIRECTORY_TIMEOUT, move || dir.is_dir())
                        .unwrap_or(false)
                });
                let _ = reply.send(found);
            }
            WorkerMsg::Close => {
                let _ = self.pty.send(Msg::Shutdown);
                self.program_finished();
                self.running = false;
            }
            WorkerMsg::PtyFailed => self.fail(),
            WorkerMsg::Attached { size, visible } => self.attached(size, visible),
            #[cfg(test)]
            WorkerMsg::Panic => panic!("a bug in the worker, for a test"),
            #[cfg(test)]
            WorkerMsg::Peek(look) => look(self),
        }
    }

    fn handle_term_event(&mut self, event: Event) {
        match event {
            Event::Wakeup => {
                self.dirty = true;
                self.next_poll = self.next_poll.min(Instant::now() + ACTIVE_POLL);
                if let Some(startup) = &mut self.startup {
                    // Output often comes with the prompt: look again right after drawing it.
                    let now = Instant::now();
                    startup.last_output = Some(now);
                    startup.next_check = now;
                }
                if self.offset > 0 {
                    self.new_output = true;
                }
                if let Some(find) = &mut self.find {
                    find.output(Instant::now());
                }
            }
            Event::Title(title) => {
                // The owner is whoever is in the foreground right now, not at the last poll.
                let pgid = platform::foreground_pgid(self.master.as_raw_fd());
                self.titles.set_program_title(&title, pgid);
                self.publish_titles();
            }
            Event::ResetTitle => {
                self.titles.reset_program_title();
                self.publish_titles();
            }
            // Replies to device status and attribute queries; programs wait for these.
            Event::PtyWrite(text) => self.reply(text.as_bytes()),
            Event::TextAreaSizeRequest(format) => self.reply(format(self.size).as_bytes()),
            // A colour query (OSC 4, 10, 11, 12) is answered with the colour the program set, or
            // else the theme's (THM-06), so Vim and Neovim can tell a light background (VIM-24).
            Event::ColorRequest(index, format) => {
                let set = self.term.screen().colors()[index];
                let color = set.unwrap_or_else(|| self.palette.color(index));
                self.reply(format(color).as_bytes());
            }
            // macOS has one clipboard, which Vim there calls both `*` and `+`. So a write to the
            // primary selection, as Neovim's OSC 52 provider sends `"*y`, lands there too (VIM-23).
            Event::ClipboardStore(_, text) => (self.clipboard)(text),
            // Programs never read the clipboard (SEC-05). The terminal is configured not to ask,
            // and a request that got through anyway is dropped unanswered.
            Event::ClipboardLoad(..) => {}
            Event::Bell => self.bell(),
            Event::ChildExit(status) => self.exit_code = status.code(),
            Event::Exit => {
                if self.dirty && self.visible {
                    self.render();
                }
                self.exited.store(true, Ordering::Relaxed);
                self.startup = None;
                self.tracker.exited();
                self.editing = None;
                self.outlet.send(SessionEvent::Exited {
                    code: self.exit_code,
                });
            }
            _ => {}
        }
    }

    /// Answers a program without moving the view, like alacritty's own replies.
    /// Answers are dropped while too much waits to be written (REL-01).
    fn reply(&mut self, bytes: &[u8]) {
        let unwritten = self.sent - self.written.load(Ordering::SeqCst);
        if unwritten <= MAX_UNWRITTEN {
            self.input(bytes.to_vec());
        }
    }

    /// Sends the program `bytes`, as they are.
    fn input(&mut self, bytes: Vec<u8>) {
        self.sent += bytes.len() as u64;
        let _ = self.pty.send(Msg::Input(bytes.into()));
    }

    /// Rings, unless it rang a moment ago (REL-01).
    fn bell(&mut self) {
        let now = Instant::now();
        if self
            .last_bell
            .is_some_and(|last| now < last + BELL_INTERVAL)
        {
            return;
        }
        self.last_bell = Some(now);
        self.outlet.send(SessionEvent::Bell);
    }

    /// Answers what the query filter took out of the output, or follows a mode it noted.
    ///
    /// The filter sends these while the event loop holds the terminal for parsing. The output
    /// after a query that reads the terminal waits for the answer (`FilteredReader`), so the
    /// terminal locked here has all the output before it and nothing after.
    fn answer(&mut self, request: Request) {
        let flags = self.keyboard.flags();
        match request {
            Request::SchemeQuery => self.reply(queries::scheme_report(self.dark)),
            Request::SchemeModeQuery => self.reply(queries::mode_report(self.scheme_subscribed)),
            Request::Subscribe(on) => self.scheme_subscribed = on,
            Request::AltScreen(on) => self.keyboard.screen(on),
            Request::Reset => {
                self.scheme_subscribed = false;
                self.keyboard.reset();
            }
            Request::KeyboardQuery => self.reply(&self.keyboard.report()),
            Request::KeyboardPush(flags) => self.keyboard.push(flags),
            Request::KeyboardPop(count) => self.keyboard.pop(count),
            Request::KeyboardSet(flags, how) => self.keyboard.set(flags, how),
            Request::Setting(setting) => {
                let report = term_core::setting_report(&self.term.screen(), &setting);
                self.reply(&report);
            }
            Request::Capabilities(names) => {
                for name in names {
                    self.reply(&queries::capability_report(&name, self.clipboard_writes));
                }
            }
        }
        // Keys are encoded with the flags of the last frame: send one with the new flags.
        if self.keyboard.flags() != flags {
            self.dirty = true;
        }
    }

    /// The user typed or pasted `bytes` straight to the terminal: whatever the smart command
    /// line had, the shell's own line editor now has the line (SCL-06).
    fn typed(&mut self, bytes: &[u8]) {
        let before = self.tracker.state();
        let mut tracker = self.tracker;
        tracker.input(bytes, || {
            !platform::line_editing(self.master.as_raw_fd()) || self.shell_in_front()
        });
        self.tracker = tracker;
        self.dirty |= self.tracker.state() != before;
    }

    /// The shell's process group, looked up once the shell runs rather than `login`.
    fn shell_group(&mut self) -> Option<i32> {
        if self.shell_group.is_none() {
            let shell = platform::shell_pid(self.child);
            let login =
                shell == self.child && platform::process_name(shell).as_deref() == Some("login");
            if !login {
                self.shell_group = platform::process_group(shell);
            }
        }
        self.shell_group
    }

    /// Whether the shell itself holds the terminal, rather than a program.
    fn shell_in_front(&mut self) -> bool {
        let front = platform::foreground_pgid(self.master.as_raw_fd());
        front.is_some() && front == self.shell_group()
    }

    /// Has the shell run `program` at its prompt, while it waits there for the smart command
    /// line (SCL-63, SCL-64). Keys go to the program until the shell reports its line back.
    fn program(&mut self, program: Program) -> Result<(), String> {
        let Some(adapter) = self.adapter else {
            return Err("The shell runs without integration.".into());
        };
        if self.tracker.state() != LineState::Prompt {
            return Err("The shell isn’t waiting at its prompt.".into());
        }
        let (command, editing) = match program {
            Program::Run(command) => (command, None),
            Program::Edit { text, done } => {
                let buffer =
                    EditBuffer::create(&text, Some(adapter.name())).map_err(|e| e.to_string())?;
                let command = editor_line(self.editor.as_deref(), buffer.path());
                (command, Some((buffer, done)))
            }
        };
        let bytes = adapter
            .program(&command, self.program_file.as_deref())
            .map_err(|e| e.to_string())?;
        self.write(bytes);
        self.tracker.program_started();
        self.editing = editing;
        self.dirty = true;
        Ok(())
    }

    /// The program run at the prompt finished: the edited command line, if it was the editor,
    /// goes back to the page, and bash's copy of the command is removed.
    fn program_finished(&mut self) {
        if let Some((buffer, done)) = self.editing.take() {
            let _ = done.send(buffer.finish());
        }
        if let Some(file) = &self.program_file {
            let _ = std::fs::remove_file(file);
        }
    }

    /// A new prompt for the smart command line: the directory it is in joins those visited
    /// (SCL-66).
    fn prompted(&mut self) {
        if let Some(cwd) = self.shell_group().and_then(platform::process_cwd) {
            self.directories.visit(cwd);
        }
    }

    /// Hands the shell what the smart command line finished, while it waits at prompt `seq`.
    fn command_line(&mut self, seq: u32, action: LineAction) -> Result<(), String> {
        let Some(adapter) = self.adapter else {
            return Err("The shell runs without integration.".into());
        };
        self.check_hidden_input();
        if self.tracker.state() != LineState::Prompt || self.tracker.seq() != seq {
            return Err("The shell isn’t waiting at that prompt.".into());
        }
        match action {
            LineAction::Run { text } => {
                self.write(adapter.run(&text));
                self.tracker.submitted();
                if self.on_command.is_some() {
                    let cwd = self.shell_group().and_then(platform::process_cwd);
                    let cwd = cwd.or_else(|| lock(&self.cwd).clone());
                    if let Some(on_command) = &self.on_command {
                        on_command(&text, cwd);
                    }
                }
            }
            LineAction::HandOff { before, after, key } => {
                let mut bytes = adapter.hand_off(&before, &after);
                bytes.extend_from_slice(key.as_bytes());
                self.write(bytes);
                self.tracker.handed_off();
            }
            LineAction::Key { key } => self.write(key.into_bytes()),
        }
        self.dirty = true;
        Ok(())
    }

    /// Stops waiting for the first marker of a shell started with integration (SCL-03).
    fn confirm_if_due(&mut self) {
        if self.confirm_by.is_some_and(|by| Instant::now() >= by) {
            self.confirm_by = None;
            self.tracker.give_up();
            self.dirty = true;
        }
    }

    fn write(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        // Typing returns the view to the bottom (TERM-07), unless copy mode holds it.
        if self.offset > 0 && self.copy.is_none() {
            self.scroll(Scroll::Bottom);
        }
        self.input(bytes);
    }

    /// Scrolls the view on the user's behalf. Copy mode's cursor stays in view.
    fn scroll(&mut self, scroll: Scroll) {
        let shared = self.term.clone();
        let mut term = shared.all();
        let copying = self.follow_copy(&mut term);
        term.scroll_display(scroll);
        if let Some(copy) = self.copy.as_mut().filter(|_| copying) {
            copy.scrolled(&mut term);
        }
        self.offset = term.grid().display_offset();
        if self.offset == 0 {
            self.new_output = false;
        }
        self.dirty = true;
    }

    /// Opens or updates Find, focusing the newest match at or above the bottom of the view.
    /// Starts a search. It counts for a moment, so the nearest match shows at once if it is
    /// near, and answers; the count goes on a chunk a turn (PERF-09).
    fn find(&mut self, query: &str, case_sensitive: bool) -> FindStatus {
        self.end_copy();
        self.dirty = true;
        let Some(regex) = find::regex(query, case_sensitive) else {
            self.find = None;
            return FindStatus::default();
        };
        let count = find::Count::new(&self.term.all());
        self.find = Some(FindState::new(regex, count));
        let until = Instant::now() + FIND_REPLY_BUDGET;
        while self.count_step() && Instant::now() < until {}
        self.find
            .as_ref()
            .map(FindState::status)
            .unwrap_or_default()
    }

    /// Counts the next chunk of Find's matches, with the terminal held only meanwhile, and
    /// scrolls to the first match focused. Whether there is more to count.
    fn count_step(&mut self) -> bool {
        let Some(find) = &mut self.find else {
            return false;
        };
        if find.count.is_none() {
            return false;
        }
        let shared = self.term.clone();
        let mut term = shared.all();
        if let Some(found) = find.count_step(&term) {
            term.scroll_to_point(*found.start());
            self.offset = term.grid().display_offset();
        }
        // Every chunk can change what the find bar shows, and the last one moves no lines.
        self.dirty = true;
        find.count.is_some()
    }

    /// Focuses the next match up (older) or down (newer), wrapping around, once the matches are
    /// counted, as of now.
    fn find_step(&mut self, up: bool) -> FindStatus {
        let Some(find) = &mut self.find else {
            return FindStatus::default();
        };
        if find.stale.is_some() && find.count.is_none() {
            find.count = Some(find::Count::new(&self.term.all()));
            find.stale = None;
        }
        while self.count_step() {}
        let Some(find) = &mut self.find else {
            return FindStatus::default();
        };
        let count = find.matches.len();
        if count > 0 {
            let index = match (&find.focused, up) {
                (Some((_, Some(index))), true) => (index + count - 1) % count,
                (Some((_, Some(index))), false) => (index + 1) % count,
                (_, true) => count - 1,
                (_, false) => 0,
            };
            let found = find.matches[index].clone();
            let mut term = self.term.all();
            term.scroll_to_point(if up { *found.start() } else { *found.end() });
            find.focused = Some((found, Some(index)));
            self.offset = term.grid().display_offset();
            self.dirty = true;
        }
        find.status()
    }

    /// Counts the next chunk of Find's matches, or starts counting them again once they are out
    /// of date, after output stops for a moment.
    fn recount_if_due(&mut self) {
        let Some(find) = &mut self.find else { return };
        if find.recount_due().is_some_and(|due| Instant::now() >= due) {
            find.count = Some(find::Count::new(&self.term.all()));
            find.stale = None;
        }
        self.count_step();
    }

    /// The hyperlink or the token under viewport cell `(row, col)`.
    fn link_at(&self, row: usize, col: usize) -> Option<FoundLink> {
        let term = self.term.all();
        let point = select::grid_point(&term, row, col);
        let (explicit, found) = match links::hyperlink_at(&term, point) {
            Some(found) => (true, found),
            None => (false, links::token_at(&term, point)?),
        };
        Some(FoundLink {
            explicit,
            span: Span::in_view(&term, found.start, found.end, false),
            text: found.text,
        })
    }

    /// Runs a copy mode command (VIM-10 – VIM-14).
    fn copy_mode(&mut self, command: CopyCommand) {
        self.dirty = true;
        let shared = self.term.clone();
        let mut term = shared.all();
        if let CopyCommand::Enter { seq } = command {
            self.leave_copy(&mut term);
            self.find = None;
            self.copy = Some(CopyMode::enter(&mut term, seq, self.scrollback));
            self.offset = term.grid().display_offset();
            return;
        }
        if !self.follow_copy(&mut term) {
            return;
        }
        let Some(copy) = &mut self.copy else { return };
        let outcome = copy.apply(&mut term, command);
        self.offset = term.grid().display_offset();
        match outcome {
            Outcome::Stay => {}
            Outcome::Leave => self.leave_copy(&mut term),
            Outcome::Yank(text) => {
                self.leave_copy(&mut term);
                if let Some(text) = text {
                    (self.clipboard)(text);
                }
            }
            // `gx` shows what the link opens first (SEC-06).
            Outcome::Found { found, explicit } => {
                let link = FoundLink {
                    explicit,
                    text: found.text.clone(),
                    span: None,
                };
                let checked = check_link(link, self.current_dir(), self.home.clone());
                let Some(copy) = &mut self.copy else { return };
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
                let home = self.home.clone();
                let cwd = self.current_dir().unwrap_or_else(|| home.clone());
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
    fn follow_copy(&mut self, term: &mut Term<Listener>) -> bool {
        self.settle_history(term);
        let Some(copy) = &mut self.copy else {
            return false;
        };
        match copy.follow(term) {
            Follow::Stay(pushed) => {
                if pushed > 0 {
                    self.new_output = true;
                }
                self.offset = term.grid().display_offset();
                true
            }
            Follow::Leave => {
                self.leave_copy(term);
                false
            }
        }
    }

    fn leave_copy(&mut self, term: &mut Term<Listener>) {
        if let Some(copy) = self.copy.take() {
            self.restore_history |= copy.leave(term);
            self.dirty = true;
        }
        self.settle_history(term);
    }

    /// Ends copy mode, if it is on, for the mouse or Find.
    fn end_copy(&mut self) {
        if self.copy.is_some() {
            let shared = self.term.clone();
            self.leave_copy(&mut shared.all());
        }
    }

    /// Puts history's usual limit back once the main screen copy mode raised it on shows again.
    fn settle_history(&mut self, term: &mut Term<Listener>) {
        if self.restore_history && !term.mode().contains(TermMode::ALT_SCREEN) {
            term.grid_mut().update_history(self.scrollback);
            self.restore_history = false;
        }
    }

    /// The directory of the program in front, else the shell's last known one.
    fn current_dir(&self) -> Option<PathBuf> {
        platform::foreground_pgid(self.master.as_raw_fd())
            .and_then(platform::process_cwd)
            .or_else(|| lock(&self.cwd).clone())
    }

    /// Tells the tab once the shell waits for input, after the frame that shows its prompt.
    fn ready_if_due(&mut self) {
        let frame_due = self.frame_due();
        let Some(startup) = &mut self.startup else {
            return;
        };
        let now = Instant::now();
        if now < startup.next_check {
            return;
        }
        if self.dirty && self.visible {
            // A frame is due first; `render` brings the check forward once it is drawn.
            startup.next_check = frame_due;
            return;
        }
        startup.next_check = now + READY_POLL;
        let fd = self.master.as_raw_fd();
        let child = self.child;
        if startup.is_ready(now, platform::line_editing(fd), || {
            shell_holds_terminal(fd, child)
        }) {
            self.startup = None;
            if self.tracker.state() == LineState::Starting {
                self.confirm_by = Some(now + CONFIRM_GRACE);
            }
            self.announced_ready = true;
            self.outlet.send(SessionEvent::Ready);
        }
    }

    /// When the next frame may be sent: a moment after the last, once the page has taken it in.
    fn frame_due(&self) -> Instant {
        let due = self.last_frame + FRAME_INTERVAL;
        match self.frame_in_flight {
            Some(sent) => due.max(sent + FRAME_ACK_TIMEOUT),
            None => due,
        }
    }

    fn render_if_due(&mut self) {
        if self.dirty && self.visible && Instant::now() >= self.frame_due() {
            self.render();
        }
    }

    fn render(&mut self) {
        let shared = self.term.clone();
        // A frame reads the scrollback when it shows some, or when what it marks may be there.
        let marking = self.find.is_some() || self.copy.is_some();
        let mut term = shared
            .lock(|term| marking || term.selection.is_some() || term.grid().display_offset() > 0);
        self.follow_copy(&mut term);
        let mut frame = term_core::frame(&mut term, self.force_full);
        // While scrolled back, output keeps the view still by raising the display offset as it
        // pushes lines into history. Text found earlier has moved up by as many lines.
        let pushed = frame.offset as i32 - self.offset as i32;
        if pushed > 0 {
            if let Some(find) = &mut self.find {
                find.shift(pushed);
            }
        }
        if frame.offset == 0 {
            self.new_output = false;
        }
        if let Some(find) = &mut self.find {
            frame.matches = find::visible_matches(&term, &mut find.regex)
                .iter()
                .filter_map(|found| Span::in_view(&term, *found.start(), *found.end(), false))
                .collect();
            frame.focused = find
                .focused
                .as_ref()
                .and_then(|(found, _)| Span::in_view(&term, *found.start(), *found.end(), false));
            frame.find = Some(find.status());
        }
        if let Some(copy) = &mut self.copy {
            frame.copy = Some(copy.status(&term));
            (frame.matches, frame.focused) = copy.matches(&term);
        }
        drop(term);
        if self.keyboard.flags() & keyboard::DISAMBIGUATE != 0 {
            frame.mode |= term_core::mode::KITTY_DISAMBIGUATE;
        }
        frame.new_output = self.new_output;
        frame.scroll_seq = self.scroll_seq;
        self.offset = frame.offset;
        self.dirty = false;
        self.force_full = false;
        self.last_frame = Instant::now();
        self.frame_in_flight = Some(self.last_frame);
        if let Some(startup) = &mut self.startup {
            // The prompt may be in this frame.
            startup.next_check = startup.next_check.min(self.last_frame);
        }
        self.outlet.send(SessionEvent::Frame(Box::new(frame)));
        self.publish_line();
    }

    /// Tells the tab where the shell stands, after the frame that shows it.
    fn publish_line(&mut self) {
        // A password prompt prints before it reads, so a frame comes before its first key.
        self.check_hidden_input();
        let line = (self.tracker.state(), self.tracker.seq());
        if self.published_line != Some(line) {
            self.published_line = Some(line);
            self.outlet.send(SessionEvent::CommandLine {
                state: line.0,
                seq: line.1,
            });
        }
    }

    /// A program reads a line the terminal doesn't echo, such as a password, while the shell
    /// seemed to wait at its prompt: a hook of the shell's asks for it, or a program in the
    /// background. Whatever the markers said, the line isn't the smart command line's, so
    /// nothing typed into it is suggested, highlighted, run or stored (SEC-03).
    fn check_hidden_input(&mut self) {
        if matches!(self.tracker.state(), LineState::Prompt | LineState::Native)
            && platform::hidden_input(self.master.as_raw_fd())
        {
            self.tracker.hidden_input();
            self.dirty = true;
        }
    }

    fn poll_if_due(&mut self) {
        let now = Instant::now();
        if now < self.next_poll || self.exited.load(Ordering::Relaxed) {
            return;
        }
        self.next_poll = now + IDLE_POLL;
        self.check_hidden_input();

        let pgid = platform::foreground_pgid(self.master.as_raw_fd());
        // A program in front means the prompt is gone, whatever the markers said (SCL-02).
        if matches!(self.tracker.state(), LineState::Prompt | LineState::Native) {
            let shell = self.shell_group();
            self.tracker.foreground(pgid.is_some() && pgid == shell);
            self.dirty |= !matches!(self.tracker.state(), LineState::Prompt | LineState::Native);
        }
        let program = pgid.and_then(platform::process_name);
        let cwd = pgid.and_then(platform::process_cwd);
        self.titles.update_process(pgid, program, cwd);
        if let Some(cwd) = self.titles.cwd() {
            *lock(&self.cwd) = Some(cwd.to_owned());
        }
        self.publish_titles();
    }

    /// Tells the tab of its titles, if they changed: now, or once a moment has passed since it
    /// was last told (REL-01).
    fn publish_titles(&mut self) {
        let now = Instant::now();
        match self.titles_sent {
            Some(sent) if now < sent + TITLE_INTERVAL => {
                self.titles_due = Some(sent + TITLE_INTERVAL);
            }
            _ => self.send_titles(now),
        }
    }

    fn titles_if_due(&mut self) {
        let now = Instant::now();
        if self.titles_due.is_some_and(|due| now >= due) {
            self.send_titles(now);
        }
    }

    fn send_titles(&mut self, now: Instant) {
        self.titles_due = None;
        let titles = self.titles.compose(&self.home, &self.app_name);
        if self.published.as_ref() != Some(&titles) {
            self.published = Some(titles.clone());
            self.titles_sent = Some(now);
            self.outlet.send(SessionEvent::Title(titles));
        }
    }

    /// Keeps combining marks to a few a cell (REL-01), once output has come, hidden or not.
    fn trim_marks(&mut self) {
        let output = self.term.output.load(Ordering::SeqCst);
        if output == self.trimmed {
            return;
        }
        term_core::repair::trim_marks(&mut self.term.screen());
        // Output counted since may be parsed only later: it is trimmed at the next turn.
        self.trimmed = output;
    }
}

/// The lines of pasted `text`, the last one counted only when something is on it.
fn pasted_lines(text: &str) -> usize {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.lines().count()
}

/// Encodes pasted text. Line endings become CR like typed Returns. In bracketed paste mode, ESC
/// and C1 CSI are removed so the text cannot end the paste early and run as commands. Without it,
/// a paste is text alone: other control characters than tab are dropped, so it can't press a key
/// that runs or edits the line, such as bash's ⌃O, even when a program put it on the clipboard
/// (SEC-04, SEC-05). Its line endings are confirmed before it is sent.
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let text: String = text
            .chars()
            .filter(|&c| c != '\x1b' && c != '\u{9b}')
            .collect();
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        let text: String = text
            .chars()
            .filter(|&c| matches!(c, '\t' | '\r') || !c.is_control())
            .collect();
        text.into_bytes()
    }
}

/// Converts the frontend's measurements to a PTY size. Pixel sizes are clamped so their products
/// fit the kernel's 16-bit window size fields.
fn window_size(cols: u16, rows: u16, cell_width: f64, cell_height: f64) -> WindowSize {
    let cell = |px: f64| px.round().clamp(1.0, 60.0) as u16;
    WindowSize {
        num_cols: cols.clamp(term_core::MIN_COLUMNS as u16, 1000),
        num_lines: rows.clamp(1, 1000),
        cell_width: cell(cell_width),
        cell_height: cell(cell_height),
    }
}

/// Decides what a found link opens. URLs open as they are, explicit hyperlinks with a scheme
/// too. A path opens by its absolute path, relative to the session's directory as it is now,
/// when the link is shown, so a change of directory before the click can't change what opens;
/// a path in text must exist to be a link.
fn resolve_link(found: FoundLink, cwd: Option<PathBuf>) -> Option<Link> {
    let target = if found.explicit && platform::open::has_scheme(&found.text) {
        found.text
    } else if found.explicit {
        let home = platform::home_dir();
        let path = platform::paths::expand_tilde(&found.text, &home);
        cwd.unwrap_or(home)
            .join(path)
            .to_string_lossy()
            .into_owned()
    } else {
        match links::classify(&found.text)? {
            Target::Url(url) => url,
            Target::Path(path) => {
                let home = platform::home_dir();
                let path = platform::paths::expand_tilde(&path, &home);
                let path = cwd.unwrap_or(home).join(path);
                if !path.exists() {
                    return None;
                }
                path.to_string_lossy().into_owned()
            }
        }
    };
    Some(Link {
        target,
        span: found.span,
        reveals: false,
        refused: None,
    })
}

/// Resolves a found link and decides what opening it does, before it is shown (SEC-06): for
/// ⌘-hover, ⌘-click and `gx` alike. Files are looked up with a deadline, so a slow file system
/// can't hold up the terminal; past it, there is no link.
fn check_link(found: FoundLink, cwd: Option<PathBuf>, home: PathBuf) -> Option<Link> {
    platform::fs::with_deadline(DIRECTORY_TIMEOUT, move || {
        let mut link = resolve_link(found, cwd.clone())?;
        let cwd = cwd.unwrap_or_else(|| home.clone());
        match platform::open::classify(&link.target, &cwd, &home) {
            Ok(action) => link.reveals = matches!(action, platform::open::Action::Reveal(_)),
            Err(err) => link.refused = Some(err),
        }
        Some(link)
    })
    .flatten()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn session_spawn(
    app: AppHandle,
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    settings: State<'_, SettingsStore>,
    scripts: State<'_, shell::Installed>,
    log: State<'_, CommandLog>,
    on_event: Channel<SessionEvent>,
    cols: u16,
    rows: u16,
    cell_width: f64,
    cell_height: f64,
    cwd: Option<String>,
    cwd_from: Option<u64>,
    private: Option<bool>,
) -> Result<u64, String> {
    let appearance = settings.appearance();
    let settings = settings.get();
    let cwd = cwd_from
        .and_then(|id| sessions.cwd(id))
        .or_else(|| cwd.map(PathBuf::from))
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(platform::home_dir);
    let info = app.package_info();
    let options = SpawnOptions {
        size: window_size(cols, rows, cell_width, cell_height),
        cwd,
        launch: Launch::LoginShell(settings.shell.map(PathBuf::from)),
        scrollback: settings.scrollback_lines,
        allow_clipboard_writes: settings.allow_clipboard_writes,
        clipboard: Box::new(|text| {
            platform::clipboard::write_text(&text);
        }),
        app_name: info.name.clone(),
        app_version: info.version.to_string(),
        palette: appearance.colors.terminal(),
        dark: appearance.dark(),
        // Turned off, the smart command line leaves new shells as they are (SCL-06, ARC-04).
        integration: settings.smart_command_line.then(|| scripts.get()).flatten(),
        on_command: Some(log.0.clone()),
        private: private.unwrap_or(false),
    };
    let sink: Sink = Arc::new(move |event| {
        let _ = on_event.send(event);
    });
    sessions
        .spawn(window.label(), options, sink)
        .map_err(|err| err.to_string())
}

/// A tab moved here from another window (USA-02) takes over session `id`, whose events now come
/// to `on_event`; its view here is `cols` × `rows` cells, and shown or not.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn session_attach(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    on_event: Channel<SessionEvent>,
    id: u64,
    cols: u16,
    rows: u16,
    cell_width: f64,
    cell_height: f64,
    visible: bool,
) -> Result<(), String> {
    let sink: Sink = Arc::new(move |event| {
        let _ = on_event.send(event);
    });
    let size = window_size(cols, rows, cell_width, cell_height);
    sessions.attach(id, window.label(), sink, size, visible)
}

#[tauri::command]
pub fn session_input(sessions: State<'_, Sessions>, id: u64, data: String) -> Result<(), String> {
    sessions.send(id, WorkerMsg::Input(data.into_bytes()))
}

/// Hands the shell what the smart command line finished (SCL-04). Like typing, it is not
/// waited for, so it stays in order with the keys typed after it. A shell no longer waiting at
/// its prompt gets nothing.
#[tauri::command]
pub fn session_command_line(
    sessions: State<'_, Sessions>,
    id: u64,
    seq: u32,
    action: LineAction,
) -> Result<(), String> {
    sessions.command_line(id, seq, action)
}

/// Sends a mouse report (TERM-03), as raw bytes: legacy reports are not UTF-8.
#[tauri::command]
pub fn session_report(
    sessions: State<'_, Sessions>,
    id: u64,
    bytes: Vec<u8>,
) -> Result<(), String> {
    sessions.send(id, WorkerMsg::Report(bytes))
}

/// Pastes `text`. One the program would run line by line comes back as `confirmPaste` to be
/// asked about, and is sent once `confirmed` (SEC-04).
#[tauri::command]
pub fn session_paste(
    sessions: State<'_, Sessions>,
    id: u64,
    text: String,
    confirmed: Option<bool>,
) -> Result<(), String> {
    let confirmed = confirmed.unwrap_or(false);
    sessions.send(id, WorkerMsg::Paste { text, confirmed })
}

#[tauri::command]
pub fn session_resize(
    sessions: State<'_, Sessions>,
    id: u64,
    cols: u16,
    rows: u16,
    cell_width: f64,
    cell_height: f64,
) -> Result<(), String> {
    sessions.send(
        id,
        WorkerMsg::Resize(window_size(cols, rows, cell_width, cell_height)),
    )
}

/// Scrolls the view by `delta` lines (positive is up, into history), or to the bottom. Frames
/// echo `seq` from the first one that shows this scroll.
/// Scrolls the view by `delta` lines, up for positive; or to the bottom; or, with `to`, to the top
/// or bottom or by a page, as View ▸ Scroll does (USA-01).
#[tauri::command]
pub fn session_scroll(
    sessions: State<'_, Sessions>,
    id: u64,
    delta: i32,
    to_bottom: Option<bool>,
    to: Option<String>,
    seq: Option<u32>,
) -> Result<(), String> {
    let scroll = match to.as_deref() {
        Some("top") => Scroll::Top,
        Some("bottom") => Scroll::Bottom,
        Some("page-up") => Scroll::PageUp,
        Some("page-down") => Scroll::PageDown,
        Some(other) => return Err(format!("can’t scroll to {other}")),
        None if to_bottom == Some(true) => Scroll::Bottom,
        None => Scroll::Delta(delta),
    };
    sessions.send(id, WorkerMsg::Scroll(scroll, seq))
}

#[tauri::command]
pub fn session_set_visible(
    sessions: State<'_, Sessions>,
    id: u64,
    visible: bool,
) -> Result<(), String> {
    sessions.send(id, WorkerMsg::Visible(visible))
}

/// The page has taken in session `id`'s last frame, so the next may come. Not on the main
/// thread, where typing is handled.
#[tauri::command]
pub async fn session_frame_shown(sessions: State<'_, Sessions>, id: u64) -> Result<(), String> {
    sessions.send(id, WorkerMsg::FrameShown)
}

/// Tells a program that asked (mode 1004) that its tab gained or lost focus.
#[tauri::command]
pub fn session_focus(sessions: State<'_, Sessions>, id: u64, focused: bool) -> Result<(), String> {
    sessions.send(id, WorkerMsg::Focus(focused))
}

/// Starts a selection at a viewport cell. `right`: the pointer is in the cell's right half.
#[tauri::command]
pub fn session_select(
    sessions: State<'_, Sessions>,
    id: u64,
    kind: SelectionKind,
    row: usize,
    col: usize,
    right: bool,
) -> Result<(), String> {
    sessions.send(
        id,
        WorkerMsg::Select {
            kind,
            row,
            col,
            right,
        },
    )
}

#[tauri::command]
pub fn session_select_extend(
    sessions: State<'_, Sessions>,
    id: u64,
    row: usize,
    col: usize,
    right: bool,
) -> Result<(), String> {
    sessions.send(id, WorkerMsg::ExtendSelection { row, col, right })
}

#[tauri::command]
pub fn session_select_clear(sessions: State<'_, Sessions>, id: u64) -> Result<(), String> {
    sessions.send(id, WorkerMsg::ClearSelection)
}

#[tauri::command]
pub fn session_select_all(sessions: State<'_, Sessions>, id: u64) -> Result<(), String> {
    sessions.send(id, WorkerMsg::SelectAll)
}

/// Copies the selection as plain text. Returns whether there was anything to copy.
#[tauri::command]
pub async fn session_copy(sessions: State<'_, Sessions>, id: u64) -> Result<bool, String> {
    match answer(id, sessions.ask(id, WorkerMsg::Copy)?).await? {
        Some(text) if platform::clipboard::write_text(&text) => Ok(true),
        Some(_) => Err("Couldn’t write to the clipboard.".into()),
        None => Ok(false),
    }
}

/// Hands copy mode a key's meaning. Like typing, it is not waited for, so commands stay in order.
#[tauri::command]
pub fn session_copy_mode(
    sessions: State<'_, Sessions>,
    id: u64,
    command: CopyCommand,
) -> Result<(), String> {
    sessions.send(id, WorkerMsg::CopyMode(command))
}

/// Opens Find with `query`, or updates it as the query changes.
#[tauri::command]
pub async fn session_find(
    sessions: State<'_, Sessions>,
    id: u64,
    query: String,
    case_sensitive: bool,
) -> Result<FindStatus, String> {
    let asked = sessions.ask(id, |reply| WorkerMsg::Find {
        query,
        case_sensitive,
        reply,
    })?;
    answer(id, asked).await
}

/// Focuses the next match up (older) or down (newer).
#[tauri::command]
pub async fn session_find_step(
    sessions: State<'_, Sessions>,
    id: u64,
    up: bool,
) -> Result<FindStatus, String> {
    let asked = sessions.ask(id, |reply| WorkerMsg::FindStep { up, reply })?;
    answer(id, asked).await
}

#[tauri::command]
pub fn session_find_close(sessions: State<'_, Sessions>, id: u64) -> Result<(), String> {
    sessions.send(id, WorkerMsg::FindClose)
}

/// The link or existing file path at a viewport cell, for ⌘-hover (TERM-11), with what opening
/// it would do (SEC-06).
#[tauri::command]
pub async fn session_link_at(
    sessions: State<'_, Sessions>,
    id: u64,
    row: usize,
    col: usize,
) -> Result<Option<Link>, String> {
    let asked = sessions.ask(id, |reply| WorkerMsg::LinkAt { row, col, reply })?;
    let Some(found) = answer(id, asked).await? else {
        return Ok(None);
    };
    Ok(check_link(found, sessions.cwd(id), platform::home_dir()))
}

/// Opens the link at a viewport cell on ⌘-click, if it is the one shown there: `shown` is the
/// target its bubble shows (SEC-06). A link that changed since, as the screen or the directory
/// did, isn't opened; it comes back to be shown instead.
#[tauri::command]
pub async fn session_open_link(
    sessions: State<'_, Sessions>,
    id: u64,
    row: usize,
    col: usize,
    shown: String,
) -> Result<Option<Link>, String> {
    let asked = sessions.ask(id, |reply| WorkerMsg::LinkAt { row, col, reply })?;
    let gone = || "The link is no longer there.".to_owned();
    let found = answer(id, asked).await?.ok_or_else(gone)?;
    let home = platform::home_dir();
    let cwd = sessions.cwd(id);
    let link = check_link(found, cwd.clone(), home.clone()).ok_or_else(gone)?;
    match click(link, &shown)? {
        Click::Show(link) => Ok(Some(*link)),
        Click::Open(target) => {
            platform::open::open(&target, &cwd.unwrap_or_else(|| home.clone()), &home)?;
            Ok(None)
        }
    }
}

/// What a ⌘-click does.
#[derive(Debug, PartialEq, Eq)]
enum Click {
    Open(String),
    /// The link there isn't the one shown: it is shown instead.
    Show(Box<Link>),
}

/// What a ⌘-click on `link` does, its bubble having shown `shown` (SEC-06): it opens only the
/// target shown, and only one that opens.
fn click(link: Link, shown: &str) -> Result<Click, String> {
    if link.target != shown {
        return Ok(Click::Show(Box::new(link)));
    }
    match link.refused {
        Some(refused) => Err(refused),
        None => Ok(Click::Open(link.target)),
    }
}

/// The program running in the session, if any, so closing it can ask first (TERM-13).
#[tauri::command]
pub async fn session_busy_program(
    sessions: State<'_, Sessions>,
    id: u64,
) -> Result<Option<String>, String> {
    Ok(sessions.busy_program(id))
}

#[tauri::command]
pub fn session_close(sessions: State<'_, Sessions>, id: u64) {
    sessions.close(id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy_mode::Motion;
    use alacritty_terminal::term::ClipboardType;
    use alacritty_terminal::vte::ansi::NamedColor;

    fn options(launch: Launch) -> SpawnOptions {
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
        }
    }

    fn test_palette() -> Palette {
        let rgb = |r, g, b| term_core::Rgb { r, g, b };
        Palette {
            fg: rgb(0xd9, 0xdc, 0xe3),
            bg: rgb(0x16, 0x18, 0x1d),
            cursor: rgb(0xe8, 0xb0, 0x4a),
            ansi: std::array::from_fn(|n| rgb(n as u8 * 16, 0x80, 0x40)),
        }
    }

    fn program(program: &str, args: &[&str]) -> Launch {
        Launch::Program(
            program.into(),
            args.iter().map(|arg| arg.to_string()).collect(),
        )
    }

    /// Starts a session whose frames are taken in as soon as they come, as the page takes them.
    fn spawn_with(sessions: &Sessions, options: SpawnOptions) -> Receiver<SessionEvent> {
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

    /// Starts a session whose frames the page never says it has taken in.
    fn spawn_unacknowledged(sessions: &Sessions, options: SpawnOptions) -> Receiver<SessionEvent> {
        let (tx, rx) = mpsc::channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tx.send(event);
        });
        sessions.spawn("win-test", options, sink).unwrap();
        rx
    }

    /// Waits for the next frame from `rx`, at most `limit`. Whether it came.
    fn next_frame(rx: &Receiver<SessionEvent>, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(SessionEvent::Frame(_)) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        false
    }

    /// When each frame came, from `rx`, for `limit`.
    fn frame_times(rx: &Receiver<SessionEvent>, limit: Duration) -> Vec<Instant> {
        let until = Instant::now() + limit;
        let mut times = Vec::new();
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(SessionEvent::Frame(_)) => times.push(Instant::now()),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        times
    }

    #[test]
    fn a_frame_waits_until_the_page_has_taken_in_the_last() {
        let sessions = Sessions::default();
        let rx = spawn_unacknowledged(
            &sessions,
            options(program(
                "/bin/sh",
                &["-c", "while :; do echo x; sleep 0.005; done"],
            )),
        );
        // The first frame comes; while it is unacknowledged, no other does.
        assert!(
            next_frame(&rx, Duration::from_secs(5)),
            "a first frame should come"
        );
        let held = frame_times(&rx, FRAME_ACK_TIMEOUT / 2);
        assert!(held.is_empty(), "{} frames came unacknowledged", held.len());
        // Once the page has taken it in, the next comes at once.
        let shown = Instant::now();
        sessions.send(1, WorkerMsg::FrameShown).unwrap();
        assert!(
            next_frame(&rx, FRAME_ACK_TIMEOUT / 2),
            "{:?}",
            shown.elapsed()
        );
    }

    #[test]
    fn frames_go_on_when_the_page_never_says_it_drew_them() {
        let sessions = Sessions::default();
        let rx = spawn_unacknowledged(
            &sessions,
            options(program(
                "/bin/sh",
                &["-c", "while :; do echo x; sleep 0.005; done"],
            )),
        );
        let times = frame_times(&rx, FRAME_ACK_TIMEOUT * 4);
        assert!(times.len() >= 3, "only {} frames came", times.len());
        for pair in times.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(
                gap >= FRAME_ACK_TIMEOUT - Duration::from_millis(20),
                "{gap:?}"
            );
        }
    }

    #[test]
    fn a_tab_coming_into_view_draws_at_once() {
        let sessions = Sessions::default();
        let rx = spawn_unacknowledged(
            &sessions,
            options(program(
                "/bin/sh",
                &["-c", "while :; do echo x; sleep 0.005; done"],
            )),
        );
        assert!(
            next_frame(&rx, Duration::from_secs(5)),
            "a first frame should come"
        );
        // Hidden with a frame unacknowledged, then shown again.
        sessions.send(1, WorkerMsg::Visible(false)).unwrap();
        while rx.try_recv().is_ok() {}
        let shown = Instant::now();
        sessions.send(1, WorkerMsg::Visible(true)).unwrap();
        assert!(
            next_frame(&rx, FRAME_ACK_TIMEOUT / 2),
            "{:?}",
            shown.elapsed()
        );
    }

    fn spawn(sessions: &Sessions, program_name: &str, args: &[&str]) -> Receiver<SessionEvent> {
        spawn_with(sessions, options(program(program_name, args)))
    }

    fn collect_until_exit(rx: &Receiver<SessionEvent>) -> (String, Option<i32>) {
        let mut text = String::new();
        loop {
            match rx
                .recv_timeout(Duration::from_secs(10))
                .expect("session should exit")
            {
                SessionEvent::Frame(frame) => {
                    for row in frame.lines {
                        text.extend(row.1.into_iter().map(|run| run.1));
                        text.push('\n');
                    }
                }
                SessionEvent::Exited { code } => return (text, code),
                SessionEvent::Failed => panic!("the session failed"),
                SessionEvent::Title(_)
                | SessionEvent::Bell
                | SessionEvent::Ready
                | SessionEvent::CommandLine { .. }
                | SessionEvent::ConfirmPaste { .. } => {}
            }
        }
    }

    /// Waits for `Failed` from `rx`; what came before it, and whether anything but frames came
    /// after it, within a moment.
    fn until_failed(rx: &Receiver<SessionEvent>) -> Vec<SessionEvent> {
        let mut before = Vec::new();
        loop {
            match rx
                .recv_timeout(Duration::from_secs(10))
                .expect("the session should fail")
            {
                SessionEvent::Failed => break,
                event => before.push(event),
            }
        }
        // Once only, and the tab hears nothing more of the session.
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        before
    }

    /// Whether process `pid` is gone, within 5 s.
    fn ends(pid: i32) -> bool {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            // SAFETY: signal 0 only checks whether the process exists.
            if unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// The child of session `id`, the first process on its terminal.
    fn child_of(sessions: &Sessions, id: u64) -> i32 {
        lock(&sessions.sessions).get(&id).unwrap().child
    }

    #[test]
    fn a_bug_in_one_session_stops_it_alone() {
        let sessions = Sessions::default();
        let failing = spawn(&sessions, "/bin/sh", &["-c", "echo started; sleep 30"]);
        let other = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "read line; printf 'got:%s' \"$line\""],
        );
        let shell = child_of(&sessions, 1);
        frame_where(&failing, |frame| {
            frame
                .lines
                .iter()
                .any(|row| row.1.iter().any(|run| run.1.contains("started")))
        });

        sessions.send(1, WorkerMsg::Panic).unwrap();
        until_failed(&failing);
        assert!(ends(shell), "its shell was hung up");
        // Asking it something fails at once, rather than after the time limit.
        let asked = Instant::now();
        assert!(sessions.request(1, WorkerMsg::Copy).is_err());
        assert!(asked.elapsed() < Duration::from_secs(1));
        assert!(lock(&sessions.sessions)[&1].exited.load(Ordering::SeqCst));
        sessions.close(1);

        // The other session goes on as if nothing happened.
        sessions
            .send(2, WorkerMsg::Input(b"ping\r".to_vec()))
            .unwrap();
        let (text, code) = collect_until_exit(&other);
        assert!(text.contains("got:ping"), "frames were: {text:?}");
        assert_eq!(code, Some(0));
    }

    #[test]
    fn a_bug_while_reading_output_stops_that_session_alone() {
        let sessions = Sessions::default();
        let failing = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                "sleep 0.2; printf '%s' \"$0\"; sleep 30",
                PANIC_IN_PTY_THREAD,
            ],
        );
        let other = spawn(&sessions, "/bin/sh", &["-c", "sleep 1; printf still-here"]);
        let shell = child_of(&sessions, 1);
        until_failed(&failing);
        assert!(ends(shell), "its shell was hung up");
        let (text, code) = collect_until_exit(&other);
        assert!(text.contains("still-here"), "frames were: {text:?}");
        assert_eq!(code, Some(0));
    }

    /// What `look` finds in session `id`'s worker.
    fn peek<R: Send + 'static>(
        sessions: &Sessions,
        id: u64,
        look: impl FnOnce(&mut Worker) -> R + Send + 'static,
    ) -> R {
        sessions
            .request(id, |reply| {
                WorkerMsg::Peek(Box::new(move |worker| {
                    let _ = reply.send(look(worker));
                }))
            })
            .unwrap()
    }

    /// Waits for a frame from `rx` that shows `text`.
    fn shows(rx: &Receiver<SessionEvent>, text: &str) -> Frame {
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

    #[test]
    fn a_flood_of_bells_rings_a_few_times_a_second() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                "yes \"$(printf '\\a')\" | head -c 2000000; sleep 1; printf done",
            ],
        );
        let started = Instant::now();
        let mut bells = 0;
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).expect("an event") {
                SessionEvent::Bell => bells += 1,
                SessionEvent::Frame(frame) => {
                    let text: String = frame
                        .lines
                        .iter()
                        .flat_map(|row| &row.1)
                        .map(|run| run.1.as_str())
                        .collect();
                    if text.contains("done") {
                        break;
                    }
                }
                SessionEvent::Exited { .. } | SessionEvent::Failed => panic!("ended first"),
                _ => {}
            }
        }
        let seconds = started.elapsed().as_secs_f64();
        assert!(bells >= 1);
        assert!(
            f64::from(bells) <= seconds * 10.0 + 2.0,
            "{bells} bells in {seconds:.1} s"
        );
    }

    #[test]
    fn a_flood_of_titles_reaches_the_tab_a_few_at_a_time_the_last_one_last() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                "i=0; while [ $i -lt 3000 ]; do printf '\\033]2;title %s\\007' $i; i=$((i+1)); done; printf '\\033]2;last\\007done'; sleep 5",
            ],
        );
        let started = Instant::now();
        let mut titles = Vec::new();
        let mut done = None;
        while done.is_none_or(|at: Instant| at.elapsed() < Duration::from_millis(200)) {
            match rx.recv_timeout(Duration::from_secs(10)).expect("an event") {
                SessionEvent::Title(title) => titles.push(title.tab),
                SessionEvent::Frame(frame) => {
                    let text: String = frame
                        .lines
                        .iter()
                        .flat_map(|row| &row.1)
                        .map(|run| run.1.as_str())
                        .collect();
                    if text.contains("done") && done.is_none() {
                        done = Some(Instant::now());
                    }
                }
                SessionEvent::Exited { .. } | SessionEvent::Failed => panic!("ended first"),
                _ => {}
            }
        }
        let seconds = started.elapsed().as_secs_f64();
        assert!(
            titles.len() as f64 <= seconds * 20.0 + 3.0,
            "{} titles in {seconds:.1} s",
            titles.len()
        );
        assert_eq!(
            titles.last().map(String::as_str),
            Some("last"),
            "{titles:?}"
        );
    }

    #[test]
    fn answers_to_a_program_that_never_reads_them_stop_piling_up() {
        let sessions = Sessions::default();
        // A million queries, a few MB of answers, none read.
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                "yes \"$(printf '\\033[c')\" | head -c 4000000; printf done; sleep 30",
            ],
        );
        shows(&rx, "done");
        let unwritten = peek(&sessions, 1, |worker| {
            worker.sent - worker.written.load(Ordering::SeqCst)
        });
        assert!(unwritten <= MAX_UNWRITTEN + 64, "{unwritten} bytes wait");
        // What the user types still goes, beyond the limit.
        let before = peek(&sessions, 1, |worker| worker.sent);
        sessions
            .send(1, WorkerMsg::Input(vec![b'x'; 4096]))
            .unwrap();
        let after = peek(&sessions, 1, |worker| worker.sent);
        assert!(after >= before + 4096, "typing is never dropped");
    }

    #[test]
    fn an_osc_that_never_ends_is_dropped_and_output_goes_on() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                "printf '\\033]2;'; head -c 3000000 /dev/zero | tr '\\0' x; printf '\\007after'; sleep 30",
            ],
        );
        let mut title = None;
        let frame = frame_where(&rx, |frame| {
            frame.lines.iter().any(|row| {
                row.1
                    .iter()
                    .map(|run| run.1.as_str())
                    .collect::<String>()
                    .contains("after")
            })
        });
        assert!(frame
            .lines
            .iter()
            .all(|row| !row.1.iter().any(|run| run.1.contains("xxxx"))));
        while let Ok(event) = rx.try_recv() {
            if let SessionEvent::Title(titles) = event {
                title = Some(titles.tab);
            }
        }
        assert!(
            title.as_ref().is_none_or(|title| title.len() < 4096),
            "{title:?}"
        );
    }

    #[test]
    fn half_a_wide_character_deleted_harms_nothing() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "printf '\\033[H中\\033[H\\033[Pok\\033[H'; sleep 30"],
        );
        shows(&rx, "ok");
        // Drawing, ⌘-hover, selecting and copying, Find and copy mode, all from column 0.
        assert!(sessions
            .request(1, |reply| WorkerMsg::LinkAt {
                row: 0,
                col: 0,
                reply
            })
            .is_ok());
        sessions
            .send(
                1,
                WorkerMsg::Select {
                    kind: SelectionKind::Word,
                    row: 0,
                    col: 0,
                    right: false,
                },
            )
            .unwrap();
        assert!(sessions.request(1, WorkerMsg::Copy).is_ok());
        let found = sessions.request(1, |reply| WorkerMsg::Find {
            query: "ok".into(),
            case_sensitive: false,
            reply,
        });
        assert!(found.is_ok());
        sessions
            .send(1, WorkerMsg::CopyMode(CopyCommand::Enter { seq: 1 }))
            .unwrap();
        sessions
            .send(
                1,
                WorkerMsg::CopyMode(CopyCommand::Search {
                    pattern: "中".into(),
                    backward: true,
                    count: 2,
                }),
            )
            .unwrap();
        sessions
            .send(1, WorkerMsg::Resize(window_size(1, 3, 8.0, 16.0)))
            .unwrap();
        sessions
            .send(1, WorkerMsg::Resize(window_size(40, 5, 8.0, 16.0)))
            .unwrap();
        // Still there, and drawing.
        assert_eq!(peek(&sessions, 1, |worker| worker.size.num_cols), 40);
        while let Ok(event) = rx.try_recv() {
            assert!(!matches!(event, SessionEvent::Failed));
        }
    }

    #[test]
    fn combining_marks_are_trimmed_in_a_hidden_tab_too() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                "sleep 0.3; printf a; yes \"$(printf '\\314\\201')\" | tr -d '\\n' | head -c 2000000; printf ' done'; sleep 30",
            ],
        );
        sessions.send(1, WorkerMsg::Visible(false)).unwrap();
        // Hidden, it draws nothing; it trims all the same.
        let until = Instant::now() + Duration::from_secs(20);
        let most = loop {
            let most = peek(&sessions, 1, |worker| {
                let term = worker.term.screen();
                let line = &term.grid()[Line(0)];
                let marks = (0..term.columns())
                    .map(|col| {
                        line[alacritty_terminal::index::Column(col)]
                            .zerowidth()
                            .map_or(0, <[char]>::len)
                    })
                    .max();
                let done = (0..term.columns())
                    .any(|col| line[alacritty_terminal::index::Column(col)].c == 'd');
                (marks.unwrap_or(0), done)
            });
            if most.1 || Instant::now() > until {
                break most.0;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(most <= term_core::repair::MAX_MARKS, "{most} marks");
        sessions.send(1, WorkerMsg::Visible(true)).unwrap();
        let frame = shows(&rx, "done");
        let longest = frame
            .lines
            .iter()
            .flat_map(|row| &row.1)
            .map(|run| run.1.chars().count())
            .max();
        assert!(longest.unwrap_or(0) <= 1 + term_core::repair::MAX_MARKS + " done".len());
    }

    #[test]
    fn a_program_that_never_reads_holds_up_nothing() {
        let sessions = Sessions::default();
        let _stuck = spawn(&sessions, "/bin/sleep", &["30"]);
        let other = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "read line; printf 'got:%s' \"$line\""],
        );
        // Far more than the terminal holds: the rest waits in the event loop's queue.
        for _ in 0..16 {
            sessions
                .send(1, WorkerMsg::Input(vec![b'x'; 64 * 1024]))
                .unwrap();
        }
        let asked = Instant::now();
        sessions.request(1, WorkerMsg::Copy).unwrap();
        assert!(
            asked.elapsed() < Duration::from_secs(1),
            "its own worker answers"
        );
        sessions
            .send(2, WorkerMsg::Input(b"ping\r".to_vec()))
            .unwrap();
        let (text, _) = collect_until_exit(&other);
        assert!(text.contains("got:ping"), "frames were: {text:?}");
        assert!(asked.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn runs_a_program_and_reports_its_output_and_exit_code() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "printf 'hi from %s' \"$TERM_PROGRAM\"; exit 3"],
        );
        let (text, code) = collect_until_exit(&rx);
        assert!(text.contains("hi from Twominal"), "frames were: {text:?}");
        assert_eq!(code, Some(3));
    }

    #[test]
    fn output_after_a_query_survives_the_program_exiting() {
        // The last read finds the filter waiting for the worker's answer.
        for _ in 0..10 {
            let sessions = Sessions::default();
            let rx = spawn(&sessions, "/bin/sh", &["-c", r"printf 'a\033P$qm\033\\b'"]);
            let (text, _) = collect_until_exit(&rx);
            assert!(text.contains("ab"), "frames were: {text:?}");
        }
    }

    #[test]
    fn input_reaches_the_program() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "read line; printf 'got:%s' \"$line\""],
        );
        sessions
            .send(1, WorkerMsg::Input(b"ping\r".to_vec()))
            .unwrap();
        let (text, code) = collect_until_exit(&rx);
        assert!(text.contains("got:ping"), "frames were: {text:?}");
        assert_eq!(code, Some(0));
    }

    /// The next frame that `matches`, within 10 s.
    fn frame_where(rx: &Receiver<SessionEvent>, matches: impl Fn(&Frame) -> bool) -> Frame {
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

    #[test]
    fn frames_say_which_scroll_they_show() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "seq 1 50; printf done; sleep 5"],
        );
        let row_text =
            |runs: &[term_core::Run]| runs.iter().map(|run| run.1.as_str()).collect::<String>();
        frame_where(&rx, |frame| {
            frame
                .lines
                .iter()
                .any(|row| row_text(&row.1).contains("done"))
        });

        sessions
            .send(1, WorkerMsg::Scroll(Scroll::Delta(3), Some(7)))
            .unwrap();
        let frame = frame_where(&rx, |frame| frame.scroll_seq == 7);
        assert_eq!(
            frame.offset, 3,
            "the frame that echoes the number shows the scroll"
        );
        assert!(frame.above.is_some() && frame.below.is_some());

        // Scrolls the page doesn't number leave the last number alone.
        sessions
            .send(1, WorkerMsg::Scroll(Scroll::Bottom, None))
            .unwrap();
        let frame = frame_where(&rx, |frame| frame.offset == 0);
        assert_eq!(frame.scroll_seq, 7);
        assert_eq!(frame.below, None);
    }

    /// Waits for `Ready` or `Exited`; returns whether it was `Ready`, how long it took, and the
    /// text drawn before it.
    fn wait_ready(rx: &Receiver<SessionEvent>) -> (bool, Duration, String) {
        let start = Instant::now();
        let mut text = String::new();
        loop {
            match rx
                .recv_timeout(Duration::from_secs(10))
                .expect("session should get ready or exit")
            {
                SessionEvent::Ready => return (true, start.elapsed(), text),
                SessionEvent::Exited { .. } => return (false, start.elapsed(), text),
                SessionEvent::Failed => panic!("the session failed"),
                SessionEvent::Frame(frame) => {
                    for row in frame.lines {
                        text.extend(row.1.into_iter().map(|run| run.1));
                    }
                }
                SessionEvent::Title(_)
                | SessionEvent::Bell
                | SessionEvent::CommandLine { .. }
                | SessionEvent::ConfirmPaste { .. } => {}
            }
        }
    }

    #[test]
    fn a_shell_is_ready_once_its_line_editor_reads() {
        let sessions = Sessions::default();
        let rx = spawn(&sessions, "/bin/zsh", &["-f", "-i"]);
        let (ready, took, text) = wait_ready(&rx);
        assert!(ready);
        assert!(
            took < READY_QUIET,
            "the line editor was seen, not the fallback: {took:?}"
        );
        assert!(!text.trim().is_empty(), "the prompt is drawn first");
    }

    #[test]
    fn a_program_leaving_canonical_mode_is_ready() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "stty -icanon -echo; printf ok; sleep 3"],
        );
        let (ready, took, text) = wait_ready(&rx);
        assert!(ready);
        assert!(took < READY_QUIET, "{took:?}");
        assert!(text.contains("ok"), "{text:?}");
    }

    #[test]
    fn a_shell_without_a_line_editor_is_ready_once_it_waits_quietly() {
        let sessions = Sessions::default();
        let rx = spawn(&sessions, "/bin/sh", &["-c", "printf '$ '; read line"]);
        let (ready, took, _) = wait_ready(&rx);
        assert!(ready);
        assert!(took >= READY_QUIET, "{took:?}");
        assert!(took < READY_AT_LATEST, "{took:?}");
    }

    #[test]
    fn a_program_run_while_starting_keeps_the_shell_starting() {
        // Like a slow command in .zshrc: an interactive shell hands it the terminal, and it holds
        // it quietly until it ends.
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/zsh",
            &[
                "-f",
                "-i",
                "-c",
                "printf 'Last login'; /bin/sleep 2.5; exit 0",
            ],
        );
        let (ready, took, _) = wait_ready(&rx);
        assert!(!ready, "Exited came first, after {took:?}");
    }

    #[test]
    fn a_shell_that_exits_at_once_is_never_ready() {
        let sessions = Sessions::default();
        let rx = spawn(&sessions, "/bin/sh", &["-c", "echo broken; exit 1"]);
        let (ready, _, _) = wait_ready(&rx);
        assert!(!ready, "Exited came first");
        while let Ok(event) = rx.recv_timeout(Duration::from_millis(300)) {
            assert!(
                !matches!(event, SessionEvent::Ready),
                "never Ready after Exited"
            );
        }
    }

    #[test]
    fn readiness_falls_back_on_a_quiet_shell_then_on_time() {
        let now = Instant::now();
        let holds = || true;
        let busy = || false;
        let mut startup = Startup::new(now);
        assert!(!startup.is_ready(now, false, holds));
        assert!(startup.is_ready(now, true, busy), "a line editor is enough");
        let later = now + Duration::from_millis(300);
        startup.last_output = Some(later);
        assert!(!startup.is_ready(later + READY_QUIET / 2, false, holds));
        assert!(startup.is_ready(later + READY_QUIET, false, holds));
        assert!(
            !startup.is_ready(later + READY_QUIET, false, busy),
            "a program run by the startup files holds the terminal"
        );
        assert!(startup.is_ready(now + READY_AT_LATEST, false, busy));
    }

    #[test]
    fn closing_a_window_ends_its_sessions() {
        let sessions = Sessions::default();
        let _rx = spawn(&sessions, "/bin/sleep", &["30"]);
        sessions.close_window("win-test");
        assert!(lock(&sessions.sessions).is_empty());
    }

    #[test]
    fn login_shell_runs_as_a_login_shell_with_the_si_02_environment() {
        let sessions = Sessions::default();
        let rx = spawn_with(
            &sessions,
            options(Launch::LoginShell(Some(PathBuf::from("/bin/sh")))),
        );
        sessions
            .send(
                1,
                WorkerMsg::Input(b"echo \"<$0 $SHELL $TERM $TERM_PROGRAM>\"; exit 0\r".to_vec()),
            )
            .unwrap();
        let (text, code) = collect_until_exit(&rx);
        assert!(
            text.contains("<-sh /bin/sh xterm-256color Twominal>"),
            "frames were: {text:?}"
        );
        assert_eq!(code, Some(0));
    }

    #[test]
    fn a_shell_set_in_settings_must_exist() {
        let sessions = Sessions::default();
        let (tx, _rx) = mpsc::channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tx.send(event);
        });
        let launch = Launch::LoginShell(Some(PathBuf::from("/no/such/shell")));
        let err = sessions
            .spawn("win-test", options(launch), sink)
            .map(drop)
            .unwrap_err();
        assert!(err.to_string().contains("/no/such/shell"), "{err}");
    }

    #[test]
    fn programs_can_write_the_clipboard() {
        let sessions = Sessions::default();
        let (clip_tx, clip_rx) = mpsc::channel();
        // The clipboard, then the primary selection twice over, as `"+y` and `"*y` send them.
        let mut options = options(program(
            "/bin/sh",
            &[
                "-c",
                r"printf '\033]52;c;aGVsbG8=\007\033]52;p;aGk=\033\\\033]52;s;eW8=\007'",
            ],
        ));
        options.clipboard = Box::new(move |text| {
            let _ = clip_tx.send(text);
        });
        let rx = spawn_with(&sessions, options);
        collect_until_exit(&rx);
        let written: Vec<String> = clip_rx.try_iter().collect();
        assert_eq!(written, ["hello", "hi", "yo"]);
    }

    #[test]
    fn clipboard_writes_can_be_turned_off() {
        let sessions = Sessions::default();
        let mut options = options(program(
            "/bin/sh",
            &["-c", r"printf '\033]52;c;aGVsbG8=\007\033]52;p;aGk=\007'"],
        ));
        options.allow_clipboard_writes = false;
        let rx = spawn_with(&sessions, options);
        collect_until_exit(&rx);
    }

    #[test]
    fn programs_cannot_read_the_clipboard() {
        use crate::term_core::test::{Events, Harness};

        for allow_writes in [true, false] {
            let events = Events::default();
            let mut harness =
                Harness::with_config(10, 2, term_config(100, allow_writes), events.clone());
            harness.feed(b"\x1b]52;c;?\x07\x1b]52;p;?\x07\x1b]52;c;aGk=\x07");
            let events = lock(&events.0);
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, Event::ClipboardLoad(..))),
                "{events:?}"
            );
            let stored: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    Event::ClipboardStore(ClipboardType::Clipboard, text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            let expected: &[&str] = if allow_writes { &["hi"] } else { &[] };
            assert_eq!(stored, expected);
        }
    }

    /// Pastes into a program that reads the terminal raw, having asked for bracketed paste if
    /// `bracketed`: the events that came of each paste, and what the program read, Returns as `R`
    /// and ESC as `E`.
    fn pasted(bracketed: bool, pastes: &[(&str, bool)]) -> (Vec<SessionEvent>, String) {
        let sessions = Sessions::default();
        let mode = if bracketed { r"\033[?2004h" } else { "" };
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                &format!(
                    "stty raw -echo min 0 time 10; printf '{mode}ready'; sleep 0.5; \
                     dd bs=1000 count=1 2>/dev/null | tr '\\r\\033' 'RE'"
                ),
            ],
        );
        let text = |frame: &Frame| -> String {
            frame
                .lines
                .iter()
                .flat_map(|row| row.1.iter().map(|run| run.1.as_str()))
                .collect()
        };
        frame_where(&rx, |frame| text(frame).contains("ready"));
        let mut events = Vec::new();
        for &(paste, confirmed) in pastes {
            sessions
                .send(
                    1,
                    WorkerMsg::Paste {
                        text: paste.into(),
                        confirmed,
                    },
                )
                .unwrap();
            // An event comes back at once, if any does.
            while let Ok(event) = rx.recv_timeout(Duration::from_millis(100)) {
                if matches!(event, SessionEvent::ConfirmPaste { .. }) {
                    events.push(event);
                }
            }
        }
        (events, collect_until_exit(&rx).0)
    }

    #[test]
    fn a_paste_that_would_run_line_by_line_is_confirmed_first() {
        // SEC-04: unasked, nothing of it goes; one line, or one confirmed, goes as it is.
        let (asked, read) = pasted(
            false,
            &[
                ("one\r\ntwo\n", false),
                ("x\x0fy", false),
                ("three\nfour", true),
            ],
        );
        assert!(
            matches!(&asked[..], [SessionEvent::ConfirmPaste { text, lines: 2 }] if text == "one\r\ntwo\n"),
            "{asked:?}"
        );
        assert!(read.contains("xythreeRfour"), "{read:?}");
        assert!(!read.contains("one"), "{read:?}");

        // A program that asked for bracketed paste gets every line at once, unrun.
        let (asked, read) = pasted(true, &[("a\nb", false)]);
        assert!(asked.is_empty(), "{asked:?}");
        assert!(read.contains("E[200~aRbE[201~"), "{read:?}");
    }

    #[test]
    fn pasted_lines_are_counted_as_the_user_sees_them() {
        assert_eq!(pasted_lines("ls\n"), 1);
        assert_eq!(pasted_lines("a\r\nb"), 2);
        assert_eq!(pasted_lines("a\rb\r"), 2);
        assert_eq!(pasted_lines("a\n\nb\n"), 3);
    }

    #[test]
    fn programs_never_get_their_own_text_back_as_input() {
        // SEC-05: titles, an answerback and the text of a request never come back, where the
        // shell would read them as typed. What is asked is answered by a code, not echoed.
        let text = replies_to(
            r"printf '\033]0;rm -rf a\007\033]2;rm -rf b\007\033[20t\033[21t\005\033P$qrm -rf c\033\\\033P+qrm -rf d\033\\\033[5n'",
            |_| {},
        );
        assert!(!text.contains("rm -rf"), "{text:?}");
        // The line as last drawn: one drawn while the replies were still arriving shows some.
        let replies = text.rsplit("ready").next().unwrap_or_default().trim();
        assert_eq!(replies, r"EP0$rE\EP0+rE\E[0n", "{text:?}");
    }

    /// Runs `script` with the terminal raw, then shows what came back to it, ESC as `E` and BEL
    /// as `G`. `before_reading` runs once the script has printed `ready`.
    fn replies_to(script: &str, before_reading: impl FnOnce(&Sessions)) -> String {
        let sessions = Sessions::default();
        let mut options = options(program(
            "/bin/sh",
            &[
                "-c",
                &format!(
                    "stty raw -echo min 0 time 10; {script}; printf ready; sleep 0.5; \
                     dd bs=1000 count=1 2>/dev/null | tr '\\033\\007' 'EG'"
                ),
            ],
        ));
        options.size = window_size(200, 5, 8.0, 16.0);
        let rx = spawn_with(&sessions, options);
        let mut text = String::new();
        while !text.contains("ready") {
            match rx.recv_timeout(Duration::from_secs(10)).expect("ready") {
                SessionEvent::Frame(frame) => {
                    for row in frame.lines {
                        text.extend(row.1.into_iter().map(|run| run.1));
                    }
                }
                SessionEvent::Exited { .. } => panic!("exited early: {text:?}"),
                _ => {}
            }
        }
        before_reading(&sessions);
        collect_until_exit(&rx).0
    }

    #[test]
    fn programs_can_ask_for_colours() {
        let text = replies_to(
            r"printf '\033]11;?\007\033]10;?\007\033]4;1;?\007\033]4;196;?\007'",
            |_| {},
        );
        for reply in [
            "E]11;rgb:1616/1818/1d1dG",
            "E]10;rgb:d9d9/dcdc/e3e3G",
            "E]4;1;rgb:1010/8080/4040G",
            "E]4;196;rgb:ffff/0000/0000G",
        ] {
            assert!(text.contains(reply), "{reply} in {text:?}");
        }
    }

    #[test]
    fn a_colour_a_program_set_is_the_one_reported() {
        let text = replies_to(r"printf '\033]11;#102030\007\033]11;?\007'", |_| {});
        assert!(text.contains("E]11;rgb:1010/2020/3030G"), "{text:?}");
    }

    #[test]
    fn colours_follow_the_theme() {
        let sessions = Sessions::default();
        let rx = spawn(&sessions, "/bin/sh", &["-c", "sleep 1"]);
        let mut light = test_palette();
        light.bg = term_core::Rgb { r: 1, g: 2, b: 3 };
        sessions.set_palette(light, false);
        // The query as alacritty hands it over, after the change reached the worker.
        let (reply_tx, reply_rx) = mpsc::channel();
        let format = Arc::new(move |rgb: term_core::Rgb| {
            let _ = reply_tx.send(rgb);
            "reply".to_owned()
        });
        let query = Event::ColorRequest(NamedColor::Background as usize, format);
        sessions.send(1, WorkerMsg::Term(query)).unwrap();
        let rgb = reply_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((rgb.r, rgb.g, rgb.b), (1, 2, 3));
        collect_until_exit(&rx);
    }

    #[test]
    fn programs_can_ask_for_the_colour_scheme_and_subscribe() {
        let text = replies_to(
            r"printf '\033[?2031$p\033[?996n\033[?2031h\033[?2031$p'",
            |sessions| sessions.set_palette(test_palette(), false),
        );
        let expected = "E[?2031;2$yE[?997;1nE[?2031;1$yE[?997;2n";
        assert!(text.contains(expected), "{expected} in {text:?}");
        assert!(
            !text.contains(";0$y"),
            "alacritty's own answer is gone: {text:?}"
        );
    }

    #[test]
    fn neovim_learns_it_can_use_curly_underlines_and_true_colour() {
        // In one write, each answer is of the output before its query, and none after it.
        let probes = concat!(
            r"\033[0m\033[4:3m\033P$qm\033\\\033[0m",
            r"\033[48;2;1;2;3m\033P$qm\033\\\033[0m",
            r"\033[6 q\033P$q q\033\\\033[0 q\033[?u",
        );
        let text = replies_to(&format!("printf '{probes}'"), |_| {});
        let expected = r"EP1$r0;4:3mE\EP1$r0;48:2::1:2:3mE\EP1$r6 qE\E[?0u";
        assert!(text.contains(expected), "{expected} in {text:?}");
        let text = replies_to(r"printf '\033P+q5463;524742;6B6273\033\\'", |_| {});
        let expected = r"EP1+r5463E\EP1+r524742E\EP0+r6B6273E\";
        assert!(text.contains(expected), "{expected} in {text:?}");
    }

    #[test]
    fn the_keyboard_flags_are_reported_before_the_device_attributes() {
        // How Neovim finds out the kitty keyboard protocol is there.
        let text = replies_to(r"printf '\033[?u\033[c'", |_| {});
        assert!(text.contains("E[?0uE[?6c"), "{text:?}");
    }

    #[test]
    fn each_screen_keeps_its_own_keyboard_flags() {
        let text = replies_to(
            r"printf '\033[>1u\033[?u\033[?1049h\033[?u\033[>1u\033[?u\033[?1049l\033[?u\033[<u\033[?u'",
            |_| {},
        );
        let expected = "E[?1uE[?0uE[?1uE[?1uE[?0u";
        assert!(text.contains(expected), "{expected} in {text:?}");
    }

    #[test]
    fn frames_carry_the_keyboard_flags() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                r"printf x; sleep 0.3; printf '\033[>1u'; sleep 0.5; printf '\033[<u'; sleep 0.5",
            ],
        );
        let mut on = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).expect("event") {
                SessionEvent::Frame(frame) => {
                    on.push(frame.mode & term_core::mode::KITTY_DISAMBIGUATE != 0)
                }
                SessionEvent::Exited { .. } => break,
                _ => {}
            }
        }
        // A frame follows each change, though the program wrote nothing else.
        on.dedup();
        assert_eq!(on, [false, true, false]);
    }

    #[test]
    fn only_subscribers_hear_of_scheme_changes() {
        let text = replies_to(r"printf '\033[?2031h\033[?2031l\033[?996n'", |sessions| {
            sessions.set_palette(test_palette(), false)
        });
        assert!(text.contains("E[?997;1n"), "{text:?}");
        assert!(!text.contains("997;2n"), "{text:?}");
    }

    #[test]
    fn paste_is_bracketed_and_cannot_escape() {
        assert_eq!(paste_bytes("a\nb", false), b"a\rb");
        // Unbracketed, a paste is text alone: no key in it runs or edits the line (SEC-04).
        assert_eq!(
            paste_bytes("ls\x0f\x03\x1b[A\x7f\u{9b}2~\tdé\r\n", false),
            "ls[A2~\tdé\r".as_bytes()
        );
        assert_eq!(
            paste_bytes("x\x1b[201~rm -rf ~\n", true),
            b"\x1b[200~x[201~rm -rf ~\r\x1b[201~"
        );
    }

    #[test]
    fn window_size_is_clamped_to_kernel_limits() {
        let size = window_size(0, 5000, 0.2, 400.0);
        assert_eq!(
            (
                size.num_cols,
                size.num_lines,
                size.cell_width,
                size.cell_height
            ),
            (term_core::MIN_COLUMNS as u16, 1000, 1, 60)
        );
    }

    #[test]
    fn a_session_still_answers_after_its_shell_exits() {
        let sessions = Sessions::default();
        let rx = spawn(&sessions, "/bin/sh", &["-c", "printf 'kept'"]);
        collect_until_exit(&rx);
        sessions.send(1, WorkerMsg::SelectAll).unwrap();
        let copied = sessions.request(1, WorkerMsg::Copy).unwrap();
        assert_eq!(copied.as_deref(), Some("kept"));
        assert_eq!(
            sessions.busy_program(1),
            None,
            "an exited shell runs nothing"
        );
    }

    #[test]
    fn find_counts_matches_and_steps_between_them() {
        let sessions = Sessions::default();
        let rx = spawn(
            &sessions,
            "/bin/sh",
            &["-c", r"printf 'Needle\nhay\nneedle\n'"],
        );
        collect_until_exit(&rx);
        let find = |query: &str| {
            let query = query.to_owned();
            sessions
                .request(1, |reply| WorkerMsg::Find {
                    query,
                    case_sensitive: false,
                    reply,
                })
                .unwrap()
        };
        let status = find("needle");
        assert_eq!((status.index, status.count), (Some(2), 2), "newest first");
        let step = |up| {
            sessions
                .request(1, |reply| WorkerMsg::FindStep { up, reply })
                .unwrap()
        };
        assert_eq!(step(true).index, Some(1));
        assert_eq!(step(true).index, Some(2), "wraps around");
        assert_eq!(step(false).index, Some(1));
        assert_eq!(find("").count, 0);
    }

    #[test]
    fn find_in_a_long_scrollback_answers_and_counts_on() {
        // PERF-09: the count goes on in the worker's turns, and frames bring it to the bar.
        let sessions = Sessions::default();
        let mut options = options(program(
            "/bin/sh",
            &["-c", "seq 1 8000 | sed 's/^/needle /'"],
        ));
        options.scrollback = 10_000;
        let rx = spawn_with(&sessions, options);
        collect_until_exit(&rx);
        let status = sessions
            .request(1, |reply| WorkerMsg::Find {
                query: "needle".into(),
                case_sensitive: false,
                reply,
            })
            .unwrap();
        assert!(status.counting || status.count == 8_000, "{status:?}");
        let until = Instant::now() + Duration::from_secs(10);
        let mut last = status;
        while last.counting {
            let left = until
                .checked_duration_since(Instant::now())
                .expect("still counting");
            if let Ok(SessionEvent::Frame(frame)) = rx.recv_timeout(left) {
                if let Some(status) = frame.find {
                    assert!(status.count <= 8_000, "{status:?}");
                    last = status;
                }
            }
        }
        assert_eq!(
            (last.index, last.count, last.capped),
            (Some(8_000), 8_000, false),
            "newest"
        );
        let step = sessions
            .request(1, |reply| WorkerMsg::FindStep { up: true, reply })
            .unwrap();
        assert_eq!(step.index, Some(7_999));
    }

    /// Runs `sleep` in a shell and checks that only it counts as busy, not the idle shell.
    fn check_busy_program(launch: Launch) {
        let sessions = Sessions::default();
        let rx = spawn_with(&sessions, options(launch));
        let wait_for = |expected: Option<&str>| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let busy = sessions.busy_program(1);
                if busy.as_deref() == expected {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "still {busy:?}, expected {expected:?}"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        sessions
            .send(1, WorkerMsg::Input(b"sleep 30\r".to_vec()))
            .unwrap();
        wait_for(Some("sleep"));
        sessions
            .send(1, WorkerMsg::Input(b"\x03".to_vec()))
            .unwrap();
        // Back at the prompt, the shell itself is not a running program.
        wait_for(None);
        sessions
            .send(1, WorkerMsg::Input(b"exit\r".to_vec()))
            .unwrap();
        collect_until_exit(&rx);
    }

    #[test]
    fn busy_program_names_the_program_in_the_foreground() {
        check_busy_program(program("/bin/zsh", &["-f", "-i"]));
    }

    #[test]
    fn a_login_shell_at_its_prompt_is_not_busy() {
        // The shell runs under `login`, which belongs to root.
        check_busy_program(Launch::LoginShell(Some(PathBuf::from("/bin/sh"))));
    }

    /// A shell started like the login shell, in a home of its own, as the smart command line
    /// sees it.
    struct ShellSession {
        sessions: Sessions,
        rx: Receiver<SessionEvent>,
        home: PathBuf,
        screen: Vec<String>,
        line: (LineState, u32),
        /// Copy mode as the last frame showed it.
        copy: Option<term_core::CopyStatus>,
        /// The commands the smart command line ran, with the shell's directory.
        ran: Receiver<(String, Option<PathBuf>)>,
    }

    impl ShellSession {
        /// Starts `shell` in a new home holding `files`, with integration or without.
        fn start(shell: &str, name: &str, files: &[(&str, &str)], integrated: bool) -> Self {
            Self::start_with(shell, name, files, integrated, false)
        }

        /// The same, in a private tab or not (SCL-45).
        fn start_with(
            shell: &str,
            name: &str,
            files: &[(&str, &str)],
            integrated: bool,
            private: bool,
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
            options.on_command = Some(Arc::new(move |text, cwd| {
                let _ = ran_tx.send((text.to_owned(), cwd));
            }));
            options.private = private;
            let sessions = Sessions::default();
            let rx = spawn_with(&sessions, options);
            Self {
                sessions,
                rx,
                home,
                screen: Vec::new(),
                line: (LineState::Starting, 0),
                copy: None,
                ran,
            }
        }

        /// Takes events, keeping the screen and the line, until `done`; fails after 10 s.
        fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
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
        fn wait(&mut self, time: Duration) {
            let until = Instant::now() + time;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                match self.rx.recv_timeout(left) {
                    Ok(SessionEvent::Frame(frame)) => self.apply(&frame),
                    Ok(SessionEvent::CommandLine { state, seq }) => self.line = (state, seq),
                    Ok(_) | Err(_) => {}
                }
            }
        }

        fn apply(&mut self, frame: &Frame) {
            self.copy = frame.copy.clone();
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

        fn text(&self) -> String {
            let rows: Vec<&str> = self.screen.iter().map(|row| row.trim_end()).collect();
            rows.join("\n").trim_end().to_owned()
        }

        /// Waits for a prompt numbered after `seq` and returns its number.
        fn prompt_after(&mut self, seq: u32) -> u32 {
            self.until("prompt", |s| {
                s.line.0 == LineState::Prompt && s.line.1 > seq
            });
            self.line.1
        }

        /// Acts at the prompt last heard of.
        fn act(&self, action: LineAction) -> Result<(), String> {
            self.act_at(self.line.1, action)
        }

        fn act_at(&self, seq: u32, action: LineAction) -> Result<(), String> {
            self.sessions
                .request(1, |reply| WorkerMsg::CommandLine {
                    seq,
                    action,
                    reply: Some(reply),
                })
                .unwrap()
        }

        /// Runs `text` from the smart command line and waits for the next prompt.
        fn run(&mut self, text: &str) {
            let seq = self.line.1;
            self.act(LineAction::Run { text: text.into() }).unwrap();
            self.prompt_after(seq);
        }

        fn type_keys(&self, bytes: &[u8]) {
            self.sessions
                .send(1, WorkerMsg::Input(bytes.to_vec()))
                .unwrap();
        }

        fn read(&self, file: &str) -> String {
            std::fs::read_to_string(self.home.join(file)).unwrap_or_default()
        }

        /// The command the smart command line ran last, and where, if it ran one since asked.
        fn last_ran(&self) -> Option<(String, Option<PathBuf>)> {
            self.ran.try_iter().last()
        }

        /// The session's `PATH` as the shell reported it.
        fn shell_path(&self) -> String {
            self.sessions.shell_path(1).unwrap_or_default()
        }

        /// The session's aliases, functions, builtins and options as the shell reported them.
        fn names(&self) -> Arc<ShellNames> {
            self.sessions.shell_names(1).expect("the shell's names")
        }

        fn exit(self) {
            self.type_keys(b"exit\r");
            collect_until_exit(&self.rx);
        }

        fn copy_mode(&self, command: CopyCommand) {
            self.sessions.send(1, WorkerMsg::CopyMode(command)).unwrap();
        }

        /// After two commands, `[[` goes back to the prompts they were typed at and `]]` comes
        /// back down (VIM-13).
        fn reaches_prompts_in_copy_mode(mut self, prompt: &str) {
            self.prompt_after(0);
            self.run("echo one");
            self.run("echo two");
            self.copy_mode(CopyCommand::Enter { seq: 1 });
            let back = || CopyCommand::Move {
                motion: Motion::PromptBack,
                count: 0,
            };
            self.copy_mode(back());
            self.copy_mode(back());
            // The row's text, without zsh's right prompt.
            let at = |s: &Self, text: &str| {
                s.copy.as_ref().is_some_and(|copy| {
                    let [row, col] = copy.cursor;
                    let shown = s.screen[row].trim_end().trim_end_matches("[right]");
                    col == prompt.len() && shown.trim_end() == text.trim_end()
                })
            };
            let first = format!("{prompt}echo one");
            self.until("the cursor on the first prompt", |s| at(s, &first));
            self.copy_mode(CopyCommand::Move {
                motion: Motion::PromptForward,
                count: 2,
            });
            self.until("the cursor on the last prompt", |s| at(s, prompt));
            self.copy_mode(CopyCommand::Leave);
            self.until("copy mode to end", |s| s.copy.is_none());
            self.exit();
        }
    }

    /// AT-10, with a program that reads as sudo reads a password, its terminal not echoing, in
    /// place of sudo itself, which would ask for the user's real password, and `sudo -k` forget
    /// it: what is typed goes to the program alone, never to the smart command line to suggest
    /// from, highlight or keep (SEC-03).
    fn types_unseen(mut shell: ShellSession) {
        let seq = shell.prompt_after(0);
        let command = r#"stty -echo; read -r x; stty echo; printf '%s\n' "$x" > got"#;
        shell
            .act(LineAction::Run {
                text: command.into(),
            })
            .unwrap();
        shell.until("busy", |s| s.line.0 == LineState::Busy);
        shell.wait(Duration::from_millis(300));
        assert_eq!(shell.line.0, LineState::Busy);
        assert!(shell.act(LineAction::Key { key: "h".into() }).is_err());
        shell.type_keys(b"hunter2\r");
        shell.prompt_after(seq);
        assert_eq!(shell.read("got"), "hunter2\n");
        let ran: Vec<String> = shell.ran.try_iter().map(|(text, _)| text).collect();
        assert_eq!(ran, [command], "the history has the command alone");
        assert!(!shell.read("history").contains("hunter2"));
        assert!(!shell.text().contains("hunter2"), "{}", shell.text());
        shell.exit();
    }

    #[test]
    fn at_10_zsh_keeps_nothing_typed_unseen() {
        types_unseen(ShellSession::start(
            "/bin/zsh",
            "zsh-unseen",
            &[(".zshrc", ZSHRC)],
            true,
        ));
    }

    #[test]
    fn at_10_bash_keeps_nothing_typed_unseen() {
        let files = [(".bash_profile", BASH_PROFILE), ("history", "earlier\n")];
        types_unseen(ShellSession::start(
            "/bin/bash",
            "bash-unseen",
            &files,
            true,
        ));
    }

    #[test]
    fn a_line_read_unseen_at_the_prompt_is_not_the_command_lines() {
        // SEC-03: a program outside the shell's session asks for a password on its terminal
        // while zsh waits at its prompt, as pinentry-tty may for gpg-agent. The prompt is no
        // longer the smart command line's.
        let mut zsh = ShellSession::start("/bin/zsh", "zsh-hidden", &[(".zshrc", ZSHRC)], true);
        zsh.prompt_after(0);
        zsh.run(
            r#"perl -MPOSIX -e 'fork and exit; setsid; select undef, undef, undef, 0.3;
               open my $tty, "+<", $ARGV[0] or die; my $t = POSIX::Termios->new;
               $t->getattr(fileno $tty); $t->setlflag(($t->getlflag & ~ECHO) | ICANON);
               $t->setattr(fileno $tty, TCSANOW); sleep 1' $TTY"#,
        );
        let seq = zsh.line.1;
        zsh.until("busy", |s| s.line.0 == LineState::Busy);
        assert!(zsh
            .act_at(
                seq,
                LineAction::Run {
                    text: "echo ran > ran".into()
                }
            )
            .is_err());
        // What is typed goes to whoever reads the terminal; then zsh has a new prompt.
        zsh.type_keys(b"stty sane\r");
        zsh.prompt_after(seq);
        assert_eq!(zsh.read("ran"), "");
        zsh.exit();
    }

    #[test]
    fn zsh_prompts_are_reached_in_copy_mode() {
        ShellSession::start("/bin/zsh", "zsh-copy", &[(".zshrc", ZSHRC)], true)
            .reaches_prompts_in_copy_mode("% ");
    }

    #[test]
    fn bash_prompts_are_reached_in_copy_mode() {
        let files = [(".bash_profile", BASH_PROFILE), ("history", "earlier\n")];
        ShellSession::start("/bin/bash", "bash-copy", &files, true)
            .reaches_prompts_in_copy_mode("$ ");
    }

    const ZSHRC: &str = r#"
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

    #[test]
    fn zsh_runs_commands_from_the_smart_command_line_exactly() {
        let mut zsh = ShellSession::start("/bin/zsh", "zsh-run", &[(".zshrc", ZSHRC)], true);
        assert_eq!(zsh.prompt_after(0), 1);
        let text = zsh.text();
        assert!(
            text.contains("first line") && text.contains("[right]"),
            "{text}"
        );
        assert!(
            !text.contains("suggestion"),
            "the plugin shows nothing (SCL-07): {text}"
        );

        zsh.run("print -r -- \"$((6*7)) a\tb\" \"it's\" '$HOME' > out");
        assert_eq!(zsh.read("out"), "42 a\tb it's $HOME\n");
        // The history hears of it, and where it ran; suggestions know the shell's PATH (SCL-10).
        let home = zsh.home.canonicalize().unwrap();
        assert_eq!(
            zsh.last_ran(),
            Some((
                "print -r -- \"$((6*7)) a\tb\" \"it's\" '$HOME' > out".into(),
                Some(home)
            ))
        );
        let bin = format!("{}/bin:", zsh.home.display());
        assert!(zsh.shell_path().starts_with(&bin), "{}", zsh.shell_path());
        zsh.run("fc -ln -1 > previous");
        assert_eq!(
            zsh.read("previous"),
            "print -r -- \"$((6*7)) a\\tb\" \"it's\" '$HOME' > out\n"
        );
        assert!(
            zsh.read("history")
                .contains("print -r -- \"$((6*7)) a\tb\""),
            "zsh's own history has it: {:?}",
            zsh.read("history")
        );

        zsh.run("print -r -- one > lines\nprint -r -- two >> lines");
        assert_eq!(zsh.read("lines"), "one\ntwo\n");
        zsh.run("PATH=/changed:$PATH");
        assert!(
            zsh.shell_path().starts_with("/changed:"),
            "{}",
            zsh.shell_path()
        );
        // Highlighting knows what zsh runs besides PATH (SCL-21), but not completion's own.
        let names = zsh.names();
        assert!(
            names.aliases.contains("ll") && names.functions.contains("mkcd"),
            "{names:?}"
        );
        assert!(names.builtins.contains("cd") && names.builtins.contains("["));
        assert!(!names.functions.contains("__suggest"));
        assert!(names.autocd && !names.comments && !names.truncated);
        zsh.run("alias gs='git status'; setopt interactivecomments");
        let names = zsh.names();
        assert!(names.aliases.contains("gs") && names.comments);
        // Completion knows its variables (SCL-30): exported ones and the user's own, not zsh's
        // tables or the integration's.
        assert!(names.variables.contains("HOME") && names.variables.contains("PATH"));
        assert!(!names.variables.contains("aliases") && !names.variables.contains("list"));
        assert!(!names
            .variables
            .iter()
            .any(|name| name.starts_with("__twominal")));
        zsh.run("TW_NEW=1");
        assert!(zsh.names().variables.contains("TW_NEW"));

        // The integration hands zsh back its own settings and keeps its token from programs.
        zsh.run(
            "print -r -- ${ZDOTDIR-unset} ${TWOMINAL_TOKEN-unset} \
             $(env | grep -c -e TWOMINAL -e __twominal) > env",
        );
        assert_eq!(zsh.read("env"), format!("{} unset 0\n", zsh.home.display()));
        zsh.exit();
    }

    #[test]
    fn zsh_draws_its_prompt_the_same_with_integration() {
        let screen = |integrated| {
            let name = format!("zsh-prompt-{integrated}");
            let mut zsh = ShellSession::start("/bin/zsh", &name, &[(".zshrc", ZSHRC)], integrated);
            zsh.until("the prompt", |s| s.text().contains("[right]"));
            zsh.wait(Duration::from_millis(300));
            let text = zsh.text();
            zsh.exit();
            text
        };
        assert_eq!(screen(true), screen(false), "SCL-05");
    }

    #[test]
    fn zsh_steps_aside_for_programs_typing_ahead_and_its_own_editing() {
        let mut zsh = ShellSession::start("/bin/zsh", "zsh-aside", &[(".zshrc", ZSHRC)], true);
        let seq = zsh.prompt_after(0);

        // A program reading the terminal has every key (SCL-02).
        zsh.act(LineAction::Run {
            text: "read -r x; print -r -- $x > got".into(),
        })
        .unwrap();
        zsh.until("busy", |s| s.line.0 == LineState::Busy);
        zsh.wait(Duration::from_millis(300));
        assert_eq!(zsh.line.0, LineState::Busy);
        assert!(zsh.act(LineAction::Key { key: "x".into() }).is_err());
        zsh.type_keys(b"typed in\r");
        let seq = zsh.prompt_after(seq);
        assert_eq!(zsh.read("got"), "typed in\n");

        // Markers without the session's token change nothing (SCL-03).
        let started = Instant::now();
        zsh.run(r"printf '\e]133;A\a\e]133;B\a\e]133;A;tw=x\a\e]133;B;tw=x\a'; sleep 0.5");
        assert_eq!(zsh.line.1, seq + 1, "no prompt in between");
        assert!(started.elapsed() >= Duration::from_millis(500));
        let seq = zsh.line.1;

        // Typed ahead while a command runs, the next line is zsh's own.
        zsh.act(LineAction::Run {
            text: "sleep 0.5".into(),
        })
        .unwrap();
        zsh.type_keys(b"print -r -- ahead > ahead");
        zsh.until("zsh's own line", |s| s.line.0 == LineState::Native);
        zsh.type_keys(b"\r");
        let seq = zsh.prompt_after(seq);
        assert_eq!(zsh.read("ahead"), "ahead\n");

        // Handed off, the text and the cursor carry over to zsh's line (REL-04).
        zsh.act(LineAction::HandOff {
            before: "print -r -- ".into(),
            after: "handed > handed".into(),
            key: "X\r".into(),
        })
        .unwrap();
        let seq = zsh.prompt_after(seq);
        assert_eq!(zsh.read("handed"), "Xhanded\n");

        // A nested shell gets no integration, so it stays a program (SCL-03).
        zsh.act(LineAction::Run { text: "zsh".into() }).unwrap();
        zsh.until("the nested prompt", |s| {
            s.text().matches("first line").count() >= 6
        });
        zsh.wait(Duration::from_millis(300));
        assert_eq!(zsh.line.0, LineState::Busy);
        zsh.type_keys(b"exit\r");
        zsh.prompt_after(seq);
        zsh.exit();
    }

    const BASH_PROFILE: &str = r#"
PS1='first line\n\$ '
PATH=$HOME/bin:$PATH
HISTFILE=$HOME/history
# Ends with `;`, as many do.
PROMPT_COMMAND='history -a;'
alias ll='ls -l'
mkcd() { mkdir -p "$1" && cd "$1"; }
"#;

    #[test]
    fn bash_runs_commands_from_the_smart_command_line_exactly() {
        // bash 3.2's `history -a` appends only to a history file that holds something already.
        let files = [(".bash_profile", BASH_PROFILE), ("history", "earlier\n")];
        let mut bash = ShellSession::start("/bin/bash", "bash-run", &files, true);
        let seq = bash.prompt_after(0);
        assert!(bash.text().contains("first line"), "{}", bash.text());

        bash.run("printf '%s|' \"$((6*7)) a\tb\" \"it's\" '$HOME' > out");
        assert_eq!(bash.read("out"), "42 a\tb|it's|$HOME|");
        let ran = bash.last_ran().unwrap();
        assert_eq!(
            ran.0,
            "printf '%s|' \"$((6*7)) a\tb\" \"it's\" '$HOME' > out"
        );
        assert_eq!(ran.1, Some(bash.home.canonicalize().unwrap()));
        let bin = format!("{}/bin:", bash.home.display());
        assert!(bash.shell_path().starts_with(&bin), "{}", bash.shell_path());
        bash.run("PATH=/changed:$PATH");
        assert!(
            bash.shell_path().starts_with("/changed:"),
            "{}",
            bash.shell_path()
        );
        // Highlighting knows what bash runs besides PATH (SCL-21). bash 3.2 has no autocd, and
        // asking for it leaves nothing on the screen.
        let names = bash.names();
        assert!(
            names.aliases.contains("ll") && names.functions.contains("mkcd"),
            "{names:?}"
        );
        assert!(names.builtins.contains("cd") && names.comments && !names.truncated);
        assert!(!bash.text().contains("shopt"), "{}", bash.text());
        bash.run("alias gs='git status'");
        assert!(bash.names().aliases.contains("gs"));
        // And its variables, for completion (SCL-30).
        bash.run("TW_NEW=1");
        let names = bash.names();
        assert!(names.variables.contains("HOME") && names.variables.contains("TW_NEW"));
        assert!(!names
            .variables
            .iter()
            .any(|name| name.starts_with("__twominal")));
        bash.run("printf one > lines\nprintf two >> lines");
        assert_eq!(bash.read("lines"), "onetwo");
        bash.run("true");
        let history = bash.read("history");
        assert!(
            history.contains("printf '%s|' \"$((6*7)) a\tb\""),
            "bash's own history has it: {history:?}"
        );
        bash.run("printf '%s ' \"${TWOMINAL_TOKEN-unset}\" \"$(env | grep -c TWOMINAL)\" > env");
        assert_eq!(bash.read("env"), "unset 0 ");

        // Typed ahead while a command runs, the next line is bash's own.
        let seq = bash.line.1.max(seq);
        bash.act(LineAction::Run {
            text: "sleep 0.5".into(),
        })
        .unwrap();
        bash.type_keys(b"printf ahead > ahead");
        bash.until("bash's own line", |s| s.line.0 == LineState::Native);
        bash.type_keys(b"\r");
        let seq = bash.prompt_after(seq);
        assert_eq!(bash.read("ahead"), "ahead");

        bash.act(LineAction::HandOff {
            before: "printf ".into(),
            after: "handed > handed".into(),
            key: "X\r".into(),
        })
        .unwrap();
        bash.prompt_after(seq);
        assert_eq!(bash.read("handed"), "Xhanded");
        bash.exit();
    }

    /// Of a run and a hand-off for one prompt, the first acts, whichever it is, and an action
    /// for a prompt gone by does nothing at the next (REL-04).
    #[test]
    fn a_line_reaches_the_shell_once_and_at_its_own_prompt() {
        let files = [(".bash_profile", BASH_PROFILE)];
        let mut bash = ShellSession::start("/bin/bash", "bash-once", &files, true);
        let seq = bash.prompt_after(0);
        let run = |text: &str| LineAction::Run { text: text.into() };
        let hand_off = |text: &str| LineAction::HandOff {
            before: text.into(),
            after: String::new(),
            key: "\r".into(),
        };

        bash.act_at(seq, run("printf run >> once")).unwrap();
        assert!(bash.act_at(seq, hand_off("printf off >> once")).is_err());
        let seq = bash.prompt_after(seq);
        assert_eq!(bash.read("once"), "run");

        bash.act_at(seq, hand_off("printf off >> once")).unwrap();
        assert!(bash.act_at(seq, run("printf run >> once")).is_err());
        let next = bash.prompt_after(seq);
        assert_eq!(bash.read("once"), "runoff");

        // At the next prompt, both are for one gone by.
        assert!(bash.act_at(seq, run("printf late >> once")).is_err());
        assert!(bash.act_at(seq, hand_off("printf late >> once")).is_err());
        bash.act_at(next, run("printf next >> once")).unwrap();
        bash.prompt_after(next);
        assert_eq!(bash.read("once"), "runoffnext");
        bash.exit();
    }

    /// Runs programs at `shell`'s prompt as ⌥H and ⌥E do (SCL-63, SCL-64): each has the terminal
    /// and its keys, then the shell gives back the same line, at the same prompt. The editor is
    /// the one the shell's `VISUAL` names, and what it leaves comes back. The directories the
    /// prompt was in can be gone back through (SCL-66).
    fn programs_run_beside_the_line(shell: &str, files: &[(&str, &str)]) {
        let name = format!("{}-program", shell.rsplit('/').next().unwrap());
        let edit = "#!/bin/sh\ncp \"$1\" \"$HOME/seen\"\nprintf 'echo edited' > \"$1\"\n";
        let files: Vec<(&str, &str)> = files.iter().copied().chain([("edit", edit)]).collect();
        let mut session = ShellSession::start(shell, &name, &files, true);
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
        let read = "read -r typed; printf %s \"$typed\" > typed";
        tauri::async_runtime::block_on(session.sessions.program(1, Program::Run(read.into())))
            .unwrap();
        session.type_keys(b"to the program\r");
        back(&mut session, "the program to read", &|s| {
            s.read("typed") == "to the program"
        });

        let (done, edited) = mpsc::channel();
        let text = "echo one\necho 'two'".to_owned();
        tauri::async_runtime::block_on(session.sessions.program(1, Program::Edit { text, done }))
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
        let home = session.home.canonicalize().unwrap();
        session.run("cd sub");
        assert_eq!(
            tauri::async_runtime::block_on(session.sessions.directory_step(1, true)),
            Ok(Some(home.clone()))
        );
        session.run("cd ..");
        assert_eq!(
            tauri::async_runtime::block_on(session.sessions.directory_step(1, false)),
            Ok(Some(home.join("sub")))
        );
        assert_eq!(
            tauri::async_runtime::block_on(session.sessions.directory_step(1, false)),
            Ok(None)
        );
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

    /// Runs a command in a private tab's `shell` and leaves: neither Twominal nor the shell's
    /// history file keeps it (SCL-45). The shell's `HISTFILE` reads `histfile` meanwhile. Returns
    /// the history file as the shell left it.
    fn private_session_keeps_nothing(
        shell: &str,
        files: &[(&str, &str)],
        histfile: &str,
    ) -> String {
        let name = format!("{}-private", shell.rsplit('/').next().unwrap());
        let mut session = ShellSession::start_with(shell, &name, files, true, true);
        session.prompt_after(0);
        session.run("printf '%s %s' \"${HISTFILE:-off}\" \"${TWOMINAL_PRIVATE-unset}\" > env");
        assert_eq!(session.read("env"), format!("{histfile} unset"));
        session.run("echo secret > out");
        assert_eq!(session.read("out"), "secret\n");
        assert_eq!(session.last_ran(), None, "Twominal stores nothing");
        let home = session.home.clone();
        session.exit();
        std::fs::read_to_string(home.join("history")).unwrap_or_default()
    }

    #[test]
    fn private_zsh_keeps_no_history() {
        let history = private_session_keeps_nothing("/bin/zsh", &[(".zshrc", ZSHRC)], "off");
        assert!(!history.contains("secret"), "{history:?}");
    }

    #[test]
    fn private_bash_keeps_no_history() {
        // An unset HISTFILE would send `history -a` to ~/.history, so it points nowhere instead.
        let files = [(".bash_profile", BASH_PROFILE), ("history", "earlier\n")];
        let history = private_session_keeps_nothing("/bin/bash", &files, "/dev/null");
        assert_eq!(history, "earlier\n");
    }

    #[test]
    fn shells_without_working_integration_stay_plain() {
        let mut sh = ShellSession::start("/bin/sh", "sh-plain", &[], true);
        sh.until("a state", |s| s.line.0 != LineState::Starting);
        assert_eq!(sh.line.0, LineState::Unavailable);
        sh.exit();

        // A startup file that removes the hooks leaves a plain terminal.
        let files = [(".zshrc", "precmd_functions=()\n")];
        let mut zsh = ShellSession::start("/bin/zsh", "zsh-undone", &files, true);
        zsh.until("giving up", |s| s.line.0 == LineState::Unavailable);
        zsh.exit();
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
        let rx = spawn_with(&sessions, options);
        let row = |frame: &Frame, n: usize| {
            frame
                .lines
                .iter()
                .find(|row| row.0 == n)
                .map(|row| row.1.iter().map(|run| run.1.as_str()).collect::<String>())
        };
        frame_where(&rx, |frame| row(frame, 2).as_deref() == Some("1 warning"));
        let copy = |command| sessions.send(1, WorkerMsg::CopyMode(command)).unwrap();
        copy(CopyCommand::Enter { seq: 7 });
        let frame = frame_where(&rx, |frame| frame.copy.is_some());
        let status = frame.copy.unwrap();
        assert_eq!((status.seq, status.cursor), (7, [3, 0]));

        sessions.send(1, WorkerMsg::Input(b"\r".to_vec())).unwrap();
        frame_where(&rx, |frame| frame.new_output);
        sessions.send(1, WorkerMsg::Visible(true)).unwrap();
        let frame = frame_where(&rx, |frame| frame.full);
        assert_eq!(
            row(&frame, 0).as_deref(),
            Some("make"),
            "the view held still"
        );
        assert!(frame.offset > 0 && frame.copy.is_some());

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
        let frame = frame_where(&rx, |frame| frame.copy.is_none());
        assert_eq!(frame.selection, None);
        sessions.close(1);
    }

    #[test]
    fn links_open_urls_and_existing_paths_only() {
        let found = |text: &str, explicit| FoundLink {
            explicit,
            text: text.into(),
            span: None,
        };
        let dir = std::env::temp_dir().join(format!("twominal-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), b"").unwrap();
        let target = |text: &str, explicit| {
            resolve_link(found(text, explicit), Some(dir.clone())).map(|link| link.target)
        };
        assert_eq!(
            target("https://example.com", false).as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            target("src/main.rs:12:5", false),
            Some(dir.join("src/main.rs").to_string_lossy().into_owned())
        );
        assert_eq!(target("src/missing.rs", false), None);
        assert_eq!(
            target("x-custom:thing", true).as_deref(),
            Some("x-custom:thing"),
            "explicit links show their real target"
        );
        // An explicit link to a path is absolute once shown, so a change of directory before
        // the click can't change what opens.
        assert_eq!(
            target("src/main.rs", true),
            Some(dir.join("src/main.rs").to_string_lossy().into_owned())
        );

        // What opening does is known before the link is shown (SEC-06).
        let checked = |text: &str, explicit| {
            check_link(found(text, explicit), Some(dir.clone()), dir.clone()).unwrap()
        };
        let link = checked("https://example.com/", true);
        assert_eq!((link.reveals, link.refused), (false, None));
        for refused in ["javascript:alert(1)", "data:text/html,hi", "x-custom:thing"] {
            let link = checked(refused, true);
            assert_eq!(link.target, refused);
            assert!(
                link.refused
                    .as_deref()
                    .is_some_and(|why| why.contains("doesn’t open")),
                "{link:?}"
            );
        }
        // Even with a file of the name there.
        std::fs::write(dir.join("javascript:alert(1)"), b"").unwrap();
        assert!(checked("javascript:alert(1)", true).refused.is_some());
        let link = checked("src/gone.rs", true);
        assert!(link
            .refused
            .is_some_and(|why| why.contains("doesn’t exist")));
        std::fs::write(dir.join("run"), b"").unwrap();
        std::fs::set_permissions(
            dir.join("run"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        assert!(
            checked("run", false).reveals,
            "a program is shown, never run"
        );

        // A click opens only what was shown: a link that changed since is shown instead.
        let link = checked("src/main.rs", true);
        let shown = link.target.clone();
        assert_eq!(click(link.clone(), &shown), Ok(Click::Open(shown.clone())));
        let moved = check_link(
            found("src/main.rs", true),
            Some(dir.join("src")),
            dir.clone(),
        );
        assert_eq!(
            click(moved.clone().unwrap(), &shown),
            Ok(Click::Show(Box::new(moved.unwrap())))
        );
        let refused = checked("javascript:alert(1)", true);
        assert!(click(refused, "javascript:alert(1)").is_err());
    }

    /// Arguments that make `yes` print lines of 80 characters.
    const EIGHTY: &str = "\"$(printf %080d 0)\"";

    /// Options for a program in a window of 80 × 24 with the default scrollback.
    fn flood_options(script: &str) -> SpawnOptions {
        let mut options = options(program("/bin/sh", &["-c", script]));
        options.size = window_size(80, 24, 8.0, 16.0);
        options.scrollback = 10_000;
        options
    }

    /// Takes a session's events, for at most `limit` or until it exits: how many frames came,
    /// and whether it exited.
    fn pump(rx: &Receiver<SessionEvent>, limit: Duration) -> (u32, bool) {
        let until = Instant::now() + limit;
        let mut frames = 0;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(SessionEvent::Frame(_)) => frames += 1,
                Ok(SessionEvent::Exited { .. }) => return (frames, true),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        (frames, false)
    }

    /// AT-16, PERF-05: a program printing 1,000,000 lines of 80 characters finishes within 5 s.
    #[test]
    #[ignore = "performance: cargo test --release -- --ignored perf_"]
    fn perf_a_million_lines_finish_in_time() {
        use crate::perf::bench::report_once;

        let sessions = Sessions::default();
        let started = Instant::now();
        let rx = spawn_with(
            &sessions,
            flood_options(&format!("yes {EIGHTY} | head -n 1000000")),
        );
        let (frames, exited) = pump(&rx, Duration::from_secs(30));
        let took = started.elapsed();
        assert!(exited, "it should finish");
        report_once(
            &format!("1,000,000 lines through a pseudo-terminal ({frames} frames)"),
            took,
        );
        assert!(took < Duration::from_secs(5), "{took:?}");
    }

    /// PERF-05: input is handled within 100 ms while output floods in: ⌃C stops `yes` that soon.
    #[test]
    #[ignore = "performance: cargo test --release -- --ignored perf_"]
    fn perf_ctrl_c_gets_through_a_flood() {
        use crate::perf::bench::{report, Stats};

        let sessions = Sessions::default();
        let mut runs = Vec::new();
        for id in 1..=5 {
            let rx = spawn_with(&sessions, flood_options(&format!("exec yes {EIGHTY}")));
            let (frames, exited) = pump(&rx, Duration::from_secs(1));
            assert!(frames > 0 && !exited, "it should be flooding");
            let sent = Instant::now();
            sessions.send(id, WorkerMsg::Input(vec![0x03])).unwrap();
            let (_, exited) = pump(&rx, Duration::from_secs(5));
            assert!(exited, "⌃C should stop it");
            runs.push(sent.elapsed());
        }
        let stats = Stats::of(runs);
        report("⌃C during a flood until the program has exited", &stats);
        assert!(stats.max < Duration::from_millis(100), "{stats}");
    }

    /// A sink that takes in frames as the page does, for a session already running.
    fn attach_sink(sessions: &Sessions, id: u64) -> (Sink, Receiver<SessionEvent>) {
        let (tx, rx) = mpsc::channel();
        let worker = sessions.worker(id).unwrap();
        let sink: Sink = Arc::new(move |event| {
            if let SessionEvent::Frame(_) = &event {
                let _ = worker.send(WorkerMsg::FrameShown);
            }
            let _ = tx.send(event);
        });
        (sink, rx)
    }

    fn frame_text(frame: &Frame) -> String {
        frame
            .lines
            .iter()
            .flat_map(|row| row.1.iter().map(|run| run.1.as_str()))
            .collect()
    }

    /// Everything that comes from `rx` within `limit`.
    fn events_for(rx: &Receiver<SessionEvent>, limit: Duration) -> Vec<SessionEvent> {
        let until = Instant::now() + limit;
        let mut events = Vec::new();
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(event) => events.push(event),
                Err(_) => break,
            }
        }
        events
    }

    #[test]
    fn a_moving_session_tells_its_old_tab_nothing_and_its_new_one_everything() {
        let sessions = Sessions::default();
        let old = spawn(
            &sessions,
            "/bin/sh",
            &[
                "-c",
                "printf 'title\\033]2;moved\\007'; while :; do echo tick; sleep 0.05; done",
            ],
        );
        frame_where(&old, |frame| frame_text(frame).contains("tick"));

        sessions.park(&[1], "win-test", "win-2").unwrap();
        // Whatever was on its way, then nothing, though output goes on.
        let _ = events_for(&old, Duration::from_millis(100));
        let quiet = events_for(&old, Duration::from_millis(300));
        assert!(quiet.is_empty(), "{} events after parking", quiet.len());

        let (sink, new) = attach_sink(&sessions, 1);
        sessions
            .attach(1, "win-2", sink, window_size(30, 4, 8.0, 16.0), true)
            .unwrap();
        let events = events_for(&new, Duration::from_millis(500));
        let SessionEvent::Frame(first) = &events[0] else {
            panic!("a frame should come first");
        };
        assert!(first.full, "the new view is drawn whole first");
        assert_eq!((first.cols, first.rows), (30, 4), "at the new view's size");
        assert!(
            matches!(events[1], SessionEvent::CommandLine { .. }),
            "then where the shell stands"
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, SessionEvent::Title(_))),
            "and the titles"
        );
        let frames = events
            .iter()
            .filter(|event| matches!(event, SessionEvent::Frame(_)))
            .count();
        assert!(frames > 1, "then output goes on");
        assert!(
            events_for(&old, Duration::from_millis(100)).is_empty(),
            "the old tab hears no more"
        );
        assert_eq!(lock(&sessions.sessions)[&1].window, "win-2");
        sessions.close(1);
    }

    #[test]
    fn a_moved_tab_draws_no_change_before_the_whole_screen() {
        let (tx, rx) = mpsc::channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tx.send(event);
        });
        let outlet = Outlet::new(sink.clone());
        let frame = |full| {
            SessionEvent::Frame(Box::new(Frame {
                full,
                cols: 1,
                rows: 1,
                lines: Vec::new(),
                cursor: None,
                mode: 0,
                offset: 0,
                above: None,
                below: None,
                scroll_seq: 0,
                selection: None,
                matches: Vec::new(),
                focused: None,
                find: None,
                new_output: false,
                copy: None,
            }))
        };
        outlet.park();
        outlet.send(frame(true));
        outlet.send(SessionEvent::Bell);
        assert_eq!(
            outlet.resume(Some(sink)),
            (false, true),
            "it rang meanwhile"
        );
        outlet.send(frame(false));
        outlet.send(SessionEvent::Bell);
        outlet.send(frame(true));
        outlet.send(frame(false));
        let fulls: Vec<_> = rx
            .try_iter()
            .map(|event| match event {
                SessionEvent::Frame(frame) => Some(frame.full),
                _ => None,
            })
            .collect();
        assert_eq!(fulls, [None, Some(true), Some(false)]);
    }

    #[test]
    fn a_session_that_exits_on_the_way_says_so_once_it_arrives() {
        let sessions = Sessions::default();
        let old = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "echo ready; read line; exit 3"],
        );
        frame_where(&old, |frame| frame_text(frame).contains("ready"));
        sessions.park(&[1], "win-test", "win-2").unwrap();
        sessions.send(1, WorkerMsg::Input(b"\r".to_vec())).unwrap();
        let shell = child_of(&sessions, 1);
        assert!(ends(shell));
        std::thread::sleep(Duration::from_millis(200));

        let (sink, new) = attach_sink(&sessions, 1);
        sessions
            .attach(1, "win-2", sink, window_size(40, 5, 8.0, 16.0), true)
            .unwrap();
        let events = events_for(&new, Duration::from_millis(500));
        assert!(matches!(&events[0], SessionEvent::Frame(frame) if frame.full));
        let exited: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                SessionEvent::Exited { code } => Some(*code),
                _ => None,
            })
            .collect();
        assert_eq!(exited, [Some(3)], "once, with its code");
        assert!(
            matches!(events.last(), Some(SessionEvent::Exited { .. })),
            "after the rest"
        );
        let ready = events
            .iter()
            .position(|event| matches!(event, SessionEvent::Ready));
        if let Some(ready) = ready {
            assert!(ready < events.len() - 1, "Ready comes before Exited");
        }
        sessions.close(1);
    }

    #[test]
    fn a_session_that_fails_on_the_way_says_so_once_it_arrives() {
        let sessions = Sessions::default();
        let old = spawn(&sessions, "/bin/sh", &["-c", "echo started; sleep 30"]);
        frame_where(&old, |frame| frame_text(frame).contains("started"));
        let shell = child_of(&sessions, 1);
        sessions.park(&[1], "win-test", "win-2").unwrap();
        sessions.send(1, WorkerMsg::Panic).unwrap();
        assert!(ends(shell), "its shell was hung up");
        assert!(events_for(&old, Duration::from_millis(200))
            .iter()
            .all(|event| !matches!(event, SessionEvent::Failed)));

        let (sink, new) = attach_sink(&sessions, 1);
        sessions
            .attach(1, "win-2", sink, window_size(40, 5, 8.0, 16.0), true)
            .unwrap();
        until_failed(&new);
        sessions.close(1);
    }

    #[test]
    fn closing_either_window_spares_a_session_on_its_way() {
        let sessions = Sessions::default();
        let old = spawn(&sessions, "/bin/sh", &["-c", "echo started; sleep 30"]);
        frame_where(&old, |frame| frame_text(frame).contains("started"));
        sessions.park(&[1], "win-test", "win-2").unwrap();
        // The old window closes as its last tab leaves; the new one's page loads.
        sessions.close_window("win-test");
        sessions.close_window("win-2");
        let (sink, new) = attach_sink(&sessions, 1);
        sessions
            .attach(1, "win-2", sink, window_size(40, 5, 8.0, 16.0), true)
            .unwrap();
        frame_where(&new, |frame| frame_text(frame).contains("started"));
        // Once there, it is the new window's.
        let shell = child_of(&sessions, 1);
        sessions.close_window("win-2");
        assert!(ends(shell));
    }

    #[test]
    fn a_session_moves_only_from_its_own_window_to_where_it_was_sent() {
        let sessions = Sessions::default();
        let old = spawn(
            &sessions,
            "/bin/sh",
            &["-c", "while :; do echo tick; sleep 0.05; done"],
        );
        frame_where(&old, |frame| frame_text(frame).contains("tick"));
        assert!(sessions.park(&[1], "win-other", "win-2").is_err());
        assert!(sessions.park(&[1, 9], "win-test", "win-2").is_err());
        assert!(
            sessions.unclaimed(&[1], "win-2").is_empty(),
            "a refused move parks none"
        );
        sessions.park(&[1], "win-test", "win-2").unwrap();
        assert!(sessions.park(&[1], "win-test", "win-3").is_err(), "once");
        let (sink, _new) = attach_sink(&sessions, 1);
        assert!(sessions
            .attach(1, "win-3", sink, window_size(40, 5, 8.0, 16.0), true)
            .is_err());
        assert_eq!(sessions.unclaimed(&[1], "win-2"), [1]);

        // Unclaimed, it stays where it was, its old tab hearing it again.
        sessions.unpark(&[1]);
        assert!(sessions.unclaimed(&[1], "win-2").is_empty());
        let _ = events_for(&old, Duration::from_millis(50));
        frame_where(&old, |frame| frame_text(frame).contains("tick"));
        sessions.close(1);
    }
}
