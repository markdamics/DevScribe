//! Runs a task's command and reports its output as it comes.
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use crate::tasks::{self, LineKind, Location, Task};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    pub text: String,
    pub kind: LineKind,
    pub location: Option<Location>,
    /// A server on this computer that it mentions.
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskEvent {
    Output(Vec<OutputLine>),
    /// The exit code; `None` if it was stopped by a signal.
    Finished(Option<i32>),
    /// The command couldn't be started.
    Failed(String),
}

/// Stops a running task, along with everything it started.
#[derive(Debug, Clone, Default)]
pub struct Stopper(Arc<Mutex<StopState>>);

#[derive(Debug, Default)]
struct StopState {
    pid: Option<u32>,
    requested: bool,
}

impl Stopper {
    /// Asks politely the first time, insists after that.
    pub fn stop(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let insist = std::mem::replace(&mut state.requested, true);
        if let Some(pid) = state.pid {
            kill_group(pid, insist);
        }
    }

    /// For when DevScribe itself is closing.
    pub fn kill(&self) {
        self.stop();
        self.stop();
    }

    fn set_pid(&self, pid: Option<u32>) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.pid = pid;
        // Stopped before it had even started.
        if let Some(pid) = pid
            && state.requested
        {
            kill_group(pid, false);
        }
    }
}

#[cfg(unix)]
fn kill_group(pid: u32, insist: bool) {
    let signal = if insist { rustix::process::Signal::KILL } else { rustix::process::Signal::TERM };
    if let Some(pid) = i32::try_from(pid).ok().and_then(rustix::process::Pid::from_raw) {
        let _ = rustix::process::kill_process_group(pid, signal);
    }
}

#[cfg(not(unix))]
fn kill_group(pid: u32, _insist: bool) {
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).output();
}

fn shell(command: &str) -> Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut shell = Command::new("sh");
        // A group of its own, so stopping reaches what the shell started.
        shell.args(["-c", command]).process_group(0);
        shell
    }
    #[cfg(not(unix))]
    {
        let mut shell = Command::new("cmd");
        shell.args(["/C", command]);
        shell
    }
}

/// How long output is collected before it's handed over, so a chatty build
/// doesn't cost one UI update per line.
const BATCH_TIME: Duration = Duration::from_millis(60);
const BATCH_LINES: usize = 500;

/// Runs `task` to the end on the calling thread. `emit` gets the output in
/// order, then one `Finished` or `Failed`; it may block to slow things down.
pub fn run(task: &Task, root: &Path, stopper: &Stopper, mut emit: impl FnMut(TaskEvent)) {
    let mut command = shell(&task.command);
    command.current_dir(&task.dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => return emit(TaskEvent::Failed(err.to_string())),
    };
    stopper.set_pid(Some(child.id()));

    // Bounded, so a runaway command waits for the UI instead of filling up
    // memory.
    let (lines, incoming) = mpsc::sync_channel::<OutputLine>(BATCH_LINES * 2);
    let sources: Vec<Box<dyn Read + Send>> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    std::thread::scope(|scope| {
        for source in sources {
            let lines = lines.clone();
            scope.spawn(move || read_lines(source, task, root, &lines));
        }
        drop(lines);
        while let Ok(first) = incoming.recv() {
            let mut batch = vec![first];
            let deadline = std::time::Instant::now() + BATCH_TIME;
            while batch.len() < BATCH_LINES
                && let Ok(line) = incoming.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                batch.push(line);
            }
            emit(TaskEvent::Output(batch));
        }
    });
    let status = child.wait();
    stopper.set_pid(None);
    match status {
        Ok(status) => emit(TaskEvent::Finished(status.code())),
        Err(err) => emit(TaskEvent::Failed(err.to_string())),
    }
}

/// Longer lines are cut into pieces of this size.
const MAX_LINE_BYTES: u64 = 16 * 1024;

fn read_lines(source: Box<dyn Read + Send>, task: &Task, root: &Path, out: &mpsc::SyncSender<OutputLine>) {
    let mut reader = BufReader::new(source);
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match reader.by_ref().take(MAX_LINE_BYTES).read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = tasks::clean_line(&String::from_utf8_lossy(&raw));
        let line = OutputLine { kind: tasks::classify(&text), location: tasks::find_location(&text, &task.dir, root), url: tasks::local_url(&text), text };
        if out.send(line).is_err() {
            return;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn events(command: &str, stopper: &Stopper) -> Vec<TaskEvent> {
        let dir = std::env::temp_dir();
        let mut events = Vec::new();
        run(&Task::new(command, &dir), &dir, stopper, |event| events.push(event));
        events
    }

    #[test]
    fn reports_output_and_the_exit_code() {
        let events = events("echo out; echo 'error: bad' >&2; printf last; exit 3", &Stopper::default());
        let lines: Vec<(String, LineKind)> = events
            .iter()
            .filter_map(|e| if let TaskEvent::Output(lines) = e { Some(lines) } else { None })
            .flatten()
            .map(|l| (l.text.clone(), l.kind))
            .collect();
        assert_eq!(lines.len(), 3);
        assert!(lines.contains(&("error: bad".into(), LineKind::Error)) && lines.contains(&("last".into(), LineKind::Plain)));
        assert_eq!(events.last(), Some(&TaskEvent::Finished(Some(3))));
    }

    #[test]
    fn stopping_ends_the_whole_process_tree() {
        let stopper = Stopper::default();
        let dir = std::env::temp_dir();
        let mut last = None;
        // The background `sleep` holds the output pipe open: if it survived,
        // this would only return after a minute.
        let started = std::time::Instant::now();
        run(&Task::new("sleep 60 & echo ready; sleep 60", &dir), &dir, &stopper, |event| {
            if matches!(event, TaskEvent::Output(_)) {
                stopper.stop();
            }
            last = Some(event);
        });
        assert_eq!(last, Some(TaskEvent::Finished(None)));
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
