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
/// `~/Documents`, else home.
pub fn notes_dialog_dir(state: &State) -> Option<PathBuf> {
    active_file_path(state)
        .and_then(|p| find_editor(state, &p).and_then(|e| e.document.path().and_then(Path::parent).map(Path::to_path_buf)))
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
        Message::FocusSearchTab
        | Message::ChatToggle
        | Message::ChatFocus
        | Message::ChatNewSession
        | Message::ChatAttachFileDialog
        | Message::ChatToggleActions
        | Message::RevealActiveInTree
        | Message::ViewWorkingTreeDiff
        | Message::OpenInNewWindow(_) => none(),
        other => Ok(other),
    }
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

#[cfg(test)]
#[path = "../tests/notes.rs"]
mod tests;
