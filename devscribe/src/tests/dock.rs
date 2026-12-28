use super::*;
use devscribe_core::tasks::LineKind;

fn running(command: &str) -> State {
    let mut state = State { root: std::env::temp_dir(), ..State::default() };
    let _ = update(&mut state, Message::Task(TaskMsg::Run(Task::new(command, &std::env::temp_dir()))));
    state
}

fn lines(n: usize) -> TaskEvent {
    let line = |i: usize| OutputLine { text: i.to_string(), kind: LineKind::Plain, location: None, url: None };
    TaskEvent::Output((0..n).map(line).collect())
}

fn event(state: &mut State, event: TaskEvent) {
    let id = state.tasks.run.as_ref().unwrap().id;
    let _ = update(state, Message::Task(TaskMsg::Event(id, event)));
}

#[test]
fn output_is_collected_and_the_oldest_lines_go_first() {
    let mut state = running("true");
    assert_eq!(state.dock, Some(DockTab::Tasks));
    event(&mut state, lines(MAX_OUTPUT_LINES));
    event(&mut state, lines(3));
    let run = state.tasks.run.as_ref().unwrap();
    assert_eq!((run.lines.len(), run.dropped), (MAX_OUTPUT_LINES, 3));
    assert_eq!(run.lines[0].text, "3");

    event(&mut state, TaskEvent::Finished(Some(0)));
    assert!(matches!(state.tasks.run.as_ref().unwrap().status, TaskStatus::Finished(Some(0), _)));
    assert!(state.toasts.is_empty(), "the panel already shows it");
}

#[test]
fn a_task_ending_behind_a_closed_panel_says_so() {
    let mut state = running("true");
    let _ = update(&mut state, Message::Dock(DockMsg::Close));
    event(&mut state, TaskEvent::Finished(Some(1)));
    assert_eq!(state.toasts.last().unwrap().kind, ToastKind::Error);
}

#[test]
fn a_second_task_asks_before_replacing_a_running_one() {
    let mut state = running("first");
    let second = Task::new("second", &std::env::temp_dir());
    let _ = update(&mut state, Message::Task(TaskMsg::Run(second.clone())));
    assert_eq!(state.tasks.run.as_ref().unwrap().task.command, "first");
    assert!(state.toasts.last().unwrap().action.is_some());

    let first_id = state.tasks.run.as_ref().unwrap().id;
    let _ = update(&mut state, Message::Task(TaskMsg::StopAndRun(second)));
    let _ = update(&mut state, Message::Task(TaskMsg::Event(first_id, lines(2))));
    let run = state.tasks.run.as_ref().unwrap();
    assert_eq!(run.task.command, "second");
    assert!(run.lines.is_empty(), "the old task's output isn't the new one's");
}

#[test]
fn an_error_line_opens_its_file() {
    let path = std::env::temp_dir().join(format!("devscribe-task-open-{}.txt", std::process::id()));
    std::fs::write(&path, "one\ntwo\n").unwrap();
    let mut state = State::default();
    let _ = update(&mut state, Message::Task(TaskMsg::Open(Location { path: path.clone(), line: 1, col: 2 })));
    assert_eq!(find_editor(&state, &path).unwrap().cursor, CursorPos { line: 1, col: 2 });
    // The file may have got shorter since.
    let _ = update(&mut state, Message::Task(TaskMsg::Open(Location { path: path.clone(), line: 90, col: 2 })));
    assert_eq!(find_editor(&state, &path).unwrap().cursor, CursorPos { line: 2, col: 0 });
    let _ = std::fs::remove_file(path);
}

#[test]
fn the_run_button_runs_its_test() {
    let dir = std::env::temp_dir().join(format!("devscribe-run-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    let path = dir.join("lib.rs");
    std::fs::write(&path, "#[test]\nfn adds_up() {}\n").unwrap();
    let mut state = State { root: dir.clone(), ..State::default() };
    open_or_focus_file(&mut state, path);

    let _ = update(&mut state, Message::RunTest { line: 1, pane: Pane::Primary });
    assert_eq!(state.tasks.run.as_ref().unwrap().task.command, "cargo test adds_up");
    stop_tasks(&mut state);
    let _ = std::fs::remove_dir_all(dir);
}
