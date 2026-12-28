//! Cursor breadcrumbs: the stack of enclosing named/control-flow scopes at
//! a byte offset — e.g. `ledger::engine › settle_batch › for (id, amount)
//! in delta`, ported from `DevScribe.dc.html`'s breadcrumb strip.
//!
//! This runs its own `tree_sitter::Parser` rather than reusing
//! `syntax::Highlighter`: `tree_sitter_highlight::Highlighter::highlight`
//! parses internally but only ever streams out highlight events, never the
//! `Tree` it built to produce them — there's no accessor for it. Landmark
//! extraction needs the real tree (ancestors, named fields), which
//! highlighting doesn't.
//!
//! Two different costs, kept apart on purpose:
//!
//! - **Parsing** (`parse`) happens once per edit-settle, alongside
//!   `rehighlight_with` — see `EditorState::reparse_now`. It's a second
//!   full-document parse on top of the highlighter's own, so it roughly
//!   doubles the settle-time syntax cost, but that cost was already moved
//!   off the keystroke path; see `devscribe/src/state.rs`'s `EDIT_SETTLE`
//!   doc for why a per-keystroke reparse is the thing that must never
//!   happen again.
//! - **Walking** the already-parsed tree for a new cursor position
//!   (`breadcrumbs_at`) is cheap regardless of file size: it only reads the
//!   handful of small byte ranges the matched landmark nodes cover, via
//!   `Rope::get_byte_slice`, never the whole buffer. This is what runs on
//!   every `view()` — every cursor move, every caret blink.

use ropey::Rope;
use tree_sitter::{Node, Parser};

use crate::syntax::Language;

pub use tree_sitter::Tree;

/// What kind of scope a breadcrumb segment names — drives its glyph and
/// accent in the UI layer, kept out of this crate (no windowing/color deps
/// here, same reasoning as `theme::Rgba` staying a plain float struct).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrumbKind {
    Module,
    Type,
    Function,
    Closure,
    Loop,
    Conditional,
    Match,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    pub kind: CrumbKind,
    pub label: String,
    /// The enclosing node's own start byte — for the breadcrumb strip's
    /// "click to jump to this scope" (roadmap item 10): converted to a
    /// `(line, col)` by the caller (`Document::line_col`, this crate has no
    /// UI-side cursor type to return one in directly).
    pub start_byte: usize,
    /// A one-line signature/header for the breadcrumb strip's hover
    /// tooltip (roadmap item 10) — the node's own source from its start up
    /// to wherever its body begins (`fn foo(a: i32) -> i32`, `struct Foo`,
    /// `impl Display for Point`), collapsed and capped the same way
    /// `HeaderUpTo` labels already are. Falls back to `label` itself for a
    /// node with no recognizable body field (rare: covers only the odd
    /// grammar construct with no `body`/`consequence` field at all) or a
    /// crumb whose `label` already *is* that computed header (every
    /// control-flow crumb).
    pub header: String,
}

/// Cap on a control-flow crumb's label — these have no real name to key
/// off, so the breadcrumb shows the node's own leading source text (e.g.
/// `for (id, amount) in delta`) instead. Same reasoning and rough budget as
/// `search`'s `PREVIEW_CONTEXT_CHARS`: keeps a pathological one-line `if`
/// chain from producing a breadcrumb that's a screen-width string.
const MAX_HEADER_CHARS: usize = 48;

/// How a landmark node's label is read off the tree.
enum LabelRule {
    /// The named field's own source text, verbatim — a real identifier.
    Field(&'static str),
    /// Rust `impl_item`: `{trait} for {type}`, or just `{type}` when
    /// there's no `trait` field (an inherent impl). Its own rule because
    /// `impl` has no `name` field at all — `type`/`trait` are the only
    /// named children.
    RustImpl,
    /// C++ `function_definition`: the name lives inside `declarator`
    /// (`function_declarator` wrapping a plain, pointer-qualified, or
    /// scope-qualified identifier) — see `cpp_declarator_name`.
    CppFunctionName,
    /// No real name: the node's own source text from its start up to (not
    /// including) the named field that opens its body, trimmed to one line
    /// and capped at `MAX_HEADER_CHARS`. Covers every control-flow landmark
    /// (`for (id, amount) in delta`, `if err.is_some()`, `match op`) and
    /// anonymous closures/lambdas (`|id, amount|`, `(id, amount) =>`).
    HeaderUpTo(&'static str),
}

struct Landmark {
    node_kind: &'static str,
    kind: CrumbKind,
    label: LabelRule,
}

macro_rules! landmarks {
    ($($node_kind:literal => $kind:ident, $label:expr;)*) => {
        &[$(Landmark { node_kind: $node_kind, kind: CrumbKind::$kind, label: $label }),*]
    };
}

use LabelRule::*;

/// Verified against each grammar's own `src/node-types.json` (field names
/// vary in ways guessing would get wrong — e.g. Rust `impl_item` has no
/// `name` field, C++ `function_definition`'s name is buried in
/// `declarator`, and `if`-family nodes anchor on `consequence` rather than
/// `body`).
const RUST_LANDMARKS: &[Landmark] = landmarks! {
    "mod_item" => Module, Field("name");
    "struct_item" => Type, Field("name");
    "enum_item" => Type, Field("name");
    "trait_item" => Type, Field("name");
    "impl_item" => Type, RustImpl;
    "function_item" => Function, Field("name");
    "closure_expression" => Closure, HeaderUpTo("body");
    "for_expression" => Loop, HeaderUpTo("body");
    "while_expression" => Loop, HeaderUpTo("body");
    "loop_expression" => Loop, HeaderUpTo("body");
    "if_expression" => Conditional, HeaderUpTo("consequence");
    "match_expression" => Match, HeaderUpTo("body");
};

const PYTHON_LANDMARKS: &[Landmark] = landmarks! {
    "class_definition" => Type, Field("name");
    "function_definition" => Function, Field("name");
    "for_statement" => Loop, HeaderUpTo("body");
    "while_statement" => Loop, HeaderUpTo("body");
    "if_statement" => Conditional, HeaderUpTo("consequence");
};

/// Shared by JavaScript and TypeScript: their node kinds and field names
/// line up exactly for everything here (checked against both grammars'
/// `node-types.json`). A kind absent from plain JS's grammar (there is
/// none among these — `interface_declaration` is TS-only but simply never
/// matches when parsing JS) costs nothing.
const JS_TS_LANDMARKS: &[Landmark] = landmarks! {
    "class_declaration" => Type, Field("name");
    "abstract_class_declaration" => Type, Field("name");
    "interface_declaration" => Type, Field("name");
    "function_declaration" => Function, Field("name");
    "function_expression" => Function, Field("name");
    "method_definition" => Function, Field("name");
    "arrow_function" => Closure, HeaderUpTo("body");
    "for_statement" => Loop, HeaderUpTo("body");
    "for_in_statement" => Loop, HeaderUpTo("body");
    "while_statement" => Loop, HeaderUpTo("body");
    "if_statement" => Conditional, HeaderUpTo("consequence");
    "switch_statement" => Match, HeaderUpTo("body");
};

const JAVA_LANDMARKS: &[Landmark] = landmarks! {
    "class_declaration" => Type, Field("name");
    "interface_declaration" => Type, Field("name");
    "enum_declaration" => Type, Field("name");
    "method_declaration" => Function, Field("name");
    "constructor_declaration" => Function, Field("name");
    "lambda_expression" => Closure, HeaderUpTo("body");
    "for_statement" => Loop, HeaderUpTo("body");
    "enhanced_for_statement" => Loop, HeaderUpTo("body");
    "while_statement" => Loop, HeaderUpTo("body");
    "if_statement" => Conditional, HeaderUpTo("consequence");
    "switch_expression" => Match, HeaderUpTo("body");
};

const CPP_LANDMARKS: &[Landmark] = landmarks! {
    "namespace_definition" => Module, Field("name");
    "class_specifier" => Type, Field("name");
    "struct_specifier" => Type, Field("name");
    "function_definition" => Function, CppFunctionName;
    "lambda_expression" => Closure, HeaderUpTo("body");
    "for_statement" => Loop, HeaderUpTo("body");
    "while_statement" => Loop, HeaderUpTo("body");
    "if_statement" => Conditional, HeaderUpTo("consequence");
    "switch_statement" => Match, HeaderUpTo("body");
};

/// A QML object's crumb is its type. Its functions are JavaScript's.
const QML_LANDMARKS: &[Landmark] = landmarks! {
    "ui_object_definition" => Type, Field("type_name");
    "ui_object_definition_binding" => Type, Field("type_name");
    "ui_inline_component" => Type, Field("name");
    "ui_signal" => Function, Field("name");
    "function_declaration" => Function, Field("name");
    "function_expression" => Function, Field("name");
    "arrow_function" => Closure, HeaderUpTo("body");
    "for_statement" => Loop, HeaderUpTo("body");
    "for_in_statement" => Loop, HeaderUpTo("body");
    "while_statement" => Loop, HeaderUpTo("body");
    "if_statement" => Conditional, HeaderUpTo("consequence");
    "switch_statement" => Match, HeaderUpTo("body");
};

const LUA_LANDMARKS: &[Landmark] = landmarks! {
    "function_declaration" => Function, Field("name");
    "function_definition" => Closure, HeaderUpTo("body");
    "for_statement" => Loop, HeaderUpTo("body");
    "while_statement" => Loop, HeaderUpTo("body");
    "if_statement" => Conditional, HeaderUpTo("consequence");
};

/// `None` for languages with no meaningful "function/loop" concept
/// (JSON/TOML/YAML/XML/INI/Markdown) — the same boundary `lsp::LspLanguage`
/// already draws around "code with language intelligence" — or for a
/// language whose landmark table just isn't written yet (Kotlin/Swift/Shell: they
/// have syntax highlighting via `syntax::Language` but no breadcrumb support
/// here, a separate, unstarted piece of work). Private: `Landmark` itself
/// has no reason to be public, so this stays an internal detail of
/// `breadcrumbs_at` rather than something a caller resolves up front.
fn landmarks_for(language: Language) -> Option<&'static [Landmark]> {
    match language {
        Language::Rust => Some(RUST_LANDMARKS),
        Language::Python => Some(PYTHON_LANDMARKS),
        Language::JavaScript | Language::TypeScript | Language::Tsx => Some(JS_TS_LANDMARKS),
        Language::Java => Some(JAVA_LANDMARKS),
        Language::Cpp => Some(CPP_LANDMARKS),
        Language::Qml => Some(QML_LANDMARKS),
        Language::Lua => Some(LUA_LANDMARKS),
        Language::Json
        | Language::Html
        | Language::Css
        | Language::Scss
        | Language::Toml
        | Language::Yaml
        | Language::Xml
        | Language::Ini
        | Language::Markdown
        | Language::Kotlin
        | Language::Swift
        | Language::Shell
        | Language::Hyprlang
        | Language::CMake => None,
    }
}

fn ts_language(language: Language) -> Option<tree_sitter::Language> {
    // Same shape as `syntax::config_for`: a grammar left out of the build
    // (see the `lang-*` features) falls through to `None`, i.e. no outline.
    #[allow(unreachable_patterns)]
    match language {
        #[cfg(feature = "lang-rust")]
        Language::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
        #[cfg(feature = "lang-python")]
        Language::Python => Some(tree_sitter_python::LANGUAGE.into()),
        #[cfg(feature = "lang-javascript")]
        Language::JavaScript => Some(tree_sitter_javascript::LANGUAGE.into()),
        #[cfg(feature = "lang-typescript")]
        Language::TypeScript => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        #[cfg(feature = "lang-typescript")]
        Language::Tsx => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
        #[cfg(feature = "lang-java")]
        Language::Java => Some(tree_sitter_java::LANGUAGE.into()),
        #[cfg(feature = "lang-cpp")]
        Language::Cpp => Some(tree_sitter_cpp::LANGUAGE.into()),
        #[cfg(feature = "lang-qml")]
        Language::Qml => Some(tree_sitter_qmljs::LANGUAGE.into()),
        #[cfg(feature = "lang-lua")]
        Language::Lua => Some(tree_sitter_lua::LANGUAGE.into()),
        _ => None,
    }
}

/// A parser for one buffer that reuses its previous tree, so a settle after
/// a small edit re-parses only what the edit touched instead of the whole
/// file, reading straight from the rope rather than a `String` copy.
///
/// The caller keeps the `Tree` and must report every edit to it with
/// `Tree::edit` (see `input_edit`) before the next `reparse`; a buffer
/// replaced wholesale (undo, line-ending conversion) passes `None` instead.
pub struct IncrementalParser {
    parser: Parser,
}

impl IncrementalParser {
    /// `None` for a language with no grammar wired here.
    pub fn new(language: Language) -> Option<Self> {
        let ts_lang = ts_language(language)?;
        let mut parser = Parser::new();
        parser.set_language(&ts_lang).ok()?;
        Some(Self { parser })
    }

    /// Parses `rope`, reusing the unchanged parts of `old` (already edited
    /// to match `rope`) when given.
    pub fn reparse(&mut self, rope: &Rope, old: Option<&Tree>) -> Option<Tree> {
        let len = rope.len_bytes();
        let mut read = |byte: usize, _: tree_sitter::Point| -> &[u8] {
            if byte >= len {
                return &[];
            }
            let (chunk, chunk_start, _, _) = rope.chunk_at_byte(byte);
            &chunk.as_bytes()[byte - chunk_start..]
        };
        self.parser.parse_with_options(&mut read, old, None)
    }
}

/// tree-sitter's (row, byte column) for `byte` in `rope`.
fn point_at(rope: &Rope, byte: usize) -> tree_sitter::Point {
    let row = rope.byte_to_line(byte);
    tree_sitter::Point { row, column: byte - rope.line_to_byte(row) }
}

/// Describes replacing the `removed` bytes at byte `at` of `before` (the
/// buffer *before* the edit) with `inserted`, for `Tree::edit`.
pub fn input_edit(before: &Rope, at: usize, removed: usize, inserted: &str) -> tree_sitter::InputEdit {
    let start_position = point_at(before, at);
    let old_end_position = point_at(before, at + removed);
    let new_end_position = match inserted.rfind('\n') {
        Some(last) => tree_sitter::Point {
            row: start_position.row + inserted.matches('\n').count(),
            column: inserted.len() - last - 1,
        },
        None => tree_sitter::Point { row: start_position.row, column: start_position.column + inserted.len() },
    };
    tree_sitter::InputEdit {
        start_byte: at,
        old_end_byte: at + removed,
        new_end_byte: at + inserted.len(),
        start_position,
        old_end_position,
        new_end_position,
    }
}

/// Parses `source` (the current buffer contents) for `language`. `None` for
/// a language with no grammar wired here, or a source tree-sitter can't
/// recover from at all. Call only at settle time — see the module doc.
pub fn parse(language: Language, source: &str) -> Option<Tree> {
    let ts_lang = ts_language(language)?;
    let mut parser = Parser::new();
    parser.set_language(&ts_lang).ok()?;
    parser.parse(source, None)
}

/// The stack of enclosing landmark scopes at `byte_offset`, outermost
/// first — read straight off `tree` without touching `rope` beyond the
/// handful of small ranges each matched node covers. Empty for a language
/// with no landmark table (see `landmarks_for`).
pub fn breadcrumbs_at(tree: &Tree, rope: &Rope, byte_offset: usize, language: Language) -> Vec<Crumb> {
    let Some(landmarks) = landmarks_for(language) else {
        return Vec::new();
    };
    let root = tree.root_node();
    let offset = byte_offset.min(root.end_byte());
    let Some(leaf) = root.descendant_for_byte_range(offset, offset) else {
        return Vec::new();
    };

    let mut crumbs = Vec::new();
    let mut node = Some(leaf);
    while let Some(n) = node {
        if let Some(landmark) = landmarks.iter().find(|l| l.node_kind == n.kind())
            && let Some(label) = resolve_label(&landmark.label, n, rope)
        {
            let header = node_header(n, rope).unwrap_or_else(|| label.clone());
            crumbs.push(Crumb { kind: landmark.kind, label, start_byte: n.start_byte(), header });
        }
        node = n.parent();
    }
    crumbs.reverse();
    crumbs
}

/// The innermost crumb that names an actual definition (Module/Type/
/// Function/Closure), rather than the innermost overall — a control-flow
/// crumb (`for`/`if`/`match`, with no real name of its own) trailing after
/// it doesn't count. Falls back to the last crumb overall so something is
/// always picked out even when the cursor has no enclosing definition (a
/// loop at a script's top level, say). Shared by `breadcrumb_bar` (which
/// crumb to bold in the strip) and the chat panel's "active symbol" quick
/// action (which crumb names the prompt context) — both want the same
/// "what scope is this, really" answer.
pub fn emphasized_index(crumbs: &[Crumb]) -> Option<usize> {
    crumbs
        .iter()
        .rposition(|c| matches!(c.kind, CrumbKind::Module | CrumbKind::Type | CrumbKind::Function | CrumbKind::Closure))
        .or(if crumbs.is_empty() { None } else { Some(crumbs.len() - 1) })
}

fn node_text(node: Node, rope: &Rope) -> Option<String> {
    rope.get_byte_slice(node.start_byte()..node.end_byte())
        .map(|s| s.to_string())
}

fn resolve_label(rule: &LabelRule, node: Node, rope: &Rope) -> Option<String> {
    match rule {
        LabelRule::Field(name) => node_text(node.child_by_field_name(*name)?, rope),
        LabelRule::RustImpl => {
            let ty = node_text(node.child_by_field_name("type")?, rope)?;
            Some(match node.child_by_field_name("trait") {
                Some(tr) => format!("{} for {ty}", node_text(tr, rope)?),
                None => ty,
            })
        }
        LabelRule::CppFunctionName => {
            cpp_declarator_name(node.child_by_field_name("declarator")?, rope)
        }
        LabelRule::HeaderUpTo(field) => {
            let anchor = node.child_by_field_name(*field)?;
            let end = anchor.start_byte();
            let start = node.start_byte();
            if end <= start {
                return None;
            }
            let header = rope.get_byte_slice(start..end)?.to_string();
            Some(truncate_header(&header))
        }
    }
}

/// The node's own source from its start up to wherever its body begins —
/// every landmark across every language wired here anchors its body on a
/// `body` field, except `if`-family nodes (`consequence`), so trying both
/// covers every landmark without needing a per-landmark field name. `None`
/// for a node with neither field (a tuple/unit `struct` with no `{ ... }`
/// body, say) — the caller falls back to the crumb's own `label` then,
/// never a wrong or empty header.
fn node_header(node: Node, rope: &Rope) -> Option<String> {
    for field in ["body", "consequence"] {
        let Some(anchor) = node.child_by_field_name(field) else { continue };
        let end = anchor.start_byte();
        let start = node.start_byte();
        if end <= start {
            continue;
        }
        if let Some(slice) = rope.get_byte_slice(start..end) {
            return Some(truncate_header(&slice.to_string()));
        }
    }
    None
}

/// Follows a C++ declarator's `declarator` field chain down to the actual
/// name — `function_declarator` → (optionally `pointer_declarator` /
/// `reference_declarator`, each wrapping the next declarator in turn) →
/// `identifier` / `field_identifier` / `destructor_name` / `operator_name`,
/// or `qualified_identifier`'s own `name` field for `Foo::bar`.
///
/// Deliberately does *not* do a blind "last identifier anywhere in the
/// subtree" walk: `function_declarator` also has a `parameters` field, and
/// parameter names (`int a, int b`) are `identifier` nodes too — a walk
/// that didn't respect field structure would report the last parameter's
/// name as the function's.
fn cpp_declarator_name(node: Node, rope: &Rope) -> Option<String> {
    match node.kind() {
        "identifier" | "field_identifier" | "destructor_name" | "operator_name" => {
            node_text(node, rope)
        }
        "qualified_identifier" => {
            cpp_declarator_name(node.child_by_field_name("name")?, rope)
        }
        _ => cpp_declarator_name(node.child_by_field_name("declarator")?, rope),
    }
}

/// Collapses a (possibly multi-line) header snippet to one line and caps it
/// at `MAX_HEADER_CHARS`, marking truncation with `…`.
fn truncate_header(s: &str) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_HEADER_CHARS {
        collapsed
    } else {
        let mut truncated: String = collapsed.chars().take(MAX_HEADER_CHARS).collect();
        truncated.push('\u{2026}');
        truncated
    }
}

// These tests check real highlighting/parsing, so they need every grammar.
#[cfg(all(test, feature = "all-languages"))]
#[path = "tests/outline.rs"]
mod tests;

/// Foldable line ranges, from the syntax tree: every node spanning more
/// than one line (a function, an `impl`, a block, an object, a multi-line
/// string or comment) gives a range `(start_line, end_line)`, inclusive,
/// where folding hides `start_line + 1..=end_line`. A node whose last line
/// holds nothing but its closing bracket stops a line short, so `}` stays
/// visible under the folded header (`fn main() { ⋯` / `}`). Where several
/// nodes start on the same line, the longest wins. Sorted by start line.
///
/// Only nodes spanning several lines are descended into, so this visits a
/// small fraction of the tree.
pub fn fold_ranges(tree: &Tree, rope: &Rope) -> Vec<(usize, usize)> {
    let mut ends: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
    // Ranges from a header's own body (see below), which win over `ends`.
    let mut body_ends: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
    let root_id = tree.root_node().id();
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        let (start, end) = (node.start_position(), node.end_position());
        if end.row > start.row && node.id() != root_id {
            match body_header_row(&node) {
                // A Python-style body (`block`) on the lines below its
                // header (`def`, `if`, `else:`): the fold belongs to the
                // header's line and ends with the body, so an `if`'s fold
                // stops before its `else`.
                Some(header) => {
                    if let Some(last) = fold_end_line(rope, header, end.row, end.column) {
                        body_ends.insert(header, last);
                    }
                }
                None => {
                    if let Some(last) = fold_end_line(rope, start.row, end.row, end.column) {
                        let entry = ends.entry(start.row).or_insert(last);
                        *entry = (*entry).max(last);
                    }
                }
            }
        }
        if end.row > start.row && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                continue 'walk;
            }
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    ends.extend(body_ends);
    ends.into_iter().collect()
}

/// For a `block` that starts below its parent's first line — Python's
/// indented bodies — the parent's first line, which owns it.
fn body_header_row(node: &Node) -> Option<usize> {
    if node.kind() != "block" {
        return None;
    }
    let parent = node.parent()?;
    let header = parent.start_position().row;
    (header < node.start_position().row).then_some(header)
}

/// The last line a node from `start_row` to (`end_row`, `end_column`)
/// should hide, or `None` if that leaves nothing to fold.
fn fold_end_line(rope: &Rope, start_row: usize, end_row: usize, end_column: usize) -> Option<usize> {
    let last = if end_column == 0 {
        // The node ends with the newline before `end_row`.
        end_row - 1
    } else if end_row < rope.len_lines() && only_closing_brackets(rope, end_row, end_column) {
        end_row - 1
    } else {
        end_row
    };
    (last > start_row).then_some(last)
}

/// Whether line `row`, up to byte `end_column`, is just closing brackets
/// (and the punctuation that follows them, like `});`).
fn only_closing_brackets(rope: &Rope, row: usize, end_column: usize) -> bool {
    let line = rope.line(row);
    let end = end_column.min(line.len_bytes());
    let text = line.byte_slice(..end).to_string();
    let text = text.trim();
    !text.is_empty() && text.chars().all(|c| matches!(c, '}' | ')' | ']' | '>' | ';' | ',' | ' '))
}

/// Foldable ranges from indentation alone, for files without a syntax
/// tree: a line followed by more-indented lines folds them, up to the last
/// non-blank one. Blank lines inside a block don't end it. Same shape as
/// `fold_ranges`.
pub fn indent_fold_ranges(rope: &Rope) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    // (indent, line) of every line whose block is still open.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut last_non_blank = 0usize;
    for (row, line) in rope.lines().enumerate() {
        let mut indent = 0usize;
        let mut blank = true;
        for ch in line.chars() {
            match ch {
                ' ' => indent += 1,
                '\t' => indent += 4,
                '\n' | '\r' => break,
                _ => {
                    blank = false;
                    break;
                }
            }
        }
        if blank {
            continue;
        }
        while let Some(&(open_indent, open_row)) = open.last() {
            if open_indent < indent {
                break;
            }
            open.pop();
            if last_non_blank > open_row {
                ranges.push((open_row, last_non_blank));
            }
        }
        open.push((indent, row));
        last_non_blank = row;
    }
    for (_, open_row) in open {
        if last_non_blank > open_row {
            ranges.push((open_row, last_non_blank));
        }
    }
    ranges.sort_unstable();
    ranges
}
