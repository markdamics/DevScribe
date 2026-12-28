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
    if state.format_on_save
        && let Some(task) = request_format(state, &path, true)
    {
        return task;
    }
    save_file_now(state, &path);
    iced::Task::none()
}

/// Saves the open buffer for `path`, unless the file changed on disk since
/// it was loaded: then nothing is written, and the user is asked which
/// version to keep. Returns whether it was saved.
pub fn save_file_now(state: &mut State, path: &Path) -> bool {
    if find_editor_mut(state, path).is_some_and(EditorState::changed_on_disk) {
        open_disk_conflict(state, path);
        return false;
    }
    write_file(state, path)
}

/// Writes the open buffer for `path` to disk whatever is there now, with a
/// toast either way. Returns whether that worked.
pub fn write_file(state: &mut State, path: &Path) -> bool {
    follow_save_rules(state, path, false);
    let Some(editor) = find_editor_mut(state, path) else {
        return false;
    };
    let name = editor
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match editor.save() {
        Ok(()) => {
            push_toast(state, ToastKind::Success, format!("Saved {name}"));
            refresh_changed_files(state);
            true
        }
        Err(err) => {
            push_toast(state, ToastKind::Error, format!("Couldn't save {name}: {err}"));
            false
        }
    }
}

/// The background work for files that were just opened or saved: running
/// their checker, and reloading the DMS plugins they're part of. Run after
/// every `update`.
pub(in crate::state) fn after_save_tasks(state: &mut State) -> Option<iced::Task<Message>> {
    use devscribe_core::{desktop_project, file_check::Checker};
    let mut tasks = Vec::new();
    let mut plugins = std::collections::BTreeSet::new();
    for tab in &mut state.open_tabs {
        let OpenTab::File(editor) = tab else { continue };
        if std::mem::take(&mut editor.just_saved) && state.reload_dms_plugins {
            plugins.extend(desktop_project::plugin_with(&editor.path, &state.root));
        }
        if std::mem::take(&mut editor.needs_check)
            && editor.document.path().is_some()
            && let Some(checker) = Checker::find(&editor.path, &editor.document.text().to_string())
        {
            let path = editor.path.clone();
            let checked = path.clone();
            tasks.push(
                iced_runtime::task::blocking(move |mut sender| {
                    let _ = sender.try_send(checker.run(&path));
                })
                .map(move |problems| Message::FileChecked(checked.clone(), problems)),
            );
        }
    }
    for id in plugins {
        let plugin = id.clone();
        tasks.push(
            iced_runtime::task::blocking(move |mut sender| {
                let _ = sender.try_send(desktop_project::reload_plugin(&plugin));
            })
            .map(move |result| Message::PluginReloaded(id.clone(), result)),
        );
    }
    (!tasks.is_empty()).then(|| iced::Task::batch(tasks))
}

/// Formats `path` with the project's own Prettier or Biome if it uses one,
/// and else asks the language server to ("Format Document", or
/// format on save when `save_after`). `None` if no server is ready for the
/// file, so the caller can fall back (save straight away, or say why
/// nothing happened). With `save_after`, the returned task fires
/// `Message::FormatSaveTimeout` after `FORMAT_ON_SAVE_TIMEOUT`, so the file
/// is still saved if the server never answers.
pub fn request_format(state: &mut State, path: &Path, save_after: bool) -> Option<iced::Task<Message>> {
    if let Some(formatter) = devscribe_core::formatter::Formatter::find(path, &state.root) {
        return run_formatter(state, path, formatter, save_after);
    }
    if !lsp_ready_for(state, path) {
        return None;
    }
    // The server must format the text on screen, not what it last heard.
    flush_pending_edits(state);
    let uri = lsp_uri(path)?;
    let editor = find_editor(state, path)?;
    let tab_size = u32::from(editor.indent_width(state.tab_size).max(1));
    let edit_seq = editor.edit_seq();
    let insert_spaces = match editor.config.indent_style {
        Some(style) => style == devscribe_core::editorconfig::IndentStyle::Space,
        None => !indents_with_tabs(&editor.document),
    };
    lsp_sender_for(state, path)?
        .try_send(LspCommand::Formatting { uri, tab_size, insert_spaces })
        .ok()?;
    find_editor_mut(state, path)?.format_request = Some(FormatRequest { edit_seq, save_after });
    if !save_after {
        return Some(iced::Task::none());
    }
    Some(format_timeout(path, edit_seq))
}

/// Saves the file without formatting if the formatter takes too long.
fn format_timeout(path: &Path, edit_seq: u64) -> iced::Task<Message> {
    let path = path.to_path_buf();
    iced_runtime::task::blocking(move |mut sender| {
        std::thread::sleep(FORMAT_ON_SAVE_TIMEOUT);
        let _ = sender.try_send(());
    })
    .map(move |()| Message::FormatSaveTimeout { path: path.clone(), edit_seq })
}

fn run_formatter(
    state: &mut State,
    path: &Path,
    formatter: devscribe_core::formatter::Formatter,
    save_after: bool,
) -> Option<iced::Task<Message>> {
    let editor = find_editor_mut(state, path)?;
    let edit_seq = editor.edit_seq();
    editor.format_request = Some(FormatRequest { edit_seq, save_after });
    let text = editor.document.text().to_string();
    let (path, name) = (path.to_path_buf(), formatter.name);
    let timeout = if save_after { format_timeout(&path, edit_seq) } else { iced::Task::none() };
    let run = iced_runtime::task::blocking(move |mut sender| {
        let edits = formatter.run(&text).map(|formatted| devscribe_core::formatter::edits_between(&text, &formatted));
        let _ = sender.try_send(edits);
    })
    .map(move |result| Message::FormatterFinished { path: path.clone(), name, result });
    Some(iced::Task::batch([run, timeout]))
}

/// The project's formatter is done with `path`.
pub fn formatter_finished(state: &mut State, path: &Path, name: &str, result: Result<Vec<lsp::TextEdit>, String>) {
    match result {
        Ok(edits) => apply_formatting(state, path, Some(edits)),
        Err(error) => {
            let Some(request) = find_editor_mut(state, path).and_then(|editor| editor.format_request.take()) else {
                return;
            };
            push_toast(state, ToastKind::Warning, format!("{name}: {error}"));
            if request.save_after {
                save_file_now(state, path);
            }
        }
    }
}

/// Applies a `LspEvent::Formatted` reply to the buffer that asked for it,
/// then saves it if this was a format-on-save.
pub fn apply_formatting(state: &mut State, path: &Path, edits: Option<Vec<lsp::TextEdit>>) {
    let Some(editor) = find_editor_mut(state, path) else {
        return;
    };
    let Some(request) = editor.format_request.take() else {
        return;
    };
    // Edits are positions in the text the request was made for; anything
    // typed since would make them land in the wrong places.
    let current = request.edit_seq == editor.edit_seq();
    let changed = match &edits {
        Some(edits) if current && !edits.is_empty() => editor.apply_text_edits(edits),
        _ => false,
    };
    if changed {
        mark_edited(state, path);
    }
    if request.save_after {
        flush_pending_edits(state);
        save_file_now(state, path);
    } else if !current {
        push_toast(state, ToastKind::Warning, "File changed while formatting \u{2014} try again");
    } else if edits.is_none() {
        push_toast(state, ToastKind::Warning, "The language server can't format this file");
    } else if !changed {
        push_toast(state, ToastKind::Success, "Already formatted");
    }
}

/// `FORMAT_ON_SAVE_TIMEOUT` ran out: save the file as it is, unless the
/// reply already arrived (and saved it) or a newer request replaced it.
pub fn format_save_timed_out(state: &mut State, path: &Path, edit_seq: u64) {
    let Some(editor) = find_editor_mut(state, path) else {
        return;
    };
    if editor.format_request != Some(FormatRequest { edit_seq, save_after: true }) {
        return;
    }
    editor.format_request = None;
    push_toast(state, ToastKind::Warning, "Formatter didn't answer \u{2014} saved without formatting");
    save_file_now(state, path);
}

/// Whether the file is indented with tabs rather than spaces, judged from
/// its first few hundred indented lines — the formatter is asked to keep
/// whichever the file already uses.
fn indents_with_tabs(document: &Document) -> bool {
    let (mut tabs, mut spaces) = (0usize, 0usize);
    for line in 0..document.line_count().min(400) {
        match document.text().line(line).chars().next() {
            Some('\t') => tabs += 1,
            Some(' ') => spaces += 1,
            _ => {}
        }
    }
    tabs > spaces
}

/// Triggers the native "Save As" dialog for the tab currently keyed by
/// `old_path`, defaulting to the project root and the tab's current
/// (possibly-synthetic-untitled) name — same `Task::perform`-wrapped
/// async-fn shape as `pick_folder`/`save_file_as`'s sibling, the
/// welcome-screen work's folder picker.
pub fn save_file_as(state: &State, old_path: PathBuf) -> iced::Task<Message> {
    let name = old_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = if state.app_mode == AppMode::Markdown {
        notes_dialog_dir(state).unwrap_or_default()
    } else {
        state.root.clone()
    };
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
        // Nobody asked for this save, so don't put a dialog in their way.
        if editor.changed_on_disk() {
            notify_disk_conflict(state, path);
            continue;
        }
        follow_save_rules(state, path, true);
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
