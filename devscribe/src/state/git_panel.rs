//! The commit box and staging buttons in the sidebar's Changes panel.

use super::*;
use iced::widget::text_editor;

#[derive(Default)]
pub struct CommitBox {
    pub message: text_editor::Content,
}

#[derive(Debug, Clone)]
pub enum CommitMsg {
    Edit(text_editor::Action),
    /// `Ctrl+Shift+G`: opens the Changes panel with the cursor in the box.
    Focus,
    Commit,
    /// The message that was committed, and how it went.
    Done(String, Result<String, String>),
    /// Stages a changed file, or unstages it if it's already fully staged.
    ToggleStage(PathBuf),
}

/// What pressing the commit button would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitScope {
    /// Just what's staged, in this many files.
    Staged(usize),
    /// Nothing is staged, so every change, in this many files.
    All(usize),
    /// Merge conflicts have to be dealt with first.
    Conflicts(usize),
}

pub fn commit_scope(state: &State) -> CommitScope {
    let conflicts = state.changed_files.iter().filter(|e| e.kind == ChangeKind::Conflicted).count();
    let staged = state.changed_files.iter().filter(|e| e.staged).count();
    match (conflicts, staged) {
        (0, 0) => CommitScope::All(state.changed_files.len()),
        (0, n) => CommitScope::Staged(n),
        (n, _) => CommitScope::Conflicts(n),
    }
}

/// How many changed files hold edits that aren't saved, and so wouldn't be
/// in the commit.
pub fn unsaved_changes(state: &State) -> usize {
    state
        .open_tabs
        .iter()
        .filter(|tab| match tab {
            OpenTab::File(e) => e.document.is_dirty() && e.document.path().is_some() && e.path.starts_with(&state.root),
            _ => false,
        })
        .count()
}

pub fn commit_input_id() -> iced::widget::Id {
    iced::widget::Id::new("commit-message")
}

pub fn update_commit(state: &mut State, message: CommitMsg) -> iced::Task<Message> {
    match message {
        CommitMsg::Edit(action) => state.commit.message.perform(action),
        CommitMsg::Focus => {
            if state.repo.is_none() {
                push_flash(state, "NOT A GIT REPOSITORY");
            } else if state.changed_files.is_empty() {
                push_flash(state, "NOTHING TO COMMIT");
            } else {
                state.sidebar_collapsed = false;
                state.changes_panel_open = true;
                return iced::widget::operation::focus(commit_input_id());
            }
        }
        CommitMsg::Commit => return commit(state),
        CommitMsg::Done(message, result) => {
            state.git_busy = None;
            match result {
                Ok(done) => {
                    // Whatever was typed while it ran is for the next one.
                    if state.commit.message.text() == message {
                        state.commit.message = text_editor::Content::new();
                    }
                    push_toast(state, ToastKind::Success, done);
                }
                Err(err) => push_toast(state, ToastKind::Error, err),
            }
            refresh_git(state);
            for path in open_file_paths(state) {
                recompute_diff_for(state, &path);
            }
            return refresh_history_tabs(state);
        }
        CommitMsg::ToggleStage(path) => {
            let conflicted = state.changed_files.iter().any(|e| e.path == path && e.kind == ChangeKind::Conflicted);
            // Staging is how git is told a conflict is resolved.
            if conflicted && devscribe_core::encoding::read_text(&path).is_ok_and(|(text, _)| {
                !devscribe_core::conflict::find_conflicts(text.lines()).is_empty()
            }) {
                push_toast(state, ToastKind::Warning, "Resolve the conflicts in this file before staging it");
                return iced::Task::none();
            }
            let root = state.root.clone();
            return iced::Task::perform(devscribe_core::git_cli::toggle_stage_file(root, path), Message::GitStageDone);
        }
    }
    iced::Task::none()
}

fn commit(state: &mut State) -> iced::Task<Message> {
    let message = state.commit.message.text();
    let all = match commit_scope(state) {
        CommitScope::Conflicts(_) => {
            push_toast(state, ToastKind::Warning, "Resolve the merge conflicts and stage those files first");
            return iced::Task::none();
        }
        CommitScope::All(0) => return iced::Task::none(),
        CommitScope::All(_) => true,
        CommitScope::Staged(_) => false,
    };
    if state.git_busy.is_some() || message.trim().is_empty() {
        return iced::Task::none();
    }
    state.git_busy = Some("committing\u{2026}");
    let run = devscribe_core::git_cli::commit(state.root.clone(), message.clone(), all);
    iced::Task::perform(run, move |result| Message::Commit(CommitMsg::Done(message.clone(), result)))
}

#[cfg(test)]
#[path = "../tests/git_panel.rs"]
mod tests;
