//! The directories a session's shell has had its prompt in, for ⌥← and ⌥→ on an empty command
//! line (SCL-66), as fish's `prevd` and `nextd` go back and forth.

use std::path::{Path, PathBuf};

/// How many directories back are kept.
const MAX_BACK: usize = 50;

/// The directories before the current one and, after stepping back, those after it.
#[derive(Debug, Default)]
pub struct DirHistory {
    back: Vec<PathBuf>,
    current: Option<PathBuf>,
    forward: Vec<PathBuf>,
}

impl DirHistory {
    /// A new prompt shows the shell in `dir`. Another directory than the one it was in goes onto
    /// the way back, and the way forward is gone; one a step went to changes nothing.
    pub fn visit(&mut self, dir: PathBuf) {
        if self.current.as_ref() == Some(&dir) {
            return;
        }
        if let Some(current) = self.current.replace(dir) {
            self.back.push(current);
            if self.back.len() > MAX_BACK {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    /// Goes to the directory before the current one, or after it, and returns it; `None` when
    /// there is none. Directories for which `exists` says no are passed over, and forgotten.
    pub fn step(&mut self, back: bool, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let Self {
            back: before,
            current,
            forward: after,
        } = self;
        let (from, to) = if back {
            (before, after)
        } else {
            (after, before)
        };
        while let Some(dir) = from.pop() {
            if current.as_ref() == Some(&dir) || !exists(&dir) {
                continue;
            }
            if let Some(left) = current.replace(dir.clone()) {
                to.push(left);
            }
            return Some(dir);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visited(dirs: &[&str]) -> DirHistory {
        let mut history = DirHistory::default();
        for dir in dirs {
            history.visit(PathBuf::from(dir));
        }
        history
    }

    fn step(history: &mut DirHistory, back: bool) -> Option<String> {
        history
            .step(back, |_| true)
            .map(|dir| dir.display().to_string())
    }

    #[test]
    fn steps_go_back_and_forth_through_the_directories_visited() {
        let mut history = visited(&["/a", "/b", "/b", "/c"]);
        assert_eq!(step(&mut history, true).as_deref(), Some("/b"));
        // The prompt that follows the step's `cd` is in the directory it went to.
        history.visit(PathBuf::from("/b"));
        assert_eq!(step(&mut history, true).as_deref(), Some("/a"));
        assert_eq!(step(&mut history, true), None, "nothing before the first");
        assert_eq!(step(&mut history, false).as_deref(), Some("/b"));
        assert_eq!(step(&mut history, false).as_deref(), Some("/c"));
        assert_eq!(step(&mut history, false), None, "nothing after the last");
    }

    #[test]
    fn going_somewhere_new_forgets_the_way_forward() {
        let mut history = visited(&["/a", "/b", "/c"]);
        step(&mut history, true);
        step(&mut history, true);
        history.visit(PathBuf::from("/d"));
        assert_eq!(step(&mut history, false), None);
        // The way back is the way it came: /a, where it went to /d from.
        assert_eq!(step(&mut history, true).as_deref(), Some("/a"));
        assert_eq!(step(&mut history, true), None);
    }

    #[test]
    fn directories_that_are_gone_are_passed_over() {
        let mut history = visited(&["/a", "/gone", "/c"]);
        let found = history.step(true, |dir| dir != Path::new("/gone"));
        assert_eq!(found, Some(PathBuf::from("/a")));
        assert_eq!(step(&mut history, false).as_deref(), Some("/c"));
        assert_eq!(step(&mut history, true).as_deref(), Some("/a"));
    }

    #[test]
    fn only_so_many_are_kept() {
        let dirs: Vec<String> = (0..=MAX_BACK + 5).map(|n| format!("/{n}")).collect();
        let mut history = visited(&dirs.iter().map(String::as_str).collect::<Vec<_>>());
        let mut steps = 0;
        while step(&mut history, true).is_some() {
            steps += 1;
        }
        assert_eq!(steps, MAX_BACK);
    }
}
