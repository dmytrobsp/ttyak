//! The lists on the shared [`viewport`](super::viewport): Threads, Activity, Huddles and Details' lists, whose selection
//! is the view's focus ([`FocusList`]); the sidebar, the popups' lists and F6, whose view follows their selection
//! ([`Follow`]); and the plain views (help, the snippet view, Details' About: lines, no selection: [`LineView`]).
//!
//! A draw gives a list's layout ([`ListLayout`]) to its view, which resolves the intents pushed since (once) and then
//! only says which line to draw at the top. Nothing here moves a view or a selection at draw time but those intents: a
//! list that changed pushes [`Intent::Relayout`]; a selection that changed is shown, once.

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::time::Instant;

use super::viewport::{Edge, Intent, Layout, Viewport};

thread_local! {
    /// The time of the frame being drawn and whether views glide, set by the app before each draw.
    static CLOCK: Cell<Option<(Instant, bool)>> = const { Cell::new(None) };
    /// A test's clock, in place of the app's.
    #[cfg(test)]
    static FAKE: Cell<Option<(Instant, bool)>> = const { Cell::new(None) };
}

/// The app is about to draw a frame at `now`; `smooth`: the smooth scrolling setting (off: every view lands at once).
pub fn start_frame(now: Instant, smooth: bool) {
    CLOCK.set(Some((now, smooth)));
}

/// The time of the frame being drawn, and whether views glide. In the tests, without a [`fake_clock`], nothing glides.
pub fn clock() -> (Instant, bool) {
    #[cfg(test)]
    if let Some(fake) = FAKE.get() {
        return fake;
    }
    let (now, smooth) = CLOCK.get().unwrap_or_else(|| (Instant::now(), false));
    (now, smooth && !cfg!(test))
}

/// The time now (between frames: a key), and whether views glide.
pub fn now() -> (Instant, bool) {
    #[cfg(test)]
    if let Some(fake) = FAKE.get() {
        return fake;
    }
    let smooth = CLOCK.get().is_some_and(|(_, smooth)| smooth);
    (Instant::now(), smooth && !cfg!(test))
}

/// From now on (in this test's thread) frames are drawn at `now`, gliding when `smooth`.
#[cfg(test)]
pub fn fake_clock(now: Instant, smooth: bool) {
    FAKE.set(Some((now, smooth)));
}

/// What a list lays out: its items in order, each with its lines (counted from the top of the list; the lines between
/// items belong to none), on a view `height` rows tall.
#[derive(Debug, Clone, PartialEq)]
pub struct ListLayout<K: Eq + Hash> {
    items: Vec<(K, Range<usize>)>,
    at: HashMap<K, usize>,
    total: usize,
    height: usize,
    /// Header lines just above an item that go with it, by item ([`Layout::lead`]).
    leads: HashMap<K, usize>,
}

impl<K: Clone + Eq + Hash> ListLayout<K> {
    /// Items with their lines (in order, not overlapping), `total` lines in all (with any after the last item: a
    /// "loading more" line), on a view `height` rows tall.
    pub fn new(items: Vec<(K, Range<usize>)>, total: usize, height: usize) -> Self {
        let at = items.iter().enumerate().map(|(n, (k, _))| (k.clone(), n)).collect();
        let total = total.max(items.last().map_or(0, |(_, s)| s.end));
        ListLayout { items, at, total, height, leads: HashMap::new() }
    }

    /// From the item each line belongs to (none: a header, a gap): each item from its first line to its last; `more`
    /// lines after them all (a "loading more" line, why the next page failed) go with the last item, so going down
    /// onto it, or through it, shows them.
    pub fn from_owners(owners: &[Option<K>], more: usize, height: usize) -> Self {
        let mut items: Vec<(K, Range<usize>)> = Vec::new();
        let mut at: HashMap<K, usize> = HashMap::new();
        for (line, owner) in owners.iter().enumerate() {
            let Some(k) = owner else { continue };
            match at.get(k) {
                Some(&n) => items[n].1.end = line + 1,
                None => {
                    at.insert(k.clone(), items.len());
                    items.push((k.clone(), line..line + 1));
                }
            }
        }
        if let Some((_, s)) = items.last_mut().filter(|_| more > 0) {
            s.end = owners.len() + more;
        }
        ListLayout { items, at, total: owners.len() + more, height, leads: HashMap::new() }
    }

    /// The header on line `line` goes with the item right under it (shown with it when the item comes to the top); with
    /// several over one item, the farthest counts.
    pub fn header(&mut self, line: usize) {
        let n = self.items.partition_point(|(_, s)| s.start <= line);
        if let Some((k, s)) = self.items.get(n) {
            let lead = self.leads.entry(k.clone()).or_insert(0);
            *lead = (*lead).max(s.start - line);
        }
    }
}

impl ListLayout<usize> {
    /// `len` items of `per` lines each, keyed by their index: a popup's rows (`per` 1; a search hit's 2).
    pub fn rows(len: usize, per: usize, height: usize) -> Self {
        let per = per.max(1);
        ListLayout::new((0..len).map(|n| (n, n * per..(n + 1) * per)).collect(), len * per, height)
    }
}

impl<K: Clone + Eq + Hash> Layout<K> for ListLayout<K> {
    fn height(&self) -> usize {
        self.height
    }

    fn total(&self) -> usize {
        self.total
    }

    fn span(&self, item: &K) -> Option<Range<usize>> {
        self.at.get(item).map(|&n| self.items[n].1.clone())
    }

    fn neighbour(&self, item: &K, delta: isize) -> Option<K> {
        let n = self.at.get(item)?.checked_add_signed(delta)?;
        self.items.get(n).map(|(k, _)| k.clone())
    }

    fn first(&self) -> Option<K> {
        self.items.first().map(|(k, _)| k.clone())
    }

    fn last(&self) -> Option<K> {
        self.items.last().map(|(k, _)| k.clone())
    }

    fn item_at(&self, line: usize) -> Option<K> {
        let n = self.items.partition_point(|(_, s)| s.start <= line);
        n.checked_sub(1).map(|n| self.items[n].0.clone())
    }

    fn lead(&self, item: &K) -> usize {
        self.leads.get(item).copied().unwrap_or(0)
    }
}

/// A list whose selection is its view's focus (Threads, Activity, Huddles, Details' lists): the keys and the wheel push
/// intents ([`FocusList::push`]); a draw gives it the list's layout and the selection, and gets the line to draw at the
/// top and the selection the intents left.
#[derive(Debug)]
pub struct FocusList<K: Eq + Hash> {
    pub view: Viewport<K>,
    /// The layout of the last draw (none before the first), the view's width then, and the line drawn at the top.
    laid: Option<ListLayout<K>>,
    width: usize,
    drawn: usize,
    /// A cause the list pushed (it changed) waits for the next draw's layout.
    waiting: bool,
}

impl<K: Clone + Eq + Hash> Default for FocusList<K> {
    fn default() -> Self {
        FocusList { view: Viewport::new(false), laid: None, width: 0, drawn: 0, waiting: false }
    }
}

impl<K: Clone + Eq + Hash> FocusList<K> {
    /// A cause to resolve at the next draw (the list changed: it needs the next layout).
    pub fn push(&mut self, intent: Intent<K>) {
        self.view.push(intent);
        self.waiting = true;
    }

    /// A key or the wheel: resolved at once against the layout of the last draw, so the selection is where the key
    /// put it before anything reads it (a list changed since moves under it at the next draw, as it would have);
    /// behind a cause that waits for the next layout, or before the first draw, it waits too. `selected` as in
    /// [`FocusList::top`].
    pub fn key(&mut self, intent: Intent<K>, selected: &mut Option<K>) {
        self.view.push(intent);
        let Some(laid) = self.laid.as_ref().filter(|_| !self.waiting) else { return };
        if self.view.focus() != selected.as_ref() {
            self.view.set_focus(selected.clone());
        }
        let (now, smooth) = now();
        self.view.resolve(laid, now, smooth);
        if let Some(focus) = self.view.focus() {
            *selected = Some(focus.clone());
        }
    }

    /// The line to draw at the top of `layout` (drawn `width` wide) at the frame's clock. `selected` is the list's
    /// selection: one set since the last draw becomes the focus as it is (a click, a reselection: nothing moves);
    /// then the intents pushed since are resolved (a layout or a size that changed is one of them), and `selected`
    /// is what they left.
    pub fn top(&mut self, layout: ListLayout<K>, width: usize, selected: &mut Option<K>) -> usize {
        let (now, smooth) = clock();
        if let Some(laid) = &self.laid {
            let rewrap = width != self.width || laid.height != layout.height;
            if rewrap || laid.items != layout.items || laid.total != layout.total {
                self.view.push(Intent::Relayout { rewrap });
                // The content changed: the focus keeps the row it had (when it showed). A re-wrap keeps the top line.
                if let Some(focus) = self.view.focus().cloned().filter(|_| !rewrap) {
                    self.view.keep_row(focus);
                }
            }
        }
        if self.view.focus() != selected.as_ref() {
            self.view.set_focus(selected.clone());
        }
        self.view.resolve(&layout, now, smooth);
        self.waiting = false;
        if let Some(focus) = self.view.focus() {
            *selected = Some(focus.clone());
        }
        let top = self.view.frame(&layout, now);
        (self.laid, self.width, self.drawn) = (Some(layout), width, top);
        top
    }

    /// The line drawn at the top at the last draw.
    #[cfg(test)]
    pub fn drawn(&self) -> usize {
        self.drawn
    }

    /// The line the view goes to (the target's top line) in the last draw's layout.
    pub fn target_line(&self) -> usize {
        self.laid.as_ref().map_or(0, |l| self.view.target_line(l))
    }

    pub fn gliding(&self) -> bool {
        self.view.gliding()
    }

    /// Not drawn any more: a glide whose time is up at `now` ends.
    pub fn settle(&mut self, now: Instant) {
        self.view.settle(now);
    }
}

/// A view of lines with no selection (help, the snippet view, Details' About): ↑/↓ and the wheel move it by lines,
/// Ctrl+D/U and PgUp/PgDn by half views, Home/End to its ends.
#[derive(Debug, Default)]
pub struct LineView {
    list: FocusList<usize>,
}

impl LineView {
    pub fn push(&mut self, intent: Intent<usize>) {
        self.list.push(intent);
    }

    /// The line to draw at the top of `lines` lines on a view `height` rows tall, `width` wide.
    pub fn top(&mut self, lines: usize, width: usize, height: usize) -> usize {
        self.top_of(ListLayout::rows(lines, 1, height), width)
    }

    /// The line to draw at the top of `layout`, whose items are what the lines were laid out from (paragraphs, rows of
    /// a table), in order: wrapped anew, the view keeps the item at its top.
    pub fn top_of(&mut self, layout: ListLayout<usize>, width: usize) -> usize {
        let mut none = None;
        let top = self.list.top(layout, width, &mut none);
        // (Home/End focus an end: a view of lines has no focus.)
        self.list.view.set_focus(None);
        top
    }

    pub fn gliding(&self) -> bool {
        self.list.gliding()
    }

    /// Not drawn any more (another tab shown): a glide whose time is up at `now` ends.
    pub fn settle(&mut self, now: Instant) {
        self.list.settle(now);
    }
}

/// A list whose view follows its selection (the sidebar, the popups' lists): the selection is the list's own and moves
/// by its keys; each change of it is shown once, by the least move, gliding.
#[derive(Debug)]
pub struct Follow {
    view: Viewport<usize>,
    /// The selection shown at the last draw, and the layout then.
    shown: Option<usize>,
    laid: Option<ListLayout<usize>>,
}

impl Default for Follow {
    fn default() -> Self {
        Follow { view: Viewport::new(false), shown: None, laid: None }
    }
}

impl Follow {
    /// The line to draw at the top of `layout` (its items are the list's, by index) with item `selected` selected, at
    /// the frame's clock: a list or a view that changed keeps the view where it was (a new size snaps it there); a
    /// selection that changed since the last draw is shown, entered from the side it came from.
    pub fn top(&mut self, layout: ListLayout<usize>, selected: usize) -> usize {
        let (now, smooth) = clock();
        if let Some(laid) = &self.laid {
            if laid != &layout {
                self.view.push(Intent::Relayout { rewrap: laid.height != layout.height });
            }
        }
        if self.shown != Some(selected) {
            let side = if self.shown.is_some_and(|s| selected < s) { Edge::Bottom } else { Edge::Top };
            self.view.push(Intent::Reveal(selected, side));
            self.shown = Some(selected);
        }
        self.view.resolve(&layout, now, smooth);
        let top = self.view.frame(&layout, now);
        self.laid = Some(layout);
        top
    }

    /// The line the view goes to.
    #[cfg(test)]
    pub fn target_line(&self) -> usize {
        self.laid.as_ref().map_or(0, |l| self.view.target_line(l))
    }

    /// A glide runs (the list is drawn while it is open, so a glide ends by its frames).
    pub fn gliding(&self) -> bool {
        self.view.gliding()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::viewport::{GLIDE, FRAME};
    use std::time::Duration;

    #[test]
    fn a_list_layout_from_its_owners() {
        // Lines: header, a a, gap, b, gap, c c c, then a loading line (with the last item).
        let owners = [None, Some('a'), Some('a'), None, Some('b'), None, Some('c'), Some('c'), Some('c')];
        let l = ListLayout::from_owners(&owners, 1, 4);
        assert_eq!((l.total(), l.height(), l.first(), l.last()), (10, 4, Some('a'), Some('c')));
        assert_eq!((l.span(&'a'), l.span(&'b'), l.span(&'c'), l.span(&'z')), (Some(1..3), Some(4..5), Some(6..10), None));
        assert_eq!((l.neighbour(&'a', 1), l.neighbour(&'c', -2), l.neighbour(&'a', -1), l.neighbour(&'c', 1)), (Some('b'), Some('a'), None, None));
        let at: Vec<Option<char>> = (0..10).map(|n| l.item_at(n)).collect();
        assert_eq!(at, [None, Some('a'), Some('a'), Some('a'), Some('b'), Some('b'), Some('c'), Some('c'), Some('c'), Some('c')], "between items: the one above");
        let rows = ListLayout::rows(3, 2, 5);
        assert_eq!((rows.total(), rows.span(&2), rows.item_at(3)), (6, Some(4..6), Some(1)));
    }

    #[test]
    fn a_focus_list_resolves_once_and_glides() {
        let t0 = Instant::now();
        fake_clock(t0, true);
        // Ten items of three lines, a gap between them, on a view of 8 rows.
        let layout = |height| ListLayout::new((0..10usize).map(|n| (n, n * 4..n * 4 + 3)).collect(), 40, height);
        let mut list: FocusList<usize> = FocusList::default();
        let mut sel = Some(0);
        assert_eq!(list.top(layout(8), 20, &mut sel), 0);
        // Half a view down: the view goes 4 lines, the focus (item 0, lines 0..3) is off it: the top one that shows enough.
        list.push(Intent::Half(1));
        let mut shown = vec![list.top(layout(8), 20, &mut sel)];
        assert_eq!((sel, list.target_line()), (Some(1), 4));
        assert!(list.gliding() && shown[0] < 4, "it glides");
        for n in 1..=12 {
            fake_clock(t0 + FRAME * n, true);
            shown.push(list.top(layout(8), 20, &mut sel));
            assert_eq!((sel, list.target_line()), (Some(1), 4), "no frame moves the target or the focus");
        }
        assert!(shown.windows(2).all(|w| w[0] <= w[1]) && *shown.last().unwrap() == 4, "toward it, monotone: {shown:?}");
        fake_clock(t0 + GLIDE + Duration::from_millis(1), true);
        assert_eq!(list.top(layout(8), 20, &mut sel), 4);
        assert!(!list.gliding());
        // A selection set by a click: the focus, nothing moves.
        sel = Some(2);
        assert_eq!((list.top(layout(8), 20, &mut sel), sel), (4, Some(2)));
        // Items above the view grow (a reply came): the view stays on what it showed.
        let grown = ListLayout::new((0..10usize).map(|n| (n, n * 4 + 2 * usize::from(n > 0)..n * 4 + 3 + 2 * usize::from(n > 0))).collect(), 42, 8);
        assert_eq!(list.top(grown, 20, &mut sel), 6);
        assert!(!list.gliding(), "a content change does not glide");
    }

    #[test]
    fn a_content_change_keeps_the_focus_on_its_row() {
        fake_clock(Instant::now(), false);
        // Items of two lines with a gap, keys `first..first + n`; a view of 10 rows at the very top.
        let layout = |first: usize, n: usize| ListLayout::new((first..first + n).map(|k| (k, (k - first) * 3..(k - first) * 3 + 2)).collect(), n * 3, 10);
        let mut list: FocusList<usize> = FocusList::default();
        // The focus on item 13, on row 9.
        let mut sel = Some(13);
        assert_eq!(list.top(layout(10, 20), 40, &mut sel), 0);
        // Two items arrive above it: the view moves with it (it stays on row 9); the focus is the same.
        assert_eq!((list.top(layout(8, 22), 40, &mut sel), sel), (6, Some(13)));
        // One goes above it: back with it.
        assert_eq!((list.top(layout(9, 21), 40, &mut sel), sel), (3, Some(13)));
        // A re-wrap (another width) keeps the view's top line instead.
        assert_eq!((list.top(layout(9, 21), 30, &mut sel), sel), (3, Some(13)));
        // The focus scrolled off and back onto the view (it follows), then items arrive: it keeps its row again.
        list.push(Intent::Lines(20));
        let top = list.top(layout(9, 21), 30, &mut sel);
        let first = sel;
        assert_eq!((list.top(layout(7, 23), 30, &mut sel), sel), (top + 6, first));
    }

    #[test]
    fn a_header_comes_with_its_item() {
        fake_clock(Instant::now(), false);
        // A header on line 0 over item 'a' (lines 1..3), 'b' 4..6 under another header on line 3, then 'c'… a view of 4.
        let owners = [None, Some('a'), Some('a'), None, Some('b'), Some('b'), None, Some('c'), Some('c'), None, Some('d'), Some('d')];
        let layout = || {
            let mut l = ListLayout::from_owners(&owners, 0, 4);
            l.header(0);
            l.header(3);
            l
        };
        assert_eq!((layout().lead(&'a'), layout().lead(&'b'), layout().lead(&'c')), (1, 1, 0));
        // Two header lines over one item (a section's name over a day's): the farther one counts, whatever the order.
        let mut two = ListLayout::from_owners(&[None, None, Some('x'), Some('x')], 0, 4);
        two.header(0);
        two.header(1);
        assert_eq!(two.lead(&'x'), 2);
        let mut list: FocusList<char> = FocusList::default();
        let mut sel = Some('d');
        list.push(Intent::Edge(Edge::Bottom));
        assert_eq!(list.top(layout(), 20, &mut sel), 8);
        // Up onto 'c', 'b' (their first lines to the top: 'b' with its header), then 'a' with the list's first line.
        let mut tops = Vec::new();
        for _ in 0..3 {
            list.key(Intent::Step(-1), &mut sel);
            tops.push((list.top(layout(), 20, &mut sel), sel));
        }
        assert_eq!(tops, [(7, Some('c')), (3, Some('b')), (0, Some('a'))]);
    }

    #[test]
    fn a_walk_through_a_tall_item_stops_past_its_end() {
        fake_clock(Instant::now(), false);
        // Items of 3, 30 and 3 lines with a gap between, a view of 10: down through the tall one.
        let layout = || ListLayout::new(vec![(0, 0..3), (1, 4..34), (2, 35..38)], 38, 10);
        let mut list: FocusList<usize> = FocusList::default();
        let mut sel = Some(0);
        list.top(layout(), 20, &mut sel);
        let mut tops = vec![];
        for _ in 0..40 {
            list.key(Intent::Step(1), &mut sel);
            tops.push((list.top(layout(), 20, &mut sel), sel));
            if sel == Some(2) {
                break;
            }
        }
        let walks: Vec<usize> = tops.iter().filter(|(_, s)| *s == Some(1)).map(|(t, _)| *t).collect();
        assert!(walks.windows(2).all(|w| w[1] > w[0] && w[1] - w[0] <= 2 + crate::tui::viewport::PEEK), "{tops:?}");
        assert_eq!(*walks.last().unwrap(), 34 + crate::tui::viewport::PEEK - 10, "the last walk stops two lines past its end");
        assert_eq!(tops.last().unwrap().1, Some(2), "then the next one");
    }

    #[test]
    fn a_line_view_has_no_focus() {
        fake_clock(Instant::now(), false);
        let mut v = LineView::default();
        assert_eq!(v.top(30, 10, 10), 0);
        v.push(Intent::Edge(Edge::Bottom));
        assert_eq!(v.top(30, 10, 10), 20);
        v.push(Intent::Half(-1));
        v.push(Intent::Lines(-1));
        assert_eq!(v.top(30, 10, 10), 14, "half a view and a line up");
        v.push(Intent::Lines(-100));
        assert_eq!(v.top(30, 10, 10), 0, "stops at the top");
        v.push(Intent::Lines(100));
        assert_eq!(v.top(30, 10, 10), 20, "and the end");
    }

    #[test]
    fn a_followed_selection_is_shown_once() {
        let t0 = Instant::now();
        fake_clock(t0, true);
        let mut f = Follow::default();
        assert_eq!(f.top(ListLayout::rows(50, 1, 10), 0), 0);
        // Down to the last row shown: nothing moves; one more: the view goes one row, gliding.
        assert_eq!(f.top(ListLayout::rows(50, 1, 10), 9), 0);
        f.top(ListLayout::rows(50, 1, 10), 10);
        assert!(f.gliding() && f.target_line() == 1);
        fake_clock(t0 + GLIDE, true);
        assert_eq!(f.top(ListLayout::rows(50, 1, 10), 10), 1);
        // Far down (the end): one glide, from one view short.
        f.top(ListLayout::rows(50, 1, 10), 49);
        assert_eq!(f.target_line(), 40);
        let first = f.top(ListLayout::rows(50, 1, 10), 49);
        assert_eq!(first, 30, "a long jump snaps to one view short first");
        fake_clock(t0 + GLIDE * 2 + Duration::from_millis(1), true);
        assert_eq!(f.top(ListLayout::rows(50, 1, 10), 49), 40);
        // Up within the view: nothing moves; above it: the least move.
        assert_eq!(f.top(ListLayout::rows(50, 1, 10), 41), 40);
        fake_clock(t0 + GLIDE * 4, true);
        f.top(ListLayout::rows(50, 1, 10), 35);
        assert_eq!(f.target_line(), 35);
        // A list of another length (a filter): the view stays where it can, the selection shows.
        fake_clock(t0 + GLIDE * 6, false);
        assert_eq!(f.top(ListLayout::rows(5, 1, 10), 0), 0);
    }
}
