//! Message document → wrapped, styled terminal lines.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use slack_core::format::{self, Block, Inline};
use unicode_width::UnicodeWidthStr;

use super::applink::{AppLink, Here};
use super::state::Workspace;


/// Lines drawn as a shaded box: one column of padding on each side, every row filled to
/// the widest line (at most `width`), so code stands apart from message text.
pub fn shaded(lines: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    let bg = Style::default().bg(super::theme::p().code_bg);
    let inner = lines.iter().map(Line::width).max().unwrap_or(0).min(width.saturating_sub(2));
    lines
        .into_iter()
        .map(|line| {
            let pad = inner.saturating_sub(line.width()) + 1;
            let mut spans = vec![Span::styled(" ", bg)];
            spans.extend(line.spans.into_iter().map(|s| Span::styled(s.content, s.style.patch(bg))));
            spans.push(Span::styled(" ".repeat(pad), bg));
            Line::from(spans)
        })
        .collect()
}

/// Stable per-user colour for author names.
pub fn user_color(id: &str) -> Color {
    let palette = super::theme::p().authors;
    let h = id.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    palette[(h % palette.len() as u32) as usize]
}

/// Slack's names for standard emoji that the emoji tables name otherwise.
const SLACK_NAMES: &[(&str, &str)] = &[("squirrel", "chipmunk")];

/// A standard emoji by its Slack name.
pub fn standard_emoji(name: &str) -> Option<&'static emojis::Emoji> {
    emojis::get_by_shortcode(name).or_else(|| SLACK_NAMES.iter().find(|(slack, _)| *slack == name).and_then(|(_, other)| emojis::get_by_shortcode(other)))
}

/// What a workspace's own emoji `name` shows as: an alias of a standard emoji shows it; a
/// picture has none (None).
pub fn custom_glyph(custom: &std::collections::HashMap<String, String>, name: &str) -> Option<String> {
    let alias = custom.get(name)?.strip_prefix("alias:")?;
    standard_emoji(alias).map(|e| e.as_str().to_string())
}

/// The first of the private-use characters standing for custom emoji pictures in built
/// message lines (one per numbered emoji, `Workspace::emoji_ids`), two cells each.
const EMOJI_CELL: u32 = 0xF0000;

/// The picture of the workspace's own emoji `name` (also through an alias of another): its URL.
pub fn custom_picture<'a>(ws: &'a Workspace, name: &str) -> Option<&'a str> {
    let value = ws.custom_emoji.get(name)?;
    let value = match value.strip_prefix("alias:") {
        Some(other) => ws.custom_emoji.get(other)?,
        None => value,
    };
    (!value.starts_with("alias:")).then_some(value.as_str())
}

/// Emoji `name` as the message pane shows it: a custom emoji's picture, when drawn, is two
/// placeholder cells (taken out by [`emoji_cells`]); anything else as [`emoji`].
pub fn emoji_cell(ws: &Workspace, name: &str, unicode: Option<&str>) -> String {
    let cell = ws.emoji_index.get(name).filter(|_| ws.emoji_pictures && unicode.is_none() && custom_picture(ws, name).is_some()).and_then(|n| char::from_u32(EMOJI_CELL + n));
    match cell {
        Some(c) => [c, c].iter().collect(),
        None => emoji(ws, name, unicode),
    }
}

/// Emoji `name` as it stands in drawn lines: [`emoji_cell`], a picture's cells blank (as [`emoji_cells`] leaves them).
pub fn emoji_shown(ws: &Workspace, name: &str) -> String {
    let number = |c: char| (c as u32).checked_sub(EMOJI_CELL).is_some_and(|n| (n as usize) < ws.emoji_ids.len());
    emoji_cell(ws, name, None).chars().map(|c| if number(c) { ' ' } else { c }).collect()
}

/// Person `user`'s status emoji at `now`, as the message pane shows it ([`emoji_cell`]).
pub fn status_span(ws: &Workspace, user: &str, now: i64) -> Option<String> {
    ws.status_of(user, now).map(|s| emoji_cell(ws, &s.emoji, None))
}

/// Person `user`'s status at `now` as plain text: "🌴 Vacationing" (the emoji alone without text).
pub fn status_line(ws: &Workspace, user: &str, now: i64) -> Option<String> {
    let s = ws.status_of(user, now)?;
    let emoji = emoji(ws, &s.emoji, None);
    Some(if s.text.is_empty() { emoji } else { format!("{emoji} {}", s.text) })
}

/// A conversation's pane title: a DM's with the person's status ("Name — 🌴 Vacationing").
pub fn conversation_title(ws: &Workspace, id: &str, now: i64) -> String {
    let label = ws.channel_label(id);
    let status = ws.conversations.get(id).filter(|c| c.is_im).and_then(|c| c.user.as_deref()).and_then(|u| status_line(ws, u, now));
    match status {
        Some(s) => format!("{label} — {s}"),
        None => label,
    }
}

/// Another person's text without what pictures are drawn with: the terminal's own character for it and the cells of
/// custom emoji ([`emoji_cell`]).
pub fn without_cells(ws: &Workspace, text: &str) -> String {
    let cell = |c: char| c == format::PICTURE_CELL || (c as u32).checked_sub(EMOJI_CELL).is_some_and(|n| (n as usize) < ws.emoji_ids.len());
    // The characters that reorder text go too, so another person's text cannot reorder what ttyak draws around it.
    let reorders = |c: char| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}');
    text.chars().filter(|c| !cell(*c) && !reorders(*c)).collect()
}

/// Take the custom emoji placeholders out of `lines` (blanks in their place): where each
/// picture goes, as (line, column, emoji name).
pub fn emoji_cells(ws: &Workspace, lines: &mut [Line<'static>]) -> Vec<(usize, u16, String)> {
    let number = |c: char| (c as u32).checked_sub(EMOJI_CELL).filter(|n| (*n as usize) < ws.emoji_ids.len());
    let mut out = Vec::new();
    for (n, line) in lines.iter_mut().enumerate() {
        let mut col = 0u16;
        for span in line.spans.iter_mut() {
            if !span.content.chars().any(|c| number(c).is_some()) {
                col += span.content.width() as u16;
                continue;
            }
            // A picture's two cells carry the same number; the first places it.
            let (mut text, mut open) = (String::new(), None);
            for ch in span.content.chars() {
                match number(ch) {
                    Some(id) if open == Some(id) => open = None,
                    Some(id) => {
                        out.push((n, col, ws.emoji_ids[id as usize].clone()));
                        open = Some(id);
                    }
                    None => {
                        open = None;
                        col += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
                        text.push(ch);
                        continue;
                    }
                }
                col += 1;
                text.push(' ');
            }
            span.content = text.into();
        }
    }
    out
}

/// Emoji shortcode (optionally with unicode hint) → display text.
pub fn emoji(ws: &Workspace, name: &str, unicode: Option<&str>) -> String {
    if ws.settings.messages.emoji_as_names {
        return format!(":{name}:");
    }
    if let Some(s) = unicode.and_then(format::decode_unicode) {
        return s;
    }
    glyph(&ws.custom_emoji, name).unwrap_or_else(|| format!(":{name}:"))
}

/// The emoji `name` (maybe with `::skin-tone-N`) shows: a standard one, or a workspace alias
/// of one; None for a picture or an unknown name.
pub fn glyph(custom: &std::collections::HashMap<String, String>, name: &str) -> Option<String> {
    let (base, tone) = match name.split_once("::") {
        Some((b, t)) => (b, Some(t)),
        None => (name, None),
    };
    if let Some(e) = standard_emoji(base) {
        let tone = tone.and_then(|t| match t {
            "skin-tone-2" => Some(emojis::SkinTone::Light),
            "skin-tone-3" => Some(emojis::SkinTone::MediumLight),
            "skin-tone-4" => Some(emojis::SkinTone::Medium),
            "skin-tone-5" => Some(emojis::SkinTone::MediumDark),
            "skin-tone-6" => Some(emojis::SkinTone::Dark),
            _ => None,
        });
        return Some(tone.and_then(|t| e.with_skin_tone(t)).unwrap_or(e).as_str().to_string());
    }
    // Workspace aliases (`alias:thumbsup`) resolve to standard emoji.
    custom_glyph(custom, name)
}

fn text_style(s: format::Style) -> Style {
    let mut st = Style::default();
    if s.bold {
        st = st.add_modifier(Modifier::BOLD);
    }
    if s.italic {
        st = st.add_modifier(Modifier::ITALIC);
    }
    if s.strike {
        st = st.add_modifier(Modifier::CROSSED_OUT);
    }
    if s.code {
        st = st.fg(super::theme::p().code_fg);
    }
    st
}

/// What a link shows: its label or its address; a link into the profile's workspaces `↪ ` and where it goes
/// (or the author's label for it), with where that is.
/// A canvas of the workspace shown, without words of the author's, shows as one put into the text does (Slack makes one
/// of its address).
/// Characters that reorder text are taken out.
fn link_shown(here: &Here, url: &str, label: Option<&str>) -> (String, Option<AppLink>) {
    let label = label.filter(|l| !l.is_empty());
    // Slack's own label for a pasted link is the address itself: not the author's words.
    let own = label.and_then(|l| super::applink::own_words(url, l));
    if let Some(app) = super::applink::parse(url) {
        if let (None, super::applink::Target::File { file, canvas: true }) = (own, &app.target) {
            if super::applink::workspace_of(&app, here.workspaces, here.shown) == Some(here.shown) {
                return (canvas_shown(here, file), Some(app));
            }
        }
        if let Some(shown) = super::applink::label(&app, here, own) {
            return (without_cells(here.ws, &format!("↪ {shown}")), Some(app));
        }
    }
    (without_cells(here.ws, &super::applink::without_bidi(label.unwrap_or_else(|| url.trim_start_matches("mailto:")))), None)
}

/// The word for a canvas: in place of a title not known, and of a canvas file's size.
pub const CANVAS: &str = "Canvas";

/// A canvas in a message's text: `📋 ` and its title.
fn canvas_shown(here: &Here, id: &str) -> String {
    format!("📋 {}", super::applink::canvas_title(here, id).unwrap_or_else(|| super::i18n::tr(CANVAS).into_owned()))
}

/// Spans for one inline element.
pub fn inline_spans(here: &Here, i: &Inline) -> Vec<Span<'static>> {
    let ws = here.ws;
    let mention = Style::default().fg(super::theme::p().mention).add_modifier(Modifier::BOLD);
    match i {
        Inline::Text { text, style } => vec![Span::styled(without_cells(ws, text), text_style(*style))],
        Inline::User { id } => {
            let st = if *id == ws.self_id { mention.add_modifier(Modifier::REVERSED) } else { mention };
            vec![Span::styled(format!("@{}", ws.user_name(id)), st)]
        }
        Inline::Channel { id, name } => vec![Span::styled(format!("#{}", name.clone().unwrap_or_else(|| ws.channel_label(id))), mention)],
        Inline::Broadcast(b) => vec![Span::styled(format!("@{b}"), mention.add_modifier(Modifier::REVERSED))],
        Inline::Usergroup { id, handle } => vec![Span::styled(handle.clone().unwrap_or_else(|| format!("@{id}")), mention)],
        Inline::Link { url, label, style } => {
            let (shown, app) = link_shown(here, url, label.as_deref());
            // (A canvas looks as one put into the text does.)
            let fg = if app.is_some() && shown.starts_with("↪ ") { super::theme::p().app_link } else { super::theme::p().link };
            vec![Span::styled(shown, text_style(*style).fg(fg).add_modifier(Modifier::UNDERLINED))]
        }
        Inline::Emoji { name, unicode } => vec![Span::raw(emoji_cell(ws, name, unicode.as_deref()))],
        // (Styled as a link, which it is clicked as: `links_shown`.)
        Inline::Canvas { id, .. } => vec![Span::styled(canvas_shown(here, id), Style::default().fg(super::theme::p().link).add_modifier(Modifier::UNDERLINED))],
        Inline::Unknown(kind) => vec![Span::styled(format!("[{}]", format::printable(kind)), Style::default().fg(super::theme::p().dim))],
    }
}

/// The links of a document in the order [`render_blocks`] draws them: (address, the text shown, where it goes in
/// ttyak for a link into the profile's workspaces).
pub fn links_shown(here: &Here, blocks: &[Block]) -> Vec<(String, String, Option<AppLink>)> {
    let mut out = Vec::new();
    for b in blocks {
        let items: Vec<&Inline> = match b {
            Block::Paragraph(items) | Block::Quote(items) => items.iter().collect(),
            Block::List { items, .. } => items.iter().flatten().collect(),
            Block::Code(_) => continue,
        };
        for i in items {
            out.extend(inline_link(here, i));
        }
    }
    out
}

/// The canvases a document shows, each once: put into it, or linked (in this profile's workspaces; `own`: in the one
/// shown only).
pub fn canvases_shown(here: &Here, blocks: &[Block], own: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for b in blocks {
        let items: Vec<&Inline> = match b {
            Block::Paragraph(items) | Block::Quote(items) => items.iter().collect(),
            Block::List { items, .. } => items.iter().flatten().collect(),
            Block::Code(_) => continue,
        };
        for i in items {
            let id = match i {
                Inline::Canvas { id, .. } => Some(id.clone()),
                Inline::Link { url, .. } => super::applink::canvas_of(url).filter(|_| {
                    let at = inline_link(here, i).and_then(|(_, _, app)| super::applink::workspace_of(&app?, here.workspaces, here.shown));
                    at.is_some_and(|at| !own || at == here.shown)
                }),
                _ => None,
            };
            out.extend(id.filter(|id| !out.contains(id)));
        }
    }
    out
}

/// What [`links_shown`] says of one element (None: no link).
pub fn inline_link(here: &Here, i: &Inline) -> Option<(String, String, Option<AppLink>)> {
    match i {
        Inline::Link { url, label, .. } => {
            let (shown, app) = link_shown(here, url, label.as_deref());
            Some((url.clone(), shown, app))
        }
        Inline::Canvas { id, url } => Some((super::applink::canvas_address(here, id, url), canvas_shown(here, id), super::applink::canvas_link(here, id))),
        _ => None,
    }
}

/// Plain text of an inline element (notifications, previews).
pub fn inline_plain(ws: &Workspace, i: &Inline) -> String {
    match i {
        // Never a picture's placeholder.
        Inline::Emoji { name, unicode } => emoji(ws, name, unicode.as_deref()),
        _ => inline_spans(&Here::alone(ws), i).into_iter().map(|s| s.content.to_string()).collect(),
    }
}

/// `prefix` cut to at most `max` columns.
fn clamp_prefix(prefix: Vec<Span<'static>>, max: usize) -> Vec<Span<'static>> {
    let mut left = max;
    let mut out = Vec::new();
    for s in prefix {
        let mut kept = String::new();
        for ch in s.content.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if cw > left {
                left = 0;
                break;
            }
            left -= cw;
            kept.push(ch);
        }
        if kept.len() == s.content.len() {
            out.push(s);
        } else if !kept.is_empty() {
            out.push(Span::styled(kept, s.style));
        }
    }
    out
}

/// Greedy word wrap of styled spans to `width` columns. `prefix` is repeated on every
/// line (quote bars, list bullets get a hanging indent via `cont_prefix`).
pub fn wrap(spans: Vec<Span<'static>>, width: usize, prefix: Vec<Span<'static>>, cont_prefix: Vec<Span<'static>>) -> Vec<Line<'static>> {
    let width = width.max(8);
    // A prefix is never wider than leaves room for a character of any width.
    let prefix = clamp_prefix(prefix, width - 2);
    let cont_prefix = clamp_prefix(cont_prefix, width - 2);
    let prefix_w: usize = prefix.iter().map(|s| s.content.width()).sum();
    let cont_w: usize = cont_prefix.iter().map(|s| s.content.width()).sum();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut cur: Vec<Span<'static>> = prefix.clone();
    let mut cur_w = prefix_w;
    let mut first = true;
    let new_line = |lines: &mut Vec<Line<'static>>, cur: &mut Vec<Span<'static>>, cur_w: &mut usize, first: &mut bool| {
        lines.push(Line::from(std::mem::take(cur)));
        *first = false;
        *cur = cont_prefix.clone();
        *cur_w = cont_w;
    };
    for span in spans {
        let style = span.style;
        // Explicit newlines inside text.
        for (li, segment) in span.content.split('\n').enumerate() {
            if li > 0 {
                new_line(&mut lines, &mut cur, &mut cur_w, &mut first);
            }
            // Split into words keeping whitespace attached to the following word boundary.
            let mut word = String::new();
            let mut tokens: Vec<String> = Vec::new();
            for ch in segment.chars() {
                word.push(ch);
                if ch == ' ' {
                    tokens.push(std::mem::take(&mut word));
                }
            }
            if !word.is_empty() {
                tokens.push(word);
            }
            for tok in tokens {
                let mut tok = tok;
                loop {
                    let w = tok.width();
                    let avail = width.saturating_sub(cur_w);
                    let base_w = if first { prefix_w } else { cont_w };
                    if w <= avail {
                        cur_w += w;
                        cur.push(Span::styled(tok, style));
                        break;
                    }
                    if cur_w > base_w && tok.trim_end().width() <= width - base_w {
                        // Move the whole word to the next line.
                        new_line(&mut lines, &mut cur, &mut cur_w, &mut first);
                        if tok.trim().is_empty() {
                            break;
                        }
                        continue;
                    }
                    // Hard-break a word longer than the line.
                    let mut head = String::new();
                    let mut head_w = 0;
                    let mut rest = String::new();
                    // At the start of a line a character is taken however wide: every pass makes progress.
                    let at_start = cur_w <= base_w;
                    for ch in tok.chars() {
                        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                        if rest.is_empty() && (head_w + cw <= avail.max(1) || (at_start && head.is_empty())) {
                            head.push(ch);
                            head_w += cw;
                        } else {
                            rest.push(ch);
                        }
                    }
                    cur.push(Span::styled(head, style));
                    new_line(&mut lines, &mut cur, &mut cur_w, &mut first);
                    if rest.is_empty() {
                        break;
                    }
                    tok = rest;
                }
            }
        }
    }
    if cur.len() > cont_prefix.len() || lines.is_empty() || (first && cur.len() > prefix.len()) {
        lines.push(Line::from(cur));
    }
    lines
}

/// Render a message document to lines of at most `width` columns.
pub fn render_blocks(here: &Here, blocks: &[Block], width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for b in blocks {
        match b {
            Block::Paragraph(items) => {
                let spans: Vec<Span> = items.iter().flat_map(|i| inline_spans(here, i)).collect();
                if spans.is_empty() {
                    out.push(Line::raw(""));
                } else {
                    out.extend(wrap(spans, width, vec![], vec![]));
                }
            }
            Block::Quote(items) => {
                let bar = vec![Span::styled("▎ ", Style::default().fg(super::theme::p().quote_bar))];
                let spans: Vec<Span> = items.iter().flat_map(|i| inline_spans(here, i)).collect();
                out.extend(wrap(spans, width, bar.clone(), bar));
            }
            Block::Code(code) => {
                let st = Style::default().fg(super::theme::p().code_fg);
                let rows: Vec<Line<'static>> = code.lines().flat_map(|line| wrap(vec![Span::styled(without_cells(here.ws, line), st)], width.saturating_sub(2), vec![], vec![])).collect();
                out.extend(shaded(rows, width));
            }
            Block::List { ordered, indent, items } => {
                let pad = "  ".repeat(*indent as usize);
                for (n, item) in items.iter().enumerate() {
                    let marker = if *ordered { format!("{pad}{}. ", n + 1) } else { format!("{pad}• ") };
                    let hang = " ".repeat(marker.width());
                    let spans: Vec<Span> = item.iter().flat_map(|i| inline_spans(here, i)).collect();
                    out.extend(wrap(spans, width, vec![Span::raw(marker)], vec![Span::raw(hang)]));
                }
            }
        }
    }
    out
}

/// Human-friendly byte size.
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{n} B") } else { format!("{v:.1} {}", UNITS[u]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.to_string()).collect::<String>()).collect()
    }

    #[test]
    fn a_dm_title_carries_the_status() {
        let mut ws = Workspace::default();
        ws.conversations.insert("D1".into(), slack_core::types::Conversation { id: "D1".into(), is_im: true, user: Some("U2".into()), ..Default::default() });
        ws.conversations.insert("C1".into(), slack_core::types::Conversation { id: "C1".into(), name: "general".into(), is_channel: true, ..Default::default() });
        let mut bob = slack_core::types::User { id: "U2".into(), name: "bob".into(), ..Default::default() };
        assert_eq!(conversation_title(&ws, "D1", 600), "U2");
        ws.users.insert("U2".into(), bob.clone());
        assert_eq!(conversation_title(&ws, "D1", 600), "bob", "no status: the name alone");
        (bob.profile.status_emoji, bob.profile.status_text, bob.profile.status_expiration) = (":palm_tree:".into(), "Vacationing".into(), Some(700));
        ws.users.insert("U2".into(), bob);
        assert_eq!(conversation_title(&ws, "D1", 600), "bob — 🌴 Vacationing");
        assert_eq!(conversation_title(&ws, "D1", 800), "bob", "gone once it expires");
        assert_eq!(conversation_title(&ws, "C1", 600), "general");
        assert_eq!(status_span(&ws, "U2", 600).as_deref(), Some("🌴"));
    }

    #[test]
    fn wraps_words() {
        let lines = wrap(vec![Span::raw("the quick brown fox jumps over the lazy dog")], 15, vec![], vec![]);
        let p = plain(&lines);
        assert!(p.iter().all(|l| l.trim_end().width() <= 15), "{p:?}");
        assert_eq!(p.join("").replace("  ", " "), "the quick brown fox jumps over the lazy dog");
    }

    #[test]
    fn hard_breaks_long_words() {
        let lines = wrap(vec![Span::raw("aaaaaaaaaaaaaaaaaaaa")], 8, vec![], vec![]);
        assert_eq!(plain(&lines), vec!["aaaaaaaa", "aaaaaaaa", "aaaa"]);
    }

    #[test]
    fn newlines_and_prefix() {
        let lines = wrap(vec![Span::raw("one\ntwo")], 20, vec![Span::raw("> ")], vec![Span::raw("> ")]);
        assert_eq!(plain(&lines), vec!["> one", "> two"]);
    }

    #[test]
    fn emoji_resolution() {
        let ws = Workspace::default();
        assert_eq!(emoji(&ws, "wave", None), "👋");
        assert_eq!(emoji(&ws, "+1", None), "👍");
        assert_eq!(emoji(&ws, "x", Some("1f44b")), "👋");
        assert_eq!(emoji(&ws, "partyparrot", None), ":partyparrot:");
    }

    #[test]
    fn a_link_s_label() {
        let mut ws = Workspace::default();
        ws.conversations.insert("C1".into(), slack_core::types::Conversation { id: "C1".into(), name: "backend".into(), is_channel: true, ..Default::default() });
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let authors = super::super::applink::Authors::new();
        let here = Here { ws: &ws, workspaces: &workspaces, names: &names, shown: 0, authors: &authors, message: None, fold: Default::default() };
        let shown = |url: &str, label: Option<&str>| link_shown(&here, url, label).0;
        assert_eq!(shown("http://acme.slack.com/archives/C1", Some("acme.slack.com/archives/C1")), "↪ #backend", "the address as its label: not the author's words");
        assert_eq!(shown("https://acme.slack.com/archives/C1", Some("the fix")), "↪ the fix");
        assert_eq!(shown("https://x.y/", Some("a\u{202E}b\u{2066}c")), "abc", "no reordering characters in an outside link's label");
        assert_eq!(shown("https://acme.slack.com/archives/C1", Some("\u{202E}xif")), "↪ xif");
    }

    #[test]
    fn a_canvas_in_the_text_shows_its_title() {
        use super::super::applink::{Target, Team};
        let mut ws = Workspace::default();
        let workspaces = vec![("https://acme.slack.com/".to_string(), "T1".to_string())];
        let names = vec!["acme".to_string()];
        let authors = super::super::applink::Authors::new();
        let items = vec![Inline::Text { text: "read ".into(), style: Default::default() }, Inline::Canvas { id: "F1".into(), url: "https://elsewhere.example/x".into() }, Inline::Text { text: " now".into(), style: Default::default() }];
        let blocks = [Block::Paragraph(items.clone())];
        let row = |ws: &Workspace, message: Option<&slack_core::types::Message>| plain(&render_blocks(&Here { workspaces: &workspaces, names: &names, authors: &authors, message, ..Here::alone(ws) }, &blocks, 60)).join("|");
        assert_eq!(row(&ws, None), "read 📋 Canvas now", "until its title is known");
        // A file of the message names it.
        let m = slack_core::types::Message { files: vec![slack_core::types::File { id: "F1".into(), title: "Carried".into(), ..Default::default() }], ..Default::default() };
        assert_eq!(row(&ws, Some(&m)), "read 📋 Carried now");
        ws.canvases.know("F1", "The plan");
        assert_eq!(row(&ws, None), "read 📋 The plan now");
        assert_eq!(items.iter().map(|i| inline_plain(&ws, i)).collect::<String>(), "read 📋 The plan now", "copied, in a notification, an excerpt");
        // It looks like a link and goes to the canvas in this workspace: the address in the message has no say.
        let here = Here { workspaces: &workspaces, names: &names, authors: &authors, ..Here::alone(&ws) };
        let span = &inline_spans(&here, &items[1])[0];
        assert_eq!((span.style.fg, span.style.add_modifier), (Some(crate::tui::theme::p().link), Modifier::UNDERLINED));
        let links = links_shown(&here, &blocks);
        assert_eq!(links, [("https://acme.slack.com/docs/T1/F1".to_string(), "📋 The plan".to_string(), Some(AppLink { team: Team::Id("T1".into()), target: Target::File { file: "F1".into(), canvas: true } }))]);
        assert_eq!(super::super::applink::hover_note(&links[0].0, links[0].2.as_ref(), &here), "↪ opens canvas The plan in ttyak");
    }

    #[test]
    fn a_message_cannot_hold_what_pictures_are_drawn_with() {
        let mut ws = Workspace::default();
        ws.emoji_ids = vec!["piggy".into(), "crab".into()];
        // The pictures' own character, and the cells of the two numbered emoji; an icon font's stay.
        let s = "a\u{10eeee}\u{f0000}\u{f0001}\u{f0002}\u{e0a0}b";
        let want = "a\u{f0002}\u{e0a0}b";
        let blocks = [Block::Paragraph(vec![Inline::Text { text: s.into(), style: Default::default() }]), Block::Paragraph(vec![Inline::Link { url: "https://x.y/".into(), label: Some(s.into()), style: Default::default() }]), Block::Code(s.into())];
        let mut lines = render_blocks(&Here::alone(&ws), &blocks, 40);
        assert!(emoji_cells(&ws, &mut lines).is_empty());
        assert_eq!(plain(&lines).iter().map(|l| l.trim().to_string()).collect::<Vec<_>>(), [want, want, want]);
    }

    #[test]
    fn an_unknown_element_shows_its_kind_dim() {
        let ws = Workspace::default();
        let el = Inline::Unknown("novelty".into());
        let spans = inline_spans(&Here::alone(&ws), &el);
        assert_eq!((spans.len(), spans.first().map(|s| (s.content.as_ref(), s.style.fg))), (1, Some(("[novelty]", Some(crate::tui::theme::p().dim)))));
        assert_eq!(inline_plain(&ws, &el), "[novelty]");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
    }
}

#[cfg(test)]
mod wrap_progress_tests {
    use super::*;

    fn flat(lines: &[Line]) -> String {
        lines.iter().flat_map(|l| l.spans.iter().map(|s| s.content.to_string())).collect()
    }

    #[test]
    fn another_person_s_text_cannot_reorder_what_is_drawn_around_it() {
        let ws = Workspace::default();
        assert_eq!(without_cells(&ws, "a\u{202E}b\u{2066}c\u{2069}d\u{200F}e"), "abcde");
    }

    #[test]
    fn a_wide_first_character_under_a_wide_marker_ends() {
        for width in 1..=30usize {
            for indent in [0usize, 3, 8] {
                let marker = format!("{}• ", "  ".repeat(indent));
                let hang = " ".repeat(marker.width());
                let lines = wrap(vec![Span::raw("日")], width, vec![Span::raw(marker)], vec![Span::raw(hang)]);
                assert!(flat(&lines).contains('日'), "width {width} indent {indent}");
                assert!(lines.len() < 10, "width {width} indent {indent}: {} lines", lines.len());
            }
        }
    }

    #[test]
    fn a_long_ordered_list_of_wide_items_ends() {
        let items: Vec<Vec<Inline>> = (0..10_000).map(|_| vec![Inline::Text { text: "日".into(), style: Default::default() }]).collect();
        let ws = Workspace::default();
        for width in 1..=30usize {
            let lines = render_blocks(&Here::alone(&ws), &[Block::List { ordered: true, indent: 8, items: items.clone() }], width);
            assert!(lines.len() >= 10_000 && lines.len() < 40_000, "width {width}: {}", lines.len());
        }
    }

    #[test]
    fn wrapping_any_text_at_any_width_ends_and_keeps_every_character() {
        let texts = ["日本語のテキスト", "a 日 b 日日日日 c", "👨‍💻 emoji 🌴🌴🌴", "averyveryverylongwordwithoutanyspaces", "  leading and  double  spaces ", "x\ny\n\nz"];
        for t in texts {
            for width in 1..=40usize {
                for (p, c) in [(0usize, 0usize), (2, 2), (12, 12), (30, 30)] {
                    let lines = wrap(vec![Span::raw(t)], width, vec![Span::raw("#".repeat(p))], vec![Span::raw(" ".repeat(c))]);
                    let kept: String = flat(&lines).chars().filter(|c| *c != '#' && *c != ' ').collect();
                    let want: String = t.chars().filter(|c| *c != '\n' && *c != ' ').collect();
                    assert_eq!(kept, want, "{t:?} width {width} prefix {p}");
                }
            }
        }
    }
}
