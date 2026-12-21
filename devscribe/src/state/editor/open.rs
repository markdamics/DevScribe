//! Looking up, opening and reloading editors, and the active theme/palette.

use super::*;

/// The `Pane` a `Message` should be treated as coming from, for
/// `enter_solo_view`/`exit_solo_view` to bracket around it — every variant
/// `EditorCanvas`/the breadcrumb bar/the Markdown preview tag with one at
/// publish time (see `Pane`'s own doc comment). Everything else (which is
/// most messages) returns `None`, so `pub fn update`'s wrapping is a no-op
/// for them, same as before this existed.
pub fn message_pane(message: &Message) -> Option<Pane> {
    match *message {
        Message::EditorInsertText { pane, .. }
        | Message::EditorTypeChar { pane, .. }
        | Message::EditorBackspace { pane }
        | Message::EditorDelete { pane }
        | Message::EditorIndent { pane }
        | Message::EditorDedent { pane }
        | Message::EditorToggleComment { pane }
        | Message::EditorMove { pane, .. }
        | Message::EditorClick { pane, .. }
        | Message::EditorSelectWord { pane, .. }
        | Message::EditorSelectLine { pane, .. }
        | Message::EditorSelectAll { pane }
        | Message::EditorUndo { pane }
        | Message::EditorRedo { pane }
        | Message::EditorCopy { pane }
        | Message::EditorCut { pane }
        | Message::EditorPaste { pane }
        | Message::EditorPasteWithText { pane, .. }
        | Message::EditorScrolled { pane, .. }
        | Message::MarkdownToggleTextMode { pane }
        | Message::MarkdownToggleToc { pane }
        | Message::OpenMarkdownLink { pane, .. }
        | Message::ToggleFold { pane, .. }
        | Message::ResolveConflict { pane, .. }
        | Message::RunTest { pane, .. }
        | Message::FoldAtCursor { pane }
        | Message::UnfoldAtCursor { pane } => Some(pane),
        _ => None,
    }
}

pub fn find_editor<'a>(state: &'a State, path: &Path) -> Option<&'a EditorState> {
    state.open_tabs.iter().find_map(|t| match t {
        OpenTab::File(editor) if editor.path == path => Some(editor.as_ref()),
        _ => None,
    })
}

pub fn find_editor_mut<'a>(state: &'a mut State, path: &Path) -> Option<&'a mut EditorState> {
    state.open_tabs.iter_mut().find_map(|t| match t {
        OpenTab::File(editor) if editor.path == path => Some(editor.as_mut()),
        _ => None,
    })
}

/// Rebuilds `path`'s open `EditorState` from its on-disk content, the same
/// way opening the file fresh would (`open_or_focus_file`) — highlights/undo
/// history/etc. all come along consistently rather than being patched
/// piecemeal. A no-op if `path` isn't open as a tab or can't be read.
/// Unconditional: callers that must not clobber in-progress local edits
/// (see `reload_editor_from_disk`) check `is_dirty()` themselves first.
pub fn rebuild_editor_from_disk(state: &mut State, path: &Path) {
    if let Some(Ok(document)) = find_editor(state, path).map(|editor| editor.document.reread()) {
        replace_document(state, path, document);
    }
}

/// Starts `path`'s open editor over with `document`, keeping its view.
pub(super) fn replace_document(state: &mut State, path: &Path, document: Document) {
    if let Some(editor) = find_editor_mut(state, path) {
        // The user's chosen view (Markdown source vs. preview, JSON text vs.
        // tree, TOC panel) is a property of the tab, not of the file's
        // content — carry it across the rebuild instead of letting
        // `EditorState::new` snap it back to the defaults.
        let markdown_text_mode = editor.markdown_text_mode;
        let markdown_toc_open = editor.markdown_toc_open;
        let json_text_mode = editor.json_text_mode;
        let view = editor.view_snapshot();
        *editor = EditorState::new(document, path.to_path_buf());
        editor.refresh_config();
        editor.restore_view(view);
        editor.markdown_text_mode = markdown_text_mode;
        editor.markdown_toc_open = markdown_toc_open;
        editor.json_text_mode = json_text_mode;
    }
    send_did_change_for(state, path);
    recompute_diff_for(state, path);
}

/// Reloads an open, *unmodified* buffer's content from disk after
/// `Message::FilesChanged` reports an external change to `path`. A dirty
/// buffer is left alone rather than clobbering in-progress local edits, with
/// a toast offering to sort it out (`notify_disk_conflict`).
///
/// Also a no-op when the file on disk already matches the buffer — most
/// commonly the watcher echoing DevScribe's own save back at it. Rebuilding
/// there would gain nothing and would throw away the cursor, scroll
/// position, and undo history the user just saved from.
pub fn reload_editor_from_disk(state: &mut State, path: &Path) {
    let Some(editor) = find_editor_mut(state, path) else {
        return;
    };
    if editor.document.is_dirty() {
        if editor.changed_on_disk() {
            notify_disk_conflict(state, path);
        }
        return;
    }
    if let Ok(on_disk) = editor.document.reread()
        && on_disk.text() == editor.document.text()
    {
        // It may have been converted to another encoding.
        editor.document.copy_encoding(&on_disk);
        return;
    }
    rebuild_editor_from_disk(state, path);
}

/// The Changes panel's "Discard changes" confirm step — restores `path`'s
/// working-tree content via `Repo::discard_file`, then brings any open tab
/// and the diff/Changes views back in step with the result. Unlike
/// `reload_editor_from_disk`, this always overwrites an open buffer
/// regardless of its dirty state: discarding is the explicit, destructive
/// action the user just confirmed, not an incidental external change to
/// tiptoe around.
pub fn discard_change(state: &mut State, path: PathBuf) {
    state.pending_discard = None;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Some(kind) = state.changed_files.iter().find(|e| e.path == path).map(|e| e.kind) else {
        return;
    };
    let result = match kind {
        // Not in `HEAD`, so there would be no way back from deleting it.
        ChangeKind::Added | ChangeKind::Untracked => Some(move_to_trash(&path)),
        ChangeKind::Modified | ChangeKind::Deleted | ChangeKind::Conflicted => {
            state.repo.as_ref().map(|repo| repo.discard_file(&path, kind).map_err(|err| err.to_string()))
        }
    };
    match result {
        Some(Ok(())) => {
            if path.exists() {
                rebuild_editor_from_disk(state, &path);
            } else {
                let key = TabKey::File(path.clone());
                if state.open_tabs.iter().any(|t| t.key() == key) {
                    close_tab(state, &key);
                }
            }
            refresh_changed_files(state);
            push_flash(state, format!("REVERTED // {}", name.to_uppercase()));
        }
        Some(Err(err)) => push_toast(state, ToastKind::Error, format!("Couldn't revert {name}: {err}")),
        None => {}
    }
}

/// The active tab's `EditorState`, if the active tab is a `File`.
pub fn active_editor(state: &State) -> Option<&EditorState> {
    find_editor(state, &active_file_path(state)?)
}

/// The DMS wallpaper scheme the palette should follow right now: `Some`
/// only while the "Follow wallpaper" setting is on *and* a scheme has been
/// read. With either missing, everything falls back to the app's own
/// theme mode/accent settings.
pub fn active_wallpaper(state: &State) -> Option<&devscribe_core::wallpaper::WallpaperScheme> {
    state.wallpaper_scheme.as_ref().filter(|_| state.follow_wallpaper)
}

/// `(theme_mode, accent, custom_accent, high_contrast)` — `state.theme_preview`
/// when the settings panel is live-previewing a change, else the committed
/// settings. The single source every `active_palette` call (and so every
/// `view()` in the app) reads, so a hovered swatch previews everywhere at
/// once rather than just inside the settings panel itself (roadmap item 11).
/// While following the wallpaper, the mode is DMS's, whatever either of
/// those says.
pub fn active_theme(state: &State) -> (ThemeMode, Accent, Option<(u8, u8, u8)>, bool) {
    let (mode, accent, custom, high_contrast) = match state.theme_preview {
        Some(preview) => (preview.theme_mode, preview.accent, preview.custom_accent, preview.high_contrast),
        None => (state.theme_mode, state.accent, state.custom_accent, state.high_contrast),
    };
    let mode = active_wallpaper(state).map_or(mode, |scheme| scheme.mode);
    (mode, accent, custom, high_contrast)
}

/// The resolved `Palette` for whatever `active_theme` currently says —
/// every `view()` function should call this rather than
/// `devscribe_core::theme::palette(state.theme_mode, state.accent)`
/// directly, or it won't pick up a live preview (roadmap item 11).
///
/// Following the wallpaper slots in after the syntax theme (so it replaces
/// the editor background/tab/status colors a scheme like Osaka sets) and
/// moves the high-contrast pass after itself, or the wallpaper's own text
/// and border colors would undo it.
pub fn active_palette(state: &State) -> theme::Palette {
    use devscribe_core::wallpaper;
    let (mode, accent, custom, high_contrast) = active_theme(state);
    let scheme = active_wallpaper(state);
    let p = theme::palette_custom(mode, accent, custom);
    let p = if high_contrast && scheme.is_none() { theme::apply_high_contrast(p) } else { p };
    let mut themed = theme::apply_syntax_theme(p, mode, state.syntax_theme);
    if !state.syntax_theme_background {
        themed.editor_bg = p.editor_bg;
    }
    if let Some(scheme) = scheme {
        let roles = scheme.roles(mode);
        themed = wallpaper::apply_wallpaper(themed, roles, mode);
        if state.wallpaper_syntax
            && let Some(terminal) = scheme.terminal(mode)
        {
            themed = wallpaper::apply_wallpaper_syntax(themed, roles, terminal);
        }
        if high_contrast {
            themed = theme::apply_high_contrast(themed);
        }
    }
    theme::apply_popup_tokens(themed)
}

/// Every currently open `File` tab's path — used to replay `didOpen` for all
/// of them once the LSP server becomes ready (it may become ready after
/// files were already opened).
pub fn open_file_paths(state: &State) -> Vec<PathBuf> {
    state
        .open_tabs
        .iter()
        .filter_map(|t| match t {
            OpenTab::File(editor) => Some(editor.path.clone()),
            _ => None,
        })
        .collect()
}

/// Opens `path` as a `File` tab, or focuses it if already open — in the
/// focused pane when the editor is split (see `show_tab`). Shared by
/// `SelectFile`, `SearchResultSelected`, and the palette's file-open entries
/// — this is what makes opening a second file additive instead of a
/// replace.
pub fn open_or_focus_file(state: &mut State, path: PathBuf) {
    if !open_file_tab(state, &path) {
        return;
    }
    let key = TabKey::File(path);
    show_tab(state, key.clone());
    touch_tab_mru(state, &key);
    enforce_tab_limit(state);
    persist_session(state);
}

/// Opens `path` with the cursor at `pos`, scrolled into view. Whatever list
/// this was picked from stays open: going through several entries one after
/// another is the common case.
pub fn jump_to_location(state: &mut State, path: PathBuf, pos: CursorPos) -> iced::Task<Message> {
    open_or_focus_file(state, path.clone());
    if let Some(editor) = find_editor_mut(state, &path) {
        // The list can be older than the file.
        let line = pos.line.min(editor.document.line_count().saturating_sub(1));
        editor.click(line, pos.col.min(editor.document.line_len_chars(line)), false);
    }
    scroll_cursor_into_view(state, leader_pane(state))
}

/// The "make sure it has a tab" half of `open_or_focus_file`, without
/// showing it in any pane. Returns whether `path` is now open as a tab.
pub(super) fn open_file_tab(state: &mut State, path: &Path) -> bool {
    // The Notes window keeps Markdown tabs only.
    if state.app_mode == AppMode::Markdown && !is_markdown_path(path) {
        open_non_markdown_externally(state, path);
        return false;
    }
    let key = TabKey::File(path.to_path_buf());
    if state.open_tabs.iter().any(|t| t.key() == key) {
        return true;
    }
    let Ok(editor) = EditorState::open(path) else {
        return false;
    };
    state.open_tabs.push(OpenTab::File(Box::new(editor)));
    // Not while restoring a session at startup — every restored tab
    // goes through this same "not already open" branch in one tight
    // loop, and none of them should animate in; only a tab opened by a
    // live `Message` during this session should.
    if !state.restoring_session {
        state.tab_opening.insert(key, Instant::now());
    }
    send_did_open_for(state, path);
    send_copilot_did_open_for(state, path);
    recompute_diff_for(state, path);
    true
}

/// Opens `path` as a `File` tab if it isn't one already, same as
/// `open_or_focus_file`'s "ensure it's open" half — but never touches
/// `active_tab`. Used by `apply_rename`: a workspace-wide rename routinely
/// touches files the user never opened (or has open in neither pane), and
/// jumping the primary pane to each one in turn as its edit lands would
/// yank focus away from wherever the user actually is mid-rename.
pub fn ensure_file_open(state: &mut State, path: &Path) {
    let key = TabKey::File(path.to_path_buf());
    if state.open_tabs.iter().any(|t| t.key() == key) {
        return;
    }
    if let Ok(editor) = EditorState::open(path) {
        state.open_tabs.push(OpenTab::File(Box::new(editor)));
        send_did_open_for(state, path);
        send_copilot_did_open_for(state, path);
        recompute_diff_for(state, path);
    }
}

/// Applies a `LspEvent::RenameResult`'s edits, one file at a time —
/// opening each as a tab first if needed (`ensure_file_open`) since a
/// project-wide rename routinely touches files well outside whatever's
/// currently open. Each file's edits land as that file's own single undo
/// step (`EditorState::apply_text_edits`); nothing is auto-saved, so the
/// user reviews (and can undo) each touched file same as any other edit —
/// consistent with this app's "save is explicit" model everywhere else.
/// Reports how many files actually changed via a toast, since a rename
/// that silently touches several files scattered across the tree would
/// otherwise be invisible.
pub fn apply_rename(state: &mut State, edits: Vec<(lsp::Url, Vec<lsp::TextEdit>)>) {
    if edits.is_empty() {
        push_toast(state, ToastKind::Warning, "Rename found nothing to change");
        return;
    }
    let mut changed = 0usize;
    for (uri, text_edits) in edits {
        let Ok(path) = uri.to_file_path() else { continue };
        ensure_file_open(state, &path);
        if find_editor_mut(state, &path).is_some_and(|editor| editor.apply_text_edits(&text_edits)) {
            changed += 1;
            mark_edited(state, &path);
        }
    }
    if changed > 0 {
        push_toast(
            state,
            ToastKind::Success,
            format!("Renamed across {changed} file{}", if changed == 1 { "" } else { "s" }),
        );
    } else {
        push_toast(state, ToastKind::Warning, "Rename found nothing to change");
    }
}
