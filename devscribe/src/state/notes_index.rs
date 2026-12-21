//! What the Notes window knows about a folder of notes as a whole, rather
//! than about one open buffer: `[[wikilinks]]` and `#tags` (found, resolved,
//! rendered as preview links, rewritten when a note is renamed), backlinks,
//! and full-text search across every note.
//!
//! Everything here except the few `State`-facing functions at the bottom is
//! pure and works on plain strings and paths, so it can run on a background
//! thread (`build_notes_index`, `search_notes`) and be unit-tested directly.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use super::*;

/// The URL scheme a wikilink gets in the preview (`[[Note]]` becomes
/// `[Note](<devscribe-note:Note>)`), so a click can be told apart from a
/// plain relative link and resolved by note name (`handle_markdown_link`).
pub const WIKILINK_SCHEME: &str = "devscribe-note:";
/// Same for `#tags` — a click filters the notes sidebar by the tag.
pub const TAG_SCHEME: &str = "devscribe-tag:";

thread_local! {
    /// Set once on the UI thread by `enter_markdown_mode`: editors opened
    /// from then on read Notes syntax (`EditorState::notes_syntax`). A
    /// thread-local rather than a process-wide flag so each test (its own
    /// thread) only sees the mode it set up.
    static NOTES_SYNTAX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn notes_syntax_enabled() -> bool {
    NOTES_SYNTAX.with(std::cell::Cell::get)
}

pub fn set_notes_syntax(on: bool) {
    NOTES_SYNTAX.with(|cell| cell.set(on));
}

/// One `[[target#heading|alias]]` in a note's source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiLink {
    /// Byte range of the whole thing, brackets included.
    pub range: Range<usize>,
    /// Byte range of just `target` inside the source (what a rename
    /// rewrites).
    pub target_range: Range<usize>,
    /// The note named, as written (`Projects/Plan`), without `.md`.
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
}

/// Byte ranges of `source` that must never be read as wikilinks, tags or
/// prose: fenced/indented code, inline code, raw HTML, link and image
/// destinations (`[text](here)`), and YAML front matter.
pub fn protected_ranges(source: &str) -> Vec<Range<usize>> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let mut out = Vec::new();
    let front = front_matter_end(source);
    if front > 0 {
        out.push(0..front);
    }
    let mut code_start = None;
    for (event, range) in Parser::new_ext(source, Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code_start = Some(range.start),
            Event::End(TagEnd::CodeBlock) => {
                if let Some(start) = code_start.take() {
                    out.push(start..range.end);
                }
            }
            Event::Code(_) | Event::Html(_) | Event::InlineHtml(_) => out.push(range),
            // The text of a link stays visible prose; only what follows the
            // text (`](url)` or `][ref]`) is protected.
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => {
                let raw = &source[range.clone()];
                if let Some(close) = find_link_text_end(raw) {
                    out.push(range.start + close..range.end);
                } else if raw.starts_with('<') {
                    // An autolink, `<https://…>`.
                    out.push(range);
                }
            }
            _ => {}
        }
    }
    out.sort_by_key(|r| r.start);
    out
}

/// In `[text](url)` / `![alt](src)`, the byte index of the `]` closing the
/// text, honoring nested brackets and backslash escapes.
fn find_link_text_end(raw: &str) -> Option<usize> {
    let start = raw.find('[')?;
    let bytes = raw.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Where a leading `---` YAML front-matter block ends (0 if there's none).
pub fn front_matter_end(source: &str) -> usize {
    let Some(rest) = source.strip_prefix("---\n").or_else(|| source.strip_prefix("---\r\n")) else { return 0 };
    let mut pos = source.len() - rest.len();
    for line in rest.split_inclusive('\n') {
        pos += line.len();
        let trimmed = line.trim_end();
        if trimmed == "---" || trimmed == "..." {
            return pos;
        }
    }
    0
}

fn in_ranges(ranges: &[Range<usize>], pos: usize) -> bool {
    // `ranges` is sorted by start; they may overlap (a link inside HTML).
    let idx = ranges.partition_point(|r| r.start <= pos);
    ranges[..idx].iter().rev().take(8).any(|r| r.contains(&pos))
}

/// Every `[[wikilink]]` outside code, in source order. An empty target
/// (`[[]]`, `[[#heading]]`) and links spanning lines are skipped.
pub fn find_wikilinks(source: &str) -> Vec<WikiLink> {
    find_wikilinks_in(source, &protected_ranges(source))
}

fn find_wikilinks_in(source: &str, protected: &[Range<usize>]) -> Vec<WikiLink> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = source[from..].find("[[") {
        let start = from + found;
        from = start + 2;
        if in_ranges(protected, start) {
            continue;
        }
        // An embed, `![[image.png]]`, isn't a link.
        if source[..start].ends_with('!') {
            continue;
        }
        let Some(len) = source[start + 2..].find("]]") else { break };
        let inner = &source[start + 2..start + 2 + len];
        if inner.contains('\n') || inner.contains('[') {
            continue;
        }
        let (body, alias) = match inner.split_once('|') {
            Some((body, alias)) => (body, Some(alias.trim().to_string()).filter(|a| !a.is_empty())),
            None => (inner, None),
        };
        let (target_raw, heading) = match body.split_once('#') {
            Some((t, h)) => (t, Some(h.trim().to_string()).filter(|h| !h.is_empty())),
            None => (body, None),
        };
        let target = target_raw.trim();
        if target.is_empty() {
            continue;
        }
        let lead = target_raw.len() - target_raw.trim_start().len();
        let target_start = start + 2 + lead;
        out.push(WikiLink {
            range: start..start + 2 + len + 2,
            target_range: target_start..target_start + target.len(),
            target: target.strip_suffix(".md").unwrap_or(target).to_string(),
            heading,
            alias,
        });
        from = start + 2 + len + 2;
    }
    out
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// Every `#tag` outside code and links: a `#` at the start of a line or
/// after whitespace, followed by letters, digits, `_`, `-` or `/`, with at
/// least one non-digit (so `#1` or an issue number isn't a tag). Returns
/// each one's byte range (with the `#`) and its name (without).
pub fn find_tags(source: &str) -> Vec<(Range<usize>, String)> {
    find_tags_in(source, &protected_ranges(source), &find_wikilinks(source))
}

fn find_tags_in(source: &str, protected: &[Range<usize>], wikilinks: &[WikiLink]) -> Vec<(Range<usize>, String)> {
    let mut out = Vec::new();
    for (i, _) in source.match_indices('#') {
        let before = source[..i].chars().next_back();
        if before.is_some_and(|c| !c.is_whitespace()) {
            continue;
        }
        let rest = &source[i + 1..];
        let len: usize = rest.chars().take_while(|&c| is_tag_char(c)).map(char::len_utf8).sum();
        let name = rest[..len].trim_end_matches(['-', '/']);
        if name.is_empty() || name.chars().all(|c| c.is_ascii_digit()) || !name.chars().next().is_some_and(char::is_alphanumeric) {
            continue;
        }
        if in_ranges(protected, i) || wikilinks.iter().any(|w| w.range.contains(&i)) {
            continue;
        }
        out.push((i..i + 1 + name.len(), name.to_string()));
    }
    out
}

/// Tags listed in YAML front matter: `tags: [a, b]`, `tags: a, b` or a
/// `tags:` line followed by `- a` items.
pub fn front_matter_tags(source: &str) -> Vec<String> {
    let end = front_matter_end(source);
    if end == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut in_list = false;
    for line in source[..end].lines().skip(1) {
        let trimmed = line.trim();
        if in_list {
            if let Some(item) = trimmed.strip_prefix("- ") {
                out.push(item.trim().trim_matches(['"', '\'']).trim_start_matches('#').to_string());
                continue;
            }
            in_list = false;
        }
        let Some(value) = trimmed.strip_prefix("tags:").or_else(|| trimmed.strip_prefix("tag:")) else { continue };
        let value = value.trim();
        if value.is_empty() {
            in_list = true;
            continue;
        }
        let value = value.trim_start_matches('[').trim_end_matches(']');
        out.extend(value.split([',', ' ']).map(|t| t.trim().trim_matches(['"', '\'']).trim_start_matches('#').to_string()));
    }
    out.retain(|t| !t.is_empty() && t.chars().all(is_tag_char));
    out
}

/// Every tag in a note, front matter first, lowercased, no duplicates.
pub fn note_tags(source: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    front_matter_tags(source)
        .into_iter()
        .chain(find_tags(source).into_iter().map(|(_, t)| t))
        .map(|t| t.to_lowercase())
        .filter(|t| seen.insert(t.clone()))
        .collect()
}

/// Percent-encodes what can't sit inside a `<…>` link destination.
fn encode_url_part(s: &str) -> String {
    s.replace('%', "%25").replace('<', "%3C").replace('>', "%3E").replace('\n', " ")
}

pub fn decode_url_part(s: &str) -> String {
    s.replace("%3C", "<").replace("%3E", ">").replace("%25", "%")
}

/// Escapes link text so `*`, `_`, `[` and friends in a note name show as
/// written.
fn escape_link_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The text a wikilink shows: its alias, else `target > heading`, else the
/// target's last path segment.
pub fn wikilink_label(link: &WikiLink) -> String {
    if let Some(alias) = &link.alias {
        return alias.clone();
    }
    let name = link.target.rsplit('/').next().unwrap_or(&link.target);
    match &link.heading {
        Some(heading) => format!("{name} > {heading}"),
        None => name.to_string(),
    }
}

/// `source` with wikilinks and tags turned into ordinary Markdown links the
/// preview can render and route (`WIKILINK_SCHEME`, `TAG_SCHEME`). Borrowed
/// unchanged when there's neither.
pub fn notes_preview_source(source: &str) -> std::borrow::Cow<'_, str> {
    if !source.contains("[[") && !source.contains('#') {
        return std::borrow::Cow::Borrowed(source);
    }
    let protected = protected_ranges(source);
    let links = find_wikilinks_in(source, &protected);
    let tags = find_tags_in(source, &protected, &links);
    if links.is_empty() && tags.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    let mut edits: Vec<(Range<usize>, String)> = links
        .iter()
        .map(|link| {
            let mut url = encode_url_part(&link.target);
            if let Some(heading) = &link.heading {
                url.push('#');
                url.push_str(&encode_url_part(heading));
            }
            (link.range.clone(), format!("[{}](<{WIKILINK_SCHEME}{url}>)", escape_link_text(&wikilink_label(link))))
        })
        .chain(tags.into_iter().map(|(range, name)| {
            let text = escape_link_text(&source[range.clone()]);
            (range, format!("[{text}](<{TAG_SCHEME}{}>)", encode_url_part(&name.to_lowercase())))
        }))
        .collect();
    edits.sort_by_key(|(r, _)| r.start);
    std::borrow::Cow::Owned(apply_edits(source, &edits))
}

/// Applies non-overlapping, start-sorted byte-range replacements.
pub fn apply_edits(source: &str, edits: &[(Range<usize>, String)]) -> String {
    let mut out = String::with_capacity(source.len() + edits.len() * 16);
    let mut pos = 0;
    for (range, text) in edits {
        if range.start < pos {
            continue;
        }
        out.push_str(&source[pos..range.start]);
        out.push_str(text);
        pos = range.end;
    }
    out.push_str(&source[pos..]);
    out
}

// ---------------------------------------------------------------------
// Resolving note names
// ---------------------------------------------------------------------

/// A note name the way wikilinks compare them: lowercased, `.md` dropped,
/// `\` as `/`.
pub fn note_key(name: &str) -> String {
    let name = name.trim().replace('\\', "/");
    let name = name.strip_suffix(".md").or_else(|| name.strip_suffix(".markdown")).unwrap_or(&name);
    name.to_lowercase()
}

/// Lexically normalizes `a/b/../c` to `a/c` (no disk access, unlike
/// `canonicalize`, so it works for paths that don't exist yet).
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Finds the note a wikilink target names. Looked for, in order: a path
/// relative to the linking note's folder, a path relative to the notes
/// folder, then any note in `notes` with that file name (the shallowest,
/// then alphabetically first, when several share it).
pub fn resolve_note_target(target: &str, from_dir: Option<&Path>, root: Option<&Path>, notes: &[PathBuf]) -> Option<PathBuf> {
    let target = target.trim();
    if target.is_empty() {
        return None;
    }
    let with_ext = |p: PathBuf| -> Vec<PathBuf> {
        if is_markdown_path(&p) {
            vec![p]
        } else {
            let mut md = p.clone().into_os_string();
            md.push(".md");
            let mut markdown = p.into_os_string();
            markdown.push(".markdown");
            vec![PathBuf::from(md), PathBuf::from(markdown)]
        }
    };
    for base in [from_dir, root].into_iter().flatten() {
        for candidate in with_ext(normalize_path(&base.join(target))) {
            if let Some(known) = notes.iter().find(|n| **n == candidate) {
                return Some(known.clone());
            }
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let key = note_key(target);
    let name_key = key.rsplit('/').next().unwrap_or(&key).to_string();
    let has_dir = key.contains('/');
    notes
        .iter()
        .filter(|n| {
            let stem = n.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            if stem != name_key {
                return false;
            }
            // `[[sub/Note]]` must at least end in `sub/Note`.
            !has_dir || {
                let full = note_key(&n.with_extension("").to_string_lossy());
                full.ends_with(&format!("/{key}")) || full == key
            }
        })
        .min_by_key(|n| (n.components().count(), (*n).clone()))
        .cloned()
}

/// Where `[[target]]` should be created when it doesn't exist yet: next to
/// the linking note (or in the notes folder for an untitled one).
pub fn new_note_path_for(target: &str, from_dir: Option<&Path>, root: Option<&Path>) -> Option<PathBuf> {
    let base = from_dir.or(root)?;
    let target = target.trim().trim_start_matches('/');
    if target.is_empty() || target.split(['/', '\\']).any(|part| part == "..") {
        return None;
    }
    let path = base.join(target);
    Some(if is_markdown_path(&path) { path } else { path.with_extension("md") })
}

/// `to` relative to the folder `from_dir`, with `/` separators — for
/// rewriting a relative Markdown link.
pub fn relative_path(from_dir: &Path, to: &Path) -> String {
    let from: Vec<Component> = from_dir.components().collect();
    let to_parts: Vec<Component> = to.components().collect();
    let common = from.iter().zip(&to_parts).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_string(), from.len() - common).collect();
    parts.extend(to_parts[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()));
    parts.join("/")
}

// ---------------------------------------------------------------------
// The index: tags and links of every note in the folder
// ---------------------------------------------------------------------

/// A link out of one note, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// `[[target]]`.
    Wiki(String),
    /// `[text](relative/path.md)`, path part only, percent-decoded.
    Path(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteLink {
    pub target: LinkTarget,
    /// 0-based source line, and that line's text (trimmed) for context.
    pub line: usize,
    pub context: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NoteMeta {
    pub modified: Option<SystemTime>,
    pub tags: Vec<String>,
    pub links: Vec<NoteLink>,
}

/// Tags and links of every note under the notes folder, keyed by path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotesIndex {
    pub notes: BTreeMap<PathBuf, NoteMeta>,
}

fn line_context(source: &str, pos: usize) -> (usize, String) {
    let line = source[..pos].matches('\n').count();
    let start = source[..pos].rfind('\n').map_or(0, |i| i + 1);
    let end = source[pos..].find('\n').map_or(source.len(), |i| pos + i);
    let text: String = source[start..end].trim().chars().take(160).collect();
    (line, text)
}

/// The tags and outgoing links of one note's `source`.
pub fn note_meta(source: &str) -> NoteMeta {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let mut links: Vec<(usize, LinkTarget)> =
        find_wikilinks(source).into_iter().map(|w| (w.range.start, LinkTarget::Wiki(w.target))).collect();
    for (event, range) in Parser::new_ext(source, Options::ENABLE_TABLES).into_offset_iter() {
        if let Event::Start(Tag::Link { dest_url, .. }) = event {
            let url = dest_url.split('#').next().unwrap_or_default();
            if !url.is_empty() && !url.contains(':') && is_markdown_path(Path::new(url)) {
                links.push((range.start, LinkTarget::Path(url.replace("%20", " "))));
            }
        }
    }
    links.sort_by_key(|(pos, _)| *pos);
    NoteMeta {
        modified: None,
        tags: note_tags(source),
        links: links
            .into_iter()
            .map(|(pos, target)| {
                let (line, context) = line_context(source, pos);
                NoteLink { target, line, context }
            })
            .collect(),
    }
}

/// (Re)indexes every note in `paths`, reusing `previous`'s entry for any
/// file whose modification time hasn't changed. Runs on a background thread.
pub fn build_notes_index(paths: &[PathBuf], previous: &NotesIndex) -> NotesIndex {
    let mut notes = BTreeMap::new();
    for path in paths {
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        if let Some(old) = previous.notes.get(path).filter(|old| old.modified.is_some() && old.modified == modified) {
            notes.insert(path.clone(), old.clone());
            continue;
        }
        let Ok(source) = std::fs::read_to_string(path) else { continue };
        let mut meta = note_meta(&source);
        meta.modified = modified;
        notes.insert(path.clone(), meta);
    }
    NotesIndex { notes }
}

/// Every tag in the index with how many notes carry it, by name.
pub fn tag_counts(index: &NotesIndex) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for meta in index.notes.values() {
        for tag in &meta.tags {
            *counts.entry(tag.as_str()).or_default() += 1;
        }
    }
    counts.into_iter().map(|(t, n)| (t.to_string(), n)).collect()
}

/// Whether `tags` has `wanted`, or a nested tag under it (`#project` matches
/// `#project/alpha`).
pub fn has_tag(tags: &[String], wanted: &str) -> bool {
    let wanted = wanted.trim_start_matches('#').to_lowercase();
    tags.iter().any(|t| *t == wanted || t.starts_with(&format!("{wanted}/")))
}

/// Resolves where `link`, written in the note at `from`, points.
pub fn resolve_link(link: &LinkTarget, from: &Path, root: Option<&Path>, notes: &[PathBuf]) -> Option<PathBuf> {
    match link {
        LinkTarget::Wiki(target) => resolve_note_target(target, from.parent(), root, notes),
        LinkTarget::Path(rel) => {
            let resolved = normalize_path(&from.parent()?.join(rel));
            Some(notes.iter().find(|n| **n == resolved).cloned().unwrap_or(resolved))
        }
    }
}

/// One note linking to another, for the backlinks panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlink {
    pub from: PathBuf,
    pub line: usize,
    pub context: String,
}

/// Every link in the index that resolves to `target`, by linking note.
pub fn backlinks_to(index: &NotesIndex, target: &Path, root: Option<&Path>) -> Vec<Backlink> {
    let notes: Vec<PathBuf> = index.notes.keys().cloned().collect();
    let mut out = Vec::new();
    for (from, meta) in &index.notes {
        if from == target {
            continue;
        }
        for link in &meta.links {
            if resolve_link(&link.target, from, root, &notes).as_deref() == Some(target) {
                out.push(Backlink { from: from.clone(), line: link.line, context: link.context.clone() });
            }
        }
    }
    out
}

/// The edits (byte ranges of `source` → replacement) that point every link
/// to `old` at `new` instead, after a rename. `from` is the note `source`
/// belongs to — *its new path*, if it was the one renamed. Wikilinks keep
/// their heading and alias and change only their target (keeping any folder
/// prefix they were written with when the note didn't move folders);
/// relative Markdown links get a fresh relative path.
pub fn rename_link_edits(
    source: &str,
    from: &Path,
    old: &Path,
    new: &Path,
    root: Option<&Path>,
    notes_before: &[PathBuf],
) -> Vec<(Range<usize>, String)> {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let mut edits = Vec::new();
    let new_stem = new.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let same_dir = old.parent() == new.parent();
    // Links are resolved as they were before the rename: from the note's
    // old location, if this note is the renamed one.
    let resolve_from = if from == new { old } else { from };
    for link in find_wikilinks(source) {
        if resolve_note_target(&link.target, resolve_from.parent(), root, notes_before).as_deref() != Some(old) {
            continue;
        }
        let written = &source[link.target_range.clone()];
        let replacement = if same_dir {
            match written.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{new_stem}"),
                None => new_stem.clone(),
            }
        } else if written.contains('/') {
            let base = root.or(from.parent()).unwrap_or(Path::new("/"));
            relative_path(base, &new.with_extension(""))
        } else {
            new_stem.clone()
        };
        if replacement != written {
            edits.push((link.target_range.clone(), replacement));
        }
    }
    for (event, range) in Parser::new_ext(source, Options::ENABLE_TABLES).into_offset_iter() {
        let Event::Start(Tag::Link { dest_url, .. }) = event else { continue };
        let path_part = dest_url.split('#').next().unwrap_or_default();
        if path_part.is_empty() || path_part.contains(':') || !is_markdown_path(Path::new(path_part)) {
            continue;
        }
        let Some(dir) = resolve_from.parent() else { continue };
        if normalize_path(&dir.join(path_part.replace("%20", " "))) != old {
            continue;
        }
        let raw = &source[range.clone()];
        let Some(close) = find_link_text_end(raw) else { continue };
        let tail = &raw[close..];
        let Some(at) = tail.find(path_part) else { continue };
        let Some(new_dir) = from.parent() else { continue };
        let mut rel = relative_path(new_dir, new);
        if path_part.contains("%20") {
            rel = rel.replace(' ', "%20");
        }
        let start = range.start + close + at;
        let end = start + path_part.len();
        edits.push((start..end, rel));
    }
    edits.sort_by_key(|(r, _)| r.start);
    edits
}

// ---------------------------------------------------------------------
// Full-text search
// ---------------------------------------------------------------------

/// One line of one note matching a content search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesHit {
    pub path: PathBuf,
    /// 0-based line and char column of the first match on it.
    pub line: usize,
    pub col: usize,
    /// The line (trimmed, shortened around the match) and the match's char
    /// range inside it, for highlighting.
    pub snippet: String,
    pub matched: Range<usize>,
}

/// At most this many matching lines per note, and in total.
pub const NOTES_HITS_PER_FILE: usize = 3;
pub const NOTES_HITS_MAX: usize = 300;

/// Case-insensitive search for `query` in every note: `files` pairs each
/// path with its open buffer's text, if it has one (which wins over disk).
/// Every whitespace-separated word must appear on the line; notes come back
/// in `files` order. Runs on a background thread.
pub fn search_notes(files: &[(PathBuf, Option<String>)], query: &str) -> Vec<NotesHit> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (path, buffer) in files {
        let text = match buffer {
            Some(text) => std::borrow::Cow::Borrowed(text.as_str()),
            None => match std::fs::read_to_string(path) {
                Ok(text) => std::borrow::Cow::Owned(text),
                Err(_) => continue,
            },
        };
        let mut per_file = 0;
        for (line_no, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            // Lowercasing can change byte lengths (rarely); only trust the
            // match position when it didn't.
            if !words.iter().all(|w| lower.contains(w.as_str())) {
                continue;
            }
            let byte = if lower.len() == line.len() { lower.find(words[0].as_str()).unwrap_or(0) } else { 0 };
            let col = line[..byte].chars().count();
            let match_len = if lower.len() == line.len() { words[0].chars().count() } else { 0 };
            let (snippet, matched) = snippet_around(line, col, match_len);
            out.push(NotesHit { path: path.clone(), line: line_no, col, snippet, matched });
            per_file += 1;
            if per_file >= NOTES_HITS_PER_FILE || out.len() >= NOTES_HITS_MAX {
                break;
            }
        }
        if out.len() >= NOTES_HITS_MAX {
            break;
        }
    }
    out
}

/// `line`, trimmed and cut down to ~90 chars around the match at char
/// `col..col + len`, and where the match ended up in it.
fn snippet_around(line: &str, col: usize, len: usize) -> (String, Range<usize>) {
    const BEFORE: usize = 30;
    const WIDTH: usize = 90;
    let chars: Vec<char> = line.chars().collect();
    let lead = chars.iter().take_while(|c| c.is_whitespace()).count();
    let start = col.saturating_sub(BEFORE).max(lead).min(col);
    let end = (start + WIDTH).min(chars.len());
    let mut snippet = String::new();
    if start > lead {
        snippet.push('\u{2026}');
    }
    let offset = snippet.chars().count();
    snippet.extend(&chars[start..end]);
    if end < chars.len() {
        snippet.push('\u{2026}');
    }
    let m_start = offset + (col - start);
    let m_end = (m_start + len).min(offset + (end - start));
    (snippet.trim_end().to_string(), m_start..m_end.max(m_start))
}

// ---------------------------------------------------------------------
// State glue
// ---------------------------------------------------------------------

/// Every Markdown file the Notes window knows of: the notes folder's, plus
/// open tabs outside it.
pub fn known_notes(state: &State) -> Vec<PathBuf> {
    let mut notes: Vec<PathBuf> = state.notes_entries.iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
    for tab in &state.open_tabs {
        if let OpenTab::File(editor) = tab
            && editor.document.path().is_some()
            && !notes.contains(&editor.path)
        {
            notes.push(editor.path.clone());
        }
    }
    notes
}

/// Kicks off a background (re)index of the notes folder.
pub fn reindex_notes(state: &State) -> iced::Task<Message> {
    if state.app_mode != AppMode::Markdown || state.notes_entries.is_empty() {
        return iced::Task::none();
    }
    let paths: Vec<PathBuf> = state.notes_entries.iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
    let previous = state.notes_index.clone();
    let root = state.notes_folder.clone();
    iced::Task::perform(async move { build_notes_index(&paths, &previous) }, move |index| {
        Message::NotesIndexed(root.clone(), Box::new(index))
    })
}

/// The open buffers' current text by path, so searches and the index see
/// unsaved edits.
fn open_buffer_texts(state: &State) -> HashMap<PathBuf, String> {
    state
        .open_tabs
        .iter()
        .filter_map(|t| match t {
            OpenTab::File(e) if e.document.path().is_some() => Some((e.path.clone(), e.document.text().to_string())),
            _ => None,
        })
        .collect()
}

/// The sidebar filter's content search, run in the background whenever the
/// filter changes. Starting with `#`, it's a tag filter instead (no content
/// search — the sidebar lists the tagged notes).
pub fn search_notes_content(state: &mut State) -> iced::Task<Message> {
    let query = state.notes_filter.trim().to_string();
    state.notes_hits.clear();
    if query.chars().count() < 2 || query.starts_with('#') {
        return iced::Task::none();
    }
    let mut buffers = open_buffer_texts(state);
    let files: Vec<(PathBuf, Option<String>)> =
        known_notes(state).into_iter().map(|p| { let text = buffers.remove(&p); (p, text) }).collect();
    let task_query = query.clone();
    iced::Task::perform(
        async move { search_notes(&files, &task_query) },
        move |hits| Message::NotesSearchResults(query.clone(), hits),
    )
}

/// Keeps `state.notes_backlinks` in step with the active note and the
/// index. Runs after every `update`; cheap when nothing changed.
pub fn refresh_backlinks(state: &mut State) {
    if state.app_mode != AppMode::Markdown || !state.notes_links_open {
        return;
    }
    let active = active_file_path(state).filter(|p| find_editor(state, p).is_some_and(|e| e.document.path().is_some()));
    let key = (active.clone(), state.notes_index_generation);
    if state.notes_backlinks_key.as_ref() == Some(&key) {
        return;
    }
    state.notes_backlinks_key = Some(key);
    state.notes_backlinks = match active {
        Some(path) => backlinks_to(&state.notes_index, &path, state.notes_folder.as_deref()),
        None => Vec::new(),
    };
}

/// The note names `[[` autocompletes to, from `from` (the note being
/// edited): every known note, by the shortest name that resolves to it —
/// its bare name when that's unique, else its path in the notes folder.
pub fn wikilink_candidates(state: &State, from: &Path) -> Vec<CompletionItem> {
    let mut notes = known_notes(state);
    if state.notes_folder.is_none()
        && let Some(dir) = from.parent()
        && let Ok(read) = std::fs::read_dir(dir)
    {
        for entry in read.flatten() {
            let path = entry.path();
            if is_markdown_path(&path) && !notes.contains(&path) {
                notes.push(path);
            }
        }
    }
    notes.retain(|n| n != from);
    notes.sort();
    let mut stem_counts: HashMap<String, usize> = HashMap::new();
    for n in &notes {
        *stem_counts.entry(n.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()).or_default() += 1;
    }
    let root = state.notes_folder.as_deref();
    notes
        .iter()
        .map(|n| {
            let stem = n.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let unique = stem_counts.get(&stem.to_lowercase()).copied().unwrap_or(0) <= 1;
            let rel = root.and_then(|r| n.strip_prefix(r).ok()).map(|r| r.with_extension("").to_string_lossy().replace('\\', "/"));
            let name = if unique { stem.clone() } else { rel.clone().unwrap_or_else(|| stem.clone()) };
            let folder = rel.as_deref().and_then(|r| r.rsplit_once('/').map(|(d, _)| d.to_string())).unwrap_or_default();
            CompletionItem {
                label: name.clone(),
                kind: Some(lsp::CompletionItemKind::FILE),
                detail: (!folder.is_empty()).then_some(folder),
                filter_text: Some(name.clone()),
                insert_text: Some(format!("{name}]]")),
                ..CompletionItem::default()
            }
        })
        .collect()
}

/// After `[[` is typed in a note: opens the completion popup on every note
/// name. Called from the typing handlers in Notes mode only.
pub fn maybe_trigger_wikilink_completion(state: &mut State, path: &Path) {
    if state.app_mode != AppMode::Markdown {
        return;
    }
    let Some(editor) = find_editor(state, path) else { return };
    let cursor = editor.cursor;
    let line = editor.document.line_text(cursor.line);
    let before: String = line.chars().take(cursor.col).collect();
    if !before.ends_with("[[") || before.ends_with("![[") {
        return;
    }
    let items = wikilink_candidates(state, path);
    let Some(editor) = find_editor_mut(state, path) else { return };
    // A `]]` auto-closed right after the caret would double up with the
    // `]]` every item inserts.
    let after: String = line.chars().skip(cursor.col).take(2).collect();
    if after == "]]" {
        let at = editor.document.char_index(cursor.line, cursor.col);
        editor.edit_remove(at..at + 2);
    }
    editor.completion_anchor = cursor;
    editor.set_completions(items);
}

/// Whether typing `text` keeps a `[[` completion session going: note names
/// may have spaces, dashes and dots in them, which would close an LSP one.
pub fn continues_wikilink_completion(editor: &EditorState, text: &str) -> bool {
    if !editor.notes_syntax || !editor.completions_active() || text.contains([']', '\n', '|', '#']) {
        return false;
    }
    let anchor = editor.completion_anchor;
    anchor.col >= 2 && {
        let line = editor.document.line_text(anchor.line);
        line.chars().skip(anchor.col - 2).take(2).collect::<String>() == "[["
    }
}

/// `Message::OpenMarkdownLink` for a `devscribe-note:` URL: opens the note a
/// wikilink names, creating it (next to the linking note) when it doesn't
/// exist yet, then scrolls to the heading if one was given.
pub fn open_wikilink(state: &mut State, pane: Pane, url: &str) -> iced::Task<Message> {
    let rest = url.strip_prefix(WIKILINK_SCHEME).unwrap_or(url);
    let (target, heading) = match rest.split_once('#') {
        Some((t, h)) => (decode_url_part(t), Some(decode_url_part(h))),
        None => (decode_url_part(rest), None),
    };
    let from = pane_file_path(state, pane).filter(|p| find_editor(state, p).is_some_and(|e| e.document.path().is_some()));
    let from_dir = from.as_deref().and_then(Path::parent).map(Path::to_path_buf);
    let root = state.notes_folder.clone();
    let notes = known_notes(state);
    let resolved = resolve_note_target(&target, from_dir.as_deref(), root.as_deref(), &notes);
    let path = match resolved {
        Some(path) => path,
        None => {
            let Some(path) = new_note_path_for(&target, from_dir.as_deref(), root.as_deref()) else {
                push_toast(state, ToastKind::Warning, format!("Save this note first to create “{target}”"));
                return iced::Task::none();
            };
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if let Err(err) = std::fs::write(&path, format!("# {title}\n\n")) {
                push_toast(state, ToastKind::Error, format!("Couldn't create {}: {err}", path.display()));
                return iced::Task::none();
            }
            push_flash(state, format!("NEW NOTE // {}", title.to_uppercase()));
            path
        }
    };
    if state.app_mode == AppMode::Markdown {
        open_notes(state, vec![path.clone()]);
        persist_session(state);
    } else {
        state.active_pane = Pane::Primary;
        open_or_focus_file(state, path.clone());
    }
    let rescan = rescan_notes_folder(state);
    let Some(heading) = heading else { return rescan };
    let path = path.canonicalize().unwrap_or(path);
    let scroll = match find_editor(state, &path) {
        Some(editor) => {
            let pane = if state.app_mode == AppMode::Markdown { Pane::Primary } else { leader_pane(state) };
            scroll_to_markdown_anchor(editor, pane, &heading)
        }
        None => iced::Task::none(),
    };
    iced::Task::batch([rescan, scroll])
}

/// `Message::OpenMarkdownLink` for a `devscribe-tag:` URL: shows the notes
/// sidebar filtered to the tag.
pub fn open_tag(state: &mut State, url: &str) -> iced::Task<Message> {
    let tag = decode_url_part(url.strip_prefix(TAG_SCHEME).unwrap_or(url));
    if state.app_mode != AppMode::Markdown {
        return iced::Task::none();
    }
    state.notes_filter = format!("#{tag}");
    state.notes_hits.clear();
    if !state.notes_sidebar_open {
        return toggle_notes_sidebar(state);
    }
    iced::Task::none()
}

#[cfg(test)]
#[path = "../tests/notes_index.rs"]
mod tests;
