//! Message timeline rendering and scrolling.


use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use slack_core::format;
use slack_core::types::{File, Message};

use ratatui_image::sliced::{SignedPosition, SlicedImage};

use super::applink::{AppLink, Here};
use super::media::{Media, Thumb};
use super::state::{Timeline, Workspace};
use super::text;
use super::viewport::{Edge, GLIDE, Intent, Layout, Pos, Viewport};
use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;

/// Rows reserved for an image thumbnail, starting at line `line` of the rendered timeline.
#[derive(Debug, Clone)]
pub struct ImageSlot {
    pub line: usize,
    /// Column after the gutter (avatars sit before the author name).
    pub col: u16,
    pub file: File,
    pub size: (u16, u16),
}

/// Thumbnail box for a file (None: no inline image).
/// A file's thumbnail size in cells when at most `max_cols` wide (None: no thumbnail).
pub type ThumbSize<'a> = &'a dyn Fn(&File, u16) -> Option<(u16, u16)>;

/// Messages from the same author within this many seconds share one header.
const GROUP_WINDOW: f64 = 300.0;

/// Columns left of every message row; your own messages get a bar there.
pub const GUTTER: u16 = 2;

/// What stands before an author's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Avatars {
    /// Nothing (profile pictures are turned off).
    Off,
    /// Two-letter initials in the author's colour (no graphics).
    Initials,
    /// Their picture over the initials (which show while it loads, and for bots).
    Pictures,
}

/// Counts the changes to what built lines show that live outside the workspace: the theme, the time zone, the open
/// key's name, the language (see [`Look`]). (Tests: each test's thread its own, so tests running alongside do not rebuild its lines.)
#[cfg(not(test))]
static LOOK_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
thread_local! {
    static LOOK_EPOCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The theme, the time zone, the open key or the language changed: lines built before are built again.
pub fn looks_changed() {
    super::highlight::forget();
    #[cfg(not(test))]
    LOOK_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    LOOK_EPOCH.with(|n| n.set(n.get() + 1));
}

fn look_epoch() -> u64 {
    #[cfg(not(test))]
    return LOOK_EPOCH.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    LOOK_EPOCH.with(|n| n.get())
}

/// What message lines built for a view (the Activity view, the Threads feed) show besides the messages themselves:
/// the width; people, custom emoji and conversations (`Workspace::look`, how many are known); the settings; the
/// theme, the time zone and the open key ([`looks_changed`]); pictures or initials; the day; who wrote linked
/// messages and the profile's workspaces; and when the first status shown runs out. Lines built for one are built
/// again once it no longer [`holds`](Look::holds).
#[derive(Debug, Clone)]
pub struct Look {
    key: LookKey,
    settings: super::settings::Settings,
    /// The first time a status shown changes by itself (it expires, a huddle state runs out).
    until: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
struct LookKey {
    width: u16,
    epoch: u64,
    people: (u64, usize, usize, usize),
    emoji_pictures: bool,
    avatars: Avatars,
    today: chrono::NaiveDate,
    links: (usize, usize, usize, u64),
}

impl LookKey {
    fn of(here: &Here, width: u16, avatars: Avatars) -> LookKey {
        let ws = here.ws;
        LookKey {
            width,
            epoch: look_epoch(),
            people: (ws.look, ws.users.len(), ws.custom_emoji.len(), ws.conversations.len()),
            emoji_pictures: ws.emoji_pictures,
            avatars,
            today: super::clock::now().date_naive(),
            links: (here.workspaces.len(), here.names.len(), here.shown, here.authors.answered()),
        }
    }
}

impl Look {
    /// The look of lines built now `width` wide, showing the statuses of `people`.
    pub fn new<'a>(here: &Here, width: u16, avatars: Avatars, people: impl IntoIterator<Item = &'a str>) -> Look {
        let until = here.ws.next_status_change(people, chrono::Utc::now().timestamp());
        Look { key: LookKey::of(here, width, avatars), settings: here.ws.settings.clone(), until }
    }

    /// Whether lines built with this look still look so now, `width` wide.
    pub fn holds(&self, here: &Here, width: u16, avatars: Avatars) -> bool {
        self.key == LookKey::of(here, width, avatars) && self.settings == here.ws.settings && self.until.is_none_or(|t| chrono::Utc::now().timestamp() < t)
    }

    /// The width it was built for.
    pub fn width(&self) -> u16 {
        self.key.width
    }
}

/// "Lena Park" → "LP", "deploybot" → "DE": two cells wide (one wide character alone).
pub fn initials(name: &str) -> String {
    use unicode_width::UnicodeWidthChar;
    let words: Vec<&str> = name.split_whitespace().collect();
    let letters: Vec<char> = match words.as_slice() {
        [first, second, ..] => first.chars().take(1).chain(second.chars().take(1)).collect(),
        [one] => one.chars().take(2).collect(),
        [] => vec!['?'],
    };
    let mut out = String::new();
    let mut used = 0;
    for c in letters.into_iter().flat_map(char::to_uppercase) {
        let w = c.width().unwrap_or(1);
        if used + w > 2 {
            break;
        }
        out.push(c);
        used += w;
    }
    format!("{out:<w$}", w = out.chars().count() + 2 - used)
}

/// The fewest messages built around the view (more when the view, the selection or a move pending needs them).
const BUILD_CHUNK: usize = 100;

/// A message pane's lines as built for its draws: the shown messages `from..to` of a conversation (all of a thread's),
/// with the notes on top, the "— new —" line and the gutter. It is the pane's [`Layout`]: built again at a draw after
/// an event (what it shows may have changed since), drawn again as it is on a glide's frames.
#[derive(Debug, Default)]
pub struct PaneLayout {
    lines: Vec<Line<'static>>,
    owners: Vec<Option<String>>,
    slots: Vec<ImageSlot>,
    links: Vec<LinkSpot>,
    pills: Vec<PillSpot>,
    /// The messages built, in order, with their lines.
    items: Vec<(String, Range<usize>)>,
    /// Where each message built is in `items`.
    index: HashMap<String, usize>,
    /// The messages built are `from..to` of the `count` shown.
    from: usize,
    to: usize,
    count: usize,
    /// Older messages are still to load above the first (a conversation's history; a thread is loaded whole).
    older: bool,
    new_line: Option<usize>,
    /// The jump to the "— new —" line waits: older pages are on their way to where the unread part starts.
    held: bool,
    /// Nothing to jump to: the history is in, and nothing in it is new from someone else.
    nothing_new: bool,
    width: u16,
    height: usize,
    /// The lines after which a long message was cut (0: never).
    limit: u32,
}

impl PaneLayout {
    /// The same messages built, each over the same lines, under the same notes: nothing laid out moved.
    fn same(&self, other: &PaneLayout) -> bool {
        (self.from, self.to, self.count, self.lines.len(), self.new_line) == (other.from, other.to, other.count, other.lines.len(), other.new_line) && self.items == other.items
    }
}

impl Layout<String> for PaneLayout {
    fn height(&self) -> usize {
        self.height
    }
    fn total(&self) -> usize {
        self.lines.len()
    }
    fn span(&self, item: &String) -> Option<Range<usize>> {
        self.index.get(item).map(|&i| self.items[i].1.clone())
    }
    fn neighbour(&self, item: &String, delta: isize) -> Option<String> {
        let i = self.index.get(item)?.checked_add_signed(delta)?;
        self.items.get(i).map(|(k, _)| k.clone())
    }
    fn first(&self) -> Option<String> {
        self.items.first().map(|(k, _)| k.clone())
    }
    fn last(&self) -> Option<String> {
        self.items.last().map(|(k, _)| k.clone())
    }
    fn new_line(&self) -> Option<usize> {
        self.new_line
    }
    fn more_above(&self) -> bool {
        self.from > 0 || self.older
    }
    fn more_below(&self) -> bool {
        self.to < self.count
    }
    fn item_at(&self, line: usize) -> Option<String> {
        let n = self.items.partition_point(|(_, s)| s.start <= line);
        n.checked_sub(1).map(|i| self.items[i].0.clone())
    }
}

#[derive(Debug)]
pub struct MessagePane {
    /// Where the view is and is going, and the selection (message ts): moved only by the intents pushed, once each.
    view: Viewport<String>,
    /// What the last draw built (a glide's frames draw it again).
    layout: Option<PaneLayout>,
    /// Intents pushed since the last draw (it builds what they need, then gives them to the view).
    pending: Vec<Intent<String>>,
    /// An intent waiting for what it goes to: a message selected that is not loaded yet (a search hit, a step back),
    /// or the jump to the "— new —" line before the line is there. Given to the view once a draw has it; a move of
    /// yours drops it.
    waiting: Option<Intent<String>>,
    /// The next draw is a glide's frame at this time: the lines built are drawn again as they are.
    frame_at: Option<Instant>,
    /// The last resolve reached the top of what is loaded, with older messages to load.
    older: bool,
    /// The tests' clock (None: the real one).
    #[cfg(test)]
    pub clock: Option<Instant>,
    /// How many times the lines were built (tests).
    #[cfg(test)]
    builds: usize,
    pub area: Rect,
    /// The top of the loaded history was on screen at the last draw.
    top: bool,
    /// Message ts owning each visible row of the last draw (for clicks).
    rows: Vec<Option<String>>,
    /// Where links were drawn at the last draw (for clicks and the hover note): the address, for a link into the
    /// profile's workspaces where it goes, and whether its author is worth asking for.
    links: Vec<(Rect, String, Option<AppLink>, bool)>,
    /// Where reaction pills were drawn at the last draw (for clicks and the hover note): the message and the reaction.
    pills: Vec<(Rect, String, String)>,
    /// Thread mode: show the parent and every reply instead of top-level messages.
    pub thread: bool,
    /// Message under the mouse pointer.
    pub hover: Option<String>,
    /// The message being edited in this pane's composer: marked whatever has focus.
    pub editing: Option<String>,
    /// Thumbnails that were on screen but not loaded at the last draw.
    pub wanted: Vec<(File, (u16, u16))>,
    /// Read up to here when the conversation was opened with unreads: a "— new —" line stands
    /// above the first newer message from someone else.
    pub new_since: Option<String>,
    /// `new_since` is the read mark the conversation was opened with (not one set here by marking unread): the unread
    /// part may start above what is loaded. While it does, there is no line: older pages are on their way to it (the
    /// jump waits for them), or a note at the top ([`MORE_NEW_ABOVE`]) says so, until scrolling up loads it.
    pub new_above: bool,
    /// The messages (ts) shown whole though long, and with their snippets' texts: kept per visit.
    pub expanded: std::collections::HashSet<String>,
}

impl Default for MessagePane {
    fn default() -> Self {
        MessagePane {
            view: Viewport::new(true),
            layout: None,
            pending: Vec::new(),
            waiting: None,
            frame_at: None,
            older: false,
            #[cfg(test)]
            clock: None,
            #[cfg(test)]
            builds: 0,
            area: Rect::default(),
            top: false,
            rows: Vec::new(),
            links: Vec::new(),
            pills: Vec::new(),
            thread: false,
            hover: None,
            editing: None,
            wanted: Vec::new(),
            new_since: None,
            new_above: false,
            expanded: std::collections::HashSet::new(),
        }
    }
}

/// The note at the top of the loaded messages when the unread part starts further up.
pub const MORE_NEW_ABOVE: &str = "— more new messages above —";

/// The note at the top of the loaded messages while an older page loads.
const LOADING_OLDER: &str = "Loading older messages…";

/// The note at the top of the loaded messages once the conversation's first message is in.
const BEGINNING: &str = "— beginning of conversation —";

/// The pane's words shown through `tr`.
pub const WORDS: &[&str] = &[LOADING_OLDER, BEGINNING, MORE_NEW_ABOVE, COLLAPSED_ONE, COLLAPSED, COLLAPSED_ONE_UNBOUND, COLLAPSED_UNBOUND, SNIPPET_LOADING, SNIPPET_FAILED, COLLAPSE_HINT, COLLAPSE_HINT_VIEW, text::CANVAS];

/// Under the first lines of a long message: how many are left, and the key that shows them (`{key}`, `{n}`).
const COLLAPSED_ONE: &str = "+1 more line · {key} to expand";
const COLLAPSED: &str = "+{n} more lines · {key} to expand";
/// The same while no key is bound to expanding.
const COLLAPSED_ONE_UNBOUND: &str = "+1 more line";
const COLLAPSED_UNBOUND: &str = "+{n} more lines";

/// In the place of an expanded snippet's text while it comes, and when it could not (`{name}`, `{error}`).
const SNIPPET_LOADING: &str = "loading…";
const SNIPPET_FAILED: &str = "could not load {name}: {error}";

/// The expand key as the note under a long message names it (empty: not bound, or not set yet).
static EXPAND_KEY: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// The key that expands a message, for "+N more lines · z to expand".
pub fn set_expand_key(key: String) {
    *EXPAND_KEY.write().unwrap_or_else(|e| e.into_inner()) = key;
    looks_changed();
}

/// How the notes that say more is left ("+N more lines") look: italic in the accent colour, which stays readable on
/// the selection in every built-in theme.
fn note_style() -> Style {
    Style::default().fg(super::theme::p().accent).add_modifier(Modifier::ITALIC)
}

/// The expand key (tests: this thread's own, when set).
fn expand_key() -> String {
    #[cfg(test)]
    if let Some(key) = EXPAND_KEY_HERE.with(|k| k.borrow().clone()) {
        return key;
    }
    EXPAND_KEY.read().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
thread_local! {
    static EXPAND_KEY_HERE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Tests: the expand key as this thread's tests see it.
#[cfg(test)]
pub fn expand_key_for_test(key: &str) {
    EXPAND_KEY_HERE.with(|k| *k.borrow_mut() = Some(key.to_string()));
}

/// The last row of an expanded message: how to cut it again (and, for a snippet, the viewer's key); none when no key is
/// bound to expanding.
fn collapse_hint(key: &str, open_key: Option<&str>, width: usize) -> Option<Line<'static>> {
    if key.is_empty() {
        return None;
    }
    let row = match open_key.filter(|k| !k.is_empty()) {
        Some(open) => super::i18n::tr(COLLAPSE_HINT_VIEW).replace("{key}", key).replace("{open}", open),
        None => super::i18n::tr(COLLAPSE_HINT).replace("{key}", key),
    };
    Some(Line::from(super::highlight::clip_spans(vec![Span::styled(row, note_style())], width)))
}

/// The last row of an expanded message (and of an expanded snippet, with the viewer's key).
const COLLAPSE_HINT: &str = "{key} to collapse";
const COLLAPSE_HINT_VIEW: &str = "{key} to collapse · {open} to view";

/// The note under a cut message: `hidden` lines left, italic in the accent colour, clipped to `width`.
fn collapse_note(hidden: usize, key: &str, width: usize) -> Line<'static> {
    let word = match (hidden == 1, key.is_empty()) {
        (true, false) => COLLAPSED_ONE,
        (false, false) => COLLAPSED,
        (true, true) => COLLAPSED_ONE_UNBOUND,
        (false, true) => COLLAPSED_UNBOUND,
    };
    let note = super::i18n::tr(word).replace("{n}", &hidden.to_string()).replace("{key}", key);
    Line::from(super::highlight::clip_spans(vec![Span::styled(note, note_style())], width))
}

impl MessagePane {
    /// A pane in thread mode.
    pub fn thread() -> Self {
        MessagePane { thread: true, ..Default::default() }
    }

    /// A cause that moves the view or the selection (a key, the wheel, a click, a link), resolved at the next draw.
    /// One of yours drops what still waits: a message selected not loaded yet, the jump to the "— new —" line.
    pub fn push(&mut self, intent: Intent<String>) {
        if !matches!(intent, Intent::JumpNew | Intent::Relayout { .. } | Intent::Resized(_)) {
            self.drop_jump();
            self.waiting = None;
        }
        self.pending.push(intent);
    }

    /// Another conversation or thread in the pane: at its newest, nothing selected, nothing pending.
    pub fn reset(&mut self) {
        self.view = Viewport::new(true);
        (self.layout, self.waiting, self.frame_at, self.older) = (None, None, None, false);
        self.pending.clear();
        self.rows.clear();
        self.expanded.clear();
    }

    /// Every long message collapsed again (another conversation or view, the thread closed): the view keeps its place
    /// through it, as it does through `z` (once, when this resolves).
    pub fn collapse_all(&mut self) {
        for ts in std::mem::take(&mut self.expanded) {
            self.pending.push(Intent::Resized(ts));
        }
    }

    /// Message `ts` expanded if it was collapsed and the other way round (`z`); the view keeps its top where it is.
    /// Whether it is expanded now.
    pub fn toggle(&mut self, ts: String) -> bool {
        let now = self.expanded.insert(ts.clone());
        if !now {
            self.expanded.remove(&ts);
        }
        self.push(Intent::Toggle(ts));
        now
    }

    /// Back to the newest message, following new ones, the selection on it (you sent).
    pub fn to_bottom(&mut self) {
        self.push(Intent::Newest);
    }

    /// Back on the messages (from the composer, or landing on them): the newest selected and the view at it; while the
    /// jump to the "— new —" line waits, the selection only (`newest`), and the jump takes it along.
    pub fn land(&mut self, newest: Option<String>) {
        if !self.untouched() {
            self.push(Intent::Newest);
        } else if let Some(ts) = newest {
            // Before the jump: it is not yours, and the jump carries it to the first new message.
            let at = self.pending.iter().position(|i| *i == Intent::JumpNew).unwrap_or(self.pending.len());
            self.pending.insert(at, Intent::Focus(ts));
        }
    }

    /// The jump to the "— new —" line still waits for its line: nothing of yours moved the pane since it opened.
    pub fn untouched(&self) -> bool {
        self.waiting == Some(Intent::JumpNew) || self.pending.contains(&Intent::JumpNew)
    }

    /// The jump to the "— new —" line is given up (a search hit or a mark unread takes its place, you moved).
    pub fn drop_jump(&mut self) {
        self.pending.retain(|i| *i != Intent::JumpNew);
        if self.waiting == Some(Intent::JumpNew) {
            self.waiting = None;
        }
    }

    /// True once the top of the loaded history is on screen.
    #[cfg(test)]
    pub fn at_top(&self) -> bool {
        self.top
    }

    /// The view reached the top of what is loaded, with older messages to load: ask for them (it stays so until the
    /// next move).
    pub fn wants_older(&self) -> bool {
        self.older
    }

    /// A glide runs: the app draws frames.
    pub fn gliding(&self) -> bool {
        self.view.gliding()
    }

    /// The next draw is a glide's frame at `now` (this pane's, or another's: nothing happened since the last draw but
    /// time, so what was built is drawn again; a pane not built yet builds).
    pub fn glide_frame(&mut self, now: Instant) {
        if self.layout.is_some() {
            self.frame_at = Some(now);
        }
    }

    /// The selection: where an intent not resolved yet puts it (a click, a link), else the view's focus.
    pub fn selected(&self) -> Option<&String> {
        for intent in self.pending.iter().rev() {
            match intent {
                Intent::Reveal(k, _) | Intent::Focus(k) | Intent::Toggle(k) => return Some(k),
                Intent::JumpNew | Intent::Relayout { .. } | Intent::Resized(_) => {}
                // (Moved by the rules at the next draw: as it is until then.)
                _ => break,
            }
        }
        match &self.waiting {
            Some(Intent::Reveal(k, _)) => Some(k),
            _ => self.view.focus(),
        }
    }

    /// The selection as where you are in the pane (what the history keeps): none when it is the newest message
    /// (`newest`), or when the pane follows the newest and it was not on screen at the last draw (and is not on its way
    /// there: a link's).
    pub fn kept_selection(&self, newest: Option<&str>) -> Option<String> {
        let selected = self.selected()?.clone();
        let put = self.pending.iter().chain(&self.waiting).any(|i| matches!(i, Intent::Reveal(k, _) if *k == selected));
        let following = self.view.target() == &Pos::Following;
        let left = !put && following && !self.rows.iter().flatten().any(|r| *r == selected);
        (newest != Some(selected.as_str()) && !left).then_some(selected)
    }

    /// Select message `ts`, brought into view (a search hit, a link, a step back or forward; once it is loaded).
    pub fn select(&mut self, ts: Option<String>) {
        match ts {
            Some(ts) => self.push(Intent::Reveal(ts, Edge::Top)),
            None => {
                self.pending.retain(|i| !matches!(i, Intent::Reveal(..) | Intent::Focus(_)));
                self.waiting = None;
                self.view.set_focus(None);
            }
        }
    }

    /// The pane takes the focus with no selection yet: the newest message is selected when the view follows it and no
    /// move waits to be resolved (a jump to the "— new —" line, a message to reveal gives the focus itself, once it
    /// lands); else nothing, and the first key picks on the view. Never moves the view.
    pub fn select_newest_if_following(&mut self, newest: Option<String>) {
        let waits = !self.pending.is_empty() || self.waiting.is_some();
        if let Some(ts) = newest.filter(|_| self.selected().is_none() && !waits && self.view.target() == &Pos::Following) {
            self.pick(ts);
        }
    }

    /// Select message `ts` where it is (picked: its menu, a reaction pill, an edit).
    pub fn pick(&mut self, ts: String) {
        self.push(Intent::Focus(ts));
    }

    /// The message drawn at a terminal position.
    pub fn message_at(&self, column: u16, row: u16) -> Option<String> {
        let inner = self.area.inner(ratatui::layout::Margin { horizontal: 1, vertical: 1 });
        if !inner.contains((column, row).into()) {
            return None;
        }
        self.rows.get((row - inner.y) as usize).cloned().flatten()
    }

    /// The links drawn now that Slack is worth asking about ([`wants_name`](super::applink::wants_name)).
    pub fn names_wanted(&self) -> impl Iterator<Item = &AppLink> {
        self.links.iter().filter(|l| l.3).filter_map(|(_, _, app, _)| app.as_ref())
    }

    #[cfg(test)]
    pub fn app_links_drawn(&self) -> usize {
        let mut drawn: Vec<&AppLink> = self.links.iter().filter_map(|l| l.2.as_ref()).collect();
        drawn.dedup();
        drawn.len()
    }

    /// The intents pushed and not drawn yet.
    #[cfg(test)]
    pub fn pending(&self) -> &[Intent<String>] {
        &self.pending
    }

    /// The pane is not drawn now (the thread or the huddle view in its place, or the thread closed): nothing of it is on
    /// screen for the mouse or the author lookups, and a glide ends where it goes (no frames for it).
    pub fn hide(&mut self) {
        self.area = Rect::default();
        self.links.clear();
        self.pills.clear();
        self.hover = None;
        // (Any glide is over by then.)
        self.view.settle(Instant::now() + GLIDE * 1000);
        self.frame_at = None;
    }

    /// The link into the profile's workspaces drawn at a terminal position.
    pub fn link_at(&self, column: u16, row: u16) -> Option<AppLink> {
        self.link_under(column, row).and_then(|(_, app)| app)
    }

    /// Any link drawn at a terminal position: its address and where it goes in ttyak (for a link into the profile's
    /// workspaces).
    pub fn link_under(&self, column: u16, row: u16) -> Option<(String, Option<AppLink>)> {
        // Only where the pane is drawn now (the thread or the huddle view may have taken its place since).
        if !self.area.contains((column, row).into()) {
            return None;
        }
        self.links.iter().find(|(at, ..)| at.contains((column, row).into())).map(|(_, url, app, _)| (url.clone(), app.clone()))
    }

    /// The reaction pill drawn at a terminal position: its message (ts) and the reaction's name.
    pub fn pill_at(&self, column: u16, row: u16) -> Option<(String, String)> {
        if !self.area.contains((column, row).into()) {
            return None;
        }
        self.pills.iter().find(|(at, ..)| at.contains((column, row).into())).map(|(_, ts, name)| (ts.clone(), name.clone()))
    }

    /// Where a menu for a message opens: its first row on screen, past the gutter (the pane's
    /// middle when it is not on screen).
    pub fn spot(&self, ts: &str) -> (u16, u16) {
        let inner = self.area.inner(ratatui::layout::Margin { horizontal: 1, vertical: 1 });
        match self.rows.iter().position(|o| o.as_deref() == Some(ts)) {
            Some(row) => (inner.x + GUTTER + 2, inner.y + row as u16),
            None => (inner.x + inner.width / 3, inner.y + inner.height / 3),
        }
    }

    /// Select the message drawn at terminal row `row` (where it is: the view stays); true if one was hit.
    pub fn click(&mut self, column: u16, row: u16) -> bool {
        match self.message_at(column, row) {
            Some(ts) => {
                self.push(Intent::Focus(ts));
                true
            }
            None => false,
        }
    }

    /// The time now (the tests' clock, when set).
    fn clock_now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = self.clock {
            return now;
        }
        Instant::now()
    }

    /// The lines to draw `width`×`height` (inner): the messages around the view's target with two views and what the
    /// moves pending may go to spare each way, the selection and its neighbours, and whatever a move pending goes to
    /// (a message, an end, the "— new —" line). A thread is built whole.
    fn build(&self, here: &Here, timeline: Option<&Timeline>, width: u16, height: usize, thumb_size: ThumbSize, avatars: Avatars) -> PaneLayout {
        let ws = here.ws;
        let Some(t) = timeline else { return PaneLayout { width, height, ..Default::default() } };
        let order: Vec<&str> = shown_messages(t, self.thread).map(|m| m.ts.as_str()).collect();
        let count = order.len();
        let since = self.new_since.as_deref().filter(|_| !self.thread);
        // The unread part starts above what is loaded (see `new_above`): no line; the jump waits while older pages
        // come, else it goes to the note at the top.
        let above = self.new_above && since.is_some_and(|s| t.has_more && t.messages.first().is_some_and(|m| ts_after(&m.ts, s)));
        let held = above && t.loading;
        // The first newer message from someone else: the "— new —" line goes above it.
        let first_new: Option<String> = match since {
            Some(since) if !above => shown_messages(t, false).find(|m| ts_after(&m.ts, since) && m.user.as_deref() != Some(ws.self_id.as_str())).map(|m| m.ts.clone()),
            _ => None,
        };
        let nothing_new = first_new.is_none() && !above && t.loaded;
        if !t.loaded && t.messages.is_empty() {
            let lines = vec![Line::styled("Loading messages…", Style::default().fg(super::theme::p().dim))];
            return PaneLayout { lines, owners: vec![None], count, width, height, ..Default::default() };
        }
        let pos = |ts: &str| order.iter().rposition(|o| *o == ts);
        let last = count.saturating_sub(1);
        // The message the view is anchored to (the newest when it follows them; when it went, the nearest left).
        let center = match self.view.target() {
            Pos::Following => last,
            Pos::Start { .. } => 0,
            Pos::At { item, .. } => pos(item).or_else(|| self.survivor(item, &pos)).unwrap_or(last),
        };
        let mut kept = vec![center];
        let (mut reach, mut steps) = (0, 0);
        for intent in self.pending.iter().chain(&self.waiting) {
            match intent {
                Intent::Lines(n) => reach += n.unsigned_abs(),
                Intent::Half(n) => reach += n.unsigned_abs() * (height / 2).max(1),
                Intent::Step(n) => {
                    steps += n.unsigned_abs();
                    reach += n.unsigned_abs() * height;
                }
                Intent::Reveal(k, _) | Intent::Focus(k) | Intent::Toggle(k) | Intent::Resized(k) => kept.extend(pos(k)),
                Intent::Edge(Edge::Top) => kept.push(0),
                Intent::Edge(Edge::Bottom) | Intent::Newest => kept.push(last),
                Intent::JumpNew => {
                    kept.extend(first_new.as_deref().and_then(pos));
                    if above {
                        kept.push(0);
                    }
                }
                Intent::Relayout { .. } => {}
            }
        }
        // The selection (a message not built would read as gone) and as many on each side as the steps may go.
        if let Some(at) = self.view.focus().and_then(|f| pos(f)) {
            kept.extend([at.saturating_sub(steps + 1), at, (at + steps + 1).min(last)]);
        }
        let (mut from, mut to) = match self.thread {
            true => (0, count),
            false => (center.saturating_sub(BUILD_CHUNK).min(kept.iter().copied().min().unwrap_or(0)), (kept.iter().copied().max().unwrap_or(0) + 1).min(count)),
        };
        let spare = 2 * height + reach;
        let (mut up, mut down) = (BUILD_CHUNK, BUILD_CHUNK / 4);
        loop {
            let built = self.lay_out(here, t, &order, from, to, width, height, thumb_size, avatars, first_new.as_deref(), above);
            let top = self.view.target_line(&built);
            let enough_above = from == 0 || top >= spare;
            let enough_below = to == count || built.lines.len().saturating_sub(top + height) >= spare;
            if enough_above && enough_below {
                return PaneLayout { held, nothing_new, ..built };
            }
            if !enough_above {
                from = from.saturating_sub(up);
                up *= 2;
            }
            if !enough_below {
                to = (to + down).min(count);
                down *= 2;
            }
        }
    }

    /// Where message `gone` (not shown any more: deleted) was, by the last build: the nearest message still shown.
    fn survivor(&self, gone: &str, pos: &impl Fn(&str) -> Option<usize>) -> Option<usize> {
        let old = self.layout.as_ref()?;
        let at = *old.index.get(gone)?;
        (1..old.items.len()).find_map(|d| [at.checked_sub(d), at.checked_add(d)].into_iter().flatten().filter_map(|i| old.items.get(i)).find_map(|(k, _)| pos(k)))
    }

    /// The shown messages `from..to` of `t` (`order`) laid out `width` wide (the pane's inner width), `height` high:
    /// the notes on top (from the first message), the "— new —" line above `first_new` (or the note on top,
    /// `above`), the gutter, where each message, link and pill is.
    #[allow(clippy::too_many_arguments)]
    fn lay_out(&self, here: &Here, t: &Timeline, order: &[&str], from: usize, to: usize, width: u16, height: usize, thumb_size: ThumbSize, avatars: Avatars, first_new: Option<&str>, above: bool) -> PaneLayout {
        let ws = here.ws;
        let here = &Here { fold: super::applink::Fold { limit: ws.settings.messages.collapse_lines as usize, expanded: Some(&self.expanded), ..here.fold }, ..*here };
        let text_width = width.saturating_sub(1 + GUTTER) as usize;
        let (mut lines, mut owners, mut slots) = build_lines_range(here, t, from, to, text_width, self.thread, thumb_size, avatars, first_new);
        let mut new_line = None;
        if !self.thread && from == 0 {
            let note = if t.loading && t.loaded {
                Some(super::i18n::tr(LOADING_OLDER))
            } else if t.loaded && !t.has_more && !t.messages.is_empty() {
                Some(super::i18n::tr(BEGINNING))
            } else if above {
                // (The jump to the unread part goes here.)
                new_line = Some(0);
                Some(super::i18n::tr(MORE_NEW_ABOVE))
            } else {
                None
            };
            if let Some(note) = note {
                lines.insert(0, Line::styled(note.into_owned(), Style::default().fg(super::theme::p().dim)));
                owners.insert(0, None);
                for slot in &mut slots {
                    slot.line += 1;
                }
            }
        }
        if let Some(first) = first_new {
            if let Some(at) = owners.iter().position(|o| o.as_deref() == Some(first)) {
                new_line = Some(at);
                lines.insert(at, new_rule(text_width));
                owners.insert(at, None);
                for slot in slots.iter_mut().filter(|s| s.line >= at) {
                    slot.line += 1;
                }
            }
        }
        // (The messages built only: a long history costs no more per build than a short one.)
        let built: Vec<&Message> = shown_messages(t, self.thread).skip(from).take(to.saturating_sub(from)).collect();
        let own: std::collections::HashSet<&str> = built.iter().filter(|m| m.user.as_deref() == Some(ws.self_id.as_str()) && !is_system(m)).map(|m| m.ts.as_str()).collect();
        let system: std::collections::HashSet<&str> = built.iter().filter(|m| is_system(m)).map(|m| m.ts.as_str()).collect();
        let authors: HashMap<&str, &str> = built.iter().filter_map(|m| Some((m.ts.as_str(), m.user.as_deref()?))).collect();
        add_gutter(&mut lines, &owners, &own, &system, &authors);
        let mut items: Vec<(String, Range<usize>)> = Vec::new();
        for (n, owner) in owners.iter().enumerate() {
            let Some(ts) = owner else { continue };
            match items.last_mut() {
                Some((k, span)) if k == ts && span.end == n => span.end = n + 1,
                _ => items.push((ts.clone(), n..n + 1)),
            }
        }
        let index = items.iter().enumerate().map(|(i, (k, _))| (k.clone(), i)).collect();
        let links = link_spots(here, &built, &lines, &owners);
        let pills = pill_spots(ws, &built, &lines, &owners);
        let older = !self.thread && t.has_more;
        PaneLayout { lines, owners, slots, links, pills, items, index, from, to, count: order.len(), older, new_line, held: false, nothing_new: false, width, height, limit: ws.settings.messages.collapse_lines }
    }

    /// Take up the lines built for this draw: a change in what is laid out goes to the view first (`rewrap`: another
    /// width or height), then the intents pending, but those that wait for what they go to (a message not loaded, the
    /// jump before its line); one that waited goes once this has what it waits for.
    fn take_up(&mut self, fresh: PaneLayout) {
        match &self.layout {
            Some(old) if (old.width, old.height) != (fresh.width, fresh.height) => self.view.push(Intent::Relayout { rewrap: true }),
            Some(old) if old.same(&fresh) => {}
            _ => self.view.push(Intent::Relayout { rewrap: false }),
        }
        // The setting for the cut changed (F6): the messages on the view change height, the view keeps its place.
        if self.layout.as_ref().is_some_and(|o| o.limit != fresh.limit && !o.items.is_empty() && !fresh.items.is_empty()) {
            let mut shown: Vec<String> = self.rows.iter().flatten().cloned().collect();
            shown.dedup();
            self.view.push(Intent::Relayout { rewrap: false });
            for ts in shown {
                self.view.push(Intent::Resized(ts));
            }
        }
        let jump_ready = fresh.new_line.is_some() && !fresh.held;
        for intent in std::mem::take(&mut self.pending) {
            match intent {
                Intent::Reveal(ref k, _) if fresh.span(k).is_none() => self.waiting = Some(intent),
                Intent::JumpNew if !jump_ready => {
                    if !fresh.nothing_new {
                        self.waiting = Some(intent);
                    }
                }
                intent => self.view.push(intent),
            }
        }
        match self.waiting.take() {
            Some(Intent::Reveal(k, edge)) if fresh.span(&k).is_some() => self.view.push(Intent::Reveal(k, edge)),
            Some(Intent::JumpNew) if jump_ready => self.view.push(Intent::JumpNew),
            Some(Intent::JumpNew) if fresh.nothing_new => {}
            waiting => self.waiting = waiting,
        }
        self.layout = Some(fresh);
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, here: &Here, title: &str, timeline: Option<&Timeline>, focused: bool, media: &Media) {
        let ws = here.ws;
        let frame = self.frame_at.take();
        let now = frame.unwrap_or_else(|| self.clock_now());
        self.area = area;
        self.links.clear();
        self.pills.clear();
        let title = if title.is_empty() { String::new() } else { format!(" {title} ") };
        let border = if focused { Style::default().fg(super::theme::p().accent) } else { Style::default().fg(super::theme::p().dim) };
        let block = Block::default().borders(Borders::ALL).border_style(border).title(title);
        let inner = block.inner(area);
        let height = inner.height as usize;
        let thumb_size = |file: &File, max_cols: u16| media.thumb_size(file, max_cols).filter(|_| ws.settings.messages.inline_images);
        let avatars = if !ws.settings.messages.avatars {
            Avatars::Off
        } else if media.avatars {
            Avatars::Pictures
        } else {
            Avatars::Initials
        };
        // A glide's frame draws what was built again; any other draw builds afresh (what it shows may have changed).
        let reuse = frame.is_some() && self.pending.is_empty() && self.layout.as_ref().is_some_and(|l| (l.width, l.height) == (inner.width, height));
        if !reuse {
            #[cfg(test)]
            {
                self.builds += 1;
            }
            let fresh = self.build(here, timeline, inner.width, height, &thumb_size, avatars);
            self.take_up(fresh);
        }
        let Some(l) = self.layout.as_ref() else { return };
        self.view.resolve(l, now, ws.settings.messages.smooth_scrolling);
        self.older = l.from == 0 && l.older && self.view.wants_more() == Some(Edge::Top);
        let total = l.lines.len();
        let start = self.view.frame(l, now).min(total);
        let end = (start + height).min(total);
        let mut visible: Vec<Line> = l.lines[start..end].to_vec();
        let mut rows: Vec<Option<String>> = l.owners[start..end].to_vec();
        let pal = super::theme::p();
        let selected = self.view.focus().filter(|_| focused);
        if let Some(sel) = selected {
            for (line, owner) in visible.iter_mut().zip(&rows) {
                if owner.as_ref() == Some(sel) {
                    *line = super::theme::on_selection_in(std::mem::take(line), &pal);
                }
            }
        }
        if let Some(ts) = &self.editing {
            // (Tagged on its first line, when that is on screen.)
            if l.span(ts).is_some_and(|s| s.start >= start) {
                mark_editing(&mut visible, &rows, ts, &pal);
            } else {
                for (line, _) in visible.iter_mut().zip(&rows).filter(|(_, o)| o.as_ref() == Some(ts)) {
                    *line = super::theme::on_selection_in(std::mem::take(line), &pal);
                }
            }
        }
        self.top = l.from == 0 && start == 0;
        // Anchor short timelines to the bottom like a chat.
        let pad = height.saturating_sub(visible.len());
        if pad > 0 {
            let mut padded = vec![Line::raw(""); pad];
            padded.append(&mut visible);
            visible = padded;
            let mut prow = vec![None; pad];
            prow.append(&mut rows);
            rows = prow;
        }
        self.rows = rows;
        // Where we are, counted in messages (only part of a long history is built).
        let mut on_screen: Vec<usize> = self.rows.iter().flatten().filter_map(|ts| l.index.get(ts)).map(|i| l.from + i).collect();
        on_screen.dedup();
        // Reading further up: how many messages are below the view.
        let newer = on_screen.last().map_or(0, |b| l.count - 1 - b);
        let block = match newer {
            0 => block,
            n => block.title_bottom(Line::styled(format!(" ↓ {n} newer "), Style::default().fg(super::theme::p().accent)).right_aligned()),
        };
        // The selected message (and the one being edited) is highlighted from edge to edge, like a
        // list selection; the message under the pointer is shaded the same way.
        let marked = [selected, self.editing.as_ref()];
        let slots: Vec<ImageSlot> = l.slots.iter().filter(|s| s.line + s.size.1 as usize > start && s.line < end).cloned().collect();
        fill_rows(f, inner, &self.rows, &marked, self.hover.as_ref(), &slots, start, pad, media);
        f.render_widget(Paragraph::new(visible).block(block), area);
        // Links the terminal can open on its own click.
        for spot in l.links.iter().filter(|s| (start..end).contains(&s.line)) {
            let y = inner.y + (pad + spot.line - start) as u16;
            let x = inner.x + spot.col;
            let width = spot.width.min(inner.right().saturating_sub(x));
            hyperlink(f.buffer_mut(), x, y, width, &spot.url);
            self.links.push((Rect { x, y, width, height: 1 }, spot.url.clone(), spot.app.clone(), spot.wants_name));
        }
        for spot in l.pills.iter().filter(|s| (start..end).contains(&s.line)) {
            let (x, y) = (inner.x + spot.col, inner.y + (pad + spot.line - start) as u16);
            let width = spot.width.min(inner.right().saturating_sub(x));
            self.pills.push((Rect { x, y, width, height: 1 }, spot.ts.clone(), spot.name.clone()));
        }
        if let (Some(&top), Some(&bottom)) = (on_screen.first(), on_screen.last()) {
            super::scroll::indicator(f, area, top, bottom + 1 - top, l.count, border);
        }
        self.wanted = draw_pictures(f, inner, slots, start, pad, media);
    }
}

/// The "— new —" rule `width` wide, above the first unread message.
/// "──── label ────" across `width` columns (measured as drawn: wide characters count twice).
pub fn labelled_rule(label: &str, width: usize, style: Style) -> Line<'static> {
    let label = format!(" {label} ");
    let side = width.saturating_sub(unicode_width::UnicodeWidthStr::width(label.as_str()));
    Line::styled(format!("{}{label}{}", "─".repeat(side / 2), "─".repeat(side - side / 2)), style)
}

pub fn new_rule(width: usize) -> Line<'static> {
    labelled_rule("new", width, Style::default().fg(super::theme::p().danger))
}

/// Fill the rows of a message list drawn in `inner` (`rows`: the message owning each row) from edge to edge: those of
/// a `marked` message (the selection, the one being edited) in the selection colour, those of `hover`'s in the hover
/// shade (the selection wins); the text's own backgrounds draw over them. A picture over such a row keeps the pane's
/// background behind it (seen through its transparent parts). `slots` are placed as in [`draw_pictures`].
#[allow(clippy::too_many_arguments)]
pub fn fill_rows<T: PartialEq>(f: &mut Frame, inner: Rect, rows: &[Option<T>], marked: &[Option<&T>], hover: Option<&T>, slots: &[ImageSlot], start: usize, pad: usize, media: &Media) {
    let highlight = Style::default().bg(super::theme::p().selection);
    let shade = Style::default().bg(super::theme::p().hover);
    let is_marked = |owner: &Option<T>| owner.as_ref().is_some_and(|o| marked.contains(&Some(o)));
    let is_hovered = |owner: &Option<T>| owner.is_some() && owner.as_ref() == hover;
    for (n, owner) in rows.iter().enumerate() {
        if is_marked(owner) {
            f.buffer_mut().set_style(Rect { y: inner.y + n as u16, height: 1, ..inner }, highlight);
        } else if is_hovered(owner) {
            f.buffer_mut().set_style(Rect { y: inner.y + n as u16, height: 1, ..inner }, shade);
        }
    }
    let height = inner.height as isize;
    for slot in slots.iter().filter(|s| matches!(media.thumbs.get(&s.file.id), Some(Thumb::Ready(_)))) {
        let top = slot.line as isize - start as isize + pad as isize;
        let (from, to) = (top.max(0), (top + slot.size.1 as isize).min(height));
        if from >= to || !rows.get(from as usize).is_some_and(|o| is_marked(o) || is_hovered(o)) {
            continue;
        }
        let x = inner.x + GUTTER + slot.col;
        let width = slot.size.0.min(inner.right().saturating_sub(x));
        f.buffer_mut().set_style(Rect { x, y: inner.y + from as u16, width, height: (to - from) as u16 }, Style::default().bg(ratatui::style::Color::Reset));
    }
}

/// Draw the pictures of a message list drawn in `inner` from line `start` of its lines (after `pad` blank rows) over
/// their reserved rows, past the gutter, sliced when partly scrolled out; returns those not loaded yet (to ask for).
pub fn draw_pictures(f: &mut Frame, inner: Rect, slots: Vec<ImageSlot>, start: usize, pad: usize, media: &Media) -> Vec<(File, (u16, u16))> {
    let height = inner.height as isize;
    let mut wanted = Vec::new();
    for slot in slots {
        let top = slot.line as isize - start as isize + pad as isize;
        if top + slot.size.1 as isize <= 0 || top >= height {
            continue;
        }
        match media.thumbs.get(&slot.file.id) {
            Some(Thumb::Ready(proto)) => {
                let position = SignedPosition { x: slot.col as i16, y: top as i16 };
                let beside = Rect { x: inner.x + GUTTER, width: inner.width.saturating_sub(GUTTER), ..inner };
                f.render_widget(SlicedImage::new(proto, position), beside);
            }
            // Say why instead of leaving the rows blank (not for profile pictures).
            Some(Thumb::Failed(reason)) if !slot.file.id.starts_with(super::media::AVATAR_PREFIX) && !slot.file.id.starts_with(super::media::EMOJI_PREFIX) => {
                let x = inner.x + GUTTER + slot.col;
                let row = Rect { x, y: inner.y + top.max(0) as u16, width: inner.right().saturating_sub(x), height: 1 };
                f.render_widget(Paragraph::new(failed_thumb(reason)).style(Style::default().fg(super::theme::p().dim)), row);
            }
            Some(_) => {}
            None => wanted.push((slot.file, slot.size)),
        }
    }
    wanted
}

/// Lines of a snippet shown under its file line.
const SNIPPET_PREVIEW: usize = 5;

/// The open key as the snippet preview names it (`␣o`; empty: not set yet).
static OPEN_KEY: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// The key that opens a message's things, for "+N more lines · ␣o to view".
pub fn set_open_key(key: String) {
    *OPEN_KEY.write().unwrap_or_else(|e| e.into_inner()) = key;
    looks_changed();
}

/// Whether what was searched for (`query`: its words, not the `in:`-like modifiers) is in the text of `m` only below
/// the cut: some word is in the message drawn whole, none in the rows it keeps when cut. `pane_width`: the pane's
/// whole width (as the pane lays out: borders, gutter and the large avatars' indent come off it).
pub fn match_under_cut(here: &Here, m: &Message, pane_width: u16, query: &str) -> bool {
    let limit = here.ws.settings.messages.collapse_lines as usize;
    let words: Vec<String> = query.split_whitespace().filter(|w| !w.contains(':')).map(|w| w.trim_matches('"').to_lowercase()).filter(|w| !w.is_empty()).collect();
    if limit == 0 || words.is_empty() {
        return false;
    }
    let settings = &here.ws.settings.messages;
    let indent = if settings.avatars && settings.large_avatars { super::media::AVATAR_SIZE_LARGE.0 as usize + 1 } else { 0 };
    let width = (pane_width.saturating_sub(2 + 1 + GUTTER) as usize).saturating_sub(indent);
    let rows = |fold: super::applink::Fold| message_body(&Here { fold, ..*here }, m, width, true, &|_, _| None).0.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().to_lowercase()).collect::<Vec<_>>();
    let (cut, whole) = (rows(super::applink::Fold { limit, ..Default::default() }), rows(Default::default()));
    // The cut rows are the first of the whole ones; then comes the note (which is no text of the message).
    let Some(kept) = cut.iter().zip(&whole).position(|(c, w)| c != w) else { return false };
    // (The cut has the note and so one row more than the text rows it keeps are fewer than the whole's.)
    let hidden = whole.len() + 1 - cut.len();
    let has = |rows: &[String]| rows.iter().any(|r| words.iter().any(|w| r.contains(w.as_str())));
    !has(&cut[..kept]) && has(&whole[kept..kept + hidden])
}

/// The most lines of an expanded snippet shown in place (the viewer shows the rest).
const SNIPPET_EXPANDED: usize = 500;

/// "+N more lines · ␣o to view" under a snippet's lines, italic in the accent colour, clipped.
fn more_lines_note(more: u64, open_key: &str, width: usize) -> Line<'static> {
    let view = if open_key.is_empty() { String::new() } else { format!(" · {open_key} to view") };
    let note = Span::styled(format!("+{more} more line{}{view}", if more == 1 { "" } else { "s" }), note_style());
    Line::from(super::highlight::clip_spans(vec![note], width.saturating_sub(2)))
}

/// An expanded snippet: its text up to [`SNIPPET_EXPANDED`] lines in a code box (clipped, not wrapped), as the
/// preview, then what is left of it for the viewer; a row for the time the text comes, or for why it did not.
fn snippet_expanded(file: &File, text: Option<&Result<String, String>>, width: usize, open_key: &str, hint: bool) -> Vec<Line<'static>> {
    let dim = Style::default().fg(super::theme::p().dim);
    // The row for the wait (or the failure) fills the rows the preview had: the message does not shrink under a view that
    // follows the newest, so what you read stays on its rows until the text comes.
    let hint_row = || collapse_hint(&expand_key(), Some(open_key), width.saturating_sub(2)).filter(|_| hint);
    let held = |row: Line<'static>| {
        let mut rows = vec![row];
        rows.resize(snippet_preview(file, width, open_key).len().max(1), Line::raw(""));
        rows.extend(hint_row());
        text::shaded(rows, width)
    };
    let text = match text {
        None => return held(Line::styled(super::i18n::tr(SNIPPET_LOADING).into_owned(), dim)),
        Some(Err(e)) => {
            let name = if file.title.is_empty() { &file.name } else { &file.title };
            let row = super::i18n::tr(SNIPPET_FAILED).replace("{name}", name).replace("{error}", e);
            return held(Line::from(super::highlight::clip_spans(vec![Span::styled(row, dim)], width.saturating_sub(2))));
        }
        Some(Ok(text)) => text,
    };
    let total = text.lines().count();
    // (Only what is shown is highlighted.)
    let shown: String = text.lines().take(SNIPPET_EXPANDED).collect::<Vec<_>>().join("\n");
    let mut out: Vec<Line<'static>> = super::highlight::expanded(file, &shown, Style::default().fg(super::theme::p().code_fg))
        .into_iter()
        .map(|spans| Line::from(super::highlight::clip_spans(spans, width.saturating_sub(2))))
        .collect();
    if total > SNIPPET_EXPANDED {
        out.push(more_lines_note((total - SNIPPET_EXPANDED) as u64, open_key, width));
    }
    out.extend(hint_row());
    text::shaded(out, width)
}

/// A snippet's first lines in a code box (clipped, not wrapped), then how many are left.
fn snippet_preview(file: &File, width: usize, open_key: &str) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = super::highlight::preview(file, Style::default().fg(super::theme::p().code_fg))
        .into_iter()
        .take(SNIPPET_PREVIEW)
        .map(|spans| Line::from(super::highlight::clip_spans(spans, width.saturating_sub(2))))
        .collect();
    let shown = out.len() as u64;
    // Slack's own count first: `lines` includes a trailing newline as a line.
    let more = file.lines_more.or(file.lines.map(|n| n.saturating_sub(shown))).unwrap_or(0);
    if more > 0 {
        out.push(more_lines_note(more, open_key, width));
    }
    text::shaded(out, width)
}

/// Highlight the lines of message `ts` and tag its first line "✎ editing".
fn mark_editing(lines: &mut [Line<'static>], owners: &[Option<String>], ts: &str, pal: &super::theme::Palette) {
    let mut first = true;
    for (line, owner) in lines.iter_mut().zip(owners) {
        if owner.as_deref() == Some(ts) {
            *line = super::theme::on_selection_in(std::mem::take(line), pal);
            if first {
                line.spans.push(Span::styled("  ✎ editing", Style::default().fg(pal.accent).add_modifier(Modifier::ITALIC)));
                first = false;
            }
        }
    }
}

/// Prefix every line with the gutter: a bar down each message, heavier where it starts — yours (`own`, `▌` then `▎`)
/// in the theme's own colour, others' (`▎` then `▏`) thinner and dim in their name's colour (`authors`: message →
/// user), so yours stand out; system messages get none.
pub fn add_gutter(lines: &mut [Line<'static>], owners: &[Option<String>], own: &std::collections::HashSet<&str>, system: &std::collections::HashSet<&str>, authors: &std::collections::HashMap<&str, &str>) {
    let mut previous: Option<&str> = None;
    for (line, owner) in lines.iter_mut().zip(owners.iter().chain(std::iter::repeat(&None))) {
        let owner = owner.as_deref();
        let first = owner.is_some() && owner != previous;
        previous = owner;
        let gutter = match owner {
            None => Span::raw("  "),
            Some(ts) if system.contains(ts) => Span::raw("  "),
            Some(ts) if own.contains(ts) => Span::styled(if first { "▌ " } else { "▎ " }, Style::default().fg(super::theme::p().own)),
            Some(ts) => Span::styled(if first { "▎ " } else { "▏ " }, Style::default().fg(authors.get(ts).map_or(super::theme::p().dim, |u| text::user_color(u))).add_modifier(Modifier::DIM)),
        };
        line.spans.insert(0, gutter);
    }
}

/// Slack timestamp `a` is later than `b` (compared exactly: seconds, then the fraction).
fn ts_after(a: &str, b: &str) -> bool {
    let key = |ts: &str| {
        let (s, frac) = ts.split_once('.').unwrap_or((ts, ""));
        (s.parse::<u64>().unwrap_or(0), format!("{frac:0<6}"))
    };
    key(a) > key(b)
}

pub fn day_label(ws: &Workspace, ts: f64) -> String {
    super::clock::at(ts as i64).map(|d| d.format(&ws.settings.region.date_format).to_string()).unwrap_or_default()
}

fn time_label(ws: &Workspace, ts: f64) -> String {
    super::clock::at(ts as i64).map(|d| d.format(ws.settings.time_format()).to_string()).unwrap_or_default()
}

fn same_day(a: f64, b: f64) -> bool {
    let d = |t: f64| super::clock::at(t as i64).map(|d| d.date_naive());
    d(a) == d(b)
}

/// System messages (joins, topic changes, archiving) rendered as one dim line; they cannot
/// be edited or deleted.
pub fn is_system(m: &Message) -> bool {
    matches!(
        m.subtype.as_deref(),
        Some(
            "channel_join"
                | "channel_leave"
                | "channel_topic"
                | "channel_purpose"
                | "channel_name"
                | "channel_archive"
                | "channel_unarchive"
                | "group_join"
                | "group_leave"
                | "group_topic"
                | "group_purpose"
                | "group_name"
                | "group_archive"
                | "group_unarchive"
                | "pinned_item"
        )
    )
}

/// Messages shown in the pane, oldest first (selection order): top-level ones, or in
/// `thread` mode all of them (parent first).
pub fn shown_messages(t: &Timeline, thread: bool) -> impl Iterator<Item = &Message> {
    t.messages.iter().filter(move |m| !m.hidden && (thread || !m.is_reply() || m.subtype.as_deref() == Some("thread_broadcast")))
}

/// Render every message in the timeline, oldest first.
#[cfg(test)]
pub fn build_lines(ws: &Workspace, t: &Timeline, width: usize) -> Vec<Line<'static>> {
    build_lines_owned(ws, t, width, false, &|_, _| None, Avatars::Off).0
}

/// Lines plus the ts of the message each line belongs to.
/// An attachment's own colour (bots mark success, warnings and failures with it): `#2eb886`,
/// `2eb886`, or Slack's names `good`, `warning`, `danger`.
fn attachment_color(att: &serde_json::Value) -> Option<ratatui::style::Color> {
    let c = att["color"].as_str()?.trim();
    let hex = match c {
        "good" => "2eb886",
        "warning" => "daa038",
        "danger" => "a30200",
        _ => c.trim_start_matches('#'),
    };
    let v = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6)?;
    Some(ratatui::style::Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// A reaction as a pill: " 👍 2 " on a shaded background, yours highlighted; the spaces
/// inside do not break, so a pill never wraps apart. Themes without a code background (the
/// terminal's own colours) keep "[👍 2]".
pub fn reaction_pill(emoji: &str, count: u64, mine: bool) -> Span<'static> {
    let p = super::theme::p();
    if p.code_bg == ratatui::style::Color::Reset {
        let style = if mine { Style::default().fg(p.mention).add_modifier(Modifier::BOLD) } else { Style::default() };
        return Span::styled(format!("[{emoji}\u{a0}{count}]"), style);
    }
    let style = if mine { Style::default().bg(p.selection).fg(p.mention).add_modifier(Modifier::BOLD) } else { Style::default().bg(p.code_bg) };
    Span::styled(format!("\u{a0}{emoji}\u{a0}{count}\u{a0}"), style)
}

/// A piece of a link in built message lines: `width` cells at `col` of `line`; `app`: where it goes in ttyak, for a
/// link into the profile's workspaces.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkSpot {
    pub line: usize,
    pub col: u16,
    pub width: u16,
    pub url: String,
    pub app: Option<AppLink>,
    /// What it is shown as is worth asking Slack for.
    pub wants_name: bool,
}

/// The canvas `id` of a message's text (of `m`'s own files, when it is one): as a file to show by a row.
fn canvas_file(here: &Here, m: &Message, id: &str) -> File {
    let own = m.files.iter().find(|f| f.is_canvas() && f.id == id).cloned();
    own.unwrap_or_else(|| File { id: id.to_string(), title: super::applink::canvas_title(here, id).unwrap_or_default(), mode: "quip".into(), ..Default::default() })
}

/// The row of a canvas attached to a message, or of one whose link is cut off (its name is clicked as a link; `Canvas`
/// alone until it is known), with the link it is, from the row's start.
fn canvas_row(here: &Here, file: &File) -> (Line<'static>, LinkSpot) {
    let title = format::printable(if file.title.is_empty() { &file.name } else { &file.title });
    let word = super::i18n::tr(text::CANVAS);
    let (title, kind) = if title.trim().is_empty() { (word.into_owned(), "  ".to_string()) } else { (title, format!("  {word}")) };
    let p = super::theme::p();
    let line = Line::from(vec![
        Span::raw("📋 "),
        Span::styled(title, Style::default().fg(p.link).add_modifier(Modifier::UNDERLINED)),
        Span::styled(kind, Style::default().fg(p.dim)),
    ]);
    let width = (line.spans[0].width() + line.spans[1].width()) as u16;
    let url = super::applink::canvas_address(here, &file.id, file.permalink.as_deref().unwrap_or_default());
    (line, LinkSpot { line: 0, col: 0, width, url, app: super::applink::canvas_link(here, &file.id), wants_name: false })
}

/// Where `links` ((address, the text shown, where it goes in ttyak) each, in the order drawn) are in the `lines` drawn
/// (by number) with them: the underlined pieces in a link colour (a wrapped link is several).
pub fn link_pieces<'a>(links: Vec<(String, String, Option<AppLink>)>, lines: impl IntoIterator<Item = (usize, &'a Line<'a>)>) -> Vec<LinkSpot> {
    let link_fg = [Some(super::theme::p().link), Some(super::theme::p().app_link)];
    let letters = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
    // (One that shows nothing is not drawn, or as spaces: the next one is not taken for it.)
    let mut links = links.into_iter().map(|(url, shown, app)| (url, app, letters(&shown))).filter(|l| l.2 > 0).peekable();
    let mut out = Vec::new();
    for (line, l) in lines {
        let mut col = 0u16;
        for span in &l.spans {
            let width = unicode_width::UnicodeWidthStr::width(span.content.as_ref()) as u16;
            if link_fg.contains(&span.style.fg) && span.style.add_modifier.contains(Modifier::UNDERLINED) && letters(&span.content) > 0 {
                let Some((url, app, left)) = links.peek_mut() else { return out };
                out.push(LinkSpot { line, col, width, url: url.clone(), app: app.clone(), wants_name: false });
                *left = left.saturating_sub(letters(&span.content));
                if *left == 0 {
                    links.next();
                }
            }
            col += width;
        }
    }
    out
}

/// Where the links of the messages in `lines` (`owners`: whose each line is) are: the
/// underlined link pieces of each message (in the link colour, or the app-link colour for links into the profile's
/// workspaces), matched in order to the links its text and its attachments' text hold (a wrapped link is several
/// pieces).
pub fn link_spots<M: std::borrow::Borrow<Message>>(here: &Here, messages: &[M], lines: &[Line], owners: &[Option<String>]) -> Vec<LinkSpot> {
    let mut out = Vec::new();
    let mut n = 0;
    while n < lines.len() {
        let Some(ts) = owners[n].as_deref() else {
            n += 1;
            continue;
        };
        let end = owners[n..].iter().position(|o| o.as_deref() != Some(ts)).map_or(lines.len(), |k| n + k);
        if let Some(m) = messages.iter().map(|m| m.borrow()).find(|m| m.ts == ts) {
            let here = here.of(m);
            let blocks = format::message_blocks(&m.text, &m.blocks);
            let mut links = text::links_shown(&here, &blocks);
            for att in &m.attachments {
                if let Some(detail) = att["text"].as_str().filter(|d| !d.is_empty()) {
                    links.extend(text::links_shown(&here, &format::from_mrkdwn(detail)));
                }
            }
            let wants = |app: &Option<AppLink>| app.as_ref().is_some_and(|a| super::applink::wants_name(a, &here));
            // Its canvases' rows first, by what they say: with the text cut above them, a hidden link must not be taken for
            // one. (In the order drawn: those only in the text, then the files.)
            let only_text = text::canvases_shown(&here, &blocks, true).into_iter().filter(|id| !m.files.iter().any(|f| f.is_canvas() && f.id == *id));
            let mut rows: Vec<(Line, LinkSpot)> = only_text.map(|id| canvas_row(&here, &canvas_file(&here, m, &id))).collect();
            rows.extend(m.files.iter().filter(|f| f.is_canvas()).map(|f| canvas_row(&here, f)));
            let (files, text): (Vec<_>, Vec<_>) = lines[n..end].iter().enumerate().partition(|(_, l)| rows.iter().any(|(row, _)| l.spans.ends_with(&row.spans)));
            let first = out.len();
            for mut spot in link_pieces(links, text) {
                (spot.line, spot.wants_name) = (spot.line + n, wants(&spot.app));
                out.push(spot);
            }
            // (Of two that say the same, one whose link shows has no row.)
            rows.sort_by_key(|(_, row)| out[first..].iter().any(|s| s.url == row.url || (s.app.is_some() && s.app == row.app)));
            for (k, line) in files {
                if let Some(at) = rows.iter().position(|(row, _)| line.spans.ends_with(&row.spans)) {
                    let (row, spot) = rows.remove(at);
                    let before = line.width().saturating_sub(row.width()) as u16;
                    out.push(LinkSpot { line: n + k, col: before, wants_name: wants(&spot.app), ..spot });
                }
            }
        }
        n = end;
    }
    out
}

/// A reaction pill in built message lines: `width` cells at `col` of `line`, reaction `name` on message `ts`.
#[derive(Debug, Clone, PartialEq)]
pub struct PillSpot {
    pub line: usize,
    pub col: u16,
    pub width: u16,
    pub ts: String,
    pub name: String,
}

/// A span drawn by [`reaction_pill`]: " 👍 2 " (or "[👍 2]"; a picture's cells blank): the emoji as shown and the
/// count after the last unbreakable space.
fn pill_parts<'a>(span: &'a Span) -> Option<(&'a str, u64)> {
    let c = span.content.as_ref();
    let inner = c.strip_prefix('\u{a0}').and_then(|c| c.strip_suffix('\u{a0}')).or_else(|| c.strip_prefix('[').and_then(|c| c.strip_suffix(']')))?;
    let (emoji, count) = inner.rsplit_once('\u{a0}')?;
    (!emoji.is_empty()).then(|| Some((emoji, count.parse().ok()?))).flatten()
}

/// The count of a span drawn by [`reaction_pill`] (none: no pill).
pub fn pill_count(span: &Span) -> Option<u64> {
    pill_parts(span).map(|(_, n)| n)
}

/// Whether `span` is the pill of reaction `name` (its emoji as shown; `count` too, when given).
pub fn pill_of(ws: &Workspace, span: &Span, name: &str, count: Option<u64>) -> bool {
    pill_parts(span).is_some_and(|(emoji, n)| emoji == text::emoji_shown(ws, name) && count.is_none_or(|c| c == n))
}

/// Where the reaction pills of the messages in `lines` (`owners`: whose each line is) are: the rows of each message
/// made of pills alone (and the spaces between them, the gutter), matched in order to its reactions, each pill
/// showing its reaction's emoji and count. A row with a pill cut in two (a pane narrower than it), or a pill that is
/// not the next reaction's, ends the message's pills: no pill ever stands for another reaction.
pub fn pill_spots<M: std::borrow::Borrow<Message>>(ws: &Workspace, messages: &[M], lines: &[Line], owners: &[Option<String>]) -> Vec<PillSpot> {
    let blank = |s: &Span| s.content.chars().all(|c| c.is_whitespace() || matches!(c, '▌' | '▎' | '▏'));
    let mut out = Vec::new();
    let mut n = 0;
    while n < lines.len() {
        let Some(ts) = owners[n].as_deref() else {
            n += 1;
            continue;
        };
        let end = owners[n..].iter().position(|o| o.as_deref() != Some(ts)).map_or(lines.len(), |k| n + k);
        let reactions = lines[n..end].iter().any(|l| l.spans.iter().any(|s| pill_count(s).is_some())).then(|| messages.iter().map(|m| m.borrow()).find(|m| m.ts == ts)).flatten().map(|m| m.reactions.as_slice()).unwrap_or_default();
        let mut next = reactions.iter();
        'lines: for (k, line) in lines[n..end].iter().enumerate() {
            if !line.spans.iter().all(|s| pill_count(s).is_some() || blank(s)) {
                // Text before the pills; else a pill cut in two.
                if out.last().is_some_and(|p: &PillSpot| p.ts == ts) || line.spans.iter().any(|s| pill_count(s).is_some() || s.content.starts_with('\u{a0}')) {
                    break;
                }
                continue;
            }
            let mut col = 0u16;
            for span in &line.spans {
                let width = unicode_width::UnicodeWidthStr::width(span.content.as_ref()) as u16;
                if pill_count(span).is_some() {
                    match next.next() {
                        Some(r) if pill_of(ws, span, &r.name, Some(r.count)) => out.push(PillSpot { line: n + k, col, width, ts: ts.to_string(), name: r.name.clone() }),
                        _ => break 'lines,
                    }
                }
                col += width;
            }
        }
        n = end;
    }
    out
}

/// Make `width` cells at (`x`, `y`) a hyperlink to `url` (OSC 8, which terminals that know it
/// open on their own click — kitty: Ctrl+Shift+click); each cell carries the codes and keeps
/// its width. Only web and mail links without control characters.
pub fn hyperlink(buf: &mut ratatui::buffer::Buffer, x: u16, y: u16, width: u16, url: &str) {
    if !super::open::openable(url) || url.chars().any(char::is_control) {
        return;
    }
    let mut cx = x;
    while cx < x + width {
        let Some(cell) = buf.cell_mut((cx, y)) else { return };
        let symbol = cell.symbol().to_string();
        let w = unicode_width::UnicodeWidthStr::width(symbol.as_str()).max(1) as u16;
        if !symbol.contains('\x1b') {
            cell.set_symbol(&format!("\x1b]8;;{url}\x1b\\{symbol}\x1b]8;;\x1b\\"));
            cell.diff_option = ratatui::buffer::CellDiffOption::ForcedWidth(std::num::NonZeroU16::new(w).unwrap_or(std::num::NonZeroU16::MIN));
        }
        cx += w;
    }
}

/// What stands in the rows of a picture that could not be loaded.
fn failed_thumb(reason: &str) -> String {
    format!("⚠ preview unavailable: {reason}")
}

#[cfg(test)]
pub fn build_lines_owned(ws: &Workspace, t: &Timeline, width: usize, thread: bool, thumb_size: ThumbSize, avatars: Avatars) -> (Vec<Line<'static>>, Vec<Option<String>>, Vec<ImageSlot>) {
    build_lines_from(ws, t, 0, width, thread, thumb_size, avatars)
}

/// [`build_lines_owned`] from the `from`-th shown message on: the same lines as the end of the
/// whole build (grouping and day separators carry on from the message before it).
#[cfg(test)]
pub fn build_lines_from(ws: &Workspace, t: &Timeline, from: usize, width: usize, thread: bool, thumb_size: ThumbSize, avatars: Avatars) -> (Vec<Line<'static>>, Vec<Option<String>>, Vec<ImageSlot>) {
    build_lines_range(&Here::alone(ws), t, from, usize::MAX, width, thread, thumb_size, avatars, None)
}

/// [`build_lines_from`] up to (not including) the `to`-th shown message.
#[allow(clippy::too_many_arguments)]
/// `break_before`: a message that starts an author group of its own (with its header), as the
/// first one under the "— new —" line does.
pub fn build_lines_range(here: &Here, t: &Timeline, from: usize, to: usize, width: usize, thread: bool, thumb_size: ThumbSize, avatars: Avatars, break_before: Option<&str>) -> (Vec<Line<'static>>, Vec<Option<String>>, Vec<ImageSlot>) {
    let shown: Vec<&Message> = shown_messages(t, thread).collect();
    // A thread's "N replies" rule under its parent.
    let replies = thread.then(|| {
        let replies = t.messages.len().saturating_sub(1);
        let label = format!(" {replies} {} ", if replies == 1 { "reply" } else { "replies" });
        Line::styled(format!("{label}{}", "─".repeat(width.saturating_sub(label.chars().count()))), Style::default().fg(super::theme::p().dim))
    });
    build_shown(here, &shown, from, to, width, thread, replies, thumb_size, avatars, break_before)
}

/// [`build_lines_range`] of the messages `shown` (oldest first), as a conversation shows them; with `thread`, the
/// first is a thread's parent: no day separator above it, no reply summaries, and `under_parent` (the thread pane's
/// "N replies", the Threads feed's "N more replies") below it, which starts a new author group.
#[allow(clippy::too_many_arguments)]
pub fn build_shown(here: &Here, shown: &[&Message], from: usize, to: usize, width: usize, thread: bool, under_parent: Option<Line<'static>>, thumb_size: ThumbSize, avatars: Avatars, break_before: Option<&str>) -> (Vec<Line<'static>>, Vec<Option<String>>, Vec<ImageSlot>) {
    let ws = here.ws;
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut owners: Vec<Option<String>> = Vec::new();
    let mut slots: Vec<ImageSlot> = Vec::new();
    let before = from.checked_sub(1).and_then(|i| shown.get(i).copied());
    // What the whole build would carry over: a system message ends a group.
    let mut prev: Option<&Message> = before.filter(|p| !is_system(p));
    let mut last_day: Option<f64> = before.map(|p| p.time());
    // Statuses are checked against the clock on every build (an expired one is gone).
    let now = chrono::Utc::now().timestamp();
    for (n, &m) in shown.iter().enumerate().skip(from).take(to.saturating_sub(from)) {
        let ts = m.time();
        owners.resize(out.len(), None);
        if let Some(line) = under_parent.as_ref().filter(|_| thread && n == 1) {
            out.push(line.clone());
            owners.resize(out.len(), None);
            prev = None;
        }
        // A day separator where the day changes; in a thread not above the parent.
        if last_day.is_none_or(|d| !same_day(d, ts)) && !(thread && n == 0) {
            last_day = Some(ts);
            out.push(labelled_rule(&day_label(ws, ts), width, Style::default().fg(super::theme::p().dim)));
            owners.resize(out.len(), None);
            prev = None;
        }
        last_day.get_or_insert(ts);
        if is_system(m) {
            let body = format::plain_text(&format::message_blocks(&m.text, &m.blocks), &|i| text::inline_plain(ws, i));
            out.push(Line::styled(format!("{}  {}", time_label(ws, ts), body), Style::default().fg(super::theme::p().dim).add_modifier(Modifier::ITALIC)));
            owners.resize(out.len(), Some(m.ts.clone()));
            prev = None;
            continue;
        }
        let grouped = prev.is_some_and(|p| p.user == m.user && p.bot_id == m.bot_id && ts - p.time() < GROUP_WINDOW && !is_system(p)) && break_before != Some(m.ts.as_str()) && !m.is_ephemeral;
        // Two-row avatars stand beside the name and the first line; all text is indented past them.
        let large = avatars != Avatars::Off && ws.settings.messages.large_avatars;
        let indent = if large { super::media::AVATAR_SIZE_LARGE.0 as usize + 1 } else { 0 };
        // The colour of the initials' second row, beside the first line.
        let mut beside = None;
        if !grouped {
            // A blank row between author groups (not in compact mode).
            if prev.is_some() && !ws.settings.appearance.compact {
                out.push(Line::raw(""));
                owners.resize(out.len(), None);
            }
            let color = m.user.as_deref().map(text::user_color).unwrap_or(super::theme::p().dim);
            let mut header = vec![Span::styled(text::without_cells(ws, &ws.author(m)), Style::default().fg(color).add_modifier(Modifier::BOLD))];
            // The person's status emoji (a custom one's picture goes over its cells, below).
            if let Some(status) = m.user.as_deref().and_then(|u| text::status_span(ws, u, now)) {
                header.push(Span::raw(format!(" {status}")));
            }
            header.push(Span::styled(format!("  {}", time_label(ws, ts)), Style::default().fg(super::theme::p().dim)));
            if m.is_ephemeral {
                header.push(Span::styled("  only visible to you", Style::default().fg(super::theme::p().dim).add_modifier(Modifier::ITALIC)));
            }
            if avatars != Avatars::Off {
                // The initials always; a picture, once loaded, is drawn over them.
                let (label, size) = if large { (format!(" {} ", initials(&ws.author(m))), super::media::AVATAR_SIZE_LARGE) } else { (initials(&ws.author(m)), super::media::AVATAR_SIZE) };
                header.insert(0, Span::raw(" "));
                header.insert(0, Span::styled(label, Style::default().bg(color).fg(ratatui::style::Color::Black).add_modifier(Modifier::BOLD)));
                if let Some(file) = super::media::message_avatar(ws, m, large).filter(|_| avatars == Avatars::Pictures) {
                    slots.push(ImageSlot { line: out.len(), col: 0, file, size });
                }
                if large {
                    beside = Some(color);
                }
            }
            let mut header = [Line::from(header)];
            for (_, col, name) in text::emoji_cells(ws, &mut header) {
                if let Some(file) = super::media::emoji_file(ws, &name) {
                    slots.push(ImageSlot { line: out.len(), col, file, size: super::media::AVATAR_SIZE });
                }
            }
            out.extend(header);
        }
        let base = out.len();
        let (mut body, body_slots) = message_body(here, m, width.saturating_sub(indent), !thread, thumb_size);
        if beside.is_some() && body.is_empty() {
            body.push(Line::raw(""));
        }
        if indent > 0 {
            for (n, line) in body.iter_mut().enumerate() {
                let pad = match beside.filter(|_| n == 0) {
                    Some(color) => vec![Span::styled(" ".repeat(indent - 1), Style::default().bg(color)), Span::raw(" ")],
                    None => vec![Span::raw(" ".repeat(indent))],
                };
                line.spans.splice(0..0, pad);
            }
        }
        out.extend(body);
        slots.extend(body_slots.into_iter().map(|mut s| {
            s.line += base;
            s.col += indent as u16;
            s
        }));
        owners.resize(out.len(), Some(m.ts.clone()));
        prev = Some(m);
    }
    owners.resize(out.len(), None);
    (out, owners, slots)
}

/// Text, files (with room for thumbnails), reactions and (with `summary`) the thread summary
/// of one message. Slot lines are relative to the returned lines.
pub fn message_body(here: &Here, m: &Message, width: usize, summary: bool, thumb_size: ThumbSize) -> (Vec<Line<'static>>, Vec<ImageSlot>) {
    let ws = here.ws;
    let here = here.of(m);
    let mut slots = Vec::new();
    let mut out = Vec::new();
    let blocks = format::message_blocks(&m.text, &m.blocks);
    let mut body = text::render_blocks(&here, &blocks, width);
    // A canvas the text shows is not shown again below it: not by its file, nor by an attachment of its title alone.
    let canvases = text::canvases_shown(&here, &blocks, false);
    if m.edited.is_some() {
        let mark = Span::styled(" (edited)", Style::default().fg(super::theme::p().dim));
        match body.last_mut() {
            Some(last) if last.width() + mark.width() <= width => last.spans.push(mark),
            _ => body.push(Line::from(Span::styled("(edited)", Style::default().fg(super::theme::p().dim)))),
        }
    }
    if !m.pinned_to.is_empty() {
        out.push(Line::styled("📌 pinned", Style::default().fg(super::theme::p().pin)));
    }
    if summary && m.subtype.as_deref() == Some("thread_broadcast") {
        out.push(Line::styled("↳ replied to a thread", Style::default().fg(super::theme::p().dim)));
    }
    let text_from = out.len();
    out.extend(body);
    for att in m.attachments.iter().filter(|att| !super::applink::only_names_canvas(&here, att, &canvases)) {
        let detail = att["text"].as_str().unwrap_or("");
        // `fallback` is a plain-text copy for clients that cannot show the rest: only when there is
        // nothing else (no title, no text).
        let title = att["title"].as_str().or_else(|| att["fallback"].as_str().filter(|_| detail.is_empty())).unwrap_or("");
        let bar = Span::styled("▍ ", Style::default().fg(attachment_color(att).unwrap_or(super::theme::p().quote_bar)));
        if !title.is_empty() {
            out.extend(text::wrap(vec![Span::styled(text::without_cells(ws, &format::unescape(title)), Style::default().add_modifier(Modifier::BOLD))], width, vec![bar.clone()], vec![bar.clone()]));
        }
        if !detail.is_empty() {
            let doc = format::from_mrkdwn(detail);
            for line in text::render_blocks(&here, &doc, width.saturating_sub(2)) {
                let mut spans = vec![bar.clone()];
                spans.extend(line.spans);
                out.push(Line::from(spans));
            }
        }
    }
    // Long text is cut here, in what the text built (not as lines cut after the layout): the pictures, files, "Sent
    // using", reactions and replies below it always show. One hidden line is shown (the note would take its row).
    let kept = here.fold.limit;
    let mut cut_canvases: Vec<String> = Vec::new();
    if kept > 0 && out.len() - text_from > kept + 1 && !here.fold.expanded.is_some_and(|open| open.contains(&m.ts)) {
        let hidden = out.len() - text_from - kept;
        out.truncate(text_from + kept);
        // (A canvas is a file: one whose link is cut shows below, attached or not.)
        let shown: Vec<Option<String>> = link_pieces(text::links_shown(&here, &blocks), out[text_from..].iter().enumerate())
            .into_iter()
            .map(|s| match s.app.map(|a| a.target) {
                Some(super::applink::Target::File { file, canvas: true }) => Some(file),
                _ => super::applink::canvas_of(&s.url),
            })
            .collect();
        cut_canvases.extend(canvases.iter().filter(|id| !shown.contains(&Some((*id).clone()))).cloned());
        out.push(collapse_note(hidden, &expand_key(), width));
        // (Not another workspace's: a row leads into the one shown.)
        let own = text::canvases_shown(&here, &blocks, true);
        for id in cut_canvases.iter().filter(|id| own.contains(id) && !m.files.iter().any(|f| f.is_canvas() && f.id == **id)) {
            out.push(canvas_row(&here, &canvas_file(&here, m, id)).0);
        }
    } else if kept > 0 && out.len() - text_from > kept + 1 && !m.files.iter().any(File::is_snippet) {
        // Expanded (and long enough to be cut): the way back is said on its last row (a snippet's, when it has one).
        out.extend(collapse_hint(&expand_key(), None, width));
    }
    // One row says how to collapse the message: on its last snippet when it has any.
    let last_snippet = m.files.iter().rev().find(|f| f.is_snippet()).map(|f| f.id.as_str());
    for file in &m.files {
        let icon = if file.is_image() {
            "🖼\u{fe0f} "
        } else if file.is_video() {
            "🎞\u{fe0f} "
        } else if file.is_audio() {
            "🎵 "
        } else {
            "📎 "
        };
        if file.is_canvas() {
            if canvases.contains(&file.id) && !cut_canvases.contains(&file.id) {
                continue;
            }
            out.push(canvas_row(&here, file).0);
            continue;
        }
        let name = if file.title.is_empty() { &file.name } else { &file.title };
        out.push(Line::from(vec![
            Span::raw(icon),
            Span::styled(text::without_cells(ws, name), Style::default().fg(super::theme::p().link)),
            Span::styled(format!("  {}", text::human_size(file.size)), Style::default().fg(super::theme::p().dim)),
        ]));
        if file.is_snippet() {
            let open_key = OPEN_KEY.read().unwrap_or_else(|e| e.into_inner());
            if here.fold.expanded.is_some_and(|open| open.contains(&m.ts)) {
                out.extend(snippet_expanded(file, here.fold.snippets.and_then(|texts| texts.get(&file.id)), width, &open_key, last_snippet == Some(file.id.as_str())));
            } else {
                out.extend(snippet_preview(file, width, &open_key));
            }
        }
        // Fitted to the pane (the thread pane is narrow); a smaller fit is cached separately.
        if let Some(size) = thumb_size(file, width.min(u16::MAX as usize) as u16).filter(|(cols, _)| (*cols as usize) <= width) {
            let mut file = file.clone();
            if thumb_size(&file, u16::MAX) != Some(size) {
                file.id = format!("{}@{}x{}", file.id, size.0, size.1);
            }
            slots.push(ImageSlot { line: out.len(), col: 0, file, size });
            out.extend(std::iter::repeat_n(Line::raw(""), size.1 as usize));
        }
    }
    if let Some(app) = ws.sent_using(m) {
        out.push(Line::styled(app, Style::default().fg(super::theme::p().dim).add_modifier(Modifier::ITALIC)));
    }
    if !m.reactions.is_empty() {
        let mut spans = Vec::new();
        for r in &m.reactions {
            let mine = r.users.iter().any(|u| *u == ws.self_id);
            spans.push(reaction_pill(&text::emoji_cell(ws, &r.name, None), r.count, mine));
            spans.push(Span::raw(" "));
        }
        out.extend(text::wrap(spans, width, vec![], vec![]));
    }
    if summary && m.reply_count > 0 {
        let last = m.latest_reply.as_deref().and_then(|t| t.parse::<f64>().ok()).map(|t| format!(" · last {}", time_label(ws, t))).unwrap_or_default();
        let s = if m.reply_count == 1 { "reply" } else { "replies" };
        out.push(Line::styled(format!("💬 {} {s}{last}", m.reply_count), Style::default().fg(super::theme::p().mention).add_modifier(Modifier::ITALIC)));
    }
    // Custom emoji pictures over the cells kept for them (text, attachments, reactions).
    for (line, col, name) in text::emoji_cells(ws, &mut out) {
        if let Some(file) = super::media::emoji_file(ws, &name) {
            slots.push(ImageSlot { line, col, file, size: super::media::AVATAR_SIZE });
        }
    }
    (out, slots)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_labelled_rule_is_as_wide_as_asked_whatever_its_label() {
        let dim = ratatui::style::Style::default();
        for label in ["new", "日本語のラベル", "x"] {
            let line = super::labelled_rule(label, 30, dim);
            let text: String = line.spans.iter().map(|s| s.content.to_string()).collect();
            assert_eq!(unicode_width::UnicodeWidthStr::width(text.as_str()), 30, "{text:?}");
            assert!(text.starts_with('─') && text.ends_with('─') && text.contains(&format!(" {label} ")), "{text:?}");
        }
    }

    use super::*;
    use slack_core::types::Reaction;
    use super::super::viewport::{Edge, FRAME, GLIDE, Intent, Pos};
    use std::time::{Duration, Instant};

    /// A pane with message `ts` selected (at its next draw, where it is).
    fn picked(ts: &str) -> MessagePane {
        let mut pane = MessagePane::default();
        pane.pick(ts.into());
        pane
    }

    fn msg(ts: &str, user: &str, text: &str) -> Message {
        Message { ts: ts.into(), user: Some(user.into()), text: text.into(), ..Default::default() }
    }

    fn plain(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.to_string()).collect()).collect()
    }

    #[test]
    fn edited_message_is_marked() {
        let mut lines = vec![Line::raw("Bob 10:00"), Line::raw("first"), Line::raw("second"), Line::raw("other")];
        let owners = vec![Some("1.0".to_string()), Some("2.0".into()), Some("2.0".into()), Some("3.0".into())];
        let pal = crate::tui::theme::Palette { selection: ratatui::style::Color::Blue, ..crate::tui::theme::p() };
        let hl = Style::default().bg(pal.selection);
        mark_editing(&mut lines, &owners, "2.0", &pal);
        assert_eq!(plain(&lines), vec!["Bob 10:00", "first  ✎ editing", "second", "other"]);
        assert_eq!((lines[1].style.bg, lines[2].style.bg, lines[0].style.bg, lines[3].style.bg), (hl.bg, hl.bg, None, None));
    }

    #[test]
    fn thumbnails_fit_narrow_panes() {
        let ws = Workspace::default();
        let file = File { id: "F1".into(), mimetype: "image/png".into(), thumb_360: Some("https://x/t.png".into()), original_w: Some(800), original_h: Some(500), ..Default::default() };
        let m = Message { ts: "1.0".into(), user: Some("U1".into()), files: vec![file], ..Default::default() };
        // 10×20 px cells, at most 36×10: an 800×500 image is 32×10 at full size.
        let sizes = |f: &File, max: u16| super::super::media::thumb_cells(f, ratatui_image::FontSize::new(10, 20), 36u16.min(max), 10);
        let (_, full) = message_body(&Here::alone(&ws), &m, 60, true, &sizes);
        assert_eq!((full[0].size, full[0].file.id.as_str()), ((32, 10), "F1"));
        // The thread pane at 30 columns: smaller, and cached under its own id.
        let (_, narrow) = message_body(&Here::alone(&ws), &m, 30, true, &sizes);
        assert_eq!(narrow.len(), 1, "a narrow pane still shows the thumbnail");
        assert_eq!(narrow[0].size.0, 30);
        assert!(narrow[0].file.id.starts_with("F1@30x"));
    }

    #[test]
    fn archive_notices_are_system_messages() {
        // Subtypes as Slack returned them in #history-paging.
        for subtype in ["channel_archive", "channel_unarchive", "group_archive", "channel_join"] {
            let m = Message { subtype: Some(subtype.into()), user: Some("U1".into()), ..Default::default() };
            assert!(is_system(&m), "{subtype}");
        }
        for subtype in [None, Some("thread_broadcast"), Some("file_share")] {
            let m = Message { subtype: subtype.map(String::from), ..Default::default() };
            assert!(!is_system(&m), "{subtype:?}");
        }
    }

    #[test]
    fn snippet_preview_is_clipped_and_counted() {
        let f = File { mode: "snippet".into(), preview: Some("fn main() {\n\tlet a_very_long_name = 1;\n}".into()), lines: Some(9), ..Default::default() };
        let rows = plain(&snippet_preview(&f, 20, "␣o"));
        assert_eq!(rows, vec![" fn main() {        ", "     let a_very_lo… ", " }                  ", " +6 more lines · ␣… "], "a shaded box, every row as wide");
        assert!(snippet_preview(&f, 20, "␣o").iter().all(|l| l.spans.iter().all(|s| s.style.bg == Some(crate::tui::theme::p().code_bg))));
        assert!(plain(&snippet_preview(&f, 40, "^O"))[3].contains("+6 more lines · ^O to view"), "the open key as bound");
        let short = File { mode: "snippet".into(), preview: Some("one".into()), lines: Some(1), ..Default::default() };
        assert_eq!(plain(&snippet_preview(&short, 20, "␣o")), vec![" one "]);
        // Real values for a 3-line file ending in a newline.
        let trailing = File { mode: "snippet".into(), preview: Some("a\nb\nc\n".into()), lines: Some(4), lines_more: Some(0), ..Default::default() };
        assert_eq!(plain(&snippet_preview(&trailing, 20, "␣o")).len(), 3);
    }

    #[test]
    fn icons_are_two_cells_everywhere() {
        // Narrow by Unicode, but drawn two cells wide by emoji fonts (kitty paints the glyph over
        // the following space); with the emoji selector both sides count two.
        use unicode_width::UnicodeWidthStr;
        for icon in ["🖼\u{fe0f}", "🎞\u{fe0f}", "🖥\u{fe0f}", "🎙\u{fe0f}"] {
            assert_eq!(icon.width(), 2, "{icon:?}");
            assert_eq!(ratatui::text::Span::raw(icon).width(), 2, "{icon:?}");
        }
        assert_eq!("🖼".width(), 1, "without the selector: one cell");
    }

    #[test]
    fn attachment_colours() {
        use ratatui::style::Color;
        let c = |v: serde_json::Value| super::attachment_color(&v);
        assert_eq!(c(serde_json::json!({"color": "#2eb886"})), Some(Color::Rgb(0x2e, 0xb8, 0x86)));
        assert_eq!(c(serde_json::json!({"color": "ff0000"})), Some(Color::Rgb(255, 0, 0)));
        assert_eq!(c(serde_json::json!({"color": "danger"})), Some(Color::Rgb(0xa3, 0x02, 0x00)));
        assert_eq!(c(serde_json::json!({"color": "#fff"})), None, "short forms are not Slack's");
        assert_eq!(c(serde_json::json!({"color": "nope"})), None);
        assert_eq!(c(serde_json::json!({"title": "x"})), None);
    }

    #[test]
    fn sent_using_an_app() {
        let mut ws = Workspace::default();
        // As in a real message sent through the Claude app, and its bot user (`users.list`; the user's id replaced).
        let mut bot = slack_core::types::User { id: "U0TEST00001".into(), name: "claude".into(), real_name: Some("Claude".into()), is_bot: true, ..Default::default() };
        bot.profile.real_name = "Claude".into();
        bot.profile.api_app_id = Some("A08SF47R6P4".into());
        ws.users.insert(bot.id.clone(), bot);
        ws.users.insert("U2".into(), slack_core::types::User { id: "U2".into(), name: "yuriy".into(), ..Default::default() });
        let mut m: Message = serde_json::from_value(serde_json::json!({"app_id": "A08SF47R6P4", "team": "T1", "text": "a reply", "ts": "1.0", "type": "message", "user": "U2"})).unwrap();
        let rows = plain(&message_body(&Here::alone(&ws), &m, 40, false, &|_, _| None).0);
        assert_eq!(rows, ["a reply", "Sent using @Claude"]);
        let lines = message_body(&Here::alone(&ws), &m, 40, false, &|_, _| None).0;
        assert!(lines[1].style.add_modifier.contains(Modifier::ITALIC), "in italics");
        m.app_id = Some("A0OTHER".into());
        assert_eq!(ws.sent_using(&m).as_deref(), Some("Sent using an app"), "an app whose bot user is not known");
        m.bot_id = Some("B1".into());
        assert_eq!(ws.sent_using(&m), None, "an app's own (bot) message");
        m.bot_id = None;
        m.app_id = None;
        assert_eq!(ws.sent_using(&m), None, "sent by the person themselves");
    }

    #[test]
    fn links_are_found_where_they_are_drawn() {
        let ws = Workspace::default();
        let mut m = msg("1.0", "U2", "see <https://github.com/acme/api/pull/482|the retry fix PR> and <https://x.y/z>");
        m.attachments = vec![serde_json::json!({"text": "via <https://docs.acme.dev|the docs>"})];
        let (lines, _) = message_body(&Here::alone(&ws), &m, 16, false, &|_, _| None);
        let owners = vec![Some("1.0".to_string()); lines.len()];
        let spots = link_spots(&Here::alone(&ws), &[m], &lines, &owners);
        let pieces: Vec<(usize, u16, &str)> = spots.iter().map(|s| (s.line, s.col, s.url.as_str())).collect();
        assert_eq!(plain(&lines)[..3], ["see the retry ", "fix PR and ", "https://x.y/z"]);
        assert_eq!(
            pieces,
            [(0, 4, "https://github.com/acme/api/pull/482"), (0, 8, "https://github.com/acme/api/pull/482"), (1, 0, "https://github.com/acme/api/pull/482"), (1, 4, "https://github.com/acme/api/pull/482"), (2, 0, "https://x.y/z"), (3, 6, "https://docs.acme.dev"), (3, 10, "https://docs.acme.dev")],
            "a wrapped label is several pieces of one link; an attachment's links too"
        );
        // Each cell of a piece becomes a hyperlink that keeps its width.
        let mut buf = ratatui::buffer::Buffer::with_lines(["ab😀c"]);
        hyperlink(&mut buf, 0, 0, 5, "https://x.y/z");
        assert_eq!(buf[(0, 0)].symbol(), "\x1b]8;;https://x.y/z\x1b\\a\x1b]8;;\x1b\\");
        assert_eq!(buf[(2, 0)].diff_option, ratatui::buffer::CellDiffOption::ForcedWidth(std::num::NonZeroU16::new(2).unwrap()), "the wide one");
        assert!(buf[(4, 0)].symbol().contains('c'));
        let mut other = ratatui::buffer::Buffer::with_lines(["ab"]);
        hyperlink(&mut other, 0, 0, 2, "javascript:alert(1)");
        assert_eq!(other[(0, 0)].symbol(), "a", "only web and mail links");
    }

    #[test]
    fn an_in_app_link_is_found_where_it_is_drawn() {
        let mut ws = Workspace::default();
        ws.conversations.insert("C1".into(), slack_core::types::Conversation { id: "C1".into(), name: "deploys".into(), is_channel: true, ..Default::default() });
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let url = "https://acme.slack.com/archives/C1/p1729440000123456";
        let m = msg("1.0", "U2", &format!("see <{url}|> and <https://x.y> then <{url}|the fix>"));
        let (lines, _) = message_body(&here, &m, 12, false, &|_, _| None);
        assert_eq!(plain(&lines), ["see ↪ ", "#deploys › ", "message and ", "https://x.y ", "then ↪ the ", "fix"], "the label wraps; the URL is not shown");
        let accent = lines[1].spans.iter().find(|s| s.content.contains("deploys")).unwrap().style;
        assert_eq!((accent.fg, accent.add_modifier.contains(Modifier::UNDERLINED)), (Some(crate::tui::theme::p().app_link), true), "in the app-link colour, underlined");
        let external = lines[3].spans[0].style;
        assert_eq!((external.fg, external.add_modifier.contains(Modifier::UNDERLINED)), (Some(crate::tui::theme::p().link), true), "an external link as before");
        let owners = vec![Some("1.0".to_string()); lines.len()];
        let spots = link_spots(&here, &[m], &lines, &owners);
        let app = crate::tui::applink::parse(url);
        let pieces: Vec<(usize, u16, &str, bool)> = spots.iter().map(|s| (s.line, s.col, s.url.as_str(), s.app == app)).collect();
        assert_eq!(
            pieces,
            [(0, 4, url, true), (1, 0, url, true), (1, 9, url, true), (2, 0, url, true), (3, 0, "https://x.y", false), (4, 5, url, true), (4, 7, url, true), (5, 0, url, true)],
            "every piece of the label carries the real URL and where it goes"
        );
        assert!(spots.iter().filter(|s| s.url != url).all(|s| s.app.is_none()), "an external link goes nowhere in ttyak");
        // Slack's blocks label a pasted link with its own address (`&` there, `&amp;` in the address): not the
        // author's words.
        let pasted = format!("{url}?thread_ts=1729440000.000100&cid=C1");
        let block = serde_json::json!([{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "link", "url": pasted.replace('&', "&amp;"), "text": pasted}]}]}]);
        let m = Message { blocks: serde_json::from_value(block).unwrap(), ..msg("2.0", "U2", "") };
        assert_eq!(plain(&message_body(&here, &m, 60, false, &|_, _| None).0), ["↪ #deploys › thread reply"]);
    }

    #[test]
    fn hovering_a_link_names_where_it_goes() {
        let mut ws = Workspace::default();
        ws.conversations.insert("C1".into(), slack_core::types::Conversation { id: "C1".into(), name: "backend".into(), is_channel: true, ..Default::default() });
        let url = "https://acme.slack.com/archives/C1/p1729440000123456?thread_ts=1729440000.000100&cid=C1";
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1729440000.000500", "U2", &format!("see <{}|> or <https://x.y/a?b=2>", url.replace('&', "&amp;"))));
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 8)).unwrap();
        let mut pane = MessagePane::default();
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let cell = |what: &str| (0..buf.area.height).flat_map(|y| (0..buf.area.width).map(move |x| (x, y))).find(|&(x, y)| buf[(x, y)].symbol().contains(what)).unwrap_or_else(|| panic!("{what} is drawn"));
        let note = |c: (u16, u16)| pane.link_under(c.0, c.1).map(|(url, app)| crate::tui::applink::hover_note(&url, app.as_ref(), &here));
        let (x, y) = cell("↪");
        assert_eq!(note((x + 3, y)).as_deref(), Some("↪ opens #backend › thread reply in ttyak"), "an in-app link says where it goes");
        let (ex, ey) = cell("\x1b]8;;https://x.y/a?b=2\x1b\\");
        assert_eq!(note((ex, ey)).as_deref(), Some("x.y/a?b=2"), "an outside link its address, without https://");
        assert_eq!(note((x - 2, y)), None, "off the link: no note, so the status line is clear again");
        // The pointer stays where it is while the pane scrolls the link away: the next draw finds nothing there.
        let mut t = Timeline { loaded: true, ..Default::default() };
        for n in 0..14 {
            t.upsert(msg(&format!("1729440000.{:06}", n), "U2", "filler"));
        }
        t.upsert(msg("1729440000.000500", "U2", &format!("see <{}|>", url.replace('&', "&amp;"))));
        let mut pane = MessagePane::default();
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let (x, y) = (0..buf.area.height).flat_map(|y| (0..buf.area.width).map(move |x| (x, y))).find(|&(x, y)| buf[(x, y)].symbol().contains("↪")).expect("the link is on screen at the bottom");
        assert!(pane.link_under(x + 3, y).is_some());
        pane.push(Intent::Lines(-6));
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        assert_eq!(pane.link_under(x + 3, y), None, "scrolled away: nothing under the pointer any more");
    }

    #[test]
    fn dim_text_is_readable_on_the_selected_message() {
        let mut ws = Workspace::default();
        let mut bot = slack_core::types::User { id: "U0TEST00001".into(), name: "claude".into(), real_name: Some("Claude".into()), is_bot: true, ..Default::default() };
        bot.profile.real_name = "Claude".into();
        bot.profile.api_app_id = Some("A08SF47R6P4".into());
        ws.users.insert(bot.id.clone(), bot);
        ws.users.insert("U2".into(), slack_core::types::User { id: "U2".into(), name: "yuriy".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        let mut m: Message = serde_json::from_value(serde_json::json!({"app_id": "A08SF47R6P4", "team": "T1", "text": "a reply", "ts": "1729440000.000100", "type": "message", "user": "U2"})).unwrap();
        m.edited = Some(serde_json::from_value(serde_json::json!({"user": "U2", "ts": "1729440001.000000"})).unwrap());
        t.upsert(m);
        let (workspaces, names) = (vec![], vec![]);
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        // The `terminal` theme: dim is the selection's own colour.
        let pal = crate::tui::theme::TERMINAL;
        crate::tui::theme::with_palette(pal, || {
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 8)).unwrap();
            let mut pane = picked("1729440000.000100");
            terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
            let buf = terminal.backend().buffer().clone();
            let mut seen = 0;
            for y in 1..7u16 {
                for x in 1..39u16 {
                    let cell = &buf[(x, y)];
                    if cell.symbol().trim().is_empty() || pane.rows.get(y as usize - 1) != Some(&Some("1729440000.000100".to_string())) {
                        continue;
                    }
                    seen += 1;
                    assert_ne!(cell.fg, cell.bg, "row {y} col {x} {:?} is readable", cell.symbol());
                }
            }
            assert_eq!(buf[(1, 1 + pane.rows.iter().position(|r| r.is_some()).unwrap() as u16)].bg, pal.selection);
            assert!(seen > 20, "the message ({seen} cells), its time, edited mark and Sent using were drawn");
        });
    }

    #[test]
    fn the_selection_fills_the_whole_row() {
        let ws = Workspace::default();
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1729440000.000100", "U2", "hi"));
        t.upsert(msg("1729440000.000200", "U3", "```code```"));
        let (workspaces, names) = (vec![], vec![]);
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();
        let p = crate::tui::theme::p();
        let rows_of = |pane: &MessagePane, ts: &str| (0..pane.rows.len()).filter(|&n| pane.rows[n].as_deref() == Some(ts)).map(|n| n as u16 + 1).collect::<Vec<u16>>();
        let mut pane = picked("1729440000.000100");
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let (first, second) = (rows_of(&pane, "1729440000.000100"), rows_of(&pane, "1729440000.000200"));
        assert!(!first.is_empty() && !second.is_empty());
        for &y in &first {
            assert_eq!((buf[(1, y)].bg, buf[(38, y)].bg), (p.selection, p.selection), "row {y}: from the left inner edge to the right one");
            assert_ne!(buf[(39, y)].bg, p.selection, "row {y}: not the border");
        }
        for &y in &second {
            assert!((1..39).all(|x| buf[(x, y)].bg != p.selection), "row {y}: the other message is not highlighted");
        }
        // Selected, the code block keeps its own background over the selection.
        pane.pick("1729440000.000200".into());
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let (body, code) = rows_of(&pane, "1729440000.000200").into_iter().find_map(|y| (1..38).find(|&x| buf[(x, y)].symbol() == "c" && buf[(x + 1, y)].symbol() == "o").map(|x| (y, x))).expect("the code block is drawn");
        assert_eq!(buf[(code, body)].bg, p.code_bg);
        assert_eq!(buf[(38, body)].bg, p.selection);
        assert!(rows_of(&pane, "1729440000.000100").iter().all(|&y| (1..39).all(|x| buf[(x, y)].bg != p.selection)), "the first one is no longer highlighted");
        // Not focused: no selection at all.
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), false, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        assert!((1..9).all(|y| (1..39).all(|x| buf[(x, y)].bg != p.selection)));
    }

    #[test]
    fn the_hover_fills_the_whole_row() {
        let ws = Workspace::default();
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1729440000.000100", "U2", "hi"));
        t.upsert(msg("1729440000.000200", "U3", "there"));
        let (workspaces, names) = (vec![], vec![]);
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();
        let p = crate::tui::theme::p();
        let rows_of = |pane: &MessagePane, ts: &str| (0..pane.rows.len()).filter(|&n| pane.rows[n].as_deref() == Some(ts)).map(|n| n as u16 + 1).collect::<Vec<u16>>();
        let mut pane = MessagePane { hover: Some("1729440000.000100".into()), ..Default::default() };
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let (first, second) = (rows_of(&pane, "1729440000.000100"), rows_of(&pane, "1729440000.000200"));
        assert!(!first.is_empty() && !second.is_empty());
        for &y in &first {
            assert_eq!((buf[(1, y)].bg, buf[(38, y)].bg), (p.hover, p.hover), "row {y}: from the left inner edge to the right one");
            assert_ne!(buf[(39, y)].bg, p.hover, "row {y}: not the border");
        }
        for &y in &second {
            assert!((0..40).all(|x| buf[(x, y)].bg != p.hover), "row {y}: the other message is not shaded");
        }
        // Selected as well: the selection wins on every row.
        pane.pick("1729440000.000100".into());
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        for &y in &rows_of(&pane, "1729440000.000100") {
            assert_eq!((buf[(1, y)].bg, buf[(38, y)].bg), (p.selection, p.selection), "row {y}");
        }
    }

    #[test]
    fn a_selected_picture_keeps_the_pane_background() {
        let ws = Workspace::default();
        let mut t = Timeline { loaded: true, ..Default::default() };
        let image = File { id: "F1".into(), name: "p.png".into(), mimetype: "image/png".into(), thumb_360: Some("https://x/t.png".into()), original_w: Some(80), original_h: Some(40), ..Default::default() };
        t.upsert(Message { files: vec![image], ..msg("1729440000.000100", "U2", "look") });
        let (workspaces, names) = (vec![], vec![]);
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        // kitty's placeholder cells keep the background under them (half blocks paint their own).
        let mut picker = ratatui_image::picker::Picker::halfblocks();
        picker.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
        let mut media = Media::with(picker);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 16)).unwrap();
        let mut pane = picked("1729440000.000100");
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let (file, size) = pane.wanted.first().cloned().expect("the picture is asked for");
        let font = media.picker.font_size();
        let img = image::DynamicImage::new_rgb8(size.0 as u32 * font.width as u32, size.1 as u32 * font.height as u32);
        let proto = ratatui_image::sliced::SlicedProtocol::new(&media.picker, img, Some(ratatui::layout::Size::new(size.0, size.1))).unwrap();
        media.thumbs.insert(file.id.clone(), Thumb::Ready(proto));
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let p = crate::tui::theme::p();
        let rows: Vec<u16> = (0..pane.rows.len()).filter(|&n| pane.rows[n].is_some()).map(|n| n as u16 + 1).collect();
        let picture: Vec<u16> = rows.iter().copied().filter(|&y| buf[(1 + GUTTER, y)].symbol().contains('\u{10EEEE}')).collect();
        assert_eq!(picture.len(), size.1 as usize, "the picture is drawn");
        for &y in &rows {
            assert_eq!(buf[(38, y)].bg, p.selection, "row {y} is highlighted to the edge");
        }
        for &y in &picture {
            assert!((1 + GUTTER..1 + GUTTER + size.0).all(|x| buf[(x, y)].bg != p.selection), "row {y}: not behind the picture");
            assert_eq!(buf[(1, y)].bg, p.selection, "row {y}: the gutter is");
        }
    }

    #[test]
    fn a_click_on_a_link_finds_its_target() {
        let mut ws = Workspace::default();
        ws.conversations.insert("C1".into(), slack_core::types::Conversation { id: "C1".into(), name: "deploys".into(), is_channel: true, ..Default::default() });
        let url = "https://acme.slack.com/archives/C1/p1729440000123456?thread_ts=1729440000.000100&cid=C1";
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1729440000.000500", "U2", &format!("see <{}|> or <https://x.y/?a=1&amp;b=2>", url.replace('&', "&amp;"))));
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 8)).unwrap();
        let mut pane = MessagePane::default();
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let cell = |what: &str| (0..buf.area.height).flat_map(|y| (0..buf.area.width).map(move |x| (x, y))).find(|&(x, y)| buf[(x, y)].symbol().contains(what)).unwrap_or_else(|| panic!("{what} is drawn"));
        let (x, y) = cell("↪");
        let link = crate::tui::applink::parse(url);
        assert!(link.is_some());
        assert_eq!(pane.link_at(x, y), link, "the arrow");
        assert_eq!(pane.link_at(x + 4, y), link, "the label");
        assert_eq!(pane.link_at(x - 2, y), None, "the text before it");
        let (ex, ey) = cell("\x1b]8;;https://x.y/?a=1&b=2\x1b\\");
        assert_eq!(pane.link_at(ex, ey), None, "an external link opens in the browser");
        assert_eq!(pane.link_at(0, y), None, "the border");
        // Not drawn this time (the thread or the huddle view in its place): nothing there to click.
        let drawn = pane.area;
        pane.area = Rect::default();
        assert_eq!(pane.link_at(x, y), None, "a link from an earlier draw");
        pane.area = drawn;
        // The URL under both is Slack's own, unescaped once.
        assert!(buf[(x, y)].symbol().contains(&format!("\x1b]8;;{url}\x1b\\")), "{:?}", buf[(x, y)].symbol());
        let lines = message_body(&here, &t.messages[0], 56, false, &|_, _| None).0;
        let spots = link_spots(&here, &t.messages, &lines, &vec![Some(t.messages[0].ts.clone()); lines.len()]);
        assert!(spots.iter().any(|s| s.url == url) && spots.iter().any(|s| s.url == "https://x.y/?a=1&b=2"), "{spots:?}");
        // Slack's blocks carry the address escaped as well.
        let block = serde_json::json!([{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "link", "url": "https://x.y/?a=1&amp;b=2"}]}]}]);
        let m = Message { blocks: serde_json::from_value(block).unwrap(), ..msg("2.0", "U2", "") };
        let lines = message_body(&here, &m, 56, false, &|_, _| None).0;
        let spots = link_spots(&here, std::slice::from_ref(&m), &lines, &vec![Some("2.0".to_string()); lines.len()]);
        assert_eq!(spots.iter().map(|s| s.url.as_str()).collect::<Vec<_>>(), ["https://x.y/?a=1&b=2"]);
    }

    #[test]
    fn custom_emoji_pictures_in_text_and_reactions() {
        let mut ws = Workspace::default();
        ws.custom_emoji.insert("piggy".into(), "https://emoji.slack-edge.com/T1/piggy/b77.png".into());
        ws.custom_emoji.insert("pig2x".into(), "alias:piggy".into());
        ws.custom_emoji.insert("yes".into(), "alias:white_check_mark".into());
        ws.number_emoji();
        let mut m = msg("1.0", "U2", "so :piggy: much :yes:");
        m.reactions = vec![Reaction { name: "pig2x".into(), users: vec![], count: 2 }];
        // Without pictures (half blocks, or turned off): names, as before.
        let (lines, slots) = message_body(&Here::alone(&ws), &m, 40, false, &|_, _| None);
        assert_eq!(plain(&lines)[0], "so :piggy: much ✅");
        assert!(slots.is_empty());
        ws.emoji_pictures = true;
        let (lines, slots) = message_body(&Here::alone(&ws), &m, 40, false, &|_, _| None);
        let rows = plain(&lines);
        assert_eq!(rows[0], "so    much ✅", "two blank cells for the picture; an alias of a standard emoji stays a character");
        let at: Vec<(usize, u16, (u16, u16), &str)> = slots.iter().map(|s| (s.line, s.col, s.size, s.file.id.as_str())).collect();
        assert_eq!(at, [(0, 3, (2, 1), "emoji:piggy:b77.png"), (1, 1, (2, 1), "emoji:pig2x:b77.png")], "in the text, and in the reaction pill (an alias of a picture)");
        assert_eq!(rows[1], "\u{a0}  \u{a0}2\u{a0} ");
        // Wrapped onto a new line, the picture goes with its cells.
        let mut long = msg("2.0", "U2", "aaaa bbbb :piggy:");
        long.reactions.clear();
        let (lines, slots) = message_body(&Here::alone(&ws), &long, 10, false, &|_, _| None);
        assert_eq!(plain(&lines), ["aaaa bbbb ", "  "]);
        assert_eq!((slots[0].line, slots[0].col), (1, 0));
        // Plain text (notifications, search) never gets a placeholder.
        let plain_text = format::plain_text(&format::message_blocks(&m.text, &m.blocks), &|i| text::inline_plain(&ws, i));
        assert_eq!(plain_text, "so :piggy: much ✅");
    }

    #[test]
    fn reaction_pills_are_found_where_they_are_drawn() {
        let mut ws = Workspace { self_id: "U0".into(), emoji_pictures: true, ..Default::default() };
        ws.custom_emoji.insert("piggy".into(), "https://emoji.slack-edge.com/T1/piggy/b77.png".into());
        ws.number_emoji();
        let r = |name: &str, users: &[&str]| Reaction { name: name.into(), users: users.iter().map(|u| u.to_string()).collect(), count: users.len() as u64 };
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(Message { reactions: vec![r("eyes", &["U2", "U3"]), r("piggy", &["U0"]), r("tada", &["U2"])], ..msg("1729440000.000100", "U2", "look") });
        let (workspaces, names) = (vec![], vec![]);
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        // Narrow: the pills wrap onto two rows.
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(18, 10)).unwrap();
        let mut pane = MessagePane::default();
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        let mut found: Vec<(u16, String, usize)> = Vec::new();
        for y in 0..10 {
            for x in 0..18 {
                if let Some((ts, name)) = pane.pill_at(x, y) {
                    assert_eq!(ts, "1729440000.000100");
                    match found.last_mut() {
                        Some((row, last, cells)) if *row == y && *last == name => *cells += 1,
                        _ => found.push((y, name, 1)),
                    }
                }
            }
        }
        let pills: Vec<(&str, usize)> = found.iter().map(|(_, n, c)| (n.as_str(), *c)).collect();
        assert_eq!(pills, [("eyes", 6), ("piggy", 6), ("tada", 6)], "each pill's every cell, in order; the custom one (a picture) too");
        assert!(found.iter().map(|f| f.0).collect::<std::collections::HashSet<_>>().len() > 1, "wrapped: {found:?}");
        let buf = terminal.backend().buffer().clone();
        let (x, y) = (0..10).flat_map(|y| (0..18).map(move |x| (x, y))).find(|&(x, y)| buf[(x, y)].symbol() == "👀").expect("the pill is drawn");
        assert_eq!(pane.pill_at(x - 1, y).map(|p| p.1).as_deref(), Some("eyes"), "its padding");
        assert_eq!(pane.pill_at(x + 5, y), None, "the space beside it");
        let (lx, ly) = (0..10).flat_map(|y| (0..18).map(move |x| (x, y))).find(|&(x, y)| buf[(x, y)].symbol() == "l").expect("the text");
        assert_eq!(pane.pill_at(lx, ly), None, "the message's text");
        // Not drawn this time: nothing there to click.
        pane.hide();
        assert_eq!(pane.pill_at(x, y), None);
    }

    #[test]
    fn a_pill_cut_by_a_narrow_pane_never_stands_for_another() {
        let mut ws = Workspace { self_id: "U0".into(), ..Default::default() };
        ws.settings.messages.emoji_as_names = true;
        let long = "this-is-fine-but-the-office-is-on-fire";
        ws.custom_emoji.insert(long.into(), "https://emoji.slack-edge.com/T1/fire/b77.png".into());
        ws.number_emoji();
        let r = |name: &str| Reaction { name: name.into(), users: vec!["U2".into()], count: 1 };
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(Message { reactions: vec![r(long), r("ok"), r("eyes")], ..msg("1729440000.000100", "U2", "look") });
        let (workspaces, names) = (vec![], vec![]);
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        for width in [30, 100] {
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 10)).unwrap();
            let mut pane = MessagePane::default();
            terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
            let buf = terminal.backend().buffer().clone();
            let mut found = std::collections::BTreeSet::new();
            for y in 0..10 {
                let row: String = (0..width).map(|x| buf[(x, y)].symbol()).collect();
                for x in 0..width {
                    if let Some((_, name)) = pane.pill_at(x, y) {
                        let shown: String = (x..width).map(|x| buf[(x, y)].symbol()).collect();
                        assert!(shown.trim_start_matches('\u{a0}').starts_with(&format!(":{name}:")) || row.contains(&format!(":{name}:\u{a0}")), "{width} wide: {name} at {x} in {row:?}");
                        found.insert(name);
                    }
                }
            }
            if width == 100 {
                assert_eq!(found.len(), 3, "wide: every pill");
            } else {
                assert!(!found.contains(long), "a pill cut in two is not one: {found:?}");
            }
        }
        assert_eq!(pill_count(&Span::raw("[👍\u{a0}2]")), Some(2), "a theme without a code background");
    }

    #[test]
    fn a_language_applied_again_builds_the_lines_again() {
        let ws = Workspace::default();
        let here = Here::alone(&ws);
        let look = super::Look::new(&here, 80, Avatars::Off, []);
        assert!(look.holds(&here, 80, Avatars::Off));
        // (Its file may have been edited: the words may differ.)
        super::super::i18n::set("en").unwrap();
        assert!(!look.holds(&here, 80, Avatars::Off));
    }

    #[test]
    fn reactions_are_pills_that_do_not_break() {
        let pill = super::reaction_pill("👍", 2, false);
        assert_eq!(pill.content, "\u{a0}👍\u{a0}2\u{a0}");
        assert!(pill.style.bg.is_some(), "shaded");
        assert!(super::reaction_pill("🎉", 1, true).style.add_modifier.contains(Modifier::BOLD), "yours stand out");
        // Many pills in a narrow pane wrap between pills, never inside one.
        let spans: Vec<Span<'static>> = (0..8).flat_map(|n| [super::reaction_pill("🔥", n, false), Span::raw(" ")]).collect();
        for line in text::wrap(spans, 20, vec![], vec![]) {
            let row: String = line.spans.iter().map(|s| s.content.to_string()).collect();
            assert!(!row.trim_start().starts_with('\u{a0}') || row.trim_start().starts_with("\u{a0}🔥"), "{row:?}");
            assert!(row.matches('🔥').count() == row.matches('\u{a0}').count() / 3, "whole pills only: {row:?}");
        }
    }

    #[test]
    fn failed_thumbnails_say_why() {
        // As `load_thumb` reports a corrupt upload (`{:#}` of its error).
        let e = "not a picture that can be shown: The image format could not be determined";
        assert_eq!(super::failed_thumb(super::super::media::short_reason(e)), "⚠ preview unavailable: not a picture that can be shown");
        assert_eq!(super::super::media::short_reason("no preview"), "no preview");
    }

    /// How long building the lines of a big conversation takes (it happens on every frame):
    /// `cargo test --release -p ttyak build_lines_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn build_lines_cost() {
        let mut ws = Workspace::default();
        for (id, name) in [("U1", "ann"), ("U2", "bob"), ("U3", "carol")] {
            ws.users.insert(id.into(), slack_core::types::User { id: id.into(), name: name.into(), ..Default::default() });
        }
        let texts = [
            "short one",
            "a *bold* and _italic_ line with a <https://example.com|link> and <@U2>",
            "```fn main() {\n    println!(\"hi\");\n}```",
            "a longer message that wraps over several rows of the pane because it goes on and on about nothing in particular, like real chat does",
        ];
        for n in [1_000usize, 5_000, 20_000] {
            let mut t = Timeline { loaded: true, ..Default::default() };
            t.messages = (0..n).map(|i| msg(&format!("{}.000100", 1_700_000_000 + i * 97), ["U1", "U2", "U3"][i % 3], texts[i % texts.len()])).collect();
            let start = std::time::Instant::now();
            let runs = 5;
            let mut rows = 0;
            for _ in 0..runs {
                rows = build_lines_owned(&ws, &t, 100, false, &|_, _| None, Avatars::Off).0.len();
            }
            let whole = start.elapsed().as_secs_f64() * 1000.0 / runs as f64;
            // What a draw at the bottom builds now: the newest BUILD_CHUNK messages.
            let start = std::time::Instant::now();
            for _ in 0..runs {
                build_lines_from(&ws, &t, n - super::BUILD_CHUNK, 100, false, &|_, _| None, Avatars::Off);
            }
            let newest = start.elapsed().as_secs_f64() * 1000.0 / runs as f64;
            // A frame of the pane itself, at the bottom and far up (anchored).
            let media = Media::with(ratatui_image::picker::Picker::halfblocks());
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(104, 40)).unwrap();
            let mut pane = MessagePane::default();
            let mut frame = |pane: &mut MessagePane, runs: usize| {
                let start = std::time::Instant::now();
                for _ in 0..runs {
                    terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
                }
                start.elapsed().as_secs_f64() * 1000.0 / runs as f64
            };
            let bottom = frame(&mut pane, runs);
            pane.push(Intent::Lines(-((rows * 3 / 4) as isize)));
            // The jump itself builds the whole way once; the frames after it are anchored.
            let jump = frame(&mut pane, 1);
            let far = frame(&mut pane, runs);
            println!("{n} messages ({rows} rows): whole build {whole:.1} ms, newest {} {newest:.2} ms; pane frame at the bottom {bottom:.2} ms, jumping 3/4 up {jump:.1} ms, then {far:.2} ms", super::BUILD_CHUNK);
        }
    }

    #[test]
    fn anchored_view_matches_lines_from_the_bottom() {
        let mut ws = Workspace::default();
        for (id, name) in [("U1", "ann"), ("U2", "bob"), ("U3", "carol")] {
            ws.users.insert(id.into(), slack_core::types::User { id: id.into(), name: name.into(), ..Default::default() });
        }
        // (Where each move goes, at once.)
        ws.settings.messages.smooth_scrolling = false;
        let texts = ["short", "a longer message that wraps over a few rows of this narrow pane, as chat does", "line one\nline two\nline three"];
        let mut t = Timeline { loaded: true, ..Default::default() };
        // 400 messages over several days, in groups and alone.
        for i in 0..400usize {
            let at = 1_700_000_000.0 + (i as f64) * 900.0 * if i % 7 == 0 { 30.0 } else { 1.0 };
            t.upsert(msg(&format!("{at:.6}"), ["U1", "U2", "U3"][(i / 3) % 3], texts[i % 3]));
        }
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let (w, h) = (60u16, 22u16);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        let mut pane = MessagePane::default();
        let mut draw = |pane: &mut MessagePane, t: &Timeline| {
            terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(t), false, &media)).unwrap();
        };
        // The old way: everything built, the view counted in lines from the bottom (with the
        // "beginning of conversation" note on top).
        let width = (w - 2 - 1 - super::GUTTER) as usize;
        let mut whole: Vec<Option<String>> = vec![None];
        whole.extend(build_lines_owned(&ws, &t, width, false, &|_, _| None, Avatars::Off).1);
        let rows = (h - 2) as usize;
        let window = |s: usize| whole[whole.len() - s - rows..whole.len() - s].to_vec();
        draw(&mut pane, &t);
        assert_eq!(pane.rows, window(0));
        let mut s = 0usize;
        for (up, n) in [(true, 3), (true, 40), (true, 500), (false, 7), (true, 1), (true, 2000), (false, 900), (false, 1), (true, 5000), (false, 333), (false, 99999)] {
            if up {
                pane.push(Intent::Lines(-((n) as isize)));
                s = (s + n).min(whole.len() - rows);
            } else {
                pane.push(Intent::Lines((n) as isize));
                s = s.saturating_sub(n);
            }
            draw(&mut pane, &t);
            assert_eq!(pane.rows, window(s), "after {} {n} (at {s} lines from the bottom)", if up { "up" } else { "down" });
            assert_eq!(pane.at_top(), s == whole.len() - rows, "at the top only there");
        }
        // Scrolled up, a new message leaves the view where it is; at the bottom it shows.
        pane.push(Intent::Lines(-150));
        draw(&mut pane, &t);
        let before = pane.rows.clone();
        let mut t2 = t.clone();
        t2.upsert(msg("1800000000.000000", "U1", "brand new"));
        draw(&mut pane, &t2);
        assert_eq!(pane.rows, before, "the view stays on what you were reading");
        pane.to_bottom();
        draw(&mut pane, &t2);
        let mut t3 = t2.clone();
        t3.upsert(msg("1800000100.000000", "U2", "newer still"));
        draw(&mut pane, &t3);
        assert_eq!(pane.rows.last().cloned().flatten().as_deref(), Some("1800000100.000000"), "following the newest");
        // Selecting a message far above the view brings it into view.
        let far = t3.messages[20].ts.clone();
        pane.select(Some(far.clone()));
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t3), true, &media)).unwrap();
        assert!(pane.rows.contains(&Some(far)), "the selection is on screen");
    }

    #[test]
    fn a_message_taller_than_the_view_stays_put_when_selected() {
        let mut ws = Workspace::default();
        (ws.settings.messages.smooth_scrolling, ws.settings.messages.collapse_lines) = (false, 0);
        ws.users.insert("U1".into(), slack_core::types::User { id: "U1".into(), name: "ann".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1700000000.000000", "U1", "before"));
        let long: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
        t.upsert(msg("1700000060.000000", "U1", &long.join("\n")));
        t.upsert(msg("1700000120.000000", "U1", "after"));
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 22)).unwrap();
        let mut pane = MessagePane::default();
        // The text on screen.
        let mut draw = |pane: &mut MessagePane| {
            let buffer = terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), true, &media)).unwrap().buffer.clone();
            (0..buffer.area.height).map(|y| (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        let shown = draw(&mut pane);
        // Clicked while only its end shows (above "after"): the view stays, you look at what you clicked; and it stays
        // through redraws (the pointer moving over it redraws).
        let tall = "1700000060.000000".to_string();
        let y = shown.lines().position(|l| l.contains("line 30")).expect("its end on screen") as u16;
        assert!(pane.click(5, y));
        let first = draw(&mut pane);
        assert_eq!((pane.selected().map(String::as_str), first.as_str()), (Some(tall.as_str()), shown.as_str()), "clicked: the view stays");
        for n in 0..4 {
            pane.hover = if n % 2 == 0 { Some(tall.clone()) } else { None };
            assert_eq!(draw(&mut pane), first, "redraw {n} does not move the view");
        }
        // The wheel scrolls through it, and it stays selected while any of it shows (line by line: below).
        pane.push(Intent::Lines(-5));
        let up = draw(&mut pane);
        assert_ne!(up, first, "scrolled");
        assert_eq!(draw(&mut pane), up, "and stays scrolled");
        assert_eq!(pane.selected().map(String::as_str), Some(tall.as_str()), "still selected");
        pane.push(Intent::Lines(100));
        assert!(draw(&mut pane).contains("after"), "scrolled to the bottom");
        assert_eq!(pane.selected().map(String::as_str), Some(tall.as_str()), "its end still shows: still selected");
        // Back at the newest (you sent): onto the newest, though its end still shows.
        pane.to_bottom();
        draw(&mut pane);
        assert_eq!(pane.selected().map(String::as_str), Some("1700000120.000000"), "the newest");
        // Selecting another message brings that one into view.
        pane.select(Some("1700000000.000000".into()));
        assert!(draw(&mut pane).contains("before"));
    }

    /// The message pane (or the thread pane, `thread`) 60×22 over three messages, a tall one ([`threads::tall_text`]),
    /// and twenty more; the tall one's ts.
    fn tall_in(thread: bool) -> (Workspace, Timeline, String) {
        let mut ws = Workspace::default();
        ws.users.insert("U1".into(), slack_core::types::User { id: "U1".into(), name: "ann".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        let parent = "1700000000.000000";
        let at = |k: usize| format!("{}.000000", 1_700_000_000 + 600 * k);
        for k in 0..24 {
            let text = if k == 3 { super::super::threads::tall_text() } else { format!("message {k:02}") };
            let mut m = msg(&at(k), "U1", &text);
            if thread {
                m.thread_ts = Some(parent.into());
            }
            t.upsert(m);
        }
        (ws, t, at(3))
    }

    /// A message pane (the thread pane, `thread`) `w` wide (60) and `h` high over `t`, drawn as the app draws it, on a fake
    /// clock (smooth scrolling as `ws`'s settings say: on by default).
    struct Driver {
        ws: Workspace,
        t: Timeline,
        pane: MessagePane,
        w: u16,
        h: u16,
        media: Media,
    }

    impl Driver {
        fn new(ws: Workspace, t: Timeline, thread: bool, h: u16) -> Driver {
            let mut pane = if thread { MessagePane::thread() } else { MessagePane::default() };
            pane.clock = Some(Instant::now());
            // (Long messages are shown whole here: these tests walk through tall ones. The collapse has its own.)
            let mut ws = ws;
            ws.settings.messages.collapse_lines = 0;
            Driver { ws, t, pane, w: 60, h, media: Media::with(ratatui_image::picker::Picker::halfblocks()) }
        }

        /// Draw (focused): the pane's rows, as text.
        fn draw(&mut self) -> Vec<String> {
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(self.w, self.h)).unwrap();
            let (pane, ws, t, media) = (&mut self.pane, &self.ws, &self.t, &self.media);
            terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(ws), "t", Some(t), true, media)).unwrap();
            let inner = self.pane.area.inner(ratatui::layout::Margin { horizontal: 1, vertical: 1 });
            super::super::threads::rows_text(terminal.backend().buffer(), inner)
        }

        /// `ms` later: a frame of the glide (as the app's frame tick draws it), or a plain draw when none runs.
        fn wait(&mut self, ms: u64) -> Vec<String> {
            let now = self.pane.clock.unwrap() + Duration::from_millis(ms);
            self.pane.clock = Some(now);
            if self.pane.gliding() {
                self.pane.glide_frame(now);
            }
            self.draw()
        }

        /// `intent` pushed (a key, the wheel, …), then a draw.
        fn push(&mut self, intent: Intent<String>) -> Vec<String> {
            self.pane.push(intent);
            self.draw()
        }

        /// Message `ts` selected (a search hit, a link), drawn, and the time for its glide.
        fn select(&mut self, ts: &str) -> Vec<String> {
            self.pane.select(Some(ts.to_string()));
            self.draw();
            self.wait((GLIDE + FRAME).as_millis() as u64)
        }

        /// A step (↑/↓), and the time for its glide.
        fn step(&mut self, by: isize) -> Vec<String> {
            self.push(Intent::Step(by));
            self.wait((GLIDE + FRAME).as_millis() as u64)
        }

        /// The conversation's lines as a pane tall enough for all of them draws them (text, from its first).
        fn whole(&self) -> Vec<String> {
            let mut tall = if self.pane.thread { MessagePane::thread() } else { MessagePane::default() };
            (tall.new_since, tall.new_above) = (self.pane.new_since.clone(), self.pane.new_above);
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(self.w, 3000)).unwrap();
            terminal.draw(|f| tall.draw(f, f.area(), &Here::alone(&self.ws), "t", Some(&self.t), false, &self.media)).unwrap();
            let inner = tall.area.inner(ratatui::layout::Margin { horizontal: 1, vertical: 1 });
            let rows = super::super::threads::rows_text(terminal.backend().buffer(), inner);
            rows.into_iter().skip_while(|r| r.trim().is_empty()).collect()
        }

        /// Where `rows` are in [`Driver::whole`]: its line at the top row.
        fn at(&self, rows: &[String]) -> usize {
            let whole = self.whole();
            let found: Vec<usize> = (0..=whole.len().saturating_sub(rows.len())).filter(|&i| whole[i..i + rows.len()] == *rows).collect();
            assert_eq!(found.len(), 1, "the rows once in the whole: {found:?}\n{}", rows.join("\n"));
            found[0]
        }

        /// The first line of message `ts` in [`Driver::whole`] (its header) and its last.
        fn lines_of(&self, first: &str, last: &str) -> (usize, usize) {
            let whole = self.whole();
            let at = |s: &str| whole.iter().position(|r| r.contains(s)).unwrap_or_else(|| panic!("{s} drawn"));
            (at(first), at(last))
        }

        fn selected(&self) -> Option<String> {
            self.pane.selected().cloned()
        }

        /// `intent` pushed, then frames every 16 ms for 200 ms: the line at the top row as the intent's draw shows it,
        /// then at each frame; the target asserted the same at every frame (no frame moves it: one glide).
        fn glide(&mut self, intent: Intent<String>) -> Vec<usize> {
            let rows = self.push(intent);
            let target = self.pane.view.target().clone();
            let mut tops = vec![self.at(&rows)];
            for _ in 0..12 {
                let rows = self.wait(16);
                tops.push(self.at(&rows));
                assert_eq!(self.pane.view.target(), &target, "no frame moves the target");
            }
            tops
        }

        /// What the harness in `threads` sees, with the tall message `tall`.
        fn seen(&self, text: Vec<String>, tall: &str) -> super::super::threads::OnScreen {
            let shown = |ts: Option<&String>| ts.is_some_and(|ts| self.pane.rows.iter().flatten().any(|r| r == ts));
            let selected = self.pane.selected().cloned();
            super::super::threads::OnScreen {
                text,
                top: None,
                at_top: self.pane.at_top(),
                at_end: self.pane.view.target() == &Pos::Following,
                tall_shown: shown(Some(&tall.to_string())),
                tall_selected: selected.as_deref() == Some(tall),
                selection_shown: shown(selected.as_ref()),
            }
        }

        /// The harness's [`Act`](super::super::threads::Act) done, then drawn.
        fn act(&mut self, act: super::super::threads::Act, tall: &str) -> super::super::threads::OnScreen {
            use super::super::threads::Act;
            let rows = match act {
                Act::Draw => self.draw(),
                Act::Wheel(n) | Act::Line(n) => self.push(Intent::Lines(n)),
                Act::Key(n) => self.push(Intent::Step(n)),
                Act::Half(n) => self.push(Intent::Half(n)),
                Act::Wait(ms) => self.wait(ms),
                // (The composer grows.)
                Act::Rewrap => {
                    self.h -= 1;
                    self.draw()
                }
                Act::Arrive => {
                    let mut arrived = msg("1800000000.000000", "U1", "brand new");
                    if self.pane.thread {
                        arrived.thread_ts = self.t.messages.first().map(|m| m.ts.clone());
                    }
                    self.t.upsert(arrived);
                    self.draw()
                }
            };
            self.seen(rows, tall)
        }
    }

    /// The ts of message `k` of [`conversation`].
    fn at(k: usize) -> String {
        format!("{}.000000", 1_700_000_000 + 600 * k)
    }

    /// Lines "`prefix` 01" to "`prefix` `n`".
    fn numbered_lines(prefix: &str, n: usize) -> String {
        (1..=n).map(|i| format!("{prefix} {i:02}")).collect::<Vec<_>>().join("\n")
    }

    /// A conversation by one person, ten minutes apart (each message under its own header, a blank row between two):
    /// the messages' texts, oldest first ([`at`] their ts).
    fn conversation(texts: &[String]) -> (Workspace, Timeline) {
        let mut ws = Workspace::default();
        ws.users.insert("U1".into(), slack_core::types::User { id: "U1".into(), name: "ann".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        for (k, text) in texts.iter().enumerate() {
            t.upsert(msg(&at(k), "U1", text));
        }
        (ws, t)
    }

    /// `text` `n` times, numbered ("`text` 1", …).
    fn short(text: &str, n: usize) -> Vec<String> {
        (1..=n).map(|k| format!("{text} {k}")).collect()
    }

    /// The lines at the top row over a glide (`tops`, a frame every 16 ms) approach one place and stay: never past it,
    /// never back; there by 160 ms; and (`glides`) not there at once.
    fn one_glide(tops: &[usize], glides: bool, what: &str) {
        let end = *tops.last().unwrap();
        let gap = |t: usize| t.abs_diff(end);
        for (n, pair) in tops.windows(2).enumerate() {
            assert!(gap(pair[1]) <= gap(pair[0]), "{what}: frame {} goes back: {tops:?}", n + 1);
            assert!((pair[0] <= end) == (pair[1] <= end) || pair[1] == end, "{what}: frame {} goes past: {tops:?}", n + 1);
        }
        assert_eq!(tops[10], end, "{what}: there by 160 ms: {tops:?}");
        if glides {
            assert_ne!(tops[0], end, "{what}: it glides, not there at once: {tops:?}");
        }
    }

    #[test]
    fn screen_minus_five_above_one_liner() {
        // The view 20 rows: a message 15 lines tall (its header and 14), a one-liner under it, then one of 11 lines.
        let mut texts = short("before", 8);
        texts.extend([numbered_lines("tall", 14), "the one-liner".into(), numbered_lines("last", 10)]);
        let (ws, t) = conversation(&texts);
        let (tall, one, last) = (at(8), at(9), at(10));
        let mut d = Driver::new(ws, t, false, 22);
        d.draw();
        // From the newest, ↑ (its end on screen, so is the one-liner and five lines of the tall one).
        d.step(-1);
        assert_eq!(d.selected(), Some(last.clone()), "nothing selected: ↑ takes the bottom message");
        let (tall_top, _) = d.lines_of("tall 01", "tall 14");
        let tall_top = tall_top - 1;
        let mut focus = vec![];
        let rows = d.draw();
        let was = d.at(&rows);
        for n in 0..5 {
            let tops = d.glide(Intent::Step(-1));
            one_glide(&tops, false, "↑");
            assert!(tops[0] != tall_top && *tops.last().unwrap() != tall_top, "never its start at the top (a snap to it): {tops:?}");
            if focus.last() != d.selected().as_ref() {
                focus.push(d.selected().unwrap());
            }
            if n < 2 {
                assert!(tops.iter().all(|&t| t == was), "press {n}: onto the one-liner, then the tall one, its end on screen: the view stays: {tops:?}");
            }
        }
        assert_eq!(focus, vec![one.clone(), tall.clone(), at(7)], "↑: the one-liner, the tall one (read upward), the one before");
        // And down again: one message on per press, never back.
        let mut focus = vec![d.selected().unwrap()];
        for _ in 0..6 {
            one_glide(&d.glide(Intent::Step(1)), false, "↓");
            if focus.last() != d.selected().as_ref() {
                focus.push(d.selected().unwrap());
            }
        }
        assert_eq!(focus, vec![at(7), tall, one, last], "↓: one message per press, none twice");
    }

    #[test]
    fn ends_one_line_above_bottom() {
        // A tall message, its last line on the row above the bottom one (a blank row there), the next message under.
        let mut texts = short("before", 4);
        texts.extend([numbered_lines("tall", 30), "next one".into()]);
        texts.extend(short("after", 6));
        let (ws, t) = conversation(&texts);
        let mut d = Driver::new(ws, t, false, 22);
        d.draw();
        let rows = d.select(&at(4));
        let (top, (_, end)) = (d.at(&rows), d.lines_of("tall 01", "tall 30"));
        let rows = d.push(Intent::Lines(end as isize - 18 - top as isize));
        assert_eq!(rows.iter().position(|r| r.contains("tall 30")), Some(18), "its end one row above the bottom:\n{}", rows.join("\n"));
        assert_eq!(d.selected(), Some(at(4)), "still selected");
        let was = d.at(&rows);
        let tops = d.glide(Intent::Step(1));
        one_glide(&tops, true, "↓");
        assert_eq!(d.selected(), Some(at(5)), "one press: the next message");
        assert_eq!(*tops.last().unwrap(), was + 2, "the view goes the least that shows it (its two lines)");
    }

    #[test]
    fn three_short_below_tall_one_focus_per_press() {
        let mut texts = short("before", 4);
        texts.push(numbered_lines("tall", 30));
        texts.extend(short("short", 3));
        let (ws, t) = conversation(&texts);
        let mut d = Driver::new(ws, t, false, 22);
        d.draw();
        d.select(&at(4));
        // Read down through it, then the three short ones: one press each, each shown with no more than it.
        let mut presses = 0;
        while d.selected() == Some(at(4)) {
            d.step(1);
            presses += 1;
            assert!(presses < 20);
        }
        assert!(presses > 2, "walked through it first");
        for k in 5..=7 {
            if k > 5 {
                d.step(1);
            }
            let rows = d.draw();
            assert_eq!(d.selected(), Some(at(k)), "one press, one message on");
            assert!(rows.iter().any(|r| r.contains(&format!("short {}", k - 4))), "it shows");
            if k < 7 {
                assert!(!rows.iter().any(|r| r.contains(&format!("short {}", k - 3))), "the one after it does not yet:\n{}", rows.join("\n"));
            }
        }
        // And back up: one press each, the tall one from its end.
        for k in [6, 5, 4] {
            let rows = d.step(-1);
            assert_eq!(d.selected(), Some(at(k)), "↑: one press, one message back");
            if k == 4 {
                assert!(rows.iter().any(|r| r.contains("tall 30")), "the tall one entered from its end");
            }
        }
    }

    #[test]
    fn up_into_tall_enters_from_end() {
        let mut texts = short("before", 3);
        texts.push(numbered_lines("tall", 40));
        texts.extend(short("after", 8));
        for thread in [false, true] {
            let (ws, mut t) = conversation(&texts);
            if thread {
                for m in &mut t.messages {
                    m.thread_ts = Some(at(0));
                }
            }
            let mut d = Driver::new(ws, t, thread, 22);
            d.draw();
            d.select(&at(4));
            let rows = d.step(-1);
            assert_eq!(d.selected(), Some(at(3)), "thread {thread}: onto the tall one");
            assert!(rows[0].contains("tall 38") && rows.iter().any(|r| r.contains("tall 40")), "thread {thread}: entered from its end:\n{}", rows.join("\n"));
            assert!(!rows.iter().any(|r| r.contains("tall 01")), "thread {thread}: not its start");
        }
    }

    #[test]
    fn each_cause_is_one_glide() {
        // Sixty messages of three lines (a header, two of text, a blank row: four rows each) in a view of 20, in the
        // conversation and in the thread pane.
        let texts: Vec<String> = (0..60).map(|k| format!("message {k:02}\nits second line {k:02}")).collect();
        for thread in [false, true] {
            let (ws, mut t) = conversation(&texts);
            if thread {
                for m in &mut t.messages {
                    m.thread_ts = Some(at(0));
                }
            }
            let mut d = Driver::new(ws, t, thread, 22);
            d.draw();
            d.push(Intent::Lines(-100));
            d.step(-1);
            // 1: ↑ from the top message, cut by the view's top (a walk), ↓ from the bottom one, cut by its bottom.
            let top = d.pane.rows.iter().flatten().next().cloned().unwrap();
            d.pane.push(Intent::Focus(top));
            d.push(Intent::Lines(2));
            one_glide(&d.glide(Intent::Step(-1)), true, &format!("thread {thread}, 1: ↑"));
            let bottom = d.pane.rows.iter().flatten().last().cloned().unwrap();
            d.pane.push(Intent::Focus(bottom));
            d.push(Intent::Lines(-2));
            one_glide(&d.glide(Intent::Step(1)), true, &format!("thread {thread}, 1: ↓"));
            // 4, 5: Ctrl+U/D and PgUp/PgDn (both half a view).
            one_glide(&d.glide(Intent::Half(-1)), true, &format!("thread {thread}, 4: Ctrl+U"));
            one_glide(&d.glide(Intent::Half(1)), true, &format!("thread {thread}, 4: Ctrl+D"));
            // 3: Home (a long jump: one view short, then the glide), End.
            one_glide(&d.glide(Intent::Edge(Edge::Top)), true, &format!("thread {thread}, 3: Home"));
            one_glide(&d.glide(Intent::Newest), true, &format!("thread {thread}, 3: End"));
            // 16: a search hit far up (`select`); 9: sending (`to_bottom`: back to the newest).
            one_glide(&d.glide(Intent::Reveal(at(10), Edge::Top)), true, &format!("thread {thread}, 16: a search hit"));
            assert_eq!(d.selected(), Some(at(10)));
            one_glide(&d.glide(Intent::Newest), true, &format!("thread {thread}, 9: sending"));
        }
        // 10 (the conversation only): opened again with the unread part above the view: to the "— new —" line.
        let (ws, t) = conversation(&texts);
        let mut d = Driver::new(ws, t, false, 22);
        d.draw();
        d.pane.reset();
        d.pane.new_since = Some(at(30));
        d.pane.push(Intent::JumpNew);
        let rows = d.draw();
        let tops = std::iter::once(d.at(&rows)).chain((0..12).map(|_| {
            let rows = d.wait(16);
            d.at(&rows)
        })).collect::<Vec<_>>();
        one_glide(&tops, true, "10: the jump to the new line");
        assert!(d.draw()[0].contains("new"), "the line at the top");
    }

    /// What [`glide_with_a_change`] saw: the rows at the end, the line at the top row at each frame from the change on,
    /// whether the target stayed the same (anchored: the same message and line), where it is after, and whether the glide
    /// went on through the change.
    struct Changed {
        rows: Vec<String>,
        tops: Vec<usize>,
        same: bool,
        target: Pos<String>,
        went_on: bool,
    }

    /// `n` messages of three lines (a header, two of text) and a view of 20, scrolled `up` lines from the newest,
    /// gliding half a view up (`older`: messages 20 on loaded, more to load); 60 ms in, `change` happens: a draw takes it
    /// up, then the frames to 200 ms.
    fn glide_with_a_change(n: usize, up: isize, older: bool, change: impl FnOnce(&mut Driver)) -> Changed {
        let texts: Vec<String> = (0..n).map(|k| format!("message {k:02}\nits second line {k:02}")).collect();
        let (ws, mut t) = conversation(&texts);
        if older {
            t.messages.drain(..20);
            t.has_more = true;
        }
        let mut d = Driver::new(ws, t, false, 22);
        d.draw();
        d.push(Intent::Lines(-up));
        d.push(Intent::Half(-1));
        let target = d.pane.view.target().clone();
        for _ in 0..3 {
            d.wait(16);
        }
        d.wait(12);
        assert!(d.pane.gliding(), "still gliding at 60 ms");
        change(&mut d);
        let mut tops = vec![];
        let mut rows = d.draw();
        tops.push(d.at(&rows));
        let (same, went_on) = (d.pane.view.target() == &target, d.pane.gliding());
        let target = d.pane.view.target().clone();
        for _ in 0..9 {
            rows = d.wait(16);
            tops.push(d.at(&rows));
        }
        assert!(!d.pane.gliding(), "over by 160 ms");
        Changed { rows, tops, same, target, went_on }
    }

    #[test]
    fn content_changes_mid_glide_keep_it() {
        let end = glide_with_a_change(60, 60, false, |_| {}).rows;
        let picture = File { id: "F1".into(), name: "p.png".into(), mimetype: "image/png".into(), thumb_360: Some("https://x/t.png".into()), original_w: Some(400), original_h: Some(300), ..Default::default() };
        let changes: [(&str, Box<dyn FnOnce(&mut Driver)>); 4] = [
            ("a message below", Box::new(|d: &mut Driver| d.t.upsert(msg(&at(60), "U1", "brand new")))),
            ("a reaction", Box::new(|d: &mut Driver| {
                let m = d.t.messages.iter_mut().find(|m| m.ts == at(45)).unwrap();
                m.reactions.push(Reaction { name: "eyes".into(), users: vec!["U2".into()], count: 1 });
            })),
            ("a picture's rows", Box::new(move |d: &mut Driver| {
                let m = d.t.messages.iter_mut().find(|m| m.ts == at(40)).unwrap();
                m.files.push(picture);
            })),
            ("history above", Box::new(|_| {})),
        ];
        for (what, change) in changes {
            let older = what == "history above";
            let change: Box<dyn FnOnce(&mut Driver)> = if older {
                Box::new(|d: &mut Driver| {
                    for k in 0..20 {
                        d.t.upsert(msg(&at(k), "U1", &format!("message {k:02}\nits second line {k:02}")));
                    }
                    d.t.has_more = false;
                })
            } else {
                change
            };
            let Changed { rows, tops, same, went_on, .. } = glide_with_a_change(60, 60, older, change);
            assert!(same && went_on, "{what}: the same target, anchored, and the glide goes on");
            assert_eq!(rows.last(), end.last(), "{what}: the glide ends on the same message and line (the bottom row)");
            one_glide(&[&tops[..], &[*tops.last().unwrap(); 2]].concat(), false, what);
            assert!(tops.windows(2).all(|p| p[0].abs_diff(p[1]) <= 4), "{what}: no jump: {tops:?}");
        }
    }

    #[test]
    fn rewrap_mid_glide_snaps() {
        for (what, wider) in [("shorter", false), ("narrower", true)] {
            let Changed { rows, tops, went_on, .. } = glide_with_a_change(60, 60, false, |d| {
                if wider {
                    d.w = 50;
                } else {
                    d.h = 20;
                }
            });
            assert!(!went_on && tops.iter().all(|t| *t == tops[0]), "{what}: at the target at once, nothing glides on: {tops:?}");
            assert!(rows.iter().all(|r| r.chars().count() == rows[0].chars().count()), "{what}: no stale rows");
        }
    }

    #[test]
    fn click_mid_glide_hits_drawn_row() {
        let texts: Vec<String> = (0..60).map(|k| format!("message {k:02}\nits second line {k:02}")).collect();
        let (ws, t) = conversation(&texts);
        let mut d = Driver::new(ws, t, false, 22);
        d.draw();
        d.push(Intent::Edge(Edge::Top));
        let rows = d.wait(48);
        assert!(d.pane.gliding(), "mid-glide");
        // The row of a message drawn now (not where the view goes).
        let row = rows.iter().position(|r| r.contains("its second line")).unwrap();
        let k: usize = rows[row].trim().rsplit(' ').next().unwrap().parse().unwrap();
        assert!(d.pane.click(5, d.pane.area.y + 1 + row as u16));
        d.draw();
        assert_eq!(d.selected(), Some(at(k)), "the message drawn under the pointer: message {k}");
    }

    #[test]
    fn a_frame_draws_a_pane_that_does_not_glide_as_built() {
        // The conversation and a thread both drawn; one glides: a frame (nothing happened but time) builds neither again.
        let texts: Vec<String> = (0..60).map(|k| format!("message {k:02}\nits second line {k:02}")).collect();
        let (ws, t) = conversation(&texts);
        let mut d = Driver::new(ws, t, false, 22);
        d.draw();
        let built = d.pane.builds;
        assert!(!d.pane.gliding());
        let now = d.pane.clock.unwrap() + Duration::from_millis(16);
        d.pane.clock = Some(now);
        d.pane.glide_frame(now);
        d.draw();
        assert_eq!(d.pane.builds, built, "not gliding, drawn on a frame: the lines as built");
        d.draw();
        assert_eq!(d.pane.builds, built + 1, "an event's draw builds afresh");
        // A pane that was never drawn has nothing to draw again: it builds.
        let mut fresh = MessagePane::default();
        fresh.glide_frame(now);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 22)).unwrap();
        terminal.draw(|f| fresh.draw(f, f.area(), &Here::alone(&d.ws), "t", Some(&d.t), true, &d.media)).unwrap();
        assert_eq!(fresh.builds, 1);
    }

    #[test]
    fn anchor_deleted_mid_glide() {
        // The message the view is anchored to (on its bottom row) deleted mid-glide; then the selected one.
        let mut gone = String::new();
        // (Far up a long conversation: what is built is the messages around the view, not the newest ones.)
        let Changed { tops, same, target, went_on, .. } = glide_with_a_change(300, 600, false, |d| {
            let Pos::At { item, .. } = d.pane.view.target().clone() else { panic!("anchored") };
            d.t.remove(&item);
            gone = item;
        });
        assert!(!same && went_on, "anchored to a message still there, the glide going on");
        let k = (0..300).find(|k| at(*k) == gone).unwrap();
        assert!(matches!(&target, Pos::At { item, .. } if [at(k - 1), at(k + 1)].contains(item)), "the message beside it: {target:?}");
        one_glide(&[&tops[..], &[*tops.last().unwrap(); 2]].concat(), false, "the anchor deleted: one glide, to its end");
        assert!(tops.windows(2).all(|p| p[0].abs_diff(p[1]) <= 4), "no jump: {tops:?}");
        let texts: Vec<String> = (0..60).map(|k| format!("message {k:02}\nits second line {k:02}")).collect();
        let (ws, t) = conversation(&texts);
        let mut d = Driver::new(ws, t, false, 22);
        d.draw();
        d.step(-1);
        d.push(Intent::Half(-1));
        d.wait(48);
        let selected = d.selected().unwrap();
        let k = (0..60).find(|k| at(*k) == selected).unwrap();
        d.t.remove(&selected);
        d.draw();
        assert_eq!(d.selected(), Some(at(k - 1)), "the selection falls to the message above ({gone} went first)");
        d.wait(200);
        assert!(!d.pane.gliding());
    }

    #[test]
    fn a_message_taller_than_the_view_scrolls_line_by_line() {
        use super::super::threads::{Act, steps_and_changes_on_tall, wheel_through_tall};
        for thread in [false, true] {
            let (ws, t, tall) = tall_in(thread);
            let mut d = Driver::new(ws, t, thread, 22);
            let mut act = |d: &mut Driver, act: Act| d.act(act, &tall);
            act(&mut d, Act::Draw);
            d.pane.select(Some(tall.clone()));
            act(&mut d, Act::Draw);
            act(&mut d, Act::Wait(200));
            wheel_through_tall(&mut d, &mut act);
            // Back onto it from its start, by the keys; then its end on screen, a re-wrap and a message coming in.
            d.pane.select(Some(tall.clone()));
            act(&mut d, Act::Draw);
            act(&mut d, Act::Wait(200));
            steps_and_changes_on_tall(&mut d, &mut act, "tall 01", "tall 40", true);
            // A click on it while only its end shows (the next one selected): the view stays.
            act(&mut d, Act::Key(1));
            let before = act(&mut d, Act::Wait(200));
            let row = d.pane.rows.iter().position(|r| r.as_ref() == Some(&tall)).expect("its end on screen") as u16;
            assert!(d.pane.click(5, d.pane.area.y + 1 + row));
            let after = act(&mut d, Act::Draw);
            assert_eq!((after.tall_selected, &after.text), (true, &before.text), "thread {thread}: clicked, the view stays");
            // Shift+↑ one line, at once; Ctrl+D half a view, glided there; the selection stays on screen.
            let up = act(&mut d, Act::Line(-1));
            assert_eq!(up.text[1..], after.text[..after.text.len() - 1], "thread {thread}: one line up, at once");
            let half = act(&mut d, Act::Half(1));
            assert_eq!(half.text, up.text, "thread {thread}: the glide starts where the view is");
            let half = act(&mut d, Act::Wait(200));
            let n = up.text.len() / 2;
            assert_eq!(half.text[..half.text.len() - n], up.text[n..], "thread {thread}: half a view down");
            assert!(half.tall_selected && half.selection_shown, "thread {thread}: still on it");
        }
    }

    /// A conversation of `n` messages by one person, a second apart ("message 001", …; `text` after each number).
    fn numbered(n: usize, text: &str) -> (Workspace, Timeline) {
        let mut ws = Workspace::default();
        // (Where each move goes, at once: the glides have tests of their own.)
        ws.settings.messages.smooth_scrolling = false;
        ws.users.insert("U1".into(), slack_core::types::User { id: "U1".into(), name: "ann".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        for k in 1..=n {
            t.upsert(msg(&format!("{}.000000", 1_700_000_000 + k), "U1", &format!("message {k:03}{text}")));
        }
        (ws, t)
    }

    #[test]
    fn the_selection_follows_a_scroll_onto_the_screen() {
        let (ws, mut t) = numbered(200, "");
        let order = |t: &Timeline| -> Vec<String> { shown_messages(t, false).map(|m| m.ts.clone()).collect() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 22)).unwrap();
        let mut pane = MessagePane::default();
        let mut draw = |pane: &mut MessagePane, t: &Timeline| {
            terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(t), true, &media)).unwrap();
        };
        let on_screen = |pane: &MessagePane| -> Vec<String> {
            let mut v: Vec<String> = pane.rows.iter().flatten().cloned().collect();
            v.dedup();
            v
        };
        draw(&mut pane, &t);
        pane.pick(order(&t).last().unwrap().clone());
        draw(&mut pane, &t);
        // A page up: the selection was below the view, it goes to the bottom message on screen.
        pane.push(Intent::Lines(-40));
        draw(&mut pane, &t);
        let shown = on_screen(&pane);
        assert_eq!(pane.selected(), shown.last(), "the bottom one");
        // The next ↑ moves from there; the view stays.
        let before = pane.rows.clone();
        pane.push(Intent::Step(-1));
        draw(&mut pane, &t);
        assert_eq!(pane.rows, before, "the view does not jump");
        assert_eq!(pane.selected(), shown.get(shown.len() - 2), "the one above it");
        // A page down: the selection above the view goes to the top message on screen, and ↓ moves from there.
        pane.push(Intent::Lines(30));
        draw(&mut pane, &t);
        let shown = on_screen(&pane);
        assert_eq!(pane.selected(), shown.first(), "the top one");
        let before = pane.rows.clone();
        pane.push(Intent::Step(1));
        draw(&mut pane, &t);
        assert_eq!((pane.rows.clone(), pane.selected()), (before, shown.get(1)), "↓: the next one, the view stays");
        // A scroll that leaves the selection on screen leaves it where it is.
        let kept = pane.selected().cloned();
        pane.push(Intent::Lines(-3));
        draw(&mut pane, &t);
        assert_eq!(pane.selected().cloned(), kept, "still on screen: not moved");
        // Back to the newest (sending does it): a selection left above goes with it, onto the newest.
        pane.to_bottom();
        draw(&mut pane, &t);
        assert_eq!(pane.selected(), order(&t).last(), "the newest");
        // A message arriving is not a scroll: a selection still on screen stays put, the view follows the newest.
        pane.push(Intent::Step(-5));
        draw(&mut pane, &t);
        let kept = pane.selected().cloned();
        t.upsert(msg("1700000201.000000", "U1", "message 201"));
        draw(&mut pane, &t);
        assert_eq!(pane.selected().cloned(), kept, "the arrival leaves it");
        assert_eq!(on_screen(&pane).last().map(String::as_str), Some("1700000201.000000"), "and shows");
        assert_eq!(pane.kept_selection(order(&t).last().map(String::as_str)), kept, "on screen: where you are");
        // Enough of them to push it off: left where it is (never moved onto a message nobody picked, nor dropped); the
        // history keeps the newest even so (VY16 I1: left behind); still following.
        for k in 202..=240 {
            t.upsert(msg(&format!("{}.000000", 1_700_000_000 + k), "U1", &format!("message {k}")));
        }
        draw(&mut pane, &t);
        assert_eq!(pane.selected().cloned(), kept, "left where it is");
        assert_eq!(pane.kept_selection(order(&t).last().map(String::as_str)), None);
        assert_eq!(on_screen(&pane).last().map(String::as_str), Some("1700000240.000000"), "following the newest");
    }

    #[test]
    fn with_nothing_selected_a_scroll_selects_nothing_until_a_key() {
        // Nothing selected stands for the newest; scrolled, still nothing (no rule picks one at a draw); ↑ then takes the
        // bottom message on screen, and the view stays.
        let (ws, t) = numbered(200, "");
        let order: Vec<String> = shown_messages(&t, false).map(|m| m.ts.clone()).collect();
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 22)).unwrap();
        let mut pane = MessagePane::default();
        let mut draw = |pane: &mut MessagePane| {
            terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), true, &media)).unwrap();
        };
        draw(&mut pane);
        draw(&mut pane);
        assert_eq!(pane.selected().cloned(), None, "no scroll: still none");
        pane.push(Intent::Lines(-2));
        pane.push(Intent::Lines(2));
        draw(&mut pane);
        assert_eq!(pane.selected().cloned(), None, "back where it was: none");
        pane.push(Intent::Lines(-40));
        draw(&mut pane);
        assert_eq!(pane.selected().cloned(), None, "scrolled: still none");
        let bottom = pane.rows.last().cloned().flatten();
        let before = pane.rows.clone();
        pane.push(Intent::Step(-1));
        draw(&mut pane);
        assert_eq!((&pane.rows, pane.selected().cloned()), (&before, bottom), "↑: the bottom one, the view stays");
        // A pane without the focus (the wheel over it, PgUp from the composer) gets no selection from a scroll.
        let mut other = MessagePane::default();
        terminal.draw(|f| other.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        other.push(Intent::Lines(-3));
        terminal.draw(|f| other.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        assert_eq!((other.selected().cloned(), other.kept_selection(order.last().map(String::as_str))), (None, None), "unfocused: none");
    }

    #[test]
    fn a_pane_without_the_focus_brings_a_selection_put_there_into_view() {
        let (ws, t) = numbered(200, "");
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 22)).unwrap();
        let mut pane = MessagePane::default();
        let mut draw = |pane: &mut MessagePane| {
            terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        };
        draw(&mut pane);
        // (The conversation behind a thread opened again: its selection put back there.)
        let far = t.messages[20].ts.clone();
        pane.select(Some(far.clone()));
        draw(&mut pane);
        assert!(pane.rows.contains(&Some(far.clone())), "on screen");
        // And the wheel over it carries the selection along as well.
        pane.push(Intent::Lines(60));
        draw(&mut pane);
        assert!(pane.rows.contains(&pane.selected().cloned()), "followed");
        assert_ne!(pane.selected().cloned(), Some(far));
    }

    /// 200 messages that take one row 100 wide and two or three 40 wide.
    fn wrapping() -> (Workspace, Timeline) {
        numbered(200, ", which is long enough to need a second row in a narrow pane")
    }

    /// Draw `pane` `width`×`height`.
    fn draw_at(pane: &mut MessagePane, ws: &Workspace, t: &Timeline, width: u16, height: u16, focused: bool) {
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(ws), "t", Some(t), focused, &media)).unwrap();
    }

    #[test]
    fn a_rewrap_keeps_a_following_pane_following() {
        // Narrower (a thread opened beside, a resize) or shorter (the composer grows), focused or not.
        for focused in [true, false] {
            let (ws, mut t) = wrapping();
            let draw = |pane: &mut MessagePane, t: &Timeline, w: u16, h: u16, focused: bool| draw_at(pane, &ws, t, w, h, focused);
            let mut pane = MessagePane::default();
            draw(&mut pane, &t, 100, 22, true);
            let mut shown: Vec<String> = pane.rows.iter().flatten().cloned().collect();
            shown.dedup();
            let top = shown[1].clone();
            pane.pick(top.clone());
            draw(&mut pane, &t, 100, 22, true);
            assert!((pane.view.target() == &Pos::Following), "following before");
            draw(&mut pane, &t, 40, 22, focused);
            assert!((pane.view.target() == &Pos::Following), "focused {focused}: still following");
            assert_eq!(pane.selected(), Some(&top), "the selection left where it was, not moved");
            assert_eq!(pane.kept_selection(Some("1700000200.000000")), None, "left behind: the history keeps the newest");
            t.upsert(msg("1700000201.000000", "U1", "message 201 arrived"));
            draw(&mut pane, &t, 40, 22, focused);
            assert!(pane.rows.contains(&Some("1700000201.000000".into())), "focused {focused}: the arrival shows");
            assert_eq!(pane.selected(), Some(&top), "and the selection stays left (not dropped)");
            draw(&mut pane, &t, 40, 12, focused);
            assert!((pane.view.target() == &Pos::Following) && pane.selected() == Some(&top), "shorter: the same");
            // Your next scroll carries it along again.
            pane.push(Intent::Lines(-3));
            draw(&mut pane, &t, 40, 12, focused);
            assert!(pane.rows.contains(&pane.selected().cloned()), "a scroll: on screen again");
        }
    }

    #[test]
    fn a_rewrap_brings_the_selection_back_into_a_pane_scrolled_up() {
        // Scrolled up 30 lines, then narrower (a thread opened beside): whichever message on screen was selected, it
        // stays on screen (it keeps its row, when the bottom edge alone would push it off).
        // Narrower, and narrower and shorter at once (a resize; a thread opened while the composer is tall).
        let (ws, t) = wrapping();
        let draw = |pane: &mut MessagePane, w: u16, h: u16| draw_at(pane, &ws, &t, w, h, true);
        let mut pane = MessagePane::default();
        draw(&mut pane, 100, 22);
        pane.push(Intent::Lines(-30));
        draw(&mut pane, 100, 22);
        let mut shown: Vec<String> = pane.rows.iter().flatten().cloned().collect();
        shown.dedup();
        assert_eq!(shown.len(), 20);
        for (w, h) in [(50, 22), (40, 12)] {
            for ts in &shown {
                let mut pane = MessagePane::default();
                draw(&mut pane, 100, 22);
                pane.push(Intent::Lines(-30));
                draw(&mut pane, 100, 22);
                pane.pick(ts.clone());
                draw(&mut pane, 100, 22);
                let bottom = pane.rows.last().cloned();
                draw(&mut pane, w, h);
                assert_eq!(pane.selected(), Some(ts), "{w}×{h} {ts}: the same message selected");
                assert!(pane.rows.contains(&Some(ts.clone())), "{w}×{h} {ts}: and on screen");
                assert!((pane.view.target() != &Pos::Following), "{w}×{h} {ts}: not following");
                // (One the bottom edge keeps on screen: the bottom row as it was.)
                if h == 22 && pane.rows.iter().position(|r| r.as_ref() == Some(ts)).is_some_and(|r| r > 12) {
                    assert_eq!(pane.rows.last().cloned(), bottom, "{w}×{h} {ts}: the bottom row kept");
                }
            }
        }
    }

    #[test]
    fn scrolling_while_editing_stays() {
        // Editing message 198 from the composer (the pane without the focus): selected and being edited.
        let (ws, t) = numbered(200, "");
        let draw = |pane: &mut MessagePane, height: u16| draw_at(pane, &ws, &t, 60, height, false);
        let mut pane = MessagePane::default();
        draw(&mut pane, 22);
        let x = "1700000198.000000".to_string();
        pane.pick(x.clone());
        pane.editing = Some(x.clone());
        draw(&mut pane, 22);
        // PgUp from the composer, to look something up; then any redraw (a tick, the next key).
        pane.push(Intent::Lines(-40));
        draw(&mut pane, 22);
        let after = pane.rows.clone();
        draw(&mut pane, 22);
        assert_eq!(pane.rows, after, "the view stays where PgUp put it");
        assert_eq!(pane.editing.as_ref(), Some(&x), "still editing it");
        // The composer gains a row while you type (a re-wrap): the edit does not pull the view back either.
        draw(&mut pane, 21);
        assert!(!pane.rows.contains(&Some(x.clone())), "the edited message still off screen");
        assert_eq!(pane.rows.last(), after.last(), "the view where it was");
    }

    #[test]
    fn a_menu_opens_at_the_message() {
        let mut pane = MessagePane { area: Rect::new(10, 5, 40, 12), ..Default::default() };
        pane.rows = vec![None, Some("1.0".into()), Some("2.0".into()), Some("2.0".into())];
        assert_eq!(pane.spot("2.0"), (11 + super::GUTTER + 2, 8), "its first row, past the gutter");
        assert_eq!(pane.spot("9.0"), (11 + 38 / 3, 6 + 10 / 3), "not on screen: inside the pane");
    }

    #[test]
    fn building_from_any_message_matches_the_whole() {
        let mut ws = Workspace::default();
        ws.users.insert("U1".into(), slack_core::types::User { id: "U1".into(), name: "ann".into(), ..Default::default() });
        ws.users.insert("U2".into(), slack_core::types::User { id: "U2".into(), name: "bob".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        // Groups, a gap past the group window, a day change, a system message and a hidden reply.
        let day = 86_400.0;
        let at = |secs: f64, user: &str, text: &str| msg(&format!("{secs:.6}"), user, text);
        let mut join = at(1_700_000_040.0 + day, "U2", "<@U2> has joined the channel");
        join.subtype = Some("channel_join".into());
        let mut reply = at(1_700_000_055.0 + day, "U1", "a reply");
        reply.thread_ts = Some(format!("{:.6}", 1_700_000_000.0 + day));
        for m in [
            at(1_700_000_000.0, "U1", "one"),
            at(1_700_000_010.0, "U1", "grouped with one"),
            at(1_700_000_020.0, "U2", "bob speaks"),
            at(1_700_004_000.0, "U2", "bob again, much later"),
            at(1_700_000_000.0 + day, "U1", "the next day"),
            at(1_700_000_030.0 + day, "U1", "and more"),
            join,
            at(1_700_000_050.0 + day, "U2", "after joining"),
            reply,
            at(1_700_000_060.0 + day, "U2", "last"),
        ] {
            t.upsert(m);
        }
        let whole = plain(&build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Off).0);
        assert!(whole.iter().filter(|l| l.starts_with('─')).count() >= 2 && whole.iter().any(|l| l.contains("has joined")), "{whole:#?}");
        assert!(!whole.iter().any(|l| l.contains("a reply")), "replies stay in their thread");
        let shown = shown_messages(&t, false).count();
        assert_eq!(shown, 9);
        for from in 0..=shown {
            let (lines, owners, _) = build_lines_from(&ws, &t, from, 40, false, &|_, _| None, Avatars::Off);
            let part = plain(&lines);
            assert!(whole.ends_with(&part), "from {from}: {part:#?}\nis not the end of\n{whole:#?}");
            assert_eq!(lines.len(), owners.len());
        }
    }

    #[test]
    fn avatar_before_the_author() {
        let mut ws = Workspace::default();
        let mut bob = slack_core::types::User { id: "U2".into(), name: "bob".into(), ..Default::default() };
        bob.profile.image_48 = Some("https://avatars.slack-edge.com/x_48.png".into());
        ws.users.insert("U2".into(), bob);
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1.0", "U2", "one"));
        t.upsert(msg("2.0", "U2", "two"));
        let (lines, _, slots) = build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Pictures);
        let header = plain(&lines).into_iter().position(|l| l.contains("bob")).unwrap();
        assert!(plain(&lines)[header].starts_with("BO bob"), "the initials, under the picture: {:?}", plain(&lines)[header]);
        assert_eq!(slots.len(), 1, "grouped messages share one header and one picture");
        assert_eq!((slots[0].line, slots[0].col, slots[0].size, slots[0].file.id.as_str()), (header, 0, (2, 1), "avatar:U2:x_48.png"));
        let (off, _, none) = build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Off);
        assert!(none.is_empty());
        assert!(plain(&off).iter().any(|l| l.starts_with("bob")), "turned off: nothing before the name");
        let (lines, _, none) = build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Initials);
        assert!(none.is_empty() && plain(&lines).iter().any(|l| l.starts_with("BO bob")), "no graphics: the initials alone");
    }

    #[test]
    fn author_line_shows_the_status_emoji() {
        let mut ws = Workspace::default();
        let mut bob = slack_core::types::User { id: "U2".into(), name: "bob".into(), ..Default::default() };
        (bob.profile.status_emoji, bob.profile.status_text) = (":palm_tree:".into(), "Vacationing".into());
        ws.users.insert("U2".into(), bob.clone());
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1.0", "U2", "one"));
        let rows = plain(&build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Off).0);
        let header = rows.iter().find(|l| l.starts_with("bob")).unwrap();
        assert_eq!(header, &format!("bob 🌴  {}", time_label(&ws, 1.0)), "name, the emoji, then the time");
        // A custom emoji status is a picture over two blank cells, after the initials and the name.
        ws.custom_emoji.insert("piggy".into(), "https://emoji.slack-edge.com/T1/piggy/b77.png".into());
        ws.number_emoji();
        ws.emoji_pictures = true;
        bob.profile.status_emoji = ":piggy:".into();
        ws.users.insert("U2".into(), bob);
        let (lines, _, slots) = build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Initials);
        let rows = plain(&lines);
        let at = rows.iter().position(|l| l.starts_with("BO bob")).unwrap();
        assert!(rows[at].starts_with("BO bob     "), "{:?}", rows[at]);
        let pics: Vec<(usize, u16, &str)> = slots.iter().map(|s| (s.line, s.col, s.file.id.as_str())).collect();
        assert_eq!(pics, [(at, 7, "emoji:piggy:b77.png")]);
    }

    #[test]
    fn initials_of_names() {
        assert_eq!(super::initials("Lena Park"), "LP");
        assert_eq!(super::initials("deploybot"), "DE");
        assert_eq!(super::initials("ann"), "AN");
        assert_eq!(super::initials("X"), "X ", "padded to two cells");
        assert_eq!(super::initials("张伟"), "张", "one wide character fills both cells");
        assert_eq!(super::initials("  "), "? ");
        assert_eq!(super::initials("émile zola"), "ÉZ");
    }

    #[test]
    fn gutter_marks_message_starts_and_own_messages() {
        let ws = Workspace { self_id: "UME".into(), ..Default::default() };
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1.0", "U2", "theirs"));
        t.upsert(msg("2.0", "U2", "theirs again"));
        t.upsert(msg("3.0", "UME", "mine\ntwo lines"));
        let (mut lines, owners, _) = build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Off);
        let own = ["3.0"].into_iter().collect();
        let authors = [("1.0", "U2"), ("2.0", "U2"), ("3.0", "UME")].into_iter().collect();
        add_gutter(&mut lines, &owners, &own, &Default::default(), &authors);
        let rows = plain(&lines);
        assert!(rows.iter().all(|r| ["▌ ", "▎ ", "▏ ", "  "].iter().any(|g| r.starts_with(g))), "every row has the gutter: {rows:?}");
        let theme = crate::tui::theme::p();
        let (theirs, mine): (Vec<usize>, Vec<usize>) = (0..lines.len()).filter(|i| rows[*i].starts_with(['▌', '▎', '▏'])).partition(|i| lines[*i].spans[0].style.add_modifier.contains(Modifier::DIM));
        // U2's header, then the start of U2's grouped second message: a heavier start each, thin and dim in U2's name colour.
        let starts: Vec<&String> = theirs.iter().map(|i| &rows[*i]).filter(|r| r.starts_with('▎')).collect();
        assert_eq!(starts.len(), 2, "{rows:?}");
        assert!(starts[1].contains("theirs again"), "a grouped message still shows where it starts: {rows:?}");
        assert!(theirs.iter().all(|i| lines[*i].spans[0].style.fg == Some(text::user_color("U2"))), "their name's colour");
        assert_eq!(mine.len(), 3, "header and both lines of our message: {rows:?}");
        assert!(rows[mine[0]].starts_with('▌') && rows[mine[1]].starts_with('▎'));
        assert!(mine.iter().all(|i| lines[*i].spans[0].style.fg == Some(theme.own)), "ours in the own colour, not dim");
        let blank = rows.iter().position(|r| r.trim().is_empty()).expect("a blank row between the two authors");
        assert!(rows[blank + 1].contains("UME") || rows[blank + 1].contains("You") || rows[blank + 1].starts_with('▌'), "{rows:?}");
    }

    #[test]
    fn groups_consecutive_messages() {
        let ws = Workspace::default();
        let t = Timeline { messages: vec![msg("1000.0", "U1", "first"), msg("1010.0", "U1", "second"), msg("1020.0", "U2", "third")], loaded: true, ..Default::default() };
        let p = plain(&build_lines(&ws, &t, 60));
        // day separator, U1 header, first, second, blank row between authors, U2 header, third
        assert_eq!(p.len(), 7, "{p:?}");
        assert_eq!(p[2], "first");
        assert_eq!(p[3], "second");
        assert_eq!(p[4], "");
        assert!(p[5].starts_with("U2"));
    }

    #[test]
    fn one_day_separator_around_system_messages() {
        let ws = Workspace::default();
        let mut join = msg("1000.0", "U1", "joined");
        join.subtype = Some("channel_join".into());
        let t = Timeline { messages: vec![join, msg("1010.0", "U2", "hello")], loaded: true, ..Default::default() };
        let (lines, owners, _) = build_lines_owned(&ws, &t, 60, false, &|_, _| None, Avatars::Off);
        let p = plain(&lines);
        assert_eq!(p.iter().filter(|l| l.contains('─')).count(), 1, "{p:?}");
        assert_eq!(owners[0], None, "the day separator belongs to no message");
    }

    #[test]
    fn image_files_reserve_rows() {
        let ws = Workspace::default();
        let mut m = msg("1000.0", "U1", "look");
        m.files = vec![File { id: "F1".into(), name: "cat.png".into(), mimetype: "image/png".into(), ..Default::default() }];
        let t = Timeline { messages: vec![m], loaded: true, ..Default::default() };
        let (lines, _, slots) = build_lines_owned(&ws, &t, 40, false, &|f, _| (f.id == "F1").then_some((20, 3)), Avatars::Off);
        // day separator, header, "look", file line, 3 reserved rows
        assert_eq!(lines.len(), 7);
        assert_eq!(slots.len(), 1);
        assert_eq!((slots[0].line, slots[0].size), (4, (20, 3)));
        // A size that cannot fit (the sizer ignored the width): text only.
        let (narrow, _, none) = build_lines_owned(&ws, &t, 10, false, &|_, _| Some((20, 3)), Avatars::Off);
        assert!(none.is_empty() && narrow.len() < 7);
    }

    #[test]
    fn edited_mark_wraps_instead_of_overflowing() {
        let ws = Workspace::default();
        let mut m = msg("1000.0", "U1", "exactly ten");
        m.edited = Some(Default::default());
        assert_eq!(plain(&message_body(&Here::alone(&ws), &m, 30, true, &|_, _| None).0), vec!["exactly ten (edited)"]);
        assert_eq!(plain(&message_body(&Here::alone(&ws), &m, 12, true, &|_, _| None).0), vec!["exactly ten", "(edited)"]);
    }

    #[test]
    fn thread_pane_day_separators() {
        let ws = Workspace::default();
        let day = 86_400.0;
        let mut parent = msg("1000000.0", "U1", "parent");
        parent.thread_ts = Some("1000000.0".into());
        let reply = |ts: f64, text: &str| {
            let mut r = msg(&format!("{ts:.1}"), "U2", text);
            r.thread_ts = Some("1000000.0".into());
            r
        };
        let t = Timeline { messages: vec![parent, reply(1_000_060.0, "same day"), reply(1_000_000.0 + 2.0 * day, "two days later"), reply(1_000_000.0 + 2.0 * day + 60.0, "and again")], loaded: true, ..Default::default() };
        let (lines, owners, _) = build_lines_owned(&ws, &t, 40, true, &|_, _| None, Avatars::Off);
        let p = plain(&lines);
        let seps: Vec<usize> = p.iter().enumerate().filter(|(_, l)| l.starts_with('─')).map(|(i, _)| i).collect();
        assert_eq!(seps.len(), 1, "one change of day among the replies: {p:?}");
        assert_eq!(owners[seps[0]], None);
        assert_eq!(p[seps[0] + 2], "two days later", "{p:?}");
        assert_eq!(p[1], "parent", "no separator above the parent: {p:?}");
        // A first reply on a later day: the separator comes after the replies rule.
        let t = Timeline { messages: vec![t.messages[0].clone(), t.messages[2].clone()], loaded: true, ..Default::default() };
        let p = plain(&build_lines_owned(&ws, &t, 40, true, &|_, _| None, Avatars::Off).0);
        assert!(p[2].starts_with(" 1 reply") && p[3].starts_with('─'), "{p:?}");
    }

    #[test]
    fn thread_mode_shows_parent_then_replies() {
        let ws = Workspace::default();
        let mut parent = msg("1000.0", "U1", "parent");
        parent.reply_count = 1;
        parent.thread_ts = Some("1000.0".into());
        let mut reply = msg("1001.0", "U2", "reply");
        reply.thread_ts = Some("1000.0".into());
        let t = Timeline { messages: vec![parent, reply], loaded: true, ..Default::default() };
        let (lines, owners, _) = build_lines_owned(&ws, &t, 30, true, &|_, _| None, Avatars::Off);
        let p = plain(&lines);
        assert_eq!(owners[2], None, "the replies rule belongs to no message");
        assert_eq!(p[1], "parent", "{p:?}");
        assert!(p[2].starts_with(" 1 reply ─"), "{p:?}");
        assert_eq!(p[4], "reply", "{p:?}");
        assert!(!p.iter().any(|l| l.starts_with("💬")), "{p:?}");
    }

    #[test]
    fn hides_thread_replies_and_shows_summary() {
        let ws = Workspace::default();
        let mut parent = msg("1000.0", "U1", "parent");
        parent.reply_count = 2;
        parent.reactions = vec![Reaction { name: "+1".into(), users: vec!["U2".into()], count: 1 }];
        let mut reply = msg("1001.0", "U2", "reply");
        reply.thread_ts = Some("1000.0".into());
        let t = Timeline { messages: vec![parent, reply], loaded: true, ..Default::default() };
        let lines = build_lines(&ws, &t, 60);
        let p = plain(&lines);
        assert!(!p.iter().any(|l| l == "reply"), "{p:?}");
        assert!(p.iter().any(|l| l.contains("👍\u{a0}1")), "the reaction (a pill)");
        let summary = p.iter().position(|l| l.starts_with("💬 2 replies")).expect("the summary");
        assert!(lines[summary].style.add_modifier.contains(Modifier::ITALIC), "in italics");
    }

    #[test]
    fn timestamps_compare_exactly() {
        assert!(ts_after("1792331652.105150", "1792331652.105149"), "one microsecond (beyond an f64 at this size)");
        assert!(!ts_after("1792331652.105149", "1792331652.105149"));
        assert!(ts_after("10.5", "10.49") && ts_after("11.0", "10.999999") && ts_after("1.0", "0000000000.000000"));
    }

    #[test]
    fn new_line_above_the_first_unread_and_newer_count() {
        let mut ws = Workspace { self_id: "UME".into(), ..Default::default() };
        for (id, name) in [("U1", "ann"), ("UME", "me")] {
            ws.users.insert(id.into(), slack_core::types::User { id: id.into(), name: name.into(), ..Default::default() });
        }
        let mut t = Timeline { loaded: true, ..Default::default() };
        let ts = |i: usize| format!("{}.000100", 1_700_000_000 + i * 60);
        for i in 0..30 {
            t.upsert(msg(&ts(i), if i == 21 { "UME" } else { "U1" }, &format!("message {i}")));
        }
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 14)).unwrap();
        let screen = |terminal: &ratatui::Terminal<ratatui::backend::TestBackend>| -> Vec<String> {
            let buf = terminal.backend().buffer();
            (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()).collect()
        };
        // Read up to message 20; 21 is our own, so the line stands above 22.
        let mut pane = MessagePane { new_since: Some(ts(20)), ..Default::default() };
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        let at = pane.rows.iter().position(|r| r.as_deref() == Some(ts(22).as_str())).expect("message 22 on screen");
        assert_eq!(pane.rows[at - 1], None);
        let rows = screen(&terminal);
        assert!(rows[at].contains(" new ") && rows[at].contains('─'), "{rows:#?}");
        assert_eq!(rows.iter().filter(|r| r.contains(" new ")).count(), 1);
        assert!(!rows[13].contains("newer"), "following the newest: no count");
        // Only our own messages after it, or a thread: no line.
        for mut pane in [MessagePane { new_since: Some(ts(20)), thread: true, ..Default::default() }, MessagePane { new_since: Some(ts(29)), ..Default::default() }] {
            terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
            assert!(!screen(&terminal).iter().any(|r| r.contains(" new ")));
        }
        // Reading further up, the bottom border counts the messages below the view.
        pane.push(Intent::Lines(-12));
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        let last = pane.rows.iter().flatten().last().cloned().unwrap();
        let below = 29 - (0..30).position(|i| ts(i) == last).unwrap();
        assert!(below > 0);
        assert!(screen(&terminal)[13].contains(&format!("↓ {below} newer")), "{:?}", screen(&terminal)[13]);
    }

    #[test]
    fn the_notes_at_the_top_go_through_tr_and_are_in_the_locale_template() {
        let template = super::super::i18n::template();
        for w in ["Loading older messages…", "— beginning of conversation —", MORE_NEW_ABOVE] {
            assert!(WORDS.contains(&w), "{w}");
            assert!(template.contains(&format!("\"{w}\" = \"\"")), "{w}");
        }
    }

    #[test]
    fn unread_starting_above_what_is_loaded_is_a_note_not_a_line() {
        let mut ws = Workspace { self_id: "UME".into(), ..Default::default() };
        ws.settings.messages.smooth_scrolling = false;
        ws.users.insert("U1".into(), slack_core::types::User { id: "U1".into(), name: "ann".into(), ..Default::default() });
        let ts = |i: usize| format!("{}.000100", 1_700_000_000 + i * 60);
        // Messages 10 to 29 loaded, more before them; read up to message 5.
        let mut t = Timeline { loaded: true, has_more: true, ..Default::default() };
        for i in 10..30 {
            t.upsert(msg(&ts(i), "U1", &format!("message {i}")));
        }
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 14)).unwrap();
        let screen = |terminal: &ratatui::Terminal<ratatui::backend::TestBackend>| -> Vec<String> {
            let buf = terminal.backend().buffer();
            (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()).collect()
        };
        let note = super::super::i18n::tr(MORE_NEW_ABOVE).into_owned();
        // Older pages on their way: no line, no note, the view waits at the newest.
        t.loading = true;
        let mut pane = MessagePane { new_since: Some(ts(5)), new_above: true, ..Default::default() };
        pane.push(Intent::JumpNew);
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        let rows = screen(&terminal);
        assert!(!rows.iter().any(|r| r.contains("─ new ─") || r.contains(&note)), "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("message 29")), "{rows:#?}");
        assert!(pane.untouched(), "the jump waits");
        // Not paged further: the note at the top, jumped to, the oldest loaded below it.
        t.loading = false;
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        let rows = screen(&terminal);
        let at = rows.iter().position(|r| r.contains(&note)).unwrap_or_else(|| panic!("{rows:#?}"));
        assert!(rows[at + 1..].iter().any(|r| r.contains("message 10")), "{rows:#?}");
        assert!(!rows.iter().any(|r| r.contains("─ new ─")), "{rows:#?}");
        assert!(!pane.untouched());
        // Marked unread here from the oldest loaded message: the line, as ever.
        let mut pane = MessagePane { new_since: Some(format!("{}.000099", 1_700_000_000 + 10 * 60)), ..Default::default() };
        pane.push(Intent::Lines(-10_000));
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        let rows = screen(&terminal);
        assert!(rows.iter().any(|r| r.contains("─ new ─")) && !rows.iter().any(|r| r.contains(&note)), "{rows:#?}");
    }

    #[test]
    fn two_row_avatars_indent_the_text() {
        let mut ws = Workspace::default();
        ws.settings.messages.large_avatars = true;
        let mut bob = slack_core::types::User { id: "U2".into(), name: "bob".into(), ..Default::default() };
        bob.profile.image_48 = Some("https://avatars.slack-edge.com/x_48.png".into());
        bob.profile.image_192 = Some("https://avatars.slack-edge.com/x_192.png".into());
        ws.users.insert("U2".into(), bob);
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1.0", "U2", "one\nmore"));
        let image = File { id: "F1".into(), name: "p.png".into(), mimetype: "image/png".into(), thumb_360: Some("https://x/t.png".into()), ..Default::default() };
        t.upsert(Message { files: vec![image], ..msg("2.0", "U2", "two") });
        let (lines, _, slots) = build_lines_owned(&ws, &t, 40, false, &|_, _| Some((10, 3)), Avatars::Pictures);
        let p = plain(&lines);
        let header = p.iter().position(|l| l.contains("bob")).unwrap();
        assert!(p[header].starts_with(" BO  bob"), "four-cell initials under the picture: {p:?}");
        assert_eq!(p[header + 1], "     one", "the picture's second row beside the first line");
        assert_eq!(lines[header + 1].spans[0].style.bg, Some(text::user_color("U2")), "the initials' second row");
        assert_eq!(p[header + 2], "     more");
        assert!(p[header + 3].starts_with("     two"), "grouped messages indented the same: {p:?}");
        assert_eq!((slots[0].line, slots[0].col, slots[0].size, slots[0].file.id.as_str()), (header, 0, (4, 2), "avatar:U2@192:x_192.png"));
        assert_eq!((slots[1].file.id.as_str(), slots[1].col), ("F1", 5), "thumbnails move with the text");
        // No text at all: a row is kept for the picture's second half.
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1.0", "U2", ""));
        t.upsert(msg("900.0", "U2", "later"));
        let p = plain(&build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Initials).0);
        let header = p.iter().position(|l| l.contains("bob")).unwrap();
        assert_eq!(p[header + 1].trim(), "", "{p:?}");
        assert!(!p[header + 2].contains("later"), "the next author group starts below it: {p:?}");
        // Pictures off: the setting does nothing.
        let p = plain(&build_lines_owned(&ws, &t, 40, false, &|_, _| None, Avatars::Off).0);
        assert!(p.iter().any(|l| l == "later"), "{p:?}");
    }

    #[test]
    fn new_line_repeats_the_header_and_comes_into_view() {
        let mut ws = Workspace { self_id: "UME".into(), ..Default::default() };
        ws.settings.messages.smooth_scrolling = false;
        ws.users.insert("U1".into(), slack_core::types::User { id: "U1".into(), name: "ann".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        // One author, a minute apart: a single group without the line.
        let ts = |i: usize| format!("{}.000100", 1_700_000_000 + i * 60);
        for i in 0..40 {
            t.upsert(msg(&ts(i), "U1", &format!("message {i}")));
        }
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 14)).unwrap();
        let screen = |terminal: &ratatui::Terminal<ratatui::backend::TestBackend>| -> Vec<String> {
            let buf = terminal.backend().buffer();
            (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()).collect()
        };
        // Read up to 5: 34 unread, far more than a screen. Drawn first while the history loads.
        let mut pane = MessagePane { new_since: Some(ts(5)), ..Default::default() };
        pane.push(Intent::JumpNew);
        let loading = Timeline::default();
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&loading), false, &media)).unwrap();
        assert!(pane.untouched(), "still to do once the history is in");
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        let rows = screen(&terminal);
        let line = rows.iter().position(|r| r.contains(" new ")).expect("the line is on screen after opening");
        assert!(line <= 3, "near the top: {rows:#?}");
        assert!(rows[line + 1].contains("ann"), "the author's name again under the line: {rows:#?}");
        assert!(rows[line + 2].contains("message 6"));
        assert!(!pane.untouched(), "only once");
        // Without the jump (or once done) the view stays at the newest.
        let mut pane = MessagePane { new_since: Some(ts(5)), ..Default::default() };
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), false, &media)).unwrap();
        assert!(screen(&terminal)[12].contains("message 39"));
    }

    #[test]
    fn ephemeral_answers_say_so() {
        let mut ws = Workspace::default();
        ws.users.insert("USLACKBOT".into(), slack_core::types::User { id: "USLACKBOT".into(), name: "slackbot".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1.0", "USLACKBOT", "a reminder"));
        t.upsert(Message { is_ephemeral: true, ..msg("2.0", "USLACKBOT", "Need some help with /remind?") });
        let p = plain(&build_lines_owned(&ws, &t, 60, false, &|_, _| None, Avatars::Off).0);
        let headers: Vec<&String> = p.iter().filter(|l| l.contains("slackbot")).collect();
        assert_eq!(headers.len(), 2, "its own header even right after the same author: {p:?}");
        assert!(headers[1].contains("only visible to you") && !headers[0].contains("only visible"));
    }

    #[test]
    fn attachments_show_their_fallback_only_when_there_is_nothing_else() {
        let ws = Workspace::default();
        // Slackbot's answer to `/remind help` (shortened): text and an identical fallback.
        let att = serde_json::json!({"callback_id": "x", "id": 1, "mrkdwn_in": ["text"], "text": "Use `/remind` to:\nSnooze a reminder", "fallback": "Use `/remind` to:\nSnooze a reminder"});
        let m = Message { attachments: vec![att], ..msg("1.0", "USLACKBOT", "Need some help?") };
        let p = plain(&message_body(&Here::alone(&ws), &m, 60, false, &|_, _| None).0);
        assert_eq!(p.iter().filter(|l| l.contains("Snooze a reminder")).count(), 1, "once, not again from the fallback: {p:?}");
        assert!(!p.iter().any(|l| l.contains('`')), "rendered, not raw: {p:?}");
        let only_fallback = serde_json::json!({"fallback": "[a link preview]"});
        let m = Message { attachments: vec![only_fallback], ..msg("2.0", "U1", "") };
        assert!(plain(&message_body(&Here::alone(&ws), &m, 60, false, &|_, _| None).0).iter().any(|l| l.contains("[a link preview]")));
    }

    #[test]
    fn a_link_that_shows_nothing_does_not_lend_its_address_to_the_next() {
        let ws = Workspace::default();
        let m = msg("1.0", "U1", "<https://a.example/|\u{202e}> <https://b.example/|  > see <https://c.example/|this>");
        let lines = message_body(&Here::alone(&ws), &m, 60, false, &|_, _| None).0;
        let owners = vec![Some("1.0".to_string()); lines.len()];
        let got = link_spots(&Here::alone(&ws), &[&m], &lines, &owners);
        assert_eq!(got.iter().map(|s| s.url.as_str()).collect::<Vec<_>>(), ["https://c.example/"], "{:?}", plain(&lines));
    }

    #[test]
    fn a_canvas_in_the_text_shows_once() {
        let ws = Workspace::default();
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let here = Here { workspaces: &workspaces, names: &names, ..Here::alone(&ws) };
        let url = "https://acme.slack.com/docs/T1/F1";
        let file = |id: &str, title: &str| File { id: id.into(), title: title.into(), mode: "quip".into(), ..Default::default() };
        let blocks = |el: serde_json::Value| vec![serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": "read "}, el]}]})];
        let chip = serde_json::json!({"type": "canvas", "file_id": "F1", "url": url});
        let base = Message { blocks: blocks(chip), files: vec![file("F1", "Plan")], ..msg("1.0", "U1", "read F1") };
        let rows = |here: &Here, m: &Message| plain(&message_body(here, m, 60, false, &|_, _| None).0);
        let with = |atts: serde_json::Value| Message { attachments: atts.as_array().unwrap().clone(), ..base.clone() };
        // The title alone, known by its address or by its words.
        for att in [serde_json::json!({"title": "Plan", "title_link": url, "fallback": "Plan"}), serde_json::json!({"title": "Plan", "from_url": url}), serde_json::json!({"title": "Plan"}), serde_json::json!({"fallback": "Plan", "from_url": url})] {
            assert_eq!(rows(&here, &with(serde_json::json!([att]))), ["read 📋 Plan"], "{att}");
        }
        assert_eq!(rows(&Here::alone(&ws), &base), ["read 📋 Plan"]);
        // With more in it, or of something else: it stays.
        assert_eq!(rows(&here, &with(serde_json::json!([{"title": "Plan", "title_link": url, "text": "its first words"}]))), ["read 📋 Plan", "▍ Plan", "▍ its first words"]);
        assert_eq!(rows(&here, &with(serde_json::json!([{"title": "Other", "title_link": "https://x.y/"}]))), ["read 📋 Plan", "▍ Other"]);
        assert_eq!(rows(&here, &with(serde_json::json!([{"title": "Plan", "title_link": "https://x.y/"}]))), ["read 📋 Plan", "▍ Plan"], "it leads elsewhere");
        // Another canvas attached has its row; so has one that is not in the text.
        let m = Message { files: vec![file("F1", "Plan"), file("F2", "Second")], ..base.clone() };
        assert_eq!(rows(&here, &m), ["read 📋 Plan", "📋 Second  Canvas"]);
        let m = Message { blocks: vec![], ..base.clone() };
        assert_eq!(rows(&here, &m), ["read F1", "📋 Plan  Canvas"]);
        // A link to it in the text is it, too.
        let m = Message { blocks: blocks(serde_json::json!({"type": "link", "url": url})), ..with(serde_json::json!([{"title": "Plan", "title_link": url}])) };
        assert_eq!(rows(&here, &m), ["read 📋 Plan"]);
        let look = |m: &Message| message_body(&here, m, 60, false, &|_, _| None).0[0].spans.iter().find(|s| s.content.starts_with("📋")).map(|s| s.style);
        assert_eq!(look(&m), look(&base));
        // And what opens is one thing.
        let m = with(serde_json::json!([{"title": "Plan", "title_link": url}]));
        assert_eq!(crate::tui::open::things(&m, Some(&here)).len(), 1);
        let m = Message { blocks: blocks(serde_json::json!({"type": "link", "url": url})), ..base };
        assert_eq!(crate::tui::open::things(&m, Some(&here)).len(), 1);
    }

    #[test]
    fn a_canvas_under_the_cut_keeps_its_row() {
        let ws = Workspace::default();
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let url = "https://acme.slack.com/docs/T1/F1";
        let open = std::collections::HashSet::from(["1.0".to_string()]);
        let none = std::collections::HashSet::new();
        // Twenty lines, the canvas on line `at`; cut after 12, or (`whole`) expanded.
        let rows = |at: usize, whole: bool, el: &serde_json::Value, files: bool| {
            let mut elements = vec![];
            for n in 1..=20 {
                if n == at {
                    elements.push(el.clone());
                }
                elements.push(serde_json::json!({"type": "text", "text": format!(" line {n}\n")}));
            }
            let file = File { id: "F1".into(), title: "Plan".into(), mode: "quip".into(), ..Default::default() };
            let m = Message {
                blocks: vec![serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": elements}]})],
                files: if files { vec![file] } else { vec![] },
                attachments: vec![serde_json::json!({"title": "Plan", "title_link": url})],
                ..msg("1.0", "U1", "")
            };
            let fold = crate::tui::applink::Fold { limit: 12, expanded: Some(if whole { &open } else { &none }), ..Default::default() };
            let here = Here { workspaces: &workspaces, names: &names, fold, ..Here::alone(&ws) };
            plain(&message_body(&here, &m, 60, false, &|_, _| None).0).into_iter().map(|r| r.trim_end().to_string()).filter(|r| r.contains("Plan") || r.contains("Canvas") || r.contains("more lines")).collect::<Vec<_>>()
        };
        for el in [serde_json::json!({"type": "canvas", "file_id": "F1", "url": url}), serde_json::json!({"type": "link", "url": url})] {
            let cut = |rows: Vec<String>| (rows.iter().any(|r| r.starts_with("+8 more lines") || r.starts_with("+9 more lines")), rows.into_iter().filter(|r| !r.contains("more lines")).collect::<Vec<_>>());
            let shown = |at, files| cut(rows(at, false, &el, files));
            assert_eq!(shown(3, true), (true, vec!["📋 Plan line 3".to_string()]), "in the lines shown");
            assert_eq!(shown(18, true), (true, vec!["📋 Plan  Canvas".to_string()]), "under the cut");
            assert_eq!(shown(18, false), (true, vec!["📋 Canvas".to_string()]), "no file, its title not known yet");
            assert_eq!(shown(3, false).1.len(), 1);
            for at in [3, 18] {
                assert_eq!(rows(at, true, &el, true), [format!("📋 Plan line {at}")], "expanded: once");
            }
        }
    }

    #[test]
    fn a_canvas_only_in_the_text_has_a_row_under_the_cut() {
        let mut ws = Workspace::default();
        ws.canvases.know("F1", "Plan");
        ws.canvases.know("F2", "Plan");
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let canvas = |id: &str| serde_json::json!({"type": "canvas", "file_id": id, "url": format!("https://acme.slack.com/docs/T1/{id}")});
        let link = |id: &str| serde_json::json!({"type": "link", "url": format!("https://acme.slack.com/docs/T1/{id}")});
        // `lines` lines, with these elements after the lines numbered so.
        let message = |lines: usize, with: &[(usize, serde_json::Value)]| {
            let mut elements = vec![];
            for n in 1..=lines {
                elements.push(serde_json::json!({"type": "text", "text": format!("{}line {n} ", if n == 1 { "" } else { "\n" })}));
                elements.extend(with.iter().filter(|(at, _)| *at == n).map(|(_, el)| el.clone()));
            }
            Message { blocks: vec![serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": elements}]})], ..msg("1.0", "U1", "") }
        };
        let open = std::collections::HashSet::from(["1.0".to_string()]);
        let none = std::collections::HashSet::new();
        // The rows that show a canvas, and where each canvas drawn leads (a row of the text: its number).
        let shown = |m: &Message, whole: bool| {
            let fold = crate::tui::applink::Fold { limit: 12, expanded: Some(if whole { &open } else { &none }), ..Default::default() };
            let here = Here { workspaces: &workspaces, names: &names, fold, ..Here::alone(&ws) };
            let lines = message_body(&here, m, 60, false, &|_, _| None).0;
            let owners = vec![Some("1.0".to_string()); lines.len()];
            let mut leads: Vec<String> = link_spots(&here, &[m], &lines, &owners).into_iter().filter_map(|s| crate::tui::applink::canvas_of(&s.url)).collect();
            leads.dedup();
            (plain(&lines).into_iter().map(|l| l.trim_end().to_string()).filter(|r| r.contains("📋")).collect::<Vec<_>>(), leads)
        };
        let row = "📋 Plan  Canvas".to_string();
        for el in [canvas("F1"), link("F1")] {
            let last = message(20, &[(20, el.clone())]);
            assert_eq!(shown(&last, false), (vec![row.clone()], vec!["F1".into()]), "cut");
            assert_eq!(shown(&last, true), (vec!["line 20 📋 Plan".into()], vec!["F1".into()]), "expanded");
            assert_eq!(shown(&message(5, &[(5, el)]), false), (vec!["line 5 📋 Plan".into()], vec!["F1".into()]), "short");
        }
        // One above and one below the cut (their titles the same); one linked more than once.
        assert_eq!(shown(&message(20, &[(3, canvas("F1")), (18, canvas("F2"))]), false), (vec!["line 3 📋 Plan".into(), row.clone()], vec!["F1".into(), "F2".into()]));
        assert_eq!(shown(&message(20, &[(15, canvas("F2")), (18, canvas("F1")), (19, link("F2"))]), false), (vec![row.clone(), row.clone()], vec!["F2".into(), "F1".into()]));
        assert_eq!(shown(&message(20, &[(3, canvas("F1")), (18, link("F1"))]), false), (vec!["line 3 📋 Plan".into()], vec!["F1".into()]));
        // Its row above the files' own, in their order.
        let m = Message { files: vec![File { name: "a.pdf".into(), ..Default::default() }, File { id: "F2".into(), title: "Plan".into(), mode: "quip".into(), ..Default::default() }], ..message(20, &[(3, canvas("F2")), (18, canvas("F1"))]) };
        assert_eq!(shown(&m, false), (vec!["line 3 📋 Plan".into(), row], vec!["F2".into(), "F1".into()]));
    }

    #[test]
    fn a_canvas_of_another_workspace_has_no_row_under_the_cut() {
        let ws = Workspace::default();
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string()), ("https://beta.slack.com/".to_string(), "T2".to_string())];
        let names = vec!["acme".to_string(), "beta".to_string()];
        let url = "https://beta.slack.com/docs/T2/F3";
        let text: String = (1..=20).map(|n| format!("line {n}\n")).chain([format!("<{url}>")]).collect();
        let m = msg("1.0", "U1", &text);
        let open = std::collections::HashSet::from(["1.0".to_string()]);
        let none = std::collections::HashSet::new();
        let drawn = |expanded| {
            let fold = crate::tui::applink::Fold { limit: 12, expanded: Some(expanded), ..Default::default() };
            let here = Here { workspaces: &workspaces, names: &names, fold, ..Here::alone(&ws) };
            let lines = message_body(&here, &m, 60, false, &|_, _| None).0;
            let owners = vec![Some("1.0".to_string()); lines.len()];
            let mut leads: Vec<String> = link_spots(&here, &[&m], &lines, &owners).into_iter().map(|s| s.url).collect();
            leads.dedup();
            (plain(&lines), leads)
        };
        let (rows, leads) = drawn(&none);
        assert!(rows.len() == 13 && rows[12].starts_with("+9 more lines"), "{rows:?}");
        assert!(leads.is_empty(), "{leads:?}");
        let (rows, leads) = drawn(&open);
        assert!(rows.contains(&"↪ beta · a canvas".to_string()), "{rows:?}");
        assert_eq!(leads, [url]);
    }

    #[test]
    fn a_canvas_file_s_row_opens_it() {
        let ws = Workspace::default();
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let here = Here { workspaces: &workspaces, ..Here::alone(&ws) };
        let file = File { id: "F1".into(), title: "The plan".into(), mode: "quip".into(), size: 12_595, permalink: Some("https://acme.slack.com/docs/T1/F1".into()), ..Default::default() };
        let text: String = (1..=30).map(|n| format!("<https://x.y/{n}|row-{n}>\n")).collect();
        let m = Message { files: vec![File { name: "a.pdf".into(), size: 2048, ..Default::default() }, file], ..msg("1.0", "U1", &text) };
        // Whole, and with its links cut off above the row.
        for limit in [0, 12] {
            let here = Here { fold: crate::tui::applink::Fold { limit, ..Default::default() }, ..here };
            let lines = message_body(&here, &m, 60, false, &|_, _| None).0;
            let rows = plain(&lines);
            assert_eq!(rows[rows.len() - 2..], ["📎 a.pdf  2.0 KB", "📋 The plan  Canvas"]);
            let owners = vec![Some("1.0".to_string()); lines.len()];
            let last = link_spots(&here, &[&m], &lines, &owners).pop().unwrap();
            assert_eq!((last.line, last.col, last.width, last.url.as_str()), (lines.len() - 1, 0, 11, "https://acme.slack.com/docs/T1/F1"), "cut after {limit}");
            assert_eq!(last.app, crate::tui::applink::canvas_link(&here, "F1"));
            assert_eq!(link_spots(&here, &[&m], &lines, &owners).len(), if limit == 0 { 31 } else { 13 });
        }
    }

    #[test]
    fn only_links_drawn_without_a_preview_want_their_author() {
        let mut ws = Workspace::default();
        ws.conversations.insert("C1".into(), slack_core::types::Conversation { id: "C1".into(), name: "deploys".into(), is_channel: true, ..Default::default() });
        let (bare, previewed) = ("https://acme.slack.com/archives/C1/p1729440000000100", "https://acme.slack.com/archives/C1/p1729440000000200");
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1729440000.000500", "U2", &format!("see <{bare}>")));
        let mut m = msg("1729440000.000600", "U2", &format!("and <{previewed}>"));
        m.attachments = vec![serde_json::json!({"from_url": previewed, "author_name": "Bob", "is_msg_unfurl": true})];
        t.upsert(m);
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let authors = crate::tui::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 12)).unwrap();
        let mut pane = MessagePane::default();
        terminal.draw(|f| pane.draw(f, f.area(), &here, "t", Some(&t), true, &media)).unwrap();
        assert_eq!(pane.app_links_drawn(), 2, "both drawn");
        let mut wanted: Vec<_> = pane.names_wanted().cloned().collect();
        wanted.dedup();
        assert_eq!(wanted, [crate::tui::applink::parse(bare).unwrap()], "the previewed link names its author already");
        // Hidden (the thread or the huddle view in its place, or the thread closed): nothing of it is drawn any more.
        pane.hide();
        assert_eq!(pane.names_wanted().count(), 0);
        assert_eq!(pane.app_links_drawn(), 0);
        assert_eq!(pane.area, Rect::default());
    }

    /// Message `k` of a conversation: its text.
    fn long(n: usize) -> Message {
        msg("1.0", "U1", &numbered_lines("line", n))
    }

    /// `here` folding messages after `limit` lines, `open` expanded.
    fn folding<'a>(ws: &'a Workspace, limit: usize, open: Option<&'a std::collections::HashSet<String>>) -> Here<'a> {
        Here { fold: crate::tui::applink::Fold { limit, expanded: open, snippets: None }, ..Here::alone(ws) }
    }

    fn body(here: &Here, m: &Message) -> Vec<String> {
        plain(&message_body(here, m, 60, true, &|_, _| None).0)
    }

    #[test]
    fn long_text_cut_at_collapse_lines() {
        let ws = Workspace::default();
        let mut m = long(14);
        m.files = vec![File { id: "F1".into(), name: "a.zip".into(), mimetype: "application/zip".into(), ..Default::default() }];
        m.reactions = vec![slack_core::types::Reaction { name: "tada".into(), users: vec![], count: 2 }];
        m.reply_count = 2;
        let rows = body(&folding(&ws, 12, None), &m);
        assert_eq!(rows[..12], numbered_lines("line", 12).lines().collect::<Vec<_>>(), "the first twelve lines of the text");
        assert_eq!(rows[12], "+2 more lines", "the note (the expand key is not set in a test)");
        assert!(rows[13].contains("a.zip"), "the file still shows under the cut: {rows:?}");
        assert!(rows[14].contains('2'), "the reactions still show: {rows:?}");
        assert!(rows[15].contains("2 replies"), "the reply count still shows: {rows:?}");
        assert_eq!(rows.len(), 16);
    }

    #[test]
    fn one_hidden_line_is_not_worth_a_cut() {
        let ws = Workspace::default();
        assert_eq!(body(&folding(&ws, 12, None), &long(13)).len(), 13, "the note would take the line it hides");
        assert_eq!(body(&folding(&ws, 12, None), &long(12)).len(), 12);
        assert_eq!(body(&folding(&ws, 12, None), &long(14)).len(), 13, "twelve and the note");
    }

    #[test]
    fn collapse_zero_never_cuts() {
        let ws = Workspace::default();
        assert_eq!(body(&folding(&ws, 0, None), &long(80)).len(), 80);
        assert_eq!(body(&Here::alone(&ws), &long(80)).len(), 80, "no fold given: the Threads feed and Activity cut their own");
    }

    #[test]
    fn an_expanded_message_shows_all_of_it() {
        let ws = Workspace::default();
        let open: std::collections::HashSet<String> = ["1.0".to_string()].into();
        assert_eq!(body(&folding(&ws, 12, Some(&open)), &long(30)).len(), 30);
        let other: std::collections::HashSet<String> = ["2.0".to_string()].into();
        assert_eq!(body(&folding(&ws, 12, Some(&other)), &long(30)).len(), 13, "another message's expansion is not this one's");
    }

    #[test]
    fn the_note_names_the_expand_key_through_tr() {
        assert_eq!(plain(&[collapse_note(1, "z", 60)]), ["+1 more line · z to expand"]);
        assert_eq!(plain(&[collapse_note(5, "ctrl+e", 60)]), ["+5 more lines · ctrl+e to expand"], "a rebound key shows its own name");
        assert_eq!(plain(&[collapse_note(5, "", 60)]), ["+5 more lines"], "no key bound: no promise");
        assert!(WORDS.contains(&COLLAPSED) && WORDS.contains(&COLLAPSED_ONE) && WORDS.contains(&COLLAPSED_UNBOUND) && WORDS.contains(&COLLAPSED_ONE_UNBOUND));
    }

    #[test]
    fn the_cut_counts_attachment_text_too() {
        let ws = Workspace::default();
        let mut m = msg("1.0", "U1", &numbered_lines("text", 6));
        m.attachments = vec![serde_json::json!({"title": "T", "text": numbered_lines("att", 10)})];
        let rows = body(&folding(&ws, 12, None), &m);
        assert_eq!(rows.len(), 13, "{rows:?}");
        assert_eq!(rows[12], "+5 more lines", "6 + title + 10 = 17 lines, 12 shown");
        assert!(rows[11].contains("att 05"), "{rows:?}");
    }

    #[test]
    fn cut_inside_code_block() {
        let ws = Workspace::default();
        let code: String = (1..=20).map(|n| format!("let v{n} = {n};")).collect::<Vec<_>>().join("\n");
        let m = msg("1.0", "U1", &format!("```{code}```"));
        let lines = message_body(&folding(&ws, 12, None), &m, 40, true, &|_, _| None).0;
        assert_eq!(lines.len(), 13);
        let bg = crate::tui::theme::p().code_bg;
        assert!(lines[..12].iter().all(|l| l.spans.iter().all(|s| s.style.bg == Some(bg))), "the twelve rows are the box, each whole");
        assert_eq!(plain(&lines)[11].trim(), "let v12 = 12;");
        assert!(lines[12].spans.iter().all(|s| s.style.bg != Some(bg)), "the note is outside the box");
        assert_eq!(plain(&lines)[12], "+8 more lines");
        // The next message starts under its own header, none of the cut one's rows bleed into it.
        let (ws, mut t) = conversation(&[]);
        t.upsert(msg(&at(0), "U1", &format!("```{code}```")));
        t.upsert(msg(&at(1), "U1", "next"));
        let (lines, owners, _) = build_shown(&folding(&ws, 12, None), &t.messages.iter().collect::<Vec<_>>(), 0, 2, 40, false, None, &|_, _| None, Avatars::Off, None);
        let rows = plain(&lines);
        let note = rows.iter().position(|r| r.contains("more lines")).unwrap();
        assert_eq!(owners[note].as_deref(), Some(at(0).as_str()));
        assert!(rows[note + 1].is_empty() && rows[note + 2].contains("ann"), "{rows:?}");
        assert_eq!(rows.iter().filter(|r| r.contains("next")).count(), 1);
    }

    /// Message 15 of 30 is long (`n` lines); the driver `h` rows high, collapsing as the app does.
    fn long_third(n: usize, h: u16) -> (Driver, String) {
        let texts: Vec<String> = (0..30).map(|k| if k == 15 { numbered_lines("line", n) } else { format!("message {k:02}") }).collect();
        let (ws, t) = conversation(&texts);
        let mut d = Driver::new(ws, t, false, h);
        d.ws.settings.messages.collapse_lines = 12;
        (d, at(15))
    }

    fn row_of(rows: &[String], what: &str) -> Option<usize> {
        rows.iter().position(|r| r.contains(what))
    }

    #[test]
    fn z_toggles_keeping_top() {
        let (mut d, long) = long_third(30, 40);
        d.select(&long);
        d.push(Intent::Lines(-6));
        let rows = d.wait(500);
        let top = row_of(&rows, "line 01").expect("drawn");
        assert!(top > 3, "its top is in the middle of the view: {top}");
        assert!(row_of(&rows, "line 13").is_none() && row_of(&rows, "+18 more lines").is_some(), "collapsed first: {rows:?}");
        assert!(d.pane.toggle(long.clone()), "expanded");
        let rows = d.draw();
        assert_eq!(row_of(&rows, "line 01"), Some(top), "the top stays where it was when it expands");
        assert!(row_of(&rows, "line 30").is_some());
        assert!(!d.pane.toggle(long.clone()), "collapsed");
        let rows = d.draw();
        assert_eq!(row_of(&rows, "line 01"), Some(top), "and when it collapses");
        assert_eq!(d.selected().as_deref(), Some(long.as_str()));
        assert!(!d.pane.gliding(), "in place: no glide");
    }

    #[test]
    fn collapsing_with_the_top_above_the_view_brings_it_in() {
        let (mut d, long) = long_third(60, 20);
        d.select(&long);
        d.pane.toggle(long.clone());
        d.draw();
        // Read down through it: its top leaves the view.
        d.push(Intent::Lines(30));
        let rows = d.wait(1000);
        assert!(row_of(&rows, "line 01").is_none() && row_of(&rows, "line 3").is_some(), "{rows:?}");
        d.pane.toggle(long.clone());
        d.draw();
        let rows = d.wait(1000);
        assert!(row_of(&rows, "line 01").is_some(), "its top glided into view: {rows:?}");
        assert!(row_of(&rows, "more lines").is_some(), "and the note under it: {rows:?}");
    }

    #[test]
    fn steps_over_collapsed() {
        let (mut d, long) = long_third(40, 22);
        d.select(&at(14));
        d.step(1);
        assert_eq!(d.selected().as_deref(), Some(long.as_str()));
        d.step(1);
        assert_eq!(d.selected().as_deref(), Some(at(16).as_str()), "collapsed, it is one step like any message");
        d.step(-1);
        d.pane.toggle(long.clone());
        d.draw();
        d.step(1);
        assert_eq!(d.selected().as_deref(), Some(long.as_str()), "expanded and taller than the view: the step reads on in it");
    }

    #[test]
    fn expansion_cleared_on_reset() {
        let mut pane = MessagePane::default();
        assert!(pane.toggle("1.0".into()));
        assert!(pane.expanded.contains("1.0"));
        pane.reset();
        assert!(pane.expanded.is_empty(), "another conversation, another thread: collapsed again");
        let mut thread = MessagePane::thread();
        thread.toggle("1.0".into());
        thread.collapse_all();
        assert!(thread.expanded.is_empty(), "the thread closed");
    }

    #[test]
    fn an_expanded_snippet_shows_up_to_500_lines_then_the_viewer() {
        let ws = Workspace::default();
        let file = File { id: "FCAP".into(), name: "run.txt".into(), mode: "snippet".into(), filetype: "text".into(), preview: Some("one\ntwo".into()), lines: Some(600), ..Default::default() };
        let m = Message { files: vec![file], ..msg("1.0", "U1", "see") };
        let open: std::collections::HashSet<String> = ["1.0".to_string()].into();
        let mut texts = crate::tui::applink::SnippetTexts::new();
        let rows_with = |texts: &crate::tui::applink::SnippetTexts| body(&Here { fold: crate::tui::applink::Fold { limit: 12, expanded: Some(&open), snippets: Some(texts) }, ..Here::alone(&ws) }, &m);
        // Nothing yet: a row for it.
        let rows = rows_with(&texts);
        assert_eq!(rows[2].trim(), "loading…", "{rows:?}");
        texts.insert("FCAP".into(), Ok(numbered_lines("text", 600)));
        let rows = rows_with(&texts);
        assert_eq!(rows.len(), 1 + 1 + 500 + 1, "the text line, the file line, 500 lines and the note: {}", rows.len());
        assert_eq!(rows[2].trim(), "text 01");
        assert_eq!(rows[501].trim(), "text 500");
        assert_eq!(rows[502].trim(), "+100 more lines");
        texts.insert("FCAP".into(), Ok(numbered_lines("text", 40)));
        assert_eq!(rows_with(&texts).len(), 2 + 40, "all of a shorter one, no note");
        texts.insert("FCAP".into(), Err("no download URL".into()));
        let rows = rows_with(&texts);
        assert_eq!(rows[2].trim(), "could not load run.txt: no download URL");
        // Collapsed: the preview as always, whatever is held.
        texts.insert("FCAP".into(), Ok(numbered_lines("text", 600)));
        let none = std::collections::HashSet::new();
        let closed = crate::tui::applink::Fold { limit: 12, expanded: Some(&none), snippets: Some(&texts) };
        let rows = body(&Here { fold: closed, ..Here::alone(&ws) }, &m);
        assert_eq!(rows[2].trim(), "one");
    }

    #[test]
    fn an_expanded_snippet_is_highlighted_once() {
        let ws = Workspace::default();
        let text = (1..=50).map(|n| format!("let v{n} = {n};")).collect::<Vec<_>>().join("\n");
        let file = File { id: "FHL".into(), name: "a.rs".into(), mode: "snippet".into(), filetype: "rust".into(), preview: Some("let v1 = 1;".into()), lines: Some(50), ..Default::default() };
        let m = Message { files: vec![file], ..msg("1.0", "U1", "see") };
        let open: std::collections::HashSet<String> = ["1.0".to_string()].into();
        let texts = crate::tui::applink::SnippetTexts::from([("FHL".to_string(), Ok(text.clone()))]);
        let here = Here { fold: crate::tui::applink::Fold { limit: 12, expanded: Some(&open), snippets: Some(&texts) }, ..Here::alone(&ws) };
        let first = body(&here, &m);
        let after_first = crate::tui::highlight::calls();
        assert!(after_first > 0 && first.len() > 50);
        assert_eq!(body(&here, &m), first);
        assert_eq!(crate::tui::highlight::calls(), after_first, "a second build does not highlight again");
        // Another text for the same file (a fetch after an error) is its own.
        let other = crate::tui::applink::SnippetTexts::from([("FHL".to_string(), Ok("let other = 1;".to_string()))]);
        let rows = body(&Here { fold: crate::tui::applink::Fold { snippets: Some(&other), ..here.fold }, ..here }, &m);
        assert!(rows.iter().any(|r| r.contains("other")), "{rows:?}");
    }

    #[test]
    fn the_note_is_no_text_of_the_message_for_a_search_hit() {
        let ws = Workspace::default();
        let text = (1..=30).map(|r| if r == 25 { "a needle".to_string() } else { format!("row {r:02}") }).collect::<Vec<_>>().join("\n");
        let m = msg("1.0", "U1", &text);
        let here = Here::alone(&ws);
        assert!(match_under_cut(&here, &m, 60, "needle"));
        assert!(!match_under_cut(&here, &m, 60, "row"), "a word above the cut");
        assert!(!match_under_cut(&here, &m, 60, "more lines"), "the note's own words are not the message's");
        assert!(!match_under_cut(&here, &m, 60, "from:ann"), "modifiers are no words");
        let with_file = Message { files: vec![File { id: "FN".into(), name: "needle.zip".into(), ..Default::default() }], ..msg("2.0", "U1", &text.replace("needle", "pin")) };
        assert!(!match_under_cut(&here, &with_file, 60, "needle"), "a word shown in a file's name is not hidden");
    }

    #[test]
    fn a_look_changed_highlights_the_expanded_text_again() {
        let file = File { id: "FLC".into(), name: "a.rs".into(), mode: "snippet".into(), filetype: "rust".into(), ..Default::default() };
        let plain = Style::default();
        crate::tui::highlight::expanded(&file, "let a = 1;", plain);
        let once = crate::tui::highlight::calls();
        crate::tui::highlight::expanded(&file, "let a = 1;", plain);
        assert_eq!(crate::tui::highlight::calls(), once, "kept");
        looks_changed();
        crate::tui::highlight::expanded(&file, "let a = 1;", plain);
        assert_eq!(crate::tui::highlight::calls(), once + 1, "a theme edited under its name shows its new colours");
    }

    /// A 60-line message read 30 lines into (a view of 20 rows), selected: the driver, and its ts.
    fn read_into(limit: u32) -> (Driver, String) {
        let (mut d, long) = long_third(60, 20);
        d.ws.settings.messages.collapse_lines = limit;
        d.select(&long);
        if limit != 0 {
            d.pane.toggle(long.clone());
        }
        d.draw();
        d.push(Intent::Lines(30));
        let rows = d.wait(1000);
        assert!(row_of(&rows, "line 01").is_none() && row_of(&rows, "line 3").is_some(), "read into it: {rows:?}");
        (d, long)
    }

    #[test]
    fn collapse_all_keeps_the_views_place() {
        let (mut d, long) = read_into(12);
        // Left for a view and back: the pane hidden, then drawn again.
        d.pane.collapse_all();
        d.pane.hide();
        d.draw();
        let rows = d.wait(1000);
        assert!(row_of(&rows, "line 01").is_some(), "the message's top is in view: {rows:?}");
        assert!(d.pane.rows.contains(&Some(long.clone())), "and the selection is on screen");
        assert_eq!(d.selected().as_deref(), Some(long.as_str()));
    }

    #[test]
    fn a_shorter_collapse_setting_keeps_the_views_place() {
        let (mut d, long) = read_into(0);
        d.ws.settings.messages.collapse_lines = 12;
        d.draw();
        let rows = d.wait(1000);
        assert!(row_of(&rows, "line 01").is_some(), "the message's top is in view: {rows:?}");
        assert!(d.pane.rows.contains(&Some(long.clone())), "and the selection is on screen");
    }

    #[test]
    fn cut_inside_quote() {
        let ws = Workspace::default();
        let quote: String = (1..=20).map(|n| format!("> quoted {n}")).collect::<Vec<_>>().join("\n");
        let m = msg("1.0", "U1", &quote);
        let rows = body(&folding(&ws, 12, None), &m);
        assert_eq!(rows.len(), 13, "{rows:?}");
        assert!(rows[..12].iter().all(|r| r.contains("quoted")), "twelve quoted rows, each with its bar: {rows:?}");
        assert_eq!(rows[11].trim_start_matches(|c: char| !c.is_alphanumeric()).trim(), "quoted 12");
        assert_eq!(rows[12], "+8 more lines", "the note stands outside the quote");
    }

    #[test]
    fn z_on_a_following_long_newest_keeps_its_top() {
        let texts: Vec<String> = (0..30).map(|k| if k == 29 { numbered_lines("line", 30) } else { format!("message {k:02}") }).collect();
        let (ws, t) = conversation(&texts);
        let mut d = Driver::new(ws, t, false, 20);
        d.ws.settings.messages.collapse_lines = 12;
        d.pane.pick(at(29));
        let rows = d.draw();
        let top = row_of(&rows, "line 01").expect("drawn");
        assert!(d.pane.toggle(at(29)));
        let rows = d.draw();
        assert_eq!(row_of(&rows, "line 01"), Some(top), "the top stays on its row");
        assert!(row_of(&rows, "line 13").is_some() && row_of(&rows, "more lines").is_none(), "expanded: the hidden lines show, the note is gone");
    }

    /// Draw a pane over a message with 30 lines of text and a snippet of 40 (the first message selected, or the second):
    /// the cells of the row that holds `note`, from its first character: (foreground, background, italic).
    fn note_cells(note: &str, selected: bool) -> Vec<(ratatui::style::Color, ratatui::style::Color, bool)> {
        let mut ws = Workspace::default();
        ws.users.insert("U1".into(), slack_core::types::User { id: "U1".into(), name: "ann".into(), ..Default::default() });
        let mut t = Timeline { loaded: true, ..Default::default() };
        t.upsert(msg("1700000000.000000", "U1", &numbered_lines("line", 30)));
        let file = File { id: "FNOTE".into(), name: "a.txt".into(), mode: "snippet".into(), filetype: "text".into(), preview: Some("one\ntwo".into()), lines: Some(40), ..Default::default() };
        t.upsert(Message { files: vec![file], ..msg("1700000600.000000", "U1", "see") });
        let media = Media::with(ratatui_image::picker::Picker::halfblocks());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 40)).unwrap();
        let mut pane = picked(if selected { "1700000000.000000" } else { "1700000600.000000" });
        terminal.draw(|f| pane.draw(f, f.area(), &Here::alone(&ws), "t", Some(&t), true, &media)).unwrap();
        let buf = terminal.backend().buffer().clone();
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            if let Some(at) = row.find(note) {
                let x0 = row[..at].chars().count() as u16;
                return (x0..x0 + note.chars().count() as u16).map(|x| (buf[(x, y)].fg, buf[(x, y)].bg, buf[(x, y)].modifier.contains(Modifier::ITALIC))).collect();
            }
        }
        panic!("{note:?} not drawn");
    }

    #[test]
    fn the_notes_are_italic_in_the_accent_colour_on_every_theme_selected_or_not() {
        for pal in crate::tui::theme::ALL {
            crate::tui::theme::with_palette(pal, || {
                for selected in [true, false] {
                    for (note, what) in [("+18 more lines", "the collapse note"), ("+38 more lines", "the snippet's note")] {
                        let cells = note_cells(note, selected);
                        assert!(!cells.is_empty());
                        for (fg, bg, italic) in cells {
                            assert_eq!(fg, pal.accent, "{} {what} (selected {selected}): the accent", pal.name);
                            assert_ne!(fg, bg, "{} {what} (selected {selected}): readable on its row", pal.name);
                            assert!(italic, "{} {what} (selected {selected}): italic", pal.name);
                        }
                    }
                }
            });
        }
    }

    fn hinted(limit: usize, open: Option<&std::collections::HashSet<String>>, m: &Message) -> Vec<String> {
        let ws = Workspace::default();
        body(&folding(&ws, limit, open), m)
    }

    #[test]
    fn an_expanded_long_message_says_how_to_collapse_it() {
        expand_key_for_test("z");
        let open: std::collections::HashSet<String> = ["1.0".to_string()].into();
        let mut m = long(30);
        m.files = vec![File { id: "F1".into(), name: "a.zip".into(), mimetype: "application/zip".into(), ..Default::default() }];
        let rows = hinted(12, Some(&open), &m);
        assert_eq!(rows[29], "line 30");
        assert_eq!(rows[30], "z to collapse", "one more line at the end of the text, above the file");
        assert!(rows[31].contains("a.zip"));
        // Collapsed: the note, no hint. Short (expanded or not): none.
        let rows = hinted(12, None, &m);
        assert!(rows.iter().all(|r| !r.contains("to collapse")), "{rows:?}");
        assert!(hinted(12, Some(&open), &long(8)).iter().all(|r| !r.contains("to collapse")), "never cut: nothing to collapse");
        assert!(hinted(12, Some(&open), &long(13)).iter().all(|r| !r.contains("to collapse")), "one more line is not cut");
        assert!(hinted(0, Some(&open), &long(30)).iter().all(|r| !r.contains("to collapse")), "nothing is cut when the setting is never");
        // A rebound key shows its own name; none bound, no promise.
        expand_key_for_test("ctrl+e");
        assert_eq!(hinted(12, Some(&open), &long(30))[30], "ctrl+e to collapse");
        expand_key_for_test("");
        assert!(hinted(12, Some(&open), &long(30)).iter().all(|r| !r.contains("to collapse")));
    }

    #[test]
    fn an_expanded_snippet_says_how_to_collapse_it() {
        expand_key_for_test("z");
        let ws = Workspace::default();
        let file = File { id: "FHINT".into(), name: "r.txt".into(), mode: "snippet".into(), filetype: "text".into(), preview: Some("one".into()), lines: Some(40), ..Default::default() };
        let m = Message { files: vec![file], ..msg("1.0", "U1", "see") };
        let open: std::collections::HashSet<String> = ["1.0".to_string()].into();
        let texts = crate::tui::applink::SnippetTexts::from([("FHINT".to_string(), Ok(numbered_lines("text", 20)))]);
        let fold = crate::tui::applink::Fold { limit: 12, expanded: Some(&open), snippets: Some(&texts) };
        let rows = body(&Here { fold, ..Here::alone(&ws) }, &m);
        assert_eq!(rows.last().map(|r| r.trim()), Some("z to collapse"), "{rows:?}");
        // With the viewer key bound too, it follows.
        assert_eq!(plain(&[collapse_hint("z", Some("␣o"), 60).unwrap()]), ["z to collapse · ␣o to view"]);
        // Collapsed: the preview and its note only.
        let none = std::collections::HashSet::new();
        let rows = body(&Here { fold: crate::tui::applink::Fold { expanded: Some(&none), ..fold }, ..Here::alone(&ws) }, &m);
        assert!(rows.iter().all(|r| !r.contains("to collapse")));
    }

    #[test]
    fn z_both_ways_keeps_the_top_with_the_hint() {
        expand_key_for_test("z");
        let (mut d, long) = long_third(30, 40);
        d.select(&long);
        d.push(Intent::Lines(-6));
        let rows = d.wait(500);
        let top = row_of(&rows, "line 01").expect("drawn");
        d.pane.toggle(long.clone());
        let rows = d.draw();
        assert_eq!(row_of(&rows, "line 01"), Some(top));
        assert!(row_of(&rows, "z to collapse").is_some(), "the hint is drawn: {rows:?}");
        d.pane.toggle(long.clone());
        let rows = d.draw();
        assert_eq!(row_of(&rows, "line 01"), Some(top));
        assert!(row_of(&rows, "to collapse").is_none());
    }

    #[test]
    fn one_collapse_row_per_message_and_on_the_wait_and_error_rows() {
        expand_key_for_test("z");
        let ws = Workspace::default();
        let file = File { id: "FONE".into(), name: "r.txt".into(), mode: "snippet".into(), filetype: "text".into(), preview: Some("one\ntwo".into()), lines: Some(40), ..Default::default() };
        let m = Message { files: vec![file], ..msg("1.0", "U1", &numbered_lines("line", 30)) };
        let open: std::collections::HashSet<String> = ["1.0".to_string()].into();
        let mut texts = crate::tui::applink::SnippetTexts::new();
        let count = |texts: &crate::tui::applink::SnippetTexts| {
            let fold = crate::tui::applink::Fold { limit: 12, expanded: Some(&open), snippets: Some(texts) };
            let rows = body(&Here { fold, ..Here::alone(&ws) }, &m);
            (rows.iter().filter(|r| r.contains("to collapse")).count(), rows)
        };
        // Long text and a snippet: one row, at the very end of the message.
        texts.insert("FONE".into(), Ok(numbered_lines("text", 20)));
        let (n, rows) = count(&texts);
        assert_eq!((n, rows.last().map(|r| r.trim().to_string())), (1, Some("z to collapse".into())), "{rows:?}");
        // While the text comes, and when it could not: the message is expanded, so the row is there.
        texts.clear();
        let (n, rows) = count(&texts);
        assert_eq!((n, rows.last().map(|r| r.trim().to_string())), (1, Some("z to collapse".into())), "loading: {rows:?}");
        texts.insert("FONE".into(), Err("no".into()));
        let (n, rows) = count(&texts);
        assert_eq!((n, rows.last().map(|r| r.trim().to_string())), (1, Some("z to collapse".into())), "error: {rows:?}");
    }
}
