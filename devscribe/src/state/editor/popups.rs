//! Completion, snippet, hover, peek and signature-help popups on `EditorState`.

use super::*;

impl EditorState {
    /// Whether a completion response is currently being tracked — `true`
    /// exactly when there's a `completions_all` to `refilter_completions`
    /// against, whether or not `completions` itself has anything to show
    /// right now (see `completions_all`'s doc for why those can differ).
    pub fn completions_active(&self) -> bool {
        self.completions_all.is_some()
    }

    /// Closes the completion popup and discards the last LSP response's
    /// full item list — every action that invalidates "what's on screen
    /// still matches what's in the buffer" (a click, a cursor move, an
    /// undo, ...) calls this rather than just clearing `completions`, so a
    /// stale `completions_all` can't outlive the popup it was filtered for.
    pub fn close_completions(&mut self) {
        self.completions = None;
        self.completions_all = None;
        self.completion_sources.clear();
        self.completion_selected = 0;
        self.completion_selected_at = Instant::now();
    }

    /// Dismisses the current ghost-text suggestion, if any — called
    /// unconditionally from `mark_edited` (any edit invalidates it) and from
    /// `Message::DismissGhostCompletion` (Escape, while one is showing).
    pub fn close_ghost_completion(&mut self) {
        self.ghost_completion = None;
    }

    /// Stores a freshly arrived LSP completion response and immediately
    /// filters it against whatever's already been typed since the anchor —
    /// a slow response can land after the user kept typing past the
    /// trigger, so this can't just show the raw list. An empty response
    /// closes the popup outright rather than showing nothing to select.
    pub fn set_completions(&mut self, items: Vec<CompletionItem>) {
        if items.is_empty() {
            self.close_completions();
            return;
        }
        self.completions_all = Some(items);
        self.refilter_completions();
    }

    /// Completions were asked for from these servers. What the others had is
    /// for an earlier position.
    pub fn expect_completions_from(&mut self, servers: Vec<lsp::LspLanguage>) {
        self.completion_sources.retain(|server, _| servers.contains(server));
    }

    /// `set_completions` for one of several servers.
    pub fn add_completions(&mut self, server: lsp::LspLanguage, items: Vec<CompletionItem>) {
        let picked = (self.completion_selected > 0)
            .then(|| Some(self.completions.as_ref()?.get(self.completion_selected)?.label.clone()))
            .flatten();
        self.completion_sources.insert(server, items);
        let all: Vec<CompletionItem> = self.completion_sources.values().flatten().cloned().collect();
        let sources = std::mem::take(&mut self.completion_sources);
        self.set_completions(all);
        self.completion_sources = sources;
        // An entry the user already moved to stays selected.
        if let Some(picked) = picked
            && let Some(at) = self.completions.as_ref().and_then(|items| items.iter().position(|item| item.label == picked))
        {
            self.completion_selected = at;
        }
    }

    /// The column where the text `item` replaces starts, if that's before
    /// the cursor on its line.
    fn completion_start(&self, item: &CompletionItem) -> Option<usize> {
        let start = match lsp::completion_edit(item) {
            Some((range, _)) if range.start.line as usize == self.cursor.line => {
                utf16_col_to_char_col(&self.document.line_text(self.cursor.line), range.start.character as usize)
            }
            _ => self.completion_anchor.col,
        };
        (start <= self.cursor.col).then_some(start)
    }

    /// Replaces what's been typed with `item`.
    pub fn accept_completion(&mut self, item: &CompletionItem, tab_size: u8) {
        use lsp::InsertTextFormat;
        let requested = self.completion_requested;
        let line = self.cursor.line;
        let line_text = self.document.line_text(line);
        let edit = lsp::completion_edit(item);
        // An entry can also replace text after the cursor, like the closing
        // quote that was added with the opening one.
        let after = edit
            .filter(|(range, _)| range.end.line as usize == line && requested.line == line)
            .map_or(0, |(range, _)| utf16_col_to_char_col(&line_text, range.end.character as usize).saturating_sub(requested.col));
        let end = (self.cursor.col + after).min(self.document.line_len_chars(line));
        let start_col = self.completion_start(item);
        self.close_completions();
        // One undo step brings back what was typed.
        self.record_undo_boundary(EditKind::Other);
        self.suppress_undo_boundary = true;
        if let Some(col) = start_col {
            let start = self.document.char_index(line, col);
            // `edit_remove`, not `document.remove`: accepting a completion is
            // an edit like any other, and its highlight spans have to slide
            // with it.
            let end = self.document.char_index(line, end);
            self.edit_remove(start..end);
            self.cursor = self.document.line_col(start).into();
        }
        let start = self.document.char_index(self.cursor.line, self.cursor.col);
        let raw = edit.map(|(_, text)| text).or(item.insert_text.as_deref()).unwrap_or(item.label.as_str());
        // Snippets (`fn ${1:name}(${2:args}) {\n    $0\n}` and the like) need
        // their `$`-placeholder syntax parsed out before insertion —
        // inserting `raw` verbatim would put the literal dollar-sign syntax
        // in the buffer. Plain-text items (`insert_text_format` unset or
        // `PlainText`) just insert as-is.
        if item.insert_text_format == Some(InsertTextFormat::SNIPPET) {
            // Its lines are indented with tabs, from the first column.
            let indent: String = line_text.chars().take(self.cursor.col).take_while(|c| matches!(c, ' ' | '\t')).collect();
            let raw = raw.replace('\n', &format!("\n{indent}")).replace('\t', &self.indent_unit(tab_size));
            let parsed = crate::snippet::parse(&raw);
            self.insert_text(&parsed.text);
            let stops = parsed.tab_stops.into_iter().map(|s| (start + s.range.0, start + s.range.1)).collect();
            self.begin_snippet(stops);
        } else if completion_wants_parens(item, raw, self) {
            // blink.cmp's `auto_brackets`: a function or method lands as
            // `name()` with the cursor between the parens, ready for
            // arguments.
            self.insert_text(&format!("{raw}()"));
            self.cursor.col -= 1;
        } else {
            self.insert_text(raw);
        }
        self.suppress_undo_boundary = false;
    }

    /// Replaces the problems `server` reported, leaving other servers' alone.
    pub fn set_server_diagnostics(&mut self, server: lsp::LspLanguage, diagnostics: Vec<lsp::Diagnostic>) {
        if diagnostics.is_empty() {
            self.lsp_diagnostics.remove(&server);
        } else {
            self.lsp_diagnostics.insert(server, diagnostics);
        }
        self.merge_diagnostics();
    }

    /// Replaces the problems the file's own checker found.
    pub fn set_check_diagnostics(&mut self, diagnostics: Vec<lsp::Diagnostic>) {
        self.check_diagnostics = diagnostics;
        self.merge_diagnostics();
    }

    pub fn clear_server_diagnostics(&mut self) {
        self.lsp_diagnostics.clear();
        self.merge_diagnostics();
    }

    fn merge_diagnostics(&mut self) {
        let all = self.lsp_diagnostics.values().flatten().chain(&self.check_diagnostics).cloned().collect();
        self.diagnostics = Rc::new(convert_diagnostics(&self.document, all));
    }

    /// Re-scores `completions_all` against whatever's been typed since
    /// `completion_anchor` (fuzzy-matched against each item's
    /// `filter_text`, falling back to its `label`) and replaces
    /// `completions` with the result, best match first. A no-op if there's
    /// no response being tracked (`completions_active()` is `false`) —
    /// callers don't need to check that themselves first.
    ///
    /// Called after every keystroke while a completion session is active,
    /// so typing narrows the popup instead of just closing it (the
    /// pre-fuzzy-filter behavior: `.` opened it, and the very next
    /// character always dismissed it). Closes the session outright
    /// (`close_completions`) if the cursor has left the anchor's line or
    /// backed up past the anchor itself — deleting the trigger character —
    /// but only sets `completions` to `None` (keeping `completions_all`
    /// around) when the cursor is still in range but nothing currently
    /// matches, so a `Backspace` back to a matching prefix can still bring
    /// the popup back without a fresh round trip to the server.
    pub fn refilter_completions(&mut self) {
        let Some(all) = self.completions_all.as_ref() else {
            return;
        };
        let anchor = self.completion_anchor;
        let cursor = self.cursor;
        if cursor.line != anchor.line || cursor.col < anchor.col {
            self.close_completions();
            return;
        }
        if cursor.col == anchor.col {
            let mut items: Vec<CompletionItem> = all.clone();
            items.sort_by(|a, b| completion_sort_key(a).cmp(&completion_sort_key(b)));
            self.completions = Some(items);
            self.completion_selected = 0;
        self.completion_selected_at = Instant::now();
            return;
        }
        let line_text = self.document.line_text(anchor.line);
        let line_text: Vec<char> = line_text.chars().take(cursor.col).collect();
        let mut scored: Vec<(i32, &CompletionItem)> = all
            .iter()
            .filter_map(|item| {
                let text = item.filter_text.as_deref().unwrap_or(item.label.as_str());
                let prefix: String = line_text.get(self.completion_start(item)?..)?.iter().collect();
                crate::fuzzy::score(&prefix, text).map(|s| (s, item))
            })
            .collect();
        // Best fuzzy match first; items tied on relevance fall back to the
        // server's own preferred ordering (`sort_text`, when it bothered to
        // set one — most servers rank by kind there, e.g. locals before
        // globals) and finally to the label, so ties are still deterministic
        // even against a server that never sets `sort_text`.
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0).then_with(|| completion_sort_key(a.1).cmp(&completion_sort_key(b.1)))
        });
        self.completions = if scored.is_empty() {
            None
        } else {
            Some(scored.into_iter().map(|(_, item)| item.clone()).collect())
        };
        self.completion_selected = 0;
        self.completion_selected_at = Instant::now();
    }

    /// Whether the completion popup's docs panel is still waiting out
    /// `COMPLETION_DOCS_DELAY` — what the docs tick subscription checks.
    pub fn completion_docs_pending(&self) -> bool {
        self.completions.is_some() && self.completion_selected_at.elapsed() < COMPLETION_DOCS_DELAY
    }

    /// Whether a snippet `Tab` walk is currently in progress — `Escape`
    /// cancels it before falling through to anything else Escape would
    /// otherwise close, the same priority `completions_active` gets.
    pub fn snippet_active(&self) -> bool {
        self.active_snippet.is_some()
    }

    /// Clears any in-progress snippet `Tab` walk — called from the same
    /// actions that invalidate it as `close_completions` (a click, an arrow
    /// key, undo, ...), since those make the recorded stop positions no
    /// longer trustworthy.
    pub fn close_snippet(&mut self) {
        self.active_snippet = None;
    }

    /// Places the cursor/selection at the char range `(start, end)` — a
    /// zero-width range just moves the cursor there, a non-empty one
    /// selects it (so typing immediately overtypes the placeholder's
    /// default text, the standard snippet-mode gesture).
    fn place_snippet_stop(&mut self, start: usize, end: usize) {
        let start_pos: CursorPos = self.document.line_col(start).into();
        let end_pos: CursorPos = self.document.line_col(end).into();
        if start == end {
            self.selection_anchor = None;
            self.cursor = start_pos;
        } else {
            self.selection_anchor = Some(start_pos);
            self.cursor = end_pos;
        }
    }

    /// Starts `Tab`-to-next-placeholder tracking for a just-inserted
    /// snippet's `stops` (absolute char ranges, already offset by where the
    /// snippet text landed in the document) and selects the first one — a
    /// snippet's very first placeholder is meant to already be selected the
    /// moment it lands, same as every other editor's snippet mode. A
    /// snippet with at most one stop (just a trailing `$0`, or no stops at
    /// all) isn't worth tracking: there's nothing to jump between, so the
    /// cursor is simply placed there and no `Tab` walk begins.
    pub fn begin_snippet(&mut self, stops: Vec<(usize, usize)>) {
        if stops.len() <= 1 {
            if let Some(&(start, end)) = stops.first() {
                self.place_snippet_stop(start, end);
            }
            return;
        }
        self.place_snippet_stop(stops[0].0, stops[0].1);
        self.active_snippet = Some(ActiveSnippet { stops, next: 1 });
    }

    /// `Tab` while a snippet walk is active: jumps to the next stop.
    /// Returns `false` (consuming nothing) if there's no active walk, so
    /// the caller falls through to a normal indent.
    ///
    /// Before jumping, shifts every stop from here on by exactly how much
    /// the stop just being left changed length — comparing the live cursor
    /// (wherever typing left it) against that stop's original end position.
    /// This only stays correct as long as the cursor never moved some other
    /// way since the stop was selected (a click, an arrow key, ...), which
    /// is exactly the set of actions that already call `close_snippet`
    /// elsewhere — so by the time this runs, every edit since the last
    /// `place_snippet_stop` call has been ordinary typing at this position.
    pub fn advance_snippet(&mut self) -> bool {
        let Some(snippet) = self.active_snippet.as_mut() else {
            return false;
        };
        if snippet.next >= snippet.stops.len() {
            self.active_snippet = None;
            return false;
        }
        let prev_end = snippet.stops[snippet.next - 1].1;
        let current_end = self.document.char_index(self.cursor.line, self.cursor.col);
        let delta = current_end as i64 - prev_end as i64;
        if delta != 0 {
            for stop in &mut snippet.stops[snippet.next..] {
                stop.0 = (stop.0 as i64 + delta).max(0) as usize;
                stop.1 = (stop.1 as i64 + delta).max(0) as usize;
            }
        }
        let (start, end) = snippet.stops[snippet.next];
        snippet.next += 1;
        let done = snippet.next >= snippet.stops.len();
        self.place_snippet_stop(start, end);
        if done {
            self.active_snippet = None;
        }
        true
    }

    /// Mouse now resting over `(line, col)` — called from
    /// `Message::EditorHoverMove`, which only fires on an actual cell
    /// change. Restarts the dwell timer and discards whatever tooltip (or
    /// pending request) was showing for the previous position, since it no
    /// longer applies. Leaves `peek_request_tag` alone — see its own doc
    /// comment for why.
    pub fn hover_move(&mut self, line: usize, col: usize) {
        self.hover_pending = Some((CursorPos { line, col }, Instant::now()));
        self.hover_requested_for = None;
        self.hover = None;
        self.peek_pending_for = None;
        self.peek = None;
    }

    /// The mouse left the canvas, or some other action (a keypress, an
    /// edit, a click, ...) made a pending or shown hover no longer
    /// meaningful. Leaves `peek_request_tag` alone — see its own doc comment
    /// for why.
    pub fn clear_hover(&mut self) {
        self.hover_pending = None;
        self.hover_requested_for = None;
        self.hover = None;
        self.peek_pending_for = None;
        self.peek = None;
    }

    /// Whether there's currently a rested-on position at all — what
    /// `subscription()` checks to decide whether the debounce tick needs to
    /// run at all.
    pub fn hover_pending_active(&self) -> bool {
        self.hover_pending.is_some()
    }

    /// The position to send a `LspCommand::Hover` request for, if
    /// `hover_pending` has rested long enough (`HOVER_DWELL`) and hasn't
    /// already been requested — what the debounce tick calls each time it
    /// fires. `None` means "nothing to do this tick", not an error.
    pub fn due_hover_request(&self) -> Option<CursorPos> {
        let (pos, at) = self.hover_pending?;
        if self.hover_requested_for == Some(pos) || at.elapsed() < HOVER_DWELL {
            return None;
        }
        Some(pos)
    }

    /// Marks `pos` as the position a request has now actually been sent
    /// for — called right after sending it, so `due_hover_request` doesn't
    /// fire again for the same position while the reply is in flight.
    pub fn mark_hover_requested(&mut self, pos: CursorPos) {
        self.hover_requested_for = Some(pos);
    }

    /// Applies a `LspEvent::Hover` response — discarded if the mouse has
    /// since left the position it was requested for, the same stale-response
    /// guard `LspEvent::Completions` uses against `completion_anchor`.
    pub fn apply_hover_response(&mut self, line: u32, character: u32, text: Option<String>) {
        let Some(requested) = self.hover_requested_for else {
            return;
        };
        if requested.line != line as usize {
            return;
        }
        let line_text = self.document.line_text(requested.line);
        if char_col_to_utf16_col(&line_text, requested.col) != character {
            return;
        }
        // More than one server can have something to say.
        if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
            self.hover = Some(match self.hover.take() {
                Some((at, shown)) if at == requested => (at, format!("{shown}\n\n{text}")),
                _ => (requested, text),
            });
        }
    }

    /// Marks `pos` as the position a peek's `LspCommand::GotoDefinition`
    /// request has been sent for — the peek counterpart to
    /// `mark_hover_requested`, called right alongside it since both ride
    /// the same dwell tick. Also tags `peek_request_tag`, which — unlike
    /// `peek_pending_for` — stays put through a `hover_move`/`clear_hover`
    /// in between, so the reply is still correctly identified as a peek
    /// even if the mouse has since moved on.
    pub fn mark_peek_requested(&mut self, pos: CursorPos) {
        self.peek_pending_for = Some(pos);
        self.peek_request_tag = Some(pos);
    }

    /// Discards any in-flight peek request (and whatever peek is currently
    /// shown) without touching the hover tooltip — called right before an
    /// explicit F12/"Go to Definition" request, so its reply always wins
    /// the race described on `peek_pending_for`. Also clears
    /// `peek_request_tag`, since this specific request is superseded by a
    /// real one rather than merely the mouse moving on.
    pub fn clear_peek(&mut self) {
        self.peek_pending_for = None;
        self.peek_request_tag = None;
        self.peek = None;
    }

    /// Whether `peek_request_tag` currently exists and matches `(line,
    /// character)` — how `LspEvent::Definition`'s handler tells a peek
    /// reply apart from an explicit F12/"Go to Definition" one, since both
    /// ride the same event shape. `character` is UTF-16 columns, same as
    /// every other LSP-facing position in this file.
    ///
    /// Checks `peek_request_tag` rather than `peek_pending_for`: the latter
    /// is reset by `hover_move`/`clear_hover` (e.g. the mouse leaving the
    /// canvas to click a file in the sidebar) well before this reply
    /// arrives, which used to make a perfectly ordinary empty peek result
    /// get misread as an explicit "Go to Definition" query and surface a
    /// spurious "No definition found" toast — often right as a new file
    /// finished opening, since that's exactly when the mouse had just left.
    pub fn peek_requested_at(&self, line: u32, character: u32) -> bool {
        self.peek_request_tag.is_some_and(|pos| {
            pos.line == line as usize
                && char_col_to_utf16_col(&self.document.line_text(pos.line), pos.col) == character
        })
    }

    /// Applies the peek half of a `LspEvent::Definition` reply — discarded
    /// (same staleness guard as `apply_hover_response`) if the mouse has
    /// since left the position it was requested for. Also discarded when
    /// the resolved location is the exact line already under the mouse:
    /// hovering a symbol right at its own definition would otherwise "peek"
    /// a preview of exactly what's already on screen there.
    pub fn apply_peek_response(&mut self, line: u32, character: u32, preview: Option<PeekPreview>) {
        // Consumes `peek_request_tag` unconditionally: this reply matched it
        // (that's why `peek_requested_at` routed here), so it's answered
        // either way, whether or not `peek_pending_for` also still holds it.
        self.peek_request_tag = None;
        let Some(requested) = self.peek_pending_for.take() else {
            return;
        };
        if requested.line != line as usize {
            return;
        }
        let line_text = self.document.line_text(requested.line);
        if char_col_to_utf16_col(&line_text, requested.col) != character {
            return;
        }
        self.peek = preview
            .filter(|pv| !(pv.path == self.path && pv.target_line == requested.line))
            .map(|pv| (requested, pv));
    }

    /// Applies a `LspEvent::SignatureHelp` response, discarding it if the
    /// cursor has since moved past the position it was requested for (same
    /// staleness check `apply_hover_response` makes). An empty
    /// `signatures` list closes the popup — the server saying "nothing
    /// active here" is exactly what should happen right after `)` closes a
    /// call.
    pub fn apply_signature_help_response(
        &mut self,
        line: u32,
        character: u32,
        signatures: Vec<lsp::SignatureInformation>,
        active_signature: Option<u32>,
        active_parameter: Option<u32>,
    ) {
        let requested = self.signature_help_anchor;
        if requested.line != line as usize {
            return;
        }
        let line_text = self.document.line_text(requested.line);
        if char_col_to_utf16_col(&line_text, requested.col) != character {
            return;
        }
        if signatures.is_empty() {
            self.signature_help = None;
            return;
        }
        let active_signature = active_signature.unwrap_or(0) as usize;
        let active_signature = active_signature.min(signatures.len().saturating_sub(1));
        let active_parameter = active_parameter
            .map(|p| p as usize)
            .or_else(|| signatures[active_signature].active_parameter.map(|p| p as usize));
        self.signature_help = Some(SignatureHelpState {
            signatures,
            active_signature,
            active_parameter,
            anchor: requested,
        });
    }
}
