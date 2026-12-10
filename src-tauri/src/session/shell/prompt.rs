//! Whether a session's shell waits at its prompt, so the smart command line may edit (SCL-02).
//!
//! The session decides this alone, from its shell's markers, what is typed straight to the
//! shell, and which process holds the terminal. Anything it is unsure of counts as not at the
//! prompt, where every key goes to the program as in a plain terminal (SCL-03).

use serde::Serialize;

use super::markers::Marker;

/// Where a session's shell stands, as far as the smart command line is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// The shell starts with integration and hasn't reached its first prompt yet.
    Starting,
    /// No integration: an unsupported shell, integration turned off, or it never reported.
    Unavailable,
    /// The shell has fish's features of its own, so the smart command line stays out of its way
    /// (SCL-08).
    Off,
    /// The shell waits at its prompt with an empty line: the smart command line edits.
    Prompt,
    /// A command runs, or one was just handed to the shell.
    Busy,
    /// The shell waits at its prompt, but its own line editor has this line: typing went
    /// straight to it, or was typed ahead.
    Native,
}

/// Follows one session's shell from prompt to prompt.
#[derive(Clone, Copy, Debug)]
pub struct PromptTracker {
    state: State,
    /// Counts the prompts the smart command line edited, so a new one starts empty.
    seq: u32,
    /// A marker from the session's own shell has arrived.
    confirmed: bool,
    /// A prompt began since the last `B`. bash draws `B` again whenever it redraws its prompt
    /// (after ⌃L or a resize) without starting a new one.
    fresh: bool,
    /// Typing reached the terminal while a program read it line by line, without ending the
    /// line: the shell may find it waiting at its next prompt.
    typeahead: bool,
    /// A program runs at the prompt for the smart command line, which takes back the same line
    /// when the shell says it finished (SCL-63, SCL-64).
    paused: bool,
}

impl PromptTracker {
    /// A tracker for a shell that runs with integration, one that has its own features (fish),
    /// or neither.
    pub fn new(integrated: bool, off: bool) -> Self {
        let state = if off {
            State::Off
        } else if integrated {
            State::Starting
        } else {
            State::Unavailable
        };
        Self {
            state,
            seq: 0,
            confirmed: false,
            fresh: false,
            typeahead: false,
            paused: false,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn seq(&self) -> u32 {
        self.seq
    }

    /// The shell made `marker`. `shell_in_front` says whether the shell itself holds the
    /// terminal, rather than a program.
    pub fn marker(&mut self, marker: Marker, shell_in_front: impl FnOnce() -> bool) {
        if self.state == State::Off {
            return;
        }
        self.confirmed = true;
        match marker {
            Marker::PromptStart => {
                self.fresh = true;
                self.paused = false;
                if matches!(self.state, State::Starting | State::Unavailable) {
                    self.state = State::Busy;
                }
            }
            Marker::InputStart { pending } => {
                // The same prompt drawn again leaves the line as it is.
                if !std::mem::take(&mut self.fresh) || self.state == State::Prompt {
                    return;
                }
                let typed_ahead = pending > 0 || std::mem::take(&mut self.typeahead);
                if typed_ahead || !shell_in_front() {
                    self.state = State::Native;
                } else {
                    self.state = State::Prompt;
                    self.seq = self.seq.wrapping_add(1);
                }
            }
            Marker::CommandStart => self.state = State::Busy,
            Marker::CommandEnd { .. } => {
                if matches!(self.state, State::Starting | State::Unavailable) {
                    self.state = State::Busy;
                }
            }
            // The same prompt, and the same line, once more; or, with text typed ahead, the
            // shell's own line.
            Marker::Resumed => {
                if std::mem::take(&mut self.paused) && self.state == State::Busy {
                    let typed_ahead = std::mem::take(&mut self.typeahead);
                    self.state = if typed_ahead || !shell_in_front() {
                        State::Native
                    } else {
                        State::Prompt
                    };
                }
            }
            // Says nothing about the prompt.
            Marker::Path(_) | Marker::Names(_) | Marker::Editor(_) => {}
        }
    }

    /// The user typed or pasted `bytes` straight to the terminal. `waits` says whether
    /// unfinished input stays for the shell's next prompt: the shell's own line editor is in
    /// front, or a program that reads whole lines (canonical mode), which leaves an unfinished one
    /// behind. A program reading key by key takes it all.
    pub fn input(&mut self, bytes: &[u8], waits: impl FnOnce() -> bool) {
        if self.state == State::Prompt {
            self.state = State::Native;
        }
        if !matches!(self.state, State::Starting | State::Busy | State::Native) {
            return;
        }
        let Some(&last) = bytes.last() else { return };
        // Return, ⌃C, ⌃D and ⌃Z all end what was typed on the line.
        if matches!(last, b'\r' | b'\n' | 0x03 | 0x04 | 0x1a) {
            self.typeahead = false;
        } else if waits() {
            self.typeahead = true;
        }
    }

    /// The smart command line handed its command to the shell to run.
    pub fn submitted(&mut self) {
        if self.state == State::Prompt {
            self.state = State::Busy;
        }
    }

    /// The smart command line had the shell run a program at the prompt, after which it takes
    /// back the same line (SCL-63, SCL-64).
    pub fn program_started(&mut self) {
        if self.state == State::Prompt {
            self.state = State::Busy;
            self.paused = true;
        }
    }

    /// The smart command line handed its text to the shell's own line editor.
    pub fn handed_off(&mut self) {
        if self.state == State::Prompt {
            self.state = State::Native;
        }
    }

    /// Whether the shell itself holds the terminal, as last seen. A program in front means the
    /// prompt is gone, whatever the markers said.
    pub fn foreground(&mut self, shell_in_front: bool) {
        if !shell_in_front && matches!(self.state, State::Prompt | State::Native) {
            self.state = State::Busy;
        }
    }

    /// A program reads a line the terminal doesn't echo, such as a password, while the shell
    /// seemed to wait at its prompt: the line isn't the smart command line's after all (SEC-03).
    /// The next prompt is.
    pub fn hidden_input(&mut self) {
        if matches!(self.state, State::Prompt | State::Native) {
            self.state = State::Busy;
        }
    }

    /// The shell has waited for input a while without a marker: its integration did not load,
    /// e.g. because a startup file replaced it.
    pub fn give_up(&mut self) {
        if !self.confirmed && self.state == State::Starting {
            self.state = State::Unavailable;
        }
    }

    /// The shell exited.
    pub fn exited(&mut self) {
        if !matches!(self.state, State::Off | State::Unavailable) {
            self.state = State::Busy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: Marker = Marker::InputStart { pending: 0 };
    fn front() -> bool {
        true
    }

    /// A new prompt: `A` then `B`.
    fn prompt(tracker: &mut PromptTracker, pending: u32) {
        tracker.marker(Marker::PromptStart, front);
        tracker.marker(Marker::InputStart { pending }, front);
    }

    fn at_prompt() -> PromptTracker {
        let mut tracker = PromptTracker::new(true, false);
        prompt(&mut tracker, 0);
        assert_eq!(tracker.state(), State::Prompt);
        tracker
    }

    #[test]
    fn integration_decides_where_a_session_starts() {
        assert_eq!(PromptTracker::new(true, false).state(), State::Starting);
        assert_eq!(PromptTracker::new(false, false).state(), State::Unavailable);
        assert_eq!(PromptTracker::new(false, true).state(), State::Off);
    }

    #[test]
    fn each_prompt_is_numbered_once() {
        let mut tracker = at_prompt();
        assert_eq!(tracker.seq(), 1);
        tracker.marker(B, front);
        assert_eq!(tracker.seq(), 1, "a redrawn prompt keeps its line");
        tracker.submitted();
        assert_eq!(tracker.state(), State::Busy);
        tracker.marker(Marker::CommandStart, front);
        tracker.marker(Marker::CommandEnd { status: Some(0) }, front);
        tracker.marker(Marker::PromptStart, front);
        assert_eq!(tracker.state(), State::Busy);
        tracker.marker(B, front);
        assert_eq!((tracker.state(), tracker.seq()), (State::Prompt, 2));
    }

    #[test]
    fn a_command_running_leaves_the_prompt() {
        let mut tracker = at_prompt();
        tracker.marker(Marker::CommandStart, front);
        assert_eq!(tracker.state(), State::Busy);

        let mut tracker = at_prompt();
        tracker.foreground(false);
        assert_eq!(tracker.state(), State::Busy, "a program took the terminal");

        let mut tracker = at_prompt();
        tracker.foreground(true);
        assert_eq!(tracker.state(), State::Prompt);
    }

    #[test]
    fn typing_straight_to_the_shell_gives_it_the_line() {
        let mut tracker = at_prompt();
        tracker.input(b"l", front);
        assert_eq!(tracker.state(), State::Native);
        tracker.marker(B, front);
        assert_eq!(
            tracker.state(),
            State::Native,
            "a redraw keeps the shell's line"
        );
        tracker.input(b"s\r", front);
        prompt(&mut tracker, 0);
        assert_eq!(
            tracker.state(),
            State::Prompt,
            "the next prompt is ours again"
        );

        // Typed ahead while the shell's own line runs, the next line is the shell's too.
        let mut tracker = at_prompt();
        tracker.input(b"sleep 1\r", front);
        tracker.input(b"cd", || true);
        prompt(&mut tracker, 0);
        assert_eq!(tracker.state(), State::Native);

        let mut tracker = at_prompt();
        tracker.handed_off();
        assert_eq!(tracker.state(), State::Native);
    }

    #[test]
    fn text_typed_ahead_keeps_the_next_prompt_native() {
        // zsh counts what waits to be read.
        let mut tracker = at_prompt();
        tracker.submitted();
        prompt(&mut tracker, 3);
        assert_eq!(tracker.state(), State::Native);

        // Otherwise: an unfinished line typed while the shell or a program that reads whole lines
        // was in front.
        let mut tracker = at_prompt();
        tracker.submitted();
        tracker.input(b"cd sr", || true);
        prompt(&mut tracker, 0);
        assert_eq!(tracker.state(), State::Native);
        prompt(&mut tracker, 0);
        assert_eq!(tracker.state(), State::Prompt, "only that one prompt");

        // A finished line, or keys a program read one by one, leave nothing behind.
        for (typed, line_by_line) in [(&b"yes\r"[..], true), (b"\x03", true), (b"ihello", false)] {
            let mut tracker = at_prompt();
            tracker.submitted();
            tracker.input(typed, || line_by_line);
            prompt(&mut tracker, 0);
            assert_eq!(tracker.state(), State::Prompt, "{typed:?}");
        }
    }

    #[test]
    fn a_program_run_at_the_prompt_gives_back_the_same_line() {
        let mut tracker = at_prompt();
        tracker.program_started();
        assert_eq!(tracker.state(), State::Busy, "keys go to the program");
        tracker.foreground(false);
        tracker.input(b":wq\r", || false);
        tracker.marker(B, front);
        assert_eq!(
            tracker.state(),
            State::Busy,
            "a redrawn prompt isn't the line back yet"
        );
        tracker.marker(Marker::Resumed, front);
        assert_eq!((tracker.state(), tracker.seq()), (State::Prompt, 1));

        // Typed ahead as the program ended, the line is the shell's.
        let mut tracker = at_prompt();
        tracker.program_started();
        tracker.input(b"ls", || true);
        tracker.marker(Marker::Resumed, front);
        assert_eq!(tracker.state(), State::Native);

        // Only a program the smart command line started is followed by its line; a new prompt
        // ends the wait.
        let mut tracker = at_prompt();
        tracker.marker(Marker::Resumed, front);
        assert_eq!(tracker.state(), State::Prompt);
        tracker.submitted();
        tracker.marker(Marker::Resumed, front);
        assert_eq!(tracker.state(), State::Busy);
        let mut tracker = at_prompt();
        tracker.program_started();
        tracker.marker(Marker::PromptStart, front);
        tracker.marker(Marker::Resumed, front);
        assert_eq!(tracker.state(), State::Busy);
        tracker.marker(B, front);
        assert_eq!((tracker.state(), tracker.seq()), (State::Prompt, 2));
    }

    #[test]
    fn a_line_read_without_echo_is_never_ours() {
        // SEC-03: as a password prompt a hook runs at the prompt, or a background program.
        let mut tracker = at_prompt();
        tracker.hidden_input();
        assert_eq!(tracker.state(), State::Busy);
        tracker.marker(B, front);
        assert_eq!(tracker.state(), State::Busy, "not until a new prompt");
        prompt(&mut tracker, 0);
        assert_eq!((tracker.state(), tracker.seq()), (State::Prompt, 2));

        let mut tracker = at_prompt();
        tracker.input(b"x", front);
        tracker.hidden_input();
        assert_eq!(tracker.state(), State::Busy);
    }

    #[test]
    fn a_prompt_the_shell_does_not_hold_is_not_ours() {
        let mut tracker = PromptTracker::new(true, false);
        tracker.marker(Marker::PromptStart, front);
        tracker.marker(B, || false);
        assert_eq!(tracker.state(), State::Native);
    }

    #[test]
    fn integration_that_never_reports_gives_up_until_it_does() {
        let mut tracker = PromptTracker::new(true, false);
        tracker.give_up();
        assert_eq!(tracker.state(), State::Unavailable);
        prompt(&mut tracker, 0);
        assert_eq!(tracker.state(), State::Prompt, "a late marker revives it");

        let mut tracker = at_prompt();
        tracker.give_up();
        assert_eq!(
            tracker.state(),
            State::Prompt,
            "a confirmed shell never gives up"
        );
    }

    #[test]
    fn fish_stays_off() {
        let mut tracker = PromptTracker::new(false, true);
        prompt(&mut tracker, 0);
        tracker.exited();
        assert_eq!(tracker.state(), State::Off);
    }
}
