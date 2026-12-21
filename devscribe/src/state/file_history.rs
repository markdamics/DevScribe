//! A file's Git history, in a tab of its own: the commits that changed it,
//! what each one changed, and putting an older version back.

use super::*;
use devscribe_core::git_cli::{self, FileCommit};

/// One history tab's contents. Not saved with the session: it's read from
/// Git again whenever it's opened.
pub struct HistoryPanel {
    pub path: PathBuf,
    pub commits: Vec<FileCommit>,
    pub loading: bool,
    pub error: Option<String>,
    pub selected: Option<usize>,
    /// What the selected commit changed, once it's been read.
    pub patch: Option<Result<String, String>>,
}

impl HistoryPanel {
    pub fn new(path: PathBuf) -> Self {
        Self { path, commits: Vec::new(), loading: true, error: None, selected: None, patch: None }
    }

    pub fn selected_commit(&self) -> Option<&FileCommit> {
        self.commits.get(self.selected?)
    }
}

/// Everything here names the file whose tab it's for, so an answer that
/// arrives after its tab was closed or moved on is simply dropped.
#[derive(Debug, Clone)]
pub enum HistoryMsg {
    /// Opens the history of this file, or of the active one. Already open:
    /// brings it to the front and reads it again.
    Open(Option<PathBuf>),
    Loaded(PathBuf, Result<Vec<FileCommit>, String>),
    Select(PathBuf, usize),
    /// The commit's id, and what it changed.
    PatchLoaded(PathBuf, String, Result<String, String>),
    /// Puts the selected version into the editor.
    Restore(PathBuf),
    VersionLoaded(PathBuf, FileCommit, Result<String, String>),
}

pub fn find_history<'a>(state: &'a State, path: &Path) -> Option<&'a HistoryPanel> {
    state.open_tabs.iter().find_map(|tab| match tab {
        OpenTab::History(panel) if panel.path == path => Some(&**panel),
        _ => None,
    })
}

fn find_history_mut<'a>(state: &'a mut State, path: &Path) -> Option<&'a mut HistoryPanel> {
    state.open_tabs.iter_mut().find_map(|tab| match tab {
        OpenTab::History(panel) if panel.path == path => Some(&mut **panel),
        _ => None,
    })
}

/// The file the user means: the active tab's, whatever kind of tab it is.
fn active_tab_file(state: &State) -> Option<PathBuf> {
    match state.active_tab.as_ref()? {
        TabKey::File(path) | TabKey::Diff(path) | TabKey::History(path) => Some(path.clone()),
        TabKey::Search | TabKey::Chat => None,
    }
}

pub fn update_history(state: &mut State, message: HistoryMsg) -> iced::Task<Message> {
    match message {
        HistoryMsg::Open(path) => {
            state.ctx_menu = None;
            let path = path.or_else(|| active_tab_file(state));
            if state.repo.is_none() {
                push_flash(state, "NOT A GIT REPOSITORY");
                return iced::Task::none();
            }
            let Some(path) = path.filter(|p| p.starts_with(&state.root)) else {
                push_flash(state, "OPEN A FILE TO SEE ITS HISTORY");
                return iced::Task::none();
            };
            let key = TabKey::History(path.clone());
            match find_history_mut(state, &path) {
                Some(panel) => {
                    panel.loading = true;
                    panel.error = None;
                }
                None => {
                    state.open_tabs.push(OpenTab::History(Box::new(HistoryPanel::new(path.clone()))));
                    state.tab_opening.insert(key.clone(), Instant::now());
                }
            }
            show_tab(state, key.clone());
            touch_tab_mru(state, &key);
            enforce_tab_limit(state);
            let run = git_cli::file_history(state.root.clone(), path.clone());
            return iced::Task::perform(run, move |result| Message::History(HistoryMsg::Loaded(path.clone(), result)));
        }
        HistoryMsg::Loaded(path, result) => {
            let Some(panel) = find_history_mut(state, &path) else {
                return iced::Task::none();
            };
            // Read again: stay on the commit that was selected, if it's still there.
            let was_selected = panel.selected_commit().map(|commit| commit.id.clone());
            panel.loading = false;
            match result {
                Ok(commits) => {
                    panel.commits = commits;
                    panel.error = None;
                }
                Err(error) => {
                    panel.commits.clear();
                    panel.error = Some(error);
                }
            }
            // Its place in the list may have moved; what it changed hasn't.
            if let Some(index) = was_selected.and_then(|id| panel.commits.iter().position(|c| c.id == id)) {
                panel.selected = Some(index);
                return iced::Task::none();
            }
            panel.selected = None;
            return update_history(state, HistoryMsg::Select(path, 0));
        }
        HistoryMsg::Select(path, index) => {
            let root = state.root.clone();
            let Some(panel) = find_history_mut(state, &path) else {
                return iced::Task::none();
            };
            if panel.selected == Some(index) {
                return iced::Task::none();
            }
            if let Some(commit) = panel.commits.get(index).cloned() {
                panel.selected = Some(index);
                panel.patch = None;
                let id = commit.id.clone();
                let run = git_cli::commit_patch(root, commit);
                return iced::Task::perform(run, move |result| {
                    Message::History(HistoryMsg::PatchLoaded(path.clone(), id.clone(), result))
                });
            }
        }
        HistoryMsg::PatchLoaded(path, id, result) => {
            if let Some(panel) = find_history_mut(state, &path)
                && panel.selected_commit().is_some_and(|commit| commit.id == id)
            {
                panel.patch = Some(result);
            }
        }
        HistoryMsg::Restore(path) => {
            if let Some(commit) = find_history(state, &path).and_then(HistoryPanel::selected_commit).cloned() {
                let run = git_cli::file_at(state.root.clone(), commit.clone());
                return iced::Task::perform(run, move |result| {
                    Message::History(HistoryMsg::VersionLoaded(path.clone(), commit.clone(), result))
                });
            }
        }
        HistoryMsg::VersionLoaded(path, commit, result) => match result {
            Ok(text) => {
                open_or_focus_file(state, path.clone());
                let Some(editor) = find_editor_mut(state, &path) else {
                    push_toast(state, ToastKind::Error, "Couldn't open the file to restore it into");
                    return iced::Task::none();
                };
                if *editor.document.text() == text.as_str() {
                    push_flash(state, "ALREADY THIS VERSION");
                    return iced::Task::none();
                }
                editor.replace_text(&text);
                mark_edited(state, &path);
                let id: String = commit.id.chars().take(7).collect();
                push_toast(state, ToastKind::Success, format!("Restored the version from {id} \u{2014} save to keep it, or undo"));
            }
            Err(error) => push_toast(state, ToastKind::Error, format!("Couldn't read that version: {error}")),
        },
    }
    iced::Task::none()
}

/// Reads every open history tab again, after a commit added to them.
pub fn refresh_history_tabs(state: &State) -> iced::Task<Message> {
    let paths: Vec<PathBuf> = state
        .open_tabs
        .iter()
        .filter_map(|tab| match tab {
            OpenTab::History(panel) => Some(panel.path.clone()),
            _ => None,
        })
        .collect();
    iced::Task::batch(paths.into_iter().map(|path| {
        let run = git_cli::file_history(state.root.clone(), path.clone());
        iced::Task::perform(run, move |result| Message::History(HistoryMsg::Loaded(path.clone(), result)))
    }))
}

#[cfg(test)]
#[path = "../tests/file_history.rs"]
mod tests;
