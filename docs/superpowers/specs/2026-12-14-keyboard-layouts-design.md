# Shortcuts in non-Latin keyboard layouts — design (2026-12-14)

Issue: [#73](https://github.com/dmytrobsp/ttyak/issues/73), milestone 0.13.0. The research behind it, with sources
and every edge case worked through:
[2026-12-14-keyboard-layouts-research.md](2026-12-14-keyboard-layouts-research.md) ("the report" below; §n are its
sections). Follow-up for other layouts: [#78](https://github.com/dmytrobsp/ttyak/issues/78).

Approved by the maintainer on 2026-12-14. Plan: [2026-12-14-milestone-0.13.0.md](../plans/2026-12-14-milestone-0.13.0.md).

## Intent

The maintainer writes work messages in Ukrainian and Russian and uses ttyak daily (kitty on Hyprland). With a
Cyrillic layout active the terminal sends `й` where `q` was meant; ttyak matches bindings by character, so no shortcut
fires, and switching back to EN just to operate the messenger is tedious. The maintainer: "what i would prefer is for
the app to keep interacting with a keyboard as if it was still in EN layout even when its switch to another language".
Text typed into the composer, filters and dialogs stays in the real layout.

The maintainer asked that re-binding and every edge case be accounted for (hence the report).

**Done means:** with a Russian or Ukrainian layout active, every default shortcut and every user binding written with
Latin keys works as in EN — plain letters, Shift letters, Ctrl/Alt combinations and leader sequences, in NORMAL, in
dialogs and in the composer's Ctrl/Alt keys — on Linux, macOS and Windows; typed text is unchanged; a user's own
binding of a Cyrillic key wins over the translation; Latin layouts (AZERTY, QWERTZ, Dvorak, Colemak, AltGr layouts)
behave exactly as today.

## Goals

1. Shortcuts by key position in Russian and Ukrainian (PC) layouts, **on by default, with a switch in F6** (the
   product convention that every new behaviour can be switched off in F6; the maintainer confirmed it for this one on
   2026-12-14: "yes, it should be a setting - turned on by default").
2. Use the physical key where the terminal or the OS reports it (kitty protocol base-layout key; the Windows scan
   code); a built-in table otherwise.
3. One clear precedence rule for re-bound keys (below).
4. No change at all for Latin layouts and for typed text.
5. Ctrl+Shift+letter becomes its own key in kitty-protocol terminals (a side effect of goal 2, accepted as a fix).

## Non-goals

- Layout detection and non-US Latin layouts next to Cyrillic (German + Russian: US positions for now), tables for
  other scripts, opt-in tables (Belarusian, Apple Ukrainian, Greek), choosing which tables apply: all in #78.
- Translating ASCII punctuation by position (§7.6): the US-`/` key in Russian types `.` and stays `.`; `/` and `?`
  match by the character typed (`?` is Shift+7 there and works).
- Kitty protocol flag 8 ("report all keys as escape codes") — too costly for text input (§2.3).
- Backtracking for user sequences that mix Cyrillic and Latin prefixes (§7.3, case 34).
- AltGr on Windows being read as Ctrl+Alt: its own issue, [#76](https://github.com/dmytrobsp/ttyak/issues/76) (but
  see the Windows modifier guard below, which this work needs anyway).

## Anti-goals (a failure even if shortcuts work)

- A Cyrillic letter typed into the composer, a filter, the switcher, search, the picker, the prefs filter or the save
  folder field comes out as a Latin letter or triggers an action.
- An AZERTY, QWERTZ, Dvorak or Polish-programmer user's shortcut changes meaning.
- An existing `keys.toml` changes meaning.

## Constraints

- crossterm is vendored (`vendor/crossterm`, 0.29.0 + a marked patch; `TTYAK-PATCH.md`). Every changed line is marked
  `// ttyak:` and the patch file explains it.
- Windows must compile and its key path is covered by tests; macOS through the same Unix parser.
- Never `cargo fmt`; TDD; the whole `cargo test` before each commit.

## Approaches considered

1. **Kitty protocol base-layout key only.** Exact for any layout, but only for Ctrl/Alt keys (plain letters are sent
   as text unless flag 8), only in kitty, Ghostty, iTerm2, Konsole 26.08+ and foot with a Latin first layout; nothing
   in Alacritty, VTE, xterm, Terminal.app, tmux, zellij. Alone it does not solve plain letters anywhere.
2. **A built-in table only** (Cyrillic letter → US key on the same position). Works in every terminal and for plain
   letters, but guesses: wrong for phonetic layouts' Ctrl keys, and blind to the layout actually active.
3. **Layered (chosen):** the physical key when the terminal or OS gives it, else the table; translation only for
   non-Latin letters; exact match first. It is the only one that covers plain letters everywhere *and* is exact where
   exactness is available. Chosen by the maintainer on 2026-12-14 after the research.

## The design

### What gets translated

Only a key press whose character is a **letter outside the Latin script** (`char::is_alphabetic` and not in the Latin
or Common blocks listed in §6), or `№`. ASCII, Latin letters (é, ą, ß), digits and everything else are never
translated. This one rule is what keeps Latin layouts as they are.

### Candidates and precedence

For each key press ttyak builds an ordered list of candidates:

1. **typed** — the key as reported (`Key::from_event`). Always first.
2. **translated** — only when typed is a Char that qualifies (above):
   - (a) the base-layout key from the terminal (kitty flag 4) or from the Windows scan code, with Shift applied
     through a fixed US shift map (`q`→`Q`, `/`→`?`, `[`→`{`, `1`→`!`), and the same Ctrl/Alt;
   - (b) otherwise the table entry, with the same Ctrl/Alt.
   - When both exist and differ, (a) wins.

`Keymap::press` tries `pending + [candidate]` for each candidate in order, with the existing lookup across all active
contexts; **the first candidate that resolves to anything (an action, or the start of a longer sequence) wins**.
Default bindings never contain Cyrillic, so an exact match on `й` is always the user's own binding: it wins even over a
more specific context's default `q` (case 2). Pressing `q` in EN never reaches a `й` binding (case 3).

- **Sequences:** each position is resolved against the stored resolved prefix, so EN→UA and UA→EN both work
  (`Space с` then `x`; `Space c` then `ч`). `Pending.keys` holds the candidate that won, `Pending.typed` the key
  pressed.
- **The leader** is compared per candidate, inside the candidate's turn. The insert-mode guard stays: a plain key is
  never a leader while typing.
- **Text guard:** no translated candidate for a plain text key (no Ctrl/Alt) when nothing is pending and the input
  target types. Add `App::typing()`: mode Insert, `overlay().types_text()`, `prefs.filter_focused`, `save.editing`,
  the mover naming. By construction text contexts cannot bind a plain first key anyway (§8.2); the guard keeps it so.
  Ctrl/Alt keys and mid-sequence keys translate everywhere (Ctrl+в = Ctrl+d in the composer; `Ctrl+Space р м`).
- **Confirm dialogs:** `н` = `y` confirms (case 18) — intended; destructive dialogs become confirmable in UA.

### The table

Russian + Ukrainian PC, letters only, both cases, conflict-free together (§5.2): unshifted and Shift forms map to the
US unshifted/shifted key (`П`→`G`, `Х`→`{`, `Ъ`/`Ї`→`}`, `Ж`→`:`, `Э`/`Є`→`"`, `Б`→`<`, `Ю`→`>`, `Ё`→`~`, `Ґ`→`|`,
`І`→`S`), plus `№`→`#`. No ASCII in the table. Generate it from (and test it against) the XKB rows `ru(winkeys)` and
`ua(unicode)` named in §5.1 rather than typing it by hand; the data-driven shape (`&[(char, char)]` per layout) is what
#78 will extend.

### crossterm patches

- **Unix** (`src/event/sys/unix/parse.rs` `parse_csi_u_encoded_key_code`): read `code[:shifted[:base]]`, empty shifted
  field allowed (`1081::113`), whether or not Shift is down; expose the base key on `KeyEvent` following upstream PR
  crossterm-rs/crossterm#1074 (`base_layout_code`, left out of `PartialEq`/`Hash`), and keep "Shift was down" next to
  it, since crossterm clears SHIFT when it substitutes the shifted key (§9.1).
- **ttyak's terminal setup** (`terminal.rs`): push `DISAMBIGUATE_ESCAPE_CODES | REPORT_ALTERNATE_KEYS` (flags 1|4).
  This also fixes the regression the report found: under flag 1 alone kitty, foot, Ghostty and Alacritty report
  Ctrl+й as Ctrl+й, where legacy mode sent Ctrl+q.
- **Windows** (`src/event/sys/windows/parse.rs` `parse_key_event_record`): fill the same field from
  `wVirtualScanCode` through a fixed PC-101 table (alphanumeric block: sc 02–0D, 10–1B, 1E–29, 2B–35, 56; extended keys
  told apart by `ENHANCED_KEY`), with "Shift was down". Leave `Char(..)` as the active layout's character. On Windows
  this gives position-exact translation for plain letters too. Fix the 2-element `utf16_buf` (l.147) on the way.
- **Windows modifier guard:** a non-ASCII character with both CONTROL and ALT is AltGr text; never translate it.
- `TTYAK-PATCH.md` gains both parts and the upstream status (#1074, #968 open).

### The setting

- In `keys.toml`, at the top level next to `leader` and `insert_leader` (the maintainer, 2026-12-14: "why new section
  when we already have `keys`?"): `shortcuts_by_position = true`, the default when absent (the builder may pick a
  better key name). F6 → Keys shows and toggles it like the leaders, written through `keys_file::apply` with a new
  `Change` variant (only that line changes; comments and order stay); `ctl keys-template` documents it. Its F6 text
  goes through `tr` and says what it does: in Russian and Ukrainian layouts, shortcuts follow the key's position as in
  EN; typed text is not affected.
- **Off** means no translated candidate at all (neither the base key nor the table): ttyak matches by character as
  before. The kitty flags stay 1|4 either way (the Ctrl+Shift change does not depend on it); the crossterm patches
  stay (they only add a field).
- It is read where the candidates are built, so a change in F6 applies to the next key press without a restart.
- The wiki's Rebinding keys page describes it.

### Places outside `Keymap::press`

- `which_key::handle_key` — Ctrl+D/U paging is hard-coded: use the candidates.
- `menu::item_for_key` — compares a `Key` with `run_keys`: try the candidates.
- `record_key` (F6 → Keys): pressing `й` records `q` (the maintainer's call, 2026-12-14), so the binding works in both
  layouts. To bind `й` literally the user edits `keys.toml`.

### What is shown

- Help, F6 → Keys and which-key's list show bindings as written: US labels (and a user's `й` as `й`). Unchanged.
- The which-key title and showcmd show the **resolved** keys, so `␣c conversation` matches the list; `Pending.typed`
  stays only to tell Space from Ctrl+Space for the leader (§7.8).
- "Not bound here" shows the typed key and its translation when there was one: `␣ с ч (c x) is not bound here`.

### Docs

- The wiki's keys and rebinding pages: shortcuts follow the key's position in Russian/Ukrainian layouts; Latin layouts
  use the printed letter; a binding to a Cyrillic letter wins in that layout; `/` and `?` go by the character.
- Troubleshooting: keep a Latin layout in the system's list (a lone Cyrillic layout makes some terminals drop Ctrl,
  case 27); foot sends the physical key only when the first layout is Latin.
- Release notes: Ctrl+Shift+letter is now its own key in kitty-protocol terminals; the new F6 switch.

## Testing

- Unit: the crossterm parser cases of §9.1 (`CSI 1081::113;5u`, `CSI 1081:1049:113;6u`, `CSI 1081::113;3u`,
  `CSI 97;5u`, `CSI 1081;5u`); the Windows scan-code path with synthetic records; the table against XKB rows; the
  37 edge cases of §7.7 that can be unit-tested, as `Keymap` and event-loop tests (precedence, sequences both ways,
  leader, text guard per typing target, confirm dialog, AZERTY `a`, AltGr `ą`, which-key paging, menu keys, recording).
- Live (fake home, test profile, `live-testing.md`):
  - kitty in the Hyprland VM: plain, Shift, Ctrl, Alt in NORMAL and composer, a leader sequence switching layout
    midway, Ctrl+Shift+letter;
  - a sway instance with foot (`us,ua` and `ua,us`) and GNOME Terminal (legacy path);
  - Windows Terminal with Russian and Ukrainian layouts on the Windows box (claim);
  - Terminal.app with Ukrainian in the macOS VM (claim);
  - an AZERTY sanity check in kitty.
  Each records LIVE/UNIT/NOT honestly.

## Left to the builder

- The exact field shape on `KeyEvent` (one `Option` carrying key and shift, or two fields), as long as it matches
  #1074's name and equality choice.
- Where the candidate list is built (a new `tui/layout.rs` is suggested, §9.3) and how `typing()` is passed down.
- Whether `Pending.typed` keeps its name.
- How the table is generated (a build-time or test-time check against XKB files is not required on machines without
  them: commit the table and a test that pins it).

## Answers for the builder

From the builder's read (2026-12-14). Rulings are the controller's, each with what it costs if wrong.

1. **Where the crossterm tests run** (ruling). The vendored crate is outside the workspace and its tests run by hand
   from a copy (`TTYAK-PATCH.md`), as for the earlier patch: the Unix parser cases are tested there, run by hand on
   Linux, and recorded in the ledger. The Windows scan-code → US table is a pure function in the patch, compiled on
   every platform (no `cfg(windows)` around the table itself), so the same by-hand run on Linux covers it; only the
   few lines that read the console record are Windows-only, and they are proven by the live Windows check and by the
   whole `cargo test` run in a Windows clone at the milestone's end. No CI change, no public API beyond #1074's field.
   Costs, if wrong: a Windows-only slip in those few lines found live rather than by a unit test.
2. **macOS Ukrainian** (ruling). "Done" means the Ukrainian PC layout ("Ukrainian – PC" on macOS). Apple's own
   "Ukrainian" swaps и and і (§4, §5.1): in Terminal.app, where only the table applies, US `s` and `b` come out
   swapped with it. That is a known limit, written on the wiki's troubleshooting page; the Apple table is #78. The live
   check in Terminal.app uses "Ukrainian – PC". Costs, if wrong: a macOS user of Apple's layout gets two keys swapped
   until #78.
3. **Screens before the TUI** (ruling). In scope as one small task: the profile chooser (`pick.rs`: `j`, `k`, `/`,
   Ctrl+C) and the sign-in watcher (`login_watch.rs`: Ctrl+C) use the same candidate helper (the base key or the
   table), without the keymap; the switch is read from `keys.toml` there too. Costs, if wrong: a small task's work.
4. **What "off" turns off** (the maintainer, 2026-12-14). The builder's read asked whether off should drop the
   terminal's exact base key too, or only the table's guessing. The maintainer chose **everything**: off means no
   translated candidate at all, as written above — ttyak then matches by character only. (Known consequence, accepted:
   with the switch off, Ctrl/Alt shortcuts in a Cyrillic layout do not work in kitty-protocol terminals.)
