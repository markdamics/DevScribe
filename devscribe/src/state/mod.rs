use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use devscribe_core::bracket::{self, BracketDepth};
use devscribe_core::claude_agent::{self, ClaudeCommand, ClaudeEvent, PermissionMode};
use devscribe_core::copilot_agent;
use devscribe_core::copilot_completion::{self, CopilotCompletionCommand, CopilotCompletionEvent};
use devscribe_core::diff::{DiffLine, DiffLineKind, GutterMark, Hunk};
use devscribe_core::git::{ChangeKind, Repo};
use devscribe_core::lsp::{self, CompletionItem, LspCommand, LspEvent, LspLanguage};
use devscribe_core::outline;
use devscribe_core::search::{self, SearchHit};
use devscribe_core::syntax::{self, Span};
use devscribe_core::theme::{self, Accent, SyntaxTheme, ThemeMode};
use devscribe_core::wallpaper::{self, WallpaperScheme};
use devscribe_core::watcher::{self, WatchEvent};
use devscribe_core::{Document, Eol};
use iced::futures::channel::mpsc;
use iced::keyboard;
use iced::mouse;

use crate::density::Density;
use crate::fs_tree::{self, Node};
use crate::recent_projects;
use crate::session;
use crate::settings;
use crate::ui::editor_canvas;

mod chat;
mod editor;
mod leader;
mod sidebar;
pub use chat::*;
pub use editor::*;
pub use leader::*;
pub use sidebar::*;

/// Identifies one open tab. Doubles as the dedup/focus key: opening a file
/// or diff that's already open focuses the matching tab instead of opening
/// a duplicate — see `open_or_focus_file`/`open_or_focus_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TabKey {
    File(PathBuf),
    /// A read-only diff view of a specific file against `HEAD` — always
    /// backed by a `File` tab for the same path (see `open_or_focus_diff`),
    /// which is where the actual `DiffStatus` lives.
    Diff(PathBuf),
    Search,
    /// The AI Chat Assist panel, opened as a full tab instead of docked —
    /// like `Search`, never backed by an `OpenTab` entry; the actual
    /// conversation lives on `State::chat` regardless of presentation.
    Chat,
}

/// Which editor pane a mouse/keyboard-originated `Message` came from — the
/// primary pane (`state.active_tab`, unchanged single-pane behavior), the
/// secondary split pane (`state.split_tab`), or a solo window's own pane
/// (`state.solo_windows`). Every `EditorCanvas` instance is tagged with one
/// at construction (`shell.rs`'s `code_area`) and stamps it onto the
/// messages it publishes, so `update()` mutates the buffer the
/// keystroke/click actually happened in rather than always the primary one.
///
/// `Solo` shares its `EditorState` with whichever tab has the same path (see
/// `pane_file_path`) — same document, undo history, diagnostics, and LSP
/// connection — but gets its own cursor/selection/scroll, swapped in for the
/// duration of one message by `with_solo_view` so the two windows' viewports
/// never fight over one shared position. LSP-assisted popups (completion,
/// signature help, hover) and the find bar stay `Primary`-only for now, same
/// as they already are for `Split` — extending those is a separate follow-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Primary,
    Split,
    Solo(iced::window::Id),
}

/// One entry in `State::open_tabs`. Search isn't one of these — it's a
/// fixed, always-visible icon in the tab bar rather than something that
/// gets opened/closed; see `TabKey::Search` and `tab_bar.rs`.
pub enum OpenTab {
    File(Box<EditorState>),
    Diff(PathBuf),
}

impl OpenTab {
    pub fn key(&self) -> TabKey {
        match self {
            OpenTab::File(editor) => TabKey::File(editor.path.clone()),
            OpenTab::Diff(path) => TabKey::Diff(path.clone()),
        }
    }
}

/// See `State::tab_closing_ghosts`.
#[derive(Debug, Clone)]
pub struct ClosingTabGhost {
    pub label: String,
    pub started_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    created_at: Instant,
}

const TOAST_LIFETIME: Duration = Duration::from_secs(4);

/// A lighter, non-stacking confirmation pill (`ui/flash.rs`) for immediate
/// direct-action feedback (file/folder created, renamed, path copied, tree
/// collapsed) — distinct from the `Toast` stack above, which is reserved for
/// LSP-readiness and save-result events. Only one shows at a time; starting
/// a new one replaces whatever's currently showing.
#[derive(Debug, Clone)]
pub struct Flash {
    pub text: String,
    created_at: Instant,
}

const FLASH_LIFETIME: Duration = Duration::from_millis(1800);

/// The settings modal's left-nav categories. Only `Explorer` and `Editor`
/// have real content — `Toolchains`/`Keymap`/`Advanced` are honest
/// "not available yet" placeholders rather than settings that would do
/// nothing (there's no toolchain installer, keymap remapping, or advanced
/// config in DevScribe to back them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    Explorer,
    Editor,
    Toolchains,
    Shortcuts,
    About,
}

impl SettingsCategory {
    pub const ALL: [SettingsCategory; 5] = [
        SettingsCategory::Explorer,
        SettingsCategory::Editor,
        SettingsCategory::Toolchains,
        SettingsCategory::Shortcuts,
        SettingsCategory::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsCategory::Explorer => "Explorer",
            SettingsCategory::Editor => "Editor",
            SettingsCategory::Toolchains => "Toolchains",
            SettingsCategory::Shortcuts => "Shortcuts",
            SettingsCategory::About => "About",
        }
    }
}

/// See `State::quick_open_scope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickOpenScope {
    Recent,
    AllFiles,
    Buffers,
}

/// A runnable entry in the command palette: file to open, theme to switch
/// to, action to run.
#[derive(Debug, Clone)]
pub enum PaletteAction {
    OpenFile(PathBuf),
    SetThemeMode(ThemeMode),
    SetAccent(Accent),
    SetSyntaxTheme(SyntaxTheme),
    ToggleRelativeLineNumbers,
    ToggleFollowWallpaper,
    /// Any leader-layer action, run from the palette instead of its keys.
    Leader(crate::keymap::LeaderAction),
    FocusSearchTab,
    /// Opens (or focuses) a diff tab for the currently active file tab.
    ViewDiffOfActiveFile,
    /// Opens (or focuses) a diff tab for "the" working-tree change: the
    /// active file if one's open, else the first entry in `changed_files`.
    /// Distinct from `ViewDiffOfActiveFile` — this one's reachable with
    /// nothing open at all, as long as *something* in the tree has changed.
    ViewWorkingTreeDiff,
    CloseActiveTab,
    ChatToggle,
    ToggleProjects,
    ToggleProblemLens,
    IncreaseEditorFontSize,
    DecreaseEditorFontSize,
    IncreaseUiFontScale,
    DecreaseUiFontScale,
    IncreaseMarkdownPreviewZoom,
    DecreaseMarkdownPreviewZoom,
    OpenSettings,
    SaveFile,
    /// Opens a blank tab with no file on disk yet ("Untitled-1", ...) — see
    /// `begin_untitled_buffer`. Command-palette only: `⌘N`/`⇧⌘N` are
    /// already the sidebar-draft new-file/new-folder shortcuts, and this is
    /// a deliberately different thing (Phase 5's "New file" writes straight
    /// to disk; this doesn't, until Save As gives it a real location).
    NewUntitledFile,
    /// The palette's `:N` syntax — see `filtered_palette_entries`. `N` is
    /// 1-based, matching the gutter's own line numbers.
    GoToLine(usize),
    /// Toggles a bookmark on the active file's current cursor line — the
    /// palette's own entry point to `EditorState::toggle_bookmark`, mirroring
    /// `Ctrl+Shift+M`.
    ToggleBookmarkAtCursor,
    /// A "Bookmark: ..." entry — jumps to `line` (0-based, matching
    /// `EditorState::bookmarks`) in the active file.
    JumpToBookmark(usize),
    /// Opens (or closes) the secondary split pane — see `State::split_tab`.
    ToggleSplitView,
    /// Shows `path` in the split pane, opening it first if it isn't already
    /// an open tab. A no-op if `path` is already the primary pane's file —
    /// see `open_or_focus_file_in_split`.
    OpenFileInSplit(PathBuf),
    /// Opens `path` in a brand-new, minimal OS window — see
    /// `Message::OpenInNewWindow`. Palette-only, same reasoning
    /// `OpenFileInSplit` gives for having no keybinding of its own.
    OpenInNewWindow(PathBuf),
    /// The palette's `#query` syntax (workspace symbol search) — jumps to
    /// one `SymbolEntry` result, same "open (or focus), place the cursor,
    /// scroll it into view" shape as `Message::JumpToLocation`. Kept as a
    /// palette action rather than reusing that message directly since the
    /// palette's own entries are all `PaletteAction`, not `Message`.
    JumpToSymbolLocation { path: PathBuf, line: usize, col: usize },
    /// Roadmap item 14 — see `EditorState::organize_imports`.
    OrganizeImports,
    /// Roadmap item 14's quick-fix — see `EditorState::remove_unused_imports`.
    RemoveUnusedImports,
}

#[derive(Debug, Clone)]
pub struct PaletteEntry {
    pub label: String,
    pub action: PaletteAction,
}

/// The keybinding shown next to a palette entry, if the action has one
/// wired in `global_keys` — mirrors `settings_panel.rs`'s `shortcuts_content`
/// reference table. `None` for actions only reachable through the palette
/// itself (theme/accent pickers, file opens, ...).
pub fn palette_shortcut(action: &PaletteAction) -> Option<&'static str> {
    match action {
        PaletteAction::CloseActiveTab => Some("\u{2318}W"),
        PaletteAction::ChatToggle => Some("\u{2318}I"),
        PaletteAction::ViewWorkingTreeDiff => Some("\u{21e7}\u{2318}D"),
        PaletteAction::SaveFile => Some("\u{2318}S"),
        PaletteAction::FocusSearchTab => Some("\u{21e7}\u{2318}F"),
        PaletteAction::ToggleSplitView => Some("\u{2318}\\"),
        _ => None,
    }
}

/// A theme change being previewed, not yet committed — see
/// `State::theme_preview`'s own doc comment. Every field mirrors a
/// committed setting 1:1 and simply overrides it while `Some`
/// (`active_theme` reads this first); nothing here is itself partial.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemePreview {
    pub theme_mode: ThemeMode,
    pub accent: Accent,
    pub custom_accent: Option<(u8, u8, u8)>,
    pub high_contrast: bool,
}

pub struct State {
    pub theme_mode: ThemeMode,
    pub accent: Accent,
    /// See `settings::Settings::custom_accent`'s own doc comment.
    pub custom_accent: Option<(u8, u8, u8)>,
    /// See `settings::Settings::high_contrast`'s own doc comment.
    pub high_contrast: bool,
    /// See `settings::Settings::syntax_theme`'s own doc comment.
    pub syntax_theme: SyntaxTheme,
    /// See `settings::Settings::syntax_theme_background`'s own doc comment.
    pub syntax_theme_background: bool,
    /// See `settings::Settings::italic_syntax`'s own doc comment.
    pub italic_syntax: bool,
    /// See `settings::Settings::relative_line_numbers`'s own doc comment.
    pub relative_line_numbers: bool,
    /// See `settings::Settings::todo_highlights`'s own doc comment.
    pub todo_highlights: bool,
    /// See `settings::Settings::color_previews`'s own doc comment.
    pub color_previews: bool,
    /// See `settings::Settings::follow_wallpaper`'s own doc comment.
    pub follow_wallpaper: bool,
    /// See `settings::Settings::wallpaper_syntax`'s own doc comment.
    pub wallpaper_syntax: bool,
    /// The last DMS scheme that parsed — not persisted, re-read from
    /// `wallpaper::dms_colors_path()` at startup, when `follow_wallpaper`
    /// turns on, and on every change the `wallpaper_watcher` subscription
    /// sees. Kept (not cleared) when a later read fails, since that's
    /// usually DMS caught mid-rewrite; the colors only apply while
    /// `follow_wallpaper` is on — see `active_wallpaper`.
    pub wallpaper_scheme: Option<WallpaperScheme>,
    /// The custom accent color picker's own RGB sliders (roadmap item 11)
    /// — live, uncommitted draft values, seeded from `custom_accent` if one
    /// was already set, else a reasonable starting color. Adjusting a
    /// slider updates this *and* sets `theme_preview` so the whole app
    /// reflects it live; nothing here becomes real until "Apply" sends
    /// `Message::SetCustomAccent` with these same values.
    pub custom_accent_draft: (u8, u8, u8),
    /// A theme change the settings panel is showing a live preview of —
    /// hovering a theme-mode/accent-preset/custom-color swatch, or dragging
    /// its RGB sliders, sets this without touching the committed
    /// `theme_mode`/`accent`/`custom_accent`/`high_contrast` fields above,
    /// so the whole app (not just the settings panel itself) reflects the
    /// hovered choice everywhere `active_theme`/`active_palette` is read —
    /// then reverts the instant the preview ends (mouse leaves the swatch,
    /// or the panel closes) with nothing to undo, since nothing was ever
    /// committed. `None` outside of an active preview. Roadmap item 11.
    pub theme_preview: Option<ThemePreview>,
    /// Every currently open tab, in the order they appear in the tab bar.
    pub open_tabs: Vec<OpenTab>,
    /// `None` only when `open_tabs` is empty.
    pub active_tab: Option<TabKey>,
    /// The secondary split pane's file tab (roadmap "Split Editor Panes"),
    /// rendered side-by-side with the primary pane — see `Pane`. Always
    /// `Some(TabKey::File(_))` or `None`; `Diff`/`Search`/`Chat` tabs never
    /// go here, and it's kept from ever equalling `active_tab` (both panes
    /// showing the same file would mean fighting over one shared
    /// `EditorState`'s scroll/cursor) by `update()`'s post-message
    /// normalization, which also clears it if the file it points at gets
    /// closed. Not restored across sessions — only `open_tabs`/`active_tab`
    /// are.
    pub split_tab: Option<TabKey>,
    /// The primary pane's width when a split is open, dragged via
    /// `split_resize_handle` — the split pane itself always fills whatever's
    /// left. Clamped to `[SPLIT_MIN_WIDTH, SPLIT_MAX_WIDTH]`. Persisted (see
    /// `Session::split_primary_width`) even though `split_tab` itself isn't:
    /// a remembered *size* is useful the next time a split is opened, but
    /// restoring exactly *which* file was split needs its own staleness
    /// handling (the file may be gone, or already the active tab) that
    /// isn't worth taking on for this.
    pub split_primary_width: f32,
    /// `true` while the split divider is being dragged — mirrors
    /// `sidebar_resizing`.
    pub split_resizing: bool,
    /// `true` only while `restore_session` is re-opening tabs from a
    /// persisted session — suppresses `persist_session`'s writes for that
    /// duration so restoring a session doesn't immediately re-save a
    /// partially-restored one over top of the file it's reading from. Never
    /// persisted itself.
    restoring_session: bool,
    pub chat_mode: ChatMode,
    /// `true` while the AI Chat Assist panel is open as a full tab instead
    /// of docked/collapsed/floating — see `TabKey::Chat`/`chat_is_active`.
    pub chat_tab_open: bool,
    /// Docked chat panel width in logical pixels — same drag-handle idiom
    /// as `sidebar_width`, clamped to `[CHAT_MIN_WIDTH, CHAT_MAX_WIDTH]`.
    pub chat_panel_width: f32,
    /// `true` while the chat panel's resize handle is being dragged — mirrors
    /// `sidebar_resizing`.
    pub chat_resizing: bool,
    /// Bumped to force `subscription()` to tear down and respawn the chat
    /// worker for the *same* session id — the empty thread's "Try again"
    /// action (`Message::ChatRetryConnection`) after `ChatStatus::Unavailable`.
    /// Mirrors `lsp_restart_token`.
    pub chat_restart_token: u64,
    /// The session id `chat_worker` will spawn or resume next — never
    /// `None`: `State::default()`/`reset_project_scoped_state` always seed
    /// a fresh one (see `claude_agent::new_session_id`). Whether the
    /// worker treats it as a brand-new session or resumes an existing one
    /// is decided by the worker itself, by checking whether a transcript
    /// for this id already exists (`claude_agent::session_exists`) — not
    /// tracked as separate state here, so there's nothing to keep in sync
    /// when e.g. reopening the panel after closing it naturally turns into
    /// a resume of the same conversation.
    pub chat_session_id: String,
    /// Past sessions for the current project, most recently active first —
    /// populated on demand (`Message::ChatToggleSessions` opening the
    /// picker), not kept live, since it only reflects a filesystem scan at
    /// the moment it was requested.
    pub chat_sessions: Vec<claude_agent::SessionSummary>,
    pub chat_sessions_open: bool,
    /// The sessions picker's search box — filters `chat_sessions` by title,
    /// case-insensitively. Cleared whenever the picker closes/reopens
    /// (`Message::ChatToggleSessions`) so a stale filter never hides a
    /// project's whole history behind a search term from last time.
    pub chat_session_filter: String,
    /// The header's "View" popup — lists whichever of Docked/Tab/Collapsed
    /// the panel *isn't* currently presented as, same backdrop-close popup
    /// convention as `tab_bar::overflow_menu`. Closed automatically by
    /// every message that actually switches the presentation
    /// (`ChatDock`/`ChatCollapse`/`ChatOpenTab`/`ChatDockFromTab`), same as
    /// `overflow_open` resets after its own menu actions.
    pub chat_view_menu_open: bool,
    /// The input bar's "+" Actions popup — attach/mention a file, clear the
    /// conversation, switch model, toggle thinking, account & usage. Same
    /// backdrop-close popup convention as `chat_view_menu_open`; every
    /// action closes it on press.
    pub chat_actions_open: bool,
    /// Whether the message list should keep following new output — `true`
    /// (the default, and reset to `true` any time the transcript itself
    /// resets: a new/resumed session, `ChatFullHistoryLoaded`) until
    /// `ChatScrolled` reports the user isn't within `PIN_TO_BOTTOM_SLACK` of
    /// the bottom, meaning they've scrolled up to read earlier output.
    /// `handle_chat_event` only re-snaps the scroll position to the latest
    /// message while this is `true` — the "stay pinned when reading fresh
    /// output, preserve position when browsing older conversation" half of
    /// the chat-panel UX pass (item 6). Scrolling back down within the
    /// slack re-pins it, same as every chat client's own convention.
    pub chat_pinned_to_bottom: bool,
    /// Local-only UI state for the Actions popup's "Thinking" toggle — not
    /// persisted (like `chat_permission_mode`, this only matters for the
    /// currently-running subprocess, if any), and not round-tripped from
    /// `claude` itself: toggling it just sends `/effort high` or `/effort
    /// auto` as a prompt (confirmed against the real CLI: `claude` answers
    /// `/effort` in-place, `num_turns: 0`, no model call), so this bool is
    /// purely "which state did the button last show," not a query of the
    /// session's actual effort level.
    pub chat_thinking_enabled: bool,
    /// The Actions popup's "Shell Access" toggle — whether `Bash` is
    /// allowed at all for this session (see
    /// `claude_agent::SessionOptions::allow_bash`). Off by default every
    /// time, like `chat_thinking_enabled`, and never persisted: running
    /// real shell commands is a materially different risk than editing
    /// files, so it has to be turned on deliberately each session rather
    /// than remembered. Once on, `Bash` is gated by `chat_permission_mode`
    /// exactly like `Edit`/`Write` already are. Part of `chat_worker`'s
    /// subscription key for the same reason `chat_permission_mode` is:
    /// `--disallowedTools` is a spawn-time flag, so toggling this respawns
    /// the subprocess.
    pub chat_shell_access_enabled: bool,
    /// How permission decisions are made for the session — see
    /// `PermissionMode`. Part of `chat_worker`'s subscription key: picking
    /// a different mode respawns the subprocess (`--permission-mode` is a
    /// spawn-time flag, can't change on a running process), resuming the
    /// same session id under the new mode rather than losing the thread.
    pub chat_permission_mode: PermissionMode,
    /// Which backend the panel talks to — see `ChatProvider`. Not persisted,
    /// same as `chat_permission_mode`/`chat_shell_access_enabled`: always
    /// starts back at `Claude` each launch. Part of `chat_worker`'s
    /// subscription key, same reason as those two — picking a different
    /// provider is a spawn-time decision, so it respawns the subprocess.
    pub chat_provider: ChatProvider,
    pub chat: ChatThread,
    /// Current window width in logical pixels — tracked only for the chat
    /// panel's right-edge resize math (`window_width - cursor_x`, since
    /// unlike the sidebar's left-edge handle, the cursor position alone
    /// isn't the width). Updated from `iced::window::Event::Opened`/
    /// `Resized`; starts at `main.rs`'s initial `window_size` request.
    pub window_width: f32,
    /// Current window height in logical pixels — tracked so the right-click
    /// context menus (`ui::context_menu`) can clamp themselves to the
    /// bottom edge instead of opening partly (or entirely) off-screen.
    /// Updated alongside `window_width`; starts at `main.rs`'s initial
    /// `window_size` request.
    pub window_height: f32,
    /// The most recent cursor position in window space, kept up to date by
    /// a window-wide `mouse_area` in `shell.rs`. `mouse_area::on_right_press`
    /// itself carries no position, so this is how the sidebar tree's
    /// context menu (`ctx_menu`) learns where the right-click that opened
    /// it actually landed, in order to open there instead of a fixed spot.
    pub mouse_pos: iced::Point,
    pub projects_open: bool,
    pub overflow_open: bool,
    /// `true` collapses the sidebar to a narrow icon rail (project glyph +
    /// Settings + an "expand" button), matching the mockup's `panel-left-close`/
    /// `panel-left-open` toggle. Independent of `welcome_open` — this only
    /// matters once a project is open at all.
    pub sidebar_collapsed: bool,
    /// Sidebar width in logical pixels, dragged via the resize handle on its
    /// right edge — see `Message::SidebarResizeDragged`. Clamped to
    /// `[SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH]`.
    pub sidebar_width: f32,
    /// `true` while the sidebar's resize handle is being dragged — the
    /// window-wide mouse subscription (see `subscription`) only runs while
    /// this is set, so idle frames don't pay for a global cursor listener.
    pub sidebar_resizing: bool,
    /// `true` while no project is open and the welcome screen ("Select a
    /// project") is showing full-window in place of the whole editor —
    /// `shell::view()` short-circuits to `welcome::view` before touching
    /// `title_bar`/`sidebar`/the editor, so `root`/`tree`/etc. below are
    /// meaningless placeholders whenever this is `true`.
    pub welcome_open: bool,
    /// Persisted "recently opened projects," most-recent-first. Loaded once
    /// at startup (`recent_projects::load`) and updated via
    /// `recent_projects::touch` every time a project successfully loads.
    pub recent_projects: Vec<recent_projects::RecentProject>,
    /// Live display data for `recent_projects` — recomputed by
    /// `compute_welcome_rows` whenever it changes, not on every `view()`
    /// (each row costs a `Repo::open` + status scan). Feeds both the
    /// welcome screen's list and the sidebar's projects dropdown.
    pub welcome_rows: Vec<WelcomeRow>,
    /// `Some` only while a background project load (`start_loading_project`)
    /// is in flight — drives the welcome screen's "Loading workspace"
    /// overlay.
    pub loading_project: Option<LoadingProject>,
    /// A project-opening action waiting on the user's "Open in New Window" /
    /// "Open in This Window" choice — see `PendingProjectOpen` and
    /// `ui::open_project_prompt`. Only ever set while a project is already
    /// open (`!welcome_open`): with none open yet, there's no "this window"
    /// project to protect, so `RecentProjectPicked`/`FolderDialogResult`
    /// load straight through instead of asking.
    pub pending_project_open: Option<PendingProjectOpen>,
    /// The file `Message::OpenFileDialog` picked while no project was open
    /// yet (`welcome_open`) — since a project must have a folder root,
    /// picking a file there bootstraps one from the file's own parent
    /// directory (`start_loading_project`) rather than opening it directly.
    /// This is what to do with the actual file once that load finishes:
    /// taken and passed to `open_in_new_window` by `Message::ProjectLoaded`.
    /// `None` when `OpenFileDialog` was used from an already-open project,
    /// where the file opens immediately with no project load to wait on.
    pub pending_solo_open: Option<PathBuf>,
    /// Project root the sidebar tree was walked from.
    pub root: PathBuf,
    /// Walked once at startup (filesystem walks are far too slow to redo on
    /// every `view()` — the caret-blink subscription alone redraws 2x/sec).
    pub tree: Vec<Node>,
    /// Directories collapsed in the sidebar tree, keyed by absolute path.
    pub collapsed_dirs: HashSet<PathBuf>,
    pub caret_visible: bool,
    pub lsp_status: LspStatus,
    /// In-flight `$/progress` operations the active language server has
    /// reported (rust-analyzer's own "Indexing", "Fetching metadata", ...)
    /// — keyed by the server's own token so a `WorkDoneProgress::End` for
    /// one token clears only that entry, not every operation currently
    /// running. Drives the status bar's progress indicator (visual-feedback
    /// pass, item 8). Cleared outright at every `lsp_status` transition —
    /// a respawn, install, or disable all invalidate whatever token space
    /// a prior connection was tracking.
    pub lsp_progress: std::collections::BTreeMap<String, LspProgressEntry>,
    lsp_sender: Option<mpsc::Sender<LspCommand>>,
    /// Off switches the LSP subscription off entirely (see `subscription`)
    /// rather than just ignoring its output — no language server process
    /// gets spawned at all while this is `false`. On by default.
    pub lsp_enabled: bool,
    /// Incremented after a successful auto-install to force the subscription
    /// to tear down and respawn `lsp_worker` with the newly installed binary.
    /// Without this, the subscription key `(root, language)` hasn't changed
    /// so iced wouldn't restart the worker automatically.
    lsp_restart_token: u64,
    /// Starts rust-analyzer with reduced-memory `initializationOptions`
    /// (no cache priming, no proc-macro expansion, smaller LRU) — see
    /// `devscribe_core::lsp::initialization_options`. Part of the LSP
    /// subscription key (Rust only), so toggling it respawns a running
    /// rust-analyzer with the new options. Off by default.
    pub rust_analyzer_low_memory: bool,
    pub copilot_completion_status: CopilotCompletionStatus,
    copilot_completion_sender: Option<mpsc::Sender<CopilotCompletionCommand>>,
    /// Off switches the `copilot_completion_worker` subscription off
    /// entirely, same convention as `lsp_enabled` — no
    /// `copilot-language-server` process gets spawned at all while this is
    /// `false`. Off by default: unlike LSP (core to the editor), inline
    /// completions need an external binary plus a signed-in GitHub Copilot
    /// account, so this is opt-in rather than assumed.
    pub copilot_inline_enabled: bool,
    /// Mirrors `lsp_restart_token` — reserved for a future "retry after the
    /// process died" action, not currently wired to any UI.
    copilot_completion_restart_token: u64,
    /// `None` when `root` isn't a git repository — an expected, common case.
    pub repo: Option<Repo>,
    /// The sidebar's "CHANGES" panel contents — every file that differs from
    /// `HEAD`, across the whole project (not just open tabs). Empty when
    /// `repo` is `None`. See `refresh_changed_files` for when this updates.
    pub changed_files: Vec<ChangesEntry>,
    /// `(ahead, behind)` commit counts vs. the current branch's upstream —
    /// the sidebar's `▲2 ▼0` indicator. `None` when `repo` is `None` *or*
    /// there's simply no upstream configured (no remote, or the branch
    /// isn't tracking one) — see `Repo::ahead_behind`. Refreshed alongside
    /// `changed_files`.
    pub ahead_behind: Option<(usize, usize)>,
    pub changes_panel_open: bool,
    /// The Changes-panel row currently showing its confirm/cancel step for
    /// "Discard changes" — mirrors `ContextMenu::confirm_delete`'s two-step
    /// pattern for the file tree's Delete action, since discarding a file's
    /// changes is equally destructive and irreversible.
    pub pending_discard: Option<PathBuf>,
    /// `true` while the status bar's Problems dock panel is open, listing
    /// every diagnostic across all open files. Toggled by clicking the
    /// status bar's Problems indicator — see `status_bar.rs`.
    pub problems_panel_open: bool,
    /// Height of the Problems dock panel in logical pixels — same
    /// drag-handle idiom as `sidebar_width`/`chat_panel_width`, clamped to
    /// `[DOCK_PANEL_MIN_HEIGHT, DOCK_PANEL_MAX_HEIGHT]`. Persisted via
    /// `Settings` (see `chat_panel_width`'s own doc comment for why there
    /// rather than the per-project `Session`).
    pub problems_panel_height: f32,
    /// `true` while the Problems panel's resize handle is being dragged —
    /// mirrors `chat_resizing`.
    pub problems_panel_resizing: bool,
    /// `true` while the status bar's "Background Tasks" popover is open —
    /// a roll-up of the language server's status/progress, the file
    /// watcher, and git, for the visual-feedback pass (roadmap item 8).
    /// Not persisted: it's a transient popover, same as `overflow_open`.
    pub background_tasks_open: bool,
    /// `true` while the status bar's EOL (LF/CRLF) picker popover is open
    /// (roadmap item 9). Not persisted, same as `background_tasks_open`.
    pub eol_picker_open: bool,
    /// `true` while the status bar's language-mode picker popover is open
    /// (roadmap item 9). Not persisted, same as `background_tasks_open`.
    pub language_picker_open: bool,
    /// `true` while the status bar's encoding info popover is open (roadmap
    /// item 9) — `Document` only ever reads/writes UTF-8, so this is
    /// informational rather than a real picker. Not persisted, same as
    /// `background_tasks_open`.
    pub encoding_info_open: bool,
    /// `true` while the Locations dock panel is open — populated by either
    /// "Go to Definition" (when the server names more than one candidate)
    /// or "Find All References", both landing in the same panel; see
    /// `apply_locations`. Not persisted across sessions: a stale set of
    /// locations from a project that's since changed would be actively
    /// misleading, unlike the Problems panel's open/closed state.
    pub references_open: bool,
    /// Header text for the Locations panel (e.g. "References — 4 results")
    /// — set alongside `references_results` so the panel doesn't have to
    /// guess which of the two actions populated it.
    pub references_label: String,
    pub references_results: Vec<LocationEntry>,
    /// Height of the References/Locations dock panel — same idiom as
    /// `problems_panel_height`, its own `[DOCK_PANEL_MIN_HEIGHT,
    /// DOCK_PANEL_MAX_HEIGHT]`-clamped, `Settings`-persisted sibling.
    pub references_panel_height: f32,
    /// `true` while the References panel's resize handle is being dragged —
    /// mirrors `problems_panel_resizing`.
    pub references_panel_resizing: bool,
    /// When the most recent edit landed, or `None` when nothing is pending.
    /// Drives the `EditSettleTick` subscription, which only exists while
    /// this is `Some` — an unconditional tick would rebuild the entire view
    /// ten times a second forever (the same trap the search debounce
    /// documents).
    edit_settled_at: Option<Instant>,
    /// Files edited since the last settle, in first-edited order. Almost
    /// always one, but a fast tab switch mid-burst can leave two.
    pending_edits: Vec<PathBuf>,
    /// The live text in the search box — may be ahead of `search_last_query`
    /// while the user is still typing. Search is debounced (see
    /// `search_query_changed_at`) rather than run on every keystroke or
    /// gated on Enter: it starts automatically a short pause after typing
    /// stops, the same shape VSCode's search-as-you-type uses.
    pub search_query: String,
    /// When the search box was last edited, so `Message::SearchDebounceTick`
    /// can tell "the debounce window has elapsed" from "still typing" —
    /// `None` once a search has actually started for the current text (no
    /// point re-checking every tick after that).
    search_query_changed_at: Option<Instant>,
    /// `true` while a background search is in flight — drives the
    /// "Searching…" state in `search_view.rs`.
    pub search_in_progress: bool,
    /// Cancels the in-flight background search, if any, the moment a newer
    /// one starts (`start_search`) — see its doc for what "cancel" can and
    /// can't actually guarantee here.
    search_task_handle: Option<iced::task::Handle>,
    /// The query `search_results` actually reflects, i.e. the query as of
    /// the last completed search. Compared against `search_query` in
    /// `search_view.rs` so a not-yet-searched edit doesn't show stale
    /// results, or a misleading "No matches for {query}" for a query that
    /// was never actually searched.
    pub search_last_query: String,
    pub search_results: Vec<SearchResult>,
    pub search_elapsed: Duration,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    /// The `#query` text a `LspCommand::WorkspaceSymbol` request was last
    /// sent for — compared against `palette_query`'s own `#`-stripped
    /// suffix both to dedupe (typing the same text back doesn't re-request)
    /// and, in `LspEvent::WorkspaceSymbols`' handler, to drop a stale
    /// response for a query the user has since changed. Same "last query
    /// actually reflected" role `search_last_query` plays for the sidebar's
    /// own search-as-you-type.
    pub workspace_symbol_query: String,
    /// The results `filtered_palette_entries` turns into `#query` mode's
    /// palette rows — see `workspace_symbol_query`.
    pub workspace_symbol_results: Vec<lsp::SymbolEntry>,
    /// `Ctrl`/`Cmd`+`E` quick-open (roadmap item 17) — most-recent-first,
    /// deduped list of every file activated this session, closed tabs
    /// included (unlike `tab_last_activated`, never pruned on close). See
    /// `editor::touch_tab_mru`, the single place this gets updated.
    pub recent_files: Vec<PathBuf>,
    pub quick_open_open: bool,
    pub quick_open_query: String,
    pub quick_open_selected: usize,
    /// What the quick-open overlay lists — recent files (`Cmd+E`), every
    /// project file (`; f`) or open buffers (`\\`). Back to `Recent`
    /// whenever the overlay closes.
    pub quick_open_scope: QuickOpenScope,
    /// The leader-key sequence in progress (`Ctrl+Space` then keys) — see
    /// `leader.rs` / `crate::keymap`. `None` outside one.
    pub leader: Option<LeaderState>,
    /// Which editor pane leader actions target — the last one clicked or
    /// focused with `s h`/`s l`. See `leader_pane`.
    pub active_pane: Pane,
    /// A pending "this pane takes keyboard focus" request, generation-
    /// tagged so each canvas applies it exactly once — see
    /// `EditorCanvas::focus_request`.
    pub focus_request: Option<(Pane, u64)>,
    pub focus_request_gen: u64,
    /// mini.diff's overlay (`g d`): changed lines tinted in the editor body
    /// with the `HEAD` text they replaced shown alongside.
    pub diff_overlay: bool,
    /// What `; ;` reopens.
    pub last_picker: Option<Picker>,
    /// The most recent in-buffer find query (Ctrl+F/`FindState::query`),
    /// persisted per-project (`session::Session`) so reopening the project
    /// and pressing Ctrl+F again doesn't start from empty. Only ever a
    /// fallback: opening find with an active selection still prefills from
    /// that selection first, same as today — this only fills the gap where
    /// there's nothing selected.
    pub last_find_query: String,
    pub settings_open: bool,
    pub settings_category: SettingsCategory,
    pub density: Density,
    pub problem_lens_enabled: bool,
    /// Whitespace-only line changes count as `Equal` (git `-w` semantics)
    /// rather than `Modified`/`Added`/`Removed` when set — see
    /// `recompute_diff_for`. A global diff-computation setting, not just a
    /// diff-view rendering toggle: turning it on also clears the editor
    /// gutter's whitespace-only revert markers for every open file, not
    /// just whichever one's `Diff` tab happens to be open. Not persisted —
    /// always starts back at `false` (exact whitespace), same as
    /// `word_wrap`'s sibling toggles below.
    pub diff_ignore_whitespace: bool,
    /// Unified (default) or side-by-side — `diff_view.rs`'s own toolbar
    /// toggle. Global rather than per-tab: flipping it while looking at one
    /// file's diff should show every other diff the same way without
    /// having to flip it again. Not persisted, same as
    /// `diff_ignore_whitespace`.
    pub diff_view_mode: DiffViewMode,
    /// Gates the file tree's per-file `ChangeKind` badges (`sidebar.rs`).
    /// Doesn't affect the separate "CHANGES" panel, which has its own
    /// collapse toggle.
    pub git_status_in_tree: bool,
    /// Gates the file tree walk (`fs_tree::walk`) itself: when off (the
    /// default), dotfiles/dot-dirs and `fs_tree::SKIP_DIRS` (`.git`,
    /// `target`, `node_modules`, …) are omitted from `state.tree`; when on,
    /// every entry shows. Toggling it re-walks via `refresh_tree`.
    pub show_hidden_files: bool,
    /// When on, every dirty open file is saved as soon as the app window
    /// loses focus (see `Message::WindowUnfocused`). Off by default —
    /// unlike the other toggles in this struct, this one silently writes to
    /// disk, so it shouldn't turn on a new behavior nobody asked for.
    pub save_on_focus_loss: bool,
    /// Auto-saves every dirty open file on a fixed timer (roadmap item 20's
    /// "or on timer") — `0` (the default) disables it entirely, otherwise
    /// the number of seconds between ticks (`Message::AutosaveTick`, gated
    /// in `subscription()` on this being nonzero). Independent of
    /// `save_on_focus_loss`: either, both, or neither can be on.
    pub autosave_interval_secs: u32,
    pub editor_font_size: f32,
    /// Multiplies every chrome text size (sidebar, tabs, status bar, title
    /// bar, palette, settings, toasts). Independent of `editor_font_size` —
    /// see `text_scale`.
    pub ui_font_scale: f32,
    /// Multiplies the Markdown preview's base text size
    /// (`markdown_view.rs::view`) — independent of both `editor_font_size`
    /// (the plain-text `code_area` the preview replaces) and `ui_font_scale`
    /// (chrome only, never the previewed document).
    pub markdown_preview_zoom: f32,
    /// Spaces inserted per `Tab`/removed per `Shift+Tab` — see
    /// `EditorState::indent`/`dedent`.
    pub tab_size: u8,
    /// Gates the gutter's per-line number text (`editor_canvas.rs`'s
    /// `draw`) — the gutter itself (git-diff marks, revert clicks) stays
    /// regardless, since those aren't "line numbers".
    pub show_line_numbers: bool,
    /// Off by default (matching `Settings::default()`). When on, a buffer
    /// line wider than the editor pane renders as several visual rows
    /// instead of scrolling sideways — see `editor_canvas::wrap_row_starts`
    /// for the wrapping itself and `EditorCanvas::word_wrap`'s own doc
    /// comment for why `draw`/`hit_test` share one code path with the
    /// unwrapped case rather than branching throughout.
    pub word_wrap: bool,
    /// Roadmap item 15: rainbow bracket-pair colorization by nesting depth —
    /// see `devscribe_core::bracket::bracket_depths` and
    /// `EditorCanvas::bracket_depths`.
    pub bracket_pair_colorization: bool,
    /// Language ids with inline type hints (roadmap item 13) turned off —
    /// see `settings::Settings::inlay_hints_disabled_languages`'s own doc
    /// comment for why this is a blocklist.
    pub inlay_hints_disabled_languages: std::collections::BTreeSet<String>,
    pub toasts: Vec<Toast>,
    next_toast_id: u64,
    /// Non-`None` while the sidebar tree has an inline new-file/new-folder/
    /// rename draft open. See `Draft`.
    pub draft: Option<Draft>,
    /// Non-`None` while the tree's right-click context menu is open.
    pub ctx_menu: Option<ContextMenu>,
    /// Non-`None` while the editor canvas's right-click code-actions menu
    /// (Rename Symbol, Go to Definition, Find All References, Search
    /// Symbol in Project) is open — distinct from `ctx_menu`, the sidebar
    /// tree's own. Primary-pane-only, like the LSP-assisted interactions it
    /// exposes (see `Pane`'s own doc comment) — `editor_canvas.rs` only
    /// ever opens this from a right-click on that pane.
    pub editor_ctx_menu: Option<EditorContextMenu>,
    /// Non-`None` while the "Rename Symbol" prompt is open — a small
    /// floating `text_input`, not a full modal, seeded with
    /// `EditorState::word_at` so renaming a symbol doesn't require
    /// retyping its whole name for the common case of only changing part
    /// of it.
    pub rename_prompt: Option<RenamePrompt>,
    /// The single current "flash" confirmation pill, if any. See `Flash`.
    pub flash: Option<Flash>,
    /// LIFO stack of tabs closed via `Message::CloseTab`/`CloseActiveTab`/
    /// `CloseOtherTabs` (not tabs closed only as a side effect, e.g. a
    /// `Diff` tab auto-closed with its backing `File` tab) — `ReopenClosedTab`
    /// pops and reopens the most recent. Capped at `MAX_CLOSED_TABS`.
    pub closed_tabs: Vec<TabKey>,
    /// `File` tabs (by path) protected from `Message::CloseTab`/`CloseActiveTab`/
    /// `CloseOtherTabs` — see `close_tab_unless_pinned`. Only ever a closure
    /// guard, not a reordering: a pinned tab stays wherever it already sits
    /// in `open_tabs`/the tab bar rather than jumping to the front. `Diff`/
    /// `Search`/`Chat` tabs are never pinnable — `is_tab_pinned` is always
    /// `false` for them.
    pub pinned_tabs: std::collections::HashSet<PathBuf>,
    /// Bumped by `touch_tab_mru` every time a tab becomes active through
    /// deliberate navigation — the "clock" `tab_last_activated`'s values are
    /// measured against, so recency only ever needs a `u64` compare, not
    /// timestamps.
    pub tab_activation_seq: u64,
    /// When each `TabKey` was last activated (`tab_activation_seq`'s value
    /// at that moment) — drives the Ctrl+Tab switcher's most-recent-first
    /// ordering (`tab_switcher_entries`). A tab with no entry here (never
    /// explicitly switched to, only ever cycled past) sorts as oldest.
    pub tab_last_activated: std::collections::HashMap<TabKey, u64>,
    /// `TabKey -> when a just-created `File`/`Diff` tab's slide-in animation
    /// started (`ui::tab_bar::TAB_ANIM_DURATION`) — read by `tab_bar::view`
    /// to shrink a leading spacer down to nothing, then pruned by
    /// `Message::TabAnimTick` once elapsed. Absent for any tab that's
    /// already settled, including every tab restored at startup — only one
    /// opened via a live `Message` during this session animates.
    pub tab_opening: std::collections::HashMap<TabKey, Instant>,
    /// A just-closed tab's label, fading out in place at the end of the tab
    /// bar — captured in `close_tab` right before the real removal, since
    /// the tab (and its `EditorState`) is already gone by the time this
    /// renders. Pruned by `Message::TabAnimTick` once fully faded.
    pub tab_closing_ghosts: Vec<ClosingTabGhost>,
    /// Monotonic counter for naming untitled buffers ("Untitled-1",
    /// "Untitled-2", ...) — see `begin_untitled_buffer`. Never reused, even
    /// after the tab closes, so two buffers can never end up with the same
    /// name/identity.
    next_untitled_id: u64,
    /// `(hovered tab, when the hover started)` — drives the tab bar's hover
    /// preview dwell timer (`TAB_PREVIEW_DWELL` in `ui::tab_bar`), the same
    /// shape as `EditorState::hover_pending`. `None` whenever the mouse
    /// isn't currently resting on a tab.
    pub tab_hover: Option<(TabKey, Instant)>,
    /// Non-`None` while the Ctrl+Tab quick switcher overlay (roadmap item 2)
    /// is showing.
    pub tab_switcher: Option<TabSwitcherState>,
    /// `(hovered breadcrumb's index into the current crumb trail, when the
    /// hover started)` — drives the breadcrumb strip's hover-context
    /// tooltip dwell timer (roadmap item 10), same shape as `tab_hover`.
    /// An index rather than an id: crumbs have no identity of their own
    /// (they're recomputed fresh every `view()` from the cursor position),
    /// but the index is stable for as long as the mouse stays over the same
    /// segment, which is all a dwell timer needs.
    pub breadcrumb_hover: Option<(usize, Instant)>,
    /// The id of the main, full-chrome window opened at boot — see
    /// `main::boot`. `Message::WindowClosed` compares against this to tell
    /// "the app is quitting" (returns `iced::exit()`) from "just a solo
    /// window went away" (only removes that one `solo_windows` entry); also
    /// gates `WindowResized`, so a solo window's own size never clobbers
    /// `window_width`/`window_height` (those drive the *main* window's own
    /// chat-panel-resize and context-menu-clamp math). `None` only for the
    /// instant between `State::default()` and `boot()` setting it.
    pub main_window_id: Option<iced::window::Id>,
    /// Every currently open "solo" window — see `Message::OpenInNewWindow` —
    /// keyed by its own window id. Each entry's file is also a normal tab in
    /// `open_tabs` (opened via `ensure_file_open`, same as any other
    /// background tab), so the document/diagnostics/highlighting/undo
    /// history/LSP connection are all the exact same shared `EditorState`
    /// that tab uses; `SoloWindow::view` is the one part that isn't shared —
    /// see `Pane::Solo`/`with_solo_view`. This map exists so `main::view`/
    /// `title` can tell a solo window's id apart from the main one and route
    /// it to `ui::solo_window::view` instead of the full `ui::shell::view`.
    /// An entry is removed the moment that window reports
    /// `Message::WindowClosed` — closing a solo window never touches its
    /// `open_tabs` entry, so the file stays open in the main window exactly
    /// as if it'd never gone solo.
    pub solo_windows: std::collections::HashMap<iced::window::Id, SoloWindow>,
}

/// A snapshot of the open tabs (most-recently-activated first — see
/// `tab_switcher_entries`) taken the moment the Ctrl+Tab switcher opens, plus
/// which entry is currently highlighted — further Ctrl+Tab/Ctrl+Shift+Tab
/// presses just move `selected` through this same fixed list rather than
/// re-deriving it (and potentially reordering mid-cycle) on every step.
#[derive(Debug, Clone)]
pub struct TabSwitcherState {
    pub entries: Vec<TabKey>,
    pub selected: usize,
}

const MAX_CLOSED_TABS: usize = 20;

/// How long a tab's open/close animation runs — `ui::tab_bar::view` reads
/// this to compute a slide-in/fade-out progress fraction; `TabAnimTick`'s
/// handler reads it to know when an entry is done and can be pruned. Short
/// enough to never feel like it's in the way of actually using the tab.
pub const TAB_ANIM_DURATION: Duration = Duration::from_millis(160);
/// How far (in logical pixels) a newly-opened tab's leading spacer starts
/// before shrinking to 0 over `TAB_ANIM_DURATION` — see `tab_opening`.
pub const TAB_SLIDE_PX: f32 = 28.0;

pub const EDITOR_FONT_SIZE_MIN: f32 = 10.0;
pub const EDITOR_FONT_SIZE_MAX: f32 = 24.0;
pub const EDITOR_FONT_SIZE_DEFAULT: f32 = 13.0;
pub const EDITOR_FONT_SIZE_STEP: f32 = 1.0;

pub const UI_FONT_SCALE_MIN: f32 = 0.8;
pub const UI_FONT_SCALE_MAX: f32 = 1.5;
pub const UI_FONT_SCALE_DEFAULT: f32 = 1.0;
pub const UI_FONT_SCALE_STEP: f32 = 0.1;

pub const MARKDOWN_PREVIEW_ZOOM_MIN: f32 = 0.6;
pub const MARKDOWN_PREVIEW_ZOOM_MAX: f32 = 2.0;
pub const MARKDOWN_PREVIEW_ZOOM_DEFAULT: f32 = 1.0;
pub const MARKDOWN_PREVIEW_ZOOM_STEP: f32 = 0.1;

pub const TAB_SIZE_MIN: u8 = 2;
pub const TAB_SIZE_MAX: u8 = 8;
pub const TAB_SIZE_DEFAULT: u8 = 4;
pub const TAB_SIZE_STEP: u8 = 2;

/// The persisted settings (`settings::save`, written by `persist_settings`
/// on every settings-changing message), or defaults for whatever wasn't
/// there yet. Global, not project-scoped, so this is independent of
/// `startup()`/`Startup` above.
#[cfg(not(test))]
fn startup_settings() -> settings::Settings {
    settings::load()
}

/// Never reads the real `~/.config/devscribe/settings.json` — same reason
/// `startup()`'s test build never reads `recent_projects.json`: every test
/// that constructs `State::default()` would otherwise depend on whatever
/// settings this machine's user last picked in the real app.
#[cfg(test)]
fn startup_settings() -> settings::Settings {
    settings::Settings::default()
}

impl Default for State {
    fn default() -> Self {
        let settings = startup_settings();
        let Startup { welcome_open, root, snapshot, repo, recent_projects, welcome_rows } = startup(settings.show_hidden_files);

        let mut state = Self {
            theme_mode: settings.theme_mode,
            accent: settings.accent,
            custom_accent: settings.custom_accent,
            high_contrast: settings.high_contrast,
            syntax_theme: settings.syntax_theme,
            syntax_theme_background: settings.syntax_theme_background,
            italic_syntax: settings.italic_syntax,
            relative_line_numbers: settings.relative_line_numbers,
            todo_highlights: settings.todo_highlights,
            color_previews: settings.color_previews,
            follow_wallpaper: settings.follow_wallpaper,
            wallpaper_syntax: settings.wallpaper_syntax,
            // Read synchronously (a ~6KB local file) so the first frame
            // already has the wallpaper colors instead of flashing the
            // fallback theme until the watcher's first message lands.
            wallpaper_scheme: if settings.follow_wallpaper { load_wallpaper_scheme() } else { None },
            custom_accent_draft: settings.custom_accent.unwrap_or((124, 156, 224)),
            theme_preview: None,
            open_tabs: Vec::new(),
            active_tab: None,
            split_tab: None,
            split_primary_width: SPLIT_DEFAULT_WIDTH,
            split_resizing: false,
            restoring_session: false,
            chat_mode: settings.chat_mode,
            chat_tab_open: false,
            chat_panel_width: settings.chat_panel_width,
            chat_resizing: false,
            chat_restart_token: 0,
            chat_session_id: claude_agent::new_session_id(),
            chat_sessions: Vec::new(),
            chat_sessions_open: false,
            chat_session_filter: String::new(),
            chat_view_menu_open: false,
            chat_actions_open: false,
            chat_pinned_to_bottom: true,
            chat_thinking_enabled: false,
            chat_shell_access_enabled: false,
            // Matches the behavior this app has always had before mode
            // selection existed at all — every prior end-to-end test was
            // built and verified against "ask for every Edit/Write", so
            // that stays the default rather than silently becoming more
            // permissive under this change.
            chat_permission_mode: PermissionMode::Manual,
            chat_provider: ChatProvider::Claude,
            chat: ChatThread::default(),
            window_width: 1280.0,
            window_height: 800.0,
            mouse_pos: iced::Point::ORIGIN,
            projects_open: false,
            overflow_open: false,
            sidebar_collapsed: false,
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            sidebar_resizing: false,
            welcome_open,
            recent_projects,
            welcome_rows,
            loading_project: None,
            pending_project_open: None,
            pending_solo_open: None,
            root,
            tree: snapshot.tree,
            collapsed_dirs: snapshot.collapsed_dirs,
            caret_visible: true,
            lsp_status: LspStatus::default(),
            lsp_progress: std::collections::BTreeMap::new(),
            lsp_sender: None,
            lsp_enabled: settings.lsp_enabled,
            lsp_restart_token: 0,
            rust_analyzer_low_memory: settings.rust_analyzer_low_memory,
            copilot_completion_status: CopilotCompletionStatus::default(),
            copilot_completion_sender: None,
            copilot_inline_enabled: settings.copilot_inline_enabled,
            copilot_completion_restart_token: 0,
            repo,
            changed_files: snapshot.changed_files,
            ahead_behind: snapshot.ahead_behind,
            changes_panel_open: false,
            pending_discard: None,
            problems_panel_open: false,
            problems_panel_height: settings.problems_panel_height,
            problems_panel_resizing: false,
            background_tasks_open: false,
            eol_picker_open: false,
            language_picker_open: false,
            encoding_info_open: false,
            references_open: false,
            references_label: String::new(),
            references_results: Vec::new(),
            references_panel_height: settings.references_panel_height,
            references_panel_resizing: false,
            edit_settled_at: None,
            pending_edits: Vec::new(),
            search_query: String::new(),
            search_query_changed_at: None,
            search_in_progress: false,
            search_task_handle: None,
            search_last_query: String::new(),
            search_results: Vec::new(),
            search_elapsed: Duration::ZERO,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            workspace_symbol_query: String::new(),
            workspace_symbol_results: Vec::new(),
            recent_files: Vec::new(),
            quick_open_open: false,
            quick_open_query: String::new(),
            quick_open_selected: 0,
            quick_open_scope: QuickOpenScope::Recent,
            leader: None,
            active_pane: Pane::Primary,
            focus_request: None,
            focus_request_gen: 0,
            diff_overlay: false,
            last_picker: None,
            last_find_query: String::new(),
            settings_open: false,
            settings_category: SettingsCategory::default(),
            git_status_in_tree: settings.git_status_in_tree,
            show_hidden_files: settings.show_hidden_files,
            save_on_focus_loss: settings.save_on_focus_loss,
            autosave_interval_secs: settings.autosave_interval_secs,
            density: settings.density,
            problem_lens_enabled: settings.problem_lens_enabled,
            diff_ignore_whitespace: false,
            diff_view_mode: DiffViewMode::default(),
            editor_font_size: settings.editor_font_size,
            ui_font_scale: settings.ui_font_scale,
            markdown_preview_zoom: settings.markdown_preview_zoom,
            tab_size: settings.tab_size,
            show_line_numbers: settings.show_line_numbers,
            word_wrap: settings.word_wrap,
            bracket_pair_colorization: settings.bracket_pair_colorization,
            inlay_hints_disabled_languages: settings.inlay_hints_disabled_languages,
            toasts: Vec::new(),
            next_toast_id: 0,
            draft: None,
            ctx_menu: None,
            editor_ctx_menu: None,
            rename_prompt: None,
            flash: None,
            closed_tabs: Vec::new(),
            pinned_tabs: std::collections::HashSet::new(),
            tab_activation_seq: 0,
            tab_last_activated: std::collections::HashMap::new(),
            tab_opening: std::collections::HashMap::new(),
            tab_closing_ghosts: Vec::new(),
            next_untitled_id: 0,
            tab_hover: None,
            tab_switcher: None,
            breadcrumb_hover: None,
            main_window_id: None,
            solo_windows: std::collections::HashMap::new(),
        };

        if !state.welcome_open {
            restore_session(&mut state);
        }
        state
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    SetThemeMode(ThemeMode),
    SetAccent(Accent),
    /// Commits a custom accent RGB color (roadmap item 11's color picker),
    /// overriding whichever preset `accent` names — see
    /// `theme::palette_custom`.
    SetCustomAccent(u8, u8, u8),
    /// "Reset to preset" — drops `custom_accent` back to `None`, so
    /// `accent`'s own built-in ramp applies again.
    ClearCustomAccent,
    /// Dragged one of the custom-color picker's RGB sliders — updates
    /// `custom_accent_draft` and live-previews it (`theme_preview`),
    /// without committing (see `custom_accent_draft`'s own doc comment).
    AdjustCustomAccentDraft(u8, u8, u8),
    ToggleHighContrast,
    /// Hovering a theme-mode/accent-preset/custom-color swatch in the
    /// settings panel, or dragging its RGB sliders — live-previews that
    /// choice everywhere (`State::theme_preview`) without committing it.
    /// Roadmap item 11.
    PreviewTheme(ThemePreview),
    /// The mouse left the swatch/slider being previewed, or the settings
    /// panel closed — reverts to the committed theme.
    ClearThemePreview,
    SelectOpenTab(TabKey),
    CloseTab(TabKey),
    CloseActiveTab,
    /// Pins/unpins a `File` tab (see `State::pinned_tabs`) — a no-op for
    /// any other `TabKey` variant. Fired by a tab's own pin-glyph button
    /// (unpin) and the tab-bar overflow menu's "Pin Tab"/"Unpin Tab" row
    /// (pin/unpin the active tab).
    ToggleTabPinned(TabKey),
    FocusSearchTab,
    ToggleProjects,
    ToggleOverflow,
    CollapseSidebar,
    ExpandSidebar,
    /// Pressed the sidebar's edge resize handle.
    SidebarResizeStarted,
    /// Cursor moved while resizing — carries the cursor's window-space X
    /// position, which becomes the new sidebar width directly (the handle
    /// sits flush against the sidebar's right edge at X == 0).
    SidebarResizeDragged(f32),
    SidebarResizeEnded,
    /// Pressed the split pane's own divider/resize handle.
    SplitResizeStarted,
    /// Cursor moved while resizing the split — carries the cursor's raw
    /// window-space X position (like `SidebarResizeDragged`'s), which the
    /// handler turns into a primary-pane width by subtracting how far the
    /// content area itself starts from the window's left edge (past the
    /// sidebar and its own resize handle, if not collapsed) — unlike the
    /// sidebar, this handle doesn't sit flush against the window edge.
    SplitResizeDragged(f32),
    SplitResizeEnded,
    ToggleChangesPanel,
    /// Clicked the status bar's Problems indicator — see
    /// `State::problems_panel_open`.
    ToggleProblemsPanel,
    /// Pressed the Problems dock panel's own top-edge resize handle.
    ProblemsPanelResizeStarted,
    /// Cursor moved while resizing — carries the cursor's raw window-space Y
    /// position, which the handler turns into a panel height by subtracting
    /// it from wherever the panel's own bottom edge sits (the status bar,
    /// or the References panel's own current height on top of that if it's
    /// also open beneath this one) — this handle doesn't sit flush against
    /// any window edge, same reasoning as `SplitResizeDragged`'s own.
    ProblemsPanelResizeDragged(f32),
    ProblemsPanelResizeEnded,
    /// Clicked the status bar's language-server indicator — opens the
    /// "Background Tasks" popover (`State::background_tasks_open`).
    ToggleBackgroundTasks,
    /// Clicked the status bar's EOL (LF/CRLF) indicator.
    ToggleEolPicker,
    /// Picked a target from the EOL picker — see `EditorState::convert_eol`.
    ConvertEol(Eol),
    /// Clicked the status bar's language-mode indicator.
    ToggleLanguagePicker,
    /// Picked a language from the language-mode picker — see
    /// `EditorState::set_language`.
    SetEditorLanguage(Option<syntax::Language>),
    /// Clicked the status bar's encoding indicator.
    ToggleEncodingInfo,
    /// Clicked a diagnostic row in the Problems dock panel — opens (or
    /// focuses) `path` and moves the cursor to the diagnostic's start
    /// position, same as clicking a location in any other editor's problems
    /// list.
    OpenDiagnosticAt(PathBuf, CursorPos),
    /// Opens the panel if closed (docked), closes it if it's presented any
    /// other way — mirrors the title-bar button's old `ToggleAssist`
    /// behavior, and the mockup's own `toggleChat`.
    ChatToggle,
    /// `⇧⌘I` — opens the chat panel if it isn't active yet (same as
    /// `ChatToggle`'s "closed" branch) and always focuses the composer,
    /// unlike `ChatToggle` which closes an already-open panel instead.
    /// "Focus chat" (chat-panel UX pass, item 6).
    ChatFocus,
    /// Opens or closes the header's "View" popup — see
    /// `State::chat_view_menu_open`'s own doc comment.
    ChatToggleViewMenu,
    ChatDock,
    ChatCollapse,
    /// "Open as tab" — see `TabKey::Chat`/`chat_is_active`.
    ChatOpenTab,
    /// Leaves tab presentation and returns to the docked panel.
    ChatDockFromTab,
    /// The chat tab's own × — unlike `ChatDockFromTab`, this closes the
    /// panel outright rather than re-docking it (matches the mockup: its
    /// tab-bar close handler only clears `chatTabOpen`, leaving `chatMode`
    /// wherever it already was — `Closed`, since opening as a tab set it
    /// there).
    ChatCloseTab,
    /// Enter (or the input bar's send action) — submits `state.chat.input`
    /// as a new turn and clears the draft.
    ChatSubmit,
    /// The composer's Stop button, shown in place of Send while
    /// `ChatThread::turn_active` — asks the running session to abort the
    /// in-flight turn. See `stop_chat_turn`.
    ChatStop,
    /// Sends `String` as a complete new turn, bypassing the draft entirely —
    /// the empty thread's starter prompts (`ask_about_file_prompt`,
    /// `SUMMARIZE_PROJECT_PROMPT`, `fix_bug_prompt`) and the continuation
    /// row's "Retry"/"Regenerate"/"Continue" (chat-panel UX pass, items 7
    /// and 8). A no-op with no live session.
    ChatSendPrompt(String),
    /// "Try again" on the empty thread's failure state — bumps
    /// `chat_restart_token` to force the worker to respawn (see its own doc
    /// comment: reserved for exactly this since it was added).
    ChatRetryConnection,
    /// An event from the running `claude` subprocess (see `chat_worker`).
    Chat(ClaudeEvent),
    ChatApprovePermission(String),
    ChatDenyPermission(String),
    /// Expands/collapses a `permission_card`'s truncated diff preview — see
    /// `ChatThread::expanded_tools`.
    ChatToggleToolExpanded(String),
    /// Copies raw text to the system clipboard — a chat message (an operator
    /// prompt or a settled assistant reply, see `operator_row`/`assistant_row`'s
    /// own "Copy" buttons) or a previewed Markdown document's raw source
    /// (`markdown_view`'s "Copy" badge, standing in for the text selection
    /// iced's `rich_text` preview renderer doesn't support). Same
    /// `push_flash` confirmation as `CopyPath`.
    CopyText(String),
    /// "Edit" on a past operator message — reloads its text into the
    /// composer, ready to tweak and resend (see the handler's own doc
    /// comment on why this can't rewrite the transcript itself).
    ChatEditMessage(String),
    /// Pressed the chat panel's edge resize handle.
    ChatResizeStarted,
    /// Cursor moved while resizing — carries the cursor's window-space X
    /// position; the new width is `window_width - x` since the handle sits
    /// on the panel's *left* edge (the panel itself is docked to the right).
    ChatResizeDragged(f32),
    ChatResizeEnded,
    /// The message list's own `on_scroll` — carries how many pixels the
    /// viewport currently sits above the true bottom
    /// (`Viewport::absolute_offset_reversed().y`, `0.0` exactly at the
    /// bottom). Drives `State::chat_pinned_to_bottom`.
    ChatScrolled(f32),
    /// Starts a genuinely fresh session (new random id — see
    /// `claude_agent::new_session_id`), replacing whatever session was
    /// active. The old one isn't lost: it's still on disk, and will show
    /// up in the session list next time it's opened.
    ChatNewSession,
    /// Switches to an existing session by id, picked from `state.chat_sessions`.
    ChatResumeSession(String),
    /// Opens/closes the session-picker list. Opening kicks off a
    /// background scan (`claude_agent::list_sessions`) — see
    /// `start_loading_chat_sessions`.
    ChatToggleSessions,
    ChatSessionsLoaded(Vec<claude_agent::SessionSummary>),
    /// The sessions picker's search box (`session_list_view`) — filters
    /// `state.chat_sessions` by title as the user types.
    ChatSessionFilterChanged(String),
    /// The chat panel's "Load earlier messages" row — only shown while
    /// `state.chat.history_truncated`. Kicks off `load_earlier_chat_history`,
    /// same background-task shape as `ChatToggleSessions`.
    LoadEarlierChatHistory,
    ChatFullHistoryLoaded(Vec<ClaudeEvent>),
    /// Switches the permission mode (Manual/Auto-Edit/Plan/Auto) — respawns
    /// the worker (see `State::chat_permission_mode`'s own doc comment),
    /// resuming the same session under the new mode.
    ChatSetPermissionMode(PermissionMode),
    /// Switches which backend the panel talks to (see `ChatProvider`) —
    /// respawns the worker under the new provider, same as
    /// `ChatSetPermissionMode`.
    ChatSetProvider(ChatProvider),
    /// Opens a real terminal running `claude` so the human can complete
    /// `/design-login` (or anything else that genuinely needs an
    /// interactive TTY) — nothing headless, this session included, can do
    /// that flow itself. See `launch_terminal_running_claude`.
    ChatLaunchDesignLogin,
    /// Opens or closes the input bar's "+" Actions popup — see
    /// `State::chat_actions_open`'s own doc comment.
    ChatToggleActions,
    /// "Attach file…" — opens a native file dialog rooted at the project;
    /// the chosen file (anywhere on disk) is mentioned by its absolute
    /// path. See `Message::ChatFileDialogResult`.
    ChatAttachFileDialog,
    /// "Mention file from this project…" — same dialog as
    /// `ChatAttachFileDialog`, but the chosen file is mentioned relative to
    /// `State::root` when it's actually inside the project.
    ChatMentionFileDialog,
    /// A file was (or wasn't) chosen from either dialog above — `bool` is
    /// whether to mention it relative to the project root (`true`,
    /// `ChatMentionFileDialog`) or by absolute path (`false`,
    /// `ChatAttachFileDialog`). `None` means the dialog was cancelled.
    ChatFileDialogResult(Option<PathBuf>, bool),
    /// "Current file" quick action — mentions the active tab's file with no
    /// file-picker round-trip. See `insert_current_file_context`.
    ChatMentionCurrentFile,
    /// "Selected text" quick action — folds the active editor's selection
    /// into the draft as a fenced code block. See `insert_selection_context`.
    ChatMentionSelection,
    /// "Active symbol" quick action — names the innermost enclosing
    /// function/type at the cursor. See `insert_active_symbol_context`.
    ChatMentionActiveSymbol,
    /// "Project root" quick action — names the open project. See
    /// `insert_project_root_context`.
    ChatMentionProjectRoot,
    /// "Switch model…" — sends `/model` (with no argument), which `claude`
    /// answers in place with the current model and how to change it,
    /// rather than DevScribe guessing at available model names itself.
    ChatShowModel,
    /// "Account & usage…" — sends `/usage`.
    ChatShowUsage,
    /// The "Thinking" toggle — flips `State::chat_thinking_enabled` and
    /// sends `/effort high` or `/effort auto` accordingly.
    ChatToggleThinking,
    /// The "Shell Access" toggle — flips
    /// `State::chat_shell_access_enabled`. Unlike `ChatToggleThinking`,
    /// there's no live slash-command for this: `--disallowedTools`/the
    /// permission-hook matcher are spawn-time settings, so this relies on
    /// the field being part of `chat_worker`'s subscription key to take
    /// effect (a respawn, not an in-place command).
    ChatToggleShellAccess,
    /// Multi-line input bar: cursor movement, selection, typing — see
    /// `iced::widget::text_editor`. Plain Enter is intercepted separately
    /// (see `chat_panel::input_bar`'s `key_binding`) to submit instead of
    /// inserting a newline; Shift+Enter falls through to here as normal.
    ChatInputAction(iced::widget::text_editor::Action),
    /// Mouse/keyboard selection inside a transcript bubble's
    /// `ChatThread::message_content` slot (see `chat_panel::selectable_text`)
    /// — `usize` is that message's index into both `ChatThread::messages`
    /// and `message_content`, kept in lockstep by
    /// `chat::sync_message_content`. Only ever applies non-`is_edit()`
    /// actions (selection/cursor motion/copy) — see this message's own
    /// handler — since a transcript bubble is read-only, not a second
    /// composer.
    ChatMessageSelect(usize, iced::widget::text_editor::Action),
    /// Opens (or focuses) a diff tab for `path`, from a sidebar Changes row.
    /// Distinct from `PaletteAction::ViewDiffOfActiveFile`, which only ever
    /// targets the currently active tab.
    OpenDiffFor(PathBuf),
    /// Global `⇧⌘D` — see `PaletteAction::ViewWorkingTreeDiff`, which this
    /// shares a handler with.
    ViewWorkingTreeDiff,
    SelectFile(PathBuf),
    /// A sidebar click on an image file (`fs_tree::is_image`) — handed to
    /// the OS's default image viewer instead of `SelectFile`'s "open as a
    /// tab," since there's nothing useful `Document::open` could show for
    /// binary image formats anyway. See `sidebar::open_file_externally`.
    OpenImageExternally(PathBuf),
    /// Every field below tagged `pane: Pane` is published by an
    /// `EditorCanvas` instance (`shell.rs`'s `code_area`, one per pane) —
    /// see `Pane`'s own doc comment for why the tag exists at all.
    EditorInsertText { text: String, pane: Pane },
    /// A single physical keystroke's character, routed separately from
    /// `EditorInsertText` so auto-pairing (`EditorState::type_char`) only
    /// ever sees live typing — paste (`EditorPasteWithText`) and generated
    /// text (Enter's `"\n"`, Tab-as-indent's four spaces) go through
    /// `EditorInsertText` instead and are never candidates for pairing.
    EditorTypeChar { ch: char, pane: Pane },
    EditorBackspace { pane: Pane },
    EditorDelete { pane: Pane },
    /// `Tab` — block-indents a multi-line selection, else inserts four
    /// spaces at the cursor. See `EditorState::indent`.
    EditorIndent { pane: Pane },
    /// `Shift+Tab` — see `EditorState::dedent`.
    EditorDedent { pane: Pane },
    /// `Ctrl+/` — see `EditorState::toggle_comment`.
    EditorToggleComment { pane: Pane },
    /// The command palette's/editor context menu's "Organize Imports"
    /// (roadmap item 14) — see `EditorState::organize_imports`. Always acts
    /// on the primary pane's active file, same as `BeginRenameSymbol` and
    /// the rest of the context menu's own actions.
    OrganizeImports,
    /// The command palette's "Remove Unused Imports" quick-fix (roadmap
    /// item 14) — see `EditorState::remove_unused_imports`.
    RemoveUnusedImports,
    EditorMove { dir: Direction, extend: bool, pane: Pane },
    /// A left-button press or drag-move over the canvas — also the plain
    /// (non-double/triple) click path. `extend: true` both for shift-click
    /// and for every drag-move after the initial press, so a mouse drag
    /// just keeps calling `EditorState::click`, which is exactly
    /// `extend`'s existing shift-click behavior (see `EditorCanvas::update`).
    EditorClick { line: usize, col: usize, extend: bool, pane: Pane },
    /// Double-click — selects the word (or punctuation/whitespace run) under
    /// the click.
    EditorSelectWord { line: usize, col: usize, pane: Pane },
    /// Triple-click — selects the whole line.
    EditorSelectLine { line: usize, pane: Pane },
    /// `Ctrl+A`.
    EditorSelectAll { pane: Pane },
    /// `Ctrl+D` — see `EditorState::select_next_occurrence`.
    EditorSelectNextOccurrence { pane: Pane },
    /// `Alt+]`/`Alt+[` — see `EditorState::jump_to_occurrence`.
    EditorJumpOccurrence { forward: bool, pane: Pane },
    /// `Ctrl+Space`: opens the leader layer (`leader.rs`).
    LeaderStart,
    /// One key typed while the leader layer is open, as text (`"t"`,
    /// `"K"`) or `"<Tab>"`/`"<S-Tab>"` — from the focused canvas, or from
    /// `global_keys` when nothing else captured it.
    LeaderKey(String),
    LeaderCancel,
    /// Re-renders while a leader sequence waits, so which-key appears once
    /// `WHICH_KEY_DELAY` passes.
    LeaderTick,
    /// Re-renders while the completion popup's docs wait out
    /// `COMPLETION_DOCS_DELAY`.
    CompletionDocsTick,
    /// `Ctrl+PageDown` / `Ctrl+PageUp` — see `cycle_tab`.
    CycleTab(i32),
    CloseSavedTabs,
    GitBlameDone(Result<devscribe_core::git_cli::BlameLine, String>),
    GitStageDone(Result<String, String>),
    /// Alt-drag — see `EditorState::set_column_selection`. `anchor_*` is
    /// where the drag started, `to_*` is the current drag position; sent on
    /// every `CursorMoved` while the drag continues (`EditorCanvas::update`).
    EditorColumnSelect { anchor_line: usize, anchor_col: usize, to_line: usize, to_col: usize, pane: Pane },
    /// `Ctrl+Shift+M` — see `EditorState::toggle_bookmark`.
    EditorToggleBookmark { pane: Pane },
    /// `Ctrl+Z`.
    EditorUndo { pane: Pane },
    /// `Ctrl+Shift+Z` / `Ctrl+Y`.
    EditorRedo { pane: Pane },
    /// `Ctrl+C`.
    EditorCopy { pane: Pane },
    /// `Ctrl+X`.
    EditorCut { pane: Pane },
    /// `Ctrl+V` — kicks off an async clipboard read; the actual insert
    /// happens in `EditorPasteWithText` once it resolves.
    EditorPaste { pane: Pane },
    EditorPasteWithText { text: Option<String>, pane: Pane },
    /// The editor's `scrollable` reported a new offset (and viewport size),
    /// in both axes now that the canvas scrolls horizontally too — stored so
    /// `EditorCanvas::draw` can skip lines outside the visible range, and so
    /// Find/Go to Line/`scroll_cursor_into_view` know whether the target is
    /// already on-screen.
    EditorScrolled {
        offset: f32,
        viewport_height: f32,
        offset_x: f32,
        pane: Pane,
        viewport_width: f32,
    },
    /// Clicked or dragged on `ui::overview_ruler` (roadmap item 11) —
    /// `offset` is a ready-to-use vertical `AbsoluteOffset`, already
    /// resolved from the click's fraction down the strip by
    /// `OverviewRuler::offset_for_fraction`.
    EditorScrollTo { pane: Pane, offset: f32 },
    CaretTick,
    /// Fires only while an edit is pending; runs the deferred per-edit work
    /// once the buffer has been still for `EDIT_SETTLE`.
    EditSettleTick,
    Lsp(LspEvent),
    CopilotCompletion(CopilotCompletionEvent),
    /// `Tab` while a ghost-text suggestion is showing — checked before both
    /// the LSP completion-popup intercept and a real indent, in
    /// `Message::EditorIndent`'s own handler.
    AcceptGhostCompletion,
    /// `Escape` while a ghost-text suggestion is showing — see
    /// `editor_canvas.rs`'s own `handle_key`, the only place this is sent
    /// from (guarded there so a plain Escape with nothing showing still
    /// falls through to the app-wide Escape handling, same as before).
    DismissGhostCompletion,
    /// A debounced batch of on-disk changes from `file_watcher` — an edit
    /// made outside DevScribe (another terminal, `git checkout`, and later
    /// the AI Chat Assist panel's own file edits).
    FilesChanged(Vec<WatchEvent>),
    JsonToggle(String),
    JsonToggleTextMode,
    MarkdownToggleTextMode { pane: Pane },
    /// The table-of-contents panel's expand/collapse toggle
    /// (`markdown_view.rs`).
    MarkdownToggleToc { pane: Pane },
    /// A link (or table-of-contents entry, which is just a link to its own
    /// heading) clicked in the Markdown preview (`markdown_view.rs`) —
    /// resolved by `editor::handle_markdown_link`.
    OpenMarkdownLink { pane: Pane, url: String },
    ToggleDirCollapsed(PathBuf),
    SearchQueryChanged(String),
    /// Enter in the search box — starts a search immediately, bypassing
    /// the debounce wait.
    SearchSubmit,
    /// A recurring low-frequency tick (see `subscription`) checking whether
    /// enough time has passed since the last `SearchQueryChanged` to start
    /// searching automatically.
    SearchDebounceTick,
    /// A background search (`start_search`) finished — applied only if
    /// its query still matches `state.search_query`; see `SearchOutcome`.
    SearchCompleted(SearchOutcome),
    SearchResultSelected { path: PathBuf, line: usize, col: usize },
    TogglePalette,
    /// `Ctrl+G` — opens the command palette pre-filled with `:`, ready for a
    /// line number; see `filtered_palette_entries`'s `:N` handling. A no-op
    /// with no active file tab, same guard `PaletteAction::GoToLine` itself
    /// applies.
    OpenGoToLine,
    ClosePalette,
    PaletteQueryChanged(String),
    PaletteMove(i32),
    PaletteExecute,
    PaletteRun(PaletteAction),
    /// `Ctrl`/`Cmd`+`E` — the recent-files quick-open overlay (roadmap item
    /// 17), distinct from the command palette: scoped to `State::
    /// recent_files` (session file history, closed tabs included) rather
    /// than every command/theme/project file the palette lists.
    ToggleQuickOpen,
    CloseQuickOpen,
    QuickOpenQueryChanged(String),
    QuickOpenExecute,
    /// A direct click on a result row — opens `path` regardless of
    /// `quick_open_selected` (a click doesn't necessarily land on the
    /// keyboard-highlighted row).
    QuickOpenOpen(PathBuf),
    ToggleSettings,
    CloseSettings,
    SetDensity(Density),
    SetSyntaxTheme(SyntaxTheme),
    ToggleSyntaxThemeBackground,
    ToggleItalicSyntax,
    ToggleRelativeLineNumbers,
    ToggleTodoHighlights,
    ToggleColorPreviews,
    /// Settings "Follow wallpaper" — see `State::follow_wallpaper`.
    ToggleFollowWallpaper,
    /// Settings "Wallpaper syntax colors" — see `State::wallpaper_syntax`.
    ToggleWallpaperSyntax,
    /// The `wallpaper_watcher` subscription re-read DMS's color file. `None`
    /// when that read failed, which leaves the current scheme in place.
    WallpaperSchemeChanged(Option<WallpaperScheme>),
    ToggleProblemLens,
    SetSettingsCategory(SettingsCategory),
    ToggleGitStatusInTree,
    ToggleShowHiddenFiles,
    ToggleSaveOnFocusLoss,
    /// Cycles `State::autosave_interval_secs` through `AUTOSAVE_PRESETS`
    /// (roadmap item 20's "or on timer") — settings-panel stepper only, no
    /// keybinding.
    SetAutosaveInterval(u32),
    /// A recurring tick (see `subscription`, gated on `autosave_interval_secs`
    /// being nonzero) that saves every dirty open file, same action
    /// `WindowUnfocused` takes for `save_on_focus_loss`.
    AutosaveTick,
    /// Turns the `rust-analyzer` subscription on/off (see `subscription`).
    /// Switching off drops the running worker (killing its child process,
    /// `kill_on_drop`) and clears every open editor's diagnostics; switching
    /// back on spawns a fresh one for the current project root.
    ToggleLspEnabled,
    /// Flips `State::rust_analyzer_low_memory`.
    ToggleRustAnalyzerLowMemory,
    /// Turns the `copilot_completion_worker` subscription on/off — same
    /// shape as `ToggleLspEnabled`, for GitHub Copilot inline suggestions
    /// rather than language servers.
    ToggleCopilotInline,
    /// The window lost focus — saves every dirty open file if
    /// `save_on_focus_loss` is on, else a no-op. Fired from
    /// `iced::window::events()`, not a keybinding.
    WindowUnfocused,
    /// The window regained focus — re-scans git status (`refresh_changed_files`)
    /// and the file tree (`refresh_tree`). The watcher subscription only
    /// covers the project directory (`.git` itself is in `SKIP_DIRS`), so a
    /// `git commit`/`push`/`checkout` run from an external terminal — which
    /// can move `HEAD` or the upstream ref without touching any watched file
    /// — would otherwise leave the Changes panel and ahead/behind count
    /// stale until the next save. Coming back to the window is the one
    /// moment that kind of external change is actually likely to have
    /// happened, so it's a cheap, natural point to catch up. A no-op before
    /// a project is open, same guard the watcher subscription itself uses.
    WindowFocused,
    /// The window was opened or resized — tracked for the chat panel's
    /// right-edge resize math and for clamping context menus on-screen; see
    /// `State::window_width`/`window_height`. Carries the id so a solo
    /// window's own size (see `solo_windows`) never overwrites those — only
    /// applied when the id matches `main_window_id`.
    WindowResized(iced::window::Id, f32, f32),
    /// Any window — main or solo — was closed. Drops that id's
    /// `solo_windows` entry, if any; if it's `main_window_id` itself, exits
    /// the whole app (a `Daemon`, unlike the old single-window
    /// `Application`, doesn't do this on its own — see `main::main`).
    WindowClosed(iced::window::Id),
    /// Opens `path` in a brand-new, minimal OS window — bare breadcrumb
    /// strip + editor canvas, no sidebar/tab bar/chat panel — for
    /// distraction-free editing of one file alongside the main window. Adds
    /// it to `open_tabs` like any other background tab (`ensure_file_open`)
    /// rather than something window-local, so LSP/highlighting/git status
    /// all work exactly as they do for a normal tab; doesn't touch
    /// `active_tab`/`split_tab` in the main window. See `solo_windows`.
    OpenInNewWindow(PathBuf),
    /// The cursor moved anywhere in the window — tracked only so a
    /// right-click's position is known when the message it fires
    /// (`OpenTreeContext`) can't carry one itself; see `State::mouse_pos`.
    MouseMoved(iced::Point),
    /// Global `⌘/` — opens Settings straight to the Shortcuts category, in
    /// one step rather than `ToggleSettings` + `SetSettingsCategory`.
    OpenShortcutsHelp,
    SetEditorFontSize(f32),
    SetUiFontScale(f32),
    SetMarkdownPreviewZoom(f32),
    SetTabSize(u8),
    ToggleShowLineNumbers,
    ToggleWordWrap,
    /// Roadmap item 15 — see `State::bracket_pair_colorization`.
    ToggleBracketColorization,
    /// Roadmap item 13's per-language toggle — flips whether `language` is
    /// in `State::inlay_hints_disabled_languages`.
    ToggleInlayHintsLanguage(LspLanguage),
    /// The mouse entered/left a tab bar entry — starts/clears the hover
    /// preview's dwell timer (`State::tab_hover`). Mirrors
    /// `EditorHoverMove`/`EditorHoverLeave`'s shape.
    TabHoverStart(TabKey),
    TabHoverEnd(TabKey),
    /// Ticks while `State::tab_hover` is pending, purely to force a `view()`
    /// rebuild once the dwell elapses — same shape as `HoverDebounceTick`.
    TabPreviewTick,
    /// Ticks while a tab is opening or closing (`State::tab_opening`/
    /// `tab_closing_ghosts`) — unlike `TabPreviewTick`, this one does real
    /// work: pruning whichever entries have finished animating, so the
    /// subscription driving it can stop once nothing's left to animate.
    TabAnimTick,
    /// The mouse entered/left a breadcrumb segment — starts/clears the
    /// hover-context tooltip's dwell timer (`State::breadcrumb_hover`,
    /// roadmap item 10). Mirrors `TabHoverStart`/`TabHoverEnd`.
    BreadcrumbHoverStart(usize),
    BreadcrumbHoverEnd(usize),
    /// Ticks while `State::breadcrumb_hover` is pending — same shape as
    /// `TabPreviewTick`.
    BreadcrumbPreviewTick,
    /// Clicked a breadcrumb segment — moves the cursor to that scope's
    /// start and scrolls it into view.
    JumpToBreadcrumb(usize),
    /// Ctrl+Tab (`delta: 1`) / Ctrl+Shift+Tab (`delta: -1`) — opens the quick
    /// switcher (roadmap item 2) if it isn't already showing, snapshotting
    /// the current open-tab order, then steps `selected` through it on every
    /// further press while held.
    StepTabSwitcher(i32),
    /// Fires whenever Ctrl stops being held (`ModifiersChanged`) — commits
    /// whichever entry the switcher had selected and closes it. A no-op
    /// whenever the switcher isn't open, so this is safe to emit
    /// unconditionally from the global modifiers-changed handler.
    ConfirmTabSwitcher,
    /// A direct click on a switcher entry — selects and confirms it in one
    /// step, without needing Ctrl to be released.
    SelectTabSwitcherEntry(TabKey),
    CloseTabSwitcher,
    DismissToast(u64),
    PruneToasts,
    /// `⌘\` — see `toggle_split_view`. The palette's own "Split
    /// Editor"/"Close Split Editor" entry shares this handler via
    /// `PaletteAction::ToggleSplitView`, same pattern as `ViewWorkingTreeDiff`.
    /// Choosing *which* file fills the split pane is palette-only (there's
    /// no keybinding for it), so that's `PaletteAction::OpenFileInSplit`
    /// alone — no `Message` counterpart needed.
    ToggleSplitView,
    EditorSave,
    ToggleFind,
    CloseFind,
    FindQueryChanged(String),
    FindNext,
    FindPrev,
    ToggleReplace,
    ReplaceQueryChanged(String),
    ReplaceOne,
    /// "Replace All" button — first press asks for confirmation
    /// (`FindState::confirm_replace_all`); doesn't touch the buffer itself.
    ReplaceAll,
    /// The confirmation prompt's "Yes" — actually performs the replacement.
    ConfirmReplaceAll,
    /// The confirmation prompt's "No" — dismisses it without replacing.
    CancelReplaceAll,
    ToggleFindHelp,
    EscapePressed,
    /// Starts a new-file/new-folder draft in the project root — the
    /// Explorer header buttons and the global Ctrl/Cmd+N / Ctrl/Cmd+Shift+N
    /// shortcuts.
    BeginDraft(DraftKind),
    /// Starts a new-file/new-folder draft in a specific directory — the
    /// tree's right-click context menu, which already knows its target.
    BeginDraftIn(DraftKind, PathBuf),
    /// Starts an in-place rename draft for `path` — context menu only.
    BeginRename(PathBuf),
    DraftTextChanged(String),
    CommitDraft,
    CancelDraft,
    /// Collapses every directory in the tree (real, not decorative — see
    /// `Phase 5` writeup).
    CollapseAllDirs,
    /// Opens the tree's right-click context menu. `None` targets the tree
    /// background/root.
    OpenTreeContext(Option<PathBuf>),
    CloseTreeContext,
    CopyPath(PathBuf),
    /// First click on the context menu's "Delete" row — shows the
    /// confirm/cancel step (`ContextMenu::confirm_delete`) rather than
    /// deleting immediately.
    PromptDeletePath,
    /// The confirm step's "Delete" button — actually removes `path` (file
    /// or, recursively, directory) from disk. Permanent: no OS trash/
    /// recycle-bin integration.
    DeletePath(PathBuf),
    /// The Changes panel's rollback icon — shows `path`'s confirm/cancel
    /// step (`State::pending_discard`) rather than discarding immediately.
    PromptDiscardChange(PathBuf),
    CancelDiscardChange,
    /// The confirm step's "Discard changes" button — restores `path`'s
    /// working-tree content from `HEAD` (or deletes it, if it has no `HEAD`
    /// version), via `devscribe_core::git::Repo::discard_file`. Permanent:
    /// this is a `git checkout -- path`, not covered by the editor's own
    /// undo stack.
    ConfirmDiscardChange(PathBuf),
    /// The first click on a changed line's gutter marker — arms the
    /// confirm/cancel step (`EditorState::pending_revert_line`) rather than
    /// reverting immediately.
    PromptRevertLine { line: usize },
    /// Dismisses `EditorState::pending_revert_line` without reverting —
    /// fired by a click away from the armed line, or by Escape.
    CancelRevertLine,
    /// The confirm step: a second click on the already-armed line's gutter
    /// marker. Reverts just that line (or, for `GutterMark::RemovedAbove`,
    /// re-inserts the deleted lines above it) back to its `HEAD` content.
    /// One undo step.
    RevertLine { line: usize },
    /// A click on a hunk in the diff view — toggles whether it's checked,
    /// keyed by that hunk's `Hunk::range.start` in `EditorState::hunks`.
    ToggleDiffHunkSelected { path: PathBuf, hunk_id: usize },
    /// The diff view's "Revert selected" button — arms the confirm/cancel
    /// step (`EditorState::pending_hunk_revert`) rather than reverting
    /// immediately.
    PromptRevertSelectedHunks(PathBuf),
    CancelRevertSelectedHunks(PathBuf),
    /// Reverts every hunk checked in `path`'s diff view back to `HEAD`, as
    /// one undo step (see `EditorState::revert_lines`).
    ConfirmRevertSelectedHunks(PathBuf),
    /// The diff view toolbar's "Ignore Whitespace" toggle — flips
    /// `State::diff_ignore_whitespace` and recomputes every open file's
    /// diff/gutter marks under the new mode.
    ToggleDiffIgnoreWhitespace,
    /// The diff view toolbar's "Unified"/"Side by side" switch — flips
    /// `State::diff_view_mode`. Purely a rendering choice, so unlike
    /// `ToggleDiffIgnoreWhitespace` this doesn't touch any diff data.
    ToggleDiffViewMode,
    CloseOtherTabs,
    RevealActiveInTree,
    ReopenClosedTab,
    /// The sidebar EXPLORER header's terminal button — opens a real,
    /// external terminal rooted at `State::root`. See
    /// `sidebar::launch_terminal_in_dir`.
    OpenTerminal,
    /// The sidebar EXPLORER header's folder button — reveals `State::root`
    /// in the OS's default file manager. See
    /// `sidebar::open_project_in_file_manager`.
    OpenProjectFolder,
    /// "Open folder…" — welcome screen or the sidebar projects dropdown.
    OpenFolderDialog,
    /// "New project" — same picker as `OpenFolderDialog`, but the result
    /// gets `git init`ed first if it isn't already a repo (see
    /// `FolderDialogResult`'s second field).
    NewProjectDialog,
    /// The async folder-picker dialog finished. `None` means the user
    /// cancelled it. The `bool` is `OpenFolderDialog` (`false`) vs.
    /// `NewProjectDialog` (`true`) — whether to `git init` the result.
    FolderDialogResult(Option<PathBuf>, bool),
    /// "Open file…" — welcome screen or the sidebar projects dropdown.
    /// Unlike `OpenFolderDialog`, this doesn't replace the current project:
    /// from an already-open one, the picked file is just added as a
    /// background tab and shown in its own solo window (see
    /// `open_in_new_window`); from the welcome screen, see
    /// `pending_solo_open`.
    OpenFileDialog,
    /// The async file-picker dialog finished. `None` means the user
    /// cancelled it.
    FileDialogResult(Option<PathBuf>),
    /// A row in the welcome screen's recent list or the sidebar's projects
    /// dropdown was clicked. Loads straight through if no project is open
    /// yet (`welcome_open`); otherwise raises the new-window/this-window
    /// choice instead — see `State::pending_project_open`.
    RecentProjectPicked(PathBuf),
    /// The "Open in New Window" choice on the pending project-open prompt
    /// (`State::pending_project_open`) — see `spawn_project_window`.
    OpenPendingProjectInNewWindow,
    /// The "Open in This Window" choice on the pending project-open prompt —
    /// same as if `RecentProjectPicked`/`FolderDialogResult` had loaded
    /// straight through.
    OpenPendingProjectInThisWindow,
    /// Backdrop click or Escape on the pending project-open prompt.
    CancelPendingProjectOpen,
    /// "Close project" — returns to the welcome screen.
    CloseProject,
    /// A background project load (`start_loading_project`) finished.
    /// Boxed since `LoadedProject` carries a whole `ProjectSnapshot`
    /// (file tree included), and `Message` is `Clone` project-wide.
    ProjectLoaded(Box<LoadedProject>),
    /// The "Save As" dialog (`save_file_as`) finished for the tab currently
    /// keyed by the first `PathBuf` (its old, possibly-synthetic-untitled
    /// path) — `None` if the user cancelled, `Some(new_path)` otherwise.
    SaveAsResult(PathBuf, Option<PathBuf>),
    /// A background server install (`start_server_install`) finished.
    /// `Ok(())` = installed successfully; `Err(msg)` = failed with reason.
    ServerInstallComplete(Result<(), String>),
    /// Tab/Enter while the completion popup is open — inserts the selected item.
    CompletionSelect,
    /// The mouse (not dragging) moved onto a new `(line, col)` cell of the
    /// active editor's canvas — starts/restarts the hover dwell timer. Only
    /// published on an actual cell change (`editor_canvas::CanvasState`
    /// tracks the last cell), not on every raw `CursorMoved` event.
    EditorHoverMove { line: usize, col: usize },
    /// The mouse left the active editor's canvas entirely.
    EditorHoverLeave,
    /// Fires the `LspCommand::Hover` request for whatever position has been
    /// resting long enough (`EditorState::due_hover_request`) — only
    /// subscribed to while some editor actually has a pending hover
    /// position, same shape as `SearchDebounceTick`.
    HoverDebounceTick,
    /// `F12` on the cursor's own position — "Go to Definition". A single
    /// result jumps there directly; more than one opens the Locations panel
    /// (`apply_locations`).
    GoToDefinition { line: usize, col: usize },
    /// `Shift+F12` on the cursor's own position, or the context menu's
    /// "Find All References" row — "Find All References" across the whole
    /// project. Same `apply_locations` landing as `GoToDefinition`: a
    /// single reference jumps there directly, more than one opens the
    /// Locations panel. Not what Ctrl/Cmd+Click does — see
    /// `EditorCanvas::update`'s `ButtonPressed` arm for that gesture's own,
    /// LSP-independent "jump to first occurrence in this file" behavior.
    FindReferences { line: usize, col: usize },
    /// Ctrl/Cmd+Click's jump-to-first-occurrence — moves the cursor like
    /// `EditorClick`, but (unlike an ordinary click, which is always
    /// somewhere already on screen) also scrolls the target into view,
    /// since the first occurrence of a name used far from its declaration
    /// is easily off-screen above wherever was clicked.
    JumpToFirstOccurrence { line: usize, col: usize, pane: Pane },
    ToggleReferencesPanel,
    /// Pressed the References dock panel's own top-edge resize handle.
    ReferencesPanelResizeStarted,
    /// Cursor moved while resizing — same "subtract from wherever the
    /// panel's own bottom edge sits" math `ProblemsPanelResizeDragged`
    /// uses, just simpler: the References panel is always the bottommost
    /// dock panel (pushed after Problems in `shell.rs`'s `view`), so its
    /// bottom edge is always exactly the status bar's top edge.
    ReferencesPanelResizeDragged(f32),
    ReferencesPanelResizeEnded,
    /// A row in the Locations dock panel was clicked.
    JumpToLocation(PathBuf, CursorPos),
    /// A right-click on the primary pane's editor canvas — opens the
    /// code-actions context menu at `(line, col)`/`(x, y)`. See
    /// `EditorContextMenu`.
    OpenEditorContext { line: usize, col: usize, x: f32, y: f32 },
    CloseEditorContext,
    /// The editor context menu's "Rename Symbol" — closes the menu and
    /// opens `State::rename_prompt`, seeded with `EditorState::word_at`
    /// wherever the menu was opened.
    BeginRenameSymbol,
    RenameQueryChanged(String),
    CancelRenameSymbol,
    /// Enter (or the prompt's own button) on a non-empty, actually-changed
    /// query — fires `LspCommand::Rename`; see `LspEvent::RenameResult`'s
    /// handler for how the result gets applied. A no-op (just closes the
    /// prompt) for an empty or unchanged name, same "nothing to send"
    /// guard `ConfirmRevertSelectedHunks`'s siblings use elsewhere.
    ConfirmRenameSymbol,
    /// The editor context menu's "Search Symbol in Project" — closes the
    /// menu and opens the command palette pre-filled with `#`, the workspace-
    /// symbol-search prefix `filtered_palette_entries` recognizes the same
    /// way it already does `:` for Go to Line.
    SearchSymbolInProject,
    Noop,
}

/// Runs `update_impl`, then re-establishes the split pane's invariants —
/// centralized here rather than at each of `active_tab`'s many assignment
/// sites (tab-open, tab-close, sidebar rename, chat-tab-focus, ...), since
/// every one of them can indirectly make `split_tab` stale. Two rules:
/// `split_tab` never equals `active_tab` (both panes would then share one
/// `EditorState`'s scroll/cursor), and it never points at a tab that no
/// longer exists (closed out from under the split pane). If `active_tab`
/// itself was closed out while a split pane was still showing something,
/// that something is promoted to primary rather than leaving an empty
/// primary pane next to a lone split one.
pub fn update(state: &mut State, message: Message) -> iced::Task<Message> {
    // Brackets a `Pane::Solo`-tagged message with `enter_solo_view`/
    // `exit_solo_view` so `update_impl`'s own `find_editor_mut(state, &path)`
    // calls (unaware of `pane` — they only ever look up by path) transparently
    // mutate that window's own cursor/selection/scroll rather than whichever
    // tab's happened to be resident in the shared `EditorState`. A no-op for
    // every other message, `Primary`/`Split` included — see `Pane`'s own doc
    // comment for why those two don't need this at all.
    let solo = match message_pane(&message) {
        Some(Pane::Solo(id)) => enter_solo_view(state, id).map(|(path, stashed)| (id, path, stashed)),
        _ => None,
    };
    let chat_was_visible = chat_thread_visible(state);
    let mut task = update_impl(state, message);
    // Coming back to the chat (switching to its tab from any route — tab
    // bar, MRU switcher, leader keys, session restore — or re-docking it)
    // always lands on the latest message. The scrollable isn't in the
    // widget tree while hidden, so it would otherwise come back at the top.
    if !chat_was_visible && chat_thread_visible(state) {
        state.chat_pinned_to_bottom = true;
        task = iced::Task::batch([task, iced::widget::operation::snap_to_end(chat_scroll_id())]);
    }
    if let Some((id, path, stashed)) = solo {
        exit_solo_view(state, id, path, stashed);
    }
    if state.active_tab.is_none() && state.split_tab.is_some() {
        state.active_tab = state.split_tab.take();
    } else if state.split_tab.is_some() && state.split_tab == state.active_tab {
        state.split_tab = None;
    } else if let Some(TabKey::File(path)) = state.split_tab.clone()
        && find_editor(state, &path).is_none()
    {
        state.split_tab = None;
    }
    task
}

/// Whether the chat transcript is on screen in either presentation — the
/// docked side panel, or the chat tab being the active tab.
fn chat_thread_visible(state: &State) -> bool {
    state.chat_mode == ChatMode::Docked || (state.chat_tab_open && state.active_tab == Some(TabKey::Chat))
}

fn update_impl(state: &mut State, message: Message) -> iced::Task<Message> {
    match message {
        Message::SetThemeMode(mode) => set_theme_mode(state, mode),
        Message::SetAccent(accent) => set_accent(state, accent),
        Message::SetCustomAccent(r, g, b) => {
            state.custom_accent = Some((r, g, b));
            state.custom_accent_draft = (r, g, b);
            state.theme_preview = None;
            persist_settings(state);
        }
        Message::ClearCustomAccent => {
            state.custom_accent = None;
            persist_settings(state);
        }
        Message::AdjustCustomAccentDraft(r, g, b) => {
            state.custom_accent_draft = (r, g, b);
            state.theme_preview = Some(ThemePreview {
                theme_mode: state.theme_mode,
                accent: state.accent,
                custom_accent: Some((r, g, b)),
                high_contrast: state.high_contrast,
            });
        }
        Message::ToggleHighContrast => {
            state.high_contrast = !state.high_contrast;
            persist_settings(state);
        }
        Message::PreviewTheme(preview) => {
            state.theme_preview = Some(preview);
        }
        Message::ClearThemePreview => {
            state.theme_preview = None;
        }
        Message::SelectOpenTab(key) => {
            if state.open_tabs.iter().any(|t| t.key() == key) {
                state.active_tab = Some(key.clone());
                touch_tab_mru(state, &key);
                persist_session(state);
            }
        }
        Message::CloseTab(key) => close_tab_unless_pinned(state, &key),
        Message::CloseActiveTab => {
            if let Some(key) = state.active_tab.clone() {
                close_tab_unless_pinned(state, &key);
            }
        }
        Message::ToggleTabPinned(key) => {
            if let TabKey::File(path) = &key {
                if !state.pinned_tabs.remove(path) {
                    state.pinned_tabs.insert(path.clone());
                }
                persist_session(state);
            }
        }
        Message::TabHoverStart(key) => {
            state.tab_hover = Some((key, Instant::now()));
        }
        Message::TabHoverEnd(key) => {
            if state.tab_hover.as_ref().is_some_and(|(k, _)| *k == key) {
                state.tab_hover = None;
            }
        }
        // No-op on purpose — this tick exists solely to force a `view()`
        // rebuild once `State::tab_hover`'s dwell elapses, the same shape as
        // `HoverDebounceTick`. `ui::tab_bar::hover_preview` is what actually
        // checks the elapsed time and decides whether to render anything.
        Message::TabPreviewTick => {}
        Message::TabAnimTick => {
            let now = Instant::now();
            state.tab_opening.retain(|_, started| now.duration_since(*started) < TAB_ANIM_DURATION);
            state.tab_closing_ghosts.retain(|g| now.duration_since(g.started_at) < TAB_ANIM_DURATION);
        }
        Message::BreadcrumbHoverStart(index) => {
            state.breadcrumb_hover = Some((index, Instant::now()));
        }
        Message::BreadcrumbHoverEnd(index) => {
            if state.breadcrumb_hover.as_ref().is_some_and(|(i, _)| *i == index) {
                state.breadcrumb_hover = None;
            }
        }
        // No-op on purpose, same reasoning as `TabPreviewTick`.
        Message::BreadcrumbPreviewTick => {}
        Message::JumpToBreadcrumb(index) => {
            state.breadcrumb_hover = None;
            let Some(path) = active_file_path(state) else { return iced::Task::none() };
            let font_size = state.editor_font_size;
            let word_wrap = state.word_wrap;
            let Some(editor) = find_editor_mut(state, &path) else { return iced::Task::none() };
            let crumbs = editor.breadcrumbs();
            let Some(crumb) = crumbs.get(index) else { return iced::Task::none() };
            let char_idx = editor.document.text().byte_to_char(crumb.start_byte);
            let (line, col) = editor.document.line_col(char_idx);
            editor.cursor = CursorPos { line, col };
            editor.selection_anchor = None;
            return center_line_in_viewport(editor, font_size, word_wrap, line);
        }
        Message::StepTabSwitcher(delta) => {
            if let Some(switcher) = state.tab_switcher.as_mut() {
                let len = switcher.entries.len() as i32;
                switcher.selected = (switcher.selected as i32 + delta).rem_euclid(len) as usize;
            } else {
                let entries = tab_switcher_entries(state);
                // Nothing to switch *between* with 0 or 1 open tabs.
                if entries.len() >= 2 {
                    let current =
                        entries.iter().position(|k| Some(k) == state.active_tab.as_ref()).unwrap_or(0);
                    let selected = (current as i32 + delta).rem_euclid(entries.len() as i32) as usize;
                    state.tab_switcher = Some(TabSwitcherState { entries, selected });
                }
            }
        }
        Message::ConfirmTabSwitcher => {
            if let Some(switcher) = state.tab_switcher.take()
                && let Some(key) = switcher.entries.get(switcher.selected).cloned()
            {
                return switch_to_tab(state, &key);
            }
        }
        Message::SelectTabSwitcherEntry(key) => {
            state.tab_switcher = None;
            return switch_to_tab(state, &key);
        }
        Message::CloseTabSwitcher => state.tab_switcher = None,
        Message::FocusSearchTab => focus_search(state),
        Message::ChatToggle => toggle_chat(state),
        Message::ChatFocus => {
            if !chat_is_active(state) {
                open_chat_as_tab(state);
                persist_settings(state);
                persist_session(state);
            }
            return focus_chat_input();
        }
        Message::ChatToggleViewMenu => {
            state.chat_view_menu_open = !state.chat_view_menu_open;
            if !state.chat_view_menu_open {
                return focus_chat_input();
            }
        }
        Message::ChatDock => {
            leave_chat_tab(state);
            state.chat_mode = ChatMode::Docked;
            state.chat_view_menu_open = false;
            persist_settings(state);
            persist_session(state);
            return focus_chat_input();
        }
        Message::ChatCollapse => {
            leave_chat_tab(state);
            state.chat_mode = ChatMode::Collapsed;
            state.chat_view_menu_open = false;
            persist_settings(state);
            persist_session(state);
        }
        Message::ChatOpenTab => {
            state.chat_tab_open = true;
            state.chat_mode = ChatMode::Closed;
            state.active_tab = Some(TabKey::Chat);
            touch_tab_mru(state, &TabKey::Chat);
            state.chat_view_menu_open = false;
            persist_settings(state);
            persist_session(state);
            return focus_chat_input();
        }
        Message::ChatDockFromTab => {
            leave_chat_tab(state);
            state.chat_mode = ChatMode::Docked;
            state.chat_view_menu_open = false;
            persist_settings(state);
            persist_session(state);
            return focus_chat_input();
        }
        Message::ChatCloseTab => {
            leave_chat_tab(state);
            persist_session(state);
        }
        Message::ChatInputAction(action) => state.chat.input.perform(action),
        Message::ChatMessageSelect(index, action) => {
            if !action.is_edit()
                && let Some(content) = state.chat.message_content.get_mut(index)
            {
                content.perform(action);
            }
        }
        Message::ChatSubmit => {
            submit_chat_prompt(state);
            // `submit_chat_prompt` (via `send_chat_text`) already re-pins
            // `chat_pinned_to_bottom`, but the actual scroll only happens
            // the next time `handle_chat_event` runs — batch an immediate
            // snap here too so sending doesn't wait on the worker's next
            // event to visibly jump to the bottom.
            return iced::Task::batch([iced::widget::operation::snap_to_end(chat_scroll_id()), focus_chat_input()]);
        }
        Message::ChatStop => {
            stop_chat_turn(state);
        }
        Message::ChatSendPrompt(text) => {
            if state.chat.sender.is_some() {
                send_chat_text(state, text);
            }
            return iced::Task::batch([iced::widget::operation::snap_to_end(chat_scroll_id()), focus_chat_input()]);
        }
        Message::ChatRetryConnection => {
            state.chat_restart_token += 1;
            state.chat.status = ChatStatus::Starting;
        }
        Message::ChatSetPermissionMode(mode) => {
            state.chat_permission_mode = mode;
            return focus_chat_input();
        }
        Message::ChatSetProvider(provider) => {
            state.chat_provider = provider;
            return focus_chat_input();
        }
        Message::ChatLaunchDesignLogin => {
            if launch_terminal_running_claude() {
                push_toast(state, ToastKind::Success, "Opened a terminal \u{2014} run /design-login there, then retry here.");
            } else {
                push_toast(
                    state,
                    ToastKind::Warning,
                    "Couldn't open a terminal automatically \u{2014} open one yourself, run `claude`, then type /design-login.",
                );
            }
        }
        Message::ChatToggleActions => {
            // Guarded on `chat_is_active` (rather than trusting every caller
            // to check first) because `⇧⌘U`'s global shortcut has no way to
            // know whether the panel is even on screen — without this, it'd
            // flip the flag regardless, and the popup would then pop open
            // unprompted the next time the panel *did* open.
            if chat_is_active(state) {
                state.chat_actions_open = !state.chat_actions_open;
                if !state.chat_actions_open {
                    return focus_chat_input();
                }
            }
        }
        Message::ChatAttachFileDialog => {
            state.chat_actions_open = false;
            let dir = state.root.clone();
            return iced::Task::perform(pick_chat_mention_file(dir), |path| Message::ChatFileDialogResult(path, false));
        }
        Message::ChatMentionFileDialog => {
            state.chat_actions_open = false;
            let dir = state.root.clone();
            return iced::Task::perform(pick_chat_mention_file(dir), |path| Message::ChatFileDialogResult(path, true));
        }
        Message::ChatFileDialogResult(path, relative_to_project) => {
            if let Some(path) = path {
                insert_chat_mention(state, &path, relative_to_project);
            }
            return focus_chat_input();
        }
        Message::ChatMentionCurrentFile => {
            state.chat_actions_open = false;
            insert_current_file_context(state);
            return focus_chat_input();
        }
        Message::ChatMentionSelection => {
            state.chat_actions_open = false;
            insert_selection_context(state);
            return focus_chat_input();
        }
        Message::ChatMentionActiveSymbol => {
            state.chat_actions_open = false;
            insert_active_symbol_context(state);
            return focus_chat_input();
        }
        Message::ChatMentionProjectRoot => {
            state.chat_actions_open = false;
            insert_project_root_context(state);
            return focus_chat_input();
        }
        Message::ChatShowModel => {
            state.chat_actions_open = false;
            if state.chat.sender.is_some() {
                send_chat_text(state, "/model".to_string());
            }
            return focus_chat_input();
        }
        Message::ChatShowUsage => {
            state.chat_actions_open = false;
            if state.chat.sender.is_some() {
                send_chat_text(state, "/usage".to_string());
            }
            return focus_chat_input();
        }
        Message::ChatToggleThinking => {
            state.chat_thinking_enabled = !state.chat_thinking_enabled;
            state.chat_actions_open = false;
            if state.chat.sender.is_some() {
                let cmd = if state.chat_thinking_enabled { "/effort high" } else { "/effort auto" };
                send_chat_text(state, cmd.to_string());
            }
            return focus_chat_input();
        }
        Message::ChatToggleShellAccess => {
            state.chat_shell_access_enabled = !state.chat_shell_access_enabled;
            state.chat_actions_open = false;
            return focus_chat_input();
        }
        Message::Chat(event) => return handle_chat_event(state, event),
        Message::ChatApprovePermission(id) => {
            respond_permission(state, id, true, None);
            return focus_chat_input();
        }
        Message::ChatDenyPermission(id) => {
            respond_permission(state, id, false, Some("denied by user".to_string()));
            return focus_chat_input();
        }
        Message::ChatToggleToolExpanded(id) => {
            if !state.chat.expanded_tools.remove(&id) {
                state.chat.expanded_tools.insert(id);
            }
        }
        Message::CopyText(text) => {
            push_flash(state, "COPIED TO CLIPBOARD");
            return iced::clipboard::write(text);
        }
        Message::ChatResizeStarted => state.chat_resizing = true,
        Message::ChatResizeDragged(x) => {
            if state.chat_resizing {
                state.chat_panel_width = (state.window_width - x).clamp(CHAT_MIN_WIDTH, CHAT_MAX_WIDTH);
            }
        }
        Message::ChatResizeEnded => {
            state.chat_resizing = false;
            persist_settings(state);
        }
        Message::ChatScrolled(distance_from_bottom) => {
            state.chat_pinned_to_bottom = distance_from_bottom <= CHAT_SCROLL_PIN_SLACK;
        }
        Message::ChatNewSession => {
            if !chat_is_active(state) {
                open_chat_as_tab(state);
                persist_settings(state);
                persist_session(state);
            }
            state.chat_session_id = claude_agent::new_session_id();
            state.chat = ChatThread::default();
            state.chat_pinned_to_bottom = true;
            state.chat_sessions_open = false;
            state.chat_actions_open = false;
            return focus_chat_input();
        }
        Message::ChatResumeSession(id) => {
            state.chat_session_id = id;
            state.chat = ChatThread::default();
            state.chat_pinned_to_bottom = true;
            state.chat_sessions_open = false;
            return focus_chat_input();
        }
        Message::ChatToggleSessions => {
            state.chat_sessions_open = !state.chat_sessions_open;
            state.chat_session_filter.clear();
            if state.chat_sessions_open {
                return start_loading_chat_sessions(state);
            }
            return focus_chat_input();
        }
        Message::ChatSessionFilterChanged(text) => {
            state.chat_session_filter = text;
        }
        Message::ChatEditMessage(text) => {
            // "Edit" on a past turn can't rewrite `claude`'s own transcript
            // (see `send_chat_text`'s doc comment on why turns are just
            // prompts, not a rewindable state) — the closest useful thing is
            // reloading it into the composer so it's one click away from
            // being sent again, tweaked.
            state.chat.input = iced::widget::text_editor::Content::with_text(&text);
            return focus_chat_input();
        }
        Message::ChatSessionsLoaded(sessions) => state.chat_sessions = sessions,
        Message::LoadEarlierChatHistory => return load_earlier_chat_history(state),
        Message::ChatFullHistoryLoaded(events) => {
            // Replaces rather than prepends: every event a saved transcript
            // can replay through `parse_event_line` only ever appends to
            // `messages` (or mutates an existing entry found by id), so
            // replaying the *complete* history from an empty list lands in
            // the same place a true prepend would, without needing a
            // separate reducer that operates on a detached list first.
            state.chat.messages.clear();
            state.chat.history_truncated = false;
            // "Load earlier messages" is itself a "let me read from the
            // start" action — unpin first so none of the replayed events
            // below (each routed through the same `handle_chat_event` a
            // live turn uses) snap the now much longer transcript back down
            // to the end before the user has seen any of what they asked to
            // load.
            state.chat_pinned_to_bottom = false;
            for event in events {
                let _ = handle_chat_event(state, event);
            }
        }
        Message::ToggleProjects => state.projects_open = !state.projects_open,
        Message::ToggleOverflow => state.overflow_open = !state.overflow_open,
        Message::CollapseSidebar => {
            state.sidebar_collapsed = true;
            // Closing menus that were anchored to sidebar content about to
            // disappear, same as the mockup's own `collapseSidebar` handler.
            state.projects_open = false;
            state.ctx_menu = None;
            persist_session(state);
        }
        Message::ExpandSidebar => {
            state.sidebar_collapsed = false;
            persist_session(state);
        }
        Message::SidebarResizeStarted => state.sidebar_resizing = true,
        Message::SidebarResizeDragged(x) => {
            if state.sidebar_resizing {
                state.sidebar_width = x.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
            }
        }
        Message::SidebarResizeEnded => {
            state.sidebar_resizing = false;
            persist_session(state);
        }
        Message::SplitResizeStarted => state.split_resizing = true,
        Message::SplitResizeDragged(x) => {
            if state.split_resizing {
                // Where the content area (primary pane's own left edge)
                // starts, past the sidebar and its 4px handle — 0.0 whenever
                // the sidebar is collapsed, same reasoning `shell.rs`'s own
                // `body` row construction uses to decide whether to include
                // that handle at all.
                let left_offset = if state.sidebar_collapsed { 0.0 } else { state.sidebar_width + 4.0 };
                state.split_primary_width = (x - left_offset).clamp(SPLIT_MIN_WIDTH, SPLIT_MAX_WIDTH);
            }
        }
        Message::SplitResizeEnded => {
            state.split_resizing = false;
            persist_session(state);
        }
        Message::ToggleChangesPanel => {
            state.changes_panel_open = !state.changes_panel_open;
            persist_session(state);
        }
        Message::ToggleProblemsPanel => {
            state.problems_panel_open = !state.problems_panel_open;
            persist_session(state);
        }
        Message::ProblemsPanelResizeStarted => state.problems_panel_resizing = true,
        Message::ProblemsPanelResizeDragged(y) => {
            if state.problems_panel_resizing {
                // The References panel (if open) sits directly beneath this
                // one, so its height counts as part of the distance down to
                // the status bar — see `Message::ProblemsPanelResizeDragged`'s
                // own doc comment.
                let references_extra = if state.references_open { state.references_panel_height } else { 0.0 };
                let bottom = state.window_height - state.density.status_bar_h() - references_extra;
                state.problems_panel_height = (bottom - y).clamp(DOCK_PANEL_MIN_HEIGHT, DOCK_PANEL_MAX_HEIGHT);
            }
        }
        Message::ProblemsPanelResizeEnded => {
            state.problems_panel_resizing = false;
            persist_settings(state);
        }
        Message::ToggleBackgroundTasks => {
            let opening = !state.background_tasks_open;
            close_status_bar_popovers(state);
            state.background_tasks_open = opening;
        }
        Message::ToggleEolPicker => {
            let opening = !state.eol_picker_open;
            close_status_bar_popovers(state);
            state.eol_picker_open = opening;
        }
        Message::ConvertEol(target) => {
            state.eol_picker_open = false;
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.convert_eol(target);
            }
        }
        Message::ToggleLanguagePicker => {
            let opening = !state.language_picker_open;
            close_status_bar_popovers(state);
            state.language_picker_open = opening;
        }
        Message::SetEditorLanguage(language) => {
            state.language_picker_open = false;
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.set_language(language);
            }
        }
        Message::ToggleEncodingInfo => {
            let opening = !state.encoding_info_open;
            close_status_bar_popovers(state);
            state.encoding_info_open = opening;
        }
        Message::OpenDiagnosticAt(path, pos) => {
            open_or_focus_file(state, path.clone());
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.click(pos.line, pos.col, false);
            }
        }
        Message::OpenDiffFor(path) => open_or_focus_diff(state, path),
        Message::ViewWorkingTreeDiff => view_working_tree_diff(state),
        Message::SelectFile(path) => open_or_focus_file(state, path),
        Message::OpenImageExternally(path) => {
            if let Err(err) = sidebar::open_file_externally(&path) {
                crate::logging::error(format!("failed to open {} externally: {err}", path.display()));
                push_toast(state, ToastKind::Warning, "Couldn't open the image.");
            }
        }
        Message::MarkdownToggleTextMode { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.markdown_text_mode = !editor.markdown_text_mode;
            }
        }
        Message::MarkdownToggleToc { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.markdown_toc_open = !editor.markdown_toc_open;
            }
        }
        Message::OpenMarkdownLink { pane, url } => return handle_markdown_link(state, pane, &url),
        Message::EditorInsertText { text, pane } => {
            if let Some(path) = pane_file_path(state, pane) {
                // Intercept Enter when the completion popup is open — select
                // the highlighted item instead of inserting a literal
                // newline. Tab has the equivalent intercept in
                // `Message::EditorIndent`, since it no longer routes through
                // here (see `EditorState::indent`). Completions only ever
                // populate for `Pane::Primary` (see `maybe_trigger_completion`
                // below), so this is naturally always `false` for the split
                // pane.
                let completions_open = find_editor(state, &path)
                    .is_some_and(|e| e.completions.is_some());
                if completions_open && text == "\n" {
                    return update(state, Message::CompletionSelect);
                }

                let tab_size = state.tab_size;
                if let Some(editor) = find_editor_mut(state, &path) {
                    // A trigger char (`.`/`:`) always starts its own fresh
                    // request below, so any popup already open gets closed
                    // outright rather than fuzzy-matched against it. A word
                    // character (letter/digit/`_`) instead narrows whatever
                    // popup is already open — see `refilter_completions`.
                    // Anything else (space, punctuation, a pasted chunk with
                    // any of those in it, ...) closes it: none of that can
                    // ever be part of an identifier the popup would match.
                    if editor.completions_active() && !is_word_text(&text) {
                        editor.close_completions();
                    }
                    editor.clear_hover();
                    // A literal Enter keystroke gets context-aware indent
                    // (roadmap item 16); anything else (paste, a ghost/
                    // snippet insert routed through this same message,
                    // generated multi-char text) already carries whatever
                    // indentation it has, so it stays on the plain insert —
                    // see `EditorState::insert_newline_smart`'s own doc
                    // comment for why the check is this narrow.
                    if text == "\n" {
                        editor.insert_newline_smart(tab_size);
                    } else {
                        editor.insert_text(&text);
                    }
                    editor.refilter_completions();
                }
                mark_edited(state, &path);
                // LSP-assisted completion/signature-help stays a primary-pane
                // feature for now — see `Pane`'s own doc comment.
                if pane == Pane::Primary {
                    maybe_trigger_completion(state, &path, &text);
                    maybe_trigger_signature_help(state, &path, &text);
                }
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorTypeChar { ch, pane } => {
            if let Some(path) = pane_file_path(state, pane) {
                if let Some(editor) = find_editor_mut(state, &path) {
                    // Same stale-popup-closing rule as `EditorInsertText`.
                    let text = ch.to_string();
                    if editor.completions_active() && !is_word_text(&text) {
                        editor.close_completions();
                    }
                    editor.clear_hover();
                    editor.type_char(ch);
                    editor.refilter_completions();
                }
                mark_edited(state, &path);
                if pane == Pane::Primary {
                    maybe_trigger_completion(state, &path, &ch.to_string());
                    maybe_trigger_signature_help(state, &path, &ch.to_string());
                }
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorBackspace { pane } => {
            if let Some(path) = pane_file_path(state, pane) {
                // A Backspace with nothing to delete changed nothing, so it
                // must not arm the settle timer (and the reparse, git diff and
                // LSP `didChange` behind it) either.
                if !find_editor_mut(state, &path).is_some_and(|e| e.backspace()) {
                    return iced::Task::none();
                }
                // Backspacing past the trigger character closes the popup
                // outright (`refilter_completions` handles that); backspacing
                // within the typed prefix instead re-narrows it — the popup
                // must not simply stay frozen at whatever it last showed.
                if let Some(editor) = find_editor_mut(state, &path) {
                    editor.clear_hover();
                    editor.refilter_completions();
                }
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorDelete { pane } => {
            if let Some(path) = pane_file_path(state, pane) {
                // Forward-delete while a completion is open is an unusual
                // enough combination (it deletes text *ahead* of the typed
                // prefix, not part of it) that closing outright is simpler
                // and safer than trying to make it a sensible edit to the
                // prefix.
                if let Some(editor) = find_editor_mut(state, &path) {
                    editor.close_completions();
                    editor.clear_hover();
                }
                if !find_editor_mut(state, &path).is_some_and(|e| e.delete_forward()) {
                    return iced::Task::none();
                }
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorIndent { pane } => {
            if let Some(path) = pane_file_path(state, pane) {
                // A ghost-text suggestion, if showing, wins over both the LSP
                // popup and a real indent — same precedence VS Code gives its
                // own inline suggestions over other Tab behavior. The two
                // can't both be showing at once in practice (see
                // `GhostCompletion`'s own doc comment), but check this first
                // regardless, same as the completions check right below it.
                // Hidden (and so not accepted) while the completion popup
                // is open — see `shell.rs`'s `ghost_text`.
                let ghost_showing = find_editor(state, &path)
                    .is_some_and(|e| e.completions.is_none() && e.ghost_completion.as_ref().is_some_and(|g| g.at == e.cursor));
                if ghost_showing {
                    return update(state, Message::AcceptGhostCompletion);
                }
                // Same completion-popup intercept `EditorInsertText` gives
                // Enter — Tab with the popup open selects the highlighted
                // item rather than indenting.
                let completions_open = find_editor(state, &path).is_some_and(|e| e.completions.is_some());
                if completions_open {
                    return update(state, Message::CompletionSelect);
                }
                // Tab with a snippet expansion in progress jumps to the next
                // placeholder instead of indenting — see `advance_snippet`.
                if find_editor_mut(state, &path).is_some_and(|e| e.advance_snippet()) {
                    return scroll_cursor_into_view(state, pane);
                }
                let tab_size = state.tab_size;
                if let Some(editor) = find_editor_mut(state, &path) {
                    editor.indent(tab_size);
                }
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorDedent { pane } => {
            if let Some(path) = pane_file_path(state, pane) {
                let tab_size = state.tab_size;
                if !find_editor_mut(state, &path).is_some_and(|e| e.dedent(tab_size)) {
                    return iced::Task::none();
                }
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorToggleComment { pane } => {
            if let Some(path) = pane_file_path(state, pane) {
                if !find_editor_mut(state, &path).is_some_and(|e| e.toggle_comment()) {
                    return iced::Task::none();
                }
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::OrganizeImports => {
            if let Some(path) = active_file_path(state) {
                if !find_editor_mut(state, &path).is_some_and(|e| e.organize_imports()) {
                    return iced::Task::none();
                }
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, Pane::Primary);
            }
        }
        Message::RemoveUnusedImports => {
            if let Some(path) = active_file_path(state) {
                if !find_editor_mut(state, &path).is_some_and(|e| e.remove_unused_imports()) {
                    return iced::Task::none();
                }
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, Pane::Primary);
            }
        }
        Message::EditorMove { dir, extend, pane } => {
            // Pin the caret visible for this move rather than leaving it to
            // whatever phase the independent ~530ms `CaretTick` blink
            // happens to be in — held/repeated arrow keys otherwise have a
            // decent chance of moving the cursor while it's mid-blink and
            // invisible, which reads as the caret lagging behind the actual
            // position instead of tracking it immediately.
            state.caret_visible = true;
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                // Up/Down navigate the completion popup when it's open and
                // the user hasn't started a selection-extend (shift+arrow).
                if editor.completions.is_some() && !extend {
                    match dir {
                        Direction::Up => {
                            editor.completion_selected =
                                editor.completion_selected.saturating_sub(1);
                            editor.completion_selected_at = Instant::now();
                            return iced::Task::none();
                        }
                        Direction::Down => {
                            let max = editor
                                .completions
                                .as_ref()
                                .map_or(0, |v| v.len().saturating_sub(1));
                            editor.completion_selected =
                                (editor.completion_selected + 1).min(max);
                            editor.completion_selected_at = Instant::now();
                            return iced::Task::none();
                        }
                        _ => {
                            // Any other cursor movement dismisses the popup.
                            editor.close_completions();
                        }
                    }
                }
                editor.close_snippet();
                // Arrow-key navigation always collapses multi-cursor mode
                // back to one caret — same "any ordinary navigation ends it"
                // rule `EditorClick` below follows.
                editor.extra_cursors.clear();
                editor.move_cursor(dir, extend);
            }
            return scroll_cursor_into_view(state, pane);
        }
        Message::EditorClick { line, col, extend, pane } => {
            state.active_pane = pane;
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.close_snippet();
                editor.clear_hover();
                // A plain click/drag starts a fresh single-cursor selection
                // — multi-cursor mode (`Ctrl+D`, column select) ends the
                // moment the mouse does something that isn't itself
                // building on it (`EditorColumnSelect` is the one mouse
                // gesture that doesn't route through here mid-drag).
                editor.extra_cursors.clear();
                editor.click(line, col, extend);
            }
        }
        Message::EditorSelectNextOccurrence { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.close_snippet();
                editor.clear_hover();
                editor.select_next_occurrence();
            }
            return scroll_cursor_into_view(state, pane);
        }
        Message::LeaderStart => leader_start(state),
        Message::LeaderKey(key) => return leader_key(state, key),
        Message::LeaderCancel => state.leader = None,
        Message::LeaderTick | Message::CompletionDocsTick => {}
        Message::CycleTab(step) => return cycle_tab(state, step),
        Message::CloseSavedTabs => close_saved_tabs(state),
        Message::GitBlameDone(result) => match result {
            Ok(blame) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                push_toast(state, ToastKind::Success, blame.describe(now));
            }
            Err(err) => push_toast(state, ToastKind::Warning, format!("Blame failed: {err}")),
        },
        Message::GitStageDone(result) => {
            match result {
                Ok(did) => push_toast(state, ToastKind::Success, did),
                Err(err) => push_toast(state, ToastKind::Warning, err),
            }
            refresh_changed_files(state);
        }
        Message::EditorJumpOccurrence { forward, pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.clear_hover();
                editor.jump_to_occurrence(forward);
            }
            return scroll_cursor_into_view(state, pane);
        }
        Message::EditorColumnSelect { anchor_line, anchor_col, to_line, to_col, pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.close_snippet();
                editor.clear_hover();
                editor.set_column_selection(anchor_line, anchor_col, to_line, to_col);
            }
        }
        Message::EditorToggleBookmark { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                let line = editor.cursor.line;
                editor.toggle_bookmark(line);
            }
        }
        Message::JumpToFirstOccurrence { line, col, pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.close_snippet();
                editor.clear_hover();
                editor.click(line, col, false);
            }
            return scroll_cursor_into_view(state, pane);
        }
        Message::EditorSelectWord { line, col, pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.close_snippet();
                editor.extra_cursors.clear();
                editor.select_word_at(line, col);
            }
        }
        Message::EditorSelectLine { line, pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.close_snippet();
                editor.extra_cursors.clear();
                editor.select_line_at(line);
            }
        }
        Message::EditorSelectAll { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.close_snippet();
                editor.extra_cursors.clear();
                editor.select_all();
            }
        }
        Message::EditorCopy { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor(state, &path)
                && let Some(text) = editor.selected_text()
            {
                return iced::clipboard::write(text);
            }
        }
        Message::EditorCut { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
                && let Some(text) = editor.cut_selection()
            {
                mark_edited(state, &path);
                return iced::Task::batch([
                    iced::clipboard::write(text),
                    scroll_cursor_into_view(state, pane),
                ]);
            }
        }
        Message::EditorUndo { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
                && editor.undo()
            {
                editor.close_completions();
                editor.close_snippet();
                mark_edited(state, &path);
                // Undo can land the caret anywhere — including a screenful
                // away from wherever the view currently sits.
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorRedo { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
                && editor.redo()
            {
                editor.close_completions();
                editor.close_snippet();
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorPaste { pane } => {
            return iced::clipboard::read().map(move |text| Message::EditorPasteWithText { text, pane });
        }
        Message::EditorPasteWithText { text, pane } => {
            if let Some(text) = text
                && let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_completions();
                editor.close_snippet();
                editor.insert_text(&text);
                mark_edited(state, &path);
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorScrolled { offset, viewport_height, offset_x, viewport_width, pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.scroll_offset = offset;
                editor.viewport_height = viewport_height;
                editor.scroll_offset_x = offset_x;
                editor.viewport_width = viewport_width;
            }
        }
        Message::EditorScrollTo { pane, offset } => {
            if let Some(path) = pane_file_path(state, pane)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.scroll_offset = offset;
                let offset_x = editor.scroll_offset_x;
                let scroll_id = match pane {
                    Pane::Primary => editor_scroll_id(),
                    Pane::Split => split_editor_scroll_id(),
                    Pane::Solo(id) => solo_editor_scroll_id(id),
                };
                return iced::widget::operation::scroll_to(
                    scroll_id,
                    iced::widget::scrollable::AbsoluteOffset { x: offset_x, y: offset },
                );
            }
        }
        Message::CaretTick => state.caret_visible = !state.caret_visible,
        Message::EditSettleTick => {
            if state.edit_settled_at.is_some_and(|at| at.elapsed() >= EDIT_SETTLE) {
                flush_pending_edits(state);
                maybe_trigger_ghost_completion(state);
            }
        }
        Message::Lsp(event) => match event {
            LspEvent::Ready(sender) => {
                let was_starting = matches!(state.lsp_status, LspStatus::Starting);
                state.lsp_status = LspStatus::Ready;
                state.lsp_progress.clear();
                state.lsp_sender = Some(sender);
                for path in open_file_paths(state) {
                    send_did_open_for(state, &path);
                }
                if was_starting {
                    let name = active_server_name(state);
                    push_toast(state, ToastKind::Success, format!("{name} ready"));
                }
            }
            LspEvent::Diagnostics { uri, diagnostics } => {
                if let Some(path) = uri.to_file_path().ok()
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.diagnostics =
                        Rc::new(convert_diagnostics(&editor.document, diagnostics));
                }
            }
            LspEvent::InlayHints { uri, hints } => {
                if let Some(path) = uri.to_file_path().ok()
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.inlay_hints = Rc::new(convert_inlay_hints(&editor.document, hints));
                }
            }
            LspEvent::Completions { uri, line, character, items } => {
                if let Some(path) = uri.to_file_path().ok()
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    // Discard stale results: only apply if the anchor the
                    // request was sent for is still the one in effect.
                    let anchor = editor.completion_anchor;
                    if anchor.line == line as usize {
                        let line_text = editor.document.line_text(anchor.line);
                        let anchor_utf16 = char_col_to_utf16_col(&line_text, anchor.col);
                        if anchor_utf16 == character {
                            // `set_completions` re-filters against whatever's
                            // been typed since (`editor.cursor`, live) rather
                            // than showing the raw response — the user may
                            // have kept typing past the trigger while this
                            // was in flight.
                            editor.set_completions(items);
                        }
                    }
                }
            }
            LspEvent::Hover { uri, line, character, text } => {
                if let Some(path) = uri.to_file_path().ok()
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.apply_hover_response(line, character, text);
                }
            }
            LspEvent::SignatureHelp { uri, line, character, signatures, active_signature, active_parameter } => {
                if let Some(path) = uri.to_file_path().ok()
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.apply_signature_help_response(line, character, signatures, active_signature, active_parameter);
                }
            }
            LspEvent::Progress { token, title, message, percentage, done } => {
                if done {
                    state.lsp_progress.remove(&token);
                } else {
                    let entry = state.lsp_progress.entry(token).or_insert_with(|| LspProgressEntry {
                        title: title.clone().unwrap_or_default(),
                        message: None,
                        percentage: None,
                    });
                    if let Some(title) = title {
                        entry.title = title;
                    }
                    if message.is_some() {
                        entry.message = message;
                    }
                    if percentage.is_some() {
                        entry.percentage = percentage;
                    }
                }
            }
            LspEvent::Definition { uri, line, character, locations } => {
                // A reply riding this exact shape can be either an explicit
                // F12/"Go to Definition" or the passive hover-driven "quick
                // peek" (roadmap item 12) — see `HoverDebounceTick`'s and
                // `Message::GoToDefinition`'s own comments on why they
                // share it. `peek_requested_at` tells the two apart by
                // position; only a genuine peek reply is routed to
                // `apply_peek_response` instead of navigated to.
                let is_peek = uri
                    .to_file_path()
                    .ok()
                    .and_then(|path| find_editor(state, &path))
                    .is_some_and(|editor| editor.peek_requested_at(line, character));
                if is_peek {
                    let preview = locations.first().and_then(|loc| build_peek_preview(state, loc));
                    if let Some(path) = uri.to_file_path().ok()
                        && let Some(editor) = find_editor_mut(state, &path)
                    {
                        editor.apply_peek_response(line, character, preview);
                    }
                    return iced::Task::none();
                }
                return apply_locations(state, locations, "Definition");
            }
            LspEvent::References { locations, .. } => {
                return apply_locations(state, locations, "References");
            }
            LspEvent::RenameResult { edits, .. } => apply_rename(state, edits),
            LspEvent::WorkspaceSymbols { query, symbols } => {
                // Drops a response for a query the user has since typed past
                // — same staleness guard `SearchCompleted` uses for the
                // sidebar's own search-as-you-type.
                if query == state.workspace_symbol_query {
                    state.workspace_symbol_results = symbols;
                }
            }
            LspEvent::NeedsInstall => {
                // Binary not on PATH and not in the managed dir — kick off
                // a background install and show progress in the status bar.
                if !matches!(state.lsp_status, LspStatus::Installing) {
                    if let Some(lang) = active_lsp_language(state) {
                        state.lsp_status = LspStatus::Installing;
                        state.lsp_progress.clear();
                        return start_server_install(lang);
                    }
                }
            }
            LspEvent::Unavailable(reason) => {
                state.lsp_status = LspStatus::Unavailable(reason.clone());
                state.lsp_progress.clear();
                state.lsp_sender = None;
                let name = active_server_name(state);
                push_toast(state, ToastKind::Warning, format!("{name} unavailable: {reason}"));
            }
        },
        Message::CopilotCompletion(event) => match event {
            CopilotCompletionEvent::Ready(sender) => {
                state.copilot_completion_status = CopilotCompletionStatus::Ready;
                state.copilot_completion_sender = Some(sender);
                for path in open_file_paths(state) {
                    send_copilot_did_open_for(state, &path);
                }
            }
            CopilotCompletionEvent::Suggestion { uri, line, character, item } => {
                if let Some(path) = uri.to_file_path().ok()
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    // Discard stale results: only apply if the cursor is
                    // still exactly where this request was sent for — see
                    // `GhostCompletion`'s own doc comment.
                    let cursor = editor.cursor;
                    if cursor.line == line as usize {
                        let line_text = editor.document.line_text(cursor.line);
                        if char_col_to_utf16_col(&line_text, cursor.col) == character {
                            editor.ghost_completion = item.and_then(|item| {
                                let insert_text = item.get("insertText").and_then(|v| v.as_str())?.to_string();
                                if insert_text.is_empty() {
                                    return None;
                                }
                                Some(GhostCompletion { at: cursor, insert_text, item })
                            });
                        }
                    }
                }
            }
            CopilotCompletionEvent::Unavailable(reason) => {
                state.copilot_completion_status = CopilotCompletionStatus::Unavailable(reason);
                state.copilot_completion_sender = None;
            }
        },
        Message::AcceptGhostCompletion => {
            if let Some(path) = active_file_path(state) {
                let ghost = find_editor(state, &path).and_then(|editor| {
                    let ghost = editor.ghost_completion.as_ref()?;
                    (ghost.at == editor.cursor).then(|| ghost.clone())
                });
                if let Some(ghost) = ghost {
                    if let Some(editor) = find_editor_mut(state, &path) {
                        editor.close_ghost_completion();
                        editor.insert_text(&ghost.insert_text);
                    }
                    mark_edited(state, &path);
                    if let Some(sender) = state.copilot_completion_sender.as_mut() {
                        let _ = sender.try_send(CopilotCompletionCommand::Accepted { item: ghost.item });
                    }
                    return scroll_cursor_into_view(state, Pane::Primary);
                }
            }
        }
        Message::DismissGhostCompletion => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.close_ghost_completion();
            }
        }
        Message::FilesChanged(events) => {
            refresh_tree(state);
            refresh_changed_files(state);
            for event in &events {
                if let WatchEvent::Changed(path) | WatchEvent::Created(path) = event {
                    reload_editor_from_disk(state, path);
                }
            }
            // Invalidates `start_search`'s "same query as last time" cache
            // hit — a changed/created/deleted file can change what a repeat
            // of the current query would find, so the next search for it
            // must actually re-scan rather than trusting the old results.
            if !events.is_empty() {
                state.search_last_query.clear();
            }
        }
        Message::ToggleDirCollapsed(path) => {
            if !state.collapsed_dirs.remove(&path) {
                state.collapsed_dirs.insert(path);
            }
            persist_session(state);
        }
        Message::JsonToggle(key) => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
                && !editor.json_collapsed.remove(&key)
            {
                editor.json_collapsed.insert(key);
            }
        }
        Message::JsonToggleTextMode => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.json_text_mode = !editor.json_text_mode;
            }
        }
        // Debounced, like VSCode's search-as-you-type: typing just records
        // *when* (`search_query_changed_at`), not a search itself — the
        // recurring `SearchDebounceTick` starts one once typing pauses.
        // Never live-per-keystroke: `run_search` walks and reads every
        // matching file in the project, and even off the UI thread (see
        // `start_search`), starting that fresh on every single keystroke
        // is wasted, cancelled-a-moment-later work.
        Message::SearchQueryChanged(query) => {
            state.search_query = query;
            if state.search_query.is_empty() {
                // Nothing to debounce — clear immediately rather than
                // waiting a tick to notice there's nothing to search.
                state.search_query_changed_at = None;
                state.search_results.clear();
                state.search_last_query.clear();
                state.search_elapsed = Duration::ZERO;
                state.search_in_progress = false;
                if let Some(handle) = state.search_task_handle.take() {
                    handle.abort();
                }
            } else {
                state.search_query_changed_at = Some(Instant::now());
            }
        }
        Message::SearchSubmit => {
            focus_search(state);
            return start_search(state);
        }
        Message::SearchDebounceTick => {
            let due = state.search_query_changed_at.is_some_and(|at| at.elapsed() >= SEARCH_DEBOUNCE_DELAY);
            if due {
                state.search_query_changed_at = None;
                return start_search(state);
            }
        }
        Message::SearchCompleted(outcome) => {
            // A search superseded by further typing before it finished
            // still runs to completion in the background (see
            // `start_search`'s doc on what "cancel" can guarantee here) —
            // this is what actually discards its result. `search_in_progress`/
            // `search_task_handle` are deliberately untouched when stale:
            // they belong to whatever search is *actually* still running.
            if outcome.query == state.search_query {
                state.search_results = outcome.results;
                state.search_last_query = outcome.query;
                state.search_elapsed = outcome.elapsed;
                state.search_in_progress = false;
                state.search_task_handle = None;
            }
        }
        Message::SearchResultSelected { path, line, col } => {
            open_or_focus_file(state, path.clone());
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.cursor = CursorPos { line, col };
            }
        }
        Message::TogglePalette => {
            state.palette_open = !state.palette_open;
            if state.palette_open {
                state.palette_query.clear();
                state.palette_selected = 0;
                state.settings_open = false;
                state.quick_open_open = false;
                return iced::widget::operation::focus(palette_query_id());
            }
        }
        Message::ClosePalette => state.palette_open = false,
        Message::ToggleQuickOpen => {
            state.quick_open_open = !state.quick_open_open;
            if !state.quick_open_open {
                state.quick_open_scope = QuickOpenScope::Recent;
            }
            if state.quick_open_open {
                state.quick_open_query.clear();
                state.quick_open_selected = 0;
                state.palette_open = false;
                state.settings_open = false;
                return iced::widget::operation::focus(quick_open_query_id());
            }
        }
        Message::CloseQuickOpen => {
            state.quick_open_open = false;
            state.quick_open_scope = QuickOpenScope::Recent;
        }
        Message::QuickOpenQueryChanged(query) => {
            state.quick_open_query = query;
            state.quick_open_selected = 0;
        }
        Message::QuickOpenExecute => {
            state.quick_open_open = false;
            if let Some(path) = filtered_quick_open_entries(state).get(state.quick_open_selected).cloned() {
                open_or_focus_file(state, path);
            }
            state.quick_open_scope = QuickOpenScope::Recent;
        }
        Message::QuickOpenOpen(path) => {
            state.quick_open_open = false;
            state.quick_open_scope = QuickOpenScope::Recent;
            open_or_focus_file(state, path);
        }
        Message::OpenGoToLine => {
            if active_file_path(state).is_some() {
                state.palette_open = true;
                state.palette_query = ":".to_string();
                state.palette_selected = 0;
                state.settings_open = false;
                return iced::widget::operation::focus(palette_query_id());
            }
        }
        Message::PaletteQueryChanged(query) => {
            state.palette_query = query;
            state.palette_selected = 0;
            // Workspace symbol search — fired per-keystroke like completion/
            // signature-help requests already are elsewhere, not debounced;
            // deduped against `workspace_symbol_query` so retyping the same
            // text (e.g. typing then backspacing back to it) doesn't
            // re-request. `filtered_palette_entries` renders whatever's in
            // `workspace_symbol_results` for as long as it's showing.
            if let Some(rest) = state.palette_query.strip_prefix('#') {
                let rest = rest.trim();
                if !rest.is_empty() && rest != state.workspace_symbol_query && matches!(state.lsp_status, LspStatus::Ready) {
                    state.workspace_symbol_query = rest.to_string();
                    if let Some(sender) = state.lsp_sender.as_mut() {
                        let _ = sender.try_send(LspCommand::WorkspaceSymbol { query: rest.to_string() });
                    }
                }
            }
        }
        // Also drives quick-open's arrow-key navigation: the two overlays
        // are mutually exclusive (see `ToggleQuickOpen`/`TogglePalette`), and
        // `global_keys` has no `State` access to pick the right message
        // itself, so this checks which one is actually open instead of
        // introducing a parallel `QuickOpenMove`.
        Message::PaletteMove(delta) => {
            if state.quick_open_open {
                let len = filtered_quick_open_entries(state).len();
                state.quick_open_selected = if len == 0 {
                    0
                } else {
                    ((state.quick_open_selected as i32 + delta).rem_euclid(len as i32)) as usize
                };
            } else {
                let len = filtered_palette_entries(state).len();
                state.palette_selected = if len == 0 {
                    0
                } else {
                    ((state.palette_selected as i32 + delta).rem_euclid(len as i32)) as usize
                };
            }
        }
        Message::PaletteExecute => {
            state.palette_open = false;
            if let Some(entry) = filtered_palette_entries(state).get(state.palette_selected) {
                return run_palette_action(state, entry.action.clone());
            }
        }
        Message::PaletteRun(action) => {
            state.palette_open = false;
            return run_palette_action(state, action);
        }
        Message::ToggleSettings => {
            state.settings_open = !state.settings_open;
            if state.settings_open {
                state.palette_open = false;
                state.quick_open_open = false;
            }
            state.theme_preview = None;
        }
        Message::CloseSettings => {
            state.settings_open = false;
            state.theme_preview = None;
        }
        Message::SetDensity(density) => {
            state.density = density;
            persist_settings(state);
        }
        Message::SetSyntaxTheme(syntax) => set_syntax_theme(state, syntax),
        Message::ToggleSyntaxThemeBackground => {
            state.syntax_theme_background = !state.syntax_theme_background;
            persist_settings(state);
        }
        Message::ToggleItalicSyntax => {
            state.italic_syntax = !state.italic_syntax;
            persist_settings(state);
        }
        Message::ToggleRelativeLineNumbers => {
            state.relative_line_numbers = !state.relative_line_numbers;
            persist_settings(state);
        }
        Message::ToggleTodoHighlights => {
            state.todo_highlights = !state.todo_highlights;
            persist_settings(state);
        }
        Message::ToggleColorPreviews => {
            state.color_previews = !state.color_previews;
            persist_settings(state);
        }
        Message::ToggleFollowWallpaper => {
            state.follow_wallpaper = !state.follow_wallpaper;
            if state.follow_wallpaper {
                state.wallpaper_scheme = load_wallpaper_scheme();
            }
            persist_settings(state);
        }
        Message::ToggleWallpaperSyntax => {
            state.wallpaper_syntax = !state.wallpaper_syntax;
            persist_settings(state);
        }
        Message::WallpaperSchemeChanged(scheme) => {
            if scheme.is_some() {
                state.wallpaper_scheme = scheme;
            }
        }
        Message::ToggleProblemLens => {
            state.problem_lens_enabled = !state.problem_lens_enabled;
            persist_settings(state);
        }
        Message::SetSettingsCategory(category) => state.settings_category = category,
        Message::ToggleGitStatusInTree => {
            state.git_status_in_tree = !state.git_status_in_tree;
            persist_settings(state);
        }
        Message::ToggleShowHiddenFiles => {
            state.show_hidden_files = !state.show_hidden_files;
            persist_settings(state);
            if !state.root.as_os_str().is_empty() {
                refresh_tree(state);
            }
        }
        Message::ToggleSaveOnFocusLoss => {
            state.save_on_focus_loss = !state.save_on_focus_loss;
            persist_settings(state);
        }
        Message::SetAutosaveInterval(secs) => {
            state.autosave_interval_secs = secs;
            persist_settings(state);
        }
        Message::AutosaveTick => save_all_dirty_files(state),
        Message::ToggleLspEnabled => {
            state.lsp_enabled = !state.lsp_enabled;
            persist_settings(state);
            if state.lsp_enabled {
                // The subscription (gated on `lsp_enabled`, see
                // `subscription`) picks this up and spawns a fresh worker;
                // `Starting` holds until its `Ready`/`Unavailable` lands.
                state.lsp_status = LspStatus::Starting;
                state.lsp_progress.clear();
            } else {
                // Dropping the subscription tears down the running worker
                // (`kill_on_drop` kills its `rust-analyzer` child); clear
                // the stale sender and every open editor's diagnostics so
                // nothing lingers from before the server went away.
                state.lsp_sender = None;
                state.lsp_status = LspStatus::Disabled;
                state.lsp_progress.clear();
                for tab in &mut state.open_tabs {
                    if let OpenTab::File(editor) = tab {
                        editor.diagnostics = Rc::new(Vec::new());
                    }
                }
            }
        }
        Message::ToggleRustAnalyzerLowMemory => {
            state.rust_analyzer_low_memory = !state.rust_analyzer_low_memory;
            persist_settings(state);
            // The flag is part of the LSP subscription key for Rust only, so
            // iced tears down the running rust-analyzer and spawns a new one
            // with the new options. Mirror `ToggleLspEnabled`'s "on" branch
            // so nothing is sent to the dying worker in between.
            if state.lsp_enabled && !state.welcome_open && active_lsp_language(state) == Some(LspLanguage::Rust) {
                state.lsp_sender = None;
                state.lsp_status = LspStatus::Starting;
                state.lsp_progress.clear();
            }
        }
        Message::ToggleCopilotInline => {
            state.copilot_inline_enabled = !state.copilot_inline_enabled;
            persist_settings(state);
            if state.copilot_inline_enabled {
                state.copilot_completion_status = CopilotCompletionStatus::Starting;
            } else {
                state.copilot_completion_sender = None;
                state.copilot_completion_status = CopilotCompletionStatus::Disabled;
                for tab in &mut state.open_tabs {
                    if let OpenTab::File(editor) = tab {
                        editor.close_ghost_completion();
                    }
                }
            }
        }
        Message::WindowUnfocused => {
            if state.save_on_focus_loss {
                save_all_dirty_files(state);
            }
            // A checkpoint for whatever drifted since the last discrete
            // session-changing action (`persist_session`'s other call
            // sites) without saving on every keystroke/cursor move — most
            // notably the active tab's cursor position, which otherwise
            // only gets captured on a tab switch/open/close. Unconditional,
            // unlike `save_on_focus_loss` above: that toggle is about
            // writing file *contents* to disk, a materially bigger
            // decision than recording where tabs/cursors/panels are.
            persist_session(state);
        }
        Message::WindowFocused => {
            if !state.welcome_open {
                refresh_tree(state);
                refresh_changed_files(state);
            }
        }
        Message::WindowResized(id, width, height) => {
            if state.main_window_id == Some(id) {
                state.window_width = width;
                state.window_height = height;
            }
        }
        Message::WindowClosed(id) => {
            state.solo_windows.remove(&id);
            if state.main_window_id == Some(id) {
                return iced::exit();
            }
        }
        Message::OpenInNewWindow(path) => {
            state.ctx_menu = None;
            return open_in_new_window(state, path);
        }
        Message::MouseMoved(pos) => state.mouse_pos = pos,
        Message::OpenShortcutsHelp => {
            state.settings_open = true;
            state.settings_category = SettingsCategory::Shortcuts;
            state.palette_open = false;
        }
        Message::SetEditorFontSize(size) => {
            state.editor_font_size = size.clamp(EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX);
            persist_settings(state);
        }
        Message::SetUiFontScale(scale) => {
            state.ui_font_scale = scale.clamp(UI_FONT_SCALE_MIN, UI_FONT_SCALE_MAX);
            persist_settings(state);
        }
        Message::SetMarkdownPreviewZoom(zoom) => {
            state.markdown_preview_zoom = zoom.clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX);
            persist_settings(state);
        }
        Message::SetTabSize(size) => {
            state.tab_size = size.clamp(TAB_SIZE_MIN, TAB_SIZE_MAX);
            persist_settings(state);
        }
        Message::ToggleShowLineNumbers => {
            state.show_line_numbers = !state.show_line_numbers;
            persist_settings(state);
        }
        Message::ToggleWordWrap => {
            state.word_wrap = !state.word_wrap;
            persist_settings(state);
        }
        Message::ToggleBracketColorization => {
            state.bracket_pair_colorization = !state.bracket_pair_colorization;
            persist_settings(state);
        }
        Message::ToggleInlayHintsLanguage(language) => {
            let id = language.language_id();
            if !state.inlay_hints_disabled_languages.remove(id) {
                state.inlay_hints_disabled_languages.insert(id.to_string());
            }
            persist_settings(state);
            if let Some(path) = active_file_path(state) {
                request_inlay_hints_for(state, &path);
            }
        }
        Message::DismissToast(id) => state.toasts.retain(|t| t.id != id),
        Message::PruneToasts => {
            state.toasts.retain(|t| t.created_at.elapsed() < TOAST_LIFETIME);
            if state.flash.as_ref().is_some_and(|f| f.created_at.elapsed() >= FLASH_LIFETIME) {
                state.flash = None;
            }
        }
        Message::ToggleSplitView => toggle_split_view(state),
        Message::EditorSave => return save_current_file(state),
        Message::ToggleFind => {
            let last_find_query = state.last_find_query.clone();
            let mut closed = false;
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                if editor.find.is_some() {
                    editor.find = None;
                    closed = true;
                } else {
                    let initial_query = editor
                        .selection()
                        .map(|(start, end)| editor.document.text().slice(start..end).to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(last_find_query);
                    editor.find = Some(FindState {
                        query: initial_query,
                        ..FindState::default()
                    });
                    editor.refind();
                    return iced::widget::operation::focus(find_query_id());
                }
            }
            if closed {
                persist_session(state);
            }
        }
        Message::CloseFind => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.find = None;
                let task = hold_scroll_position(editor, Pane::Primary);
                persist_session(state);
                return task;
            }
            persist_session(state);
        }
        Message::FindQueryChanged(query) => {
            state.last_find_query = query.clone();
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                if let Some(find) = editor.find.as_mut() {
                    find.query = query;
                    find.current = 0;
                    find.just_wrapped = false;
                    find.confirm_replace_all = false;
                }
                editor.refind();
            }
        }
        Message::FindNext => return find_step(state, 1),
        Message::FindPrev => return find_step(state, -1),
        Message::ToggleReplace => {
            let last_find_query = state.last_find_query.clone();
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                if let Some(find) = editor.find.as_mut() {
                    find.replace_open = !find.replace_open;
                    find.confirm_replace_all = false;
                } else {
                    let initial_query = editor
                        .selection()
                        .map(|(start, end)| editor.document.text().slice(start..end).to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(last_find_query);
                    editor.find = Some(FindState {
                        query: initial_query,
                        replace_open: true,
                        ..FindState::default()
                    });
                    editor.refind();
                }
                return iced::widget::operation::focus(find_query_id());
            }
        }
        Message::ReplaceQueryChanged(text) => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
                && let Some(find) = editor.find.as_mut()
            {
                find.replace_query = text;
            }
        }
        Message::ReplaceOne => return replace_current_match(state),
        Message::ReplaceAll => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
                && let Some(find) = editor.find.as_mut()
                && !find.matches.is_empty()
            {
                find.confirm_replace_all = true;
            }
        }
        Message::ConfirmReplaceAll => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
                && let Some(find) = editor.find.as_mut()
            {
                find.confirm_replace_all = false;
            }
            replace_all_matches(state);
        }
        Message::CancelReplaceAll => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
                && let Some(find) = editor.find.as_mut()
            {
                find.confirm_replace_all = false;
            }
        }
        Message::ToggleFindHelp => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
                && let Some(find) = editor.find.as_mut()
            {
                find.help_open = !find.help_open;
            }
        }
        Message::BeginDraft(kind) => {
            // Pre-existing gap, fixed alongside this feature: `⌘N`/`⇧⌘N`
            // (`global_keys`) aren't otherwise gated on a project being
            // open. Without this, they'd start an invisible draft (the
            // sidebar tree isn't rendered at all during `welcome_open`)
            // targeting `state.root` — which at that point is `PathBuf::new()`,
            // so committing it would write into the process's CWD.
            if !state.welcome_open {
                return begin_draft(state, kind, state.root.clone());
            }
        }
        Message::BeginDraftIn(kind, dir) => return begin_draft(state, kind, dir),
        Message::BeginRename(path) => return begin_rename(state, path),
        Message::DraftTextChanged(text) => {
            if let Some(draft) = state.draft.as_mut() {
                draft.text = text;
            }
        }
        Message::CommitDraft => commit_draft(state),
        Message::CancelDraft => state.draft = None,
        Message::CollapseAllDirs => {
            state.collapsed_dirs = fs_tree::flatten_dirs(&state.tree).into_iter().map(Path::to_path_buf).collect();
            push_flash(state, "TREE COLLAPSED");
        }
        Message::OpenTreeContext(target) => {
            state.ctx_menu = Some(ContextMenu {
                target,
                confirm_delete: false,
                x: state.mouse_pos.x,
                y: state.mouse_pos.y,
            });
            state.overflow_open = false;
            state.projects_open = false;
        }
        Message::CloseTreeContext => state.ctx_menu = None,
        Message::CopyPath(path) => {
            state.ctx_menu = None;
            let label = path.strip_prefix(&state.root).unwrap_or(&path).display().to_string();
            push_flash(state, format!("PATH COPIED // {label}"));
            return iced::clipboard::write(path.display().to_string());
        }
        Message::PromptDeletePath => {
            if let Some(ctx) = state.ctx_menu.as_mut() {
                ctx.confirm_delete = true;
            }
        }
        Message::DeletePath(path) => delete_path(state, path),
        Message::PromptDiscardChange(path) => state.pending_discard = Some(path),
        Message::CancelDiscardChange => state.pending_discard = None,
        Message::ConfirmDiscardChange(path) => discard_change(state, path),
        Message::PromptRevertLine { line } => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.pending_revert_line = Some(line);
            }
        }
        Message::CancelRevertLine => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.pending_revert_line = None;
            }
        }
        Message::RevertLine { line } => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
                && editor.revert_line(line)
            {
                recompute_diff_for(state, &path);
            }
        }
        Message::ToggleDiffHunkSelected { path, hunk_id } => {
            if let Some(editor) = find_editor_mut(state, &path)
                && !editor.diff_selected_hunks.remove(&hunk_id)
            {
                editor.diff_selected_hunks.insert(hunk_id);
            }
        }
        Message::PromptRevertSelectedHunks(path) => {
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.pending_hunk_revert = true;
            }
        }
        Message::CancelRevertSelectedHunks(path) => {
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.pending_hunk_revert = false;
            }
        }
        Message::ConfirmRevertSelectedHunks(path) => {
            let reverted = find_editor_mut(state, &path).is_some_and(|editor| {
                editor.pending_hunk_revert = false;
                let targets: Vec<usize> = editor
                    .hunks
                    .iter()
                    .filter(|hunk| editor.diff_selected_hunks.contains(&hunk.range.start))
                    .flat_map(|hunk| hunk.marks.iter().map(|(new_line, _)| *new_line))
                    .collect();
                editor.diff_selected_hunks.clear();
                editor.revert_lines(&targets)
            });
            if reverted {
                recompute_diff_for(state, &path);
            }
        }
        Message::ToggleDiffIgnoreWhitespace => {
            state.diff_ignore_whitespace = !state.diff_ignore_whitespace;
            for path in open_file_paths(state) {
                recompute_diff_for(state, &path);
            }
        }
        Message::ToggleDiffViewMode => {
            state.diff_view_mode = match state.diff_view_mode {
                DiffViewMode::Unified => DiffViewMode::SideBySide,
                DiffViewMode::SideBySide => DiffViewMode::Unified,
            };
        }
        Message::CloseOtherTabs => {
            state.overflow_open = false;
            close_other_tabs(state);
        }
        Message::RevealActiveInTree => {
            state.overflow_open = false;
            reveal_active_in_tree(state);
        }
        Message::ReopenClosedTab => {
            state.overflow_open = false;
            reopen_closed_tab(state);
        }
        Message::OpenTerminal => {
            if sidebar::launch_terminal_in_dir(&state.root) {
                push_toast(state, ToastKind::Success, "Opened a terminal in the project folder.");
            } else {
                push_toast(state, ToastKind::Warning, "Couldn't open a terminal automatically \u{2014} no known terminal emulator found.");
            }
        }
        Message::OpenProjectFolder => {
            if let Err(err) = sidebar::open_project_in_file_manager(&state.root) {
                crate::logging::error(format!("failed to open project folder externally: {err}"));
                push_toast(state, ToastKind::Warning, "Couldn't open the project folder.");
            }
        }
        Message::OpenFolderDialog => {
            state.projects_open = false;
            if state.loading_project.is_some() {
                return iced::Task::none();
            }
            return iced::Task::perform(pick_folder(), |path| Message::FolderDialogResult(path, false));
        }
        Message::NewProjectDialog => {
            state.projects_open = false;
            if state.loading_project.is_some() {
                return iced::Task::none();
            }
            return iced::Task::perform(pick_folder(), |path| Message::FolderDialogResult(path, true));
        }
        Message::FolderDialogResult(path, init_git) => {
            if let Some(path) = path {
                if state.welcome_open {
                    return start_loading_project(state, path, init_git);
                }
                state.pending_project_open = Some(PendingProjectOpen::Folder(path, init_git));
            }
        }
        Message::OpenFileDialog => {
            state.projects_open = false;
            return iced::Task::perform(pick_file(), Message::FileDialogResult);
        }
        Message::FileDialogResult(path) => {
            let Some(path) = path else {
                return iced::Task::none();
            };
            // No project open yet — a project needs a folder root, so
            // bootstrap one from the picked file's own parent directory,
            // then open the file itself once that finishes loading (see
            // `pending_solo_open`). Already in a project: just add it and
            // pop the solo window immediately, no load to wait on.
            if state.welcome_open {
                if state.loading_project.is_some() {
                    return iced::Task::none();
                }
                state.pending_solo_open = Some(path.clone());
                let root = path.parent().map(Path::to_path_buf).unwrap_or_else(|| path.clone());
                return start_loading_project(state, root, false);
            }
            return open_in_new_window(state, path);
        }
        Message::RecentProjectPicked(path) => {
            state.projects_open = false;
            if state.loading_project.is_some() {
                return iced::Task::none();
            }
            if state.welcome_open {
                return start_loading_project(state, path, false);
            }
            state.pending_project_open = Some(PendingProjectOpen::Recent(path));
        }
        Message::OpenPendingProjectInNewWindow => {
            if let Some(pending) = state.pending_project_open.take() {
                spawn_project_window(state, pending.path().to_path_buf());
            }
        }
        Message::OpenPendingProjectInThisWindow => {
            if let Some(pending) = state.pending_project_open.take() {
                return match pending {
                    PendingProjectOpen::Recent(path) => start_loading_project(state, path, false),
                    PendingProjectOpen::Folder(path, init_git) => start_loading_project(state, path, init_git),
                };
            }
        }
        Message::CancelPendingProjectOpen => state.pending_project_open = None,
        Message::CloseProject => close_project(state),
        Message::ProjectLoaded(loaded) => {
            apply_loaded_project(state, *loaded);
            if let Some(path) = state.pending_solo_open.take() {
                return open_in_new_window(state, path);
            }
        }
        Message::SaveAsResult(old_path, new_path) => {
            if let Some(new_path) = new_path {
                complete_save_as(state, old_path, new_path);
            }
        }
        Message::EscapePressed if state.leader.is_some() => state.leader = None,
        Message::EscapePressed => {
            let completions_open = active_file_path(state)
                .and_then(|ref path| find_editor(state, path))
                .is_some_and(|e| e.completions.is_some());
            if completions_open {
                if let Some(path) = active_file_path(state)
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.close_completions();
                }
                return iced::Task::none();
            }
            let signature_help_open = active_file_path(state)
                .and_then(|ref path| find_editor(state, path))
                .is_some_and(|e| e.signature_help.is_some());
            if signature_help_open {
                if let Some(path) = active_file_path(state)
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.signature_help = None;
                }
                return iced::Task::none();
            }
            let snippet_active = active_file_path(state)
                .and_then(|ref path| find_editor(state, path))
                .is_some_and(|e| e.snippet_active());
            if snippet_active {
                if let Some(path) = active_file_path(state)
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.close_snippet();
                }
                return iced::Task::none();
            }
            let multi_cursor_active = active_file_path(state)
                .and_then(|ref path| find_editor(state, path))
                .is_some_and(|e| !e.extra_cursors.is_empty());
            if multi_cursor_active {
                if let Some(path) = active_file_path(state)
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.extra_cursors.clear();
                }
                return iced::Task::none();
            }
            let find_open = active_file_path(state)
                .and_then(|path| find_editor(state, &path))
                .is_some_and(|editor| editor.find.is_some());
            let revert_line_armed = active_file_path(state)
                .and_then(|path| find_editor(state, &path))
                .is_some_and(|editor| editor.pending_revert_line.is_some());
            if find_open {
                if let Some(path) = active_file_path(state)
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.find = None;
                    return hold_scroll_position(editor, Pane::Primary);
                }
            } else if revert_line_armed {
                if let Some(path) = active_file_path(state)
                    && let Some(editor) = find_editor_mut(state, &path)
                {
                    editor.pending_revert_line = None;
                }
            } else if state.tab_switcher.is_some() {
                state.tab_switcher = None;
            } else if state.draft.is_some() {
                state.draft = None;
            } else if state.rename_prompt.is_some() {
                state.rename_prompt = None;
            } else if state.editor_ctx_menu.is_some() {
                state.editor_ctx_menu = None;
            } else if state.ctx_menu.is_some() {
                state.ctx_menu = None;
            } else if state.pending_project_open.is_some() {
                state.pending_project_open = None;
            } else if state.overflow_open {
                state.overflow_open = false;
            } else if state.projects_open {
                state.projects_open = false;
            } else if state.palette_open {
                state.palette_open = false;
            } else if state.quick_open_open {
                state.quick_open_open = false;
            } else if state.settings_open {
                state.settings_open = false;
            }
        }
        Message::ServerInstallComplete(result) => {
            match result {
                Ok(()) => {
                    // Bump the restart token so the subscription key changes
                    // and iced tears down the idle worker, spawning a fresh
                    // one that will now find the installed binary.
                    state.lsp_restart_token += 1;
                    state.lsp_status = LspStatus::Starting;
                    state.lsp_progress.clear();
                    let name = active_server_name(state);
                    push_toast(state, ToastKind::Success, format!("{name} installed"));
                }
                Err(reason) => {
                    state.lsp_status = LspStatus::Unavailable(reason.clone());
                    state.lsp_progress.clear();
                    let name = active_server_name(state);
                    push_toast(state, ToastKind::Error, format!("{name} install failed: {reason}"));
                }
            }
        }
        Message::CompletionSelect => {
            if let Some(path) = active_file_path(state) {
                let selected = find_editor(state, &path).and_then(|editor| {
                    let items = editor.completions.as_ref()?;
                    let sel = editor.completion_selected.min(items.len().saturating_sub(1));
                    let item = items.get(sel)?.clone();
                    Some((item, editor.completion_anchor, editor.cursor))
                });
                if let Some((item, anchor, cursor)) = selected {
                    if let Some(editor) = find_editor_mut(state, &path) {
                        editor.close_completions();
                        // Replace text typed since the trigger with the completion.
                        let start = editor.document.char_index(anchor.line, anchor.col);
                        let end = editor.document.char_index(cursor.line, cursor.col);
                        if start <= end {
                            // `edit_remove`, not `document.remove`: accepting a
                            // completion is an edit like any other, and its
                            // highlight spans have to slide with it.
                            editor.edit_remove(start..end);
                            editor.cursor = editor.document.line_col(start).into();
                        }
                        let raw = item.insert_text.as_deref().unwrap_or(item.label.as_str());
                        // Snippets (`fn ${1:name}(${2:args}) {\n    $0\n}` and
                        // the like) need their `$`-placeholder syntax parsed
                        // out before insertion — inserting `raw` verbatim
                        // would put the literal dollar-sign syntax in the
                        // buffer. Plain-text items (`insert_text_format`
                        // unset or `PlainText`) just insert as-is, same as
                        // before.
                        if item.insert_text_format == Some(lsp::InsertTextFormat::SNIPPET) {
                            let parsed = crate::snippet::parse(raw);
                            editor.insert_text(&parsed.text);
                            let stops = parsed
                                .tab_stops
                                .into_iter()
                                .map(|s| (start + s.range.0, start + s.range.1))
                                .collect();
                            editor.begin_snippet(stops);
                        } else if completion_wants_parens(&item, raw, editor) {
                            // blink.cmp's `auto_brackets`: a function or
                            // method lands as `name()` with the cursor
                            // between the parens, ready for arguments.
                            editor.insert_text(&format!("{raw}()"));
                            editor.cursor.col -= 1;
                        } else {
                            editor.insert_text(raw);
                        }
                    }
                    mark_edited(state, &path);
                    return scroll_cursor_into_view(state, Pane::Primary);
                }
            }
        }
        Message::EditorHoverMove { line, col } => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.hover_move(line, col);
            }
        }
        Message::EditorHoverLeave => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                editor.clear_hover();
            }
        }
        Message::HoverDebounceTick => {
            if let Some(path) = active_file_path(state)
                && matches!(state.lsp_status, LspStatus::Ready)
                && let Some(pos) = find_editor(state, &path).and_then(|e| e.due_hover_request())
                && let Some(uri) = lsp_uri(&path)
            {
                let line_text = find_editor(state, &path)
                    .map(|e| e.document.line_text(pos.line))
                    .unwrap_or_default();
                let utf16_char = char_col_to_utf16_col(&line_text, pos.col);
                if let Some(sender) = state.lsp_sender.as_mut() {
                    let _ = sender.try_send(LspCommand::Hover {
                        uri: uri.clone(),
                        line: pos.line as u32,
                        character: utf16_char,
                    });
                    // Piggybacks the same dwell/position as the `Hover`
                    // request above to drive the hover-popup's "quick peek"
                    // (roadmap item 12) — resolves silently, and only shows
                    // anything (see `apply_peek_response`) once the reply
                    // lands. `Message::GoToDefinition`'s own explicit F12
                    // request rides the identical `LspCommand`/`LspEvent`
                    // shape; `peek_requested_at` is how the `Definition`
                    // handler tells the two apart.
                    let _ = sender.try_send(LspCommand::GotoDefinition { uri, line: pos.line as u32, character: utf16_char });
                }
                if let Some(editor) = find_editor_mut(state, &path) {
                    editor.mark_hover_requested(pos);
                    editor.mark_peek_requested(pos);
                }
            }
        }
        Message::GoToDefinition { line, col } => {
            if let Some(path) = active_file_path(state)
                && matches!(state.lsp_status, LspStatus::Ready)
                && let Some(uri) = lsp_uri(&path)
            {
                let line_text = find_editor(state, &path).map(|e| e.document.line_text(line)).unwrap_or_default();
                let character = char_col_to_utf16_col(&line_text, col);
                // Clears any in-flight peek request first — an explicit
                // "Go to Definition" always wins a race against the passive
                // hover-driven peek riding the same request/event shape
                // (see `HoverDebounceTick` above), so its reply is never
                // mistaken for a peek and swallowed instead of navigated to.
                if let Some(editor) = find_editor_mut(state, &path) {
                    editor.clear_peek();
                }
                if let Some(sender) = state.lsp_sender.as_mut() {
                    let _ = sender.try_send(LspCommand::GotoDefinition { uri, line: line as u32, character });
                }
            }
        }
        Message::FindReferences { line, col } => {
            if let Some(path) = active_file_path(state)
                && matches!(state.lsp_status, LspStatus::Ready)
                && let Some(uri) = lsp_uri(&path)
            {
                let line_text = find_editor(state, &path).map(|e| e.document.line_text(line)).unwrap_or_default();
                let character = char_col_to_utf16_col(&line_text, col);
                if let Some(sender) = state.lsp_sender.as_mut() {
                    let _ = sender.try_send(LspCommand::References { uri, line: line as u32, character });
                }
            }
        }
        Message::ToggleReferencesPanel => {
            state.references_open = !state.references_open;
        }
        Message::ReferencesPanelResizeStarted => state.references_panel_resizing = true,
        Message::ReferencesPanelResizeDragged(y) => {
            if state.references_panel_resizing {
                let bottom = state.window_height - state.density.status_bar_h();
                state.references_panel_height = (bottom - y).clamp(DOCK_PANEL_MIN_HEIGHT, DOCK_PANEL_MAX_HEIGHT);
            }
        }
        Message::ReferencesPanelResizeEnded => {
            state.references_panel_resizing = false;
            persist_settings(state);
        }
        Message::JumpToLocation(path, pos) => {
            // Left open, same as the Problems panel's `OpenDiagnosticAt` —
            // browsing several results one after another is the common case
            // for both, not a single pick-and-dismiss.
            open_or_focus_file(state, path.clone());
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.click(pos.line, pos.col, false);
            }
            return scroll_cursor_into_view(state, Pane::Primary);
        }
        Message::OpenEditorContext { line, col, x, y } => {
            state.ctx_menu = None;
            state.editor_ctx_menu = Some(EditorContextMenu { line, col, x, y });
        }
        Message::CloseEditorContext => state.editor_ctx_menu = None,
        Message::BeginRenameSymbol => {
            let Some(menu) = state.editor_ctx_menu.take() else {
                return iced::Task::none();
            };
            let seed = active_file_path(state)
                .and_then(|path| find_editor(state, &path)?.word_at(menu.line, menu.col))
                .unwrap_or_default();
            state.rename_prompt = Some(RenamePrompt { line: menu.line, col: menu.col, query: seed });
            return iced::widget::operation::focus(rename_prompt_id());
        }
        Message::RenameQueryChanged(text) => {
            if let Some(prompt) = state.rename_prompt.as_mut() {
                prompt.query = text;
            }
        }
        Message::CancelRenameSymbol => state.rename_prompt = None,
        Message::ConfirmRenameSymbol => {
            let Some(prompt) = state.rename_prompt.take() else {
                return iced::Task::none();
            };
            let new_name = prompt.query.trim().to_string();
            if new_name.is_empty() {
                return iced::Task::none();
            }
            if let Some(path) = active_file_path(state)
                && matches!(state.lsp_status, LspStatus::Ready)
                && let Some(uri) = lsp_uri(&path)
            {
                let line_text = find_editor(state, &path).map(|e| e.document.line_text(prompt.line)).unwrap_or_default();
                let character = char_col_to_utf16_col(&line_text, prompt.col);
                if let Some(sender) = state.lsp_sender.as_mut() {
                    let _ = sender.try_send(LspCommand::Rename { uri, line: prompt.line as u32, character, new_name });
                }
            }
        }
        Message::SearchSymbolInProject => {
            state.editor_ctx_menu = None;
            state.palette_open = true;
            state.palette_query = "#".to_string();
            state.palette_selected = 0;
            state.settings_open = false;
            return iced::widget::operation::focus(palette_query_id());
        }
        Message::Noop => {}
    }
    iced::Task::none()
}

/// Returns a `Task` (rather than being `void` like most of `update`'s
/// smaller handlers) only because `SaveFile`/`NewUntitledFile` can now
/// trigger `save_current_file`'s async Save As dialog — every other arm
/// still just mutates `state` and falls through to `Task::none()`.
fn run_palette_action(state: &mut State, action: PaletteAction) -> iced::Task<Message> {
    match action {
        PaletteAction::OpenFile(path) => open_or_focus_file(state, path),
        PaletteAction::SetThemeMode(mode) => set_theme_mode(state, mode),
        PaletteAction::SetAccent(accent) => set_accent(state, accent),
        PaletteAction::SetSyntaxTheme(syntax) => set_syntax_theme(state, syntax),
        PaletteAction::Leader(action) => return run_leader_action(state, action),
        PaletteAction::ToggleRelativeLineNumbers => return update(state, Message::ToggleRelativeLineNumbers),
        PaletteAction::ToggleFollowWallpaper => return update(state, Message::ToggleFollowWallpaper),
        PaletteAction::FocusSearchTab => focus_search(state),
        PaletteAction::ViewDiffOfActiveFile => {
            if let Some(path) = active_file_path(state) {
                open_or_focus_diff(state, path);
            }
        }
        PaletteAction::ViewWorkingTreeDiff => view_working_tree_diff(state),
        PaletteAction::CloseActiveTab => {
            if let Some(key) = state.active_tab.clone() {
                close_tab(state, &key);
            }
        }
        PaletteAction::ChatToggle => toggle_chat(state),
        PaletteAction::ToggleProjects => state.projects_open = !state.projects_open,
        PaletteAction::ToggleProblemLens => {
            state.problem_lens_enabled = !state.problem_lens_enabled;
            persist_settings(state);
        }
        PaletteAction::IncreaseEditorFontSize => {
            state.editor_font_size =
                (state.editor_font_size + EDITOR_FONT_SIZE_STEP).clamp(EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX);
            persist_settings(state);
        }
        PaletteAction::DecreaseEditorFontSize => {
            state.editor_font_size =
                (state.editor_font_size - EDITOR_FONT_SIZE_STEP).clamp(EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX);
            persist_settings(state);
        }
        PaletteAction::IncreaseUiFontScale => {
            state.ui_font_scale =
                (state.ui_font_scale + UI_FONT_SCALE_STEP).clamp(UI_FONT_SCALE_MIN, UI_FONT_SCALE_MAX);
            persist_settings(state);
        }
        PaletteAction::DecreaseUiFontScale => {
            state.ui_font_scale =
                (state.ui_font_scale - UI_FONT_SCALE_STEP).clamp(UI_FONT_SCALE_MIN, UI_FONT_SCALE_MAX);
            persist_settings(state);
        }
        PaletteAction::IncreaseMarkdownPreviewZoom => {
            state.markdown_preview_zoom = (state.markdown_preview_zoom + MARKDOWN_PREVIEW_ZOOM_STEP)
                .clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX);
            persist_settings(state);
        }
        PaletteAction::DecreaseMarkdownPreviewZoom => {
            state.markdown_preview_zoom = (state.markdown_preview_zoom - MARKDOWN_PREVIEW_ZOOM_STEP)
                .clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX);
            persist_settings(state);
        }
        PaletteAction::OpenSettings => state.settings_open = true,
        PaletteAction::SaveFile => return save_current_file(state),
        PaletteAction::NewUntitledFile => begin_untitled_buffer(state),
        PaletteAction::GoToLine(line) => return goto_line(state, line),
        PaletteAction::ToggleBookmarkAtCursor => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                let line = editor.cursor.line;
                editor.toggle_bookmark(line);
            }
        }
        // `+ 1`: `bookmarks` stores 0-based lines, `goto_line` takes 1-based
        // (matching the palette's own `:N` "Go to line" syntax).
        PaletteAction::JumpToBookmark(line) => return goto_line(state, line + 1),
        PaletteAction::ToggleSplitView => toggle_split_view(state),
        PaletteAction::OpenFileInSplit(path) => open_or_focus_file_in_split(state, path),
        PaletteAction::OpenInNewWindow(path) => return open_in_new_window(state, path),
        PaletteAction::JumpToSymbolLocation { path, line, col } => {
            open_or_focus_file(state, path.clone());
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.click(line, col, false);
            }
            return scroll_cursor_into_view(state, Pane::Primary);
        }
        PaletteAction::OrganizeImports => return update(state, Message::OrganizeImports),
        PaletteAction::RemoveUnusedImports => return update(state, Message::RemoveUnusedImports),
    }
    iced::Task::none()
}

/// The single place any settings-panel-controlled field gets persisted
/// (`settings::save`) so it survives closing and reopening the app, same
/// shape as `recent_projects::touch` persisting on every project load.
/// Called at the end of every settings-changing `Message` arm below, so none
/// of them can silently forget to save.
fn persist_settings(state: &State) {
    settings::save(&settings::Settings {
        theme_mode: state.theme_mode,
        accent: state.accent,
        custom_accent: state.custom_accent,
        high_contrast: state.high_contrast,
        syntax_theme: state.syntax_theme,
        syntax_theme_background: state.syntax_theme_background,
        italic_syntax: state.italic_syntax,
        relative_line_numbers: state.relative_line_numbers,
        todo_highlights: state.todo_highlights,
        color_previews: state.color_previews,
        follow_wallpaper: state.follow_wallpaper,
        wallpaper_syntax: state.wallpaper_syntax,
        density: state.density,
        ui_font_scale: state.ui_font_scale,
        editor_font_size: state.editor_font_size,
        markdown_preview_zoom: state.markdown_preview_zoom,
        git_status_in_tree: state.git_status_in_tree,
        show_hidden_files: state.show_hidden_files,
        problem_lens_enabled: state.problem_lens_enabled,
        save_on_focus_loss: state.save_on_focus_loss,
        autosave_interval_secs: state.autosave_interval_secs,
        lsp_enabled: state.lsp_enabled,
        rust_analyzer_low_memory: state.rust_analyzer_low_memory,
        copilot_inline_enabled: state.copilot_inline_enabled,
        chat_mode: state.chat_mode,
        chat_panel_width: state.chat_panel_width,
        problems_panel_height: state.problems_panel_height,
        references_panel_height: state.references_panel_height,
        tab_size: state.tab_size,
        show_line_numbers: state.show_line_numbers,
        word_wrap: state.word_wrap,
        bracket_pair_colorization: state.bracket_pair_colorization,
        inlay_hints_disabled_languages: state.inlay_hints_disabled_languages.clone(),
    });
}

/// Builds the persisted-session shape (`session::Session`) from the live
/// `State` — the inverse of `restore_session`. `TabKey::Search`/`TabKey::Chat`
/// and untitled scratch buffers (`EditorState.document.path().is_none()`)
/// are never recorded — see `session::Session`'s doc for why.
fn capture_session(state: &State) -> session::Session {
    let open_tabs: Vec<session::SessionTab> = state
        .open_tabs
        .iter()
        .filter_map(|tab| match tab {
            OpenTab::File(editor) => {
                editor.document.path()?;
                Some(session::SessionTab {
                    path: editor.path.clone(),
                    is_diff: false,
                    cursor_line: editor.cursor.line,
                    cursor_col: editor.cursor.col,
                    pinned: state.pinned_tabs.contains(&editor.path),
                })
            }
            OpenTab::Diff(path) => {
                Some(session::SessionTab { path: path.clone(), is_diff: true, cursor_line: 0, cursor_col: 0, pinned: false })
            }
        })
        .collect();
    let active_tab = state.active_tab.as_ref().and_then(|active| match active {
        TabKey::File(path) => open_tabs.iter().position(|t| !t.is_diff && &t.path == path),
        TabKey::Diff(path) => open_tabs.iter().position(|t| t.is_diff && &t.path == path),
        TabKey::Search | TabKey::Chat => None,
    });
    session::Session {
        open_tabs,
        active_tab,
        sidebar_width: state.sidebar_width,
        split_primary_width: state.split_primary_width,
        sidebar_collapsed: state.sidebar_collapsed,
        collapsed_dirs: state.collapsed_dirs.iter().cloned().collect(),
        changes_panel_open: state.changes_panel_open,
        problems_panel_open: state.problems_panel_open,
        chat_mode: settings::chat_mode_key(state.chat_mode).to_string(),
        chat_tab_open: state.chat_tab_open,
        chat_tab_active: state.active_tab == Some(TabKey::Chat),
        last_find_query: state.last_find_query.clone(),
    }
}

/// The single place any tab/sidebar/panel layout change gets persisted
/// (`session::save`), keyed by `state.root` — same shape as
/// `persist_settings`. A no-op with no project open (`state.root` is
/// meaningless then) or while `restore_session` is actively re-opening tabs
/// (`state.restoring_session`), so restoring a session can't stomp the very
/// file it's mid-read from with a partially-restored snapshot.
fn persist_session(state: &State) {
    if state.restoring_session || state.welcome_open {
        return;
    }
    session::save(&state.root, &capture_session(state));
}

/// Re-opens `state.root`'s persisted session (`session::load`), if one was
/// ever recorded for it — every open tab (with its cursor position), which
/// one was active, the sidebar/panel layout, and the AI Chat Assist panel's
/// presentation (open/closed, docked/collapsed/tab). Deliberately does *not*
/// restore which `claude` session was live — `state.chat_session_id` stays
/// whatever `reset_project_scoped_state` just minted, so a restored-open
/// panel always starts a brand new conversation rather than resuming the
/// last one. Called after a project's tree/git snapshot is already in place
/// (`apply_loaded_project`, and `State::default()`'s startup auto-reopen),
/// so opening each tab's file can immediately diff it against `HEAD` the
/// same as any other open.
///
/// A no-op, leaving the fresh-snapshot defaults already in `state` (every
/// directory collapsed, no tabs, chat closed), when nothing was ever saved
/// for this root — otherwise a project's very first-ever open would restore
/// an empty-but-not-default session (e.g. an unclamped `sidebar_width` of
/// `0.0`) instead of `snapshot_project`'s/`reset_project_scoped_state`'s
/// intended first-run defaults.
fn restore_session(state: &mut State) {
    let session = session::load(&state.root);
    if session == session::Session::default() {
        return;
    }
    state.restoring_session = true;
    for tab in &session.open_tabs {
        if tab.is_diff {
            open_or_focus_diff(state, tab.path.clone());
            continue;
        }
        open_or_focus_file(state, tab.path.clone());
        if let Some(editor) = find_editor_mut(state, &tab.path) {
            // Clamped rather than trusted outright: the file may have
            // shrunk (or been emptied) on disk since the session was saved.
            let line = tab.cursor_line.min(editor.document.line_count().saturating_sub(1));
            let col = tab.cursor_col.min(editor.document.line_len_chars(line));
            editor.click(line, col, false);
        }
        if tab.pinned {
            state.pinned_tabs.insert(tab.path.clone());
        }
    }
    if let Some(tab) = session.active_tab.and_then(|i| session.open_tabs.get(i)) {
        let key = if tab.is_diff { TabKey::Diff(tab.path.clone()) } else { TabKey::File(tab.path.clone()) };
        if state.open_tabs.iter().any(|t| t.key() == key) {
            state.active_tab = Some(key.clone());
            // After the restore loop above (which touched every restored
            // tab's own recency in session order), so the tab that was
            // actually active when the session was saved ends up most
            // recent again — not whichever tab happened to restore last.
            touch_tab_mru(state, &key);
        }
    }
    state.sidebar_width = session.sidebar_width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    // `0.0` for a session saved before split-resize existed (or one that
    // never dragged it) clamps up to `SPLIT_MIN_WIDTH` rather than the
    // nicer `SPLIT_DEFAULT_WIDTH` — same trade-off `sidebar_width` above
    // already accepts for the same reason.
    state.split_primary_width = session.split_primary_width.clamp(SPLIT_MIN_WIDTH, SPLIT_MAX_WIDTH);
    state.sidebar_collapsed = session.sidebar_collapsed;
    state.collapsed_dirs = session.collapsed_dirs.into_iter().collect();
    state.changes_panel_open = session.changes_panel_open;
    state.problems_panel_open = session.problems_panel_open;
    if let Some(mode) = settings::chat_mode_from_key(&session.chat_mode) {
        state.chat_mode = mode;
    }
    state.chat_tab_open = session.chat_tab_open;
    if session.chat_tab_open && session.chat_tab_active {
        state.active_tab = Some(TabKey::Chat);
        touch_tab_mru(state, &TabKey::Chat);
    }
    state.last_find_query = session.last_find_query;
    state.restoring_session = false;
}

fn set_theme_mode(state: &mut State, mode: ThemeMode) {
    state.theme_mode = mode;
    persist_settings(state);
}

fn set_accent(state: &mut State, accent: Accent) {
    state.accent = accent;
    // A preset always wins outright over a leftover custom color — same
    // "the override wins, not blended" relationship the other direction
    // (`Message::SetCustomAccent`) already has with `accent`.
    state.custom_accent = None;
    persist_settings(state);
}

fn set_syntax_theme(state: &mut State, syntax: SyntaxTheme) {
    state.syntax_theme = syntax;
    persist_settings(state);
}

/// Closes every status-bar popover (Background Tasks, EOL, Language,
/// Encoding) — all four anchor to roughly the same corner (see
/// `status_bar.rs`'s own doc comments on why exact per-segment positioning
/// isn't worth chasing here), so each one's own toggle closes the rest
/// first rather than risking two stacked on top of each other.
fn close_status_bar_popovers(state: &mut State) {
    state.background_tasks_open = false;
    state.eol_picker_open = false;
    state.language_picker_open = false;
    state.encoding_info_open = false;
}

fn push_toast(state: &mut State, kind: ToastKind, message: impl Into<String>) {
    let id = state.next_toast_id;
    state.next_toast_id += 1;
    state.toasts.push(Toast {
        id,
        kind,
        message: message.into(),
        created_at: Instant::now(),
    });
}

fn push_flash(state: &mut State, text: impl Into<String>) {
    state.flash = Some(Flash {
        text: text.into(),
        created_at: Instant::now(),
    });
}

/// A stable id for the command palette's search box, so `update()` can focus
/// it (via `iced::widget::operation::focus`) the moment the palette opens.
pub fn palette_query_id() -> iced::widget::Id {
    iced::widget::Id::new("command-palette-query")
}

/// Same pattern for the quick-open overlay's own search box.
pub fn quick_open_query_id() -> iced::widget::Id {
    iced::widget::Id::new("quick-open-query")
}

/// A stable id for the "Rename Symbol" prompt's text input, so `update()`
/// can focus it the moment `rename_prompt` opens — same pattern as
/// `palette_query_id`/`draft_input_id`.
pub fn rename_prompt_id() -> iced::widget::Id {
    iced::widget::Id::new("rename-symbol-prompt")
}

fn all_palette_entries(state: &State) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();

    for path in fs_tree::flatten_files(&state.tree) {
        let label = path
            .strip_prefix(&state.root)
            .unwrap_or(path)
            .display()
            .to_string();
        entries.push(PaletteEntry {
            label: format!("Open: {label}"),
            action: PaletteAction::OpenFile(path.to_path_buf()),
        });
    }
    // "Open in Split" is only meaningful once there's a primary file to
    // compare it against — see `open_or_focus_file_in_split`'s own doc
    // comment on why panes never show the same file, hence skipping it
    // here too.
    if let Some(primary) = active_file_path(state) {
        for path in fs_tree::flatten_files(&state.tree) {
            if path == primary {
                continue;
            }
            let label = path
                .strip_prefix(&state.root)
                .unwrap_or(path)
                .display()
                .to_string();
            entries.push(PaletteEntry {
                label: format!("Open in Split: {label}"),
                action: PaletteAction::OpenFileInSplit(path.to_path_buf()),
            });
        }
    }
    for path in fs_tree::flatten_files(&state.tree) {
        let label = path
            .strip_prefix(&state.root)
            .unwrap_or(path)
            .display()
            .to_string();
        entries.push(PaletteEntry {
            label: format!("Open in New Window: {label}"),
            action: PaletteAction::OpenInNewWindow(path.to_path_buf()),
        });
    }

    for mode in ThemeMode::ALL {
        entries.push(PaletteEntry {
            label: format!("Theme: {}", mode.label()),
            action: PaletteAction::SetThemeMode(mode),
        });
    }
    for accent in Accent::ALL {
        entries.push(PaletteEntry {
            label: format!("Accent: {}", accent.label()),
            action: PaletteAction::SetAccent(accent),
        });
    }
    for syntax in SyntaxTheme::ALL {
        entries.push(PaletteEntry {
            label: format!("Syntax Theme: {}", syntax.label()),
            action: PaletteAction::SetSyntaxTheme(syntax),
        });
    }
    entries.push(PaletteEntry {
        label: "Toggle Relative Line Numbers".to_string(),
        action: PaletteAction::ToggleRelativeLineNumbers,
    });
    entries.push(PaletteEntry {
        label: "Toggle Follow Wallpaper".to_string(),
        action: PaletteAction::ToggleFollowWallpaper,
    });
    // The leader layer's review/copy actions — the ones worth reaching by
    // name, not the navigation ones (tab cycling, pane focus) that only
    // make sense as keys.
    {
        use crate::keymap::LeaderAction as L;
        for (label, action) in [
            ("Close Saved Tabs", L::CloseSavedTabs),
            ("Git: Toggle Inline Diff", L::ToggleDiffOverlay),
            ("Git: Blame Line", L::BlameLine),
            ("Git: Stage / Unstage Hunk", L::StageHunk),
            ("Git: Stage / Unstage File", L::StageFile),
            ("Copy Relative Path with Line", L::CopyRelativePath),
            ("Copy Absolute Path with Line", L::CopyAbsolutePath),
            ("Copy Selection as Markdown", L::CopySelectionMarkdown),
            ("Find Files", L::PickFiles),
            ("Open Buffers", L::PickBuffers),
        ] {
            entries.push(PaletteEntry { label: label.to_string(), action: PaletteAction::Leader(action) });
        }
    }

    entries.push(PaletteEntry {
        label: "Go to: Search".to_string(),
        action: PaletteAction::FocusSearchTab,
    });
    if let Some(path) = active_file_path(state) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        entries.push(PaletteEntry {
            label: format!("View Diff: {name} \u{2194} HEAD"),
            action: PaletteAction::ViewDiffOfActiveFile,
        });
        if let Some(editor) = find_editor(state, &path) {
            entries.push(PaletteEntry {
                label: "Toggle Bookmark at Cursor Line".to_string(),
                action: PaletteAction::ToggleBookmarkAtCursor,
            });
            if editor.language.is_some_and(language_supports_imports) {
                entries.push(PaletteEntry {
                    label: "Organize Imports".to_string(),
                    action: PaletteAction::OrganizeImports,
                });
                entries.push(PaletteEntry {
                    label: "Remove Unused Imports".to_string(),
                    action: PaletteAction::RemoveUnusedImports,
                });
            }
            // One entry per bookmark in the active file — `editor.bookmarks`
            // is a `BTreeSet`, so these already come out in ascending line
            // order. Not persisted, and not listed across other open tabs:
            // see `EditorState::bookmarks`'s own doc comment for why.
            for &line in &editor.bookmarks {
                let preview = editor.document.line_text_capped(line, 60);
                entries.push(PaletteEntry {
                    label: format!("Bookmark: {name}:{} \u{2014} {}", line + 1, preview.trim()),
                    action: PaletteAction::JumpToBookmark(line),
                });
            }
        }
    }
    // Surfaces whenever the query happens to contain "diff" (plain substring
    // filtering in `filtered_palette_entries` — no special-casing needed
    // here), matching the mockup's contextual "Diff:" command row. Gated on
    // there being something to actually diff, same as `ViewDiffOfActiveFile`
    // above — an always-present entry that's usually a no-op would be a fake
    // control.
    if active_file_path(state).is_some() || !state.changed_files.is_empty() {
        entries.push(PaletteEntry {
            label: "Diff: open working tree changes".to_string(),
            action: PaletteAction::ViewWorkingTreeDiff,
        });
    }
    if state.active_tab.is_some() {
        entries.push(PaletteEntry {
            label: "Close active tab".to_string(),
            action: PaletteAction::CloseActiveTab,
        });
        entries.push(PaletteEntry {
            label: if state.split_tab.is_some() { "Close Split Editor".to_string() } else { "Split Editor".to_string() },
            action: PaletteAction::ToggleSplitView,
        });
    }

    entries.push(PaletteEntry {
        label: "Toggle Assist panel".to_string(),
        action: PaletteAction::ChatToggle,
    });
    entries.push(PaletteEntry {
        label: "Toggle Projects panel".to_string(),
        action: PaletteAction::ToggleProjects,
    });
    entries.push(PaletteEntry {
        label: format!(
            "{} inline problem hints",
            if state.problem_lens_enabled { "Hide" } else { "Show" }
        ),
        action: PaletteAction::ToggleProblemLens,
    });
    entries.push(PaletteEntry {
        label: "Increase editor font size".to_string(),
        action: PaletteAction::IncreaseEditorFontSize,
    });
    entries.push(PaletteEntry {
        label: "Decrease editor font size".to_string(),
        action: PaletteAction::DecreaseEditorFontSize,
    });
    entries.push(PaletteEntry {
        label: "Increase UI font size".to_string(),
        action: PaletteAction::IncreaseUiFontScale,
    });
    entries.push(PaletteEntry {
        label: "Decrease UI font size".to_string(),
        action: PaletteAction::DecreaseUiFontScale,
    });
    entries.push(PaletteEntry {
        label: "Increase Markdown preview zoom".to_string(),
        action: PaletteAction::IncreaseMarkdownPreviewZoom,
    });
    entries.push(PaletteEntry {
        label: "Decrease Markdown preview zoom".to_string(),
        action: PaletteAction::DecreaseMarkdownPreviewZoom,
    });
    entries.push(PaletteEntry {
        label: "Open Settings".to_string(),
        action: PaletteAction::OpenSettings,
    });
    if active_file_path(state).is_some() {
        entries.push(PaletteEntry {
            label: "Save File".to_string(),
            action: PaletteAction::SaveFile,
        });
    }
    entries.push(PaletteEntry {
        label: "New untitled file".to_string(),
        action: PaletteAction::NewUntitledFile,
    });

    entries
}

/// The palette entries matching `state.palette_query`, in the same order
/// both the view and `PaletteExecute`/`PaletteMove` use — keeping them in
/// sync is what makes "press Enter" run the entry actually shown selected.
///
/// A query starting with `:` is Go to Line, not a text filter — `:42` never
/// substring-matches a command label anyway, so this is purely additive: it
/// turns what used to be an always-empty result into the one synthetic entry
/// that actually jumps there.
pub fn filtered_palette_entries(state: &State) -> Vec<PaletteEntry> {
    let query = state.palette_query.trim();
    if let Some(rest) = query.strip_prefix(':') {
        return match rest.trim().parse::<usize>() {
            Ok(line) if line > 0 && active_file_path(state).is_some() => vec![PaletteEntry {
                label: format!("Go to line {line}"),
                action: PaletteAction::GoToLine(line),
            }],
            _ => Vec::new(),
        };
    }
    // `#query` is workspace symbol search — like `:`'s Go to Line, additive
    // rather than a text filter over `all_palette_entries`: the LSP server
    // already did the matching (`workspace_symbol_query`/`workspace_symbol_results`),
    // this just turns whatever it last replied with into rows.
    if query.starts_with('#') {
        return symbol_palette_entries(state, &state.workspace_symbol_results);
    }
    let query = query.to_ascii_lowercase();
    all_palette_entries(state)
        .into_iter()
        .filter(|entry| query.is_empty() || entry.label.to_ascii_lowercase().contains(&query))
        .take(MAX_PALETTE_RESULTS)
        .collect()
}

/// `Ctrl`/`Cmd`+`E` quick-open's result list, most-recent-first for an empty
/// query (real fuzzy scoring — `fuzzy::score`, the same matcher the
/// completion popup filters with — once the user types, unlike the command
/// palette's plain substring `contains` above, since scoring plus a stable
/// sort naturally falls back to `recent_files`' own MRU order on a tie —
/// empty query scores everything `0`, so nothing reorders until there's
/// something to rank). Paths are labeled relative to `state.root`, same as
/// `all_palette_entries`'s "Open: " entries.
pub fn filtered_quick_open_entries(state: &State) -> Vec<PathBuf> {
    let query = state.quick_open_query.trim();
    // The buffers picker lists open file tabs, most recently used first
    // (the tab switcher's own order); the files picker every file in the
    // project tree, recent ones first so an empty query still opens on
    // what you were just in.
    let listed: Vec<PathBuf> = match state.quick_open_scope {
        QuickOpenScope::Recent => Vec::new(),
        QuickOpenScope::Buffers => tab_switcher_entries(state)
            .into_iter()
            .filter_map(|key| match key {
                TabKey::File(path) => Some(path),
                _ => None,
            })
            .collect(),
        QuickOpenScope::AllFiles => {
            let mut all: Vec<PathBuf> = state.recent_files.clone();
            let seen: HashSet<PathBuf> = all.iter().cloned().collect();
            all.extend(fs_tree::flatten_files(&state.tree).into_iter().filter(|p| !seen.contains(*p)).map(Path::to_path_buf));
            all
        }
    };
    let source = if state.quick_open_scope == QuickOpenScope::Recent { &state.recent_files } else { &listed };
    let mut scored: Vec<(i32, usize, &PathBuf)> = source
        .iter()
        .enumerate()
        .filter_map(|(i, path)| {
            let label = path.strip_prefix(&state.root).unwrap_or(path).display().to_string();
            crate::fuzzy::score(query, &label).map(|score| (score, i, path))
        })
        .collect();
    // Highest score first; ties keep `recent_files`' own MRU order (its
    // index ascending) rather than whatever order `sort_by`'s comparator
    // happens to leave equal-score entries in.
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, path)| path.clone()).take(MAX_PALETTE_RESULTS).collect()
}

/// Keyed on `root` alone, mirroring `lsp_worker`'s keying — switching
/// projects tears down and respawns the watcher on the new root.
/// DMS's current scheme, if its color file exists and parses.
fn load_wallpaper_scheme() -> Option<WallpaperScheme> {
    wallpaper::load(&wallpaper::dms_colors_path()?)
}

/// Re-reads DMS's color file every time it changes (see
/// `watcher::watch_file`), plus once on start to close the gap between the
/// synchronous read that turned the feature on and the watch being set up.
/// Keyed on the path, so it lives exactly as long as `follow_wallpaper`.
fn wallpaper_watcher(path: &PathBuf) -> impl iced::futures::Stream<Item = Option<WallpaperScheme>> + use<> {
    use iced::futures::{SinkExt, StreamExt};
    let path = path.clone();
    iced::stream::channel(4, async move |mut output| {
        let _ = output.send(wallpaper::load(&path)).await;
        let (tx, rx) = mpsc::channel::<()>(4);
        let forward = rx.for_each(|()| {
            let mut output = output.clone();
            let path = path.clone();
            async move {
                let _ = output.send(wallpaper::load(&path)).await;
            }
        });
        iced::futures::future::join(watcher::watch_file(path.clone(), tx), forward).await;
    })
}

fn file_watcher(root: &PathBuf) -> impl iced::futures::Stream<Item = Vec<WatchEvent>> + use<> {
    let root = root.clone();
    iced::stream::channel(32, async move |output| {
        watcher::run(root, output).await;
    })
}

/// Ctrl/Cmd+K (palette), Ctrl/Cmd+S (save), and Escape (close whatever
/// overlay is open) — global shortcuts that work regardless of which widget
/// has focus. `keyboard::listen()` only sees events no focused widget
/// captured, so this never steals a keystroke the editor canvas wants (e.g.
/// typing a literal "k").
fn global_keys(event: keyboard::Event) -> Message {
    // Literal Ctrl, not `modifiers.command()` — `command()` is Cmd on macOS,
    // where Cmd+Tab is the OS's own app switcher and never reaches this
    // handler at all. Ctrl+Tab is the one binding that means "cycle tabs" on
    // every platform, so it's checked directly rather than through the
    // per-OS `command()` mapping the rest of this function uses.
    if let keyboard::Event::KeyPressed { key, modifiers, .. } = &event
        && modifiers.control()
        && matches!(key, keyboard::Key::Named(keyboard::key::Named::Tab))
    {
        return Message::StepTabSwitcher(if modifiers.shift() { -1 } else { 1 });
    }
    // Ctrl released while the switcher is open commits the highlighted
    // entry, the same "hold to browse, release to pick" gesture Alt-Tab
    // uses — see `Message::ConfirmTabSwitcher`'s own doc for why this is
    // safe to emit unconditionally rather than only while the switcher is
    // actually open.
    if let keyboard::Event::ModifiersChanged(modifiers) = &event
        && !modifiers.control()
    {
        return Message::ConfirmTabSwitcher;
    }
    // The leader chord. Literal Ctrl on every platform, like Ctrl+Tab
    // above: Cmd+Space is Spotlight on macOS.
    if let keyboard::Event::KeyPressed { key, modifiers, .. } = &event
        && modifiers.control()
        && matches!(key, keyboard::Key::Named(keyboard::key::Named::Space))
    {
        return Message::LeaderStart;
    }
    if let keyboard::Event::KeyPressed { key: keyboard::Key::Named(named), modifiers, .. } = &event
        && modifiers.control()
        && matches!(named, keyboard::key::Named::PageDown | keyboard::key::Named::PageUp)
    {
        return Message::CycleTab(if *named == keyboard::key::Named::PageDown { 1 } else { -1 });
    }
    // A key nothing focused captured, with no Ctrl/Cmd/Alt held, can only
    // matter to an open leader sequence — `update` drops it otherwise (see
    // `Message::LeaderKey`). Escape keeps its own route below.
    if let keyboard::Event::KeyPressed { key, modifiers, text, .. } = &event
        && !(modifiers.command() || modifiers.control() || modifiers.alt())
        && let Some(leader_key) = leader_key_from(key, *modifiers, text.as_deref())
    {
        return Message::LeaderKey(leader_key);
    }
    if let keyboard::Event::KeyPressed { key, modifiers, .. } = event {
        if modifiers.command()
            && let keyboard::Key::Character(c) = key.as_ref()
        {
            if c.eq_ignore_ascii_case("k") {
                return Message::TogglePalette;
            }
            if c.eq_ignore_ascii_case("s") {
                return Message::EditorSave;
            }
            if c.eq_ignore_ascii_case("f") {
                return if modifiers.shift() {
                    Message::FocusSearchTab
                } else {
                    Message::ToggleFind
                };
            }
            if c.eq_ignore_ascii_case("w") {
                return if modifiers.alt() {
                    Message::CloseOtherTabs
                } else {
                    Message::CloseActiveTab
                };
            }
            if c.eq_ignore_ascii_case("n") {
                return Message::BeginDraft(if modifiers.shift() {
                    DraftKind::NewFolder
                } else {
                    DraftKind::NewFile
                });
            }
            if c.eq_ignore_ascii_case("e") {
                return if modifiers.shift() {
                    Message::RevealActiveInTree
                } else {
                    Message::ToggleQuickOpen
                };
            }
            if modifiers.shift() && c.eq_ignore_ascii_case("t") {
                return Message::ReopenClosedTab;
            }
            if modifiers.shift() && c.eq_ignore_ascii_case("d") {
                return Message::ViewWorkingTreeDiff;
            }
            if c.eq_ignore_ascii_case("i") {
                return if modifiers.shift() {
                    Message::ChatFocus
                } else if modifiers.alt() {
                    Message::ChatNewSession
                } else {
                    Message::ChatToggle
                };
            }
            if c.eq_ignore_ascii_case("u") {
                return if modifiers.shift() { Message::ChatToggleActions } else { Message::ChatAttachFileDialog };
            }
            if c.eq_ignore_ascii_case("g") {
                return Message::OpenGoToLine;
            }
            if c.eq_ignore_ascii_case("h") {
                return Message::ToggleReplace;
            }
            if c.eq_ignore_ascii_case("/") {
                return Message::OpenShortcutsHelp;
            }
            if c.eq_ignore_ascii_case("\\") {
                return Message::ToggleSplitView;
            }
        }
        if matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape)) {
            return Message::EscapePressed;
        }
        // The editor canvas captures these itself while focused (see
        // `editor_canvas::handle_key`), so these only fire when something
        // else has focus — harmless no-ops unless the palette is open.
        if matches!(key, keyboard::Key::Named(keyboard::key::Named::ArrowUp)) {
            return Message::PaletteMove(-1);
        }
        if matches!(key, keyboard::Key::Named(keyboard::key::Named::ArrowDown)) {
            return Message::PaletteMove(1);
        }
    }
    Message::Noop
}

/// A key press as the leader layer reads it: its typed text, or
/// `<Tab>`/`<S-Tab>`. `None` for everything else (arrows, Escape, bare
/// modifiers), which never continue a sequence.
pub fn leader_key_from(key: &keyboard::Key, modifiers: keyboard::Modifiers, text: Option<&str>) -> Option<String> {
    match key {
        keyboard::Key::Named(keyboard::key::Named::Tab) => {
            Some(if modifiers.shift() { "<S-Tab>" } else { "<Tab>" }.to_string())
        }
        keyboard::Key::Named(_) => None,
        _ => text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)).map(str::to_string),
    }
}

/// Maps `iced::window::events()` to `Message::WindowUnfocused`/`WindowFocused`/
/// `WindowResized`/`WindowClosed`, the variants anything here cares about —
/// every other window event (move, redraw…) is a no-op.
fn window_events((id, event): (iced::window::Id, iced::window::Event)) -> Message {
    match event {
        iced::window::Event::Unfocused => Message::WindowUnfocused,
        iced::window::Event::Focused => Message::WindowFocused,
        iced::window::Event::Opened { size, .. } | iced::window::Event::Resized(size) => {
            Message::WindowResized(id, size.width, size.height)
        }
        iced::window::Event::Closed => Message::WindowClosed(id),
        _ => Message::Noop,
    }
}

/// Same window-wide cursor tracking as `sidebar_resize_events`, for the
/// Problems dock panel's own top-edge drag handle. Only subscribed while
/// `state.problems_panel_resizing`.
fn problems_panel_resize_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::ProblemsPanelResizeDragged(position.y)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(_)) => Some(Message::ProblemsPanelResizeEnded),
        _ => None,
    }
}

/// Same window-wide cursor tracking as `sidebar_resize_events`, for the
/// References dock panel's own top-edge drag handle. Only subscribed while
/// `state.references_panel_resizing`.
fn references_panel_resize_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::ReferencesPanelResizeDragged(position.y)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(_)) => Some(Message::ReferencesPanelResizeEnded),
        _ => None,
    }
}

pub fn subscription(state: &State) -> iced::Subscription<Message> {
    let mut subs = vec![
        iced::time::every(std::time::Duration::from_millis(530)).map(|_| Message::CaretTick),
        iced::time::every(Duration::from_secs(1)).map(|_| Message::PruneToasts),
        iced::keyboard::listen().map(global_keys),
        iced::window::events().map(window_events),
    ];
    // Off by default (`autosave_interval_secs == 0`) — see the field's own
    // doc comment. No project-open gate needed: `Message::AutosaveTick`'s
    // handler (`save_all_dirty_files`) is already a no-op with nothing dirty.
    if state.autosave_interval_secs > 0 {
        subs.push(iced::time::every(Duration::from_secs(state.autosave_interval_secs as u64)).map(|_| Message::AutosaveTick));
    }
    // No LSP worker while no project is open or LSP is disabled. The key
    // includes `lsp_restart_token` so incrementing it (after a successful
    // auto-install) forces iced to respawn the worker — see `lsp_worker`.
    if !state.welcome_open && state.lsp_enabled {
        if let Some(lang) = active_lsp_language(state) {
            // Only Rust reads the low-memory flag; keeping it `false` for
            // other languages means toggling it doesn't needlessly restart
            // pyright/clangd/etc.
            let low_memory = lang == LspLanguage::Rust && state.rust_analyzer_low_memory;
            let key = (state.root.clone(), lang, state.lsp_restart_token, low_memory);
            subs.push(iced::Subscription::run_with(key, lsp_worker).map(Message::Lsp));
        }
    }
    // No inline-completion worker with no project open, or while the
    // settings toggle is off — see `copilot_completion_worker`.
    if !state.welcome_open && state.copilot_inline_enabled {
        let key = (state.root.clone(), state.copilot_completion_restart_token);
        subs.push(iced::Subscription::run_with(key, copilot_completion_worker).map(Message::CopilotCompletion));
    }
    // Only while following the wallpaper — not gated on a project being
    // open, since the welcome screen should follow it too.
    if state.follow_wallpaper
        && let Some(path) = wallpaper::dms_colors_path()
    {
        subs.push(iced::Subscription::run_with(path, wallpaper_watcher).map(Message::WallpaperSchemeChanged));
    }
    // No file watcher with no project open — keyed on `root` so switching
    // projects tears down and respawns it on the new one (see `file_watcher`).
    if !state.welcome_open {
        subs.push(iced::Subscription::run_with(state.root.clone(), file_watcher).map(Message::FilesChanged));
    }
    // No chat worker with no project open, and none while the panel is
    // fully closed (not even as a tab) — see `chat_is_active`. Torn down
    // and respawned (see `chat_worker`'s own doc comment for exactly when)
    // whenever this becomes true again, the project changes, the target
    // session changes, or `chat_restart_token` is bumped.
    if !state.welcome_open && chat_is_active(state) {
        let key = (
            state.root.clone(),
            state.chat_session_id.clone(),
            state.chat_provider,
            state.chat_permission_mode,
            state.chat_shell_access_enabled,
            state.chat_restart_token,
        );
        subs.push(iced::Subscription::run_with(key, chat_worker).map(Message::Chat));
    }
    // Only ticks while there's an actual pending debounce to check
    // (`search_query_changed_at` goes back to `None` the moment a search
    // starts — see `Message::SearchDebounceTick`/`SearchSubmit`), *not* a
    // permanent 10Hz subscription. A found-and-fixed regression from the
    // debounce rewrite: an unconditional 100ms tick forces a full `view()`
    // rebuild ten times a second for the *entire app*, forever, not just
    // while search is in use — with a couple hundred result rows sitting on
    // screen, that's real, sustained, unbounded-duration load, easily
    // enough to look like the app hanging even though nothing is actually
    // stuck (see the roadmap's search bug-fix writeup, "seventh pass").
    // Same shape, and for the same reason, as the search debounce below:
    // subscribed only while there is actually an edit waiting to settle.
    if state.edit_settled_at.is_some() {
        subs.push(iced::time::every(EDIT_SETTLE / 3).map(|_| Message::EditSettleTick));
    }
    // Only while a leader sequence is waiting for which-key to appear, and
    // only until it has — same "tick only while there's something to wait
    // for" shape as the debounces around it.
    if state.leader.as_ref().is_some_and(|l| !l.which_key_due()) {
        subs.push(iced::time::every(Duration::from_millis(100)).map(|_| Message::LeaderTick));
    }
    if active_editor(state).is_some_and(EditorState::completion_docs_pending) {
        subs.push(iced::time::every(Duration::from_millis(50)).map(|_| Message::CompletionDocsTick));
    }
    if state.search_query_changed_at.is_some() {
        subs.push(iced::time::every(Duration::from_millis(100)).map(|_| Message::SearchDebounceTick));
    }
    // Same shape again: only ticks while the active editor actually has a
    // rested-on position waiting on `HOVER_DWELL`/a reply, not permanently.
    let hover_pending = active_file_path(state)
        .and_then(|path| find_editor(state, &path))
        .is_some_and(|e| e.hover_pending_active());
    if hover_pending {
        subs.push(iced::time::every(Duration::from_millis(80)).map(|_| Message::HoverDebounceTick));
    }
    // Same shape again: only ticks while the mouse is actually resting on a
    // tab, waiting on `ui::tab_bar::TAB_PREVIEW_DWELL` — see
    // `Message::TabPreviewTick`'s own doc.
    if state.tab_hover.is_some() {
        subs.push(iced::time::every(Duration::from_millis(80)).map(|_| Message::TabPreviewTick));
    }
    // A faster cadence than the other ticks above — this one drives an
    // actual visual animation (not just a dwell-timer wakeup), so it needs
    // to look smooth rather than merely responsive. Only running while
    // something's actually mid-animation, same as every other tick here.
    if !state.tab_opening.is_empty() || !state.tab_closing_ghosts.is_empty() {
        subs.push(iced::time::every(Duration::from_millis(30)).map(|_| Message::TabAnimTick));
    }
    // Same shape again: only ticks while the mouse is resting on a
    // breadcrumb segment, waiting on `ui::breadcrumb_bar::HOVER_DWELL`.
    if state.breadcrumb_hover.is_some() {
        subs.push(iced::time::every(Duration::from_millis(80)).map(|_| Message::BreadcrumbPreviewTick));
    }
    if state.sidebar_resizing {
        subs.push(iced::event::listen_with(sidebar_resize_events));
    }
    if state.chat_resizing {
        subs.push(iced::event::listen_with(chat_resize_events));
    }
    if state.split_resizing {
        subs.push(iced::event::listen_with(split_resize_events));
    }
    if state.problems_panel_resizing {
        subs.push(iced::event::listen_with(problems_panel_resize_events));
    }
    if state.references_panel_resizing {
        subs.push(iced::event::listen_with(references_panel_resize_events));
    }
    iced::Subscription::batch(subs)
}

#[cfg(test)]
#[path = "../tests/state.rs"]
mod tests;
