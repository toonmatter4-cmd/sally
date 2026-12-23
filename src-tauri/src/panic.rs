//! Panic routine (spec section 7a):
//! 1. Bump panic epoch so any late frames/messages are dropped.
//! 2. Hide the overlay immediately (never waits for network or phone).
//! 3. Tell the webview to clear the canvas, stop accepting frames, close decoder, drop queued video.
//! 4. Disconnect the session on a background thread.
//!
//! Nothing reconnects until the user presses Show / Hide.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Default)]
pub struct PanicState {
    epoch: AtomicU64,
    panicked: AtomicBool,
    frozen: AtomicBool,
    visible: AtomicBool,
}

impl PanicState {
    pub fn new_visible() -> Self {
        Self {
            epoch: AtomicU64::new(0),
            panicked: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            visible: AtomicBool::new(true),
        }
    }

    /// Bumps epoch, marks panicked & hidden, clears frozen flag. Returns the new epoch.
    pub fn trigger(&self) -> u64 {
        let next = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.panicked.store(true, Ordering::SeqCst);
        self.frozen.store(false, Ordering::SeqCst);
        self.visible.store(false, Ordering::SeqCst);
        next
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub fn is_panicked(&self) -> bool {
        self.panicked.load(Ordering::SeqCst)
    }

    pub fn clear_panic_on_show(&self) {
        self.panicked.store(false, Ordering::SeqCst);
        self.visible.store(true, Ordering::SeqCst);
    }

    pub fn set_visible(&self, v: bool) {
        self.visible.store(v, Ordering::SeqCst);
    }

    pub fn is_visible(&self) -> bool {
        self.visible.load(Ordering::SeqCst)
    }

    pub fn toggle_freeze(&self) -> bool {
        let prev = self.frozen.load(Ordering::SeqCst);
        let next = !prev;
        self.frozen.store(next, Ordering::SeqCst);
        next
    }

    pub fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_bumps_epoch_hides_and_clears_freeze() {
        let p = PanicState::new_visible();
        assert!(p.is_visible());
        assert!(p.toggle_freeze());
        let e1 = p.trigger();
        assert_eq!(e1, 1);
        assert!(p.is_panicked());
        assert!(!p.is_visible());
        assert!(!p.is_frozen());

        let e2 = p.trigger();
        assert!(e2 > e1);

        p.clear_panic_on_show();
        assert!(!p.is_panicked());
        assert!(p.is_visible());
    }
}
