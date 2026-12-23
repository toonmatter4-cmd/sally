//! scrcpy v5.2 control message encoder (verified from `ControlMessage.java` &
//! `ControlMessageReader.java` at tag `v5.2`).
//!
//! `TYPE_INJECT_SCROLL_EVENT` (3) is 21 bytes, big-endian:
//! - `[0]`      `u8`  type (`3`)
//! - `[1..5]`   `i32` x position
//! - `[5..9]`   `i32` y position
//! - `[9..11]`  `u16` screen width
//! - `[11..13]` `u16` screen height
//! - `[13..15]` `i16` hScroll (fixed-point mapping `[-16, 16]` -> `[-32768, 32767]`)
//! - `[15..17]` `i16` vScroll (fixed-point mapping `[-16, 16]` -> `[-32768, 32767]`)
//! - `[17..21]` `i32` buttons (`0`)

pub const TYPE_INJECT_SCROLL_EVENT: u8 = 3;
pub const SCROLL_EVENT_LEN: usize = 21;
pub const SCROLL_BLOCKED_MSG: &str = "Scroll blocked by the phone";

/// Converts a scroll delta in `[-16.0, 16.0]` to scrcpy's 16-bit signed fixed point.
pub fn float_to_scroll_i16(value: f32) -> i16 {
    let norm = (value / 16.0).clamp(-1.0, 1.0);
    if norm <= -1.0 {
        i16::MIN
    } else if norm >= 1.0 {
        i16::MAX
    } else {
        (norm * 32_767.0).round() as i16
    }
}

/// Encodes a scroll event centered on `(screen_w, screen_h)`.
/// Positive `v_scroll` scrolls up; negative scrolls down.
pub fn encode_scroll_event(
    screen_w: u16,
    screen_h: u16,
    h_scroll: f32,
    v_scroll: f32,
) -> [u8; SCROLL_EVENT_LEN] {
    let mut out = [0u8; SCROLL_EVENT_LEN];
    let cx = i32::from(screen_w / 2);
    let cy = i32::from(screen_h / 2);
    out[0] = TYPE_INJECT_SCROLL_EVENT;
    out[1..5].copy_from_slice(&cx.to_be_bytes());
    out[5..9].copy_from_slice(&cy.to_be_bytes());
    out[9..11].copy_from_slice(&screen_w.to_be_bytes());
    out[11..13].copy_from_slice(&screen_h.to_be_bytes());
    out[13..15].copy_from_slice(&float_to_scroll_i16(h_scroll).to_be_bytes());
    out[15..17].copy_from_slice(&float_to_scroll_i16(v_scroll).to_be_bytes());
    out[17..21].copy_from_slice(&0i32.to_be_bytes());
    out
}

/// Computes the vertical scroll amount for a button/hotkey press.
/// `direction`: `+1.0` for up, `-1.0` for down.
pub fn button_scroll_amount(step: &str, speed_percent: u32, reverse: bool, direction: f32) -> f32 {
    let base = match step {
        "medium" => 3.5,
        "half" => 7.0,
        _ => 1.5, // "small" default
    };
    let speed = (speed_percent.clamp(10, 100) as f32) / 40.0;
    let sign = if reverse { -1.0 } else { 1.0 };
    (base * speed * direction * sign).clamp(-16.0, 16.0)
}

/// Computes the vertical scroll amount for a wheel/drag tick normalized to roughly `[-1, 1]`.
pub fn analog_scroll_amount(delta: f32, speed_percent: u32, reverse: bool) -> f32 {
    let speed = (speed_percent.clamp(10, 100) as f32) / 40.0;
    let sign = if reverse { -1.0 } else { 1.0 };
    (delta * 1.2 * speed * sign).clamp(-16.0, 16.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_21_byte_scroll_event_centered_on_screen() {
        let msg = encode_scroll_event(720, 1600, 0.0, 2.0);
        assert_eq!(msg.len(), SCROLL_EVENT_LEN);
        assert_eq!(msg[0], 3);
        assert_eq!(i32::from_be_bytes([msg[1], msg[2], msg[3], msg[4]]), 360);
        assert_eq!(i32::from_be_bytes([msg[5], msg[6], msg[7], msg[8]]), 800);
        assert_eq!(u16::from_be_bytes([msg[9], msg[10]]), 720);
        assert_eq!(u16::from_be_bytes([msg[11], msg[12]]), 1600);
        assert_eq!(i16::from_be_bytes([msg[13], msg[14]]), 0);
        let v_raw = i16::from_be_bytes([msg[15], msg[16]]);
        assert!(v_raw > 0);
        assert_eq!(i32::from_be_bytes([msg[17], msg[18], msg[19], msg[20]]), 0);
    }

    #[test]
    fn scroll_math_respects_step_speed_and_reverse() {
        let s_up = button_scroll_amount("small", 40, false, 1.0);
        let m_up = button_scroll_amount("medium", 40, false, 1.0);
        let h_up = button_scroll_amount("half", 40, false, 1.0);
        assert!(s_up > 0.0 && m_up > s_up && h_up > m_up);

        let rev = button_scroll_amount("small", 40, true, 1.0);
        assert!((rev + s_up).abs() < 0.001);

        let fast = button_scroll_amount("small", 100, false, 1.0);
        assert!(fast > s_up);

        let clamped = analog_scroll_amount(100.0, 100, false);
        assert_eq!(clamped, 16.0);
    }
}
