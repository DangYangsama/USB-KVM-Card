//! `egui` input to the shared physical key model; snapshots only adopt held modifiers or local edits.

use egui::Key;
use kvm_core::protocol::modifier;
use kvm_core::PhysicalKey;

/// Map an `egui` logical key to the shared physical key; shifted chars map to their unshifted key.
pub fn physical_key(key: Key) -> Option<PhysicalKey> {
    use PhysicalKey as P;
    Some(match key {
        Key::A => P::A,
        Key::B => P::B,
        Key::C => P::C,
        Key::D => P::D,
        Key::E => P::E,
        Key::F => P::F,
        Key::G => P::G,
        Key::H => P::H,
        Key::I => P::I,
        Key::J => P::J,
        Key::K => P::K,
        Key::L => P::L,
        Key::M => P::M,
        Key::N => P::N,
        Key::O => P::O,
        Key::P => P::P,
        Key::Q => P::Q,
        Key::R => P::R,
        Key::S => P::S,
        Key::T => P::T,
        Key::U => P::U,
        Key::V => P::V,
        Key::W => P::W,
        Key::X => P::X,
        Key::Y => P::Y,
        Key::Z => P::Z,
        Key::Num0 => P::Digit0,
        Key::Num1 => P::Digit1,
        Key::Num2 => P::Digit2,
        Key::Num3 => P::Digit3,
        Key::Num4 => P::Digit4,
        Key::Num5 => P::Digit5,
        Key::Num6 => P::Digit6,
        Key::Num7 => P::Digit7,
        Key::Num8 => P::Digit8,
        Key::Num9 => P::Digit9,
        Key::Escape => P::Escape,
        Key::Tab => P::Tab,
        Key::Backspace => P::Backspace,
        Key::Enter => P::Enter,
        Key::Space => P::Space,
        Key::Insert => P::Insert,
        Key::Delete => P::Delete,
        Key::Home => P::Home,
        Key::End => P::End,
        Key::PageUp => P::PageUp,
        Key::PageDown => P::PageDown,
        Key::ArrowLeft => P::ArrowLeft,
        Key::ArrowRight => P::ArrowRight,
        Key::ArrowUp => P::ArrowUp,
        Key::ArrowDown => P::ArrowDown,
        Key::Minus => P::Minus,
        // `egui-winit` maps Equal to `Equals` and NumpadAdd to `Plus`.
        Key::Plus => P::NumpadAdd,
        Key::Equals => P::Equal,
        Key::OpenBracket => P::OpenBracket,
        Key::CloseBracket => P::CloseBracket,
        Key::Backslash => P::Backslash,
        Key::IntlBackslash => P::IntlBackslash,
        Key::Semicolon => P::Semicolon,
        Key::Quote => P::Quote,
        Key::Backtick => P::Backtick,
        Key::Comma => P::Comma,
        Key::Period => P::Period,
        Key::Slash => P::Slash,
        Key::PrintScreen => P::PrintScreen,
        Key::ScrollLock => P::ScrollLock,
        Key::Pause => P::Pause,
        Key::CapsLock => P::CapsLock,
        Key::NumLock => P::NumLock,
        Key::Menu => P::ContextMenu,
        // Physical modifier keys: keep the side so Right Ctrl, AltGr and Right Shift survive.
        Key::ShiftLeft => P::ShiftLeft,
        Key::ShiftRight => P::ShiftRight,
        Key::ControlLeft => P::ControlLeft,
        Key::ControlRight => P::ControlRight,
        Key::AltLeft => P::AltLeft,
        Key::AltRight => P::AltRight,
        Key::SuperLeft => P::MetaLeft,
        Key::SuperRight => P::MetaRight,
        Key::F1 => P::F1,
        Key::F2 => P::F2,
        Key::F3 => P::F3,
        Key::F4 => P::F4,
        Key::F5 => P::F5,
        Key::F6 => P::F6,
        Key::F7 => P::F7,
        Key::F8 => P::F8,
        Key::F9 => P::F9,
        Key::F10 => P::F10,
        Key::F11 => P::F11,
        Key::F12 => P::F12,
        Key::F13 => P::F13,
        Key::F14 => P::F14,
        Key::F15 => P::F15,
        Key::F16 => P::F16,
        Key::F17 => P::F17,
        Key::F18 => P::F18,
        Key::F19 => P::F19,
        Key::F20 => P::F20,
        Key::F21 => P::F21,
        Key::F22 => P::F22,
        Key::F23 => P::F23,
        Key::F24 => P::F24,
        // No physical key produces these, or they are not forwarded.
        _ => return None,
    })
}

/// Modifier bits from an `egui` snapshot; only `mac_cmd` sets GUI, since `command` aliases `ctrl` on Windows.
pub fn modifier_mask(modifiers: &egui::Modifiers) -> u8 {
    let mut mask = 0;
    if modifiers.ctrl {
        mask |= modifier::LEFT_CTRL;
    }
    if modifiers.shift {
        mask |= modifier::LEFT_SHIFT;
    }
    if modifiers.alt {
        mask |= modifier::LEFT_ALT;
    }
    if modifiers.mac_cmd {
        mask |= modifier::LEFT_GUI;
    }
    mask
}

/// Local clipboard action; eframe's own Ctrl+X/C/V is disabled so the keys also reach the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalClipboardAction {
    Copy,
    Cut,
    Paste,
}

/// Uses `command` on purpose: local editing wants the platform primary shortcut modifier.
pub fn local_clipboard_action(
    key: Key,
    modifiers: &egui::Modifiers,
) -> Option<LocalClipboardAction> {
    if !modifiers.command {
        return None;
    }
    match key {
        Key::C => Some(LocalClipboardAction::Copy),
        Key::X => Some(LocalClipboardAction::Cut),
        Key::V => Some(LocalClipboardAction::Paste),
        _ => None,
    }
}

/// Side-agnostic modifier families, as `(left bit, right bit)`.
pub const MODIFIER_FAMILIES: [(u8, u8); 4] = [
    (modifier::LEFT_CTRL, modifier::RIGHT_CTRL),
    (modifier::LEFT_SHIFT, modifier::RIGHT_SHIFT),
    (modifier::LEFT_ALT, modifier::RIGHT_ALT),
    (modifier::LEFT_GUI, modifier::RIGHT_GUI),
];

pub fn modifier_family(bit: u8) -> u8 {
    for (left, right) in MODIFIER_FAMILIES {
        if bit & (left | right) != 0 {
            return left | right;
        }
    }
    0
}

/// A family with a key down (or an event this frame) keeps its side; others take the snapshot's left bit.
pub fn reconcile_modifiers(physical: u8, snapshot: u8, physical_families: u8) -> u8 {
    let mut target = physical;
    for (left, right) in MODIFIER_FAMILIES {
        let family = left | right;
        if physical & family == 0 && physical_families & family == 0 {
            target |= snapshot & left;
        }
    }
    target
}

/// Wheel delta as whole-ish steps: `Line` as-is, `Point` divided by 50, `Page` always ±3.
pub fn wheel_steps(event: &egui::Event) -> Option<f32> {
    match event {
        egui::Event::MouseWheel { unit, delta, .. } => {
            let y = delta.y;
            Some(match unit {
                egui::MouseWheelUnit::Line => y,
                egui::MouseWheelUnit::Point => y / 50.0,
                egui::MouseWheelUnit::Page => {
                    if y > 0.0 {
                        3.0
                    } else if y < 0.0 {
                        -3.0
                    } else {
                        0.0
                    }
                }
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_digits_use_physical_positions() {
        assert_eq!(physical_key(Key::A), Some(PhysicalKey::A));
        assert_eq!(physical_key(Key::Z), Some(PhysicalKey::Z));
        assert_eq!(physical_key(Key::Num1), Some(PhysicalKey::Digit1));
        assert_eq!(physical_key(Key::Num0), Some(PhysicalKey::Digit0));
    }

    #[test]
    fn shifted_punctuation_falls_back_to_the_physical_key() {
        // `egui` reports the physical key, so '?' arrives as Slash.
        assert_eq!(physical_key(Key::Slash), Some(PhysicalKey::Slash));
        assert_eq!(physical_key(Key::Semicolon), Some(PhysicalKey::Semicolon));
        assert_eq!(physical_key(Key::Equals), Some(PhysicalKey::Equal));
        assert_eq!(physical_key(Key::Plus), Some(PhysicalKey::NumpadAdd));
    }

    #[test]
    fn unmapped_keys_are_ignored() {
        assert_eq!(physical_key(Key::Cut), None);
        assert_eq!(physical_key(Key::Copy), None);
        assert_eq!(physical_key(Key::Paste), None);
    }

    #[test]
    fn function_keys_cover_the_supported_range() {
        assert_eq!(physical_key(Key::F1), Some(PhysicalKey::F1));
        assert_eq!(physical_key(Key::F12), Some(PhysicalKey::F12));
        assert_eq!(physical_key(Key::F24), Some(PhysicalKey::F24));
        assert_eq!(physical_key(Key::F25), None);
    }

    #[test]
    fn every_forwarded_key_has_a_distinct_usage() {
        let keys = [
            Key::A,
            Key::Z,
            Key::Num0,
            Key::Num9,
            Key::Escape,
            Key::Enter,
            Key::Space,
            Key::F12,
            Key::ArrowUp,
            Key::Slash,
            Key::Backslash,
        ];
        let mut usages = std::collections::HashSet::new();
        for key in keys {
            let usage = physical_key(key).expect("mapped").hid_usage();
            assert!(usages.insert(usage), "duplicate usage for {key:?}");
        }
    }

    #[test]
    fn modifier_mask_covers_all_four_modifiers() {
        let mut modifiers = egui::Modifiers::NONE;
        assert_eq!(modifier_mask(&modifiers), 0);
        modifiers.ctrl = true;
        assert_eq!(modifier_mask(&modifiers), modifier::LEFT_CTRL);
        modifiers.shift = true;
        modifiers.alt = true;
        modifiers.mac_cmd = true;
        assert_eq!(
            modifier_mask(&modifiers),
            modifier::LEFT_CTRL | modifier::LEFT_SHIFT | modifier::LEFT_ALT | modifier::LEFT_GUI
        );
    }

    #[test]
    fn windows_ctrl_does_not_add_the_windows_key() {
        // `egui-winit` sets `command = ctrl` on Windows/Linux, so forwarding `command` gives Ctrl+Win+C.
        let windows_ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        assert_eq!(modifier_mask(&windows_ctrl), modifier::LEFT_CTRL);

        let windows_ctrl_shift = egui::Modifiers {
            ctrl: true,
            shift: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        assert_eq!(
            modifier_mask(&windows_ctrl_shift),
            modifier::LEFT_CTRL | modifier::LEFT_SHIFT
        );
    }

    #[test]
    fn command_alone_is_not_the_windows_key() {
        // On macOS Cmd sets `mac_cmd` and `command`; only the platform flag may become GUI.
        let mac_cmd = egui::Modifiers {
            mac_cmd: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        assert_eq!(modifier_mask(&mac_cmd), modifier::LEFT_GUI);

        let command_only = egui::Modifiers {
            command: true,
            ..egui::Modifiers::NONE
        };
        assert_eq!(modifier_mask(&command_only), 0);
    }

    #[test]
    fn local_clipboard_shortcuts_use_the_primary_shortcut_modifier() {
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        assert_eq!(
            local_clipboard_action(Key::C, &ctrl),
            Some(LocalClipboardAction::Copy)
        );
        assert_eq!(
            local_clipboard_action(Key::X, &ctrl),
            Some(LocalClipboardAction::Cut)
        );
        assert_eq!(
            local_clipboard_action(Key::V, &ctrl),
            Some(LocalClipboardAction::Paste)
        );
        assert_eq!(local_clipboard_action(Key::C, &egui::Modifiers::NONE), None);
        assert_eq!(local_clipboard_action(Key::A, &ctrl), None);
    }

    #[test]
    fn physical_modifier_events_keep_their_side() {
        assert_eq!(
            physical_key(Key::ControlLeft),
            Some(PhysicalKey::ControlLeft)
        );
        assert_eq!(
            physical_key(Key::ControlRight),
            Some(PhysicalKey::ControlRight)
        );
        assert_eq!(physical_key(Key::ShiftRight), Some(PhysicalKey::ShiftRight));
        assert_eq!(physical_key(Key::AltRight), Some(PhysicalKey::AltRight));
        assert_eq!(physical_key(Key::SuperLeft), Some(PhysicalKey::MetaLeft));
        assert_eq!(physical_key(Key::SuperRight), Some(PhysicalKey::MetaRight));
        // A right Ctrl must not alias the left one in the HID report.
        assert_ne!(
            PhysicalKey::ControlLeft.hid_usage(),
            PhysicalKey::ControlRight.hid_usage()
        );
    }

    #[test]
    fn lock_menu_and_iso_keys_are_forwarded() {
        assert_eq!(physical_key(Key::CapsLock), Some(PhysicalKey::CapsLock));
        assert_eq!(physical_key(Key::NumLock), Some(PhysicalKey::NumLock));
        assert_eq!(physical_key(Key::Menu), Some(PhysicalKey::ContextMenu));
        assert_eq!(
            physical_key(Key::IntlBackslash),
            Some(PhysicalKey::IntlBackslash)
        );
        assert_eq!(PhysicalKey::IntlBackslash.hid_usage(), 0x64);
    }

    #[test]
    fn reconciliation_keeps_the_physical_side_and_adopts_the_rest() {
        // Snapshot before the key event: nothing is pressed yet, so its left Ctrl is adopted.
        assert_eq!(
            reconcile_modifiers(0, modifier::LEFT_CTRL, 0),
            modifier::LEFT_CTRL
        );
        // A physical Right Ctrl wins over the snapshot's left bit, even with both sides down.
        assert_eq!(
            reconcile_modifiers(modifier::RIGHT_CTRL, modifier::LEFT_CTRL, 0),
            modifier::RIGHT_CTRL
        );
        assert_eq!(
            reconcile_modifiers(
                modifier::RIGHT_CTRL,
                modifier::LEFT_CTRL | modifier::LEFT_SHIFT,
                0
            ),
            modifier::RIGHT_CTRL | modifier::LEFT_SHIFT
        );
        // Snapshot released while the physical key is still down: the key event sends the release.
        assert_eq!(
            reconcile_modifiers(modifier::RIGHT_CTRL, 0, 0),
            modifier::RIGHT_CTRL
        );
        // A key event this frame suppresses the snapshot's left-hand guess for its family.
        assert_eq!(
            reconcile_modifiers(
                0,
                modifier::LEFT_CTRL,
                modifier::LEFT_CTRL | modifier::RIGHT_CTRL
            ),
            0
        );
        assert_eq!(reconcile_modifiers(0, 0, 0), 0);
    }

    #[test]
    fn modifier_families_cover_both_sides() {
        assert_eq!(
            modifier_family(modifier::RIGHT_CTRL),
            modifier::LEFT_CTRL | modifier::RIGHT_CTRL
        );
        assert_eq!(
            modifier_family(modifier::LEFT_GUI),
            modifier::LEFT_GUI | modifier::RIGHT_GUI
        );
        assert_eq!(modifier_family(0), 0);
    }

    #[test]
    fn line_wheel_events_map_one_to_one() {
        let event = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -2.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(wheel_steps(&event), Some(-2.0));
    }
}
