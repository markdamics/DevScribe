use super::*;

struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-inline-edit-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(f: &Folder, text: &str) -> (State, PathBuf) {
    let path = f.0.join("main.rs");
    std::fs::write(&path, text).unwrap();
    let mut state = State::default();
    state.root = f.0.clone();
    open_or_focus_file(&mut state, path.clone());
    (state, path)
}

fn text_of(state: &State, path: &Path) -> String {
    find_editor(state, path).unwrap().document.text().to_string()
}

#[test]
fn start_takes_whole_selected_lines() {
    let f = Folder::new("lines");
    let (mut state, path) = open(&f, "fn a() {\n    let x = 1;\n    let y = 2;\n}\n");
    let editor = find_editor_mut(&mut state, &path).unwrap();
    // From the middle of line 1 to the start of line 3: lines 1-2.
    editor.selection_anchor = Some(CursorPos { line: 1, col: 8 });
    editor.cursor = CursorPos { line: 3, col: 0 };
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Start));
    let edit = state.inline_edit.as_ref().expect("opened");
    assert_eq!((edit.first_line, edit.last_line), (1, 2));
    assert_eq!(edit.original, "    let x = 1;\n    let y = 2;");
    assert!(edit.fix.is_none() && edit.instruction.is_empty() && !edit.busy);
}

#[test]
fn start_without_selection_takes_the_cursor_line() {
    let f = Folder::new("cursor");
    let (mut state, path) = open(&f, "a\nb\nc\n");
    find_editor_mut(&mut state, &path).unwrap().cursor = CursorPos { line: 1, col: 0 };
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Start));
    assert_eq!(state.inline_edit.as_ref().unwrap().original, "b");
}

#[test]
fn accept_replaces_the_region_as_one_undo_step() {
    let f = Folder::new("accept");
    let (mut state, path) = open(&f, "a\nb\nc\n");
    find_editor_mut(&mut state, &path).unwrap().cursor = CursorPos { line: 1, col: 0 };
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Start));
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Input("uppercase".into())));
    // Pretend the request went out and came back.
    let edit = state.inline_edit.as_mut().unwrap();
    edit.asked = Some("uppercase".into());
    let generation = edit.generation;
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Result(generation, Ok("```\nB\nB2\n```\n".into()))));
    let edit = state.inline_edit.as_ref().unwrap();
    assert_eq!(edit.proposal, Some(Ok("B\nB2".into())));
    assert!(edit.ready_to_accept());

    // Enter with the same instruction accepts.
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Submit));
    assert!(state.inline_edit.is_none());
    assert_eq!(text_of(&state, &path), "a\nB\nB2\nc\n");
    assert!(find_editor(&state, &path).unwrap().document.is_dirty(), "not saved");

    let _ = update(&mut state, Message::EditorUndo { pane: Pane::Primary });
    assert_eq!(text_of(&state, &path), "a\nb\nc\n");
}

#[test]
fn stale_answers_and_changed_code_are_not_applied() {
    let f = Folder::new("stale");
    let (mut state, path) = open(&f, "a\nb\n");
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Start));
    let generation = state.inline_edit.as_ref().unwrap().generation;
    // An answer to an older request is dropped.
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Result(generation + 5, Ok("X".into()))));
    assert!(state.inline_edit.as_ref().unwrap().proposal.is_none());

    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Result(generation, Ok("X".into()))));
    // The line changes before Accept.
    let editor = find_editor_mut(&mut state, &path).unwrap();
    editor.cursor = CursorPos { line: 0, col: 1 };
    editor.insert_text("!");
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Accept));
    assert_eq!(text_of(&state, &path), "a!\nb\n");
    assert!(matches!(state.inline_edit.as_ref().unwrap().proposal, Some(Err(_))));
}

#[test]
fn escape_closes_the_panel() {
    let f = Folder::new("escape");
    let (mut state, _path) = open(&f, "a\n");
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::Start));
    let _ = update(&mut state, Message::EscapePressed);
    assert!(state.inline_edit.is_none());
}

#[test]
fn fix_with_ai_targets_the_diagnostic_and_fills_the_instruction() {
    let f = Folder::new("fix");
    let src: String = (0..20).map(|i| format!("line {i}\n")).collect();
    let (mut state, path) = open(&f, &src);
    let editor = find_editor_mut(&mut state, &path).unwrap();
    editor.diagnostics = std::rc::Rc::new(vec![
        EditorDiagnostic {
            start: CursorPos { line: 10, col: 0 },
            end: CursorPos { line: 10, col: 4 },
            severity: lsp::DiagnosticSeverity::WARNING,
            message: "unused variable".into(),
        },
        EditorDiagnostic {
            start: CursorPos { line: 10, col: 5 },
            end: CursorPos { line: 10, col: 7 },
            severity: lsp::DiagnosticSeverity::ERROR,
            message: "mismatched types\nexpected i32".into(),
        },
    ]);
    editor.cursor = CursorPos { line: 10, col: 6 };
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::FixAtCursor));
    let edit = state.inline_edit.as_ref().expect("opened");
    assert_eq!((edit.first_line, edit.last_line), (7, 13));
    assert_eq!(edit.instruction, "Fix this error on line 11: mismatched types");
    assert!(edit.fix.as_deref().unwrap().contains("expected i32"));
    assert!(edit.busy, "sent straight away");
}

#[test]
fn diagnostic_at_prefers_one_covering_the_cursor_else_the_most_severe() {
    let mut editor = EditorState::new(Document::from_str("abcdefgh\n"), PathBuf::from("t.rs"));
    let diag = |c0, c1, severity, message: &str| EditorDiagnostic {
        start: CursorPos { line: 0, col: c0 },
        end: CursorPos { line: 0, col: c1 },
        severity,
        message: message.into(),
    };
    editor.diagnostics = std::rc::Rc::new(vec![
        diag(0, 2, lsp::DiagnosticSeverity::HINT, "hint"),
        diag(4, 6, lsp::DiagnosticSeverity::ERROR, "error"),
    ]);
    assert_eq!(diagnostic_at(&editor, CursorPos { line: 0, col: 1 }).unwrap().message, "hint");
    assert_eq!(diagnostic_at(&editor, CursorPos { line: 0, col: 7 }).unwrap().message, "error");
    assert!(diagnostic_at(&editor, CursorPos { line: 1, col: 0 }).is_none());
}

#[test]
fn fix_without_a_diagnostic_does_nothing() {
    let f = Folder::new("nodiag");
    let (mut state, _path) = open(&f, "a\n");
    let _ = update(&mut state, Message::InlineEdit(InlineEditMsg::FixAtCursor));
    assert!(state.inline_edit.is_none());
}

#[test]
fn clean_answer_strips_fences_and_tags_but_keeps_indentation() {
    assert_eq!(clean_answer("```rust\n    let x = 1;\n```\n", false), "    let x = 1;");
    assert_eq!(clean_answer("\n\n    a\n    b\n\n", false), "    a\n    b");
    assert_eq!(clean_answer("<region>\nx\n</region>", false), "x");
    assert_eq!(clean_answer("a\nb", true), "a\r\nb");
    assert_eq!(clean_answer("plain", false), "plain");
}
