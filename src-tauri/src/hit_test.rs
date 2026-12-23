//! Click-through decision logic (adapted from tally's `hit_test.rs`).

use serde::{Deserialize, Serialize};

/// A rectangle in physical pixels, relative to the overlay client area top-left.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.w.is_finite()
            && self.h.is_finite()
            && self.w > 0.0
            && self.h > 0.0
    }

    pub fn contains(&self, px: f64, py: f64) -> bool {
        self.is_valid()
            && px >= self.x
            && px < self.x + self.w
            && py >= self.y
            && py < self.y + self.h
    }
}

/// Fail-safe: empty or invalid rects keep the overlay interactive so the user is never locked out.
pub fn decide_interactive(
    rects: &[Rect],
    cursor_rel: (f64, f64),
    button_down: bool,
    currently_interactive: bool,
) -> bool {
    if !rects.iter().any(Rect::is_valid) {
        return true;
    }
    if rects.iter().any(|r| r.contains(cursor_rel.0, cursor_rel.1)) {
        return true;
    }
    button_down && currently_interactive
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn inside_is_interactive_outside_is_click_through() {
        let rects = [r(8.0, 8.0, 294.0, 38.0)];
        assert!(decide_interactive(&rects, (40.0, 20.0), false, false));
        assert!(!decide_interactive(&rects, (150.0, 250.0), false, true));
    }

    #[test]
    fn empty_or_invalid_rects_fail_safe_to_interactive() {
        assert!(decide_interactive(&[], (100.0, 100.0), false, false));
        assert!(decide_interactive(
            &[r(f64::NAN, 0.0, 10.0, 10.0)],
            (100.0, 100.0),
            false,
            false
        ));
    }

    #[test]
    fn held_button_keeps_drag_interactive_only_if_started_inside() {
        let rects = [r(8.0, 8.0, 294.0, 38.0)];
        assert!(decide_interactive(&rects, (150.0, 250.0), true, true));
        assert!(!decide_interactive(&rects, (150.0, 250.0), true, false));
        assert!(!decide_interactive(&rects, (150.0, 250.0), false, true));
    }
}
