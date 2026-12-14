//! Small text helpers: word/char classes, bracket pairs, import-line detection.

use super::*;

/// How long the mouse has to rest on the same cell, motionless, before a
/// `textDocument/hover` request fires for it — long enough that sweeping the
/// mouse across a line while reading doesn't fire a request per character,
/// short enough that pausing to actually look at something shows docs
/// promptly.
pub const HOVER_DWELL: Duration = Duration::from_millis(300);

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum CharClass {
    Word,
    Space,
    Other,
}

pub fn char_class(c: char) -> CharClass {
    if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else if c.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Other
    }
}

/// The `[start, end)` column range of the identifier run at `(line, col)` on
/// `document`, if any — the word-boundary primitive behind `EditorState::
/// word_at`/`word_occurrences` (both need `self` for their own reasons —
/// `word_at` to materialize the text, `word_occurrences` to scan the whole
/// buffer) and, taking a bare `&Document` rather than `&EditorState`, also
/// directly usable from `EditorCanvas` (which only ever holds a `Document`
/// clone, not a full `EditorState`) to hit-test the mouse for the
/// Ctrl-hover pointer cursor.
pub fn word_range_at(document: &Document, line: usize, col: usize) -> Option<(usize, usize)> {
    let len = document.line_len_chars(line);
    if len == 0 {
        return None;
    }
    let idx = col.min(len - 1);
    let class_at = |i: usize| document.line_char(line, i).map(char_class);
    if class_at(idx) != Some(CharClass::Word) {
        return None;
    }
    let mut start = idx;
    while start > 0 && class_at(start - 1) == Some(CharClass::Word) {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < len && class_at(end) == Some(CharClass::Word) {
        end += 1;
    }
    Some((start, end))
}

/// The identifier text at `(line, col)` on `document`, if any —
/// `word_range_at` plus materializing the run it finds into a `String`.
/// Bare-`&Document` for the same reason `word_range_at` is: usable directly
/// from `EditorCanvas` (Ctrl+Click's jump-to-first-occurrence, below) as
/// well as `EditorState::word_at`.
pub fn word_text_at(document: &Document, line: usize, col: usize) -> Option<String> {
    let (start, end) = word_range_at(document, line, col)?;
    Some((start..end).filter_map(|i| document.line_char(line, i)).collect())
}

/// The absolute char range of the *first* occurrence of `word` in
/// `document`, scanning from the very start of the buffer — same
/// identifier-run definition (`char_class`) `word_range_at`/
/// `EditorState::word_occurrences` use. Stops at the first match rather
/// than collecting every one (unlike `word_occurrences`, which needs them
/// all for the highlight overlay): Ctrl+Click's jump-to-first-occurrence
/// only ever wants the earliest, so there's no reason to keep scanning a
/// large file past it. `None` only for an empty `word` — never reached via
/// `word_at`/`word_text_at`, which never return one.
pub fn first_word_occurrence(document: &Document, word: &str) -> Option<(usize, usize)> {
    if word.is_empty() {
        return None;
    }
    let mut run_start: Option<usize> = None;
    let mut run = String::new();
    for (i, c) in document.text().chars().enumerate() {
        if char_class(c) == CharClass::Word {
            if run_start.is_none() {
                run_start = Some(i);
                run.clear();
            }
            run.push(c);
            continue;
        }
        if let Some(start) = run_start.take()
            && run == word
        {
            return Some((start, i));
        }
    }
    if let Some(start) = run_start
        && run == word
    {
        return Some((start, document.text().len_chars()));
    }
    None
}

/// The closing half of an auto-paired opener — `None` for anything that
/// isn't one, in particular the closers themselves (`)` doesn't open a pair
/// of its own). See `EditorState::type_char`.
pub fn closer_for(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        _ => None,
    }
}

/// Whether `c` is a closing bracket or a quote — quotes count because they
/// close *themselves*, which is what makes typing a second `"` right before
/// an auto-inserted one a skip-over rather than a double-insert.
pub fn is_closer(c: char) -> bool {
    matches!(c, ')' | ']' | '}' | '"' | '\'' | '`')
}

/// Whether `language` has import/use syntax `is_import_line` recognizes at
/// all — the command palette's "Organize Imports"/"Remove Unused Imports"
/// entries and the editor context menu's own row are gated on this, so
/// e.g. a JSON or Markdown buffer never offers an action that could only
/// ever be a no-op.
pub fn language_supports_imports(language: syntax::Language) -> bool {
    matches!(
        language,
        syntax::Language::Rust
            | syntax::Language::Python
            | syntax::Language::JavaScript
            | syntax::Language::TypeScript
            | syntax::Language::Tsx
            | syntax::Language::Java
    )
}

/// Whether `trimmed` (a buffer line with leading/trailing whitespace already
/// stripped) reads as a single-line import/use statement in `language` —
/// `EditorState::organize_imports`'s and `remove_unused_imports`'s own unit
/// of work. Deliberately conservative: a multi-line grouped import (Rust's
/// `use foo::{\n    a,\n    b,\n};`, TS's multi-line `import {\n  a,\n} from
/// "x";`) is recognized on none of its lines rather than guessed at from a
/// fragment, which just means it's left out of the sort/quick-fix — safer
/// than reordering or deleting half of a statement that spans lines.
pub(super) fn is_import_line(language: syntax::Language, trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    match language {
        syntax::Language::Rust => {
            let after_vis = trimmed
                .strip_prefix("pub(crate) ")
                .or_else(|| trimmed.strip_prefix("pub(super) "))
                .or_else(|| trimmed.strip_prefix("pub(self) "))
                .or_else(|| trimmed.strip_prefix("pub "))
                .unwrap_or(trimmed);
            after_vis.starts_with("use ") && trimmed.ends_with(';')
        }
        syntax::Language::Python => trimmed.starts_with("import ") || trimmed.starts_with("from "),
        syntax::Language::JavaScript | syntax::Language::TypeScript | syntax::Language::Tsx => {
            trimmed.starts_with("import ") && !trimmed.ends_with('{') && !trimmed.ends_with(',')
        }
        syntax::Language::Java => {
            let after_static = trimmed.strip_prefix("import static ").unwrap_or(trimmed);
            after_static.starts_with("import ") && trimmed.ends_with(';')
        }
        _ => false,
    }
}

/// Whether an LSP diagnostic's own message text reads as "this import is
/// unused" — every server this app talks to words it differently
/// (rust-analyzer: "unused import: `...`"; pyright: "Import \"x\" is not
/// accessed"; typescript-language-server: "'x' is declared but its value is
/// never read."; jdtls: "The import x.y.Z is never used"), so this checks
/// the handful of substrings each one actually emits rather than any single
/// canonical phrase. Deliberately loose (the ts-language-server phrasing in
/// particular is identical for an unused local variable, not just an
/// unused import) — callers are expected to also confirm the diagnostic's
/// own line looks like an import statement (`is_import_line`) before acting
/// on this, which is what actually rules out a false positive rather than
/// this string match alone.
pub(super) fn is_unused_import_message(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.starts_with("unused import")
        || m.contains("is not accessed")
        || m.contains("imported but unused")
        || m.contains("is declared but its value is never read")
        || (m.contains("import") && m.contains("never used"))
}
