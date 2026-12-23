//! Not losing work: the "save changes?" question before anything with
//! unsaved edits closes, the choice when a file changed on disk underneath
//! them, and recovering what a crash left unsaved. The dialogs themselves
//! are in `ui::safety_prompts`.

use super::*;
use crate::recovery;

/// Something about to happen that would take open buffers with it.
#[derive(Debug, Clone)]
pub enum CloseAction {
    Tabs(Vec<TabKey>),
    Window,
    Project,
    /// Replacing this window's project with another one.
    OpenProject(PendingProjectOpen),
    /// The other project finished loading, and there are edits made since.
    ShowLoadedProject(Box<LoadedProject>),
}

/// The "Save changes?" dialog, with the tabs it is about.
#[derive(Debug, Clone)]
pub struct ClosePrompt {
    pub action: CloseAction,
    pub unsaved: Vec<PathBuf>,
}

/// The "changed on disk" dialog.
#[derive(Debug, Clone)]
pub struct DiskConflict {
    pub path: PathBuf,
    /// What "Compare" shows, once asked for: disk against buffer.
    pub comparison: Option<Vec<CompareRow>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompareRow {
    Line(DiffLineKind, String),
    /// Unchanged lines left out.
    Gap,
}

/// Unchanged lines shown around each change in the comparison.
const COMPARE_CONTEXT: usize = 2;
/// The dialog is for telling two versions apart, not for reading them.
const COMPARE_MAX_ROWS: usize = 400;

/// Whether one of this module's dialogs is open. They need an answer, so
/// keys meant for the editor behind them are dropped (see `blocked_by_modal`).
pub fn safety_prompt_open(state: &State) -> bool {
    state.close_prompt.is_some() || state.disk_conflict.is_some() || state.recovery_offer.is_some()
}

/// Whether `message` is something the user did to the editor behind an open
/// dialog, e.g. by going on typing.
pub fn blocked_by_modal(message: &Message) -> bool {
    match message {
        Message::EditorScrolled { .. } => false,
        Message::EditorSave
        | Message::MdSaveAs
        | Message::CloseTab(_)
        | Message::CloseActiveTab
        | Message::CloseOtherTabs
        | Message::TogglePalette
        | Message::LeaderStart
        | Message::LeaderKey(_)
        | Message::NavKey(_) => true,
        _ => matches!(message_pane(message), Some(Pane::Primary | Pane::Split)),
    }
}

/// Escape, or a click next to the dialog: always the answer that changes
/// nothing. Returns whether there was a dialog to dismiss.
pub fn dismiss_safety_prompt(state: &mut State) -> bool {
    if state.disk_conflict.take().is_some() {
        return true;
    }
    if let Some(prompt) = state.close_prompt.take() {
        if matches!(prompt.action, CloseAction::ShowLoadedProject(_)) {
            state.loading_project = None;
            state.pending_solo_open = None;
            state.pending_open_files.clear();
        }
        return true;
    }
    // Leaves the backups where they are, to be offered again next time.
    state.recovery_offer.take().is_some()
}

/// The tabs `action` would close that have unsaved work in them.
fn unsaved_tabs(state: &State, action: &CloseAction) -> Vec<PathBuf> {
    state
        .open_tabs
        .iter()
        .filter_map(|tab| match tab {
            OpenTab::File(editor) if editor.has_unsaved_work() => Some(editor.path.clone()),
            _ => None,
        })
        .filter(|path| match action {
            CloseAction::Tabs(keys) => keys.iter().any(|k| matches!(k, TabKey::File(p) if p == path)),
            _ => true,
        })
        .collect()
}

/// Goes ahead with `action`, unless that would lose work: then it asks first.
pub fn request_close(state: &mut State, action: CloseAction) -> iced::Task<Message> {
    // A newer request replaces one still waiting on a Save As dialog.
    state.close_after_save = None;
    let unsaved = unsaved_tabs(state, &action);
    if unsaved.is_empty() {
        return perform_close(state, action);
    }
    state.close_prompt = Some(ClosePrompt { action, unsaved });
    iced::Task::none()
}

/// `request_close` for one tab, unless it's pinned.
pub fn request_close_tab(state: &mut State, key: &TabKey) -> iced::Task<Message> {
    if is_tab_pinned(state, key) {
        close_tab_unless_pinned(state, key);
        return iced::Task::none();
    }
    request_close(state, CloseAction::Tabs(vec![key.clone()]))
}

fn perform_close(state: &mut State, action: CloseAction) -> iced::Task<Message> {
    match action {
        CloseAction::Tabs(keys) => {
            for key in keys {
                close_tab(state, &key);
            }
        }
        CloseAction::Window => {
            state.closing = true;
            if let Some(id) = state.main_window_id {
                return iced::window::close(id);
            }
        }
        CloseAction::Project => close_project(state),
        CloseAction::OpenProject(PendingProjectOpen::Recent(path)) => return start_loading_project(state, path, false),
        CloseAction::OpenProject(PendingProjectOpen::Folder(path, init_git)) => {
            return start_loading_project(state, path, init_git);
        }
        CloseAction::ShowLoadedProject(loaded) => {
            apply_loaded_project(state, *loaded);
            for path in std::mem::take(&mut state.pending_open_files) {
                open_or_focus_file(state, path);
            }
            if let Some(path) = state.pending_solo_open.take() {
                return open_in_new_window(state, path);
            }
        }
    }
    iced::Task::none()
}

/// "Don't save".
pub fn close_without_saving(state: &mut State) -> iced::Task<Message> {
    let Some(ClosePrompt { action, unsaved }) = state.close_prompt.take() else {
        return iced::Task::none();
    };
    // The tabs stay on screen until the other project has loaded; take the
    // edits out now, so that's not asked about again.
    if matches!(action, CloseAction::OpenProject(_)) {
        for path in unsaved {
            rebuild_editor_from_disk(state, &path);
            if find_editor(state, &path).is_some_and(EditorState::has_unsaved_work) {
                close_tab(state, &TabKey::File(path));
            }
        }
    }
    perform_close(state, action)
}

/// "Save": saves everything `action` would lose, then goes ahead with it.
/// Stops at the first file that can't be saved. An untitled buffer needs a
/// name first, so its Save As dialog interrupts this; `Message::SaveAsResult`
/// comes back here through `State::close_after_save`.
pub fn save_then_close(state: &mut State, action: CloseAction) -> iced::Task<Message> {
    flush_pending_edits(state);
    for path in unsaved_tabs(state, &action) {
        if find_editor(state, &path).is_some_and(|e| e.document.path().is_none()) {
            // Show which one the dialog is asking about.
            show_tab(state, TabKey::File(path.clone()));
            state.close_after_save = Some(action);
            return save_file_as(state, path);
        }
        if !save_file_now(state, &path) {
            return iced::Task::none();
        }
    }
    perform_close(state, action)
}

/// The Save As dialog for `old_path` is done.
pub fn finish_save_as(state: &mut State, old_path: PathBuf, new_path: Option<PathBuf>) -> iced::Task<Message> {
    let action = state.close_after_save.take();
    let Some(new_path) = new_path else {
        return iced::Task::none();
    };
    let old_key = TabKey::File(old_path.clone());
    let new_key = TabKey::File(new_path.clone());
    if !complete_save_as(state, old_path, new_path) {
        return iced::Task::none();
    }
    let Some(mut action) = action else {
        return iced::Task::none();
    };
    if let CloseAction::Tabs(keys) = &mut action {
        for key in keys.iter_mut().filter(|k| **k == old_key) {
            *key = new_key.clone();
        }
    }
    save_then_close(state, action)
}

/// The main window's close button.
pub fn request_close_window(state: &mut State) -> iced::Task<Message> {
    if state.app_mode == AppMode::Markdown {
        // Notes are prose people expect to survive a closed window: every
        // changed note that has a file is simply saved. Only what's left
        // (untitled notes, conflicts, failures) is asked about.
        save_all_dirty_files(state);
    }
    request_close(state, CloseAction::Window)
}

/// The main window is gone. Returns once the backups are dealt with: removed
/// after a normal close, brought up to date if the window went away without
/// the user having been asked.
pub fn shut_down_recovery(state: &mut State) {
    if state.closing {
        state.recovery.sync(Vec::new());
    } else {
        back_up_unsaved(state);
    }
    state.recovery.finish();
}

// --- Changes on disk -------------------------------------------------------

/// Opens the "changed on disk" dialog for `path`.
pub fn open_disk_conflict(state: &mut State, path: &Path) {
    if find_editor(state, path).is_some() {
        state.disk_conflict = Some(DiskConflict { path: path.to_path_buf(), comparison: None });
    }
}

/// Says (once per change) that `path` now differs on disk from what the
/// unsaved edits in its tab are based on.
pub fn notify_disk_conflict(state: &mut State, path: &Path) {
    let Some(editor) = find_editor_mut(state, path) else {
        return;
    };
    if std::mem::replace(&mut editor.disk_conflict_notified, true) {
        return;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    push_toast_with_action(
        state,
        ToastKind::Warning,
        format!("{name} changed on disk while you have unsaved edits"),
        "Resolve",
        Message::DiskConflictOpen(path.to_path_buf()),
    );
}

/// "Reload": the version on disk wins.
pub fn resolve_conflict_reload(state: &mut State) {
    let Some(conflict) = state.disk_conflict.take() else {
        return;
    };
    rebuild_editor_from_disk(state, &conflict.path);
    if find_editor(state, &conflict.path).is_some_and(|e| e.document.is_dirty()) {
        push_toast(state, ToastKind::Error, "Couldn't read the file \u{2014} your edits are still here");
    }
}

/// "Overwrite": the version in the editor wins.
pub fn resolve_conflict_overwrite(state: &mut State) {
    if let Some(conflict) = state.disk_conflict.take() {
        flush_pending_edits(state);
        write_file(state, &conflict.path);
    }
}

/// "Compare".
pub fn compare_conflict(state: &mut State) {
    let Some(path) = state.disk_conflict.as_ref().map(|c| c.path.clone()) else {
        return;
    };
    let Some(editor) = find_editor(state, &path) else {
        return;
    };
    let rows = match editor.document.reread() {
        Ok(on_disk) => compare_rows(&on_disk.text().to_string(), &editor.document.text().to_string()),
        Err(err) => {
            push_toast(state, ToastKind::Error, format!("Couldn't read the file: {err}"));
            return;
        }
    };
    if let Some(conflict) = &mut state.disk_conflict {
        conflict.comparison = Some(rows);
    }
}

/// The changes from `old` to `new` with a little context.
pub fn compare_rows(old: &str, new: &str) -> Vec<CompareRow> {
    let lines = devscribe_core::diff::diff_lines(old, new);
    let mut shown = vec![false; lines.len()];
    for (i, line) in lines.iter().enumerate() {
        if line.kind != DiffLineKind::Equal {
            shown[i.saturating_sub(COMPARE_CONTEXT)..(i + COMPARE_CONTEXT + 1).min(lines.len())].fill(true);
        }
    }
    let mut rows = Vec::new();
    for (line, shown) in lines.into_iter().zip(shown) {
        if shown {
            rows.push(CompareRow::Line(line.kind, line.text));
        } else if rows.last() != Some(&CompareRow::Gap) {
            rows.push(CompareRow::Gap);
        }
        if rows.len() >= COMPARE_MAX_ROWS {
            rows.push(CompareRow::Gap);
            break;
        }
    }
    rows
}

/// Catches up with every open file after the window was in the background:
/// the Notes window has no file watcher, and files outside the project have
/// none in the code editor either.
pub fn check_open_files_on_disk(state: &mut State) {
    for path in open_file_paths(state) {
        if find_editor_mut(state, &path).is_some_and(EditorState::changed_on_disk) {
            reload_editor_from_disk(state, &path);
        }
    }
}

// --- Crash recovery --------------------------------------------------------

/// Whether the periodic backup has anything to do.
pub fn recovery_tick_needed(state: &State) -> bool {
    state.recovery.dir().is_some()
        && (state.recovery.has_backups()
            || state.open_tabs.iter().any(|t| matches!(t, OpenTab::File(e) if e.has_unsaved_work())))
}

pub fn back_up_unsaved(state: &mut State) {
    let notes = state.app_mode == AppMode::Markdown;
    let unsaved = state
        .open_tabs
        .iter()
        .filter_map(|tab| match tab {
            OpenTab::File(editor) if editor.has_unsaved_work() => Some(recovery::Unsaved {
                key: editor.path.clone(),
                path: editor.document.path().map(Path::to_path_buf),
                root: state.root.clone(),
                notes,
                text: editor.document.text().clone(),
                base: editor.disk_text().cloned(),
            }),
            _ => None,
        })
        .collect();
    state.recovery.sync(unsaved);
}

/// Looks for what a crashed window left unsaved in this project (or in
/// Notes) and, if there's anything, asks whether to bring it back.
pub fn offer_recovery(state: &mut State) {
    let Some(dir) = state.recovery.dir() else {
        return;
    };
    let notes = state.app_mode == AppMode::Markdown;
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let root = canonical(&state.root);
    state.recovery_offer =
        recovery::find_orphans(dir, |b| b.notes == notes && (notes || canonical(&b.root) == root));
}

/// "Restore": brings the buffers back as unsaved tabs. Nothing is written
/// to the files themselves.
pub fn restore_backups(state: &mut State) {
    let Some(orphans) = state.recovery_offer.take() else {
        return;
    };
    let mut kept = Vec::new();
    for (i, backup) in orphans.backups.iter().enumerate() {
        if !restore_backup(state, backup) {
            kept.push(i);
        }
    }
    // Into this process's own backups before the old ones go.
    back_up_unsaved(state);
    state.recovery.flush();
    persist_session(state);
    if !kept.is_empty() {
        push_toast(
            state,
            ToastKind::Warning,
            "There was more than one version of a file \u{2014} the others will be offered next time",
        );
    }
    orphans.delete(&kept);
}

/// `false` if the tab already has edits of its own, which stay.
fn restore_backup(state: &mut State, backup: &recovery::Backup) -> bool {
    let path = match &backup.path {
        None => {
            begin_untitled_buffer(state);
            state.open_tabs.last().map(|t| match t.key() {
                TabKey::File(path) => path,
                _ => unreachable!("begin_untitled_buffer opens a file tab"),
            })
        }
        Some(path) => {
            if find_editor(state, path).is_some_and(EditorState::has_unsaved_work) {
                return false;
            }
            ensure_file_open(state, path);
            if find_editor(state, path).is_none() {
                // Deleted (or unreadable) since: the backup is all there is.
                let mut document = Document::empty();
                document.set_path(path.clone());
                state.open_tabs.push(OpenTab::File(Box::new(EditorState::new(document, path.clone()))));
            }
            Some(path.clone())
        }
    };
    let Some(path) = path else {
        return false;
    };
    if let Some(editor) = find_editor_mut(state, &path) {
        let base_hash = editor.disk_text().map(|t| recovery::hash_text(&t.to_string()));
        editor.replace_text(&backup.text);
        if backup.path.is_some() && base_hash != backup.base_hash {
            editor.forget_disk_base();
        }
    }
    mark_edited(state, &path);
    let key = TabKey::File(path);
    show_tab(state, key.clone());
    touch_tab_mru(state, &key);
    true
}

/// "Discard" in the recovery dialog.
pub fn discard_backups(state: &mut State) {
    if let Some(orphans) = state.recovery_offer.take() {
        orphans.delete(&[]);
    }
}

#[cfg(test)]
#[path = "../tests/safety.rs"]
mod tests;
