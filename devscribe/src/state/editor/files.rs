//! Go to line, saving, and the widget ids the editor scrollables use.

use super::*;

/// Moves the active file's cursor to the start of `line` (1-based, clamped
/// to the document's own line count) and scrolls it into view — the
/// palette's `:N` syntax (`filtered_palette_entries`) and `Ctrl+G`'s job.
pub fn goto_line(state: &mut State, line: usize) -> iced::Task<Message> {
    let font_size = state.editor_font_size;
    let word_wrap = state.word_wrap;
    let Some(path) = active_file_path(state) else {
        return iced::Task::none();
    };
    let Some(editor) = find_editor_mut(state, &path) else {
        return iced::Task::none();
    };
    let target = line.saturating_sub(1).min(editor.document.line_count().saturating_sub(1));
    editor.cursor = CursorPos { line: target, col: 0 };
    editor.selection_anchor = None;
    center_line_in_viewport(editor, font_size, word_wrap, target)
}

/// `⌘S` / palette "Save File". An untitled buffer (`document.path()` still
/// `None`) has nothing to write to yet, so this kicks off `save_file_as`
/// (the native Save As dialog) instead of calling `document.save()` — which
/// would just produce its existing "document has no path" error.
pub fn save_current_file(state: &mut State) -> iced::Task<Message> {
    // Land any deferred reparse/diff/`didChange` first, so what gets written
    // and what the diff and the language server think was written agree.
    flush_pending_edits(state);
    let Some(path) = active_file_path(state) else {
        return iced::Task::none();
    };
    let Some(editor) = find_editor_mut(state, &path) else {
        return iced::Task::none();
    };
    if editor.document.path().is_none() {
        return save_file_as(state, path);
    }
    let name = editor
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match editor.save() {
        Ok(()) => {
            push_toast(state, ToastKind::Success, format!("Saved {name}"));
            refresh_changed_files(state);
        }
        Err(err) => push_toast(state, ToastKind::Error, format!("Couldn't save {name}: {err}")),
    }
    iced::Task::none()
}

/// Triggers the native "Save As" dialog for the tab currently keyed by
/// `old_path`, defaulting to the project root and the tab's current
/// (possibly-synthetic-untitled) name — same `Task::perform`-wrapped
/// async-fn shape as `pick_folder`/`save_file_as`'s sibling, the
/// welcome-screen work's folder picker.
pub fn save_file_as(state: &State, old_path: PathBuf) -> iced::Task<Message> {
    let name = old_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = state.root.clone();
    iced::Task::perform(save_file_dialog(dir, name), move |chosen| Message::SaveAsResult(old_path, chosen))
}

pub async fn save_file_dialog(dir: PathBuf, name: String) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_directory(dir)
        .set_file_name(name)
        .save_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

/// Saves every dirty open `File` tab — the "Save on focus loss" toggle's
/// handler. Deliberately separate from `save_current_file` rather than
/// looping it over every path: saving 5 files shouldn't stack 5 "Saved x"
/// toasts, so successes are collapsed into one summary toast and only
/// failures (rare — permission errors, a file deleted out from under an
/// open tab) get their own.
pub fn save_all_dirty_files(state: &mut State) {
    // Untitled buffers are deliberately skipped here, not just "no path
    // means save() would error" — this fires on a window-focus-loss
    // background event, and popping a blocking native Save As dialog the
    // moment the user alt-tabs away would be a genuinely bad surprise, not
    // just a missed save. They're saved (via the dialog) whenever the user
    // explicitly asks, same as any other dirty file.
    flush_pending_edits(state);
    let dirty_paths: Vec<PathBuf> = state
        .open_tabs
        .iter()
        .filter_map(|t| match t {
            OpenTab::File(editor) if editor.document.is_dirty() && editor.document.path().is_some() => {
                Some(editor.path.clone())
            }
            _ => None,
        })
        .collect();
    if dirty_paths.is_empty() {
        return;
    }

    let mut saved = 0usize;
    let mut errors: Vec<String> = Vec::new();
    for path in &dirty_paths {
        let Some(editor) = find_editor_mut(state, path) else {
            continue;
        };
        match editor.save() {
            Ok(()) => saved += 1,
            Err(err) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                errors.push(format!("{name}: {err}"));
            }
        }
    }

    if saved > 0 {
        refresh_changed_files(state);
        let summary = if saved == 1 { "Saved 1 file".to_string() } else { format!("Saved {saved} files") };
        push_toast(state, ToastKind::Success, summary);
    }
    for err in errors {
        push_toast(state, ToastKind::Error, format!("Couldn't save {err}"));
    }
}

/// A stable id for the in-file find widget's search box, so `update()` can
/// focus it the moment Ctrl+F opens it.
pub fn find_query_id() -> iced::widget::Id {
    iced::widget::Id::new("find-query")
}

/// A stable id for the primary pane's editor scroll area, so `find_step` can
/// scroll a Find match into view — same pattern as `find_query_id`. Find
/// only ever operates on the primary pane, so this is the one fixed id for
/// it; the split pane (when open) gets its own, `split_editor_scroll_id`.
pub fn editor_scroll_id() -> iced::widget::Id {
    iced::widget::Id::new("editor-scroll-area")
}

/// The split pane's own version of `editor_scroll_id` — distinct so the two
/// panes' `scrollable`s (and `scroll_cursor_into_view`'s `scroll_to` calls)
/// never fight over one widget id when both are showing at once.
pub fn split_editor_scroll_id() -> iced::widget::Id {
    iced::widget::Id::new("split-editor-scroll-area")
}

/// A solo window's own version of `editor_scroll_id` — suffixed with the
/// window id, unlike the two fixed strings above, since there's exactly one
/// primary and one split pane but any number of solo windows at once.
pub fn solo_editor_scroll_id(id: iced::window::Id) -> iced::widget::Id {
    iced::widget::Id::from(format!("solo-editor-scroll-area-{id:?}"))
}

/// A stable id for the Markdown preview's scroll area, one per pane — same
/// per-pane-id pattern as `editor_scroll_id`/`split_editor_scroll_id`.
/// `handle_markdown_link` snaps this to a heading's `MarkdownHeading::offset`
/// to resolve `#anchor` links and table-of-contents clicks.
pub fn markdown_scroll_id(pane: Pane) -> iced::widget::Id {
    match pane {
        Pane::Primary => iced::widget::Id::new("markdown-scroll-area"),
        Pane::Split => iced::widget::Id::new("split-markdown-scroll-area"),
        // Suffixed with the window id (unlike the fixed strings above)
        // because there can be any number of these at once, unlike the one
        // Primary and one Split pane the main window ever has.
        Pane::Solo(id) => iced::widget::Id::from(format!("solo-markdown-scroll-area-{id:?}")),
    }
}
