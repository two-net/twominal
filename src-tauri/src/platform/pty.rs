//! The pseudo-terminal a session runs its program on (SI-01): alacritty's, which the session reads
//! and writes through its event loop's own interface, the queries on the terminal's state, and
//! the wake that brings the event loop back to it (POR-02). Nothing here leaves the platform
//! layer as a file descriptor or a handle.
//!
//! On macOS and Linux the terminal is a Unix pseudo-terminal, and a pipe wakes the event loop's
//! poller. On Windows it is a pseudo console (ConPTY), read and written through pipes alacritty
//! drives from threads of its own, which post to the poller as the wake does.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use alacritty_terminal::tty::Pty;
use polling::{PollMode, Poller};

pub use imp::{terminal_closed, wake_pipe, Tty, Wake, Waker};

/// A program started on a pseudo-terminal.
pub struct Spawned {
    /// For alacritty's event loop, which polls, reads and writes it, resizes it and hears when
    /// the program ends.
    pub pty: Pty,
    /// Our own handle on the terminal, which outlives the event loop's.
    pub tty: Tty,
    /// The first process on the terminal: `login`, or the program itself.
    pub child: i32,
}

impl Spawned {
    pub(super) fn new(pty: Pty) -> io::Result<Self> {
        let (tty, child) = imp::tty(&pty)?;
        Ok(Self { pty, tty, child })
    }
}

#[cfg(unix)]
mod imp {
    use std::fs::File;
    use std::io::{self, PipeReader, PipeWriter, Read, Write};
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
    use std::sync::Arc;
    use std::time::Duration;

    use alacritty_terminal::tty::Pty;
    use polling::{Event, PollMode, Poller};

    /// The key alacritty's event loop reads the pseudo-terminal under, its private
    /// `PTY_READ_WRITE_TOKEN`: any readable event under it has the loop read.
    const PTY_KEY: usize = 0;

    pub(super) fn tty(pty: &Pty) -> io::Result<(Tty, i32)> {
        Ok((
            Tty(Arc::new(pty.file().try_clone()?)),
            pty.child().id() as i32,
        ))
    }

    /// The terminal's state, as the programs on it leave it: its master side.
    #[derive(Clone)]
    pub struct Tty(Arc<File>);

    impl Tty {
        /// The foreground process group.
        pub fn foreground_pgid(&self) -> Option<i32> {
            super::super::unix::foreground_pgid(self.0.as_raw_fd())
        }

        /// Whether a line editor is reading the terminal, as zsh's ZLE, readline and fish do
        /// while they wait at a prompt.
        pub fn line_editing(&self) -> bool {
            super::super::unix::line_editing(self.0.as_raw_fd())
        }

        /// Whether a program reads a line the terminal doesn't echo, such as a password
        /// (SEC-03).
        pub fn hidden_input(&self) -> bool {
            super::super::unix::hidden_input(self.0.as_raw_fd())
        }
    }

    /// Whether a read or write on a pseudo-terminal's master side failed because no program has
    /// the terminal open any more.
    pub fn terminal_closed(err: &io::Error) -> bool {
        err.raw_os_error() == Some(libc::EIO)
    }

    /// Starts a pipe that wakes whoever polls its read end.
    pub fn wake_pipe() -> io::Result<(Wake, Waker)> {
        let (reader, writer) = io::pipe()?;
        set_nonblocking(reader.as_raw_fd())?;
        Ok((Wake(reader), Waker(writer)))
    }

    /// The read end of a wake pipe: readable once woken, and its reads never block. A poller
    /// watches it as it watches the terminal.
    pub struct Wake(PipeReader);

    impl Wake {
        /// Takes in a wake, if there was one since the last. Whether there was.
        pub fn woken(&mut self) -> bool {
            matches!(self.0.read(&mut [0; 8]), Ok(n) if n > 0)
        }

        /// Waits until woken, for at most `limit`, without taking the wake in. Whether it was.
        pub fn wait(&self, limit: Duration) -> bool {
            wait_readable(self.0.as_raw_fd(), limit)
        }

        /// Has `poll` report a wake as the terminal's output.
        ///
        /// # Safety
        ///
        /// The wake must outlive its registration.
        pub unsafe fn register(&self, poll: &Arc<Poller>, mode: PollMode) -> io::Result<()> {
            // SAFETY: as the caller promises.
            unsafe { poll.add_with_mode(self.0.as_raw_fd(), Event::readable(PTY_KEY), mode) }
        }

        pub fn reregister(&self, poll: &Arc<Poller>, mode: PollMode) -> io::Result<()> {
            poll.modify_with_mode(self, Event::readable(PTY_KEY), mode)
        }

        pub fn deregister(&self, poll: &Arc<Poller>) -> io::Result<()> {
            poll.delete(self)
        }
    }

    impl AsFd for Wake {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.0.as_fd()
        }
    }

    /// The write end of a wake pipe.
    pub struct Waker(PipeWriter);

    impl Waker {
        /// Makes the read end readable.
        pub fn wake(&self) {
            let _ = (&self.0).write(&[0]);
        }
    }

    /// Makes reads of `fd` return `WouldBlock` rather than wait.
    fn set_nonblocking(fd: RawFd) -> io::Result<()> {
        // SAFETY: fcntl only reads and sets the descriptor's status flags.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Waits until `fd` is readable, for at most `limit`. Whether it is.
    fn wait_readable(fd: RawFd, limit: Duration) -> bool {
        let mut pending = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = limit.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: poll reads and writes only the one pollfd, which outlives the call.
        unsafe { libc::poll(&mut pending, 1, ms) > 0 }
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    use alacritty_terminal::tty::{Pty, PTY_READ_WRITE_TOKEN};
    use polling::os::iocp::{CompletionPacket, PollerIocpExt};
    use polling::{Event, PollMode, Poller};

    pub(super) fn tty(pty: &Pty) -> io::Result<(Tty, i32)> {
        let pid = pty
            .child_watcher()
            .pid()
            .ok_or_else(|| io::Error::other("The shell has no process id."))?
            .get();
        Ok((Tty { pid }, pid as i32))
    }

    /// The terminal's state, as far as Windows tells it: which program runs in front of the
    /// shell. A console has no line discipline to ask how a program reads it.
    #[derive(Clone)]
    pub struct Tty {
        pid: u32,
    }

    impl Tty {
        /// The process in front: the program the shell runs, else the shell itself.
        pub fn foreground_pgid(&self) -> Option<i32> {
            super::super::win32::foreground_process(self.pid)
        }

        /// Never known on Windows: the session waits for its shell to go quiet instead.
        pub fn line_editing(&self) -> bool {
            false
        }

        /// Never known on Windows: ConPTY doesn't tell when a program reads without echo.
        pub fn hidden_input(&self) -> bool {
            false
        }
    }

    /// A pseudo console's pipes never fail a write: what a program that has gone can't read is
    /// dropped by the console itself. A read ends instead of failing.
    pub fn terminal_closed(_err: &io::Error) -> bool {
        false
    }

    /// Whether a wake is waiting, and where to post when one comes.
    #[derive(Default)]
    struct Shared {
        woken: Mutex<bool>,
        changed: Condvar,
        interest: Mutex<Option<(Arc<Poller>, PollMode)>>,
    }

    impl Shared {
        fn woken(&self) -> MutexGuard<'_, bool> {
            self.woken.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// Tells the poller, if one listens, as the terminal's output does.
        fn post(&self) {
            let mut interest = self.interest.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((poll, mode)) = interest.as_ref() {
                let _ = poll.post(CompletionPacket::new(Event::readable(PTY_READ_WRITE_TOKEN)));
                if matches!(mode, PollMode::Oneshot | PollMode::EdgeOneshot) {
                    *interest = None;
                }
            }
        }
    }

    /// Starts a wake, which the poller hears of as the terminal's output.
    pub fn wake_pipe() -> io::Result<(Wake, Waker)> {
        let shared = Arc::new(Shared::default());
        Ok((Wake(shared.clone()), Waker(shared)))
    }

    /// The side that is woken.
    pub struct Wake(Arc<Shared>);

    impl Wake {
        /// Takes in a wake, if there was one since the last. Whether there was.
        pub fn woken(&mut self) -> bool {
            std::mem::take(&mut *self.0.woken())
        }

        /// Waits until woken, for at most `limit`, without taking the wake in. Whether it was.
        pub fn wait(&self, limit: Duration) -> bool {
            let woken = self.0.woken();
            let (woken, _) = self
                .0
                .changed
                .wait_timeout_while(woken, limit, |woken| !*woken)
                .unwrap_or_else(PoisonError::into_inner);
            *woken
        }

        /// Has `poll` report a wake as the terminal's output. A wake already waiting is
        /// reported at once, as a pipe left unread stays readable.
        ///
        /// # Safety
        ///
        /// None needed; the same as on Unix, where the pipe must outlive its registration.
        pub unsafe fn register(&self, poll: &Arc<Poller>, mode: PollMode) -> io::Result<()> {
            self.reregister(poll, mode)
        }

        pub fn reregister(&self, poll: &Arc<Poller>, mode: PollMode) -> io::Result<()> {
            *self
                .0
                .interest
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some((poll.clone(), mode));
            if *self.0.woken() {
                self.0.post();
            }
            Ok(())
        }

        pub fn deregister(&self, _poll: &Arc<Poller>) -> io::Result<()> {
            *self
                .0
                .interest
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            Ok(())
        }
    }

    /// The side that wakes.
    pub struct Waker(Arc<Shared>);

    impl Waker {
        pub fn wake(&self) {
            *self.0.woken() = true;
            self.0.changed.notify_all();
            self.0.post();
        }
    }
}

/// Keeps the imports the interface's documentation names in use on every OS.
#[allow(dead_code)]
fn _interface(_: &Arc<Poller>, _: PollMode, _: Duration) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wake_is_taken_in_once() {
        let (mut wake, waker) = wake_pipe().unwrap();
        assert!(!wake.woken(), "a read before any wake doesn't wait");
        assert!(!wake.wait(Duration::ZERO));
        waker.wake();
        assert!(wake.wait(Duration::from_secs(1)));
        assert!(wake.wait(Duration::ZERO), "waiting leaves the wake to take in");
        assert!(wake.woken());
        assert!(!wake.woken());
    }

    #[test]
    fn a_poller_hears_a_wake() {
        let poll = Arc::new(Poller::new().unwrap());
        let (mut wake, waker) = wake_pipe().unwrap();
        // SAFETY: the wake outlives its registration, deleted below.
        unsafe { wake.register(&poll, PollMode::Level).unwrap() };
        let mut events = polling::Events::new();
        poll.wait(&mut events, Some(Duration::ZERO)).unwrap();
        assert!(events.is_empty(), "nothing before a wake");
        waker.wake();
        events.clear();
        poll.wait(&mut events, Some(Duration::from_secs(1)))
            .unwrap();
        assert!(events.iter().any(|event| event.readable));
        assert!(wake.woken());
        wake.deregister(&poll).unwrap();
    }
}
