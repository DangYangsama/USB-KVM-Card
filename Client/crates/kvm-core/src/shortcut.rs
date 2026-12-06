//! Chords are a validated modifier bitmap plus HID usages, encoded as the canonical payload.

use serde::{Deserialize, Serialize};

use crate::keymap::PhysicalKey;
use crate::protocol::{self, modifier, Payload};

pub const MAX_CHORD_KEYS: usize = 6;
pub const MAX_NAME_LEN: usize = 48;
/// Highest ordinary usage; `0xE0..=0xE7` are the modifier usages.
pub const MAX_ORDINARY_USAGE: u8 = 0xDF;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chord {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub modifiers: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<u8>,
}

const fn is_zero(value: &u8) -> bool {
    *value == 0
}

impl Chord {
    pub fn new(modifiers: u8, keys: impl IntoIterator<Item = u8>) -> Self {
        let mut chord = Self {
            modifiers: modifiers & modifier::ALL,
            keys: keys
                .into_iter()
                .filter(|usage| *usage != 0)
                .take(MAX_CHORD_KEYS)
                .collect(),
        };
        chord.canonicalise();
        chord
    }

    pub fn from_keys(keys: impl IntoIterator<Item = PhysicalKey>) -> Self {
        let mut modifiers = 0u8;
        let mut usages = Vec::new();
        for key in keys {
            match key.modifier_bit() {
                Some(bit) => modifiers |= bit,
                None => usages.push(key.hid_usage()),
            }
        }
        Self::new(modifiers, usages)
    }

    /// Fold modifier usages into the bitmap and drop duplicates, keeping first-occurrence order.
    pub fn canonicalise(&mut self) {
        let mut keys = Vec::with_capacity(self.keys.len());
        for usage in self.keys.iter().copied() {
            if (0xE0..=0xE7).contains(&usage) {
                self.modifiers |= 1 << (usage - 0xE0);
                continue;
            }
            if usage != 0 && !keys.contains(&usage) {
                keys.push(usage);
            }
        }
        keys.truncate(MAX_CHORD_KEYS);
        self.keys = keys;
        self.modifiers &= modifier::ALL;
    }

    pub fn is_empty(&self) -> bool {
        self.modifiers == 0 && self.keys.is_empty()
    }

    pub fn payload(&self) -> Payload {
        let mut slots = [0u8; MAX_CHORD_KEYS];
        let count = self.keys.len().min(MAX_CHORD_KEYS);
        slots[..count].copy_from_slice(&self.keys[..count]);
        protocol::keyboard_report(self.modifiers, slots)
    }

    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (bit, name) in [
            (modifier::LEFT_CTRL | modifier::RIGHT_CTRL, "Ctrl"),
            (modifier::LEFT_SHIFT | modifier::RIGHT_SHIFT, "Shift"),
            (modifier::LEFT_ALT | modifier::RIGHT_ALT, "Alt"),
            (modifier::LEFT_GUI | modifier::RIGHT_GUI, "Meta"),
        ] {
            if self.modifiers & bit != 0 {
                parts.push(name.to_string());
            }
        }
        for usage in &self.keys {
            parts.push(
                PhysicalKey::from_hid_usage(*usage)
                    .map(|key| key.label().to_string())
                    .unwrap_or_else(|| format!("0x{usage:02X}")),
            );
        }
        if parts.is_empty() {
            "Empty".to_string()
        } else {
            parts.join("+")
        }
    }

    pub fn validate(&self) -> Result<(), ChordError> {
        if self.keys.len() > MAX_CHORD_KEYS {
            return Err(ChordError::TooManyKeys(self.keys.len()));
        }
        for usage in &self.keys {
            if *usage == 0 || *usage >= 0xE0 {
                return Err(ChordError::InvalidUsage(*usage));
            }
        }
        Ok(())
    }

    /// Legacy six-byte HID array, e.g. `[1, 0, 5, 0, 76, 0]` for Ctrl+Alt+Del.
    pub fn from_legacy_report(bytes: &[u8]) -> Result<Self, ChordError> {
        if bytes.len() < 4 {
            return Err(ChordError::LegacyTooShort(bytes.len()));
        }
        if bytes[0] != protocol::command::KEYBOARD {
            return Err(ChordError::LegacyNotKeyboard(bytes[0]));
        }
        let modifiers = bytes[2];
        let keys = bytes[4.min(bytes.len())..]
            .iter()
            .copied()
            .filter(|usage| *usage != 0);
        let chord = Self::new(modifiers, keys);
        chord.validate()?;
        Ok(chord)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChordError {
    #[error("chord uses {0} keys, the limit is {MAX_CHORD_KEYS}")]
    TooManyKeys(usize),
    #[error("HID usage {0:#04X} cannot be used as an ordinary chord key")]
    InvalidUsage(u8),
    #[error("legacy chord report has only {0} bytes")]
    LegacyTooShort(usize),
    #[error("legacy chord report does not start with the keyboard command (found {0:#04X})")]
    LegacyNotKeyboard(u8),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(default)]
    pub chord: Chord,
}

impl Preset {
    pub fn new(name: impl Into<String>, chord: Chord) -> Self {
        Self {
            name: name.into(),
            chord,
        }
    }

    pub fn validate(&self) -> Result<(), PresetError> {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            return Err(PresetError::EmptyName);
        }
        if trimmed.chars().count() > MAX_NAME_LEN {
            return Err(PresetError::NameTooLong(trimmed.chars().count()));
        }
        self.chord.validate().map_err(PresetError::Chord)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PresetError {
    #[error("preset name must not be empty")]
    EmptyName,
    #[error("preset name is longer than {MAX_NAME_LEN} characters")]
    NameTooLong(usize),
    #[error("{0}")]
    Chord(#[from] ChordError),
}

pub fn default_presets() -> Vec<Preset> {
    vec![
        Preset::new(
            "Ctrl+Alt+Del",
            Chord::new(modifier::LEFT_CTRL | modifier::LEFT_ALT, [0x4C]),
        ),
        Preset::new("Alt+Tab", Chord::new(modifier::LEFT_ALT, [0x2B])),
        Preset::new(
            "Ctrl+Shift+Esc",
            Chord::new(modifier::LEFT_CTRL | modifier::LEFT_SHIFT, [0x29]),
        ),
        Preset::new("Alt+F4", Chord::new(modifier::LEFT_ALT, [0x3D])),
        Preset::new("Meta+E", Chord::new(modifier::LEFT_GUI, [0x08])),
        Preset::new("Meta+R", Chord::new(modifier::LEFT_GUI, [0x15])),
        Preset::new("Meta+PrtSc", Chord::new(modifier::LEFT_GUI, [0x46])),
        Preset::new("Meta+Break", Chord::new(modifier::LEFT_GUI, [0x48])),
        Preset::new("Shift+F10", Chord::new(modifier::LEFT_SHIFT, [0x43])),
        Preset::new("Alt+Space", Chord::new(modifier::LEFT_ALT, [0x2C])),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_alt_del_matches_the_golden_report() {
        let chord = Chord::new(modifier::LEFT_CTRL | modifier::LEFT_ALT, [0x4C]);
        assert_eq!(chord.payload().to_string(), "01 00 05 00 4C 00 00 00 00 00");
        assert_eq!(chord.label(), "Ctrl+Alt+Del");
    }

    #[test]
    fn legacy_reports_round_trip() {
        // Straight from Data/config.yaml.
        let legacy: [(u8, [u8; 6]); 10] = [
            (0, [1, 0, 5, 0, 76, 0]),
            (1, [1, 0, 4, 0, 43, 0]),
            (2, [1, 0, 3, 0, 41, 0]),
            (3, [1, 0, 4, 0, 61, 0]),
            (4, [1, 0, 8, 0, 8, 0]),
            (5, [1, 0, 8, 0, 21, 0]),
            (6, [1, 0, 8, 0, 70, 0]),
            (7, [1, 0, 8, 0, 72, 0]),
            (8, [1, 0, 2, 0, 67, 0]),
            (9, [1, 0, 4, 0, 44, 0]),
        ];
        let defaults = default_presets();
        for (index, bytes) in legacy {
            let chord = Chord::from_legacy_report(&bytes).expect("chord");
            assert_eq!(chord, defaults[index as usize].chord);
            assert_eq!(chord.payload().byte(0), 1);
        }
        assert_eq!(defaults[0].chord.label(), "Ctrl+Alt+Del");
        assert_eq!(defaults[1].chord.label(), "Alt+Tab");
    }

    #[test]
    fn legacy_report_must_be_a_keyboard_report() {
        assert_eq!(
            Chord::from_legacy_report(&[2, 0, 0, 0, 0, 0]),
            Err(ChordError::LegacyNotKeyboard(2))
        );
    }

    #[test]
    fn modifier_usages_are_moved_out_of_the_key_list() {
        let mut chord = Chord {
            modifiers: 0,
            keys: vec![0xE0, 0xE1, 0x04],
        };
        chord.canonicalise();
        assert_eq!(chord.modifiers, modifier::LEFT_CTRL | modifier::LEFT_SHIFT);
        assert_eq!(chord.keys, vec![0x04]);
    }

    #[test]
    fn duplicate_keys_collapse() {
        let chord = Chord::new(0, [0x04, 0x04, 0x05, 0, 0x05]);
        assert_eq!(chord.keys, vec![0x04, 0x05]);
    }

    #[test]
    fn too_many_keys_are_truncated_and_validation_explains_the_limit() {
        let chord = Chord::new(0, [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(chord.keys.len(), MAX_CHORD_KEYS);
        let mut broken = chord.clone();
        broken.keys.push(0x08);
        assert_eq!(broken.validate(), Err(ChordError::TooManyKeys(7)));
    }

    #[test]
    fn invalid_usage_is_rejected() {
        let chord = Chord {
            keys: vec![0xF0],
            ..Chord::default()
        };
        assert_eq!(chord.validate(), Err(ChordError::InvalidUsage(0xF0)));
    }

    #[test]
    fn label_lists_every_part() {
        let chord = Chord::new(modifier::LEFT_CTRL | modifier::LEFT_SHIFT, [0x29, 0x04]);
        assert_eq!(chord.label(), "Ctrl+Shift+Esc+A");
    }

    #[test]
    fn empty_chord_has_a_label() {
        assert_eq!(Chord::default().label(), "Empty");
        assert!(Chord::default().is_empty());
    }

    #[test]
    fn preset_validation_checks_the_name() {
        let mut preset = Preset::new("  ", Chord::default());
        assert_eq!(preset.validate(), Err(PresetError::EmptyName));
        preset.name = "x".repeat(MAX_NAME_LEN + 1);
        assert!(matches!(
            preset.validate(),
            Err(PresetError::NameTooLong(_))
        ));
    }

    #[test]
    fn physical_keys_build_a_chord() {
        let chord = Chord::from_keys([
            PhysicalKey::ControlLeft,
            PhysicalKey::AltLeft,
            PhysicalKey::Delete,
        ]);
        assert_eq!(chord.modifiers, modifier::LEFT_CTRL | modifier::LEFT_ALT);
        assert_eq!(chord.keys, vec![0x4C]);
    }
}
