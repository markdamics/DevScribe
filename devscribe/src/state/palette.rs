//! The command palette and quick-open: actions, entries, filtering, and running an action.

use super::*;
use crate::keymap::ShortcutAction;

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
    /// Opens the active Markdown file in the standalone Notes window
    /// (`Message::OpenInNotes`). Code editor only.
    OpenInNotes(PathBuf),
    /// Markdown Notes: switch the Edit/Split/Preview layout.
    SetMdLayout(MdLayout),
    /// Anything that is just a message of its own.
    Send(Box<Message>),
    /// Anything that can have a shortcut, which the palette then shows.
    Shortcut(ShortcutAction),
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
    FormatDocument,
    FoldAll,
    UnfoldAll,
    /// Roadmap item 14's quick-fix — see `EditorState::remove_unused_imports`.
    RemoveUnusedImports,
    /// Restarts the active file's language server — see
    /// `Message::RestartLanguageServer`.
    RestartLanguageServer(LspKey),
    OpenLog,
    CheckForUpdates,
    CopyDiagnostics,
}

#[derive(Debug, Clone)]
pub struct PaletteEntry {
    pub label: String,
    pub action: PaletteAction,
}

/// The shortcut shown next to a palette entry. `None` for actions only
/// reachable through the palette itself (theme/accent pickers, file opens…)
/// and for ones whose shortcut was taken away.
pub fn palette_shortcut(state: &State, action: &PaletteAction) -> Option<String> {
    use ShortcutAction as A;
    let action = match action {
        PaletteAction::Shortcut(action) => *action,
        PaletteAction::CloseActiveTab => A::CloseTab,
        PaletteAction::ChatToggle => A::ChatToggle,
        PaletteAction::ViewWorkingTreeDiff => A::WorkingTreeDiff,
        PaletteAction::SaveFile => A::Save,
        PaletteAction::FocusSearchTab => A::FindInProject,
        PaletteAction::ToggleSplitView => A::SplitEditor,
        PaletteAction::OpenSettings => A::OpenSettings,
        PaletteAction::FormatDocument => A::Format,
        PaletteAction::ToggleBookmarkAtCursor => A::ToggleBookmark,
        PaletteAction::Leader(crate::keymap::LeaderAction::CopyAbsolutePath) => A::CopyPath,
        _ => return None,
    };
    state.keymap.chord(action).map(|chord| chord.label())
}

/// Returns a `Task` (rather than being `void` like most of `update`'s
/// smaller handlers) only because `SaveFile`/`NewUntitledFile` can now
/// trigger `save_current_file`'s async Save As dialog — every other arm
/// still just mutates `state` and falls through to `Task::none()`.
pub(super) fn run_palette_action(state: &mut State, action: PaletteAction) -> iced::Task<Message> {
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
                return request_close(state, CloseAction::Tabs(vec![key]));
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
        PaletteAction::OpenSettings => return open_settings(state),
        PaletteAction::SaveFile => return save_current_file(state),
        PaletteAction::NewUntitledFile => begin_untitled_buffer(state),
        PaletteAction::OpenInNotes(path) => spawn_notes_window(state, Some(path)),
        PaletteAction::SetMdLayout(layout) => set_md_layout(state, layout),
        PaletteAction::Send(message) => return update_impl(state, *message),
        PaletteAction::Shortcut(action) => {
            if let Some(message) = shortcut_message(action) {
                return update_impl(state, message);
            }
        }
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
            return scroll_cursor_into_view(state, leader_pane(state));
        }
        PaletteAction::OrganizeImports => return update(state, Message::OrganizeImports),
        PaletteAction::FormatDocument => return update(state, Message::FormatDocument),
        PaletteAction::FoldAll => return update(state, Message::FoldAll),
        PaletteAction::UnfoldAll => return update(state, Message::UnfoldAll),
        PaletteAction::RemoveUnusedImports => return update(state, Message::RemoveUnusedImports),
        PaletteAction::RestartLanguageServer(key) => return update(state, Message::RestartLanguageServer(key)),
        PaletteAction::OpenLog => return update(state, Message::OpenLog),
        PaletteAction::CheckForUpdates => return update(state, Message::CheckForUpdates),
        PaletteAction::CopyDiagnostics => return update(state, Message::CopyDiagnostics),
    }
    iced::Task::none()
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

/// Search, Git and task entries, which need a project rather than a note.
fn push_project_entries(state: &State, entries: &mut Vec<PaletteEntry>) {
    use devscribe_core::conflict::Resolution;
    if let Some(turn) = state.ai_changes.last_undoable().filter(|_| !state.chat.turn_active) {
        let message = Message::AiChanges(AiChangesMsg::UndoTurn { id: turn.id, force: false });
        entries.push(PaletteEntry { label: "AI: Undo Last Turn".into(), action: PaletteAction::Send(Box::new(message)) });
    }
    if !state.ai_changes.review.is_empty() {
        entries.push(PaletteEntry { label: "AI: Review Changes".into(), action: PaletteAction::Send(Box::new(Message::AiChanges(AiChangesMsg::OpenReview))) });
    }
    let mut shortcut = |label: &str, action| {
        entries.push(PaletteEntry { label: label.to_string(), action: PaletteAction::Shortcut(action) });
    };
    shortcut("Replace in Project", ShortcutAction::ReplaceInProject);
    if state.repo.is_some() {
        shortcut("Git: Write Commit Message", ShortcutAction::CommitBox);
    }
    shortcut("Tasks: Show / Hide Panel", ShortcutAction::TasksPanel);
    if state.tasks.run.is_some() {
        shortcut("Tasks: Run Last Task Again", ShortcutAction::RerunTask);
    }
    if state.app_mode == AppMode::Code && active_editor(state).is_some() {
        shortcut("AI: Edit Selection\u{2026}", ShortcutAction::InlineEdit);
        shortcut("AI: Fix Problem at Cursor", ShortcutAction::FixWithAi);
    }
    if let Some(editor) = active_editor(state) {
        if state.repo.is_some() {
            shortcut("Git: File History", ShortcutAction::FileHistory);
        }
        if editor.test_at_cursor().is_some() {
            shortcut("Tasks: Run Test at Cursor", ShortcutAction::RunTest);
        }
        let markers = editor.line_markers();
        if !markers.conflicts.is_empty() {
            shortcut("Git: Next Merge Conflict", ShortcutAction::NextConflict);
        }
        let at_cursor = markers.conflicts.iter().find(|c| (c.start..=c.end).contains(&editor.cursor.line));
        if let Some(conflict) = at_cursor {
            for (label, resolution) in [
                ("Git: Accept Our Side of This Conflict", Resolution::Ours),
                ("Git: Accept Their Side of This Conflict", Resolution::Theirs),
                ("Git: Accept Both Sides of This Conflict", Resolution::Both),
            ] {
                let message = Message::ResolveConflict { line: conflict.start, resolution, pane: Pane::Primary };
                entries.push(PaletteEntry { label: label.to_string(), action: PaletteAction::Send(Box::new(message)) });
            }
        }
    }
    if let Some(config) = active_config_without_qmlls_ini(state) {
        entries.push(PaletteEntry {
            label: "QML: Create .qmlls.ini for This Config".into(),
            action: PaletteAction::Send(Box::new(Message::CreateQmllsIni(config))),
        });
    }
    for task in state.tasks.detected.iter().cloned() {
        entries.push(PaletteEntry {
            label: format!("Run: {}", task.label),
            action: PaletteAction::Send(Box::new(Message::Task(TaskMsg::Run(task)))),
        });
    }
}

pub(super) fn all_palette_entries(state: &State) -> Vec<PaletteEntry> {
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
            if !editor.fold_ranges.is_empty() {
                entries.push(PaletteEntry { label: "Fold All".to_string(), action: PaletteAction::FoldAll });
            }
            if !editor.folded.is_empty() {
                entries.push(PaletteEntry { label: "Unfold All".to_string(), action: PaletteAction::UnfoldAll });
            }
            // Whatever its state: restarting is also the way out of a
            // crashed or wedged server.
            if let Some(key) = lsp_key_for(state, &path).filter(|key| state.lsp_servers.contains_key(key)) {
                entries.push(PaletteEntry {
                    label: format!("Restart Language Server ({})", key.1.server_name()),
                    action: PaletteAction::RestartLanguageServer(key),
                });
            }
            if lsp_ready_for(state, &path) {
                entries.push(PaletteEntry {
                    label: "Format Document".to_string(),
                    action: PaletteAction::FormatDocument,
                });
            }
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

    if state.app_mode == AppMode::Code {
        push_project_entries(state, &mut entries);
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
    entries.push(PaletteEntry { label: "Open Log".to_string(), action: PaletteAction::OpenLog });
    entries.push(PaletteEntry { label: "Copy Diagnostics".to_string(), action: PaletteAction::CopyDiagnostics });
    if crate::update_check::install_source() != crate::update_check::InstallSource::Flatpak {
        entries.push(PaletteEntry { label: "Check for Updates".to_string(), action: PaletteAction::CheckForUpdates });
    }
    if active_file_path(state).is_some() {
        entries.push(PaletteEntry {
            label: "Save File".to_string(),
            action: PaletteAction::SaveFile,
        });
    }
    entries.push(PaletteEntry {
        label: if state.app_mode == AppMode::Markdown { "New note" } else { "New untitled file" }.to_string(),
        action: PaletteAction::NewUntitledFile,
    });
    if state.app_mode == AppMode::Code {
        for template in devscribe_core::templates::Template::ALL {
            entries.push(PaletteEntry {
                label: format!("{}\u{2026}", template.label()),
                action: PaletteAction::Send(Box::new(Message::NewFromTemplate(template))),
            });
        }
    }
    if state.app_mode == AppMode::Markdown {
        for layout in MdLayout::ALL {
            entries.push(PaletteEntry {
                label: format!("Notes: {} layout", layout.label()),
                action: PaletteAction::SetMdLayout(layout),
            });
        }
        let notes = |label: &str, message: Message| PaletteEntry { label: label.to_string(), action: PaletteAction::Send(Box::new(message)) };
        entries.push(notes(
            if state.notes_sidebar_open { "Notes: Hide folder sidebar" } else { "Notes: Show folder sidebar" },
            Message::NotesToggleSidebar,
        ));
        entries.push(notes("Notes: Choose notes folder\u{2026}", Message::NotesChooseFolder));
        if state.notes_folder.is_some() {
            entries.push(notes("Notes: New note in notes folder", Message::NotesNewInFolder));
        }
        entries.push(notes(
            if state.notes_scroll_sync { "Notes: Turn off Split scroll sync" } else { "Notes: Turn on Split scroll sync" },
            Message::MdToggleScrollSync,
        ));
        entries.push(notes("Notes: Today's daily note", Message::NotesDaily));
        for template in list_templates(state) {
            let name = template.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            entries.push(PaletteEntry {
                label: format!("Notes: New from template \u{201c}{name}\u{201d}"),
                action: PaletteAction::Send(Box::new(Message::NotesNewFromTemplate(template))),
            });
        }
        if state.notes_folder.is_some() {
            entries.push(notes("Notes: Open templates folder", Message::NotesOpenTemplatesFolder));
        }
        entries.push(notes("Notes: Search all notes\u{2026}", Message::FocusSearchTab));
        entries.push(notes("Notes: Rename note\u{2026}", Message::NotesBeginRename(None)));
        entries.push(notes(if state.notes_links_open { "Notes: Hide backlinks" } else { "Notes: Show backlinks" }, Message::NotesToggleLinks));
        entries.push(notes(if state.notes_focus { "Notes: Leave focus mode" } else { "Notes: Focus mode" }, Message::NotesToggleFocus));
        entries.push(notes("Notes: Export as HTML\u{2026}", Message::NotesExport(ExportFormat::Html)));
        entries.push(notes("Notes: Export as PDF\u{2026}", Message::NotesExport(ExportFormat::Pdf)));
        entries.push(notes(if state.notes_spellcheck { "Notes: Turn off spell check" } else { "Notes: Turn on spell check" }, Message::ToggleSpellcheck));
        if state.notes_ai_enabled {
            entries.push(notes("AI: Summarize note", Message::NotesAiStart(NotesAiAction::Summarize)));
            entries.push(notes("AI: Rewrite selection", Message::NotesAiStart(NotesAiAction::Rewrite)));
            entries.push(notes("AI: Ask about your notes\u{2026}", Message::NotesAiStart(NotesAiAction::Ask)));
        }
        for (label, format) in [
            ("Format: Bold", MdFormat::Bold),
            ("Format: Italic", MdFormat::Italic),
            ("Format: Strikethrough", MdFormat::Strikethrough),
            ("Format: Inline code", MdFormat::InlineCode),
            ("Format: Link", MdFormat::Link),
            ("Format: Heading 1", MdFormat::Heading(1)),
            ("Format: Heading 2", MdFormat::Heading(2)),
            ("Format: Heading 3", MdFormat::Heading(3)),
            ("Format: Bulleted list", MdFormat::BulletList),
            ("Format: Numbered list", MdFormat::NumberedList),
            ("Format: Task list", MdFormat::TaskList),
            ("Format: Quote", MdFormat::Quote),
            ("Format: Code block", MdFormat::CodeBlock),
            ("Format: Horizontal rule", MdFormat::Rule),
            ("Format: Table", MdFormat::Table),
        ] {
            entries.push(notes(label, Message::MdFormat(format)));
        }
    } else if state.companion_installed
        && let Some(path) = active_file_path(state).filter(|p| is_markdown_path(p) && p.is_absolute())
    {
        entries.push(PaletteEntry {
            label: "Open in Markdown Notes".to_string(),
            action: PaletteAction::OpenInNotes(path),
        });
    }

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
