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

    #[test]
    fn output_comes_back_and_slow_commands_are_killed() {
        let mut echo = Command::new("/bin/echo");
        echo.arg("hi");
        let out = output_with_timeout(echo, Duration::from_secs(10)).unwrap();
        assert_eq!(out, b"hi\n");
        let failing = Command::new("/usr/bin/false");
        assert!(output_with_timeout(failing, Duration::from_secs(10)).is_err());
        let mut sleep = Command::new("/bin/sleep");
        sleep.arg("5");
        let err = output_with_timeout(sleep, Duration::from_millis(50)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
}
