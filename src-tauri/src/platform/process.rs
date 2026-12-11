//! Running helper programs, such as `man`, `gzip` and `git`, with a time limit (SCL-09).

use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Runs `command` and returns its standard output, killing it if it outlasts `timeout`. It reads
/// nothing and its errors go nowhere. A non-zero exit is an error.
pub fn output_with_timeout(mut command: Command, timeout: Duration) -> io::Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    // Read on another thread so a large output cannot fill the pipe and stall the child.
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = tx.send(stdout.read_to_end(&mut out).map(|_| out));
    });
    match rx.recv_timeout(timeout) {
        Ok(out) => {
            let status = child.wait()?;
            if status.success() {
                out
            } else {
                Err(io::Error::other(format!("exited with {status}")))
            }
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(io::ErrorKind::TimedOut.into())
        }
    }
}

/// Runs `program` with `args`, its environment changed by `env`, and returns its standard output,
/// as `output_with_timeout` does.
pub fn run(
    program: &Path,
    args: &[&OsStr],
    env: &[(&str, &OsStr)],
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    let mut command = Command::new(program);
    command.args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    output_with_timeout(command, timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `script` for the system's own shell: `cmd.exe` on Windows, else `/bin/sh`.
    fn shell(script: &str) -> Command {
        let mut command;
        if cfg!(windows) {
            command = Command::new("cmd.exe");
            command.arg("/c");
        } else {
            command = Command::new("/bin/sh");
            command.arg("-c");
        }
        command.arg(script);
        command
    }

    #[test]
    fn output_comes_back_and_slow_commands_are_killed() {
        let out = output_with_timeout(shell("echo hi"), Duration::from_secs(10)).unwrap();
        let hi: &[u8] = if cfg!(windows) { b"hi\r\n" } else { b"hi\n" };
        assert_eq!(out, hi);
        assert!(output_with_timeout(shell("exit 1"), Duration::from_secs(10)).is_err());
        // Five seconds; `timeout` on Windows refuses to run without a console to read.
        let slow = if cfg!(windows) {
            "ping -n 6 127.0.0.1"
        } else {
            "sleep 5"
        };
        let err = output_with_timeout(shell(slow), Duration::from_millis(50)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
}
