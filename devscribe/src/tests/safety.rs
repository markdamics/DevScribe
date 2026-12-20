use super::*;

struct Files {
    dir: PathBuf,
    a: PathBuf,
    b: PathBuf,
}

impl Files {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-safety-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        Self { dir, a, b }
    }

    /// Both files open, `a` with "edited " typed in front.
    fn open(&self) -> State {
        let mut state = State { welcome_open: false, root: self.dir.clone(), ..State::default() };
        open_or_focus_file(&mut state, self.b.clone());
        open_or_focus_file(&mut state, self.a.clone());
        edit(&mut state, &self.a);
        state
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        session::forget(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn edit(state: &mut State, path: &Path) {
    let editor = find_editor_mut(state, path).unwrap();
    editor.click(0, 0, false);
    editor.insert_text("edited ");
}

fn text(state: &State, path: &Path) -> String {
    find_editor(state, path).unwrap().document.text().to_string()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn closing_a_clean_tab_does_not_ask() {
    let files = Files::new("clean");
    let mut state = files.open();
    let _ = update(&mut state, Message::CloseTab(TabKey::File(files.b.clone())));
    assert!(state.close_prompt.is_none());
    assert!(find_editor(&state, &files.b).is_none());
}

#[test]
fn closing_a_changed_tab_asks_and_cancel_keeps_it() {
    let files = Files::new("cancel");
    let mut state = files.open();
    let _ = update(&mut state, Message::CloseActiveTab);
    assert_eq!(state.close_prompt.as_ref().unwrap().unsaved, std::slice::from_ref(&files.a));
    let _ = update(&mut state, Message::EscapePressed);
    assert!(state.close_prompt.is_none());
    assert_eq!(text(&state, &files.a), "edited a");
}

#[test]
fn save_writes_the_file_then_closes_the_tab() {
    let files = Files::new("save");
    let mut state = files.open();
    let _ = update(&mut state, Message::CloseActiveTab);
    let _ = update(&mut state, Message::ClosePromptSave);
    assert_eq!(read(&files.a), "edited a");
    assert!(find_editor(&state, &files.a).is_none());
}

#[test]
fn dont_save_closes_the_tab_and_leaves_the_file_alone() {
    let files = Files::new("discard");
    let mut state = files.open();
    let _ = update(&mut state, Message::CloseActiveTab);
    let _ = update(&mut state, Message::ClosePromptDiscard);
    assert_eq!(read(&files.a), "a");
    assert!(find_editor(&state, &files.a).is_none());
}

#[test]
fn close_others_closes_nothing_until_answered() {
    let files = Files::new("others");
    let mut state = files.open();
    open_or_focus_file(&mut state, files.b.clone());
    let _ = update(&mut state, Message::CloseOtherTabs);
    assert!(state.close_prompt.is_some());
    assert_eq!(state.open_tabs.len(), 2);
}

#[test]
fn every_way_of_leaving_the_project_asks() {
    let files = Files::new("project");
    for message in [
        Message::CloseProject,
        Message::OpenPendingProjectInThisWindow,
        Message::WindowCloseRequested(iced::window::Id::unique()),
    ] {
        let mut state = files.open();
        state.pending_project_open = Some(PendingProjectOpen::Recent("/other".into()));
        if let Message::WindowCloseRequested(id) = message {
            state.main_window_id = Some(id);
        }
        let _ = update(&mut state, message.clone());
        assert!(state.close_prompt.is_some(), "{message:?}");
        assert!(state.loading_project.is_none() && !state.closing && !state.welcome_open, "{message:?}");
        assert_eq!(text(&state, &files.a), "edited a");
    }
}

#[test]
fn not_saving_before_opening_another_project_is_only_asked_once() {
    let files = Files::new("switch");
    let mut state = files.open();
    begin_untitled_buffer(&mut state);
    let untitled = active_file_path(&state).unwrap();
    edit(&mut state, &untitled);
    state.pending_project_open = Some(PendingProjectOpen::Recent(files.dir.clone()));
    let _ = update(&mut state, Message::OpenPendingProjectInThisWindow);
    let _ = update(&mut state, Message::ClosePromptDiscard);
    assert!(state.loading_project.is_some());
    assert!(!state.open_tabs.iter().any(|t| matches!(t, OpenTab::File(e) if e.has_unsaved_work())));
    assert_eq!(read(&files.a), "a");
}

#[test]
fn an_untitled_buffer_is_saved_through_the_dialog_before_its_tab_closes() {
    let files = Files::new("untitled");
    let mut state = State { welcome_open: false, root: files.dir.clone(), ..State::default() };
    begin_untitled_buffer(&mut state);
    let untitled = active_file_path(&state).unwrap();
    edit(&mut state, &untitled);

    // Cancelling the dialog calls the whole thing off.
    let _ = update(&mut state, Message::CloseActiveTab);
    let _ = update(&mut state, Message::ClosePromptSave);
    assert!(state.close_after_save.is_some());
    let _ = update(&mut state, Message::SaveAsResult(untitled.clone(), None));
    assert!(state.close_after_save.is_none());
    assert!(find_editor(&state, &untitled).is_some());

    let _ = update(&mut state, Message::CloseActiveTab);
    let _ = update(&mut state, Message::ClosePromptSave);
    let target = files.dir.join("new.txt");
    let _ = update(&mut state, Message::SaveAsResult(untitled, Some(target.clone())));
    assert_eq!(read(&target), "edited ");
    assert!(state.open_tabs.is_empty());
}

#[test]
fn an_empty_untitled_buffer_is_not_worth_asking_about() {
    let files = Files::new("empty");
    let mut state = State { welcome_open: false, root: files.dir.clone(), ..State::default() };
    begin_untitled_buffer(&mut state);
    let _ = update(&mut state, Message::CloseActiveTab);
    assert!(state.close_prompt.is_none() && state.open_tabs.is_empty());
}

#[test]
fn typing_does_not_reach_the_editor_behind_a_prompt() {
    let files = Files::new("modal");
    let mut state = files.open();
    let _ = update(&mut state, Message::CloseActiveTab);
    let _ = update(&mut state, Message::EditorInsertText { text: "x".into(), pane: Pane::Primary });
    assert_eq!(text(&state, &files.a), "edited a");
}

#[test]
fn a_failed_save_keeps_the_tab_open() {
    let files = Files::new("failed");
    let mut state = files.open();
    let _ = update(&mut state, Message::CloseActiveTab);
    // Can't be written: there's a folder in its place.
    std::fs::remove_file(&files.a).unwrap();
    std::fs::create_dir(&files.a).unwrap();
    let _ = update(&mut state, Message::ClosePromptSave);
    assert_eq!(text(&state, &files.a), "edited a");
}

#[test]
fn saving_over_an_external_change_asks_first() {
    let files = Files::new("conflict");
    let mut state = files.open();
    std::fs::write(&files.a, "theirs, longer").unwrap();
    let _ = update(&mut state, Message::EditorSave);
    assert_eq!(read(&files.a), "theirs, longer");
    assert!(state.disk_conflict.is_some());

    let _ = update(&mut state, Message::DiskConflictCompare);
    let rows = state.disk_conflict.as_ref().unwrap().comparison.clone().unwrap();
    assert_eq!(
        rows,
        [
            CompareRow::Line(DiffLineKind::Delete, "theirs, longer".into()),
            CompareRow::Line(DiffLineKind::Insert, "edited a".into()),
        ]
    );
    let _ = update(&mut state, Message::DiskConflictOverwrite);
    assert_eq!(read(&files.a), "edited a");

    // Settled: the next save goes straight through.
    edit(&mut state, &files.a);
    let _ = update(&mut state, Message::EditorSave);
    assert!(state.disk_conflict.is_none());
    assert_eq!(read(&files.a), "edited edited a");
}

#[test]
fn a_conflict_while_closing_keeps_the_tab_and_reload_takes_the_disk_version() {
    let files = Files::new("conflict-close");
    let mut state = files.open();
    std::fs::write(&files.a, "theirs, longer").unwrap();
    let _ = update(&mut state, Message::CloseActiveTab);
    let _ = update(&mut state, Message::ClosePromptSave);
    assert!(state.disk_conflict.is_some());
    let _ = update(&mut state, Message::DiskConflictReload);
    assert_eq!(text(&state, &files.a), "theirs, longer");
    assert!(!find_editor(&state, &files.a).unwrap().document.is_dirty());
}

#[test]
fn autosave_skips_a_conflict_and_mentions_it_once() {
    let files = Files::new("autosave");
    let mut state = files.open();
    std::fs::write(&files.a, "theirs, longer").unwrap();
    let _ = update(&mut state, Message::AutosaveTick);
    let _ = update(&mut state, Message::AutosaveTick);
    assert_eq!(read(&files.a), "theirs, longer");
    assert!(state.disk_conflict.is_none());
    assert_eq!(state.toasts.iter().filter(|t| t.action.is_some()).count(), 1);
}

#[test]
fn rewriting_a_file_with_the_same_content_is_no_conflict() {
    let files = Files::new("touch");
    let mut state = files.open();
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&files.a, "a").unwrap();
    let _ = update(&mut state, Message::EditorSave);
    assert!(state.disk_conflict.is_none());
    assert_eq!(read(&files.a), "edited a");
}

#[test]
fn undoing_past_a_save_is_not_mistaken_for_an_external_change() {
    let files = Files::new("undo");
    let mut state = files.open();
    let _ = update(&mut state, Message::EditorSave);
    let _ = update(&mut state, Message::EditorUndo { pane: Pane::Primary });
    let _ = update(&mut state, Message::EditorSave);
    assert!(state.disk_conflict.is_none());
    assert_eq!(read(&files.a), "a");
}

#[test]
fn coming_back_to_the_window_picks_up_outside_changes() {
    let files = Files::new("focus");
    let mut state = files.open();
    std::fs::write(&files.a, "theirs, longer").unwrap();
    std::fs::write(&files.b, "new content").unwrap();
    let _ = update(&mut state, Message::WindowFocused);
    assert_eq!(text(&state, &files.b), "new content");
    assert_eq!(text(&state, &files.a), "edited a");
    assert!(state.toasts.iter().any(|t| t.action.is_some()));
}

/// A `state` whose process "crashes" after one backup, and the folder.
fn crash(files: &Files, mut state: State) -> PathBuf {
    let backups = files.dir.join("recovery");
    state.recovery = recovery::Store::new(Some(backups.clone()));
    let _ = update(&mut state, Message::RecoveryTick);
    state.recovery.finish();
    backups
}

fn relaunch(files: &Files, backups: PathBuf) -> State {
    let mut state = State { welcome_open: false, root: files.dir.clone(), ..State::default() };
    state.recovery = recovery::Store::new(Some(backups));
    offer_recovery(&mut state);
    state
}

#[test]
fn a_crash_loses_neither_changed_nor_untitled_buffers() {
    let files = Files::new("crash");
    let mut state = files.open();
    begin_untitled_buffer(&mut state);
    let untitled = active_file_path(&state).unwrap();
    edit(&mut state, &untitled);
    let backups = crash(&files, state);

    let mut state = relaunch(&files, backups.clone());
    assert_eq!(state.recovery_offer.as_ref().unwrap().backups.len(), 2);
    let _ = update(&mut state, Message::RecoveryRestore);
    assert_eq!(text(&state, &files.a), "edited a");
    assert!(find_editor(&state, &files.a).unwrap().document.is_dirty());
    assert!(state.open_tabs.iter().any(|t| matches!(t, OpenTab::File(e) if e.document.path().is_none()
        && e.document.text() == "edited ")));
    assert_eq!(read(&files.a), "a", "restoring must not write to the file");

    // Saving works as usual, and a normal exit clears everything.
    let _ = save_file_now(&mut state, &files.a);
    assert_eq!(read(&files.a), "edited a");
    state.closing = true;
    shut_down_recovery(&mut state);
    assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 0);
}

#[test]
fn restored_edits_do_not_overwrite_a_file_that_changed_since_the_crash() {
    let files = Files::new("crash-changed");
    let backups = crash(&files, files.open());
    std::fs::write(&files.a, "changed since").unwrap();
    let mut state = relaunch(&files, backups);
    let _ = update(&mut state, Message::RecoveryRestore);
    assert!(!save_file_now(&mut state, &files.a));
    assert!(state.disk_conflict.is_some());
    assert_eq!(read(&files.a), "changed since");
}

#[test]
fn a_deleted_file_comes_back_from_its_backup() {
    let files = Files::new("crash-deleted");
    let backups = crash(&files, files.open());
    std::fs::remove_file(&files.a).unwrap();
    let mut state = relaunch(&files, backups);
    let _ = update(&mut state, Message::RecoveryRestore);
    assert!(save_file_now(&mut state, &files.a));
    assert_eq!(read(&files.a), "edited a");
}

#[test]
fn backups_are_offered_again_after_not_now_but_not_after_discard() {
    let files = Files::new("crash-later");
    let backups = crash(&files, files.open());
    let mut state = relaunch(&files, backups.clone());
    let _ = update(&mut state, Message::SafetyPromptDismiss);
    let mut state = relaunch(&files, backups.clone());
    assert!(state.recovery_offer.is_some());
    let _ = update(&mut state, Message::RecoveryDiscard);
    assert!(relaunch(&files, backups).recovery_offer.is_none());
}

#[test]
fn a_window_that_vanishes_without_asking_keeps_its_backups() {
    let files = Files::new("vanish");
    let backups = files.dir.join("recovery");
    let mut state = files.open();
    let id = iced::window::Id::unique();
    state.main_window_id = Some(id);
    state.recovery = recovery::Store::new(Some(backups.clone()));
    let _ = update(&mut state, Message::WindowClosed(id));
    assert!(relaunch(&files, backups).recovery_offer.is_some());
}

#[test]
fn closing_notes_saves_files_and_asks_only_about_untitled_notes() {
    let files = Files::new("notes");
    let note = files.dir.join("note.md");
    std::fs::write(&note, "x").unwrap();
    let mut state = State::default();
    enter_markdown_mode(&mut state, vec![note.clone()]);
    let note = note.canonicalize().unwrap();
    edit(&mut state, &note);
    let id = iced::window::Id::unique();
    state.main_window_id = Some(id);
    new_note(&mut state);
    let untitled = active_file_path(&state).unwrap();
    edit(&mut state, &untitled);
    let _ = update(&mut state, Message::WindowCloseRequested(id));
    assert_eq!(read(&note), "edited x");
    assert_eq!(state.close_prompt.as_ref().unwrap().unsaved, [untitled]);
    let root = state.root.clone();
    let _ = update(&mut state, Message::ClosePromptDiscard);
    assert!(state.closing);
    session::forget(&root);
}

#[test]
fn a_failed_delete_keeps_unsaved_edits() {
    let files = Files::new("delete");
    let mut state = files.open();
    std::fs::remove_file(&files.a).unwrap();
    delete_path(&mut state, files.a.clone());
    assert_eq!(text(&state, &files.a), "edited a");
}
