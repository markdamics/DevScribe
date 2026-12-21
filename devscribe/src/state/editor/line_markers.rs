//! Lines the canvas puts buttons on: merge conflicts and tests.

use super::*;
use devscribe_core::conflict::{self, Conflict, Resolution};
use devscribe_core::test_targets::{self, TestTarget};

#[derive(Debug, Default, PartialEq)]
pub struct LineMarkers {
    pub conflicts: Vec<Conflict>,
    pub tests: Vec<TestTarget>,
}

/// Files longer than this are data; scanning them on every edit would only
/// slow down typing.
const MAX_SCANNED_LINES: usize = 50_000;

/// The markers of one version of the buffer.
#[derive(Debug, Default)]
pub struct LineMarkersCache(std::cell::RefCell<Option<(u64, Option<syntax::Language>, Rc<LineMarkers>)>>);

impl EditorState {
    pub fn line_markers(&self) -> Rc<LineMarkers> {
        let mut cache = self.line_markers_cache.0.borrow_mut();
        if let Some((seq, language, markers)) = cache.as_ref()
            && (*seq, *language) == (self.edit_seq, self.language)
        {
            return markers.clone();
        }
        let rope = self.document.text();
        let markers = Rc::new(if rope.len_lines() > MAX_SCANNED_LINES {
            LineMarkers::default()
        } else {
            let lines = || rope.lines().map(std::borrow::Cow::<str>::from);
            LineMarkers {
                conflicts: conflict::find_conflicts(lines()),
                tests: match self.language {
                    Some(language) => test_targets::find_tests(language, &self.path, lines()),
                    None => Vec::new(),
                },
            }
        });
        *cache = Some((self.edit_seq, self.language, markers.clone()));
        markers
    }

    /// Replaces the conflict whose first marker is on `line` with the side
    /// (or sides) to keep, as one undo step. `false` if there's none there.
    pub fn resolve_conflict(&mut self, line: usize, resolution: Resolution) -> bool {
        let markers = self.line_markers();
        let Some(conflict) = markers.conflicts.iter().find(|c| c.start == line) else {
            return false;
        };
        let rope = self.document.text();
        let byte = |line: usize| rope.line_to_byte(line.min(rope.len_lines()));
        let kept: String =
            conflict.kept(resolution).into_iter().map(|lines| rope.byte_slice(byte(lines.start)..byte(lines.end)).to_string()).collect();
        let edit = (byte(conflict.start)..byte(conflict.end + 1), kept);
        self.replace_byte_ranges(&[edit]);
        self.cursor = CursorPos { line, col: 0 };
        self.clamp_cursor();
        true
    }

    /// The test the cursor is in: the last one starting at or above it.
    pub fn test_at_cursor(&self) -> Option<TestTarget> {
        self.line_markers().tests.iter().rev().find(|t| t.line <= self.cursor.line).cloned()
    }
}

/// "Accept ours / theirs / both" on the conflict starting at `line`.
pub fn resolve_conflict_at(state: &mut State, pane: Pane, line: usize, resolution: Resolution) {
    let Some(path) = pane_file_path(state, pane) else {
        return;
    };
    let Some(editor) = find_editor_mut(state, &path) else {
        return;
    };
    if !editor.resolve_conflict(line, resolution) {
        return;
    }
    let left = editor.line_markers().conflicts.len();
    mark_edited(state, &path);
    if left > 0 {
        push_flash(state, format!("{left} CONFLICT{} LEFT", if left == 1 { "" } else { "S" }));
    } else {
        push_toast(state, ToastKind::Success, "No conflicts left in this file \u{2014} save it, then stage it in Changes");
    }
}

/// Moves the cursor to the next conflict in the active file, from the top
/// again after the last one.
pub fn next_conflict(state: &mut State) -> iced::Task<Message> {
    let pane = leader_pane(state);
    let Some(editor) = pane_file_path(state, pane).and_then(|path| find_editor_mut(state, &path)) else {
        return iced::Task::none();
    };
    let markers = editor.line_markers();
    let next = markers.conflicts.iter().find(|c| c.start > editor.cursor.line).or(markers.conflicts.first());
    let Some(conflict) = next else {
        push_flash(state, "NO CONFLICTS IN THIS FILE");
        return iced::Task::none();
    };
    editor.click(conflict.start, 0, false);
    scroll_cursor_into_view(state, pane)
}

#[cfg(test)]
#[path = "../../tests/line_markers.rs"]
mod tests;
