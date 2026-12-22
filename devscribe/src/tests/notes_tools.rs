use super::*;

struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-notes-tools-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn notes_state(f: &Folder, files: Vec<PathBuf>) -> State {
    let mut state = State::default();
    enter_markdown_mode(&mut state, files);
    state.notes_folder = Some(f.0.clone());
    state.notes_entries = scan_notes_folder(&f.0);
    state
}

#[test]
fn task_offsets_point_at_each_marker_in_order() {
    let src = "- [ ] one\n- [x] two\n  - [X] nested\n\n1. [ ] numbered\n\n`- [ ] not a task`\n";
    let offsets = markdown_task_offsets(src);
    let marks: Vec<&str> = offsets.iter().map(|&o| &src[o..o + 3]).collect();
    assert_eq!(marks, ["[ ]", "[x]", "[X]", "[ ]"]);
}

#[test]
fn clicking_a_preview_checkbox_toggles_the_source() {
    let f = Folder::new("tasks");
    let note = f.write("todo.md", "- [ ] first\n- [x] second\n");
    let mut state = notes_state(&f, vec![note.clone()]);
    let _ = update(&mut state, Message::MdToggleTask { pane: Pane::Primary, index: 0 });
    let _ = update(&mut state, Message::MdToggleTask { pane: Pane::Primary, index: 1 });
    let editor = find_editor(&state, &note).unwrap();
    assert_eq!(editor.document.text().to_string(), "- [x] first\n- [ ] second\n");
    // The preview's model already reflects it.
    assert_eq!(editor.markdown_tasks.len(), 2);
    // And it's one undoable edit per click.
    let _ = update(&mut state, Message::EditorUndo { pane: Pane::Primary });
    assert_eq!(find_editor(&state, &note).unwrap().document.text().to_string(), "- [x] first\n- [x] second\n");
    // Out of range: nothing happens.
    let _ = update(&mut state, Message::MdToggleTask { pane: Pane::Primary, index: 9 });
    crate::session::forget(&state.root);
}

#[test]
fn templates_fill_their_placeholders() {
    let at: jiff::Zoned = "2026-12-21T09:05:00[Europe/Budapest]".parse().unwrap();
    let (out, cursor) = expand_template("# {{title}}\n{{date}} {{ time }} {{weekday}} {{date:%d/%m}} {{unknown}}\n{{cursor}}end", "Plan", &at);
    assert_eq!(out, "# Plan\n2026-12-21 09:05 Monday 21/12 {{unknown}}\nend");
    assert_eq!(cursor, Some(out.find("end").unwrap()));
    assert_eq!(expand_template("no braces {{", "x", &at), ("no braces {{".to_string(), None));
}

#[test]
fn daily_note_is_created_once_from_the_daily_template() {
    let f = Folder::new("daily");
    f.write("Templates/Daily.md", "# Day {{title}}\n\n{{cursor}}\n");
    let mut state = notes_state(&f, Vec::new());
    let _ = update(&mut state, Message::NotesDaily);
    let today = jiff::Zoned::now().strftime("%Y-%m-%d").to_string();
    let path = f.0.join(DAILY_FOLDER).join(format!("{today}.md"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("# Day {today}\n\n\n"));
    assert_eq!(active_file_path(&state), Some(path.clone()));
    assert_eq!(find_editor(&state, &path).unwrap().cursor.line, 2, "the caret lands on {{cursor}}");

    // Opening it again doesn't overwrite what's been written.
    std::fs::write(&path, "kept\n").unwrap();
    let _ = update(&mut state, Message::NotesDaily);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept\n");
    crate::session::forget(&state.root);
}

#[test]
fn daily_note_without_a_folder_asks_for_one() {
    let mut state = State::default();
    enter_markdown_mode(&mut state, Vec::new());
    state.notes_folder = None;
    let _ = update(&mut state, Message::NotesDaily);
    assert!(state.toasts.iter().any(|t| t.message.contains("notes folder")));
    crate::session::forget(&state.root);
}

#[test]
fn new_note_from_template_lands_in_the_notes_folder() {
    let f = Folder::new("template");
    let template = f.write("Templates/Meeting.md", "# {{title}}\n");
    let mut state = notes_state(&f, Vec::new());
    assert_eq!(list_templates(&state), vec![template.clone()]);
    let _ = update(&mut state, Message::NotesNewFromTemplate(template));
    let created = f.0.join("Untitled.md");
    assert_eq!(std::fs::read_to_string(&created).unwrap(), "# Untitled\n");
    assert_eq!(active_file_path(&state), Some(created));
    crate::session::forget(&state.root);
}

#[test]
fn uri_lists_decode_to_paths() {
    let list = "# copied\nfile:///home/me/My%20Pic.png\r\nfile://localhost/tmp/a.txt\nhttps://example.com/x\n";
    assert_eq!(parse_uri_list(list), vec![PathBuf::from("/home/me/My Pic.png"), PathBuf::from("/tmp/a.txt")]);
}

#[test]
fn attachments_link_images_and_files() {
    assert_eq!(attachment_markdown("assets/shot.png", "shot.png"), "![shot](assets/shot.png)");
    assert_eq!(attachment_markdown("assets/my shot.png", "my shot.png"), "![my shot](<assets/my shot.png>)");
    assert_eq!(attachment_markdown("assets/report.pdf", "report.pdf"), "[report.pdf](assets/report.pdf)");
}

#[test]
fn pasted_image_is_saved_into_assets_and_embedded() {
    let f = Folder::new("paste");
    let note = f.write("My Note.md", "Intro");
    let mut state = notes_state(&f, vec![note.clone()]);
    if let Some(editor) = find_editor_mut(&mut state, &note) {
        editor.cursor = CursorPos { line: 0, col: 5 };
    }
    let png = vec![0x89, b'P', b'N', b'G'];
    let _ = update(
        &mut state,
        Message::MdPasteAttachment { pane: Pane::Primary, attachment: Some(ClipboardAttachment::Image(png.clone(), "png")) },
    );
    let assets: Vec<PathBuf> = std::fs::read_dir(f.0.join(ASSETS_FOLDER)).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(assets.len(), 1);
    assert_eq!(std::fs::read(&assets[0]).unwrap(), png);
    let name = assets[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("My-Note-") && name.ends_with(".png"), "{name}");
    let text = find_editor(&state, &note).unwrap().document.text().to_string();
    assert_eq!(text, format!("Intro\n![{}](assets/{name})\n", name.trim_end_matches(".png")));
    crate::session::forget(&state.root);
}

#[test]
fn dropped_files_attach_or_open() {
    let f = Folder::new("drop");
    let note = f.write("note.md", "");
    let other_note = f.write("other.md", "# Other\n");
    let outside = Folder::new("drop-outside");
    let pdf = outside.write("report.pdf", "%PDF");
    let mut state = notes_state(&f, vec![note.clone()]);

    let _ = update(&mut state, Message::FileDropped(pdf));
    assert!(f.0.join("assets/report.pdf").is_file());
    assert_eq!(find_editor(&state, &note).unwrap().document.text().to_string(), "[report.pdf](assets/report.pdf)\n");

    let _ = update(&mut state, Message::FileDropped(other_note.clone()));
    assert_eq!(active_file_path(&state), Some(other_note));
    crate::session::forget(&state.root);
}

#[test]
fn untitled_notes_cant_take_attachments_yet() {
    let mut state = State::default();
    enter_markdown_mode(&mut state, Vec::new());
    let _ = update(
        &mut state,
        Message::MdPasteAttachment { pane: Pane::Primary, attachment: Some(ClipboardAttachment::Image(vec![1], "png")) },
    );
    assert!(state.toasts.iter().any(|t| t.message.contains("Save the note first")));
    crate::session::forget(&state.root);
}

#[test]
fn html_export_embeds_images_and_resolves_wikilinks() {
    let f = Folder::new("export");
    f.write("assets/dot.png", "PNGDATA");
    let other = f.write("Other Note.md", "");
    let source = "---\ntitle: x\n---\n# Title\n\nSee [[Other Note]] and [[Gone]] #tag\n\n![dot](assets/dot.png)\n\n- [x] done\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
    let html = export_html(source, "Title & co", Some(&f.0), Some(&f.0), &[other]);
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<title>Title &amp; co</title>"));
    assert!(html.contains("<a href=\"Other%20Note.md\">Other Note</a>"), "{html}");
    assert!(html.contains(" Gone "), "an unresolved wikilink is plain text: {html}");
    assert!(html.contains("<span class=\"tag\">#tag</span>"));
    assert!(html.contains("src=\"data:image/png;base64,UE5HREFUQQ==\""), "{html}");
    assert!(html.contains("<table>") && html.contains("checkbox"));
    assert!(!html.contains("title: x"), "front matter isn't exported");
}

#[test]
fn html_export_draws_mermaid_diagrams() {
    let source = "```mermaid\nflowchart LR\n  A --> B\n```\n\n```mermaid\nflowchart LR\n  A -->\n```\n";
    let html = export_html(source, "Diagrams", None, None, &[]);
    assert_eq!(html.matches("src=\"data:image/svg+xml;base64,").count(), 1, "{html}");
    assert!(html.contains("language-mermaid"), "a diagram that doesn't parse stays a code block: {html}");
}

#[test]
fn rename_validates_the_new_name() {
    let f = Folder::new("rename-check");
    let a = f.write("a.md", "");
    f.write("b.md", "");
    let mut state = notes_state(&f, vec![a.clone()]);
    for bad in ["", "x/y", "b"] {
        let _ = update(&mut state, Message::NotesBeginRename(Some(a.clone())));
        let _ = update(&mut state, Message::NotesRenameChanged(bad.into()));
        let _ = update(&mut state, Message::NotesCommitRename);
        assert!(a.is_file(), "{bad:?} must not rename");
    }
    // Escape cancels.
    let _ = update(&mut state, Message::NotesBeginRename(Some(a.clone())));
    let _ = update(&mut state, Message::EscapePressed);
    assert!(state.notes_rename.is_none());
    crate::session::forget(&state.root);
}

#[test]
fn focus_mode_toggles_and_escape_leaves_it() {
    let f = Folder::new("focus");
    let note = f.write("n.md", "x\n");
    let mut state = notes_state(&f, vec![note]);
    let _ = update(&mut state, Message::NotesToggleFocus);
    assert!(state.notes_focus);
    let _ = update(&mut state, Message::EscapePressed);
    assert!(!state.notes_focus);
    crate::session::forget(&state.root);

    // The code editor has no focus mode.
    let mut code = State::default();
    let _ = update(&mut code, Message::NotesToggleFocus);
    assert!(!code.notes_focus);
}

#[test]
fn ai_stays_off_until_turned_on_and_rewrite_needs_a_selection() {
    let f = Folder::new("ai");
    let note = f.write("n.md", "Some text here.\n");
    let mut state = notes_state(&f, vec![note.clone()]);
    state.notes_ai_enabled = false;
    let _ = update(&mut state, Message::NotesAiStart(NotesAiAction::Ask));
    assert!(state.notes_ai.action.is_none(), "off by default: nothing opens");

    state.notes_ai_enabled = true;
    let _ = update(&mut state, Message::NotesAiStart(NotesAiAction::Rewrite));
    assert!(state.notes_ai.action.is_none());
    assert!(state.toasts.iter().any(|t| t.message.contains("Select the text")));

    let _ = update(&mut state, Message::NotesAiStart(NotesAiAction::Ask));
    assert_eq!(state.notes_ai.action, Some(NotesAiAction::Ask));
    assert!(!state.notes_ai.busy, "Ask waits for a question");

    // An answer for an abandoned request is dropped; the current one lands
    // and can be inserted.
    let generation = state.notes_ai.generation;
    let _ = update(&mut state, Message::NotesAiResult(generation + 5, Ok("stale".into())));
    assert!(state.notes_ai.output.is_none());
    let _ = update(&mut state, Message::NotesAiResult(generation, Ok("Answer".into())));
    let _ = update(&mut state, Message::NotesAiApply);
    assert!(find_editor(&state, &note).unwrap().document.text().to_string().starts_with("Answer\n"));
    assert!(state.notes_ai.action.is_none(), "applying closes the panel");
    crate::session::forget(&state.root);
}
