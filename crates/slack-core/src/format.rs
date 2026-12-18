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

/// Another person's text as it can be drawn: without control characters, the characters that reorder text and the
/// invisible ones; a line break or a tab is a space.
pub fn printable(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' | '\t' | '\u{2028}' | '\u{2029}' => Some(' '),
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{200B}' | '\u{2060}' | '\u{FEFF}' => None,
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
            kind => out.push(match ["text", "url", "name", "fallback"].into_iter().find(|k| has(k)) {
                Some("url") => Inline::Link { url: unescape(el["url"].as_str().unwrap_or("")), label: None, style: style_of(el) },
                Some(k) => text(el[k].as_str().unwrap_or(""), style_of(el)),
                None => Inline::Unknown(if kind.is_empty() { "?" } else { kind }.to_string()),
            }),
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
                _ => {}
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
    fn a_code_block_keeps_every_element() {
        let blocks = [serde_json::json!({"type": "rich_text", "elements": [{"type": "rich_text_preformatted", "elements": [
            {"type": "text", "text": "a "}, {"type": "canvas", "file_id": "F1", "url": "https://acme.slack.com/docs/T1/F1"}, {"type": "text", "text": " "},
            {"type": "channel", "channel_id": "C1"}, {"type": "broadcast", "range": "here"}, {"type": "usergroup", "usergroup_id": "S1"}, {"type": "novelty"}]}]})];
        assert_eq!(from_rich_text(&blocks).unwrap(), vec![Block::Code("a https://acme.slack.com/docs/T1/F1 <#C1>@here<!subteam^S1>[novelty]".into())]);
    }

    #[test]
    fn printable_text() {
        assert_eq!(printable("a\u{1b}[31mb\u{202e}c\u{2066}d\u{0}\u{9b}\u{200b}"), "a[31mbcd");
        assert_eq!(printable("one\ntwo\tthree\u{2028}four"), "one two three four", "breaks are spaces");
        assert_eq!(printable("👨\u{200d}💻 é"), "👨\u{200d}💻 é", "an emoji's joiner stays");
    }
}
