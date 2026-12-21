use super::*;

/// A project that is a Git repository, with one file in it.
fn project(name: &str) -> (State, PathBuf) {
    let root = std::env::temp_dir().join(format!("devscribe-history-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::process::Command::new("git").args(["init", "-q"]).current_dir(&root).status().unwrap();
    let path = root.join("lib.rs");
    std::fs::write(&path, "new").unwrap();
    let repo = devscribe_core::git::Repo::open(&root);
    assert!(repo.is_some());
    let mut state = State { root, repo, ..State::default() };
    state.welcome_open = true;
    (state, path)
}

fn commit(id: &str) -> FileCommit {
    FileCommit { id: id.into(), author: "a".into(), time: 0, summary: format!("commit {id}"), path: "lib.rs".into() }
}

fn history_tabs(state: &State) -> usize {
    state.open_tabs.iter().filter(|t| matches!(t, OpenTab::History(_))).count()
}

#[test]
fn history_opens_in_a_tab_of_its_own() {
    let (mut state, path) = project("open");
    let _ = update(&mut state, Message::History(HistoryMsg::Open(Some(path.clone()))));
    assert_eq!(state.active_tab, Some(TabKey::History(path.clone())));
    assert!(find_history(&state, &path).unwrap().loading);
    assert!(find_editor(&state, &path).is_none(), "no file tab is needed behind it");
    assert_eq!(state.dock, None);

    // Again: the same tab comes to the front.
    open_or_focus_file(&mut state, path.clone());
    let _ = update(&mut state, Message::History(HistoryMsg::Open(None)));
    assert_eq!(state.active_tab, Some(TabKey::History(path.clone())));
    assert_eq!(history_tabs(&state), 1);
    let _ = std::fs::remove_dir_all(&state.root);
}

#[test]
fn reading_again_stays_on_the_selected_commit() {
    let (mut state, path) = project("reload");
    let _ = update(&mut state, Message::History(HistoryMsg::Open(Some(path.clone()))));
    let _ = update(&mut state, Message::History(HistoryMsg::Loaded(path.clone(), Ok(vec![commit("b"), commit("a")]))));
    assert_eq!(find_history(&state, &path).unwrap().selected, Some(0));
    let _ = update(&mut state, Message::History(HistoryMsg::Select(path.clone(), 1)));
    let patch = HistoryMsg::PatchLoaded(path.clone(), "a".into(), Ok("@@ -1 +1 @@".into()));
    let _ = update(&mut state, Message::History(patch));

    // A new commit arrives on top.
    let _ = update(&mut state, Message::History(HistoryMsg::Loaded(path.clone(), Ok(vec![commit("c"), commit("b"), commit("a")]))));
    let panel = find_history(&state, &path).unwrap();
    assert_eq!(panel.selected_commit().map(|c| c.id.as_str()), Some("a"));
    assert!(panel.patch.is_some(), "still showing what it changed");
    let _ = std::fs::remove_dir_all(&state.root);
}

#[test]
fn answers_for_a_closed_tab_or_another_commit_are_dropped() {
    let (mut state, path) = project("late");
    let _ = update(&mut state, Message::History(HistoryMsg::Open(Some(path.clone()))));
    let _ = update(&mut state, Message::History(HistoryMsg::Loaded(path.clone(), Ok(vec![commit("b"), commit("a")]))));
    let stale = HistoryMsg::PatchLoaded(path.clone(), "a".into(), Ok("old".into()));
    let _ = update(&mut state, Message::History(stale));
    assert!(find_history(&state, &path).unwrap().patch.is_none());

    close_tab(&mut state, &TabKey::History(path.clone()));
    let _ = update(&mut state, Message::History(HistoryMsg::Loaded(path.clone(), Err("late".into()))));
    assert_eq!(history_tabs(&state), 0);
    let _ = std::fs::remove_dir_all(&state.root);
}

#[test]
fn a_failed_read_says_why() {
    let (mut state, path) = project("error");
    let _ = update(&mut state, Message::History(HistoryMsg::Open(Some(path.clone()))));
    let _ = update(&mut state, Message::History(HistoryMsg::Loaded(path.clone(), Err("no".into()))));
    let panel = find_history(&state, &path).unwrap();
    assert_eq!((panel.loading, panel.error.as_deref()), (false, Some("no")));
    let _ = std::fs::remove_dir_all(&state.root);
}

#[test]
fn nothing_opens_outside_a_repository_or_without_a_file() {
    let mut state = State::default();
    let _ = update(&mut state, Message::History(HistoryMsg::Open(Some("/a.rs".into()))));
    assert_eq!(history_tabs(&state), 0);

    let (mut state, _) = project("nofile");
    let _ = update(&mut state, Message::History(HistoryMsg::Open(None)));
    assert_eq!(history_tabs(&state), 0);
    let _ = std::fs::remove_dir_all(&state.root);
}

#[test]
fn the_tab_follows_a_renamed_file_and_is_not_saved_in_the_session() {
    let (mut state, path) = project("rename");
    let _ = update(&mut state, Message::History(HistoryMsg::Open(Some(path.clone()))));
    let moved = state.root.join("moved.rs");
    rename_open_tab(&mut state, &path, &moved);
    assert_eq!(state.active_tab, Some(TabKey::History(moved.clone())));
    assert!(find_history(&state, &moved).is_some());
    assert!(capture_session(&state).open_tabs.is_empty());
    let _ = std::fs::remove_dir_all(&state.root);
}

#[test]
fn a_restored_version_lands_in_the_editor_and_can_be_undone() {
    let path = std::env::temp_dir().join(format!("devscribe-restore-{}.txt", std::process::id()));
    std::fs::write(&path, "new").unwrap();
    let mut state = State::default();
    let restored = HistoryMsg::VersionLoaded(path.clone(), commit("abcdef0123"), Ok("old".into()));
    let _ = update(&mut state, Message::History(restored));
    assert_eq!(find_editor(&state, &path).unwrap().document.text().to_string(), "old");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
    assert!(find_editor_mut(&mut state, &path).unwrap().undo());
    let _ = std::fs::remove_file(path);
}
