//! Editor-buffer state: open tabs, `EditorState` (cursor/selection/undo/find-replace/
//! LSP wiring), and everything that opens/closes/saves a file tab. Split out of the
//! former monolithic `state.rs` — see `super` for `State`/`Message`/`update()`, which
//! this module's functions are called from but never define themselves.

use super::*;

mod buffer;
mod editing;
mod navigation;
mod popups;
mod text_utils;
mod layout;
mod disk;
mod file_rules;
mod files;
mod markdown;
mod tabs;
mod find_scroll;
mod panes;
mod open;
mod line_markers;
mod lsp_glue;
mod folding;
mod md_format;
mod md_live;

pub use text_utils::*;
pub use layout::*;
pub use file_rules::*;
pub use files::*;
pub use markdown::*;
pub use tabs::*;
pub use find_scroll::*;
pub use panes::*;
pub use open::*;
pub use line_markers::*;
pub use lsp_glue::*;
pub use md_format::MdFormat;
pub use md_live::{LineShape, MdLive, MdRole, MdStyle, ROW_UNITS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CursorPos {
    pub line: usize,
    pub col: usize,
}

impl From<(usize, usize)> for CursorPos {
    fn from((line, col): (usize, usize)) -> Self {
        Self { line, col }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    /// `Ctrl`/`Cmd`+`Left` — the start of the previous identifier/punctuation
    /// run, skipping any whitespace first. See `EditorState::word_left`.
    WordLeft,
    /// `Ctrl`/`Cmd`+`Right` — the end of the next identifier/punctuation run,
    /// plus any whitespace immediately after it. See `EditorState::word_right`.
    WordRight,
}

/// A diagnostic from the language server, converted into char-based
/// positions (`lsp_types` uses UTF-16 code units) so the editor canvas can
/// place it without re-doing that conversion every frame.
#[derive(Debug, Clone)]
pub struct EditorDiagnostic {
    pub start: CursorPos,
    pub end: CursorPos,
    pub severity: lsp::DiagnosticSeverity,
    pub message: String,
}

/// An inline type hint (roadmap item 13) from the language server, converted
/// into a char-based position the same way `EditorDiagnostic` is. `text` is
/// already fully formatted (padding folded in — see
/// `lsp::inlay_hint_to_entry`) and ready to draw verbatim right after
/// `(line, col)`.
#[derive(Debug, Clone)]
pub struct EditorInlayHint {
    pub line: usize,
    pub col: usize,
    pub text: String,
}

/// A handful of lines from a definition/reference's target file, resolved
/// silently off the same dwell that shows the hover tooltip (roadmap item
/// 12, "quick file peek") — rendered by `hover_popup.rs` under the hover
/// text so the target can be checked without leaving the current tab.
/// `lines[i]` is file line `start_line + i`; `target_line` is which of
/// those is the actual definition/reference to highlight.
#[derive(Debug, Clone)]
pub struct PeekPreview {
    pub path: PathBuf,
    pub start_line: usize,
    pub target_line: usize,
    pub lines: Vec<String>,
}

/// One clickable row in the Locations dock panel (`references_panel.rs`) —
/// "Go to Definition" (when the server names more than one candidate, e.g.
/// several trait impls) and "Find All References" both land here rather
/// than each needing their own panel. Char-based (`col`, not a UTF-16
/// offset) and carrying its own `preview` line, same reasoning as
/// `EditorDiagnostic`: computed once up front so the view doesn't
/// re-convert or re-read the target file on every frame.
#[derive(Debug, Clone)]
pub struct LocationEntry {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    /// The target line's own text, trimmed and length-capped — what the
    /// panel row shows next to the `file:line` label.
    pub preview: String,
}

/// Status of the language server for the currently supported language
/// (Rust, via `rust-analyzer`). Surfaced in the status bar and the
/// settings panel's Toolchains category.
#[derive(Debug, Clone, Default)]
pub enum LspStatus {
    #[default]
    Starting,
    /// Auto-install is running in the background (`start_server_install`).
    Installing,
    Ready,
    Unavailable(String),
    /// Was `Ready`, then the server's connection ended on its own
    /// (`LspEvent::Exited`) — a crash, an OOM kill. Kept apart from
    /// `Unavailable` (never came up) since the fix differs: a restart
    /// (`Message::RestartLanguageServer`) usually brings it back.
    Crashed(String),
    /// Turned off via the settings panel's "Enable language servers" toggle —
    /// distinct from `Unavailable` (a failed spawn/handshake) so the status
    /// bar doesn't imply something went wrong when the user asked for this.
    Disabled,
    /// The active file's type has no language server, or no file is open.
    NotNeeded,
}

/// One in-flight `$/progress` operation — see `State::lsp_progress`'s own
/// doc comment.
#[derive(Debug, Clone)]
pub struct LspProgressEntry {
    pub title: String,
    pub message: Option<String>,
    pub percentage: Option<u32>,
}

impl LspStatus {
    /// (status-dot color, label) — the single source of truth both
    /// `status_bar.rs` and `settings_panel.rs`'s Toolchains/About content
    /// render from, so the two never drift apart.
    pub fn describe(&self, server_name: &str, p: devscribe_core::theme::Palette) -> (devscribe_core::theme::Rgba, String) {
        match self {
            LspStatus::Starting => (p.text_muted, format!("{server_name} starting\u{2026}")),
            LspStatus::Installing => (p.text_muted, format!("installing {server_name}\u{2026}")),
            LspStatus::Ready => (p.status_success, format!("{server_name} ready")),
            LspStatus::Unavailable(reason) => (p.status_warning, format!("{server_name} unavailable ({reason})")),
            LspStatus::Crashed(_) => (p.status_danger, format!("{server_name} crashed")),
            LspStatus::Disabled => (p.text_muted, format!("{server_name} disabled")),
            LspStatus::NotNeeded => (p.text_muted, "no language server".to_string()),
        }
    }
}

/// Mirrors `LspStatus`'s own shape for `copilot_completion_worker` — no
/// `Installing` variant, since inline completions have no auto-install path
/// (the binary just has to already be on PATH).
#[derive(Debug, Clone, Default)]
pub enum CopilotCompletionStatus {
    #[default]
    Starting,
    Ready,
    Unavailable(String),
    /// Turned off via the settings panel's toggle — see `LspStatus::Disabled`'s
    /// own doc comment for why this is distinct from `Unavailable`.
    Disabled,
}

impl CopilotCompletionStatus {
    /// (status-dot color, label) — see `LspStatus::describe`.
    pub fn describe(&self, p: devscribe_core::theme::Palette) -> (devscribe_core::theme::Rgba, String) {
        match self {
            CopilotCompletionStatus::Starting => (p.text_muted, "starting\u{2026}".to_string()),
            CopilotCompletionStatus::Ready => (p.status_success, "ready".to_string()),
            CopilotCompletionStatus::Unavailable(reason) => (p.status_warning, format!("unavailable ({reason})")),
            CopilotCompletionStatus::Disabled => (p.text_muted, "disabled".to_string()),
        }
    }
}

/// One GitHub Copilot inline ("ghost text") suggestion, shown after the
/// cursor at `at`. Unlike the LSP dot-completion popup's
/// `completions`/`completions_all` pair, this deliberately does *not* try to
/// locally re-narrow itself as the user keeps typing a matching prefix —
/// every qualifying edit or cursor move instead just invalidates it (see
/// `mark_edited`) and a fresh suggestion is requested once typing settles
/// (`maybe_trigger_ghost_completion`, called from the existing
/// `EditSettleTick` debounce). `at` is checked again at every read site
/// (rendering, Tab-to-accept) rather than trusted, the same defensive
/// pattern `LspEvent::Completions` already uses against `completion_anchor`
/// — belt and suspenders against a suggestion for a position the cursor has
/// since left.
#[derive(Debug, Clone)]
pub struct GhostCompletion {
    pub at: CursorPos,
    /// The literal text to insert at `at` if accepted — never assumed to
    /// share a prefix with anything already on screen.
    pub insert_text: String,
    /// The raw `InlineCompletionItem` `copilot_completion` returned, kept
    /// verbatim so accepting it can hand the *exact same* value back via
    /// `CopilotCompletionCommand::Accepted` — the server's own acceptance
    /// telemetry replays whatever `command` came attached to that specific
    /// item, not a value reconstructed from just `insert_text`.
    pub item: serde_json::Value,
}

/// `textDocument/signatureHelp`'s response, kept as-is (the server already
/// computes `active_signature`/`active_parameter` for the position it was
/// asked about) — shown as a small popup above the cursor while typing a
/// call's argument list. `anchor` is where the request was made for, the
/// same staleness guard `completion_anchor` gives `LspEvent::Completions`.
#[derive(Debug, Clone)]
pub struct SignatureHelpState {
    pub signatures: Vec<lsp::SignatureInformation>,
    pub active_signature: usize,
    pub active_parameter: Option<usize>,
    pub anchor: CursorPos,
}

/// `(sort_text, label)` tuple used to order completion items that tie on
/// fuzzy-match relevance — `sort_text` when the server bothered to set one
/// (most rank by kind there: locals before globals, etc.), the label
/// otherwise, with the label always appended second so items sharing one
/// `sort_text` still land in a stable, readable order.
fn completion_sort_key(item: &CompletionItem) -> (&str, &str) {
    (item.sort_text.as_deref().unwrap_or(item.label.as_str()), item.label.as_str())
}

/// `State::diff_view_mode` — how `diff_view.rs` lays out a changed file's
/// lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffViewMode {
    /// Old and new lines interleaved in one column, git-diff style.
    #[default]
    Unified,
    /// Old on the left, new on the right, aligned row-for-row so a single
    /// shared `scrollable` keeps both sides in sync automatically — see
    /// `diff_view::side_by_side_rows`.
    SideBySide,
}

/// The diff panel's state for the current file, distinguishing the reasons
/// a diff can be empty (worth showing differently) from an actual diff.
#[derive(Debug, Clone, Default)]
pub enum DiffStatus {
    #[default]
    NoRepo,
    /// Tracked, but has no `HEAD` version yet (a new/untracked file).
    Untracked,
    UpToDate,
    Changed(Vec<DiffLine>),
}

/// `State::editor_ctx_menu` — where a right-click landed, both in document
/// terms (`line`/`col`, what the menu's actions actually act on) and screen
/// terms (`x`/`y`, where to draw it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorContextMenu {
    pub line: usize,
    pub col: usize,
    pub x: f32,
    pub y: f32,
}

/// `State::code_actions` — the quick-fix menu (`Ctrl+.`). It exists from
/// the moment the request goes out, but only shows once `actions` arrives,
/// and a reply is only accepted for the same file and position
/// (`line`/`character`, the request's own UTF-16 position).
#[derive(Debug, Clone)]
pub struct CodeActionMenu {
    pub path: PathBuf,
    pub line: u32,
    pub character: u32,
    /// The caret position, as char columns, to anchor the popup at.
    pub at: CursorPos,
    /// With the server each came from, which is the one that can run it.
    pub actions: Option<Vec<(lsp::LspLanguage, lsp::CodeActionOrCommand)>>,
    /// How many servers haven't answered yet.
    pub waiting: usize,
    pub selected: usize,
}

/// `State::rename_prompt` — "Rename Symbol"'s floating input. `line`/`col`
/// are the position the eventual `LspCommand::Rename` request targets (the
/// same ones `EditorContextMenu` had when "Rename Symbol" was clicked);
/// `query` is the text box's live content, seeded from `EditorState::word_at`.
#[derive(Debug, Clone, PartialEq)]
pub struct RenamePrompt {
    pub line: usize,
    pub col: usize,
    pub query: String,
}

/// One match of an in-file "find" query, as an absolute char range — the
/// same coordinate space `EditorState::selection()` and `editor_canvas.rs`
/// already use, so it can be highlighted the same way selection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindMatch {
    pub start: usize,
    pub end: usize,
}

/// The current file's in-buffer "find" widget (Ctrl+F) — independent per
/// tab, so switching tabs doesn't lose or bleed one file's find state into
/// another's. Distinct from the project-wide search tab (Ctrl+Shift+F),
/// which searches every file rather than the current buffer.
#[derive(Debug, Clone, Default)]
pub struct FindState {
    pub query: String,
    pub matches: Vec<FindMatch>,
    pub current: usize,
    /// The in-file "replace" row's text — kept even while the row is
    /// collapsed (`replace_open == false`) so re-expanding it doesn't lose
    /// what was typed.
    pub replace_query: String,
    /// Whether the replace row (`find_bar.rs`) is expanded below the find
    /// row. Toggled by the chevron button or Ctrl/Cmd+H.
    pub replace_open: bool,
    /// Set while "Replace All" is asking the user to confirm how many
    /// matches it's about to touch — `find_bar.rs` swaps the replace row's
    /// buttons for a "Replace N matches? Yes/No" prompt instead of firing
    /// the replacement immediately, since it's not undoable per-match the
    /// way a single "Replace" is easy to eyeball first.
    pub confirm_replace_all: bool,
    /// Whether the "?" quick-help popover (find_bar.rs) is open.
    pub help_open: bool,
    /// Set by the most recent `find_step` exactly when it wrapped around
    /// the start/end of `matches` — lets `find_bar.rs` show a "(wrapped)"
    /// hint next to the "N of M" counter so hitting the boundary doesn't
    /// read as the search being stuck.
    pub just_wrapped: bool,
}

#[derive(Debug, Clone)]
struct ActiveSnippet {
    stops: Vec<(usize, usize)>,
    /// Index into `stops` that the next `advance_snippet` call visits.
    next: usize,
}

/// An open file: its buffer plus interaction state (cursor, selection). Real
/// keyboard/mouse editing lives here; `editor_canvas.rs` only ever reads it
/// and turns raw input events into the `Message`s that call these methods.
pub struct EditorState {
    pub document: Document,
    pub path: PathBuf,
    pub cursor: CursorPos,
    pub selection_anchor: Option<CursorPos>,
    /// Additional simultaneous cursor+selection pairs for multi-cursor
    /// editing (`Ctrl+D` "select next occurrence", Alt-drag column select)
    /// — the primary `cursor`/`selection_anchor` above is always one of the
    /// active cursors too, this is just the rest. Empty outside multi-cursor
    /// mode, which is the overwhelmingly common case, so every ordinary
    /// single-cursor code path (`insert_text`, `backspace`, ...) stays on
    /// its original fast path, and multi-cursor editing reuses it verbatim
    /// per cursor via `for_each_cursor` rather than duplicating any of it.
    pub extra_cursors: Vec<(CursorPos, Option<CursorPos>)>,
    /// Set for the duration of `for_each_cursor`'s per-cursor loop so the
    /// ordinary single-cursor methods it calls (`insert_text_body`'s own
    /// `record_undo_boundary` call, etc.) don't each push their own undo
    /// step — the multi-cursor edit as a whole gets exactly one.
    suppress_undo_boundary: bool,
    /// Lines toggled via `Ctrl+Shift+M` (`toggle_bookmark`) — quick markers
    /// shown in the gutter and listed as "Bookmark: ..." command palette
    /// entries. Deliberately not persisted anywhere: gone the moment this
    /// tab closes, same as `pending_revert_line` and everything else here
    /// that isn't written to disk.
    pub bookmarks: std::collections::BTreeSet<usize>,
    pub language: Option<syntax::Language>,
    /// What the canvas draws: `base_highlights` with `semantic` laid over
    /// it (`syntax::overlay_spans`), or just `base_highlights` when there
    /// are no semantic tokens.
    pub highlights: Rc<Vec<Span>>,
    /// Tree-sitter's own spans.
    pub base_highlights: Rc<Vec<Span>>,
    /// The language server's semantic tokens, as byte ranges in the
    /// buffer — see `SemanticOverlay`.
    pub semantic: Rc<SemanticOverlay>,
    /// `edit_seq` when the last semantic-token request went out; a reply
    /// is only used if nothing has been typed since.
    pub semantic_request: Option<u64>,
    /// Every bracket character's nesting depth, for rainbow bracket-pair
    /// colorization (roadmap item 15) — recomputed alongside `highlights`
    /// (see `rehighlight_with`), not on every `view()` like
    /// `bracket::matching_bracket_pair`'s single cursor-touching pair: this
    /// is a whole-document scan, too expensive to redo every frame.
    pub bracket_depths: Rc<Vec<BracketDepth>>,
    highlighter: syntax::Highlighter,
    /// The buffer's syntax tree (outline, breadcrumbs, sticky scroll). Kept
    /// in step with every edit (`Tree::edit` in `edit_insert`/`edit_remove`)
    /// and re-parsed incrementally by `parser` at settle; `None` after a
    /// wholesale buffer swap (undo/redo, line-ending conversion), which makes
    /// the next reparse a full one.
    tree: Option<outline::Tree>,
    /// Every range that can fold, `(first_line, last_line)` inclusive,
    /// sorted by first line — see `outline::fold_ranges`. Refreshed with
    /// each settled reparse, and slid along with edits in between.
    pub fold_ranges: Rc<Vec<(usize, usize)>>,
    /// The folded ranges, first line → last line.
    pub folded: Rc<BTreeMap<usize, usize>>,
    /// The lines `folded` hides, as sorted, disjoint, inclusive ranges —
    /// what the canvas lays out rows from.
    pub hidden: Rc<Vec<(usize, usize)>>,
    /// `None` for a language with no outline grammar. See `tree`.
    parser: Option<outline::IncrementalParser>,
    /// Bumped by every change to the buffer, never restored by undo (unlike
    /// `revision`), so a background highlight result can tell whether the
    /// text it was computed from is still the text on screen. See
    /// `HighlightJob`.
    edit_seq: u64,
    /// See `EditorState::md_live`.
    md_live_cache: md_live::MdLiveCache,
    /// A `textDocument/formatting` request in flight for this buffer — see
    /// `FormatRequest`.
    pub format_request: Option<FormatRequest>,
    /// A smooth mouse-wheel scroll in progress — see `ScrollAnimation`.
    pub scroll_anim: Option<ScrollAnimation>,
    pub diagnostics: Rc<Vec<EditorDiagnostic>>,
    /// `diagnostics` exactly as each server sent them: a code-action request
    /// passes the ones at the caret back, and servers key their quick fixes
    /// on fields (`code`, `data`) the converted list drops.
    pub lsp_diagnostics: std::collections::BTreeMap<lsp::LspLanguage, Vec<lsp::Diagnostic>>,
    /// What the file's own checker said (`file_check`).
    pub check_diagnostics: Vec<lsp::Diagnostic>,
    /// The file on disk hasn't been through its checker yet.
    pub needs_check: bool,
    /// Saved since `after_save_tasks` last looked.
    pub just_saved: bool,
    /// Roadmap item 13 — see `EditorInlayHint`. Empty until the server's
    /// first `textDocument/inlayHint` reply lands (`request_inlay_hints_for`),
    /// same "starts empty, filled asynchronously" lifecycle as `diagnostics`.
    pub inlay_hints: Rc<Vec<EditorInlayHint>>,
    pub json: Option<Result<serde_json::Value, String>>,
    pub json_collapsed: HashSet<String>,
    pub json_text_mode: bool,
    pub markdown: Option<iced::widget::markdown::Content>,
    /// Every table in `markdown`, in document order, re-parsed cell by cell
    /// — see `markdown_tables`. Lets the preview lay tables out at the
    /// pane's width with wrapping cells instead of iced's horizontally
    /// scrolling default.
    pub markdown_tables: Vec<MarkdownTable>,
    /// Every fenced code block in `markdown` whose language the editor's
    /// own tree-sitter highlighter knows, already split into colored lines
    /// — see `markdown_code_highlights`. The preview paints these with the
    /// active theme's `syntax_*` colors instead of iced's fixed dark
    /// Base16 Ocean scheme.
    pub markdown_code: MarkdownCodeHighlights,
    pub markdown_text_mode: bool,
    pub markdown_headings: Vec<MarkdownHeading>,
    pub markdown_toc_open: bool,
    /// The byte offset of every task-list marker (`[ ]`/`[x]`) in the
    /// source, in document order — what a click on the preview's Nth
    /// checkbox toggles (`notes_tools::toggle_task`).
    pub markdown_tasks: Vec<usize>,
    /// Opened in the Notes window: the preview reads `[[wikilinks]]` and
    /// `#tags` (see `notes_syntax_enabled`).
    pub notes_syntax: bool,
    /// Misspelled words, as diagnostics the canvas underlines in Notes mode
    /// instead of the (absent) language server's (`spell::refresh_spelling`).
    pub spelling: Rc<Vec<EditorDiagnostic>>,
    /// The `revision()` `spelling` was computed for.
    pub spell_revision: Option<u64>,
    pub diff: DiffStatus,
    pub gutter_marks: Rc<Vec<Option<GutterMark>>>,
    /// Same grouping as `gutter_marks`, kept as hunks rather than flattened
    /// per-line — what the diff view's "revert selected changes" selects
    /// and acts on. Empty when `diff` isn't `Changed`, recomputed alongside
    /// it.
    pub hunks: Rc<Vec<Hunk>>,
    /// Hunks currently checked in the diff view, keyed by `Hunk::range.start`
    /// (stable while `diff`/`hunks` don't change, which is the only time
    /// this is read). Cleared whenever `diff` is recomputed, since a hunk at
    /// that index may no longer be the same change once the buffer or `HEAD`
    /// has moved.
    pub diff_selected_hunks: HashSet<usize>,
    /// Whether the diff view's "Revert selected" has been clicked once and
    /// is waiting on its confirm/cancel step — same two-step shape as the
    /// sidebar's `State::pending_discard`.
    pub pending_hunk_revert: bool,
    pub pending_revert_line: Option<usize>,
    pub needs_reparse: bool,
    /// Scratch copy of the buffer that `reparse_now` refills from the rope
    /// on every settle, instead of allocating a fresh `String` each time.
    /// Empty until the first reparse; see `fill_reparse_text`.
    reparse_text: String,
    pub find: Option<FindState>,
    pub scroll_offset: f32,
    pub viewport_height: f32,
    pub scroll_offset_x: f32,
    pub viewport_width: f32,
    max_line_chars: usize,
    /// Active completion popup: `None` = closed, `Some(items)` = showing.
    /// This is the currently *displayed* (fuzzy-filtered, re-sorted) subset —
    /// see `completions_all` for the full LSP response it's filtered from.
    pub completions: Option<Vec<CompletionItem>>,
    /// The unfiltered response `completions` was last derived from —
    /// `refilter_completions` re-scores this on every keystroke rather than
    /// re-requesting the server, so typing past the trigger narrows the
    /// popup instead of just closing it. `None` exactly when `completions`
    /// is (see `close_completions`), except transiently when the current
    /// prefix matches nothing — that keeps `completions` closed while still
    /// letting a `Backspace` bring matches back without a fresh request.
    completions_all: Option<Vec<CompletionItem>>,
    /// What each server asked had to offer; `completions_all` is all of it.
    completion_sources: std::collections::BTreeMap<lsp::LspLanguage, Vec<CompletionItem>>,
    /// Where the cursor was when completions were last asked for.
    pub completion_requested: CursorPos,
    /// Keyboard-navigation index into `completions`.
    pub completion_selected: usize,
    /// When `completion_selected` last changed (or the list last opened) —
    /// the docs panel waits `COMPLETION_DOCS_DELAY` after it, so arrowing
    /// quickly through the list doesn't flash a panel per row.
    pub completion_selected_at: Instant,
    /// Where the text being completed starts, for an entry that doesn't say
    /// itself what it replaces.
    pub completion_anchor: CursorPos,
    /// The tag names being edited together — see `EditorState::linked_tag`.
    tag_link: Option<editing::TagLink>,
    pub ghost_completion: Option<GhostCompletion>,
    /// Active `textDocument/signatureHelp` popup, shown while typing a
    /// call's argument list — independent of `completions`/`ghost_completion`
    /// above; a signature-help popup and the dot-completion popup can be
    /// showing at once (e.g. `foo(bar.|` — inside a call *and* right after a
    /// dot), so this doesn't get cleared by the same triggers that toggle
    /// those, only by `close_completions`'s broader "typing context changed"
    /// triggers (clicks, cursor moves off the anchor line, etc).
    pub signature_help: Option<SignatureHelpState>,
    /// Cursor position the most recent signature-help request was sent for
    /// — same staleness guard `completion_anchor` gives completions.
    pub signature_help_anchor: CursorPos,
    /// `Tab`-to-next-placeholder state for a snippet completion still being
    /// filled in — see `begin_snippet`/`advance_snippet`. `None` once every
    /// stop has been visited, or the moment any non-typing action (a click,
    /// an arrow key, undo, ...) makes the recorded stop positions no longer
    /// trustworthy.
    active_snippet: Option<ActiveSnippet>,
    hover_pending: Option<(CursorPos, Instant)>,
    /// The position `hover_pending` was last turned into an actual request
    /// for — keeps the debounce tick from re-sending the same request every
    /// tick while a reply is still in flight, and lets `apply_hover_response`
    /// discard a reply for a position the mouse has since left.
    hover_requested_for: Option<CursorPos>,
    /// The resolved tooltip and the position it's for — rendered by
    /// `hover_popup.rs`. Distinct from `hover_pending`: this only changes
    /// once an actual response lands (or resolves to "nothing to show").
    pub hover: Option<(CursorPos, String)>,
    /// Position a `LspCommand::GotoDefinition` request was sent for on
    /// behalf of the hover-dwell "quick peek" (roadmap item 12) rather than
    /// an explicit F12/"Go to Definition" (`Message::GoToDefinition` clears
    /// this before sending its own request, so it wins any race) — lets
    /// `LspEvent::Definition`'s handler tell which of the two a given reply
    /// belongs to, since both ride the same request/event shape. Reset by
    /// `hover_move`/`clear_hover` the moment the mouse leaves, since a
    /// preview for a position no longer under the cursor shouldn't display
    /// — see `peek_request_tag` for the longer-lived counterpart that keeps
    /// the reply correctly identified as a peek even after that reset.
    peek_pending_for: Option<CursorPos>,
    /// Mirrors `peek_pending_for` at the moment a peek request is sent, but
    /// — unlike it — survives `hover_move`/`clear_hover` (only cleared when
    /// the reply is consumed, or `clear_peek` supersedes it with a real F12
    /// request). Opening a new file, clicking elsewhere, or otherwise moving
    /// the mouse away while a peek's `GotoDefinition` is still in flight used
    /// to clear `peek_pending_for` alone, which made `peek_requested_at`
    /// return false for the reply that arrived moments later — so it fell
    /// through to `apply_locations` and surfaced a "No definition found"
    /// toast for a lookup the user never asked for. This field keeps that
    /// identification intact regardless of what happened to the preview
    /// display in the meantime.
    peek_request_tag: Option<CursorPos>,
    /// The resolved preview and the position it's for, mirroring `hover`
    /// above — rendered by `hover_popup.rs` under the hover text.
    pub peek: Option<(CursorPos, PeekPreview)>,
    /// Undo history — snapshots taken just before an edit that starts a new
    /// undo step (see `record_undo_boundary`). Consecutive same-kind edits
    /// (typing character after character, backspacing run after run)
    /// coalesce into whatever's already on top instead of pushing a new
    /// entry, so `Ctrl+Z` undoes a whole word/paste/deletion at a time
    /// rather than one keystroke.
    pub undo_stack: Vec<UndoSnapshot>,
    /// Snapshots popped off `undo_stack` by `undo()`, replayed by `redo()`.
    /// Cleared on every new edit, same as any other editor's redo stack.
    pub redo_stack: Vec<UndoSnapshot>,
    /// The kind of the most recent edit, for `record_undo_boundary`'s
    /// same-kind coalescing. Reset to `None` by any cursor move or
    /// mouse-driven selection change that isn't itself an edit, so typing
    /// never coalesces across an unrelated click or arrow-key jump.
    last_edit_kind: Option<EditKind>,
    /// The column an unbroken run of Up/Down presses is *trying* to stay in.
    /// Without it, passing through one short line clamps `cursor.col` for
    /// good and the caret walks diagonally down the file instead of straight
    /// — every other editor keeps this "sticky" desired column. `None`
    /// outside such a run: any horizontal move, click, selection or edit
    /// clears it, so the next Up/Down re-seeds from wherever the cursor
    /// actually is.
    goal_col: Option<usize>,
    /// Bumped by every buffer mutation (`edit_insert`/`edit_remove`) and
    /// snapshotted into `UndoSnapshot`, so undo/redo restore *which* revision
    /// the buffer is at rather than only its text. Compared against
    /// `saved_revision` to decide whether the buffer still matches disk.
    revision: u64,
    /// `revision` as of the last successful `save()` (or of the freshly
    /// opened buffer). `revision != saved_revision` is the true dirty test,
    /// and the only thing that can tell "undone back to exactly what's on
    /// disk" apart from "undone past the save point" — see `undo`.
    saved_revision: u64,
    /// The file's content as of the last load or save — see `changed_on_disk`.
    disk: disk::DiskBase,
    /// Whether the user was already told that the file changed on disk under
    /// their unsaved edits (`notify_disk_conflict`).
    pub disk_conflict_notified: bool,
    line_markers_cache: LineMarkersCache,
    /// What the project's `.editorconfig` files say about this file.
    pub config: devscribe_core::editorconfig::EditorConfig,
}

/// `EditorState::semantic`: the server's semantic tokens converted to
/// buffer byte ranges. `spans` are the ones with a colour (sorted, never
/// overlapping); `mutable` the mutable bindings, which are underlined.
/// Both slide along with edits, like `highlights`, until the next reply.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SemanticOverlay {
    pub spans: Vec<Span>,
    pub mutable: Vec<(usize, usize)>,
}

impl SemanticOverlay {
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty() && self.mutable.is_empty()
    }
}

/// `EditorState::scroll_anim`: where a mouse-wheel scroll of `pane` is
/// heading. Each `Message::ScrollFrame` moves the view part of the way
/// there (`SCROLL_EASE`); further wheel notches move the target, so a fast
/// spin keeps gliding instead of stuttering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollAnimation {
    pub pane: Pane,
    pub target_x: f32,
    pub target_y: f32,
    pub last_frame: Instant,
}

/// How quickly a smooth scroll closes in on its target: the remaining
/// distance shrinks by a factor of e every this long.
pub const SCROLL_EASE: Duration = Duration::from_millis(55);

/// One mouse-wheel notch, in pixels — the same distance the native
/// scrollable moves, just animated.
pub const WHEEL_NOTCH_PX: f32 = 60.0;

/// `EditorState::format_request`. `edit_seq` is the buffer's own
/// `EditorState::edit_seq` when the request went out: the server's edits
/// are positions in *that* text, so they're dropped if anything was typed
/// since. `save_after` marks a format-on-save, which writes the file once
/// the reply (or `FORMAT_ON_SAVE_TIMEOUT`) arrives, formatted or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatRequest {
    pub edit_seq: u64,
    pub save_after: bool,
}

/// How long a format-on-save waits for the server before saving the file
/// unformatted, so a hung or slow server never blocks a save.
pub const FORMAT_ON_SAVE_TIMEOUT: Duration = Duration::from_secs(3);

/// Syntax highlighting for one buffer, to run off the UI thread: see
/// `EditorState::reparse_deferred`.
#[derive(Debug, Clone)]
pub struct HighlightJob {
    pub path: PathBuf,
    /// `EditorState::edit_seq` when the job was made.
    pub edit_seq: u64,
    pub language: syntax::Language,
    /// A snapshot of the buffer (ropes share their storage, so this is cheap).
    pub rope: ropey::Rope,
    /// The buffer's syntax tree, for fold ranges (shared, so also cheap).
    pub tree: Option<outline::Tree>,
}

impl HighlightJob {
    pub fn run(self) -> HighlightResult {
        let (spans, bracket_depths) = syntax::highlight_rope(self.language, &self.rope);
        let folds = match &self.tree {
            Some(tree) => outline::fold_ranges(tree, &self.rope),
            None => outline::indent_fold_ranges(&self.rope),
        };
        HighlightResult { path: self.path, edit_seq: self.edit_seq, spans, bracket_depths, folds }
    }
}

/// A finished `HighlightJob`, applied by `EditorState::apply_highlights`.
#[derive(Debug, Clone)]
pub struct HighlightResult {
    pub path: PathBuf,
    pub edit_seq: u64,
    pub spans: Vec<Span>,
    pub bracket_depths: Vec<BracketDepth>,
    pub folds: Vec<(usize, usize)>,
}

/// A point in `EditorState::undo_stack`/`redo_stack` — the whole buffer plus
/// enough cursor state to put the user back where they were. Cloning
/// `Document` clones its `Rope`, which is cheap (structural sharing), so
/// this is fine to snapshot on every undo boundary rather than diffing.
#[derive(Clone)]
pub struct UndoSnapshot {
    document: Document,
    cursor: CursorPos,
    selection_anchor: Option<CursorPos>,
    /// `EditorState::revision` when this snapshot was taken — restored
    /// alongside the buffer so the dirty flag can be recomputed against
    /// `saved_revision` instead of being carried back inside `document`.
    revision: u64,
    /// `EditorState::highlights`/`bracket_depths` as they stood alongside
    /// `document` — restored with it, since both are byte offsets into that
    /// exact text and the renderer slices lines at them (see
    /// `shift_highlights`). Cheap `Rc` clones, not copies.
    highlights: Rc<Vec<Span>>,
    bracket_depths: Rc<Vec<BracketDepth>>,
}

/// What kind of edit just happened, for `record_undo_boundary`'s
/// same-kind-coalesces-into-one-step logic. `Other` never coalesces, even
/// with itself — each paste/cut is its own undo step.
#[derive(PartialEq, Clone, Copy)]
pub enum EditKind {
    Insert,
    Delete,
    Other,
}

/// Undo history is capped at this many steps per editor (each holding a full
/// document snapshot) so an very long editing session can't grow it without
/// bound.
pub const MAX_UNDO_ENTRIES: usize = 500;

/// Cap on `EditorState::max_line_chars` — the widest column the canvas will
/// ever actually size itself to and let horizontal scroll reach. A
/// minified bundle or generated blob can hold a single line hundreds of
/// thousands of chars long; sizing the canvas to fit one verbatim would
/// make it (and every hit-test/frame built against its width) as
/// pathological as the "no-cap" line-rendering trap `line_text_capped`
/// exists to avoid on the vertical axis. 2000 columns is already far wider
/// than any realistic terminal or monitor — ordinary code, even quite long
/// lines, stays completely unaffected by this; only the truly pathological
/// case is what the cap actually bites.
pub const MAX_RENDERED_LINE_CHARS: usize = 2000;

/// Cap on `EditorState::word_occurrences` — see that method's own doc
/// comment for why.
const MAX_WORD_OCCURRENCES: usize = 500;

/// Cap on `EditorState::extra_cursors` — `select_next_occurrence` stops
/// adding more once it's hit, and `set_column_selection` clamps a drag to
/// this many lines. Same shape as `MAX_WORD_OCCURRENCES`: a real editing
/// session never wants more simultaneous cursors than fit on several
/// screens at once, so this only bites a pathological case (a one-character
/// selection that happens to occur thousands of times, or a column-drag
/// across an entire huge file).
const MAX_EXTRA_CURSORS: usize = 300;

/// Overwrites `buf` with the contents of `document`, keeping its allocation.
/// Shrinks a buffer left far oversized by a file that has since got much
/// smaller (e.g. a big paste then undone), so one spike doesn't pin that
/// memory for the life of the tab.
pub(super) fn fill_reparse_text(buf: &mut String, document: &Document) {
    let rope = document.text();
    let len = rope.len_bytes();
    buf.clear();
    if buf.capacity() > len.saturating_mul(4).max(64 * 1024) {
        buf.shrink_to(len);
    }
    buf.reserve(len);
    for chunk in rope.chunks() {
        buf.push_str(chunk);
    }
}

/// A one-time full scan for `EditorState::new` — every other call site
/// updates `max_line_chars` incrementally (grow-only in the hot path,
/// reconciled at settle) rather than rescanning, per its own doc comment.
/// `line_len_chars` is O(log n) (no text materialized), so this whole pass
/// is O(line count), the same class as `Document::line_count()` itself.
pub fn scan_max_line_chars(document: &Document) -> usize {
    (0..document.line_count())
        .map(|line| document.line_len_chars(line))
        .max()
        .unwrap_or(0)
        .min(MAX_RENDERED_LINE_CHARS)
}
