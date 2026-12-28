//! `Message`: every event `update` handles.

use super::*;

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
    Encoding(EncodingMsg),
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
    /// binary image formats anyway. See `sidebar::open_externally`.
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
    /// `Shift+Alt+F`, the palette's or the context menu's "Format
    /// Document" — `textDocument/formatting` on the active file. See
    /// `request_format`.
    FormatDocument,
    /// `FORMAT_ON_SAVE_TIMEOUT` passed since a format-on-save request for
    /// `path` (made when its buffer was at `edit_seq`) — see
    /// `format_save_timed_out`.
    FormatSaveTimeout { path: PathBuf, edit_seq: u64 },
    ToggleFormatOnSave,
    ToggleReloadDmsPlugins,
    /// What a file's own checker found in it.
    FileChecked(PathBuf, Vec<lsp::Diagnostic>),
    /// A DMS plugin was reloaded after a save. `false`: it isn't loaded.
    PluginReloaded(String, Result<bool, String>),
    ToggleSemanticHighlighting,
    ToggleSmoothScrolling,
    /// `Alt+F12` or the context menu's "Peek Definition": the definition
    /// at `line`/`col` of the active file, in an editor inline under that
    /// line. See `open_peek`.
    PeekDefinition { line: usize, col: usize },
    /// Escape or the peek's close button.
    ClosePeek,
    /// The peek's "Open" button — see `open_peeked_definition`.
    OpenPeekedDefinition,
    ToggleSmoothCaret,
    /// A mouse-wheel notch over `pane`'s editor, as pixels to scroll, with
    /// smooth scrolling on (the canvas takes the wheel from the scrollable
    /// then). See `begin_wheel_scroll`.
    EditorWheel { pane: Pane, dx: f32, dy: f32 },
    /// A display frame while a smooth scroll is in progress — see
    /// `advance_scroll_animations`.
    ScrollFrame(Instant),
    /// A click on a fold chevron in the gutter, or on the `⋯` after a
    /// folded line: folds or unfolds the range starting on `line`.
    ToggleFold { line: usize, pane: Pane },
    /// `Ctrl+Shift+[`: fold the innermost range around the caret.
    FoldAtCursor { pane: Pane },
    /// `Ctrl+Shift+]`: unfold the fold on the caret's line.
    UnfoldAtCursor { pane: Pane },
    /// The command palette's "Fold All" / "Unfold All", on the active file.
    FoldAll,
    UnfoldAll,
    /// `Ctrl+.`, the gutter lightbulb, or the context menu's "Quick Fix…":
    /// asks the server for code actions at `line`/`col` of the active file
    /// (or for the selection, if there is one). See `request_code_actions`.
    ShowCodeActions { line: usize, col: usize },
    /// The project's Prettier or Biome (`name`) finished, with its edits or
    /// what went wrong.
    FormatterFinished { path: PathBuf, name: &'static str, result: Result<Vec<lsp::TextEdit>, String> },
    /// Runs the code action at this index of `State::code_actions`' list
    /// (Enter, or a click on its row).
    RunCodeAction(usize),
    /// A button on a conflict's first line — see `resolve_conflict_at`.
    ResolveConflict { line: usize, resolution: devscribe_core::conflict::Resolution, pane: Pane },
    NextConflict,
    /// The gutter's run button on a test's line.
    RunTest { line: usize, pane: Pane },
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
    /// An event from the language server `LspKey` (project root, language)
    /// — see `lsp_pool`.
    Lsp(LspKey, LspEvent),
    /// Every `LSP_IDLE_CHECK` while a background server is running: stops
    /// servers idle for `LSP_IDLE_TIMEOUT`. See `prune_idle_lsp_servers`.
    LspIdleTick,
    /// Restarts the pooled language server `LspKey` from scratch (Background
    /// Tasks popover, command palette) — the way back from
    /// `LspStatus::Crashed`, or out of a wedged server. See
    /// `restart_lsp_server`.
    RestartLanguageServer(LspKey),
    /// A background `HighlightJob` finished. Dropped if the buffer changed
    /// while it ran; see `EditorState::apply_highlights`.
    HighlightsReady(Box<HighlightResult>),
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
    Search(SearchMsg),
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
    SettingsQueryChanged(String),
    ToggleGitStatusInTree,
    ToggleShowHiddenFiles,
    ToggleSaveOnFocusLoss,
    /// Cycles `State::autosave_interval_secs` through `AUTOSAVE_PRESETS`
    /// (roadmap item 20's "or on timer") — settings-panel stepper only, no
    /// keybinding.
    SetAutosaveInterval(u32),
    /// Steps `State::tab_limit` through the settings panel's presets
    /// (`0` = no limit).
    SetTabLimit(u32),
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
    /// The close button (or the compositor) asks for a window to close. The
    /// main window doesn't close by itself on this — see
    /// `request_close_window`.
    WindowCloseRequested(iced::window::Id),
    /// The three answers to "Save changes?" (`State::close_prompt`).
    ClosePromptSave,
    ClosePromptDiscard,
    /// Also dismisses the two dialogs below, changing nothing.
    SafetyPromptDismiss,
    /// The toast's "Resolve" for a file that changed on disk under unsaved
    /// edits; the rest are the dialog's answers (`State::disk_conflict`).
    DiskConflictOpen(PathBuf),
    DiskConflictReload,
    DiskConflictOverwrite,
    DiskConflictCompare,
    /// Copies unsaved buffers to the recovery folder.
    RecoveryTick,
    /// The answers to the recovery dialog (`State::recovery_offer`).
    RecoveryRestore,
    RecoveryDiscard,
    /// "Delete permanently", offered when the trash didn't work.
    DeletePathForGood(PathBuf),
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
    /// A left press anywhere in a pane of the split view that nothing inside
    /// it handled (a preview's body, a pane's header) — makes it the pane
    /// the next tab or file opens in. Clicks in the text editor do the same
    /// through `EditorClick`.
    PaneFocused(Pane),
    /// Left press on a tab: shows it in the focused pane and starts a possible drag
    /// (`State::tab_drag`), ended by `TabDragEnded` on any button release.
    TabPressed(TabKey),
    TabDragEnded,
    /// A vertical mouse wheel over the tab strip, already converted into a
    /// horizontal pixel delta — see `tab_bar::view`.
    TabBarWheel(f32),
    /// The user scrolled the tab strip; keeps `State::tab_bar_viewport` in
    /// step for the edge fades.
    TabBarScrolled(crate::state::TabBarViewport),
    /// `tab_bar::measure`'s result: the strip's extent, plus the offset to
    /// scroll to so the active tab is fully visible (`None` = already is,
    /// or no reveal was asked for).
    TabBarMeasured(crate::state::TabBarViewport, Option<f32>),
    /// Right-click on a tab — opens its context menu at the cursor.
    OpenTabContext(TabKey),
    CloseTabContext,
    TabMenu(crate::state::TabMenuAction),
    /// Double-click on empty tab-bar space: a new untitled buffer.
    NewUntitledTab,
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
    /// Left press on a file-tree row: focus the tree, move its cursor
    /// there, open/toggle it, and arm a drag. See `tree::tree_press`.
    TreePress(PathBuf),
    /// The pointer entered / left a tree row (hover + drop target).
    TreeHover(PathBuf),
    TreeHoverEnd(PathBuf),
    /// The pointer entered (`true`) / left the tree area as a whole.
    TreeAreaHover(bool),
    /// A mouse release that may end a tree drag — see `tree_drag_finish`.
    TreeDragFinish,
    /// Any mouse press while the tree has focus; one outside the sidebar
    /// takes focus away from it.
    TreePointerDown,
    /// The move toast's "Undo".
    TreeUndoMove { from: PathBuf, to: PathBuf },
    /// The tree scrollable reported its offset and viewport height.
    TreeScrolled(f32, f32),
    /// A navigation key no widget captured — the tree's when it has
    /// focus, otherwise the palette/quick-open selection's (Up/Down).
    NavKey(NavKey),
    /// The EXPLORER header's filter button: show/hide the filter box.
    TreeFilterToggle,
    TreeFilterChanged(String),
    TreeFilterSubmit,
    TreeFilterClear,
    TreeConfirmDelete(PathBuf),
    TreeCancelDelete,
    /// Cut / Copy / Paste on a context-menu row (`Some`) or, from the
    /// keyboard, on the tree cursor (`None`).
    TreeClipboard(TreeClipOp, Option<PathBuf>),
    TreeDuplicate(PathBuf),
    CopyRelativePath(PathBuf),
    /// "Open Terminal Here" — the default terminal in that folder.
    OpenTerminalAt(PathBuf),
    /// "Reveal in File Manager" — the folder itself, or a file's folder,
    /// in the OS's default file manager.
    RevealInFileManager(PathBuf),
    ToggleCompactFolders,
    ToggleAutoReveal,
    /// A collapsed-sidebar rail icon.
    RailOpen(RailTarget),
    /// The sidebar header's branch name: open/close the branch switcher.
    ToggleBranchMenu,
    CloseBranchMenu,
    BranchesLoaded(Result<Vec<String>, String>),
    SwitchBranch(String),
    /// The header's ▼ / ▲ counters.
    Commit(CommitMsg),
    Dock(DockMsg),
    /// Undo an AI turn / review the agent's changes hunk by hunk.
    AiChanges(AiChangesMsg),
    /// The inline AI edit and "Fix with AI" panel.
    InlineEdit(InlineEditMsg),
    Shortcut(ShortcutMsg),
    Task(TaskMsg),
    History(HistoryMsg),
    GitPull,
    GitPush,
    GitOpDone(Result<String, String>),
    /// A toast's action button (e.g. "Undo").
    ToastAction(u64),
    ReopenClosedTab,
    /// The sidebar EXPLORER header's terminal button — opens a real,
    /// external terminal rooted at `State::root`. See
    /// `sidebar::launch_terminal_in_dir`.
    OpenTerminal,
    /// The sidebar EXPLORER header's folder button — reveals `State::root`
    /// in the OS's default file manager. See
    /// `sidebar::open_externally`.
    OpenProjectFolder,
    /// "Open Log": this run's log, or the newest earlier one.
    OpenLog,
    /// "Check for Updates" (palette, Settings › About).
    CheckForUpdates,
    /// A check came back; `manual` when the user asked for it.
    UpdateChecked { manual: bool, result: Result<crate::update_check::Report, String> },
    /// Settings › About: check for a newer release at startup.
    ToggleCheckForUpdates,
    /// Opens the newest release's page in the browser.
    OpenReleasePage,
    /// "Copy Diagnostics": version, system, language servers and the end of
    /// the log, for a bug report.
    CopyDiagnostics,
    /// Opens one of DevScribe's own files — see `diagnostics::open_app_file`.
    OpenAppFile(PathBuf),
    /// A `sidebar::open_externally` launch failed. Carries the toast text.
    ExternalOpenFailed(&'static str),
    /// "Open folder…" — welcome screen or the sidebar projects dropdown.
    OpenFolderDialog,
    /// "New project" — same picker as `OpenFolderDialog`, but the result
    /// gets `git init`ed first if it isn't already a repo (see
    /// `FolderDialogResult`'s second field).
    NewProjectDialog,
    /// Asks for a folder to write a starter project into.
    NewFromTemplate(devscribe_core::templates::Template),
    TemplateFolderPicked(devscribe_core::templates::Template, Option<PathBuf>),
    /// Creates the `.qmlls.ini` this Quickshell config needs.
    CreateQmllsIni(PathBuf),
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
    /// Markdown Notes: the multi-file Open dialog's result (empty when
    /// cancelled). See `state::notes`.
    MdOpenResult(Vec<PathBuf>),
    /// Markdown Notes: paths handed over by another `devscribe-notes`
    /// launch (`md_instance`); empty means "just come to the front".
    MdOpenPaths(Vec<PathBuf>),
    /// Markdown Notes toolbar: New / Open / Save As.
    MdNew,
    MdOpen,
    MdSaveAs,
    /// Markdown Notes: switch the content area's Edit/Split/Preview layout.
    SetMdLayout(MdLayout),
    /// Markdown Notes formatting toolbar / Ctrl+B, Ctrl+I, Ctrl+Shift+K —
    /// see `EditorState::apply_md_format`.
    MdFormat(MdFormat),
    /// Markdown Notes: the Split preview scrolled (`notes::sync_editor_to_preview`).
    MdPreviewScrolled(PreviewScroll),
    /// Markdown Notes: turn Split's scroll sync on/off.
    MdToggleScrollSync,
    /// Markdown Notes folder sidebar: show/hide (Ctrl+Shift+E).
    NotesToggleSidebar,
    /// Folder sidebar: pick a notes folder, and the picker's answer.
    NotesChooseFolder,
    NotesFolderPicked(Option<PathBuf>),
    /// Folder sidebar: a background scan of this folder finished.
    NotesFolderScanned(PathBuf, Vec<NotesEntry>),
    /// Folder sidebar: files changed under the notes folder.
    NotesFolderChanged(Vec<WatchEvent>),
    NotesRescan,
    NotesToggleDir(PathBuf),
    NotesFilterChanged(String),
    NotesOpenFile(PathBuf),
    /// Folder sidebar "+": a new empty note in the notes folder.
    NotesNewInFolder,
    /// The notes folder's tags and links, indexed in the background
    /// (`notes_index::reindex_notes`), for the folder they were built for.
    NotesIndexed(Option<PathBuf>, Box<NotesIndex>),
    /// Full-text matches for the sidebar filter, for the query they answer.
    NotesSearchResults(String, Vec<NotesHit>),
    /// A sidebar search hit: open the note at that line.
    NotesOpenHit(PathBuf, usize, usize),
    /// A tag in the sidebar's TAGS list: filter by it.
    NotesFilterTag(String),
    NotesToggleTags,
    /// Toolbar "Links": show/hide the backlinks panel.
    NotesToggleLinks,
    /// Rename a note (`None`: the active one) — F2, or a sidebar
    /// right-click — and the rename box's edits.
    NotesBeginRename(Option<PathBuf>),
    NotesRenameChanged(String),
    NotesCommitRename,
    /// Today's daily note (Ctrl+Shift+D).
    NotesDaily,
    NotesNewFromTemplate(PathBuf),
    NotesOpenTemplatesFolder,
    /// Open/close a toolbar dropdown.
    NotesToggleMenu(NotesMenu),
    /// Export the active note: ask where, then the export's outcome.
    NotesExport(ExportFormat),
    NotesExportTo(ExportFormat, Option<PathBuf>),
    NotesExportDone(Result<PathBuf, String>),
    /// Focus mode on/off (F11).
    NotesToggleFocus,
    /// A preview task checkbox was clicked: its index in document order.
    MdToggleTask { pane: Pane, index: usize },
    /// Ctrl+V in a note: what `read_clipboard_attachment` found (`None`:
    /// paste text as usual).
    MdPasteAttachment { pane: Pane, attachment: Option<ClipboardAttachment> },
    /// A file dropped onto the window.
    FileDropped(PathBuf),
    /// Spell checking: the dictionary loaded (or didn't), a suggestion
    /// picked, a word added to the personal dictionary, the switch.
    SpellDictLoaded(Result<SpellDict, String>),
    SpellReplace(String),
    SpellAddWord,
    ToggleSpellcheck,
    /// Optional AI in Notes.
    ToggleNotesAi,
    NotesAiStart(NotesAiAction),
    NotesAiQuestionChanged(String),
    NotesAiSubmit,
    NotesAiResult(u64, Result<String, String>),
    NotesAiApply,
    NotesAiClose,
    /// Code editor: open this Markdown file (or, with `None`, an empty
    /// session) in the standalone Notes window.
    OpenInNotes(Option<PathBuf>),
    /// Markdown Notes: open this folder as a project in the code editor
    /// (the other DevScribe app, `open_folder_in_editor`).
    OpenFolderInEditor(PathBuf),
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
    ServerInstallComplete(LspLanguage, Result<(), String>),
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
