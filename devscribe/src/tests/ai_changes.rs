use super::*;

struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-ai-changes-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// A state with a live (fake) chat session, so prompts reach `rx`.
fn session(f: &Folder) -> (State, mpsc::Receiver<ClaudeCommand>) {
    let mut state = State::default();
    state.root = f.0.clone();
    state.chat_provider = ChatProvider::Claude;
    let (tx, rx) = mpsc::channel(8);
    state.chat.sender = Some(tx);
    (state, rx)
}

/// One agent turn: the prompt, a snapshot per file, the edit itself, the
/// turn's end.
fn agent_turn(state: &mut State, prompt: &str, edits: &[(&Path, Option<&str>)]) {
    send_chat_text(state, prompt.to_string());
    for (path, new) in edits {
        let before = std::fs::read(path).ok();
        let _ = update(state, Message::Chat(ClaudeEvent::FileSnapshot { path: path.to_path_buf(), before }));
        match new {
            Some(text) => std::fs::write(path, text).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    }
    let _ = update(state, Message::Chat(ClaudeEvent::TurnResult { cost_usd: 0.0, input_tokens: 0, output_tokens: 0 }));
}

fn sent_prompts(rx: &mut mpsc::Receiver<ClaudeCommand>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(command) = rx.try_recv() {
        if let ClaudeCommand::SendPrompt(text) = command {
            out.push(text);
        }
    }
    out
}

#[test]
fn undo_restores_edited_files_and_removes_created_ones() {
    let f = Folder::new("undo");
    let a = f.write("a.rs", "fn a() {}\n");
    let created = f.0.join("new.rs");
    let (mut state, mut rx) = session(&f);

    agent_turn(&mut state, "rename things", &[(&a, Some("fn b() {}\n")), (&created, Some("fn new() {}\n"))]);
    let id = state.ai_changes.last_undoable().expect("the turn is undoable").id;
    assert_eq!(state.ai_changes.last_undoable().unwrap().files.len(), 2);

    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::UndoTurn { id, force: false }));
    assert_eq!(read(&a), "fn a() {}\n");
    assert!(!created.exists());
    assert!(state.ai_changes.last_undoable().is_none());
    // Nothing left to review either: everything is back to the baseline.
    assert!(state.ai_changes.review.is_empty());

    // The next prompt tells the agent its edits are gone.
    sent_prompts(&mut rx);
    send_chat_text(&mut state, "try again".into());
    let prompts = sent_prompts(&mut rx);
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("undid the file changes"), "{}", prompts[0]);
    assert!(prompts[0].contains("a.rs") && prompts[0].ends_with("try again"), "{}", prompts[0]);
    // The transcript shows only what the user typed.
    assert!(matches!(state.chat.messages.last(), Some(ChatMessage::Operator(t)) if t == "try again"));
}

#[test]
fn undo_asks_first_when_a_file_changed_since_the_turn() {
    let f = Folder::new("confirm");
    let a = f.write("a.rs", "one\n");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "edit", &[(&a, Some("two\n"))]);
    std::fs::write(&a, "three\n").unwrap();

    let id = state.ai_changes.last_undoable().unwrap().id;
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::UndoTurn { id, force: false }));
    assert_eq!(read(&a), "three\n", "nothing is overwritten without asking");
    let confirm = state.ai_changes.confirm_undo.as_ref().expect("asks first");
    assert_eq!(confirm.changed, vec![a.clone()]);

    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::UndoTurn { id, force: true }));
    assert_eq!(read(&a), "one\n");
    assert!(state.ai_changes.confirm_undo.is_none());
}

#[test]
fn undoing_an_earlier_turn_also_undoes_the_later_ones() {
    let f = Folder::new("earlier");
    let a = f.write("a.rs", "v0\n");
    let b = f.write("b.rs", "b0\n");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "first", &[(&a, Some("v1\n"))]);
    agent_turn(&mut state, "second", &[(&a, Some("v2\n")), (&b, Some("b1\n"))]);
    let first = state.ai_changes.checkpoints.iter().find(|c| c.prompt == "first").unwrap().id;

    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::UndoTurn { id: first, force: false }));
    assert_eq!(read(&a), "v0\n");
    assert_eq!(read(&b), "b0\n");
    assert!(state.ai_changes.checkpoints.iter().all(|c| c.undone));
}

#[test]
fn undo_is_refused_while_a_turn_is_running() {
    let f = Folder::new("running");
    let a = f.write("a.rs", "x\n");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "edit", &[(&a, Some("y\n"))]);
    let id = state.ai_changes.last_undoable().unwrap().id;
    state.chat.turn_active = true;
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::UndoTurn { id, force: true }));
    assert_eq!(read(&a), "y\n");
}

#[test]
fn turns_without_edits_are_not_kept() {
    let f = Folder::new("empty");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "just a question", &[]);
    agent_turn(&mut state, "another", &[]);
    assert!(state.ai_changes.checkpoints.len() <= 1);
    assert!(state.ai_changes.last_undoable().is_none());
}

#[test]
fn copilot_prompts_make_no_checkpoints() {
    let f = Folder::new("copilot");
    let (mut state, _rx) = session(&f);
    state.chat_provider = ChatProvider::Copilot;
    send_chat_text(&mut state, "hello".into());
    assert!(state.ai_changes.checkpoints.is_empty());
}

#[test]
fn review_accepts_and_rejects_single_hunks() {
    let f = Folder::new("review");
    let a = f.write("a.rs", "one\ntwo\nthree\nfour\nfive\n");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "edit", &[(&a, Some("ONE\ntwo\nthree\nfour\nFIVE\n"))]);
    let file = state.ai_changes.review.get(&a).expect("in review");
    assert_eq!(file.hunks.len(), 2);
    assert_eq!((file.added, file.removed), (2, 2));
    let (removed, added) = review_hunk_lines(file, &file.hunks[0]);
    assert_eq!((removed, added), (vec!["one"], vec!["ONE"]));

    // Reject the second hunk: the file gets "five" back.
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::RejectHunk(a.clone(), 1)));
    assert_eq!(read(&a), "ONE\ntwo\nthree\nfour\nfive\n");
    assert_eq!(state.ai_changes.review[&a].hunks.len(), 1);

    // Accept the first: nothing changes on disk, and the file is done.
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::AcceptHunk(a.clone(), 0)));
    assert_eq!(read(&a), "ONE\ntwo\nthree\nfour\nfive\n");
    assert!(state.ai_changes.review.is_empty());
}

#[test]
fn review_spans_turns_and_keeps_the_first_baseline() {
    let f = Folder::new("baseline");
    let a = f.write("a.rs", "a\n");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "first", &[(&a, Some("b\n"))]);
    agent_turn(&mut state, "second", &[(&a, Some("c\n"))]);
    let file = &state.ai_changes.review[&a];
    assert_eq!(file.baseline.as_deref(), Some("a\n"));
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::RejectFile(a.clone())));
    assert_eq!(read(&a), "a\n");
    assert!(state.ai_changes.review.is_empty());
}

#[test]
fn rejecting_a_created_file_removes_it() {
    let f = Folder::new("created");
    let created = f.0.join("new.txt");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "create", &[(&created, Some("hello\n"))]);
    assert!(state.ai_changes.review[&created].baseline.is_none());
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::RejectHunk(created.clone(), 0)));
    assert!(!created.exists());
    assert!(state.ai_changes.review.is_empty());
}

#[test]
fn reject_refuses_stale_hunks() {
    let f = Folder::new("stale");
    let a = f.write("a.rs", "x\ny\n");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "edit", &[(&a, Some("x\nY\n"))]);
    // Changed behind the review's back.
    std::fs::write(&a, "z\nx\nY\n").unwrap();
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::RejectHunk(a.clone(), 0)));
    assert_eq!(read(&a), "z\nx\nY\n", "the stale hunk isn't applied");
    // But the review now knows the new content.
    assert_eq!(state.ai_changes.review[&a].current.as_deref(), Some("z\nx\nY\n"));
}

#[test]
fn accept_all_and_reject_all() {
    let f = Folder::new("all");
    let a = f.write("a.rs", "a\n");
    let b = f.write("b.rs", "b\n");
    let (mut state, _rx) = session(&f);
    agent_turn(&mut state, "edit", &[(&a, Some("A\n")), (&b, Some("B\n"))]);
    assert_eq!(state.ai_changes.review_totals(), (2, 2, 2));
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::RejectAll));
    assert_eq!((read(&a), read(&b)), ("a\n".into(), "b\n".into()));
    assert!(state.ai_changes.review.is_empty());

    agent_turn(&mut state, "again", &[(&a, Some("A\n"))]);
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::AcceptAll));
    assert!(state.ai_changes.review.is_empty());
    assert_eq!(read(&a), "A\n");
}

#[test]
fn undo_reloads_an_open_clean_buffer() {
    let f = Folder::new("reload");
    let a = f.write("a.rs", "old\n");
    let (mut state, _rx) = session(&f);
    open_or_focus_file(&mut state, a.clone());
    agent_turn(&mut state, "edit", &[(&a, Some("new\n"))]);
    let id = state.ai_changes.last_undoable().unwrap().id;
    let _ = update(&mut state, Message::AiChanges(AiChangesMsg::UndoTurn { id, force: false }));
    assert_eq!(find_editor(&state, &a).unwrap().document.text().to_string(), "old\n");
}
