# Reading canvases — short design (2026-12-18)

Issue [#100](https://github.com/dmytrobsp/ttyak/issues/100); the rest of what canvases do is
[#101](https://github.com/dmytrobsp/ttyak/issues/101), milestone 0.15.0.

**Intent.** The maintainer: "our client doesnt support canvases. i've just posted a message via agent on work slack
channel and cant read my own canvas"; about the row in the message: "i dont even see that in my chat, just nothing".
On the split: "being able to just open canvas now works for me. the rest of canvas capabilities should be filed as an
issue and taken into the next milestone". Approved 2026-12-18. Urgent: one unit, reviewed, released on its own.

**What was found** (2026-12-18, read-only, a client session):

- A canvas is a file: `filetype` and `mode` `quip`, `mimetype` `application/vnd.slack-docs`, `pretty_type` `Canvas`,
  `permalink` `https://<workspace>/docs/<team>/<file>`.
- `url_private` and `url_private_download` both answer one HTML document, without a head:
  `div.quip-canvas-content` holding `h1`, `h2`, `p.line`, `ul`/`li` (each item's text in a `span`, a `br` after it),
  `b`, `i`, `code`, `table[data-header]` > `tr` > `th`/`td` > `p`. Lists sit in `div[data-section-style]`.
- A canvas put into a message's text is no file of the message: it is a rich-text inline element
  `{type: "canvas", file_id, url}`, with no title. `format.rs` drops inline types it doesn't know. So does it
  `{type: "message_mention", channel_id, message_ts, url, text, author_id?}`, a link to a message.
- `canvases.create` and `conversations.canvases.create` answer `not_allowed_token_type` to a client session.

## Approaches

- **(A) ttyak's own reader (chosen)**: download the HTML, turn it into blocks, draw them in a window of its own on the
  shared line view. Reads like the rest of ttyak, works over SSH.
- **(B) Open the browser**: nothing to build, but that is leaving ttyak to read one's own message. Kept as a key.
- **(C) Show the HTML as plain text in the snippet viewer**: smallest, but tables and lists lose their shape.

## What it does

1. **In a message.** An inline canvas shows as `📋 <title>` in the link colour, in its place in the text. The title
   comes from `files.info`, asked once per canvas for messages that are drawn, and kept for the session; until it is
   known, or when it can't be had, `📋 Canvas`. A canvas attached as a file has the same icon and `Canvas` instead of
   its size.
2. **Nothing vanishes.** `message_mention` becomes a link to that message (its `text` as the label, unless it is the
   address itself), and opens in ttyak as such links do. Any other inline type shows its `text`, else its `url` as a
   link, else its `name` or `fallback`, else its type in brackets, dim.
3. **Opening.** The open key (a list when a message has several things), a click, and a `…/docs/<team>/<file>` link of
   a signed-in workspace open the reader. Each opening asks `files.info` and downloads the current version.
4. **The reader.** A window like the snippet viewer's, its title `<title> · Canvas`, the same keys and glides (the
   shared line view). `y` copies the text, `o` opens the canvas in the browser, Esc closes, a click on a link opens it.
   - Headings in three weights, paragraphs, bold, italic, struck, code, links, bullet and numbered lists with their
     nesting, checklists (`☑` / `☐`), quotes, code blocks, rules, tables.
   - A table fits the window: columns share the width by their content, cells wrap inside their column.
   - Mentions of people and channels by name, emoji as in messages.
   - A picture, a file or anything else that can't be drawn is one dim line naming it. Unknown markup shows its text.
5. **When it can't be read** (no access, deleted, the network): the window says why, and that `o` opens the browser.

## Constraints

- **The address in a message is never downloaded**: only the file id is taken from it, and the download address comes
  from `files.info` and must be one of Slack's own https hosts.
- A canvas is another person's text: control characters and bidirectional overrides are dropped, scripts and styles
  are not shown, and a size cap (4 MB) and a nesting cap keep a hostile document from hurting. A parser never panics.
- No new heavy dependency (an HTML parser pulls in many): a small tolerant tokenizer is enough for this markup, unless
  the builder shows otherwise.
- One owner of the view's position, as everywhere since 0.14.0; user-visible words through `tr`; the keys in the keymap
  with the help and the wiki; no real canvas' content in a test or a document.

## Left out

Everything in #101: a channel's own canvas, pictures drawn inside a canvas, comments, ticking, editing, creating.
