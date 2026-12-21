//! What a file's project and encoding say about it: `.editorconfig` rules
//! for indenting and saving, and the status bar's encoding menu.

use super::*;
use devscribe_core::editorconfig::{EditorConfig, IndentStyle};
use devscribe_core::encoding::Encoding;

#[derive(Debug, Clone, Copy)]
pub enum EncodingMsg {
    /// Switches the menu between its two lists: reopening and saving.
    ShowSaving(bool),
    Reopen(Encoding),
    SaveWith(Encoding),
}

impl EditorState {
    /// Opens `path` following its project's `.editorconfig`.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let config = EditorConfig::for_path(path);
        let document = Document::open_with_default(path, config.charset)?;
        let mut editor = Self::new(document, path.to_path_buf());
        editor.config = config;
        Ok(editor)
    }

    /// Re-reads the `.editorconfig` rules, after they or the path changed.
    pub fn refresh_config(&mut self) {
        if self.document.path().is_some() {
            self.config = EditorConfig::for_path(&self.path);
        }
    }

    /// Columns per indent level: the project's, or else `default`.
    pub fn indent_width(&self, default: u8) -> u8 {
        self.config.indent_size.unwrap_or(default)
    }

    /// What one indent level is typed as.
    pub(super) fn indent_unit(&self, default: u8) -> String {
        match self.config.indent_style {
            Some(IndentStyle::Tab) => "\t".to_string(),
            _ => " ".repeat(self.indent_width(default) as usize),
        }
    }

    /// Makes the text follow the project's rules for saved files, as one
    /// undo step. Returns whether anything changed. `keep_cursor_line` is
    /// for saves nobody asked for: those mustn't pull the indentation out
    /// from under a cursor that's about to type after it.
    pub fn apply_save_rules(&mut self, keep_cursor_line: bool) -> bool {
        let config = self.config;
        let current_eol = self.document.detect_eol();
        let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        let rope = self.document.text();

        if config.trim_trailing_whitespace == Some(true) {
            let keep = |line: usize| {
                keep_cursor_line && (line == self.cursor.line || self.extra_cursors.iter().any(|c| c.0.line == line))
            };
            for (line, text) in rope.lines().enumerate() {
                let text = text.to_string();
                let content = text.trim_end_matches(['\n', '\r']);
                let kept = content.trim_end_matches([' ', '\t']);
                if kept.len() < content.len() && !keep(line) {
                    let start = rope.line_to_byte(line);
                    edits.push((start + kept.len()..start + content.len(), String::new()));
                }
            }
        }
        if config.insert_final_newline == Some(true) {
            let end = rope.len_bytes();
            let last_line_start = rope.line_to_byte(rope.len_lines() - 1);
            // Trimming can leave the last line empty, which is as good as a
            // final newline.
            let trimmed: usize = edits.iter().filter(|(r, _)| r.start >= last_line_start).map(|(r, _)| r.len()).sum();
            if end - last_line_start > trimmed {
                let eol = if current_eol == Eol::CrLf { "\r\n" } else { "\n" };
                edits.push((end..end, eol.to_string()));
            }
        }

        let convert = config.end_of_line.filter(|&eol| eol != current_eol && rope.len_lines() > 1);
        if edits.is_empty() && convert.is_none() {
            return false;
        }
        let (anchor, extra) = (self.selection_anchor, self.extra_cursors.clone());
        self.record_undo_boundary(EditKind::Other);
        self.suppress_undo_boundary = true;
        self.replace_byte_ranges(&edits);
        if let Some(eol) = convert {
            self.convert_eol(eol);
        }
        self.suppress_undo_boundary = false;
        if keep_cursor_line {
            self.extra_cursors = extra;
        }
        self.selection_anchor = anchor.map(|a| CursorPos { col: a.col.min(self.document.line_len_chars(a.line)), ..a });
        true
    }
}

/// `apply_save_rules` for an open file that's about to be saved, with the
/// language server and the diff told about it.
pub fn follow_save_rules(state: &mut State, path: &Path, keep_cursor_line: bool) {
    if find_editor_mut(state, path).is_some_and(|editor| editor.apply_save_rules(keep_cursor_line)) {
        mark_edited(state, path);
        flush_pending_edits(state);
    }
}

/// An `.editorconfig` changed, so every open file may have new rules.
pub fn refresh_editor_configs(state: &mut State) {
    for tab in &mut state.open_tabs {
        if let OpenTab::File(editor) = tab {
            editor.refresh_config();
        }
    }
}

pub fn update_encoding(state: &mut State, message: EncodingMsg) {
    let Some(path) = active_file_path(state) else {
        return;
    };
    match message {
        EncodingMsg::ShowSaving(saving) => state.encoding_menu_saving = saving,
        EncodingMsg::Reopen(encoding) => {
            state.encoding_info_open = false;
            let Some(editor) = find_editor(state, &path) else {
                return;
            };
            if editor.document.path().is_none() {
                return;
            }
            // Reading the file again would drop them.
            if editor.document.is_dirty() {
                push_toast(state, ToastKind::Warning, "Save or undo your changes before reopening this file");
                return;
            }
            match Document::open_as(&path, encoding) {
                Ok(document) => replace_document(state, &path, document),
                Err(err) => push_toast(state, ToastKind::Error, format!("Couldn't reopen it: {err}")),
            }
        }
        EncodingMsg::SaveWith(encoding) => {
            state.encoding_info_open = false;
            let Some(editor) = find_editor_mut(state, &path) else {
                return;
            };
            let before = editor.document.clone();
            editor.document.set_encoding(encoding);
            // An untitled file uses it once it's given a name.
            if editor.document.path().is_some() && !save_file_now(state, &path) && state.disk_conflict.is_none() {
                // The text has a character this encoding can't hold.
                if let Some(editor) = find_editor_mut(state, &path) {
                    editor.document.copy_encoding(&before);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/file_rules.rs"]
mod tests;
