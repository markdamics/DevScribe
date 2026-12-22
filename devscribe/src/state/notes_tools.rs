//! Notes-window tools that act on notes rather than index them: task
//! checkboxes in the preview, daily notes and templates, image paste/drop
//! into `assets/`, HTML/PDF export, focus mode, renaming a note (with its
//! links), and the optional AI helpers.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

/// Where daily notes and templates live, inside the notes folder.
pub const DAILY_FOLDER: &str = "Daily";
pub const TEMPLATES_FOLDER: &str = "Templates";
/// Where pasted/dropped files go, next to the note that links them.
pub const ASSETS_FOLDER: &str = "assets";

/// The Notes toolbar's dropdown menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesMenu {
    Templates,
    Export,
    Ai,
}

// ---------------------------------------------------------------------
// Task checkboxes
// ---------------------------------------------------------------------

/// The byte offset of every task-list marker (`[ ]`, `[x]`) in `source`, in
/// document order — the order iced's renderer meets the checkboxes in.
pub fn markdown_task_offsets(source: &str) -> Vec<usize> {
    use pulldown_cmark::{Event, Options, Parser};
    Parser::new_ext(source, Options::all())
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::TaskListMarker(_) => source[range.clone()].find('[').map(|i| range.start + i),
            _ => None,
        })
        .collect()
}

/// `Message::MdToggleTask`: flips the preview's `index`th checkbox in the
/// source, as one undoable edit.
pub fn toggle_task(state: &mut State, pane: Pane, index: usize) -> iced::Task<Message> {
    let Some(path) = pane_file_path(state, pane) else { return iced::Task::none() };
    let Some(editor) = find_editor_mut(state, &path) else { return iced::Task::none() };
    let Some(&offset) = editor.markdown_tasks.get(index) else { return iced::Task::none() };
    let text = editor.document.text();
    if offset + 3 > text.len_bytes() {
        return iced::Task::none();
    }
    let mark = text.byte(offset + 1);
    let replacement = if mark == b' ' { "x" } else { " " };
    let cursor = editor.cursor;
    editor.replace_byte_ranges(&[(offset + 1..offset + 2, replacement.to_string())]);
    editor.cursor = cursor;
    editor.clamp_cursor();
    editor.reparse_now();
    mark_edited(state, &path);
    iced::Task::none()
}

// ---------------------------------------------------------------------
// Dates, daily notes, templates
// ---------------------------------------------------------------------

/// Now, in the local time zone.
fn now() -> jiff::Zoned {
    jiff::Zoned::now()
}

/// Fills a template's placeholders: `{{title}}`, `{{date}}` (2026-12-21),
/// `{{time}}` (14:05), `{{datetime}}`, `{{weekday}}` (Monday), and
/// `{{date:FORMAT}}` with a strftime format. Returns the text and where
/// `{{cursor}}` was (a byte offset), if anywhere.
pub fn expand_template(template: &str, title: &str, at: &jiff::Zoned) -> (String, Option<usize>) {
    let mut out = String::with_capacity(template.len());
    let mut cursor = None;
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = after[..end].trim();
        let value = match name {
            "title" => Some(title.to_string()),
            "date" => Some(at.strftime("%Y-%m-%d").to_string()),
            "time" => Some(at.strftime("%H:%M").to_string()),
            "datetime" => Some(at.strftime("%Y-%m-%d %H:%M").to_string()),
            "weekday" => Some(at.strftime("%A").to_string()),
            "cursor" => {
                cursor = Some(out.len());
                Some(String::new())
            }
            other => other.strip_prefix("date:").map(|fmt| at.strftime(fmt.trim()).to_string()),
        };
        match value {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[start..start + 2 + end + 2]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    (out, cursor)
}

/// The Markdown files in the notes folder's `Templates/`, by name.
pub fn list_templates(state: &State) -> Vec<PathBuf> {
    let Some(dir) = state.notes_folder.as_ref().map(|r| r.join(TEMPLATES_FOLDER)) else { return Vec::new() };
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|read| read.flatten().map(|e| e.path()).filter(|p| is_markdown_path(p) && p.is_file()).collect())
        .unwrap_or_default();
    out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    out
}

/// The notes folder, or a toast asking for one.
fn require_notes_folder(state: &mut State, what: &str) -> Option<PathBuf> {
    match state.notes_folder.clone().filter(|d| d.is_dir()) {
        Some(dir) => Some(dir),
        None => {
            push_toast(state, ToastKind::Warning, format!("Choose a notes folder first ({what} live in it)"));
            None
        }
    }
}

/// Creates `path` with `content` (if it doesn't exist yet), opens it, and
/// puts the caret at `cursor` (or the end). Switches Preview to Edit, since
/// a fresh note is for writing.
fn create_and_open(state: &mut State, path: &Path, content: &str, cursor: Option<usize>) -> iced::Task<Message> {
    let fresh = !path.exists();
    if fresh {
        if let Some(parent) = path.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            push_toast(state, ToastKind::Error, format!("Couldn't create {}: {err}", parent.display()));
            return iced::Task::none();
        }
        if let Err(err) = std::fs::write(path, content) {
            push_toast(state, ToastKind::Error, format!("Couldn't create {}: {err}", path.display()));
            return iced::Task::none();
        }
    }
    open_notes(state, vec![path.to_path_buf()]);
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if fresh {
        if state.md_layout == MdLayout::Preview {
            set_md_layout(state, MdLayout::Edit);
        }
        if let Some(editor) = find_editor_mut(state, &path) {
            let at = cursor.unwrap_or(content.len()).min(content.len());
            let chars = content[..at].chars().count();
            editor.cursor = editor.document.line_col(chars.min(editor.document.text().len_chars())).into();
        }
        request_pane_focus(state, Pane::Primary);
    }
    persist_session(state);
    iced::Task::batch([rescan_notes_folder(state), scroll_cursor_into_view(state, Pane::Primary)])
}

/// `Message::NotesDaily` (Ctrl+Shift+D): opens today's note,
/// `Daily/YYYY-MM-DD.md`, creating it from `Templates/Daily.md` (or a
/// heading with the date) the first time.
pub fn open_daily_note(state: &mut State) -> iced::Task<Message> {
    let Some(root) = require_notes_folder(state, "daily notes") else { return iced::Task::none() };
    let at = now();
    let title = at.strftime("%Y-%m-%d").to_string();
    let path = root.join(DAILY_FOLDER).join(format!("{title}.md"));
    let template = list_templates(state)
        .into_iter()
        .find(|t| t.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("daily")))
        .and_then(|t| std::fs::read_to_string(t).ok())
        .unwrap_or_else(|| "# {{date}} {{weekday}}\n\n{{cursor}}\n".to_string());
    let (content, cursor) = expand_template(&template, &title, &at);
    create_and_open(state, &path, &content, cursor)
}

/// `Message::NotesNewFromTemplate`: a new note in the notes folder, filled
/// from `template`.
pub fn new_note_from_template(state: &mut State, template: &Path) -> iced::Task<Message> {
    state.notes_menu = None;
    let Some(root) = require_notes_folder(state, "templates") else { return iced::Task::none() };
    let text = match std::fs::read_to_string(template) {
        Ok(text) => text,
        Err(err) => {
            push_toast(state, ToastKind::Error, format!("Couldn't read {}: {err}", template.display()));
            return iced::Task::none();
        }
    };
    let path = unique_note_path(&root);
    let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let (content, cursor) = expand_template(&text, &title, &now());
    create_and_open(state, &path, &content, cursor)
}

/// `Message::NotesOpenTemplatesFolder`: makes `Templates/` (with a sample
/// template the first time) and opens it in the sidebar.
pub fn open_templates_folder(state: &mut State) -> iced::Task<Message> {
    state.notes_menu = None;
    let Some(root) = require_notes_folder(state, "templates") else { return iced::Task::none() };
    let dir = root.join(TEMPLATES_FOLDER);
    let sample = dir.join("Meeting.md");
    if !dir.exists() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            &sample,
            "# {{title}}\n\n**Date:** {{date}} {{time}}\n\n## Attendees\n\n- \n\n## Notes\n\n{{cursor}}\n\n## Action items\n\n- [ ] \n",
        );
    }
    if sample.is_file() {
        open_notes(state, vec![sample]);
    }
    state.notes_collapsed.remove(&dir);
    if !state.notes_sidebar_open {
        return toggle_notes_sidebar(state);
    }
    rescan_notes_folder(state)
}

// ---------------------------------------------------------------------
// Pasting and dropping files into a note
// ---------------------------------------------------------------------

/// What `read_clipboard_attachment` found on the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardAttachment {
    /// Image data, with the file extension for its type.
    Image(Vec<u8>, &'static str),
    /// Files copied in a file manager (`text/uri-list`).
    Files(Vec<PathBuf>),
}

const IMAGE_TYPES: [(&str, &str); 6] = [
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
    ("image/svg+xml", "svg"),
    ("image/bmp", "bmp"),
];

pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp"))
}

/// Runs `program` and returns its stdout, or `None` if it isn't installed,
/// fails, or takes longer than `timeout`.
fn run_capture(program: &str, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().ok()?;
                return status.success().then_some(out);
            }
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Paths from a `text/uri-list` (`file://` URIs, `#` comments skipped).
pub fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        .map(|rest| {
            // `file://host/path` — only the local host is meaningful.
            let path = if rest.starts_with('/') { rest } else { rest.find('/').map_or(rest, |i| &rest[i..]) };
            PathBuf::from(percent_decode_path(path))
        })
        .collect()
}

fn percent_decode_path(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Looks for an image (or copied files) on the system clipboard through
/// `wl-paste` (Wayland) or `xclip` (X11) — iced's own clipboard only
/// carries text. `None` when there's neither, or no tool to ask. Blocking:
/// run it off the UI thread.
pub fn read_clipboard_attachment() -> Option<ClipboardAttachment> {
    let timeout = Duration::from_millis(1500);
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let (types, fetch): (Vec<String>, Box<dyn Fn(&str) -> Option<Vec<u8>>>) = if wayland {
        let types = run_capture("wl-paste", &["--list-types"], timeout)?;
        (
            String::from_utf8_lossy(&types).lines().map(str::to_string).collect(),
            Box::new(move |mime: &str| run_capture("wl-paste", &["--no-newline", "--type", mime], timeout)),
        )
    } else {
        let types = run_capture("xclip", &["-selection", "clipboard", "-t", "TARGETS", "-o"], timeout)?;
        (
            String::from_utf8_lossy(&types).lines().map(str::to_string).collect(),
            Box::new(move |mime: &str| run_capture("xclip", &["-selection", "clipboard", "-t", mime, "-o"], timeout)),
        )
    };
    let has = |mime: &str| types.iter().any(|t| t.trim() == mime);
    if has("text/uri-list") {
        let files: Vec<PathBuf> = fetch("text/uri-list")
            .map(|b| parse_uri_list(&String::from_utf8_lossy(&b)))
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.is_file())
            .collect();
        if !files.is_empty() {
            return Some(ClipboardAttachment::Files(files));
        }
    }
    // Plain text wins when there's any: an app that offers both (a browser
    // copying an image *and* its URL) meant the text more often than not.
    if has("text/plain") || has("UTF8_STRING") || has("text/plain;charset=utf-8") {
        return None;
    }
    IMAGE_TYPES.iter().find(|(mime, _)| has(mime)).and_then(|(mime, ext)| {
        let bytes = fetch(mime).filter(|b| !b.is_empty())?;
        Some(ClipboardAttachment::Image(bytes, ext))
    })
}

/// A safe file name from a note's stem: spaces to `-`, nothing that needs
/// escaping in a link.
fn slug_for_file(stem: &str) -> String {
    let slug: String = stem
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "note".into() } else { slug }
}

/// `name` in `dir`, or `name 2`, `name 3`, ... — whichever is free.
pub fn unique_file_in(dir: &Path, name: &str) -> PathBuf {
    let path = Path::new(name);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.to_string());
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..)
        .map(|n| dir.join(if n == 1 { format!("{stem}{ext}") } else { format!("{stem}-{n}{ext}") }))
        .find(|p| !p.exists())
        .expect("an unbounded range always finds a free name")
}

/// The Markdown that links `rel` (a path relative to the note): an image
/// embed for images, a plain link otherwise. Angle brackets keep spaces
/// working.
pub fn attachment_markdown(rel: &str, name: &str) -> String {
    let dest = if rel.contains([' ', '(', ')']) { format!("<{rel}>") } else { rel.to_string() };
    let label: String = Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if is_image_path(Path::new(rel)) { format!("![{label}]({dest})") } else { format!("[{name}]({dest})") }
}

/// The active note's own folder, or a toast saying it needs saving first.
fn note_dir_for_attachments(state: &mut State, pane: Pane) -> Option<(PathBuf, PathBuf)> {
    let path = pane_file_path(state, pane)?;
    let on_disk = find_editor(state, &path).and_then(|e| e.document.path().map(Path::to_path_buf));
    match on_disk.as_ref().and_then(|p| p.parent()) {
        Some(dir) => Some((path, dir.to_path_buf())),
        None => {
            push_toast(state, ToastKind::Warning, "Save the note first, so its attachments have a folder to go in");
            None
        }
    }
}

/// Inserts `snippets` at the caret, each on a line of its own.
fn insert_blocks(state: &mut State, pane: Pane, path: &Path, snippets: &[String]) -> iced::Task<Message> {
    if snippets.is_empty() {
        return iced::Task::none();
    }
    let Some(editor) = find_editor_mut(state, path) else { return iced::Task::none() };
    let mut text = snippets.join("\n");
    if editor.cursor.col > 0 {
        text.insert(0, '\n');
    }
    if editor.cursor.col < editor.document.line_len_chars(editor.cursor.line) || editor.cursor.line + 1 >= editor.document.line_count() {
        text.push('\n');
    }
    editor.close_completions();
    editor.insert_text(&text);
    mark_edited(state, path);
    scroll_cursor_into_view(state, pane)
}

/// Saves pasted image bytes as `assets/<note>-<timestamp>.<ext>` next to
/// the note and embeds it at the caret.
pub fn paste_image(state: &mut State, pane: Pane, bytes: &[u8], ext: &str) -> iced::Task<Message> {
    let Some((path, dir)) = note_dir_for_attachments(state, pane) else { return iced::Task::none() };
    let assets = dir.join(ASSETS_FOLDER);
    let stem = slug_for_file(&path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    let name = format!("{stem}-{}.{ext}", now().strftime("%Y%m%d-%H%M%S"));
    let target = unique_file_in(&assets, &name);
    if let Err(err) = std::fs::create_dir_all(&assets).and_then(|()| std::fs::write(&target, bytes)) {
        push_toast(state, ToastKind::Error, format!("Couldn't save the image: {err}"));
        return iced::Task::none();
    }
    let file_name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    push_flash(state, format!("IMAGE SAVED // {ASSETS_FOLDER}/{}", file_name.to_uppercase()));
    insert_blocks(state, pane, &path, &[attachment_markdown(&format!("{ASSETS_FOLDER}/{file_name}"), &file_name)])
}

/// Copies `files` into the note's `assets/` folder (files already inside
/// the note's folder are linked where they are) and links each at the
/// caret.
pub fn attach_files(state: &mut State, pane: Pane, files: &[PathBuf]) -> iced::Task<Message> {
    let Some((path, dir)) = note_dir_for_attachments(state, pane) else { return iced::Task::none() };
    let assets = dir.join(ASSETS_FOLDER);
    let mut snippets = Vec::new();
    for file in files {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let canonical = file.canonicalize().unwrap_or_else(|_| file.clone());
        let rel = if let Ok(inside) = canonical.strip_prefix(dir.canonicalize().unwrap_or_else(|_| dir.clone())) {
            inside.to_string_lossy().replace('\\', "/")
        } else {
            let target = unique_file_in(&assets, &name);
            if let Err(err) = std::fs::create_dir_all(&assets).and_then(|()| std::fs::copy(file, &target).map(|_| ())) {
                push_toast(state, ToastKind::Error, format!("Couldn't copy {name}: {err}"));
                continue;
            }
            format!("{ASSETS_FOLDER}/{}", target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        };
        snippets.push(attachment_markdown(&rel, &name));
    }
    if !snippets.is_empty() {
        push_flash(state, format!("ATTACHED // {} FILE{}", snippets.len(), if snippets.len() == 1 { "" } else { "S" }));
    }
    insert_blocks(state, pane, &path, &snippets)
}

/// `Message::FileDropped` in the Notes window: a Markdown file opens as a
/// note; anything else is attached to the active one.
pub fn drop_file(state: &mut State, path: PathBuf) -> iced::Task<Message> {
    if state.app_mode != AppMode::Markdown {
        return iced::Task::none();
    }
    if is_markdown_path(&path) {
        open_notes(state, vec![path]);
        persist_session(state);
        return iced::Task::none();
    }
    if !path.is_file() {
        return iced::Task::none();
    }
    attach_files(state, Pane::Primary, &[path])
}

// ---------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Html,
    Pdf,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Html => "html",
            ExportFormat::Pdf => "pdf",
        }
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn image_mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// Local images bigger than this stay linked rather than embedded.
const EMBED_LIMIT: u64 = 20 * 1024 * 1024;

const EXPORT_CSS: &str = r#"
:root { color-scheme: light dark; --fg: #1f2328; --muted: #59636e; --bg: #ffffff; --line: #d1d9e0; --code: #f6f8fa; --accent: #0969da; }
@media (prefers-color-scheme: dark) { :root { --fg: #e6edf3; --muted: #9198a1; --bg: #0d1117; --line: #3d444d; --code: #151b23; --accent: #4493f8; } }
@media print { :root { --fg: #1f2328; --muted: #59636e; --bg: #ffffff; --line: #d1d9e0; --code: #f6f8fa; --accent: #0969da; } }
html { background: var(--bg); color: var(--fg); }
body { font: 16px/1.5 -apple-system, "Segoe UI", "Noto Sans", Helvetica, Arial, sans-serif; max-width: 880px; margin: 0 auto; padding: 32px; }
h1, h2, h3, h4, h5, h6 { font-weight: 600; line-height: 1.25; margin: 24px 0 16px; }
h1 { font-size: 2em; border-bottom: 1px solid var(--line); padding-bottom: .3em; }
h2 { font-size: 1.5em; border-bottom: 1px solid var(--line); padding-bottom: .3em; }
h6 { color: var(--muted); }
p, ul, ol, blockquote, pre, table { margin: 0 0 16px; }
a { color: var(--accent); text-decoration: none; } a:hover { text-decoration: underline; }
code { font: 85% ui-monospace, "JetBrains Mono", Menlo, Consolas, monospace; background: var(--code); padding: .2em .4em; border-radius: 6px; }
pre { background: var(--code); padding: 16px; border-radius: 6px; overflow: auto; white-space: pre-wrap; }
pre code { background: none; padding: 0; font-size: 85%; }
blockquote { color: var(--muted); border-left: .25em solid var(--line); padding: 0 1em; margin-left: 0; }
table { border-collapse: collapse; } th, td { border: 1px solid var(--line); padding: 6px 13px; } th { font-weight: 600; }
img { max-width: 100%; }
hr { border: 0; height: .25em; background: var(--line); margin: 24px 0; }
li.task { list-style: none; } li.task input { margin: 0 .4em 0 -1.4em; }
ul:has(> li > input[type=checkbox]) { padding-left: 1.4em; }
.tag { color: var(--accent); background: color-mix(in srgb, var(--accent) 12%, transparent); border-radius: 999px; padding: 0 .45em; font-size: .9em; }
"#;

/// A standalone HTML page for the note `source` (titled `title`): GitHub-ish
/// styling with a dark variant, local images embedded as data URIs so the
/// file works anywhere, wikilinks pointing at the linked notes' files and
/// tags as chips.
pub fn export_html(source: &str, title: &str, note_dir: Option<&Path>, root: Option<&Path>, notes: &[PathBuf]) -> String {
    use base64::Engine as _;
    use pulldown_cmark::{CowStr, Event, Options, Parser, Tag};
    // Wikilinks become ordinary links (or plain text when unresolved) and
    // tags inline HTML, before Markdown sees them.
    let protected = protected_ranges(source);
    let links = find_wikilinks(source);
    let mut edits: Vec<(Range<usize>, String)> = links
        .iter()
        .map(|link| {
            let label = wikilink_label(link);
            let text = match resolve_note_target(&link.target, note_dir, root, notes) {
                Some(path) => {
                    let rel = note_dir.map(|d| relative_path(d, &path)).unwrap_or_else(|| path.to_string_lossy().into_owned());
                    let anchor = link.heading.as_deref().map(|h| format!("#{}", h.to_lowercase().split_whitespace().collect::<Vec<_>>().join("-"))).unwrap_or_default();
                    format!("<a href=\"{}{}\">{}</a>", html_escape(&rel.replace(' ', "%20")), html_escape(&anchor), html_escape(&label))
                }
                None => html_escape(&label),
            };
            (link.range.clone(), text)
        })
        .collect();
    let _ = &protected;
    for (range, _) in find_tags(source) {
        edits.push((range.clone(), format!("<span class=\"tag\">{}</span>", html_escape(&source[range]))));
    }
    edits.sort_by_key(|(r, _)| r.start);
    let prepared = apply_edits(source, &edits);
    // Front matter isn't content.
    let body_source = &prepared[front_matter_end(&prepared)..];

    let embed = |url: &str| -> Option<String> {
        let dir = note_dir?;
        let path = resolve_local_markdown_path(dir, &url.replace("%20", " "))?;
        if std::fs::metadata(&path).ok()?.len() > EMBED_LIMIT {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        Some(format!("data:{};base64,{}", image_mime(&path), base64::engine::general_purpose::STANDARD.encode(bytes)))
    };
    let events = Parser::new_ext(body_source, Options::all() - Options::ENABLE_SMART_PUNCTUATION).map(|event| match event {
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            let dest_url = embed(&dest_url).map(CowStr::from).unwrap_or(dest_url);
            Event::Start(Tag::Image { link_type, dest_url, title, id })
        }
        other => other,
    });
    let events = with_mermaid_diagrams(events).into_iter();
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, events);
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta name=\"generator\" content=\"DevScribe {}\">\n<title>{}</title>\n<style>{EXPORT_CSS}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        env!("CARGO_PKG_VERSION"),
        html_escape(title),
    )
}

/// Swaps each ```` ```mermaid ```` fence in `events` for its rendered
/// diagram (`mermaid::export_img`). A fence that doesn't render stays a
/// code block.
fn with_mermaid_diagrams<'e>(events: impl Iterator<Item = pulldown_cmark::Event<'e>>) -> Vec<pulldown_cmark::Event<'e>> {
    use pulldown_cmark::{CodeBlockKind, CowStr, Event, Tag, TagEnd};
    let mut out = Vec::new();
    let mut fence: Option<Vec<Event<'e>>> = None;
    for event in events {
        match (&mut fence, event) {
            (None, Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))) if crate::mermaid::is_mermaid_fence(Some(&info)) => {
                fence = Some(vec![Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))]);
            }
            (Some(held), Event::End(TagEnd::CodeBlock)) => {
                let code: String = held.iter().filter_map(|e| if let Event::Text(t) = e { Some(t.as_ref()) } else { None }).collect();
                match crate::mermaid::export_img(&code) {
                    Some(img) => out.push(Event::Html(CowStr::from(img))),
                    None => {
                        out.append(held);
                        out.push(Event::End(TagEnd::CodeBlock));
                    }
                }
                fence = None;
            }
            (Some(held), event) => held.push(event),
            (None, event) => out.push(event),
        }
    }
    if let Some(held) = fence {
        out.extend(held);
    }
    out
}

/// Browsers that can print a page to PDF headlessly, best first.
const PDF_BROWSERS: [&str; 7] =
    ["chromium", "chromium-browser", "google-chrome-stable", "google-chrome", "brave-browser", "microsoft-edge", "vivaldi"];

fn find_program(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

/// Prints `html` to `out` as a PDF with a headless Chromium-family browser,
/// or `wkhtmltopdf`/`weasyprint`. Blocking: run off the UI thread.
pub fn export_pdf(html: &str, out: &Path) -> Result<(), String> {
    let dir = out.parent().ok_or("no folder to export to")?;
    // Next to the output rather than in /tmp: a sandboxed (snap/flatpak)
    // browser often can't read /tmp.
    let page = dir.join(format!(".devscribe-export-{}.html", std::process::id()));
    std::fs::write(&page, html).map_err(|e| format!("couldn't write {}: {e}", page.display()))?;
    let _ = std::fs::remove_file(out);
    let result = (|| {
        let timeout = Duration::from_secs(90);
        if let Some(browser) = PDF_BROWSERS.iter().find_map(|b| find_program(b)) {
            let url = format!("file://{}", page.display());
            let target = format!("--print-to-pdf={}", out.display());
            let args = ["--headless", "--disable-gpu", "--no-pdf-header-footer", "--no-first-run", target.as_str(), url.as_str()];
            run_capture(&browser.to_string_lossy(), &args, timeout);
        } else if let Some(tool) = find_program("wkhtmltopdf") {
            let (page_s, out_s) = (page.to_string_lossy(), out.to_string_lossy());
            run_capture(&tool.to_string_lossy(), &["--quiet", "--enable-local-file-access", &page_s, &out_s], timeout);
        } else if let Some(tool) = find_program("weasyprint") {
            let (page_s, out_s) = (page.to_string_lossy(), out.to_string_lossy());
            run_capture(&tool.to_string_lossy(), &[&page_s, &out_s], timeout);
        } else {
            return Err("PDF export needs Chromium, Google Chrome, wkhtmltopdf or WeasyPrint installed".to_string());
        }
        if std::fs::metadata(out).is_ok_and(|m| m.len() > 0) { Ok(()) } else { Err("the PDF printer produced no file".to_string()) }
    })();
    let _ = std::fs::remove_file(&page);
    result
}

/// `Message::NotesExport`: asks where to save the active note as `format`.
pub fn begin_export(state: &mut State, format: ExportFormat) -> iced::Task<Message> {
    state.notes_menu = None;
    let Some(path) = active_file_path(state) else { return iced::Task::none() };
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "note".into());
    let dir = notes_dialog_dir(state).unwrap_or_default();
    let name = format!("{stem}.{}", format.extension());
    iced::Task::perform(save_file_dialog(dir, name), move |out| Message::NotesExportTo(format, out))
}

/// `Message::NotesExportTo`: renders and writes the export in the
/// background.
pub fn run_export(state: &mut State, format: ExportFormat, out: PathBuf) -> iced::Task<Message> {
    let Some(path) = active_file_path(state) else { return iced::Task::none() };
    let Some(editor) = find_editor(state, &path) else { return iced::Task::none() };
    let source = editor.document.text().to_string();
    let note_dir = editor.document.path().and_then(Path::parent).map(Path::to_path_buf);
    let title = editor
        .markdown_headings
        .first()
        .map(|h| h.text.clone())
        .unwrap_or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    let root = state.notes_folder.clone();
    let notes = known_notes(state);
    push_flash(state, format!("EXPORTING // {}", format.extension().to_uppercase()));
    iced::Task::perform(
        async move {
            let html = export_html(&source, &title, note_dir.as_deref(), root.as_deref(), &notes);
            let result = match format {
                ExportFormat::Html => std::fs::write(&out, html).map_err(|e| e.to_string()),
                ExportFormat::Pdf => export_pdf(&html, &out),
            };
            result.map(|()| out)
        },
        Message::NotesExportDone,
    )
}

// ---------------------------------------------------------------------
// Renaming a note, with its links
// ---------------------------------------------------------------------

/// `Message::NotesBeginRename`: shows the rename box for `path` (the active
/// note when `None`).
pub fn begin_note_rename(state: &mut State, path: Option<PathBuf>) -> iced::Task<Message> {
    let path = path.or_else(|| active_file_path(state).filter(|p| find_editor(state, p).is_some_and(|e| e.document.path().is_some())));
    let Some(path) = path.filter(|p| p.is_file()) else {
        push_toast(state, ToastKind::Warning, "Only a saved note can be renamed");
        return iced::Task::none();
    };
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    state.notes_rename = Some(NotesRename { path, name });
    iced::widget::operation::focus(notes_rename_id())
}

pub fn notes_rename_id() -> iced::widget::Id {
    iced::widget::Id::new("notes-rename")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesRename {
    pub path: PathBuf,
    /// The new name being typed, without `.md`.
    pub name: String,
}

/// `Message::NotesCommitRename`: renames the note on disk, retargets its
/// tab, and rewrites every link to it in the other notes — open buffers as
/// edits (saved straight away when they had no other changes), closed files
/// on disk.
pub fn commit_note_rename(state: &mut State) -> iced::Task<Message> {
    let Some(NotesRename { path: old, name }) = state.notes_rename.take() else { return iced::Task::none() };
    let name = name.trim().trim_end_matches(".md");
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
        push_toast(state, ToastKind::Warning, "Enter a name without slashes");
        return iced::Task::none();
    }
    let ext = old.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "md".into());
    let new = old.with_file_name(format!("{name}.{ext}"));
    if new == old {
        return iced::Task::none();
    }
    if new.exists() && !new.to_string_lossy().eq_ignore_ascii_case(&old.to_string_lossy()) {
        push_toast(state, ToastKind::Warning, format!("{} already exists", new.display()));
        return iced::Task::none();
    }
    let notes_before = known_notes(state);
    if let Err(err) = std::fs::rename(&old, &new) {
        push_toast(state, ToastKind::Error, format!("Couldn't rename: {err}"));
        return iced::Task::none();
    }
    rename_open_tab(state, &old, &new);
    let changed = update_links_after_rename(state, &old, &new, &notes_before);
    push_flash(state, format!("RENAMED // {}", name.to_uppercase()));
    if changed > 0 {
        push_toast(state, ToastKind::Success, format!("Updated links in {changed} note{}", if changed == 1 { "" } else { "s" }));
    }
    persist_session(state);
    iced::Task::batch([rescan_notes_folder(state), reindex_notes(state)])
}

/// Rewrites links to `old` so they point at `new`, in every known note.
/// Returns how many notes changed.
pub fn update_links_after_rename(state: &mut State, old: &Path, new: &Path, notes_before: &[PathBuf]) -> usize {
    let root = state.notes_folder.clone();
    let mut changed = 0;
    let candidates: Vec<PathBuf> = notes_before.iter().map(|p| if p == old { new.to_path_buf() } else { p.clone() }).collect();
    for note in candidates {
        let open = find_editor(state, &note).map(|e| (e.document.text().to_string(), e.document.is_dirty()));
        let (source, was_dirty) = match open {
            Some((text, dirty)) => (text, Some(dirty)),
            None => match std::fs::read_to_string(&note) {
                Ok(text) => (text, None),
                Err(_) => continue,
            },
        };
        let edits = rename_link_edits(&source, &note, old, new, root.as_deref(), notes_before);
        if edits.is_empty() {
            continue;
        }
        changed += 1;
        match was_dirty {
            Some(dirty) => {
                let Some(editor) = find_editor_mut(state, &note) else { continue };
                let cursor = editor.cursor;
                editor.replace_byte_ranges(&edits);
                editor.cursor = cursor;
                editor.clamp_cursor();
                if !dirty && let Err(err) = editor.save() {
                    push_toast(state, ToastKind::Error, format!("Couldn't save {}: {err}", note.display()));
                }
                mark_edited(state, &note);
            }
            None => {
                if let Err(err) = std::fs::write(&note, apply_edits(&source, &edits)) {
                    push_toast(state, ToastKind::Error, format!("Couldn't update {}: {err}", note.display()));
                }
            }
        }
    }
    changed
}

// ---------------------------------------------------------------------
// Focus mode
// ---------------------------------------------------------------------

/// `Message::NotesToggleFocus` (F11): hides every bit of chrome around the
/// note.
pub fn toggle_focus_mode(state: &mut State) -> iced::Task<Message> {
    if state.app_mode != AppMode::Markdown {
        return iced::Task::none();
    }
    state.notes_focus = !state.notes_focus;
    state.notes_menu = None;
    let mode = if state.notes_focus { iced::window::Mode::Fullscreen } else { iced::window::Mode::Windowed };
    let window = state.main_window_id.map(|id| iced::window::set_mode(id, mode)).unwrap_or_else(iced::Task::none);
    if state.notes_focus && state.md_layout != MdLayout::Preview {
        request_pane_focus(state, Pane::Primary);
    }
    window
}

// ---------------------------------------------------------------------
// AI (optional, off by default)
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesAiAction {
    Summarize,
    Rewrite,
    Ask,
}

impl NotesAiAction {
    pub fn label(self) -> &'static str {
        match self {
            NotesAiAction::Summarize => "Summarize note",
            NotesAiAction::Rewrite => "Rewrite selection",
            NotesAiAction::Ask => "Ask about your notes",
        }
    }
}

/// The AI panel's state.
#[derive(Debug, Clone, Default)]
pub struct NotesAi {
    pub action: Option<NotesAiAction>,
    pub question: String,
    pub busy: bool,
    pub output: Option<Result<String, String>>,
    /// The note (and, for Rewrite, the char range) the answer is for.
    pub path: Option<PathBuf>,
    pub selection: Option<(usize, usize)>,
    /// Bumped per request, so a late answer to an abandoned one is dropped.
    pub generation: u64,
}

pub fn notes_ai_question_id() -> iced::widget::Id {
    iced::widget::Id::new("notes-ai-question")
}

/// The most text sent along as context, in chars.
const AI_CONTEXT_LIMIT: usize = 60_000;

fn ai_system_prompt(action: NotesAiAction) -> &'static str {
    match action {
        NotesAiAction::Summarize => {
            "You summarize a Markdown note for its author. Reply in Markdown only: a one-sentence gist, then 3-7 short bullet points with the key points, decisions and open tasks. Use the note's own language. No preamble."
        }
        NotesAiAction::Rewrite => {
            "You rewrite a passage from a Markdown note for clarity, flow and correct grammar. Keep its meaning, tone, language and all Markdown formatting, links and [[wikilinks]]. Reply with the rewritten passage only, no preamble or quotes."
        }
        NotesAiAction::Ask => {
            "You answer questions about the user's personal Markdown notes, which are given below the question, each starting with '=== NOTE: <name> ==='. Answer from the notes only and say so plainly when they don't contain the answer. Refer to notes as [[Note name]]. Reply in concise Markdown."
        }
    }
}

/// Runs the Claude Code CLI once, with no tools and nothing saved, on
/// `prompt`. Blocking: run off the UI thread.
pub fn run_claude_once(system: &str, prompt: &str) -> Result<String, String> {
    run_claude_once_untrimmed(system, prompt).map(|out| out.trim().to_string())
}

/// `run_claude_once`, but with the answer's whitespace left alone — code
/// keeps its first line's indentation.
pub fn run_claude_once_untrimmed(system: &str, prompt: &str) -> Result<String, String> {
    use std::io::{Read, Write};
    let mut child = std::process::Command::new("claude")
        .args(["-p", "--output-format", "text", "--tools", "", "--no-session-persistence", "--system-prompt", system])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "AI needs the Claude Code CLI (`claude`) on your PATH".to_string()
            } else {
                format!("couldn't start claude: {e}")
            }
        })?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let prompt = prompt.to_string();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(prompt.as_bytes());
    });
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let mut stderr = child.stderr.take().ok_or("no stderr")?;
    let out_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(240);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the AI took too long to answer".into());
            }
        }
    };
    let _ = writer.join();
    let out = out_reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    if status.success() && !out.trim().is_empty() {
        Ok(out)
    } else {
        let detail = if err.trim().is_empty() { out.trim().to_string() } else { err.trim().to_string() };
        Err(if detail.is_empty() { format!("claude exited with {status}") } else { detail.chars().take(400).collect() })
    }
}

/// `Message::NotesAiStart`: opens the AI panel for `action`. Summarize and
/// Rewrite run straight away; Ask waits for a question.
pub fn start_ai(state: &mut State, action: NotesAiAction) -> iced::Task<Message> {
    state.notes_menu = None;
    if !state.notes_ai_enabled {
        return iced::Task::none();
    }
    let Some(path) = active_file_path(state) else { return iced::Task::none() };
    let selection = find_editor(state, &path).and_then(EditorState::selection).filter(|(a, b)| a < b);
    if action == NotesAiAction::Rewrite && selection.is_none() {
        push_toast(state, ToastKind::Warning, "Select the text to rewrite first (in Edit or Split)");
        return iced::Task::none();
    }
    let ai = &mut state.notes_ai;
    ai.action = Some(action);
    ai.path = Some(path);
    ai.selection = selection;
    ai.output = None;
    ai.busy = false;
    if action == NotesAiAction::Ask {
        return iced::widget::operation::focus(notes_ai_question_id());
    }
    run_ai(state)
}

/// Sends the AI panel's current request.
pub fn run_ai(state: &mut State) -> iced::Task<Message> {
    let Some(action) = state.notes_ai.action else { return iced::Task::none() };
    let Some(path) = state.notes_ai.path.clone() else { return iced::Task::none() };
    let Some(editor) = find_editor(state, &path) else { return iced::Task::none() };
    let text = editor.document.text().to_string();
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let prompt = match action {
        NotesAiAction::Summarize => text.chars().take(AI_CONTEXT_LIMIT).collect(),
        NotesAiAction::Rewrite => {
            let Some((a, b)) = state.notes_ai.selection else { return iced::Task::none() };
            let rope = editor.document.text();
            if b > rope.len_chars() {
                return iced::Task::none();
            }
            rope.slice(a..b).to_string()
        }
        NotesAiAction::Ask => {
            let question = state.notes_ai.question.trim().to_string();
            if question.is_empty() {
                return iced::Task::none();
            }
            ask_prompt(state, &question, &path, &name, &text)
        }
    };
    let ai = &mut state.notes_ai;
    ai.generation += 1;
    ai.busy = true;
    ai.output = None;
    let generation = ai.generation;
    let system = ai_system_prompt(action);
    iced::Task::perform(async move { run_claude_once(system, &prompt) }, move |result| Message::NotesAiResult(generation, result))
}

/// The Ask prompt: the question, the active note, then the notes that best
/// match the question's words, up to `AI_CONTEXT_LIMIT`.
fn ask_prompt(state: &State, question: &str, active: &Path, name: &str, text: &str) -> String {
    let mut prompt = format!("Question: {question}\n\n=== NOTE: {name} (open now) ===\n{text}\n");
    let words: Vec<String> = question
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 3)
        .map(str::to_lowercase)
        .collect();
    let mut scored: Vec<(usize, PathBuf)> = Vec::new();
    for note in known_notes(state) {
        if note == active {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(&note) else { continue };
        let lower = body.to_lowercase();
        let score: usize = words.iter().map(|w| lower.matches(w.as_str()).count()).sum();
        if score > 0 {
            scored.push((score, note));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (_, note) in scored.into_iter().take(12) {
        if prompt.len() > AI_CONTEXT_LIMIT {
            break;
        }
        let Ok(body) = std::fs::read_to_string(&note) else { continue };
        let note_name = note.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let room = AI_CONTEXT_LIMIT.saturating_sub(prompt.len());
        let body: String = body.chars().take(room).collect();
        prompt.push_str(&format!("\n=== NOTE: {note_name} ===\n{body}\n"));
    }
    prompt
}

/// `Message::NotesAiApply`: puts the answer into the note — replacing the
/// rewritten selection, or inserted at the caret.
pub fn apply_ai_output(state: &mut State) -> iced::Task<Message> {
    let Some(Ok(output)) = state.notes_ai.output.clone() else { return iced::Task::none() };
    let Some(path) = state.notes_ai.path.clone() else { return iced::Task::none() };
    let selection = state.notes_ai.selection.filter(|_| state.notes_ai.action == Some(NotesAiAction::Rewrite));
    let Some(editor) = find_editor_mut(state, &path) else { return iced::Task::none() };
    if let Some((a, b)) = selection {
        if b > editor.document.text().len_chars() {
            return iced::Task::none();
        }
        let rope = editor.document.text();
        let (start, end) = (rope.char_to_byte(a), rope.char_to_byte(b));
        editor.replace_byte_ranges(&[(start..end, output.clone())]);
        let landing = a + output.chars().count();
        editor.cursor = editor.document.line_col(landing.min(editor.document.text().len_chars())).into();
    } else {
        editor.selection_anchor = None;
        editor.insert_text(&format!("{output}\n"));
    }
    state.notes_ai = NotesAi { generation: state.notes_ai.generation, ..NotesAi::default() };
    mark_edited(state, &path);
    if state.md_layout == MdLayout::Preview {
        return iced::Task::none();
    }
    scroll_cursor_into_view(state, Pane::Primary)
}

#[cfg(test)]
#[path = "../tests/notes_tools.rs"]
mod tests;
