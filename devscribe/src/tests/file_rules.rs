use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, config: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-rules-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".editorconfig"), format!("root = true\n[*]\n{config}")).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn opened(path: &Path) -> State {
    let mut state = State::default();
    open_or_focus_file(&mut state, path.to_path_buf());
    state
}

fn text(state: &State) -> String {
    active_editor(state).unwrap().document.text().to_string()
}

#[test]
fn indenting_follows_the_project() {
    let dir = Dir::new("indent", "indent_style = tab\n[*.py]\nindent_style = space\nindent_size = 2\n");
    let mut go = EditorState::open(&dir.file("a.go", "f {")).unwrap();
    go.cursor.col = 3;
    go.insert_newline_smart(4);
    assert_eq!(go.document.text().to_string(), "f {\n\t");

    let mut py = EditorState::open(&dir.file("a.py", "x\n  y")).unwrap();
    py.indent(4);
    assert_eq!(py.document.text().to_string(), "  x\n  y");
    py.cursor = CursorPos { line: 1, col: 3 };
    assert!(py.dedent(4));
    assert_eq!(py.document.text().to_string(), "  x\ny");
    assert_eq!(py.cursor.col, 1);
}

#[test]
fn without_rules_the_setting_is_used() {
    let dir = Dir::new("none", "");
    let mut editor = EditorState::open(&dir.file("a.txt", "x")).unwrap();
    editor.indent(3);
    assert_eq!(editor.document.text().to_string(), "   x");
    assert!(!editor.apply_save_rules(false));
}

#[test]
fn saving_trims_ends_with_a_newline_and_converts_line_endings_in_one_undo_step() {
    let dir = Dir::new("save", "trim_trailing_whitespace = true\ninsert_final_newline = true\nend_of_line = crlf\n");
    let path = dir.file("a.txt", "one  \n\ttwo\t\n\nend ");
    let mut state = opened(&path);
    find_editor_mut(&mut state, &path).unwrap().cursor = CursorPos { line: 3, col: 4 };
    let _ = save_current_file(&mut state);

    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\r\n\ttwo\r\n\r\nend\r\n");
    let editor = active_editor(&state).unwrap();
    assert_eq!(editor.cursor, CursorPos { line: 3, col: 3 });
    assert!(!editor.document.is_dirty());

    assert!(find_editor_mut(&mut state, &path).unwrap().undo());
    assert_eq!(text(&state), "one  \n\ttwo\t\n\nend ");
}

#[test]
fn a_file_of_blanks_or_nothing_gets_no_extra_newline() {
    let dir = Dir::new("blank", "trim_trailing_whitespace = true\ninsert_final_newline = true\n");
    for (before, after) in [("", ""), ("a\n", "a\n"), ("a\n  ", "a\n")] {
        let mut editor = EditorState::open(&dir.file("a.txt", before)).unwrap();
        editor.apply_save_rules(false);
        assert_eq!(editor.document.text().to_string(), after, "{before:?}");
    }
}

#[test]
fn an_automatic_save_leaves_the_line_being_typed_alone() {
    let dir = Dir::new("auto", "trim_trailing_whitespace = true\n");
    let path = dir.file("a.txt", "one \nx");
    let mut state = opened(&path);
    let editor = find_editor_mut(&mut state, &path).unwrap();
    editor.cursor = CursorPos { line: 1, col: 1 };
    editor.insert_text("  ");
    mark_edited(&mut state, &path);
    save_all_dirty_files(&mut state);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\nx  ");
    assert_eq!(active_editor(&state).unwrap().cursor.col, 3);
}

#[test]
fn rules_change_with_their_file() {
    let dir = Dir::new("change", "indent_size = 2\n");
    let mut state = opened(&dir.file("a.txt", ""));
    let config = dir.file(".editorconfig", "[*]\nindent_size = 8\n");
    let _ = update(&mut state, Message::FilesChanged(vec![WatchEvent::Changed(config)]));
    assert_eq!(active_editor(&state).unwrap().indent_width(4), 8);
}

#[test]
fn a_legacy_file_keeps_its_encoding_when_saved() {
    let dir = Dir::new("legacy", "charset = latin1\n");
    let path = dir.file("a.txt", b"caf\xe9\n");
    let mut state = opened(&path);
    assert_eq!(text(&state), "caf\u{e9}\n");
    find_editor_mut(&mut state, &path).unwrap().insert_text("\u{e0} ");
    let _ = save_current_file(&mut state);
    assert_eq!(std::fs::read(&path).unwrap(), b"\xe0 caf\xe9\n");
}

#[test]
fn a_wrong_guess_can_be_reopened_and_a_file_converted() {
    let dir = Dir::new("reopen", "");
    let path = dir.file("a.txt", b"\xcf\xf0\n");
    let mut state = opened(&path);
    let cyrillic = Encoding::ALL.into_iter().find(|e| e.label() == "windows-1251").unwrap();
    update_encoding(&mut state, EncodingMsg::Reopen(cyrillic));
    assert_eq!(text(&state), "\u{41f}\u{440}\n");

    update_encoding(&mut state, EncodingMsg::SaveWith(Encoding::Utf8));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "\u{41f}\u{440}\n");
}

#[test]
fn an_encoding_that_cannot_hold_the_text_is_not_kept() {
    let dir = Dir::new("cannot", "");
    let path = dir.file("a.txt", "\u{41f}\u{440}\n");
    let mut state = opened(&path);
    let latin = Encoding::ALL.into_iter().find(|e| e.label() == "windows-1252").unwrap();
    update_encoding(&mut state, EncodingMsg::SaveWith(latin));
    assert_eq!(active_editor(&state).unwrap().document.encoding(), Encoding::Utf8);
    assert_eq!(state.toasts.last().unwrap().kind, ToastKind::Error);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "\u{41f}\u{440}\n");
}

#[test]
fn unsaved_edits_survive_reopen_and_undo_keeps_the_encoding() {
    let dir = Dir::new("unsaved", "");
    let path = dir.file("a.txt", "abc");
    let mut state = opened(&path);
    find_editor_mut(&mut state, &path).unwrap().insert_text("x");
    update_encoding(&mut state, EncodingMsg::Reopen(Encoding::Utf16Le));
    assert_eq!(text(&state), "xabc");

    update_encoding(&mut state, EncodingMsg::SaveWith(Encoding::Utf16Le));
    find_editor_mut(&mut state, &path).unwrap().undo();
    let editor = active_editor(&state).unwrap();
    assert_eq!(editor.document.encoding(), Encoding::Utf16Le);
    assert!(editor.document.is_dirty());
}
