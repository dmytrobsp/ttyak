//! Shortcuts by key position in Russian and Ukrainian layouts: a key press that typed a letter outside the Latin
//! script also stands for the US key at the same position (`й` for `q`), so the shortcuts work as in EN while the
//! text typed stays as it is. The position comes from the terminal or the OS where it says (the kitty protocol's
//! base-layout key, the Windows scan code), else from the table below. Design:
//! `docs/superpowers/specs/2026-12-14-keyboard-layouts-design.md`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keymap::Key;

// The table: each letter and the US key at its position (level 1 → the unshifted US key, level 2 → the shifted one),
// generated from the XKB symbol files (levels 1–2, Cyrillic letters and `№`). Data, one list per layout, so more can
// be added (#78).
// ru(winkeys)
const RU_PC: &[(char, char)] = &[
    ('Ё', '~'), ('А', 'F'), ('Б', '<'), ('В', 'D'), ('Г', 'U'), ('Д', 'L'), ('Е', 'T'), ('Ж', ':'),
    ('З', 'P'), ('И', 'B'), ('Й', 'Q'), ('К', 'R'), ('Л', 'K'), ('М', 'V'), ('Н', 'Y'), ('О', 'J'),
    ('П', 'G'), ('Р', 'H'), ('С', 'C'), ('Т', 'N'), ('У', 'E'), ('Ф', 'A'), ('Х', '{'), ('Ц', 'W'),
    ('Ч', 'X'), ('Ш', 'I'), ('Щ', 'O'), ('Ъ', '}'), ('Ы', 'S'), ('Ь', 'M'), ('Э', '"'), ('Ю', '>'),
    ('Я', 'Z'), ('а', 'f'), ('б', ','), ('в', 'd'), ('г', 'u'), ('д', 'l'), ('е', 't'), ('ж', ';'),
    ('з', 'p'), ('и', 'b'), ('й', 'q'), ('к', 'r'), ('л', 'k'), ('м', 'v'), ('н', 'y'), ('о', 'j'),
    ('п', 'g'), ('р', 'h'), ('с', 'c'), ('т', 'n'), ('у', 'e'), ('ф', 'a'), ('х', '['), ('ц', 'w'),
    ('ч', 'x'), ('ш', 'i'), ('щ', 'o'), ('ъ', ']'), ('ы', 's'), ('ь', 'm'), ('э', '\''), ('ю', '.'),
    ('я', 'z'), ('ё', '`'), ('№', '#'),
];
// ua(unicode)
const UA_PC: &[(char, char)] = &[
    ('Є', '"'), ('І', 'S'), ('Ї', '}'), ('А', 'F'), ('Б', '<'), ('В', 'D'), ('Г', 'U'), ('Д', 'L'),
    ('Е', 'T'), ('Ж', ':'), ('З', 'P'), ('И', 'B'), ('Й', 'Q'), ('К', 'R'), ('Л', 'K'), ('М', 'V'),
    ('Н', 'Y'), ('О', 'J'), ('П', 'G'), ('Р', 'H'), ('С', 'C'), ('Т', 'N'), ('У', 'E'), ('Ф', 'A'),
    ('Х', '{'), ('Ц', 'W'), ('Ч', 'X'), ('Ш', 'I'), ('Щ', 'O'), ('Ь', 'M'), ('Ю', '>'), ('Я', 'Z'),
    ('а', 'f'), ('б', ','), ('в', 'd'), ('г', 'u'), ('д', 'l'), ('е', 't'), ('ж', ';'), ('з', 'p'),
    ('и', 'b'), ('й', 'q'), ('к', 'r'), ('л', 'k'), ('м', 'v'), ('н', 'y'), ('о', 'j'), ('п', 'g'),
    ('р', 'h'), ('с', 'c'), ('т', 'n'), ('у', 'e'), ('ф', 'a'), ('х', '['), ('ц', 'w'), ('ч', 'x'),
    ('ш', 'i'), ('щ', 'o'), ('ь', 'm'), ('ю', '.'), ('я', 'z'), ('є', '\''), ('і', 's'), ('ї', ']'),
    ('Ґ', '|'), ('ґ', '\\'), ('№', '#'),
];

/// The layouts the table knows, in the order they are looked up (they agree where they overlap).
const TABLES: &[&[(char, char)]] = &[RU_PC, UA_PC];

/// Whether a typed character may stand for the US key at its position: a letter outside the Latin script (and
/// outside the blocks shared by every script), or `№`. ASCII, Latin letters (é, ą, ß), digits and punctuation never
/// are, which keeps AZERTY, QWERTZ, Dvorak and AltGr layouts as they are.
pub fn translatable(c: char) -> bool {
    // Latin and Common: Basic Latin to Latin Extended-B, Latin Extended Additional, Extended-C, -D, -E, and the
    // halfwidth and fullwidth forms.
    let latin_or_common = matches!(c as u32, 0..=0x24F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F | 0xA720..=0xA7FF | 0xAB30..=0xAB6F | 0xFF00..=0xFFEF);
    c == '№' || c.is_alphabetic() && !latin_or_common
}

/// The US key at the position of `c` in the Russian or Ukrainian PC layout (both cases; Shift forms give the
/// shifted US key: `П` → `G`, `Х` → `{`), if `c` is in the table.
pub fn table(c: char) -> Option<char> {
    TABLES.iter().flat_map(|t| t.iter()).find(|(k, _)| *k == c).map(|(_, us)| *us)
}

/// The character the US key `c` types with Shift (`q` → `Q`, `/` → `?`, `[` → `{`, `1` → `!`); `c` itself otherwise.
pub fn us_shift(c: char) -> char {
    const PLAIN: &str = "`1234567890-=[]\\;',./";
    const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
    if c.is_ascii_lowercase() {
        return c.to_ascii_uppercase();
    }
    PLAIN.chars().position(|p| p == c).and_then(|n| SHIFTED.chars().nth(n)).unwrap_or(c)
}

/// The keys a press stands for, in the order they are tried: the key as typed, then (with `enabled`) the US key at
/// its position, when the typed character is [`translatable`]. Never for AltGr text on Windows (a letter with both
/// Ctrl and Alt there), nor for a plain key (no Ctrl/Alt) while `plain_text_blocked` (it is typed as text). The
/// position: the base-layout key the terminal or the OS gave, else [`table`]; Ctrl and Alt as pressed.
pub fn candidates(ev: &KeyEvent, enabled: bool, plain_text_blocked: bool) -> Vec<Key> {
    candidates_on(ev, enabled, plain_text_blocked, cfg!(windows))
}

/// [`candidates`] on Windows (`windows`) or elsewhere.
fn candidates_on(ev: &KeyEvent, enabled: bool, plain_text_blocked: bool, windows: bool) -> Vec<Key> {
    let typed = Key::from_event(ev);
    let mut out = vec![typed];
    if let Some(us) = translation(ev, enabled, plain_text_blocked, windows).filter(|us| *us != typed) {
        out.push(us);
    }
    out
}

/// The press as the US key at its position when it stands for one (see [`candidates`]), else as typed: for the
/// screens before the TUI, which compare keys without a keymap (nothing there binds a Cyrillic key).
pub fn as_us(ev: &KeyEvent, enabled: bool, plain_text_blocked: bool) -> KeyEvent {
    match candidates(ev, enabled, plain_text_blocked).get(1) {
        Some(us) => KeyEvent { code: us.code, modifiers: us.mods, ..*ev },
        None => *ev,
    }
}

/// The US key a press stands for besides itself (see [`candidates`]).
fn translation(ev: &KeyEvent, enabled: bool, plain_text_blocked: bool, windows: bool) -> Option<Key> {
    let KeyCode::Char(c) = ev.code else { return None };
    if !enabled || !translatable(c) {
        return None;
    }
    let ctrl_alt = KeyModifiers::CONTROL | KeyModifiers::ALT;
    // Windows reports AltGr as Ctrl+Alt: a letter typed with both is text (Ukrainian enhanced AltGr+г = ґ; the patched
    // crossterm already reports such text without them). Elsewhere AltGr types without Ctrl/Alt, so Ctrl+Alt+й is a key.
    if windows && ev.modifiers.contains(ctrl_alt) {
        return None;
    }
    if plain_text_blocked && !ev.modifiers.intersects(ctrl_alt) {
        return None;
    }
    let us = match ev.base_layout_code {
        // A letter's case follows the typed one (Shift, or Caps Lock on Windows, as the US letter would get), other
        // keys take Shift through the US map.
        Some(KeyCode::Char(base)) if base.is_ascii_lowercase() => if c.is_uppercase() { base.to_ascii_uppercase() } else { base },
        Some(KeyCode::Char(base)) if ev.base_layout_shift => us_shift(base),
        Some(KeyCode::Char(base)) => base,
        _ => table(c)?,
    };
    Some(Key::new(KeyCode::Char(us), ev.modifiers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(c: char, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), mods)
    }

    /// A press with the base-layout key `base` (Shift held or not).
    fn with_base(c: char, mods: KeyModifiers, base: char, shift: bool) -> KeyEvent {
        press(c, mods).with_base_layout_code(Some(KeyCode::Char(base)), shift)
    }

    fn key(c: char, mods: KeyModifiers) -> Key {
        Key::new(KeyCode::Char(c), mods)
    }

    #[test]
    fn the_table_pins_every_pair() {
        // Research §5.2: the unshifted letters of both layouts, by US key.
        let rows = [
            ('q', "й"), ('w', "ц"), ('e', "у"), ('r', "к"), ('t', "е"), ('y', "н"), ('u', "г"), ('i', "ш"), ('o', "щ"),
            ('p', "з"), ('[', "х"), (']', "ъї"), ('a', "ф"), ('s', "ыі"), ('d', "в"), ('f', "а"), ('g', "п"), ('h', "р"),
            ('j', "о"), ('k', "л"), ('l', "д"), (';', "ж"), ('\'', "эє"), ('z', "я"), ('x', "ч"), ('c', "с"), ('v', "м"),
            ('b', "и"), ('n', "т"), ('m', "ь"), (',', "б"), ('.', "ю"), ('`', "ё"), ('\\', "ґ"),
        ];
        let mut pairs = 0;
        for (us, letters) in rows {
            for c in letters.chars() {
                assert_eq!(table(c), Some(us), "{c}");
                // Its capital gives the shifted US key.
                let upper = c.to_uppercase().next().unwrap();
                assert_eq!(table(upper), Some(us_shift(us)), "{upper}");
                pairs += 2;
            }
        }
        // The Shift forms the design names.
        for (c, us) in [('П', 'G'), ('Х', '{'), ('Ъ', '}'), ('Ї', '}'), ('Ж', ':'), ('Э', '"'), ('Є', '"'), ('Б', '<'), ('Ю', '>'), ('Ё', '~'), ('Ґ', '|'), ('І', 'S'), ('№', '#')] {
            assert_eq!(table(c), Some(us), "{c}");
        }
        // Every letter of the table is pinned above: 33 Russian, 33 Ukrainian (with 29 shared), both cases, and №.
        let all: std::collections::HashSet<char> = TABLES.iter().flat_map(|t| t.iter().map(|(c, _)| *c)).collect();
        assert_eq!(all.len(), pairs + 1);
        // The layouts agree where they overlap.
        for (c, us) in RU_PC {
            assert!(UA_PC.iter().all(|(d, v)| d != c || v == us), "{c}");
        }
        // No ASCII, no Latin.
        assert_eq!((table('.'), table('a'), table('ą'), table('/'), table('1')), (None, None, None, None, None));
        assert!(TABLES.iter().flat_map(|t| t.iter()).all(|(c, _)| !c.is_ascii()));
    }

    #[test]
    fn only_letters_outside_latin_are_translatable() {
        for c in ['й', 'ї', 'Й', 'ґ', 'α', 'ש', '№'] {
            assert!(translatable(c), "{c}");
        }
        for c in ['a', 'Z', 'é', 'ą', 'ß', 'ñ', '.', '1', '/', ' ', '€', '@'] {
            assert!(!translatable(c), "{c}");
        }
    }

    #[test]
    fn the_us_shift_map() {
        assert_eq!(us_shift('q'), 'Q');
        assert_eq!(us_shift('/'), '?');
        assert_eq!(us_shift('['), '{');
        assert_eq!(us_shift('1'), '!');
        let (lo, hi) = ("`1234567890-=qwertyuiop[]\\asdfghjkl;'zxcvbnm,./", "~!@#$%^&*()_+QWERTYUIOP{}|ASDFGHJKL:\"ZXCVBNM<>?");
        for (a, b) in lo.chars().zip(hi.chars()) {
            assert_eq!(us_shift(a), b, "{a}");
        }
        assert_eq!(us_shift('Q'), 'Q');
        assert_eq!(us_shift('й'), 'й');
    }

    #[test]
    fn candidates_from_the_table() {
        let none = KeyModifiers::NONE;
        assert_eq!(candidates(&press('й', none), true, false), [key('й', none), key('q', none)]);
        assert_eq!(candidates(&press('П', KeyModifiers::SHIFT), true, false), [key('П', none), key('G', none)]);
        assert_eq!(candidates(&press('в', KeyModifiers::CONTROL), true, false), [key('в', KeyModifiers::CONTROL), key('d', KeyModifiers::CONTROL)]);
        assert_eq!(candidates(&press('ф', KeyModifiers::ALT), true, false), [key('ф', KeyModifiers::ALT), key('a', KeyModifiers::ALT)]);
        assert_eq!(candidates(&press('№', KeyModifiers::SHIFT), true, false), [key('№', none), key('#', none)]);
        // Latin letters, ASCII and named keys stand only for themselves.
        assert_eq!(candidates(&press('a', none), true, false), [key('a', none)]);
        assert_eq!(candidates(&press('ą', none), true, false), [key('ą', none)]);
        assert_eq!(candidates(&press('.', none), true, false), [key('.', none)]);
        assert_eq!(candidates(&KeyEvent::new(KeyCode::Esc, none), true, false), [Key::new(KeyCode::Esc, none)]);
        // A letter the table does not know, with no base key: itself.
        assert_eq!(candidates(&press('ј', none), true, false), [key('ј', none)]);
    }

    #[test]
    fn the_base_key_beats_the_table() {
        let none = KeyModifiers::NONE;
        let ctrl = KeyModifiers::CONTROL;
        // Phonetic Russian: `я` on the US `q` key; the table would say `z`.
        assert_eq!(candidates(&with_base('я', ctrl, 'q', false), true, false), [key('я', ctrl), key('q', ctrl)]);
        assert_eq!(candidates(&with_base('я', none, 'q', false), true, false), [key('я', none), key('q', none)]);
        // Shift through the US shift map (crossterm dropped SHIFT with the shifted key).
        assert_eq!(candidates(&with_base('Й', ctrl, 'q', true), true, false), [key('Й', ctrl), key('Q', ctrl)]);
        assert_eq!(candidates(&with_base('Х', none, '[', true), true, false), [key('Х', none), key('{', none)]);
        // Windows: a capital typed with Caps Lock (no Shift) is the capital of the US letter, as in EN.
        assert_eq!(candidates(&with_base('Й', none, 'q', false), true, false), [key('Й', none), key('Q', none)]);
        // Greek with a base key: no table, still by position.
        assert_eq!(candidates(&with_base('ς', ctrl, 'w', false), true, false), [key('ς', ctrl), key('w', ctrl)]);
        // A base key on a Latin letter is never used (AZERTY `a` on the US `q` key).
        assert_eq!(candidates(&with_base('a', none, 'q', false), true, false), [key('a', none)]);
        assert_eq!(candidates(&with_base('!', none, '/', false), true, false), [key('!', none)]);
    }

    #[test]
    fn altgr_text_on_windows_is_never_translated() {
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        // Ukrainian (enhanced) AltGr+г = ґ, scan code of `u` (should the console report it as Ctrl+Alt).
        assert_eq!(candidates_on(&with_base('ґ', altgr, 'u', false), true, false, true), [key('ґ', altgr)]);
        assert_eq!(candidates_on(&press('ґ', altgr), true, false, true), [key('ґ', altgr)]);
        // Polish AltGr+a = ą: Latin anyway.
        assert_eq!(candidates_on(&with_base('ą', altgr, 'a', false), true, false, true), [key('ą', altgr)]);
    }

    #[test]
    fn ctrl_alt_with_a_cyrillic_letter_is_a_shortcut_on_linux_and_macos() {
        // There AltGr comes as the level-3 character without Ctrl/Alt; Ctrl+Alt+й (kitty: base q) is Ctrl+Alt+q.
        let ctrl_alt = KeyModifiers::CONTROL | KeyModifiers::ALT;
        assert_eq!(candidates_on(&with_base('й', ctrl_alt, 'q', false), true, false, false), [key('й', ctrl_alt), key('q', ctrl_alt)]);
        assert_eq!(candidates_on(&press('й', ctrl_alt), true, false, false), [key('й', ctrl_alt), key('q', ctrl_alt)]);
        // And not on Windows.
        assert_eq!(candidates_on(&with_base('й', ctrl_alt, 'q', false), true, false, true), [key('й', ctrl_alt)]);
    }

    #[test]
    fn the_switch_off_and_the_text_guard() {
        let none = KeyModifiers::NONE;
        let ctrl = KeyModifiers::CONTROL;
        // Off: no translation at all, neither the base key nor the table.
        assert_eq!(candidates(&press('й', none), false, false), [key('й', none)]);
        assert_eq!(candidates(&with_base('й', ctrl, 'q', false), false, false), [key('й', ctrl)]);
        // While typing a plain letter is text; Ctrl/Alt keys still translate.
        assert_eq!(candidates(&press('й', none), true, true), [key('й', none)]);
        assert_eq!(candidates(&with_base('й', none, 'q', false), true, true), [key('й', none)]);
        assert_eq!(candidates(&press('й', ctrl), true, true), [key('й', ctrl), key('q', ctrl)]);
        assert_eq!(candidates(&press('ф', KeyModifiers::ALT), true, true), [key('ф', KeyModifiers::ALT), key('a', KeyModifiers::ALT)]);
    }
}
