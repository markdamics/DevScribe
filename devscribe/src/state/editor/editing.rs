//! Typing, undo/redo, indentation, comments and import organization.

use super::*;

impl EditorState {
    /// Pushes a fresh undo snapshot unless this edit is the same `kind` as
    /// the one right before it (typing coalescing into one word, backspaces
    /// coalescing into one run) — always call this *before* mutating
    /// `document`. `Other` never coalesces, so paste/cut are always their
    /// own undo step regardless of what happened right before them.
    pub(super) fn record_undo_boundary(&mut self, kind: EditKind) {
        // Suppressed for the duration of `for_each_cursor`'s per-cursor loop
        // — it already recorded one boundary for the whole multi-cursor
        // edit up front, so the ordinary single-cursor methods it calls per
        // cursor (which each call this exactly as they would standalone)
        // must not each push (or coalesce-track) their own.
        if self.suppress_undo_boundary {
            return;
        }
        let coalesce = kind != EditKind::Other && self.last_edit_kind == Some(kind);
        if !coalesce {
            let entry = self.snapshot();
            self.undo_stack.push(entry);
            if self.undo_stack.len() > MAX_UNDO_ENTRIES {
                self.undo_stack.remove(0);
            }
        }
        self.last_edit_kind = Some(kind);
        self.redo_stack.clear();
    }

    /// Runs `edit` once per active cursor — the primary plus every entry in
    /// `extra_cursors` — for multi-cursor editing. `edit` is built from the
    /// same single-cursor methods (`insert_text_body`, `backspace_body`,
    /// ...) the non-multi-cursor path calls directly, each still going
    /// through its own `record_undo_boundary` call internally; that call is
    /// a no-op for the loop's duration (`suppress_undo_boundary`), and this
    /// method records exactly one boundary for the whole batch itself,
    /// before the loop starts — same "record before mutating" contract
    /// `record_undo_boundary` itself documents, just for every cursor at
    /// once rather than one.
    ///
    /// Processed rightmost-first (by selection end, or the bare cursor with
    /// no selection): an edit at one cursor only ever touches text at or
    /// immediately around that cursor's own position, so going right first
    /// guarantees every not-yet-processed (necessarily lower-positioned)
    /// cursor's stored `(line, col)` is still valid when its turn comes,
    /// without needing to track char-index deltas across the whole pass.
    ///
    /// `edit` reports whether it actually changed anything; if none of them
    /// did, no undo step is recorded at all — the same "an inert keystroke
    /// must not touch undo history" rule `backspace_body`/`delete_forward_body`
    /// already follow standalone.
    fn for_each_cursor(&mut self, kind: EditKind, mut edit: impl FnMut(&mut Self) -> bool) -> bool {
        let coalesce = kind != EditKind::Other && self.last_edit_kind == Some(kind);
        let pre_snapshot = if coalesce { None } else { Some(self.snapshot()) };

        let mut slots: Vec<(CursorPos, Option<CursorPos>)> =
            std::iter::once((self.cursor, self.selection_anchor)).chain(self.extra_cursors.iter().copied()).collect();
        let mut order: Vec<usize> = (0..slots.len()).collect();
        order.sort_by_key(|&i| {
            let (cursor, anchor) = slots[i];
            let c = self.document.char_index(cursor.line, cursor.col);
            let a = anchor.map(|a| self.document.char_index(a.line, a.col)).unwrap_or(c);
            std::cmp::Reverse(c.max(a))
        });

        self.suppress_undo_boundary = true;
        let mut changed = false;
        for i in order {
            self.cursor = slots[i].0;
            self.selection_anchor = slots[i].1;
            changed |= edit(self);
            slots[i] = (self.cursor, self.selection_anchor);
        }
        self.suppress_undo_boundary = false;

        self.cursor = slots[0].0;
        self.selection_anchor = slots[0].1;
        self.extra_cursors = slots[1..].to_vec();

        if changed {
            if let Some(entry) = pre_snapshot {
                self.undo_stack.push(entry);
                if self.undo_stack.len() > MAX_UNDO_ENTRIES {
                    self.undo_stack.remove(0);
                }
            }
            self.last_edit_kind = Some(kind);
            self.redo_stack.clear();
        }
        changed
    }

    pub fn insert_text(&mut self, text: &str) {
        // A lone, non-newline character is ordinary typing and coalesces
        // with adjacent typing into one undo step; anything else (paste,
        // Tab's 4 spaces, Enter's "\n") always starts a fresh one.
        let kind = if text.chars().count() == 1 && text != "\n" {
            EditKind::Insert
        } else {
            EditKind::Other
        };
        if self.extra_cursors.is_empty() {
            self.record_undo_boundary(kind);
            self.insert_text_body(text);
        } else {
            self.for_each_cursor(kind, |e| {
                e.insert_text_body(text);
                true
            });
        }
    }

    /// `insert_text`'s actual work, undo-boundary-free — called directly for
    /// the single-cursor case (after `insert_text` records the boundary) and
    /// once per cursor from `for_each_cursor` for the multi-cursor case.
    fn insert_text_body(&mut self, text: &str) {
        self.delete_selection();
        // Auto-indent: Enter carries over the current line's leading
        // whitespace, up to wherever the cursor actually sits (so pressing
        // Enter *inside* the indent itself — cursor.col less than the
        // indent's own width — doesn't grab whitespace that the split is
        // about to move onto the new line anyway).
        let owned;
        let text = if text == "\n" {
            owned = format!("\n{}", self.current_line_indent());
            owned.as_str()
        } else {
            text
        };
        let idx = self.document.char_index(self.cursor.line, self.cursor.col);
        self.edit_insert(idx, text);
        let new_idx = idx + text.chars().count();
        self.cursor = self.document.line_col(new_idx).into();
        self.resync_after_edit();
    }

    /// `Enter`, context-aware (roadmap item 16) — like `insert_text("\n")`,
    /// but the new line's indentation is chosen from the surrounding code
    /// instead of just carrying over whatever the current line already has:
    /// one level deeper when the line being split opens a block (a trailing
    /// `{`/`(`/`[`, or a trailing `:` in Python), and — when the cursor sits
    /// directly between a bracket pair typed together (`{|}`) — split into
    /// two lines, the cursor's own one level deeper and the closer dropped
    /// back to the opener's own indent, the shape a finished block is
    /// supposed to end in anyway. `tab_size` is `State::tab_size` — this
    /// struct doesn't otherwise know it (see `EditorState::indent`'s own
    /// parameter for the same reason). The caller is expected to route only
    /// a literal `"\n"` Enter keystroke here — pasted or generated text
    /// containing newlines stays on the plain `insert_text` path, which
    /// doesn't try to guess indentation for text that already has its own.
    pub fn insert_newline_smart(&mut self, tab_size: u8) {
        if self.extra_cursors.is_empty() {
            self.record_undo_boundary(EditKind::Other);
            self.insert_newline_smart_body(tab_size);
        } else {
            self.for_each_cursor(EditKind::Other, |e| {
                e.insert_newline_smart_body(tab_size);
                true
            });
        }
    }

    /// `insert_newline_smart`'s actual work — see `insert_text_body`/
    /// `for_each_cursor` for why this is split out the same way.
    fn insert_newline_smart_body(&mut self, tab_size: u8) {
        self.delete_selection();
        let base_indent = self.current_line_indent();
        let unit = self.indent_unit(tab_size);
        let opener = self.line_prefix_trimmed(self.cursor.line, self.cursor.col).chars().last();
        let opens_bracket = matches!(opener, Some('{') | Some('(') | Some('['));
        let opens_deeper =
            opens_bracket || (opener == Some(':') && self.language == Some(syntax::Language::Python));
        let next_char = self.document.line_char(self.cursor.line, self.cursor.col);
        let pair_split = opens_bracket && next_char.is_some() && next_char == opener.and_then(closer_for);

        let idx = self.document.char_index(self.cursor.line, self.cursor.col);
        let (text, cursor_offset) = if pair_split {
            // `{|}` (or `(|)`/`[|]`) — split into two lines rather than one,
            // so the closer doesn't end up indented a level too deep itself.
            let inserted = format!("\n{base_indent}{unit}\n{base_indent}");
            let offset = 1 + base_indent.chars().count() + unit.chars().count();
            (inserted, offset)
        } else if opens_deeper {
            let inserted = format!("\n{base_indent}{unit}");
            let offset = inserted.chars().count();
            (inserted, offset)
        } else {
            let inserted = format!("\n{base_indent}");
            let offset = inserted.chars().count();
            (inserted, offset)
        };
        self.edit_insert(idx, &text);
        let new_idx = idx + cursor_offset;
        self.cursor = self.document.line_col(new_idx).into();
        self.resync_after_edit();
    }

    /// The line's own text from its start up to (not including) `col`,
    /// right-trimmed of trailing spaces/tabs — used to tell "this line looks
    /// like it's opening a block" apart from trailing whitespace before the
    /// cursor throwing that off.
    fn line_prefix_trimmed(&self, line: usize, col: usize) -> String {
        let text: String = (0..col).filter_map(|c| self.document.line_char(line, c)).collect();
        text.trim_end().to_string()
    }

    /// Whether every character on `self.cursor`'s line before the cursor
    /// itself is a space or tab — i.e. the cursor is sitting in what is, so
    /// far, pure leading indentation. Used to gate the closing-bracket
    /// smart-dedent below to only a bracket typed as the first real
    /// character on its line, not one appearing mid-expression (`foo())`).
    fn cursor_line_is_blank_before_cursor(&self) -> bool {
        (0..self.cursor.col).all(|c| matches!(self.document.line_char(self.cursor.line, c), Some(' ') | Some('\t')))
    }

    /// After a lone closing bracket has just been typed at `self.cursor`
    /// (immediately following it), rewrites that line's leading whitespace
    /// to match its matching opener's own line indent — so `{` + Enter + `}`
    /// lands the closer flush with the `{` line rather than at whatever
    /// (one-level-deeper) indent `insert_newline_smart_body` guessed before
    /// it could know a closer was coming. A silent no-op if the bracket has
    /// no matching opener (unbalanced code) or the indent already matches.
    fn dedent_closer_to_opener(&mut self) {
        let idx = self.document.char_index(self.cursor.line, self.cursor.col);
        let Some((open_idx, _)) = bracket::matching_bracket_pair(self.document.text(), &self.highlights, idx) else {
            return;
        };
        let opener_line = self.document.line_col(open_idx).0;
        if opener_line == self.cursor.line {
            return;
        }
        let target_col = self.line_indent_col(opener_line);
        let target: String = (0..target_col).filter_map(|c| self.document.line_char(opener_line, c)).collect();
        let current_col = self.line_indent_col(self.cursor.line);
        let current: String = (0..current_col).filter_map(|c| self.document.line_char(self.cursor.line, c)).collect();
        if current == target {
            return;
        }
        let line_start = self.document.char_index(self.cursor.line, 0);
        self.edit_remove(line_start..line_start + current_col);
        self.edit_insert(line_start, &target);
        let delta = target.chars().count() as i32 - current_col as i32;
        self.shift_cols_after_edit(self.cursor.line, 0, delta);
        self.resync_after_edit();
    }

    /// A single live keystroke's character — auto-pairing-aware, unlike
    /// `insert_text` (which stays a literal insert for paste and generated
    /// text like Enter/Tab). Three cases, checked in order:
    ///
    /// 1. No selection, and `ch` is a closing bracket or quote sitting right
    ///    where the cursor already is (i.e. one this same auto-pairing just
    ///    inserted): step over it instead of typing a second one, so closing
    ///    a pair never needs deleting the auto-inserted half first.
    /// 2. `ch` opens a pair (`(`, `[`, `{`, or a quote): pair it — wrapping
    ///    the selection if there is one, else inserting both halves with the
    ///    cursor left in between.
    /// 3. Anything else: ordinary typing.
    pub fn type_char(&mut self, ch: char) {
        if self.extra_cursors.is_empty() {
            self.type_char_body(ch);
        } else {
            self.for_each_cursor(EditKind::Insert, |e| {
                e.type_char_body(ch);
                true
            });
        }
    }

    /// `type_char`'s actual work — see `for_each_cursor`/`insert_text_body`
    /// for why this is split out. Unlike `insert_text_body`, this still
    /// calls `record_undo_boundary` itself for the plain-typing fallback
    /// (rather than leaving it to a dispatching wrapper): the skip-over and
    /// auto-pair branches above it either touch no undo-relevant state at
    /// all or already record their own via `insert_pair`, and this has to
    /// match `insert_text`'s calling convention on those, so it can't just
    /// forward to the public `insert_text` (which would re-check
    /// `extra_cursors` and, called from inside `for_each_cursor`'s own loop,
    /// recurse into a second, nested multi-cursor pass).
    fn type_char_body(&mut self, ch: char) {
        if self.selection().is_none() {
            let next = self.document.line_char(self.cursor.line, self.cursor.col);
            if next == Some(ch) && is_closer(ch) {
                self.move_cursor(Direction::Right, false);
                return;
            }
        }
        if let Some(closer) = closer_for(ch) {
            self.insert_pair(ch, closer);
            return;
        }
        // Smart dedent (roadmap item 16): a closing bracket typed as the
        // first real character on its line snaps that line's indent back to
        // match its opener — see `dedent_closer_to_opener`'s own doc
        // comment. Quotes are deliberately excluded (`is_closer` also
        // matches those): they close themselves rather than an indent-
        // relevant block, so `matches!` here checks the three bracket kinds
        // directly instead of reusing `is_closer`.
        if matches!(ch, ')' | ']' | '}') && self.selection().is_none() && self.cursor_line_is_blank_before_cursor() {
            self.record_undo_boundary(EditKind::Insert);
            self.insert_text_body(&ch.to_string());
            self.dedent_closer_to_opener();
            return;
        }
        self.record_undo_boundary(EditKind::Insert);
        self.insert_text_body(&ch.to_string());
    }

    /// The actual insert behind `type_char`'s pairing case: wraps the
    /// selection in `open`/`close` if there is one (keeping it selected,
    /// around the same original text, not the new brackets), otherwise
    /// inserts both chars at the cursor and leaves the cursor between them.
    fn insert_pair(&mut self, open: char, close: char) {
        let Some((start, end)) = self.selection() else {
            // A lone paired insert coalesces with adjacent typing, same as
            // any other single character — see `insert_text`.
            self.record_undo_boundary(EditKind::Insert);
            let idx = self.document.char_index(self.cursor.line, self.cursor.col);
            self.edit_insert(idx, &format!("{open}{close}"));
            self.cursor = self.document.line_col(idx + 1).into();
            self.resync_after_edit();
            return;
        };
        self.record_undo_boundary(EditKind::Other);
        // Insert the closer first: `start < end`, so inserting there first
        // doesn't shift `start` out from under the second insert. Inserting
        // the opener second then pushes both the closer and the wrapped text
        // right by one, landing the closer at `end + 1` — exactly past the
        // (now-shifted) originally-selected text.
        self.edit_insert(end, &close.to_string());
        self.edit_insert(start, &open.to_string());
        let open_line = self.document.line_col(start).0;
        self.selection_anchor = Some(self.document.line_col(start + 1).into());
        self.cursor = self.document.line_col(end + 1).into();
        self.resync_after_edit();
        // `resync_after_edit`'s own check only sees `cursor.line` (the
        // closer's line); a multi-line wrap grows the opener's line too.
        self.note_line_length(open_line);
    }

    /// The run of leading spaces/tabs on `self.cursor.line`, capped at
    /// `self.cursor.col` — see `insert_text`'s Enter handling.
    fn current_line_indent(&self) -> String {
        let indent_col = self.line_indent_col(self.cursor.line).min(self.cursor.col);
        (0..indent_col)
            .filter_map(|col| self.document.line_char(self.cursor.line, col))
            .collect()
    }

    /// How many leading space/tab chars `line` starts with.
    pub(super) fn line_indent_col(&self, line: usize) -> usize {
        let len = self.document.line_len_chars(line);
        let mut col = 0;
        while col < len && matches!(self.document.line_char(line, col), Some(' ') | Some('\t')) {
            col += 1;
        }
        col
    }

    /// Whether `line` has `token` starting exactly at `col`.
    pub(super) fn line_starts_with_at(&self, line: usize, col: usize, token: &str) -> bool {
        token.chars().enumerate().all(|(i, c)| self.document.line_char(line, col + i) == Some(c))
    }

    /// The (inclusive) line range a block operation — indent, dedent,
    /// toggle-comment — should act on: every line the selection touches, or
    /// just the cursor's own line with no selection.
    pub(super) fn selection_line_range(&self) -> (usize, usize) {
        match self.selection() {
            Some((start, end)) => (
                self.document.line_col(start).0,
                self.document.line_col(end.saturating_sub(1).max(start)).0,
            ),
            None => (self.cursor.line, self.cursor.line),
        }
    }

    /// Slides `cursor` and `selection_anchor` when they sit on `line` at or
    /// after `at_col`, following an edit that inserted (`delta > 0`) or
    /// removed (`delta < 0`) `delta.abs()` chars starting at that column.
    ///
    /// Both are stored as `(line, col)`, not absolute char indices, so —
    /// unlike `shift_highlights` — nothing keeps them in step with an edit
    /// automatically. Every block-editing method that mutates a line out
    /// from under a possibly-stored column has to do this by hand.
    pub(super) fn shift_cols_after_edit(&mut self, line: usize, at_col: usize, delta: i32) {
        let shift = |col: usize| -> usize {
            if col >= at_col {
                (col as i32 + delta).max(at_col as i32) as usize
            } else {
                col
            }
        };
        if self.cursor.line == line {
            self.cursor.col = shift(self.cursor.col);
        }
        if let Some(anchor) = self.selection_anchor.as_mut()
            && anchor.line == line
        {
            anchor.col = shift(anchor.col);
        }
    }

    /// `Tab`. Block-indents every line touched by an active selection
    /// (inserting `tab_size` spaces at each line's start), even a
    /// single-line one; with no selection at all, behaves like plain typing
    /// and inserts `tab_size` spaces at the cursor. Without the selection
    /// branch, Tab used to *replace* whatever was selected with the indent —
    /// a quietly destructive shortcut for something that should only ever
    /// indent.
    pub fn indent(&mut self, tab_size: u8) {
        let indent = self.indent_unit(tab_size);
        if self.selection().is_none() {
            self.insert_text(&indent);
            return;
        }
        let (start_line, end_line) = self.selection_line_range();
        self.record_undo_boundary(EditKind::Other);
        for line in start_line..=end_line {
            let at = self.document.char_index(line, 0);
            self.edit_insert(at, &indent);
            self.shift_cols_after_edit(line, 0, indent.chars().count() as i32);
            self.note_line_length(line);
        }
        self.resync_after_edit();
    }

    /// `Shift+Tab`. Removes up to one indent level (a leading tab, or up to
    /// `tab_size` leading spaces) from the start of every line the selection
    /// spans, or just the cursor's line with no selection. `false` if no
    /// targeted line had any leading whitespace to remove, in which case
    /// nothing happened — same no-op-must-not-touch-undo shape as
    /// `backspace`/`delete_forward`.
    pub fn dedent(&mut self, tab_size: u8) -> bool {
        let tab_size = self.indent_width(tab_size) as usize;
        let (start_line, end_line) = self.selection_line_range();
        let removals: Vec<(usize, usize)> = (start_line..=end_line)
            .filter_map(|line| {
                let len = self.document.line_len_chars(line);
                if len > 0 && self.document.line_char(line, 0) == Some('\t') {
                    return Some((line, 1));
                }
                let mut n = 0;
                while n < tab_size && n < len && self.document.line_char(line, n) == Some(' ') {
                    n += 1;
                }
                (n > 0).then_some((line, n))
            })
            .collect();
        if removals.is_empty() {
            return false;
        }
        self.record_undo_boundary(EditKind::Other);
        for (line, n) in removals {
            let start = self.document.char_index(line, 0);
            self.edit_remove(start..start + n);
            self.shift_cols_after_edit(line, 0, -(n as i32));
        }
        self.resync_after_edit();
        true
    }

    /// `Ctrl+/`. Toggles a line comment on every line the selection spans (or
    /// just the cursor's line with no selection): uncomments every targeted
    /// line if all of them (ignoring blanks) are already commented; otherwise
    /// comments whichever targeted lines aren't already, leaving any that
    /// are alone (so a block with mixed comment state converges to fully
    /// commented in one step, rather than double-commenting a line that
    /// already had a marker). `false` if the language has no line-comment
    /// syntax, or every targeted line is blank, in which case nothing
    /// happened.
    ///
    /// Comments are inserted at each line's own indent column rather than a
    /// single column shared by the whole block, so a block with mixed
    /// indentation ends up with mixed comment columns too — simpler than
    /// hunting for the block's minimum indent, at the cost of the comments
    /// not lining up visually the way some editors' does.
    pub fn toggle_comment(&mut self) -> bool {
        let Some(token) = self.language.and_then(syntax::Language::line_comment) else {
            return false;
        };
        let (start_line, end_line) = self.selection_line_range();
        let mut any_content = false;
        let all_commented = (start_line..=end_line).all(|line| {
            let indent = self.line_indent_col(line);
            if indent >= self.document.line_len_chars(line) {
                true
            } else {
                any_content = true;
                self.line_starts_with_at(line, indent, token)
            }
        });
        if !any_content {
            return false;
        }
        self.record_undo_boundary(EditKind::Other);
        for line in start_line..=end_line {
            let len = self.document.line_len_chars(line);
            let indent = self.line_indent_col(line);
            if indent >= len {
                continue;
            }
            if all_commented {
                let mut remove_len = token.chars().count();
                if self.document.line_char(line, indent + remove_len) == Some(' ') {
                    remove_len += 1;
                }
                let start = self.document.char_index(line, indent);
                self.edit_remove(start..start + remove_len);
                self.shift_cols_after_edit(line, indent, -(remove_len as i32));
            } else if !self.line_starts_with_at(line, indent, token) {
                // A block with mixed comment state (some lines already
                // commented, some not) only comments the lines that need it
                // — otherwise an already-commented line in the selection
                // would double up (`// // like this`) instead of being left
                // alone.
                let at = self.document.char_index(line, indent);
                let inserted = format!("{token} ");
                let inserted_len = inserted.chars().count() as i32;
                self.edit_insert(at, &inserted);
                self.shift_cols_after_edit(line, indent, inserted_len);
                self.note_line_length(line);
            }
        }
        self.resync_after_edit();
        true
    }

    /// "Organize Imports" (roadmap item 14) — every contiguous run of
    /// import/use statements in the buffer (a blank line ends a run, so
    /// deliberately blank-separated groups — std vs. external crates, say —
    /// each get sorted independently rather than merged into one) gets its
    /// lines sorted alphabetically, case-insensitively, with any exact
    /// duplicate line dropped. `false` if the language has no import syntax
    /// this recognizes (`is_import_line` always says no), or every run it
    /// found was already sorted with no duplicates, in which case nothing
    /// happened.
    pub fn organize_imports(&mut self) -> bool {
        let Some(language) = self.language else {
            return false;
        };
        let total_lines = self.document.line_count();
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut run_start: Option<usize> = None;
        for line in 0..total_lines {
            let is_import = is_import_line(language, self.document.line_text(line).trim());
            match (is_import, run_start) {
                (true, None) => run_start = Some(line),
                (false, Some(start)) => {
                    if line - start >= 2 {
                        runs.push((start, line - 1));
                    }
                    run_start = None;
                }
                _ => {}
            }
        }
        if let Some(start) = run_start
            && total_lines - start >= 2
        {
            runs.push((start, total_lines - 1));
        }
        if runs.is_empty() {
            return false;
        }

        // Applied last-run-first so an earlier run's own line numbers stay
        // valid as a later run's edit shrinks (a dropped duplicate) or
        // leaves unchanged the line count below it — same reasoning
        // `revert_lines` gives for its own descending order.
        let mut changed = false;
        for &(start, end) in runs.iter().rev() {
            let mut lines: Vec<String> = (start..=end)
                .map(|l| self.document.line_text(l).trim_end_matches(['\n', '\r']).to_string())
                .collect();
            let original = lines.clone();
            lines.sort_by_key(|a| a.to_ascii_lowercase());
            lines.dedup();
            if lines == original {
                continue;
            }
            if !changed {
                self.record_undo_boundary(EditKind::Other);
            }
            changed = true;
            let range_start = self.document.char_index(start, 0);
            let range_end = self.document.char_index(end, self.document.line_len_chars(end));
            self.edit_remove(range_start..range_end);
            self.edit_insert(range_start, &lines.join("\n"));
        }
        if changed {
            let landing_line = runs[0].0.min(self.document.line_count().saturating_sub(1));
            self.cursor = self.document.line_col(self.document.char_index(landing_line, 0)).into();
            self.resync_after_edit();
            self.recompute_max_line_chars();
        }
        changed
    }

    /// A quick-fix (roadmap item 14) for every current diagnostic that reads
    /// as "this import is unused" (see `is_unused_import_message`) *and*
    /// whose own line actually parses as an import statement — the second
    /// check is what keeps a same-shaped-but-different diagnostic (several
    /// servers word "unused import" and "unused local variable" almost
    /// identically) from ever deleting a line that isn't really an import.
    /// Deletes every matching line as one undo step. `false` if nothing
    /// matched, in which case nothing happened.
    pub fn remove_unused_imports(&mut self) -> bool {
        let Some(language) = self.language else {
            return false;
        };
        let mut lines: Vec<usize> = self
            .diagnostics
            .iter()
            .filter(|d| is_unused_import_message(&d.message))
            .map(|d| d.start.line)
            .filter(|&line| is_import_line(language, self.document.line_text(line).trim()))
            .collect();
        lines.sort_unstable();
        lines.dedup();
        if lines.is_empty() {
            return false;
        }

        self.record_undo_boundary(EditKind::Other);
        for &line in lines.iter().rev() {
            let range = self.document.line_char_range_with_terminator(line);
            self.edit_remove(range);
        }
        let landing_line = lines[0].min(self.document.line_count().saturating_sub(1));
        self.cursor = self.document.line_col(self.document.char_index(landing_line, 0)).into();
        self.resync_after_edit();
        self.recompute_max_line_chars();
        true
    }

    /// `Backspace`. `false` if there was nothing to delete, in which case
    /// nothing at all happened — see the guard below.
    pub fn backspace(&mut self) -> bool {
        if !self.extra_cursors.is_empty() {
            return self.for_each_cursor(EditKind::Delete, |e| e.backspace_body());
        }
        let idx = self.document.char_index(self.cursor.line, self.cursor.col);
        // An inert keystroke must not touch the undo history.
        // `record_undo_boundary` unconditionally clears the redo stack and
        // can push a snapshot, so backspacing at the very start of the buffer
        // used to throw away a pending redo *and* leave a phantom entry that
        // made the next Ctrl+Z appear to do nothing.
        if idx == 0 && self.selection().is_none() {
            return false;
        }
        self.record_undo_boundary(EditKind::Delete);
        self.backspace_body()
    }

    /// `backspace`'s actual work, undo-boundary-free and re-checking the
    /// "nothing to delete" guard itself — needed standalone for the
    /// multi-cursor case, where each cursor's own outcome (not just the
    /// primary's) decides whether `for_each_cursor` records an undo step at
    /// all. See `insert_text_body`/`for_each_cursor` for the same split.
    fn backspace_body(&mut self) -> bool {
        let idx = self.document.char_index(self.cursor.line, self.cursor.col);
        if idx == 0 && self.selection().is_none() {
            return false;
        }
        if self.delete_selection() {
            self.resync_after_edit();
            return true;
        }
        // CRLF-atomic, so backspacing at the start of a line takes the whole
        // terminator rather than leaving an orphaned `\r` behind.
        let prev = self.document.prev_char_index(idx);
        self.edit_remove(prev..idx);
        self.cursor = self.document.line_col(prev).into();
        self.resync_after_edit();
        true
    }

    /// `Delete`. `false` if there was nothing to delete — see `backspace`.
    pub fn delete_forward(&mut self) -> bool {
        if !self.extra_cursors.is_empty() {
            return self.for_each_cursor(EditKind::Delete, |e| e.delete_forward_body());
        }
        let idx = self.document.char_index(self.cursor.line, self.cursor.col);
        if idx >= self.document.text().len_chars() && self.selection().is_none() {
            return false;
        }
        self.record_undo_boundary(EditKind::Delete);
        self.delete_forward_body()
    }

    /// `delete_forward`'s actual work — see `backspace_body`.
    fn delete_forward_body(&mut self) -> bool {
        let idx = self.document.char_index(self.cursor.line, self.cursor.col);
        if idx >= self.document.text().len_chars() && self.selection().is_none() {
            return false;
        }
        if self.delete_selection() {
            self.resync_after_edit();
            return true;
        }
        let next = self.document.next_char_index(idx);
        self.edit_remove(idx..next);
        self.cursor = self.document.line_col(idx).into();
        self.resync_after_edit();
        true
    }

    /// `Ctrl+Z`. `false` if there was nothing left to undo.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let entry = self.snapshot();
        self.redo_stack.push(entry);
        self.restore(prev);
        true
    }

    /// `Ctrl+Shift+Z` / `Ctrl+Y`. `false` if there was nothing left to redo.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let entry = self.snapshot();
        self.undo_stack.push(entry);
        self.restore(next);
        true
    }

    /// The current buffer + cursor as an undo/redo entry.
    fn snapshot(&self) -> UndoSnapshot {
        UndoSnapshot {
            document: self.document.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
            revision: self.revision,
            highlights: self.highlights.clone(),
            bracket_depths: self.bracket_depths.clone(),
        }
    }

    /// Puts `snapshot` back, shared by `undo` and `redo`.
    ///
    /// The dirty flag is recomputed rather than restored: `snapshot.document`
    /// carries whatever `dirty` was set when it was taken, and for any
    /// snapshot predating a save that is `false` — so undoing across a save
    /// point used to leave the tab claiming "no unsaved changes" while the
    /// buffer and the file on disk disagreed, with no modified dot to warn
    /// anyone. Comparing revisions gets it exactly right in both directions:
    /// undoing back to precisely the saved revision really is clean.
    fn restore(&mut self, snapshot: UndoSnapshot) {
        // Undo steps through the text, not through encoding choices.
        let mut document = snapshot.document;
        document.copy_encoding(&self.document);
        self.document = document;
        self.buffer_replaced();
        self.cursor = snapshot.cursor;
        self.selection_anchor = snapshot.selection_anchor;
        self.revision = snapshot.revision;
        // The snapshot's spans already include whatever semantic tokens
        // were showing then; fresh ones are asked for once this settles.
        self.base_highlights = snapshot.highlights.clone();
        self.highlights = snapshot.highlights;
        self.semantic = Rc::new(SemanticOverlay::default());
        // Line numbers can be anywhere now; the ranges are recomputed when
        // this settles.
        self.unfold_all();
        self.bracket_depths = snapshot.bracket_depths;
        self.document.set_dirty(self.revision != self.saved_revision);
        self.last_edit_kind = None;
        // `UndoSnapshot` doesn't carry `extra_cursors` (multi-cursor state
        // is a live editing convenience, not part of the document history a
        // `Ctrl+Z` is meant to step through) — clearing it here rather than
        // leaving stale positions around that may no longer even fit the
        // just-restored buffer.
        self.extra_cursors.clear();
        self.resync_after_edit();
        // The whole buffer just changed out from under the grow-only
        // tracking `resync_after_edit` did above (via whatever line the
        // cursor happens to land on) — an infrequent, discrete action, so a
        // full accurate rescan here costs nothing worth avoiding.
        self.recompute_max_line_chars();
    }

    /// Writes the buffer to disk, and on success records the revision that
    /// went out so `undo`/`redo` can tell whether a later state matches it.
    /// Errors propagate untouched, same as `Document::save`.
    pub fn save(&mut self) -> std::io::Result<()> {
        self.document.save()?;
        self.saved_revision = self.revision;
        self.disk = super::disk::DiskBase::current(&self.document);
        self.disk_conflict_notified = false;
        Ok(())
    }
}
