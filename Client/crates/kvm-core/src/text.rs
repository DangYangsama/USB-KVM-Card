//! Typing via US-QWERTY HID presses; unsupported characters are reported before anything is sent.

use crate::keymap::PhysicalKey;
use crate::protocol::{modifier, Payload};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextKey {
    pub usage: u8,
    pub shift: bool,
}

impl TextKey {
    const fn new(usage: u8, shift: bool) -> Self {
        Self { usage, shift }
    }

    pub fn press_payload(&self) -> Payload {
        let mods = if self.shift { modifier::LEFT_SHIFT } else { 0 };
        crate::protocol::keyboard_report(mods, [self.usage, 0, 0, 0, 0, 0])
    }

    pub fn physical_key(&self) -> Option<PhysicalKey> {
        PhysicalKey::from_hid_usage(self.usage)
    }
}

pub fn key_for_char(ch: char) -> Option<TextKey> {
    let key = match ch {
        'a'..='z' => TextKey::new(0x04 + (ch as u8 - b'a'), false),
        'A'..='Z' => TextKey::new(0x04 + (ch as u8 - b'A'), true),
        '1'..='9' => TextKey::new(0x1E + (ch as u8 - b'1'), false),
        '0' => TextKey::new(0x27, false),
        ' ' => TextKey::new(0x2C, false),
        '\t' => TextKey::new(0x2B, false),
        '\n' => TextKey::new(0x28, false),
        '-' => TextKey::new(0x2D, false),
        '_' => TextKey::new(0x2D, true),
        '=' => TextKey::new(0x2E, false),
        '+' => TextKey::new(0x2E, true),
        '[' => TextKey::new(0x2F, false),
        '{' => TextKey::new(0x2F, true),
        ']' => TextKey::new(0x30, false),
        '}' => TextKey::new(0x30, true),
        '\\' => TextKey::new(0x31, false),
        '|' => TextKey::new(0x31, true),
        ';' => TextKey::new(0x33, false),
        ':' => TextKey::new(0x33, true),
        '\'' => TextKey::new(0x34, false),
        '"' => TextKey::new(0x34, true),
        '`' => TextKey::new(0x35, false),
        '~' => TextKey::new(0x35, true),
        ',' => TextKey::new(0x36, false),
        '<' => TextKey::new(0x36, true),
        '.' => TextKey::new(0x37, false),
        '>' => TextKey::new(0x37, true),
        '/' => TextKey::new(0x38, false),
        '?' => TextKey::new(0x38, true),
        '!' => TextKey::new(0x1E, true),
        '@' => TextKey::new(0x1F, true),
        '#' => TextKey::new(0x20, true),
        '$' => TextKey::new(0x21, true),
        '%' => TextKey::new(0x22, true),
        '^' => TextKey::new(0x23, true),
        '&' => TextKey::new(0x24, true),
        '*' => TextKey::new(0x25, true),
        '(' => TextKey::new(0x26, true),
        ')' => TextKey::new(0x27, true),
        _ => return None,
    };
    Some(key)
}

pub fn key_for_char_with_caps_lock(ch: char, target_caps_lock: bool) -> Option<TextKey> {
    let mut key = key_for_char(ch)?;
    if target_caps_lock && ch.is_ascii_alphabetic() {
        key.shift = !key.shift;
    }
    Some(key)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsupportedChar {
    /// Index in the normalised text, 0 based; Display shows `index + 1`.
    pub index: usize,
    pub ch: char,
}

impl core::fmt::Display for UnsupportedChar {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "'{}' at position {}", self.ch, self.index + 1)
    }
}

/// CRLF is folded to one newline so it never produces two Enter presses.
pub fn normalized_chars(text: &str) -> Vec<char> {
    let mut chars = Vec::with_capacity(text.len());
    let mut iterator = text.chars().peekable();
    while let Some(ch) = iterator.next() {
        match ch {
            '\r' => {
                if iterator.peek() == Some(&'\n') {
                    iterator.next();
                }
                chars.push('\n');
            }
            other => chars.push(other),
        }
    }
    chars
}

pub fn precheck(text: &str) -> Vec<UnsupportedChar> {
    normalized_chars(text)
        .into_iter()
        .enumerate()
        .filter(|(_, ch)| key_for_char(*ch).is_none())
        .map(|(index, ch)| UnsupportedChar { index, ch })
        .collect()
}

pub fn is_supported(text: &str) -> bool {
    precheck(text).is_empty()
}

pub fn press_payload(ch: char) -> Option<Payload> {
    key_for_char(ch).map(|key| key.press_payload())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_use_the_expected_usages() {
        assert_eq!(key_for_char('a'), Some(TextKey::new(0x04, false)));
        assert_eq!(key_for_char('z'), Some(TextKey::new(0x1D, false)));
        assert_eq!(key_for_char('A'), Some(TextKey::new(0x04, true)));
        assert_eq!(key_for_char('Z'), Some(TextKey::new(0x1D, true)));
    }

    #[test]
    fn digits_are_not_shifted() {
        for (ch, usage) in [('1', 0x1E), ('9', 0x26), ('0', 0x27)] {
            assert_eq!(key_for_char(ch), Some(TextKey::new(usage, false)));
        }
    }

    #[test]
    fn shifted_symbols_match_the_legacy_table() {
        let cases = [
            ('!', 0x1E),
            (')', 0x27),
            ('@', 0x1F),
            ('_', 0x2D),
            ('+', 0x2E),
            ('{', 0x2F),
            ('}', 0x30),
            ('|', 0x31),
            (':', 0x33),
            ('"', 0x34),
            ('~', 0x35),
            ('<', 0x36),
            ('>', 0x37),
            ('?', 0x38),
        ];
        for (ch, usage) in cases {
            assert_eq!(key_for_char(ch), Some(TextKey::new(usage, true)), "{ch}");
        }
    }

    #[test]
    fn newline_becomes_enter() {
        assert_eq!(key_for_char('\n'), Some(TextKey::new(0x28, false)));
    }

    #[test]
    fn crlf_is_normalised_to_a_single_newline() {
        assert_eq!(normalized_chars("a\r\nb"), vec!['a', '\n', 'b']);
        assert_eq!(normalized_chars("a\rb"), vec!['a', '\n', 'b']);
        assert_eq!(normalized_chars("a\nb"), vec!['a', '\n', 'b']);
    }

    #[test]
    fn unsupported_characters_are_reported_with_positions() {
        let text = "héllo 世界";
        let unsupported = precheck(text);
        assert_eq!(
            unsupported,
            vec![
                UnsupportedChar { index: 1, ch: 'é' },
                UnsupportedChar {
                    index: 6, ch: '世'
                },
                UnsupportedChar {
                    index: 7, ch: '界'
                },
            ]
        );
        assert!(!is_supported(text));
        assert!(is_supported("Hello, World!\n"));
    }

    #[test]
    fn press_payload_sets_shift_only_when_needed() {
        let plain = key_for_char('a').unwrap().press_payload();
        assert_eq!(plain.as_bytes(), &[1, 0, 0, 0, 0x04, 0, 0, 0, 0, 0]);
        let shifted = key_for_char('A').unwrap().press_payload();
        assert_eq!(shifted.as_bytes(), &[1, 0, 0x02, 0, 0x04, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn caps_lock_compensation_inverts_shift_only_for_ascii_letters() {
        assert_eq!(
            key_for_char_with_caps_lock('a', true),
            Some(TextKey::new(0x04, true))
        );
        assert_eq!(
            key_for_char_with_caps_lock('A', true),
            Some(TextKey::new(0x04, false))
        );
        assert_eq!(
            key_for_char_with_caps_lock('z', true),
            Some(TextKey::new(0x1D, true))
        );
        assert_eq!(
            key_for_char_with_caps_lock('Z', true),
            Some(TextKey::new(0x1D, false))
        );
        // Digits, symbols, and whitespace are unaffected by Caps Lock on US-QWERTY.
        for ch in ['0', '1', '!', '@', '-', '_', ' ', '\t', '\n'] {
            assert_eq!(
                key_for_char_with_caps_lock(ch, true),
                key_for_char(ch),
                "non-letter {ch:?} should not change shift"
            );
        }
        assert_eq!(key_for_char_with_caps_lock('a', false), key_for_char('a'));
        assert_eq!(key_for_char_with_caps_lock('A', false), key_for_char('A'));
    }
}
