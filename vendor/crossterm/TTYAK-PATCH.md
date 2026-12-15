# ttyak's patch to crossterm 0.29.0

This folder is crossterm 0.29.0 exactly as published on crates.io, plus the changes below. Every changed
line is marked `// ttyak:`. `Cargo.toml` at the root of ttyak points at it with
`[patch.crates-io] crossterm = { path = "vendor/crossterm" }`. The crate is MIT (`LICENSE` here).

## Why

A terminal with SGR mouse reporting (`CSI < Cb ; Cx ; Cy M/m`) sends the mouse's side buttons as buttons 8
and 9 (`Cb` 128 and 129, plus 32 for a drag). crossterm 0.29's `parse_cb` answers those with a parse error,
so the event is lost and ttyak never sees "back" or "forward". browsers and X11/Wayland call button 8 back
and button 9 forward.

Also: kitty answers a clicked desktop notification with an OSC reply (`ESC ] 99 ; … ESC \`). crossterm has no OSC
parsing, so it read that as Alt+] followed by the typed characters `99;…` and a stray `\`. ttyak needs the reply
as one event (Task 9 of 0.12.0).

## What changed

- `MouseButton` (`src/event.rs`) gains `Back` and `Forward`, and `Button10` and `Button11` (named by their SGR
  button number, as the mouse has no common name for them).
- `parse_cb` (`src/event/sys/unix/parse.rs`) decodes buttons 8 and 9 as `Down`, buttons 10 and 11 (`Cb` 130 and 131)
  the same, and all four as `Drag` with the motion bit; the release (`m`) turns `Down` into `Up` as for the other
  buttons. Button 12 and up (`Cb` 192 and up) still fail. ttyak ignores 10 and 11 on purpose.
- `Event::Osc(String)` (`src/event.rs`): the payload between `ESC ]` and its end (BEL or `ESC \`), both left out. Only
  the Unix backend produces it; the Windows backend never does, so it compiles unchanged. `Event` is no longer
  `Copy` without the `bracketed-paste` feature (it carries a `String`; ttyak uses the default features, where it
  was not `Copy` already).
- `parse_event` (`parse.rs`): `ESC ] 9` starts an OSC, read to BEL or `ESC \` (`None` until then). `ESC ]` with no more
  input pending stays Alt+], as does `ESC ]` and any other byte.
- Only kitty's notification report is read: `ESC ] 99 ;` then printable ASCII without space (`0x21..=0x7E`), ended by
  BEL or `ESC \`, at most 256 bytes in all. `advance_bytes` (`parse.rs`, shared by the two readers `source/unix/mio.rs`
  and `tty.rs`, which used to have the loop each) gives an OSC up on the first byte that cannot belong to it (anything
  not `99;` right after `ESC ]`, a control byte, space, non-ASCII, an `ESC` not followed by `\`, the 257th byte) and
  also when the read ends with the OSC incomplete and nothing more to read (so `parse_osc` never sees more than 256
  bytes and has no length check of its own). Giving up means the `ESC ]` is Alt+] and every byte after it is fed
  again as ordinary input, so nothing is lost and nothing is swallowed: a stray `ESC ] 9 9 ; h` is Alt+], `9`, `9`,
  `;`, `h`, and a mouse report or arrow after a stray OSC stays a mouse report or an arrow.
- Known limit: a reply whose first read ends before its end (for instance right after `ESC ]`, or `ESC ] 99 ; i=1`) is
  not read as one; it comes out as Alt+] and typed characters, as before the patch. kitty writes a reply in one go,
  so this is rare. (Reads that fill the 1 KiB buffer are the exception: more is known to wait, so the OSC is held.)
- Unit tests: `osc_replies_become_events`, `alt_bracket_is_still_a_key`, `an_osc_split_across_reads_waits_for_its_end`,
  `a_stray_osc_gives_back_what_it_held`, `the_longest_reply_is_read_and_a_longer_one_given_back` (`parse.rs`);
  `Parser::advance` in `mio.rs`: `esc_bracket_and_a_key_is_alt_bracket_and_the_key`,
  `an_st_split_between_esc_and_backslash_is_one_osc`, `a_stray_osc_then_typing_loses_nothing`.
  ttyak ignores the event for now (`an_osc_reply_is_no_key_and_changes_nothing`).
- A unit test for the SGR sequences: `test_parse_csi_sgr_mouse_side_buttons` (buttons 8 to 11: down, release, drag;
  button 12 still fails).
- Upstream's colour tests (`src/style/types/colored.rs`) take turns on the process-wide colour switch (a test-only
  mutex, `colour_switch`), and the ANSI parse test turns colours on for itself: run in parallel, one test turned colours
  off while another formatted, so `test_parse_ansi_fg`/`_bg` failed about every other run (and with `NO_COLOR` set
  where they run, they could fail every time). Tests only; the library is as published.
- `#![allow(unused_parens)]` in `src/lib.rs`: upstream has one needless pair of parentheses
  (`terminal/sys/unix.rs`). cargo hides warnings of registry crates but shows those of path crates, so
  without it every ttyak build would warn. Left the code as published.
- Files: `.cargo-ok`, `.github/` and `.travis.yml` of the registry copy are left out, as for rtc-turn.
  `src/event.rs` and `parse.rs` keep their CRLF line endings, so a diff shows only the patch.
- Nothing else in this part. The Windows backend never builds the new variants (its console events carry no side
  buttons, no OSC), so this part leaves it unchanged (the base-layout key below changes it). ttyak's own tests are
  `the_mouses_side_buttons_go_back_and_forward` and `the_mouses_buttons_10_and_11_do_nothing`.

## The base-layout key (0.13.0, #73)

Why: with a Russian or Ukrainian layout active, Ctrl+й reaches ttyak as `Ctrl+й` under the kitty protocol, so no
shortcut fires. Under kitty's "report alternate keys" flag (4) the terminal adds the key at the same position in the
US (PC-101) layout, `CSI 1081::113;5u`, and crossterm 0.29 threw it away. ttyak's design:
`docs/superpowers/specs/2026-12-14-keyboard-layouts-design.md`.

- `KeyEvent` (`src/event.rs`) gains `base_layout_code: Option<KeyCode>` (the name of upstream PR
  crossterm-rs/crossterm#1074, open; issue #968, open) and `base_layout_shift: bool` (Shift was held: crossterm clears
  `SHIFT` when it puts the shifted key into `code`, so without it `Ctrl+Shift+й` could not be told from `Ctrl+й` by its
  base key). Both are `None`/`false` from every `KeyEvent::new*` and from `From<KeyCode>`, and both are left out of
  `PartialEq` and `Hash` (as #1074 does), and out of `PartialOrd` too (written out by hand now, as derived but without
  them), so every comparison of keys behaves as before. They do take part in serde's (de)serialising, under the
  `serde` feature, which ttyak does not use. `with_base_layout_code(base,
  shift)` sets them (#1074 has the builder with one argument).
- `parse_csi_u_encoded_key_code` (`src/event/sys/unix/parse.rs`) reads the alternate keys by position,
  `code[:shifted[:base]]`: the shifted field may be empty (`1081::113`, which used to lose the base) and is skipped
  whether or not Shift is down. The shifted key still replaces `code` only with Shift down, as before. The base key is
  a functional key (by the same table as the code) or a character.
- ttyak asks the terminal for flags 1|4 (`crates/ttyak/src/tui/terminal.rs`) and builds its candidate keys from the
  two fields (`crates/ttyak/src/tui/layout.rs`).
- Unit tests: `test_parse_csi_u_keeps_the_base_layout_key` (`CSI 1081::113;5u`, `CSI 1081:1049:113;6u`,
  `CSI 1081::113;3u`), `test_parse_csi_u_without_a_base_layout_key` (`CSI 97;5u`, `CSI 1081;5u`, `CSI 97:65;6u`).
- Windows: `parse_key_event_record` (`src/event/sys/windows/parse.rs`) fills the same two fields from the console
  record: the base key from `wVirtualScanCode` through `pc101_us_key` (unless `ENHANCED_KEY` is set: extended keys
  reuse scan codes), Shift from `SHIFT_PRESSED`. `code` stays the active layout's character, as before. Windows has no
  kitty protocol, but every record carries the scan code, so the base key comes with plain letters too (as Windows
  Terminal computes its own kitty base key, `getKittyUSBaseKey`). Alt codes and surrogate pairs get none.
- `pc101_us_key(scan_code) -> Option<char>` (new file `src/event/sys/pc101.rs`, a `pub(crate)` module of Windows key
  helpers compiled on every platform, so their tests run on Linux): the unshifted US key of scan codes 02–0D, 10–1B,
  1E–29, 2B–35 and 56 (the ISO key, `\`); `None` for the rest. Tests: `scan_codes_give_the_us_key_at_that_position`,
  `every_row_in_full`.
- `get_char_for_key`: `let mut utf16_buf = [0u16, 16];` was a 2-element array; now `[0u16; 16]` (upstream #1092).
- AltGr on Windows (ttyak #76, upstream issue #820 and its open PR #937): Windows reports AltGr as left Ctrl + right
  Alt, so German AltGr+q came as `@` with Ctrl and Alt, which an application takes for a shortcut and never types.
  `parse_key_event_record` now reports a printable character typed with Ctrl and Alt (`altgr_text` in `pc101.rs`) as
  text: Ctrl and Alt removed (Shift kept), and no base key (the scan code's US key is not what AltGr typed). Any
  Ctrl+Alt that the layout turns into a printable character is text, as Windows itself types it; a Ctrl+Alt shortcut
  on a key that types nothing there comes with a control code or none, takes the `get_char_for_key` path and keeps its
  modifiers. (PR #937 instead adds an `ALTGR` modifier and keeps state between records.) Test:
  `altgr_text_is_a_printable_character_with_ctrl_and_alt`.
- The Windows glue: `parse_key_event_record` finds the key's code as before and hands the rest to
  `windows_key_event` (`pc101.rs`, built everywhere): the base key from the scan code unless `ENHANCED_KEY`, Shift
  from `SHIFT_PRESSED`, AltGr text as text when the code is the record's own printable character. Tests:
  `a_windows_record_becomes_a_key_event` (`pc101.rs`, runs anywhere) and, with synthetic `KEY_EVENT_RECORD`s through
  `crossterm_winapi::InputRecord`, `altgr_text_and_the_base_key_from_console_records` (`windows/parse.rs`, Windows
  only: German AltGr+q, Russian Ctrl+й, Shift+п, the keypad's `/`, an arrow).

The crate is not a member of ttyak's workspace, so its own tests (which need dev-dependencies ttyak does
not have) are not run by `cargo test`; run them from a copy outside the workspace: copy this folder to a scratch
folder and run `cargo test --lib` there (and `cargo test` for the doc tests too: two of `src/lib.rs`'s examples,
`event (line 273)` and `(line 314)`, fail to compile since `Event::Osc` was added, as their `match` does not cover it).
The Windows backend's tests are built there with `cargo test --lib --no-run --target x86_64-pc-windows-gnu`; the
test binary (`target/x86_64-pc-windows-gnu/debug/deps/crossterm-<hash>.exe`) runs in a Windows clone
(`docs/agents/live-testing.md`, "Windows in a clone": push it, `exec` it; no account needed).

## When to drop it

When a crossterm release decodes SGR buttons 8 and 9 (with variants ttyak can match; adjust
`crates/ttyak/src/tui/event_loop.rs` if they are named differently), has an OSC event, the base-layout key (#1074;
ttyak's `crates/ttyak/src/tui/layout.rs` reads `base_layout_code`, and needs "Shift was held" too, also on Windows)
and AltGr text on Windows (#820). Then delete this folder and the `[patch.crates-io]` entry. Also when ttyak moves to
a `ratatui` / `ratatui-image` that needs a newer crossterm: the patch then no longer applies (cargo warns that it is
unused), so check whether that release has the fix, and if not, vendor and patch the new version the same way.
