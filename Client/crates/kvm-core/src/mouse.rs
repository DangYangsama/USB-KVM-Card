//! Absolute pointer state and wheel accumulation within the firmware's coordinate range.

use crate::protocol::{self, button, Payload, COORD_MAX};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub const fn bit(self) -> u8 {
        match self {
            Self::Left => button::LEFT,
            Self::Right => button::RIGHT,
            Self::Middle => button::MIDDLE,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Middle => "Middle",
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
}
