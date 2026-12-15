//! The position of a scrollable view, with one owner: a [`Viewport`] per surface keeps where the view is going (the
//! target), where it is drawn now (the shown position, gliding toward the target) and the focus. Keys and events only
//! [`push`](Viewport::push) intents; [`resolve`](Viewport::resolve) turns them, once each, into a new target and focus
//! against the layout of that draw; [`frame`](Viewport::frame) only says which line to draw at the top. Nothing moves
//! the target or the focus at draw time, so a glide is never followed by a second, corrective one.
//!
//! Positions are anchored to an item and a line in it, not to a line of everything laid out: what is laid out changes
//! from draw to draw (history arriving above, new items below, a partial build), the anchor does not.
//!
//! Time comes in as `now` parameters, so the tests run on a fake clock.

// The surfaces move onto it from the next wave (units `panes` and `lists` of milestone 0.14.0); until then nothing
// outside the tests calls it.
#![allow(dead_code)]

use std::ops::Range;
use std::time::{Duration, Instant};

/// Every glide takes this long, whatever its distance.
pub const GLIDE: Duration = Duration::from_millis(160);
/// The frame tick while a glide runs.
pub const FRAME: Duration = Duration::from_millis(16);
/// An item takes the focus once this many of its lines show (or all of a shorter one).
pub const MIN_SHOWN: usize = 3;
/// A walk through an item stops this many lines past its edge, so its end is plain to see.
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
    /// At the very top, above the first item (the view's edge line is before every item: notes on top).
    Start,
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
    /// The item expanded or collapsed: its top stays where it is.
    Toggle(K),
    /// What is laid out changed: `rewrap` when the view's width or height did (the view snaps to its target),
    /// else content (a glide goes on).
    Relayout { rewrap: bool },
}

/// What a surface lays out, as of this draw. Lines count from the top of everything laid out.
pub trait Layout<K> {
    /// The view's rows.
    fn height(&self) -> usize;
    /// Lines laid out.
    fn total(&self) -> usize;
    /// An item's lines; None: not laid out (gone, or not built).
    fn span(&self, item: &K) -> Option<Range<usize>>;
    /// The item `delta` steps away.
    fn neighbour(&self, item: &K, delta: isize) -> Option<K>;
    fn first(&self) -> Option<K>;
    fn last(&self) -> Option<K>;
    /// The "— new —" line, for [`Intent::JumpNew`].
    fn new_line(&self) -> Option<usize> {
        None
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
    /// The shown position, relative to the target: only [`Viewport::resolve`] starts one and [`Viewport::frame`] ends it.
    glide: Option<Glide>,
    /// The target's top line at the last resolve or frame: where the view stays while its anchor is not laid out.
    last_top: usize,
}

impl<K: Clone + PartialEq> Viewport<K> {
    /// A view at its newest (`bottom_anchored`) or at its top, with no focus.
    pub fn new(bottom_anchored: bool) -> Self {
        let target = if bottom_anchored { Pos::Following } else { Pos::Start };
        Viewport { bottom: bottom_anchored, target, focus: None, intents: Vec::new(), glide: None, last_top: 0 }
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

    /// A glide runs: the surface asks for frames (it is over once a frame at or after its end has been drawn).
    pub fn gliding(&self) -> bool {
        self.glide.is_some()
    }

    /// The target's top line in `l` (where the view will rest).
    pub fn target_line(&self, l: &impl Layout<K>) -> usize {
        self.top_of(l, &self.target).unwrap_or(self.last_top.min(max_top(l)))
    }

    /// The top line to draw at `now`: the shown position. Never touches the target or the focus; it only ends a glide
    /// whose time is up.
    pub fn frame(&mut self, l: &impl Layout<K>, now: Instant) -> usize {
        let top = self.target_line(l);
        self.last_top = top;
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
        let before = self.target_line(l);
        // Where the view is drawn now, in this layout.
        let shown = before as f64 + self.glide.and_then(|g| g.left(now)).unwrap_or(0.0);
        for intent in std::mem::take(&mut self.intents) {
            match intent {
                Intent::Focus(k) => self.focus = Some(k),
                Intent::Edge(Edge::Top) => {
                    self.focus = l.first();
                    self.set_top(l, 0);
                }
                Intent::Edge(Edge::Bottom) => {
                    self.focus = l.last();
                    self.set_top(l, max_top(l));
                }
                _ => {}
            }
        }
        let after = self.target_line(l);
        self.last_top = after;
        if after != before {
            let from_line = shown - after as f64;
            self.glide = (smooth && from_line.abs() >= 0.5).then_some(Glide { from_line, start: now });
        }
    }

    /// `pos`'s top line in `l`, within the lines a view can start at; None when its item is not laid out.
    fn top_of(&self, l: &impl Layout<K>, pos: &Pos<K>) -> Option<usize> {
        let top = match pos {
            Pos::Following => max_top(l),
            Pos::Start => 0,
            Pos::At { item, line, edge } => {
                let at = l.span(item)?.start + line;
                match edge {
                    Edge::Top => at,
                    Edge::Bottom => (at + 1).saturating_sub(l.height()),
                }
            }
        };
        Some(top.min(max_top(l)))
    }

    /// The target at top line `top` (clamped), anchored at the surface's edge; nothing changes when it is already there.
    fn set_top(&mut self, l: &impl Layout<K>, top: usize) {
        let top = top.min(max_top(l));
        if top == self.target_line(l) {
            return;
        }
        self.target = self.anchor(l, top);
    }

    /// The position of a view whose top line is `top`: following at the end of a bottom-anchored view, else the item
    /// and line on its anchoring edge.
    fn anchor(&self, l: &impl Layout<K>, top: usize) -> Pos<K> {
        if self.bottom && top >= max_top(l) {
            return Pos::Following;
        }
        let (edge, at) = if self.bottom { (Edge::Bottom, top + l.height().saturating_sub(1)) } else { (Edge::Top, top) };
        let hint = match &self.target {
            Pos::At { item, .. } => Some(item),
            _ => None,
        };
        match item_at(l, at, hint) {
            Some(item) => {
                let line = at - l.span(&item).map_or(at, |s| s.start);
                Pos::At { item, line, edge }
            }
            None => Pos::Start,
        }
    }
}

/// The last top line a view of `l` can have.
fn max_top<K>(l: &impl Layout<K>) -> usize {
    l.total().saturating_sub(l.height())
}

/// The item that holds line `line` of `l`, or the one above it when the line is between items; None before the
/// first. Walks from `hint` (an item near it) when that is laid out.
fn item_at<K: Clone>(l: &impl Layout<K>, line: usize, hint: Option<&K>) -> Option<K> {
    let mut cur = hint.filter(|k| l.span(k).is_some()).cloned().or_else(|| l.first())?;
    while l.span(&cur)?.start > line {
        cur = l.neighbour(&cur, -1).filter(|k| l.span(k).is_some())?;
    }
    while let Some(next) = l.neighbour(&cur, 1) {
        match l.span(&next) {
            Some(s) if s.start <= line => cur = next,
            _ => break,
        }
    }
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake layout: items `0..n` (or the keys given) of the heights given, a blank line between two items.
    struct Fake {
        items: Vec<(usize, usize)>,
        height: usize,
        new_line: Option<usize>,
    }

    impl Fake {
        fn new(heights: &[usize], height: usize) -> Fake {
            Fake { items: heights.iter().copied().enumerate().collect(), height, new_line: None }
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
            self.items.iter().map(|(_, h)| h).sum::<usize>() + self.items.len().saturating_sub(1)
        }
        fn span(&self, item: &usize) -> Option<Range<usize>> {
            let i = self.index(item)?;
            let start: usize = self.items[..i].iter().map(|(_, h)| h + 1).sum();
            Some(start..start + self.items[i].1)
        }
        fn neighbour(&self, item: &usize, delta: isize) -> Option<usize> {
            let i = self.index(item)? as isize + delta;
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
}
