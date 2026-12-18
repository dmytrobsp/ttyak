//! Slack message formatting → a small document model the UI can render.
//!
//! Two sources: `rich_text` blocks (precise, sent by the official clients) and legacy
//! mrkdwn `text` (bots, older messages). Both become `Vec<Block>`.

use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text { text: String, style: Style },
    User { id: String },
    Channel { id: String, name: Option<String> },
    /// `@here`, `@channel`, `@everyone`
    Broadcast(String),
    Usergroup { id: String, handle: Option<String> },
    Link { url: String, label: Option<String>, style: Style },
    /// `unicode` is the hex code point sequence from rich_text (`1f44b`, `1f468-200d-1f4bb`).
    Emoji { name: String, unicode: Option<String> },
    /// A canvas put into the text: its file's id and address (it comes without a title).
    Canvas { id: String, url: String },
    /// An element of a kind not known here that says nothing for itself: the kind.
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Quote(Vec<Inline>),
    Code(String),
    List { ordered: bool, indent: u8, items: Vec<Vec<Inline>> },
}

fn text(s: &str, style: Style) -> Inline {
    Inline::Text { text: s.to_string(), style }
}

/// The character the terminal draws pictures with (kitty's placeholder): never text.
pub const PICTURE_CELL: char = '\u{10EEEE}';

/// Another person's text as it can be drawn: without control characters, the characters that reorder text, the
/// invisible ones and [`PICTURE_CELL`]; a line break or a tab is a space.
pub fn printable(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' | '\t' | '\u{2028}' | '\u{2029}' => Some(' '),
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{200B}' | '\u{2060}' | '\u{FEFF}' => None,
            PICTURE_CELL => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// Decode the three HTML entities Slack escapes in text.
pub fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

// ---- rich_text blocks ---------------------------------------------------------------

fn style_of(v: &Value) -> Style {
    let s = &v["style"];
    Style {
        bold: s["bold"].as_bool().unwrap_or(false),
        italic: s["italic"].as_bool().unwrap_or(false),
        strike: s["strike"].as_bool().unwrap_or(false),
        code: s["code"].as_bool().unwrap_or(false),
    }
}

/// An element of a kind not known here (or a known one without what it should have): what it says for itself.
fn unknown(el: &Value) -> Inline {
    let s = |k: &str| el[k].as_str().filter(|v| !v.is_empty());
    match (s("text"), s("url")) {
        (None, Some(url)) => Inline::Link { url: unescape(url), label: None, style: style_of(el) },
        (said, _) => match said.or(s("name")).or(s("fallback")) {
            Some(said) => text(said, style_of(el)),
            None => Inline::Unknown(s("type").unwrap_or("?").to_string()),
        },
    }
}

fn rich_inlines(elements: &Value) -> Vec<Inline> {
    let mut out = Vec::new();
    for el in elements.as_array().into_iter().flatten() {
        let s = |k: &str| el[k].as_str().map(String::from);
        let has = |k: &str| el[k].as_str().is_some_and(|v| !v.is_empty());
        match el["type"].as_str().unwrap_or("") {
            "text" => out.push(text(el["text"].as_str().unwrap_or(""), style_of(el))),
            // The address comes HTML-escaped (`&amp;`), as in mrkdwn text.
            "link" => out.push(Inline::Link { url: unescape(el["url"].as_str().unwrap_or("")), label: s("text"), style: style_of(el) }),
            "user" => out.push(Inline::User { id: s("user_id").unwrap_or_default() }),
            "channel" => out.push(Inline::Channel { id: s("channel_id").unwrap_or_default(), name: None }),
            "usergroup" => out.push(Inline::Usergroup { id: s("usergroup_id").unwrap_or_default(), handle: None }),
            "broadcast" => out.push(Inline::Broadcast(s("range").unwrap_or_else(|| "here".into()))),
            "emoji" => out.push(Inline::Emoji { name: s("name").unwrap_or_default(), unicode: s("unicode") }),
            "date" if has("fallback") => out.push(text(el["fallback"].as_str().unwrap_or(""), Style::default())),
            "color" if has("value") => out.push(text(el["value"].as_str().unwrap_or(""), Style::default())),
            "canvas" if has("file_id") => out.push(Inline::Canvas { id: s("file_id").unwrap_or_default(), url: unescape(el["url"].as_str().unwrap_or("")) }),
            // A link to a message (its `text`: the author's words, or the address again).
            "message_mention" if has("url") => out.push(Inline::Link { url: unescape(el["url"].as_str().unwrap_or("")), label: s("text").filter(|t| !t.is_empty()), style: style_of(el) }),
            _ => out.push(unknown(el)),
        }
    }
    out
}

fn preformatted_text(elements: &Value) -> String {
    rich_inlines(elements)
        .into_iter()
        .map(|i| match i {
            Inline::Text { text, .. } => text,
            Inline::Link { url, label, .. } => label.unwrap_or(url),
            Inline::Emoji { name, .. } => format!(":{name}:"),
            Inline::User { id } => format!("<@{id}>"),
            Inline::Channel { id, .. } => format!("<#{id}>"),
            Inline::Usergroup { id, .. } => format!("<!subteam^{id}>"),
            Inline::Broadcast(range) => format!("@{range}"),
            Inline::Canvas { id, url } => if url.is_empty() { id } else { url },
            Inline::Unknown(kind) => format!("[{kind}]"),
        })
        .collect()
}

/// Parse a message's `rich_text` blocks; `None` if there are none.
pub fn from_rich_text(blocks: &[Value]) -> Option<Vec<Block>> {
    let mut out = Vec::new();
    let mut found = false;
    for b in blocks.iter().filter(|b| b["type"] == "rich_text") {
        found = true;
        for el in b["elements"].as_array().into_iter().flatten() {
            match el["type"].as_str().unwrap_or("") {
                "rich_text_section" => out.push(Block::Paragraph(rich_inlines(&el["elements"]))),
                "rich_text_quote" => out.push(Block::Quote(rich_inlines(&el["elements"]))),
                "rich_text_preformatted" => out.push(Block::Code(preformatted_text(&el["elements"]))),
                "rich_text_list" => {
                    let items = el["elements"].as_array().into_iter().flatten().map(|item| rich_inlines(&item["elements"])).collect();
                    out.push(Block::List {
                        ordered: el["style"] == "ordered",
                        indent: el["indent"].as_u64().unwrap_or(0).min(8) as u8,
                        items,
                    });
                }
                _ if el["elements"].is_array() => out.push(Block::Paragraph(rich_inlines(&el["elements"]))),
                _ => out.push(Block::Paragraph(vec![unknown(el)])),
            }
        }
    }
    found.then_some(out)
}

// ---- mrkdwn text --------------------------------------------------------------------

/// Parse `<…>` entities: mentions, channels, broadcasts, links.
fn angle_entity(inner: &str, style: Style) -> Inline {
    let (target, label) = match inner.split_once('|') {
        Some((t, l)) => (t, Some(unescape(l))),
        None => (inner, None),
    };
    if let Some(id) = target.strip_prefix('@') {
        return Inline::User { id: id.to_string() };
    }
    if let Some(id) = target.strip_prefix('#') {
        return Inline::Channel { id: id.to_string(), name: label };
    }
    if let Some(rest) = target.strip_prefix('!') {
        if let Some(id) = rest.strip_prefix("subteam^") {
            return Inline::Usergroup { id: id.to_string(), handle: label };
        }
        if let Some(date) = rest.strip_prefix("date^") {
            // <!date^ts^format|fallback>
            return text(&label.unwrap_or_else(|| date.to_string()), style);
        }
        return Inline::Broadcast(rest.to_string());
    }
    Inline::Link { url: unescape(target), label, style }
}

/// Is `c` a character that may border a formatting marker?
fn boundary(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || "(){}[]<>.,;:!?'\"-/".contains(c))
}

/// Inline mrkdwn: `*bold*`, `_italic_`, `~strike~`, `` `code` ``, `<…>`, `:emoji:`.
pub fn parse_inline(src: &str) -> Vec<Inline> {
    let chars: Vec<char> = src.chars().collect();
    let mut out: Vec<Inline> = Vec::new();
    let mut buf = String::new();
    let mut style = Style::default();
    let mut i = 0;
    let flush = |buf: &mut String, out: &mut Vec<Inline>, style: Style| {
        if !buf.is_empty() {
            out.push(text(&unescape(buf), style));
            buf.clear();
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let prev = if i == 0 { None } else { Some(chars[i - 1]) };
        match c {
            '`' if !style.code => {
                if let Some(end) = chars[i + 1..].iter().position(|&x| x == '`') {
                    flush(&mut buf, &mut out, style);
                    let code: String = chars[i + 1..i + 1 + end].iter().collect();
                    out.push(text(&unescape(&code), Style { code: true, ..style }));
                    i += end + 2;
                    continue;
                }
                buf.push(c);
            }
            '<' => {
                if let Some(end) = chars[i + 1..].iter().position(|&x| x == '>') {
                    flush(&mut buf, &mut out, style);
                    let inner: String = chars[i + 1..i + 1 + end].iter().collect();
                    out.push(angle_entity(&inner, style));
                    i += end + 2;
                    continue;
                }
                buf.push(c);
            }
            ':' => {
                // :emoji_name: (letters, digits, _ + - ')
                let rest = &chars[i + 1..];
                let end = rest.iter().position(|&x| x == ':');
                if let Some(end) = end.filter(|&e| e > 0 && e <= 64) {
                    let name: String = rest[..end].iter().collect();
                    if name.chars().all(|x| x.is_ascii_alphanumeric() || "_+-'".contains(x)) {
                        flush(&mut buf, &mut out, style);
                        out.push(Inline::Emoji { name, unicode: None });
                        i += end + 2;
                        continue;
                    }
                }
                buf.push(c);
            }
            '*' | '_' | '~' => {
                let next = chars.get(i + 1).copied();
                let flag = match c {
                    '*' => &mut style.bold,
                    '_' => &mut style.italic,
                    _ => &mut style.strike,
                };
                let opening = !*flag && boundary(prev) && next.is_some_and(|n| !n.is_whitespace())
                    && chars[i + 1..].contains(&c);
                let closing = *flag && prev.is_some_and(|p| !p.is_whitespace()) && boundary(next);
                if opening || closing {
                    flush(&mut buf, &mut out, style);
                    let flag = match c {
                        '*' => &mut style.bold,
                        '_' => &mut style.italic,
                        _ => &mut style.strike,
                    };
                    *flag = !*flag;
                } else {
                    buf.push(c);
                }
            }
            _ => buf.push(c),
        }
        i += 1;
    }
    flush(&mut buf, &mut out, style);
    out
}

/// Block-level mrkdwn: ``` fences and `>` quotes; other lines become paragraphs.
pub fn from_mrkdwn(src: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut rest = src;
    while !rest.is_empty() {
        if let Some(start) = rest.find("```") {
            let before = &rest[..start];
            push_lines(before, &mut out);
            let after = &rest[start + 3..];
            match after.find("```") {
                Some(end) => {
                    out.push(Block::Code(unescape(after[..end].trim_matches('\n'))));
                    rest = &after[end + 3..];
                }
                None => {
                    push_lines(&rest[start..], &mut out);
                    rest = "";
                }
            }
        } else {
            push_lines(rest, &mut out);
            rest = "";
        }
    }
    out
}

fn push_lines(s: &str, out: &mut Vec<Block>) {
    // The newline that separates text from a following/preceding ``` fence is not a line.
    let s = s.strip_suffix('\n').unwrap_or(s);
    let s = s.strip_prefix('\n').unwrap_or(s);
    if s.is_empty() {
        return;
    }
    for line in s.split('\n') {
        if let Some(q) = line.strip_prefix("&gt; ").or_else(|| line.strip_prefix("&gt;")).or_else(|| line.strip_prefix("> ")) {
            out.push(Block::Quote(parse_inline(q)));
        } else {
            out.push(Block::Paragraph(parse_inline(line)));
        }
    }
}

/// Best document for a message: rich_text when present, else mrkdwn text.
pub fn message_blocks(text: &str, blocks: &[Value]) -> Vec<Block> {
    from_rich_text(blocks).filter(|b| !b.is_empty()).unwrap_or_else(|| from_mrkdwn(text))
}

/// A message's `text` as it is edited (saving sends the text alone): where the blocks hold a canvas or a link to a
/// message that the text lacks, its address stands in its place, at the end when the place can't be told. `canvas`
/// gives a canvas' address by its id and the element's own address. None: the blocks hold something not known here, or
/// something beside the rich text (a table), which would be lost.
pub fn edit_text(text: &str, blocks: &[Value], canvas: &dyn Fn(&str, &str) -> String) -> Option<String> {
    const INLINE: [&str; 11] = ["text", "link", "user", "channel", "usergroup", "broadcast", "emoji", "date", "color", "canvas", "message_mention"];
    if blocks.iter().any(|b| b["type"] == "rich_text") && blocks.iter().any(|b| b["type"] != "rich_text") {
        return None;
    }
    // The lines of the blocks (sections, quotes, items).
    let mut lines: Vec<&Vec<Value>> = Vec::new();
    for part in blocks.iter().filter(|b| b["type"] == "rich_text").flat_map(|b| b["elements"].as_array().into_iter().flatten()) {
        match part["type"].as_str().unwrap_or("") {
            "rich_text_section" | "rich_text_quote" | "rich_text_preformatted" => lines.extend(part["elements"].as_array()),
            "rich_text_list" => lines.extend(part["elements"].as_array().into_iter().flatten().filter_map(|item| item["elements"].as_array())),
            _ => return None,
        }
    }
    if lines.iter().flat_map(|l| l.iter()).any(|el| !INLINE.contains(&el["type"].as_str().unwrap_or(""))) {
        return None;
    }
    let first_is_text = blocks.iter().find(|b| b["type"] == "rich_text").is_some_and(|b| b["elements"][0]["type"] == "rich_text_section");
    let mut out = text.to_string();
    // How far the text was followed, and whether the element last looked at ends there.
    let (mut at, mut sure);
    at = 0;
    for (n, line) in lines.into_iter().enumerate() {
        sure = n == 0 && first_is_text;
        for (k, el) in line.iter().enumerate() {
            let kind = el["type"].as_str().unwrap_or("");
            if !matches!(kind, "canvas" | "message_mention") {
                match place_of(&out, at, el) {
                    Some(found) => (at, sure) = (found.end, sure || !blank(el)),
                    None => sure = false,
                }
                continue;
            }
            let address = unescape(el["url"].as_str().unwrap_or(""));
            let (link, there) = if kind == "canvas" {
                let id = el["file_id"].as_str().unwrap_or("");
                let address = canvas(id, &address);
                // Right where the text was followed to, whatever the id is next to (what comes next, or the next one's
                // id); else as a word of its own.
                let next = line.get(k + 1).map(|e| if e["type"] == "canvas" { e["file_id"].as_str().unwrap_or("").to_string() } else { escape(e["text"].as_str().unwrap_or("")) });
                let here = out[at..].strip_prefix(id).filter(|rest| {
                    sure && !id.is_empty() && (!rest.starts_with(char::is_alphanumeric) || next.is_some_and(|n| !n.is_empty() && rest.starts_with(&n)))
                });
                let there = here.map(|_| at..at + id.len()).or_else(|| word_at(&out, at, id));
                (if address.is_empty() { id.to_string() } else { format!("<{}>", escape(&address)) }, there)
            } else {
                let label = el["text"].as_str().filter(|t| !t.is_empty() && *t != address).map(|t| format!("|{}", escape(t))).unwrap_or_default();
                let there = [escape(&address), address.clone()].iter().find_map(|a| word_at(&out, at, a));
                (if address.is_empty() { escape(el["text"].as_str().unwrap_or("")) } else { format!("<{}{label}>", escape(&address)) }, there)
            };
            if let Some(there) = there {
                // In an address already, or Slack's bare id for it.
                let addressed = kind == "message_mention" || out[..there.start].ends_with(['/', '<']) || in_angles(&out, there.start);
                let end = if addressed { close_of(&out, there.end) } else { there.start + link.len() };
                if !addressed {
                    out.replace_range(there, &link);
                }
                (at, sure) = (end, true);
                continue;
            }
            let ends = |el: Option<&Value>, at_end: bool| el.and_then(|e| e["text"].as_str()).is_some_and(|t| if at_end { t.ends_with(char::is_whitespace) } else { t.starts_with(char::is_whitespace) });
            let (before, after) = (k.checked_sub(1).and_then(|k| line.get(k)), line.get(k + 1));
            let next = after.filter(|e| !blank(e)).and_then(|e| place_of(&out, at, e));
            let place = if sure { Some(at) } else { next.map(|r| r.start) };
            let pos = place.unwrap_or(out.len());
            let mut piece = link;
            if !out[..pos].is_empty() && !out[..pos].ends_with(char::is_whitespace) && (place.is_none() || ends(before, true)) {
                piece.insert(0, ' ');
            }
            if pos < out.len() && !out[pos..].starts_with(char::is_whitespace) && ends(after, false) {
                piece.push(' ');
            }
            out.insert_str(pos, &piece);
            (at, sure) = (pos + piece.len(), true);
        }
    }
    Some(out)
}

/// `s` as Slack writes it in a message's text.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A text element of spaces alone.
fn blank(el: &Value) -> bool {
    el["type"] == "text" && el["text"].as_str().is_none_or(|t| t.trim().is_empty())
}

/// Where `word` stands in `text` from `at` on, not as a part of a longer one.
fn word_at(text: &str, at: usize, word: &str) -> Option<std::ops::Range<usize>> {
    if word.is_empty() {
        return None;
    }
    let letter = |c: char| c.is_alphanumeric();
    let found = text[at..].match_indices(word).map(|(n, _)| at + n..at + n + word.len());
    found.into_iter().find(|r| !text[..r.start].ends_with(letter) && !text[r.end..].starts_with(letter))
}

/// Whether `at` is in a `<…>`.
fn in_angles(text: &str, at: usize) -> bool {
    text[..at].rfind('<').is_some_and(|open| !text[open..at].contains('>'))
}

/// The end of the `<…>` that `at` is in (`at` itself outside one).
fn close_of(text: &str, at: usize) -> usize {
    if in_angles(text, at) { text[at..].find('>').map_or(text.len(), |n| at + n + 1) } else { at }
}

/// Where `el` (neither a canvas nor a link to a message) stands in a message's `text` from `at` on, with the spaces
/// that end it.
fn place_of(text: &str, at: usize, el: &Value) -> Option<std::ops::Range<usize>> {
    let s = |k: &str| el[k].as_str().unwrap_or("");
    let find = |what: &str| text[at..].find(what).map(|n| at + n..at + n + what.len());
    let angles = |what: String| find(&what).map(|r| r.start..close_of(text, r.end));
    match s("type") {
        "text" => {
            let own = s("text");
            let found = if own.trim().is_empty() {
                at..at
            } else {
                let last = own.trim().rsplit('\n').next().unwrap_or("").trim();
                let mut r = find(&escape(own.trim())).or_else(|| find(&escape(last)))?;
                if el["style"].is_object() {
                    r.end += text[r.end..].len() - text[r.end..].trim_start_matches(['*', '_', '~', '`']).len();
                }
                r
            };
            let spaces = &own[own.trim_end().len()..];
            let more: usize = text[found.end..].chars().zip(spaces.chars()).take_while(|(there, c)| there == c).map(|(c, _)| c.len_utf8()).sum();
            Some(found.start..found.end + more)
        }
        "link" => {
            let url = unescape(s("url"));
            angles(escape(&url)).or_else(|| angles(url))
        }
        "user" => angles(format!("<@{}", s("user_id"))),
        "channel" => angles(format!("<#{}", s("channel_id"))),
        "usergroup" => angles(format!("<!subteam^{}", s("usergroup_id"))),
        "broadcast" => angles(format!("<!{}", s("range"))),
        "date" => angles("<!date^".into()),
        "emoji" => find(&format!(":{}:", s("name"))),
        "color" => find(s("value")),
        _ => None,
    }
}

/// Decode a rich_text `unicode` value (`1f468-200d-1f4bb`) into a string.
pub fn decode_unicode(hex: &str) -> Option<String> {
    hex.split('-').map(|h| u32::from_str_radix(h, 16).ok().and_then(char::from_u32)).collect()
}

/// Plain-text rendering for notifications and previews, resolving names via `name_of`.
pub fn plain_text(blocks: &[Block], name_of: &dyn Fn(&Inline) -> String) -> String {
    let inline = |items: &[Inline]| items.iter().map(name_of).collect::<String>();
    blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph(i) => inline(i),
            Block::Quote(i) => format!("> {}", inline(i)),
            Block::Code(c) => c.clone(),
            Block::List { items, .. } => items.iter().map(|i| format!("• {}", inline(i))).collect::<Vec<_>>().join("\n"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edited_text_is_never_cut_in_a_character() {
        let pieces = ["é ", "F1", "<https://x.y/F1>", "<@U1", "*日本*", "&amp;", " ", "\n", "/F1>", "x"];
        let els = [
            serde_json::json!({"type": "text", "text": "é "}),
            serde_json::json!({"type": "text", "text": " 日本", "style": {"bold": true}}),
            serde_json::json!({"type": "canvas", "file_id": "F1", "url": ""}),
            serde_json::json!({"type": "message_mention", "url": "https://x.y/é?a&b", "text": "é|>"}),
            serde_json::json!({"type": "user", "user_id": "U1"}),
            serde_json::json!({"type": "canvas"}),
            serde_json::json!({"type": "text", "text": "\u{3000}"}),
        ];
        let mut seed = 5u64;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for _ in 0..20_000 {
            let text: String = (0..next(6)).map(|_| pieces[next(pieces.len())]).collect();
            let line: Vec<Value> = (0..next(5)).map(|_| els[next(els.len())].clone()).collect();
            let blocks = [serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": line}]})];
            assert!(edit_text(&text, &blocks, &|id, _| format!("https://x.y/{id}")).is_some());
        }
    }

    fn b() -> Style {
        Style { bold: true, ..Default::default() }
    }

    #[test]
    fn inline_styles() {
        let got = parse_inline("hi *there* _you_ ~old~ `x*y`");
        assert_eq!(
            got,
            vec![
                text("hi ", Style::default()),
                text("there", b()),
                text(" ", Style::default()),
                text("you", Style { italic: true, ..Default::default() }),
                text(" ", Style::default()),
                text("old", Style { strike: true, ..Default::default() }),
                text(" ", Style::default()),
                text("x*y", Style { code: true, ..Default::default() }),
            ]
        );
    }

    #[test]
    fn no_false_markers() {
        assert_eq!(parse_inline("snake_case_name 2*3*4"), vec![text("snake_case_name 2*3*4", Style::default())]);
    }

    #[test]
    fn entities() {
        let got = parse_inline("<@U1> in <#C1|general> <!here> <https://x.y|site> &lt;3 :wave:");
        assert_eq!(got[0], Inline::User { id: "U1".into() });
        assert_eq!(got[2], Inline::Channel { id: "C1".into(), name: Some("general".into()) });
        assert_eq!(got[4], Inline::Broadcast("here".into()));
        assert_eq!(got[6], Inline::Link { url: "https://x.y".into(), label: Some("site".into()), style: Style::default() });
        assert_eq!(got[7], text(" <3 ", Style::default()));
        assert_eq!(got[8], Inline::Emoji { name: "wave".into(), unicode: None });
    }

    #[test]
    fn unicode_emoji() {
        assert_eq!(decode_unicode("1f44b").as_deref(), Some("👋"));
        assert_eq!(decode_unicode("1f468-200d-1f4bb").as_deref(), Some("👨‍💻"));
        assert_eq!(decode_unicode("zz"), None);
    }

    #[test]
    fn blocks_from_mrkdwn() {
        let got = from_mrkdwn("line\n&gt; quoted\n```let x = 1;```");
        assert_eq!(got.len(), 3);
        assert!(matches!(&got[1], Block::Quote(_)));
        assert_eq!(got[2], Block::Code("let x = 1;".into()));
    }

    #[test]
    fn rich_text_parsing() {
        let blocks: Vec<Value> = serde_json::from_str(
            r#"[{"type":"rich_text","elements":[
                {"type":"rich_text_section","elements":[{"type":"text","text":"bold","style":{"bold":true}},{"type":"user","user_id":"U2"}]},
                {"type":"rich_text_list","style":"ordered","indent":0,"elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"one"}]}]},
                {"type":"rich_text_preformatted","elements":[{"type":"text","text":"code"}]}
            ]}]"#,
        )
        .unwrap();
        let doc = from_rich_text(&blocks).unwrap();
        assert_eq!(doc[0], Block::Paragraph(vec![text("bold", b()), Inline::User { id: "U2".into() }]));
        assert!(matches!(&doc[1], Block::List { ordered: true, .. }));
        assert_eq!(doc[2], Block::Code("code".into()));
        assert!(from_rich_text(&[]).is_none());
    }

    fn section(elements: Value) -> Vec<Inline> {
        let blocks = [serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": elements}]})];
        match from_rich_text(&blocks).unwrap().remove(0) {
            Block::Paragraph(items) => items,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_canvas_in_the_text_is_kept() {
        let got = section(serde_json::json!([{"type": "text", "text": "read "}, {"type": "canvas", "file_id": "F1", "url": "https://acme.slack.com/docs/T1/F1?a=1&amp;b=2"}]));
        assert_eq!(got, vec![text("read ", Style::default()), Inline::Canvas { id: "F1".into(), url: "https://acme.slack.com/docs/T1/F1?a=1&b=2".into() }]);
    }

    #[test]
    fn a_message_mention_is_a_link_to_the_message() {
        let url = "https://acme.slack.com/archives/C1/p1729440000123456";
        let mention = |text: Value| section(serde_json::json!([{"type": "message_mention", "channel_id": "C1", "message_ts": "1729440000.123456", "url": url, "text": text, "author_id": "U1"}]));
        assert_eq!(mention("the plan".into()), vec![Inline::Link { url: url.into(), label: Some("the plan".into()), style: Style::default() }]);
        assert_eq!(mention(Value::Null), vec![Inline::Link { url: url.into(), label: None, style: Style::default() }]);
    }

    #[test]
    fn an_unknown_element_shows_what_it_has() {
        let one = |el: Value| section(Value::Array(vec![el])).into_iter().next();
        let all = serde_json::json!({"type": "novelty", "text": "words", "url": "https://x.y/", "name": "a name", "fallback": "instead", "style": {"bold": true}});
        let without = |keys: &[&str]| {
            let mut el = all.clone();
            keys.iter().for_each(|k| drop(el.as_object_mut().unwrap().remove(*k)));
            one(el)
        };
        assert_eq!(one(all.clone()), Some(text("words", b())));
        assert_eq!(without(&["text"]), Some(Inline::Link { url: "https://x.y/".into(), label: None, style: b() }));
        assert_eq!(without(&["text", "url"]), Some(text("a name", b())));
        assert_eq!(without(&["text", "url", "name"]), Some(text("instead", b())));
        assert_eq!(without(&["text", "url", "name", "fallback"]), Some(Inline::Unknown("novelty".into())));
        // Known ones without what they should have.
        assert_eq!(one(serde_json::json!({"type": "canvas", "url": "https://x.y/"})), Some(Inline::Link { url: "https://x.y/".into(), label: None, style: Style::default() }));
        assert_eq!(one(serde_json::json!({"type": "message_mention", "text": "gone"})), Some(text("gone", Style::default())));
        assert_eq!(one(serde_json::json!({"type": "date", "timestamp": 1})), Some(Inline::Unknown("date".into())));
        assert_eq!(one(serde_json::json!({"type": "date", "timestamp": 1, "fallback": "today"})), Some(text("today", Style::default())));
        assert_eq!(one(serde_json::json!({"odd": 1})), Some(Inline::Unknown("?".into())));
    }

    #[test]
    fn an_unknown_part_of_a_rich_text_shows_its_elements() {
        let blocks = [serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_novelty", "elements": [{"type": "text", "text": "words"}]}]})];
        assert_eq!(from_rich_text(&blocks).unwrap(), vec![Block::Paragraph(vec![text("words", Style::default())])]);
    }

    #[test]
    fn an_unknown_part_without_elements_shows_what_it_has() {
        let part = |p: Value| from_rich_text(&[serde_json::json!({"type": "rich_text", "elements": [p]})]).unwrap();
        assert_eq!(part(serde_json::json!({"type": "rich_text_novelty", "fallback": "instead"})), [Block::Paragraph(vec![text("instead", Style::default())])]);
        assert_eq!(part(serde_json::json!({"type": "rich_text_novelty"})), [Block::Paragraph(vec![Inline::Unknown("rich_text_novelty".into())])]);
    }

    #[test]
    fn a_code_block_keeps_every_element() {
        let blocks = [serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_preformatted", "elements": [
            {"type": "text", "text": "a "}, {"type": "canvas", "file_id": "F1", "url": "https://acme.slack.com/docs/T1/F1"}, {"type": "text", "text": " "},
            {"type": "channel", "channel_id": "C1"}, {"type": "broadcast", "range": "here"}, {"type": "usergroup", "usergroup_id": "S1"}, {"type": "novelty"}]}]})];
        assert_eq!(from_rich_text(&blocks).unwrap(), vec![Block::Code("a https://acme.slack.com/docs/T1/F1 <#C1>@here<!subteam^S1>[novelty]".into())]);
    }

    const DOC: &str = "https://acme.slack.com/docs/T1/F0EXAMPLE";

    /// `text` as it is edited, with one section of `elements`.
    fn edited(text: &str, elements: Value) -> Option<String> {
        edited_in(text, serde_json::json!([{"type": "rich_text_section", "elements": elements}]))
    }

    fn edited_in(text: &str, parts: Value) -> Option<String> {
        edit_text(text, &[serde_json::json!({"type": "rich_text", "elements": parts})], &|id, _| format!("https://acme.slack.com/docs/T1/{id}"))
    }

    #[test]
    fn an_edit_keeps_the_message_s_canvases() {
        let t = |s: &str| serde_json::json!({"type": "text", "text": s});
        let bold = |s: &str| serde_json::json!({"type": "text", "text": s, "style": {"bold": true}});
        let canvas = serde_json::json!({"type": "canvas", "file_id": "F0EXAMPLE", "url": DOC});
        let around = serde_json::json!([t("Proposal & more: "), canvas, t(" please read")]);
        let want = format!("Proposal &amp; more: <{DOC}> please read");
        assert_eq!(edited("Proposal &amp; more: F0EXAMPLE please read", around.clone()), Some(want.clone()), "the bare id");
        for there in [format!("Proposal &amp; more: <{DOC}> please read"), format!("Proposal &amp; more: <{DOC}|Plan> please read")] {
            assert_eq!(edited(&there, around.clone()), Some(there), "the address");
        }
        assert_eq!(edited("Proposal &amp; more:  please read", around.clone()), Some(want.clone()), "neither");
        assert_eq!(edited("Proposal &amp; more: please read", around.clone()), Some(want), "one space for both");
        assert_eq!(edited("something else", around), Some(format!("something else <{DOC}>")), "its place can't be told");
        assert_eq!(edited("read", serde_json::json!([t("read "), canvas])), Some(format!("read <{DOC}>")));
        assert_eq!(edited("first", serde_json::json!([canvas, t(" first")])), Some(format!("<{DOC}> first")));
        assert_eq!(edited("", serde_json::json!([canvas])), Some(format!("<{DOC}>")));
        // After what is not plain text.
        assert_eq!(edited("see *this* <@U1>  :tada:", serde_json::json!([t("see "), bold("this"), canvas, t(" "), {"type": "user", "user_id": "U1"}, t(" "), canvas, t(" "), {"type": "emoji", "name": "tada"}])), Some(format!("see *this*<{DOC}> <@U1> <{DOC}> :tada:")));
        // In a list: before what follows it.
        let item = |elements: Value| serde_json::json!({"type": "rich_text_section", "elements": elements});
        let list = serde_json::json!([item(serde_json::json!([t("intro\n")])), {"type": "rich_text_list", "style": "bullet", "elements": [item(serde_json::json!([t("one")])), item(serde_json::json!([canvas, t(" two")]))]}]);
        assert_eq!(edited_in("intro\n• one\n• two", list), Some(format!("intro\n• one\n• <{DOC}> two")));
    }

    #[test]
    fn an_edit_finds_bare_ids_side_by_side() {
        let canvas = |id: &str| serde_json::json!({"type": "canvas", "file_id": id, "url": ""});
        let t = |s: &str| serde_json::json!({"type": "text", "text": s});
        let a = |id: &str| format!("<https://acme.slack.com/docs/T1/{id}>");
        let both = format!("{}{}", a("F1"), a("F12"));
        assert_eq!(edited("F1F12", serde_json::json!([canvas("F1"), canvas("F12")])), Some(both.clone()));
        assert_eq!(edited("seeF1now", serde_json::json!([t("see"), canvas("F1"), t("now")])), Some(format!("see{}now", a("F1"))));
        // One that is not there is not taken out of another's id.
        assert_eq!(edited("F12", serde_json::json!([canvas("F1"), canvas("F12")])), Some(both));
    }

    #[test]
    fn an_edit_puts_a_canvas_on_its_own_line() {
        let canvas = serde_json::json!({"type": "canvas", "file_id": "F0EXAMPLE", "url": DOC});
        assert_eq!(edited("two\nthree", serde_json::json!([{"type": "text", "text": "two "}, canvas, {"type": "text", "text": "\nthree"}])), Some(format!("two <{DOC}>\nthree")));
    }

    #[test]
    fn a_message_with_a_block_beside_its_text_is_not_edited() {
        let text = serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": "a"}]}]});
        let none = |_: &str, _: &str| String::new();
        assert_eq!(edit_text("a", &[text.clone(), serde_json::json!({"type": "table", "rows": []})], &none), None);
        assert_eq!(edit_text("a", &[text], &none).as_deref(), Some("a"));
    }

    #[test]
    fn an_edit_keeps_links_to_messages() {
        let url = "https://acme.slack.com/archives/C1/p1729440000123456?thread_ts=1.2&cid=C1";
        let escaped = url.replace('&', "&amp;");
        let mention = serde_json::json!([{"type": "text", "text": "as in "}, {"type": "message_mention", "url": escaped, "text": "that one"}]);
        assert_eq!(edited("as in", mention.clone()), Some(format!("as in <{escaped}|that one>")));
        assert_eq!(edited(&format!("as in <{escaped}>"), mention), Some(format!("as in <{escaped}>")));
    }

    #[test]
    fn a_message_with_something_unknown_is_not_edited() {
        for parts in [
            serde_json::json!([{"type": "rich_text_section", "elements": [{"type": "text", "text": "a"}, {"type": "novelty", "text": "words"}]}]),
            serde_json::json!([{"type": "rich_text_list", "elements": [{"type": "rich_text_section", "elements": [{"type": "novelty"}]}]}]),
            serde_json::json!([{"type": "rich_text_novelty", "elements": []}]),
        ] {
            assert_eq!(edited_in("a words", parts.clone()), None, "{parts}");
        }
        assert_eq!(edit_text("a", &[], &|_, _| String::new()).as_deref(), Some("a"), "no blocks: the text is all there is");
    }

    #[test]
    fn printable_text() {
        assert_eq!(printable("a\u{1b}[31mb\u{202e}c\u{2066}d\u{0}\u{9b}\u{200b}"), "a[31mbcd");
        assert_eq!(printable("one\ntwo\tthree\u{2028}four"), "one two three four", "breaks are spaces");
        assert_eq!(printable("a\u{10eeee}\u{305}b\u{e0a0}"), "a\u{305}b\u{e0a0}", "what pictures are drawn with; an icon font's stays");
        assert_eq!(printable("👨\u{200d}💻 é"), "👨\u{200d}💻 é", "an emoji's joiner stays");
    }
}
