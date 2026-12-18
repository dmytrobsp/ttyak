//! The canvas reader: a canvas, read-only, in a window of its own that scrolls like every other view.

use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block as Border, Borders, Paragraph};
use slack_core::canvas::{self, Block};
use slack_core::format::{self, Inline};
use slack_core::types::File;
use unicode_width::UnicodeWidthStr;

use super::applink::{AppLink, Here};
use super::i18n::tr;
use super::listview::{LineView, ListLayout};
use super::messages::{Avatars, LinkSpot, Look, hyperlink, link_pieces};
use super::state::Workspace;
use super::text;

const LOADING: &str = "loading…";
/// Why a canvas can't be read (`{error}`), and the key that opens it in the browser (`{key}`).
const FAILED: &str = "could not read the canvas: {error}";
const USE_BROWSER: &str = "{key} opens it in the browser";
const GONE: &str = "it was deleted, or you can't see it";
const NO_ACCESS: &str = "you can't see it";
const NOT_A_CANVAS: &str = "it is not a canvas";
const TOO_LARGE: &str = "it is too large to show here";
const NO_ADDRESS: &str = "Slack gave no address for its content";
const UNEXPECTED: &str = "Slack sent something else than the canvas";
/// What stands for something in a canvas that is not drawn.
const PICTURE: &str = "picture";
const EMBEDDED: &str = "embedded file";
const CUT: &str = "the canvas goes on: it is too long to show whole here";

/// The reader's words, for `ctl locale-template`.
pub const WORDS: &[&str] = &[LOADING, FAILED, USE_BROWSER, GONE, NO_ACCESS, NOT_A_CANVAS, TOO_LARGE, NO_ADDRESS, UNEXPECTED, PICTURE, EMBEDDED, CUT];

/// The narrowest a canvas is laid out (a narrower window cuts its lines).
const MIN_WIDTH: usize = 24;
/// The narrowest column a table's cells wrap in, and what stands between two.
const MIN_COLUMN: usize = 8;
const BETWEEN: &str = " │ ";
/// The longest word given to the wrapping in one piece.
const LONG_WORD: usize = 1000;

pub struct CanvasView {
    /// The canvas' file id.
    pub id: String,
    title: String,
    /// Where the browser key goes.
    pub address: String,
    /// What is in it, or why it could not be had (None: on its way).
    content: Option<Result<Vec<Block>, String>>,
    laid: Option<Laid>,
    /// The line drawn on the top row at the last draw.
    pub scroll: usize,
    /// Its view (the keys and the wheel push intents there).
    pub view: LineView,
    /// Rows of text on the last draw.
    pub height: usize,
    /// Last drawn area, for clicks.
    pub area: Rect,
    /// Where links were drawn at the last draw.
    links: Vec<(Rect, String, Option<AppLink>)>,
}

/// The lines a canvas was laid out to, and what they were laid out for.
struct Laid {
    look: Look,
    lines: Vec<Line<'static>>,
    /// The lines of each paragraph, item, row of a table, line of code: what the view holds on to when it is laid out
    /// anew.
    units: Vec<Range<usize>>,
    links: Vec<LinkSpot>,
    /// How many more lines there is room for (a table's count once per column).
    room: usize,
}

/// Why a canvas could not be had, in words.
pub fn why(e: &anyhow::Error) -> String {
    let code = e.downcast_ref::<slack_core::api::ApiError>().map(|a| a.error.as_str());
    match code {
        Some("file_not_found" | "file_deleted" | "files_not_found") => tr(GONE).into_owned(),
        Some("access_denied" | "not_visible" | "no_permission" | "not_allowed") => tr(NO_ACCESS).into_owned(),
        _ => match e.downcast_ref::<canvas::CanvasError>() {
            // (Its words are those above.)
            Some(e) => tr(&e.to_string()).into_owned(),
            None => format!("{e:#}"),
        },
    }
}

/// The spans of one element in a canvas, as in messages (a workspace's own emoji by its name: no pictures here).
fn spans_of(here: &Here, i: &Inline) -> Vec<Span<'static>> {
    match i {
        Inline::Emoji { name, unicode } => vec![Span::raw(text::emoji(here.ws, name, unicode.as_deref()))],
        _ => text::inline_spans(here, i),
    }
}

/// `span` in pieces whose words are at most [`LONG_WORD`] characters: the wrapping goes through the rest of a word
/// again for each line it takes.
fn chopped(span: Span<'static>) -> Vec<Span<'static>> {
    if span.content.len() <= LONG_WORD {
        return vec![span];
    }
    let (mut out, mut piece, mut word) = (Vec::new(), String::new(), 0);
    for c in span.content.chars() {
        word = if c == ' ' || c == '\n' { 0 } else { word + 1 };
        if word > LONG_WORD {
            out.push(Span::styled(std::mem::take(&mut piece), span.style));
            word = 1;
        }
        piece.push(c);
    }
    out.push(Span::styled(piece, span.style));
    out
}

/// `items` wrapped to `width`, on `base`, with where their links are.
fn wrapped(here: &Here, items: &[Inline], base: Style, width: usize, first: Vec<Span<'static>>, rest: Vec<Span<'static>>) -> (Vec<Line<'static>>, Vec<LinkSpot>) {
    let spans = items.iter().flat_map(|i| spans_of(here, i)).map(|s| Span::styled(s.content, base.patch(s.style))).flat_map(chopped).collect();
    let hang = rest.len();
    let mut lines = text::wrap(spans, width, first, rest);
    // (A word as wide as the line leaves the space after it to the next one.)
    for line in lines.iter_mut().skip(1) {
        if line.spans.len() > hang + 1 && line.spans[hang].content == " " {
            line.spans.remove(hang);
        }
    }
    let mut links = link_pieces(items.iter().filter_map(|i| text::inline_link(here, i)).collect(), lines.iter().enumerate());
    // (Word by word so far.)
    for line in &mut lines {
        let words = std::mem::take(&mut line.spans);
        for word in words {
            match line.spans.last_mut() {
                Some(last) if last.style == word.style => last.content.to_mut().push_str(&word.content),
                _ => line.spans.push(word),
            }
        }
    }
    links.dedup_by(|b, a| (a.line, a.col + a.width, &a.url) == (b.line, b.col, &b.url) && a.app == b.app && { a.width += b.width; true });
    (lines, links)
}

/// Column widths for a table whose columns would take `natural`, in `room` cells: those that need less than an even
/// share keep what they need, the others share the rest. None: too many to wrap in.
fn fit(natural: &[usize], mut room: usize) -> Option<Vec<usize>> {
    let mut out = natural.to_vec();
    if natural.iter().sum::<usize>() <= room {
        return Some(out);
    }
    let mut open: Vec<usize> = (0..natural.len()).collect();
    loop {
        let share = room / open.len().max(1);
        let (small, large): (Vec<usize>, Vec<usize>) = open.iter().partition(|&&n| natural[n] <= share);
        if small.is_empty() {
            if share < MIN_COLUMN {
                return None;
            }
            let spare = room % open.len().max(1);
            for (k, n) in open.into_iter().enumerate() {
                out[n] = share + usize::from(k < spare);
            }
            return Some(out);
        }
        room -= small.iter().map(|&n| natural[n]).sum::<usize>();
        open = large;
    }
}

impl Laid {
    fn new(here: &Here, blocks: &[Block], width: usize, look: Look) -> Laid {
        let mut laid = Laid { look, lines: vec![], units: vec![], links: vec![], room: canvas::MAX_LINES };
        for block in blocks {
            laid.block(here, block, width);
            if laid.room == 0 {
                break;
            }
        }
        if laid.room == 0 && laid.lines.len() > 0 {
            // (What was cut says so; a canvas cut by the parser says it in its last block.)
            laid.room = 2;
            laid.block(here, &Block::Cut, width);
        }
        // A column free on the left.
        for line in &mut laid.lines {
            line.spans.insert(0, Span::raw(" "));
        }
        for spot in &mut laid.links {
            spot.col += 1;
        }
        laid
    }

    /// Lines that stay together, below those so far, as many as there is room for; `links` counted from the first.
    fn add(&mut self, lines: Vec<Line<'static>>, links: Vec<LinkSpot>) {
        self.add_wide(lines, links, 1);
    }

    /// [`Laid::add`] of lines that count `columns` times.
    fn add_wide(&mut self, mut lines: Vec<Line<'static>>, mut links: Vec<LinkSpot>, columns: usize) {
        let columns = columns.max(1);
        let fit = self.room / columns;
        if lines.len() > fit {
            lines.truncate(fit);
            links.retain(|s| s.line < fit);
            self.room = 0;
        } else {
            self.room -= lines.len() * columns;
        }
        if lines.is_empty() {
            return;
        }
        let at = self.lines.len();
        self.links.extend(links.into_iter().map(|s| LinkSpot { line: s.line + at, ..s }));
        self.lines.extend(lines);
        self.units.push(at..self.lines.len());
    }

    fn block(&mut self, here: &Here, block: &Block, width: usize) {
        let p = super::theme::p();
        let dim = Style::default().fg(p.dim);
        match block {
            Block::Blank => self.add(vec![Line::raw("")], vec![]),
            Block::Heading { level, text } => {
                let bold = Style::default().add_modifier(Modifier::BOLD);
                let base = match level {
                    1 => bold.fg(p.accent),
                    2 => bold.fg(p.strong),
                    _ => bold,
                };
                if self.lines.last().is_some_and(|l| l.width() > 0) {
                    self.add(vec![Line::raw("")], vec![]);
                }
                let (lines, links) = wrapped(here, text, base, width, vec![], vec![]);
                self.add(lines, links);
            }
            Block::Paragraph(text) => {
                let (lines, links) = wrapped(here, text, Style::default(), width, vec![], vec![]);
                self.add(lines, links);
            }
            Block::Quote(text) => {
                let bar = vec![Span::styled("▎ ", Style::default().fg(p.quote_bar))];
                let (lines, links) = wrapped(here, text, Style::default(), width, bar.clone(), bar);
                self.add(lines, links);
            }
            Block::Code(code) => {
                let style = Style::default().fg(p.code_fg);
                // (No more rows than there is room for.)
                let mut room = self.room + 1;
                let mut rows: Vec<Vec<Line<'static>>> = Vec::new();
                for line in code.split('\n') {
                    let mut wrapped = text::wrap(chopped(Span::styled(line.to_string(), style)), width - 2, vec![], vec![]);
                    wrapped.truncate(room);
                    room -= wrapped.len();
                    rows.push(wrapped);
                    if room == 0 {
                        break;
                    }
                }
                let counts: Vec<usize> = rows.iter().map(Vec::len).collect();
                let mut shaded = text::shaded(rows.into_iter().flatten().collect(), width).into_iter();
                for count in counts {
                    self.add(shaded.by_ref().take(count).collect(), vec![]);
                }
            }
            Block::Item { indent, marker, quoted, text } => {
                let pad = " ".repeat((*indent as usize * 2).min(width / 3));
                let sign = marker.sign();
                let hang = " ".repeat(pad.width() + if sign.is_empty() { 2 } else { sign.width() + 1 });
                let first = if sign.is_empty() { hang.clone() } else { format!("{pad}{sign} ") };
                let prefix = |s: String| if *quoted { vec![Span::styled("▎ ", Style::default().fg(p.quote_bar)), Span::raw(s)] } else { vec![Span::raw(s)] };
                let (lines, links) = wrapped(here, text, Style::default(), width, prefix(first), prefix(hang));
                self.add(lines, links);
            }
            Block::Rule => self.add(vec![Line::styled("─".repeat(width), dim)], vec![]),
            Block::Table { header, rows } => self.table(here, *header, rows, width),
            Block::Embed { picture, name } => {
                let (icon, what) = if *picture { ("🖼", tr(PICTURE)) } else { ("📎", tr(EMBEDDED)) };
                let row = if name.is_empty() { format!("{icon} {what}") } else { format!("{icon} {name} ({what})") };
                self.add(text::wrap(vec![Span::styled(row, dim)], width, vec![], vec![]), vec![]);
            }
            Block::Cut => self.add(text::wrap(vec![Span::styled(tr(CUT).into_owned(), dim)], width, vec![], vec![]), vec![]),
        }
    }

    fn table(&mut self, here: &Here, header: bool, rows: &[Vec<Vec<Inline>>], width: usize) {
        let dim = Style::default().fg(super::theme::p().dim);
        let base = |n: usize| if header && n == 0 { Style::default().add_modifier(Modifier::BOLD) } else { Style::default() };
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut natural = vec![1; columns];
        for (n, cell) in rows.iter().flat_map(|r| r.iter().enumerate()) {
            let shown: String = cell.iter().flat_map(|i| spans_of(here, i)).map(|s| s.content).collect();
            natural[n] = natural[n].max(shown.split('\n').map(UnicodeWidthStr::width).max().unwrap_or(0));
        }
        let room = width.saturating_sub(BETWEEN.width() * columns.saturating_sub(1));
        let Some(widths) = fit(&natural, room) else {
            // More columns than the window has room for: the cells of a row one after another.
            for (n, row) in rows.iter().enumerate() {
                let between = [Inline::Text { text: BETWEEN.into(), style: Default::default() }];
                // (In one piece: a line break in a cell is a space.)
                let mut items: Vec<Inline> = row.join(&between[..]);
                for i in &mut items {
                    if let Inline::Text { text, .. } = i {
                        *text = text.replace('\n', " ");
                    }
                }
                let (lines, links) = wrapped(here, &items, base(n), width, vec![], vec![]);
                self.add(lines, links);
            }
            return;
        };
        type Cells = Vec<(Vec<Line<'static>>, Vec<LinkSpot>)>;
        let laid: Vec<Cells> = rows.iter().enumerate().map(|(n, row)| row.iter().zip(&widths).map(|(cell, w)| wrapped(here, cell, base(n), *w, vec![], vec![])).collect()).collect();
        let tall = laid.iter().flatten().any(|(lines, _)| lines.len() > 1);
        let rule = || Line::styled(widths.iter().map(|w| "─".repeat(*w)).collect::<Vec<_>>().join("─┼─"), dim);
        for (n, row) in laid.into_iter().enumerate() {
            if self.room == 0 {
                return;
            }
            let mut lines = Vec::new();
            // (A rule under the header; between all rows when one has several lines.)
            if n > 0 && (tall || (header && n == 1)) {
                lines.push(rule());
            }
            let top = lines.len();
            // (One more than there is room for: what is left out is noticed.)
            let height = row.iter().map(|(l, _)| l.len()).max().unwrap_or(1).min(self.room / columns.max(1) + 1);
            lines.resize_with(top + height, Line::default);
            let (mut links, mut col, mut cells) = (Vec::new(), 0, row.into_iter());
            for (c, w) in widths.iter().enumerate() {
                let (cell, spots) = cells.next().unwrap_or_default();
                links.extend(spots.into_iter().filter(|s| s.line < height).map(|s| LinkSpot { line: s.line + top, col: s.col + col as u16, ..s }));
                let mut cell = cell.into_iter();
                for line in &mut lines[top..] {
                    let part = cell.next().unwrap_or_default();
                    if c + 1 < columns {
                        let pad = w.saturating_sub(part.width());
                        line.spans.extend(part.spans);
                        line.spans.extend([Span::raw(" ".repeat(pad)), Span::styled(BETWEEN, dim)]);
                    } else {
                        line.spans.extend(part.spans);
                    }
                }
                col += w + BETWEEN.width();
            }
            self.add_wide(lines, links, columns);
        }
    }
}

impl CanvasView {
    /// The window of canvas `id`, its content on its way. `title`: as far as it is known.
    pub fn new(id: String, title: Option<String>, address: String) -> CanvasView {
        CanvasView { id, title: title.unwrap_or_default(), address, content: None, laid: None, scroll: 0, view: Default::default(), height: 0, area: Rect::default(), links: vec![] }
    }

    /// What Slack answered: the file as it is now, and its content.
    pub fn set(&mut self, file: Option<&File>, content: Result<Vec<Block>, String>) {
        if let Some(f) = file {
            let title = format::printable(if f.title.is_empty() { &f.name } else { &f.title });
            if !title.trim().is_empty() {
                self.title = title.trim().to_string();
            }
            if let Some(link) = f.permalink.as_ref().filter(|l| slack_core::api::slack_https_url(l).is_some()) {
                self.address = link.clone();
            }
        }
        self.content = Some(content);
        self.laid = None;
    }

    /// The canvas as plain text, for the clipboard (None until it is in).
    pub fn plain_text(&self, ws: &Workspace) -> Option<String> {
        let blocks = self.content.as_ref()?.as_ref().ok()?;
        Some(canvas::plain_text(blocks, &|i| text::inline_plain(ws, i)))
    }

    /// The people it names.
    pub fn people(&self) -> Vec<String> {
        let Some(Ok(blocks)) = &self.content else { return vec![] };
        let mut seen = std::collections::HashSet::new();
        let inlines = blocks.iter().flat_map(|b| -> Box<dyn Iterator<Item = &Inline>> {
            match b {
                Block::Heading { text, .. } | Block::Paragraph(text) | Block::Quote(text) | Block::Item { text, .. } => Box::new(text.iter()),
                Block::Table { rows, .. } => Box::new(rows.iter().flatten().flatten()),
                _ => Box::new(std::iter::empty()),
            }
        });
        let ids = inlines.filter_map(|i| if let Inline::User { id } = i { Some(id.clone()) } else { None });
        ids.filter(|id| seen.insert(id.clone())).collect()
    }

    /// The link drawn at a terminal position: its address and where it goes in ttyak.
    pub fn link_under(&self, column: u16, row: u16) -> Option<(String, Option<AppLink>)> {
        self.links.iter().find(|(at, ..)| at.contains((column, row).into())).map(|(_, url, app)| (url.clone(), app.clone()))
    }

    /// `browser_key`: the key that opens it in the browser, as bound (empty: none).
    pub fn draw(&mut self, f: &mut Frame, area: Rect, here: &Here, browser_key: &str) {
        let p = super::theme::p();
        self.area = area;
        self.links.clear();
        super::media::clear_popup(f, area);
        let kind = tr(text::CANVAS);
        let title = if self.title.is_empty() { format!(" {kind} ") } else { format!(" {} · {kind} ", self.title) };
        let border = Style::default().fg(p.accent);
        let block = Border::default().borders(Borders::ALL).border_style(border).title(title);
        let inner = block.inner(area);
        self.height = inner.height as usize;
        // (A column free on each side.)
        let width = (inner.width as usize).saturating_sub(2).max(MIN_WIDTH);
        let blocks = match &self.content {
            Some(Ok(blocks)) => blocks,
            other => {
                let mut rows = match other {
                    Some(Err(e)) => vec![(tr(FAILED).replace("{error}", e), p.danger)],
                    _ => vec![(tr(LOADING).into_owned(), p.dim)],
                };
                if other.is_some() && !browser_key.is_empty() {
                    rows.extend([(String::new(), p.dim), (tr(USE_BROWSER).replace("{key}", browser_key), p.dim)]);
                }
                let pad = || vec![Span::raw(" ")];
                let lines: Vec<Line> = rows.into_iter().flat_map(|(row, fg)| text::wrap(vec![Span::styled(row, Style::default().fg(fg))], width + 1, pad(), pad())).collect();
                f.render_widget(Paragraph::new(lines).block(block), area);
                return;
            }
        };
        if !self.laid.as_ref().is_some_and(|l| l.look.holds(here, width as u16, Avatars::Off)) {
            self.laid = Some(Laid::new(here, blocks, width, Look::new(here, width as u16, Avatars::Off, [])));
        }
        let Some(laid) = &self.laid else { return };
        let layout = ListLayout::new(laid.units.iter().cloned().enumerate().collect(), laid.lines.len(), self.height);
        self.scroll = self.view.top_of(layout, width);
        let shown = self.scroll..(self.scroll + self.height).min(laid.lines.len());
        let lines: Vec<Line> = laid.lines.get(shown.clone()).unwrap_or_default().to_vec();
        f.render_widget(Paragraph::new(lines).block(block), area);
        for spot in laid.links.iter().filter(|s| shown.contains(&s.line)) {
            let (x, y) = (inner.x + spot.col, inner.y + (spot.line - shown.start) as u16);
            let width = spot.width.min(inner.right().saturating_sub(x));
            hyperlink(f.buffer_mut(), x, y, width, &spot.url);
            self.links.push((Rect { x, y, width, height: 1 }, spot.url.clone(), spot.app.clone()));
        }
        super::scroll::indicator(f, area, self.scroll, self.height, laid.lines.len(), border);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::viewport::{Edge, Intent};

    fn view(html: &str) -> CanvasView {
        let mut v = CanvasView::new("F1".into(), None, "https://acme.slack.com/docs/T1/F1".into());
        v.set(Some(&File { id: "F1".into(), title: "Plan".into(), ..Default::default() }), Ok(canvas::parse(html)));
        v
    }

    fn draw_in(v: &mut CanvasView, here: &Here, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| v.draw(f, f.area(), here, "o")).unwrap();
        terminal.backend().buffer().clone()
    }

    /// The rows inside the frame, as they read.
    fn rows(buf: &ratatui::buffer::Buffer) -> Vec<String> {
        let read = |s: &str| s.split("\x1b]8;;").map(|p| p.split_once("\x1b\\").map_or(p, |(_, t)| t).to_string()).collect::<String>();
        (1..buf.area.height - 1)
            .map(|y| {
                let (mut row, mut x) = (String::new(), 1);
                while x < buf.area.width - 1 {
                    let s = read(buf[(x, y)].symbol());
                    x += s.width().max(1) as u16;
                    row += &s;
                }
                row.trim_end().to_string()
            })
            .collect()
    }

    fn shown(html: &str, width: u16, height: u16) -> Vec<String> {
        let ws = Workspace::default();
        let mut got = rows(&draw_in(&mut view(html), &Here::alone(&ws), width, height));
        while got.last().is_some_and(String::is_empty) {
            got.pop();
        }
        got
    }

    #[test]
    fn a_canvas_reads_as_it_is_written() {
        let html = "<h1>Plan</h1><p class=\"line\">one <b>two</b></p><p></p><h2>Next</h2><div data-section-style='7'><ul><li class='checked'><span>done</span><br/></li><ul><li><span>open and long enough to wrap once</span></li></ul></ul></div><div data-section-style='6'><ul><li>first</li><li>second</li></ul></div><ul><li>bullet</li></ul><hr><div><p>called out</p></div><pre>fn a() {\n  b\n}</pre><img alt='The office'><p>end</p>";
        assert_eq!(
            shown(html, 32, 40),
            [
                " Plan",
                " one two",
                "",
                " Next",
                " ☑ done",
                "   ☐ open and long enough to",
                "     wrap once",
                " 1. first",
                " 2. second",
                " • bullet",
                " ────────────────────────────",
                " ▎ called out",
                "  fn a() {",
                "    b",
                "  }",
                " 🖼 The office (picture)",
                " end",
            ]
        );
    }

    #[test]
    fn headings_have_three_weights() {
        let ws = Workspace::default();
        let buf = draw_in(&mut view("<h1>a</h1><h2>b</h2><h3>c</h3><p>d</p>"), &Here::alone(&ws), 30, 12);
        let at: Vec<u16> = ["a", "b", "c", "d"].iter().map(|s| 1 + rows(&buf).iter().position(|r| r.trim() == *s).unwrap() as u16).collect();
        let look: Vec<_> = at.iter().map(|y| (buf[(2, *y)].fg, buf[(2, *y)].modifier)).collect();
        assert!((0..4).all(|a| (0..a).all(|b| look[a] != look[b])), "{look:?}");
        assert!(look[..3].iter().all(|l| l.1.contains(Modifier::BOLD)));
    }

    #[test]
    fn a_table_fits_the_window() {
        let html = "<table><tr><th>Name</th><th>What it is about</th></tr><tr><td>a</td><td>some words that have to wrap in their column</td></tr><tr><td>日本</td><td>x</td></tr></table>";
        assert_eq!(
            shown(html, 32, 30),
            [
                " Name │ What it is about",
                " ─────┼──────────────────────",
                " a    │ some words that have",
                "      │ to wrap in their",
                "      │ column",
                " ─────┼──────────────────────",
                " 日本 │ x",
            ]
        );
        // One that fits whole: as narrow as it can be, no rules between its rows.
        assert_eq!(shown("<table><tr><td>a</td><td>b</td></tr><tr><td>cc</td></tr></table>", 40, 10), [" a  │ b", " cc │"]);
        // More columns than fit: the cells of a row one after another.
        let many: String = (0..12).map(|n| format!("<td>column{n}</td>")).collect();
        let got = shown(&format!("<table><tr>{many}</tr></table>"), 40, 20);
        assert!(got.len() > 1 && got.iter().all(|r| r.width() <= 38) && (0..12).all(|n| got.join("").contains(&format!("column{n}"))), "{got:?}");
    }

    #[test]
    fn a_table_too_wide_for_its_window_keeps_a_row_in_one_piece() {
        let html = "<table><tr><th>Who</th><th>What</th><th>When</th><th>Where</th></tr><tr><td><p>Team one</p><p>Team two</p></td><td>The queue grows</td><td>in winter</td><td>everywhere</td></tr></table>";
        assert_eq!(shown(html, 34, 12), [" Who │ What │ When │ Where", " Team one Team two │ The queue", " grows │ in winter │ everywhere"]);
    }

    #[test]
    fn a_list_in_a_quote_keeps_its_bar() {
        assert_eq!(shown("<blockquote><ul><li>one that wraps onto a second row</li></ul></blockquote><ul><li><blockquote>said</blockquote></li></ul>", 30, 10), [" ▎ • one that wraps onto a", " ▎   second row", " ▎ • said"]);
    }

    #[test]
    fn every_reason_goes_through_tr() {
        for e in canvas::CanvasError::ALL {
            assert!(WORDS.contains(&e.to_string().as_str()), "{e}");
        }
        for w in ["copied the canvas to the {how}", "copied the snippet to the {how}", "clipboard"] {
            assert!(crate::tui::i18n::template().contains(&format!("\"{w}\" = ")), "{w}");
        }
    }

    #[test]
    fn people_channels_and_emoji_by_name() {
        let mut ws = Workspace::default();
        let html = "<p><control><a>@U2EXAMPLE</a></control> in <control><a>#C1EXAMPLE</a></control> <control><img alt=\"tada\" data-is-slack>:tada:</img></control> <control><img alt=\"piggy\" data-is-slack>:piggy:</img></control></p>";
        ws.conversations.insert("C1EXAMPLE".into(), slack_core::types::Conversation { id: "C1EXAMPLE".into(), name: "general".into(), is_channel: true, ..Default::default() });
        let mut v = view(html);
        assert_eq!(v.people(), ["U2EXAMPLE"]);
        assert_eq!(rows(&draw_in(&mut v, &Here::alone(&ws), 60, 5))[0], " @U2EXAMPLE in #general 🎉 :piggy:");
        // The name came: laid out again.
        ws.put_user(slack_core::types::User { id: "U2EXAMPLE".into(), name: "bob".into(), ..Default::default() });
        assert_eq!(rows(&draw_in(&mut v, &Here::alone(&ws), 60, 5))[0], " @bob in #general 🎉 :piggy:");
        assert_eq!(v.plain_text(&ws).as_deref(), Some("@bob in #general 🎉 :piggy:"));
    }

    #[test]
    fn links_are_where_they_are_drawn() {
        let ws = Workspace::default();
        let html = "<p>see <lnk href=\"https://x.y/one\">a link that wraps onto another row</lnk></p><table><tr><td>a <a href=\"https://x.y/two\">two</a></td><td><a href=\"https://x.y/three\">three</a> b</td></tr></table>";
        let mut v = view(html);
        let buf = draw_in(&mut v, &Here::alone(&ws), 30, 12);
        let got = rows(&buf);
        let find = |what: &str| {
            let y = got.iter().position(|r| r.contains(what)).unwrap_or_else(|| panic!("{what}: {got:?}"));
            (1 + got[y][..got[y].find(what).unwrap()].width() as u16, 1 + y as u16)
        };
        for (what, url) in [("link", "one"), ("another", "one"), ("two", "two"), ("three", "three")] {
            let (x, y) = find(what);
            assert_eq!(v.link_under(x, y).map(|l| l.0), Some(format!("https://x.y/{url}")), "{what}");
            assert!(buf[(x, y)].symbol().contains(&format!("https://x.y/{url}")), "{what}: the terminal's own click too");
        }
        let (x, y) = find("see");
        assert!(v.link_under(x, y).is_none() && v.link_under(x, y + 8).is_none());
    }

    #[test]
    fn a_resize_keeps_the_place() {
        crate::tui::listview::fake_clock(std::time::Instant::now(), false);
        let ws = Workspace::default();
        let html: String = (0..60).map(|n| format!("<p>paragraph {n:02} with enough words in it to need a second row in a narrow window</p>")).collect();
        let mut v = view(&html);
        draw_in(&mut v, &Here::alone(&ws), 100, 12);
        v.view.push(Intent::Lines(30));
        let top = |v: &mut CanvasView, width| rows(&draw_in(v, &Here::alone(&ws), width, 12))[0].clone();
        assert!(top(&mut v, 100).contains("paragraph 30"));
        assert!(top(&mut v, 40).contains("paragraph 30"), "narrower: the same paragraph at the top");
        assert!(v.scroll > 30);
        assert!(top(&mut v, 100).contains("paragraph 30"));
        v.view.push(Intent::Edge(Edge::Bottom));
        assert!(rows(&draw_in(&mut v, &Here::alone(&ws), 40, 12)).iter().any(|r| r.contains("paragraph 59")));
    }

    #[test]
    fn while_it_loads_and_when_it_fails() {
        let ws = Workspace::default();
        let here = Here::alone(&ws);
        let mut v = CanvasView::new("F1".into(), Some("Plan".into()), String::new());
        let buf = draw_in(&mut v, &here, 60, 8);
        assert_eq!(rows(&buf)[0], " loading…");
        let top: String = (0..60).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(top.contains(" Plan · Canvas "), "{top}");
        assert!(v.plain_text(&ws).is_none());
        v.set(None, Err("it was deleted".into()));
        assert_eq!(rows(&draw_in(&mut v, &here, 60, 8))[..3], [" could not read the canvas: it was deleted", "", " o opens it in the browser"]);
        // The address Slack gives for it is the browser's, when it is Slack's.
        let file = |link: &str| File { permalink: Some(link.into()), ..Default::default() };
        v.set(Some(&file("https://acme.slack.com/docs/T1/F1")), Err(String::new()));
        v.set(Some(&file("https://example.org/")), Err(String::new()));
        assert_eq!(v.address, "https://acme.slack.com/docs/T1/F1");
    }

    #[test]
    fn why_it_failed_in_words() {
        let api = |error: &str| why(&anyhow::Error::from(slack_core::api::ApiError { method: "files.info".into(), error: error.into() }));
        assert_eq!((api("file_not_found"), api("file_deleted"), api("access_denied")), (GONE.into(), GONE.into(), NO_ACCESS.into()));
        assert_eq!(api("novel_error"), "files.info: novel_error");
        assert_eq!(why(&canvas::CanvasError::NotACanvas.into()), NOT_A_CANVAS);
        assert_eq!(why(&anyhow::anyhow!("connection refused")), "connection refused");
    }

    #[test]
    fn at_most_20_000_lines_are_laid_out() {
        let ws = Workspace::default();
        let row = |first: &str| format!("<tr><td>{first}</td>{}</tr>", "<td>a</td>".repeat(24));
        let long = [
            format!("<table>{}</table>", row(&"<br>x".repeat(400_000))),
            format!("<table>{}</table>", row(&"x ".repeat(700_000))),
            format!("<table>{}</table>", row("a").repeat(20_000)),
            format!("<pre>{}</pre>", "x\n".repeat(2_000_000)),
            format!("<pre>{}</pre>", "x".repeat(4_000_000)),
            format!("<p>{}</p>", "x ".repeat(2_000_000)),
            format!("<p>{}</p>", "x<b>y</b>".repeat(300_000)),
            "<p></p>".repeat(500_000),
            format!("<h2>{}</h2>", "words ".repeat(20)).repeat(30_000),
        ];
        for html in &long {
            let mut v = view(html);
            for width in [26, 120] {
                draw_in(&mut v, &Here::alone(&ws), width, 12);
                let laid = v.laid.as_ref().unwrap();
                let spans: usize = laid.lines.iter().map(|l| l.spans.len()).sum();
                assert!(laid.lines.len() <= canvas::MAX_LINES + 5 && spans <= 12 * canvas::MAX_LINES, "{} at {width}: {} lines, {spans} spans", &html[..30], laid.lines.len());
                v.view.push(Intent::Edge(Edge::Bottom));
                let end = rows(&draw_in(&mut v, &Here::alone(&ws), width, 12)).join(" ");
                assert!(end.contains("the canvas goes on"), "{} at {width}: {end}", &html[..30]);
            }
        }
    }

    #[test]
    fn any_canvas_is_laid_out_in_any_window() {
        let ws = Workspace::default();
        let deep = format!("{}<li>deep {}</li>", "<ul>".repeat(60), "word ".repeat(20));
        let long = format!("<p>{}</p><pre>{}</pre><table><tr><td>{}</td><td>b</td></tr></table>", "x".repeat(300_000), "y".repeat(300_000), "z".repeat(300_000));
        let wide = format!("<table><tr>{}</tr></table>", "<td>日本語 の</td>".repeat(50));
        let start = std::time::Instant::now();
        for html in [deep.as_str(), &long, &wide, "", "<table><tr><td></td></tr></table>", "<ol><li value='4294967295'>a</li></ol>", "<p><a href='https://x.y/'> </a><a href='https://x.y/'>\u{202e}</a></p>"] {
            let mut v = view(html);
            for (w, h) in [(80, 24), (10, 4), (2, 2), (1, 1), (200, 60)] {
                draw_in(&mut v, &Here::alone(&ws), w, h);
            }
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(60), "{:?}", start.elapsed());
    }
}
