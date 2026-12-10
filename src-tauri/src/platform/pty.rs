//! The pseudo-terminal a session runs its program on (SI-01): its master side, which the session
//! reads and writes, the queries on the terminal's state, and the pipe that wakes the event loop
//! (POR-02). Nothing here leaves the platform layer as a file descriptor.

use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::sync::Arc;
use std::time::Duration;

use alacritty_terminal::tty::Pty;

/// A pseudo-terminal's master side, as the session reads and writes it.
pub type PtyFile = File;

/// A program started on a pseudo-terminal.
pub struct Spawned {
    /// For alacritty's event loop, which polls it, resizes it and hears when the program ends.
    pub pty: Pty,
    /// The master side, to read the program's output from.
    pub reader: PtyFile,
    /// The master side, to write the program's input to.
    pub writer: PtyFile,
    /// Our own handle on the terminal, which outlives the event loop's.
    pub tty: Tty,
    /// The first process on the terminal: `login`, or the program itself.
    pub child: i32,
}

impl Spawned {
    pub(super) fn new(pty: Pty) -> io::Result<Self> {
        Ok(Self {
            reader: pty.file().try_clone()?,
            writer: pty.file().try_clone()?,
            tty: Tty(Arc::new(pty.file().try_clone()?)),
            child: pty.child().id() as i32,
            pty,
        })
    }
}

/// The terminal's state, as the programs on it leave it.
#[derive(Clone)]
pub struct Tty(Arc<File>);

impl Tty {
    /// The foreground process group.
    pub fn foreground_pgid(&self) -> Option<i32> {
        super::foreground_pgid(self.0.as_raw_fd())
    }

    /// Whether a line editor is reading the terminal, as zsh's ZLE, readline and fish do while
    /// they wait at a prompt.
    pub fn line_editing(&self) -> bool {
        super::line_editing(self.0.as_raw_fd())
    }

    /// Whether a program reads a line the terminal doesn't echo, such as a password (SEC-03).
    pub fn hidden_input(&self) -> bool {
        super::hidden_input(self.0.as_raw_fd())
    }
}

/// Whether a write to a pseudo-terminal's master side failed because no program has the terminal
/// open any more.
pub fn terminal_closed(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::EIO)
}

/// Starts a pipe that wakes whoever polls its read end.
pub fn wake_pipe() -> io::Result<(Wake, Waker)> {
    let (reader, writer) = io::pipe()?;
    set_nonblocking(reader.as_raw_fd())?;
    Ok((Wake(reader), Waker(writer)))
}

/// The read end of a wake pipe: readable once woken, and its reads never block. A poller watches
/// it as it watches the terminal.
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
}

impl AsFd for Wake {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl AsRawFd for Wake {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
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
}
