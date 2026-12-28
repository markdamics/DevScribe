//! Saving and restoring settings and the session.

use super::*;

/// The single place any settings-panel-controlled field gets persisted
/// (`settings::save`) so it survives closing and reopening the app, same
/// shape as `recent_projects::touch` persisting on every project load.
/// Called at the end of every settings-changing `Message` arm below, so none
/// of them can silently forget to save.
pub(super) fn persist_settings(state: &State) {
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
        notes_layout: state.md_layout,
        notes_folder: state.notes_folder.clone(),
        notes_sidebar: state.notes_sidebar_open,
        notes_scroll_sync: state.notes_scroll_sync,
        notes_spellcheck: state.notes_spellcheck,
        notes_ai: state.notes_ai_enabled,
        check_for_updates: state.check_for_updates,
        git_status_in_tree: state.git_status_in_tree,
        show_hidden_files: state.show_hidden_files,
        compact_folders: state.compact_folders,
        auto_reveal_in_tree: state.auto_reveal_in_tree,
        problem_lens_enabled: state.problem_lens_enabled,
        save_on_focus_loss: state.save_on_focus_loss,
        smooth_caret: state.smooth_caret,
        smooth_scrolling: state.smooth_scrolling,
        semantic_highlighting: state.semantic_highlighting,
        format_on_save: state.format_on_save,
        reload_dms_plugins: state.reload_dms_plugins,
        autosave_interval_secs: state.autosave_interval_secs,
        tab_limit: state.tab_limit,
        lsp_enabled: state.lsp_enabled,
        rust_analyzer_low_memory: state.rust_analyzer_low_memory,
        copilot_inline_enabled: state.copilot_inline_enabled,
        chat_mode: state.chat_mode,
        chat_panel_width: state.chat_panel_width,
        problems_panel_height: state.problems_panel_height,
        references_panel_height: state.references_panel_height,
        dock_height: state.dock_height,
        tab_size: state.tab_size,
        show_line_numbers: state.show_line_numbers,
        word_wrap: state.word_wrap,
        bracket_pair_colorization: state.bracket_pair_colorization,
        qmlls_ini_offered: state.qmlls_ini_offered.clone(),
        inlay_hints_disabled_languages: state.inlay_hints_disabled_languages.clone(),
        shortcuts: state.keymap.to_settings(),
    });
}

/// Builds the persisted-session shape (`session::Session`) from the live
/// `State` — the inverse of `restore_session`. `TabKey::Search`/`TabKey::Chat`/`TabKey::History`
/// and untitled scratch buffers (`EditorState.document.path().is_none()`)
/// are never recorded — see `session::Session`'s doc for why.
pub(super) fn capture_session(state: &State) -> session::Session {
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
            OpenTab::History(_) => None,
        })
        .collect();
    let active_tab = state.active_tab.as_ref().and_then(|active| match active {
        TabKey::File(path) => open_tabs.iter().position(|t| !t.is_diff && &t.path == path),
        TabKey::Diff(path) => open_tabs.iter().position(|t| t.is_diff && &t.path == path),
        TabKey::History(_) | TabKey::Search | TabKey::Chat => None,
    });
    session::Session {
        open_tabs,
        active_tab,
        sidebar_width: state.sidebar_width,
        split_primary_width: state.split_primary_width,
        sidebar_collapsed: state.sidebar_collapsed,
        collapsed_dirs: state.collapsed_dirs.iter().cloned().collect(),
        problems_panel_open: state.problems_panel_open,
        chat_mode: settings::chat_mode_key(state.chat_mode).to_string(),
        chat_tab_open: state.chat_tab_open,
        chat_tab_active: state.active_tab == Some(TabKey::Chat),
        last_find_query: state.last_find_query.clone(),
        task_command: state.tasks.input.clone(),
    }
}

/// The single place any tab/sidebar/panel layout change gets persisted
/// (`session::save`), keyed by `state.root` — same shape as
/// `persist_settings`. A no-op with no project open (`state.root` is
/// meaningless then) or while `restore_session` is actively re-opening tabs
/// (`state.restoring_session`), so restoring a session can't stomp the very
/// file it's mid-read from with a partially-restored snapshot.
pub(super) fn persist_session(state: &State) {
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
pub(super) fn restore_session(state: &mut State) {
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
    state.tasks.input = session.task_command;
    state.restoring_session = false;
}
