//! The position of a scrollable view, with one owner: a [`Viewport`] per surface keeps where the view is going (the
//! target), where it is drawn now (the shown position, gliding toward the target) and the focus. Keys and events only
//! [`push`](Viewport::push) intents; [`resolve`](Viewport::resolve) turns them, once each, into a new target and focus
//! against the layout of that draw; [`frame`](Viewport::frame) only says which line to draw at the top. Nothing moves
//! the target or the focus at draw time, so a glide is never followed by a second, corrective one.
//!
//! Positions are anchored to an item and a line in it, not to a line of everything laid out: what is laid out changes
//! from draw to draw (history arriving above, new items below, a partial build), the anchor does not.
//!
//! A frame costs the items on the view, not the items laid out (see [`Layout::item_at`]).
//!
//! Time comes in as `now` parameters, so the tests run on a fake clock.

use std::ops::Range;
use std::time::{Duration, Instant};

/// Every glide takes this long, whatever its distance.
pub const GLIDE: Duration = Duration::from_millis(160);
/// The frame tick while a glide runs.
pub const FRAME: Duration = Duration::from_millis(16);
/// An item takes the focus once this many of its lines show (or all of a shorter one).
pub const MIN_SHOWN: usize = 3;
/// A walk through an item stops this many lines past its edge, so its end is plain to see (fewer on a view too
/// short to keep a line of the item besides).
pub const PEEK: usize = 2;
/// A move longer than this many views snaps to one view short of its target first, then glides the rest.
pub const LONG_JUMP_PAGES: usize = 2;

/// An edge of the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
}

/// A position of the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pos<K> {
    /// At the end of everything laid out, staying there as items arrive (a bottom-anchored view at its newest).
    Following,
    /// Line `line` of `item` (counted from the item's first line; it may run past the item's end, into the lines after
    /// it) is on the view's `edge` row.
    At { item: K, line: usize, edge: Edge },
    /// Top line `line`, counted from the top of everything laid out. Either a top-anchored view at its very top
    /// (`line` 0: it stays there as items arrive above, the mirror of [`Pos::Following`]), or a view whose anchoring
    /// edge is in the lines above the first item (notes on top).
    Start { line: usize },
}

/// A cause that moves the view or the focus, pushed when it happens and resolved once, at the next draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent<K> {
    /// The wheel (±3), Shift+↑/↓ (±1): lines, at once.
    Lines(isize),
    /// Ctrl+U/D, PgUp/PgDn: half views.
    Half(isize),
    /// ↑/↓, `j`/`k`: the focus one item, or a walk through a tall focused item.
    Step(isize),
    /// A search hit, a link, back/forward: the focus on the item, shown from that side.
    Reveal(K, Edge),
    /// A click: the focus on the item, the view stays.
    Focus(K),
    /// End/G, sending: following the newest, the focus on it.
    Newest,
    /// Home/g (`Top`), the end (`Bottom`).
    Edge(Edge),
    /// The "— new —" line at the top.
    JumpNew,
    /// The item was expanded or collapsed (pushed with the change, resolved against the layout after it): the view's
    /// top line stays where it was; an item that got shorter with its top above the view brings its top into view.
    /// The focus goes to the item.
    Toggle(K),
    /// The item changed height without being the focus's doing (long text collapsed by leaving, a snippet's text
    /// arriving, the setting changed): as [`Intent::Toggle`], but the focus stays where it is.
    Resized(K),
    /// What is laid out changed: `rewrap` when the view's width or height did (the view snaps to its target),
    /// else content (a glide goes on).
    Relayout { rewrap: bool },
}

/// What a surface lays out, as of this draw. Lines count from the top of everything laid out.
///
/// The contract (a layout may build only part of what it has, a long history):
/// - `span`, `first`, `last`, `neighbour` and `item_at` speak only of items that are laid out: `first` and `last` are
///   the ends of the build and `neighbour` returns `None` past them, never an item without a `span`. (The viewport
///   treats such an item as no neighbour.)
/// - More beyond the build is said by [`more_above`](Layout::more_above) / [`more_below`](Layout::more_below): a
///   step or a scroll that reaches that end of the build then asks for more ([`Viewport::wants_more`]) instead of
///   moving onto an item that is not there.
/// - The build holds the target and the shown position (the target ± two views) and every item a pushed intent
///   names ([`Intent::Reveal`], [`Intent::Focus`], [`Intent::Toggle`]): the surface pushed them, so it knows them.
/// - For [`Intent::Edge`], [`Intent::Newest`] and [`Intent::JumpNew`], the build reaches the end (or the new line)
///   they go to: those intents go to an end of the build, and a later build beyond it does not move them on. So
///   `more_above`/`more_below` then mean "not loaded", not merely "not built".
/// - Lines above the first item (notes on top) count in `total`; positions in them are [`Pos::Start`].
/// - A draw whose layout changed (items arrived, went, changed height, or the view's size changed) pushes
///   [`Intent::Relayout`] before the next resolve; until it is resolved, a target whose item is not laid out holds
///   its last top line.
pub trait Layout<K> {
    /// The view's rows.
    fn height(&self) -> usize;
    /// Lines laid out.
    fn total(&self) -> usize;
    /// An item's lines; None: not laid out (gone, or not built).
    fn span(&self, item: &K) -> Option<Range<usize>>;
    /// The laid-out item `delta` steps away; None past the ends of the build.
    fn neighbour(&self, item: &K, delta: isize) -> Option<K>;
    /// The first laid-out item.
    fn first(&self) -> Option<K>;
    /// The last laid-out item.
    fn last(&self) -> Option<K>;
    /// The "— new —" line, for [`Intent::JumpNew`].
    fn new_line(&self) -> Option<usize> {
        None
    }
    /// Lines just above `item` that go with it (a day's or a section's header, a thread's channel line): a move that
    /// brings the item's first line to the view's top brings them too. They belong to no item otherwise (a focus never
    /// rests on them).
    fn lead(&self, _item: &K) -> usize {
        0
    }
    /// Items exist above the first laid out (not built, or not loaded yet).
    fn more_above(&self) -> bool {
        false
    }
    /// Items exist below the last laid out.
    fn more_below(&self) -> bool {
        false
    }
    /// The item that holds line `line`, or the one above it when the line is between items; None above the first.
    /// The viewport asks only when it has no laid-out item near the line (a view at its end or its top costs the
    /// items on the view). The default walks from the nearer end, so a move into the middle of a long layout far from
    /// both the anchor and the focus (a long `Lines` or `Half` jump) costs up to half the items: the message pane's
    /// layout, and every layout over a few thousand items, overrides it with a binary search.
    fn item_at(&self, line: usize) -> Option<K> {
        if line.saturating_mul(2) >= self.total() {
            let mut cur = self.last()?;
            while self.span(&cur)?.start > line {
                cur = self.neighbour(&cur, -1)?;
            }
            Some(cur)
        } else {
            let mut cur = self.first()?;
            if self.span(&cur)?.start > line {
                return None;
            }
            while let Some(next) = self.neighbour(&cur, 1) {
                match self.span(&next) {
                    Some(s) if s.start <= line => cur = next,
                    _ => break,
                }
            }
            Some(cur)
        }
    }
}

/// Ease-out cubic: fast first, settling into place. `p` is clamped to 0..=1.
pub fn ease(p: f64) -> f64 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powi(3)
}

/// A glide in progress: at `start` the view was drawn `from_line` lines from the target (negative: above it); the
/// distance left shrinks to nothing over [`GLIDE`], eased. Measured against the target's line in the current layout,
/// so growth elsewhere changes nothing in it.
#[derive(Debug, Clone, Copy)]
struct Glide {
    from_line: f64,
    start: Instant,
}

impl Glide {
    /// The lines still between the view and its target at `now`; None once the glide is over.
    fn left(&self, now: Instant) -> Option<f64> {
        let p = now.saturating_duration_since(self.start).as_secs_f64() / GLIDE.as_secs_f64();
        (p < 1.0).then(|| self.from_line * (1.0 - ease(p)))
    }
}

/// One scrollable view's position and focus (see the module's text). `K` is the surface's item key.
#[derive(Debug)]
pub struct Viewport<K> {
    /// Anchored at its bottom edge (the message panes: they follow the newest), else at its top (lists, plain views).
    bottom: bool,
    /// Where the view is going: the only position rules read or write.
    target: Pos<K>,
    focus: Option<K>,
    /// Causes since the last resolve, in order.
    intents: Vec<Intent<K>>,
    /// The shown position, relative to the target: only [`Viewport::resolve`] starts one; [`Viewport::frame`] and
    /// [`Viewport::settle`] end it.
    glide: Option<Glide>,
    /// The target's top line at the last resolve or frame: where the view holds while its anchor is not laid out and
    /// the `Relayout` that repairs it is not resolved yet.
    last_top: usize,
    /// The item and line at the target's top at the last resolve or frame (None: above every item): the view's top
    /// line kept through a [`Intent::Toggle`] (the item toggled changed height since, the lines above it did not) and
    /// through the removal of a bottom anchor.
    pin: (Option<K>, usize),
    /// The items above and below the focus, and the target's anchor, at the last resolve or frame: where each falls
    /// when its item goes.
    focus_near: (Option<K>, Option<K>),
    anchor_near: (Option<K>, Option<K>),
    /// The lengths of the focus and the pin's item at the last resolve or frame: a toggled item that got shorter
    /// collapsed.
    lens: Vec<(K, usize)>,
    /// The last resolve reached an end of the build with more beyond it.
    more: Option<Edge>,
    /// The focus and the row of the view its first line was on, at the last resolve or frame, when any of it showed
    /// (`keep_focus_row` puts it back there); and the item [`keep_row`](Viewport::keep_row) asks to keep on its row
    /// through a content change.
    focus_row: Option<(K, isize)>,
    keep: Option<K>,
}

impl<K: Clone + PartialEq> Viewport<K> {
    /// A view at its newest (`bottom_anchored`) or at its top, with no focus.
    pub fn new(bottom_anchored: bool) -> Self {
        let target = if bottom_anchored { Pos::Following } else { Pos::Start { line: 0 } };
        Viewport {
            bottom: bottom_anchored,
            target,
            focus: None,
            intents: Vec::new(),
            glide: None,
            last_top: 0,
            pin: (None, 0),
            focus_near: (None, None),
            anchor_near: (None, None),
            lens: Vec::new(),
            more: None,
            focus_row: None,
            keep: None,
        }
    }

    /// A cause to resolve at the next draw.
    pub fn push(&mut self, intent: Intent<K>) {
        self.intents.push(intent);
    }

    pub fn focus(&self) -> Option<&K> {
        self.focus.as_ref()
    }

    /// Set the focus directly (a surface resetting itself: another conversation, the thread closed).
    pub fn set_focus(&mut self, focus: Option<K>) {
        self.focus = focus;
    }

    /// Where the view is going.
    pub fn target(&self) -> &Pos<K> {
        &self.target
    }

    /// A glide runs: the surface asks for frames. It is over once a frame at or after its end has been drawn, or
    /// [`settle`](Viewport::settle) was called then: a surface that stops drawing (hidden, closed, switched away)
    /// calls `settle`, or this stays true.
    pub fn gliding(&self) -> bool {
        self.glide.is_some()
    }

    /// End a glide whose time is up at `now`, without drawing.
    pub fn settle(&mut self, now: Instant) {
        if self.glide.is_some_and(|g| g.left(now).is_none()) {
            self.glide = None;
        }
    }

    /// The last resolve reached the build's `Top` or `Bottom` (a step with nothing to step onto, or the target at that
    /// end) and the layout has more beyond it: the surface builds or loads more, then pushes [`Intent::Relayout`].
    /// It stays until the next resolve that takes intents (a resolve with none returns at once), so it reads the same
    /// on every draw in between: ask once and keep an in-flight flag of your own (as `maybe_load_older` does).
    pub fn wants_more(&self) -> Option<Edge> {
        self.more
    }

    /// Keep `item` (the focus) on the row it had, through the layout change resolved next: a list's content changed above
    /// it while it showed. Resolved once, with the `Relayout` it goes with; nothing when `item` did not show.
    pub fn keep_row(&mut self, item: K) {
        self.keep = Some(item);
    }

    /// The target's top line in `l` (where the view will rest). While the target's item is not laid out (a
    /// `Relayout` not resolved yet), the top line of the last resolve or frame.
    pub fn target_line(&self, l: &impl Layout<K>) -> usize {
        self.top_of(l, &self.target).unwrap_or(self.last_top.min(max_top(l)))
    }

    /// The top line to draw at `now`: the shown position. Never touches the target or the focus; it only ends a glide
    /// whose time is up (and notes where things are, for the next resolve).
    pub fn frame(&mut self, l: &impl Layout<K>, now: Instant) -> usize {
        let top = self.target_line(l);
        self.note(l, top);
        let left = self.glide.and_then(|g| g.left(now));
        if left.is_none() {
            self.glide = None;
        }
        let shown = top as f64 + left.unwrap_or(0.0);
        (shown.round().max(0.0) as usize).min(max_top(l))
    }

    /// Take every pushed intent, in order, once: the new target and focus, by the rules; then start or retarget the
    /// glide from where the view is drawn at `now` (`smooth` off: the view lands at once).
    pub fn resolve(&mut self, l: &impl Layout<K>, now: Instant, smooth: bool) {
        if self.intents.is_empty() {
            return;
        }
        self.more = None;
        if self.intents.iter().any(|i| matches!(i, Intent::Relayout { .. })) {
            self.repair(l);
        }
        // The content changed around the focus (a list asked to keep it, `keep_row`): back on its row, before any intent
        // of this batch moves the view.
        if self.keep.take().is_some_and(|k| self.focus.as_ref() == Some(&k)) {
            self.keep_focus_row(l, true);
        }
        // An item toggled since the last draw: the view keeps its top line, by the item and line there (nothing above
        // the item changed), before any intent of this batch moves it.
        if self.intents.iter().any(|i| matches!(i, Intent::Toggle(_) | Intent::Resized(_)))
            && let Some(kept) = self.pinned(l)
        {
            self.target = self.anchor(l, kept);
        }
        let before = self.target_line(l);
        let left = self.glide.and_then(|g| g.left(now)).unwrap_or(0.0);
        // Where the view is drawn now, in this layout; `snapped`: an intent moved it at once.
        let mut shown = before as f64 + left;
        let mut snapped = false;
        for intent in std::mem::take(&mut self.intents) {
            let top = self.target_line(l);
            let toggled = matches!(intent, Intent::Toggle(_));
            match intent {
                Intent::Lines(n) => {
                    self.scroll(l, n);
                    (shown, snapped) = (self.target_line(l) as f64, true);
                }
                Intent::Half(n) => self.scroll(l, n * (l.height() / 2).max(1) as isize),
                Intent::Step(n) => {
                    for _ in 0..n.unsigned_abs() {
                        self.step(l, n.signum());
                    }
                }
                Intent::Reveal(k, edge) => self.reveal(l, k, edge),
                Intent::Focus(k) => self.focus = Some(k),
                Intent::Newest => {
                    self.focus = l.last();
                    self.target = Pos::Following;
                }
                Intent::Edge(Edge::Top) => {
                    self.focus = l.first();
                    self.set_top(l, 0);
                }
                Intent::Edge(Edge::Bottom) => {
                    self.focus = l.last();
                    self.set_top(l, max_top(l));
                }
                Intent::JumpNew => {
                    if let Some(line) = l.new_line() {
                        self.set_top(l, line);
                        // A focus the jump leaves off the view goes to the first item under the line (the first new
                        // one: where you read on; else the first on the view), not to the item nearest the edge it
                        // left by.
                        let top = self.target_line(l);
                        let shows = |f: &K| l.span(f).is_some_and(|s| visible(&s, top, l.height()) > 0);
                        let off = self.focus.as_ref().is_some_and(|f| !shows(f));
                        let on_view = self.on_view(l, top);
                        let under = on_view.iter().find(|k| l.span(k).is_some_and(|s| s.start >= line));
                        if off && let Some(first) = under.or(on_view.first()) {
                            self.focus = Some(first.clone());
                        }
                    }
                }
                Intent::Toggle(k) | Intent::Resized(k) => {
                    // Collapsed with its top above the view: the view goes to its top.
                    if let Some(s) = l.span(&k).filter(|s| s.start < top && self.shrunk(&k, s.len())) {
                        self.set_top(l, s.start);
                    }
                    if toggled {
                        self.focus = Some(k);
                    }
                }
                Intent::Relayout { rewrap } => {
                    if rewrap {
                        self.keep_focus_row(l, false);
                        (shown, snapped) = (self.target_line(l) as f64, true);
                    }
                }
            }
        }
        let after = self.target_line(l);
        self.note(l, after);
        if self.more.is_none() {
            self.more = if after == 0 && l.more_above() {
                Some(Edge::Top)
            } else if after >= max_top(l) && l.more_below() {
                Some(Edge::Bottom)
            } else {
                None
            };
        }
        if after != before || snapped {
            let mut from_line = shown - after as f64;
            // A long jump: from one view short of the target.
            let page = l.height() as f64;
            if from_line.abs() > page * LONG_JUMP_PAGES as f64 {
                from_line = page * from_line.signum();
            }
            self.glide = (smooth && from_line.abs() >= 0.5).then_some(Glide { from_line, start: now });
        }
    }

    /// Note where things are at top line `top`, for the next resolve: the top line, the pin, the neighbours of the
    /// focus and the anchor, their lengths. Notes only: nothing here moves the target or the focus.
    fn note(&mut self, l: &impl Layout<K>, top: usize) {
        self.last_top = top;
        self.pin = self.pin_at(l, top);
        let near = |k: &K| (l.span(k).is_some()).then(|| (l.neighbour(k, -1), l.neighbour(k, 1)));
        if let Some(near) = self.focus.as_ref().and_then(near) {
            self.focus_near = near;
        }
        if let Some(near) = self.anchor_item().and_then(near) {
            self.anchor_near = near;
        }
        self.focus_row = self.focus.as_ref().and_then(|f| {
            let s = l.span(f).filter(|s| visible(s, top, l.height()) > 0)?;
            Some((f.clone(), s.start as isize - top as isize))
        });
        self.lens.clear();
        for k in [self.focus.as_ref(), self.pin.0.as_ref()].into_iter().flatten() {
            if let Some(s) = l.span(k) {
                self.lens.push((k.clone(), s.len()));
            }
        }
    }

    /// The focus back on the row its first line had at the last resolve or frame (`focus_row`), when any of it showed
    /// then; a view following the newest stays there. One rule for two causes, which differ only in when it applies:
    /// - a content change around it, in a list that keeps its selection's row (`always`, from [`keep_row`]): always, and
    ///   on exactly that row, before the batch's other intents (rows coming in above leave it where you read);
    /// - a re-wrap (the view's width or height changed: `always` false), when its `Relayout` is taken: only when the
    ///   target, anchored as it is, would leave the focus off the view, and no lower than lets enough of it show on a
    ///   view that got shorter (a thread opened beside a conversation scrolled up leaves the selected message on
    ///   screen).
    ///
    /// [`keep_row`]: Viewport::keep_row
    fn keep_focus_row(&mut self, l: &impl Layout<K>, always: bool) {
        if self.target == Pos::Following {
            return;
        }
        let Some((focus, row)) = self.focus_row.clone().filter(|(k, _)| self.focus.as_ref() == Some(k)) else { return };
        let Some(s) = l.span(&focus) else { return };
        if !always && visible(&s, self.target_line(l), l.height()) > 0 {
            return;
        }
        let row = if always { row } else { row.min(l.height().saturating_sub(need(&s, l.height())) as isize) };
        self.set_top(l, (s.start as isize - row).max(0) as usize);
    }

    /// `item` is now `len` lines, fewer than at the last resolve or frame.
    fn shrunk(&self, item: &K, len: usize) -> bool {
        self.lens.iter().any(|(k, was)| k == item && len < *was)
    }

    /// What changed took away the focus's item, or the target's anchor: the focus falls to the item that was above it,
    /// else the one below, else none. A bottom anchor keeps the view's top line by the pin when that is still laid
    /// out (the rows above stay, the rest slide up); else, and for a top anchor, the anchor falls to the end of the
    /// item above (at the bottom edge) or the start of the one below (at the top edge), else the other, else the
    /// view's resting place. Nothing else moves.
    fn repair(&mut self, l: &impl Layout<K>) {
        let laid = |k: &Option<K>| k.clone().filter(|k| l.span(k).is_some());
        if self.focus.as_ref().is_some_and(|f| l.span(f).is_none()) {
            self.focus = laid(&self.focus_near.0).or_else(|| laid(&self.focus_near.1));
        }
        let edge = match &self.target {
            Pos::At { item, edge, .. } if l.span(item).is_none() => *edge,
            _ => return,
        };
        if edge == Edge::Bottom
            && let Some(kept) = self.pinned(l)
        {
            self.target = self.anchor(l, kept);
            return;
        }
        let (above, below) = (laid(&self.anchor_near.0), laid(&self.anchor_near.1));
        let end = |k: K| {
            let line = l.span(&k).map_or(0, |s| s.len().saturating_sub(1));
            Pos::At { item: k, line, edge }
        };
        let start = |k: K| Pos::At { item: k, line: 0, edge };
        let fell = match edge {
            Edge::Bottom => above.map(end).or_else(|| below.map(start)),
            Edge::Top => below.map(start).or_else(|| above.map(end)),
        };
        self.target = fell.unwrap_or(if self.bottom { Pos::Following } else { Pos::Start { line: 0 } });
    }

    /// The target `n` lines down (negative: up), then the focus follows if it left the view.
    fn scroll(&mut self, l: &impl Layout<K>, n: isize) {
        let top = self.target_line(l);
        self.set_top(l, top.saturating_add_signed(n));
        self.follow(l, n);
    }

    /// A focus with none of its lines on the target view moves to the nearest item there that shows enough (`moved`:
    /// the way the view went, for a focus that is not laid out). No focus stays none.
    fn follow(&mut self, l: &impl Layout<K>, moved: isize) {
        let Some(focus) = self.focus.clone() else { return };
        let top = self.target_line(l);
        let span = l.span(&focus);
        if span.as_ref().is_some_and(|s| visible(s, top, l.height()) > 0) {
            return;
        }
        // The view went past it: the item nearest the edge it left by.
        let above = span.map_or(moved > 0, |s| s.end <= top);
        let on_view = self.on_view(l, top);
        let pick = if above { on_view.first() } else { on_view.last() };
        if let Some(item) = pick {
            self.focus = Some(item.clone());
        }
    }

    /// The items on the view whose top line is `top` that show enough to take the focus, top to bottom.
    fn on_view(&self, l: &impl Layout<K>, top: usize) -> Vec<K> {
        let (h, mut found) = (l.height(), Vec::new());
        let Some(mut item) = item_at(l, top, &self.near()).or_else(|| l.first()) else { return found };
        while let Some(s) = l.span(&item) {
            if s.start >= top + h {
                break;
            }
            if enough(&s, top, h) {
                found.push(item.clone());
            }
            match l.neighbour(&item, 1) {
                Some(next) => item = next,
                None => break,
            }
        }
        found
    }

    /// ↑/↓: a walk through the focused item while it runs past the edge the step goes toward (a quarter view, at
    /// least a line, stopping [`PEEK`] lines past its edge), the focus staying; else the focus to the next item, the
    /// view moved the least that shows enough of it from the side it is entered. With no next item laid out and more
    /// beyond the build, nothing moves and the viewport asks for more.
    fn step(&mut self, l: &impl Layout<K>, dir: isize) {
        let (top, h) = (self.target_line(l), l.height());
        let span = self.focus.as_ref().and_then(|f| l.span(f));
        let Some(span) = span else {
            // Nothing focused (or not laid out): the item at the edge the step comes from, then shown.
            let on_view = self.on_view(l, top);
            let pick = if dir < 0 {
                on_view.last().cloned().or_else(|| l.last())
            } else {
                on_view.first().cloned().or_else(|| l.first())
            };
            if let Some(item) = pick {
                self.reveal(l, item, if dir < 0 { Edge::Bottom } else { Edge::Top });
            }
            return;
        };
        // A walk that would bring the item's edge into view stops exactly `peek` lines past it, keeping a line of the
        // item on the view.
        let (quarter, peek) = ((h / 4).max(1), PEEK.min(h.saturating_sub(1)));
        if visible(&span, top, h) > 0 {
            if dir > 0 && span.end > top + h {
                let walked = top + quarter;
                self.set_top(l, if walked + h >= span.end { span.end + peek - h } else { walked });
                return;
            }
            if dir < 0 && span.start < top {
                let walked = top.saturating_sub(quarter);
                self.set_top(l, if walked <= span.start { span.start.saturating_sub(peek) } else { walked });
                return;
            }
        }
        let next = self.focus.as_ref().and_then(|f| l.neighbour(f, dir)).filter(|k| l.span(k).is_some());
        match next {
            Some(next) => self.reveal(l, next, if dir < 0 { Edge::Bottom } else { Edge::Top }),
            None if dir < 0 && l.more_above() => self.more = Some(Edge::Top),
            None if dir > 0 && l.more_below() => self.more = Some(Edge::Bottom),
            None => {}
        }
    }

    /// The focus on `item`, the view moved the least that shows enough of it ([`MIN_SHOWN`] lines, or all of a
    /// shorter one) from its `side`. An item not laid out takes the focus; the view stays.
    fn reveal(&mut self, l: &impl Layout<K>, item: K, side: Edge) {
        let span = l.span(&item);
        // The lines that go with it, when its first line comes to the top.
        let lead = l.lead(&item);
        // The focus first: it is the place to look for the item at the new edge.
        self.focus = Some(item);
        if let Some(s) = span {
            let (top, h) = (self.target_line(l), l.height());
            let need = need(&s, h);
            let (from, to) = match side {
                Edge::Top => (s.start, s.start + need),
                Edge::Bottom => (s.end - need, s.end),
            };
            if from < top {
                // (As many as the view has room for beside what it must show of the item.)
                let lead = if from == s.start { lead.min(h.saturating_sub(to - from)).min(from) } else { 0 };
                self.set_top(l, from - lead);
            } else if to > top + h {
                self.set_top(l, to - h);
            }
        }
    }

    /// The target's anchor item, a place to start looking for items near it.
    fn anchor_item(&self) -> Option<&K> {
        match &self.target {
            Pos::At { item, .. } => Some(item),
            _ => None,
        }
    }

    /// Items to start looking from for an item at a line: the anchor's, then the focus.
    fn near(&self) -> [Option<&K>; 2] {
        [self.anchor_item(), self.focus.as_ref()]
    }

    /// The item and line at top line `top` of `l` (None: the line is above every item).
    fn pin_at(&self, l: &impl Layout<K>, top: usize) -> (Option<K>, usize) {
        match item_at(l, top, &self.near()) {
            Some(item) => {
                let start = l.span(&item).map_or(top, |s| s.start);
                (Some(item), top - start)
            }
            None => (None, top),
        }
    }

    /// The top line of the view at the last resolve or frame, in `l`, by its item and line (it stays where it was when
    /// something below it changed height); None when that item is gone.
    fn pinned(&self, l: &impl Layout<K>) -> Option<usize> {
        let top = match &self.pin {
            (Some(item), line) => l.span(item)?.start + line,
            (None, line) => *line,
        };
        Some(top.min(max_top(l)))
    }

    /// `pos`'s top line in `l`, within the lines a view can start at; None when its item is not laid out.
    fn top_of(&self, l: &impl Layout<K>, pos: &Pos<K>) -> Option<usize> {
        let top = match pos {
            Pos::Following => max_top(l),
            Pos::Start { line } => *line,
            Pos::At { item, line, edge } => {
                let at = l.span(item)?.start + line;
                match edge {
                    Edge::Top => at,
                    // The bottom row is `height - 1` below the top (none on a view with no rows: the edge is the top).
                    Edge::Bottom => (at + 1).saturating_sub(l.height().max(1)),
                }
            }
        };
        Some(top.min(max_top(l)))
    }

    /// The target at top line `top` (clamped), anchored at the surface's edge; nothing changes when it is already
    /// there.
    fn set_top(&mut self, l: &impl Layout<K>, top: usize) {
        let top = top.min(max_top(l));
        if top == self.target_line(l) {
            return;
        }
        self.target = self.anchor(l, top);
    }

    /// The position of a view whose top line is `top`: following at the end of a bottom-anchored view, at the start
    /// at the top of a top-anchored one (with nothing more above); else the item and line on its anchoring edge, or
    /// the line itself while that edge is above the first item.
    fn anchor(&self, l: &impl Layout<K>, top: usize) -> Pos<K> {
        if self.bottom && top >= max_top(l) {
            return Pos::Following;
        }
        // At the start of everything only: with more above the build, the view stays on what it shows.
        if !self.bottom && top == 0 && !l.more_above() {
            return Pos::Start { line: 0 };
        }
        let (edge, at) =
            if self.bottom { (Edge::Bottom, top + l.height().saturating_sub(1)) } else { (Edge::Top, top) };
        match item_at(l, at, &self.near()) {
            Some(item) => {
                let line = at - l.span(&item).map_or(at, |s| s.start);
                Pos::At { item, line, edge }
            }
            None => Pos::Start { line: top },
        }
    }
}

/// How many of the lines `s` show on a view of `height` rows whose top line is `top`.
fn visible(s: &Range<usize>, top: usize, height: usize) -> usize {
    s.end.min(top + height).saturating_sub(s.start.max(top))
}

/// How many of an item's lines `s` must show for it to take the focus: [`MIN_SHOWN`], or all of a shorter one (or the
/// whole view of a shorter view).
fn need(s: &Range<usize>, height: usize) -> usize {
    MIN_SHOWN.min(s.len()).min(height)
}

/// The item of lines `s` shows enough to take the focus on that view.
fn enough(s: &Range<usize>, top: usize, height: usize) -> bool {
    let shown = visible(s, top, height);
    shown > 0 && shown >= need(s, height)
}

/// The last top line a view of `l` can have.
fn max_top<K>(l: &impl Layout<K>) -> usize {
    l.total().saturating_sub(l.height())
}

/// The item that holds line `line` of `l`, or the one above it when the line is between items; None above the first.
/// Walks from the first of `near` that is laid out and within a few views of the line; failing that, asks the layout
/// ([`Layout::item_at`]).
fn item_at<K: Clone>(l: &impl Layout<K>, line: usize, near: &[Option<&K>]) -> Option<K> {
    let steps = 2 * l.height() + 16;
    'hint: for hint in near.iter().flatten() {
        let Some(s) = l.span(hint) else { continue };
        if s.start.abs_diff(line).min(s.end.abs_diff(line)) > steps {
            continue;
        }
        let mut cur = (*hint).clone();
        for _ in 0..steps {
            let Some(s) = l.span(&cur) else { continue 'hint };
            if s.start > line {
                match l.neighbour(&cur, -1).filter(|k| l.span(k).is_some()) {
                    Some(k) => cur = k,
                    None => return None,
                }
                continue;
            }
            match l.neighbour(&cur, 1) {
                Some(next) if l.span(&next).is_some_and(|s| s.start <= line) => cur = next,
                _ => return Some(cur),
            }
        }
    }
    l.item_at(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A fake layout: items `0..n` (or the keys given) of the heights given, a blank line between two items, after
    /// `notes` lines above the first. `ghost`: a key `neighbour` wrongly gives above the first item, with no span.
    struct Fake {
        items: Vec<(usize, usize)>,
        height: usize,
        new_line: Option<usize>,
        notes: usize,
        ghost: Option<usize>,
        /// More items beyond the build, above and below.
        more: (bool, bool),
    }

    impl Fake {
        fn new(heights: &[usize], height: usize) -> Fake {
            let items = heights.iter().copied().enumerate().collect();
            Fake { items, height, new_line: None, notes: 0, ghost: None, more: (false, false) }
        }
        fn index(&self, item: &usize) -> Option<usize> {
            self.items.iter().position(|(k, _)| k == item)
        }
    }

    impl Layout<usize> for Fake {
        fn height(&self) -> usize {
            self.height
        }
        fn total(&self) -> usize {
            self.notes + self.items.iter().map(|(_, h)| h).sum::<usize>() + self.items.len().saturating_sub(1)
        }
        fn span(&self, item: &usize) -> Option<Range<usize>> {
            let i = self.index(item)?;
            let start: usize = self.notes + self.items[..i].iter().map(|(_, h)| h + 1).sum::<usize>();
            Some(start..start + self.items[i].1)
        }
        fn neighbour(&self, item: &usize, delta: isize) -> Option<usize> {
            let i = self.index(item)? as isize + delta;
            if i < 0 {
                return self.ghost;
            }
            self.items.get(usize::try_from(i).ok()?).map(|(k, _)| *k)
        }
        fn first(&self) -> Option<usize> {
            self.items.first().map(|(k, _)| *k)
        }
        fn last(&self) -> Option<usize> {
            self.items.last().map(|(k, _)| *k)
        }
        fn new_line(&self) -> Option<usize> {
            self.new_line
        }
        fn more_above(&self) -> bool {
            self.more.0
        }
        fn more_below(&self) -> bool {
            self.more.1
        }
    }

    /// `n` one-line items (keys `0..n`, item `k` on line `2k`), with every lookup O(1) and counted.
    struct Big {
        n: usize,
        height: usize,
        calls: Cell<usize>,
    }

    impl Big {
        fn count(&self) {
            self.calls.set(self.calls.get() + 1);
        }
    }

    impl Layout<usize> for Big {
        fn height(&self) -> usize {
            self.height
        }
        fn total(&self) -> usize {
            (2 * self.n).saturating_sub(1)
        }
        fn span(&self, item: &usize) -> Option<Range<usize>> {
            self.count();
            (*item < self.n).then(|| 2 * item..2 * item + 1)
        }
        fn neighbour(&self, item: &usize, delta: isize) -> Option<usize> {
            self.count();
            item.checked_add_signed(delta).filter(|k| *k < self.n)
        }
        fn first(&self) -> Option<usize> {
            self.count();
            (self.n > 0).then_some(0)
        }
        fn last(&self) -> Option<usize> {
            self.count();
            self.n.checked_sub(1)
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn ease_ends_and_is_monotone() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert_eq!((ease(-1.0), ease(2.0)), (0.0, 1.0));
        let mut was = ease(0.0);
        for n in 1..=20 {
            let now = ease(n as f64 * 0.05);
            assert!(now > was, "ease({}) = {now} after {was}", n as f64 * 0.05);
            was = now;
        }
    }

    /// A top-anchored list `extra` lines longer than its view, glided from its top to its end.
    fn glide_to_end(extra: usize, height: usize) -> (Viewport<usize>, Fake, Instant) {
        let l = Fake::new(&[height + extra], height);
        let mut v = Viewport::new(false);
        let start = Instant::now();
        v.resolve(&l, start, true);
        assert_eq!(v.frame(&l, start), 0);
        v.push(Intent::Edge(Edge::Bottom));
        v.resolve(&l, start, true);
        (v, l, start)
    }

    #[test]
    fn glide_takes_glide_whatever_the_distance() {
        for extra in [3, 300] {
            let (mut v, l, start) = glide_to_end(extra, 200);
            assert_eq!(v.frame(&l, start), 0, "a glide starts where the view is");
            let half = v.frame(&l, start + GLIDE / 2);
            assert!(half * 2 > extra, "{extra} lines: {half} at half time");
            v.frame(&l, start + GLIDE - FRAME);
            assert!(v.gliding(), "{extra} lines: still gliding a frame before the end");
            assert_eq!(v.frame(&l, start + GLIDE), extra, "{extra} lines: at the target at the end");
            assert!(!v.gliding(), "{extra} lines: over at the end");
        }
    }

    #[test]
    fn glide_retargets_from_shown() {
        let (mut v, l, start) = glide_to_end(100, 50);
        let then = v.frame(&l, start + ms(80));
        assert!(then > 50 && then < 100, "{then}");
        v.push(Intent::Edge(Edge::Top));
        v.resolve(&l, start + ms(80), true);
        assert_eq!(v.frame(&l, start + ms(80)), then, "the new glide starts where the view was drawn");
        let next = v.frame(&l, start + ms(96));
        assert!(next < then, "{next} after {then}: going up now");
        v.frame(&l, start + ms(80) + GLIDE - FRAME);
        assert!(v.gliding(), "the new glide takes its whole time");
        assert_eq!(v.frame(&l, start + ms(80) + GLIDE), 0);
        assert!(!v.gliding());
    }

    #[test]
    fn smooth_off_lands_at_once() {
        let l = Fake::new(&[300], 50);
        let mut v = Viewport::new(false);
        let start = Instant::now();
        v.push(Intent::Edge(Edge::Bottom));
        v.resolve(&l, start, false);
        assert!(!v.gliding());
        assert_eq!(v.frame(&l, start), 250);
        v.push(Intent::Edge(Edge::Top));
        v.resolve(&l, start + ms(5), false);
        assert_eq!(v.frame(&l, start + ms(5)), 0);
    }

    /// A viewport over `l` with its target's top line at `top` and the focus given.
    fn placed(l: &Fake, bottom: bool, top: usize, focus: Option<usize>) -> Viewport<usize> {
        let mut v = Viewport::new(bottom);
        v.target = v.anchor(l, top);
        v.focus = focus;
        v
    }

    /// Push `intent` and resolve it: the target's top line and the focus after.
    fn press(v: &mut Viewport<usize>, l: &Fake, intent: Intent<usize>) -> (usize, Option<usize>) {
        v.push(intent);
        v.resolve(l, Instant::now(), false);
        (v.target_line(l), v.focus().copied())
    }

    /// Lines of `item` on a view of `l` whose top line is `top`.
    fn shown(l: &Fake, top: usize, item: usize) -> usize {
        let s = l.span(&item).unwrap();
        s.end.min(top + l.height).saturating_sub(s.start.max(top))
    }

    #[test]
    fn step_moves_focus_one_item_and_reveals_exactly() {
        // Three one-line messages below a tall one (starts 0, 31, 33, 35), walked to the tall one's end.
        let l = Fake::new(&[30, 1, 1, 1], 20);
        let mut v = placed(&l, true, 12, Some(0));
        for (want_top, want_focus) in [(12, 1), (14, 2), (16, 3)] {
            assert_eq!(press(&mut v, &l, Intent::Step(1)), (want_top, Some(want_focus)));
            if want_focus < 3 {
                assert_eq!(shown(&l, want_top, want_focus + 1), 0, "one message shown per press, not two");
            }
        }
        assert_eq!(v.target, Pos::Following);
        for want_focus in [2, 1, 0] {
            assert_eq!(press(&mut v, &l, Intent::Step(-1)), (16, Some(want_focus)), "each shows enough already");
        }
        // The plan's layout: ↑ from the one-liner under a tall message whose end shows takes it without a move.
        let l = Fake::new(&[1, 1, 1, 30, 1], 20);
        let mut v = placed(&l, true, 18, Some(4));
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (18, Some(3)));
    }

    #[test]
    fn up_into_tall_enters_from_its_end() {
        // Starts 0, 2..32, 33, 35..43; the view at the end.
        let l = Fake::new(&[1, 30, 1, 8], 10);
        let mut v = placed(&l, true, 33, Some(3));
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (33, Some(2)));
        let (top, focus) = press(&mut v, &l, Intent::Step(-1));
        assert_eq!((top, focus), (29, Some(1)), "its last three lines, the least move");
        assert!((top..top + 10).contains(&31) && !(top..top + 10).contains(&2), "its end shows, never its start");
    }

    #[test]
    fn tall_end_already_shown_stays() {
        // The screen-minus-five message (15 lines on a 20-line view) with six of its lines shown, the one-liner below
        // it focused (starts 0, 2..17, 18, 20..31).
        let l = Fake::new(&[1, 15, 1, 11], 20);
        let mut v = placed(&l, true, 11, Some(2));
        assert_eq!(shown(&l, 11, 1), 6);
        let why = "its end shows: the focus moves, the view stays";
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (11, Some(1)), "{why}");
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (6, Some(1)), "a quarter page up, the focus stays");
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (0, Some(1)), "its top shows now, PEEK lines below the view's");
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (0, Some(0)), "the one above shows: the focus moves");
        // And back down: the focus moves at once (it shows enough), then walks to the end with a peek.
        assert_eq!(press(&mut v, &l, Intent::Step(1)), (0, Some(1)));
        assert_eq!(press(&mut v, &l, Intent::Step(1)), (0, Some(2)), "its end shows: the next one takes the focus");
    }

    #[test]
    fn walk_stops_peek_past_the_edge() {
        // Starts 0, 2..32, 33..38, 39..44; a quarter page is 3 lines.
        let l = Fake::new(&[1, 30, 5, 5], 12);
        let mut v = placed(&l, true, 0, Some(1));
        let mut tops = vec![];
        for _ in 0..20 {
            let (top, focus) = press(&mut v, &l, Intent::Step(1));
            if focus != Some(1) {
                assert_eq!((top, focus), (24, Some(2)), "the next message takes the focus and the view moves");
                break;
            }
            tops.push(top);
        }
        assert_eq!(tops, [3, 6, 9, 12, 15, 18, 22]);
        assert_eq!(v.focus, Some(2));
        assert_eq!(22 + 12, 32 + PEEK, "the last walk stops PEEK lines past its end");
        // Up through it again: the walk stops PEEK lines above its start (here the top of everything).
        let mut v = placed(&l, true, 22, Some(1));
        let mut tops = vec![];
        for _ in 0..20 {
            match press(&mut v, &l, Intent::Step(-1)) {
                (top, Some(1)) => tops.push(top),
                _ => break,
            }
        }
        assert_eq!(tops, [19, 16, 13, 10, 7, 4, 0]);
        assert_eq!(v.focus, Some(0));
    }

    #[test]
    fn half_and_lines_keep_focus_while_shown_then_follow() {
        // Ten five-line items: starts 0, 6, 12, …, 54; half a view is 6 lines.
        let l = Fake::new(&[5; 10], 12);
        let mut v = placed(&l, true, 0, Some(1));
        assert_eq!(press(&mut v, &l, Intent::Half(1)), (6, Some(1)));
        assert_eq!(press(&mut v, &l, Intent::Lines(3)), (9, Some(1)), "two of its lines still show");
        assert_eq!(press(&mut v, &l, Intent::Lines(2)), (11, Some(2)), "off the view: the nearest that shows enough");
        assert_eq!(press(&mut v, &l, Intent::Half(-1)), (5, Some(2)));
        // A focus below the view follows to the bottom one that shows enough (item 2 shows one line only).
        let mut v = placed(&l, true, 0, Some(9));
        assert_eq!(press(&mut v, &l, Intent::Lines(1)), (1, Some(1)));
        // Nothing focused stays so.
        let mut v = placed(&l, true, 0, None);
        assert_eq!(press(&mut v, &l, Intent::Half(2)), (12, None));
    }

    #[test]
    fn reveal_from_side() {
        // Starts 0..5, 6..36, 37..42, 43..48.
        let l = Fake::new(&[5, 30, 5, 5], 10);
        let mut v = placed(&l, true, 38, Some(3));
        assert_eq!(press(&mut v, &l, Intent::Reveal(1, Edge::Top)), (6, Some(1)), "its first lines, from above");
        let mut v = placed(&l, true, 0, Some(0));
        assert_eq!(press(&mut v, &l, Intent::Reveal(1, Edge::Bottom)), (26, Some(1)), "its last lines, from below");
        assert_eq!(press(&mut v, &l, Intent::Reveal(1, Edge::Top)), (6, Some(1)));
        assert_eq!(press(&mut v, &l, Intent::Reveal(0, Edge::Top)), (0, Some(0)));
        assert_eq!(press(&mut v, &l, Intent::Reveal(0, Edge::Bottom)), (0, Some(0)), "shown: no move");
        assert_eq!(press(&mut v, &l, Intent::Focus(2)), (0, Some(2)), "a click moves nothing");
    }

    #[test]
    fn newest_is_following() {
        let l = Fake::new(&[5; 10], 12);
        let mut v = placed(&l, true, 0, Some(0));
        assert_eq!(press(&mut v, &l, Intent::Newest), (47, Some(9)));
        assert_eq!(v.target, Pos::Following);
        let mut v = placed(&l, false, 0, Some(0));
        assert_eq!(press(&mut v, &l, Intent::Newest), (47, Some(9)));
        assert_eq!(v.target, Pos::Following, "a top-anchored view too");
    }

    #[test]
    fn edge_top() {
        let l = Fake::new(&[5; 10], 12);
        let mut v = Viewport::new(true);
        assert_eq!(press(&mut v, &l, Intent::Edge(Edge::Top)), (0, Some(0)));
        assert_eq!(press(&mut v, &l, Intent::Edge(Edge::Bottom)), (47, Some(9)));
        assert_eq!(v.target, Pos::Following, "the end of a bottom-anchored view follows");
    }

    #[test]
    fn jump_new_puts_line_at_top() {
        let mut l = Fake::new(&[5; 10], 12);
        l.new_line = Some(20);
        let mut v = placed(&l, true, 47, Some(9));
        assert_eq!(press(&mut v, &l, Intent::JumpNew), (20, Some(4)), "the focus follows onto the view");
        l.new_line = Some(55);
        let mut v = placed(&l, true, 0, Some(0));
        assert_eq!(press(&mut v, &l, Intent::JumpNew).0, 47, "as far as the view goes");
        l.new_line = None;
        let mut v = placed(&l, true, 0, Some(0));
        assert_eq!(press(&mut v, &l, Intent::JumpNew), (0, Some(0)), "no line: nothing");
    }

    #[test]
    fn jump_new_takes_a_focus_it_leaves_to_the_first_item_under_the_line() {
        // The line in the gap above item 4 (24..29); the view 12 rows, at the end, the newest focused (the message
        // pane landed on it): the jump leaves it below, and the focus goes to the first new item, where you read on.
        let mut l = Fake::new(&[5; 10], 12);
        l.new_line = Some(23);
        let mut v = placed(&l, true, 47, Some(9));
        assert_eq!(press(&mut v, &l, Intent::JumpNew), (23, Some(4)), "the first item under the line");
        // A focus the jump keeps on the view stays.
        let mut v = placed(&l, true, 21, Some(5));
        assert_eq!(press(&mut v, &l, Intent::JumpNew), (23, Some(5)), "still on the view: kept");
        // None stays none.
        let mut v = placed(&l, true, 47, None);
        assert_eq!(press(&mut v, &l, Intent::JumpNew), (23, None));
    }

    #[test]
    fn top_anchored_list() {
        // Thirty one-line rows: starts 0, 2, …, 58.
        let l = Fake::new(&[1; 30], 5);
        let mut v = Viewport::new(false);
        assert_eq!(press(&mut v, &l, Intent::Step(1)), (0, Some(0)), "nothing focused: the top row first");
        for _ in 0..10 {
            press(&mut v, &l, Intent::Step(1));
        }
        assert_eq!((v.target_line(&l), v.focus), (16, Some(10)), "the least move that shows it");
        assert!(matches!(v.target, Pos::At { edge: Edge::Top, .. }), "{:?}", v.target);
        assert_eq!(press(&mut v, &l, Intent::Half(-1)), (14, Some(9)), "off the view: the bottom row that shows");
        assert_eq!(press(&mut v, &l, Intent::Edge(Edge::Bottom)), (54, Some(29)));
        assert!(matches!(v.target, Pos::At { edge: Edge::Top, .. }), "the end of a list does not follow");
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (54, Some(28)));
        assert_eq!(press(&mut v, &l, Intent::Edge(Edge::Top)), (0, Some(0)));
    }

    /// Every kind of intent, both ways.
    fn every_intent() -> Vec<Intent<usize>> {
        let mut all = vec![];
        for n in [-1, 1] {
            all.extend([Intent::Lines(3 * n), Intent::Half(n), Intent::Step(n)]);
        }
        for k in [0, 1, 2, 5, 99] {
            all.extend([Intent::Reveal(k, Edge::Top), Intent::Reveal(k, Edge::Bottom)]);
            all.extend([Intent::Focus(k), Intent::Toggle(k), Intent::Resized(k)]);
        }
        all.extend([Intent::Newest, Intent::Edge(Edge::Top), Intent::Edge(Edge::Bottom), Intent::JumpNew]);
        all.extend([Intent::Relayout { rewrap: false }, Intent::Relayout { rewrap: true }]);
        all
    }

    #[test]
    fn degenerate_layouts() {
        let layouts: [(&[usize], usize); 9] =
            [(&[], 10), (&[1], 10), (&[5], 1), (&[5], 2), (&[5], 3), (&[1, 1, 1], 1), (&[100], 10), (&[1, 100, 1], 10),
             (&[3, 1], 0)];
        for (heights, height) in layouts {
            for bottom in [true, false] {
                let mut l = Fake::new(heights, height);
                l.new_line = Some(1);
                for intent in every_intent() {
                    for focus in [None, Some(0), Some(1), Some(7)] {
                        let mut v = Viewport::new(bottom);
                        v.focus = focus;
                        let start = Instant::now();
                        v.push(Intent::Edge(Edge::Bottom));
                        v.push(intent.clone());
                        v.resolve(&l, start, true);
                        let top = v.frame(&l, start);
                        assert!(top <= l.total(), "{heights:?} {height} {intent:?}: {top}");
                        v.frame(&l, start + GLIDE);
                        assert!(!v.gliding(), "{heights:?} {height} {intent:?}: a glide that never ends");
                    }
                }
            }
        }
    }

    #[test]
    fn long_jump_snaps_then_glides() {
        // A hundred five-line items (599 lines), a 10-line view at its top.
        let l = Fake::new(&[5; 100], 10);
        let mut v = placed(&l, true, 0, Some(0));
        let start = Instant::now();
        v.push(Intent::Edge(Edge::Bottom));
        v.resolve(&l, start, true);
        assert_eq!(v.frame(&l, start), 579, "one view short of the target");
        assert!(v.frame(&l, start + GLIDE / 2) > 579);
        assert_eq!(v.frame(&l, start + GLIDE), 589);
        // Back up: the same from the other side.
        v.push(Intent::Edge(Edge::Top));
        v.resolve(&l, start + GLIDE, true);
        assert_eq!(v.frame(&l, start + GLIDE), 10);
        // Two views or less: a glide all the way.
        let mut v = placed(&l, true, 100, Some(17));
        v.push(Intent::Lines(0));
        v.push(Intent::Half(-4));
        v.resolve(&l, start, true);
        assert_eq!(v.frame(&l, start), 100);
        assert_eq!(v.frame(&l, start + GLIDE), 80);
    }

    #[test]
    fn no_frame_moves_the_target() {
        let l = Fake::new(&[3, 1, 30, 2, 8, 1, 1, 15, 4, 40, 1, 2], 12);
        for intent in every_intent() {
            for (top, focus) in [(20, 2), (40, 4), (60, 9), (0, 0), (l.total() - 12, 11)] {
                let mut v = placed(&l, true, top, Some(focus));
                let start = Instant::now();
                v.push(intent.clone());
                v.resolve(&l, start, true);
                let (target, focus) = (v.target.clone(), v.focus);
                let goal = v.target_line(&l);
                let mut was = v.frame(&l, start).abs_diff(goal);
                for n in 1..=20 {
                    let at = v.frame(&l, start + FRAME * n);
                    assert_eq!((&v.target, v.focus), (&target, focus), "{intent:?} from {top}: frame {n}");
                    let why = format!("{intent:?} from {top}: frame {n} at {at}, was {was} from {goal}");
                    assert!(at.abs_diff(goal) <= was, "{why}");
                    was = at.abs_diff(goal);
                }
                assert_eq!(was, 0, "{intent:?} from {top}: at the target");
                assert!(!v.gliding());
            }
        }
    }

    #[test]
    fn same_targets_smooth_or_not() {
        let l = Fake::new(&[3, 1, 30, 2, 8, 1, 1, 15, 4, 40, 1, 2, 6, 6, 1], 12);
        let script = [
            Intent::Step(-1), Intent::Step(-1), Intent::Step(-1), Intent::Lines(-3), Intent::Half(-1), Intent::Step(1),
            Intent::Step(1), Intent::Reveal(2, Edge::Top), Intent::Step(1), Intent::Step(1), Intent::Step(1),
            Intent::Lines(3), Intent::Half(1), Intent::Focus(4), Intent::Step(-1), Intent::Step(-1), Intent::Newest,
            Intent::Step(-1), Intent::Edge(Edge::Top), Intent::Step(1), Intent::Step(1), Intent::Half(1),
            Intent::Half(1),
            Intent::Reveal(9, Edge::Bottom), Intent::Step(-1), Intent::Lines(-1), Intent::Relayout { rewrap: true },
            Intent::Step(1), Intent::Edge(Edge::Bottom), Intent::Step(-1),
        ];
        assert_eq!(script.len(), 30);
        let (mut smooth, mut plain) = (Viewport::new(true), Viewport::new(true));
        let start = Instant::now();
        for (n, intent) in script.into_iter().enumerate() {
            let now = start + FRAME * n as u32 * 3;
            smooth.push(intent.clone());
            smooth.resolve(&l, now, true);
            smooth.frame(&l, now);
            plain.push(intent.clone());
            plain.resolve(&l, now, false);
            plain.frame(&l, now);
            assert_eq!((&smooth.target, smooth.focus), (&plain.target, plain.focus), "after {n}: {intent:?}");
        }
    }

    #[test]
    fn toggle_keeps_its_top() {
        // Starts 0, 6..9, 10..15, 16, 22; the view's bottom edge in item 2, item 1's top on its third row.
        let mut l = Fake::new(&[5, 3, 5, 5, 5], 10);
        let mut v = placed(&l, true, 4, Some(1));
        let start = Instant::now();
        v.frame(&l, start);
        // Expanded: it grows downward, its top stays.
        l.items[1].1 = 20;
        v.push(Intent::Toggle(1));
        v.resolve(&l, start, true);
        assert_eq!((v.frame(&l, start), v.gliding(), v.focus), (4, false, Some(1)));
        // Collapsed with its top above the view: the view glides to its top, from where it was drawn.
        let mut v = placed(&l, true, 10, Some(1));
        v.frame(&l, start);
        l.items[1].1 = 3;
        v.push(Intent::Toggle(1));
        v.resolve(&l, start, true);
        assert_eq!((v.frame(&l, start), v.target_line(&l)), (10, 6));
        assert_eq!(v.frame(&l, start + GLIDE), 6);
    }

    #[test]
    fn resized_keeps_its_top_and_leaves_the_focus() {
        let mut l = Fake::new(&[5, 3, 5, 5, 5], 10);
        let mut v = placed(&l, true, 4, Some(3));
        let start = Instant::now();
        v.frame(&l, start);
        // Grown (a text arrived): the top stays, the focus is not taken.
        l.items[1].1 = 20;
        v.push(Intent::Resized(1));
        v.resolve(&l, start, true);
        assert_eq!((v.frame(&l, start), v.gliding(), v.focus), (4, false, Some(3)));
        // Collapsed with its top above the view: its top comes in, the focus still where it was.
        let mut v = placed(&l, true, 10, Some(3));
        v.frame(&l, start);
        l.items[1].1 = 3;
        v.push(Intent::Resized(1));
        v.resolve(&l, start, true);
        assert_eq!((v.target_line(&l), v.focus), (6, Some(3)));
    }

    #[test]
    fn growth_elsewhere_keeps_target() {
        // Ten five-line items (starts 0, 6, …, 54), gliding up to item 1.
        let mut l = Fake::new(&[5; 10], 12);
        let mut v = placed(&l, true, 30, Some(5));
        let start = Instant::now();
        v.push(Intent::Reveal(1, Edge::Top));
        v.resolve(&l, start, true);
        let target = v.target.clone();
        let then = v.frame(&l, start + ms(80));
        // Three items arrive above (18 lines: a history page), two below (new messages).
        l.items.splice(0..0, [(100, 5), (101, 5), (102, 5)]);
        l.items.extend([(103, 5), (104, 5)]);
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, start + ms(80), true);
        assert_eq!(v.target, target, "the same item and line");
        assert_eq!(v.frame(&l, start + ms(80)), then + 18, "drawn on the same line of the same item");
        v.frame(&l, start + GLIDE - FRAME);
        assert!(v.gliding(), "the glide goes on");
        assert_eq!(v.frame(&l, start + GLIDE), 6 + 18);
        assert!(!v.gliding());
    }

    #[test]
    fn rewrap_snaps() {
        let mut l = Fake::new(&[5; 10], 12);
        let mut v = placed(&l, true, 30, Some(5));
        let start = Instant::now();
        v.push(Intent::Reveal(1, Edge::Top));
        v.resolve(&l, start, true);
        v.frame(&l, start + ms(48));
        // The view got shorter (the composer grew).
        l.height = 8;
        v.push(Intent::Relayout { rewrap: true });
        v.resolve(&l, start + ms(48), true);
        assert!(!v.gliding());
        assert_eq!(v.frame(&l, start + ms(48)), v.target_line(&l));
    }

    #[test]
    fn rewrap_keeps_a_focus_that_showed_on_the_view() {
        // Thirty two-line items (item k at 3k), a view of 10 scrolled up to line 30; then every item four lines tall
        // (narrower: item k at 5k), as a thread opening beside does.
        let taller = |l: &mut Fake| l.items.iter_mut().for_each(|(_, h)| *h = 4);
        let start = Instant::now();
        // The focus on the view's top row: the bottom edge alone would put it off the view; it keeps its row.
        let mut l = Fake::new(&[2; 30], 10);
        let mut v = placed(&l, true, 30, Some(10));
        v.frame(&l, start);
        taller(&mut l);
        assert_eq!(press(&mut v, &l, Intent::Relayout { rewrap: true }), (50, Some(10)), "its top row kept");
        // One the bottom edge keeps on the view: the bottom edge, as for any re-wrap.
        let mut l = Fake::new(&[2; 30], 10);
        let mut v = placed(&l, true, 30, Some(12));
        v.frame(&l, start);
        taller(&mut l);
        assert_eq!(press(&mut v, &l, Intent::Relayout { rewrap: true }), (56, Some(12)), "still on: the edge kept");
        // A focus that was off the view stays off; a view at the newest stays there.
        let mut l = Fake::new(&[2; 30], 10);
        let mut v = placed(&l, true, 30, Some(2));
        v.frame(&l, start);
        taller(&mut l);
        assert_eq!(press(&mut v, &l, Intent::Relayout { rewrap: true }), (56, Some(2)), "off before: not brought");
        let mut l = Fake::new(&[2; 30], 10);
        let mut v = placed(&l, true, 79, Some(27));
        v.frame(&l, start);
        taller(&mut l);
        v.push(Intent::Relayout { rewrap: true });
        v.resolve(&l, start, true);
        assert_eq!((&v.target, v.focus), (&Pos::Following, Some(27)), "following: still following");
        // Shorter as well (a resize): its row is past the new view's height, so it comes as low as it can and still
        // shows enough (item k at 7k once six lines tall; a view of 3: item 12 at its top).
        let mut l = Fake::new(&[2; 30], 13);
        let mut v = placed(&l, true, 30, Some(12));
        v.frame(&l, start);
        l.items.iter_mut().for_each(|(_, h)| *h = 6);
        l.height = 3;
        assert_eq!(press(&mut v, &l, Intent::Relayout { rewrap: true }), (84, Some(12)), "on the shorter view");
        // A content change (not a re-wrap) keeps the edge.
        let mut l = Fake::new(&[2; 30], 10);
        let mut v = placed(&l, true, 30, Some(10));
        v.frame(&l, start);
        taller(&mut l);
        assert_eq!(press(&mut v, &l, Intent::Relayout { rewrap: false }), (56, Some(10)));
    }

    #[test]
    fn focus_removed() {
        // Five three-line items (starts 0, 4, 8, 12, 16); the view's bottom edge on line 1 of item 2, focused.
        let mut l = Fake::new(&[3; 5], 6);
        let mut v = placed(&l, true, 4, Some(2));
        assert_eq!(v.target, Pos::At { item: 2, line: 1, edge: Edge::Bottom });
        let start = Instant::now();
        v.frame(&l, start);
        let gone = |l: &mut Fake, keys: &[usize]| l.items.retain(|(k, _)| !keys.contains(k));
        gone(&mut l, &[2]);
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, start, true);
        assert_eq!(v.focus, Some(1), "the one above");
        let why = "the rows above stay, the rest slide up";
        assert_eq!(v.target, Pos::At { item: 3, line: 1, edge: Edge::Bottom }, "{why}");
        assert!(!v.gliding());
        assert_eq!(v.frame(&l, start), 4);
        // The one above gone too: the one below.
        gone(&mut l, &[0, 1]);
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, start, true);
        assert_eq!((v.focus, &v.target), (Some(3), &Pos::At { item: 3, line: 1, edge: Edge::Bottom }));
        v.frame(&l, start);
        // Nothing left.
        gone(&mut l, &[3, 4]);
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, start, true);
        assert_eq!(v.frame(&l, start), 0);
        assert_eq!((v.focus, &v.target), (None, &Pos::Following));
        // Mid-glide (eight items, starts 0, 4, …, 28): the focused item and the anchor's item go; one glide, on to
        // the end.
        let mut l = Fake::new(&[3; 8], 6);
        let mut v = placed(&l, true, 25, Some(7));
        v.push(Intent::Reveal(5, Edge::Top));
        v.resolve(&l, start, true);
        assert_eq!((v.target_line(&l), v.target.clone()), (20, Pos::At { item: 6, line: 1, edge: Edge::Bottom }));
        v.frame(&l, start + ms(80));
        gone(&mut l, &[5, 6]);
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, start + ms(80), true);
        assert_eq!(v.focus, Some(4), "the one above the focus");
        assert_eq!(v.target, Pos::At { item: 7, line: 0, edge: Edge::Bottom }, "above the anchor went too: below");
        let (target, goal) = (v.target.clone(), v.target_line(&l));
        let mut was = v.frame(&l, start + ms(80)).abs_diff(goal);
        for n in 6..=10u32 {
            let at = v.frame(&l, start + FRAME * n);
            assert!(at.abs_diff(goal) <= was && v.target == target, "frame {n}: {at}, {goal}");
            was = at.abs_diff(goal);
        }
        assert_eq!((v.frame(&l, start + GLIDE), v.gliding()), (goal, false));
    }

    #[test]
    fn following_stays_following() {
        let mut l = Fake::new(&[1; 5], 4);
        let mut v = Viewport::new(true);
        let start = Instant::now();
        assert_eq!(v.frame(&l, start), 5);
        for n in 0..3 {
            l.items.push((10 + n, 2));
            v.push(Intent::Relayout { rewrap: false });
            v.resolve(&l, start, true);
            assert_eq!(v.frame(&l, start), l.total() - 4, "the newest shows");
            assert_eq!(v.target, Pos::Following);
        }
    }

    #[test]
    fn toggle_after_other_intents_in_one_batch() {
        // Review round 1, finding 1: a Toggle resolved after other intents keeps what they did.
        let l = Fake::new(&[5; 10], 12);
        let start = Instant::now();
        for (first, k) in [(Intent::Half(-1), 5), (Intent::Step(-1), 4)] {
            let mut alone = placed(&l, true, 30, Some(5));
            alone.frame(&l, start);
            let (top, _) = press(&mut alone, &l, first.clone());
            let mut v = placed(&l, true, 30, Some(5));
            v.frame(&l, start);
            v.push(first.clone());
            v.push(Intent::Toggle(k));
            v.resolve(&l, start, false);
            assert_eq!((v.target_line(&l), v.focus), (top, Some(k)), "{first:?} then Toggle({k})");
        }
    }

    #[test]
    fn toggle_expand_keeps_top_collapse_shows_it() {
        // Review round 1, finding 6. Expanding an item whose top is 2 lines above the view, still ending in it: no
        // move.
        for bottom in [true, false] {
            let mut l = Fake::new(&[5, 13, 40], 30);
            let mut v = placed(&l, bottom, 8, Some(1));
            let start = Instant::now();
            v.frame(&l, start);
            l.items[1].1 = 20;
            v.push(Intent::Toggle(1));
            v.resolve(&l, start, true);
            assert_eq!((v.target_line(&l), v.gliding()), (8, false), "bottom-anchored {bottom}");
        }
        // Collapsing on a view shorter than what is left of it, its top above the view: its top shows.
        for bottom in [true, false] {
            let mut l = Fake::new(&[5, 20, 5], 4);
            let mut v = placed(&l, bottom, 10, Some(1));
            let start = Instant::now();
            v.frame(&l, start);
            l.items[1].1 = 10;
            v.push(Intent::Toggle(1));
            v.resolve(&l, start, true);
            assert_eq!(v.target_line(&l), 6, "bottom-anchored {bottom}");
        }
    }

    #[test]
    fn walks_keep_the_focus_on_tiny_views() {
        // Review round 1, finding 4: on views 1–3 rows tall the focused item keeps a line on the view.
        let shapes: [&[usize]; 3] = [&[4, 1, 7, 2, 1], &[1, 9, 1], &[3, 1, 30, 2, 8, 1]];
        for height in 1..=3 {
            for heights in shapes {
                for bottom in [true, false] {
                    let l = Fake::new(heights, height);
                    let mut v = Viewport::new(bottom);
                    press(&mut v, &l, Intent::Edge(Edge::Bottom));
                    for dir in [-1, 1] {
                        for n in 0..100 {
                            let (top, focus) = press(&mut v, &l, Intent::Step(dir));
                            let s = l.span(&focus.unwrap()).unwrap();
                            assert!(visible(&s, top, height) >= 1, "{heights:?} height {height} {bottom}: {dir} #{n}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn removed_anchor_keeps_rows_above_still() {
        // Review round 1, finding 9: [5;5] on 12 rows, the bottom edge on line 2 of item 3; item 3 goes.
        let mut l = Fake::new(&[5; 5], 12);
        let mut v = placed(&l, true, 9, Some(1));
        assert_eq!(v.target, Pos::At { item: 3, line: 2, edge: Edge::Bottom });
        let start = Instant::now();
        v.frame(&l, start);
        l.items.retain(|(k, _)| *k != 3);
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, start, true);
        assert_eq!((v.target_line(&l), v.frame(&l, start)), (9, 9), "item 1 stays on its rows");
    }

    #[test]
    fn zero_row_view_scrolls() {
        // Review round 1, finding 10: a bottom edge round-trips on a view with no rows.
        let l = Fake::new(&[5; 3], 0);
        let mut v = Viewport::new(true);
        assert_eq!(press(&mut v, &l, Intent::Lines(-1)).0, 16);
        assert_eq!(press(&mut v, &l, Intent::Lines(-1)).0, 15);
    }

    #[test]
    fn ghost_neighbour_is_no_neighbour() {
        // Review round 1, finding 5: a neighbour with no span is treated as none.
        let mut l = Fake::new(&[2; 5], 6);
        l.ghost = Some(99);
        let mut v = placed(&l, true, 0, Some(0));
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (0, Some(0)));
    }

    #[test]
    fn per_frame_cost_does_not_grow_with_the_layout() {
        // Review round 1, finding 2: 20,000 items; a frame costs the items on the view, not the layout.
        let l = Big { n: 20_000, height: 30, calls: Cell::new(0) };
        let mut v = Viewport::new(true);
        let start = Instant::now();
        let cost = |v: &mut Viewport<usize>, what: &str, f: &dyn Fn(&mut Viewport<usize>)| {
            l.calls.set(0);
            f(v);
            assert!(l.calls.get() < 200, "{what}: {} calls", l.calls.get());
        };
        cost(&mut v, "frame following", &|v| {
            v.frame(&l, start);
        });
        cost(&mut v, "frame following, again", &|v| {
            v.frame(&l, start);
        });
        cost(&mut v, "reveal the middle", &|v| {
            v.push(Intent::Reveal(10_000, Edge::Top));
            v.resolve(&l, start, false);
        });
        assert_eq!(v.target_line(&l), 20_000);
        cost(&mut v, "frame in the middle", &|v| {
            v.frame(&l, start);
        });
        cost(&mut v, "half a view up", &|v| {
            v.push(Intent::Half(-1));
            v.resolve(&l, start, false);
        });
        cost(&mut v, "to the top", &|v| {
            v.push(Intent::Edge(Edge::Top));
            v.resolve(&l, start, false);
        });
        cost(&mut v, "frame at the top", &|v| {
            v.frame(&l, start);
        });
        cost(&mut v, "to the end", &|v| {
            v.push(Intent::Newest);
            v.resolve(&l, start, false);
        });
    }

    #[test]
    fn notes_above_the_first_item_scroll_line_by_line() {
        // Review round 1, finding 3. Top-anchored, 3 lines of notes, 5 rows.
        let mut l = Fake::new(&[2; 10], 5);
        l.notes = 3;
        let mut v = Viewport::new(false);
        assert_eq!(press(&mut v, &l, Intent::Lines(1)).0, 1);
        assert_eq!(v.target, Pos::Start { line: 1 });
        assert_eq!(press(&mut v, &l, Intent::Lines(1)).0, 2);
        assert_eq!(press(&mut v, &l, Intent::Half(1)).0, 4);
        assert_eq!(press(&mut v, &l, Intent::Lines(-1)).0, 3);
        assert_eq!(press(&mut v, &l, Intent::Lines(-1)).0, 2, "not the whole header at once");
        // Bottom-anchored, 6 lines of notes, 3 rows: the wheel works at the top.
        let mut l = Fake::new(&[2; 10], 3);
        l.notes = 6;
        let mut v = Viewport::new(true);
        assert_eq!(press(&mut v, &l, Intent::Edge(Edge::Top)).0, 0);
        assert_eq!(press(&mut v, &l, Intent::Lines(1)).0, 1);
        assert_eq!(press(&mut v, &l, Intent::Lines(1)).0, 2);
        assert_eq!(press(&mut v, &l, Intent::Lines(3)).0, 5);
        assert_eq!(press(&mut v, &l, Intent::Lines(3)).0, 8);
        assert_eq!(press(&mut v, &l, Intent::Lines(-1)).0, 7);
        assert_eq!(press(&mut v, &l, Intent::Lines(-3)).0, 4);
        assert_eq!(v.target, Pos::At { item: 0, line: 0, edge: Edge::Bottom }, "its first line on the bottom row");
        assert_eq!(press(&mut v, &l, Intent::Lines(-1)).0, 3);
        assert_eq!(v.target, Pos::Start { line: 3 });
    }

    #[test]
    fn top_anchored_at_its_top_shows_rows_arriving_above() {
        // Review round 1, finding 7: the mirror of Following.
        let mut l = Fake::new(&[1; 30], 5);
        let mut v = Viewport::new(false);
        assert_eq!(v.target, Pos::Start { line: 0 });
        assert_eq!(press(&mut v, &l, Intent::Half(3)).0, 6);
        assert_eq!(press(&mut v, &l, Intent::Edge(Edge::Top)).0, 0);
        assert_eq!(v.target, Pos::Start { line: 0 });
        l.items.splice(0..0, [(100, 1), (101, 1)]);
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, Instant::now(), false);
        assert_eq!(v.target_line(&l), 0, "the newest rows show");
        // Moved off the top, a row stays put as rows arrive above.
        assert_eq!(press(&mut v, &l, Intent::Lines(2)).0, 2);
        l.items.splice(0..0, [(102, 1)]);
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, Instant::now(), false);
        assert_eq!(v.target_line(&l), 4);
    }

    #[test]
    fn partial_build_asks_for_more() {
        // Review round 1, finding 5. Items 10..20 built (two lines each), more above; 6 rows, the view at the top.
        let mut l = Fake::new(&[], 6);
        l.items = (10..20).map(|k| (k, 2)).collect();
        l.more = (true, false);
        let mut v = placed(&l, true, 0, Some(10));
        assert_eq!(v.wants_more(), None);
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (0, Some(10)), "nothing to step onto: nothing moves");
        assert_eq!(v.wants_more(), Some(Edge::Top));
        // Five more built above (15 lines): the view stays on what it showed; the step goes on.
        l.items.splice(0..0, (5..10).map(|k| (k, 2)));
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, Instant::now(), false);
        assert_eq!((v.target_line(&l), v.focus, v.wants_more()), (15, Some(10), None));
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (12, Some(9)));
        // Scrolling to the top of the build asks too; at the end with nothing below, nothing is asked.
        assert_eq!(press(&mut v, &l, Intent::Lines(-30)).0, 0);
        assert_eq!(v.wants_more(), Some(Edge::Top));
        press(&mut v, &l, Intent::Newest);
        assert_eq!(v.wants_more(), None);
        l.more = (true, true);
        press(&mut v, &l, Intent::Step(1));
        assert_eq!(v.wants_more(), Some(Edge::Bottom));
        // Review round 2, finding 2: a top-anchored view at the top of a build with more above stays on what it
        // showed when more is built (it is not at the start of everything).
        let mut l = Fake::new(&[], 6);
        l.items = (10..20).map(|k| (k, 2)).collect();
        l.more = (true, false);
        let mut v = placed(&l, false, 0, Some(10));
        assert_eq!(press(&mut v, &l, Intent::Step(-1)), (0, Some(10)));
        assert_eq!(v.wants_more(), Some(Edge::Top));
        l.items.splice(0..0, (5..10).map(|k| (k, 2)));
        v.push(Intent::Relayout { rewrap: false });
        v.resolve(&l, Instant::now(), false);
        assert_eq!((v.target_line(&l), v.focus), (15, Some(10)), "item 10 still on the top row");
    }

    #[test]
    fn settle_ends_a_glide_without_a_frame() {
        // Review round 1, finding 8: a surface that stops drawing.
        let (mut v, _l, start) = glide_to_end(100, 50);
        v.settle(start + GLIDE / 2);
        assert!(v.gliding());
        v.settle(start + GLIDE);
        assert!(!v.gliding());
    }
}
