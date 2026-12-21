use super::*;

struct Project(PathBuf);

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-replace-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self(dir)
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join(file)).unwrap()
    }

    /// A state whose search tab shows the results for `query`.
    fn searched(&self, query: &str, filters: SearchFilters) -> State {
        let mut state = State {
            root: self.0.clone(),
            tree: fs_tree::walk(&self.0, false),
            search_query: query.into(),
            ..State::default()
        };
        state.search.filters = filters;
        rerun(&mut state);
        state
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rerun(state: &mut State) {
    let files: Vec<PathBuf> = fs_tree::flatten_files(&state.tree).into_iter().map(Path::to_path_buf).collect();
    let unsaved = state
        .open_tabs
        .iter()
        .filter_map(|tab| match tab {
            OpenTab::File(e) => Some((e.path.clone(), e.document.text().clone())),
            _ => None,
        })
        .collect();
    let request = SearchRequest {
        query: state.search_query.clone(),
        filters: state.search.filters.clone(),
        root: state.root.clone(),
        unsaved,
    };
    search_completed(state, run_search(&files, &request));
}

fn found(state: &State) -> Vec<String> {
    state.search_results.iter().map(|r| r.path.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

fn replace(state: &mut State, with: &str, scope: ReplaceScope) {
    state.search.replacement = with.into();
    let _ = update(state, Message::Search(SearchMsg::Replace(scope)));
}

#[test]
fn globs_and_options_narrow_the_search() {
    let project = Project::new("globs", &[("src/a.rs", "Foo foo"), ("src/b.txt", "foo"), ("gen/c.rs", "foo")]);
    let filters = |include: &str, exclude: &str| SearchFilters {
        include: include.into(),
        exclude: exclude.into(),
        ..SearchFilters::default()
    };
    assert_eq!(found(&project.searched("foo", filters("*.rs", "gen"))), ["a.rs", "a.rs"]);

    let options = search::SearchOptions { match_case: true, ..Default::default() };
    let state = project.searched("Foo", SearchFilters { options, ..SearchFilters::default() });
    assert_eq!(found(&state), ["a.rs"]);
}

#[test]
fn a_bad_regex_is_reported() {
    let project = Project::new("bad-regex", &[("a.txt", "x")]);
    let options = search::SearchOptions { regex: true, ..Default::default() };
    let state = project.searched("(", SearchFilters { options, ..SearchFilters::default() });
    assert!(state.search.error.is_some());
    assert!(state.search_results.is_empty());
}

#[test]
fn an_outcome_for_other_filters_is_dropped() {
    let mut state = State { search_query: "x".into(), search_in_progress: true, ..State::default() };
    state.search.filters.options.match_case = true;
    search_completed(&mut state, SearchOutcome { query: "x".into(), ..SearchOutcome::default() });
    assert!(state.search_in_progress);
}

#[test]
fn replace_all_rewrites_files_and_undo_puts_them_back() {
    let project = Project::new("all", &[("a.txt", "get_one get_two\r\nend"), ("b.txt", "get_three")]);
    let options = search::SearchOptions { regex: true, ..Default::default() };
    let mut state = project.searched(r"get_(\w+)", SearchFilters { options, ..SearchFilters::default() });

    replace(&mut state, "$1()", ReplaceScope::All);
    assert_eq!(project.read("a.txt"), "one() two()\r\nend");
    assert_eq!(project.read("b.txt"), "three()");

    let _ = update(&mut state, Message::Search(SearchMsg::UndoReplace));
    assert_eq!(project.read("a.txt"), "get_one get_two\r\nend");
    assert_eq!(project.read("b.txt"), "get_three");
}

#[test]
fn undo_leaves_a_file_edited_since_alone() {
    let project = Project::new("undo-changed", &[("a.txt", "old"), ("b.txt", "old")]);
    let mut state = project.searched("old", SearchFilters::default());
    replace(&mut state, "new", ReplaceScope::All);
    std::fs::write(project.0.join("a.txt"), "mine").unwrap();

    let _ = update(&mut state, Message::Search(SearchMsg::UndoReplace));
    assert_eq!(project.read("a.txt"), "mine");
    assert_eq!(project.read("b.txt"), "old");
    assert_eq!(state.toasts.last().unwrap().kind, ToastKind::Warning);
}

#[test]
fn one_match_or_one_file_can_be_replaced() {
    let project = Project::new("scoped", &[("a.txt", "x x x"), ("b.txt", "x")]);
    let mut state = project.searched("x", SearchFilters::default());
    let a = project.0.join("a.txt");
    replace(&mut state, "long", ReplaceScope::Match(a.clone(), 2));
    assert_eq!(project.read("a.txt"), "x long x");

    rerun(&mut state);
    replace(&mut state, "y", ReplaceScope::File(a));
    assert_eq!(project.read("a.txt"), "y long y");
    assert_eq!(project.read("b.txt"), "x");
}

#[test]
fn a_file_changed_since_the_search_is_left_alone() {
    let project = Project::new("stale", &[("a.txt", "foo bar"), ("b.txt", "foo")]);
    let mut state = project.searched("foo", SearchFilters::default());
    std::fs::write(project.0.join("a.txt"), "now foo bar").unwrap();

    replace(&mut state, "baz", ReplaceScope::All);
    assert_eq!(project.read("a.txt"), "now foo bar");
    assert_eq!(project.read("b.txt"), "baz");
}

#[test]
fn an_open_file_is_changed_in_its_tab_and_not_saved() {
    let project = Project::new("open", &[("a.txt", "\u{e9}foo foo")]);
    let a = project.0.join("a.txt");
    let mut state = project.searched("foo", SearchFilters::default());
    open_or_focus_file(&mut state, a.clone());
    rerun(&mut state);

    replace(&mut state, "ba", ReplaceScope::All);
    let text = |state: &State| find_editor(state, &a).unwrap().document.text().to_string();
    assert_eq!(text(&state), "\u{e9}ba ba");
    assert_eq!(project.read("a.txt"), "\u{e9}foo foo");

    let _ = update(&mut state, Message::Search(SearchMsg::UndoReplace));
    assert_eq!(text(&state), "\u{e9}foo foo");
    assert!(!find_editor(&state, &a).unwrap().document.is_dirty());
}

#[test]
fn results_for_an_older_query_are_never_replaced() {
    let project = Project::new("older-query", &[("a.txt", "foo")]);
    let mut state = project.searched("foo", SearchFilters::default());
    let _ = update(&mut state, Message::SearchQueryChanged("fo".into()));
    replace(&mut state, "x", ReplaceScope::All);
    assert_eq!(project.read("a.txt"), "foo");
}

#[test]
fn a_file_change_repeats_the_search_on_screen() {
    let project = Project::new("refresh", &[("a.txt", "foo")]);
    let mut state = project.searched("foo", SearchFilters::default());
    focus_search(&mut state);
    let _ = update(&mut state, Message::FilesChanged(vec![WatchEvent::Changed(project.0.join("a.txt"))]));
    assert!(state.search.refreshing);
    assert!(state.search_query_changed_at.is_some());
}
