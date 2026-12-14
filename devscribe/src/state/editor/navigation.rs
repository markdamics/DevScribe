//! Cursor movement, mouse selection, word occurrences, bookmarks and clipboard.

use super::*;

impl EditorState {
    pub fn move_cursor(&mut self, dir: Direction, extend: bool) {
        self.last_edit_kind = None;
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
        } else {
            self.selection_anchor = None;
        }

        // Only Up/Down carry a sticky column forward; every other direction
        // is the user deliberately choosing a new one.
        if !matches!(dir, Direction::Up | Direction::Down) {
            self.goal_col = None;
        }

        match dir {
            Direction::Left => {
                let idx = self.document.char_index(self.cursor.line, self.cursor.col);
                if idx > 0 {
                    // `prev_char_index`, not `idx - 1`: on a CRLF buffer the
                    // position between `\r` and `\n` is one `char_index`
                    // clamps straight back onto, so stepping one char at a
                    // time leaves the caret stuck at the line boundary.
                    self.cursor = self.document.line_col(self.document.prev_char_index(idx)).into();
                }
            }
            Direction::Right => {
                let idx = self.document.char_index(self.cursor.line, self.cursor.col);
                if idx < self.document.text().len_chars() {
                    self.cursor = self.document.line_col(self.document.next_char_index(idx)).into();
                }
            }
            Direction::Up => {
                if self.cursor.line > 0 {
                    let goal = *self.goal_col.get_or_insert(self.cursor.col);
                    self.cursor.line -= 1;
                    self.cursor.col = goal.min(self.document.line_len_chars(self.cursor.line));
                }
            }
            Direction::Down => {
                if self.cursor.line + 1 < self.document.line_count() {
                    let goal = *self.goal_col.get_or_insert(self.cursor.col);
                    self.cursor.line += 1;
                    self.cursor.col = goal.min(self.document.line_len_chars(self.cursor.line));
                }
            }
            Direction::LineStart => self.cursor.col = 0,
            Direction::LineEnd => {
                self.cursor.col = self.document.line_len_chars(self.cursor.line);
            }
            Direction::WordLeft => {
                let idx = self.document.char_index(self.cursor.line, self.cursor.col);
                self.cursor = self.document.line_col(self.word_left(idx)).into();
            }
            Direction::WordRight => {
                let idx = self.document.char_index(self.cursor.line, self.cursor.col);
                self.cursor = self.document.line_col(self.word_right(idx)).into();
            }
        }

        // Step over folded lines rather than into them.
        let forward = matches!(dir, Direction::Right | Direction::Down | Direction::WordRight);
        if let Some(line) = self.skip_hidden_line(self.cursor.line, forward) {
            let goal = self.goal_col.unwrap_or(self.cursor.col);
            self.cursor.line = line;
            self.cursor.col = match dir {
                Direction::Up | Direction::Down => goal.min(self.document.line_len_chars(line)),
                _ if forward => 0,
                _ => self.document.line_len_chars(line),
            };
        }
    }

    /// The absolute char index `Ctrl`/`Cmd`+`Left` lands on from `idx`: back
    /// one char, then past any run of whitespace, then to the start of
    /// whatever identifier/punctuation run is left — same `char_class`
    /// run-boundary rule `select_word_at`'s double-click uses, just walked
    /// backwards and crossing line boundaries freely (`\n` is `CharClass::
    /// Space`, so a press at column 0 jumps to the end of the previous
    /// line's own last word, same as most editors).
    fn word_left(&self, idx: usize) -> usize {
        if idx == 0 {
            return 0;
        }
        let rope = self.document.text();
        let mut i = self.document.prev_char_index(idx);
        while i > 0 && char_class(rope.char(i)) == CharClass::Space {
            i = self.document.prev_char_index(i);
        }
        if char_class(rope.char(i)) == CharClass::Space {
            return i;
        }
        let class = char_class(rope.char(i));
        while i > 0 {
            let prev = self.document.prev_char_index(i);
            if char_class(rope.char(prev)) != class {
                break;
            }
            i = prev;
        }
        i
    }

    /// The absolute char index `Ctrl`/`Cmd`+`Right` lands on from `idx`: past
    /// whatever identifier/punctuation/whitespace run `idx` currently sits
    /// in, then past any whitespace immediately following it — so landing
    /// mid-word jumps to the next word's own end rather than stopping at
    /// its start, matching most editors' word-right convention.
    fn word_right(&self, idx: usize) -> usize {
        let rope = self.document.text();
        let len = rope.len_chars();
        if idx >= len {
            return len;
        }
        let mut i = idx;
        let class = char_class(rope.char(i));
        while i < len && char_class(rope.char(i)) == class {
            i = self.document.next_char_index(i);
        }
        while i < len && char_class(rope.char(i)) == CharClass::Space {
            i = self.document.next_char_index(i);
        }
        i
    }

    pub fn click(&mut self, line: usize, col: usize, extend: bool) {
        self.last_edit_kind = None;
        self.goal_col = None;
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
        } else {
            self.selection_anchor = None;
        }
        self.cursor = CursorPos { line, col };
    }

    /// Double-click word selection: expands `col` to cover the run of
    /// same-class characters it falls on (word chars, whitespace, or other
    /// punctuation each form their own run), matching the usual editor
    /// convention of selecting "the thing under the cursor" regardless of
    /// what kind of thing that is.
    pub fn select_word_at(&mut self, line: usize, col: usize) {
        self.last_edit_kind = None;
        self.goal_col = None;
        // Scanned straight out of the rope via `line_char` (O(log n), no
        // allocation) rather than materializing the line into a `String` and
        // then a `Vec<char>` — on a minified bundle or a generated blob that
        // was megabytes of copying for every double-click, the same trap
        // `line_text_capped` exists to keep the renderer out of.
        let len = self.document.line_len_chars(line);
        if len == 0 {
            self.selection_anchor = None;
            self.cursor = CursorPos { line, col: 0 };
            return;
        }
        let idx = col.min(len - 1);
        let class_at = |i: usize| self.document.line_char(line, i).map(char_class);
        let Some(class) = class_at(idx) else {
            self.selection_anchor = None;
            self.cursor = CursorPos { line, col: idx };
            return;
        };
        let mut start = idx;
        while start > 0 && class_at(start - 1) == Some(class) {
            start -= 1;
        }
        let mut end = idx + 1;
        while end < len && class_at(end) == Some(class) {
            end += 1;
        }
        self.selection_anchor = Some(CursorPos { line, col: start });
        self.cursor = CursorPos { line, col: end };
    }

    /// The identifier word at `(line, col)`, if any — same word-boundary
    /// rule `select_word_at`'s double-click uses (`char_class`), but
    /// read-only and `None` for anything that isn't `CharClass::Word`
    /// (whitespace, punctuation). Used to pre-fill the context menu's
    /// "Rename Symbol" prompt with whatever's actually under the click,
    /// rather than starting it blank.
    pub fn word_at(&self, line: usize, col: usize) -> Option<String> {
        word_text_at(&self.document, line, col)
    }

    /// Every occurrence of the identifier at `(line, col)` across the whole
    /// buffer, as absolute char ranges — same coordinate space as
    /// `selection`/`find_matches` (`EditorCanvas`'s own fields). Empty
    /// whenever `word_at` is `None` (cursor not on an identifier). Drives the
    /// occurrences-highlight overlay (`EditorCanvas::occurrences`): every
    /// reference to the identifier under the caret lights up, the caret's
    /// own occurrence included, the same "highlight matching identifiers"
    /// behavior most editors give for free without needing a real LSP
    /// find-references round trip.
    pub fn word_occurrences(&self, line: usize, col: usize) -> Vec<(usize, usize)> {
        let Some(word) = self.word_at(line, col) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        let mut run_start: Option<usize> = None;
        let mut run = String::new();
        for (i, c) in self.document.text().chars().enumerate() {
            if char_class(c) == CharClass::Word {
                if run_start.is_none() {
                    run_start = Some(i);
                    run.clear();
                }
                run.push(c);
            } else if let Some(start) = run_start.take() {
                if run == word {
                    hits.push((start, i));
                    // A safety net against a one- or two-character identifier
                    // (or, worse, a word that happens to match a comment/
                    // string full of prose) turning every cursor move into an
                    // unbounded scan *and* an unbounded draw — not a limit
                    // any real identifier is expected to hit.
                    if hits.len() >= MAX_WORD_OCCURRENCES {
                        return hits;
                    }
                }
            }
        }
        if let Some(start) = run_start
            && run == word
        {
            hits.push((start, self.document.text().len_chars()));
        }
        hits
    }

    /// Triple-click line selection: the whole line including its trailing
    /// newline (so it visibly covers the line like `select_word_at` covers a
    /// word), except on the file's last line, which has no newline to take.
    pub fn select_line_at(&mut self, line: usize) {
        self.last_edit_kind = None;
        self.goal_col = None;
        self.selection_anchor = Some(CursorPos { line, col: 0 });
        self.cursor = if line + 1 < self.document.line_count() {
            CursorPos { line: line + 1, col: 0 }
        } else {
            CursorPos { line, col: self.document.line_len_chars(line) }
        };
    }

    pub fn select_all(&mut self) {
        self.last_edit_kind = None;
        self.goal_col = None;
        let total_chars = self.document.text().len_chars();
        self.selection_anchor = Some(CursorPos { line: 0, col: 0 });
        self.cursor = self.document.line_col(total_chars).into();
    }

    /// `Ctrl+D`. With no selection, selects the word under the cursor —
    /// same expansion `select_word_at`'s double-click does, just keyed off
    /// the caret instead of a click. With a selection already active (the
    /// word `Ctrl+D` just selected, or a manual one), finds the next exact
    /// occurrence of the selected text anywhere in the document, turns the
    /// current selection into an additional simultaneous cursor
    /// (`extra_cursors`), and makes the new occurrence the primary
    /// selection — so repeated presses build up one cursor per match,
    /// wrapping around the end of the document, and skipping any occurrence
    /// that's already an active cursor. A no-op once every occurrence is
    /// already selected, the selection is empty, or `MAX_EXTRA_CURSORS` is
    /// already reached.
    /// Moves the cursor to the start of the next (`forward`) or previous
    /// occurrence of the identifier under it, wrapping at either end of the
    /// file — snacks.nvim's `]]`/`[[` "words" jump, bound to `Alt+]`/`Alt+[`
    /// here since the editor isn't modal. Returns whether it moved; a lone
    /// occurrence (or no identifier) leaves the cursor where it was.
    pub fn jump_to_occurrence(&mut self, forward: bool) -> bool {
        let hits = self.word_occurrences(self.cursor.line, self.cursor.col);
        if hits.len() < 2 {
            return false;
        }
        let here = self.document.char_index(self.cursor.line, self.cursor.col);
        let current = hits.iter().position(|&(start, end)| start <= here && here <= end).unwrap_or(0);
        let target = if forward { (current + 1) % hits.len() } else { (current + hits.len() - 1) % hits.len() };
        let (line, col) = self.document.line_col(hits[target].0);
        self.click(line, col, false);
        true
    }

    pub fn select_next_occurrence(&mut self) {
        self.last_edit_kind = None;
        self.goal_col = None;
        if self.selection().is_none() {
            if let Some((start, end)) = word_range_at(&self.document, self.cursor.line, self.cursor.col) {
                self.selection_anchor = Some(self.document.line_col(start).into());
                self.cursor = self.document.line_col(end).into();
            }
            return;
        }
        if self.extra_cursors.len() >= MAX_EXTRA_CURSORS {
            return;
        }
        let Some((sel_start, sel_end)) = self.selection() else {
            return;
        };
        let needle = self.document.text().slice(sel_start..sel_end).to_string();
        if needle.is_empty() {
            return;
        }
        // Every occurrence already claimed by an active cursor (the primary
        // selection included), so a repeat press skips straight past it
        // instead of re-adding the same one.
        let mut taken: std::collections::HashSet<usize> = self
            .extra_cursors
            .iter()
            .filter_map(|&(cursor, anchor)| self.selection_for(cursor, anchor))
            .map(|(start, _)| start)
            .collect();
        taken.insert(sel_start);

        let hay = self.document.text().to_string();
        let occurrence_starts: Vec<usize> =
            hay.match_indices(&needle).map(|(byte_off, _)| self.document.text().byte_to_char(byte_off)).collect();

        let next = occurrence_starts
            .iter()
            .copied()
            .find(|&start| start > sel_start && !taken.contains(&start))
            .or_else(|| occurrence_starts.iter().copied().find(|start| !taken.contains(start)));

        let Some(start) = next else {
            return;
        };
        let end = start + needle.chars().count();
        self.extra_cursors.push((self.cursor, self.selection_anchor));
        self.selection_anchor = Some(self.document.line_col(start).into());
        self.cursor = self.document.line_col(end).into();
    }

    /// Alt-drag column/block selection: replaces `extra_cursors` with one
    /// cursor per line from `anchor_line` to `to_line` (inclusive, whichever
    /// order the drag went), all sharing the same column range. A line
    /// shorter than that range gets a bare caret at its own end rather than
    /// being skipped — so typing across the block still reaches every line
    /// the drag crossed, short ones included, matching the column of
    /// whichever end of the drag it's the primary cursor.
    pub fn set_column_selection(&mut self, anchor_line: usize, anchor_col: usize, to_line: usize, to_col: usize) {
        self.last_edit_kind = None;
        self.goal_col = None;
        let (lo, hi) = if anchor_line <= to_line { (anchor_line, to_line) } else { (to_line, anchor_line) };
        let hi = hi.min(lo + MAX_EXTRA_CURSORS).min(self.document.line_count().saturating_sub(1));
        let (col_lo, col_hi) = if anchor_col <= to_col { (anchor_col, to_col) } else { (to_col, anchor_col) };

        let mut cursors: Vec<(CursorPos, Option<CursorPos>)> = (lo..=hi)
            .map(|line| {
                let len = self.document.line_len_chars(line);
                let start = col_lo.min(len);
                let end = col_hi.min(len);
                (CursorPos { line, col: end }, (start != end).then_some(CursorPos { line, col: start }))
            })
            .collect();
        if cursors.is_empty() {
            return;
        }
        // The line the drag actually ended on is the primary cursor — same
        // "most recently touched is primary" rule `select_next_occurrence`
        // follows — so continuing to drag keeps extending from where the
        // mouse is, not from wherever the drag started.
        let primary_idx = if to_line >= anchor_line { cursors.len() - 1 } else { 0 };
        let (primary_cursor, primary_anchor) = cursors.remove(primary_idx);
        self.cursor = primary_cursor;
        self.selection_anchor = primary_anchor;
        self.extra_cursors = cursors;
    }

    /// `Ctrl+Shift+M`. Toggles a bookmark on `line` — see the `bookmarks`
    /// field's own doc comment for what these are (and aren't).
    pub fn toggle_bookmark(&mut self, line: usize) {
        if !self.bookmarks.remove(&line) {
            self.bookmarks.insert(line);
        }
    }

    /// The currently selected text, if any — `Ctrl+C`'s payload.
    pub fn selected_text(&self) -> Option<String> {
        self.selection()
            .map(|(start, end)| self.document.text().slice(start..end).to_string())
    }

    /// `Ctrl+X`: returns the selected text (like `selected_text`) and also
    /// removes it, or `None` (leaving the document untouched) if there was
    /// no selection.
    pub fn cut_selection(&mut self) -> Option<String> {
        let text = self.selected_text();
        if text.is_some() {
            self.record_undo_boundary(EditKind::Other);
            self.delete_selection();
            self.resync_after_edit();
        }
        text
    }
}
