//! What the chat agent changed on disk, and how to take it back (kit #74,
//! #75).
//!
//! Every `Edit`/`Write`/`MultiEdit`/`NotebookEdit` the `claude` agent runs
//! is preceded by a `ClaudeEvent::FileSnapshot` with the file's content
//! from just before (see `claude_agent::generate_settings`'s snapshot
//! hook). Those snapshots feed two things:
//!
//! - **Turn checkpoints** (`TurnCheckpoint`): one per prompt, holding each
//!   touched file's content before the turn and after it. "Undo" puts
//!   every file back the way it was before that turn (and every later one,
//!   since a later turn may have built on it). If a file changed again
//!   since the turn ended, undo asks first instead of throwing that away.
//! - **The review** (`ReviewFile`): per file, a *baseline* — the content
//!   before the first AI edit not yet reviewed — diffed against what's on
//!   disk now. Accepting a hunk moves the baseline forward over it;
//!   rejecting one writes the baseline's lines back into the file. A file
//!   leaves the review once baseline and disk agree.
//!
//! Lives on `State`, not on `ChatThread`: a respawned session (switching
//! permission mode, say) starts a fresh transcript, but the files it
//! changed are still changed and should stay undoable.

use super::*;
use devscribe_core::diff::{self as text_diff, ChangeHunk};

/// How many turns stay undoable. Older ones are dropped with their copies.
pub const MAX_CHECKPOINTS: usize = 30;

#[derive(Debug, Clone)]
pub struct CheckpointFile {
    pub path: PathBuf,
    /// `None`: the turn created the file.
    pub before: Option<Vec<u8>>,
    /// Read when the turn finished; `None` until then. `Some(None)`: the
    /// file was gone by the end of the turn.
    pub after: Option<Option<Vec<u8>>>,
}

#[derive(Debug, Clone)]
pub struct TurnCheckpoint {
    pub id: u64,
    /// The prompt that started the turn, for labels.
    pub prompt: String,
    pub files: Vec<CheckpointFile>,
    pub finished: bool,
    pub undone: bool,
}

#[derive(Debug, Clone)]
pub struct ReviewFile {
    /// `None`: the file didn't exist before the AI touched it.
    pub baseline: Option<String>,
    /// `None`: the file is gone from disk.
    pub current: Option<String>,
    pub hunks: Vec<ChangeHunk>,
    pub added: usize,
    pub removed: usize,
}

/// An undo that would overwrite files changed since the turn ended,
/// waiting for the user to confirm.
#[derive(Debug, Clone)]
pub struct UndoConfirm {
    pub id: u64,
    pub changed: Vec<PathBuf>,
}

#[derive(Debug, Default)]
pub struct AiChanges {
    pub checkpoints: Vec<TurnCheckpoint>,
    next_id: u64,
    pub review: BTreeMap<PathBuf, ReviewFile>,
    /// The chat panel shows the review instead of the transcript.
    pub review_open: bool,
    pub confirm_undo: Option<UndoConfirm>,
    /// Told to the agent with the next prompt after an undo, so it knows
    /// its edits are gone and re-reads the files.
    pub revert_note: Option<String>,
}

impl AiChanges {
    /// The newest turn that can still be undone with changes in it.
    pub fn last_undoable(&self) -> Option<&TurnCheckpoint> {
        self.checkpoints.iter().rev().find(|c| !c.undone && !c.files.is_empty())
    }

    pub fn review_totals(&self) -> (usize, usize, usize) {
        let (mut added, mut removed) = (0, 0);
        for file in self.review.values() {
            added += file.added;
            removed += file.removed;
        }
        (self.review.len(), added, removed)
    }
}

#[derive(Debug, Clone)]
pub enum AiChangesMsg {
    /// Undo a turn and every later one. `force` skips the "changed since"
    /// check (the confirm row's "Undo anyway").
    UndoTurn { id: u64, force: bool },
    CancelUndo,
    ToggleReview,
    /// Shows the review, opening the chat panel first if it's closed.
    OpenReview,
    CloseReview,
    AcceptHunk(PathBuf, usize),
    RejectHunk(PathBuf, usize),
    AcceptFile(PathBuf),
    RejectFile(PathBuf),
    AcceptAll,
    RejectAll,
    /// Opens the file at a (0-based) line.
    Open(PathBuf, usize),
}

pub fn update_ai_changes(state: &mut State, message: AiChangesMsg) -> iced::Task<Message> {
    match message {
        AiChangesMsg::UndoTurn { id, force } => undo_turn(state, id, force),
        AiChangesMsg::CancelUndo => state.ai_changes.confirm_undo = None,
        AiChangesMsg::ToggleReview => {
            state.ai_changes.review_open = !state.ai_changes.review_open;
            if state.ai_changes.review_open {
                refresh_review(state);
            }
        }
        AiChangesMsg::OpenReview => {
            if !chat_is_active(state) {
                open_chat_as_tab(state);
            }
            state.chat_sessions_open = false;
            state.ai_changes.review_open = true;
            refresh_review(state);
        }
        AiChangesMsg::CloseReview => state.ai_changes.review_open = false,
        AiChangesMsg::AcceptHunk(path, index) => accept_hunk(state, &path, index),
        AiChangesMsg::RejectHunk(path, index) => reject_hunk(state, &path, index),
        AiChangesMsg::AcceptFile(path) => {
            state.ai_changes.review.remove(&path);
        }
        AiChangesMsg::RejectFile(path) => reject_file(state, &path),
        AiChangesMsg::AcceptAll => state.ai_changes.review.clear(),
        AiChangesMsg::RejectAll => {
            let paths: Vec<PathBuf> = state.ai_changes.review.keys().cloned().collect();
            for path in paths {
                reject_file(state, &path);
            }
        }
        AiChangesMsg::Open(path, line) => {
            return jump_to_location(state, path, CursorPos { line, col: 0 });
        }
    }
    if state.ai_changes.review.is_empty() {
        state.ai_changes.review_open = false;
    }
    iced::Task::none()
}

/// A new prompt is going to the agent: start its checkpoint. Copilot never
/// edits files, so only Claude sessions get one.
pub fn begin_ai_turn(state: &mut State, prompt: &str) {
    if state.chat_provider != ChatProvider::Claude {
        return;
    }
    let changes = &mut state.ai_changes;
    // A turn that ended without touching anything isn't worth keeping.
    changes.checkpoints.retain(|c| !c.finished || !c.files.is_empty());
    changes.next_id += 1;
    let prompt = prompt.lines().next().unwrap_or_default().chars().take(80).collect();
    changes.checkpoints.push(TurnCheckpoint { id: changes.next_id, prompt, files: Vec::new(), finished: false, undone: false });
    if changes.checkpoints.len() > MAX_CHECKPOINTS {
        let excess = changes.checkpoints.len() - MAX_CHECKPOINTS;
        changes.checkpoints.drain(..excess);
    }
    changes.confirm_undo = None;
}

/// `ClaudeEvent::FileSnapshot`: `path` is about to change.
pub fn record_ai_snapshot(state: &mut State, path: PathBuf, before: Option<Vec<u8>>) {
    let changes = &mut state.ai_changes;
    if changes.checkpoints.last().is_none_or(|c| c.finished || c.undone) {
        // An edit with no prompt of ours in flight (shouldn't happen, but
        // don't lose the copy).
        changes.next_id += 1;
        changes.checkpoints.push(TurnCheckpoint { id: changes.next_id, prompt: "(agent)".into(), files: Vec::new(), finished: false, undone: false });
    }
    let checkpoint = changes.checkpoints.last_mut().expect("pushed above");
    if !changes.review.contains_key(&path) {
        // Binary files can be undone but not reviewed.
        let baseline = match &before {
            None => Some(None),
            Some(bytes) => String::from_utf8(bytes.clone()).ok().map(Some),
        };
        if let Some(baseline) = baseline {
            changes.review.insert(path.clone(), ReviewFile { baseline, current: None, hunks: Vec::new(), added: 0, removed: 0 });
        }
    }
    // The first copy in a turn is the before-state; later edits to the same
    // file in the same turn build on the agent's own work.
    if !checkpoint.files.iter().any(|f| f.path == path) {
        checkpoint.files.push(CheckpointFile { path, before, after: None });
    }
}

/// The turn ended (`ClaudeEvent::TurnResult`, or the session died): note
/// what each file holds now, so a later undo can tell whether anything
/// changed since.
pub fn finish_ai_turn(state: &mut State) {
    let Some(checkpoint) = state.ai_changes.checkpoints.last_mut().filter(|c| !c.finished) else {
        return;
    };
    checkpoint.finished = true;
    for file in &mut checkpoint.files {
        file.after = Some(read_current(&file.path));
    }
    refresh_review(state);
}

fn read_current(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// Re-reads every reviewed file and recomputes its hunks, dropping the
/// ones that no longer differ from their baseline.
pub fn refresh_review(state: &mut State) {
    let mut done = Vec::new();
    for (path, file) in state.ai_changes.review.iter_mut() {
        let current = match std::fs::read(path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => Some(text),
                // Became binary: nothing to show hunks of.
                Err(_) => {
                    done.push(path.clone());
                    continue;
                }
            },
            Err(_) => None,
        };
        if current == file.baseline {
            done.push(path.clone());
            continue;
        }
        let old = file.baseline.as_deref().unwrap_or("");
        let new = current.as_deref().unwrap_or("");
        file.hunks = text_diff::change_hunks(old, new);
        file.added = file.hunks.iter().map(|h| h.new.len()).sum();
        file.removed = file.hunks.iter().map(|h| h.old.len()).sum();
        file.current = current;
        // e.g. an empty file created: no line differs, but it exists now.
        if file.hunks.is_empty() && file.baseline.is_some() && file.current.is_some() {
            done.push(path.clone());
        }
    }
    for path in done {
        state.ai_changes.review.remove(&path);
    }
}

/// Puts `content` on disk at `path` (`None`: the file shouldn't exist) and
/// brings an open tab along. A dirty tab keeps the user's unsaved edits;
/// `reload_editor_from_disk` warns about the conflict instead.
fn write_back(state: &mut State, path: &Path, content: Option<&[u8]>) -> Result<(), String> {
    match content {
        Some(bytes) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(path, bytes).map_err(|e| e.to_string())?;
            reload_editor_from_disk(state, path);
        }
        None => {
            if path.exists() {
                move_to_trash(path)?;
            }
            let key = TabKey::File(path.to_path_buf());
            let clean = find_editor(state, path).is_some_and(|e| !e.document.is_dirty());
            if clean && state.open_tabs.iter().any(|t| t.key() == key) {
                close_tab(state, &key);
            }
        }
    }
    Ok(())
}

fn short_name(state: &State, path: &Path) -> String {
    path.strip_prefix(&state.root).unwrap_or(path).to_string_lossy().into_owned()
}

/// Undo turn `id` and every later one: each file they touched goes back to
/// what it held before the earliest of them touched it.
pub fn undo_turn(state: &mut State, id: u64, force: bool) {
    if state.chat.turn_active {
        push_toast(state, ToastKind::Warning, "Wait for the AI to finish (or stop it) before undoing");
        return;
    }
    let Some(start) = state.ai_changes.checkpoints.iter().position(|c| c.id == id && !c.undone) else {
        return;
    };
    // path -> (content before the earliest turn, content after the latest)
    let mut targets: Vec<(PathBuf, Option<Vec<u8>>, Option<Option<Vec<u8>>>)> = Vec::new();
    for checkpoint in state.ai_changes.checkpoints[start..].iter().filter(|c| !c.undone) {
        for file in &checkpoint.files {
            match targets.iter_mut().find(|(p, _, _)| *p == file.path) {
                Some(entry) => entry.2 = file.after.clone(),
                None => targets.push((file.path.clone(), file.before.clone(), file.after.clone())),
            }
        }
    }
    if !force {
        let changed: Vec<PathBuf> = targets
            .iter()
            .filter(|(path, _, after)| after.as_ref().is_some_and(|after| *after != read_current(path)))
            .map(|(path, _, _)| path.clone())
            .collect();
        if !changed.is_empty() {
            state.ai_changes.confirm_undo = Some(UndoConfirm { id, changed });
            return;
        }
    }
    state.ai_changes.confirm_undo = None;
    let mut failed = Vec::new();
    let mut names = Vec::new();
    for (path, before, _) in &targets {
        match write_back(state, path, before.as_deref()) {
            Ok(()) => names.push(short_name(state, path)),
            Err(err) => failed.push(format!("{}: {err}", short_name(state, path))),
        }
    }
    let undone_turns = state.ai_changes.checkpoints[start..].iter().filter(|c| !c.undone).count();
    for checkpoint in &mut state.ai_changes.checkpoints[start..] {
        checkpoint.undone = true;
    }
    refresh_review(state);
    refresh_changed_files(state);
    if !names.is_empty() {
        let turns = if undone_turns == 1 { "your last turn".to_string() } else { format!("your last {undone_turns} turns") };
        state.ai_changes.revert_note = Some(format!(
            "(Note: I undid the file changes from {turns}. These files are back to their earlier content: {}. Re-read them before editing.)",
            names.join(", ")
        ));
    }
    if failed.is_empty() {
        let files = if names.len() == 1 { "1 file".to_string() } else { format!("{} files", names.len()) };
        push_flash(state, format!("UNDID AI TURN // {files} restored"));
    } else {
        push_toast(state, ToastKind::Error, format!("Couldn't restore everything: {}", failed.join("; ")));
    }
}

fn accept_hunk(state: &mut State, path: &Path, index: usize) {
    let Some(file) = state.ai_changes.review.get_mut(path) else { return };
    let Some(hunk) = file.hunks.get(index).cloned() else { return };
    let old = file.baseline.clone().unwrap_or_default();
    let new = file.current.clone().unwrap_or_default();
    file.baseline = Some(text_diff::splice_lines(&old, hunk.old, &new, hunk.new));
    refresh_review(state);
}

fn reject_hunk(state: &mut State, path: &Path, index: usize) {
    let Some(file) = state.ai_changes.review.get(path) else { return };
    let Some(hunk) = file.hunks.get(index).cloned() else { return };
    if !disk_matches_review(path, file) {
        refresh_review(state);
        push_toast(state, ToastKind::Warning, "That file changed again, so the review was refreshed. Try once more.");
        return;
    }
    let old = file.baseline.clone().unwrap_or_default();
    let new = file.current.clone().unwrap_or_default();
    let reverted = text_diff::splice_lines(&new, hunk.new, &old, hunk.old);
    // Rejecting the only hunk of a file the AI created removes it again.
    let content = if file.baseline.is_none() && reverted.is_empty() { None } else { Some(reverted) };
    if let Err(err) = write_back(state, path, content.as_deref().map(str::as_bytes)) {
        push_toast(state, ToastKind::Error, format!("Couldn't revert {}: {err}", short_name(state, path)));
    }
    refresh_review(state);
}

fn reject_file(state: &mut State, path: &Path) {
    let Some(file) = state.ai_changes.review.get(path) else { return };
    let baseline = file.baseline.clone();
    if let Err(err) = write_back(state, path, baseline.as_deref().map(str::as_bytes)) {
        push_toast(state, ToastKind::Error, format!("Couldn't revert {}: {err}", short_name(state, path)));
    }
    refresh_review(state);
}

/// Whether the file still holds what the review last read, so the hunk
/// ranges on screen still point at the right lines.
fn disk_matches_review(path: &Path, file: &ReviewFile) -> bool {
    let on_disk = std::fs::read(path).ok().and_then(|b| String::from_utf8(b).ok());
    on_disk == file.current
}

/// The lines of hunk `hunk` for display: removed ones from the baseline,
/// then added ones from the current text, without their line endings.
pub fn review_hunk_lines<'a>(file: &'a ReviewFile, hunk: &ChangeHunk) -> (Vec<&'a str>, Vec<&'a str>) {
    let trim = |line: &'a str| line.trim_end_matches(['\n', '\r']);
    let old = text_diff::split_lines(file.baseline.as_deref().unwrap_or(""));
    let new = text_diff::split_lines(file.current.as_deref().unwrap_or(""));
    let removed = old.get(hunk.old.clone()).unwrap_or_default().iter().map(|l| trim(l)).collect();
    let added = new.get(hunk.new.clone()).unwrap_or_default().iter().map(|l| trim(l)).collect();
    (removed, added)
}

#[cfg(test)]
#[path = "../tests/ai_changes.rs"]
mod tests;
