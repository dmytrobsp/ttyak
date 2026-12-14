// ttyak: this whole file is ttyak's (see TTYAK-PATCH.md, "The base-layout key").
//! The key at a physical position in the standard PC-101 (US) layout, from its scan code (set 1, as Windows
//! reports it in `KEY_EVENT_RECORD::wVirtualScanCode`). Compiled on every platform so its tests run anywhere; only
//! the Windows backend uses it.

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

#[cfg(test)]
mod tests {
    use super::pc101_us_key;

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
