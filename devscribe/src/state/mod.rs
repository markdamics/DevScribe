use std::collections::{BTreeMap, HashMap, HashSet};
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

mod ai_changes;
mod chat;
mod diagnostics;
mod dock;
mod editor;
mod file_history;
mod git_panel;
mod inline_edit;
mod leader;
mod lsp_pool;
mod notes;
mod notes_index;
mod notes_tools;
mod spell;
mod sidebar;
mod message;
mod palette;
mod safety;
mod persistence;
mod project_search;
mod shortcuts;
mod subscriptions;
mod tree;
mod updates;
pub use ai_changes::*;
pub use chat::*;
pub use diagnostics::*;
pub use dock::*;
pub use editor::*;
pub use file_history::*;
pub use git_panel::*;
pub use inline_edit::*;
pub use leader::*;
pub use lsp_pool::*;
pub use notes::*;
pub use notes_index::*;
pub use notes_tools::*;
pub use spell::*;
pub use sidebar::*;
pub use message::*;
pub use palette::*;
pub use project_search::*;
pub use safety::*;
pub use shortcuts::*;
use persistence::*;
pub use subscriptions::*;
pub use tree::*;
pub use updates::*;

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
    /// A file's Git history (`HistoryPanel`). Stands on its own: unlike a
    /// diff, it needs no `File` tab behind it.
    History(PathBuf),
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
    History(Box<HistoryPanel>),
}

impl OpenTab {
    pub fn key(&self) -> TabKey {
        match self {
            OpenTab::File(editor) => TabKey::File(editor.path.clone()),
            OpenTab::Diff(path) => TabKey::Diff(path.clone()),
            OpenTab::History(panel) => TabKey::History(panel.path.clone()),
        }
    }
}

/// A tab being dragged to a new position — see `State::tab_drag`.
#[derive(Debug, Clone, PartialEq)]
pub struct TabDrag {
    pub key: TabKey,
    /// The tab the dragged one was last moved onto. After a move, a tab of
    /// a different width can end up under the cursor; ignoring repeat
    /// enters of that same tab stops it from swapping straight back. Cleared
    /// when the cursor comes back over the dragged tab itself.
    pub last_target: Option<TabKey>,
    /// Whether the drag has moved the tab at least once — only then is the
    /// tab drawn as "being dragged".
    pub moved: bool,
}

/// The tab bar's right-click menu — see `State::tab_ctx_menu`.
#[derive(Debug, Clone, PartialEq)]
pub struct TabContextMenu {
    pub key: TabKey,
    pub x: f32,
    pub y: f32,
}

/// One row of the tab context menu; it acts on `TabContextMenu::key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabMenuAction {
    Close,
    CloseOthers,
    CloseToRight,
    CloseSaved,
    CopyPath,
    CopyRelativePath,
    RevealInTree,
    TogglePin,
    OpenInSplit,
    OpenInNewWindow,
}

/// The tab strip's scroll state as last measured (`ui::tab_bar::measure`)
/// or scrolled: drives the edge fades that show more tabs are off-screen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TabBarViewport {
    pub offset: f32,
    pub width: f32,
    pub content_width: f32,
}

impl TabBarViewport {
    pub fn hidden_left(&self) -> bool {
        self.offset > 0.5
    }

    pub fn hidden_right(&self) -> bool {
        self.offset + self.width < self.content_width - 0.5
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
    /// An optional button on the toast (e.g. "Undo") — see `ToastAction`.
    pub action: Option<ToastAction>,
}

/// A toast's button: clicking it dismisses the toast and sends `message`.
#[derive(Debug, Clone)]
pub struct ToastAction {
    pub label: String,
    pub message: Box<Message>,
}

/// Toasts with an action stay up longer, so there's time to click it.
const ACTION_TOAST_LIFETIME: Duration = Duration::from_secs(10);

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

/// The settings panel's pages. What's on them is in `ui::settings_panel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    Appearance,
    Editor,
    Files,
    Explorer,
    Languages,
    Ai,
    Shortcuts,
    About,
    /// The Notes window's own page (only shown there).
    Notes,
}

impl SettingsCategory {
    const CODE: [Self; 8] =
        [Self::Appearance, Self::Editor, Self::Files, Self::Explorer, Self::Languages, Self::Ai, Self::Shortcuts, Self::About];
    const NOTES: [Self; 5] = [Self::Notes, Self::Appearance, Self::Editor, Self::Shortcuts, Self::About];

    pub fn for_mode(mode: AppMode) -> &'static [Self] {
        match mode {
            AppMode::Code => &Self::CODE,
            AppMode::Markdown => &Self::NOTES,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Editor => "Editor",
            Self::Files => "Files & Saving",
            Self::Explorer => "Explorer & Git",
            Self::Languages => "Languages",
            Self::Ai => "AI",
            Self::Shortcuts => "Shortcuts",
            Self::About => "About",
            Self::Notes => "Notes",
        }
    }
}

/// The settings page actually shown: `settings_category`, unless that
/// isn't a page this window has (Notes opens on its own page).
pub fn effective_settings_category(state: &State) -> SettingsCategory {
    let available = SettingsCategory::for_mode(state.app_mode);
    if available.contains(&state.settings_category) { state.settings_category } else { available[0] }
}

/// What's being searched for in Settings, if anything.
pub fn settings_search(state: &State) -> Option<&str> {
    Some(state.settings_query.trim()).filter(|query| !query.is_empty())
}

pub fn settings_query_id() -> iced::widget::Id {
    iced::widget::Id::new("settings-query")
}

pub fn settings_scroll_id() -> iced::widget::Id {
    iced::widget::Id::new("settings-page")
}

/// Shows Settings on the page it was last on, ready to search.
pub(super) fn open_settings(state: &mut State) -> iced::Task<Message> {
    state.settings_open = true;
    state.settings_query.clear();
    state.palette_open = false;
    state.quick_open_open = false;
    state.theme_preview = None;
    iced::widget::operation::focus(settings_query_id())
}

fn scroll_settings_to_top() -> iced::Task<Message> {
    iced::widget::operation::snap_to(settings_scroll_id(), iced::widget::scrollable::RelativeOffset::START)
}

/// See `State::quick_open_scope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickOpenScope {
    Recent,
    AllFiles,
    Buffers,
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
    /// The "Save changes?" dialog — see `request_close`.
    pub close_prompt: Option<ClosePrompt>,
    /// What to go on with once the Save As dialog for an untitled buffer is
    /// answered — see `save_then_close`.
    pub close_after_save: Option<CloseAction>,
    /// The "changed on disk" dialog — see `save_file_now`.
    pub disk_conflict: Option<DiskConflict>,
    /// Set once the user agreed to the main window closing, so whatever is
    /// still unsaved then is not worth keeping a backup of.
    pub closing: bool,
    /// This process's backups of unsaved buffers.
    pub recovery: crate::recovery::Store,
    /// The "recover unsaved changes?" dialog — see `offer_recovery`.
    pub recovery_offer: Option<crate::recovery::Orphans>,
    /// The file `Message::OpenFileDialog` picked while no project was open
    /// yet (`welcome_open`) — since a project must have a folder root,
    /// picking a file there bootstraps one from the file's own parent
    /// directory (`start_loading_project`) rather than opening it directly.
    /// This is what to do with the actual file once that load finishes:
    /// taken and passed to `open_in_new_window` by `Message::ProjectLoaded`.
    /// `None` when `OpenFileDialog` was used from an already-open project,
    /// where the file opens immediately with no project load to wait on.
    pub pending_solo_open: Option<PathBuf>,
    /// Files from the command line, opened as tabs once their project has
    /// loaded.
    pub pending_open_files: Vec<PathBuf>,
    /// The project `startup()` picked to auto-reopen, taken by `boot` and
    /// loaded in the background (`start_loading_project`).
    pub startup_reopen: Option<PathBuf>,
    /// Highlighting queued by `flush_pending_edits`, started on a
    /// background thread at the end of `update` (see `run_highlight_jobs`).
    pub highlight_jobs: Vec<HighlightJob>,
    /// Project root the sidebar tree was walked from.
    pub root: PathBuf,
    /// Walked once at startup (filesystem walks are far too slow to redo on
    /// every `view()` — the caret-blink subscription alone redraws 2x/sec).
    pub tree: Vec<Node>,
    /// Directories collapsed in the sidebar tree, keyed by absolute path.
    pub collapsed_dirs: HashSet<PathBuf>,
    pub caret_visible: bool,
    /// Whether a DevScribe window has keyboard focus, from
    /// `Message::WindowFocused`/`WindowUnfocused`. The caret-blink
    /// subscription only runs while this is set, so a backgrounded editor
    /// stops waking up (and redrawing) twice a second. With several windows
    /// open, focus moving between them sends Unfocused then Focused, which
    /// leaves this `true`; if a platform ever sends them the other way round
    /// the only effect is a steady caret until the next focus change.
    pub window_focused: bool,
    /// Every running language server, by `(project root, language)` — see
    /// `lsp_pool`. Read through `active_lsp_status`/`lsp_ready_for`/...
    lsp_servers: std::collections::HashMap<LspKey, LspServer>,
    /// Off switches the LSP subscription off entirely (see `subscription`)
    /// rather than just ignoring its output — no language server process
    /// gets spawned at all while this is `false`. On by default.
    pub lsp_enabled: bool,
    /// Starts rust-analyzer with reduced-memory `initializationOptions`
    /// (no cache priming, no proc-macro expansion, smaller LRU, fewer
    /// threads) on top of the lighter defaults every launch gets — see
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
    /// The encoding menu shows "Save with" rather than "Reopen with".
    pub encoding_menu_saving: bool,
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
    /// Which tab the bottom dock shows, if it's open.
    pub dock: Option<DockTab>,
    pub dock_height: f32,
    pub dock_resizing: bool,
    pub keymap: std::sync::Arc<crate::keymap::Keymap>,
    pub shortcut_editor: ShortcutEditor,
    pub tasks: TaskPanel,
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
    pub search: SearchPanel,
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
    /// Settings' search box; replaces the page with what it finds.
    pub settings_query: String,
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
    /// default), `watcher::SKIP_DIRS` (`target`, `node_modules`, …) and
    /// gitignored paths (dotfiles included) are omitted from `state.tree`
    /// (and so from search and quick open); when on, everything but `.git`
    /// shows. Toggling it re-walks via `refresh_tree`.
    pub show_hidden_files: bool,
    /// Show single-child folder chains as one `a/b/c` row.
    pub compact_folders: bool,
    /// Expand and scroll the tree to the active file whenever it changes.
    pub auto_reveal_in_tree: bool,
    /// When on, every dirty open file is saved as soon as the app window
    /// loses focus (see `Message::WindowUnfocused`). Off by default —
    /// unlike the other toggles in this struct, this one silently writes to
    /// disk, so it shouldn't turn on a new behavior nobody asked for.
    pub save_on_focus_loss: bool,
    /// Glide the caret to where arrow keys and clicks move it (typing still moves it instantly).
    pub smooth_caret: bool,
    /// Animate mouse-wheel scrolling in the editor instead of jumping a notch at a time (touchpads scroll smoothly either way).
    pub smooth_scrolling: bool,
    /// Colour identifiers by what the language server says they are (semantic tokens) on top of tree-sitter's syntax colours.
    pub semantic_highlighting: bool,
    /// Run the language server's formatter before each explicit save (`Ctrl+S`). Off by default: it rewrites the file.
    pub format_on_save: bool,
    /// See `settings::Settings::reload_dms_plugins`.
    pub reload_dms_plugins: bool,
    /// Auto-saves every dirty open file on a fixed timer (roadmap item 20's
    /// "or on timer") — `0` (the default) disables it entirely, otherwise
    /// the number of seconds between ticks (`Message::AutosaveTick`, gated
    /// in `subscription()` on this being nonzero). Independent of
    /// `save_on_focus_loss`: either, both, or neither can be on.
    pub autosave_interval_secs: u32,
    /// The most tabs kept open at once — `0` (the default) means no limit.
    /// Opening one past it closes the least-recently-activated tab that is
    /// saved, unpinned and not on screen (see `enforce_tab_limit`); when no
    /// tab qualifies, the bar is simply allowed to grow past the limit.
    pub tab_limit: u32,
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
    /// Whether this process is the full code editor or the standalone
    /// Markdown Notes window — fixed at startup (`boot` in `lib.rs`), never
    /// switched at runtime. See `state::notes`.
    pub app_mode: AppMode,
    /// Whether the other DevScribe app was found at startup. Without it, the
    /// buttons that open it are hidden (`companion`).
    pub companion_installed: bool,
    /// Edit/Split/Preview for the Notes window's content area. Persisted
    /// (`Settings::notes_layout`); unused in `AppMode::Code`.
    pub md_layout: MdLayout,
    /// The Notes folder sidebar's root (`Settings::notes_folder`).
    pub notes_folder: Option<PathBuf>,
    /// Whether the Notes window shows its folder sidebar (persisted).
    pub notes_sidebar_open: bool,
    /// Split-layout scroll sync on/off (persisted).
    pub notes_scroll_sync: bool,
    /// The last scan of `notes_folder` — see `notes::scan_notes_folder`.
    pub notes_entries: Vec<NotesEntry>,
    /// Sidebar folders the user folded shut.
    pub notes_collapsed: HashSet<PathBuf>,
    /// The sidebar's filter box: note names, `#tag`, and (from two
    /// characters) a full-text search — see `notes_index`.
    pub notes_filter: String,
    /// The full-text matches for `notes_filter` (`search_notes_content`).
    pub notes_hits: Vec<NotesHit>,
    /// Tags and links of every note in the folder, rebuilt in the
    /// background after each scan (`reindex_notes`), and a counter bumped
    /// with each new index.
    pub notes_index: NotesIndex,
    pub notes_index_generation: u64,
    /// The backlinks panel (toolbar "Links"), its contents, and the
    /// (note, index generation) they were computed for.
    pub notes_links_open: bool,
    pub notes_backlinks: Vec<Backlink>,
    pub notes_backlinks_key: Option<(Option<PathBuf>, u64)>,
    /// The sidebar's TAGS section folded open.
    pub notes_tags_open: bool,
    /// A note being renamed in the sidebar.
    pub notes_rename: Option<NotesRename>,
    /// Focus mode (F11): the note alone, full screen.
    pub notes_focus: bool,
    /// The toolbar dropdown that's open, if any.
    pub notes_menu: Option<NotesMenu>,
    /// Spell checking in Notes (persisted), its dictionary once loaded,
    /// the personal word list, and the right-click menu's suggestions.
    pub notes_spellcheck: bool,
    pub spell_dict: Option<SpellDict>,
    pub spell_loading: bool,
    pub spell_personal: std::collections::BTreeSet<String>,
    pub spell_menu: Option<SpellMenu>,
    /// The optional AI helpers (persisted switch, off by default) and the
    /// AI panel.
    pub notes_ai_enabled: bool,
    pub notes_ai: NotesAi,
    /// What the chat agent changed on disk, for undo and review — see
    /// `ai_changes`.
    pub ai_changes: AiChanges,
    /// The inline AI edit / "Fix with AI" panel, while open — see
    /// `inline_edit`.
    pub inline_edit: Option<InlineEdit>,
    /// Where Split's editor and preview were last lined up — see
    /// `notes::MdScrollSync`.
    pub md_scroll_sync: MdScrollSync,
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
    /// See `settings::Settings::qmlls_ini_offered`.
    pub qmlls_ini_offered: std::collections::BTreeSet<PathBuf>,
    pub toasts: Vec<Toast>,
    /// The settings file couldn't be used and the user hasn't been told yet
    /// — see `show_settings_problem`.
    pub settings_problem: Option<settings::LoadProblem>,
    /// Check for a newer release at startup (`Settings::check_for_updates`).
    pub check_for_updates: bool,
    /// A check the user asked for is running.
    pub checking_for_updates: bool,
    pub update_status: UpdateStatus,
    /// A new version the user hasn't been told about yet — see
    /// `show_update_notice`.
    pub update_notice: Option<String>,
    next_toast_id: u64,
    /// Non-`None` while the sidebar tree has an inline new-file/new-folder/
    /// rename draft open. See `Draft`.
    pub draft: Option<Draft>,
    /// Non-`None` while the tree's right-click context menu is open.
    pub ctx_menu: Option<ContextMenu>,
    /// Whether the file tree has keyboard focus: set by clicking a row,
    /// cleared by a click outside the sidebar. While set, arrow keys,
    /// Enter, F2, Delete, Ctrl+C/X/V and typing drive the tree.
    pub tree_focused: bool,
    /// The tree's keyboard cursor row (a file or folder path).
    pub tree_cursor: Option<PathBuf>,
    /// The tree filter: `Some` while the filter box is shown.
    pub tree_filter: Option<String>,
    /// The tree row under the pointer — the drop target during a drag.
    pub tree_hover: Option<PathBuf>,
    /// Whether the pointer is over the tree area at all (dropping on empty
    /// space there targets the project root).
    pub tree_area_hovered: bool,
    pub tree_drag: Option<TreeDrag>,
    pub tree_clipboard: Option<TreeClipboard>,
    /// A keyboard Delete awaiting confirmation (shown inline on the row).
    pub tree_pending_delete: Option<PathBuf>,
    /// The tree scrollable's last known vertical offset / viewport height
    /// — for scrolling the cursor or the revealed file into view.
    pub tree_scroll_offset: f32,
    pub tree_viewport_h: Option<f32>,
    /// The branch switcher dropdown: `Some(local branches)` while open.
    pub branch_menu: Option<Vec<String>>,
    /// A branch switch / pull / push in flight, with its progress label.
    pub git_busy: Option<&'static str>,
    pub commit: CommitBox,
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
    /// The quick-fix menu, while a request is out or its list is showing.
    pub code_actions: Option<CodeActionMenu>,
    /// Which web tools the project uses — see `lsp_pool::lsp_keys_for`.
    pub web_project: devscribe_core::web_project::WebProject,
    /// The Quickshell, DMS and Hyprland configs in the project.
    pub desktop_project: devscribe_core::desktop_project::DesktopProject,
    /// The inline "Peek Definition" editor, while open — see `PeekEditor`.
    pub peek: Option<PeekEditor>,
    /// A "Peek Definition" request in flight: the file and LSP position
    /// it asked about, so its reply opens a peek rather than navigating.
    pub peek_definition_request: Option<(PathBuf, u32, u32)>,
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
    /// Non-`None` from a left press on a tab until the button is released
    /// anywhere: entering another tab meanwhile moves the pressed one there
    /// (`move_tab`). See `TabDrag`.
    pub tab_drag: Option<TabDrag>,
    /// The tab the mouse is over, for hover styling (the close button only
    /// shows on hover or on the active tab). Unlike `tab_hover`, which the
    /// preview popup owns and a click clears, this lasts until the mouse
    /// actually leaves the tab.
    pub tab_under_cursor: Option<TabKey>,
    /// Non-`None` while a tab's right-click menu is open.
    pub tab_ctx_menu: Option<TabContextMenu>,
    /// See `TabBarViewport`.
    pub tab_bar_viewport: TabBarViewport,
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
fn startup_settings() -> settings::Loaded {
    settings::load()
}

/// Never reads the real `~/.config/devscribe/settings.json` — same reason
/// `startup()`'s test build never reads `recent_projects.json`: every test
/// that constructs `State::default()` would otherwise depend on whatever
/// settings this machine's user last picked in the real app.
#[cfg(test)]
fn startup_settings() -> settings::Loaded {
    settings::Loaded { settings: settings::Settings::default(), problem: None }
}

impl Default for State {
    fn default() -> Self {
        let settings::Loaded { settings, problem: settings_problem } = startup_settings();
        let Startup { reopen, welcome_open, root, snapshot, repo, recent_projects, welcome_rows } = startup(settings.show_hidden_files);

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
            close_prompt: None,
            close_after_save: None,
            disk_conflict: None,
            closing: false,
            recovery: crate::recovery::Store::new(crate::recovery::default_dir()),
            recovery_offer: None,
            pending_solo_open: None,
            pending_open_files: Vec::new(),
            startup_reopen: reopen,
            highlight_jobs: Vec::new(),
            root,
            tree: snapshot.tree,
            collapsed_dirs: snapshot.collapsed_dirs,
            caret_visible: true,
            window_focused: true,
            lsp_servers: std::collections::HashMap::new(),
            lsp_enabled: settings.lsp_enabled,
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
            encoding_menu_saving: false,
            references_open: false,
            references_label: String::new(),
            references_results: Vec::new(),
            references_panel_height: settings.references_panel_height,
            references_panel_resizing: false,
            dock: None,
            dock_height: settings.dock_height,
            keymap: std::sync::Arc::new(crate::keymap::Keymap::from_settings(&settings.shortcuts)),
            shortcut_editor: ShortcutEditor::default(),
            dock_resizing: false,
            tasks: TaskPanel::default(),
            edit_settled_at: None,
            pending_edits: Vec::new(),
            search_query: String::new(),
            search_query_changed_at: None,
            search_in_progress: false,
            search_task_handle: None,
            search_last_query: String::new(),
            search_results: Vec::new(),
            search_elapsed: Duration::ZERO,
            search: SearchPanel::default(),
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
            settings_query: String::new(),
            git_status_in_tree: settings.git_status_in_tree,
            show_hidden_files: settings.show_hidden_files,
            compact_folders: settings.compact_folders,
            auto_reveal_in_tree: settings.auto_reveal_in_tree,
            save_on_focus_loss: settings.save_on_focus_loss,
            smooth_caret: settings.smooth_caret,
            smooth_scrolling: settings.smooth_scrolling,
            semantic_highlighting: settings.semantic_highlighting,
            format_on_save: settings.format_on_save,
            reload_dms_plugins: settings.reload_dms_plugins,
            autosave_interval_secs: settings.autosave_interval_secs,
            tab_limit: settings.tab_limit,
            density: settings.density,
            problem_lens_enabled: settings.problem_lens_enabled,
            diff_ignore_whitespace: false,
            diff_view_mode: DiffViewMode::default(),
            editor_font_size: settings.editor_font_size,
            ui_font_scale: settings.ui_font_scale,
            markdown_preview_zoom: settings.markdown_preview_zoom,
            app_mode: AppMode::Code,
            companion_installed: false,
            md_layout: settings.notes_layout,
            notes_folder: settings.notes_folder,
            notes_sidebar_open: settings.notes_sidebar,
            notes_scroll_sync: settings.notes_scroll_sync,
            notes_entries: Vec::new(),
            notes_collapsed: HashSet::new(),
            notes_filter: String::new(),
            notes_hits: Vec::new(),
            notes_index: NotesIndex::default(),
            notes_index_generation: 0,
            notes_links_open: false,
            notes_backlinks: Vec::new(),
            notes_backlinks_key: None,
            notes_tags_open: true,
            notes_rename: None,
            notes_focus: false,
            notes_menu: None,
            notes_spellcheck: settings.notes_spellcheck,
            spell_dict: None,
            spell_loading: false,
            spell_personal: Default::default(),
            spell_menu: None,
            notes_ai_enabled: settings.notes_ai,
            notes_ai: NotesAi::default(),
            ai_changes: AiChanges::default(),
            inline_edit: None,
            md_scroll_sync: MdScrollSync::default(),
            tab_size: settings.tab_size,
            show_line_numbers: settings.show_line_numbers,
            word_wrap: settings.word_wrap,
            bracket_pair_colorization: settings.bracket_pair_colorization,
            inlay_hints_disabled_languages: settings.inlay_hints_disabled_languages,
            qmlls_ini_offered: settings.qmlls_ini_offered,
            settings_problem,
            check_for_updates: settings.check_for_updates,
            checking_for_updates: false,
            update_status: UpdateStatus::default(),
            update_notice: None,
            toasts: Vec::new(),
            next_toast_id: 0,
            draft: None,
            ctx_menu: None,
            tree_focused: false,
            tree_cursor: None,
            tree_filter: None,
            tree_hover: None,
            tree_area_hovered: false,
            tree_drag: None,
            tree_clipboard: None,
            tree_pending_delete: None,
            tree_scroll_offset: 0.0,
            tree_viewport_h: None,
            branch_menu: None,
            git_busy: None,
            commit: CommitBox::default(),
            editor_ctx_menu: None,
            rename_prompt: None,
            code_actions: None,
            web_project: Default::default(),
            desktop_project: Default::default(),
            peek: None,
            peek_definition_request: None,
            flash: None,
            closed_tabs: Vec::new(),
            pinned_tabs: std::collections::HashSet::new(),
            tab_activation_seq: 0,
            tab_last_activated: std::collections::HashMap::new(),
            tab_opening: std::collections::HashMap::new(),
            tab_closing_ghosts: Vec::new(),
            next_untitled_id: 0,
            tab_hover: None,
            tab_drag: None,
            tab_under_cursor: None,
            tab_ctx_menu: None,
            tab_bar_viewport: TabBarViewport::default(),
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
    let tab_layout_before = tab_bar_layout_signature(state);
    let active_file_before = active_file_path(state);
    let active_tab_before = state.active_tab.clone();
    let mut task = update_impl(state, message);
    // Chat, search and diffs only ever open in the primary pane; going to
    // one takes focus there, whichever route it was opened by.
    if state.active_pane == Pane::Split
        && state.split_tab.is_some()
        && state.active_tab != active_tab_before
        && !matches!(state.active_tab, None | Some(TabKey::File(_)))
    {
        request_pane_focus(state, Pane::Primary);
    }
    // Split's preview follows the editor however the editor got scrolled.
    task = iced::Task::batch([task, sync_preview_to_editor(state)]);
    // Notes: backlinks follow the active note, spelling follows settled
    // edits, and the dictionary loads the first time it's needed.
    if state.app_mode == AppMode::Markdown {
        refresh_backlinks(state);
        refresh_spelling(state);
        task = iced::Task::batch([task, ensure_spell_dict(state)]);
    }
    // The tree follows the active file (when that setting is on).
    if let Some(path) = active_file_path(state)
        && active_file_before.as_ref() != Some(&path)
    {
        task = iced::Task::batch([task, auto_reveal(state, &path)]);
    }
    touch_active_lsp(state);
    if let Some(checks) = after_save_tasks(state) {
        task = iced::Task::batch([task, checks]);
    }
    close_stale_peek(state);
    // The caret never sits on a folded-away line: whatever put it there
    // (a jump, a multi-cursor match) opens the fold.
    if let Some(path) = active_file_path(state)
        && let Some(editor) = find_editor_mut(state, &path)
        && !editor.hidden.is_empty()
    {
        let line = editor.cursor.line;
        editor.reveal_line(line);
    }
    if !state.highlight_jobs.is_empty() {
        task = iced::Task::batch([task, run_highlight_jobs(state)]);
    }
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
    // Anything that can move tabs around or resize the strip re-measures it
    // (for the edge fades); a change of active tab also scrolls it into view.
    let tab_layout_after = tab_bar_layout_signature(state);
    if tab_layout_after != tab_layout_before {
        let reveal = tab_layout_after.0 != tab_layout_before.0;
        task = iced::Task::batch([task, crate::ui::tab_bar::measure(reveal)]);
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
    // With the split gone its focus goes too, or the next split opened
    // would start out with the wrong pane focused.
    state.active_pane = leader_pane(state);
    task
}

/// What the tab strip's scroll extent depends on — compared before and
/// after each `update` to decide whether to re-measure it. The focused tab
/// comes first: `update` reveals it when (only) that part changes.
type TabBarLayoutSignature = (Option<TabKey>, Vec<TabKey>, bool, u32, u32, bool, u32, bool, bool);

fn tab_bar_layout_signature(state: &State) -> TabBarLayoutSignature {
    (
        focused_tab(state).cloned(),
        state.open_tabs.iter().map(OpenTab::key).collect(),
        state.chat_tab_open,
        state.window_width.to_bits(),
        state.sidebar_width.to_bits(),
        state.sidebar_collapsed,
        state.chat_panel_width.to_bits(),
        state.tab_opening.is_empty(),
        state.tab_closing_ghosts.is_empty(),
    )
}

/// Carries out a tab context-menu row on the tab the menu was opened for.
fn run_tab_menu_action(state: &mut State, action: TabMenuAction) -> iced::Task<Message> {
    let Some(menu) = state.tab_ctx_menu.take() else {
        return iced::Task::none();
    };
    let key = menu.key;
    // The file behind the tab, when it has a real one on disk (not an
    // untitled buffer, not the chat tab).
    let disk_path = match &key {
        TabKey::File(path) | TabKey::Diff(path) => {
            find_editor(state, path).filter(|e| e.document.path().is_some()).map(|_| path.clone())
        }
        TabKey::History(_) | TabKey::Search | TabKey::Chat => None,
    };
    match action {
        TabMenuAction::Close => {
            if key == TabKey::Chat {
                return iced::Task::done(Message::ChatCloseTab);
            }
            return request_close_tab(state, &key);
        }
        TabMenuAction::CloseOthers => {
            let task = switch_to_tab(state, &key);
            return iced::Task::batch([task, close_other_tabs(state)]);
        }
        TabMenuAction::CloseToRight => {
            if key == TabKey::Chat {
                // Chat always sits first, so everything is to its right.
                let all: Vec<TabKey> =
                    state.open_tabs.iter().map(OpenTab::key).filter(|k| !is_tab_pinned(state, k)).collect();
                return request_close(state, CloseAction::Tabs(all));
            }
            return close_tabs_to_right(state, &key);
        }
        TabMenuAction::CloseSaved => close_saved_tabs(state),
        TabMenuAction::CopyPath => {
            if let Some(path) = disk_path {
                return iced::Task::done(Message::CopyPath(path));
            }
        }
        TabMenuAction::CopyRelativePath => {
            if let Some(path) = disk_path {
                let rel = path.strip_prefix(&state.root).unwrap_or(&path).display().to_string();
                push_flash(state, format!("RELATIVE PATH COPIED // {rel}"));
                return iced::clipboard::write(rel);
            }
        }
        TabMenuAction::RevealInTree => {
            if let Some(path) = disk_path {
                let task = switch_to_tab(state, &TabKey::File(path.clone()));
                reveal_active_in_tree(state);
                state.tree_cursor = Some(path.clone());
                return iced::Task::batch([task, scroll_tree_to(state, &path)]);
            }
        }
        TabMenuAction::TogglePin => return iced::Task::done(Message::ToggleTabPinned(key)),
        TabMenuAction::OpenInSplit => {
            if let TabKey::File(path) = key {
                open_or_focus_file_in_split(state, path);
            }
        }
        TabMenuAction::OpenInNewWindow => {
            if let Some(path) = disk_path {
                return iced::Task::done(Message::OpenInNewWindow(path));
            }
        }
    }
    iced::Task::none()
}

/// Starts every queued `HighlightJob` on its own background thread; each
/// reports back with `Message::HighlightsReady`. Several jobs for the same
/// buffer are fine: only the one matching its current text is applied.
fn run_highlight_jobs(state: &mut State) -> iced::Task<Message> {
    iced::Task::batch(std::mem::take(&mut state.highlight_jobs).into_iter().map(|job| {
        iced_runtime::task::blocking(move |mut sender| {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run()));
            match result {
                Ok(result) => {
                    let _ = sender.try_send(result);
                }
                Err(_) => crate::logging::error("highlight job panicked — see the panic hook's log line above"),
            }
        })
        .map(|result| Message::HighlightsReady(Box::new(result)))
    }))
}

/// Whether the chat transcript is on screen in either presentation — the
/// docked side panel, or the chat tab being the active tab.
fn chat_thread_visible(state: &State) -> bool {
    state.chat_mode == ChatMode::Docked || (state.chat_tab_open && state.active_tab == Some(TabKey::Chat))
}

fn update_impl(state: &mut State, message: Message) -> iced::Task<Message> {
    if safety_prompt_open(state) {
        if matches!(message, Message::EscapePressed) {
            dismiss_safety_prompt(state);
            return iced::Task::none();
        }
        if blocked_by_modal(&message) {
            return iced::Task::none();
        }
    }
    let message = match route(state, message) {
        Ok(message) => message,
        Err(task) => return task,
    };
    match message {
        Message::MdOpenResult(paths) => {
            open_notes(state, paths);
            persist_session(state);
        }
        Message::MdOpenPaths(paths) => return receive_handoff(state, paths),
        Message::MdNew => new_note(state),
        // Ctrl+O in the code editor: the welcome screen's advertised
        // "⌘O Open folder", or "open file" once a project is open.
        Message::MdOpen if state.app_mode == AppMode::Code => {
            let next = if state.welcome_open { Message::OpenFolderDialog } else { Message::OpenFileDialog };
            return update_impl(state, next);
        }
        Message::MdOpen => {
            let dir = notes_dialog_dir(state);
            return iced::Task::perform(pick_markdown_files(dir), Message::MdOpenResult);
        }
        Message::MdSaveAs => {
            flush_pending_edits(state);
            let Some(path) = active_file_path(state) else { return iced::Task::none() };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let dir = notes_dialog_dir(state).unwrap_or_default();
            return iced::Task::perform(save_file_dialog(dir, name), move |chosen| Message::SaveAsResult(path, chosen));
        }
        Message::SetMdLayout(layout) => set_md_layout(state, layout),
        Message::MdFormat(format) => return apply_format(state, format),
        Message::MdPreviewScrolled(scroll) => return sync_editor_to_preview(state, scroll),
        Message::MdToggleScrollSync => toggle_scroll_sync(state),
        Message::NotesToggleSidebar => return toggle_notes_sidebar(state),
        Message::NotesChooseFolder => {
            let start = state.notes_folder.clone().or_else(|| notes_dialog_dir(state));
            return iced::Task::perform(pick_notes_folder(start), Message::NotesFolderPicked);
        }
        Message::NotesFolderPicked(Some(dir)) => return set_notes_folder(state, dir),
        Message::NotesFolderPicked(None) => {}
        Message::NotesFolderScanned(root, entries) => {
            if state.notes_folder.as_ref() == Some(&root) {
                state.notes_entries = entries;
                return reindex_notes(state);
            }
        }
        Message::NotesIndexed(root, index) => {
            if state.notes_folder == root {
                state.notes_index = *index;
                state.notes_index_generation += 1;
            }
        }
        Message::NotesSearchResults(query, hits) => {
            if state.notes_filter.trim() == query {
                state.notes_hits = hits;
            }
        }
        Message::NotesOpenHit(path, line, col) => {
            open_notes(state, vec![path.clone()]);
            persist_session(state);
            let path = path.canonicalize().unwrap_or(path);
            if let Some(editor) = find_editor_mut(state, &path) {
                let line = line.min(editor.document.line_count().saturating_sub(1));
                editor.cursor = CursorPos { line, col: col.min(editor.document.line_len_chars(line)) };
                editor.selection_anchor = None;
            }
            if state.md_layout == MdLayout::Preview {
                set_md_layout(state, MdLayout::Split);
            }
            request_pane_focus(state, Pane::Primary);
            let (font_size, word_wrap) = (state.editor_font_size, state.word_wrap);
            if let Some(editor) = find_editor_mut(state, &path) {
                let line = editor.cursor.line;
                return center_line_in_viewport(editor, font_size, word_wrap, line);
            }
        }
        Message::NotesFilterTag(tag) => {
            state.notes_filter = format!("#{tag}");
            state.notes_hits.clear();
            if !state.notes_sidebar_open {
                return toggle_notes_sidebar(state);
            }
        }
        Message::NotesToggleTags => state.notes_tags_open = !state.notes_tags_open,
        Message::NotesToggleLinks => {
            state.notes_links_open = !state.notes_links_open;
            state.notes_backlinks_key = None;
            if state.notes_links_open && state.notes_index.notes.is_empty() {
                return reindex_notes(state);
            }
        }
        Message::NotesBeginRename(path) => return begin_note_rename(state, path),
        Message::NotesRenameChanged(name) => {
            if let Some(rename) = state.notes_rename.as_mut() {
                rename.name = name;
            }
        }
        Message::NotesCommitRename => return commit_note_rename(state),
        Message::NotesDaily => return open_daily_note(state),
        Message::NotesNewFromTemplate(path) => return new_note_from_template(state, &path),
        Message::NotesOpenTemplatesFolder => return open_templates_folder(state),
        Message::NotesToggleMenu(menu) => {
            state.notes_menu = if state.notes_menu == Some(menu) { None } else { Some(menu) };
        }
        Message::NotesExport(format) => return begin_export(state, format),
        Message::NotesExportTo(format, Some(out)) => return run_export(state, format, out),
        Message::NotesExportTo(_, None) => {}
        Message::NotesExportDone(Ok(path)) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            push_toast(state, ToastKind::Success, format!("Exported {name}"));
        }
        Message::NotesExportDone(Err(err)) => push_toast(state, ToastKind::Error, format!("Export failed: {err}")),
        Message::NotesToggleFocus => return toggle_focus_mode(state),
        Message::MdToggleTask { pane, index } => return toggle_task(state, pane, index),
        Message::MdPasteAttachment { pane, attachment } => match attachment {
            Some(ClipboardAttachment::Image(bytes, ext)) => return paste_image(state, pane, &bytes, ext),
            Some(ClipboardAttachment::Files(files)) => return attach_files(state, pane, &files),
            None => {
                return iced::clipboard::read().map(move |text| Message::EditorPasteWithText { text, pane });
            }
        },
        Message::FileDropped(path) => return drop_file(state, path),
        Message::SpellDictLoaded(result) => {
            state.spell_loading = false;
            match result {
                Ok(dict) => {
                    state.spell_dict = Some(dict);
                    invalidate_spelling(state);
                }
                Err(err) => crate::logging::error(format!("spell check unavailable: {err}")),
            }
        }
        Message::SpellReplace(word) => return spell_replace(state, word),
        Message::SpellAddWord => spell_add_word(state),
        Message::ToggleSpellcheck => return toggle_spellcheck(state),
        Message::ToggleNotesAi => {
            state.notes_ai_enabled = !state.notes_ai_enabled;
            if !state.notes_ai_enabled {
                state.notes_ai = NotesAi::default();
            }
            persist_settings(state);
        }
        Message::NotesAiStart(action) => return start_ai(state, action),
        Message::NotesAiQuestionChanged(question) => state.notes_ai.question = question,
        Message::NotesAiSubmit => return run_ai(state),
        Message::NotesAiResult(generation, result) => {
            if generation == state.notes_ai.generation {
                state.notes_ai.busy = false;
                state.notes_ai.output = Some(result);
            }
        }
        Message::NotesAiApply => return apply_ai_output(state),
        Message::NotesAiClose => {
            state.notes_ai = NotesAi { generation: state.notes_ai.generation + 1, ..NotesAi::default() };
        }
        Message::NotesFolderChanged(events) => return notes_folder_changed(state, &events),
        Message::NotesRescan => return rescan_notes_folder(state),
        Message::NotesToggleDir(path) => {
            if !state.notes_collapsed.remove(&path) {
                state.notes_collapsed.insert(path);
            }
        }
        Message::NotesFilterChanged(filter) => {
            state.notes_filter = filter;
            return search_notes_content(state);
        }
        Message::NotesOpenFile(path) => {
            open_notes(state, vec![path]);
            persist_session(state);
        }
        Message::NotesNewInFolder => return new_note_in_folder(state),
        Message::OpenInNotes(path) => {
            state.tab_ctx_menu = None;
            state.palette_open = false;
            spawn_notes_window(state, path);
        }
        Message::OpenFolderInEditor(path) => {
            state.tab_ctx_menu = None;
            open_folder_in_editor(state, &path);
        }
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
        Message::CloseTab(key) => return request_close_tab(state, &key),
        Message::CloseActiveTab => {
            if let Some(key) = state.active_tab.clone() {
                return request_close_tab(state, &key);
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
            state.tab_under_cursor = Some(key.clone());
            // Mid-drag, entering a tab means "put the dragged tab here" —
            // and no hover preview pops up while dragging.
            if let Some(drag) = state.tab_drag.as_mut() {
                if drag.key == key {
                    drag.last_target = None;
                } else if drag.last_target.as_ref() != Some(&key) {
                    drag.last_target = Some(key.clone());
                    drag.moved = true;
                    let from = drag.key.clone();
                    move_tab(state, &from, &key);
                }
                return iced::Task::none();
            }
            state.tab_hover = Some((key, Instant::now()));
        }
        Message::TabPressed(key) => {
            state.tab_hover = None;
            state.tab_ctx_menu = None;
            if state.open_tabs.iter().any(|t| t.key() == key) {
                show_tab(state, key.clone());
                touch_tab_mru(state, &key);
                persist_session(state);
                state.tab_drag = Some(TabDrag { key, last_target: None, moved: false });
            }
        }
        Message::TabDragEnded => state.tab_drag = None,
        Message::TabBarWheel(dx) => {
            return iced::widget::operation::scroll_by(
                crate::ui::tab_bar::scroll_id(),
                iced::widget::operation::AbsoluteOffset { x: dx, y: 0.0 },
            );
        }
        Message::TabBarScrolled(viewport) => state.tab_bar_viewport = viewport,
        Message::TabBarMeasured(mut viewport, reveal) => {
            if let Some(offset) = reveal {
                viewport.offset = offset;
                state.tab_bar_viewport = viewport;
                return iced::widget::operation::scroll_to(
                    crate::ui::tab_bar::scroll_id(),
                    iced::widget::operation::AbsoluteOffset { x: Some(offset), y: None },
                );
            }
            state.tab_bar_viewport = viewport;
        }
        Message::OpenTabContext(key) => {
            state.ctx_menu = None;
            state.editor_ctx_menu = None;
            state.overflow_open = false;
            state.tab_hover = None;
            state.tab_ctx_menu = Some(TabContextMenu { key, x: state.mouse_pos.x, y: state.mouse_pos.y });
        }
        Message::CloseTabContext => state.tab_ctx_menu = None,
        Message::TabMenu(action) => return run_tab_menu_action(state, action),
        Message::NewUntitledTab => {
            begin_untitled_buffer(state);
            persist_session(state);
        }
        Message::TabHoverEnd(key) => {
            if state.tab_under_cursor.as_ref() == Some(&key) {
                state.tab_under_cursor = None;
            }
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
                        entries.iter().position(|k| Some(k) == focused_tab(state)).unwrap_or(0);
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
            state.tree_focused = false;
            state.branch_menu = None;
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
                let left_offset = match state.app_mode {
                    // The Notes window has no project sidebar, only its own
                    // folder sidebar (plus a 1px rule).
                    AppMode::Markdown if state.notes_sidebar_open => NOTES_SIDEBAR_WIDTH + 1.0,
                    AppMode::Markdown => 0.0,
                    AppMode::Code if state.sidebar_collapsed => 0.0,
                    AppMode::Code => state.sidebar_width + 4.0,
                };
                state.split_primary_width = (x - left_offset).clamp(SPLIT_MIN_WIDTH, SPLIT_MAX_WIDTH);
            }
        }
        Message::SplitResizeEnded => {
            state.split_resizing = false;
            persist_session(state);
        }
        Message::ToggleChangesPanel => {
            // Not persisted: every project opens with CHANGES collapsed.
            state.changes_panel_open = !state.changes_panel_open;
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
                let below = references_extra + dock_space(state);
                let bottom = state.window_height - state.density.status_bar_h() - below;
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
            state.encoding_menu_saving = false;
        }
        Message::Encoding(message) => update_encoding(state, message),
        Message::OpenDiagnosticAt(path, pos) => {
            open_or_focus_file(state, path.clone());
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.click(pos.line, pos.col, false);
            }
        }
        Message::OpenDiffFor(path) => open_or_focus_diff(state, path),
        Message::ViewWorkingTreeDiff => view_working_tree_diff(state),
        Message::SelectFile(path) => open_or_focus_file(state, path),
        Message::OpenImageExternally(path) => return sidebar::open_externally(state, path, "Couldn't open the image."),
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
            if let Some(menu) = state.code_actions.as_ref()
                && menu.actions.is_some()
                && text == "\n"
            {
                let selected = menu.selected;
                return update(state, Message::RunCodeAction(selected));
            }
            state.code_actions = None;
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
                    if editor.completions_active() && !continues_completion(editor, &text) {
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
                    maybe_trigger_wikilink_completion(state, &path);
                }
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorTypeChar { ch, pane } => {
            state.code_actions = None;
            if let Some(path) = pane_file_path(state, pane) {
                if let Some(editor) = find_editor_mut(state, &path) {
                    // Same stale-popup-closing rule as `EditorInsertText`.
                    let text = ch.to_string();
                    if editor.completions_active() && !continues_completion(editor, &text) {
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
                    maybe_trigger_wikilink_completion(state, &path);
                }
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::EditorBackspace { pane } => {
            state.code_actions = None;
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
        Message::FormatDocument => {
            state.editor_ctx_menu = None;
            let Some(path) = active_file_path(state) else {
                return iced::Task::none();
            };
            return match request_format(&mut *state, &path, false) {
                Some(task) => task,
                None => {
                    push_toast(state, ToastKind::Warning, "No language server is ready to format this file");
                    iced::Task::none()
                }
            };
        }
        Message::ShowCodeActions { line, col } => {
            state.editor_ctx_menu = None;
            request_code_actions(state, line, col);
        }
        Message::RunCodeAction(index) => {
            let Some(menu) = state.code_actions.take() else {
                return iced::Task::none();
            };
            let Some((server, action)) = menu.actions.and_then(|mut actions| (index < actions.len()).then(|| actions.swap_remove(index)))
            else {
                return iced::Task::none();
            };
            if let lsp::CodeActionOrCommand::CodeAction(lsp::CodeAction { disabled: Some(disabled), .. }) = &action {
                push_toast(state, ToastKind::Warning, disabled.reason.clone());
                return iced::Task::none();
            }
            let key = (state.root.clone(), server);
            match lsp_sender(state, &key) {
                Some(sender) => {
                    let _ = sender.try_send(LspCommand::RunCodeAction { action });
                }
                None => push_toast(state, ToastKind::Warning, "The language server stopped before the fix could run"),
            }
        }
        Message::FormatterFinished { path, name, result } => formatter_finished(state, &path, name, result),
        Message::FormatSaveTimeout { path, edit_seq } => format_save_timed_out(state, &path, edit_seq),
        Message::ToggleFold { line, pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && find_editor_mut(state, &path).is_some_and(|editor| editor.toggle_fold(line))
            {
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::FoldAtCursor { pane } => {
            if let Some(path) = pane_file_path(state, pane)
                && find_editor_mut(state, &path).is_some_and(EditorState::fold_at_cursor)
            {
                return scroll_cursor_into_view(state, pane);
            }
        }
        Message::UnfoldAtCursor { pane } => {
            if let Some(path) = pane_file_path(state, pane) {
                find_editor_mut(state, &path).map(EditorState::unfold_at_cursor);
            }
        }
        Message::FoldAll | Message::UnfoldAll => {
            if let Some(path) = active_file_path(state)
                && let Some(editor) = find_editor_mut(state, &path)
            {
                if matches!(message, Message::FoldAll) {
                    editor.fold_all();
                } else {
                    editor.unfold_all();
                }
                return scroll_cursor_into_view(state, Pane::Primary);
            }
        }
        Message::ToggleSmoothScrolling => {
            state.smooth_scrolling = !state.smooth_scrolling;
            persist_settings(state);
        }
        Message::ToggleSmoothCaret => {
            state.smooth_caret = !state.smooth_caret;
            persist_settings(state);
        }
        Message::EditorWheel { pane, dx, dy } => begin_wheel_scroll(state, pane, dx, dy),
        Message::ScrollFrame(now) => return advance_scroll_animations(state, now),
        Message::ToggleSemanticHighlighting => {
            state.semantic_highlighting = !state.semantic_highlighting;
            persist_settings(state);
            if state.semantic_highlighting {
                for path in open_file_paths(state) {
                    request_semantic_tokens_for(state, &path);
                }
            } else {
                for tab in state.open_tabs.iter_mut() {
                    if let OpenTab::File(editor) = tab {
                        editor.clear_semantic_tokens();
                    }
                }
            }
        }
        Message::ToggleFormatOnSave => {
            state.format_on_save = !state.format_on_save;
            persist_settings(state);
        }
        Message::ToggleReloadDmsPlugins => {
            state.reload_dms_plugins = !state.reload_dms_plugins;
            persist_settings(state);
        }
        Message::FileChecked(path, problems) => {
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.set_check_diagnostics(problems);
            }
        }
        Message::PluginReloaded(id, result) => match result {
            Ok(true) => push_flash(state, format!("RELOADED IN DMS // {id}")),
            Ok(false) => push_flash(state, format!("NOT LOADED IN DMS // {id}")),
            Err(err) => push_toast(state, ToastKind::Warning, format!("DMS didn't reload {id}: {err}")),
        },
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
            if !extend
                && let Some(menu) = state.code_actions.as_mut()
                && let Some(actions) = menu.actions.as_ref()
            {
                match dir {
                    Direction::Up => {
                        menu.selected = menu.selected.saturating_sub(1);
                        return iced::Task::none();
                    }
                    Direction::Down => {
                        menu.selected = (menu.selected + 1).min(actions.len().saturating_sub(1));
                        return iced::Task::none();
                    }
                    _ => state.code_actions = None,
                }
            }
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
        Message::PaneFocused(pane) => state.active_pane = pane,
        Message::EditorClick { line, col, extend, pane } => {
            state.code_actions = None;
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
        Message::LeaderKey(key) => {
            if state.leader.is_none()
                && let Some(task) = tree_type_to_filter(state, &key)
            {
                return task;
            }
            return leader_key(state, key);
        }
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
            state.active_pane = pane;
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
                editor.scroll_anim = None;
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
        Message::Lsp(key, event) => match handle_lsp_lifecycle(state, &key, event) {
            Ok(task) => return task,
            Err(event) => match event {
                LspEvent::Diagnostics { uri, diagnostics } => {
                    if let Some(path) = uri.to_file_path().ok()
                        && let Some(editor) = find_editor_mut(state, &path)
                    {
                        editor.set_server_diagnostics(key.1, diagnostics);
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
                        let anchor = editor.completion_requested;
                        if anchor.line == line as usize {
                            let line_text = editor.document.line_text(anchor.line);
                            let anchor_utf16 = char_col_to_utf16_col(&line_text, anchor.col);
                            if anchor_utf16 == character {
                                // `add_completions` re-filters against whatever's
                                // been typed since (`editor.cursor`, live) rather
                                // than showing the raw response — the user may
                                // have kept typing past the trigger while this
                                // was in flight.
                                editor.add_completions(key.1, items);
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
                LspEvent::Definition { uri, line, character, locations }
                    if uri.to_file_path().ok().is_some_and(|path| {
                        state.peek_definition_request.as_ref() == Some(&(path, line, character))
                    }) =>
                {
                    state.peek_definition_request = None;
                    let anchor = uri.to_file_path().ok();
                    let target = locations.first().and_then(|loc| location_entry(state, loc));
                    return match (anchor, target) {
                        (Some(anchor), Some(target)) => open_peek(state, anchor, line as usize, target),
                        _ => {
                            push_toast(state, ToastKind::Warning, "No definition found");
                            iced::Task::none()
                        }
                    };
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
                LspEvent::CodeActions { uri, line, character, actions } => {
                    let Ok(path) = uri.to_file_path() else {
                        return iced::Task::none();
                    };
                    if let Some(menu) = state.code_actions.as_ref()
                        && menu.path == path
                        && (menu.line, menu.character) == (line, character)
                        && menu.waiting > 0
                    {
                        add_code_actions(state, key.1, actions);
                    }
                }
                LspEvent::SemanticTokens { uri, tokens } => {
                    if state.semantic_highlighting
                        && let Ok(path) = uri.to_file_path()
                        && let Some(editor) = find_editor_mut(state, &path)
                        && editor.semantic_request == Some(editor.edit_seq())
                    {
                        editor.set_semantic_tokens(&tokens);
                    }
                }
                LspEvent::ApplyEdit { label, edits } => apply_workspace_edit(state, &label, edits),
                LspEvent::Formatted { uri, edits } => {
                    if let Ok(path) = uri.to_file_path() {
                        apply_formatting(state, &path, edits);
                    }
                }
                LspEvent::WorkspaceSymbols { query, symbols } => {
                    // Drops a response for a query the user has since typed past
                    // — same staleness guard `SearchCompleted` uses for the
                    // sidebar's own search-as-you-type.
                    if query == state.workspace_symbol_query {
                        state.workspace_symbol_results = symbols;
                    }
                }
                // Lifecycle events were all handled by `handle_lsp_lifecycle`.
                LspEvent::Ready(_) | LspEvent::Progress { .. } | LspEvent::NeedsInstall | LspEvent::Unavailable(_) | LspEvent::Exited(_) => {}
            },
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
            let is_rules = |path: &Path| path.file_name().is_some_and(|name| name == ".editorconfig");
            if events.iter().any(|e| match e {
                WatchEvent::Changed(p) | WatchEvent::Created(p) | WatchEvent::Removed(p) => is_rules(p),
            }) {
                refresh_editor_configs(state);
            }
            if events.iter().any(|e| match e {
                WatchEvent::Changed(p) | WatchEvent::Created(p) | WatchEvent::Removed(p) => devscribe_core::web_project::is_project_file(p),
            }) {
                refresh_project_tools(state);
            }
            for event in &events {
                if let WatchEvent::Changed(path) | WatchEvent::Created(path) = event {
                    reload_editor_from_disk(state, path);
                }
            }
            if !events.is_empty() {
                invalidate_search(state);
            }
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
            state.search.refreshing = false;
            state.search.error = None;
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
        Message::SearchCompleted(outcome) => search_completed(state, outcome),
        Message::Search(message) => return update_search(state, message),
        Message::SearchResultSelected { path, line, col } => {
            return jump_to_location(state, path, CursorPos { line, col });
        }
        Message::TogglePalette => {
            state.palette_open = !state.palette_open;
            if state.palette_open {
                state.palette_query.clear();
                state.palette_selected = 0;
                if state.app_mode == AppMode::Code && !state.welcome_open {
                    state.tasks.detected = devscribe_core::tasks::detect(&state.root);
                }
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
            if let Some(rest) = state.palette_query.strip_prefix('#').map(|rest| rest.trim().to_string())
                && !rest.is_empty() && rest != state.workspace_symbol_query && active_lsp_ready(state) {
                    state.workspace_symbol_query = rest.clone();
                    if let Some(sender) = active_lsp_sender(state) {
                        let _ = sender.try_send(LspCommand::WorkspaceSymbol { query: rest });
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
            if !state.settings_open {
                return open_settings(state);
            }
            state.settings_open = false;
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
        Message::SetSettingsCategory(category) => {
            state.settings_category = category;
            state.settings_query.clear();
            return scroll_settings_to_top();
        }
        Message::SettingsQueryChanged(query) => {
            state.settings_query = query;
            state.shortcut_editor.recording = None;
            return scroll_settings_to_top();
        }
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
        Message::SetTabLimit(limit) => {
            state.tab_limit = limit;
            enforce_tab_limit(state);
            persist_settings(state);
        }
        Message::AutosaveTick => save_all_dirty_files(state),
        Message::ToggleLspEnabled => {
            state.lsp_enabled = !state.lsp_enabled;
            persist_settings(state);
            // Turning on needs nothing here: `touch_active_lsp` (after every
            // update) adds the active file's server to the pool, and its
            // subscription starts it.
            if !state.lsp_enabled {
                // Dropping the subscriptions tears down every running worker
                // (`kill_on_drop` kills the server processes); clear every
                // open editor's diagnostics so nothing lingers from before
                // the servers went away.
                stop_all_lsp_servers(state);
                for tab in &mut state.open_tabs {
                    if let OpenTab::File(editor) = tab {
                        editor.clear_server_diagnostics();
                    }
                }
            }
        }
        Message::ToggleRustAnalyzerLowMemory => {
            state.rust_analyzer_low_memory = !state.rust_analyzer_low_memory;
            persist_settings(state);
            // The flag is part of the LSP subscription key for Rust only, so
            // iced tears down every running rust-analyzer and spawns new ones
            // with the new options. Forget their connections so nothing is
            // sent to the dying workers in between.
            if state.lsp_enabled {
                restart_lsp_servers_for(state, LspLanguage::Rust);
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
            // The blink subscription stops while unfocused (see
            // `subscription`); park the caret visible rather than leaving
            // it frozen in whichever phase the last tick left it.
            state.window_focused = false;
            state.caret_visible = true;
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
            // Quickshell or DMS may have been started meanwhile.
            refresh_server_folders(state);
            state.window_focused = true;
            check_open_files_on_disk(state);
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
                if state.app_mode == AppMode::Markdown {
                    // Only if `request_close_window` didn't get to it.
                    if !state.closing {
                        save_all_dirty_files(state);
                    }
                    persist_session(state);
                    crate::md_instance::cleanup();
                }
                stop_tasks(state);
                shut_down_recovery(state);
                return iced::exit();
            }
        }
        Message::WindowCloseRequested(id) => {
            // Other windows close by themselves; their files stay open here.
            if state.main_window_id == Some(id) {
                return request_close_window(state);
            }
        }
        Message::ClosePromptSave => {
            if let Some(prompt) = state.close_prompt.take() {
                return save_then_close(state, prompt.action);
            }
        }
        Message::ClosePromptDiscard => return close_without_saving(state),
        Message::SafetyPromptDismiss => {
            dismiss_safety_prompt(state);
        }
        Message::DiskConflictOpen(path) => open_disk_conflict(state, &path),
        Message::DiskConflictReload => resolve_conflict_reload(state),
        Message::DiskConflictOverwrite => resolve_conflict_overwrite(state),
        Message::DiskConflictCompare => compare_conflict(state),
        Message::RecoveryTick => back_up_unsaved(state),
        Message::RecoveryRestore => restore_backups(state),
        Message::RecoveryDiscard => discard_backups(state),
        Message::DeletePathForGood(path) => delete_path_for_good(state, path),
        Message::OpenInNewWindow(path) => {
            state.ctx_menu = None;
            return open_in_new_window(state, path);
        }
        Message::MouseMoved(pos) => {
            state.mouse_pos = pos;
            tree_drag_moved(state);
        }
        Message::OpenShortcutsHelp => {
            state.settings_category = SettingsCategory::Shortcuts;
            return open_settings(state);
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
            state.toasts.retain(|t| {
                let lifetime = if t.action.is_some() { ACTION_TOAST_LIFETIME } else { TOAST_LIFETIME };
                t.created_at.elapsed() < lifetime
            });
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
            state.tree_focused = true;
            if let Some(path) = &target {
                state.tree_cursor = Some(path.clone());
            }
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
            return close_other_tabs(state);
        }
        Message::RevealActiveInTree => {
            state.overflow_open = false;
            if let Some(path) = active_file_path(state) {
                state.tree_cursor = Some(path.clone());
                return reveal_in_tree(state, &path);
            }
        }
        Message::TreePress(path) => return tree_press(state, path),
        Message::TreeHover(path) => state.tree_hover = Some(path),
        Message::TreeHoverEnd(path) => {
            if state.tree_hover.as_ref() == Some(&path) {
                state.tree_hover = None;
            }
        }
        Message::TreeAreaHover(hovered) => {
            state.tree_area_hovered = hovered;
            if !hovered {
                state.tree_hover = None;
            }
        }
        Message::TreeDragFinish => tree_drag_finish(state),
        Message::TreePointerDown => {
            if state.sidebar_collapsed || state.mouse_pos.x > state.sidebar_width {
                state.tree_focused = false;
                state.tree_pending_delete = None;
            }
        }
        Message::TreeUndoMove { from, to } => undo_move(state, from, to),
        Message::TreeScrolled(offset, height) => {
            state.tree_scroll_offset = offset;
            state.tree_viewport_h = Some(height);
        }
        Message::NavKey(key) => {
            if state.palette_open || state.quick_open_open {
                match key {
                    NavKey::Up => return update_impl(state, Message::PaletteMove(-1)),
                    NavKey::Down => return update_impl(state, Message::PaletteMove(1)),
                    _ => {}
                }
            } else if state.tree_focused && state.app_mode == AppMode::Code && !state.welcome_open && state.draft.is_none() {
                return tree_nav(state, key);
            }
        }
        Message::TreeFilterToggle => {
            if state.tree_filter.take().is_none() {
                state.tree_filter = Some(String::new());
                state.tree_focused = true;
                return focus_filter_input();
            }
        }
        Message::TreeFilterChanged(text) => state.tree_filter = Some(text),
        Message::TreeFilterSubmit => return tree_filter_submit(state),
        Message::TreeFilterClear => state.tree_filter = None,
        Message::TreeConfirmDelete(path) => {
            state.tree_pending_delete = None;
            delete_path(state, path);
        }
        Message::TreeCancelDelete => state.tree_pending_delete = None,
        Message::TreeClipboard(op, target) => return tree_clipboard_op(state, op, target),
        Message::TreeDuplicate(path) => return duplicate(state, path),
        Message::CopyRelativePath(path) => {
            state.ctx_menu = None;
            let rel = path.strip_prefix(&state.root).unwrap_or(&path).display().to_string();
            push_flash(state, format!("RELATIVE PATH COPIED // {rel}"));
            return iced::clipboard::write(rel);
        }
        Message::OpenTerminalAt(path) => {
            state.ctx_menu = None;
            let dir = target_dir(state, Some(&path));
            if !sidebar::launch_terminal_in_dir(&dir) {
                push_toast(state, ToastKind::Warning, "Couldn't open a terminal \u{2014} no terminal emulator found.");
            }
        }
        Message::RevealInFileManager(path) => {
            state.ctx_menu = None;
            let dir = target_dir(state, Some(&path));
            return sidebar::open_externally(state, dir, "Couldn't open the file manager.");
        }
        Message::ToggleCompactFolders => {
            state.compact_folders = !state.compact_folders;
            persist_settings(state);
        }
        Message::ToggleAutoReveal => {
            state.auto_reveal_in_tree = !state.auto_reveal_in_tree;
            persist_settings(state);
        }
        Message::RailOpen(target) => return rail_open(state, target),
        Message::ToggleBranchMenu => {
            state.projects_open = false;
            if state.branch_menu.take().is_none() && state.repo.is_some() {
                return iced::Task::perform(devscribe_core::git_cli::list_branches(state.root.clone()), Message::BranchesLoaded);
            }
        }
        Message::CloseBranchMenu => state.branch_menu = None,
        Message::BranchesLoaded(Ok(branches)) => state.branch_menu = Some(branches),
        Message::BranchesLoaded(Err(err)) => push_toast(state, ToastKind::Error, format!("Couldn't list branches: {err}")),
        Message::SwitchBranch(branch) => {
            let root = state.root.clone();
            return git_task(state, "switching\u{2026}", devscribe_core::git_cli::switch_branch(root, branch));
        }
        Message::GitPull => {
            let root = state.root.clone();
            return git_task(state, "pulling\u{2026}", devscribe_core::git_cli::pull(root));
        }
        Message::GitPush => {
            let root = state.root.clone();
            return git_task(state, "pushing\u{2026}", devscribe_core::git_cli::push(root));
        }
        Message::Commit(message) => return update_commit(state, message),
        Message::GitOpDone(result) => {
            state.git_busy = None;
            match result {
                Ok(message) => push_toast(state, ToastKind::Success, message),
                Err(err) => push_toast(state, ToastKind::Error, err),
            }
            refresh_git(state);
        }
        Message::ToastAction(id) => {
            if let Some(index) = state.toasts.iter().position(|t| t.id == id) {
                let toast = state.toasts.remove(index);
                if let Some(action) = toast.action {
                    return iced::Task::done(*action.message);
                }
            }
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
        Message::OpenProjectFolder => return sidebar::open_externally(state, state.root.clone(), "Couldn't open the project folder."),
        Message::OpenLog => return open_log(state),
        Message::CheckForUpdates => return check_for_updates_now(state),
        Message::UpdateChecked { manual, result } => finish_update_check(state, manual, result),
        Message::ToggleCheckForUpdates => {
            state.check_for_updates = !state.check_for_updates;
            persist_settings(state);
        }
        Message::OpenReleasePage => open_release_page(state),
        Message::CopyDiagnostics => return copy_diagnostics(state),
        Message::OpenAppFile(path) => return open_app_file(state, path),
        Message::ExternalOpenFailed(text) => push_toast(state, ToastKind::Warning, text),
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
        Message::NewFromTemplate(template) => {
            if state.loading_project.is_some() {
                return iced::Task::none();
            }
            return iced::Task::perform(pick_folder(), move |path| Message::TemplateFolderPicked(template, path));
        }
        Message::TemplateFolderPicked(template, path) => {
            let Some(path) = path else {
                return iced::Task::none();
            };
            match template.create(&path) {
                Ok(()) => return update_impl(state, Message::FolderDialogResult(Some(path), true)),
                Err(err) => push_toast(state, ToastKind::Error, format!("Nothing was created: {err}")),
            }
        }
        Message::CreateQmllsIni(config) => create_qmlls_ini(state, &config),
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
                return request_close(state, CloseAction::OpenProject(pending));
            }
        }
        Message::CancelPendingProjectOpen => state.pending_project_open = None,
        Message::CloseProject => return request_close(state, CloseAction::Project),
        Message::ProjectLoaded(loaded) => {
            // Asks again about edits made while it was loading.
            return request_close(state, CloseAction::ShowLoadedProject(loaded));
        }
        Message::SaveAsResult(old_path, new_path) => {
            return finish_save_as(state, old_path, new_path);
        }
        Message::EscapePressed if state.leader.is_some() => state.leader = None,
        Message::EscapePressed if state.inline_edit.is_some() => state.inline_edit = None,
        Message::EscapePressed if state.ai_changes.confirm_undo.is_some() => state.ai_changes.confirm_undo = None,
        Message::EscapePressed if tree_escape(state) => {}
        Message::EscapePressed => {
            if state.code_actions.take().is_some() {
                return iced::Task::none();
            }
            if state.peek.is_some() {
                close_peek(state);
                return iced::Task::none();
            }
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
            } else if state.tab_ctx_menu.is_some() {
                state.tab_ctx_menu = None;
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
            } else if state.settings_open && !state.settings_query.is_empty() {
                state.settings_query.clear();
                return iced::widget::operation::focus(settings_query_id());
            } else if state.settings_open {
                state.settings_open = false;
            }
        }
        Message::ServerInstallComplete(language, result) => {
            // On success each of this language's workers gets a new restart
            // token, so its subscription key changes and iced respawns it to
            // find the installed binary.
            finish_lsp_install(state, language, &result);
            // One install has all of the web servers, and one file can ask for
            // several of them, so they say it once.
            let name = if language.is_web() { "Web language servers" } else { language.command() };
            let told = state.toasts.iter().any(|toast| toast.message.starts_with(name));
            match result {
                _ if told && language.is_web() => {}
                Ok(()) => push_toast(state, ToastKind::Success, format!("{name} installed")),
                Err(reason) => push_toast(state, ToastKind::Error, format!("{name} install failed: {reason}")),
            }
        }
        Message::LspIdleTick => prune_idle_lsp_servers(state),
        // No toast: the indicator flips to "starting…" and `Ready` toasts
        // once it's back.
        Message::RestartLanguageServer(key) => {
            restart_lsp_server(state, &key);
        }
        Message::HighlightsReady(result) => {
            let path = result.path.clone();
            if let Some(editor) = find_editor_mut(state, &path) {
                editor.apply_highlights(*result);
            }
        }
        Message::CompletionSelect => {
            if let Some(path) = active_file_path(state) {
                let selected = find_editor(state, &path).and_then(|editor| {
                    let items = editor.completions.as_ref()?;
                    let sel = editor.completion_selected.min(items.len().saturating_sub(1));
                    let item = items.get(sel)?.clone();
                    Some(item)
                });
                if let Some(item) = selected {
                    let tab_size = state.tab_size;
                    if let Some(editor) = find_editor_mut(state, &path) {
                        editor.accept_completion(&item, tab_size);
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
                && lsp_ready_for(state, &path)
                && let Some(pos) = find_editor(state, &path).and_then(|e| e.due_hover_request())
                && let Some(uri) = lsp_uri(&path)
            {
                let line_text = find_editor(state, &path)
                    .map(|e| e.document.line_text(pos.line))
                    .unwrap_or_default();
                let utf16_char = char_col_to_utf16_col(&line_text, pos.col);
                if let Some(sender) = lsp_sender_for(state, &path) {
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
                    let _ = sender.try_send(LspCommand::GotoDefinition { uri: uri.clone(), line: pos.line as u32, character: utf16_char });
                }
                // Tailwind's has the CSS a class stands for.
                let tailwind = lsp_keys_with_open(state, &path).into_iter().find(|(_, lang)| *lang == LspLanguage::Tailwind);
                if let Some(sender) = tailwind.and_then(|key| lsp_sender(state, &key)) {
                    let _ = sender.try_send(LspCommand::Hover { uri, line: pos.line as u32, character: utf16_char });
                }
                if let Some(editor) = find_editor_mut(state, &path) {
                    editor.mark_hover_requested(pos);
                    editor.mark_peek_requested(pos);
                }
            }
        }
        Message::PeekDefinition { line, col } => {
            state.editor_ctx_menu = None;
            if let Some(path) = active_file_path(state)
                && lsp_ready_for(state, &path)
                && let Some(uri) = lsp_uri(&path)
            {
                let line_text = find_editor(state, &path).map(|e| e.document.line_text(line)).unwrap_or_default();
                let character = char_col_to_utf16_col(&line_text, col);
                if let Some(editor) = find_editor_mut(state, &path) {
                    editor.clear_peek();
                }
                state.peek_definition_request = Some((path.clone(), line as u32, character));
                if let Some(sender) = lsp_sender_for(state, &path) {
                    let _ = sender.try_send(LspCommand::GotoDefinition { uri, line: line as u32, character });
                }
            }
        }
        Message::ClosePeek => close_peek(state),
        Message::OpenPeekedDefinition => return open_peeked_definition(state),
        Message::GoToDefinition { line, col } => {
            if let Some(path) = active_file_path(state)
                && lsp_ready_for(state, &path)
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
                if let Some(sender) = lsp_sender_for(state, &path) {
                    let _ = sender.try_send(LspCommand::GotoDefinition { uri, line: line as u32, character });
                }
            }
        }
        Message::FindReferences { line, col } => {
            // Always asked from the primary pane (Ctrl+click there, or its
            // caret), so a single result opens there too.
            state.active_pane = Pane::Primary;
            if let Some(path) = active_file_path(state)
                && lsp_ready_for(state, &path)
                && let Some(uri) = lsp_uri(&path)
            {
                let line_text = find_editor(state, &path).map(|e| e.document.line_text(line)).unwrap_or_default();
                let character = char_col_to_utf16_col(&line_text, col);
                if let Some(sender) = lsp_sender_for(state, &path) {
                    let _ = sender.try_send(LspCommand::References { uri, line: line as u32, character });
                }
            }
        }
        Message::Dock(message) => return update_dock(state, message),
        Message::AiChanges(message) => return update_ai_changes(state, message),
        Message::InlineEdit(message) => return update_inline_edit(state, message),
        Message::Shortcut(message) => update_shortcuts(state, message),
        Message::Task(message) => return update_tasks(state, message),
        Message::History(message) => return update_history(state, message),
        Message::ResolveConflict { line, resolution, pane } => resolve_conflict_at(state, pane, line, resolution),
        Message::NextConflict => return next_conflict(state),
        Message::RunTest { line, pane } => return run_test(state, pane, line),
        Message::ToggleReferencesPanel => {
            state.references_open = !state.references_open;
        }
        Message::ReferencesPanelResizeStarted => state.references_panel_resizing = true,
        Message::ReferencesPanelResizeDragged(y) => {
            if state.references_panel_resizing {
                let bottom = state.window_height - state.density.status_bar_h() - dock_space(state);
                state.references_panel_height = (bottom - y).clamp(DOCK_PANEL_MIN_HEIGHT, DOCK_PANEL_MAX_HEIGHT);
            }
        }
        Message::ReferencesPanelResizeEnded => {
            state.references_panel_resizing = false;
            persist_settings(state);
        }
        Message::JumpToLocation(path, pos) => return jump_to_location(state, path, pos),
        Message::OpenEditorContext { line, col, x, y } => {
            // Only the primary pane has this menu.
            state.active_pane = Pane::Primary;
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
                && lsp_ready_for(state, &path)
                && let Some(uri) = lsp_uri(&path)
            {
                let line_text = find_editor(state, &path).map(|e| e.document.line_text(prompt.line)).unwrap_or_default();
                let character = char_col_to_utf16_col(&line_text, prompt.col);
                if let Some(sender) = lsp_sender_for(state, &path) {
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
        action: None,
    });
}

fn push_toast_with_action(state: &mut State, kind: ToastKind, message: impl Into<String>, label: &str, action: Message) {
    push_toast(state, kind, message);
    if let Some(toast) = state.toasts.last_mut() {
        toast.action = Some(ToastAction { label: label.to_string(), message: Box::new(action) });
    }
}

fn push_flash(state: &mut State, text: impl Into<String>) {
    state.flash = Some(Flash {
        text: text.into(),
        created_at: Instant::now(),
    });
}

#[cfg(test)]
#[path = "../tests/state.rs"]
mod tests;
