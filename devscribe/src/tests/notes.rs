use super::*;

/// A scratch dir with two Markdown files and one Rust file, removed on drop
/// along with the Notes session the test persisted.
struct Scratch {
    dir: PathBuf,
    a: PathBuf,
    b: PathBuf,
    rs: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-notes-scratch-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.md");
        let b = dir.join("b.markdown");
        let rs = dir.join("main.rs");
        std::fs::write(&a, "# A\n\nhello world\n").unwrap();
        std::fs::write(&b, "# B\n").unwrap();
        std::fs::write(&rs, "fn main() {}\n").unwrap();
        let canon = |p: PathBuf| p.canonicalize().unwrap();
        Self { a: canon(a), b: canon(b), rs: canon(rs), dir }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn notes_state(files: Vec<PathBuf>) -> State {
    let mut state = State::default();
    enter_markdown_mode(&mut state, files);
    state
}

fn forget(state: &State) {
    crate::session::forget(&state.root);
}

fn file_tabs(state: &State) -> Vec<PathBuf> {
    state
        .open_tabs
        .iter()
        .filter_map(|t| match t {
            OpenTab::File(e) => Some(e.path.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn launch_args_pick_the_mode() {
    let s = Scratch::new("args");
    let arg = |p: &Path| p.to_string_lossy().into_owned();

    assert_eq!(parse_launch_args(&[]), LaunchMode::Code(None));
    assert_eq!(parse_launch_args(&[arg(&s.dir)]), LaunchMode::Code(Some(s.dir.clone())));
    // A non-Markdown file opens its folder as a project.
    assert_eq!(parse_launch_args(&[arg(&s.rs)]), LaunchMode::Code(Some(s.dir.canonicalize().unwrap())));
    assert_eq!(parse_launch_args(&[arg(&s.a)]), LaunchMode::Markdown(vec![s.a.clone()]));
    assert_eq!(parse_launch_args(&[arg(&s.a), arg(&s.b)]), LaunchMode::Markdown(vec![s.a.clone(), s.b.clone()]));
    assert_eq!(parse_launch_args(&["--markdown".into()]), LaunchMode::Markdown(vec![]));
    assert_eq!(parse_launch_args(&["--notes".into(), arg(&s.a)]), LaunchMode::Markdown(vec![s.a.clone()]));
}

#[test]
fn markdown_path_detection() {
    assert!(is_markdown_path(Path::new("x/README.md")));
    assert!(is_markdown_path(Path::new("NOTES.MarkDown")));
    assert!(is_markdown_path(Path::new("page.mdx")));
    assert!(!is_markdown_path(Path::new("main.rs")));
    assert!(!is_markdown_path(Path::new("md")));
}

#[test]
fn entering_notes_mode_opens_files_without_a_project() {
    let s = Scratch::new("enter");
    let state = notes_state(vec![s.a.clone(), s.b.clone()]);
    assert_eq!(state.app_mode, AppMode::Markdown);
    assert!(!state.welcome_open);
    assert!(state.startup_reopen.is_none());
    assert_eq!(file_tabs(&state), vec![s.a.clone(), s.b.clone()]);
    assert_eq!(state.active_tab, Some(TabKey::File(s.b.clone())));
    forget(&state);
}

#[test]
fn notes_mode_with_nothing_to_open_starts_a_new_note() {
    let state = notes_state(Vec::new());
    let tabs = file_tabs(&state);
    assert_eq!(tabs.len(), 1);
    let editor = find_editor(&state, &tabs[0]).unwrap();
    assert!(editor.path.to_string_lossy().ends_with(".md"));
    assert_eq!(editor.language, Some(syntax::Language::Markdown));
    assert!(editor.markdown.is_some(), "a new note previews as Markdown");
    assert!(editor.document.path().is_none(), "untitled until saved");
    forget(&state);
}

#[test]
fn notes_mode_keeps_only_markdown_tabs() {
    let s = Scratch::new("guard");
    let mut state = notes_state(vec![s.a.clone()]);
    open_or_focus_file(&mut state, s.rs.clone());
    assert_eq!(file_tabs(&state), vec![s.a.clone()]);
    open_notes(&mut state, vec![s.rs.clone(), s.b.clone()]);
    assert_eq!(file_tabs(&state), vec![s.a.clone(), s.b.clone()]);
    forget(&state);
}

#[test]
fn code_mode_still_opens_any_file() {
    let s = Scratch::new("code");
    let mut state = State::default();
    open_or_focus_file(&mut state, s.rs.clone());
    assert_eq!(file_tabs(&state), vec![s.rs.clone()]);
}

#[test]
fn handoff_adds_tabs_without_duplicates() {
    let s = Scratch::new("handoff");
    let mut state = notes_state(vec![s.a.clone()]);
    let _ = update(&mut state, Message::MdOpenPaths(vec![s.b.clone(), s.a.clone(), s.rs.clone()]));
    assert_eq!(file_tabs(&state), vec![s.a.clone(), s.b.clone()]);
    assert_eq!(state.active_tab, Some(TabKey::File(s.a.clone())), "the last handed-off file is focused");
    // An empty hand-off just raises the window.
    let _ = update(&mut state, Message::MdOpenPaths(Vec::new()));
    assert_eq!(file_tabs(&state).len(), 2);
    forget(&state);
}

#[test]
fn shortcuts_are_rerouted_in_notes_mode() {
    let s = Scratch::new("route");
    let mut state = notes_state(vec![s.a.clone()]);
    state.md_layout = MdLayout::Preview;

    // Ctrl+E cycles the layout.
    let _ = update(&mut state, Message::ToggleQuickOpen);
    assert_eq!(state.md_layout, MdLayout::Edit);
    let _ = update(&mut state, Message::ToggleQuickOpen);
    assert_eq!(state.md_layout, MdLayout::Split);
    let _ = update(&mut state, Message::ToggleQuickOpen);
    assert_eq!(state.md_layout, MdLayout::Preview);
    assert!(!state.quick_open_open, "quick open never opens in Notes");

    // Ctrl+\ toggles the side-by-side preview.
    let _ = update(&mut state, Message::ToggleSplitView);
    assert_eq!(state.md_layout, MdLayout::Split);
    assert!(state.split_tab.is_none());
    let _ = update(&mut state, Message::ToggleSplitView);
    assert_eq!(state.md_layout, MdLayout::Preview);

    // Ctrl+N makes a new note rather than a sidebar draft.
    let _ = update(&mut state, Message::BeginDraft(DraftKind::NewFile));
    assert!(state.draft.is_none());
    assert_eq!(file_tabs(&state).len(), 2);

    // No search tab or chat in Notes.
    let _ = update(&mut state, Message::FocusSearchTab);
    assert_ne!(state.active_tab, Some(TabKey::Search));
    forget(&state);
}

#[test]
fn layout_keys_round_trip() {
    for layout in MdLayout::ALL {
        assert_eq!(MdLayout::from_key(layout.key()), Some(layout));
    }
    assert_eq!(MdLayout::from_key("bogus"), None);
    assert_eq!(MdLayout::default(), MdLayout::Preview);
    assert_eq!(crate::settings::Settings::default().notes_layout, MdLayout::Preview);
}

#[test]
fn notes_session_restores_open_notes() {
    let s = Scratch::new("session");
    let mut first = notes_state(vec![s.a.clone(), s.b.clone()]);
    let _ = update(&mut first, Message::TabPressed(TabKey::File(s.a.clone())));
    let root = first.root.clone();

    let mut second = State::default();
    second.app_mode = AppMode::Markdown;
    second.welcome_open = false;
    second.root = root.clone();
    restore_session(&mut second);
    assert_eq!(file_tabs(&second), vec![s.a.clone(), s.b.clone()]);
    assert_eq!(second.active_tab, Some(TabKey::File(s.a.clone())));
    crate::session::forget(&root);
}

#[test]
fn word_count_and_reading_time() {
    assert_eq!(word_count("# Title\n\n- one two\n- three | --- |"), 4);
    assert_eq!(word_count(""), 0);
    assert_eq!(reading_minutes(0), 1);
    assert_eq!(reading_minutes(200), 1);
    assert_eq!(reading_minutes(201), 2);
}
