# Navigation rework (0.14.0, #2): research for the design

Read-only research at master 56ba99b. Labels: **VERIFIED** (read in the code, file:line at 56ba99b), **DOCUMENTED** (a
public source says so, URL given), **INFERRED** (my reasoning or general knowledge, not checked). Nothing was built
or run; the cost numbers come from the project's own history records.

---

## A. One model for the view's position

### A.1 What the message pane keeps today (VERIFIED)

`MessagePane` (`crates/ttyak/src/tui/messages.rs:157-209`) has 19 fields. Six of them are the position and the
focus: `anchor` (the message at the bottom edge; None = following the newest), `scroll` (lines of that message, or
of everything, hidden below), `down` (lines still to scroll down past the anchor, used at the next draw), `selected`,
`shown` (the selection already brought into view once), and `top`. Six more are **one-shot flags that carry a cause from
key time to draw time**: `put`, `newest`, `scrolled`, `moved`, `clicked`, `jump_to_new`. Two record the last draw:
`rows` (the message on each row) and `area`. Key handlers can see geometry only through those, as it was at the
last draw.

The pane has no layout cache. Every draw builds the lines of about `BUILD_CHUNK` = 100 messages around the anchor,
growing the range until it holds `scroll + 2*height` lines (`messages.rs:413-462`). A line's absolute index
therefore changes from draw to draw (`from` moves). The only stable coordinate is (message, line within it).

### A.2 Every cause that changes a pane's view or selection

"Decided" means where the resulting position is computed. **K** = at key/event time, **D** = in `draw`.

| # | Cause | Entry point (VERIFIED) | What it sets | Decided |
|---|---|---|---|---|
| 1 | ↑/↓, j/k | `event_loop.rs:1238-1248` → `move_selection` (`messages.rs:290`) | `selected`, `put=false`, `moved` | selection **K**; view **D** by `keep_in_view` (`messages.rs:513-524`, `726-739`) |
| 2 | ↑ on the oldest loaded message | `event_loop.rs:1242-1246` → `load_history` | asks for a page | **K** (network) |
| 3 | Home/End (g/G) | `event_loop.rs:1259-1260` | selection to an end | view **D** (`keep_in_view`; End reaches "following" through the re-anchor at `592-593`) |
| 4 | Ctrl+U/D (half page) | `event_loop.rs:1261-1276` | `scroll_up/down(half)` **and** `move_selection(±shown/2)` | both **K**, then the off-screen rules **D** |
| 5 | PgUp/PgDn (global; also from the composer) | `scroll_page` `event_loop.rs:6860-6870` | `scroll_up/down(height-3)` | **K**; selection follows **D** (`follow_view`) |
| 6 | Wheel over the panes | `event_loop.rs:6549-6555` (±3 lines; up also `maybe_load_older`) | `scroll_*`, `scrolled`, `moved` | **K**; selection follows **D** |
| 7 | Click | `MessagePane::click` `messages.rs:366-374` | `selected`, `clicked` | **D**: a tall message clicked keeps the view (`519`) |
| 8 | Focus into the pane from the composer | `event_loop.rs:1222-1225` | selection = newest, `to_bottom` | **K** |
| 9 | Send / upload | `event_loop.rs:819-823`, `870-874` → `to_bottom` | `anchor=None`, `newest` | **K**; selection moved onto the newest **D** (`557-563`) |
| 10 | Switch conversation | `event_loop.rs:528-532` | `new_since`, `jump_to_new`, `to_bottom`, `selected=None` | **K** reset; jump **D** |
| 11 | Jump to "— new —" | `messages.rs:525-539` (and `427-428`: the target is kept in the build) | `scroll`, maybe `selected` | **D**, once (`jump_to_new` cleared) |
| 12 | Older history page arrives | `handle_net Net::History` `event_loop.rs:7116-7146` → `prepend_page` | timeline grows above | **D**: anchored at the bottom, so the view does not move |
| 13 | New message arrives / edits / reactions / deletes | `live::add_message`, upserts | timeline changes | **D**: following → shows; anchored → stays; selection pushed off a following pane is "left" (`564`) |
| 14 | Anchor message deleted | `messages.rs:420-423` | `to_bottom()` | **D** |
| 15 | Re-wrap: resize, thread opened beside (width), composer grows (height), avatars or images setting | layout inside `draw` (`event_loop.rs:7716-7797`, composer heights at about `7720` and `7788`) | another `width`/`height` | **D**: the bottom anchor keeps the bottom; a selection pushed off an anchored pane is "brought back" (`565-571`) |
| 16 | Search hit / link / step back or forward | `select_hit` `event_loop.rs:2505-2527`, `land_nearest` `2654-2659`, `check_link_reply` `2699` → `MessagePane::select` (`messages.rs:280`) | `selected`, `put=true`, `shown=None` | **K** selection; view **D** (`keep_in_view`); may first page back (`continue_seek`) |
| 17 | History place restore | `place()` `event_loop.rs:2075-2097` stores only `kept_selection`, not the scroll | — | the view is rebuilt from the selection **D** |
| 18 | Thread opened | `event_loop.rs:1821-1822` (`thread_pane.to_bottom`, `selected=None`) | thread pane reset | **K** |
| 19 | Composer editing a message | `editing` (`event_loop.rs` sets `app.messages.editing` in draw) | `keep` = editing when unfocused (`511-512`) | **D** |
| 20 | Mark unread | `event_loop.rs:3812-3815` | `new_since`, no jump | **D** (the line only) |
| 21 | The re-anchor itself | `messages.rs:590-598` | `anchor`/`scroll` recomputed **from what is on screen** | **D**, every draw |
| 22 | Clamp | `messages.rs:540` | `scroll ≤ total-height` | **D**, every draw |
| 23 | Nothing selected + scroll | `messages.rs:573` | selects the bottom message on screen | **D** |

Threads, Activity and Huddles add these:

| Cause | Where (VERIFIED) | Decided |
|---|---|---|
| keys `move_by` → `follow=true` | `threads.rs:202-209`, `activity.rs:488-497`, `huddles.rs:171-178` | view **D** (`bring_into_view`, `threads.rs:605`) |
| wheel over Threads `scroll_by(±3)` → `scrolled` | `event_loop.rs:6537-6539`, `threads.rs:219-222` | selection follows **D** (`threads.rs:561`) |
| wheel over Activity / Huddles → `view_action(Up/Down)` (moves the selection, never scrolls) | `event_loop.rs:6541-6546` | so their `scrolled` is never set: **#49** |
| list changed / re-wrapped, no scroll → `keep_spot` pins the selection's row | `threads.rs:543-546`, `activity.rs:828-832`, `huddles.rs:268-271` | **D, every draw that has no scroll or key** |
| Activity: last item on screen → scroll to show the loading line | `activity.rs:839-843` | **D, every draw** |
| sidebar offset from the selection | `sidebar.rs:340-345` | **D, every draw** |
| Details' first row from the selection | `details.rs:117` | **D, every draw** |
| Help / snippet clamp | `help.rs:41-44`, `59`; `snippet.rs:41-44` | **K** + clamp **D** |

### A.3 What fights a single owner

1. **Rules that run on every draw and compare against the shown position.** The "off screen" block
   (`messages.rs:551-575`), with `follow_view`, "brought back" and "onto the newest", runs on every draw. In the spike,
   each frame of a glide was a draw, so a rule saw a part-way position, judged the selection off screen or cut, and
   issued its own corrective glide (spike diff, `messages.rs` hunks at 626, 689). That is the "double glide". The same
   holds for `keep_spot` (Threads, Activity, Huddles), the Activity loading-line rule, and the sidebar/Details
   offsets if those ever animate.
2. **Re-anchoring from the screen** (`messages.rs:590-598`). The pane's only position is re-derived from what was
   drawn. Once drawn ≠ intended (an animation), the intended position is lost, and the next rule reads the
   in-between frame as the truth.
3. **Causes carried as flags and resolved at draw** (`put`, `newest`, `scrolled`, `clicked`, `jump_to_new`, `down`,
   `follow`). This is an intent queue in disguise, but a lossy one. Two causes in one event loop turn merge (Ctrl+D both
   scrolls and moves the selection), and later draws cannot tell which cause is still running.
4. **Geometry known only at draw time**: the pane's width and height (layout inside `draw`), wrapped message heights,
   picture rows, the "new" line, the notes on top, day separators, author-group blank rows. Key handlers decide
   blind and read `rows` from the last draw. The spike's `revealed`, `selected_cut` and `on_screen` did exactly
   that.
5. **Partial builds**: a line index is valid only for one build, so positions and distances must be expressed as
   (message, line in message) and converted per layout.
6. **Two kinds of focus-taking**. A key move "brings into view" (`keep_in_view` shows a tall message from its *start*).
   A scroll "follows" (`follow_view`, the nearest *whole* message on screen). These are two policies for the same
   question, and the rules choose between them by flags.

### A.4 The proposed shape: one `Viewport` per scrollable surface (INFERRED design)

```text
Viewport<K>                 // K: item key (message ts; (channel, ts); row id; line number for plain views)
  target:  Pos              // where the view is going; the only position rules read or write
  shown:   Pos (+ anim)     // where it is drawn now; only the animator writes it
  focus:   Option<K>        // the selection, owned here too
  intents: Vec<Intent>      // causes since the last resolve, in order

Pos  = Following | At { item: K, line: i32, edge: Top|Bottom }   // anchored: not moved by growth elsewhere
Anim = { from: Pos, start: Instant, dur: 160ms, ease: cubic-out }  // retargeting: from = the current shown
Intent = Lines(±n) [wheel, Shift+↑/↓] | Half(±1) [Ctrl+U/D, PgUp/PgDn] | Step(±1) [↑/↓]
       | Reveal(K, from: Top|Bottom) | Focus(K) [click: no move] | Newest | Edge(Top|Bottom)
       | JumpNew | ResizeOrContentChanged
```

The rules:

- **The keys and the events only push intents.** They never touch the position.
- **The intents are resolved exactly once**, at the start of the next draw, against a fresh layout. The layout is the
  lines and owners as built now; for the message pane, a layout cache per pane, like the Threads feed's `Feed` +
  `Look` (`threads.rs:127-135`, `516-530`), so a resolve does not rebuild. Each intent turns into a new `target`
  and focus, computed from the **target** and never from `shown`.
  - Step(±1): if the focus runs past the edge it moves toward, walk ¼ page inside it (focus stays). Else the next
    message gets the focus and the target moves just enough to show 3 of its lines, or all of a shorter one. Going up
    it is entered from its end.
  - Lines/Half: the target moves; then **one** follow rule ("the focus is off the target view → the nearest item
    meeting the 3-line rule") runs on the new target.
  - Reveal(K) (search, link, back): the target shows K by the 3-line rule from the side it is entered.
  - Newest: `Following`. JumpNew: the target puts the "— new —" line at the top.
  - ResizeOrContentChanged: the target is kept as an anchor, and nothing glides. A re-wrap snaps the shown position to
    the target; animating a re-wrap is wrong.
- **The animator** advances `shown` toward `target` on each frame tick. Distance = line(target) − line(shown) in the
  current layout. Both are anchored, so history loaded above or messages arriving below mid-glide do not change the
  distance. A new target mid-glide restarts the 160 ms curve from the current shown position (the spike's
  retargeting).
- **Frames run no rules.** A frame draws `shown`. Rows, links and pills for the mouse come from `shown`, as now.

**What stays per surface.** The message panes are bottom-anchored, partly built, with focus walking inside tall
items. Lists (Threads, Activity, Huddles, sidebar, popups' lists) are top-anchored, fully built and cached, with
mostly short items. Plain line views (Help, snippet view, prefs, Details "About") have no items: K = line, and focus
is absent. The `Viewport` logic can be shared; the layout provider (`fn span(K) -> (first,last)`, `total`) and the
anchoring edge are per surface. Today's `threads::{bring_into_view, follow_view, view_edge, keep_spot}` become the
target rules of the shared core.

**Tests.** The existing harness (`threads.rs:661-780`: `Act`, `OnScreen`, `wheel_through_tall`,
`keys_and_changes_on_tall`) already drives "act, then draw" for both panes and the lists. With a fake clock (an
`Instant` passed into the animator), each frame can be asserted. The rule that "a frame after the last intent never
changes the target" becomes a test, and that is the double-glide regression.

### A.5 Alternatives

- **(B) Declarative target, recomputed every draw.** Keep the draw-time rules, but make each one a pure, idempotent
  function `(target, layout, focus) → target`, never reading `shown`. The animation is only a presentation offset
  (`shown = target − remaining(t)`). This migrates more cheaply, because today's draw code becomes "compute the
  target". The flags stay as they are and are still consumed once. The risk: every rule must be free of hysteresis
  and agree with the others, or the target flips between frames. Each flip is a retarget, so it shows as a wobble
  rather than a double glide. It is harder to reason about than (A), and "focus follows scroll" depends on history
  (scrolled since the last draw), which is not idempotent.
- **(C) Animate only explicit scrolls.** The wheel, PgUp/PgDn, Ctrl+U/D and Shift+↑/↓ glide. Focus moves (↑/↓, search,
  back) still jump minimally, with today's rules. This is the smallest change, and the double glide cannot happen,
  because rules only ever snap. It goes against the maintainer's "every view movement glides, never snaps", so it
  makes sense only as a first step.

### A.6 #49 and #86 under the model (VERIFIED facts, INFERRED fit)

- **#49**: Activity and Huddles have a `scrolled` flag that is never set (`activity.rs:370`, read `826`; `huddles.rs:80`,
  read `266`), because the wheel over them moves the selection (`event_loop.rs:6541-6546`). With a shared
  `Viewport`, the wheel over any list sends `Lines(±3)`, like the Threads feed. The flag disappears into the intent,
  which closes #49 either way. Deciding: the wheel over Activity/Huddles scrolls (like Threads) or keeps stepping
  the selection.
- **#86**: `wheel_in_popup` (`event_loop.rs:3958-3992`) has no branch for Details, the profile card, the snippet view
  or the picture viewer. The snippet view has `scroll_by` (`snippet.rs:41`) and becomes a line `Viewport`. Details
  lists are selection-only (`details.rs:68`; offset derived at `117`). The profile card (`profile.rs:50`, `step`
  between people) and the viewer (`viewer.rs:41`, `step` between images) have nothing to scroll. For those two,
  the wheel would mean "next/previous", and that is a decision, not a model question.

---

## B. Animation in this event loop

- **Draw scheduling (VERIFIED).** `run_workspace` draws **once per loop iteration, unconditionally**
  (`event_loop.rs:5580-5583`), then does about 20 housekeeping calls (`5584-5607`: title sync, a status snapshot
  serialised and written only on change `status_file.rs:234-248`, notifications, `request_thumbs/authors/...`), then
  waits in one `tokio::select!` (`5611-5690`). Wakers: terminal events, network, RTM, update, the 500 ms `tick`
  (`5559`), the 100 ms `call_tick` only in a call (`5562`, `5684`), and the 40 ms `video_tick` only with a player
  (`5560`, `5685`). Idle redraw is therefore 2/s.
- **Stopping when idle (VERIFIED pattern).** The guarded branch `_ = x.tick(), if cond => {}` already exists
  (`call_tick`, `video_tick`). The spike added `glide_tick` (15 ms, `MissedTickBehavior::Delay`) guarded by
  `gliding()`. When no glide runs, the branch is disabled and costs nothing. The spike computed the position from
  elapsed time, so dropped frames only reduce smoothness, never lengthen the glide. Keep both.
- **Cost of a frame (VERIFIED from records).** The `build_lines_cost` test (`messages.rs:1799-1846`, `#[ignore]`) runs
  as `cargo test --release --target-dir <scratch> -p ttyak build_lines_cost -- --ignored --nocapture`
  (`docs/agents/workflow.md:413`). Recorded: a pane frame is 0.31 / 0.41 / 0.56 ms in 1 000 / 5 000 / 20 000 messages,
  release, text only (`docs/history/0.1-0.9.md:1595-1597`). Debug is about 4× (`0.1-0.9.md:1503-1504`). A cached list
  frame (Activity) is 1.1 ms in debug (`0.1-0.9.md:5504`). There is also `busy_workspace_cost` (`event_loop.rs:11235`).
  A full app frame (sidebar, panes, status, plus the per-iteration housekeeping) was not measured. **To do:** measure
  a whole `draw()` + housekeeping per frame before committing to 60 fps.
- **The terminal side (INFERRED).** A scroll changes nearly every cell of the pane. ratatui's diff then rewrites the
  whole pane each frame (no terminal scroll regions), about 5k cells for 120×40, roughly 15–40 KB of output with
  colours. A 160 ms glide at 60 fps is 10 frames, about 150–400 KB per glide. That is fine locally, but over SSH on a
  slow or high-latency link it queues and stutters. **Pictures:** kitty uses placeholder cells (`reattach_pictures`,
  `media.rs:585-599`), so moving them is cheap. Sixel slices are re-sent for every frame they move
  (ratatui-image `sliced`), which is heavy. Halfblocks are plain cells. `request_thumbs` runs every iteration and
  would ask for thumbnails of pictures that only flew by during a glide.
- **The frame interval (INFERRED).** Use 16 ms (60 Hz) locally and let the time-based curve absorb missed frames.
  Over SSH, or when a frame took longer than the interval, fewer frames are fine: 30 Hz still reads as smooth for
  160 ms. Offer a setting (smooth scrolling: on/off, maybe a duration), and consider defaulting it off when
  `SSH_CONNECTION` is set. The spike's `TTYAK_SMOOTH=0` was the env-var version of that. Housekeeping on frame ticks
  should be skipped (draw only), or the per-frame cost grows with everything else the loop does.

---

## C. Collapsing long messages

### C.1 What Slack's clients do

- **DOCUMENTED.** Legacy attachment `text`: *"The content will automatically collapse if it contains 700+ characters
  or 5+ line breaks, and will display a "Show more..." link to expand the content."*
  https://docs.slack.dev/legacy/legacy-messaging/legacy-secondary-message-attachments/
- **DOCUMENTED.** Block Kit section block, `expand`: *"Whether or not this section block's text should always expand
  when rendered. If false or not provided, it may be rendered with a 'see more' option to expand and show the full
  text."* No threshold is given. https://docs.slack.dev/reference/block-kit/blocks/section-block
- **DOCUMENTED.** Slack's status page for 2025-07-22/23 has an incident with the "See more" link in *"long messages
  sent by an app or integration"*, which confirms the feature exists for app messages. https://slack-status.com/2025-07-23
- **DOCUMENTED.** The `/collapse` and `/expand` slash commands hide or show inline images and videos in the current
  channel, for you only. https://slack.com/help/articles/201259356 (and Computerworld's guide:
  https://www.computerworld.com/article/1618147/become-a-slack-master-with-slash-commands.html)
- **DOCUMENTED (secondary).** Snippets are the recommended form for long code because they collapse
  (https://slack.com/help/articles/204145658-Create-a-snippet; community answers point there). Code blocks
  (```` ``` ````) are not described anywhere as collapsing.
- **Not found.** I found no public source for the thresholds of the web/desktop client's "Show more" on ordinary
  user messages (rich_text), for how many snippet lines show before "expand", or for whether an expansion persists
  across channel switches or reloads. Treat any number as **INFERRED** until the maintainer observes it in the real
  client: at which line count "Show more" appears, whether it is per message or per block, whether an expanded
  message stays expanded after leaving and coming back.

### C.2 What ttyak does today (VERIFIED)

- **Snippets.** `snippet_preview` (`messages.rs:753-769`) shows `SNIPPET_PREVIEW` = 5 lines (`742`), clipped not
  wrapped, then "+N more lines · ␣o to view" (the Open key, `748-751`). "To view" opens the snippet overlay
  (`snippet.rs`). No expand happens in place.
- **The Threads feed** already cuts a long parent: `ROOT_LINES` = 12 lines, then "… more" (`feed.rs:21-22`,
  `164-167`, a line-based replace after layout; Enter opens the thread).
- **Activity** cuts excerpts at `EXCERPT_LINES` = 3 with "…" (`activity.rs:268-269`, `1115-1117`).
- **The message panes** show everything. `build_shown` (`messages.rs:1076-1177`) adds the header, then
  `message_body` (`1181-1273`): the text via `render_blocks` (`text.rs:340-372`; code blocks are **wrapped in full**,
  `357-360`), then attachments, files, snippet previews, picture rows, "Sent using", reactions and the thread summary.
  Each line gets an owner (the message ts), which is what the focus/walk rules use.
- Only rich_text blocks are rendered (`slack-core format.rs:276-278`). Section blocks fall back to `text`, so
  Slack's `expand: true` cannot be honoured without adding section blocks.

### C.3 Where collapse could live and how it meets the focus rules (INFERRED design)

- **Cut after layout, by line count, per message.** This is the same technique as the feed's `ROOT_LINES`. In
  `message_body` (or right after it in `build_shown`), if a collapsed message's body has more than N rows, keep the
  first N−1 and add "Show more (+M lines) · <key>". The owner stays the message, so focus and walk rules are
  untouched. Choosing N against the pane height (for example `min(N, height/2)`) keeps a collapsed message under
  half a screen. A separate, smaller cut for code blocks and snippet previews would be a sub-case: per block, like
  the attachment rule.
- **State.** A set of *expanded* messages, `HashSet<(channel, ts)>` on the `App` or the `Workspace`, outliving the pane.
  Leaving and coming back then keeps what you opened. It could be dropped at quit or kept in drafts or history, which
  is a decision. The pane needs no state of its own. The built lines depend on it, so a toggle must invalidate the
  message pane's (future) layout cache and the feed/Activity caches (`Look`/`dirty`).
- **The focus rules.** Collapsed, a message is short and ↑/↓ step over it. Expanding it makes it tall in place. The
  model should treat expand as `ContentChanged` anchored at the **focused message's top** (it grows downward, and
  the view stays where you were reading). After that, ↓ walks through it as for any tall message. Collapsing while
  part-way through it should re-anchor to its top (a Reveal from the top), with a glide. Auto-collapse should never
  hit the message being edited, nor the message a search or link put the focus on (INFERRED; a decision).
- **Keys (VERIFIED as free).** In the Messages context (`keymap.rs:543-565`; Space is the leader, `935-937`), the
  bound keys are up/k, down/j, home/g, end/G, Ctrl+U/D, Enter, Esc, i, ?, and the leader chords
  r e d y Y o s p u U h T m. Global adds Ctrl+Q/K/F/A/T/O, F1/F6, PgUp/PgDn, Tab/Shift+Tab, Alt+…, and leader
  `f c n a h w`. Free and fitting: **`z`** (vim's fold; already the sidebar's FoldSection, `keymap.rs:540`, so it
  means "fold/unfold" across contexts), **`<leader> z`**, or **`x`**. Shift+↑/↓ are free (the spike used them for one
  line). The mouse can use a click on the "Show more" row: it is a row owned by the message, so a hit-test like
  `pills` works.

---

## D. Open questions for the maintainer

1. Collapse thresholds. What does your Slack client do: at how many lines or characters does "Show more" appear on
   a normal message? Does it treat code blocks and snippets separately? Does an expansion persist after leaving the
   channel? Should ttyak follow that, or use a pane-relative cap (for example "never more than half the pane")?
2. Should expanded messages be remembered (per session, or across restarts), and should there be a "collapse
   everything again" key or a setting to turn collapsing off?
3. The wheel over Activity/Huddles: scroll (like Threads) or step the selection (as now)? This decides #49. What
   does the wheel do over the profile card and the picture viewer, which have nothing to scroll (#86)?
4. Smooth scrolling over SSH or with sixel pictures: on, off, or automatic? Should it be a setting, with what default?
5. Should Home/End, search/link jumps and history steps glide even over thousands of lines (an eased 160 ms over
   any distance), or jump and glide only the last screen?
6. Should Threads, Activity, Huddles and the popups get the glides in this milestone, or only the two message
   panes first, with the shared `Viewport` written so the others can follow?
