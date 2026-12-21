use super::*;

fn entry(path: &str, kind: ChangeKind, staged: bool, unstaged: bool) -> ChangesEntry {
    ChangesEntry { path: path.into(), kind, insertions: 0, deletions: 0, staged, unstaged }
}

fn with_message(message: &str, changed_files: Vec<ChangesEntry>) -> State {
    let mut state = State { changed_files, root: "/nowhere".into(), ..State::default() };
    state.commit.message = text_editor::Content::with_text(message);
    state
}

#[test]
fn the_button_commits_what_is_staged_or_else_everything() {
    let mut state = with_message("", vec![entry("/a", ChangeKind::Modified, false, true), entry("/b", ChangeKind::Untracked, false, true)]);
    assert_eq!(commit_scope(&state), CommitScope::All(2));
    state.changed_files[0].staged = true;
    assert_eq!(commit_scope(&state), CommitScope::Staged(1));
    state.changed_files[1].kind = ChangeKind::Conflicted;
    assert_eq!(commit_scope(&state), CommitScope::Conflicts(1));
}

#[test]
fn nothing_runs_without_a_message_or_with_conflicts() {
    let mut state = with_message("  \n", vec![entry("/a", ChangeKind::Modified, true, false)]);
    let _ = update(&mut state, Message::Commit(CommitMsg::Commit));
    assert!(state.git_busy.is_none());

    let mut state = with_message("merge", vec![entry("/a", ChangeKind::Conflicted, false, true)]);
    let _ = update(&mut state, Message::Commit(CommitMsg::Commit));
    assert!(state.git_busy.is_none());
    assert_eq!(state.toasts.len(), 1);
}

#[test]
fn the_message_survives_a_failed_commit_and_goes_after_a_good_one() {
    let mut state = with_message("my change", vec![entry("/a", ChangeKind::Modified, true, false)]);
    let _ = update(&mut state, Message::Commit(CommitMsg::Commit));
    assert!(state.git_busy.is_some());
    let text = state.commit.message.text();

    let _ = update(&mut state, Message::Commit(CommitMsg::Done(text.clone(), Err("hook failed".into()))));
    assert!(state.git_busy.is_none());
    assert_eq!(state.commit.message.text(), text);

    let _ = update(&mut state, Message::Commit(CommitMsg::Done(text, Ok("Committed".into()))));
    assert_eq!(state.commit.message.text().trim(), "");
}

#[test]
fn a_file_with_conflict_markers_is_not_staged() {
    let path = std::env::temp_dir().join(format!("devscribe-stage-conflict-{}.txt", std::process::id()));
    std::fs::write(&path, "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> other\n").unwrap();
    let mut state = with_message("", vec![entry(path.to_str().unwrap(), ChangeKind::Conflicted, false, true)]);
    let _ = update(&mut state, Message::Commit(CommitMsg::ToggleStage(path.clone())));
    assert_eq!(state.toasts.last().unwrap().kind, ToastKind::Warning);
    let _ = std::fs::remove_file(path);
}
