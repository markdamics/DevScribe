//! `EditorState` construction, reparsing, raw edits, find/replace and selection ranges.

use super::*;

impl EditorState {
    pub fn new(document: Document, path: PathBuf) -> Self {
        let language = syntax::Language::from_path(&path, &document.line_text(0));
        let mut highlighter = syntax::Highlighter::new();
        // One materialization, shared with `reparse_json_with` below — see
        // `resync_after_edit`. Skipped entirely for files with no grammar,
        // which are also the files JSON parsing never looks at.
        let text = language.map(|_| document.text().to_string());
        let highlights = match (language, text.as_deref()) {
            (Some(lang), Some(text)) => highlighter.highlight(lang, text),
            _ => Vec::new(),
        };
        let mut parser = language.and_then(outline::IncrementalParser::new);
        let tree = parser.as_mut().and_then(|parser| parser.reparse(document.text(), None));
        let bracket_depths = bracket::bracket_depths(document.text(), &highlights);
        // A one-time full scan, same cost class as the initial highlight
        // parse above — cheap relative to that (just `len_chars()` per line,
        // no text materialized), and there's no settle-debounced moment
        // before the very first `draw()` to defer it to.
        let max_line_chars = scan_max_line_chars(&document);
        let disk = super::disk::DiskBase::current(&document);
        let mut this = Self {
            document,
            path,
            cursor: CursorPos::default(),
            selection_anchor: None,
            extra_cursors: Vec::new(),
            suppress_undo_boundary: false,
            bookmarks: std::collections::BTreeSet::new(),
            language,
            base_highlights: Rc::new(highlights),
            highlights: Rc::new(Vec::new()),
            semantic: Rc::new(SemanticOverlay::default()),
            semantic_request: None,
            fold_ranges: Rc::new(Vec::new()),
            folded: Rc::new(BTreeMap::new()),
            hidden: Rc::new(Vec::new()),
            bracket_depths: Rc::new(bracket_depths),
            highlighter,
            tree,
            parser,
            edit_seq: 0,
            md_live_cache: Default::default(),
            format_request: None,
            scroll_anim: None,
            diagnostics: Rc::new(Vec::new()),
            lsp_diagnostics: Default::default(),
            check_diagnostics: Vec::new(),
            needs_check: true,
            just_saved: false,
            inlay_hints: Rc::new(Vec::new()),
            json: None,
            json_collapsed: HashSet::new(),
            // Unlike Markdown's preview-by-default (`markdown_text_mode`),
            // JSON/config files open straight into the syntax-highlighted
            // `code_area` — the tree view is opt-in (`JsonToggleTextMode` /
            // the breadcrumb bar's "Tree View" button) rather than the
            // landing view, since a tree obscures the raw file text a config
            // file is usually opened to check or edit.
            json_text_mode: true,
            markdown: None,
            markdown_tables: Vec::new(),
            markdown_code: MarkdownCodeHighlights::new(),
            markdown_text_mode: false,
            markdown_headings: Vec::new(),
            markdown_toc_open: false,
            markdown_tasks: Vec::new(),
            notes_syntax: notes_syntax_enabled(),
            spelling: Rc::new(Vec::new()),
            spell_revision: None,
            diff: DiffStatus::default(),
            gutter_marks: Rc::new(Vec::new()),
            hunks: Rc::new(Vec::new()),
            diff_selected_hunks: HashSet::new(),
            pending_hunk_revert: false,
            pending_revert_line: None,
            needs_reparse: false,
            reparse_text: String::new(),
            find: None,
            scroll_offset: 0.0,
            viewport_height: 0.0,
            scroll_offset_x: 0.0,
            viewport_width: 0.0,
            max_line_chars,
            completions: None,
            completions_all: None,
            completion_selected: 0,
            completion_selected_at: Instant::now(),
            completion_anchor: CursorPos::default(),
            completion_requested: CursorPos::default(),
            completion_sources: Default::default(),
            tag_link: None,
            ghost_completion: None,
            signature_help: None,
            signature_help_anchor: CursorPos::default(),
            active_snippet: None,
            hover_pending: None,
            hover_requested_for: None,
            hover: None,
            peek_pending_for: None,
            peek_request_tag: None,
            peek: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit_kind: None,
            goal_col: None,
            revision: 0,
            saved_revision: 0,
            disk,
            disk_conflict_notified: false,
            line_markers_cache: Default::default(),
            config: Default::default(),
        };
        let text = text.as_deref().unwrap_or("");
        this.remerge_highlights();
        this.compute_fold_ranges_now();
        this.reparse_json_with(text);
        this.reparse_markdown_with(text);
        this
    }

    /// Brings the buffer's derived views back in step after an edit.
    ///
    /// Only the cheap half runs here. A full tree-sitter reparse measured
    /// **33 ms** on an 850-line Rust file in a debug build (7.4 ms in
    /// release) — running that, a git blob read and a whole-file LSP
    /// `didChange` on *every keystroke* is what made typing lag and then
    /// wedge the app. Those are deferred to `reparse_now`, which
    /// `Message::EditSettleTick` calls once the buffer stops changing.
    ///
    /// Find matches stay immediate: they are cheap, and the on-screen
    /// highlight would visibly drift from the text otherwise.
    pub fn resync_after_edit(&mut self) {
        self.needs_reparse = true;
        // Every mutation ends here, which makes it the one place that has to
        // break an Up/Down run's sticky column — editing is not vertical
        // motion, so the next Up/Down should re-seed from the new cursor.
        self.goal_col = None;
        // Covers the common single-position edits (typing, backspace,
        // paste, ...) generically via wherever the cursor landed. Multi-line
        // block edits (`indent`/`dedent`/`toggle_comment`) additionally call
        // `note_line_length` per touched line directly, since most of those
        // lines aren't the cursor's own.
        self.note_line_length(self.cursor.line);
        self.refind();
    }

    /// Grows `max_line_chars` if `line`'s current length now exceeds it —
    /// see the field's own doc comment for why this is grow-only.
    pub(super) fn note_line_length(&mut self, line: usize) {
        let len = self.document.line_len_chars(line).min(MAX_RENDERED_LINE_CHARS);
        if len > self.max_line_chars {
            self.max_line_chars = len;
        }
    }

    /// A full, accurate rescan — corrects any staleness `note_line_length`'s
    /// grow-only tracking left behind (most commonly: the document's longest
    /// line just got shorter or was deleted outright). Called from
    /// `reparse_now` (so ordinary typing self-corrects within one
    /// `EDIT_SETTLE`) and from the handful of discrete, infrequent actions —
    /// undo/redo, line revert — where doing this immediately rather than
    /// waiting for settle is cheap enough (they're not per-keystroke) and
    /// removes any lag between the action and the canvas's width.
    pub(super) fn recompute_max_line_chars(&mut self) {
        self.max_line_chars = scan_max_line_chars(&self.document);
    }

    /// Recomputes the expensive derived views — syntax spans and the JSON
    /// tree — from the current buffer. A no-op unless an edit is pending, so
    /// it is safe to call speculatively (see `flush_pending_edits`).
    ///
    /// Materializes the buffer as a `String` **once** and shares it; the two
    /// used to call `Rope::to_string()` apiece. The `String` itself is
    /// `reparse_text`, reused across settles so typing in a large file
    /// doesn't allocate and free a file-sized buffer every debounce tick.
    pub fn reparse_now(&mut self) {
        if !self.needs_reparse {
            return;
        }
        self.needs_reparse = false;
        // Taken out of `self` for the duration so it can be borrowed while
        // the `&mut self` passes below run; always put back at the end.
        let mut buf = std::mem::take(&mut self.reparse_text);
        if self.language.is_some() {
            fill_reparse_text(&mut buf, &self.document);
        } else {
            buf.clear();
        }
        let text = buf.as_str();
        self.rehighlight_with(text);
        self.reparse_json_with(text);
        self.reparse_markdown_with(text);
        self.reparse_tree();
        self.compute_fold_ranges_now();
        self.recompute_max_line_chars();
        self.reparse_text = buf;
    }

    /// The settle-time reparse the app uses: everything `reparse_now` does,
    /// except that syntax highlighting and bracket depths, by far the
    /// slowest part (tens of ms per few thousand lines, all of it a full
    /// pass), are handed back as a `HighlightJob` to run on another thread
    /// instead of blocking the UI. The outline tree is re-parsed
    /// incrementally here, and the JSON/Markdown previews only exist for
    /// those file types.
    pub fn reparse_deferred(&mut self) -> Option<HighlightJob> {
        if !self.needs_reparse {
            return None;
        }
        self.needs_reparse = false;
        if matches!(self.language, Some(syntax::Language::Json | syntax::Language::Markdown)) {
            let mut buf = std::mem::take(&mut self.reparse_text);
            fill_reparse_text(&mut buf, &self.document);
            self.reparse_json_with(&buf);
            self.reparse_markdown_with(&buf);
            self.reparse_text = buf;
        }
        self.reparse_tree();
        self.recompute_max_line_chars();
        let language = self.language?;
        Some(HighlightJob {
            path: self.path.clone(),
            edit_seq: self.edit_seq,
            language,
            rope: self.document.text().clone(),
            tree: self.tree.clone(),
        })
    }

    /// Applies a finished `HighlightJob`, unless the buffer has changed since
    /// it started: its byte offsets would then point into other text (and
    /// could land inside a multi-byte char, which panics the renderer). The
    /// next settle starts a fresh one. `true` if applied.
    pub fn apply_highlights(&mut self, result: HighlightResult) -> bool {
        if result.edit_seq != self.edit_seq {
            return false;
        }
        self.base_highlights = Rc::new(result.spans);
        self.remerge_highlights();
        self.bracket_depths = Rc::new(result.bracket_depths);
        self.set_fold_ranges(result.folds);
        true
    }

    /// Rebuilds `highlights` from `base_highlights` and `semantic`.
    pub(super) fn remerge_highlights(&mut self) {
        self.highlights = if self.semantic.spans.is_empty() {
            self.base_highlights.clone()
        } else {
            Rc::new(syntax::overlay_spans(&self.base_highlights, &self.semantic.spans))
        };
    }

    /// Takes a semantic-token reply for the current text, converting its
    /// UTF-16 line/column positions to byte ranges in the buffer.
    pub fn set_semantic_tokens(&mut self, tokens: &[lsp::SemanticTokenEntry]) {
        let rope = self.document.text();
        let mut overlay = SemanticOverlay::default();
        let mut cached: Option<(u32, usize, String)> = None;
        for token in tokens {
            let line = token.line as usize;
            if line >= rope.len_lines() {
                break;
            }
            if cached.as_ref().is_none_or(|(cached_line, _, _)| *cached_line != token.line) {
                cached = Some((token.line, rope.line_to_byte(line), self.document.line_text(line)));
            }
            let Some((_, line_start, text)) = cached.as_ref() else { continue };
            let start = utf16_col_to_byte(text, token.start as usize);
            let end = utf16_col_to_byte(text, (token.start + token.length) as usize);
            if start >= end {
                continue;
            }
            let (start, end) = (line_start + start, line_start + end);
            if let Some(kind) = token.kind
                && overlay.spans.last().is_none_or(|last| last.end <= start)
            {
                overlay.spans.push(Span { start, end, kind });
            }
            if token.mutable {
                overlay.mutable.push((start, end));
            }
        }
        self.semantic = Rc::new(overlay);
        self.remerge_highlights();
    }

    /// Drops the semantic tokens (switched off, or the text was replaced).
    pub fn clear_semantic_tokens(&mut self) {
        if !self.semantic.is_empty() {
            self.semantic = Rc::new(SemanticOverlay::default());
            self.remerge_highlights();
        }
    }

    /// The status bar's "Language Mode" picker (roadmap item 9) — overrides
    /// what `language` this buffer highlights/outlines as, independent of
    /// its real extension. Purely a display choice: LSP routing
    /// (`is_lsp_language`/`active_lsp_language`) stays keyed off the file's
    /// actual extension regardless, since the servers this app talks to are
    /// matched by what a file really is on disk, not how it's being shown —
    /// there's no `textDocument/didOpen` re-send here, and there shouldn't
    /// be. Forces an immediate reparse rather than waiting for the next
    /// edit's debounce, so the switch is visible the moment it's picked.
    pub fn set_language(&mut self, language: Option<syntax::Language>) {
        if self.language == language {
            return;
        }
        self.language = language;
        self.needs_reparse = true;
        self.reparse_now();
    }

    /// The stack of enclosing scopes at the cursor, for the breadcrumb
    /// strip (`ui::breadcrumb_bar`) — outermost first. Empty while
    /// `needs_reparse` is set: `tree` is up to `EDIT_SETTLE` stale then,
    /// and showing a breadcrumb computed against a buffer the cursor has
    /// since moved out of would be actively wrong, not just late (e.g.
    /// still claiming "inside settle_batch" after the whole function was
    /// just deleted). This is cheap enough to call on every `view()` —
    /// see `devscribe_core::outline`'s module doc for why.
    pub fn breadcrumbs(&self) -> Vec<outline::Crumb> {
        if self.needs_reparse {
            return Vec::new();
        }
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        let Some(lang) = self.language else {
            return Vec::new();
        };
        let byte = self
            .document
            .text()
            .char_to_byte(self.document.char_index(self.cursor.line, self.cursor.col));
        outline::breadcrumbs_at(tree, self.document.text(), byte, lang)
    }

    /// Sticky-scroll headers (roadmap item 18): the enclosing named scopes
    /// (module/type/function/closure — the same filter `outline::
    /// emphasized_index` uses to pick the breadcrumb's bolded segment,
    /// minus control-flow crumbs, which would make the pinned strip flicker
    /// on every `if`/`for` the viewport happens to start inside) whose own
    /// opening line sits *above* `first_visible_line` — a scope whose
    /// definition line is still on screen doesn't need pinning, it's
    /// already visible. Returns `(header, start_line)` pairs, outermost
    /// first, ready for `EditorCanvas` to paint as fixed rows atop the
    /// scrolled content. Same staleness guard as `breadcrumbs()`.
    pub fn sticky_scopes_at_line(&self, first_visible_line: usize) -> Vec<(String, usize)> {
        if self.needs_reparse {
            return Vec::new();
        }
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        let Some(lang) = self.language else {
            return Vec::new();
        };
        if first_visible_line == 0 {
            return Vec::new();
        }
        let byte = self.document.char_index(first_visible_line, 0);
        let byte = self.document.text().char_to_byte(byte);
        outline::breadcrumbs_at(tree, self.document.text(), byte, lang)
            .into_iter()
            .filter(|c| {
                matches!(
                    c.kind,
                    outline::CrumbKind::Module
                        | outline::CrumbKind::Type
                        | outline::CrumbKind::Function
                        | outline::CrumbKind::Closure
                )
            })
            .filter_map(|c| {
                let start_char = self.document.text().byte_to_char(c.start_byte);
                let (line, _) = self.document.line_col(start_char);
                (line < first_visible_line).then_some((c.header, line))
            })
            .collect()
    }

    /// Bumped on every buffer mutation — a cheap proxy for "has the document
    /// changed" that `EditorCanvas` uses to decide whether its cached
    /// glyph/highlight geometry needs re-tessellating, without comparing
    /// buffer contents.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Inserted/deleted line counts for this file's diff against `HEAD` —
    /// the breadcrumb bar's `+N -N` readout. `None` when `diff` isn't
    /// `Changed` (no repo, untracked, or up to date), same as `gutter_marks`
    /// and `hunks` being empty in those cases.
    pub fn diff_counts(&self) -> Option<(usize, usize)> {
        let DiffStatus::Changed(lines) = &self.diff else {
            return None;
        };
        let inserted = lines.iter().filter(|l| l.kind == DiffLineKind::Insert).count();
        let deleted = lines.iter().filter(|l| l.kind == DiffLineKind::Delete).count();
        Some((inserted, deleted))
    }

    /// Inserts at `char_idx`, keeping `highlights` aligned — see
    /// `shift_highlights`.
    pub(super) fn edit_insert(&mut self, char_idx: usize, text: &str) {
        let line = self.document.text().char_to_line(char_idx);
        let breaks = ropey::str_utils::char_to_line_idx(text, text.chars().count());
        if breaks > 0 || !self.folded.is_empty() {
            self.shift_folds_for_edit(line, line, breaks as isize);
        }
        let at = self.document.text().char_to_byte(char_idx);
        self.edit_tree(at, 0, text);
        self.document.insert(char_idx, text);
        self.revision += 1;
        self.edit_seq += 1;
        self.shift_highlights(at, 0, text.len());
    }

    /// Removes `range` (chars), keeping `highlights` aligned — see
    /// `shift_highlights`.
    pub fn edit_remove(&mut self, range: std::ops::Range<usize>) {
        let rope = self.document.text();
        let (first, last) = (rope.char_to_line(range.start), rope.char_to_line(range.end));
        if last > first || !self.folded.is_empty() {
            self.shift_folds_for_edit(first, last, -((last - first) as isize));
        }
        let rope = self.document.text();
        let at = rope.char_to_byte(range.start);
        let removed = rope.char_to_byte(range.end) - at;
        self.edit_tree(at, removed, "");
        self.document.remove(range);
        self.revision += 1;
        self.edit_seq += 1;
        self.shift_highlights(at, removed, 0);
    }

    /// Tells `tree` about an edit about to replace `removed` bytes at `at`
    /// with `inserted`, so the next reparse can reuse everything else.
    /// Must run *before* the buffer changes: the positions are measured in
    /// the old text.
    fn edit_tree(&mut self, at: usize, removed: usize, inserted: &str) {
        if let Some(tree) = self.tree.as_mut() {
            tree.edit(&outline::input_edit(self.document.text(), at, removed, inserted));
        }
    }

    /// Bumped on every change to the buffer — see `edit_seq`'s field doc.
    pub fn edit_seq(&self) -> u64 {
        self.edit_seq
    }

    /// The buffer was replaced wholesale (undo/redo, line-ending
    /// conversion): `tree` can't be edited to match, and any background
    /// highlight still running was computed from other text.
    pub(super) fn buffer_replaced(&mut self) {
        self.tree = None;
        self.edit_seq += 1;
    }

    /// Brings `tree` up to date with the buffer, reusing its unchanged parts.
    fn reparse_tree(&mut self) {
        self.tree = match self.parser.as_mut() {
            Some(parser) => parser.reparse(self.document.text(), self.tree.as_ref()),
            None => None,
        };
    }

    /// Slides existing highlight spans across an edit that replaced
    /// `removed` bytes at `at` with `inserted` bytes.
    ///
    /// Spans are byte offsets into a buffer that has just moved underneath
    /// them, and the real reparse is up to `EDIT_SETTLE` away. Without this
    /// the colouring of everything after the cursor would visibly slide out
    /// of register for the whole of a typing burst — the debounce never
    /// fires while keys keep arriving. This is an approximation (it cannot
    /// know that the token under the cursor just became a keyword), and the
    /// reparse corrects it the moment typing stops.
    ///
    /// `bracket_depths` slides along with them, for a stronger reason than
    /// colouring: the canvas slices each line's text at those byte offsets,
    /// so one left stale by an edit (typing over a selection shifts
    /// everything after it by the selection's whole length) can land inside
    /// a multi-byte char and panic the renderer outright.
    fn shift_highlights(&mut self, at: usize, removed: usize, inserted: usize) {
        if removed == 0 && inserted == 0 {
            return;
        }
        let removed_end = at + removed;
        if !self.bracket_depths.is_empty() {
            // A bracket is a char, not a span boundary: one sitting exactly
            // at `at` is pushed right by an insertion there, and one inside
            // the removed region is gone. Brackets the edit itself inserted
            // stay uncoloured until the reparse picks them up.
            let depths = Rc::make_mut(&mut self.bracket_depths);
            depths.retain(|b| b.byte_idx < at || b.byte_idx >= removed_end);
            for b in depths.iter_mut().filter(|b| b.byte_idx >= removed_end) {
                b.byte_idx = b.byte_idx - removed + inserted;
            }
        }
        if self.base_highlights.is_empty() && self.semantic.is_empty() {
            return;
        }
        let shift = |x: usize| {
            if x <= at {
                x
            } else if x >= removed_end {
                x - removed + inserted
            } else {
                // Inside the removed region: collapses onto the edit point.
                at
            }
        };
        let shift_spans = |spans: &mut Vec<Span>| {
            for span in spans.iter_mut() {
                span.start = shift(span.start);
                span.end = shift(span.end);
            }
            spans.retain(|s| s.start < s.end);
        };
        shift_spans(Rc::make_mut(&mut self.base_highlights));
        if self.semantic.is_empty() {
            self.highlights = self.base_highlights.clone();
            return;
        }
        shift_spans(Rc::make_mut(&mut self.highlights));
        let semantic = Rc::make_mut(&mut self.semantic);
        shift_spans(&mut semantic.spans);
        for range in semantic.mutable.iter_mut() {
            *range = (shift(range.0), shift(range.1));
        }
        semantic.mutable.retain(|(start, end)| start < end);
    }

    /// Recomputes `highlights` from `text`, which must be the current buffer
    /// contents. Cheap relative to a full reparse would suggest otherwise,
    /// but tree-sitter is fast enough that doing this on every edit is fine —
    /// see `devscribe_core::syntax` for why this isn't true incremental
    /// reparsing.
    fn rehighlight_with(&mut self, text: &str) {
        if let Some(lang) = self.language {
            self.base_highlights = Rc::new(self.highlighter.highlight(lang, text));
            self.remerge_highlights();
        }
        self.bracket_depths = Rc::new(bracket::bracket_depths(self.document.text(), &self.highlights));
    }

    /// Recomputes `json` from `text` (the current buffer contents), for
    /// `.json` files.
    fn reparse_json_with(&mut self, text: &str) {
        self.json = (self.language == Some(syntax::Language::Json)).then(|| {
            serde_json::from_str::<serde_json::Value>(text).map_err(|e| e.to_string())
        });
    }

    /// Recomputes `markdown` (and `markdown_headings` alongside it) from
    /// `text` (the current buffer contents), for `.md`/`.markdown` files.
    /// Mirrors `reparse_json_with`.
    fn reparse_markdown_with(&mut self, text: &str) {
        let is_markdown = self.language == Some(syntax::Language::Markdown);
        // Raw HTML (`<img>`, `<div align=center>`, ...) rewritten into
        // Markdown first: iced's parser drops HTML, so a README's HTML-only
        // screenshots would otherwise never show.
        self.markdown_tasks = if is_markdown { markdown_task_offsets(text) } else { Vec::new() };
        if is_markdown && crate::mermaid::has_mermaid_fence(text) {
            crate::mermaid::warm_up();
        }
        // Notes mode reads `[[wikilinks]]` and `#tags` too (see
        // `notes_index::notes_preview_source`).
        let notes = if is_markdown && self.notes_syntax { notes_preview_source(text) } else { std::borrow::Cow::Borrowed(text) };
        let source = if is_markdown { markdown_html_to_md(notes.as_ref()) } else { std::borrow::Cow::Borrowed(text) };
        let text = source.as_ref();
        self.markdown = is_markdown.then(|| iced::widget::markdown::Content::parse(text));
        self.markdown_headings =
            self.markdown.as_ref().map(markdown_headings).unwrap_or_default();
        self.markdown_tables = if self.markdown.is_some() { markdown_tables(text) } else { Vec::new() };
        let previous = std::mem::take(&mut self.markdown_code);
        self.markdown_code =
            self.markdown.as_ref().map(|content| markdown_code_highlights(content, previous)).unwrap_or_default();
    }

    /// `refind_with`, materializing the buffer itself. For the two callers
    /// that change the query without editing the document; every edit goes
    /// through `resync_after_edit` instead, which shares one materialization
    /// across all three recomputations.
    pub fn refind(&mut self) {
        let needs_text = self.find.as_ref().is_some_and(|f| !f.query.is_empty());
        let owned = needs_text.then(|| self.document.text().to_string());
        self.refind_with(owned.as_deref().unwrap_or(""));
    }

    /// Recomputes `find`'s matches from its current query against `text`
    /// (the current buffer contents), for `.find.is_some()` files. Called
    /// both when the query changes and on every edit, like `rehighlight_with`.
    fn refind_with(&mut self, text: &str) {
        let Some(query) = self.find.as_ref().map(|f| f.query.clone()) else {
            return;
        };
        let matches = if query.is_empty() {
            Vec::new()
        } else {
            let query_len = query.chars().count();
            // Same unbounded-memory risk `recompute_search` guards against
            // (every match clones its whole line) — capped here too, even
            // though a single already-open buffer is a smaller blast radius
            // than the whole project.
            search::search_text(text, &query, MAX_SEARCH_RESULTS)
                .into_iter()
                .map(|hit| {
                    let start = self.document.char_index(hit.line, hit.col);
                    FindMatch { start, end: start + query_len }
                })
                .collect()
        };
        if let Some(find) = self.find.as_mut() {
            find.current = find.current.min(matches.len().saturating_sub(1));
            find.matches = matches;
        }
    }

    /// Replaces the buffer's current find match (`find.matches[find.current]`)
    /// with `find.replace_query`, as one undo step. No-op if there's no
    /// current match — the caller wiring the "Replace" button already
    /// disables it then. `resync_after_edit` reruns `refind_with`
    /// afterward, which is also what makes `find.current` land on "the next
    /// match" for free: replacing this one drops it out of the results, so
    /// every later match's index shifts down by one to fill the gap.
    pub fn replace_current(&mut self) {
        let Some((target, replacement)) = self
            .find
            .as_ref()
            .and_then(|find| find.matches.get(find.current).map(|m| (*m, find.replace_query.clone())))
        else {
            return;
        };
        self.record_undo_boundary(EditKind::Other);
        self.edit_remove(target.start..target.end);
        self.edit_insert(target.start, &replacement);
        self.cursor = self.document.line_col(target.start + replacement.chars().count()).into();
        self.resync_after_edit();
    }

    /// Replaces every current find match with `find.replace_query`, as a
    /// single undo step covering the whole buffer. No-op if there are no
    /// matches.
    pub fn replace_all(&mut self) {
        let Some((replacement, matches)) =
            self.find.as_ref().map(|find| (find.replace_query.clone(), find.matches.clone()))
        else {
            return;
        };
        if matches.is_empty() {
            return;
        }
        self.record_undo_boundary(EditKind::Other);
        // Back-to-front so earlier matches' char offsets stay valid as
        // later replacements shrink or grow the buffer around them.
        for m in matches.iter().rev() {
            self.edit_remove(m.start..m.end);
            self.edit_insert(m.start, &replacement);
        }
        let landing = (matches[0].start + replacement.chars().count()).min(self.document.text().len_chars());
        self.cursor = self.document.line_col(landing).into();
        self.resync_after_edit();
    }

    /// Replaces each byte range of the buffer (in order, not overlapping)
    /// with its text, as one undo step. The cursor stays on its line.
    pub fn replace_byte_ranges(&mut self, edits: &[(std::ops::Range<usize>, String)]) {
        if edits.is_empty() {
            return;
        }
        self.record_undo_boundary(EditKind::Other);
        for (range, text) in edits.iter().rev() {
            let rope = self.document.text();
            let (start, end) = (rope.byte_to_char(range.start), rope.byte_to_char(range.end));
            self.edit_remove(start..end);
            self.edit_insert(start, text);
        }
        self.selection_anchor = None;
        self.extra_cursors.clear();
        self.clamp_cursor();
        self.resync_after_edit();
        self.recompute_max_line_chars();
    }

    /// Keeps the cursor inside the buffer after an edit made elsewhere in it.
    pub(crate) fn clamp_cursor(&mut self) {
        self.cursor.line = self.cursor.line.min(self.document.line_count().saturating_sub(1));
        self.cursor.col = self.cursor.col.min(self.document.line_len_chars(self.cursor.line));
    }

    /// The status bar EOL indicator's "Convert to LF/CRLF" action (roadmap
    /// item 9) — rewrites every line terminator as one undo step. Goes
    /// straight through `Document::convert_eol` rather than
    /// `edit_insert`/`edit_remove` (unlike every other mutation here): a
    /// terminator conversion touches every line at once, so there's no
    /// single char range to describe, and `(line, col)` cursor positions
    /// stay meaningful regardless — line terminators sit *after*
    /// `line_len_chars`, never inside it, so no line's content or column
    /// numbering shifts. `highlights` is cleared rather than shifted (it'd
    /// otherwise point at stale byte offsets until the reparse `needs_reparse`
    /// queues up actually lands) — a one-frame plain-text flash on an
    /// operation that isn't performance-sensitive, in exchange for never
    /// showing a misaligned highlight.
    pub fn convert_eol(&mut self, target: Eol) {
        if self.document.detect_eol() == target {
            return;
        }
        self.record_undo_boundary(EditKind::Other);
        self.document.convert_eol(target);
        self.buffer_replaced();
        // Every line ending changed length, so the byte offsets of both of
        // these are wrong now (and a bracket offset left pointing into the
        // middle of a char would panic the renderer).
        self.base_highlights = Rc::new(Vec::new());
        self.highlights = Rc::new(Vec::new());
        self.semantic = Rc::new(SemanticOverlay::default());
        self.bracket_depths = Rc::new(Vec::new());
        self.resync_after_edit();
    }

    fn selection_range(&self) -> Option<(usize, usize)> {
        self.selection_anchor.map(|anchor| {
            let a = self.document.char_index(anchor.line, anchor.col);
            let b = self.document.char_index(self.cursor.line, self.cursor.col);
            if a <= b {
                (a, b)
            } else {
                (b, a)
            }
        })
    }

    /// Non-empty (start, end) char range currently selected, if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        self.selection_range().filter(|(start, end)| start != end)
    }

    /// `selection()`'s own logic, but against an explicit `cursor`/`anchor`
    /// rather than `self.cursor`/`self.selection_anchor` — lets
    /// `shell::code_area` compute a solo window's own selection against the
    /// shared document without swapping its view into `self` first (that's
    /// only done for mutations, via `with_solo_view` — rendering just reads).
    pub fn selection_for(&self, cursor: CursorPos, anchor: Option<CursorPos>) -> Option<(usize, usize)> {
        let (start, end) = anchor.map(|anchor| {
            let a = self.document.char_index(anchor.line, anchor.col);
            let b = self.document.char_index(cursor.line, cursor.col);
            if a <= b { (a, b) } else { (b, a) }
        })?;
        (start != end).then_some((start, end))
    }

    /// The document's longest line, capped — see the field's own doc
    /// comment. `shell.rs` sizes the canvas horizontally from this.
    pub fn max_line_chars(&self) -> usize {
        self.max_line_chars
    }

    /// Deletes the current selection, if any. Returns whether it deleted anything.
    pub(super) fn delete_selection(&mut self) -> bool {
        let range = self.selection();
        self.selection_anchor = None;
        if let Some((start, end)) = range {
            self.edit_remove(start..end);
            self.cursor = self.document.line_col(start).into();
            true
        } else {
            false
        }
    }

    /// The editor gutter's click-to-revert action: restores `line`'s content
    /// (or, for a `RemovedAbove` mark, re-inserts the deleted lines above
    /// it) back to `HEAD`, per whatever `gutter_marks` says about it. `false`
    /// if `line` has no mark — gone stale, e.g. a concurrent external edit —
    /// in which case there's nothing to do and the caller has nothing new to
    /// recompute.
    pub fn revert_line(&mut self, line: usize) -> bool {
        if self.gutter_marks.get(line).and_then(|m| m.as_ref()).is_none() {
            return false;
        }
        self.record_undo_boundary(EditKind::Other);
        self.apply_revert_mark(line);
        self.cursor = self.document.line_col(self.document.char_index(line, 0)).into();
        self.resync_after_edit();
        self.recompute_max_line_chars();
        true
    }

    /// The diff view's "revert selected changes": reverts several new-buffer
    /// lines back to `HEAD`, per `gutter_marks`, as a single undo step —
    /// a batch of hunks undoes together rather than one `Ctrl+Z` per hunk.
    /// `false` (no-op) if none of `lines` still carries a mark.
    ///
    /// Applies in descending line order so that editing a higher-numbered
    /// target — which can shift line numbers below it, e.g. `RemovedAbove`
    /// inserting lines — never moves a not-yet-processed (necessarily
    /// lower-numbered) target out from under it. Callers don't need to sort
    /// `lines` themselves.
    pub fn revert_lines(&mut self, lines: &[usize]) -> bool {
        let mut targets: Vec<usize> = lines
            .iter()
            .copied()
            .filter(|&line| self.gutter_marks.get(line).and_then(|m| m.as_ref()).is_some())
            .collect();
        targets.sort_unstable();
        targets.dedup();
        let Some(&first) = targets.first() else {
            return false;
        };

        self.record_undo_boundary(EditKind::Other);
        for &line in targets.iter().rev() {
            self.apply_revert_mark(line);
        }
        self.cursor = self.document.line_col(self.document.char_index(first, 0)).into();
        self.resync_after_edit();
        self.recompute_max_line_chars();
        true
    }

    /// The actual document edit behind both `revert_line` and
    /// `revert_lines` — restores `line`'s content (or, for a `RemovedAbove`
    /// mark, re-inserts the deleted lines above it) back to `HEAD`, per
    /// whatever `gutter_marks` says about it. A no-op if `line` has no mark.
    fn apply_revert_mark(&mut self, line: usize) {
        let Some(mark) = self.gutter_marks.get(line).and_then(|m| m.clone()) else {
            return;
        };
        match mark {
            GutterMark::Modified { head_text } => {
                let start = self.document.char_index(line, 0);
                let end = start + self.document.line_len_chars(line);
                self.edit_remove(start..end);
                self.edit_insert(start, &head_text);
            }
            GutterMark::Added => {
                let range = self.document.line_char_range_with_terminator(line);
                self.edit_remove(range);
            }
            GutterMark::RemovedAbove { head_lines } => {
                let at = self.document.char_index(line, 0);
                let mut text = String::new();
                for head_line in &head_lines {
                    text.push_str(head_line);
                    text.push('\n');
                }
                self.edit_insert(at, &text);
            }
        }
    }

    /// Applies a language server's `TextEdit`s (UTF-16 line/character
    /// ranges) as a single undo step — the "Rename Symbol" refactor's
    /// per-file half; `state::apply_rename` calls this once per file the
    /// `WorkspaceEdit` touches. `false` (no-op) for an empty edit list, same
    /// shape as `revert_lines`.
    ///
    /// Every range is converted to a char-offset span against the buffer's
    /// *current* text up front, then applied in descending-start order —
    /// same reasoning as `revert_lines`: an edit can shift the char offsets
    /// of anything after it, so processing highest-offset-first keeps every
    /// not-yet-applied span's own already-computed offsets valid.
    pub fn apply_text_edits(&mut self, edits: &[lsp::TextEdit]) -> bool {
        if edits.is_empty() {
            return false;
        }
        let mut spans: Vec<(usize, usize, &str)> = edits
            .iter()
            .map(|edit| {
                let start_line = edit.range.start.line as usize;
                let start_col = utf16_col_to_char_col(&self.document.line_text(start_line), edit.range.start.character as usize);
                let start = self.document.char_index(start_line, start_col);
                let end_line = edit.range.end.line as usize;
                let end_col = utf16_col_to_char_col(&self.document.line_text(end_line), edit.range.end.character as usize);
                let end = self.document.char_index(end_line, end_col);
                (start, end, edit.new_text.as_str())
            })
            .collect();
        spans.sort_by_key(|span| std::cmp::Reverse(span.0));

        self.record_undo_boundary(EditKind::Other);
        for (start, end, new_text) in spans {
            self.edit_remove(start..end);
            self.edit_insert(start, new_text);
        }
        // Most of these edits land away from wherever the cursor happens to
        // be (often in a file the user isn't even looking at) — not worth
        // relocating it to any one of them, just keeping it in-bounds.
        self.clamp_cursor();
        self.resync_after_edit();
        self.recompute_max_line_chars();
        true
    }
}
