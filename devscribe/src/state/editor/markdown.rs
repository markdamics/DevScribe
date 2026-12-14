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
        Pane::Primary => open_or_focus_file(state, resolved.clone()),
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

    let Some(fragment) = fragment else { return iced::Task::none() };
    let Some(editor) = find_editor(state, &resolved) else { return iced::Task::none() };
    scroll_to_markdown_anchor(editor, pane, fragment)
}

/// Snaps `pane`'s Markdown preview scrollable to `editor`'s heading matching
/// `fragment` (slugified the same way `MarkdownHeading::slug` was built), if
/// any — a no-op `Task` when nothing matches.
fn scroll_to_markdown_anchor(editor: &EditorState, pane: Pane, fragment: &str) -> iced::Task<Message> {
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
