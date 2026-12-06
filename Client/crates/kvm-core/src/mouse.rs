//! Absolute pointer state, relative accumulation and wheel conversion within the HID ranges.

use crate::protocol::{self, button, Payload, COORD_MAX, RELATIVE_MAX, RELATIVE_MIN};

/// Pointer device driven on the controlled side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseMode {
    #[default]
    Absolute,
    Relative,
}

impl MouseMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Absolute => "Absolute",
            Self::Relative => "Relative",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MouseButton {
    pub const fn bit(self) -> u8 {
        match self {
            Self::Left => button::LEFT,
            Self::Right => button::RIGHT,
            Self::Middle => button::MIDDLE,
            Self::Back => button::BACK,
            Self::Forward => button::FORWARD,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Middle => "Middle",
            Self::Back => "Back",
            Self::Forward => "Forward",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PointerPosition {
    pub x: u16,
    pub y: u16,
}

impl PointerPosition {
    pub const ORIGIN: Self = Self { x: 0, y: 0 };

    pub const fn new(x: u16, y: u16) -> Self {
        Self {
            x: clamp_coordinate(x),
            y: clamp_coordinate(y),
        }
    }
}

pub const fn clamp_coordinate(value: u16) -> u16 {
    if value > COORD_MAX {
        COORD_MAX
    } else {
        value
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MouseState {
    buttons: u8,
    position: PointerPosition,
    has_position: bool,
}

impl MouseState {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn buttons(&self) -> u8 {
        self.buttons
    }

    pub const fn position(&self) -> PointerPosition {
        self.position
    }

    /// Releases keep the last known position so the pointer never jumps to the origin.
    pub const fn has_position(&self) -> bool {
        self.has_position
    }

    pub fn set_position(&mut self, x: u16, y: u16) -> bool {
        let next = PointerPosition::new(x, y);
        self.has_position = true;
        if self.position == next {
            return false;
        }
        self.position = next;
        true
    }

    pub fn press(&mut self, mouse_button: MouseButton) -> bool {
        let bit = mouse_button.bit();
        if self.buttons & bit != 0 {
            return false;
        }
        self.buttons |= bit;
        true
    }

    pub fn release(&mut self, mouse_button: MouseButton) -> bool {
        let bit = mouse_button.bit();
        if self.buttons & bit == 0 {
            return false;
        }
        self.buttons &= !bit;
        true
    }

    /// Release every button, keep the last position; true when a report is due.
    pub fn release_all(&mut self) -> bool {
        if self.buttons == 0 {
            return false;
        }
        self.buttons = 0;
        true
    }

    pub fn payload(&self) -> Payload {
        self.payload_with_wheel(0)
    }

    /// Without a position yet, park mid-screen instead of jumping to the top-left corner.
    pub fn release_payload(&self) -> Payload {
        let position = if self.has_position {
            self.position
        } else {
            PointerPosition::new(COORD_MAX / 2, COORD_MAX / 2)
        };
        protocol::neutral_mouse(position.x, position.y)
    }

    pub fn payload_with_wheel(&self, wheel: i8) -> Payload {
        protocol::mouse_report(self.buttons, self.position.x, self.position.y, wheel)
    }
}

pub const MAX_RELATIVE_PACKETS: usize = 8;

/// Keeps sub-pixel motion and splits deltas into legal `-127..=127` steps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RelativeAccumulator {
    remainder_x: f32,
    remainder_y: f32,
}

impl RelativeAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, dx: f32, dy: f32, out: &mut Vec<(i8, i8)>) {
        if dx.is_finite() {
            self.remainder_x += dx;
        }
        if dy.is_finite() {
            self.remainder_y += dy;
        }
        self.remainder_x = self.remainder_x.clamp(-16384.0, 16384.0);
        self.remainder_y = self.remainder_y.clamp(-16384.0, 16384.0);

        for _ in 0..MAX_RELATIVE_PACKETS {
            if self.remainder_x.abs() < 1.0 && self.remainder_y.abs() < 1.0 {
                break;
            }
            let step_x = relative_step(self.remainder_x);
            let step_y = relative_step(self.remainder_y);
            self.remainder_x -= step_x as f32;
            self.remainder_y -= step_y as f32;
            out.push((step_x, step_y));
        }
    }

    pub const fn remainder(&self) -> (f32, f32) {
        (self.remainder_x, self.remainder_y)
    }

    pub fn reset(&mut self) {
        self.remainder_x = 0.0;
        self.remainder_y = 0.0;
    }
}

fn relative_step(value: f32) -> i8 {
    let whole = value
        .trunc()
        .clamp(RELATIVE_MIN as f32, RELATIVE_MAX as f32);
    whole as i8
}

/// Windows sends 120 units per notch; positive scrolls up, and the remainder is kept.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WheelAccumulator {
    remainder: f32,
}
impl WheelAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_steps(&mut self, delta: f32) -> i8 {
        if !delta.is_finite() {
            return 0;
        }
        self.remainder += delta;
        let whole = self.remainder.trunc();
        // HID descriptor range is -127..=127; keep the excess so fast flicks span several reports.
        let step = whole.clamp(-127.0, 127.0);
        self.remainder -= step;
        step as i8
    }

    pub fn push_pixels(&mut self, delta: f32, pixels_per_step: f32) -> i8 {
        if pixels_per_step <= 0.0 {
            return 0;
        }
        self.push_steps(delta / pixels_per_step)
    }

    pub fn reset(&mut self) {
        self.remainder = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_is_clamped_into_the_hid_range() {
        let mut state = MouseState::new();
        state.set_position(65_535, 40_000);
        assert_eq!(state.position(), PointerPosition::new(COORD_MAX, COORD_MAX));
    }

    #[test]
    fn pressing_the_same_button_twice_sends_once() {
        let mut state = MouseState::new();
        assert!(state.press(MouseButton::Left));
        assert!(!state.press(MouseButton::Left));
        assert_eq!(state.buttons(), button::LEFT);
        assert!(state.release(MouseButton::Left));
        assert!(!state.release(MouseButton::Left));
        assert_eq!(state.buttons(), 0);
    }

    #[test]
    fn side_buttons_use_the_extra_hid_bits() {
        let mut state = MouseState::new();
        assert!(state.press(MouseButton::Back));
        assert!(state.press(MouseButton::Forward));
        assert_eq!(state.buttons(), button::BACK | button::FORWARD);
        assert!(state.release(MouseButton::Back));
        assert_eq!(state.buttons(), button::FORWARD);
        assert_eq!(state.payload().byte(2), button::FORWARD);
    }

    #[test]
    fn release_all_keeps_the_last_position() {
        let mut state = MouseState::new();
        state.set_position(1000, 2000);
        state.press(MouseButton::Right);
        assert!(state.release_all());
        assert_eq!(state.buttons(), 0);
        assert_eq!(state.position(), PointerPosition::new(1000, 2000));
        assert!(!state.release_all());
    }

    #[test]
    fn wheel_steps_accumulate_fractional_deltas() {
        let mut wheel = WheelAccumulator::new();
        assert_eq!(wheel.push_steps(0.4), 0);
        assert_eq!(wheel.push_steps(0.4), 0);
        assert_eq!(wheel.push_steps(0.4), 1);
        // 0.2 steps are still pending, so a full negative step nets out below 1.
        assert_eq!(wheel.push_steps(-1.0), 0);
        assert_eq!(wheel.push_steps(-0.3), -1);
    }

    #[test]
    fn wheel_pixels_convert_with_the_given_scale() {
        let mut wheel = WheelAccumulator::new();
        assert_eq!(wheel.push_pixels(-120.0, 120.0), -1);
        assert_eq!(wheel.push_pixels(240.0, 120.0), 2);
    }

    #[test]
    fn wheel_never_loses_accumulated_direction_change() {
        let mut wheel = WheelAccumulator::new();
        assert_eq!(wheel.push_steps(0.9), 0);
        assert_eq!(wheel.push_steps(-1.0), 0);
        assert_eq!(wheel.push_steps(0.2), 0);
        assert_eq!(wheel.push_steps(0.0), 0);
    }

    #[test]
    fn wheel_report_encodes_negative_steps_as_twos_complement() {
        let state = MouseState::new();
        assert_eq!(state.payload_with_wheel(-1).byte(7), 0xFF);
        assert_eq!(state.payload_with_wheel(1).byte(7), 0x01);
    }

    #[test]
    fn wheel_steps_never_leave_the_descriptor_range() {
        // HID parsers treat -128 as Null, so clamp to the declared -127..=127 range.
        let mut wheel = WheelAccumulator::new();
        assert_eq!(wheel.push_steps(1000.0), 127);
        assert_eq!(wheel.push_steps(0.0), 127);
        assert_eq!(wheel.push_steps(0.0), 127);
        assert_eq!(wheel.push_steps(0.0), 127);
        assert_eq!(wheel.push_steps(0.0), 127);
        assert_eq!(wheel.push_steps(0.0), 127);
        assert_eq!(wheel.push_steps(0.0), 127);
        assert_eq!(wheel.push_steps(0.0), 111);
        assert_eq!(wheel.push_steps(0.0), 0);

        let mut wheel = WheelAccumulator::new();
        assert_eq!(wheel.push_steps(-1000.0), -127);
        for _ in 0..6 {
            assert_eq!(wheel.push_steps(0.0), -127);
        }
        assert_eq!(wheel.push_steps(0.0), -111);
        assert_eq!(wheel.push_steps(0.0), 0);
    }

    #[test]
    fn release_payload_never_jumps_to_the_origin() {
        let state = MouseState::new();
        assert_eq!(
            state.release_payload(),
            protocol::neutral_mouse(COORD_MAX / 2, COORD_MAX / 2)
        );

        let mut state = MouseState::new();
        state.set_position(1000, 2000);
        state.press(MouseButton::Left);
        assert!(state.release_all());
        assert_eq!(state.release_payload(), protocol::neutral_mouse(1000, 2000));
        assert_eq!(state.release_payload().byte(2), 0);
    }

    #[test]
    fn relative_steps_accumulate_subpixel_motion() {
        let mut accumulator = RelativeAccumulator::new();
        let mut out = Vec::new();
        accumulator.push(0.4, -0.4, &mut out);
        accumulator.push(0.4, -0.4, &mut out);
        assert!(out.is_empty(), "two half steps must not move yet: {out:?}");
        accumulator.push(0.4, -0.4, &mut out);
        assert_eq!(out, vec![(1, -1)]);
        let (x, y) = accumulator.remainder();
        assert!((x - 0.2).abs() < 1e-4, "x={x}");
        assert!((y + 0.2).abs() < 1e-4, "y={y}");
    }

    #[test]
    fn relative_steps_cancel_in_both_directions_without_drift() {
        let mut accumulator = RelativeAccumulator::new();
        let mut out = Vec::new();
        accumulator.push(0.9, 0.9, &mut out);
        accumulator.push(-1.0, -1.0, &mut out);
        assert!(out.is_empty());
        accumulator.push(0.2, 0.2, &mut out);
        assert!(out.is_empty(), "0.1 is still below one step: {out:?}");
        accumulator.push(0.95, 0.95, &mut out);
        assert_eq!(out, vec![(1, 1)]);
    }

    #[test]
    fn a_fast_flick_is_split_into_saturated_steps() {
        let mut accumulator = RelativeAccumulator::new();
        let mut out = Vec::new();
        accumulator.push(300.0, -300.0, &mut out);
        assert_eq!(out, vec![(127, -127), (127, -127), (46, -46)]);
    }

    #[test]
    fn relative_steps_never_emit_the_hid_null_value() {
        let mut accumulator = RelativeAccumulator::new();
        let mut out = Vec::new();
        accumulator.push(-5000.0, 5000.0, &mut out);
        assert_eq!(out.len(), MAX_RELATIVE_PACKETS);
        for (dx, dy) in out {
            assert!(
                (RELATIVE_MIN..=RELATIVE_MAX).contains(&(dx as i16)),
                "dx={dx}"
            );
            assert!(
                (RELATIVE_MIN..=RELATIVE_MAX).contains(&(dy as i16)),
                "dy={dy}"
            );
            assert_ne!(dx, i8::MIN);
            assert_ne!(dy, i8::MIN);
        }
    }

    #[test]
    fn slow_motion_is_carried_to_the_next_frame() {
        let mut accumulator = RelativeAccumulator::new();
        let mut first = Vec::new();
        accumulator.push(7.5, 0.0, &mut first);
        assert_eq!(first, vec![(7, 0)]);
        let mut second = Vec::new();
        accumulator.push(0.0, 0.0, &mut second);
        assert!(second.is_empty(), "0.5 is not a whole step yet: {second:?}");
        accumulator.push(0.5, 0.0, &mut second);
        assert_eq!(second, vec![(1, 0)]);
    }

    #[test]
    fn a_burst_is_capped_per_frame_and_keeps_the_rest() {
        let mut accumulator = RelativeAccumulator::new();
        let mut out = Vec::new();
        accumulator.push(2000.0, 0.0, &mut out);
        assert_eq!(out.len(), MAX_RELATIVE_PACKETS);
        let moved: i32 = out.iter().map(|(dx, _)| *dx as i32).sum();
        assert_eq!(moved, 127 * MAX_RELATIVE_PACKETS as i32);

        let mut next = Vec::new();
        accumulator.push(0.0, 0.0, &mut next);
        let rest: i32 = next.iter().map(|(dx, _)| *dx as i32).sum();
        assert_eq!(rest, 2000 - moved);
    }

    #[test]
    fn non_finite_relative_input_is_ignored() {
        let mut accumulator = RelativeAccumulator::new();
        let mut out = Vec::new();
        accumulator.push(f32::NAN, f32::INFINITY, &mut out);
        assert!(out.is_empty());
        assert_eq!(accumulator.remainder(), (0.0, 0.0));
    }

    #[test]
    fn reset_drops_pending_relative_motion() {
        let mut accumulator = RelativeAccumulator::new();
        let mut out = Vec::new();
        accumulator.push(0.9, 0.9, &mut out);
        accumulator.reset();
        accumulator.push(0.9, 0.9, &mut out);
        assert!(out.is_empty());
    }
}
