//! Running a shortcut's action, and changing shortcuts on the Shortcuts page.

use std::sync::Arc;

use super::*;
use crate::keymap::{Chord, Keymap, ShortcutAction};

#[derive(Debug, Clone)]
pub enum ShortcutMsg {
    /// The next key press becomes this action's shortcut.
    Record(ShortcutAction),
    StopRecording,
    Pressed(Chord),
    Remove(ShortcutAction),
    Reset(ShortcutAction),
    ResetAll,
}

/// The Shortcuts page's own state.
#[derive(Default)]
pub struct ShortcutEditor {
    pub recording: Option<ShortcutAction>,
    /// What the last change did, or why it couldn't be made.
    pub note: Option<String>,
}

/// The action waiting for a key press, as long as its page
/// or the search results are on screen.
pub fn recording_shortcut(state: &State) -> Option<ShortcutAction> {
    let visible = state.settings_open && (state.settings_category == SettingsCategory::Shortcuts || settings_search(state).is_some());
    state.shortcut_editor.recording.filter(|_| visible)
}

pub fn update_shortcuts(state: &mut State, message: ShortcutMsg) {
    let recording = state.shortcut_editor.recording.take();
    state.shortcut_editor.note = None;
    let keymap = Arc::make_mut(&mut state.keymap);
    let taken_from = match message {
        ShortcutMsg::Record(action) => {
            // A second click on the same one stops.
            state.shortcut_editor.recording = Some(action).filter(|_| recording != Some(action));
            return;
        }
        ShortcutMsg::StopRecording => return,
        ShortcutMsg::Pressed(chord) => {
            let Some(action) = recording else { return };
            if let Some(problem) = chord.problem() {
                // Still recording, so another one can be tried right away.
                state.shortcut_editor.recording = recording;
                state.shortcut_editor.note = Some(problem);
                return;
            }
            keymap.assign(action, chord)
        }
        ShortcutMsg::Remove(action) => {
            keymap.unassign(action);
            Vec::new()
        }
        ShortcutMsg::Reset(action) => keymap.reset(action),
        ShortcutMsg::ResetAll => {
            *keymap = Keymap::default();
            Vec::new()
        }
    };
    if !taken_from.is_empty() {
        let names: Vec<&str> = taken_from.iter().map(|a| a.shortcut().label).collect();
        state.shortcut_editor.note = Some(format!("Those keys were in use, so this no longer has a shortcut: {}.", names.join(", ")));
    }
    persist_settings(state);
}

/// What an `Anywhere` shortcut sends. `None` for the editor's own ones: they
/// need a cursor and a pane, so `editor_canvas` builds those.
pub fn shortcut_message(action: ShortcutAction) -> Option<Message> {
    use ShortcutAction as A;
    Some(match action {
        A::CommandPalette => Message::TogglePalette,
        A::QuickOpen => Message::ToggleQuickOpen,
        A::ShortcutsHelp => Message::OpenShortcutsHelp,
        A::OpenSettings => Message::ToggleSettings,
        A::NewFile => Message::BeginDraft(DraftKind::NewFile),
        A::NewFolder => Message::BeginDraft(DraftKind::NewFolder),
        A::Open => Message::MdOpen,
        A::Save => Message::EditorSave,
        A::SaveAs => Message::MdSaveAs,
        A::CopyPath => Message::PaletteRun(PaletteAction::Leader(crate::keymap::LeaderAction::CopyAbsolutePath)),
        A::CloseTab => Message::CloseActiveTab,
        A::CloseOtherTabs => Message::CloseOtherTabs,
        A::ReopenTab => Message::ReopenClosedTab,
        A::RevealInTree => Message::RevealActiveInTree,
        A::SplitEditor => Message::ToggleSplitView,
        A::FindInFile => Message::ToggleFind,
        A::ReplaceInFile => Message::ToggleReplace,
        A::FindInProject => Message::FocusSearchTab,
        A::ReplaceInProject => Message::Search(SearchMsg::OpenReplace),
        A::GoToLine => Message::OpenGoToLine,
        A::WorkingTreeDiff => Message::ViewWorkingTreeDiff,
        A::CommitBox => Message::Commit(CommitMsg::Focus),
        A::FileHistory => Message::History(HistoryMsg::Open(None)),
        A::NextConflict => Message::NextConflict,
        A::TasksPanel => Message::Dock(DockMsg::Toggle(DockTab::Tasks)),
        A::RerunTask => Message::Task(TaskMsg::Rerun),
        A::RunTest => Message::Task(TaskMsg::RunTestAtCursor),
        A::ChatToggle => Message::ChatToggle,
        A::ChatFocus => Message::ChatFocus,
        A::ChatNewSession => Message::ChatNewSession,
        A::ChatActions => Message::ChatToggleActions,
        A::ChatAttach => Message::ChatAttachFileDialog,
        A::InlineEdit => Message::InlineEdit(InlineEditMsg::Start),
        A::FixWithAi => Message::InlineEdit(InlineEditMsg::FixAtCursor),
        A::ToggleComment
        | A::NextOccurrence
        | A::JumpNextOccurrence
        | A::JumpPrevOccurrence
        | A::ToggleBookmark
        | A::Fold
        | A::Unfold
        | A::Format
        | A::CodeActions
        | A::GoToDefinition
        | A::PeekDefinition
        | A::FindReferences => return None,
    })
}

/// Every key press while a shortcut is being recorded, including ones a
/// widget would otherwise take for itself.
pub(super) fn record_shortcut_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    let iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    let chord = Chord::from_key(&key, modifiers)?;
    let escape = matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape));
    Some(Message::Shortcut(if escape { ShortcutMsg::StopRecording } else { ShortcutMsg::Pressed(chord) }))
}

#[cfg(test)]
#[path = "../tests/shortcuts.rs"]
mod tests;
