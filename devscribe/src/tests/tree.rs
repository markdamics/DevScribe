use super::*;

/// A scratch project:
/// ```text
/// root/
///   a/b/c/deep.rs      (single-child chain a → b → c)
///   src/main.rs
///   src/lib.rs
///   README.md
/// ```
struct Project {
    root: PathBuf,
}

impl Project {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("devscribe-tree-test-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/b/c")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("a/b/c/deep.rs"), "x").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        std::fs::write(root.join("README.md"), "# hi").unwrap();
        Self { root }
    }

    fn state(&self) -> State {
        let mut state = State { root: self.root.clone(), compact_folders: true, welcome_open: false, app_mode: AppMode::Code, ..State::default() };
        state.tree = fs_tree::walk(&self.root, false);
        state
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn labels(state: &State) -> Vec<(String, usize)> {
    visible_rows(state).into_iter().map(|r| (r.label, r.depth)).collect()
}

#[test]
fn compact_folders_fold_single_child_chains() {
    let project = Project::new("compact");
    let state = project.state();
    assert_eq!(
        labels(&state),
        vec![
            ("a/b/c".to_string(), 0),
            ("deep.rs".to_string(), 1),
            ("src".to_string(), 0),
            ("lib.rs".to_string(), 1),
            ("main.rs".to_string(), 1),
            ("README.md".to_string(), 0),
        ]
    );
    // The compacted row stands for the deepest folder.
    assert_eq!(visible_rows(&state)[0].path, project.root.join("a/b/c"));
}

#[test]
fn compaction_off_shows_every_folder() {
    let project = Project::new("nocompact");
    let mut state = project.state();
    state.compact_folders = false;
    let rows = labels(&state);
    assert_eq!(&rows[..4], &[("a".to_string(), 0), ("b".to_string(), 1), ("c".to_string(), 2), ("deep.rs".to_string(), 3)]);
}

#[test]
fn collapsed_folder_stops_the_chain_and_hides_children() {
    let project = Project::new("collapsed");
    let mut state = project.state();
    state.collapsed_dirs.insert(project.root.join("a/b"));
    let rows = visible_rows(&state);
    assert_eq!(rows[0].label, "a/b");
    assert_eq!(rows[0].kind, TreeRowKind::Dir { collapsed: true });
    assert_eq!(rows[1].label, "src");
}

#[test]
fn filter_keeps_matches_and_their_folders_forced_open() {
    let project = Project::new("filter");
    let mut state = project.state();
    state.collapsed_dirs.insert(project.root.join("src"));
    state.tree_filter = Some("MAIN".into());
    assert_eq!(labels(&state), vec![("src".to_string(), 0), ("main.rs".to_string(), 1)]);

    // A folder matched by name shows its whole subtree.
    state.collapsed_dirs.clear();
    state.tree_filter = Some("src".into());
    assert_eq!(labels(&state), vec![("src".to_string(), 0), ("lib.rs".to_string(), 1), ("main.rs".to_string(), 1)]);

    // A `/` matches against the relative path.
    state.tree_filter = Some("b/c/d".into());
    assert_eq!(labels(&state), vec![("a/b/c".to_string(), 0), ("deep.rs".to_string(), 1)]);
}

#[test]
fn drafts_and_pending_delete_get_their_own_rows() {
    let project = Project::new("drafts");
    let mut state = project.state();
    state.draft = Some(Draft { kind: DraftKind::NewFile, dir: project.root.join("src"), target: None, text: String::new() });
    let rows = visible_rows(&state);
    let src = rows.iter().position(|r| r.label == "src").unwrap();
    assert_eq!(rows[src + 1].kind, TreeRowKind::NewDraft);
    assert_eq!(rows[src + 1].depth, 1);

    state.draft = None;
    state.tree_pending_delete = Some(project.root.join("README.md"));
    assert!(visible_rows(&state).iter().any(|r| r.kind == TreeRowKind::ConfirmDelete && r.label == "README.md"));
}

#[test]
fn folders_take_the_git_status_of_their_contents() {
    let project = Project::new("dirgit");
    let mut state = project.state();
    let entry = |path: PathBuf, kind| ChangesEntry { path, kind, insertions: 0, deletions: 0, staged: false, unstaged: true };
    state.changed_files = vec![
        entry(project.root.join("a/b/c/deep.rs"), ChangeKind::Added),
        entry(project.root.join("src/main.rs"), ChangeKind::Added),
        entry(project.root.join("src/lib.rs"), ChangeKind::Deleted),
    ];
    let kinds = dir_change_kinds(&state);
    assert_eq!(kinds.get(&project.root.join("a")), Some(&ChangeKind::Added));
    assert_eq!(kinds.get(&project.root.join("a/b/c")), Some(&ChangeKind::Added));
    assert_eq!(kinds.get(&project.root.join("src")), Some(&ChangeKind::Modified));
    assert!(!kinds.contains_key(&project.root));
}

#[test]
fn keyboard_navigation_moves_expands_and_collapses() {
    let project = Project::new("nav");
    let mut state = project.state();
    state.tree_focused = true;
    // First key lands on the top row without moving.
    let _ = tree_nav(&mut state, NavKey::Down);
    assert_eq!(state.tree_cursor, Some(project.root.join("a/b/c")));
    let _ = tree_nav(&mut state, NavKey::Down);
    assert_eq!(state.tree_cursor, Some(project.root.join("a/b/c/deep.rs")));
    // Left on a file goes to its folder; Left again collapses it.
    let _ = tree_nav(&mut state, NavKey::Left);
    assert_eq!(state.tree_cursor, Some(project.root.join("a/b/c")));
    let _ = tree_nav(&mut state, NavKey::Left);
    assert!(state.collapsed_dirs.contains(&project.root.join("a/b/c")));
    // Right expands, Right again steps into the first child.
    let _ = tree_nav(&mut state, NavKey::Right);
    assert!(!state.collapsed_dirs.contains(&project.root.join("a/b/c")));
    let _ = tree_nav(&mut state, NavKey::Right);
    assert_eq!(state.tree_cursor, Some(project.root.join("a/b/c/deep.rs")));
    let _ = tree_nav(&mut state, NavKey::End);
    assert_eq!(state.tree_cursor, Some(project.root.join("README.md")));
    let _ = tree_nav(&mut state, NavKey::Home);
    assert_eq!(state.tree_cursor, Some(project.root.join("a/b/c")));
}

#[test]
fn keyboard_delete_asks_first_and_enter_confirms() {
    let project = Project::new("navdelete");
    let mut state = project.state();
    state.tree_focused = true;
    let readme = project.root.join("README.md");
    state.tree_cursor = Some(readme.clone());
    let _ = tree_nav(&mut state, NavKey::Delete);
    assert_eq!(state.tree_pending_delete, Some(readme.clone()));
    assert!(readme.exists());
    // Any other key cancels.
    let _ = tree_nav(&mut state, NavKey::Up);
    assert!(state.tree_pending_delete.is_none());
    state.tree_cursor = Some(readme.clone());
    let _ = tree_nav(&mut state, NavKey::Delete);
    let _ = tree_nav(&mut state, NavKey::Enter);
    assert!(!readme.exists());
}

#[test]
fn move_into_moves_open_tabs_along_and_can_be_undone() {
    let project = Project::new("move");
    let mut state = project.state();
    let main = project.root.join("src/main.rs");
    open_or_focus_file(&mut state, main.clone());

    move_into(&mut state, &project.root.join("src"), &project.root.join("a"));
    let moved = project.root.join("a/src/main.rs");
    assert!(moved.exists());
    assert_eq!(state.active_tab, Some(TabKey::File(moved.clone())));
    let toast = state.toasts.last().expect("a move toast");
    let Some(action) = toast.action.clone() else { panic!("the toast offers an undo") };
    let Message::TreeUndoMove { from, to } = *action.message else { panic!("undo message") };

    undo_move(&mut state, from, to);
    assert!(main.exists());
    assert_eq!(state.active_tab, Some(TabKey::File(main)));
}

#[test]
fn drop_target_rejects_own_folder_and_moving_into_itself() {
    let project = Project::new("droptarget");
    let mut state = project.state();
    let src = project.root.join("src");
    state.tree_drag = Some(TreeDrag { source: src.clone(), origin: iced::Point::ORIGIN, moved: true });
    state.tree_hover = Some(src.join("main.rs"));
    assert_eq!(drop_target(&state), None, "into itself");
    state.tree_hover = None;
    state.tree_area_hovered = true;
    assert_eq!(drop_target(&state), None, "its own parent (root)");
    state.tree_hover = Some(project.root.join("a/b/c"));
    assert_eq!(drop_target(&state), Some(project.root.join("a/b/c")));
}

#[test]
fn copy_paste_duplicates_with_unique_names() {
    let project = Project::new("paste");
    let mut state = project.state();
    let readme = project.root.join("README.md");
    let _ = tree_clipboard_op(&mut state, TreeClipOp::Copy, Some(readme.clone()));
    let _ = tree_clipboard_op(&mut state, TreeClipOp::Paste, Some(project.root.clone()));
    let _ = tree_clipboard_op(&mut state, TreeClipOp::Paste, Some(project.root.clone()));
    assert!(project.root.join("README copy.md").exists());
    assert!(project.root.join("README copy 2.md").exists());

    let _ = duplicate(&mut state, project.root.join("src"));
    assert!(project.root.join("src copy/main.rs").exists());
}

#[test]
fn cut_paste_moves_and_clears_the_clipboard() {
    let project = Project::new("cut");
    let mut state = project.state();
    let readme = project.root.join("README.md");
    let _ = tree_clipboard_op(&mut state, TreeClipOp::Cut, Some(readme.clone()));
    let _ = tree_clipboard_op(&mut state, TreeClipOp::Paste, Some(project.root.join("src/lib.rs")));
    assert!(!readme.exists());
    assert!(project.root.join("src/README.md").exists());
    assert!(state.tree_clipboard.is_none());
}

#[test]
fn keyboard_clipboard_shortcuts_need_tree_focus() {
    let project = Project::new("cbfocus");
    let mut state = project.state();
    state.tree_cursor = Some(project.root.join("README.md"));
    let _ = tree_clipboard_op(&mut state, TreeClipOp::Copy, None);
    assert!(state.tree_clipboard.is_none());
    state.tree_focused = true;
    let _ = tree_clipboard_op(&mut state, TreeClipOp::Copy, None);
    assert!(state.tree_clipboard.is_some());
}

#[test]
fn typing_with_tree_focus_starts_the_filter() {
    let project = Project::new("typefilter");
    let mut state = project.state();
    assert!(tree_type_to_filter(&mut state, "m").is_none(), "not without focus");
    state.tree_focused = true;
    assert!(tree_type_to_filter(&mut state, "m").is_some());
    assert_eq!(state.tree_filter.as_deref(), Some("m"));
    assert!(tree_escape(&mut state));
    assert!(state.tree_filter.is_none());
}

#[test]
fn auto_reveal_expands_ancestors_and_moves_the_cursor() {
    let project = Project::new("autoreveal");
    let mut state = project.state();
    state.auto_reveal_in_tree = true;
    let deep = project.root.join("a/b/c/deep.rs");
    state.collapsed_dirs.insert(project.root.join("a"));
    state.collapsed_dirs.insert(project.root.join("a/b/c"));
    let _ = auto_reveal(&mut state, &deep);
    assert!(!state.collapsed_dirs.contains(&project.root.join("a")));
    assert!(!state.collapsed_dirs.contains(&project.root.join("a/b/c")));
    assert_eq!(state.tree_cursor, Some(deep));
}

#[test]
fn file_icons_classify_special_files() {
    use crate::fs_tree::{FileIcon, Lang};
    let icon = |name: &str| FileIcon::for_path(Path::new(name), Lang::from_path(Path::new(name)));
    assert_eq!(icon("Cargo.lock"), FileIcon::Lock);
    assert_eq!(icon("package-lock.json"), FileIcon::Lock);
    assert_eq!(icon(".gitignore"), FileIcon::Git);
    assert_eq!(icon("LICENSE"), FileIcon::License);
    assert_eq!(icon("Cargo.toml"), FileIcon::Config);
    assert_eq!(icon("logo.png"), FileIcon::Image);
    assert_eq!(icon("notes.txt"), FileIcon::Text);
    assert_eq!(icon("main.rs"), FileIcon::Badge);
    assert_eq!(icon("Makefile"), FileIcon::Badge);
    assert_eq!(Lang::from_path(Path::new("Dockerfile")).code(Path::new("Dockerfile")), "DK");
}
