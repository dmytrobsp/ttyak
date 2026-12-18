//! A canvas' HTML (what its file's address answers) → blocks the UI can lay out.
//!
//! A canvas is another person's text: the parser takes any input without failing. It knows the markup Slack writes
//! (`div.quip-canvas-content` and what is in it), shows the text of what it doesn't know, and costs time and memory in
//! proportion to the input: one pass, a capped stack of open elements, a capped number of lines.

use crate::format::{Inline, Style, printable};

/// The most of a canvas that is downloaded.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// The most open elements remembered: deeper ones show their text where they stand.
const MAX_DEPTH: usize = 64;

/// The most columns of a table: what is past them goes into the last one.
const MAX_COLUMNS: usize = 50;

/// The longest address a link has (no browser takes much more).
const MAX_ADDRESS: usize = 2048;

/// The most lines of a canvas that are shown ([`Block::Cut`] stands for the rest).
pub const MAX_LINES: usize = 20_000;

/// What the parts of a canvas count against [`MAX_LINES`], in shares of a line: a block, a line break and a cell are a
/// line; text counts half a share for each character (wrapped, it is lines too); a new piece of text (another style, a
/// link) a few, with half its address' length.
const LINE: usize = 80;
const PIECE: usize = 8;
const LIMIT: usize = MAX_LINES * LINE;

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// An empty paragraph.
    Blank,
    /// `level` 1 to 3.
    Heading { level: u8, text: Vec<Inline> },
    Paragraph(Vec<Inline>),
    /// A line of a quote or a callout.
    Quote(Vec<Inline>),
    Code(String),
    /// A list's item, `indent` levels in; `quoted`: in a quote, or with one in it.
    Item { indent: u8, marker: Marker, quoted: bool, text: Vec<Inline> },
    Rule,
    /// `header`: the first row is one.
    Table { header: bool, rows: Vec<Vec<Vec<Inline>>> },
    /// Something in the canvas that is not drawn: a picture or another embedded thing, and its name if it has one.
    Embed { picture: bool, name: String },
    /// The canvas goes on, past what is shown.
    Cut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    Bullet,
    Number(u32),
    Task(bool),
    /// Another paragraph of the item above.
    None,
}

impl Marker {
    /// What stands before the item.
    pub fn sign(self) -> String {
        match self {
            Marker::Bullet => "•".into(),
            Marker::Number(n) => format!("{n}."),
            Marker::Task(true) => "☑".into(),
            Marker::Task(false) => "☐".into(),
            Marker::None => String::new(),
        }
    }
}

/// Why a canvas can't be read, when it is not Slack's refusal or the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CanvasError {
    #[error("it is not a canvas")]
    NotACanvas,
    #[error("it is too large to show here")]
    TooLarge,
    #[error("Slack gave no address for its content")]
    NoAddress,
    #[error("Slack sent something else than the canvas")]
    Unexpected,
}

impl CanvasError {
    pub const ALL: [CanvasError; 4] = [CanvasError::NotACanvas, CanvasError::TooLarge, CanvasError::NoAddress, CanvasError::Unexpected];
}

/// The blocks of what a canvas' address answered, when it is a canvas.
pub fn read(html: &str) -> Result<Vec<Block>, CanvasError> {
    // (A sign-in page, say, is none.)
    if html.contains("quip-canvas-content") { Ok(parse(html)) } else { Err(CanvasError::Unexpected) }
}

/// The blocks of a canvas' HTML, in order.
pub fn parse(html: &str) -> Vec<Block> {
    let mut p = Parser::default();
    let mut at = 0;
    while let Some((token, next)) = token(html, at) {
        at = next;
        match token {
            Token::Text(text) => p.text(text),
            Token::Open { name, attrs } => {
                if matches!(name.as_str(), "script" | "style" | "title") {
                    at = raw_end(html, at, &name);
                } else {
                    p.open(name, attrs);
                }
            }
            Token::Close(name) => p.close(&name),
            Token::Nothing => {}
        }
        if p.spent >= LIMIT {
            p.finish();
            p.out.push(Block::Cut);
            return p.out;
        }
    }
    p.finish();
    p.out
}

/// The canvas as plain text, its inline elements as `name_of` gives them (people and channels by name).
pub fn plain_text(blocks: &[Block], name_of: &dyn Fn(&Inline) -> String) -> String {
    let inline = |items: &[Inline]| items.iter().map(name_of).collect::<String>();
    let row = |cells: &Vec<Vec<Inline>>| cells.iter().map(|c| inline(c).replace('\n', " ")).collect::<Vec<_>>().join(" | ");
    let lines = blocks.iter().map(|b| match b {
        Block::Blank => String::new(),
        Block::Heading { text, .. } | Block::Paragraph(text) => inline(text),
        Block::Quote(text) => format!("> {}", inline(text)).trim_end().to_string(),
        Block::Code(code) => code.clone(),
        Block::Item { indent, marker, quoted, text } => {
            let sign = if *marker == Marker::None { " ".into() } else { marker.sign() };
            format!("{}{}{sign} {}", if *quoted { "> " } else { "" }, "  ".repeat(*indent as usize), inline(text))
        }
        Block::Rule => "---".into(),
        Block::Table { rows, .. } => rows.iter().map(row).collect::<Vec<_>>().join("\n"),
        Block::Embed { picture, name } if name.is_empty() => if *picture { "[picture]" } else { "[file]" }.into(),
        Block::Embed { name, .. } => format!("[{name}]"),
        Block::Cut => "…".into(),
    });
    lines.collect::<Vec<_>>().join("\n")
}

// ---- the markup --------------------------------------------------------------------

enum Token<'a> {
    Text(&'a str),
    Open { name: String, attrs: &'a str },
    Close(String),
    /// A comment and the like.
    Nothing,
}

/// The token at `at`, and where the next one starts; None at the end, and at a tag or comment the document ends in (so
/// no part of it is looked through twice).
fn token(html: &str, at: usize) -> Option<(Token<'_>, usize)> {
    let rest = html.get(at..).filter(|r| !r.is_empty())?;
    let bytes = rest.as_bytes();
    let letter = |n: usize| bytes.get(n).is_some_and(u8::is_ascii_alphabetic);
    let name = |from: usize| {
        let end = bytes[from..].iter().position(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>')).map_or(bytes.len(), |n| from + n);
        (rest[from..end].to_ascii_lowercase(), end)
    };
    if bytes[0] == b'<' {
        if letter(1) {
            let (name, from) = name(1);
            let end = tag_end(bytes, from)?;
            return Some((Token::Open { name, attrs: &rest[from..end] }, at + end + 1));
        }
        if bytes.get(1) == Some(&b'/') && letter(2) {
            let (name, from) = name(2);
            let end = tag_end(bytes, from)?;
            return Some((Token::Close(name), at + end + 1));
        }
        if rest.starts_with("<!--") {
            return rest[4..].find("-->").map(|n| (Token::Nothing, at + 4 + n + 3));
        }
        if matches!(bytes.get(1), Some(b'!' | b'?' | b'/')) {
            return rest.find('>').map(|n| (Token::Nothing, at + n + 1));
        }
    }
    // Text (a `<` that starts no tag is one).
    let from = usize::from(bytes[0] == b'<');
    let end = rest[from..].find('<').map_or(rest.len(), |n| from + n);
    Some((Token::Text(&rest[..end]), at + end))
}

/// The `>` that ends a tag, from `at` in it (one in a quoted value does not).
fn tag_end(bytes: &[u8], mut at: usize) -> Option<usize> {
    let mut value = false;
    while at < bytes.len() {
        match bytes[at] {
            b'>' => return Some(at),
            q @ (b'"' | b'\'') if value => {
                at += 1 + bytes[at + 1..].iter().position(|b| *b == q)?;
                value = false;
            }
            b'=' => value = true,
            b if b.is_ascii_whitespace() => {}
            _ => value = false,
        }
        at += 1;
    }
    None
}

/// Where the content of `name` (a script, a style), which is not shown, ends.
fn raw_end(html: &str, mut at: usize, name: &str) -> usize {
    while let Some(n) = html[at..].find("</") {
        at += n;
        if html.as_bytes()[at + 2..].get(..name.len()).is_some_and(|b| b.eq_ignore_ascii_case(name.as_bytes())) {
            return at;
        }
        at += 2;
    }
    html.len()
}

/// Attribute `key` of a tag, as it can be shown (empty when it has no value).
fn attr(attrs: &str, key: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let skip = |mut at: usize, more: &dyn Fn(u8) -> bool| {
        while at < bytes.len() && more(bytes[at]) {
            at += 1;
        }
        at
    };
    let space = |b: u8| b.is_ascii_whitespace();
    let mut at = 0;
    loop {
        at = skip(at, &|b| space(b) || b == b'/' || b == b'=');
        if at >= bytes.len() {
            return None;
        }
        let end = skip(at, &|b| !space(b) && b != b'/' && b != b'=');
        let name = &attrs[at..end];
        at = skip(end, &space);
        let mut value = "";
        if bytes.get(at) == Some(&b'=') {
            at = skip(at + 1, &space);
            match bytes.get(at) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end = skip(at + 1, &|b| b != q);
                    value = &attrs[at + 1..end];
                    at = (end + 1).min(bytes.len());
                }
                _ => {
                    let end = skip(at, &|b| !space(b));
                    value = &attrs[at..end];
                    at = end;
                }
            }
        }
        if name.eq_ignore_ascii_case(key) {
            return Some(printable(&decoded(value)).trim().to_string());
        }
    }
}

/// `s` with its entities decoded (one that is not known stays as it is).
fn decoded(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(n) = rest.find('&') {
        out.push_str(&rest[..n]);
        rest = &rest[n..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        match end.and_then(|end| Some((entity(&rest[1..end])?, end))) {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return Some(char::from_u32(code).unwrap_or('\u{fffd}'));
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "bull" => '•',
        "middot" => '·',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "deg" => '°',
        "times" => '×',
        "larr" => '←',
        "rarr" => '→',
        "euro" => '€',
        "pound" => '£',
        _ => return None,
    })
}

// ---- the document ------------------------------------------------------------------

/// What an open element is here.
#[derive(Debug, PartialEq)]
enum Tag {
    /// A style, a link: in the line.
    Inline,
    /// `a` without an address, or `control`: what wraps a mention.
    Object,
    Heading(u8),
    /// `true` until something of it is in.
    Paragraph(bool),
    Code,
    Quote,
    /// `div[data-section-style]`: the kind of the lists in it.
    Section(Marker),
    /// The marker its items take (a number: the next one's).
    List(Marker),
    /// Its marker, until the item's first line takes it.
    Item(Option<Marker>),
    /// `true`: a column of it is in.
    Columns(bool),
    Table,
    /// A table in a table: its text goes into the cell.
    Nested,
    Row,
    Cell,
    Block,
}

struct Open {
    name: String,
    tag: Tag,
    /// The style and the link around it, back when it closes; whether that link had shown any text.
    style: Style,
    link: Option<String>,
    labelled: bool,
}

#[derive(Default)]
struct TableRows {
    header: bool,
    rows: Vec<Vec<Vec<Inline>>>,
    /// Text goes into the last cell (else it starts one).
    cell: bool,
}

#[derive(Default)]
struct Parser {
    out: Vec<Block>,
    stack: Vec<Open>,
    /// Elements open past [`MAX_DEPTH`].
    over: usize,
    /// The line being read, and whether a space now would be one too many.
    line: Vec<Inline>,
    spaced: bool,
    style: Style,
    link: Option<String>,
    labelled: bool,
    table: Option<TableRows>,
    /// The emoji just read, as the text after it spells it again.
    emoji: Option<String>,
    /// Counted against [`LIMIT`].
    spent: usize,
}

/// Elements that end the line before them and after them.
fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "div" | "ul" | "ol" | "li" | "table" | "thead" | "tbody" | "tfoot" | "caption" | "tr" | "td" | "th" | "blockquote" | "pre" | "section" | "article" | "header"
            | "footer" | "main" | "nav" | "aside" | "figure" | "figcaption" | "dl" | "dt" | "dd" | "address" | "details" | "summary" | "form" | "fieldset" | "body" | "html" | "head"
    )
}

/// Elements without content (their closing tags say nothing: Slack writes `</img>`).
fn is_void(name: &str) -> bool {
    matches!(name, "br" | "hr" | "img" | "input" | "meta" | "link" | "base" | "col" | "area" | "embed" | "source" | "track" | "wbr" | "param")
}

/// Add `piece` to `line`, into the piece before it when that is of the same kind; whether it is a new one.
fn add(line: &mut Vec<Inline>, piece: Inline) -> bool {
    match (line.last_mut(), &piece) {
        (Some(Inline::Text { text, style }), Inline::Text { text: more, style: s }) if style == s => text.push_str(more),
        (Some(Inline::Link { url, label: Some(label), style }), Inline::Link { url: u, label: Some(more), style: s }) if url == u && style == s => label.push_str(more),
        _ => {
            line.push(piece);
            return true;
        }
    }
    false
}

/// `@U…`, `@S…` or `#C…`, as a mention is written.
fn mention(text: &str) -> Option<Inline> {
    let id = |rest: &str, kinds: &[char]| (rest.len() > 2 && rest.starts_with(kinds) && rest.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())).then(|| rest.to_string());
    match text.strip_prefix('@') {
        Some(rest) => id(rest, &['U', 'W']).map(|id| Inline::User { id }).or_else(|| id(rest, &['S']).map(|id| Inline::Usergroup { id, handle: None })),
        None => id(text.strip_prefix('#')?, &['C', 'G', 'D']).map(|id| Inline::Channel { id, name: None }),
    }
}

/// The address of a link, when it is one a browser or a mail program opens.
fn web_address(attrs: &str) -> Option<String> {
    let url = attr(attrs, "href").filter(|u| u.len() <= MAX_ADDRESS)?;
    ["https://", "http://", "mailto:"].iter().any(|s| url.get(..s.len()).is_some_and(|u| u.eq_ignore_ascii_case(s))).then_some(url)
}

/// What an embedded thing is called: its `alt` or `title`, else its address' last part.
fn embed_name(attrs: &str) -> String {
    let named = ["alt", "title"].iter().find_map(|k| attr(attrs, k).filter(|v| !v.is_empty()));
    let file = || {
        let src = attr(attrs, "src").filter(|s| !s.starts_with("data:"))?;
        let path = src.split(['?', '#']).next()?;
        path.rsplit('/').next().map(String::from)
    };
    named.or_else(file).unwrap_or_default().chars().take(200).collect()
}

impl Parser {
    fn add(&mut self, piece: Inline) {
        let weight = match &piece {
            Inline::Link { url, .. } => PIECE + url.len() / 2,
            _ => PIECE,
        };
        if add(&mut self.line, piece) {
            self.spent += weight;
        }
    }

    fn emit(&mut self, block: Block) {
        self.spent += LINE;
        self.out.push(block);
        for open in self.stack.iter_mut() {
            if let Tag::Paragraph(empty) = &mut open.tag {
                *empty = false;
            }
        }
    }

    fn within(&self, tag: &Tag) -> bool {
        self.stack.iter().any(|o| o.tag == *tag)
    }

    fn text(&mut self, raw: &str) {
        let text = decoded(raw);
        let mut text = text.as_str();
        if let Some(emoji) = self.emoji.take() {
            text = text.strip_prefix(emoji.as_str()).unwrap_or(text);
        }
        if matches!(self.stack.last(), Some(Open { tag: Tag::Object, .. })) {
            if let Some(m) = mention(text.trim()) {
                self.add(m);
                self.spaced = false;
                return;
            }
        }
        let shown = if self.within(&Tag::Code) {
            text.split('\n').map(|l| printable(&l.replace('\t', "    ").replace('\u{a0}', " "))).collect::<Vec<_>>().join("\n")
        } else {
            let mut shown = String::with_capacity(text.len());
            for c in text.chars() {
                let space = c.is_ascii_whitespace();
                if !(space && self.spaced) {
                    shown.push(if space || c == '\u{a0}' { ' ' } else { c });
                }
                self.spaced = space;
            }
            printable(&shown)
        };
        let shown = self.charged(shown);
        if shown.is_empty() {
            return;
        }
        let style = self.style;
        match self.link.clone() {
            Some(url) => {
                self.labelled = true;
                self.add(Inline::Link { url, label: Some(shown), style });
            }
            None => self.add(Inline::Text { text: shown, style }),
        }
    }

    /// How deep in lists the line is.
    fn indent(&self) -> u8 {
        self.stack.iter().filter(|o| matches!(o.tag, Tag::List(_))).count().saturating_sub(1) as u8
    }

    /// An item whose first content is not text (code, a picture): its marker, before that.
    fn begin_item(&mut self) {
        if self.table.is_some() {
            return;
        }
        let marker = self.stack.iter_mut().rev().find_map(|o| if let Tag::Item(marker) = &mut o.tag { Some(marker.take()) } else { None });
        if let Some(marker) = marker.flatten() {
            let (indent, quoted) = (self.indent(), self.within(&Tag::Quote));
            self.emit(Block::Item { indent, marker, quoted, text: vec![] });
        }
    }

    /// `text` as far as the limit goes, counted.
    fn charged(&mut self, mut text: String) -> String {
        let (mut left, mut half) = (LIMIT.saturating_sub(self.spent), false);
        let cut = text.char_indices().find(|(_, c)| {
            half = !half;
            let cost = if *c == '\n' { LINE } else { usize::from(half) };
            let over = cost > left;
            left = left.saturating_sub(cost);
            over
        });
        if let Some((at, _)) = cut {
            text.truncate(at);
            left = 0;
        }
        self.spent = LIMIT.saturating_sub(left).max(self.spent);
        text
    }

    /// The line read so far goes where it belongs: the cell, the item, the heading… it is in.
    fn end_line(&mut self) {
        let mut line = std::mem::take(&mut self.line);
        self.spaced = true;
        if let Some(Inline::Text { text, .. }) = line.first_mut() {
            let skip = text.len() - text.trim_start_matches('\n').len();
            text.drain(..skip);
        }
        while let Some(Inline::Text { text, .. }) = line.last_mut() {
            text.truncate(text.trim_end().len());
            if !text.is_empty() {
                break;
            }
            line.pop();
        }
        if line.is_empty() {
            return;
        }
        // The innermost element that says what the line is (a quote in an item: the item, quoted).
        let mut place = self.stack.iter().rposition(|o| matches!(o.tag, Tag::Item(_) | Tag::Heading(_) | Tag::Code | Tag::Quote));
        if let Some(n) = place.filter(|&n| self.stack[n].tag == Tag::Quote) {
            place = self.stack[..n].iter().rposition(|o| matches!(o.tag, Tag::Item(_))).or(place);
        }
        if place.is_some_and(|n| matches!(self.stack[n].tag, Tag::Heading(_) | Tag::Code)) {
            self.begin_item();
        }
        let (indent, quoted) = (self.indent(), self.within(&Tag::Quote));
        let place = place.map(|n| &mut self.stack[n].tag);
        if let Some(table) = self.table.as_mut() {
            if let Some(Tag::Item(marker)) = place {
                if let Some(m) = marker.take() {
                    line.insert(0, Inline::Text { text: format!("{} ", m.sign()), style: Style::default() });
                }
            }
            if !table.cell || table.rows.last().is_none_or(Vec::is_empty) {
                table.start_cell();
                table.cell = false;
            }
            if let Some(cell) = table.rows.last_mut().and_then(|r| r.last_mut()) {
                if !cell.is_empty() {
                    add(cell, Inline::Text { text: "\n".into(), style: Style::default() });
                }
                for piece in line {
                    add(cell, piece);
                }
            }
            return;
        }
        let block = match place {
            Some(Tag::Item(marker)) => Block::Item { indent, marker: marker.take().unwrap_or(Marker::None), quoted, text: line },
            Some(Tag::Heading(level)) => Block::Heading { level: *level, text: line },
            Some(Tag::Quote) => Block::Quote(line),
            Some(Tag::Code) => Block::Code(
                line.into_iter()
                    .map(|i| match i {
                        Inline::Text { text, .. } => text,
                        Inline::Link { url, label, .. } => label.unwrap_or(url),
                        Inline::Emoji { name, .. } => format!(":{name}:"),
                        Inline::User { id } => format!("@{id}"),
                        Inline::Channel { id, .. } => format!("#{id}"),
                        _ => String::new(),
                    })
                    .collect(),
            ),
            _ => Block::Paragraph(line),
        };
        self.emit(block);
    }

    fn open(&mut self, name: String, attrs: &str) {
        self.emoji = None;
        match name.as_str() {
            "br" => {
                self.spent += LINE;
                self.add(Inline::Text { text: "\n".into(), style: self.style });
                self.spaced = true;
                return;
            }
            "hr" => {
                self.end_line();
                if self.table.is_none() {
                    self.begin_item();
                    self.emit(Block::Rule);
                }
                return;
            }
            "img" if attr(attrs, "data-is-slack").or_else(|| attr(attrs, "data-is-slack-emoji")).is_some() => {
                // (Without a name: the text after it says it.)
                let emoji = attr(attrs, "alt").map(|a| a.trim_matches(':').to_string()).filter(|a| !a.is_empty());
                if let Some(name) = emoji {
                    self.emoji = Some(format!(":{name}:"));
                    self.add(Inline::Emoji { name, unicode: None });
                    self.spaced = false;
                }
                return;
            }
            "img" | "iframe" | "video" | "audio" | "object" | "embed" => {
                let (picture, name) = (name == "img", embed_name(attrs));
                if self.table.is_some() {
                    self.add(Inline::Text { text: format!("{} {name}", if picture { "🖼" } else { "📎" }), style: Style::default() });
                } else {
                    self.end_line();
                    self.begin_item();
                    self.emit(Block::Embed { picture, name });
                }
            }
            _ => {}
        }
        if is_void(&name) {
            return;
        }
        if is_block(&name) {
            self.end_line();
        }
        self.close_implied(&name);
        if self.stack.len() >= MAX_DEPTH {
            self.over += 1;
            return;
        }
        let (style, link, labelled) = (self.style, self.link.clone(), self.labelled);
        let tag = self.tag(&name, attrs);
        self.stack.push(Open { name, tag, style, link, labelled });
    }

    /// What element `name` is here; a style or a link is on from now.
    fn tag(&mut self, name: &str, attrs: &str) -> Tag {
        let class = |c: &str| attr(attrs, "class").is_some_and(|v| v.split(' ').any(|w| w == c));
        match name {
            "b" | "strong" => self.style.bold = true,
            "i" | "em" => self.style.italic = true,
            "s" | "del" | "strike" => self.style.strike = true,
            "code" | "tt" if !self.within(&Tag::Code) => self.style.code = true,
            "a" | "lnk" => match web_address(attrs) {
                Some(url) => (self.link, self.labelled) = (Some(url), false),
                None => return Tag::Object,
            },
            "control" => return Tag::Object,
            "h1" => return Tag::Heading(1),
            "h2" => return Tag::Heading(2),
            "h3" | "h4" | "h5" | "h6" => return Tag::Heading(3),
            "pre" => return Tag::Code,
            "p" => return if class("prettyprint") { Tag::Code } else { Tag::Paragraph(true) },
            "blockquote" => return Tag::Quote,
            "div" => {
                if let Some(kind) = attr(attrs, "data-section-style") {
                    return Tag::Section(match kind.as_str() {
                        "6" => Marker::Number(1),
                        "7" => Marker::Task(false),
                        _ => Marker::Bullet,
                    });
                }
                if class("flexbox") {
                    return Tag::Columns(false);
                }
                if class("flexbox-column") {
                    // (A blank line between it and the column before.)
                    let later = match self.stack.last_mut() {
                        Some(Open { tag: Tag::Columns(seen), .. }) => std::mem::replace(seen, true),
                        _ => false,
                    };
                    if later && self.table.is_none() && !matches!(self.out.last(), Some(Block::Blank)) {
                        self.emit(Block::Blank);
                    }
                    return Tag::Block;
                }
                // A callout is a `div` that says nothing about itself.
                return if attrs.trim().is_empty() { Tag::Quote } else { Tag::Block };
            }
            "ol" => return Tag::List(Marker::Number(1)),
            "ul" => {
                let section = self.stack.iter().rev().find_map(|o| if let Tag::Section(kind) = o.tag { Some(kind) } else { None });
                return Tag::List(section.unwrap_or(Marker::Bullet));
            }
            "li" => {
                let value = attr(attrs, "value").and_then(|v| v.parse::<u32>().ok());
                let checked = class("checked");
                let list = self.stack.iter_mut().rev().find_map(|o| if let Tag::List(kind) = &mut o.tag { Some(kind) } else { None });
                return Tag::Item(Some(match list {
                    Some(Marker::Number(next)) => {
                        let n = value.unwrap_or(*next);
                        *next = n.saturating_add(1);
                        Marker::Number(n)
                    }
                    Some(Marker::Task(_)) => Marker::Task(checked),
                    _ if checked => Marker::Task(true),
                    _ => Marker::Bullet,
                }));
            }
            "table" if self.table.is_some() => return Tag::Nested,
            "table" => {
                self.table = Some(TableRows::default());
                return Tag::Table;
            }
            "tr" | "td" | "th" if self.stack.iter().rev().find(|o| matches!(o.tag, Tag::Table | Tag::Nested)).is_some_and(|o| o.tag == Tag::Table) => {
                let Some(table) = self.table.as_mut() else { return Tag::Block };
                table.cell = name != "tr";
                self.spent += LINE;
                if name == "tr" {
                    table.rows.push(Vec::new());
                    return Tag::Row;
                }
                table.header |= name == "th" && table.rows.len() <= 1 && table.rows.last().is_none_or(Vec::is_empty);
                table.start_cell();
                return Tag::Cell;
            }
            _ if is_block(name) => return Tag::Block,
            _ => {}
        }
        Tag::Inline
    }

    /// Opening `name` closes what can't hold it (a paragraph, an item, a row or a cell left open).
    fn close_implied(&mut self, name: &str) {
        let (closes, within): (&[&str], &[&str]) = match name {
            "li" => (&["li"], &["ul", "ol", "table"]),
            "tr" => (&["tr"], &["table"]),
            "td" | "th" => (&["td", "th"], &["table", "tr"]),
            _ if is_block(name) => (&["p"], &["li", "td", "th", "div", "blockquote"]),
            _ => return,
        };
        for n in (0..self.stack.len()).rev() {
            let open = self.stack[n].name.as_str();
            if closes.contains(&open) {
                self.close_to(n);
                return;
            }
            if within.contains(&open) {
                return;
            }
        }
    }

    fn close(&mut self, name: &str) {
        self.emoji = None;
        if is_void(name) {
            return;
        }
        if is_block(name) {
            self.end_line();
        }
        if self.over > 0 {
            self.over -= 1;
            return;
        }
        let of_table = matches!(name, "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th");
        for n in (0..self.stack.len()).rev() {
            if self.stack[n].name == name {
                self.close_to(n);
                return;
            }
            // (A stray end in a cell does not close the table.)
            if self.stack[n].tag == Tag::Cell && !of_table {
                return;
            }
        }
    }

    /// Close the open elements from the `n`th on.
    fn close_to(&mut self, n: usize) {
        while self.stack.len() > n {
            let inline = self.stack.last().is_some_and(|o| matches!(o.tag, Tag::Inline | Tag::Object));
            if inline {
                // A link that showed nothing: its address.
                let Some(open) = self.stack.pop() else { return };
                if let Some(url) = self.link.take().filter(|_| !self.labelled && matches!(open.name.as_str(), "a" | "lnk")) {
                    self.add(Inline::Link { url, label: None, style: self.style });
                    self.spaced = false;
                }
                (self.style, self.link, self.labelled) = (open.style, open.link, open.labelled || self.labelled);
                continue;
            }
            self.end_line();
            let Some(open) = self.stack.pop() else { return };
            (self.style, self.link, self.labelled) = (open.style, open.link, open.labelled);
            match open.tag {
                Tag::Paragraph(true) if self.table.is_none() => {
                    let place = self.stack.iter().rev().find(|o| matches!(o.tag, Tag::Item(_) | Tag::Quote)).map(|o| &o.tag);
                    match place {
                        Some(Tag::Item(_)) => {}
                        Some(_) => self.emit(Block::Quote(vec![])),
                        None => self.emit(Block::Blank),
                    }
                }
                Tag::Item(Some(marker)) if self.table.is_none() => {
                    let (indent, quoted) = (self.indent(), self.within(&Tag::Quote));
                    self.emit(Block::Item { indent, marker, quoted, text: vec![] });
                }
                Tag::Cell => {
                    if let Some(table) = self.table.as_mut() {
                        table.cell = false;
                    }
                }
                Tag::Table => {
                    if let Some(mut table) = self.table.take() {
                        table.rows.retain(|r| !r.is_empty());
                        if !table.rows.is_empty() {
                            self.emit(Block::Table { header: table.header, rows: table.rows });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn finish(&mut self) {
        self.end_line();
        self.close_to(0);
    }
}

impl TableRows {
    /// A cell of its own in the last row; past [`MAX_COLUMNS`], the last one goes on.
    fn start_cell(&mut self) {
        if self.rows.is_empty() {
            self.rows.push(Vec::new());
        }
        if let Some(row) = self.rows.last_mut().filter(|r| r.len() < MAX_COLUMNS) {
            row.push(Vec::new());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Inline {
        Inline::Text { text: s.into(), style: Style::default() }
    }

    fn styled(s: &str, set: impl Fn(&mut Style)) -> Inline {
        let mut style = Style::default();
        set(&mut style);
        Inline::Text { text: s.into(), style }
    }

    fn p(s: &str) -> Block {
        Block::Paragraph(vec![t(s)])
    }

    fn item(indent: u8, marker: Marker, s: &str) -> Block {
        Block::Item { indent, marker, quoted: false, text: vec![t(s)] }
    }

    fn link(url: &str, label: &str) -> Inline {
        Inline::Link { url: url.into(), label: Some(label.into()), style: Style::default() }
    }

    #[test]
    fn headings_and_paragraphs() {
        let got = parse("<div class=\"quip-canvas-content\"><h1 id=\"a\">Plan</h1>\n<p id=\"b\" class=\"line\"></p>\n<h2>Next</h2>\n<h3>Small</h3><h5>Smaller</h5><p class=\"line\">one\n  two &lt;3 &amp; &#x27;four&#39;&nbsp;&mdash; &bogus; &</p></div>\n");
        let h = |level, s: &str| Block::Heading { level, text: vec![t(s)] };
        assert_eq!(got, [h(1, "Plan"), Block::Blank, h(2, "Next"), h(3, "Small"), h(3, "Smaller"), p("one two <3 & 'four' — &bogus; &")]);
    }

    #[test]
    fn inline_styles() {
        let got = parse("<p>a <b>bold <i>both</i></b> <em>it</em> <s>old</s><del>er</del> <code>x &lt; y</code><u>u</u></p>");
        let both = styled("both", |s| (s.bold, s.italic) = (true, true));
        let struck = styled("older", |s| s.strike = true);
        assert_eq!(got, [Block::Paragraph(vec![t("a "), styled("bold ", |s| s.bold = true), both, t(" "), styled("it", |s| s.italic = true), t(" "), struck, t(" "), styled("x < y", |s| s.code = true), t("u")])]);
    }

    #[test]
    fn links() {
        let got = parse("<p>see <lnk href=\"https://x.y/a?b=1&amp;c=2\">the <b>page</b></lnk>, <a href='mailto:a@b.c'>mail</a> <lnk href=\"javascript:run()\">no</lnk> <a href=\"https://z.w/\"></a></p>");
        let url = "https://x.y/a?b=1&c=2";
        let bold = Inline::Link { url: url.into(), label: Some("page".into()), style: Style { bold: true, ..Default::default() } };
        assert_eq!(got, [Block::Paragraph(vec![t("see "), link(url, "the "), bold, t(", "), link("mailto:a@b.c", "mail"), t(" no "), Inline::Link { url: "https://z.w/".into(), label: None, style: Style::default() }])]);
    }

    #[test]
    fn mentions_emoji_and_dates() {
        let got = parse("<p class=\"line\"><control id=\"1\" data-remapped=\"true\"><a>@U0EXAMPLE</a></control>  in <control data-remapped=\"true\"><a>#C0EXAMPLE</a></control> <control data-remapped=\"true\"><img src=\"https://img.example/1f389.png\" alt=\"tada\" data-is-slack style=\"width: 18px\">:tada:</img></control> on <control data-remapped=\"true\">May 5th</control> not @U0EXAMPLE</p>");
        let emoji = Inline::Emoji { name: "tada".into(), unicode: None };
        assert_eq!(got, [Block::Paragraph(vec![Inline::User { id: "U0EXAMPLE".into() }, t(" in "), Inline::Channel { id: "C0EXAMPLE".into(), name: None }, t(" "), emoji, t(" on May 5th not @U0EXAMPLE")])]);
    }

    #[test]
    fn lists() {
        use Marker::*;
        let got = parse("<div data-section-style='5' class=\"list\"><ul id='a'><li id='1' value='1'><span>one</span><br/></li>\n<li><span>two</span><br/></li>\n<ul><li><span>deeper</span><br/></li>\n</ul>\n<li><span></span><br/></li></ul>\n</div>");
        assert_eq!(got, [item(0, Bullet, "one"), item(0, Bullet, "two"), item(1, Bullet, "deeper"), Block::Item { indent: 0, marker: Bullet, quoted: false, text: vec![] }]);
        let got = parse("<div data-section-style='6'><ul><li value='1'>a</li><li>b</li><ul><li>b1</li><li>b2</li></ul><li>c</li><li value='7'>d</li><li>e</li></ul></div><div data-section-style=\"6\"><ul><li>again</li></ul></div>");
        assert_eq!(got, [item(0, Number(1), "a"), item(0, Number(2), "b"), item(1, Number(1), "b1"), item(1, Number(2), "b2"), item(0, Number(3), "c"), item(0, Number(7), "d"), item(0, Number(8), "e"), item(0, Number(1), "again")]);
        let got = parse("<div data-section-style='7'><ul><li class='checked' value='1'><span>done</span><br/></li><li><span>open</span><br/></li></ul></div>");
        assert_eq!(got, [item(0, Task(true), "done"), item(0, Task(false), "open")]);
        // Plain HTML's: no section, an `ol`, a list inside its item, an item never closed, two paragraphs in one.
        let got = parse("<ol><li>a<ul><li>b</ul><li><p>c</p><p>d</p></li></ol>");
        assert_eq!(got, [item(0, Number(1), "a"), item(1, Bullet, "b"), item(0, Number(2), "c"), item(0, None, "d")]);
    }

    #[test]
    fn quotes_callouts_rules_and_code() {
        let got = parse("<blockquote><p class=\"line\">quoted</p>\n<p class=\"line\"></p>\n<p class=\"prettyprint line\"> fn main() {<br>   say(\"hi &lt;there&gt;\");<br>   }<br>   <br>  </p>\n</blockquote><hr style='width:100%'><div><p class=\"line\">called out</p>\n</div><pre>a\n  b\n</pre>after");
        assert_eq!(
            got,
            [Block::Quote(vec![t("quoted")]), Block::Quote(vec![]), Block::Code(" fn main() {\n   say(\"hi <there>\");\n   }".into()), Block::Rule, Block::Quote(vec![t("called out")]), Block::Code("a\n  b".into()), p("after")]
        );
    }

    #[test]
    fn lists_and_quotes_in_each_other() {
        use Marker::*;
        let quoted = |indent, marker, s: &str| Block::Item { indent, marker, quoted: true, text: vec![t(s)] };
        let got = parse("<blockquote><p>why</p><ul><li>one</li><ul><li>deeper</li></ul></ul></blockquote><ul><li>plain</li></ul>");
        assert_eq!(got, [Block::Quote(vec![t("why")]), quoted(0, Bullet, "one"), quoted(1, Bullet, "deeper"), item(0, Bullet, "plain")]);
        let got = parse("<ul><li><blockquote><p>said</p><p>more</p></blockquote></li><li><pre>code</pre></li><li><img alt='pic'></li></ul>");
        let empty = Block::Item { indent: 0, marker: Bullet, quoted: false, text: vec![] };
        assert_eq!(got, [quoted(0, Bullet, "said"), quoted(0, None, "more"), empty.clone(), Block::Code("code".into()), empty, Block::Embed { picture: true, name: "pic".into() }]);
        assert_eq!(plain_text(&got[..2], &|i| if let Inline::Text { text, .. } = i { text.clone() } else { String::new() }), "> • said\n>   more");
    }

    #[test]
    fn a_user_group_is_a_mention() {
        assert_eq!(parse("<p><control><a>@S0EXAMPLE</a></control></p>"), [Block::Paragraph(vec![Inline::Usergroup { id: "S0EXAMPLE".into(), handle: None }])]);
    }

    #[test]
    fn what_slack_writes_is_a_canvas_and_other_pages_are_not() {
        let samples = [include_str!("../tests/fixtures/canvas-1.html"), include_str!("../tests/fixtures/canvas-2.html")];
        for html in samples {
            let blocks = read(html).expect("a canvas");
            assert_eq!(blocks[0], Block::Heading { level: 1, text: vec![t("Reader sample")] });
            assert!(blocks.contains(&item(0, Marker::Task(true), "open task")) && blocks.contains(&item(0, Marker::Task(false), "second task")));
        }
        assert!(read("<div class=\"quip-canvas-content\"></div>").is_ok_and(|b| b.is_empty()), "an empty one");
        for html in ["", "<html><body><h1>Sign in to your workspace</h1><form></form></body></html>"] {
            assert_eq!(read(html), Err(CanvasError::Unexpected), "{html}");
        }
    }

    #[test]
    fn columns_go_one_under_the_other() {
        let got = parse("<p>before</p><div class='flexbox'><div class='flexbox-column'><p class=\"line\">left</p>\n</div>\n<div class='flexbox-column'><p class=\"line\">right</p></div></div><p>after</p>");
        assert_eq!(got, [p("before"), p("left"), Block::Blank, p("right"), p("after")]);
    }

    #[test]
    fn tables() {
        let got = parse("<table data-header=\"true\"><tr><th><p>Name</p></th><th><p>Note</p></th></tr><tr><td><p>a</p><p>b</p></td><td><p><b>c</b></p></td></tr><tr><td></td></tr></table>");
        let head = vec![vec![t("Name")], vec![t("Note")]];
        assert_eq!(got, [Block::Table { header: true, rows: vec![head, vec![vec![t("a\nb")], vec![styled("c", |s| s.bold = true)]], vec![vec![]]] }]);
        // Cells and rows never closed, a table in a cell, text beside the cells.
        let got = parse("<table><tr><td>a<td>b<tr><td>c<table><tr><td>in</td></tr></table></td>loose</table>end");
        assert_eq!(got, [Block::Table { header: false, rows: vec![vec![vec![t("a")], vec![t("b")]], vec![vec![t("c\nin")], vec![t("loose")]]] }, p("end")]);
        // More columns than a window holds: what is past them goes into the last one.
        let wide = parse(&format!("<table><tr>{}</tr></table>", (0..MAX_COLUMNS + 2).map(|n| format!("<td>{n}</td>")).collect::<String>()));
        let Block::Table { rows, .. } = &wide[0] else { panic!("{wide:?}") };
        assert_eq!(rows[0].len(), MAX_COLUMNS);
        assert_eq!(rows[0][MAX_COLUMNS - 1], [t(&format!("{}\n{}\n{}", MAX_COLUMNS - 1, MAX_COLUMNS, MAX_COLUMNS + 1))]);
    }

    #[test]
    fn what_is_not_drawn_is_named() {
        let got = parse("<p>a<img src=\"https://x.y/files/shot%20one.png?t=1\">b</p><img src='https://x.y/z.png' alt='The office'><iframe src=\"https://x.y/v/clip.mp4\"></iframe><img><table><tr><td><img alt='in a cell'></td></tr></table>");
        let embed = |picture, name: &str| Block::Embed { picture, name: name.into() };
        assert_eq!(got, [p("a"), embed(true, "shot%20one.png"), p("b"), embed(true, "The office"), embed(false, "clip.mp4"), embed(true, ""), Block::Table { header: false, rows: vec![vec![vec![t("🖼 in a cell")]]] }]);
    }

    #[test]
    fn unknown_markup_shows_its_text_and_scripts_do_not() {
        let got = parse("<!doctype html><!-- a <p>comment</p> --><title>t</title><style>p{}</style><SCRIPT>if (a < b) {'</p>'}</SCRIPT><novelty x='>'>new <thing>words</thing></novelty><p>1 < 2 <> 3</p></nothing><script>never closed <p>x</p>");
        assert_eq!(got, [p("new words"), p("1 < 2 <> 3")]);
    }

    #[test]
    fn what_could_fool_the_terminal_is_dropped() {
        let got = parse("<p>a\u{1b}[2Jb&#27;]8;;x&#x202e;c\u{2066}d&#0;&#xD800;\u{200b}</p><table><tr><td>\u{9b}x</td></tr></table><img alt='\u{1b}y\u{202e}'><p class='prettyprint'>\u{1b}c\td</p><p><img data-is-slack alt='a\u{1b}b'></p>");
        assert_eq!(
            got,
            [
                p("a[2Jb]8;;xcd\u{fffd}"),
                Block::Table { header: false, rows: vec![vec![vec![t("x")]]] },
                Block::Embed { picture: true, name: "y".into() },
                Block::Code("c    d".into()),
                Block::Paragraph(vec![Inline::Emoji { name: "ab".into(), unicode: None }]),
            ]
        );
        let got = parse("<p><a href='https://x.y/\u{1b}a&#10;b'>l</a></p>");
        assert_eq!(got, [Block::Paragraph(vec![link("https://x.y/a b", "l")])]);
    }

    /// A canvas with every kind of markup.
    const EVERYTHING: &str = "<div class=\"quip-canvas-content\"><h1 id=\"a\">Sample</h1>\n<p class=\"line\"></p><div data-section-style='7' class=\"x\"><ul id='b'><li class='checked' value='1'><span id=\"c\">done</span><br/></li><ul><li>in</li></ul></ul></div><p class=\"line\"><control data-remapped=\"true\"><a>@U0EXAMPLE</a></control> é &amp; <lnk href=\"https://x.y/?a=1&amp;b=2\">l</lnk> <control><img src=\"https://x.y/1.png\" alt=\"tada\" data-is-slack>:tada:</img></control></p><hr style='w'><div><p>call</p></div><blockquote><p class=\"prettyprint line\">a<br>  b</p></blockquote><table data-header=\"true\"><tr><th><p>A</p></th></tr><tr><td><p>1 <b>2</b></p></td></tr></table><div class='flexbox'><div class='flexbox-column'><p>x</p></div></div><!-- c --><script>s</script></div>";

    #[test]
    fn cut_off_and_shuffled_markup_never_fails() {
        for end in (0..=EVERYTHING.len()).filter(|n| EVERYTHING.is_char_boundary(*n)) {
            parse(&EVERYTHING[..end]);
            parse(&EVERYTHING[end..]);
        }
        // Pieces of it in a random order (a fixed seed).
        let pieces: Vec<&str> = EVERYTHING.split_inclusive(['>', '\'', '"', ';', ' ']).collect();
        let mut seed = 7u64;
        for _ in 0..3000 {
            let mut html = String::new();
            for _ in 0..40 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                html.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
            }
            plain_text(&parse(&html), &|_| String::new());
        }
    }

    #[test]
    fn a_deep_or_hostile_document_is_parsed_in_time() {
        let start = std::time::Instant::now();
        let deep = |tag: &str| parse(&format!("{}x{}<p>after</p>", format!("<{tag}>").repeat(100_000), format!("</{tag}>").repeat(100_000)));
        for tag in ["div", "b", "blockquote", "ul", "table", "td", "control"] {
            let got = deep(tag);
            let text = plain_text(&got, &|i| match i {
                Inline::Text { text, .. } => text.clone(),
                _ => String::new(),
            });
            assert!(text.contains('x') && text.contains("after"), "{tag}");
        }
        for piece in ["<", "<!--", "<a ", "<a href=\"", "&", "&#", "<script>", "</", "<p>x", "<hr>", "<td>", "<b>x</b>", "<img alt=x>", "x ", "<ul><li>"] {
            parse(&piece.repeat(1_000_000 / piece.len()));
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(60), "{:?}", start.elapsed());
    }

    #[test]
    fn a_long_address_is_not_kept_for_every_piece() {
        let words = "<b>x</b>y".repeat(50_000);
        let got = parse(&format!("<lnk href=\"https://x.y/{}\">{words}</lnk>", "a".repeat(2000)));
        let held: usize = got.iter().map(|b| if let Block::Paragraph(items) = b { items.iter().map(|i| if let Inline::Link { url, .. } = i { url.len() } else { 0 }).sum() } else { 0 }).sum();
        assert!(held < 20_000_000 && got.last() == Some(&Block::Cut), "{held}");
        // One no browser would take is no link.
        assert_eq!(parse(&format!("<lnk href=\"https://x.y/{}\">x</lnk>", "a".repeat(100_000))), [p("x")]);
    }

    #[test]
    fn a_long_canvas_is_cut() {
        let lines = |blocks: &[Block]| plain_text(blocks, &|i| if let Inline::Text { text, .. } = i { text.clone() } else { String::new() }).lines().count();
        for html in [
            "<hr>".repeat(MAX_LINES + 10),
            "<p></p>".repeat(MAX_LINES + 10),
            format!("<p>{}</p>", "<br>x".repeat(2 * MAX_LINES)),
            format!("<pre>{}</pre>", "x\n".repeat(2 * MAX_LINES)),
            format!("<pre>{}</pre>", "x&#10;".repeat(2 * MAX_LINES)),
            format!("<table><tr><td>{}</td></tr></table>", "<br>x".repeat(2 * MAX_LINES)),
            "<table>".to_string() + &"<tr><td>a</td><td>b</td></tr>".repeat(MAX_LINES),
            format!("<p>{}</p>", "word ".repeat(800_000)),
        ] {
            let got = parse(&html);
            assert!(got.last() == Some(&Block::Cut) && lines(&got) <= MAX_LINES + 2, "{}: {} lines", &html[..20], lines(&got));
        }
        // A long one that is fine: 5000 paragraphs of 200 characters with a few styles each.
        let fine = parse(&format!("<p>{} <b>bold</b> <i>italic</i> <a href='https://x.y/'>link</a></p>", "words ".repeat(33)).repeat(5000));
        assert_eq!((fine.len(), fine.last() == Some(&Block::Cut)), (5000, false));
    }

    #[test]
    fn plain_text_of_a_canvas() {
        let name = |i: &Inline| match i {
            Inline::Text { text, .. } => text.clone(),
            Inline::User { id } => format!("@{id}"),
            Inline::Link { label, .. } => label.clone().unwrap_or_default(),
            Inline::Emoji { name, .. } => format!(":{name}:"),
            _ => String::new(),
        };
        assert_eq!(
            plain_text(&parse(EVERYTHING), &name),
            "Sample\n\n☑ done\n  ☐ in\n@U0EXAMPLE é & l :tada:\n---\n> call\na\n  b\nA\n1 2\nx"
        );
        let table = parse("<table><tr><td>a<br>b</td><td>c</td></tr></table><ol><li>one</li></ol><ul><li>two</li></ul><img alt=pic><img>");
        assert_eq!(plain_text(&table, &name), "a b | c\n1. one\n• two\n[pic]\n[picture]");
    }
}
