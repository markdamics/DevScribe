//! Markdown preview helpers: headings, tables, link handling.

use super::*;

/// One heading harvested from a `.md`/`.markdown` file's parsed content —
/// what the preview's table-of-contents panel lists and what `#anchor`
/// links resolve against (`markdown_view.rs`, `handle_markdown_link`).
#[derive(Debug, Clone)]
pub struct MarkdownHeading {
    /// 1 for `#`, up to 6 for `######`.
    pub level: u8,
    /// Plain text of the heading, with all inline formatting stripped.
    pub text: String,
    /// A GitHub-style slug (lowercased, spaces to hyphens, punctuation
    /// dropped, de-duplicated with a `-1`/`-2`/... suffix within the same
    /// document) — matched against the fragment of a clicked `#anchor` link.
    pub slug: String,
    /// This heading's position in the rendered preview, as a fraction of
    /// total content (0.0 = top, 1.0 = bottom). iced's `scrollable` only
    /// exposes ratio-based `snap_to`, not "scroll this widget into view", so
    /// this is a proportional estimate — weighted by each item's
    /// approximate rendered size, not a pixel-accurate layout position.
    pub offset: f32,
}

/// A rough, unitless "how tall does this render" weight for one top-level
/// Markdown item — used only to spread heading offsets proportionally
/// across the document (see `MarkdownHeading::offset`). Headings nested
/// inside a list/quote are counted towards their container's weight, since
/// CommonMark rarely (blockquotes aside) nests one inside those anyway.
fn markdown_item_weight(item: &iced::widget::markdown::Item) -> f32 {
    use iced::widget::markdown::{Bullet, Item};
    if layout_marker(item).is_some() {
        return 0.0;
    }
    match item {
        Item::Heading(_, _) => 2.0,
        Item::Paragraph(_) => 1.5,
        Item::CodeBlock { lines, .. } => 0.5 + lines.len().max(1) as f32 * 0.6,
        Item::List { bullets, .. } => bullets
            .iter()
            .map(|bullet| {
                let (Bullet::Point { items } | Bullet::Task { items, .. }) = bullet;
                items.iter().map(markdown_item_weight).sum::<f32>().max(1.0)
            })
            .sum(),
        Item::Image { .. } => 3.0,
        Item::Quote(items) => items.iter().map(markdown_item_weight).sum::<f32>().max(1.0),
        Item::Rule => 0.5,
        Item::Table { rows, .. } => 1.0 + rows.len() as f32 * 0.8,
    }
}

/// One Markdown table's cells, each already parsed into preview `Item`s:
/// `header[col]` and `rows[row][col]`.
#[derive(Debug, Clone, Default)]
pub struct MarkdownTable {
    pub header: Vec<Vec<iced::widget::markdown::Item>>,
    pub rows: Vec<Vec<Vec<iced::widget::markdown::Item>>>,
}

/// Every table in `text`, in document order — the same order iced's
/// renderer reaches its `Item::Table`s, which is how the preview matches
/// the two up. iced's `markdown::Row` keeps its cells private, so the
/// preview can't lay a table out itself from `Content` alone; this
/// re-reads each cell's source span with pulldown-cmark (same version and
/// table extension iced parses with) and parses that span as Markdown on
/// its own, so inline formatting and links inside a cell still render.
pub fn markdown_tables(text: &str) -> Vec<MarkdownTable> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

    let parse_cell = |src: &str| -> Vec<iced::widget::markdown::Item> {
        let src = src.trim().trim_matches('|').trim();
        iced::widget::markdown::Content::parse(src).items().to_vec()
    };
    let mut tables = Vec::new();
    let mut current: Option<MarkdownTable> = None;
    let mut in_head = false;
    for (event, range) in Parser::new_ext(text, Options::ENABLE_TABLES).into_offset_iter() {
        match event {
            Event::Start(Tag::Table(_)) => current = Some(MarkdownTable::default()),
            Event::End(TagEnd::Table) => tables.extend(current.take()),
            Event::Start(Tag::TableHead) => in_head = true,
            Event::End(TagEnd::TableHead) => in_head = false,
            Event::Start(Tag::TableRow) => {
                if let Some(table) = current.as_mut() {
                    table.rows.push(Vec::new());
                }
            }
            Event::Start(Tag::TableCell) => {
                if let Some(table) = current.as_mut() {
                    let cell = parse_cell(&text[range]);
                    if in_head {
                        table.header.push(cell);
                    } else if let Some(row) = table.rows.last_mut() {
                        row.push(cell);
                    }
                }
            }
            _ => {}
        }
    }
    tables
}

/// Rewrites the raw HTML GitHub READMEs lean on into plain Markdown, which
/// is all iced's parser renders (it drops HTML events entirely): `<img>`
/// becomes `![alt](src)`, `<a href>` a link, `<b>`/`<i>`/`<code>` their
/// Markdown marks, `<br>` a line break, headings `#`s, and layout-only
/// wrappers (`<div align=center>`, `<p>`, `<table>`/`<td>`, `<sub>`, ...)
/// are dropped, their contents kept. Returns `text` untouched (borrowed)
/// when there's no HTML at all.
///
/// Layout the Markdown can't express — `align="center"` regions and HTML
/// table rows/cells (the README "two columns side by side" idiom) — is kept
/// as `LayoutMarker` paragraphs (see `layout_marker`), which the preview
/// turns back into centered blocks and side-by-side cells.
pub fn markdown_html_to_md(text: &str) -> std::borrow::Cow<'_, str> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

    // Byte ranges of HTML to rewrite, each flagged block-level or inline.
    let mut chunks: Vec<(std::ops::Range<usize>, bool)> = Vec::new();
    let mut block_start = None;
    for (event, range) in Parser::new_ext(text, Options::ENABLE_TABLES).into_offset_iter() {
        match event {
            Event::Start(Tag::HtmlBlock) => block_start = Some(range.start),
            Event::End(TagEnd::HtmlBlock) => {
                if let Some(start) = block_start.take() {
                    chunks.push((start..range.end, true));
                }
            }
            Event::InlineHtml(_) => chunks.push((range, false)),
            _ => {}
        }
    }
    if chunks.is_empty() {
        return std::borrow::Cow::Borrowed(text);
    }

    let mut out = String::with_capacity(text.len());
    let mut html = HtmlState::default();
    let mut pos = 0;
    for (range, block) in chunks {
        if range.start < pos {
            continue;
        }
        out.push_str(&text[pos..range.start]);
        let next_is_newline = text[range.end..].starts_with('\n');
        let converted = html_chunk_to_md(&text[range.clone()], block, next_is_newline, &mut html);
        if block {
            // Unindent, so nested HTML's indentation doesn't turn into
            // indented code blocks once the tags are gone.
            out.push_str("\n\n");
            for line in converted.lines() {
                out.push_str(line.trim_start());
                out.push('\n');
            }
            out.push('\n');
        } else {
            out.push_str(&converted);
        }
        pos = range.end;
    }
    out.push_str(&text[pos..]);
    std::borrow::Cow::Owned(out)
}

/// The value of `name="..."` (or `'...'`, or unquoted) in a tag's attribute
/// source, if present.
fn html_attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let mut search = 0;
    while let Some(found) = lower[search..].find(name) {
        let at = search + found;
        search = at + name.len();
        let boundary_before = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric() && lower.as_bytes()[at - 1] != b'-';
        let rest = attrs[search..].trim_start();
        if !boundary_before || !rest.starts_with('=') {
            continue;
        }
        let value = rest[1..].trim_start();
        return Some(match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split(q).next().unwrap_or("").to_owned(),
            _ => value.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("").to_owned(),
        });
    }
    None
}

/// `markdown_html_to_md`'s per-chunk worker: rewrites every tag in `html`, keeping
/// the text between tags as-is. `state` carries open tags across chunks (an
/// inline `<a href>` and its `</a>`, or a `<div align=center>` and its
/// `</div>`, arrive as separate events).
fn html_chunk_to_md(html: &str, block: bool, next_is_newline: bool, state: &mut HtmlState) -> String {
    let hrefs = &mut state.hrefs;
    let mut out = String::new();
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        if let Some(comment) = tail.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let Some(gt) = tail.find('>') else {
            out.push_str(tail);
            rest = "";
            break;
        };
        let inner = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = inner.starts_with('/');
        let inner = inner.trim_start_matches('/').trim_end_matches('/');
        let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
        let (name, attrs) = (inner[..name_end].to_ascii_lowercase(), &inner[name_end..]);
        let block_break = if block { "\n\n" } else { " " };
        match (name.as_str(), closing) {
            ("img", _) => {
                if let Some(src) = html_attr(attrs, "src") {
                    let alt = html_attr(attrs, "alt").unwrap_or_default().replace(['[', ']'], "");
                    out.push_str(&format!("![{alt}](<{src}>)"));
                }
            }
            ("a", false) => {
                let href = html_attr(attrs, "href");
                if href.is_some() {
                    out.push('[');
                }
                hrefs.push(href);
            }
            ("a", true) => {
                if let Some(Some(href)) = hrefs.pop() {
                    out.push_str(&format!("](<{href}>)"));
                }
            }
            ("b" | "strong", _) => out.push_str("**"),
            ("i" | "em", _) => out.push('*'),
            ("code" | "kbd", _) => out.push('`'),
            ("s" | "del" | "strike", _) => out.push_str("~~"),
            ("br", _) => {
                if block {
                    out.push_str("\n\n");
                } else if rest.is_empty() && next_is_newline {
                    out.push('\\');
                } else {
                    out.push_str("\\\n");
                }
            }
            ("hr", _) => out.push_str(if block { "\n\n---\n\n" } else { " " }),
            (h, false) if block && h.len() == 2 && h.starts_with('h') && h.as_bytes()[1].is_ascii_digit() => {
                let level = usize::from(h.as_bytes()[1] - b'0').clamp(1, 6);
                out.push_str("\n\n");
                out.push_str(&"#".repeat(level));
                out.push(' ');
            }
            ("li", false) if block => out.push_str("\n- "),
            ("p" | "div" | "center" | "table" | "tr" | "td" | "th", false) if block => {
                let align = html_attr(attrs, "align").unwrap_or_default().to_ascii_lowercase();
                let centered = name == "center" || align == "center";
                let (open, close) = match name.as_str() {
                    "table" => (Some("table".to_owned()), Some("/table")),
                    "tr" => (Some("tr".to_owned()), Some("/tr")),
                    "td" | "th" => {
                        let colspan = html_attr(attrs, "colspan").and_then(|c| c.parse::<u16>().ok()).unwrap_or(1).max(1);
                        (Some(format!("td:{}:{colspan}", if centered { "center" } else { "left" })), Some("/td"))
                    }
                    _ if centered => (Some("center".to_owned()), Some("/center")),
                    _ => (None, None),
                };
                out.push_str("\n\n");
                if let Some(open) = open {
                    out.push_str(&layout_marker_text(&open));
                }
                state.open.push((name.clone(), close));
            }
            ("p" | "div" | "center" | "table" | "tr" | "td" | "th", true) if block => {
                out.push_str("\n\n");
                // Close back to the matching open tag, also closing anything
                // left unclosed inside it (sloppy HTML is common in READMEs).
                if let Some(at) = state.open.iter().rposition(|(open, _)| *open == name) {
                    for (_, close) in state.open.drain(at..).rev() {
                        if let Some(close) = close {
                            out.push_str(&layout_marker_text(close));
                        }
                    }
                }
            }
            (
                "p" | "div" | "table" | "thead" | "tbody" | "tr" | "td" | "th" | "center" | "details" | "summary"
                | "ul" | "ol" | "li" | "blockquote" | "section" | "article" | "figure" | "figcaption" | "h1" | "h2"
                | "h3" | "h4" | "h5" | "h6",
                _,
            ) => out.push_str(block_break),
            // `<sub>`, `<sup>`, `<span>`, `<picture>`, unknown tags: drop the
            // tag, keep what's inside.
            _ => {}
        }
    }
    out.push_str(rest);
    out
}

/// Tags left open across `html_chunk_to_md` calls.
#[derive(Default)]
struct HtmlState {
    /// Open `<a>`s — `Some(href)` when the opening tag emitted a `[`.
    hrefs: Vec<Option<String>>,
    /// Open layout tags (`div`/`p`/`center`/`table`/`tr`/`td`/`th`), each
    /// with the closing `LayoutMarker` text its end tag must emit, if any.
    open: Vec<(String, Option<&'static str>)>,
}

/// Starts a `LayoutMarker` paragraph's text — a Private Use Area code
/// point no real document starts a paragraph with.
const LAYOUT_MARKER_PREFIX: char = '\u{E000}';

fn layout_marker_text(marker: &str) -> String {
    format!("{LAYOUT_MARKER_PREFIX}{marker}\n\n")
}

/// Layout from raw HTML that Markdown has no syntax for, carried through
/// iced's parser as single-line marker paragraphs (`markdown_html_to_md`)
/// and rebuilt by the preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMarker {
    /// `<div align="center">`, `<p align="center">`, `<center>`.
    CenterStart,
    CenterEnd,
    TableStart,
    TableEnd,
    RowStart,
    RowEnd,
    /// `<td>`/`<th>`: whether it's `align="center"`, and its `colspan`.
    CellStart { center: bool, colspan: u16 },
    CellEnd,
}

/// The `LayoutMarker` `item` stands for, if it's one of
/// `markdown_html_to_md`'s marker paragraphs.
pub fn layout_marker(item: &iced::widget::markdown::Item) -> Option<LayoutMarker> {
    // Styling doesn't matter, only the spans' text.
    layout_marker_with(item, iced::widget::markdown::Style::from(iced::Theme::Light))
}

/// `layout_marker`, reading the paragraph's spans with `style` — pass the
/// style the preview renders with, so this hits `Text::spans`' cache
/// instead of restyling every paragraph twice per frame.
pub fn layout_marker_with(item: &iced::widget::markdown::Item, style: iced::widget::markdown::Style) -> Option<LayoutMarker> {
    let iced::widget::markdown::Item::Paragraph(text) = item else { return None };
    let spans = text.spans(style);
    let first = spans.first()?;
    if !first.text.starts_with(LAYOUT_MARKER_PREFIX) {
        return None;
    }
    let raw: String = spans.iter().map(|s| s.text.as_ref()).collect();
    let marker = raw.trim().trim_start_matches(LAYOUT_MARKER_PREFIX);
    Some(match marker {
        "center" => LayoutMarker::CenterStart,
        "/center" => LayoutMarker::CenterEnd,
        "table" => LayoutMarker::TableStart,
        "/table" => LayoutMarker::TableEnd,
        "tr" => LayoutMarker::RowStart,
        "/tr" => LayoutMarker::RowEnd,
        "/td" => LayoutMarker::CellEnd,
        cell => {
            let mut parts = cell.strip_prefix("td:")?.split(':');
            let center = parts.next()? == "center";
            let colspan = parts.next().and_then(|c| c.parse().ok()).unwrap_or(1);
            LayoutMarker::CellStart { center, colspan }
        }
    })
}

/// One highlighted line of a preview code block: `(text, kind)` runs.
pub type MarkdownCodeLine = Vec<(String, syntax::HighlightKind)>;

/// Highlighted code blocks keyed by `(fence info string, code)` — the two
/// things the preview's `Viewer::code_block` is handed, so it can look its
/// block up without depending on visit order.
pub type MarkdownCodeHighlights = std::collections::HashMap<(Option<String>, String), Vec<MarkdownCodeLine>>;

/// Maps a fence's info string (` ```rust `, ` ```py title="x" `, ...) to
/// one of the editor's own tree-sitter languages, by its first word —
/// either a language name or a file extension. `None` for anything the
/// editor can't highlight (`go`, `ruby`, ...).
pub fn code_fence_language(info: &str) -> Option<syntax::Language> {
    use syntax::Language as L;
    let token = info.split(|c: char| c.is_whitespace() || c == ',' || c == '{').next()?.to_ascii_lowercase();
    match token.as_str() {
        "rust" => Some(L::Rust),
        "python" | "python3" => Some(L::Python),
        "javascript" | "jsx" | "node" => Some(L::JavaScript),
        "typescript" => Some(L::TypeScript),
        "c++" | "objc" => Some(L::Cpp),
        "kotlin" => Some(L::Kotlin),
        "shell" => Some(L::Shell),
        "markdown" => Some(L::Markdown),
        "hyprlang" => Some(L::Hyprlang),
        "jsonc" | "json5" => Some(L::Json),
        "html" | "svg" => Some(L::Xml),
        other => L::from_extension(other),
    }
}

/// Splits `code` into lines of `(text, kind)` runs from `spans` (byte
/// ranges, sorted, non-overlapping); gaps between spans count as
/// `HighlightKind::Default`. A trailing newline doesn't add an empty line.
pub fn split_highlighted_lines(code: &str, spans: &[Span]) -> Vec<MarkdownCodeLine> {
    fn push(lines: &mut Vec<MarkdownCodeLine>, text: &str, kind: syntax::HighlightKind) {
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                lines.push(Vec::new());
            }
            let part = part.strip_suffix('\r').unwrap_or(part);
            if !part.is_empty() {
                lines.last_mut().expect("never empty").push((part.to_owned(), kind));
            }
        }
    }

    let mut lines: Vec<MarkdownCodeLine> = vec![Vec::new()];
    let mut pos = 0;
    for span in spans {
        let (start, end) = (span.start.max(pos).min(code.len()), span.end.min(code.len()));
        if start >= end || !code.is_char_boundary(start) || !code.is_char_boundary(end) {
            continue;
        }
        if start > pos {
            push(&mut lines, &code[pos..start], syntax::HighlightKind::Default);
        }
        push(&mut lines, &code[start..end], span.kind);
        pos = end;
    }
    if pos < code.len() {
        push(&mut lines, &code[pos..], syntax::HighlightKind::Default);
    }
    if code.ends_with('\n') && lines.len() > 1 {
        lines.pop();
    }
    lines
}

/// Highlights every fenced code block in `content` (including ones nested
/// in lists and quotes) whose language `code_fence_language` recognizes, reusing
/// any entry from `previous` whose source hasn't changed — a keystroke in
/// prose shouldn't re-highlight every code block in the document.
pub fn markdown_code_highlights(
    content: &iced::widget::markdown::Content,
    mut previous: MarkdownCodeHighlights,
) -> MarkdownCodeHighlights {
    use iced::widget::markdown::{Bullet, Item};

    fn walk(
        items: &[Item],
        highlighter: &mut Option<syntax::Highlighter>,
        previous: &mut MarkdownCodeHighlights,
        out: &mut MarkdownCodeHighlights,
    ) {
        for item in items {
            match item {
                Item::CodeBlock { language, code, .. } => {
                    let Some(lang) = language.as_deref().and_then(code_fence_language) else { continue };
                    let key = (language.clone(), code.clone());
                    if out.contains_key(&key) {
                        continue;
                    }
                    let lines = previous.remove(&key).unwrap_or_else(|| {
                        let spans = highlighter.get_or_insert_with(syntax::Highlighter::new).highlight(lang, code);
                        split_highlighted_lines(code, &spans)
                    });
                    out.insert(key, lines);
                }
                Item::List { bullets, .. } => {
                    for bullet in bullets {
                        let (Bullet::Point { items } | Bullet::Task { items, .. }) = bullet;
                        walk(items, highlighter, previous, out);
                    }
                }
                Item::Quote(items) => walk(items, highlighter, previous, out),
                _ => {}
            }
        }
    }

    let mut out = MarkdownCodeHighlights::new();
    walk(content.items(), &mut None, &mut previous, &mut out);
    out
}

/// Extracts `content`'s headings for the table-of-contents panel and
/// `#anchor`-link resolution. See `MarkdownHeading` for what each field
/// means and the caveats behind `offset`.
pub(super) fn markdown_headings(content: &iced::widget::markdown::Content) -> Vec<MarkdownHeading> {
    use iced::widget::markdown::{HeadingLevel, Item};

    let items = content.items();
    let weights: Vec<f32> = items.iter().map(markdown_item_weight).collect();
    let total: f32 = weights.iter().sum::<f32>().max(1.0);
    // Only used to pull plain text out of a `Text`'s spans — its styling is
    // irrelevant here, spans carry their own text regardless of `Style`.
    let style = iced::widget::markdown::Style::from(iced::Theme::Light);

    let mut seen: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    let mut cumulative = 0.0f32;
    let mut headings = Vec::new();

    for (item, weight) in items.iter().zip(weights.iter()) {
        if let Item::Heading(level, text) = item {
            let plain: String =
                text.spans(style).iter().map(|span| span.text.as_ref()).collect();
            let base_slug = markdown_slugify(&plain);
            let count = seen.entry(base_slug.clone()).or_insert(0);
            let slug = if *count == 0 { base_slug } else { format!("{base_slug}-{count}") };
            *count += 1;

            headings.push(MarkdownHeading {
                level: match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                },
                text: plain,
                slug,
                offset: (cumulative / total).clamp(0.0, 1.0),
            });
        }
        cumulative += weight;
    }

    headings
}

/// GitHub-style heading-anchor slug: lowercased, runs of whitespace
/// collapsed to a single `-`, everything else that isn't alphanumeric or
/// `-`/`_` dropped. Used both to build `MarkdownHeading::slug` and to
/// normalize a clicked `#fragment` before matching against it, so the two
/// sides only need to agree with each other, not with GitHub exactly.
fn markdown_slugify(text: &str) -> String {
    let lower: String = text.chars().flat_map(|c| c.to_lowercase()).collect();
    let filtered: String =
        lower.chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_').collect();
    filtered.split_whitespace().collect::<Vec<_>>().join("-")
}

/// Hands `target` (a URL) to the OS's default application for it —
/// `https:`/`mailto:` etc. go to the OS's usual browser/mail client. The
/// fallback `handle_markdown_link` reaches for once it's ruled out an
/// in-app resolution (an in-document anchor, or a local file it can open as
/// a tab instead).
pub fn open_externally(target: &str) {
    if let Err(err) = opener::open(target) {
        crate::logging::error(format!("failed to open {target} externally: {err}"));
    }
}

/// Resolves a Markdown preview link click (`Message::OpenMarkdownLink`,
/// `pane`'s preview), in order:
///
/// 1. A bare `#fragment` (`[section](#heading)`) — scrolls `pane`'s own
///    preview to the matching heading, if any.
/// 2. Anything with a URL scheme (`https://...`, `mailto:...`, ...) — handed
///    to `open_externally`, unchanged from before this resolution existed.
/// 3. Otherwise, a relative/absolute local path (optionally with its own
///    `#fragment`) — resolved against `pane`'s current file's directory. If
///    it names a real file, it's opened as a tab (in `pane`) instead of
///    shelling out, and any `#fragment` scrolls the newly opened preview.
///    Anything that doesn't resolve to a file falls back to
///    `open_externally`, same as an unrecognized scheme — covers bare
///    fragment-less non-existent paths, `tel:`-style schemes this doesn't
///    special-case, and the like.
pub fn handle_markdown_link(state: &mut State, pane: Pane, url: &str) -> iced::Task<Message> {
    // `[[wikilinks]]` and `#tags`, as `notes_index::notes_preview_source`
    // rewrote them for the preview.
    if url.starts_with(WIKILINK_SCHEME) {
        return open_wikilink(state, pane, url);
    }
    if url.starts_with(TAG_SCHEME) {
        return open_tag(state, url);
    }
    let (path_part, fragment) = match url.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (url, None),
    };

    if path_part.is_empty() {
        let Some(fragment) = fragment else { return iced::Task::none() };
        let Some(current) = pane_file_path(state, pane) else { return iced::Task::none() };
        let Some(editor) = find_editor(state, &current) else { return iced::Task::none() };
        return scroll_to_markdown_anchor(editor, pane, fragment);
    }

    let resolved = pane_file_path(state, pane)
        .as_deref()
        .and_then(Path::parent)
        .and_then(|base| resolve_local_markdown_path(base, path_part));

    let Some(resolved) = resolved else {
        open_externally(url);
        return iced::Task::none();
    };

    match pane {
        Pane::Primary => {
            // The link's own button swallowed the click, so the pane hasn't
            // heard about it yet.
            state.active_pane = Pane::Primary;
            open_or_focus_file(state, resolved.clone());
        }
        // The Notes window has a single tab strip; its side-by-side
        // preview is `Pane::Split` only for scrolling.
        Pane::Split if state.app_mode == AppMode::Markdown => open_or_focus_file(state, resolved.clone()),
        Pane::Split => open_or_focus_file_in_split(state, resolved.clone()),
        // Retargets the same solo window to the linked file rather than
        // opening a new tab/window — a solo window is one pane, same as
        // Primary/Split, just with nowhere else of its own to put a second
        // file.
        Pane::Solo(id) => {
            ensure_file_open(state, &resolved);
            if let Some(window) = state.solo_windows.get_mut(&id) {
                window.path = resolved.clone();
                window.view = ViewSnapshot::default();
            }
        }
    }

    // A file already showing in the split pane was focused there instead.
    let pane = if pane == Pane::Primary { leader_pane(state) } else { pane };
    let Some(fragment) = fragment else { return iced::Task::none() };
    let Some(editor) = find_editor(state, &resolved) else { return iced::Task::none() };
    scroll_to_markdown_anchor(editor, pane, fragment)
}

/// Snaps `pane`'s Markdown preview scrollable to `editor`'s heading matching
/// `fragment` (slugified the same way `MarkdownHeading::slug` was built), if
/// any — a no-op `Task` when nothing matches.
pub fn scroll_to_markdown_anchor(editor: &EditorState, pane: Pane, fragment: &str) -> iced::Task<Message> {
    let slug = markdown_slugify(fragment);
    let Some(heading) = editor.markdown_headings.iter().find(|heading| heading.slug == slug) else {
        return iced::Task::none();
    };

    iced_runtime::task::widget(iced::advanced::widget::operation::scrollable::snap_to(
        markdown_scroll_id(pane),
        iced::widget::scrollable::RelativeOffset { x: None, y: Some(heading.offset) },
    ))
}

/// Whether `s` starts with a URL scheme (`scheme:...`, per RFC 3986's
/// `ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`) rather than a bare local
/// path. Requires at least 2 scheme characters before the `:` so a Windows
/// drive letter (`C:\...`) isn't mistaken for one.
fn has_url_scheme(s: &str) -> bool {
    match s.find(':') {
        Some(idx) if idx >= 2 => {
            s[..idx].chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
        }
        _ => false,
    }
}

/// Resolves a Markdown reference's path part (a link's, with any `#fragment`
/// already split off, or an image's `src`) against `base_dir` to a real file
/// on disk. `None` for anything carrying a URL scheme (an external link, or
/// a remote image) or that doesn't name an existing file — shared by
/// `handle_markdown_link` (relative links) and `markdown_view`'s image
/// rendering (relative image sources), so both agree on what counts as
/// "local" and resolve it the same way.
pub fn resolve_local_markdown_path(base_dir: &Path, path_part: &str) -> Option<PathBuf> {
    if path_part.is_empty() || has_url_scheme(path_part) {
        return None;
    }
    base_dir.join(path_part).canonicalize().ok().filter(|resolved| resolved.is_file())
}

/// A static shields.io badge (`https://img.shields.io/badge/<label>-<message>-<color>`),
/// decoded from its URL so the preview can draw it natively — the URL
/// already spells out everything the SVG would show, so no network fetch
/// is needed. Dynamic shields endpoints (`/github/...`, `/crates/v/...`)
/// aren't static and don't decode.
#[derive(Debug, Clone, PartialEq)]
pub struct ShieldsBadge {
    pub label: Option<String>,
    pub message: String,
    pub color: (u8, u8, u8),
    /// `style=flat-square`/`for-the-badge` are square; the default `flat`
    /// (and `plastic`) have 3px rounded corners.
    pub rounded: bool,
}

pub fn shields_badge(url: &str) -> Option<ShieldsBadge> {
    let rest = url
        .strip_prefix("https://img.shields.io/badge/")
        .or_else(|| url.strip_prefix("http://img.shields.io/badge/"))?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let path = path.split('#').next().unwrap_or(path);
    let path = path.strip_suffix(".svg").unwrap_or(path);

    // Split on single dashes; `--` is a literal dash.
    let mut parts = vec![String::new()];
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '-' {
            if chars.peek() == Some(&'-') {
                chars.next();
                parts.last_mut().expect("never empty").push('-');
            } else {
                parts.push(String::new());
            }
        } else {
            parts.last_mut().expect("never empty").push(c);
        }
    }
    // `__` is a literal underscore and `_` a space; percent-escapes decode last
    // so an encoded `%5F` stays an underscore.
    let decode = |s: &str| percent_decode(&s.replace("__", "\u{0}").replace('_', " ").replace('\u{0}', "_"));
    let (label, message, color) = match parts.as_slice() {
        [message, color] => (None, decode(message), color.as_str()),
        [label, message, color] => (Some(decode(label)).filter(|l| !l.is_empty()), decode(message), color.as_str()),
        _ => return None,
    };
    let style = query.split('&').find_map(|kv| kv.strip_prefix("style=")).unwrap_or("flat");
    Some(ShieldsBadge {
        label,
        message,
        color: shields_color(color),
        rounded: !matches!(style, "flat-square" | "for-the-badge"),
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = s.get(i + 1..i + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// shields.io's named colors (and their semantic aliases), or a 3/6-digit
/// hex value; anything else gets shields' own fallback gray.
fn shields_color(name: &str) -> (u8, u8, u8) {
    let hex = |h: u32| ((h >> 16) as u8, (h >> 8) as u8, h as u8);
    match name.to_ascii_lowercase().as_str() {
        "brightgreen" | "success" => hex(0x44CC11),
        "green" => hex(0x97CA00),
        "yellowgreen" => hex(0xA4A61D),
        "yellow" => hex(0xDFB317),
        "orange" | "important" => hex(0xFE7D37),
        "red" | "critical" => hex(0xE05D44),
        "blue" | "informational" => hex(0x007EC6),
        "blueviolet" => hex(0x8A2BE2),
        "grey" | "gray" => hex(0x555555),
        "lightgrey" | "lightgray" | "inactive" => hex(0x9F9F9F),
        other => {
            let digits = other.trim_start_matches('#');
            match digits.len() {
                6 => u32::from_str_radix(digits, 16).ok().map(hex),
                3 => u32::from_str_radix(digits, 16).ok().map(|v| {
                    let (r, g, b) = ((v >> 8) & 0xF, (v >> 4) & 0xF, v & 0xF);
                    hex((r * 17) << 16 | (g * 17) << 8 | (b * 17))
                }),
                _ => None,
            }
            .unwrap_or(hex(0x9F9F9F))
        }
    }
}
