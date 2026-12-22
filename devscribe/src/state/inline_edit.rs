//! Inline AI edit (kit #76) and "Fix with AI" on diagnostics (kit #77).
//!
//! Select some code, press Ctrl+Shift+K (or "Edit with AI…" in the editor's
//! context menu), describe the change, and a panel right under the code
//! shows the proposed replacement as a diff. Accept puts it in the buffer
//! as one undo step; nothing is saved. "Fix with AI" is the same panel
//! started from a diagnostic: the region is the problem's lines plus a few
//! around them, and the instruction is filled in and sent straight away.
//!
//! Uses the Claude Code CLI one-shot (`run_claude_once_untrimmed`, no tools,
//! nothing saved), the same way the Notes AI helpers do, so it works
//! whether or not the chat panel is open.

use super::*;

/// How many lines around the region go along as context, each side.
const CONTEXT_LINES: usize = 200;
/// ...and at most this many chars of them, each side.
const CONTEXT_CHARS: usize = 24_000;
/// Lines added above and below a diagnostic for "Fix with AI".
const FIX_MARGIN: usize = 3;

const SYSTEM_PROMPT: &str = "You are a precise code editing tool inside a code editor. You get part of a source file: the context before, the REGION to change, and the context after, plus an instruction. Reply with only the new text that replaces REGION: no explanations, no Markdown code fences, no context lines from outside the region. Keep the file's indentation style and the region's base indentation. Keep the lines of the region that should stay. If nothing needs to change, reply with the region unchanged.";

#[derive(Debug, Clone)]
pub struct InlineEdit {
    pub path: PathBuf,
    /// The region, as a char range of the buffer. Always whole lines.
    pub start: usize,
    pub end: usize,
    pub first_line: usize,
    pub last_line: usize,
    /// The region's text when the edit started; Accept checks it's still
    /// there before replacing it.
    pub original: String,
    pub instruction: String,
    /// The instruction the current proposal answers.
    pub asked: Option<String>,
    pub busy: bool,
    pub proposal: Option<Result<String, String>>,
    /// Bumped per request, so a late answer to an abandoned one is dropped.
    pub generation: u64,
    /// Set for "Fix with AI": the diagnostic being fixed.
    pub fix: Option<String>,
}

impl InlineEdit {
    /// Whether Enter should accept the proposal rather than ask again.
    pub fn ready_to_accept(&self) -> bool {
        matches!(self.proposal, Some(Ok(_))) && !self.busy && self.asked.as_deref() == Some(self.instruction.trim())
    }
}

#[derive(Debug, Clone)]
pub enum InlineEditMsg {
    /// Start on the active editor's selection, or its cursor line.
    Start,
    /// "Fix with AI" for the diagnostic at the active editor's cursor.
    FixAtCursor,
    /// "Fix with AI" for the diagnostic at this spot (Problems panel,
    /// context menu). Opens the file first.
    FixAt(PathBuf, CursorPos),
    Input(String),
    /// Enter in the instruction box: ask, or accept a ready proposal.
    Submit,
    /// Ask again with the same instruction.
    Retry,
    Result(u64, Result<String, String>),
    Accept,
    Cancel,
}

pub fn inline_edit_input_id() -> iced::widget::Id {
    iced::widget::Id::new("inline-edit-input")
}

pub fn update_inline_edit(state: &mut State, message: InlineEditMsg) -> iced::Task<Message> {
    match message {
        InlineEditMsg::Start => start_inline_edit(state),
        InlineEditMsg::FixAtCursor => {
            let Some(path) = active_file_path(state) else { return iced::Task::none() };
            let Some(cursor) = find_editor(state, &path).map(|e| e.cursor) else { return iced::Task::none() };
            start_fix(state, path, cursor)
        }
        InlineEditMsg::FixAt(path, pos) => {
            let jump = jump_to_location(state, path.clone(), pos);
            iced::Task::batch([jump, start_fix(state, path, pos)])
        }
        InlineEditMsg::Input(text) => {
            if let Some(edit) = state.inline_edit.as_mut() {
                edit.instruction = text;
            }
            iced::Task::none()
        }
        InlineEditMsg::Submit => {
            if state.inline_edit.as_ref().is_some_and(InlineEdit::ready_to_accept) {
                accept_inline_edit(state)
            } else {
                run_inline_edit(state)
            }
        }
        InlineEditMsg::Retry => run_inline_edit(state),
        InlineEditMsg::Result(generation, result) => {
            if let Some(edit) = state.inline_edit.as_mut().filter(|e| e.generation == generation) {
                edit.busy = false;
                let crlf = edit.original.contains("\r\n");
                edit.proposal = Some(result.map(|out| clean_answer(&out, crlf)));
            }
            iced::Task::none()
        }
        InlineEditMsg::Accept => accept_inline_edit(state),
        InlineEditMsg::Cancel => {
            state.inline_edit = None;
            iced::Task::none()
        }
    }
}

/// The whole-line region `first..=last` of `editor`, as a char range that
/// stops before the last line's line ending.
fn line_region(editor: &EditorState, first: usize, last: usize) -> (usize, usize) {
    let doc = &editor.document;
    let last = last.min(doc.line_count().saturating_sub(1));
    let first = first.min(last);
    (doc.char_index(first, 0), doc.char_index(last, doc.line_len_chars(last)))
}

fn begin(state: &mut State, path: PathBuf, first: usize, last: usize, instruction: String, fix: Option<String>) -> bool {
    let Some(editor) = find_editor(state, &path) else { return false };
    let last = last.min(editor.document.line_count().saturating_sub(1));
    let first = first.min(last);
    let (start, end) = line_region(editor, first, last);
    let original = editor.document.text().slice(start..end).to_string();
    let generation = state.inline_edit.as_ref().map_or(0, |e| e.generation) + 1;
    state.inline_edit = Some(InlineEdit {
        path,
        start,
        end,
        first_line: first,
        last_line: last,
        original,
        instruction,
        asked: None,
        busy: false,
        proposal: None,
        generation,
        fix,
    });
    true
}

fn start_inline_edit(state: &mut State) -> iced::Task<Message> {
    let Some(path) = active_file_path(state) else { return iced::Task::none() };
    let Some(editor) = find_editor(state, &path) else { return iced::Task::none() };
    let (first, last) = match editor.selection() {
        Some((a, b)) => {
            let (first, _) = editor.document.line_col(a);
            let (mut last, end_col) = editor.document.line_col(b);
            // A selection that ends at the start of a line doesn't include it.
            if end_col == 0 && last > first {
                last -= 1;
            }
            (first, last)
        }
        None => (editor.cursor.line, editor.cursor.line),
    };
    if !begin(state, path, first, last, String::new(), None) {
        return iced::Task::none();
    }
    iced::widget::operation::focus(inline_edit_input_id())
}

/// The diagnostic "Fix with AI" goes for at `pos`: one that covers it,
/// else the most severe on its line.
pub fn diagnostic_at(editor: &EditorState, pos: CursorPos) -> Option<EditorDiagnostic> {
    let on_line: Vec<&EditorDiagnostic> = editor.diagnostics.iter().filter(|d| d.start.line <= pos.line && pos.line <= d.end.line).collect();
    let covers = |d: &&&EditorDiagnostic| (d.start.line, d.start.col) <= (pos.line, pos.col) && (pos.line, pos.col) <= (d.end.line, d.end.col);
    on_line
        .iter()
        .find(covers)
        .or_else(|| on_line.iter().min_by_key(|d| severity_rank(d.severity)))
        .map(|d| (*d).clone())
}

fn severity_rank(severity: lsp::DiagnosticSeverity) -> u8 {
    match severity {
        lsp::DiagnosticSeverity::ERROR => 0,
        lsp::DiagnosticSeverity::WARNING => 1,
        lsp::DiagnosticSeverity::INFORMATION => 2,
        _ => 3,
    }
}

fn severity_word(severity: lsp::DiagnosticSeverity) -> &'static str {
    match severity {
        lsp::DiagnosticSeverity::ERROR => "error",
        lsp::DiagnosticSeverity::WARNING => "warning",
        lsp::DiagnosticSeverity::INFORMATION => "issue",
        _ => "hint",
    }
}

fn start_fix(state: &mut State, path: PathBuf, pos: CursorPos) -> iced::Task<Message> {
    let Some(editor) = find_editor(state, &path) else { return iced::Task::none() };
    let Some(diagnostic) = diagnostic_at(editor, pos) else {
        push_toast(state, ToastKind::Warning, "No problem at the cursor to fix");
        return iced::Task::none();
    };
    let first = diagnostic.start.line.saturating_sub(FIX_MARGIN);
    let last = diagnostic.end.line + FIX_MARGIN;
    let message = diagnostic.message.lines().next().unwrap_or_default().to_string();
    let instruction = format!("Fix this {} on line {}: {message}", severity_word(diagnostic.severity), diagnostic.start.line + 1);
    let full = format!("{} on line {}: {}", severity_word(diagnostic.severity), diagnostic.start.line + 1, diagnostic.message);
    if !begin(state, path, first, last, instruction, Some(full)) {
        return iced::Task::none();
    }
    run_inline_edit(state)
}

/// The prompt for the current region: file and language, the instruction,
/// then the region between its context.
fn build_prompt(state: &State, edit: &InlineEdit) -> Option<String> {
    let editor = find_editor(state, &edit.path)?;
    let doc = &editor.document;
    let rope = doc.text();
    let before_start = doc.char_index(edit.first_line.saturating_sub(CONTEXT_LINES), 0);
    let mut before = rope.slice(before_start..edit.start).to_string();
    if before.chars().count() > CONTEXT_CHARS {
        let skip = before.chars().count() - CONTEXT_CHARS;
        before = before.chars().skip(skip).collect();
    }
    let after_line = (edit.last_line + CONTEXT_LINES).min(doc.line_count().saturating_sub(1));
    let after_end = doc.char_index(after_line, doc.line_len_chars(after_line)).max(edit.end);
    let after: String = rope.slice(edit.end..after_end).to_string().chars().take(CONTEXT_CHARS).collect();
    let name = edit.path.strip_prefix(&state.root).unwrap_or(&edit.path).display().to_string();
    let language = editor.language.map(|l| format!("{l:?}").to_lowercase()).unwrap_or_else(|| "plain text".into());
    let mut prompt = format!("File: {name} (language: {language})\nInstruction: {}\n", edit.instruction.trim());
    if let Some(fix) = &edit.fix {
        prompt.push_str(&format!("Diagnostic reported by the language server: {fix}\n"));
    }
    prompt.push_str(&format!("\n<context_before>\n{before}</context_before>\n<region>\n{}\n</region>\n<context_after>{after}\n</context_after>\n", edit.original));
    Some(prompt)
}

fn run_inline_edit(state: &mut State) -> iced::Task<Message> {
    let Some(edit) = state.inline_edit.as_ref() else { return iced::Task::none() };
    if edit.instruction.trim().is_empty() {
        return iced::Task::none();
    }
    let Some(prompt) = build_prompt(state, edit) else { return iced::Task::none() };
    let edit = state.inline_edit.as_mut().expect("checked above");
    edit.generation += 1;
    edit.busy = true;
    edit.proposal = None;
    edit.asked = Some(edit.instruction.trim().to_string());
    let generation = edit.generation;
    iced::Task::perform(async move { run_claude_once_untrimmed(SYSTEM_PROMPT, &prompt) }, move |result| {
        Message::InlineEdit(InlineEditMsg::Result(generation, result))
    })
}

/// The model's answer as replacement text: a code fence or `<region>`
/// tags around it come off, and so do blank lines before and after it, but
/// the first line's indentation stays. Lines end in `\r\n` when `crlf`.
pub fn clean_answer(out: &str, crlf: bool) -> String {
    let mut lines: Vec<&str> = out.trim_end().lines().collect();
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    let wrapped = |lines: &[&str], open: fn(&str) -> bool, close: &str| {
        lines.len() >= 2 && open(lines[0].trim()) && lines.last().is_some_and(|l| l.trim() == close)
    };
    if wrapped(&lines, |l| l.starts_with("```"), "```") || wrapped(&lines, |l| l == "<region>", "</region>") {
        lines.remove(0);
        lines.pop();
    }
    lines.join(if crlf { "\r\n" } else { "\n" })
}

fn accept_inline_edit(state: &mut State) -> iced::Task<Message> {
    let Some(edit) = state.inline_edit.clone() else { return iced::Task::none() };
    let Some(Ok(replacement)) = edit.proposal.clone() else { return iced::Task::none() };
    let Some(editor) = find_editor_mut(state, &edit.path) else {
        state.inline_edit = None;
        return iced::Task::none();
    };
    // Re-read the region's lines rather than trusting the stored range: a
    // change typed right at the region's end wouldn't move it.
    let in_range = edit.last_line < editor.document.line_count();
    let (region_start, region_end) = line_region(editor, edit.first_line, edit.last_line);
    let rope = editor.document.text();
    if !in_range || region_start != edit.start || rope.slice(region_start..region_end) != edit.original {
        if let Some(edit) = state.inline_edit.as_mut() {
            edit.proposal = Some(Err("The code changed since this was asked. Press Enter to ask again.".into()));
            edit.asked = None;
        }
        return iced::Task::none();
    }
    let (start, end) = (rope.char_to_byte(region_start), rope.char_to_byte(region_end));
    editor.replace_byte_ranges(&[(start..end, replacement.clone())]);
    let landing = (edit.start + replacement.chars().count()).min(editor.document.text().len_chars());
    editor.cursor = editor.document.line_col(landing).into();
    editor.selection_anchor = None;
    state.inline_edit = None;
    mark_edited(state, &edit.path);
    scroll_cursor_into_view(state, Pane::Primary)
}

#[cfg(test)]
#[path = "../tests/inline_edit.rs"]
mod tests;
