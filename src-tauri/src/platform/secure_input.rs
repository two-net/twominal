//! Secure Keyboard Entry (SEC-07): while it is on and Twominal is the app in front, other apps
//! can't observe the keys typed into it, as with a password field anywhere on the Mac.
//!
//! As in Terminal, it is held only while Twominal is in front: held in the background, it would
//! stop other apps' keyboard features, such as text expanders, wherever the user types. macOS
//! counts the requests a process makes, so each one made is taken back exactly once.

use std::sync::{Mutex, PoisonError};

/// What the setting asks, whether Twominal is in front, and whether secure input is held.
#[derive(Debug, Default)]
struct Hold {
    wanted: bool,
    active: bool,
    held: bool,
}

impl Hold {
    /// Holds secure input exactly while it is wanted and the app is in front, through `os`,
    /// which is called only when that changes.
    fn update(&mut self, os: impl FnOnce(bool)) {
        let hold = self.wanted && self.active;
        if hold != self.held {
            self.held = hold;
            os(hold);
        }
    }
}

static HOLD: Mutex<Hold> = Mutex::new(Hold {
    wanted: false,
    active: false,
    held: false,
});

fn update(change: impl FnOnce(&mut Hold)) {
    let mut hold = HOLD.lock().unwrap_or_else(PoisonError::into_inner);
    change(&mut hold);
    hold.update(imp::secure);
}

/// Turns Secure Keyboard Entry on or off, as the setting says. Call on the main thread.
pub fn set(on: bool) {
    update(|hold| hold.wanted = on);
}

/// Follows whether Twominal is the app in front, for the rest of its life, and holds secure
/// input only meanwhile. Call once, on the main thread.
pub fn watch() {
    let active = imp::watch(|active| update(|hold| hold.active = active));
    update(|hold| hold.active = active);
}

/// Lets go of secure input as the app quits.
pub fn release() {
    update(|hold| hold.wanted = false);
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationDidBecomeActiveNotification,
        NSApplicationDidResignActiveNotification,
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn EnableSecureEventInput() -> i32;
        fn DisableSecureEventInput() -> i32;
        #[cfg(test)]
        fn IsSecureEventInputEnabled() -> u8;
    }

    pub fn secure(on: bool) {
        // SAFETY: plain calls without arguments; macOS counts them per process.
        let status = unsafe {
            if on {
                EnableSecureEventInput()
            } else {
                DisableSecureEventInput()
            }
        };
        if status != 0 {
            eprintln!("Secure Keyboard Entry couldn’t change: error {status}");
        }
    }

    /// Whether secure input is on, for any app.
    #[cfg(test)]
    pub fn enabled() -> bool {
        // SAFETY: a plain call without arguments.
        unsafe { IsSecureEventInputEnabled() != 0 }
    }

    /// Calls `on_change` as the app comes to the front or leaves it; returns whether it is in
    /// front now. Off the main thread, it never is.
    pub fn watch(on_change: impl Fn(bool) + Clone + 'static) -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let center = NSNotificationCenter::defaultCenter();
        let main_queue = NSOperationQueue::mainQueue();
        for (name, active) in [
            // SAFETY: AppKit's own notification names, valid for the app's life.
            (unsafe { NSApplicationDidBecomeActiveNotification }, true),
            (unsafe { NSApplicationDidResignActiveNotification }, false),
        ] {
            let on_change = on_change.clone();
            let block = RcBlock::new(move |_: NonNull<NSNotification>| on_change(active));
            // SAFETY: the observer runs on the main queue, the thread this block was made on, so
            // its captures stay on one thread.
            let observer = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&main_queue),
                    &block,
                )
            };
            // It stays registered until the app quits.
            std::mem::forget(observer);
        }
        NSApplication::sharedApplication(mtm).isActive()
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn secure(_on: bool) {}

    pub fn watch(_on_change: impl Fn(bool) + Clone + 'static) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secure_input_is_held_while_wanted_and_in_front_and_taken_back_once() {
        let mut hold = Hold::default();
        let mut calls = Vec::new();
        let mut step = |hold: &mut Hold, wanted: bool, active: bool| {
            hold.wanted = wanted;
            hold.active = active;
            hold.update(|on| calls.push(on));
        };
        step(&mut hold, true, false);
        step(&mut hold, true, true);
        step(&mut hold, true, true);
        step(&mut hold, true, false);
        step(&mut hold, true, true);
        step(&mut hold, false, true);
        step(&mut hold, false, false);
        step(&mut hold, false, true);
        assert_eq!(
            calls,
            [true, false, true, false],
            "SEC-07: never twice in a row"
        );
        assert!(!hold.held);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_turns_secure_input_on_and_off() {
        imp::secure(true);
        assert!(imp::enabled());
        imp::secure(false);
    }
}
