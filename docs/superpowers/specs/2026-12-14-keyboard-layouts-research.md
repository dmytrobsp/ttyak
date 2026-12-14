# Shortcuts in non-Latin layouts: research report for ttyak

Date: 2026-12-14. This was read-only research. Nothing was built, run or edited in the repository, and nothing was
checked live.

Labels used on claims:
- **V**: verified by reading the source.
- **D**: documented by the project.
- **I**: inferred, not confirmed.

Terminal sources were read from each project's master on 2026-12-14 (the copies were scratch files, not kept);
file and line references below are to those revisions. Issue: [#73](https://github.com/dmytrobsp/ttyak/issues/73);
the design built on this report: [2026-12-14-keyboard-layouts-design.md](2026-12-14-keyboard-layouts-design.md).

Example used throughout: the key at US `q` position. In ЙЦУКЕН it types `й` (U+0439 = 1081); `Й` = 1049; `q` = 113.

---

## 0. The answer in brief

- **Translate a key only when it produced a letter outside the Latin script.** Translation is never applied to ASCII,
  Latin letters (é, ą, ß) or text being typed. That one rule keeps AZERTY, QWERTZ, Dvorak, Colemak and AltGr layouts
  exactly as they are today. Those users get shortcuts by the printed character.
- **The translation comes in layers.** Each layer is used only when the one before it has nothing:
  1. **The base-layout key the terminal reports.** This is the kitty protocol's third sub-field; ttyak would request
     flag 4 and patch crossterm to keep the field. On Windows the console record's scan code plays the same part,
     through a fixed PC-101 table. crossterm reads that scan code today and throws it away. **Windows is currently
     the worst case:** Ctrl+й arrives as `Ctrl+й`, so no Ctrl shortcut works in a Cyrillic layout. It also becomes
     the best case: the scan code is there for plain letters too.
  2. **A built-in fallback table** from layout character to the US key in the same position. It covers the ЙЦУКЕН
     family: Russian and Ukrainian by default, Belarusian on request.
- **Precedence:** an exact match on the character pressed wins (a user's `й` binding). Then the translated US key.
  Then nothing. This is applied per key position inside a sequence, with no context getting priority over the exact
  match.
- **Text stays untouched by construction.** A plain key in a typing context resolves to nothing today; text is
  inserted from `k.code`, which translation never changes. Ctrl and Alt combinations translate everywhere, and so do
  plain letters in the middle of a sequence (`Ctrl+Space р м`).
- **Plain letters with no modifier use the table only.** Terminals send an unmodified `й` as text and include no base
  key unless "report all keys as escape codes" (flag 8) is on. Flag 8 costs too much (§2.3), so it is not
  recommended, or at most only while no text field has focus.

---

## 1. How terminals report a key pressed in a non-Latin layout

### 1.1 The shared Linux mechanism: the "Control fallback"

- **libxkbcommon (V).** `src/state.c` `get_one_sym_for_string()` backs `xkb_state_key_get_utf8/utf32`. When Ctrl is
  active and not consumed and the keysym is above 127, it scans **all layouts in the user's keymap**. It takes the
  first ASCII symbol on that key and applies the Ctrl transform. So `Ctrl+й` gives `"\x11"`, but only if *some*
  layout in the user's list is Latin. With a lone `ru` layout it gives `"й"` and Ctrl is lost.
- **libX11 (V).** `XLookupString` does the same: `src/xkb/XKBBind.c`, with `XkbLC_ControlFallback` set by default in
  `XKBUse.c`.
- **Consequence for ttyak (I).** With a lone Cyrillic layout, several legacy terminals deliver Ctrl+й as a bare `й`
  with no modifier. ttyak cannot recover from that: it would treat the key as text or as a plain letter. Typical
  setups (`us,ru,ua`) are not affected.

### 1.2 Per terminal

Sequences are written as `CSI …u`. "flag 1" is disambiguate and "flag 4" is report alternate keys.

| Terminal | Plain / Shift й | Ctrl+й legacy | Alt+й legacy | Kitty protocol | Base key under 1\|4 for Ctrl+й | Where the base key comes from |
|---|---|---|---|---|---|---|
| **kitty** | text `й` / `Й` | **0x11** whatever the layouts (it re-encodes with the base key; `kitty/key_encoding.c` `encode_key()` ~436–466) (V) | **ESC q** (V) | yes, since 0.20 (D) | `CSI 1081::113;5u` (V) | a separate libxkbcommon *default* keymap, normally `us` (`glfw/xkb_glfw.c` `load_keymaps`). With `ua,us` it is still US `q`. (I) `XKB_DEFAULT_LAYOUT=ua,us` in the environment would make it Cyrillic. |
| **foot** | text | 0x11 if a Latin layout exists, else `CSI 27;5;1738~` (`input.c` `legacy_kbd_protocol`) (V) | **ESC й** (V) | yes, 1.10.2/1.10.3 (D) | `CSI 1081::113;5u` **only if layout 0 is Latin** (V) | `xkb_keymap_key_get_syms_by_level(keymap, key, 0, 0)`: **layout index 0 of the user's keymap** (`input.c` ~1437). With `ua,us` no base key is sent at all. |
| **Ghostty** | text | **0x11** (`src/input/key_encode.zig` `ctrlSeq()` falls back to the physical key; the comment names Cyrillic) (V) | **ESC й** (V) | yes (I: since 1.0) | `CSI 1081::113;5u` (V) | the **physical key** (W3C code), so always US (V) |
| **WezTerm** | text | **0x11**: the window layer swaps in the symbol from a fallback `us` keymap when Ctrl, Alt or Super is held (`window/src/os/x11/keyboard.rs`, "allows CTRL-C to work for users of cyrillic layouts") (V) | **ESC q** (I) | **off by default**: `enable_kitty_keyboard = false` (D) | `CSI 113;5u`. The key is already `q`, so the Cyrillic identity is gone and no base key is sent (V). | physical key (V) |
| **Alacritty** | text | 0x11 if a Latin layout exists (winit `text_with_all_modifiers` uses `xkb_state_key_get_utf8`) (V) | **ESC й** (V) | yes (I: since 0.13) | `CSI 1081;5u`, **no base key ever**: "Base layouts are ignored, since winit doesn't expose this information yet" (`keyboard.rs` `try_build_textual`) (V) | — |
| **GNOME Terminal / VTE** | text | 0x11 if a Latin group exists (`src/widget.cc` `key_event_translate_ctrlkey()` tries groups 0–3) (V) | ESC й (V) | **no** (V) | — | — |
| **Konsole** | text | 0x11 if a Latin layout exists (Qt `lookupString`) (V) | ESC й (V) | **yes, merged to master 2026-05-10**, profile option `KittyKeyboardEnabled` default true (V). (I) first release 26.08. | Ctrl+й gives `CSI 113;5u`: Qt already replaced the key with a Latin keysym. Alt+й gives `CSI 1081::113;3u` (V). | a separately compiled explicit `us` keymap (V) |
| **xterm** | text | 0x11 if a Latin group exists (`XLookupString` fallback) (V) | ESC й with `metaSendsEscape`, else a bare `й` with Alt lost (V/I) | **no** (V). modifyOtherKeys=2 gives `CSI 27;5;113~` (I) | — | — |

The Windows, macOS, tmux and zellij rows are in §3, §4 and §1.3.

### 1.3 Multiplexers

**tmux** (latest 3.8a):
- **No kitty protocol in either direction (V).** `tty-keys.c:1087-1110` accepts only digits and `;` in CSI, so a `:`
  sub-field can't even be parsed. It has extended keys, and since 3.5 it asks the outer terminal for modifyOtherKeys
  2.
- **What an app inside tmux gets, with kitty outside (I).** tmux never pushes kitty flags, so kitty stays in legacy
  mode. Ctrl+й arrives as 0x11 (Ctrl+q), Alt+й as ESC q, and й as UTF-8.
- **No base key ever reaches the app.**

**zellij** (latest 0.46.1):
- **Outer side (V).** It pushes kitty flag **1 only** (`zellij-client/src/lib.rs:62`).
- **Pane side (V).** It re-encodes keys from `KeyWithModifier`, and `serialize_kitty` writes only `CSI code;mods u`.
  Base keys are dropped.
- **What an app inside zellij gets (I).** Ctrl+й arrives as `Ctrl+й`, so **the table is needed for Ctrl too**.

Under both multiplexers ttyak relies on the table (and, in tmux, the terminal's own legacy latinising).

### 1.4 What this means for ttyak

- **Ctrl+letter** already works in legacy mode in almost every Linux terminal, provided a Latin layout is in the
  list. crossterm parses 0x11 as `Ctrl+q` (`parse.rs` `parse_event`, bytes `0x01..=0x1A`).
- **ttyak today is the exception (V).** It pushes the kitty protocol with **flag 1 only** (`terminal.rs` ~138). Under
  flag 1, kitty, foot, Ghostty and Alacritty send `CSI 1081;5u`, which crossterm reads as `Ctrl+й`. So **turning the
  protocol on made Ctrl shortcuts in a Cyrillic layout worse** than legacy mode in those terminals. Under flag 1|4
  kitty, foot (Latin layout first) and Ghostty add the base key `113`.
- **Alt+letter** is split. kitty and WezTerm send ESC q (→ `Alt+q`). Everyone else sends ESC й (→ `Alt+й`), so it
  needs the base key (protocol 1|4) or the table.
- **Plain and Shift letters** arrive as text (`й`, `Й`) in every terminal unless flag 8 is on. **Only a table helps
  here** (§5).

---

## 2. The kitty protocol's base-layout key

### 2.1 What the spec says (D: https://sw.kovidgoyal.net/kitty/keyboard-protocol/)

- **Base key.** "The *base layout key* is the key corresponding to the physical key in the standard PC-101 key layout.
  So for example, if the user is using a Cyrillic keyboard with a Cyrillic keyboard layout pressing the ctrl+С key
  will be ctrl+c in the standard layout. So the terminal should send the *base layout key* as `99`."
- **Shifted key.** "the shifted key must be present only if shift is also present in the modifiers". A base key
  without a shifted key uses an empty sub-field: `CSI unicode-key-code::base-layout-key`.
- **Flag 4 is only an add-on.** "only key events represented as escape codes due to the other enhancements in effect
  will be affected by this enhancement." **Flag 4 never turns text into an escape code.**
- **Flag 1 (disambiguate).** It encodes "Esc, alt+key, ctrl+key, ctrl+alt+key, shift+alt+key" as `CSI u`. "Key events
  that result in text are reported as plain UTF-8 text". Enter, Tab and Backspace stay legacy.
- **Flag 8.** "turns on key reporting even for key events that generate text … text will not be sent, instead only
  key events are sent". Modifier key presses are reported too, and Enter, Tab and Backspace become `CSI u`.
- **Flag 16 (associated text).** It is "undefined if used without" flag 8.
- **IME.** It "depends on the OS, keyboard layout, IME system in use". Key number 0 marks a pure text event.
- **When the base key is sent.** The spec does not restrict it. In practice (V) kitty, foot and Ghostty send it only
  when it differs from the key code (and from the shifted key). Unmodified keys are text under flags 1|4, so no base
  key is sent for them.

### 2.2 Which terminals give a correct base key

| Terminal | Correct base key? |
|---|---|
| kitty | Yes (V) |
| Ghostty | Yes (V) |
| Konsole ≥ 26.08 | Yes for Alt. Ctrl comes already latinised (V). |
| WezTerm | Not needed: Ctrl and Alt come already latinised, but the protocol is off by default (V). |
| foot | Only when the first XKB layout is Latin (V). **The maintainer's Hyprland layout order matters:** `us,ua,ru` works; `ua,us` sends no base key. |
| Alacritty | Never (V) |
| VTE | No protocol |
| xterm | No protocol |

### 2.3 Can the base key be had for unmodified letters without breaking text input?

Only with flag 8, plus flag 16 for the text. crossterm 0.29 has no flag 16: it is commented out at `event.rs:309` and
`parse.rs:387`. Here is what flag 8 would cost ttyak:

1. **Typing.**
   - Every printable key arrives as `CSI 1081::113u`. Text has to be rebuilt from the key code or the shifted key.
   - **CapsLock breaks:** kitty reports CapsLock as a modifier bit and keeps the key code lowercase. Without flag 16
     the composer would type `й` while CapsLock is on.
   - Layout-specific level 3 and AltGr text would need the associated text too.
2. **IME and compose.** Committed text arrives as text (key 0 or plain UTF-8). This depends on the terminal and is
   untested.
3. **Lone modifier and lock key presses become events (V for kitty, foot, Ghostty, Alacritty, Konsole).**
   - ttyak's `hold_sequence` would see `Shift` pressed in the middle of `<leader> c M`, find it "not bound here" and
     **abort the sequence**. Every pending-sequence path would have to ignore `KeyCode::Modifier` and the lock keys.
   - A CapsLock used as the layout switch (`ISO_Next_Group`) is dropped by kitty and foot (V). (I) Ghostty and WezTerm
     may report it as CapsLock `57358`.
4. **Enter, Tab, Backspace and Esc** all come as `CSI u`. crossterm maps them, but this changes Shift+Enter and
   Ctrl+Backspace handling. It needs a test pass.
5. **Release and repeat.** Repeat comes as press without flag 2; ttyak ignores Release already.
6. **Paste.** Bracketed paste is not affected.

**A variant that limits the cost (I): switch flags by mode.** ttyak could push `1|4|8` only while keys cannot type
(NORMAL panes, non-typing dialogs) and pop back to `1|4` when a text field takes focus. The kitty protocol has a flag
stack for this: `CSI > flags u` / `CSI < u`, or `CSI = flags ; 1 u`.
- Keys typed ahead across the switch still parse, because crossterm reads both forms. Only CapsLock text could come
  out wrong for a key or two.
- It still needs points 3 and 4.
- I do **not** recommend it for the first version: the table already solves plain letters for ЙЦУКЕН.

**Recommendation:** push `DISAMBIGUATE_ESCAPE_CODES | REPORT_ALTERNATE_KEYS` (1|4), keep flag 8 off, and patch
crossterm to keep the base key (§9).

---

## 3. Windows

### 3.1 What crossterm reads and what it throws away (V)

**What it reads.** `crossterm_winapi` `KeyEventRecord::from_winapi` (`structs/input.rs:52-61`) copies every field
returned by `ReadConsoleInputW`: key down, repeat count, `wVirtualKeyCode`, `wVirtualScanCode`, `uChar.UnicodeChar`
and `dwControlKeyState`.

**What it keeps.** `vendor/crossterm/src/event/sys/windows/parse.rs` `parse_key_event_record` (~l.204) uses the
virtual-key code only to pick out named keys (l.242-258) and Alt codes (l.210). The scan code is used only as an
input to `ToUnicodeEx` (l.169). The `KeyEvent` it builds keeps code, modifiers, kind and state; **the virtual-key
code, the scan code and the left/right modifier bits are dropped.**

**Character keys:**
- If `uChar` is ≥ 0x20, it becomes `Char(uChar)` (l.274).
- If `uChar` is 0x00–0x1F (Ctrl+letter), `get_char_for_key` (l.143-201) calls `ToUnicodeEx(vk, sc, zero key state,
  …, foreground HKL)`. That gives the **active layout's unshifted character**.
- So **Russian Ctrl+й arrives as `Char('й')` + CONTROL**, even though Windows put `VK_Q`, scan code `0x10` and `0x11`
  in the record. **On Windows ttyak today gets no Ctrl shortcut in a Cyrillic layout at all.**

**Other findings:**
- **Windows has no kitty flags:** `PushKeyboardEnhancementFlags::execute_winapi` returns Unsupported.
- **AltGr** arrives as LEFT_CTRL|RIGHT_ALT, so the key is reported as `Char(x)` with CONTROL|ALT (upstream crossterm
  #820, open). For ttyak, `is_text()` is then false. That is a separate existing problem with typing AltGr characters
  on Windows: worth checking, out of scope here.
- **A buffer bug remains in the vendored copy (V):** l.147 `let mut utf16_buf = [0u16, 16];` is a 2-element array
  (upstream #1092, closed).

### 3.2 Virtual-key code vs scan code (V: kbdlayout.info KBDRU, KBDUR, KBDFR tables; D: Microsoft "About keyboard input")

- **Russian (KBDRU) and Ukrainian (KBDUR)** keep the US virtual-key codes on every letter and OEM key: sc10 = `VK_Q`
  (й), `VK_OEM_4` (х), `VK_OEM_6` (ъ), `VK_OEM_1` (ж), `VK_OEM_7` (э), `VK_OEM_3` (ё), `VK_OEM_COMMA` (б),
  `VK_OEM_PERIOD` (ю), `VK_OEM_2` (.).
- **AZERTY (KBDFR)** has virtual-key codes that follow the printed letter (sc10 = `VK_A`).
- **The scan code is the physical position on every layout.** Windows Terminal's own kitty base key uses a scan-code →
  PC-101 table (`KeyboardHelper::getKittyUSBaseKey`, `terminalInput.cpp` ~1447-1500).

**Recommendation:** derive the base key from the **scan code** through a fixed PC-101 table, as Windows Terminal does.
Apply it under the same "non-Latin letter only" rule. The virtual-key code would work for Cyrillic too, but the scan
code is right for every layout.

### 3.3 Windows Terminal, conhost, ConPTY

- **Native apps get full records under Windows Terminal (V/D).** ConPTY always enables win32-input-mode, and Windows
  Terminal sends `CSI Vk;Sc;Uc;Kd;Cs;Rc _`, which conhost turns back into full `KEY_EVENT_RECORD`s. Classic conhost
  delivers them directly. So the patch in §9.2 works under both.
- **Windows Terminal has implemented the kitty protocol** since 1.25 Preview (PR #19817, merged 2026-02-17). With flag
  4 it sends the base key, computed from the scan code. That matters only for Linux apps reached over SSH or WSL.
- **What a Linux app gets for Ctrl+й over SSH or WSL:**
  - in legacy mode, 0x11 (V, `_makeCtrlChar` with a virtual-key fallback);
  - under flag 1|4, (I) `CSI 1081::113;5u`.

### 3.4 Upstream crossterm

- **crossterm #968** (open) asks for base-layout-key support for the Cyrillic case.
- **PR #1074** (open, 2026-07-25) adds `KeyEvent::base_layout_code: Option<KeyCode>` with `with_base_layout_code`:
  - it is **left out of `PartialEq`/`Hash`**;
  - it parses both alternate keys by position, which also fixes the empty-shifted-field bug (`1076::108`);
  - it covers Unix only.
- **PR #1149** (merged, for 0.30) makes `KeyEvent` `#[non_exhaustive]`. **0.30 is unreleased**; the latest release is
  0.29.
- **termwiz** has no prior art.

**Recommendation:** vendor PR #1074's design (same field name, same `PartialEq` choice), so dropping the patch later
is simple. Add the Windows part on top.

## 4. macOS

- **Terminal.app.**
  - No kitty protocol and no CSI u (D).
  - Ctrl shortcuts work in a Russian input source (D, user report in ghostty discussion #2757). (I) Apple's Cyrillic
    keylayouts give the Control layer a Latin map, so Ctrl+й → 0x11.
  - Plain й is sent as UTF-8.
  - (I) Option+й, with "Use Option as Meta", gives ESC й.
  - There is no base key, so **ttyak relies on the table**, including Alt.
- **iTerm2.**
  - It has the kitty protocol, and the base key comes from a fixed kVK_ANSI → PC-101 table
    (`iTermModernKeyMapper.swift` `pc101BaseLayoutKeyCode`, ~l.1681) (V).
  - Fixes to base-key reporting are dated 2026-09-15. (I) They are in 3.7.x; live check.
  - Legacy mode sends `[event characters]`, so Ctrl behaves the way the OS layout makes it behave.
- **kitty on macOS.**
  - The base key comes from a static key-code table (`glfw/cocoa_window.m` ~601-605, 1205-1207) (V).
  - In legacy mode, Ctrl+й → 0x11 and Alt+й → ESC q (`key_encoding.c:455-462`). Under flag 1 that fallback is skipped,
    and it sends `CSI 1081;5u`.
- **Ghostty.** The base key is the physical key (V). Legacy Ctrl+Cyrillic gives the physical letter's control code
  (fix #4518) (V).
- **WezTerm.** The base key comes from the physical code (`vkey_to_phys`) (V). The kitty protocol is off by default.
- **Alacritty.** No base key (V; issue #7688 open).
- **The Ukrainian layout on macOS:** Apple's "Ukrainian" swaps и/і compared with "Ukrainian – PC" (§5.1, from the XKB
  copy `ua(macOS)`). Where a base key is available (iTerm2, kitty, Ghostty) that is irrelevant. In Terminal.app the
  table guesses wrong for и and і unless the `ua-mac` table is chosen.

---

## 5. The fallback table

### 5.1 What the XKB data shows (V, `/usr/share/X11/xkb/symbols/{ru,ua,by,bg,rs,kz,gr,il}`)

**Letters are stable across Russian and Ukrainian PC variants. ASCII punctuation is not.**
- **`ru(winkeys)`** (the default): `AB10` (US `/`) = `.` `,`; `BKSL` = `\` `/`. Shifted digits:
  `! " № ; % : ? * ( )`.
- **`ru(common)` and `ru(legacy)`**: `AB10` = `/` `?`. Shifted digits: `! " # * : , . ; ( )`.
- **`ua(unicode)`** (the default Ukrainian):
  - `TLDE` (US `` ` ``) = **`'`** (apostrophe, not `ё`).
  - `BKSL` = `ґ Ґ`.
  - `AB10` = `.` `,`, with AltGr `/`.
  - Shifted digits: `! " № ; % : ? * ( )`.
  - **AltGr level 3 is used heavily** (й+AltGr = ј, ы, ё, ъ via AltGr).
- **`ua(legacy)`**: `TLDE` = `'`, `AB10` = `/ ?`, shifted digits like `ru(legacy)`.
- **`ua(macOS)`** (Apple's Ukrainian): **и and і swap places.** `AC02` (US `s`) = `и`, `AB05` (US `b`) = `і`. On the PC
  layout `і` is on `s` and `и` on `b`. This is a real conflict inside "Ukrainian".
- **`by`**: based on `ru(winkeys)`. **`і` is on `AB05` (US `b`)**, which conflicts with Ukrainian `і` on `s`; `ў` is on
  `o`; `AD12` is `'`.
- **`kz`**: Kazakh letters sit on the digit row (`і` on `3`), which conflicts again.
- **`bg(bds)`** (the default Bulgarian) is not ЙЦУКЕН at all: `AD01` = `,`/`ы`, `у` on `w`, `е` on `e`. Bulgarian
  phonetic is different again. **`rs`** (Serbian Cyrillic) follows QWERTZ: `љ њ е р т з у …`. The same Cyrillic
  letter sits on different keys in ru, bg and sr, so **one table cannot serve them all.**
- **Greek (`gr`)**: unique letters, QWERTY-shaped, with `;` on `q`. One dominant layout.
- **Hebrew (`il`)**: `q` → `/`, `w` → `'` (ASCII). Shift gives **Latin capitals** Q, W …. `,` and `.` are elsewhere.
  ASCII on letter keys can't be translated (§6), so Hebrew `q` would open the filter (`/`). Hebrew needs the base key,
  not a table.

### 5.2 The table to ship (ЙЦУКЕН: Russian and Ukrainian, conflict-free together)

Unshifted letters:

| US | ru | ua | US | ru | ua | US | ru | ua |
|---|---|---|---|---|---|---|---|---|
| q | й | й | a | ф | ф | z | я | я |
| w | ц | ц | s | ы | **і** | x | ч | ч |
| e | у | у | d | в | в | c | с | с |
| r | к | к | f | а | а | v | м | м |
| t | е | е | g | п | п | b | и | и |
| y | н | н | h | р | р | n | т | т |
| u | г | г | j | о | о | m | ь | ь |
| i | ш | ш | k | л | л | , | б | б |
| o | щ | щ | l | д | д | . | ю | ю |
| p | з | з | ; | ж | ж | ` | ё | (`'`, ASCII: none) |
| [ | х | х | ' | э | **є** | \ | — | **ґ** |
| ] | ъ | **ї** | | | | | | |

XKB key names map to US keys like this:
- `AB01..AB10` = z x c v b n m , . /
- `AC01..AC11` = a s d f g h j k l ; '
- `AD01..AD12` = q w e r t y u i o p [ ]
- `TLDE` = `` ` ``, `BKSL` = `\`

So `и` (`AB05`) = **b**, `т` (`AB06`) = **n**, Ukrainian `і` (`AC02`) = **s**. The implementer should generate and
test the table against those XKB rows rather than type it by hand.

The other rules:
- **Shifted letters map to the US shifted key**: `Й`→`Q` … `Х`→`{`, `Ъ`/`Ї`→`}`, `Ж`→`:`, `Э`/`Є`→`"`, `Б`→`<`,
  `Ю`→`>`, `Ё`→`~`, `Ґ`→`|`, `І`→`S`.
- **`№` → `#`.** It is on Shift+3 in every variant that has it; no variant puts `№` anywhere else.
- **ASCII is never in the table** (`.` `,` `/` `?` `"` `;` `:` `'`). The same character sits on different keys in
  different variants of the *same* layout (`ru` winkeys vs legacy, `ua` unicode vs legacy), so it is matched only by
  the character itself.

### 5.3 Scope recommendation

- **Default: Russian and Ukrainian PC** (the union has no conflicts: §5.1).
- **Opt-in through a setting:**
  - Belarusian (і → `b`, ў → `o`, `'` on `]`). Conflicts with Ukrainian `і`.
  - Apple Ukrainian (и ↔ і swapped).
  - Greek. Conflict-free, so it could be on by default (cheap). It is the maintainer's call.
- **Not shipped as tables:** Bulgarian, Serbian, Macedonian, Kazakh, Hebrew, Arabic, Georgian, Armenian. Their layouts
  conflict with ЙЦУКЕН or have several variants in common use. **Those users get the base-key layer** in kitty,
  Ghostty, Konsole, iTerm2 and foot, for Ctrl and Alt. They get the scan code on Windows, for every key. Plain
  letters on Unix would need flag 8.
  The table can be data-driven (one `&[(char, char)]` per layout) so contributors can add one with a setting to choose
  it.

### 5.4 Where the table is ambiguous or wrong

- **Phonetic layouts** (`ru(phonetic)`, `bg(phonetic)`, YaZhERTY): `я` is on `q`. The ЙЦУКЕН table would send it to
  `z`. If the terminal sends a base key, **the base key beats the table**. For plain letters a phonetic user needs the
  table switched off, or flag 8.
- **A Latin layout that is not US** next to Cyrillic, such as German + Russian: the table, and the kitty base key
  (always "PC-101 US"), map `н` to `y`. On that user's QWERTZ, `y` is printed on another key.
  - (I) Most such users will accept "US positions".
  - A second setting `latin_layout = "de"` could remap US positions to QWERTZ, AZERTY and so on.
  - This is listed as an open question (§12).
- **macOS Ukrainian** (Apple): `и`/`і` swapped (§5.1).

---

## 6. Latin-but-different layouts (AZERTY, QWERTZ, Dvorak, Colemak)

**The rule is to translate only when the character the key produced is a letter outside the Latin script.** The test
is `c.is_alphabetic()` with the script not Latin (U+0000–024F, 1E00–1EFF, 2C60–2C7F, A720–A7FF, AB30–AB6F, FF00–FFEF
are Latin or Common). The table also adds `№`.

What this rule protects:
- **AZERTY**: the `a` key (base key `q`) produces `a`. That is Latin, so it is never translated. Without the rule, an
  unbound `a` would fall through to `q` = close. (The AZERTY number row produces `& é " ' ( - è _ ç à` unshifted: ASCII
  or Latin, so it is not translated either. AZERTY digit shortcuts stay as poor as they are today; out of scope, §12.)
- **QWERTZ** `z`/`y`, **Dvorak**, **Colemak**: all Latin, so they keep shortcuts by the printed character.
- **AltGr layouts**: Polish programmer AltGr+a = `ą` is Latin, so not translated. On Linux it also arrives without
  Alt (V: XKB consumes level 3), so it is text. Ukrainian AltGr+й = `ј` is Cyrillic, but it is not in the table
  (level 1–2 only) and has no base key as a plain text key, so it stays text.
- **ASCII is never translated, even when a base key exists**: on AZERTY, `!` has base `/`. That keeps every Latin
  layout safe at the price of §7.6.

---

## 7. Re-binding: the precedence rule

### 7.1 The rule

For each key press, ttyak builds an ordered list of **candidates**:

1. **`typed`**: the key as reported (`Key::from_event`). Always first.
2. **`translated`**: present only if `typed` is a Char that is a non-Latin letter or `№`:
   - **(a)** the terminal's base-layout key (kitty flag 4) or the Windows virtual-key code, with Shift applied through
     the fixed US shift map, and the same Ctrl/Alt;
   - **(b)** otherwise the table entry, with the same Ctrl/Alt.
   - When both exist and differ, (a) wins: the terminal knows the real layout and the table guesses.

`Keymap::press` tries `pending + [candidate]` for each candidate in order, using the existing lookup across all
active contexts. **The first candidate that resolves to anything (Action or Pending) wins.** `Pending.keys` stores the
candidate that won and `Pending.typed` stores the key actually pressed.

Why exact-first, across all contexts rather than per context:
- Default bindings never contain non-Latin letters, so **an exact match on `й` can only be the user's own binding**.
  It is a deliberate statement and must win even over a more specific context's default `q`. Example: `[global]
  x = "й"` beats `[messages] close = "q"` when `й` is pressed. When the user presses `q` (EN), the messages context
  still gets `q`.
- With translation limited to non-Latin letters, ASCII and Latin keys behave exactly as today. No existing keys file
  changes meaning.

### 7.2 The leader

`press` today compares `key` with `leader` and `insert_leader`. With candidates, each candidate is compared in order
(the leader check stays *inside* a candidate's turn):
- **Leader = `,`.** In RU winkeys the comma *character* is Shift+US-`/`, which matches exactly. The US-`,` key gives
  `б`, which translates to `,` and is the leader too. Both work.
- **Leader = a letter**, for example `\` on Ukrainian (`ґ`), or a user's `leader = "s"`: `ы`/`і` translates to `s`
  and acts as the leader in NORMAL.
- **Insert-mode guard** (`mode == Normal || !key.is_text()`): `is_text` is about modifiers. A plain `б` is text, so
  even when it translates to `,` it is **not** a leader while typing. This is correct and unchanged.
- **Space and Ctrl+Space** do not depend on the layout.

### 7.3 Sequences

- **Each position is resolved on its own, against the stored resolved prefix.**
  - EN then UA: `Space c` then `ч` checks `[L, c, ч]` (none), then `[L, c, x]` → `delete_section`.
  - UA then EN: `Space с` checks `[L, с]` (none), then `[L, c]` (Pending, stores `c`); then `x` → `[L, c, x]` → the
    action.
- **Mixed user bindings.** `"<leader> с x"` (Cyrillic `с`, Latin `x`) works when pressed in UA then EN, and also in UA
  then UA (`ч` → `x`). The default `<leader> c x` still works in EN.
- **No backtracking (a known limit).** Say the user binds only `"<leader> с с"`. Pressing `Space с ч` takes the exact
  `[L, с]` prefix, then finds `[L, с, ч]` and `[L, с, x]` unbound. It reports "not bound" although the default
  `[L, c, x]` exists.
  - Fixing it is cheap: keep every viable resolved prefix, at most 2ⁿ for n ≤ 4, preferring exact matches at earlier
    positions.
  - I suggest leaving it out unless tests show a need. It only bites someone who binds Cyrillic prefixes that shadow
    default Latin ones.

### 7.4 Uppercase and Shift

- `Key::new` folds Shift into the character. The table carries both cases (`П` → `G`, `Ь` → `M`, `Н` → `Y`), so the
  defaults `G`, `Y`, `M`, `U`, `N`, `T`, `<leader> c M`, `<leader> a N` all work.
- From a base key, Shift has to be applied through the US shift map: `q`→`Q`, `/`→`?`, `[`→`{`, `1`→`!`. crossterm
  removes SHIFT once it substitutes the shifted key (`parse.rs` ~699–707). The patch must therefore keep "Shift was
  down" next to the base key.
- **Ctrl+Shift+letter today (V).** Under flag 1, kitty sends `CSI 97;6u`. crossterm gives `Char('a')` with CTRL|SHIFT,
  and `Key::new` drops SHIFT, so it becomes **Ctrl+a**. A user's `ctrl+shift+k` (parsed as `Char('K')`+CTRL) can
  never match.
  - With flag 4, kitty sends `CSI 97:65;6u`, crossterm gives `Char('A')`+CTRL, and it matches.
  - Turning flag 4 on **changes this behaviour** (for the better). It needs a test and a line in the release notes.
  - Legacy terminals still send 0x01 for both.

### 7.5 `?`, `/`, digits

| Binding | RU winkeys / UA unicode | RU legacy | Notes |
|---|---|---|---|
| `?` | Shift+7 gives `?`, exact match ✓ | Shift+US-`/` key gives `?` ✓ | Exact on the character. The US-`?` position gives `,` (unbound, ASCII): nothing. |
| `/` | RU: Shift+`\` gives `/` ✓. UA: AltGr+`.` gives `/` ✓ | the US-`/` key ✓ | The US-`/` key in RU winkeys gives `.` and does **not** filter (ASCII, §6). |
| `[` `]` | `х` `ъ`/`ї` translate ✓ | same | |
| `+` `=` `-` | unchanged keys ✓ | same | |
| `1`–`9` | unchanged ✓ | same | `alt+1` etc. are fine. |
| Shift+digit symbols | `"` `;` `:` `?` match exactly; `№` → `#` | ASCII, exact | ttyak binds none by default. |

### 7.6 The one place "as if EN" and "by character" disagree: ASCII punctuation on moved keys

In RU winkeys the US-`/` key types `.` and the US-`.` key types `ю`.
- `ю` → `.` translates (letter).
- `.` from the US-`/` key stays `.`.
- So a user binding on `.` fires from **both** keys in RU, and `/` fires only from the key that prints `/` in that
  layout.

This is the price of never translating ASCII. Translating it would need to know the active layout, which a terminal
app cannot know. It would also break AZERTY (`!`, base `/`).

An **opt-in setting** ("I use US as my Latin layout": translate unbound ASCII by base key too) could give pure
position semantics in base-key terminals. It belongs on the list of open questions.

### 7.7 Edge cases with expected behaviour

The setup: Hyprland with `us,ua,ru` and kitty with protocol 1|4 unless the row says otherwise.

| # | Press (layout) | keys.toml | Expected |
|---|---|---|---|
| 1 | `й` (UA) in NORMAL messages | default | candidates `й`, then `q` → close/back ✓ |
| 2 | `й` (UA) in NORMAL | `[global] foo = "й"` | `foo` (exact wins over the more specific `[messages]` `q`) |
| 3 | `q` (EN) | `[global] foo = "й"` | the default `q` action (`й` is not translated back) |
| 4 | `й` typed in the composer | any | the character `й` is typed (resolves to nothing; text comes from `k.code`) |
| 5 | Ctrl+й in the composer | default | Ctrl+q = quit ✓ (in legacy kitty already 0x11) |
| 6 | Ctrl+в in the composer | default `ctrl+d` (half page) | Ctrl+d ✓ |
| 7 | Alt+ф in the composer, foot/Alacritty legacy (ESC ф) | `alt+a` | table → Alt+a ✓ |
| 8 | Ctrl+Space then `р` `ь` (UA) in the composer | `<leader> h m` | mute ✓ (mid-sequence plain letters translate even while typing) |
| 9 | Space, `с` (UA), then `x` (EN) | default | `delete_section` ✓ |
| 10 | Space, `c` (EN), then `ч` (UA) | default | `delete_section` ✓ |
| 11 | Space, `с` (UA), then Caps Lock layout switch, then `x` | default | Switching layout sends no key under 1\|4 (V kitty, foot), so it is the same as #9 ✓. **Under flag 8** in Ghostty or WezTerm a CapsLock event could abort the sequence (I): ignore lock and modifier keys in `hold_sequence`. |
| 12 | `П` (Shift+п) | default `G` (bottom) | `G` ✓ |
| 13 | `Ь` | `<leader> c M` | mute conversation ✓ |
| 14 | `?` (Shift+7, RU winkeys) | default `?` | help (exact) ✓ |
| 15 | US-`/` key in RU winkeys (types `.`) | default `/` (prefs filter) | nothing (ASCII, by character). `/` is Shift+`\` in RU and AltGr+`.` in UA. |
| 16 | `ю` (US-`.` key) | user binds `.` | the `.` action |
| 17 | `.` (US-`/` key, RU) | user binds `.` | the `.` action (exact) |
| 18 | `н` in a confirm dialog | default `y`/`Y` | **yes**. Today any other key means *no*, so a Cyrillic user can't confirm without switching layout. Destructive dialogs become confirmable in UA: intended. |
| 19 | `н` in the switcher (type-to-filter) | default | typed into the query |
| 20 | `а` in the save dialog's folder field | default | typed (Folder is `tab`) |
| 21 | `ф` in the save list (not editing) | default `a` = tick all | tick all ✓ |
| 22 | AZERTY `a` (base `q`) in NORMAL | default | `a` (Latin: not translated); never `q` |
| 23 | Polish AltGr+a = `ą` in the composer | any | text `ą` |
| 24 | UA AltGr+й = `ј` in NORMAL | default | nothing (not in the table, no base key for a text key) |
| 25 | German+Russian user presses the QWERTZ `z` position in RU (`н`) | default `y` | `y` (US positions). That user might expect `z` (§5.4). |
| 26 | Phonetic RU `я` on `q`, plain, kitty | default | table → `z` (wrong). With Ctrl: base key `q` ✓ (base beats table). |
| 27 | Lone `ru` layout (no Latin), foot/Alacritty/VTE/xterm legacy, Ctrl+й | default | the terminal sends a bare `й`, Ctrl lost. ttyak sees a plain `й` → translated to `q` in NORMAL; **typed as `й` in the composer**. Can't be fixed in ttyak. Document "keep a Latin layout in the list". |
| 28 | Recording a binding in F6 → Keys, pressing `й` | — | Open question (§12). Recommendation: record `q` and show "q (й)". |
| 29 | which-key open after Space in UA, pressing Ctrl+в | — | Ctrl+d pages: `which_key::handle_key` hardcodes `ctrl('d')`/`ctrl('u')` and must use the candidates too. |
| 30 | Context menu (right-click) item keys | menu `run_keys` | `item_for_key` compares `Key` directly; pass the translated candidate too. |
| 31 | Windows, Russian layout, `й` in NORMAL | default | scan code 0x10 → `q` (§3, after the patch). Today: `Ctrl+й` is unresolved, and plain `й` too. |
| 32 | tmux inside kitty, Ctrl+й | default | tmux re-encodes (§3.4): 0x11 → Ctrl+q ✓. Alt+й → ESC й → table ✓. Plain → table ✓. |
| 33 | Hebrew `q` key (types `/`) | default | `/` (exact, ASCII). The table can't help; documented as a limit. |
| 34 | User binds `"<leader> с с"` only, presses Space с ч | — | "not bound" (no backtracking, §7.3) |
| 35 | `Ctrl+Shift+й` with flag 4 | user `ctrl+shift+q` | base `q` + Shift → `Q` → `ctrl+Q` ✓ (new behaviour, §7.4) |
| 36 | `ё` (RU) | user binds `` ` `` | `` ` `` (table) |
| 37 | Ukrainian `'` from the `` ` `` key | user binds `` ` `` | nothing: the key types ASCII `'`, which is matched by character. A user `'` binding would fire instead. |

### 7.8 What help and which-key show

- **Help (F1/`?` → Keys), F6 → Keys and which-key children list bindings as written:** US labels, and a user's `й`
  as `й`. No change is needed.
- **The which-key title and showcmd** use `Pending.typed` (`which_key.rs:33`, `event_loop.rs:7857`). That field was
  added to show Space vs Ctrl+Space for `<leader>`. Recommendation:
  - For non-leader keys, show the **resolved** key, so the title `␣c conversation` matches the child list.
  - Concretely: `push_typed(key, if key == LEADER { typed } else { key })`. Alternatively keep `typed` and render
    `typed` only for LEADER entries.
- **"X is not bound here"** (`event_loop.rs` ~4267) shows the sequence as pressed. For the last, unresolved key,
  show the typed key and its translation if one existed: `␣ с ч (c x) is not bound here`.
- **The Keys wiki page** (`docs/wiki/Rebinding-keys.md`) should describe the rule. Shortcuts follow the key's
  position in Cyrillic layouts; Latin layouts use the printed letter; a binding to a Cyrillic letter wins in that
  layout.

---

## 8. Text contexts: where translation must not apply, and how it fits the code

### 8.1 How ttyak decides text vs command today (V)

- **`mode_of(overlay, focus)`** (`event_loop.rs:7892`) returns Dialog if an overlay is open, Insert if the focus is a
  composer, else Normal.
- **`Context::types_text()`** (`keymap.rs:295`) is true for Composer, Switcher, Search, Picker and TextField. In those
  contexts `parse_sequences` **refuses a plain character as the first key** ("would be typed as text here").
- **`counts()`** (`keymap.rs:898`): in Insert and Dialog modes a `[global]` sequence starting with text does not
  count. In Dialog only `[global]` leader sequences and quit count.
- **Each handler resolves first** (`app.action_in(ctx, &k)`). If no action comes back and
  `Key::from_event(&k).is_text()`, it pushes `k.code`'s character. Examples:
  - the switcher, `event_loop.rs` ~6004;
  - the mover when naming (it uses `Context::TextField`), ~6023;
  - the save folder, ~6050;
  - search ~6138, the picker ~6220, the prefs editor ~5936;
  - the composer through `Composer::handle_key` / `handle_resolved` (`composer.rs:107`), which types when there is no
    action.
- **Exceptions to watch:**
  - The prefs key-list filter (`filter_focused`) resolves through `Context::TextField`, but `overlay()` reports
    `Preferences`. "Is typing" is therefore not just `overlay().types_text()`.
  - The save dialog **while editing** also consults `Context::Save` (`save == Some(Action::Folder)`). A Save binding on
    a letter would fire while typing a path (`Folder` is `tab` by default, so today this is fine).

### 8.2 Why translation inside `Keymap::press` is safe for text, and the guard to add anyway

- **Plain letters:** with nothing pending and a typing context on top, no candidate can resolve. A text context can't
  bind a plain first key, and `[global]` text sequences don't count in Insert and Dialog. So the handler falls through
  to typing `k.code`. **Translation never changes the text, by construction.**
- **Ctrl and Alt:** they are not text (`is_text` is false), so they translate in every context. That is the wanted
  behaviour (Ctrl+в = Ctrl+d in the composer).
- **Mid-sequence plain keys translate even while typing.** After the insert leader the next keys are not text (case
  #8).
- **A defensive guard is still recommended** so a future binding can't steal text: no `translated` candidate for a
  plain text key when nothing is pending and the input target types. Add `App::typing()`, true when any of these
  holds:
  - mode Insert;
  - `overlay().types_text()`;
  - `prefs.filter_focused`;
  - `save.editing`;
  - `mover.naming`, which already maps to TextField.

  Pass it to `press` / `action_in` as a flag.

### 8.3 Places that bypass the keymap and need the candidates

| Place | What it does |
|---|---|
| `which_key::handle_key` (`which_key.rs:44`) | Ctrl+D/U paging is hardcoded |
| `menu.item_for_key` (`menu.rs:202`) | compares a `Key` with `run_keys` |
| `record_key` (`event_loop.rs:3351`) | records the raw key (§12) |
| `hold_sequence`'s Backspace and Esc | layout-independent, fine |
| Composer `handle_key` | goes through `keys.resolve`, fine |

Every `action_in` / `resolve` / `press` call goes through `Keymap::press`, so one change there covers the dialogs.

---

## 9. Patches needed

### 9.1 crossterm (Unix): `vendor/crossterm/src/event/sys/unix/parse.rs`

1. **Keep the base-layout key in `parse_csi_u_encoded_key_code` (~599).** Today it reads the first sub-field and the
   shifted key (and only when Shift is down, ~699–707), and **drops the third sub-field**. Read
   `codepoint[:shifted[:base]]`, accepting an empty shifted field (`1081::113`), whether or not Shift is down.
2. **Expose it on `KeyEvent`.** For example a new field `base_layout: Option<KeyCode>`, marked `// ttyak:`, set
   `None` by `KeyEvent::new*`. Keep it out of `PartialEq`/`Hash`, or document that it takes part.
   - **Preserve "Shift was down"** when the shifted key replaces the code (crossterm clears SHIFT). Either keep the
     raw modifier bits in the new field (`base_layout: Option<(char, bool /*shift*/)>`), or let ttyak apply the US
     shift map before crossterm drops SHIFT.
   - ttyak's struct literals use `..KeyEvent::new(..)` in tests. Any literal without `..` must be updated.
3. **Enable `REPORT_ALTERNATE_KEYS`** in `terminal.rs` next to `DISAMBIGUATE_ESCAPE_CODES`. No crossterm change is
   needed for this.
4. **Unit tests:** `CSI 1081::113;5u` → `Ctrl+й` with base `q`. `CSI 1081:1049:113;6u` → `Ctrl+Й` with base `q` and
   Shift. `CSI 1081::113;3u`. `CSI 97;5u` → no base. `CSI 1081;5u` (Alacritty) → no base.
5. **Update `TTYAK-PATCH.md`.** Upstream status: PR #1074 is open and #968 is open; follow #1074's field name and its
   `PartialEq` choice (§3.4).

### 9.2 crossterm (Windows): `vendor/crossterm/src/event/sys/windows/parse.rs`

1. In `parse_key_event_record` (~l.204), fill the same `base_layout` field from `wVirtualScanCode`, through a fixed
   PC-101 table (scan code → US character, unshifted).
   - Extended keys are told apart through `ENHANCED_KEY`. Only the alphanumeric block matters: sc 02–0D, 10–1B, 1E–29,
     2B–35, plus 56 (the ISO key).
   - Keep "Shift was down" alongside it.
2. Leave `Char(..)` as it is: the active layout's character (`й`), which keeps typing and exact matching correct.
3. Optional, in the same file: fix the 2-element `utf16_buf` (l.147, upstream #1092).
4. **Effect.** Russian Ctrl+й becomes `Char('й')` + CONTROL with base `q`, so ttyak resolves it to Ctrl+q. Plain `й`
   with base `q` resolves to `q` in NORMAL. **Windows gets position-exact translation for every layout, plain letters
   included.** It is better than Linux: no flag 8 problem, because every console record carries the scan code.
5. **Modifier guard.** Windows reports AltGr as CONTROL|ALT. ttyak should **not** translate a non-ASCII character
   that has both CONTROL and ALT on Windows: it is AltGr text, for example Ukrainian (Enhanced) AltGr+г = ґ.

### 9.3 ttyak

| Piece | Where | What changes |
|---|---|---|
| `layout` module | new file, e.g. `tui/layout.rs` | the table, `is_non_latin_letter`, the US shift map, and `candidates(&KeyEvent, typing: bool) -> SmallVec<[Key; 2]>` |
| `Keymap::press` / `resolve` | `keymap.rs:1182–1201` | take the candidate list; `lookup` is unchanged |
| `App::resolve`, `action_in`, `hold_sequence` | `event_loop.rs:4225–4300` | pass the `KeyEvent` and `typing()` |
| `which_key::handle_key`, `menu::item_for_key`, `record_key` | see §8.3 | use the candidates |
| `Pending.typed` rendering | §7.8 | |
| A setting (e.g. `keys.toml` top level, next to `leader`) | | `layouts = ["ru", "ua"]` (default), `[]` to turn the table off, add `"by"`, `"ua-mac"`, `"el"`. Maybe a `translate_punctuation` opt-in (§7.6). keys.toml fits because it is the user's keyboard file; Preferences is the alternative. |
| Docs | | the wiki Keys and Rebinding pages; Troubleshooting ("keep a Latin layout in your list"; "foot: put your Latin layout first") |

---

## 10. Other things that bite

- **Dead keys.** They produce nothing until the next key; the composed character is Latin, so it is not translated.
  In NORMAL a dead key press can eat the next shortcut key (the terminal composes `´`+`q`). That happens today too;
  nothing to do.
- **AltGr on Linux** arrives as the level-3 character with no Alt (V, XKB consumes it). AltGr on Windows: see §3.
- **Switching layout with CapsLock or Alt+Shift sends no key event** under flags 1|4 (V for kitty and foot: they drop
  `ISO_Next_Group`). Translation is stateless and per key, so it needs no knowledge of the switch. **Never cache "the
  current layout"** from earlier keys.
- **Lone modifier keys and Shift+Alt layout switching** under flag 8: see §2.3.
- **IME** (fcitx/ibus for CJK) commits text as text. Not relevant to Cyrillic.
- **CapsLock with Cyrillic** in legacy mode: the terminal sends `Й`, so the table gives `Q`, which is `Shift+q` (not
  bound by default). With CapsLock on, `j`/`k` would become `J`/`K` exactly as in EN today. Same as EN; nothing to do.
- **`Pending.typed`**: §7.8.
- **Status-line labels for keys** (`Key::label` uppercases Ctrl+char): a user's `ctrl+й` shows as `Ctrl+Й`. That is
  correct.

---

## 11. What needs a live check, and where

Every check runs under a fake home with a test profile, per `docs/agents/live-testing.md`. The maintainer's setup is
kitty on Hyprland.

| Check | Terminals | Why |
|---|---|---|
| Plain `й`/`П`/`ю`/`х` in NORMAL; the same typed in the composer, switcher, search, picker, prefs filter and save folder | kitty, foot, Ghostty, Alacritty, GNOME Terminal, Konsole, WezTerm, xterm | the table path and the text guard |
| Ctrl+й, Ctrl+в, Alt+ф with flags 1\|4 | kitty, foot (with `us,ua` and with `ua,us`), Ghostty, Konsole 26.08+, Alacritty | the base-key path, and the foot layout-order caveat |
| The same in legacy mode (protocol off, or a terminal without it) | GNOME Terminal, xterm, WezTerm (default), Alacritty | the Control fallback and ESC й |
| Ctrl+Shift+letter before and after flag 4 | kitty | the behaviour change (§7.4) |
| A leader sequence switching layout mid-way with CapsLock or Alt+Shift | kitty, Ghostty | no stray key events (§2.3, case #11) |
| Windows Russian and Ukrainian layouts | Windows Terminal, conhost | the virtual-key path (§3) |
| macOS Russian, Ukrainian and Ukrainian-PC | Terminal.app, iTerm2, kitty, Ghostty | §4 and the и/і swap |
| tmux and zellij inside kitty | — | §3.4 |
| AZERTY and Polish programmer (AltGr) sanity check | kitty, Windows Terminal | the "no translation for Latin" rule |

---

## 12. Open questions only the maintainer can decide

1. **Table scope and the setting.**
   - The default table: Russian + Ukrainian PC (recommended). Add Greek by default?
   - Where the setting lives: in `keys.toml` (`layouts = [...]`, recommended) or in Preferences.
   - The opt-in tables to ship: Belarusian, Apple Ukrainian.
2. **ASCII punctuation on moved keys** (§7.6). Keep "by character" (recommended, safe for every Latin layout), or
   offer an opt-in "my Latin layout is US: translate unbound punctuation by position" for base-key terminals and
   Windows.
3. **A non-US Latin layout next to Cyrillic** (German + Russian and similar, §5.4). Accept US positions for v1
   (recommended), or add `latin_layout = "de" | "fr" | …` to remap.
4. **Recording a key in F6 → Keys while in UA.** Record `q`, so the binding works in both layouts (recommended), or
   record `й` literally.
5. **Flag 8 by mode** (§2.3). Not for v1 (recommended). Revisit only if phonetic-layout or non-ЙЦУКЕН users ask for
   plain letters by position on Linux and macOS.
6. **Flag 4 changes Ctrl+Shift+letter** in kitty-protocol terminals (§7.4): from "same as Ctrl+letter" to distinct.
   Accept it as a fix and note it in the release notes (recommended).
7. **Backtracking for mixed Cyrillic/Latin user sequences** (§7.3). Skip it (recommended) or implement the
   viable-prefix set.
8. **What the which-key title and showcmd show:** the resolved US keys (recommended) or the keys as pressed.
9. **Live checks** need the test machines (Windows and macOS under a claim) and the maintainer's agreement on which
   terminals matter. The most valuable ones:
   - kitty on Hyprland;
   - foot with the layout order `ua,us`;
   - Windows Terminal with Russian and Ukrainian;
   - Terminal.app with Apple Ukrainian.
