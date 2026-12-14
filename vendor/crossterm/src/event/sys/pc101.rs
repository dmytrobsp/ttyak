// ttyak: this whole file is ttyak's (see TTYAK-PATCH.md, "The base-layout key").
//! Windows key helpers, compiled on every platform so their tests run anywhere (only the Windows backend uses them):
//! the key at a physical position in the standard PC-101 (US) layout, from its scan code (set 1, as Windows reports it
//! in `KEY_EVENT_RECORD::wVirtualScanCode`), and what tells AltGr text from a Ctrl+Alt shortcut.

use crate::event::KeyModifiers;

/// The unshifted US character of the alphanumeric key with this scan code: the digit row (02–0D), the three letter
/// rows (10–1B, 1E–29, 2B–35) and the ISO key next to the left Shift (56). `None` for every other key (Esc, the
/// function keys, the keypad, Space, modifiers …). The caller tells extended keys (`ENHANCED_KEY`) apart: they reuse
/// some of these codes.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn pc101_us_key(scan_code: u16) -> Option<char> {
    const ROWS: [(u16, &str); 4] = [
        (0x02, "1234567890-="),
        (0x10, "qwertyuiop[]"),
        (0x1E, "asdfghjkl;'`"),
        (0x2B, "\\zxcvbnm,./"),
    ];
    if scan_code == 0x56 {
        return Some('\\'); // the ISO key: `\` in the US layout of a 102-key board
    }
    ROWS.iter().find_map(|&(first, keys)| {
        let i = scan_code.checked_sub(first)? as usize;
        keys.chars().nth(i)
    })
}

/// Whether a key that typed `c` with these modifiers is AltGr text (German AltGr+q = `@`, Polish AltGr+a = `ą`):
/// Windows reports AltGr as left Ctrl + right Alt, and any Ctrl+Alt that the layout turns into a printable character
/// is text (as Windows itself types it). A Ctrl+Alt shortcut on a key the layout gives no such character comes with
/// no printable character (a control code, or none) and stays a shortcut.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn altgr_text(modifiers: KeyModifiers, c: char) -> bool {
    modifiers.contains(KeyModifiers::CONTROL | KeyModifiers::ALT) && !c.is_control()
}

#[cfg(test)]
mod tests {
    use super::{altgr_text, pc101_us_key};
    use crate::event::KeyModifiers;

    #[test]
    fn altgr_text_is_a_printable_character_with_ctrl_and_alt() {
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        for c in ['@', '€', '{', '\\', 'ą', 'ł', 'ґ', 'ј'] {
            assert!(altgr_text(altgr, c), "{c}");
            assert!(altgr_text(altgr | KeyModifiers::SHIFT, c), "{c} with Shift");
        }
        // Ctrl alone, Alt alone, or no printable character: a shortcut.
        assert!(!altgr_text(KeyModifiers::CONTROL, '@'));
        assert!(!altgr_text(KeyModifiers::ALT, 'q'));
        assert!(!altgr_text(KeyModifiers::NONE, '@'));
        assert!(!altgr_text(altgr, '\x11'));
        assert!(!altgr_text(altgr, '\0'));
    }

    #[test]
    fn scan_codes_give_the_us_key_at_that_position() {
        for (sc, c) in [
            (0x10, 'q'),
            (0x1E, 'a'),
            (0x2C, 'z'),
            (0x1A, '['),
            (0x28, '\''),
            (0x29, '`'),
            (0x2B, '\\'),
            (0x35, '/'),
            (0x02, '1'),
        ] {
            assert_eq!(pc101_us_key(sc), Some(c), "scan code {:#04x}", sc);
        }
        // Esc and F1 are not in the alphanumeric block.
        assert_eq!(pc101_us_key(0x01), None);
        assert_eq!(pc101_us_key(0x3B), None);
    }

    #[test]
    fn every_row_in_full() {
        let row = |from: u16, keys: &str| {
            for (i, c) in keys.chars().enumerate() {
                assert_eq!(pc101_us_key(from + i as u16), Some(c), "scan code {:#04x}", from + i as u16);
            }
        };
        row(0x02, "1234567890-=");
        row(0x10, "qwertyuiop[]");
        row(0x1E, "asdfghjkl;'`");
        row(0x2B, "\\zxcvbnm,./");
        assert_eq!(pc101_us_key(0x56), Some('\\'));
        for sc in [0x00, 0x0E, 0x0F, 0x1C, 0x1D, 0x2A, 0x36, 0x39, 0x47, 0x55, 0x57, 0xE0] {
            assert_eq!(pc101_us_key(sc), None, "scan code {:#04x}", sc);
        }
    }
}
