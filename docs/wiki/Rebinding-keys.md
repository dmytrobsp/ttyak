Every key in ttyak can be changed: in the app (F6 → Keys) or by hand in `keys.toml`. The default keys are on
[Keys](Keys).

## In the app: F6 → Keys

F6 → Keys lists every action under its group, with the which-key settings above them (show it, its corner, the delay
before it opens, its largest height, icons), the two leaders and "Shortcuts by key position"
([Keyboard layouts](#keyboard-layouts)).

- `/` filters the list (Enter keeps the filter, Esc clears it).
- Enter on a row records the new keys: press them, or a whole sequence such as `Space r`. The recording ends after a
  1 s pause, and any key counts; then Enter keeps the keys and Esc discards them.
- Delete (or Backspace) unbinds the action, `r` restores its default.
- Enter on a group renames it, `i` changes its icon (empty: the default).

Each row's help says where the action works, its keys, its default when you changed it, and its name in
`keys.toml`.

Only the one entry you change is written to `keys.toml`; your comments and the order of the file stay. A `keys.toml`
that is a symbolic link (dotfiles) stays a link: its target is written.

## keys.toml

| System | File |
|---|---|
| Linux | `~/.config/ttyak/keys.toml` (or under `$XDG_CONFIG_HOME`) |
| macOS | `~/Library/Application Support/ttyak/keys.toml` |
| Windows | `%APPDATA%\ttyak\config\keys.toml` |

`ttyak ctl keys-template` prints a complete `keys.toml` with every default and a comment for each action — a good start
to edit by hand ([Scripting](Scripting) has the other `ctl` commands). Each table is a context: `[global]`, `[sidebar]`,
`[messages]`, `[huddle_view]`, `[composer]`, `[completion]`, and one per dialog or view (`[switcher]` for Ctrl+K,
`[search]`, `[reaction_picker]`, `[details]`, `[profile]`, `[activity]`, `[threads]`, `[huddles]`, `[move_to_section]`,
`[text_field]`, `[snippet]`, `[canvas]`, `[image_viewer]`, `[video_player]`, `[confirm]`, `[help]`, `[preferences]`,
`[menu]`, `[save]`, `[update]`). Each entry replaces an action's keys, and a line left out keeps its default:

```toml
leader = "space"              # the leader in NORMAL; "" for none
insert_leader = "ctrl+space"  # the leader while typing and in dialogs
shortcuts_by_position = true  # Russian and Ukrainian layouts: keys by position (see below)

[groups]                      # names and icons in the which-key panel
"<leader> h" = { name = "calls", icon = "🎧" }

[labels.messages]             # a label and icon for one action
react = { label = "quick", icon = "⚡" }

[messages]
react = ["<leader> r", "R"]   # several keys or sequences for one action
pin = []                      # unbound
copy = "y"                    # back on a key of its own
line_up = "ctrl+y"            # one line up (Shift+↑ by default; line_down: Shift+↓)
```

ttyak reads `keys.toml` when it starts and when it switches workspace; F6 → Keys writes it for you.

## Writing keys

- A sequence is keys separated by spaces: `"<leader> r"` or `"ctrl+x ctrl+s"`. `<leader>` is Space in the panes and
  views, and the insert leader (Ctrl+Space) while you type and in dialogs.
- A key is written like `ctrl+k`, `alt+up`, `shift+tab`, `G`, `f5`, `space`, `pageup`, `enter`, `esc`, `backspace`,
  `delete`, `plus`, `ctrl+shift+k` (its own key in terminals with the kitty keyboard protocol and on Windows).
- An action can have a key of its own and sequences at once.
- Plain characters cannot be bound where you type: the composer, Ctrl+K, search, the reaction picker and text fields.
  There use `insert_leader` sequences. A plain character bound in `[global]` acts only in the panes and views
  (NORMAL), never while you type.
- `insert_leader` must be a key that types nothing (with Ctrl or Alt, or an F-key). With `insert_leader = ""` and a
  leader that types text, typing and dialogs have no leader at all.

Existing `keys.toml` files keep working: your binding beats the default. A default that clashes with one of your
bindings (the same keys, or one that starts the other) gives way to yours.

## Keyboard layouts

- **Russian and Ukrainian layouts: shortcuts by key position.** With one of them active, every key works as the key
  at the same place in the US layout: `й` is `q`, `П` is `G`, Ctrl+в is Ctrl+d, Alt+ф is Alt+a, and a sequence may
  switch layout midway (`Space с x` and `Space c ч` are both `Space c x`). What you type into the message box and the
  dialogs' fields stays as typed.
- **Latin layouts** (AZERTY, QWERTZ, Dvorak, Colemak, Polish, German, …) use the printed letter, as before: only a
  letter outside the Latin script is ever taken by its position.
- **Your own binding of a Cyrillic letter wins** in that layout: with `jump_to = "й"` in `[global]`, `й` opens jump
  to, while `q` (EN) keeps its default.
- **Punctuation goes by the character typed**: `?` (Shift+7 in Russian) is `?`; the key that types `.` in Russian
  (the US `/` key) is `.`, not `/`.
- **Where the position comes from**: for Ctrl and Alt keys, the key the terminal reports beside the character (kitty,
  Ghostty, iTerm2, Konsole 26.08+, and foot when the first layout in the system's list is Latin); on Windows, the
  key's scan code, for every key; otherwise a built-in table of the Russian and Ukrainian PC layouts (plain letters on
  Linux and macOS always come from it).
- **Recording in F6 → Keys** in a Cyrillic layout records the US key (`й` records `q`), so the binding works in both
  layouts; to bind `й` itself, write it in `keys.toml`.
- which-key's title and the status line show the keys as looked up (`␣c`); a sequence that is not bound shows both:
  `␣сж (c;) is not bound here`.
- **The switch**: `shortcuts_by_position` at the top of `keys.toml`, or F6 → Keys → Shortcuts by key position. On by
  default; off, keys match by the character only (and Ctrl/Alt shortcuts then do nothing in a Cyrillic layout in
  terminals with the kitty keyboard protocol).
- **Ctrl+Shift+letter** is a key of its own (`ctrl+shift+k` can be bound apart from `ctrl+k`) in terminals with the
  kitty keyboard protocol and on Windows; other terminals on Linux and macOS send Ctrl+Shift+K as Ctrl+K.
- Other layouts (Belarusian, Apple's Ukrainian, Greek, …) are
  [#78](https://github.com/dmytrobsp/ttyak/issues/78). Something off:
  [Shortcuts do nothing in a Cyrillic layout](Troubleshooting#shortcuts-do-nothing-in-a-cyrillic-layout).

## When a binding does not work

Problems are shown in the status bar at startup: the first one, with "(and N more key problems, see the log)" when
there are several; all of them go to the log. The default stays in place for any entry that has a problem. A key
your terminal or system takes for itself never reaches ttyak: Ctrl+Space on macOS (input sources) and with some
Windows input methods is the usual one — rebind `insert_leader` in F6 → Keys.

## If it doesn't work

- [Ctrl+Space does nothing](Troubleshooting#ctrlspace-does-nothing)
- [Shortcuts do nothing in a Cyrillic layout](Troubleshooting#shortcuts-do-nothing-in-a-cyrillic-layout)
- [keys.toml or settings.toml is ignored](Troubleshooting#keystoml-or-settingstoml-is-ignored)
- everything else: [Troubleshooting](Troubleshooting)
