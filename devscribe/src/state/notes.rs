//! Markdown Notes mode: the standalone Markdown viewer/editor window.
//!
//! A Notes process (`devscribe notes.md`, `devscribe --markdown`) is the
//! same `State`/`update` machine as the code editor, with `app_mode` set to
//! `AppMode::Markdown` once at startup (`enter_markdown_mode`). From then on
//! there's no project: no sidebar/tree, git, chat, search tab or LSP — tabs
//! hold only Markdown files, and `route` reinterprets the handful of global
//! shortcuts that mean something different here (Ctrl+N, Ctrl+O, Ctrl+E,
//! ...). The view side is `ui::markdown_shell`.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppMode {
    #[default]
    Code,
    Markdown,
}

/// What the Notes window's content area shows for the active file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MdLayout {
    /// The plain text editor only.
    Edit,
    /// Editor and live preview side by side, same buffer.
    Split,
    /// The rendered preview only — the default, Inkdrop-style.
    #[default]
    Preview,
}

impl MdLayout {
    pub const ALL: [MdLayout; 3] = [MdLayout::Edit, MdLayout::Split, MdLayout::Preview];

    pub fn key(self) -> &'static str {
        match self {
            MdLayout::Edit => "edit",
            MdLayout::Split => "split",
            MdLayout::Preview => "preview",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            MdLayout::Edit => "Edit",
            MdLayout::Split => "Split",
            MdLayout::Preview => "Preview",
        }
    }

    /// Ctrl+E's cycle: Preview → Edit → Split → Preview.
    pub fn next(self) -> Self {
        match self {
            MdLayout::Preview => MdLayout::Edit,
            MdLayout::Edit => MdLayout::Split,
            MdLayout::Split => MdLayout::Preview,
        }
    }
}

/// Whether `path` is something the Notes window keeps as a tab.
pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx"))
}

/// What a command line asked for (`main.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchMode {
    /// The code editor, optionally on this project folder.
    Code(Option<PathBuf>),
    /// The Notes window, with these Markdown files (maybe none).
    Markdown(Vec<PathBuf>),
}

/// Parses `devscribe`'s positional arguments (program name already
/// stripped). `--markdown`/`--notes` force Notes mode; otherwise any
/// Markdown file does. A plain directory opens it as a project, and a
/// non-Markdown file opens its parent folder as one.
pub fn parse_launch_args(args: &[String]) -> LaunchMode {
    let forced = args.iter().any(|a| a == "--markdown" || a == "--notes");
    let paths: Vec<PathBuf> = args.iter().filter(|a| !a.starts_with("--")).map(PathBuf::from).collect();
    let markdown: Vec<PathBuf> = paths
        .iter()
        .filter(|p| is_markdown_path(p) && !p.is_dir())
        .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
        .collect();
    if forced || !markdown.is_empty() {
        return LaunchMode::Markdown(markdown);
    }
    let project = paths.into_iter().find_map(|p| {
        if p.is_dir() {
            Some(p)
        } else if p.is_file() {
            p.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).or_else(|| std::env::current_dir().ok())
        } else {
            None
        }
    });
    LaunchMode::Code(project)
}

/// The key the Notes window's session (`session::load`/`save`, keyed by
/// `state.root`) is stored under. Never a real folder — nothing walks it
/// (`refresh_tree` is a no-op in Notes mode). Tests get a unique one each so
/// they never touch the user's real Notes session.
#[cfg(not(test))]
pub fn notes_session_root() -> PathBuf {
    PathBuf::from("devscribe-notes:session")
}

#[cfg(test)]
pub fn notes_session_root() -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "devscribe-notes-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Turns a fresh `State::default()` into the Notes window: no project, no
/// welcome screen, then either `files` as tabs or (with none given) the last
/// Notes session. Always leaves at least one tab open — a new untitled note
/// when there's nothing else.
pub fn enter_markdown_mode(state: &mut State, files: Vec<PathBuf>) {
    state.app_mode = AppMode::Markdown;
    set_notes_syntax(true);
    state.welcome_open = false;
    state.startup_reopen = None;
    state.loading_project = None;
    state.root = notes_session_root();
    state.repo = None;
    state.tree = Default::default();
    state.chat_mode = ChatMode::Closed;
    if files.is_empty() {
        restore_session(state);
        // Never carried over from a session: Notes has no chat.
        state.chat_tab_open = false;
        state.chat_mode = ChatMode::Closed;
        if state.active_tab == Some(TabKey::Chat) {
            state.active_tab = None;
        }
    } else {
        state.restoring_session = true;
        open_notes(state, files);
        state.restoring_session = false;
    }
    if !state.open_tabs.iter().any(|t| matches!(t, OpenTab::File(_))) {
        new_note(state);
    }
    if state.active_tab.is_none() {
        state.active_tab = state.open_tabs.iter().map(OpenTab::key).next_back();
    }
    offer_recovery(state);
}

/// A new untitled Markdown buffer (`Untitled-N.md`) — `begin_untitled_buffer`
/// already names it with the `.md` extension in Notes mode, so it parses
/// and previews as Markdown from the first keystroke.
pub fn new_note(state: &mut State) {
    begin_untitled_buffer(state);
    persist_session(state);
}

/// Opens each Markdown path as a tab (focusing ones already open; the last
/// one ends up active). Anything else goes to the OS's default app. Returns
/// how many tabs were opened or focused.
pub fn open_notes(state: &mut State, paths: Vec<PathBuf>) -> usize {
    let mut opened = 0;
    let mut skipped = Vec::new();
    for path in paths {
        let path = path.canonicalize().unwrap_or(path);
        if !is_markdown_path(&path) {
            skipped.push(path);
            continue;
        }
        if !path.is_file() {
            push_toast(state, ToastKind::Warning, format!("{} doesn't exist", path.display()));
            continue;
        }
        open_or_focus_file(state, path);
        opened += 1;
    }
    for path in skipped {
        open_non_markdown_externally(state, &path);
    }
    opened
}

/// Notes mode's answer to a non-Markdown file: hand it to the OS instead of
/// opening a tab, with a toast saying so.
pub fn open_non_markdown_externally(state: &mut State, path: &Path) {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Tests exercise this path; they must never launch real apps.
    #[cfg(test)]
    let result: Result<(), String> = Ok(());
    #[cfg(not(test))]
    let result = crate::external_open::open_with_token(path, None);
    match result {
        Ok(()) => push_toast(state, ToastKind::Warning, format!("{name} isn't Markdown — opened externally")),
        Err(err) => push_toast(state, ToastKind::Error, format!("Couldn't open {name}: {err}")),
    }
}

/// The native multi-file picker behind Notes' Open, filtered to Markdown.
pub async fn pick_markdown_files(dir: Option<PathBuf>) -> Vec<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("Open Markdown")
        .add_filter("Markdown", &["md", "markdown", "mdx"])
        .add_filter("All files", &["*"]);
    if let Some(dir) = dir {
        dialog = dialog.set_directory(dir);
    }
    dialog
        .pick_files()
        .await
        .map(|files| files.into_iter().map(|h| h.path().to_path_buf()).collect())
        .unwrap_or_default()
}

/// The folder Open/Save As start in: the active note's own folder, else
/// the notes folder, else `~/Documents`, else home.
pub fn notes_dialog_dir(state: &State) -> Option<PathBuf> {
    active_file_path(state)
        .and_then(|p| find_editor(state, &p).and_then(|e| e.document.path().and_then(Path::parent).map(Path::to_path_buf)))
        .or_else(|| state.notes_folder.clone().filter(|d| d.is_dir()))
        .or_else(|| dirs::document_dir().filter(|d| d.is_dir()))
        .or_else(dirs::home_dir)
}

pub fn set_md_layout(state: &mut State, layout: MdLayout) {
    state.md_layout = layout;
    persist_settings(state);
}

/// Launches a Notes window for `path` (or just focuses/starts one with
/// `None`) — the code editor's "Open in Markdown Notes". Goes through the
/// same `devscribe --markdown` command line as the desktop entry, so an
/// already-running Notes window picks it up as a tab (`md_instance`).
pub fn spawn_notes_window(state: &mut State, path: Option<PathBuf>) {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => {
            crate::logging::error(format!("couldn't resolve devscribe's own path: {err}"));
            push_toast(state, ToastKind::Warning, "Couldn't open Markdown Notes.");
            return;
        }
    };
    let mut command = std::process::Command::new(exe);
    command.arg("--markdown");
    if let Some(path) = path {
        command.arg(path);
    }
    if let Err(err) = command.spawn() {
        crate::logging::error(format!("failed to spawn Markdown Notes: {err}"));
        push_toast(state, ToastKind::Warning, "Couldn't open Markdown Notes.");
    }
}

/// Words in `text`, for the Notes status bar — whitespace-separated runs
/// that contain at least one letter or digit (so a bare `#`, `-` or `|`
/// of Markdown syntax doesn't count).
pub fn word_count(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// Minutes to read `words` at ~200 wpm, rounded up, at least 1.
pub fn reading_minutes(words: usize) -> usize {
    words.div_ceil(200).max(1)
}

/// Notes mode's pre-dispatch: reroutes the global shortcuts and messages
/// that mean something else (or nothing) without a project. `Ok` passes a
/// message on to the normal `update_impl` handling; `Err` means it was
/// handled here. Always `Ok(message)` in `AppMode::Code`.
pub fn route(state: &mut State, message: Message) -> Result<Message, iced::Task<Message>> {
    if state.app_mode != AppMode::Markdown {
        return Ok(message);
    }
    let none = || Err(iced::Task::none());
    match message {
        // Ctrl+N (the code editor's "new file in tree") and a tab-strip
        // double-click both make a new note.
        Message::BeginDraft(_) | Message::NewUntitledTab => {
            new_note(state);
            none()
        }
        // Ctrl+E (code: quick open) cycles the layout; Ctrl+\ (code: split)
        // toggles the side-by-side preview.
        Message::ToggleQuickOpen => {
            set_md_layout(state, state.md_layout.next());
            none()
        }
        Message::ToggleSplitView => {
            let layout = if state.md_layout == MdLayout::Split { MdLayout::Preview } else { MdLayout::Split };
            set_md_layout(state, layout);
            none()
        }
        Message::OpenFileDialog => {
            let dir = notes_dialog_dir(state);
            Err(iced::Task::perform(pick_markdown_files(dir), Message::MdOpenResult))
        }
        Message::FileDialogResult(path) => {
            open_notes(state, path.into_iter().collect());
            none()
        }
        // The preview's own "Edit as Text"/"Preview" toggles map onto the
        // window's layout rather than the per-file text-mode flag.
        Message::MarkdownToggleTextMode { .. } => {
            let layout = if state.md_layout == MdLayout::Preview { MdLayout::Edit } else { MdLayout::Preview };
            set_md_layout(state, layout);
            none()
        }
        // Links in the side-by-side preview (`Pane::Split`) open in the one
        // and only tab strip, not a code-editor split pane.
        Message::OpenMarkdownLink { pane: Pane::Split, url } if !url.starts_with('#') => {
            Ok(Message::OpenMarkdownLink { pane: Pane::Primary, url })
        }
        // Ctrl+Shift+E (code: reveal in the file tree) shows/hides the
        // notes-folder sidebar.
        Message::RevealActiveInTree => Err(toggle_notes_sidebar(state)),
        // Ctrl+Shift+F (code: search the project) searches every note.
        Message::FocusSearchTab => {
            let show = if state.notes_sidebar_open { iced::Task::none() } else { toggle_notes_sidebar(state) };
            state.notes_focus = false;
            Err(iced::Task::batch([show, iced::widget::operation::focus(notes_filter_id())]))
        }
        // Ctrl+Shift+D (code: working-tree diff) opens today's note.
        Message::ViewWorkingTreeDiff => Err(open_daily_note(state)),
        // F2 with nothing else to rename renames the active note.
        Message::NavKey(NavKey::Rename) if !state.palette_open && !state.quick_open_open => Err(begin_note_rename(state, None)),
        // Ctrl+V: an image or copied files go into the note's assets
        // folder; anything else pastes as text (`MdPasteAttachment`).
        Message::EditorPaste { pane } => Err(iced::Task::perform(
            async { read_clipboard_attachment() },
            move |attachment| Message::MdPasteAttachment { pane, attachment },
        )),
        // The right-click menu offers spelling suggestions for the word
        // under the click.
        Message::OpenEditorContext { line, col, x, y } => {
            state.spell_menu = spell_menu_at(state, line, col);
            Ok(Message::OpenEditorContext { line, col, x, y })
        }
        Message::EscapePressed if state.notes_rename.is_some() => {
            state.notes_rename = None;
            none()
        }
        Message::EscapePressed if state.notes_menu.is_some() => {
            state.notes_menu = None;
            none()
        }
        Message::EscapePressed if state.notes_focus && !escape_has_other_target(state) => Err(toggle_focus_mode(state)),
        Message::Search(_)
        | Message::Commit(_)
        | Message::Dock(_)
        | Message::Task(_)
        | Message::History(_)
        | Message::NextConflict
        | Message::ChatToggle
        | Message::ChatFocus
        | Message::ChatNewSession
        | Message::ChatAttachFileDialog
        | Message::ChatToggleActions
        | Message::OpenInNewWindow(_) => none(),
        other => Ok(other),
    }
}

/// Whether Escape would close something else first (a popup, the find
/// bar, settings, a menu) rather than leave focus mode.
fn escape_has_other_target(state: &State) -> bool {
    state.settings_open
        || state.palette_open
        || state.editor_ctx_menu.is_some()
        || state.tab_ctx_menu.is_some()
        || active_file_path(state)
            .and_then(|p| find_editor(state, &p))
            .is_some_and(|e| e.find.is_some() || e.completions.is_some() || e.completions_active())
}

pub fn notes_filter_id() -> iced::widget::Id {
    iced::widget::Id::new("notes-filter")
}

/// `Message::MdOpenPaths`: another `devscribe --markdown` launch handed its
/// files to this window (`md_instance`). Opens them and raises the window.
pub fn receive_handoff(state: &mut State, paths: Vec<PathBuf>) -> iced::Task<Message> {
    open_notes(state, paths);
    persist_session(state);
    match state.main_window_id {
        Some(id) => iced::Task::batch([
            iced::window::gain_focus(id),
            iced::window::request_user_attention(id, Some(iced::window::UserAttention::Informational)),
        ]),
        None => iced::Task::none(),
    }
}

// ---------------------------------------------------------------------
// Split-layout scroll sync
// ---------------------------------------------------------------------

/// Where Split's editor and preview were last lined up, so each side can
/// tell its own scrolling apart from the echo of being moved to match the
/// other.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MdScrollSync {
    /// The file the values below belong to. `None` forces a fresh sync.
    pub path: Option<PathBuf>,
    /// The editor's scroll offset (px) at the last sync.
    pub editor_offset: f32,
    /// The preview's relative offset (0..=1) at the last sync.
    pub preview: f32,
    /// The preview's absolute offset (px) as last reported — a relayout
    /// (typing in the editor) changes the relative offset but not this,
    /// and mustn't count as the user scrolling the preview.
    pub preview_abs: f32,
    /// The preview's content and viewport heights as last reported (0 until
    /// its first scroll event).
    pub preview_content: f32,
    pub preview_viewport: f32,
}

/// The preview's scroll position as `Message::MdPreviewScrolled` reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewScroll {
    pub abs_y: f32,
    pub rel_y: f32,
    pub content_height: f32,
    pub viewport_height: f32,
}

impl PreviewScroll {
    pub fn from_viewport(viewport: iced::widget::scrollable::Viewport) -> Self {
        let rel = viewport.relative_offset().y;
        Self {
            abs_y: viewport.absolute_offset().y,
            rel_y: if rel.is_finite() { rel.clamp(0.0, 1.0) } else { 0.0 },
            content_height: viewport.content_bounds().height,
            viewport_height: viewport.bounds().height,
        }
    }
}

/// The source line of each top-level ATX/setext heading in `source`, in
/// order — the same headings `markdown_headings` lists for the outline.
pub fn markdown_heading_lines(source: &str) -> Vec<usize> {
    use pulldown_cmark::{Event, Parser, Tag};
    let mut lines = Vec::new();
    let mut depth = 0usize;
    for (event, range) in Parser::new_ext(source, pulldown_cmark::Options::all()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 && matches!(tag, Tag::Heading { .. }) {
                    lines.push(source[..range.start].matches('\n').count());
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    lines
}

/// Matching `(editor fraction, preview fraction)` points for `editor`,
/// from `(0, 0)` to `(1, 1)` with one per heading in between: where the
/// editor and the preview each have that heading at the top. Both
/// fractions only ever grow, so the mapping can be run both ways. `None`
/// when the editor has nothing to scroll.
pub fn scroll_sync_anchors(
    editor: &EditorState,
    font_size: f32,
    word_wrap: bool,
    sync: &MdScrollSync,
) -> Option<Vec<(f32, f32)>> {
    let (_, max_y) = max_scroll(editor, font_size, word_wrap);
    if max_y <= 1.0 {
        return None;
    }
    let mut anchors = vec![(0.0f32, 0.0f32)];
    let lines = markdown_heading_lines(&editor.document.text().to_string());
    // The outline's offsets are fractions of the whole preview; turned into
    // scroll positions here once the preview has said how tall it is.
    let scrollable = sync.preview_content - sync.preview_viewport;
    let to_scroll = |offset: f32| {
        if sync.preview_content > 0.0 && scrollable > 1.0 { offset * sync.preview_content / scrollable } else { offset }
    };
    if lines.len() == editor.markdown_headings.len() {
        for (line, heading) in lines.iter().zip(&editor.markdown_headings) {
            let e = (row_top_in(editor, font_size, word_wrap, *line, 0) / max_y).clamp(0.0, 1.0);
            let p = to_scroll(heading.offset).clamp(0.0, 1.0);
            let &(last_e, last_p) = anchors.last().expect("starts non-empty");
            if e > last_e && p > last_p && e < 1.0 && p < 1.0 {
                anchors.push((e, p));
            }
        }
    }
    anchors.push((1.0, 1.0));
    Some(anchors)
}

/// Piecewise-linear lookup through `anchors`: editor → preview with
/// `forward`, preview → editor without.
pub fn map_scroll(anchors: &[(f32, f32)], x: f32, forward: bool) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let pick = |a: &(f32, f32)| if forward { (a.0, a.1) } else { (a.1, a.0) };
    for pair in anchors.windows(2) {
        let (x0, y0) = pick(&pair[0]);
        let (x1, y1) = pick(&pair[1]);
        if x <= x1 {
            return if x1 - x0 <= f32::EPSILON { y1 } else { y0 + (x - x0) / (x1 - x0) * (y1 - y0) };
        }
    }
    1.0
}

fn scroll_sync_active(state: &State) -> bool {
    state.app_mode == AppMode::Markdown && state.md_layout == MdLayout::Split && state.notes_scroll_sync
}

/// Runs after every `update`: when Split's editor has scrolled (wheel,
/// caret, find, a tab switch, ...) since the last sync, moves the preview
/// to the matching spot.
pub fn sync_preview_to_editor(state: &mut State) -> iced::Task<Message> {
    if !scroll_sync_active(state) {
        state.md_scroll_sync.path = None;
        return iced::Task::none();
    }
    let Some(path) = active_file_path(state) else { return iced::Task::none() };
    let (font_size, word_wrap) = (state.editor_font_size, state.word_wrap);
    let Some(editor) = find_editor(state, &path) else { return iced::Task::none() };
    let offset = editor.scroll_offset;
    let sync = &state.md_scroll_sync;
    if sync.path.as_ref() == Some(&path) && (offset - sync.editor_offset).abs() < 0.5 {
        return iced::Task::none();
    }
    let target = scroll_sync_anchors(editor, font_size, word_wrap, sync).map(|anchors| {
        let (_, max_y) = max_scroll(editor, font_size, word_wrap);
        map_scroll(&anchors, offset / max_y, true)
    });
    let sync = &mut state.md_scroll_sync;
    sync.path = Some(path);
    sync.editor_offset = offset;
    let Some(target) = target else { return iced::Task::none() };
    sync.preview = target;
    iced_runtime::task::widget(iced::advanced::widget::operation::scrollable::snap_to(
        markdown_scroll_id(Pane::Split),
        iced::widget::scrollable::RelativeOffset { x: None, y: Some(target) },
    ))
}

/// `Message::MdPreviewScrolled`: the Split preview moved. When the user
/// scrolled it (not a relayout, not the echo of `sync_preview_to_editor`),
/// moves the editor to the matching spot.
pub fn sync_editor_to_preview(state: &mut State, scroll: PreviewScroll) -> iced::Task<Message> {
    let sync = &mut state.md_scroll_sync;
    let moved = (scroll.abs_y - sync.preview_abs).abs() >= 0.5;
    sync.preview_abs = scroll.abs_y;
    sync.preview_content = scroll.content_height;
    sync.preview_viewport = scroll.viewport_height;
    if !scroll_sync_active(state) || !moved {
        return iced::Task::none();
    }
    let Some(path) = active_file_path(state) else { return iced::Task::none() };
    if state.md_scroll_sync.path.as_ref() == Some(&path) && (scroll.rel_y - state.md_scroll_sync.preview).abs() < 0.002 {
        return iced::Task::none();
    }
    let (font_size, word_wrap) = (state.editor_font_size, state.word_wrap);
    let Some(editor) = find_editor(state, &path) else { return iced::Task::none() };
    let Some(anchors) = scroll_sync_anchors(editor, font_size, word_wrap, &state.md_scroll_sync) else {
        return iced::Task::none();
    };
    let (_, max_y) = max_scroll(editor, font_size, word_wrap);
    let offset = (map_scroll(&anchors, scroll.rel_y, false) * max_y).round();
    let sync = &mut state.md_scroll_sync;
    sync.path = Some(path.clone());
    sync.preview = scroll.rel_y;
    sync.editor_offset = offset;
    let Some(editor) = find_editor_mut(state, &path) else { return iced::Task::none() };
    editor.scroll_offset = offset;
    editor.scroll_anim = None;
    iced::widget::operation::scroll_to(
        editor_scroll_id(),
        iced::widget::scrollable::AbsoluteOffset { x: editor.scroll_offset_x, y: offset },
    )
}

pub fn toggle_scroll_sync(state: &mut State) {
    state.notes_scroll_sync = !state.notes_scroll_sync;
    state.md_scroll_sync.path = None;
    persist_settings(state);
}

// ---------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------

/// `Message::MdFormat`: applies a formatting-toolbar action to the active
/// note. Switches Preview to Edit first — formatting text you can't see
/// would be confusing.
pub fn apply_format(state: &mut State, format: MdFormat) -> iced::Task<Message> {
    let Some(path) = active_file_path(state) else { return iced::Task::none() };
    if state.md_layout == MdLayout::Preview {
        set_md_layout(state, MdLayout::Edit);
    }
    if !find_editor_mut(state, &path).is_some_and(|e| e.apply_md_format(format)) {
        return iced::Task::none();
    }
    mark_edited(state, &path);
    // A toolbar click took focus off the editor; typing should carry on in it.
    request_pane_focus(state, Pane::Primary);
    scroll_cursor_into_view(state, Pane::Primary)
}

// ---------------------------------------------------------------------
// Notes-folder sidebar
// ---------------------------------------------------------------------

/// One row of the Notes folder sidebar: a folder (that holds Markdown
/// somewhere below it) or a Markdown file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesEntry {
    pub path: PathBuf,
    pub name: String,
    /// Folders below the notes folder (0 = directly in it).
    pub depth: usize,
    pub is_dir: bool,
}

/// Stops a scan of a huge tree (someone picking `~`) from running away.
pub const NOTES_SCAN_LIMIT: usize = 5000;
const NOTES_SCAN_DEPTH: usize = 8;
pub const NOTES_SIDEBAR_WIDTH: f32 = 240.0;

/// Every Markdown file under `root` and the folders leading to them, in
/// sidebar order: folders first, then files, each sorted by name, children
/// right after their folder. Skips hidden entries and `watcher::SKIP_DIRS`.
pub fn scan_notes_folder(root: &Path) -> Vec<NotesEntry> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<NotesEntry>) -> bool {
        if depth > NOTES_SCAN_DEPTH || out.len() >= NOTES_SCAN_LIMIT {
            return false;
        }
        let Ok(read) = std::fs::read_dir(dir) else { return false };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || watcher::SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            let path = entry.path();
            // Follows symlinks, so a linked folder or note shows up too.
            if path.is_dir() {
                dirs.push((name, path));
            } else if is_markdown_path(&path) {
                files.push((name, path));
            }
        }
        // Case-insensitive, ties (`Notes` vs `notes`) broken by exact name
        // so the order never depends on `read_dir`'s.
        let key = |(name, _): &(String, PathBuf)| (name.to_lowercase(), name.clone());
        dirs.sort_by_key(key);
        files.sort_by_key(key);
        let mut any = false;
        for (name, path) in dirs {
            let at = out.len();
            out.push(NotesEntry { path: path.clone(), name, depth, is_dir: true });
            if walk(&path, depth + 1, out) {
                any = true;
            } else {
                out.truncate(at);
            }
        }
        for (name, path) in files {
            if out.len() >= NOTES_SCAN_LIMIT {
                break;
            }
            out.push(NotesEntry { path, name, depth, is_dir: false });
            any = true;
        }
        any
    }
    let mut out = Vec::new();
    walk(root, 0, &mut out);
    out
}

/// Rescans the notes folder in the background, if there is one and the
/// sidebar is showing.
pub fn rescan_notes_folder(state: &State) -> iced::Task<Message> {
    let Some(root) = state.notes_folder.clone().filter(|_| state.app_mode == AppMode::Markdown && state.notes_sidebar_open) else {
        return iced::Task::none();
    };
    iced::Task::perform(
        async move {
            let entries = scan_notes_folder(&root);
            (root, entries)
        },
        |(root, entries)| Message::NotesFolderScanned(root, entries),
    )
}

/// The sidebar rows to draw: everything outside folded folders, or with a
/// filter, every file whose name or path below the notes folder matches.
pub fn visible_notes_entries(state: &State) -> Vec<&NotesEntry> {
    let filter = state.notes_filter.trim().to_lowercase();
    // `#tag`: the notes carrying it (or a tag nested under it).
    if filter.len() > 1 && filter.starts_with('#') {
        return state
            .notes_entries
            .iter()
            .filter(|e| !e.is_dir && state.notes_index.notes.get(&e.path).is_some_and(|m| has_tag(&m.tags, &filter)))
            .collect();
    }
    if !filter.is_empty() {
        let root = state.notes_folder.as_deref();
        return state
            .notes_entries
            .iter()
            .filter(|e| !e.is_dir)
            .filter(|e| {
                let rel = root.and_then(|r| e.path.strip_prefix(r).ok()).unwrap_or(&e.path);
                rel.to_string_lossy().to_lowercase().contains(&filter)
            })
            .collect();
    }
    let mut hidden_below: Option<usize> = None;
    let mut out = Vec::new();
    for entry in &state.notes_entries {
        if let Some(depth) = hidden_below {
            if entry.depth > depth {
                continue;
            }
            hidden_below = None;
        }
        if entry.is_dir && state.notes_collapsed.contains(&entry.path) {
            hidden_below = Some(entry.depth);
        }
        out.push(entry);
    }
    out
}

pub fn toggle_notes_sidebar(state: &mut State) -> iced::Task<Message> {
    state.notes_sidebar_open = !state.notes_sidebar_open;
    persist_settings(state);
    if state.notes_sidebar_open { rescan_notes_folder(state) } else { iced::Task::none() }
}

pub async fn pick_notes_folder(start: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose notes folder");
    if let Some(dir) = start {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder().await.map(|h| h.path().to_path_buf())
}

pub fn set_notes_folder(state: &mut State, dir: PathBuf) -> iced::Task<Message> {
    let dir = dir.canonicalize().unwrap_or(dir);
    state.notes_folder = Some(dir);
    state.notes_sidebar_open = true;
    state.notes_entries.clear();
    state.notes_collapsed.clear();
    state.notes_filter.clear();
    persist_settings(state);
    rescan_notes_folder(state)
}

/// `Message::NotesFolderChanged`: something under the notes folder changed
/// on disk. Rescans unless every change was to a non-Markdown file.
pub fn notes_folder_changed(state: &State, events: &[WatchEvent]) -> iced::Task<Message> {
    let relevant = events.iter().any(|event| {
        let (WatchEvent::Changed(path) | WatchEvent::Created(path) | WatchEvent::Removed(path)) = event;
        is_markdown_path(path) || path.extension().is_none() || path.is_dir()
    });
    if relevant { rescan_notes_folder(state) } else { iced::Task::none() }
}

/// `Untitled.md`, `Untitled 2.md`, ... — the first name not taken in `dir`.
pub fn unique_note_path(dir: &Path) -> PathBuf {
    (1..)
        .map(|n| dir.join(if n == 1 { "Untitled.md".to_string() } else { format!("Untitled {n}.md") }))
        .find(|p| !p.exists())
        .expect("an unbounded range always finds a free name")
}

/// The sidebar's "+": creates an empty note on disk in the notes folder and
/// opens it in Edit, so it autosaves like any other file from the start.
pub fn new_note_in_folder(state: &mut State) -> iced::Task<Message> {
    let Some(dir) = state.notes_folder.clone() else { return iced::Task::none() };
    let path = unique_note_path(&dir);
    if let Err(err) = std::fs::write(&path, "") {
        push_toast(state, ToastKind::Error, format!("Couldn't create {}: {err}", path.display()));
        return iced::Task::none();
    }
    open_notes(state, vec![path]);
    if state.md_layout == MdLayout::Preview {
        set_md_layout(state, MdLayout::Edit);
    }
    persist_session(state);
    rescan_notes_folder(state)
}

#[cfg(test)]
#[path = "../tests/notes.rs"]
mod tests;
