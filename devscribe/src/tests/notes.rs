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
fn editor_args_open_folders_and_files() {
    let s = Scratch::new("args");
    let arg = |p: &Path| p.to_string_lossy().into_owned();
    let code = |project: Option<&Path>, files: &[&Path]| LaunchMode::Code {
        project: project.map(Path::to_path_buf),
        files: files.iter().map(|f| f.canonicalize().unwrap()).collect(),
    };
    let dir = s.dir.canonicalize().unwrap();

    assert_eq!(parse_editor_args(&[]), code(None, &[]));
    assert_eq!(parse_editor_args(&[arg(&s.dir)]), code(Some(&s.dir), &[]));
    // Files open in their own folder, Markdown ones too.
    assert_eq!(parse_editor_args(&[arg(&s.rs)]), code(Some(&dir), &[&s.rs]));
    assert_eq!(parse_editor_args(&["--markdown".into(), arg(&s.a), arg(&s.b)]), code(Some(&dir), &[&s.a, &s.b]));
    assert_eq!(parse_editor_args(&[arg(&s.dir.join("missing.rs"))]), code(None, &[]));
}

#[test]
fn notes_args_keep_only_markdown_files() {
    let s = Scratch::new("notes-args");
    let arg = |p: &Path| p.to_string_lossy().into_owned();
    assert!(parse_notes_args(&[]).is_empty());
    assert_eq!(parse_notes_args(&["--markdown".into(), arg(&s.a), arg(&s.rs), arg(&s.dir), arg(&s.b)]), vec![s.a.clone(), s.b.clone()]);
}

#[test]
fn files_from_the_command_line_open_once_the_project_has_loaded() {
    let s = Scratch::new("cli-files");
    let root = s.dir.canonicalize().unwrap();
    let file = s.a.canonicalize().unwrap();
    let mut state = State { pending_open_files: vec![file.clone()], ..State::default() };
    let loaded = LoadedProject { root: root.clone(), snapshot: snapshot_project(&root, false) };
    let _ = update(&mut state, Message::ProjectLoaded(Box::new(loaded)));
    assert_eq!(state.app_mode, AppMode::Code);
    assert_eq!(file_tabs(&state), vec![file.clone()]);
    assert_eq!(state.active_tab, Some(TabKey::File(file)));
    assert!(state.pending_open_files.is_empty());
    crate::session::forget(&state.root);
}

#[test]
fn the_editor_only_offers_notes_when_it_is_installed() {
    let s = Scratch::new("companion");
    let mut state = State::default();
    open_or_focus_file(&mut state, s.a.clone());
    let offered = |state: &State| all_palette_entries(state).iter().any(|e| matches!(e.action, PaletteAction::OpenInNotes(_)));
    assert!(!offered(&state));
    state.companion_installed = true;
    assert!(offered(&state));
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

// ---------------------------------------------------------------------
// Formatting toolbar (`MdFormat`)
// ---------------------------------------------------------------------

fn md(text: &str) -> EditorState {
    EditorState::new(Document::from_str(text), PathBuf::from("note.md"))
}

fn body(editor: &EditorState) -> String {
    editor.document.text().to_string()
}

/// Selects from `(line, col)` `a` to `b` (the caret ends at `b`).
fn select(editor: &mut EditorState, a: (usize, usize), b: (usize, usize)) {
    editor.selection_anchor = Some(CursorPos { line: a.0, col: a.1 });
    editor.cursor = CursorPos { line: b.0, col: b.1 };
}

fn caret(editor: &mut EditorState, line: usize, col: usize) {
    editor.selection_anchor = None;
    editor.cursor = CursorPos { line, col };
}

fn selected(editor: &EditorState) -> String {
    editor.selected_text().unwrap_or_default()
}

#[test]
fn bold_wraps_the_selection_and_toggles_back() {
    let mut e = md("say hello world\n");
    select(&mut e, (0, 4), (0, 9));
    assert!(e.apply_md_format(MdFormat::Bold));
    assert_eq!(body(&e), "say **hello** world\n");
    assert_eq!(selected(&e), "hello", "the same text stays selected");
    e.apply_md_format(MdFormat::Bold);
    assert_eq!(body(&e), "say hello world\n");
    assert_eq!(selected(&e), "hello");
    // Selecting the markers too unwraps as well.
    e.apply_md_format(MdFormat::Bold);
    select(&mut e, (0, 4), (0, 13));
    e.apply_md_format(MdFormat::Bold);
    assert_eq!(body(&e), "say hello world\n");
    assert_eq!(selected(&e), "hello");
}

#[test]
fn bold_and_italic_combine_and_separate() {
    let mut e = md("word\n");
    select(&mut e, (0, 0), (0, 4));
    e.apply_md_format(MdFormat::Bold);
    e.apply_md_format(MdFormat::Italic);
    assert_eq!(body(&e), "***word***\n");
    e.apply_md_format(MdFormat::Bold);
    assert_eq!(body(&e), "*word*\n", "removing bold leaves italic");
    e.apply_md_format(MdFormat::Italic);
    assert_eq!(body(&e), "word\n");
}

#[test]
fn italic_inside_bold_wraps_rather_than_eating_a_star() {
    let mut e = md("**word**\n");
    select(&mut e, (0, 2), (0, 6));
    e.apply_md_format(MdFormat::Italic);
    assert_eq!(body(&e), "***word***\n");
}

#[test]
fn inline_style_without_selection_uses_the_word_under_the_caret() {
    let mut e = md("one two three\n");
    caret(&mut e, 0, 5);
    e.apply_md_format(MdFormat::Bold);
    assert_eq!(body(&e), "one **two** three\n");
    assert_eq!(e.cursor, CursorPos { line: 0, col: 7 }, "caret keeps its place in the word");
    e.apply_md_format(MdFormat::Bold);
    assert_eq!(body(&e), "one two three\n");
    assert_eq!(e.cursor, CursorPos { line: 0, col: 5 });
}

#[test]
fn inline_style_in_empty_space_inserts_a_pair_and_removes_it_again() {
    let mut e = md("a \n");
    caret(&mut e, 0, 2);
    e.apply_md_format(MdFormat::Bold);
    assert_eq!(body(&e), "a ****\n");
    assert_eq!(e.cursor, CursorPos { line: 0, col: 4 });
    e.apply_md_format(MdFormat::Bold);
    assert_eq!(body(&e), "a \n");
    assert_eq!(e.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn strikethrough_and_code_toggle() {
    let mut e = md("x gone y\n");
    select(&mut e, (0, 2), (0, 6));
    e.apply_md_format(MdFormat::Strikethrough);
    assert_eq!(body(&e), "x ~~gone~~ y\n");
    e.apply_md_format(MdFormat::Strikethrough);
    assert_eq!(body(&e), "x gone y\n");
    e.apply_md_format(MdFormat::InlineCode);
    assert_eq!(body(&e), "x `gone` y\n");
    e.apply_md_format(MdFormat::InlineCode);
    assert_eq!(body(&e), "x gone y\n");
}

#[test]
fn link_selects_the_part_to_type_next() {
    let mut e = md("see docs\n");
    select(&mut e, (0, 4), (0, 8));
    e.apply_md_format(MdFormat::Link);
    assert_eq!(body(&e), "see [docs](url)\n");
    assert_eq!(selected(&e), "url");

    let mut e = md("\n");
    e.apply_md_format(MdFormat::Link);
    assert_eq!(body(&e), "[text](url)\n");
    assert_eq!(selected(&e), "text");

    let mut e = md("https://example.com\n");
    select(&mut e, (0, 0), (0, 19));
    e.apply_md_format(MdFormat::Link);
    assert_eq!(body(&e), "[](https://example.com)\n");
    assert_eq!(e.cursor, CursorPos { line: 0, col: 1 });
    assert!(e.selection().is_none());
}

#[test]
fn headings_set_switch_and_clear() {
    let mut e = md("Title\n");
    caret(&mut e, 0, 2);
    e.apply_md_format(MdFormat::Heading(1));
    assert_eq!(body(&e), "# Title\n");
    assert_eq!(e.cursor, CursorPos { line: 0, col: 4 }, "caret follows its text");
    e.apply_md_format(MdFormat::Heading(2));
    assert_eq!(body(&e), "## Title\n");
    e.apply_md_format(MdFormat::Heading(2));
    assert_eq!(body(&e), "Title\n");
    // `#tag` isn't a heading, so it gets one in front rather than replaced.
    let mut e = md("#tag\n");
    e.apply_md_format(MdFormat::Heading(1));
    assert_eq!(body(&e), "# #tag\n");
}

#[test]
fn lists_apply_to_every_selected_line_skipping_blanks() {
    let mut e = md("a\n\nb\nc\n");
    select(&mut e, (0, 0), (3, 1));
    e.apply_md_format(MdFormat::BulletList);
    assert_eq!(body(&e), "- a\n\n- b\n- c\n");
    e.apply_md_format(MdFormat::NumberedList);
    assert_eq!(body(&e), "1. a\n\n2. b\n3. c\n", "bullets turn into a numbered run");
    e.apply_md_format(MdFormat::TaskList);
    assert_eq!(body(&e), "- [ ] a\n\n- [ ] b\n- [ ] c\n");
    e.apply_md_format(MdFormat::TaskList);
    assert_eq!(body(&e), "a\n\nb\nc\n", "all already tasks: toggles off");
}

#[test]
fn list_keeps_indentation_and_mixed_lines_complete() {
    let mut e = md("  - x\n  y\n");
    select(&mut e, (0, 0), (1, 3));
    e.apply_md_format(MdFormat::BulletList);
    assert_eq!(body(&e), "  - x\n  - y\n");
}

#[test]
fn list_on_an_empty_line_starts_one() {
    let mut e = md("\n");
    e.apply_md_format(MdFormat::BulletList);
    assert_eq!(body(&e), "- \n");
    assert_eq!(e.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn quote_toggles_and_keeps_the_block_together() {
    let mut e = md("one\n\ntwo\n");
    select(&mut e, (0, 0), (2, 3));
    e.apply_md_format(MdFormat::Quote);
    assert_eq!(body(&e), "> one\n>\n> two\n");
    e.apply_md_format(MdFormat::Quote);
    assert_eq!(body(&e), "one\n\ntwo\n");
}

#[test]
fn code_block_fences_and_unfences() {
    let mut e = md("let x = 1;\nlet y = 2;\n");
    select(&mut e, (0, 0), (1, 10));
    e.apply_md_format(MdFormat::CodeBlock);
    assert_eq!(body(&e), "```\nlet x = 1;\nlet y = 2;\n```\n");
    assert_eq!(selected(&e), "let x = 1;\nlet y = 2;");
    select(&mut e, (0, 0), (3, 3));
    e.apply_md_format(MdFormat::CodeBlock);
    assert_eq!(body(&e), "let x = 1;\nlet y = 2;\n");

    let mut e = md("\n");
    e.apply_md_format(MdFormat::CodeBlock);
    assert_eq!(body(&e), "```\n\n```\n");
    assert_eq!(e.cursor, CursorPos { line: 1, col: 0 });
}

#[test]
fn rule_and_table_go_on_their_own_lines() {
    let mut e = md("text\n");
    caret(&mut e, 0, 2);
    e.apply_md_format(MdFormat::Rule);
    assert_eq!(body(&e), "text\n\n---\n\n");
    assert_eq!(e.cursor, CursorPos { line: 3, col: 0 });

    let mut e = md("\n");
    e.apply_md_format(MdFormat::Table);
    assert!(body(&e).starts_with("| Column | Column |\n| ------ | ------ |\n"));
    assert_eq!(selected(&e), "Column", "the first header cell is ready to type over");
}

#[test]
fn each_format_is_one_undo_step() {
    let mut e = md("a\nb\n");
    select(&mut e, (0, 0), (1, 1));
    e.apply_md_format(MdFormat::NumberedList);
    assert_eq!(body(&e), "1. a\n2. b\n");
    assert!(e.undo());
    assert_eq!(body(&e), "a\nb\n");
}

#[test]
fn format_message_edits_the_active_note_and_leaves_preview() {
    let s = Scratch::new("format");
    let mut state = notes_state(vec![s.a.clone()]);
    state.md_layout = MdLayout::Preview;
    {
        let editor = find_editor_mut(&mut state, &s.a).unwrap();
        editor.selection_anchor = Some(CursorPos { line: 2, col: 0 });
        editor.cursor = CursorPos { line: 2, col: 5 };
    }
    let _ = update(&mut state, Message::MdFormat(MdFormat::Bold));
    let editor = find_editor(&state, &s.a).unwrap();
    assert_eq!(editor.document.text().to_string(), "# A\n\n**hello** world\n");
    assert!(editor.document.is_dirty());
    assert_eq!(state.md_layout, MdLayout::Edit, "formatting switches Preview to Edit");
    forget(&state);
}

// ---------------------------------------------------------------------
// Split scroll sync
// ---------------------------------------------------------------------

#[test]
fn heading_lines_skip_code_fences_and_nested_headings() {
    let source = "# One\n\ntext\n\n```\n# not a heading\n```\n\nTwo\n===\n\n> # quoted\n\n## Three\n";
    assert_eq!(markdown_heading_lines(source), vec![0, 8, 13]);
}

#[test]
fn scroll_mapping_is_piecewise_linear_and_invertible() {
    let anchors = vec![(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)];
    assert_eq!(map_scroll(&anchors, 0.0, true), 0.0);
    assert!((map_scroll(&anchors, 0.25, true) - 0.125).abs() < 1e-6);
    assert!((map_scroll(&anchors, 0.75, true) - 0.625).abs() < 1e-6);
    assert_eq!(map_scroll(&anchors, 1.0, true), 1.0);
    for x in [0.1f32, 0.3, 0.5, 0.8] {
        let there = map_scroll(&anchors, x, true);
        assert!((map_scroll(&anchors, there, false) - x).abs() < 1e-5);
    }
    // Out-of-range input clamps.
    assert_eq!(map_scroll(&anchors, 2.0, true), 1.0);
    assert_eq!(map_scroll(&anchors, -1.0, false), 0.0);
}

fn long_note(dir: &Path) -> PathBuf {
    let mut text = String::new();
    for section in 0..6 {
        text.push_str(&format!("## Section {section}\n\n"));
        for line in 0..30 {
            text.push_str(&format!("line {line} of section {section}\n"));
        }
        text.push('\n');
    }
    let path = dir.join("long.md");
    std::fs::write(&path, text).unwrap();
    path.canonicalize().unwrap()
}

#[test]
fn scroll_anchors_follow_headings_and_only_grow() {
    let s = Scratch::new("anchors");
    let path = long_note(&s.dir);
    let editor = EditorState::new(Document::open(&path).unwrap(), path);
    assert_eq!(editor.markdown_headings.len(), 6);
    let anchors = scroll_sync_anchors(&editor, 14.0, false, &MdScrollSync::default()).expect("long enough to scroll");
    assert_eq!(anchors.first(), Some(&(0.0, 0.0)));
    assert_eq!(anchors.last(), Some(&(1.0, 1.0)));
    assert!(anchors.len() > 2, "headings become anchors: {anchors:?}");
    assert!(anchors.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 > w[0].1), "{anchors:?}");
}

#[test]
fn short_notes_have_nothing_to_sync() {
    let editor = md("# Hi\n");
    assert!(scroll_sync_anchors(&editor, 14.0, false, &MdScrollSync::default()).is_none());
}

fn split_state(s: &Scratch) -> (State, PathBuf) {
    let path = long_note(&s.dir);
    let mut state = notes_state(vec![path.clone()]);
    state.md_layout = MdLayout::Split;
    state.notes_scroll_sync = true;
    find_editor_mut(&mut state, &path).unwrap().viewport_height = 400.0;
    (state, path)
}

#[test]
fn editor_scrolling_moves_the_preview() {
    let s = Scratch::new("sync-editor");
    let (mut state, path) = split_state(&s);
    let _ = update(&mut state, Message::Noop);
    assert_eq!(state.md_scroll_sync.path.as_ref(), Some(&path));
    assert_eq!(state.md_scroll_sync.preview, 0.0);

    find_editor_mut(&mut state, &path).unwrap().scroll_offset = 1000.0;
    let _ = update(&mut state, Message::Noop);
    let first = state.md_scroll_sync.preview;
    assert!(first > 0.0 && first < 1.0, "{first}");
    assert_eq!(state.md_scroll_sync.editor_offset, 1000.0);

    find_editor_mut(&mut state, &path).unwrap().scroll_offset = 2000.0;
    let _ = update(&mut state, Message::Noop);
    assert!(state.md_scroll_sync.preview > first, "further down the editor is further down the preview");
    forget(&state);
}

#[test]
fn preview_scrolling_moves_the_editor_but_ignores_echoes_and_relayouts() {
    let s = Scratch::new("sync-preview");
    let (mut state, path) = split_state(&s);
    let _ = update(&mut state, Message::Noop);
    let scroll = |abs_y: f32, rel_y: f32| PreviewScroll { abs_y, rel_y, content_height: 6000.0, viewport_height: 600.0 };

    let _ = update(&mut state, Message::MdPreviewScrolled(scroll(2700.0, 0.5)));
    let offset = find_editor(&state, &path).unwrap().scroll_offset;
    assert!(offset > 0.0, "the editor followed the preview");
    assert_eq!(state.md_scroll_sync.editor_offset, offset);

    // A relayout: relative offset changed, absolute didn't — not the user.
    let _ = update(&mut state, Message::MdPreviewScrolled(scroll(2700.0, 0.45)));
    assert_eq!(find_editor(&state, &path).unwrap().scroll_offset, offset);

    // The echo of our own snap (same relative offset we set) is ignored too.
    find_editor_mut(&mut state, &path).unwrap().scroll_offset = 300.0;
    let _ = update(&mut state, Message::Noop);
    let synced = state.md_scroll_sync.preview;
    let _ = update(&mut state, Message::MdPreviewScrolled(scroll(1234.0, synced)));
    assert_eq!(find_editor(&state, &path).unwrap().scroll_offset, 300.0);
    forget(&state);
}

#[test]
fn scroll_sync_only_runs_in_split_with_sync_on() {
    let s = Scratch::new("sync-off");
    let (mut state, path) = split_state(&s);
    let _ = update(&mut state, Message::MdToggleScrollSync);
    assert!(!state.notes_scroll_sync);
    let scroll = PreviewScroll { abs_y: 2700.0, rel_y: 0.5, content_height: 6000.0, viewport_height: 600.0 };
    let _ = update(&mut state, Message::MdPreviewScrolled(scroll));
    assert_eq!(find_editor(&state, &path).unwrap().scroll_offset, 0.0);
    assert!(state.md_scroll_sync.path.is_none());

    let _ = update(&mut state, Message::MdToggleScrollSync);
    state.md_layout = MdLayout::Edit;
    let _ = update(&mut state, Message::MdPreviewScrolled(PreviewScroll { abs_y: 100.0, ..scroll }));
    assert_eq!(find_editor(&state, &path).unwrap().scroll_offset, 0.0);
    forget(&state);
}

// ---------------------------------------------------------------------
// Notes-folder sidebar
// ---------------------------------------------------------------------

/// `root/` with notes at the top, in a subfolder, in a folder without any
/// Markdown, and in a hidden folder.
fn notes_tree(tag: &str) -> Scratch {
    let s = Scratch::new(tag);
    for dir in ["Projects/deep", "assets", ".hidden", "node_modules/pkg"] {
        std::fs::create_dir_all(s.dir.join(dir)).unwrap();
    }
    for file in ["Zebra.md", "projects/x.md", "Projects/plan.md", "Projects/deep/idea.markdown", "assets/logo.png", ".hidden/secret.md", "node_modules/pkg/README.md"] {
        let path = s.dir.join(file);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, "# x\n").unwrap();
    }
    s
}

fn names(entries: &[&NotesEntry]) -> Vec<String> {
    entries.iter().map(|e| format!("{}{}{}", "  ".repeat(e.depth), e.name, if e.is_dir { "/" } else { "" })).collect()
}

#[test]
fn folder_scan_lists_markdown_folders_first_and_skips_the_rest() {
    let s = notes_tree("scan");
    let entries = scan_notes_folder(&s.dir);
    let all: Vec<&NotesEntry> = entries.iter().collect();
    assert_eq!(
        names(&all),
        vec![
            "Projects/",
            "  deep/",
            "    idea.markdown",
            "  plan.md",
            "projects/",
            "  x.md",
            "a.md",
            "b.markdown",
            "Zebra.md",
        ]
    );
}

#[test]
fn sidebar_folds_folders_and_filters_by_path() {
    let s = notes_tree("filter");
    let mut state = notes_state(vec![]);
    state.notes_folder = Some(s.dir.clone());
    state.notes_sidebar_open = true;
    let _ = update(&mut state, Message::NotesFolderScanned(s.dir.clone(), scan_notes_folder(&s.dir)));
    assert_eq!(visible_notes_entries(&state).len(), 9);

    let _ = update(&mut state, Message::NotesToggleDir(s.dir.join("Projects")));
    assert_eq!(names(&visible_notes_entries(&state)), vec!["Projects/", "projects/", "  x.md", "a.md", "b.markdown", "Zebra.md"]);
    let _ = update(&mut state, Message::NotesToggleDir(s.dir.join("Projects")));
    assert_eq!(visible_notes_entries(&state).len(), 9);

    // The filter matches paths below the notes folder, files only.
    let _ = update(&mut state, Message::NotesFilterChanged("deep".into()));
    assert_eq!(names(&visible_notes_entries(&state)), vec!["    idea.markdown"]);
    let _ = update(&mut state, Message::NotesFilterChanged("PLAN".into()));
    assert_eq!(names(&visible_notes_entries(&state)), vec!["  plan.md"]);
    forget(&state);
}

#[test]
fn stale_scans_of_another_folder_are_dropped() {
    let s = notes_tree("stale");
    let mut state = notes_state(vec![]);
    state.notes_folder = Some(s.dir.join("Projects"));
    let _ = update(&mut state, Message::NotesFolderScanned(s.dir.clone(), scan_notes_folder(&s.dir)));
    assert!(state.notes_entries.is_empty());
    forget(&state);
}

#[test]
fn sidebar_opens_notes_and_creates_new_ones_in_the_folder() {
    let s = notes_tree("sidebar-open");
    let mut state = notes_state(vec![]);
    let task = update(&mut state, Message::NotesFolderPicked(Some(s.dir.clone())));
    drop(task);
    assert_eq!(state.notes_folder.as_deref(), Some(s.dir.as_path()));
    assert!(state.notes_sidebar_open, "picking a folder shows the sidebar");

    let plan = s.dir.join("Projects/plan.md");
    let _ = update(&mut state, Message::NotesOpenFile(plan.clone()));
    assert_eq!(active_file_path(&state).as_deref(), Some(plan.canonicalize().unwrap().as_path()));

    state.md_layout = MdLayout::Preview;
    let _ = update(&mut state, Message::NotesNewInFolder);
    let created = s.dir.join("Untitled.md");
    assert!(created.is_file());
    assert_eq!(active_file_path(&state).as_deref(), Some(created.canonicalize().unwrap().as_path()));
    assert_eq!(state.md_layout, MdLayout::Edit, "a new empty note opens for editing");
    let _ = update(&mut state, Message::NotesNewInFolder);
    assert!(s.dir.join("Untitled 2.md").is_file());
    forget(&state);
}

#[test]
fn ctrl_shift_e_toggles_the_sidebar_in_notes_mode() {
    let mut state = notes_state(vec![]);
    assert!(!state.notes_sidebar_open);
    let _ = update(&mut state, Message::RevealActiveInTree);
    assert!(state.notes_sidebar_open);
    let _ = update(&mut state, Message::NotesToggleSidebar);
    assert!(!state.notes_sidebar_open);
    forget(&state);
}

#[test]
fn dialogs_start_in_the_notes_folder_for_untitled_notes() {
    let s = notes_tree("dialog-dir");
    let mut state = notes_state(vec![]);
    state.notes_folder = Some(s.dir.clone());
    // The only tab is a fresh untitled note, which has no folder of its own.
    assert_eq!(notes_dialog_dir(&state), Some(s.dir.clone()));
    forget(&state);
}
