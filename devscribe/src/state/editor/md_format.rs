//! Markdown formatting commands: the Notes window's formatting toolbar
//! and its Ctrl+B / Ctrl+I / Ctrl+Shift+K shortcuts (`Message::MdFormat`).
//!
//! Each command is one undo step and acts on the primary cursor. Inline
//! styles toggle: they wrap the selection, or the word under the caret,
//! and unwrap it when it's already wrapped. Line styles (headings, lists,
//! quotes) toggle on every line the selection touches.

use super::*;

/// One formatting-toolbar action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdFormat {
    Bold,
    Italic,
    Strikethrough,
    InlineCode,
    Link,
    /// `#`..`######`. The toolbar offers 1-3.
    Heading(u8),
    BulletList,
    NumberedList,
    TaskList,
    Quote,
    CodeBlock,
    Rule,
    Table,
}

/// What `insert_block` drops in for `MdFormat::Table`.
const TABLE_TEMPLATE: &str = "| Column | Column |\n| ------ | ------ |\n|        |        |";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListKind {
    Bullet,
    Numbered,
    Task,
}

/// The list marker at the start of `rest` (the line after its indent), as
/// `(kind, length in chars including the trailing space)`.
pub(super) fn parse_list_marker(rest: &str) -> Option<(ListKind, usize)> {
    for bullet in ["- ", "* ", "+ "] {
        if let Some(after) = rest.strip_prefix(bullet) {
            for task in ["[ ] ", "[x] ", "[X] "] {
                if after.starts_with(task) {
                    return Some((ListKind::Task, bullet.len() + task.len()));
                }
            }
            return Some((ListKind::Bullet, bullet.len()));
        }
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after = &rest[digits..];
        if after.starts_with(". ") || after.starts_with(") ") {
            return Some((ListKind::Numbered, digits + 2));
        }
    }
    None
}

/// The ATX heading at the start of `rest`, as `(level, length in chars to
/// strip)`: the `#`s plus one following space. `#tag` isn't a heading.
fn parse_heading(rest: &str) -> Option<(u8, usize)> {
    let hashes = rest.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    match rest[hashes..].chars().next() {
        None => Some((hashes as u8, hashes)),
        Some(' ') => Some((hashes as u8, hashes + 1)),
        _ => None,
    }
}

fn looks_like_url(s: &str) -> bool {
    !s.is_empty()
        && !s.chars().any(char::is_whitespace)
        && ["http://", "https://", "mailto:", "www."].iter().any(|p| s.starts_with(p))
}

impl EditorState {
    /// Applies `format` to the buffer. Returns whether anything changed.
    pub fn apply_md_format(&mut self, format: MdFormat) -> bool {
        self.extra_cursors.clear();
        self.close_completions();
        self.close_snippet();
        match format {
            MdFormat::Bold => self.toggle_emphasis(2),
            MdFormat::Italic => self.toggle_emphasis(1),
            MdFormat::Strikethrough => self.toggle_wrap("~~"),
            MdFormat::InlineCode => self.toggle_wrap("`"),
            MdFormat::Link => self.insert_link(),
            MdFormat::Heading(level) => self.toggle_heading(level.clamp(1, 6)),
            MdFormat::BulletList => self.toggle_list(ListKind::Bullet),
            MdFormat::NumberedList => self.toggle_list(ListKind::Numbered),
            MdFormat::TaskList => self.toggle_list(ListKind::Task),
            MdFormat::Quote => self.toggle_quote(),
            MdFormat::CodeBlock => self.toggle_code_block(),
            MdFormat::Rule => self.insert_block("---", None),
            MdFormat::Table => self.insert_block(TABLE_TEMPLATE, Some((2, 6))),
        }
    }

    fn md_char(&self, idx: usize) -> Option<char> {
        let text = self.document.text();
        (idx < text.len_chars()).then(|| text.char(idx))
    }

    fn md_slice(&self, start: usize, end: usize) -> String {
        self.document.text().slice(start..end).to_string()
    }

    /// Whether `token` appears at char `idx`.
    fn md_has_at(&self, idx: usize, token: &str) -> bool {
        token.chars().enumerate().all(|(i, c)| self.md_char(idx + i) == Some(c))
    }

    /// `anchor..cursor` as the selection (just a caret when they're equal).
    fn md_select(&mut self, anchor: usize, cursor: usize) {
        self.cursor = self.document.line_col(cursor).into();
        self.selection_anchor = (anchor != cursor).then(|| self.document.line_col(anchor).into());
    }

    /// What an inline style acts on: the selection, else the word under the
    /// caret, else the bare caret position (an empty range).
    fn md_inline_target(&self) -> (usize, usize) {
        if let Some(range) = self.selection() {
            return range;
        }
        let caret = self.document.char_index(self.cursor.line, self.cursor.col);
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
        let mut start = caret;
        while start > 0 && self.md_char(start - 1).is_some_and(is_word) {
            start -= 1;
        }
        let mut end = caret;
        while self.md_char(end).is_some_and(is_word) {
            end += 1;
        }
        (start, end)
    }

    /// Bold (`n = 2`) or italic (`n = 1`) with `*`s. Counts the stars on
    /// each side so `***both***` reads as bold and italic: toggling one
    /// leaves the other.
    fn toggle_emphasis(&mut self, n: usize) -> bool {
        let (start, end) = self.md_inline_target();
        let caret = self.document.char_index(self.cursor.line, self.cursor.col);
        let had_selection = self.selection().is_some();
        let has = |stars: usize| if n == 1 { stars == 1 || stars >= 3 } else { stars >= 2 };
        let stars_before = |e: &Self, at: usize, floor: usize| (0..3).take_while(|i| at > floor + i && e.md_char(at - 1 - i) == Some('*')).count();
        let stars_after = |e: &Self, at: usize, ceil: usize| (0..3).take_while(|i| at + i < ceil && e.md_char(at + i) == Some('*')).count();
        let len = self.document.text().len_chars();

        self.record_undo_boundary(EditKind::Other);
        let outside = stars_before(self, start, 0).min(stars_after(self, end, len));
        let inside = if end - start >= 2 * n {
            stars_after(self, start, end).min(stars_before(self, end, start))
        } else {
            0
        };
        let (new_start, new_end, shift) = if has(outside) {
            self.edit_remove(end..end + n);
            self.edit_remove(start - n..start);
            (start - n, end - n, -(n as isize))
        } else if had_selection && has(inside) {
            self.edit_remove(end - n..end);
            self.edit_remove(start..start + n);
            (start, end - 2 * n, 0)
        } else {
            let marker = "*".repeat(n);
            self.edit_insert(end, &marker);
            self.edit_insert(start, &marker);
            (start + n, end + n, n as isize)
        };
        self.md_finish_inline(had_selection, new_start, new_end, caret, start, shift);
        true
    }

    /// A symmetric inline marker (`~~`, `` ` ``): unwraps when the target
    /// is already wrapped (just outside or just inside), wraps otherwise.
    fn toggle_wrap(&mut self, marker: &str) -> bool {
        let (start, end) = self.md_inline_target();
        let caret = self.document.char_index(self.cursor.line, self.cursor.col);
        let had_selection = self.selection().is_some();
        let m = marker.chars().count();

        self.record_undo_boundary(EditKind::Other);
        let (new_start, new_end, shift) = if start >= m && self.md_has_at(start - m, marker) && self.md_has_at(end, marker) {
            self.edit_remove(end..end + m);
            self.edit_remove(start - m..start);
            (start - m, end - m, -(m as isize))
        } else if had_selection && end - start >= 2 * m && self.md_has_at(start, marker) && self.md_has_at(end - m, marker) {
            self.edit_remove(end - m..end);
            self.edit_remove(start..start + m);
            (start, end - 2 * m, 0)
        } else {
            self.edit_insert(end, marker);
            self.edit_insert(start, marker);
            (start + m, end + m, m as isize)
        };
        self.md_finish_inline(had_selection, new_start, new_end, caret, start, shift);
        true
    }

    /// Places the caret after an inline toggle: a selection stays on the
    /// same text; a bare caret keeps its spot in the word (`shift` is how
    /// far the word's text moved).
    fn md_finish_inline(&mut self, had_selection: bool, new_start: usize, new_end: usize, caret: usize, start: usize, shift: isize) {
        if had_selection {
            self.md_select(new_start, new_end);
        } else {
            let offset = caret.saturating_sub(start);
            let at = (start as isize + shift).max(0) as usize + offset;
            self.md_select(at, at);
        }
        self.resync_after_edit();
    }

    /// `[text](url)`. A selected URL becomes the link target (caret in the
    /// brackets); other selected text becomes the link text with `url`
    /// selected to type over; with nothing selected, `text` is selected.
    fn insert_link(&mut self) -> bool {
        let (start, end) = self.selection().unwrap_or_else(|| {
            let caret = self.document.char_index(self.cursor.line, self.cursor.col);
            (caret, caret)
        });
        let selected = self.md_slice(start, end);
        self.record_undo_boundary(EditKind::Other);
        if start != end {
            self.edit_remove(start..end);
        }
        if looks_like_url(&selected) {
            self.edit_insert(start, &format!("[]({selected})"));
            self.md_select(start + 1, start + 1);
        } else if selected.is_empty() {
            self.edit_insert(start, "[text](url)");
            self.md_select(start + 1, start + 5);
        } else {
            let text_len = selected.chars().count();
            self.edit_insert(start, &format!("[{selected}](url)"));
            let url = start + text_len + 3;
            self.md_select(url, url + 3);
        }
        self.resync_after_edit();
        true
    }

    /// The lines a line style acts on: with several lines selected, blank
    /// ones are left alone. A lone line is always included, so a list or
    /// heading can be started on an empty line.
    fn md_content_lines(&self) -> Vec<usize> {
        let (first, last) = self.selection_line_range();
        if first == last {
            return vec![first];
        }
        (first..=last).filter(|&l| !self.document.line_text(l).trim().is_empty()).collect()
    }

    fn md_line_rest(&self, line: usize, col: usize) -> String {
        self.document.line_text(line).chars().skip(col).collect()
    }

    fn md_remove_on_line(&mut self, line: usize, col: usize, len: usize) {
        if len == 0 {
            return;
        }
        let at = self.document.char_index(line, col);
        self.edit_remove(at..at + len);
        self.shift_cols_after_edit(line, col, -(len as i32));
    }

    fn md_insert_on_line(&mut self, line: usize, col: usize, text: &str) {
        let at = self.document.char_index(line, col);
        self.edit_insert(at, text);
        self.shift_cols_after_edit(line, col, text.chars().count() as i32);
        self.note_line_length(line);
    }

    fn toggle_heading(&mut self, level: u8) -> bool {
        let lines = self.md_content_lines();
        let all_at_level = lines.iter().all(|&line| {
            let indent = self.line_indent_col(line);
            parse_heading(&self.md_line_rest(line, indent)).is_some_and(|(l, _)| l == level)
        });
        self.record_undo_boundary(EditKind::Other);
        for line in lines {
            let indent = self.line_indent_col(line);
            if let Some((_, len)) = parse_heading(&self.md_line_rest(line, indent)) {
                self.md_remove_on_line(line, indent, len);
            }
            if !all_at_level {
                let marker = format!("{} ", "#".repeat(level as usize));
                self.md_insert_on_line(line, indent, &marker);
            }
        }
        self.resync_after_edit();
        true
    }

    fn toggle_list(&mut self, kind: ListKind) -> bool {
        let lines = self.md_content_lines();
        let all_of_kind = lines.iter().all(|&line| {
            let indent = self.line_indent_col(line);
            parse_list_marker(&self.md_line_rest(line, indent)).is_some_and(|(k, _)| k == kind)
        });
        self.record_undo_boundary(EditKind::Other);
        for (i, line) in lines.into_iter().enumerate() {
            let indent = self.line_indent_col(line);
            let existing = parse_list_marker(&self.md_line_rest(line, indent));
            if all_of_kind {
                if let Some((_, len)) = existing {
                    self.md_remove_on_line(line, indent, len);
                }
                continue;
            }
            // Already the right kind of bullet: leave it (numbers get
            // renumbered, though, so a converted run counts 1, 2, 3).
            if existing.is_some_and(|(k, _)| k == kind && k != ListKind::Numbered) {
                continue;
            }
            if let Some((_, len)) = existing {
                self.md_remove_on_line(line, indent, len);
            }
            let marker = match kind {
                ListKind::Bullet => "- ".to_string(),
                ListKind::Numbered => format!("{}. ", i + 1),
                ListKind::Task => "- [ ] ".to_string(),
            };
            self.md_insert_on_line(line, indent, &marker);
        }
        self.resync_after_edit();
        true
    }

    /// `> ` at the start of each line. Blank lines inside a multi-line
    /// selection get a bare `>` so the quote stays one block.
    fn toggle_quote(&mut self) -> bool {
        let (first, last) = self.selection_line_range();
        let lines = self.md_content_lines();
        let all_quoted = lines.iter().all(|&line| self.document.line_char(line, 0) == Some('>'));
        self.record_undo_boundary(EditKind::Other);
        for line in first..=last {
            let blank = self.document.line_text(line).trim().is_empty();
            if all_quoted {
                if self.document.line_char(line, 0) == Some('>') {
                    let len = if self.document.line_char(line, 1) == Some(' ') { 2 } else { 1 };
                    self.md_remove_on_line(line, 0, len);
                }
            } else if first == last || !blank {
                if self.document.line_char(line, 0) != Some('>') {
                    self.md_insert_on_line(line, 0, "> ");
                }
            } else {
                self.md_insert_on_line(line, 0, ">");
            }
        }
        self.resync_after_edit();
        true
    }

    /// Fences the selected lines (or the caret's line) in ```` ``` ````, or
    /// removes the fences when the selection is already exactly a fenced
    /// block. On an empty line, opens an empty block with the caret inside.
    fn toggle_code_block(&mut self) -> bool {
        let (first, last) = self.selection_line_range();
        let had_selection = self.selection().is_some();
        let is_fence = |e: &Self, line: usize| e.document.line_text(line).trim_start().starts_with("```");
        self.record_undo_boundary(EditKind::Other);

        if last > first && is_fence(self, first) && is_fence(self, last) {
            let end_prev = self.document.char_index(last - 1, self.document.line_len_chars(last - 1));
            let end_last = self.document.char_index(last, self.document.line_len_chars(last));
            self.edit_remove(end_prev..end_last);
            let start = self.document.char_index(first, 0);
            let next = self.document.char_index(first + 1, 0);
            self.edit_remove(start..next);
            if last >= first + 2 {
                let inner_last = last - 2;
                let a = self.document.char_index(first, 0);
                let b = self.document.char_index(inner_last, self.document.line_len_chars(inner_last));
                self.md_select(a, b);
            } else {
                let a = self.document.char_index(first, 0);
                self.md_select(a, a);
            }
            self.resync_after_edit();
            return true;
        }

        if !had_selection && self.document.line_text(first).trim().is_empty() {
            let at = self.document.char_index(first, 0);
            let len = self.document.line_len_chars(first);
            self.edit_remove(at..at + len);
            self.edit_insert(at, "```\n\n```");
            self.md_select(at + 4, at + 4);
            self.resync_after_edit();
            return true;
        }

        let caret = self.cursor;
        let end = self.document.char_index(last, self.document.line_len_chars(last));
        self.edit_insert(end, "\n```");
        let start = self.document.char_index(first, 0);
        self.edit_insert(start, "```\n");
        if had_selection {
            let a = self.document.char_index(first + 1, 0);
            let b = self.document.char_index(last + 1, self.document.line_len_chars(last + 1));
            self.md_select(a, b);
        } else {
            self.cursor = CursorPos { line: caret.line + 1, col: caret.col };
            self.selection_anchor = None;
        }
        self.resync_after_edit();
        true
    }

    /// Drops `block` on its own lines: in place of an empty caret line, or
    /// after the caret's line with a blank line between. `select` is an
    /// `(offset, len)` inside `block` to select afterwards; without it the
    /// caret lands on the line after the block.
    fn insert_block(&mut self, block: &str, select: Option<(usize, usize)>) -> bool {
        let line = self.cursor.line;
        let len = self.document.line_len_chars(line);
        let blank = self.document.line_text(line).trim().is_empty();
        self.record_undo_boundary(EditKind::Other);
        let (at, block_start) = if blank {
            let at = self.document.char_index(line, 0);
            self.edit_remove(at..at + len);
            (at, at)
        } else {
            let at = self.document.char_index(line, len);
            (at, at + 2)
        };
        let text = if blank { format!("{block}\n") } else { format!("\n\n{block}\n") };
        self.edit_insert(at, &text);
        match select {
            Some((offset, len)) => self.md_select(block_start + offset, block_start + offset + len),
            None => {
                let after = at + text.chars().count();
                self.md_select(after, after);
            }
        }
        self.resync_after_edit();
        true
    }
}
