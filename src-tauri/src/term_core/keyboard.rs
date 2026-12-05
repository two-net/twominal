//! The kitty keyboard protocol's flags (VIM-22), which a program sets to have keys sent in a form
//! it can tell apart, such as ⌃I from Tab. Each screen has its own stack of flags, and the top of
//! the shown screen's stack is in force: a program on the alternate screen can't leave its flags
//! to the shell on the main screen.
//!
//! Twominal supports one flag, disambiguate. The others are dropped as a program asks for them,
//! so asking back shows what is on.

/// Esc, and ⌃ and ⌥ combinations, are sent as `CSI u` sequences.
pub const DISAMBIGUATE: u8 = 1;
const SUPPORTED: u8 = DISAMBIGUATE;

/// Entries per stack. A push onto a full stack drops the oldest, so a program can't grow it
/// without bound.
const MAX_DEPTH: usize = 16;

/// The flags of both screens.
#[derive(Debug, Default)]
pub struct KeyboardModes {
    main: Vec<u8>,
    alt: Vec<u8>,
    on_alt: bool,
}

impl KeyboardModes {
    /// The flags in force.
    pub fn flags(&self) -> u8 {
        self.stack().last().copied().unwrap_or(0)
    }

    /// The reply to `CSI ? u`.
    pub fn report(&self) -> Vec<u8> {
        format!("\x1b[?{}u", self.flags()).into_bytes()
    }

    /// `CSI > Ps u`: puts `flags` in force, until popped.
    pub fn push(&mut self, flags: u32) {
        let stack = self.stack_mut();
        if stack.len() >= MAX_DEPTH {
            stack.remove(0);
        }
        stack.push(supported(flags));
    }

    /// `CSI < Ps u`: goes back `count` pushes; popping them all leaves no flags.
    pub fn pop(&mut self, count: u32) {
        let stack = self.stack_mut();
        stack.truncate(stack.len().saturating_sub(count as usize));
    }

    /// `CSI = Ps ; Pm u`: changes the flags in force. `how` 2 adds `flags`, 3 removes them, and
    /// anything else replaces them.
    pub fn set(&mut self, flags: u32, how: u32) {
        let flags = supported(flags);
        let stack = self.stack_mut();
        let current = stack.last().copied().unwrap_or(0);
        let new = match how {
            2 => current | flags,
            3 => current & !flags,
            _ => flags,
        };
        match stack.last_mut() {
            Some(top) => *top = new,
            None => stack.push(new),
        }
    }

    /// The alternate screen shows, or the main screen again. The alternate screen starts out
    /// blank, so it starts without flags too, whatever a program left there before.
    pub fn screen(&mut self, alt: bool) {
        if alt && !self.on_alt {
            self.alt.clear();
        }
        self.on_alt = alt;
    }

    /// A full reset (`ESC c`) clears both screens' flags.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn stack(&self) -> &Vec<u8> {
        if self.on_alt {
            &self.alt
        } else {
            &self.main
        }
    }

    fn stack_mut(&mut self) -> &mut Vec<u8> {
        if self.on_alt {
            &mut self.alt
        } else {
            &mut self.main
        }
    }
}

fn supported(flags: u32) -> u8 {
    (flags & u32::from(SUPPORTED)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pushes_and_pops_put_flags_in_force_and_take_them_back() {
        let mut modes = KeyboardModes::default();
        assert_eq!(modes.report(), b"\x1b[?0u");
        modes.push(1);
        assert_eq!(modes.report(), b"\x1b[?1u");
        modes.push(0);
        assert_eq!(modes.flags(), 0);
        modes.pop(1);
        assert_eq!(modes.flags(), 1);
        modes.pop(5);
        assert_eq!(modes.flags(), 0, "popping them all leaves no flags");
        modes.pop(1);
        assert_eq!(modes.flags(), 0);
    }

    #[test]
    fn only_disambiguate_is_kept() {
        let mut modes = KeyboardModes::default();
        modes.push(0b11111);
        assert_eq!(modes.report(), b"\x1b[?1u");
        modes.push(0b11110);
        assert_eq!(modes.flags(), 0);
        modes.set(31, 1);
        assert_eq!(modes.flags(), 1);
    }

    #[test]
    fn set_replaces_adds_or_removes() {
        let mut modes = KeyboardModes::default();
        modes.set(1, 2);
        assert_eq!(modes.flags(), 1, "an empty stack takes the first set");
        modes.set(1, 3);
        assert_eq!(modes.flags(), 0);
        modes.set(1, 1);
        assert_eq!(modes.flags(), 1);
        modes.set(0, 9);
        assert_eq!(modes.flags(), 0, "an unknown way replaces");
        modes.push(1);
        modes.set(1, 3);
        modes.pop(1);
        assert_eq!(modes.flags(), 0, "set changes only the top");
    }

    #[test]
    fn each_screen_has_its_own_flags() {
        let mut modes = KeyboardModes::default();
        modes.push(1);
        modes.screen(true);
        assert_eq!(modes.flags(), 0);
        modes.push(1);
        modes.push(1);
        modes.screen(true);
        assert_eq!(
            modes.flags(),
            1,
            "already on the alternate screen: nothing changes"
        );
        modes.pop(2);
        modes.screen(false);
        assert_eq!(modes.flags(), 1);
        modes.pop(1);
        assert_eq!(modes.flags(), 0);
    }

    #[test]
    fn the_alternate_screen_starts_without_flags() {
        let mut modes = KeyboardModes::default();
        modes.screen(true);
        modes.push(1);
        // The program ends without popping.
        modes.screen(false);
        assert_eq!(modes.flags(), 0);
        modes.screen(true);
        assert_eq!(modes.flags(), 0);
    }

    #[test]
    fn a_full_stack_drops_its_oldest_entry() {
        let mut modes = KeyboardModes::default();
        modes.push(1);
        for _ in 0..MAX_DEPTH {
            modes.push(0);
        }
        assert_eq!(modes.main.len(), MAX_DEPTH);
        modes.pop(MAX_DEPTH as u32 - 1);
        assert_eq!(modes.flags(), 0, "the 1 at the bottom was dropped");
    }

    #[test]
    fn a_reset_clears_both_screens() {
        let mut modes = KeyboardModes::default();
        modes.push(1);
        modes.screen(true);
        modes.push(1);
        modes.reset();
        assert_eq!(modes.flags(), 0);
        modes.screen(false);
        assert_eq!(modes.flags(), 0);
    }
}
