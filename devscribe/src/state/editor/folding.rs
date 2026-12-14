//! Code folding: which line ranges can fold (`fold_ranges`, from the syntax
//! tree), which are folded (`folded`), and the hidden lines that follow
//! from that (`hidden`), which the canvas skips when laying out rows.

use super::*;

impl EditorState {
    /// Fold ranges for the current text, computed on this thread — for the
    /// first load and for `reparse_now`. Settled edits get theirs from the
    /// background `HighlightJob` instead.
    pub(super) fn compute_fold_ranges_now(&mut self) {
        let ranges = match (&self.tree, self.language) {
            (Some(tree), _) => outline::fold_ranges(tree, self.document.text()),
            (None, Some(_)) => outline::indent_fold_ranges(self.document.text()),
            (None, None) => Vec::new(),
        };
        self.set_fold_ranges(ranges);
    }

    /// New fold ranges for the current text. A folded range whose start line
    /// still starts one keeps its fold (taking the new end); one that no
    /// longer exists is unfolded.
    pub fn set_fold_ranges(&mut self, ranges: Vec<(usize, usize)>) {
        if !self.folded.is_empty() {
            let folded = Rc::make_mut(&mut self.folded);
            folded.retain(|start, end| match ranges.binary_search_by_key(start, |&(s, _)| s) {
                Ok(i) => {
                    *end = ranges[i].1;
                    true
                }
                Err(_) => false,
            });
            self.recompute_hidden();
        }
        self.fold_ranges = Rc::new(ranges);
    }

    /// The range starting on `line`, if one does.
    pub fn fold_range_at(&self, line: usize) -> Option<(usize, usize)> {
        self.fold_ranges
            .binary_search_by_key(&line, |&(start, _)| start)
            .ok()
            .map(|i| self.fold_ranges[i])
    }

    /// Folds or unfolds the range starting on `line` (the gutter chevron).
    pub fn toggle_fold(&mut self, line: usize) -> bool {
        if Rc::make_mut(&mut self.folded).remove(&line).is_some() {
            self.recompute_hidden();
            return true;
        }
        match self.fold_range_at(line) {
            Some((start, end)) => {
                Rc::make_mut(&mut self.folded).insert(start, end);
                self.recompute_hidden();
                self.keep_cursor_visible();
                true
            }
            None => false,
        }
    }

    /// `Ctrl+Shift+[`: folds the innermost unfolded range around the caret.
    pub fn fold_at_cursor(&mut self) -> bool {
        let line = self.cursor.line;
        let innermost = self
            .fold_ranges
            .iter()
            .filter(|&&(start, end)| start <= line && line <= end && !self.folded.contains_key(&start))
            .max_by_key(|&&(start, _)| start)
            .copied();
        let Some((start, end)) = innermost else {
            return false;
        };
        Rc::make_mut(&mut self.folded).insert(start, end);
        self.recompute_hidden();
        self.keep_cursor_visible();
        true
    }

    /// `Ctrl+Shift+]`: unfolds the innermost folded range on the caret's
    /// line (it can only be one starting there: hidden lines hold no caret).
    pub fn unfold_at_cursor(&mut self) -> bool {
        let line = self.cursor.line;
        let innermost = self
            .folded
            .iter()
            .filter(|&(&start, &end)| start <= line && line <= end)
            .map(|(&start, _)| start)
            .max();
        match innermost {
            Some(start) => {
                Rc::make_mut(&mut self.folded).remove(&start);
                self.recompute_hidden();
                true
            }
            None => false,
        }
    }

    pub fn fold_all(&mut self) {
        self.folded = Rc::new(self.fold_ranges.iter().copied().collect());
        self.recompute_hidden();
        self.keep_cursor_visible();
    }

    pub fn unfold_all(&mut self) {
        if !self.folded.is_empty() {
            self.folded = Rc::new(BTreeMap::new());
            self.recompute_hidden();
        }
    }

    /// Whether `line` is inside a folded range (not its first line).
    pub fn is_line_hidden(&self, line: usize) -> bool {
        hidden_range_index(&self.hidden, line).is_some()
    }

    /// Unfolds whatever hides `line`, so a jump there (Find, Go to Line, a
    /// definition, undo) can show it. `true` if anything unfolded.
    pub fn reveal_line(&mut self, line: usize) -> bool {
        if !self.is_line_hidden(line) {
            return false;
        }
        Rc::make_mut(&mut self.folded).retain(|&start, &mut end| !(start < line && line <= end));
        self.recompute_hidden();
        true
    }

    /// After folding, a caret left on a hidden line moves up to the fold's
    /// first line.
    fn keep_cursor_visible(&mut self) {
        if let Some(i) = hidden_range_index(&self.hidden, self.cursor.line) {
            let header = self.hidden[i].0 - 1;
            self.cursor.line = header;
            self.cursor.col = self.cursor.col.min(self.document.line_len_chars(header));
            self.selection_anchor = None;
        }
    }

    /// Where `move_cursor` lands when a step would put the caret on a
    /// hidden line: past the fold going forward, onto its first line going
    /// back.
    pub(super) fn skip_hidden_line(&self, line: usize, forward: bool) -> Option<usize> {
        let i = hidden_range_index(&self.hidden, line)?;
        let (first_hidden, last_hidden) = self.hidden[i];
        Some(if forward && last_hidden + 1 < self.document.line_count() {
            last_hidden + 1
        } else {
            first_hidden - 1
        })
    }

    /// Rebuilds `hidden` from `folded`: each fold hides the lines after its
    /// first, and a fold inside another folded one adds nothing.
    fn recompute_hidden(&mut self) {
        let mut hidden: Vec<(usize, usize)> = Vec::new();
        for (&start, &end) in self.folded.iter() {
            let (first, last) = (start + 1, end);
            if first > last {
                continue;
            }
            match hidden.last_mut() {
                Some(prev) if first <= prev.1 + 1 => prev.1 = prev.1.max(last),
                _ => hidden.push((first, last)),
            }
        }
        self.hidden = Rc::new(hidden);
    }

    /// Keeps folds on their lines across an edit from line `first` to line
    /// `last` (before the edit) that changes the line count by `delta`.
    /// Must run before the buffer changes. A fold whose hidden lines the
    /// edit touches is unfolded — the text it was hiding is changing — as is
    /// one whose header line gains or loses a line break.
    pub(super) fn shift_folds_for_edit(&mut self, first: usize, last: usize, delta: isize) {
        let shift = |line: usize| line.saturating_add_signed(delta);
        if !self.fold_ranges.is_empty() {
            let ranges = Rc::make_mut(&mut self.fold_ranges);
            for range in ranges.iter_mut() {
                if range.0 > last {
                    *range = (shift(range.0), shift(range.1));
                } else if range.1 >= first {
                    range.1 = shift(range.1).max(range.0);
                }
            }
            ranges.retain(|&(start, end)| end > start);
        }
        if self.folded.is_empty() {
            return;
        }
        let shifted: BTreeMap<usize, usize> = self
            .folded
            .iter()
            .filter_map(|(&start, &end)| {
                if first > end {
                    Some((start, end))
                } else if last < start {
                    Some((shift(start), shift(end)))
                } else if first == start && last == start && delta == 0 {
                    // Typing on the header line itself.
                    Some((start, end))
                } else {
                    None
                }
            })
            .collect();
        self.folded = Rc::new(shifted);
        self.recompute_hidden();
    }
}

/// The index of the range in `hidden` (sorted, disjoint, inclusive) that
/// contains `line`.
pub fn hidden_range_index(hidden: &[(usize, usize)], line: usize) -> Option<usize> {
    let i = hidden.partition_point(|&(_, last)| last < line);
    (i < hidden.len() && hidden[i].0 <= line).then_some(i)
}
