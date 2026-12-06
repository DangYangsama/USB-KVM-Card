//! 8 modifier bits + 6 key slots; a full report rejects a new key instead of evicting one.

use crate::keymap::PhysicalKey;
use crate::protocol::{self, Payload};

pub const KEY_SLOT_COUNT: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOutcome {
    /// A new report has to be sent.
    Changed,
    AlreadyHeld,
    RejectedFull,
    NotHeld,
}

impl KeyOutcome {
    pub const fn payload_changed(self) -> bool {
        matches!(self, Self::Changed)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyboardState {
    modifiers: u8,
    held: Vec<u8>,
}

impl KeyboardState {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn modifiers(&self) -> u8 {
        self.modifiers
    }

    /// Held usages in press order, which is also report slot order.
    pub fn held_usages(&self) -> &[u8] {
        &self.held
    }

    pub fn is_neutral(&self) -> bool {
        self.modifiers == 0 && self.held.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.held.len() >= KEY_SLOT_COUNT
    }

    pub fn slots(&self) -> [u8; KEY_SLOT_COUNT] {
        let mut slots = [0u8; KEY_SLOT_COUNT];
        let count = self.held.len().min(KEY_SLOT_COUNT);
        slots[..count].copy_from_slice(&self.held[..count]);
        slots
    }

    pub fn payload(&self) -> Payload {
        protocol::keyboard_report(self.modifiers, self.slots())
    }

    pub fn is_pressed(&self, key: PhysicalKey) -> bool {
        match key.modifier_bit() {
            Some(bit) => self.modifiers & bit != 0,
            None => self.held.contains(&key.hid_usage()),
        }
    }

    pub fn press(&mut self, key: PhysicalKey) -> KeyOutcome {
        if let Some(bit) = key.modifier_bit() {
            if self.modifiers & bit != 0 {
                return KeyOutcome::AlreadyHeld;
            }
            self.modifiers |= bit;
            return KeyOutcome::Changed;
        }
        let usage = key.hid_usage();
        if self.held.contains(&usage) {
            return KeyOutcome::AlreadyHeld;
        }
        if self.is_full() {
            return KeyOutcome::RejectedFull;
        }
        self.held.push(usage);
        KeyOutcome::Changed
    }

    pub fn release(&mut self, key: PhysicalKey) -> KeyOutcome {
        if let Some(bit) = key.modifier_bit() {
            if self.modifiers & bit == 0 {
                return KeyOutcome::NotHeld;
            }
            self.modifiers &= !bit;
            return KeyOutcome::Changed;
        }
        let usage = key.hid_usage();
        match self.held.iter().position(|held| *held == usage) {
            Some(index) => {
                self.held.remove(index);
                KeyOutcome::Changed
            }
            None => KeyOutcome::NotHeld,
        }
    }

    /// Clear all keys; true when a release report still has to be sent.
    pub fn release_all(&mut self) -> bool {
        let changed = !self.is_neutral();
        self.modifiers = 0;
        self.held.clear();
        changed
    }

    /// Replace modifiers, keep key slots; true when a report must be sent.
    pub fn set_modifiers(&mut self, modifiers: u8) -> bool {
        let next = modifiers & protocol::modifier::ALL;
        if next == self.modifiers {
            return false;
        }
        self.modifiers = next;
        true
    }

    /// Full snapshot for platforms that report state instead of events.
    pub fn set(&mut self, modifiers: u8, usages: &[u8]) -> bool {
        let before = (self.modifiers, self.slots());
        self.modifiers = modifiers & protocol::modifier::ALL;
        self.held.clear();
        for usage in usages.iter().copied() {
            if usage != 0 && !self.held.contains(&usage) && self.held.len() < KEY_SLOT_COUNT {
                self.held.push(usage);
            }
        }
        before != (self.modifiers, self.slots())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::modifier;

    fn usages(state: &KeyboardState) -> &[u8] {
        state.held_usages()
    }

    #[test]
    fn plain_key_press_and_release_change_the_payload_once() {
        let mut state = KeyboardState::new();
        assert_eq!(state.press(PhysicalKey::A), KeyOutcome::Changed);
        assert_eq!(usages(&state), &[0x04]);
        assert_eq!(state.press(PhysicalKey::A), KeyOutcome::AlreadyHeld);
        assert_eq!(state.release(PhysicalKey::A), KeyOutcome::Changed);
        assert!(state.is_neutral());
        assert_eq!(state.release(PhysicalKey::A), KeyOutcome::NotHeld);
    }

    #[test]
    fn modifiers_do_not_occupy_key_slots() {
        let mut state = KeyboardState::new();
        for key in [
            PhysicalKey::ControlLeft,
            PhysicalKey::ShiftLeft,
            PhysicalKey::AltLeft,
            PhysicalKey::MetaLeft,
        ] {
            assert_eq!(state.press(key), KeyOutcome::Changed);
        }
        assert_eq!(usages(&state).len(), 0);
        assert_eq!(
            state.modifiers(),
            modifier::LEFT_CTRL | modifier::LEFT_SHIFT | modifier::LEFT_ALT | modifier::LEFT_GUI
        );
        assert_eq!(state.payload().byte(2), state.modifiers());
    }

    #[test]
    fn left_and_right_modifiers_are_independent() {
        let mut state = KeyboardState::new();
        state.press(PhysicalKey::ControlLeft);
        state.press(PhysicalKey::ControlRight);
        assert_eq!(
            state.modifiers(),
            modifier::LEFT_CTRL | modifier::RIGHT_CTRL
        );
        assert!(state.is_pressed(PhysicalKey::ControlLeft));
        assert!(state.is_pressed(PhysicalKey::ControlRight));
        state.release(PhysicalKey::ControlLeft);
        assert_eq!(state.modifiers(), modifier::RIGHT_CTRL);
    }

    #[test]
    fn seventh_key_is_rejected_and_held_keys_stay() {
        let mut state = KeyboardState::new();
        let keys = [
            PhysicalKey::A,
            PhysicalKey::B,
            PhysicalKey::C,
            PhysicalKey::D,
            PhysicalKey::E,
            PhysicalKey::F,
        ];
        for key in keys {
            assert_eq!(state.press(key), KeyOutcome::Changed);
        }
        assert!(state.is_full());
        assert_eq!(state.press(PhysicalKey::G), KeyOutcome::RejectedFull);
        assert_eq!(usages(&state), &[0x04, 0x05, 0x06, 0x07, 0x08, 0x09]);
    }

    #[test]
    fn releasing_one_slot_makes_room_again() {
        let mut state = KeyboardState::new();
        for key in [
            PhysicalKey::A,
            PhysicalKey::B,
            PhysicalKey::C,
            PhysicalKey::D,
            PhysicalKey::E,
            PhysicalKey::F,
        ] {
            state.press(key);
        }
        state.release(PhysicalKey::C);
        assert_eq!(state.press(PhysicalKey::G), KeyOutcome::Changed);
        assert_eq!(usages(&state), &[0x04, 0x05, 0x07, 0x08, 0x09, 0x0A]);
    }

    #[test]
    fn release_all_reports_whether_anything_changed() {
        let mut state = KeyboardState::new();
        assert!(!state.release_all());
        state.press(PhysicalKey::ControlLeft);
        state.press(PhysicalKey::A);
        assert!(state.release_all());
        assert!(state.is_neutral());
        assert_eq!(state.payload(), crate::protocol::neutral_keyboard());
    }

    #[test]
    fn slots_are_zero_padded() {
        let mut state = KeyboardState::new();
        state.press(PhysicalKey::Z);
        assert_eq!(state.slots(), [0x1D, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn snapshot_replacement_detects_real_changes() {
        let mut state = KeyboardState::new();
        assert!(state.set(modifier::LEFT_CTRL, &[0x04]));
        assert!(!state.set(modifier::LEFT_CTRL, &[0x04]));
        assert!(state.set(0, &[]));
        assert!(state.is_neutral());
    }

    #[test]
    fn modifiers_can_be_replaced_without_dropping_held_keys() {
        let mut state = KeyboardState::new();
        state.press(PhysicalKey::A);
        assert!(state.set_modifiers(modifier::LEFT_SHIFT | modifier::LEFT_CTRL));
        assert_eq!(usages(&state), &[0x04]);
        assert!(!state.set_modifiers(modifier::LEFT_SHIFT | modifier::LEFT_CTRL));
        assert!(state.set_modifiers(0));
        assert_eq!(usages(&state), &[0x04]);
    }
}
