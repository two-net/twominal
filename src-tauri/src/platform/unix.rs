//! What macOS and Linux answer alike: the state of a pseudo-terminal, which its master side
//! reports, and process groups (SPL-03, SEC-03, UI-03).

use std::mem;
use std::os::fd::RawFd;

/// The foreground process group of the terminal whose master side is `fd`.
pub fn foreground_pgid(fd: RawFd) -> Option<i32> {
    let pgid = unsafe { libc::tcgetpgrp(fd) };
    (pgid > 0).then_some(pgid)
}

/// Whether a line editor is reading the terminal whose master side is `fd`: canonical mode is
/// off, as zsh's ZLE, readline and fish leave it while they wait at a prompt. The master side
/// reports the terminal's own settings.
pub fn line_editing(fd: RawFd) -> bool {
    let mut termios: libc::termios = unsafe { mem::zeroed() };
    unsafe { libc::tcgetattr(fd, &mut termios) == 0 && termios.c_lflag & libc::ICANON == 0 }
}

/// Whether a program reads a line the terminal doesn't echo, such as a password (SEC-03): echo
/// off with canonical mode on, as sudo, ssh and `read -s` leave it. Line editors at a prompt
/// turn off echo too, but read key by key, with canonical mode off.
pub fn hidden_input(fd: RawFd) -> bool {
    let mut termios: libc::termios = unsafe { mem::zeroed() };
    unsafe {
        libc::tcgetattr(fd, &mut termios) == 0
            && termios.c_lflag & libc::ICANON != 0
            && termios.c_lflag & libc::ECHO == 0
    }
}

/// The process group of `pid`.
pub fn process_group(pid: i32) -> Option<i32> {
    let pgid = unsafe { libc::getpgid(pid) };
    (pgid > 0).then_some(pgid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new pseudo-terminal: its master side, and its other side, which programs use.
    fn openpty() -> (RawFd, RawFd) {
        let (mut master, mut slave) = (0, 0);
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        (master, slave)
    }

    #[test]
    fn line_editing_follows_canonical_mode() {
        let (master, slave) = openpty();
        assert!(!line_editing(master), "a new terminal is canonical");
        let mut termios: libc::termios = unsafe { mem::zeroed() };
        unsafe {
            assert_eq!(libc::tcgetattr(slave, &mut termios), 0);
            termios.c_lflag &= !(libc::ICANON | libc::ECHO);
            assert_eq!(libc::tcsetattr(slave, libc::TCSANOW, &termios), 0);
        }
        assert!(line_editing(master));
        unsafe {
            libc::close(slave);
            libc::close(master);
        }
        assert!(!line_editing(-1), "a closed descriptor reads nothing");
    }

    #[test]
    fn hidden_input_is_a_line_read_without_echo() {
        let (master, slave) = openpty();
        let set = |off: libc::tcflag_t, on: libc::tcflag_t| {
            let mut termios: libc::termios = unsafe { mem::zeroed() };
            unsafe {
                assert_eq!(libc::tcgetattr(slave, &mut termios), 0);
                termios.c_lflag &= !off;
                termios.c_lflag |= on;
                assert_eq!(libc::tcsetattr(slave, libc::TCSANOW, &termios), 0);
            }
        };
        assert!(!hidden_input(master), "a new terminal echoes");
        // As sudo and ssh read a password (SEC-03).
        set(libc::ECHO, libc::ICANON);
        assert!(hidden_input(master));
        // As a line editor waits at a prompt.
        set(libc::ICANON, 0);
        assert!(!hidden_input(master));
        set(0, libc::ICANON | libc::ECHO);
        assert!(!hidden_input(master));
        unsafe {
            libc::close(slave);
            libc::close(master);
        }
        assert!(!hidden_input(-1));
    }

    #[test]
    fn children_share_the_group() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let own = std::process::id() as i32;
        assert_eq!(process_group(child.id() as i32), process_group(own));
        assert_eq!(process_group(i32::MAX), None);
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
