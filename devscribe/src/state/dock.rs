//! The bottom dock and the task panel in it.

use super::*;
use devscribe_core::task_runner::{self, OutputLine, Stopper, TaskEvent};
use devscribe_core::tasks::{self, Location, Task};
use devscribe_core::test_targets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockTab {
    Tasks,
}

#[derive(Debug, Clone)]
pub enum DockMsg {
    /// Shows a tab, or closes the dock if it's already the one showing.
    Toggle(DockTab),
    Close,
    ResizeStarted,
    ResizeDragged(f32),
    ResizeEnded,
}

/// How much output is kept. Older lines go first.
pub const MAX_OUTPUT_LINES: usize = 5_000;

#[derive(Default)]
pub struct TaskPanel {
    /// The project's usual commands.
    pub detected: Vec<Task>,
    /// The command typed into the box.
    pub input: String,
    pub run: Option<TaskRun>,
    /// Whether the output view sticks to its end as lines arrive.
    pub scrolled_back: bool,
    pub scroll_offset: f32,
    next_id: u64,
}

pub struct TaskRun {
    id: u64,
    pub task: Task,
    pub lines: std::collections::VecDeque<OutputLine>,
    /// How many lines no longer fit in `MAX_OUTPUT_LINES`.
    pub dropped: usize,
    pub status: TaskStatus,
    pub stopping: bool,
    /// Where the server it started can be reached, once it said so.
    pub url: Option<String>,
    started: Instant,
    stopper: Stopper,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TaskStatus {
    Running,
    /// How it ended (`None`: stopped by a signal), and how long it took.
    Finished(Option<i32>, Duration),
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum TaskMsg {
    Input(String),
    RunInput,
    Run(Task),
    /// Runs the last task again.
    Rerun,
    /// Run, even though another one is still going.
    StopAndRun(Task),
    Stop,
    Event(u64, TaskEvent),
    Scrolled { offset: f32, at_end: bool },
    Open(Location),
    OpenUrl(String),
    CopyOutput,
    /// Runs the test the cursor is in.
    RunTestAtCursor,
}

/// The dock's height while it's open, for what's laid out above it.
pub fn dock_space(state: &State) -> f32 {
    if state.dock.is_some() { state.dock_height } else { 0.0 }
}

pub fn update_dock(state: &mut State, message: DockMsg) -> iced::Task<Message> {
    match message {
        DockMsg::Toggle(tab) if state.dock == Some(tab) => state.dock = None,
        DockMsg::Toggle(DockTab::Tasks) => show_tasks(state),
        DockMsg::Close => state.dock = None,
        DockMsg::ResizeStarted => state.dock_resizing = true,
        DockMsg::ResizeDragged(y) => {
            if state.dock_resizing {
                let bottom = state.window_height - state.density.status_bar_h();
                state.dock_height = (bottom - y).clamp(DOCK_PANEL_MIN_HEIGHT, DOCK_PANEL_MAX_HEIGHT);
            }
        }
        DockMsg::ResizeEnded => {
            state.dock_resizing = false;
            persist_settings(state);
        }
    }
    iced::Task::none()
}

fn show_tasks(state: &mut State) {
    state.tasks.detected = tasks::detect(&state.root);
    state.dock = Some(DockTab::Tasks);
}

/// Ends whatever is running: the project or the app is closing.
pub fn stop_tasks(state: &mut State) {
    if let Some(run) = &state.tasks.run
        && run.status == TaskStatus::Running
    {
        run.stopper.kill();
    }
}

pub fn task_output_id() -> iced::widget::Id {
    iced::widget::Id::new("task-output")
}

pub fn update_tasks(state: &mut State, message: TaskMsg) -> iced::Task<Message> {
    match message {
        TaskMsg::Input(input) => state.tasks.input = input,
        TaskMsg::RunInput => {
            let command = state.tasks.input.trim().to_string();
            if !command.is_empty() {
                persist_session(state);
                return run_task(state, Task::new(command, &state.root.clone()));
            }
        }
        TaskMsg::Run(task) => return run_task(state, task),
        TaskMsg::Rerun => match &state.tasks.run {
            Some(run) => {
                let task = run.task.clone();
                return run_task(state, task);
            }
            None => show_tasks(state),
        },
        TaskMsg::StopAndRun(task) => {
            stop_tasks(state);
            return start_task(state, task);
        }
        TaskMsg::Stop => {
            if let Some(run) = &mut state.tasks.run {
                run.stopping = true;
                run.stopper.stop();
            }
        }
        TaskMsg::Event(id, event) => return task_event(state, id, event),
        TaskMsg::Scrolled { offset, at_end } => {
            state.tasks.scroll_offset = offset;
            state.tasks.scrolled_back = !at_end;
        }
        TaskMsg::Open(Location { path, line, col }) => {
            return jump_to_location(state, path, CursorPos { line, col });
        }
        TaskMsg::OpenUrl(url) => return sidebar::open_externally(state, PathBuf::from(url), "Couldn't open the browser"),
        TaskMsg::CopyOutput => {
            if let Some(run) = &state.tasks.run {
                let text: String = run.lines.iter().flat_map(|l| [l.text.as_str(), "\n"]).collect();
                push_flash(state, "OUTPUT COPIED");
                return iced::clipboard::write(text);
            }
        }
        TaskMsg::RunTestAtCursor => {
            let pane = leader_pane(state);
            let test = pane_file_path(state, pane).and_then(|path| find_editor(state, &path)?.test_at_cursor());
            match test {
                Some(test) => return run_test(state, pane, test.line),
                None => push_flash(state, "NO TEST AT THE CURSOR"),
            }
        }
    }
    iced::Task::none()
}

/// The run button next to the test on `line`.
pub fn run_test(state: &mut State, pane: Pane, line: usize) -> iced::Task<Message> {
    let task = pane_file_path(state, pane).and_then(|path| {
        let editor = find_editor(state, &path)?;
        let test = editor.line_markers().tests.iter().find(|t| t.line == line).cloned()?;
        // A file from outside the project still has its own build files.
        let root = if path.starts_with(&state.root) { state.root.clone() } else { path.parent()?.to_path_buf() };
        Some(test_targets::command_for(editor.language?, &path, &root, &test))
    });
    match task {
        Some(Ok(task)) => run_task(state, task),
        Some(Err(why)) => {
            push_toast(state, ToastKind::Warning, format!("Can't run this test: {why}"));
            iced::Task::none()
        }
        None => iced::Task::none(),
    }
}

/// Runs `task` in the task panel, unless another is still going: then it
/// asks, since that could be a server the user wants to keep.
fn run_task(state: &mut State, task: Task) -> iced::Task<Message> {
    if let Some(run) = &state.tasks.run
        && run.status == TaskStatus::Running
    {
        let message = format!("\u{201c}{}\u{201d} is still running", run.task.label);
        state.dock = Some(DockTab::Tasks);
        push_toast_with_action(state, ToastKind::Warning, message, "Stop it", Message::Task(TaskMsg::StopAndRun(task)));
        return iced::Task::none();
    }
    start_task(state, task)
}

fn start_task(state: &mut State, task: Task) -> iced::Task<Message> {
    // The command reads the files on disk.
    save_all_dirty_files(state);
    show_tasks(state);
    state.tasks.next_id += 1;
    let id = state.tasks.next_id;
    let stopper = Stopper::default();
    state.tasks.scrolled_back = false;
    state.tasks.scroll_offset = 0.0;
    state.tasks.run = Some(TaskRun {
        id,
        task: task.clone(),
        lines: Default::default(),
        dropped: 0,
        status: TaskStatus::Running,
        stopping: false,
        url: None,
        started: Instant::now(),
        stopper: stopper.clone(),
    });
    let root = state.root.clone();
    iced_runtime::task::blocking(move |mut sender: mpsc::Sender<TaskEvent>| {
        task_runner::run(&task, &root, &stopper, |event| {
            // Waits while the UI catches up, so no output is lost.
            let mut event = event;
            while let Err(error) = sender.try_send(event) {
                if error.is_disconnected() {
                    return;
                }
                event = error.into_inner();
                std::thread::sleep(Duration::from_millis(5));
            }
        });
    })
    .map(move |event| Message::Task(TaskMsg::Event(id, event)))
}

fn task_event(state: &mut State, id: u64, event: TaskEvent) -> iced::Task<Message> {
    let Some(run) = state.tasks.run.as_mut().filter(|run| run.id == id) else {
        return iced::Task::none();
    };
    match event {
        TaskEvent::Output(lines) => {
            if run.url.is_none() {
                run.url = lines.iter().find_map(|line| line.url.clone());
            }
            run.lines.extend(lines);
            let extra = run.lines.len().saturating_sub(MAX_OUTPUT_LINES);
            run.lines.drain(..extra);
            run.dropped += extra;
            if state.tasks.scrolled_back {
                return iced::Task::none();
            }
            return iced::widget::operation::snap_to_end(task_output_id());
        }
        TaskEvent::Finished(code) => run.status = TaskStatus::Finished(code, run.started.elapsed()),
        TaskEvent::Failed(error) => run.status = TaskStatus::Failed(error),
    }
    let (label, ok) = (run.task.label.clone(), matches!(run.status, TaskStatus::Finished(Some(0), _)));
    // With the panel closed there'd be no other sign of it.
    if state.dock != Some(DockTab::Tasks) {
        let (kind, how) = if ok { (ToastKind::Success, "finished") } else { (ToastKind::Error, "failed") };
        let show = Message::Dock(DockMsg::Toggle(DockTab::Tasks));
        push_toast_with_action(state, kind, format!("{label} {how}"), "Show", show);
    }
    iced::Task::none()
}

/// Drives a drag of the dock's top edge — see `sidebar_resize_events`.
pub fn dock_resize_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::Dock(DockMsg::ResizeDragged(position.y))),
        iced::Event::Mouse(mouse::Event::ButtonReleased(_)) => Some(Message::Dock(DockMsg::ResizeEnded)),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../tests/dock.rs"]
mod tests;
