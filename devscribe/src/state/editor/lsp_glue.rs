//! Edit settling and the glue between editors and the LSP/Copilot workers.

use super::*;

/// Recomputes `path`'s diff against its `HEAD` version, if it's open.
/// How long the buffer must sit still before the expensive per-edit work
/// runs: a full tree-sitter reparse, a `HEAD` blob read plus whole-file
/// diff, and a full-text LSP `didChange`.
///
/// Measured on an 850-line Rust file in a debug build, those cost ~33 ms,
/// ~3.4 ms and a fresh round of `rust-analyzer` analysis *per keystroke*
/// respectively. Doing that work per character is what made typing lag, and
/// the `didChange` storm is what pushed the load past this app and onto the
/// machine. Short enough to feel immediate, long enough that a burst of
/// typing collapses into one pass.
pub const EDIT_SETTLE: Duration = Duration::from_millis(90);

/// Records that `path`'s buffer changed, arming the settle timer. The
/// expensive follow-up work happens in `flush_pending_edits`.
pub fn mark_edited(state: &mut State, path: &Path) {
    state.edit_settled_at = Some(Instant::now());
    // The quick fixes on offer were for the text before this edit.
    if state.code_actions.as_ref().is_some_and(|menu| menu.path == path) {
        state.code_actions = None;
    }
    if !state.pending_edits.iter().any(|p| p == path) {
        state.pending_edits.push(path.to_path_buf());
    }
    // Any edit invalidates whatever ghost-text suggestion was showing —
    // it described text to insert at a position that no longer reflects
    // what's actually in the buffer. A fresh one is requested once typing
    // settles (`maybe_trigger_ghost_completion`, called alongside
    // `flush_pending_edits` from the same `EditSettleTick` debounce this
    // function already arms), not immediately — see `GhostCompletion`'s own
    // doc comment on why this doesn't attempt to locally re-narrow instead.
    if let Some(editor) = find_editor_mut(state, path) {
        editor.close_ghost_completion();
    }
}

/// Runs the deferred per-edit work now, for every buffer waiting on it.
///
/// Called by `EditSettleTick` once typing stops, and directly by anything
/// that needs a buffer's derived state to be current *before* it acts —
/// notably an LSP completion request, which would otherwise be answered
/// against a document the server has not been told about yet.
pub fn flush_pending_edits(state: &mut State) {
    state.edit_settled_at = None;
    for path in std::mem::take(&mut state.pending_edits) {
        if let Some(job) = find_editor_mut(state, &path).and_then(EditorState::reparse_deferred) {
            state.highlight_jobs.push(job);
        }
        send_did_change_for(state, &path);
        pull_diagnostics_for(state, &path);
        send_copilot_did_change_for(state, &path);
        request_inlay_hints_for(state, &path);
        request_semantic_tokens_for(state, &path);
        recompute_diff_for(state, &path);
    }
}

pub fn recompute_diff_for(state: &mut State, path: &Path) {
    let Some((current_text, line_count)) =
        find_editor(state, path).map(|e| (e.document.text().to_string(), e.document.line_count()))
    else {
        return;
    };

    let status = match state.repo.as_ref().and_then(|repo| repo.head_text(path)) {
        None if state.repo.is_none() => DiffStatus::NoRepo,
        None => DiffStatus::Untracked,
        Some(old) => {
            let lines = if state.diff_ignore_whitespace {
                devscribe_core::diff::diff_lines_ignoring_whitespace(&old, &current_text)
            } else {
                devscribe_core::diff::diff_lines(&old, &current_text)
            };
            if lines.iter().all(|l| l.kind == devscribe_core::diff::DiffLineKind::Equal) {
                DiffStatus::UpToDate
            } else {
                DiffStatus::Changed(lines)
            }
        }
    };

    // Sized off the buffer's own `line_count()` (which, unlike `diff_lines`'
    // `new_line` indices, counts the trailing empty line `ropey` reports for
    // a file ending in a newline) so the gutter can always index it safely
    // by buffer line number without a bounds check.
    let (gutter_marks, hunks) = match &status {
        DiffStatus::Changed(lines) => (
            Rc::new(devscribe_core::diff::gutter_marks(lines, line_count)),
            devscribe_core::diff::hunks(lines, line_count),
        ),
        _ => (Rc::new(Vec::new()), Vec::new()),
    };

    if let Some(editor) = find_editor_mut(state, path) {
        editor.diff = status;
        editor.gutter_marks = gutter_marks;
        editor.hunks = Rc::new(hunks);
        // A hunk id (`Hunk::range.start`) only means the same change while
        // `hunks` is unchanged — the diff/buffer just moved, so any
        // selection made against the old grouping no longer applies.
        editor.diff_selected_hunks.clear();
        editor.pending_hunk_revert = false;
        // A stale armed line-number after the diff moves would confirm-revert
        // whatever line now sits there, not the one the user meant.
        editor.pending_revert_line = None;
    }
}

pub fn lsp_uri(path: &Path) -> Option<lsp::Url> {
    lsp::Url::from_file_path(path).ok()
}

pub fn is_lsp_language(path: &Path) -> bool {
    file_lsp_language(path).is_some()
}

/// `didOpen` for `path` on each of its servers, once per server (see
/// `lsp_open_document`). A server that isn't ready yet is left out; its
/// `Ready` handler opens every matching tab then.
pub fn send_did_open_for(state: &mut State, path: &Path) {
    let keys = lsp_keys_to_open(state, path);
    if keys.is_empty() {
        return;
    }
    let Some(text) = find_editor(state, path).map(|e| e.document.text().to_string()) else {
        return;
    };
    for key in keys {
        lsp_open_document(state, &key, path, text.clone());
        if !key.1.is_companion() {
            request_inlay_hints_for(state, path);
            request_semantic_tokens_for(state, path);
        }
        if key.1 == LspLanguage::Eslint {
            pull_diagnostics_for(state, path);
        }
    }
}

/// Asks ESLint for `path`'s problems, which it doesn't report by itself.
pub fn pull_diagnostics_for(state: &mut State, path: &Path) {
    let eslint = lsp_keys_with_open(state, path).into_iter().find(|(_, lang)| *lang == LspLanguage::Eslint);
    if let Some(uri) = lsp_uri(path)
        && let Some(sender) = eslint.and_then(|key| lsp_sender(state, &key))
    {
        let _ = sender.try_send(LspCommand::PullDiagnostics { uri });
    }
}

/// `copilot_completion`'s own document sync — deliberately not gated by
/// `is_lsp_language` the way `send_did_open_for` is: Copilot suggests for
/// any text file, not just the handful of languages this app has a
/// `LspLanguage`/language-server mapping for.
pub fn send_copilot_did_open_for(state: &mut State, path: &Path) {
    let Some(uri) = lsp_uri(path) else {
        return;
    };
    let Some(text) = find_editor(state, path).map(|e| e.document.text().to_string()) else {
        return;
    };
    if let Some(sender) = state.copilot_completion_sender.as_mut() {
        let _ = sender.try_send(CopilotCompletionCommand::DidOpen { uri, text });
    }
}

pub fn send_copilot_did_change_for(state: &mut State, path: &Path) {
    let Some(uri) = lsp_uri(path) else {
        return;
    };
    let Some(text) = find_editor(state, path).map(|e| e.document.text().to_string()) else {
        return;
    };
    if let Some(sender) = state.copilot_completion_sender.as_mut() {
        let _ = sender.try_send(CopilotCompletionCommand::DidChange { uri, text });
    }
}

pub fn send_copilot_did_close(sender: &mut mpsc::Sender<CopilotCompletionCommand>, path: &Path) {
    if let Some(uri) = lsp_uri(path) {
        let _ = sender.try_send(CopilotCompletionCommand::DidClose { uri });
    }
}

/// Fires the inline-completion request once typing settles — called from
/// `Message::EditSettleTick` right after `flush_pending_edits`, reusing that
/// same debounce rather than a second timer (see `GhostCompletion`'s own
/// doc comment for why "wait for a pause" is the right trigger shape here).
/// Only ever requests for the *active* file: ghost text is a single-cursor,
/// single-view concept, unlike `flush_pending_edits`'s own per-buffer
/// `didChange`/reparse/diff work, which runs for every buffer that changed.
/// Skipped outright while the LSP dot-completion popup is open — showing
/// both at once would visually conflict, and `Tab` can only accept one.
pub fn maybe_trigger_ghost_completion(state: &mut State) {
    if !state.copilot_inline_enabled {
        return;
    }
    let Some(path) = active_file_path(state) else {
        return;
    };
    let Some(editor) = find_editor(state, &path) else {
        return;
    };
    if editor.completions.is_some() {
        return;
    }
    let cursor = editor.cursor;
    let line_text = editor.document.line_text(cursor.line);
    let utf16_char = char_col_to_utf16_col(&line_text, cursor.col);
    let Some(uri) = lsp_uri(&path) else {
        return;
    };
    if let Some(sender) = state.copilot_completion_sender.as_mut() {
        let _ = sender.try_send(CopilotCompletionCommand::Suggest { uri, line: cursor.line as u32, character: utf16_char });
    }
}

/// Whether every char of `text` could plausibly be part of an identifier —
/// used by `EditorInsertText`/`EditorTypeChar` to decide whether typed text
/// should narrow an open completion popup (`refilter_completions`) or close
/// it outright. `false` for an empty string: there's nothing to narrow with.
pub fn is_word_text(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Whether typing `text` keeps an open completion popup, narrowing it down.
/// CSS properties and Tailwind classes have dashes in them.
pub fn continues_completion(editor: &EditorState, text: &str) -> bool {
    use syntax::Language as L;
    let dashed = matches!(editor.language, Some(L::Html | L::Css | L::Scss | L::Json | L::JavaScript | L::Tsx));
    is_word_text(text) || (text == "-" && dashed) || continues_wikilink_completion(editor, text)
}

/// Whether typing `ch` at the end of `line` should ask `server` for
/// completions.
fn triggers_completion(server: LspLanguage, ch: char, line: &str, editor: &EditorState) -> bool {
    let word = ch.is_alphanumeric() || matches!(ch, '-' | '_');
    match server {
        // Attributes come after a space, but only inside a tag.
        LspLanguage::Html => word || "<\"'=/:".contains(ch) || (ch == ' ' && line.rfind('<') > line.rfind('>')),
        LspLanguage::Css => word || ":@#./".contains(ch) || (ch == ' ' && line.trim_end().ends_with(':')),
        LspLanguage::Json => word || "\":".contains(ch),
        LspLanguage::Tailwind => word || " \"'`:/[.!".contains(ch),
        // It would offer to turn any JavaScript word into a tag.
        LspLanguage::Emmet => (word || "!:>+^*).]@}/".contains(ch)) && editor.cursor_in_markup(),
        LspLanguage::Qml => word || ch == '.',
        LspLanguage::Lua => word || ".:".contains(ch),
        LspLanguage::Shell => word || "$/".contains(ch),
        _ => ch == '.' || (ch == ':' && line.ends_with("::")),
    }
}

/// Fires the completion requests that typing `text` triggers: for most
/// servers a `.` or the second `:` of `::`, for others any letter too.
/// Shared by `EditorInsertText` and `EditorTypeChar` — a lone `.`/`:` can
/// arrive through either (auto-pairing never touches either char, so
/// `EditorTypeChar` still passes them straight through to a plain insert),
/// and the trigger condition needs to stay identical on both paths.
pub fn maybe_trigger_completion(state: &mut State, path: &Path, text: &str) {
    let mut chars = text.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else {
        return;
    };
    let Some(editor) = find_editor(state, path) else {
        return;
    };
    let cursor = editor.cursor;
    let line_prefix: String = editor.document.line_text(cursor.line).chars().take(cursor.col).collect();
    let mut keys = lsp_keys_for(state, path);
    keys.retain(|key| {
        state.lsp_servers.get(key).is_some_and(|server| matches!(server.status, LspStatus::Ready))
            && triggers_completion(key.1, ch, &line_prefix, editor)
    });
    if keys.is_empty() {
        return;
    }
    // The `didChange` for the character that triggered this is still sitting
    // in the settle queue; send it before asking, or the server completes
    // against a buffer it has not seen. Only the notification — running the
    // whole settle here would put the 30 ms reparse back on the keystroke
    // path, and on exactly the keystrokes (`.`, `::`) that need to feel
    // fast. The reparse and diff stay queued.
    send_did_change_for(state, path);
    let Some(uri) = lsp_uri(path) else {
        return;
    };
    let character = line_prefix.encode_utf16().count() as u32;
    for key in &keys {
        if let Some(sender) = lsp_sender(state, key) {
            let _ = sender.try_send(LspCommand::Completion {
                uri: uri.clone(),
                line: cursor.line as u32,
                character,
                line_prefix: line_prefix.clone(),
            });
        }
    }
    // The start of the word being typed, for entries that don't say
    // themselves what they replace.
    let typed = if keys.iter().all(|(_, lang)| lang.completes_words()) {
        line_prefix.chars().rev().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).count()
    } else {
        0
    };
    if let Some(editor) = find_editor_mut(state, path) {
        editor.completion_requested = cursor;
        editor.completion_anchor = CursorPos { line: cursor.line, col: cursor.col - typed };
        editor.expect_completions_from(keys.into_iter().map(|(_, lang)| lang).collect());
    }
}

/// blink.cmp's docs delay: the selected completion's documentation shows
/// this long after the selection settles.
pub const COMPLETION_DOCS_DELAY: Duration = Duration::from_millis(200);

/// Whether accepting `item` (plain text `raw`) should add `()`: a function,
/// method or constructor whose insert text has no parens of its own, not
/// already followed by a `(` in the buffer (re-completing `foo|(x)` must
/// not produce `foo()(x)`).
pub fn completion_wants_parens(item: &CompletionItem, raw: &str, editor: &EditorState) -> bool {
    use devscribe_core::lsp::CompletionItemKind;
    let callable = item.kind.is_some_and(|k| {
        k == CompletionItemKind::FUNCTION || k == CompletionItemKind::METHOD || k == CompletionItemKind::CONSTRUCTOR
    });
    if !callable || raw.contains('(') {
        return false;
    }
    let next = editor.document.line_text(editor.cursor.line).chars().nth(editor.cursor.col);
    next != Some('(')
}

/// Fires the LSP signature-help request that typing `(`, `,`, or `)` inside
/// a call triggers — one request per keystroke rather than tracking paren
/// depth client-side, same shape as `maybe_trigger_completion`. `)` is
/// included so leaving a call gets a fresh (likely empty) response that
/// closes the popup, rather than leaving the last argument list's signature
/// stuck on screen.
pub fn maybe_trigger_signature_help(state: &mut State, path: &Path, text: &str) {
    if matches!(text, "(" | "," | ")") {
        request_signature_help(state, path);
    }
}

/// Sends a signature-help request for `path`'s cursor — the typing
/// trigger above, and the leader layer's `g K`.
pub fn request_signature_help(state: &mut State, path: &Path) {
    if !lsp_ready_for(state, path) {
        return;
    }
    let Some(editor) = find_editor(state, path) else {
        return;
    };
    let cursor = editor.cursor;
    let line_text = editor.document.line_text(cursor.line);
    let utf16_char = char_col_to_utf16_col(&line_text, cursor.col);
    let Some(uri) = lsp_uri(path) else {
        return;
    };
    // Same reasoning as `maybe_trigger_completion`: flush the pending
    // `didChange` for this keystroke first so the server sees it.
    send_did_change_for(state, path);
    if let Some(sender) = lsp_sender_for(state, path) {
        let _ = sender.try_send(LspCommand::SignatureHelp {
            uri,
            line: cursor.line as u32,
            character: utf16_char,
        });
    }
    if let Some(editor) = find_editor_mut(state, path) {
        editor.signature_help_anchor = cursor;
    }
}

pub fn send_did_change_for(state: &mut State, path: &Path) {
    // A server that hasn't been sent this file yet gets the whole thing as
    // a `didOpen` instead; a `didChange` for an unknown document is an error.
    let open = lsp_keys_with_open(state, path);
    send_did_open_for(state, path);
    if open.is_empty() {
        return;
    }
    let Some(uri) = lsp_uri(path) else {
        return;
    };
    let Some(text) = find_editor(state, path).map(|e| e.document.text().to_string()) else {
        return;
    };
    for key in open {
        if let Some(sender) = lsp_sender(state, &key) {
            let _ = sender.try_send(LspCommand::DidChange { uri: uri.clone(), text: text.clone() });
        }
    }
}

/// Converts `lsp::InlayHintEntry`s (UTF-16 positions) into char-based
/// `EditorInlayHint`s against the document's *current* text — mirrors
/// `convert_diagnostics`.
pub fn convert_inlay_hints(document: &Document, hints: Vec<lsp::InlayHintEntry>) -> Vec<EditorInlayHint> {
    let mut converted: Vec<EditorInlayHint> = hints
        .into_iter()
        .map(|h| {
            let line = h.line as usize;
            let col = utf16_col_to_char_col(&document.line_text(line), h.character as usize);
            EditorInlayHint { line, col, text: h.text }
        })
        .collect();
    // Document order isn't guaranteed by the spec — sorted the same way
    // `Span`s already are, so a future caller can binary-search this the
    // same way `editor_canvas.rs` does for those.
    converted.sort_by_key(|h| (h.line, h.col));
    converted
}

/// Sends a `textDocument/inlayHint` request for `path`'s whole document
/// (full-document rather than just the visible range — see
/// `LspCommand::InlayHint`'s own doc comment), if `path`'s language is an
/// LSP one and inline type hints (roadmap item 13) aren't turned off for
/// it. Called from `send_did_open_for` and `flush_pending_edits`, the same
/// two call sites `send_did_change_for` has, so a fresh open and every
/// settled edit both keep hints current.
pub fn request_inlay_hints_for(state: &mut State, path: &Path) {
    if !is_lsp_language(path) {
        return;
    }
    let Some(language) = file_lsp_language(path) else {
        return;
    };
    if state.inlay_hints_disabled_languages.contains(language.language_id()) {
        return;
    }
    let Some(uri) = lsp_uri(path) else {
        return;
    };
    let Some(editor) = find_editor(state, path) else {
        return;
    };
    let last_line = editor.document.line_count().saturating_sub(1);
    let last_line_text = editor.document.line_text(last_line);
    let end_character = char_col_to_utf16_col(&last_line_text, last_line_text.chars().count());
    if let Some(sender) = lsp_sender_for(state, path) {
        let _ = sender.try_send(LspCommand::InlayHint {
            uri,
            start_line: 0,
            start_character: 0,
            end_line: last_line as u32,
            end_character,
        });
    }
}

/// Asks for `path`'s semantic tokens (`textDocument/semanticTokens/full`),
/// on open and after every settled edit, like inlay hints. Skipped while
/// "Semantic highlighting" is off.
pub fn request_semantic_tokens_for(state: &mut State, path: &Path) {
    if !state.semantic_highlighting || !is_lsp_language(path) || !lsp_document_open(state, path) {
        return;
    }
    let Some(uri) = lsp_uri(path) else {
        return;
    };
    let Some(sender) = lsp_sender_for(state, path) else {
        return;
    };
    if sender.try_send(LspCommand::SemanticTokens { uri }).is_ok()
        && let Some(editor) = find_editor_mut(state, path)
    {
        editor.semantic_request = Some(editor.edit_seq());
    }
}

pub fn send_did_close(sender: &mut mpsc::Sender<LspCommand>, path: &Path) {
    if !is_lsp_language(path) {
        return;
    }
    if let Some(uri) = lsp_uri(path) {
        let _ = sender.try_send(LspCommand::DidClose { uri });
    }
}

/// Converts `lsp_types::Diagnostic`s (UTF-16 positions) into char-based
/// `EditorDiagnostic`s against the document's *current* text. If edits have
/// raced ahead of a stale diagnostics batch, positions are clamped rather
/// than panicking — see `Document::line_text`.
pub fn convert_diagnostics(document: &Document, diagnostics: Vec<lsp::Diagnostic>) -> Vec<EditorDiagnostic> {
    diagnostics
        .into_iter()
        .map(|d| {
            let start_line = d.range.start.line as usize;
            let end_line = d.range.end.line as usize;
            let start_col =
                utf16_col_to_char_col(&document.line_text(start_line), d.range.start.character as usize);
            let end_col =
                utf16_col_to_char_col(&document.line_text(end_line), d.range.end.character as usize);
            EditorDiagnostic {
                start: CursorPos { line: start_line, col: start_col },
                end: CursorPos { line: end_line, col: end_col },
                severity: d.severity.unwrap_or(lsp::DiagnosticSeverity::ERROR),
                message: d.message,
            }
        })
        .collect()
}

/// Converts one LSP `Location` into a clickable `LocationEntry` — preferring
/// the already-open editor's live buffer for the target line's text and
/// UTF-16-to-char column conversion when the file has one (so a dirty,
/// unsaved file's own in-progress edits are reflected), and falling back to
/// reading the file straight off disk otherwise, since a definition or
/// reference is very often in a file the user hasn't opened yet. `None` if
/// the location's `uri` isn't a `file://` path, or the on-disk read fails.
pub fn location_entry(state: &State, loc: &lsp::Location) -> Option<LocationEntry> {
    let path = loc.uri.to_file_path().ok()?;
    let line_idx = loc.range.start.line as usize;
    let line_text = if let Some(editor) = find_editor(state, &path) {
        editor.document.line_text(line_idx)
    } else {
        std::fs::read_to_string(&path).ok()?.lines().nth(line_idx).unwrap_or("").to_string()
    };
    let col = utf16_col_to_char_col(&line_text, loc.range.start.character as usize);
    Some(LocationEntry {
        path,
        line: line_idx,
        col,
        preview: line_text.trim().chars().take(160).collect(),
    })
}

/// How many lines of context to show above and below the target line in a
/// `PeekPreview` (roadmap item 12) — small enough to stay a glance-sized
/// popup rather than a second editor, generous enough to actually show the
/// shape of a function/import rather than one bare line.
const PEEK_CONTEXT_LINES: usize = 4;

/// Builds the small file-preview `hover_popup.rs` renders under the hover
/// text when hovering an identifier resolves elsewhere (roadmap item 12) —
/// preferring the already-open editor's live buffer, same disk-fallback
/// reasoning as `location_entry` right above. `None` if the location's
/// `uri` isn't a `file://` path, the on-disk read fails, or the target file
/// is empty.
pub fn build_peek_preview(state: &State, loc: &lsp::Location) -> Option<PeekPreview> {
    let path = loc.uri.to_file_path().ok()?;
    let target_line = loc.range.start.line as usize;
    let all_lines: Vec<String> = if let Some(editor) = find_editor(state, &path) {
        (0..editor.document.line_count()).map(|i| editor.document.line_text(i)).collect()
    } else {
        std::fs::read_to_string(&path).ok()?.lines().map(str::to_string).collect()
    };
    if all_lines.is_empty() {
        return None;
    }
    let target_line = target_line.min(all_lines.len() - 1);
    let start_line = target_line.saturating_sub(PEEK_CONTEXT_LINES);
    let end_line = (target_line + PEEK_CONTEXT_LINES + 1).min(all_lines.len());
    Some(PeekPreview { path, start_line, target_line, lines: all_lines[start_line..end_line].to_vec() })
}

/// Turns `workspace/symbol` results into ready-made palette rows — the
/// palette's `#query` mode. Reuses `location_entry`'s same UTF-16-to-char
/// conversion (open-buffer-aware, disk-fallback) so a symbol in a dirty,
/// unsaved file still resolves against its live content rather than
/// whatever's on disk. Entries whose `uri` doesn't resolve to a real file
/// (or that fail the on-disk read) are silently dropped, same as
/// `apply_locations`' own filtering.
pub fn symbol_palette_entries(state: &State, symbols: &[lsp::SymbolEntry]) -> Vec<PaletteEntry> {
    symbols
        .iter()
        .filter_map(|symbol| {
            let entry = location_entry(state, &symbol.location)?;
            let file_name = entry.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let label = match &symbol.container_name {
                Some(container) => format!("{} \u{2014} {container} \u{2022} {file_name}:{}", symbol.name, entry.line + 1),
                None => format!("{} \u{2014} {file_name}:{}", symbol.name, entry.line + 1),
            };
            Some(PaletteEntry {
                label,
                action: PaletteAction::JumpToSymbolLocation { path: entry.path, line: entry.line, col: entry.col },
            })
        })
        .collect()
}

/// Shared landing logic for both `LspEvent::Definition` and
/// `LspEvent::References`: a single result (by far the common case for Go to
/// Definition — most symbols have exactly one) jumps straight there; several
/// results (an overridden method, a trait with multiple impls, or any real
/// Find-All-References with more than one usage) open the Locations dock
/// panel so the user picks; zero results is a toast rather than a silent
/// no-op — a go-to-definition that quietly does nothing reads as "broken",
/// not "there was nothing to find".
pub fn apply_locations(state: &mut State, locations: Vec<lsp::Location>, label: &'static str) -> iced::Task<Message> {
    let mut entries: Vec<LocationEntry> = locations.iter().filter_map(|loc| location_entry(state, loc)).collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    match entries.len() {
        0 => {
            push_toast(state, ToastKind::Warning, format!("No {} found", label.to_lowercase()));
            iced::Task::none()
        }
        1 => {
            let entry = entries.remove(0);
            open_or_focus_file(state, entry.path.clone());
            if let Some(editor) = find_editor_mut(state, &entry.path) {
                editor.click(entry.line, entry.col, false);
            }
            scroll_cursor_into_view(state, leader_pane(state))
        }
        n => {
            state.references_label = format!("{label} \u{2014} {n} results");
            state.references_results = entries;
            state.references_open = true;
            iced::Task::none()
        }
    }
}

/// Spawns a background OS thread that installs `language`'s server binary
/// via the method defined in `server_install::spec_for`. Result arrives as
/// `Message::ServerInstallComplete`.
pub fn start_server_install(language: LspLanguage) -> iced::Task<Message> {
    iced_runtime::task::blocking(move |mut sender| {
        let spec = crate::server_install::spec_for(language);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::server_install::install(&spec)
        }))
        .unwrap_or_else(|_| Err("install panicked unexpectedly".into()));
        let _ = sender.try_send(result);
    })
    .map(move |result| Message::ServerInstallComplete(language, result))
}

pub fn utf16_col_to_char_col(line: &str, utf16_col: usize) -> usize {
    let mut utf16_count = 0usize;
    for (char_idx, ch) in line.chars().enumerate() {
        if utf16_count >= utf16_col {
            return char_idx;
        }
        utf16_count += ch.len_utf16();
    }
    line.chars().count()
}

/// The byte offset in `line` of the UTF-16 column `utf16_col` (clamped to
/// the end of the line).
pub fn utf16_col_to_byte(line: &str, utf16_col: usize) -> usize {
    let mut utf16_count = 0usize;
    for (byte_idx, ch) in line.char_indices() {
        if utf16_count >= utf16_col {
            return byte_idx;
        }
        utf16_count += ch.len_utf16();
    }
    line.len()
}

pub fn char_col_to_utf16_col(line: &str, char_col: usize) -> u32 {
    line.chars().take(char_col).map(|c| c.len_utf16() as u32).sum()
}

/// Language of the currently active file, if it maps to a known LSP language.
pub fn active_lsp_language(state: &State) -> Option<LspLanguage> {
    served_language(state, &active_file_path(state)?)
}

/// Display name of the active language server (for status bar / toasts).
pub fn active_server_name(state: &State) -> &'static str {
    active_lsp_language(state)
        .map(LspLanguage::command)
        .unwrap_or("language server")
}

/// Keyed on `(root, language, restart_token)` so that:
/// - a project switch (new `root`) tears down the old worker automatically
/// - switching the active file to a different language does the same
/// - a successful auto-install increments `restart_token`, forcing iced to
///   respawn the worker so it picks up the newly installed binary
/// - toggling `low_memory` (Rust only, see `State::rust_analyzer_low_memory`)
///   respawns rust-analyzer with the matching `initializationOptions`
/// - so do other folders to find QML modules or Lua definitions in
///
/// Binary resolution happens inside the async stream body so the main thread
/// never blocks: if the binary isn't found, `NeedsInstall` is emitted and
/// the worker exits cleanly.
pub fn lsp_worker(
    (root, language, _token, low_memory, folders): &(PathBuf, LspLanguage, u64, bool, Vec<PathBuf>),
) -> impl iced::futures::Stream<Item = LspEvent> + use<> {
    let root = root.clone();
    let language = *language;
    let folders = folders.clone();
    let init_options = lsp::initialization_options(language, *low_memory);
    iced::stream::channel(32, async move |mut output| {
        use iced::futures::SinkExt as _;
        let spec = crate::server_install::spec_for(language);
        match crate::server_install::resolve_binary(&spec) {
            Some(binary) => lsp::run(root, language, binary, init_options, folders, output).await,
            None => { let _ = output.send(LspEvent::NeedsInstall).await; }
        }
    })
}

/// One project-wide `copilot-language-server` connection dedicated to inline
/// completions — independent of the AI Chat Assist panel's own Copilot
/// connection (`copilot_agent`/`chat_worker`), same reasoning as
/// `devscribe_core::copilot_completion`'s own doc comment: inline
/// completions are useful regardless of which chat provider (or whether the
/// chat panel is even open) is active. Keyed on `(root, restart_token)` —
/// no per-language keying the way `lsp_worker` has, since one server serves
/// every open file. No auto-install path (unlike `lsp_worker`): if
/// `copilot-language-server` isn't on PATH, this reports `Unavailable`
/// directly rather than trying to fetch it.
pub fn copilot_completion_worker(
    (root, _token): &(PathBuf, u64),
) -> impl iced::futures::Stream<Item = CopilotCompletionEvent> + use<> {
    let root = root.clone();
    iced::stream::channel(32, async move |mut output| {
        use iced::futures::SinkExt as _;
        if !crate::server_install::which_binary("copilot-language-server") {
            let _ = output
                .send(CopilotCompletionEvent::Unavailable(
                    "copilot-language-server not found on PATH — install: npm install -g @github/copilot-language-server".to_string(),
                ))
                .await;
            return;
        }
        copilot_completion::run(root, PathBuf::from("copilot-language-server"), output).await;
    })
}

/// Asks the active file's language server what code actions it offers at
/// `line`/`col` — or for the whole selection, if there is one — opening
/// `State::code_actions` for the reply. Diagnostics on the lines in range
/// go along, as the server reported them, since most quick fixes answer
/// one.
pub fn request_code_actions(state: &mut State, line: usize, col: usize) {
    let Some(path) = active_file_path(state) else {
        return;
    };
    if !lsp_ready_for(state, &path) {
        push_toast(state, ToastKind::Warning, "No language server is ready for this file");
        return;
    }
    // The server must see the text on screen.
    flush_pending_edits(state);
    let Some(uri) = lsp_uri(&path) else {
        return;
    };
    let Some(editor) = find_editor(state, &path) else {
        return;
    };
    let document = &editor.document;
    let (start, end) = match editor.selection() {
        Some((a, b)) => (document.line_col(a), document.line_col(b)),
        None => ((line, col), (line, col)),
    };
    let position = |(line, col): (usize, usize)| lsp::Position {
        line: line as u32,
        character: char_col_to_utf16_col(&document.line_text(line), col),
    };
    let range = lsp::Range { start: position(start), end: position(end) };
    let requests: Vec<(LspKey, Vec<lsp::Diagnostic>)> = lsp_keys_with_open(state, &path)
        .into_iter()
        .filter(|(_, lang)| *lang != LspLanguage::Emmet)
        .map(|key| {
            // Each server only knows its own problems.
            let touching = editor
                .lsp_diagnostics
                .get(&key.1)
                .into_iter()
                .flatten()
                .filter(|d| d.range.start.line <= range.end.line && d.range.end.line >= range.start.line)
                .cloned()
                .collect();
            (key, touching)
        })
        .collect();
    state.code_actions = Some(CodeActionMenu {
        path: path.clone(),
        line: range.start.line,
        character: range.start.character,
        at: CursorPos { line: start.0, col: start.1 },
        actions: None,
        waiting: requests.len(),
        selected: 0,
    });
    for (key, diagnostics) in requests {
        if let Some(sender) = lsp_sender(state, &key) {
            let _ = sender.try_send(LspCommand::CodeAction { uri: uri.clone(), range, diagnostics });
        }
    }
}

/// Adds one server's reply to the open menu.
pub fn add_code_actions(state: &mut State, server: LspLanguage, actions: Vec<lsp::CodeActionOrCommand>) {
    let Some(menu) = state.code_actions.as_mut() else {
        return;
    };
    menu.waiting = menu.waiting.saturating_sub(1);
    let mut all = menu.actions.take().unwrap_or_default();
    // Whatever the user already moved to stays selected.
    let selected = (menu.selected > 0).then(|| all.get(menu.selected).map(|(_, action)| code_action_title(action).to_string())).flatten();
    all.extend(actions.into_iter().map(|action| (server, action)));
    if all.is_empty() {
        if menu.waiting == 0 {
            state.code_actions = None;
            push_toast(state, ToastKind::Warning, "No quick fixes here");
        }
        return;
    }
    let all = sort_code_actions(all);
    menu.selected = selected.and_then(|title| all.iter().position(|(_, action)| code_action_title(action) == title)).unwrap_or(0);
    menu.actions = Some(all);
}

/// Orders a code-action reply for the menu: the server's preferred fix
/// first, then quick fixes, then everything else (refactors, source
/// actions), keeping the server's order within each group. Actions the
/// server marks disabled go last; they stay listed so the reason shows.
pub fn sort_code_actions(mut actions: Vec<(LspLanguage, lsp::CodeActionOrCommand)>) -> Vec<(LspLanguage, lsp::CodeActionOrCommand)> {
    fn rank(action: &lsp::CodeActionOrCommand) -> u8 {
        match action {
            lsp::CodeActionOrCommand::Command(_) => 2,
            lsp::CodeActionOrCommand::CodeAction(action) if action.disabled.is_some() => 3,
            lsp::CodeActionOrCommand::CodeAction(action) if action.is_preferred == Some(true) => 0,
            lsp::CodeActionOrCommand::CodeAction(action)
                if action.kind.as_ref().is_some_and(|kind| kind.as_str().starts_with("quickfix")) =>
            {
                1
            }
            lsp::CodeActionOrCommand::CodeAction(_) => 2,
        }
    }
    actions.sort_by_key(|(_, action)| rank(action));
    actions
}

/// The menu label for one code action.
pub fn code_action_title(action: &lsp::CodeActionOrCommand) -> &str {
    match action {
        lsp::CodeActionOrCommand::Command(command) => &command.title,
        lsp::CodeActionOrCommand::CodeAction(action) => &action.title,
    }
}

/// Applies edits from a code action (or a server's `workspace/applyEdit`),
/// opening any file they touch that isn't open yet, so the change can be
/// reviewed and undone like any other edit before it's saved.
pub fn apply_workspace_edit(state: &mut State, label: &str, edits: Vec<(lsp::Url, Vec<lsp::TextEdit>)>) {
    let mut changed = 0usize;
    for (uri, text_edits) in edits {
        let Ok(path) = uri.to_file_path() else { continue };
        ensure_file_open(state, &path);
        if find_editor_mut(state, &path).is_some_and(|editor| editor.apply_text_edits(&text_edits)) {
            changed += 1;
            mark_edited(state, &path);
        }
    }
    if changed > 1 {
        push_toast(state, ToastKind::Success, format!("{label} \u{2014} changed {changed} files"));
    }
}
