//! Editing the command line in the user's editor (SI-08, for SCL-63).
//!
//! The command goes into a private temporary file, the editor runs in the tab's terminal on that
//! file, and the saved text comes back as the new command line. The session runs the editor at
//! the shell's prompt, with `VISUAL` or `EDITOR` as the shell reported it rather than from
//! Twominal's own environment.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The program and arguments that edit `file`: `$VISUAL`, else `$EDITOR`, else `vim`.
///
/// The editor value goes through `sh` the way git runs it, so values with arguments
/// (`code --wait`) or quoted paths work.
pub fn editor_command(env: impl Fn(&str) -> Option<String>, file: &Path) -> (String, Vec<String>) {
    let editor = ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(&env)
        .map(|value| value.trim().to_owned())
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "vim".into());
    (
        "/bin/sh".into(),
        vec![
            "-c".into(),
            format!("{editor} \"$@\""),
            editor,
            file.to_string_lossy().into_owned(),
        ],
    )
}

/// `editor_command` as one line for the shell to run at its prompt, with `editor` the value the
/// shell's `VISUAL`, else its `EDITOR`, has.
pub fn editor_line(editor: Option<&str>, file: &Path) -> String {
    let (program, args) = editor_command(
        |name| {
            (name == "VISUAL")
                .then(|| editor.map(str::to_owned))
                .flatten()
        },
        file,
    );
    std::iter::once(program)
        .chain(args)
        .map(|word| crate::shell::quote(&word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A command line saved to a private file for the editor.
pub struct EditBuffer {
    path: PathBuf,
}

impl EditBuffer {
    /// Saves `text` to a new file only the user can read, named for `shell` so editors
    /// highlight it as that shell's code.
    pub fn create(text: &str, shell: Option<&str>) -> io::Result<Self> {
        Self::create_in(&std::env::temp_dir(), text, shell)
    }

    fn create_in(temp: &Path, text: &str, shell: Option<&str>) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = crate::platform::fs::private_temp_dir(temp)?;
        let extension = match shell {
            Some("zsh") => "zsh",
            Some("bash") => "bash",
            _ => "sh",
        };
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("command-{n}.{extension}"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        // Editors expect text files to end with a newline.
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The text as the editor left it, without the final newline, and removes the file.
    pub fn finish(self) -> io::Result<String> {
        let text = fs::read_to_string(&self.path)?;
        let text = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .unwrap_or(&text);
        Ok(text.to_owned())
    }
}

impl Drop for EditBuffer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn visual_wins_over_editor_over_vim() {
        let file = Path::new("/tmp/x/command-1.zsh");
        let run = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            editor_command(
                |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()),
                file,
            )
        };
        let editor = |command: (String, Vec<String>)| command.1[2].clone();

        assert_eq!(
            editor(run(&[("VISUAL", "code --wait"), ("EDITOR", "nano")])),
            "code --wait"
        );
        assert_eq!(editor(run(&[("VISUAL", "  "), ("EDITOR", "nano")])), "nano");
        assert_eq!(editor(run(&[("EDITOR", "")])), "vim");
        assert_eq!(editor(run(&[])), "vim");

        let (program, args) = run(&[("EDITOR", "nvim -u NONE")]);
        assert_eq!(program, "/bin/sh");
        assert_eq!(
            args,
            [
                "-c",
                "nvim -u NONE \"$@\"",
                "nvim -u NONE",
                "/tmp/x/command-1.zsh"
            ]
        );
    }

    #[test]
    fn the_editor_command_runs_with_the_file() {
        let buffer = EditBuffer::create("echo hi", Some("zsh")).unwrap();
        // A stand-in editor that appends to the file, the way a user would edit it.
        let (program, args) = editor_command(
            |key| (key == "EDITOR").then(|| "printf '%s\\n' 'echo there' >>".into()),
            buffer.path(),
        );
        let status = std::process::Command::new(program)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(buffer.finish().unwrap(), "echo hi\necho there");
    }

    #[test]
    fn the_shell_runs_the_editor_it_reported() {
        let file = Path::new("/tmp/x/command-1.zsh");
        assert_eq!(
            editor_line(Some("code --wait"), file),
            "/bin/sh -c 'code --wait \"$@\"' 'code --wait' /tmp/x/command-1.zsh"
        );
        assert_eq!(
            editor_line(None, file),
            "/bin/sh -c 'vim \"$@\"' vim /tmp/x/command-1.zsh"
        );
        assert_eq!(editor_line(Some(" "), file), editor_line(None, file));
    }

    #[test]
    fn buffers_are_private_named_for_the_shell_and_cleaned_up() {
        let temp = std::env::temp_dir().join(format!("twominal-editor-{}", std::process::id()));
        let buffer = EditBuffer::create_in(&temp, "ls -la", Some("bash")).unwrap();
        let path = buffer.path().to_owned();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(path.extension().unwrap(), "bash");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert_eq!(fs::read_to_string(&path).unwrap(), "ls -la\n");

        fs::write(&path, "ls -l\r\n").unwrap();
        assert_eq!(buffer.finish().unwrap(), "ls -l");
        assert!(!path.exists());

        let other = EditBuffer::create_in(&temp, "", Some("fish")).unwrap();
        assert_eq!(other.path().extension().unwrap(), "sh");
        assert_ne!(other.path(), path);
    }
}
