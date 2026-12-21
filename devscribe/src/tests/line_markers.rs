use super::*;

const CONFLICT: &str = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic\nz";

fn editor(name: &str, text: &str) -> EditorState {
    EditorState::new(Document::from_str(text), name.into())
}

#[test]
fn resolving_keeps_the_chosen_side_and_undoes_in_one_step() {
    for (resolution, expected) in
        [(Resolution::Ours, "a\nours\nz"), (Resolution::Theirs, "a\ntheirs\nz"), (Resolution::Both, "a\nours\ntheirs\nz")]
    {
        let mut editor = editor("a.txt", CONFLICT);
        assert!(editor.resolve_conflict(1, resolution));
        assert_eq!(editor.document.text().to_string(), expected);
        assert!(editor.line_markers().conflicts.is_empty());
        editor.undo();
        assert_eq!(editor.document.text().to_string(), CONFLICT);
        assert_eq!(editor.line_markers().conflicts.len(), 1);
    }
}

#[test]
fn a_conflict_at_the_end_without_a_newline_resolves_too() {
    let mut editor = editor("a.txt", "<<<<<<< HEAD\n=======\nx\n>>>>>>> t");
    assert!(!editor.resolve_conflict(2, Resolution::Ours));
    assert!(editor.resolve_conflict(0, Resolution::Ours));
    assert_eq!(editor.document.text().to_string(), "");
    assert_eq!(editor.cursor, CursorPos::default());
}

#[test]
fn the_test_at_the_cursor_is_the_one_above_it() {
    let mut editor = editor("a.rs", "use x;\n#[test]\nfn one() {\n}\n#[test]\nfn two() {}\n");
    assert_eq!(editor.line_markers().tests.iter().map(|t| t.line).collect::<Vec<_>>(), [2, 5]);
    assert_eq!(editor.test_at_cursor(), None);
    editor.cursor.line = 3;
    assert_eq!(editor.test_at_cursor().unwrap().name, "one");
}
