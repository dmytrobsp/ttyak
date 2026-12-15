# The navigation rework — design (2026-12-15)

Milestone [0.14.0](https://github.com/dmytrobsp/ttyak/milestone/6): [#2](https://github.com/dmytrobsp/ttyak/issues/2)
(scrolling and moving as a whole), with [#49](https://github.com/dmytrobsp/ttyak/issues/49),
[#86](https://github.com/dmytrobsp/ttyak/issues/86) and, as a unit of its own, [#87](https://github.com/dmytrobsp/ttyak/issues/87).
Research (every cause that moves a view today, with file:line; animation costs; Slack's collapse behaviour):
[2026-12-15-navigation-research.md](2026-12-15-navigation-research.md) ("the research", §n below). A throwaway spike
of the feel lives on the local branch `spike/smooth-scroll` (never pushed).

Approved by the maintainer on 2026-12-15 ("the rest approved", then "okay, agreed" to the changes in Answers 1, 5
and §3–§4). Plan: [2026-12-15-milestone-0.14.0.md](../plans/2026-12-15-milestone-0.14.0.md).

## Intent

The maintainer uses ttyak daily. Their words (2026-12-15): "its mostly just scrolling honestly. with keyboard it feels
inconsistent and janky … sometimes it works one way, sometimes the other. the only consistent feel i get is from mouse
scrolling." And: "original client tends to 'collapse' overly long messages/snippets/etc. so they can't take multiple
screens. ours doesnt do that and i think it should." Earlier (#2's comment, 2026-12-14): reading a message taller than
the pane by keyboard loses the place — ↑/↓ skip the rest of it, Ctrl+D/U hop the selection and jump the view, no key
scrolls a line.

A spike tried the feel in the message panes. The maintainer liked it ("everything checks out", "overall i like it"),
corrected it step by step (below), and stopped it when it turned into a bug hunt: "we shouldnt turn a spike into a bug
hunt". The spike's bugs (a key's glide followed by a second, corrective glide) came from the current structure, where
about half of the causes that move a view are decided when they happen and the other half by rules that re-judge the
view at every draw (research §A.3). Hence approach (A) below, the maintainer's pick: "(a) seems like the cleanest".

**Done means:** in every scrollable view, every key and the wheel move the view the way the rules below say, the same
everywhere; every view movement but the wheel's and Shift+↑/↓'s glides in a fixed time with easing and never snaps or
glides twice; ↑/↓ read through a long message without losing the place, up and down; long messages and snippets are
collapsed to a few lines and expand in place with a key; the wheel works over Details and the snippet view; the
`terminal` theme's dim text stays readable on a selected message.

## The feel — the maintainer's decisions (2026-12-15)

1. **↑/↓ (`j`/`k`) step the focus one message per press.** While the focused message runs past the edge the press goes
   toward, the press **walks** through it instead (a quarter page), and the focus stays on it.
2. **A message takes the focus only once enough of it shows: three of its lines, or all of a shorter one** (the
   maintainer: "a minimum amount of lines … 3-4 … we also have to figure out what to do with messages that are less than
   3 lines"). Day separators and gaps are not a message's lines. When the next message does not show enough, the press
   moves the focus to it **and** the view glides just far enough to show it — never a quarter page that reveals two
   messages while the focus moves one (the maintainer: "a single press can bring one-two short messages fully into view.
   but only the next press will shift focus" — wrong).
3. **Focusing never jumps to a message's start.** Going **up** into a long message enters it from its end (the
   maintainer: "it needs to go 100%"); when its end already shows, the view stays and further presses walk up.
4. **Ctrl+D/U and PgUp/PgDn move half a page**, the same distance (the maintainer: PgUp/PgDn "scrolls way too much …
   maybe even just the same amount as Ctrl+D/U. Ctrl+D/U feels very comfortable but a bit awkward to use"). The focus
   stays where it is while it is on screen, and follows (the nearest message by rule 2) when it leaves.
5. **Shift+↑/↓ scroll one line** (the maintainer: "i want this changed to shift+up/down"), focus as in rule 4.
6. **Every view movement glides** — steps, half pages, focus that must bring a message into view, jumps — over one fixed
   duration with easing, whatever the distance (the maintainer: "can we make focus use smooth scrolling too? and i would
   also introduce some easing so every smooth scroll transition takes up the same amount of time"). **The wheel stays as
   it is** (instant steps: "the only consistent feel i get is from mouse scrolling"). A glide started while one runs
   continues from where the view is.
7. **Long messages and snippets are collapsed** and expand **in place with a key** (the maintainer: "expand in place
   with a key, like snippets").

## Goals

1. One model of a view's position, shared by every scrollable surface, with exactly one owner of each view's position.
2. The feel above in the message and thread panes, and the same keys meaning the same things in every other view.
3. Collapsing long messages and snippets.
4. #49 and #86 absorbed by the model; #87 fixed.

## Non-goals

- New ways to move between panes or conversations (the sidebar's keys, Alt+↑/↓, the switcher stay as they are).
- Changing the wheel's step or feel.
- Remembering a view's scroll position across restarts.

## Anti-goals (a failure even if it works)

- Any glide followed by a second, corrective glide; any snap during keyboard navigation.
- The focus moving away from a message you are reading while you walk through it.
- A view that moves by itself while you read (new messages, history loading above, a resize) — beyond what it does
  today (following the newest when you are at the newest).
- Typing, focus changes or redraws made slower when nothing scrolls (no frame ticks while idle).

## Constraints

- ratatui + crossterm; the main loop draws once per iteration (research §B). Frames only while a glide runs, like the
  existing `call_tick`/`video_tick` pattern.
- The project's conventions: every new behaviour can be switched off in F6; user-visible words through `tr`; the help
  (F6 → Keys, `?`) and the wiki match the code; TDD; never `cargo fmt`.
- Lines are only known at draw time today, and a line's absolute index changes from draw to draw (partial builds,
  research §A.1, §A.3.5): positions are expressed as (item, line within it).

## Approaches considered

- **(A) One owner per view (chosen).** A shared viewport per scrollable surface owns the destination (`target`), the
  shown position, the focus, and the intents since the last resolve; keys and events only push intents; intents are
  resolved once, against a remembered layout; an animator eases `shown` toward `target`; frames run no rules.
  "Never snaps, never glides twice" holds by construction.
- **(B) Keep the draw-time rules, make each a pure function of the target, animate an offset.** Cheaper to migrate,
  but "the focus follows the scroll" depends on history, so the rules cannot all be made idempotent; the double-glide
  class would recur as wobble (research §A.5).
- **(C) Glide only explicit scrolls; focus moves jump.** Smallest, but breaks decision 6.

## The design

### 1. The viewport

```text
Viewport<K>                       K: an item key (message ts; (channel, ts); a row id; a line number for plain views)
  target:  Pos                    where the view is going: the only position rules read or write
  shown:   Pos + Anim             where it is drawn now: only the animator writes it
  focus:   Option<K>              the selection
  intents: Vec<Intent>            causes since the last resolve, in order

Pos    = Following | At { item: K, line: i32, edge: Top | Bottom }    anchored: growth elsewhere does not move it
Anim   = { from: Pos, start: Instant }                                fixed duration and easing (§3)
Intent = Lines(±n)      the wheel (±3), Shift+↑/↓ (±1)
       | Half(±1)       Ctrl+U/D, PgUp/PgDn
       | Step(±1)       ↑/↓, j/k
       | Reveal(K, Top | Bottom)   a search hit, a link, back/forward, a notification
       | Focus(K)       a click: the focus, no movement
       | Newest | Edge(Top | Bottom)       End/G (and sending); Home/g
       | JumpNew        a conversation opened with unread above the page
       | Toggle(K)      expand/collapse (§4)
       | Relayout       resize, re-wrap, content changed (a message edited, a picture loaded, history above, new below)
```

- **Keys and events only push intents**; they never touch a position.
- **Intents are resolved exactly once**, at the start of the next draw, against the layout of that draw (for the message
  panes, a layout cache per pane like the Threads feed's `Feed`/`Look`, research §A.4). Each intent turns into a new
  `target` and focus, computed from `target` (never from `shown`), by the rules of §2. Then nothing else touches them
  until the next intent.
- **`Relayout` never glides**: the target stays anchored, `shown` snaps to it (a re-wrap is not a movement you made).
- **Frames run no rules**: a frame draws `shown`; mouse rows, links and pills come from what is drawn, as today.
- The anchoring edge is per surface: the message panes are bottom-anchored (they follow the newest); lists and plain
  views are top-anchored.

### 2. The rules, as targets

- **Step(±1)**: the decisions 1–3. Walk = target ± a quarter page (at least a line); the focus stays. Otherwise the
  focus moves one item; the target moves the least that shows the new focus by rule 2 from the side it is entered
  (going up: its end). An item that already shows enough leaves the target where it is.
- **Lines / Half**: the target moves; then one follow rule: a focus no longer on the target view moves to the nearest
  item that shows enough there (today's `follow_view`, with rule 2 in place of "whole").
- **Reveal(K, side)**: the least move that shows K by rule 2 from `side`.
- **Newest**: `Following`. **Edge(Top)**: the first item at the top. **JumpNew**: the "— new —" line at the top.
- **Older history arriving at the top while you scroll up** (today's `maybe_load_older`) is asked when the target
  reaches the top, and arrives as `Relayout`.
- **Lists** (Threads, Activity, Huddles, the sidebar, the popups' lists, Details' Members and Pins) use the same core
  with short items, so Step is "one item" and walking rarely applies. Today's `bring_into_view`, `follow_view`,
  `view_edge` and `keep_spot` become these target rules; nothing runs on every draw.
- **Plain views** (help, the snippet view, F6, Details' About): `K` = line, no focus; Step is one line, Half is half a
  page — as today, now gliding.
- **The keys**: ↑/↓, `j`/`k`, Ctrl+D/U, PgUp/PgDn, Home/End/`g`/`G` and Shift+↑/↓ mean the same in every view that has
  them. PgUp/PgDn act on the view that has the focus, never on the conversation behind a dialog (today they reach it:
  a dialog without its own PgUp binding falls through to the Global one, `scroll_page` in `event_loop.rs`) —
  controller's call: a fix, as it surprises.

### 3. Gliding

- One duration and easing for every glide: **160 ms, ease-out cubic** (what the maintainer tried and kept), restarting
  from the shown position when the target changes mid-glide.
- **Distance**: counted in the current layout between `shown` and `target`, both anchored, so history loaded above or
  messages arriving below mid-glide do not change it.
- **Long jumps** (more than two pages: a search hit, End from far up, back): `shown` first snaps to one page short of
  the target, then glides the last page — agreed with the maintainer (2026-12-15) after the why: a glide takes ~10
  frames, so over 800 lines each frame jumps ~80 and nothing stays recognisable (it reads as flicker); those frames
  would also lay out history shown for 16 ms each. The last page's glide shows where you arrived and from which side.
- **Frames**: a 16 ms tick, only while a glide runs; a frame tick redraws and skips the loop's housekeeping (research
  §B). Measure a whole app frame in release before settling the interval (there is a pane-frame measurement:
  `build_lines_cost`; none for a whole frame).
- **The switch**: F6 → a "smooth scrolling" switch, on by default (the project's convention); off, every glide is an
  instant move to the target. Controller's call: no automatic detection of SSH or sixel; the switch is the answer for
  a slow link.

### 4. Collapsing

- **What**: a message whose laid-out body is taller than **12 lines** shows its first 12 and then a line
  `+N more lines · <key> to expand` (translatable), like the Threads feed's cut at 12 and the snippet preview's
  `+N more lines`. Snippets keep their 5-line preview and expand in place the same way (Answers 1). Controller's call on the number: Slack
  documents no threshold for ordinary messages (research §C.1); 12 is what ttyak's feed already uses, and the number is
  a setting (F6, `0` = never collapse).
- **The key**: `z` on the focused message toggles expanded/collapsed — its long text and its snippets alike (free in the
  Messages context; the sidebar's fold key, so the same idea) — controller's call. The snippet viewer key (`␣o`) stays.
- **State**: expanded messages are kept per visit, as Slack's own client does (the maintainer: "original client does not
  preserve expansion"): a message expanded in a conversation collapses again when you leave it (another conversation, a
  view) or, in the thread pane, when the thread closes.
- **With the rules**: a collapsed message is short, so ↑/↓ step over it; expanding is a `Toggle` that keeps the message's
  top where it is (the target is anchored at its top) and then walking reads it; collapsing keeps its top too.
- Everywhere a message is drawn whole today (the message and thread panes); the Threads feed and Activity keep their
  own cuts.

### 5. #49, #86, #87

- **#49**: the wheel over Activity and Huddles sends `Lines(±3)` like the Threads feed (controller's call: consistency
  with the feed, and the wheel is what the maintainer calls consistent); the `scrolled` flag goes with the old code.
- **#86**: the wheel over Details (its lists and About) and the snippet view scrolls them. The profile card and the
  picture viewer have nothing to scroll: the wheel stays inert there (controller's call: "next person / next picture" on
  a wheel is too easy to trigger) — #86 says so when it closes.
- **#87** (a unit of its own): in the `terminal` theme `selection` and `dim` are both `DarkGray`; dim text drawn on a
  selected message takes another colour (the theme's `strong`, or `Gray`, whichever the builder finds readable in all
  three themes) — a test that no built-in theme has `selection == dim`, and the theme file docs (and the theme picker)
  warn when a custom theme makes them equal.

## Testing

- The existing harness that drives "act, then draw" for both panes and the lists (research §A.4, `threads.rs` tests)
  gets a fake clock: each frame asserted. **The regression test of the spike's bug**: after the last intent, no frame
  changes the target, and the shown position reaches it monotonically — for every intent kind, both directions, both
  panes, and a list.
- The maintainer's cases as tests: a message the screen minus five lines tall above a one-liner, walked up and down; a
  message ending one line above the bottom; three short messages below a tall one (one focus move per press); going up
  into a tall message (entered from its end).
- Collapse: the cut, the note, toggle in both directions keeping the top, ↑/↓ over collapsed and expanded messages.
- Live: the maintainer's own daily use is the real test; before that, a live check in an instance with the test
  accounts (a conversation with long messages and snippets) and a measured whole-frame cost in release.

## Left to the builder

- The exact types and module layout of the shared viewport (one generic type, or a trait with per-surface layout
  providers), and how far each surface's old state is removed rather than adapted.
- The layout cache of the message panes (what is cached, when it is invalidated).
- The order of migration across surfaces (the plan will cut units by surface).
- Which colour #87 uses.

## Answers for the builder

From the builder's read (2026-12-15). All are the controller's calls unless marked, each with what it costs if wrong;
the maintainer checks them when approving.

1. **Snippets expand in place too** (the maintainer, 2026-12-15: "i dont particularly like this discrepancy. can we allow
   snippets to expand/collapse in-place the same way?"). `z` on a message toggles its long text and its snippets
   together. The first expansion of a snippet fetches its full text as the snippet viewer does (`Net::SnippetText`),
   with a `loading…` row in its place meanwhile and an error row if it fails; the text is kept for the session per file,
   so collapsing and expanding again is instant. In place it shows at most **500 lines**, then
   `+N more lines · ␣o to view` (the viewer stays for the rest) — controller's call on the cap. Expanded snippet text is
   clipped like the preview (no wrapping), as today.
2. **Which lists take which rules.**
   - Threads, Activity and Huddles (they show messages and items you read): the message panes' rules — Ctrl+D/U and
     PgUp/PgDn move the view half a page, the focus stays while on screen and follows when it leaves (today Ctrl+D/U
     jump their selection half a page). This is the "same keys, same meaning" the maintainer asked for.
   - The sidebar keeps its behaviour (a non-goal): its selection *is* the open conversation, so a scroll there must not
     move the focus; the wheel keeps stepping it. It only gains glides for its offset.
   - The popups' lists (switcher, search results, pickers, menus, the mover, save, emoji) keep "the selection moves, the
     view follows the selection" — what Enter picks is the selection — and gain glides.
   - F6 is a list with a selection (not a plain view), as the popups'.
   - PgUp/PgDn from the composer still scroll the conversation above it (the composer is not a view of its own); only
     a dialog stops them reaching the conversation behind it.
   Costs, if wrong: a list unit's key handling, not the model.
3. **The 12-line collapse counts the message's text** (with code blocks and attachment text). Pictures, files, snippet
   previews, "Sent using", reactions and the thread summary always show under the cut text and its `+N more lines`
   note. The cut lives in the body's build, per part, not as a line cut after layout (no sliced pictures, no hidden pills
   or reply counts). Costs, if wrong: a picture-heavy message stays tall.
4. **Content changes keep a glide going.** A new message, a reaction, a loaded picture or history arriving mid-glide
   change nothing in the glide: `shown` and `target` stay anchored `Pos` through any relayout. Only a **re-wrap** — the
   view's width or height changed (resize, the thread pane opening, the composer growing) — snaps `shown` to the target.
   Costs, if wrong: a rare jump on a re-wrap mid-glide.
5. **A walk ends with a two-line peek past the focused message's end** (the maintainer asked for advice: "maybe 2-3 lines
   overscroll … so the user can clearly see that this message has ended"; the controller advised two, agreed): the
   quarter page is clamped so the view stops **two lines past** the message's edge — usually the gap and the next
   message's first line. That is fewer than the three lines that let the focus move without the view moving, so the
   next press moves the focus and glides a little; every press moves something. The maintainer's cases are tested with
   this clamp.
6. Smaller: a search hit or link landing in a collapsed message whose match is under the cut expands it; collapsing a
   message whose top is above the view brings its top into view (it glides there).
