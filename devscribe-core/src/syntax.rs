//! Tree-sitter-backed syntax highlighting. Highlighting re-parses the whole
//! document (`tree-sitter-highlight` can't reuse a previous tree), so the app
//! runs it off the UI thread: see `highlight_rope` and the editor's
//! `HighlightJob`. The outline tree, which is needed on the UI thread, is
//! re-parsed incrementally instead (`outline::IncrementalParser`).
// Unused only in a build with every `lang-*` grammar feature turned off.
#[allow(unused_imports)]
use std::sync::OnceLock;
use std::path::Path;

use tree_sitter_highlight::{
    Highlight, HighlightConfiguration, HighlightEvent, Highlighter as TsHighlighter,
};

/// A small, editor-agnostic palette of syntax categories. Deliberately coarse
/// (not the full `nvim-treesitter` taxonomy) — this is everything the editor
/// canvas actually has a distinct color for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightKind {
    Default,
    Keyword,
    Type,
    Function,
    Macro,
    String,
    Number,
    Comment,
    Constant,
    Attribute,
    Punctuation,
}

/// A language this crate knows how to highlight, keyed off file extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    Json,
    Toml,
    Java,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Cpp,
    Yaml,
    Xml,
    Ini,
    Markdown,
    Kotlin,
    Swift,
    Html,
    Css,
    /// SCSS, and Less, which is close enough for its grammar.
    Scss,
    /// sh/bash/zsh, all read with the Bash grammar.
    Shell,
    Qml,
    Lua,
    /// hyprlock's, hypridle's and hyprpaper's config files.
    Hyprlang,
    CMake,
}

impl Language {
    /// Every known language, in the same order as the `enum` — for the
    /// status bar's "Language Mode" picker (roadmap item 9), which lets
    /// this be overridden for syntax highlighting alone (see
    /// `EditorState::set_language`'s own doc comment).
    pub const ALL: [Language; 23] = [
        Language::Rust,
        Language::Json,
        Language::Toml,
        Language::Java,
        Language::Python,
        Language::JavaScript,
        Language::TypeScript,
        Language::Tsx,
        Language::Cpp,
        Language::Yaml,
        Language::Xml,
        Language::Ini,
        Language::Markdown,
        Language::Kotlin,
        Language::Swift,
        Language::Html,
        Language::Css,
        Language::Scss,
        Language::Shell,
        Language::Qml,
        Language::Lua,
        Language::Hyprlang,
        Language::CMake,
    ];

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "rs" => Some(Language::Rust),
            "json" | "jsonc" => Some(Language::Json),
            "toml" => Some(Language::Toml),
            "java" => Some(Language::Java),
            "py" | "pyi" => Some(Language::Python),
            "js" | "mjs" | "cjs" | "jsx" => Some(Language::JavaScript),
            "ts" | "mts" | "cts" => Some(Language::TypeScript),
            "tsx" => Some(Language::Tsx),
            "cpp" | "cc" | "cxx" | "c" | "h" | "hpp" | "hxx" => Some(Language::Cpp),
            "yml" | "yaml" => Some(Language::Yaml),
            "xml" | "svg" | "xsd" | "xsl" | "xslt" | "plist" | "qrc" | "ui" => Some(Language::Xml),
            "ini" | "cfg" | "properties" | "conf" => Some(Language::Ini),
            // systemd units and desktop entries.
            "service" | "socket" | "timer" | "target" | "swap" | "mount" | "automount" | "path" | "slice" | "network" | "netdev" | "desktop" => {
                Some(Language::Ini)
            }
            "md" | "markdown" => Some(Language::Markdown),
            "kt" | "kts" => Some(Language::Kotlin),
            "swift" => Some(Language::Swift),
            "html" | "htm" | "xhtml" => Some(Language::Html),
            "css" => Some(Language::Css),
            "scss" | "less" => Some(Language::Scss),
            // An RPM spec's sections are shell scripts.
            "sh" | "bash" | "zsh" | "spec" => Some(Language::Shell),
            "qml" => Some(Language::Qml),
            "lua" => Some(Language::Lua),
            "cmake" => Some(Language::CMake),
            _ => None,
        }
    }

    /// The language of the file `path`: from its name, its extension, or the
    /// `#!` line of one that has neither.
    pub fn from_path(path: &Path, first_line: &str) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        match name {
            "CMakeLists.txt" => return Some(Language::CMake),
            "PKGBUILD" | "APKBUILD" | ".bashrc" | ".bash_profile" | ".bash_aliases" | ".bash_logout" | ".profile" | ".zshrc" | ".zshenv"
            | ".zprofile" | ".zlogin" | ".zlogout" => return Some(Language::Shell),
            ".qmlls.ini" | ".qmlformat.ini" | ".qmllint.ini" => return Some(Language::Ini),
            _ => {}
        }
        let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
            return Self::from_shebang(first_line);
        };
        let in_hypr = || path.parent().and_then(Path::file_name).is_some_and(|dir| dir == "hypr");
        if ext == "conf" && (name.starts_with("hypr") || in_hypr()) {
            return Some(Language::Hyprlang);
        }
        Self::from_extension(ext)
    }

    fn from_shebang(line: &str) -> Option<Self> {
        let mut words = line.strip_prefix("#!")?.split_whitespace();
        let mut program = words.next()?.rsplit('/').next()?;
        if program == "env" {
            program = words.find(|word| !word.starts_with('-'))?;
        }
        match program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
            "sh" | "bash" | "zsh" | "dash" | "ksh" => Some(Language::Shell),
            "python" => Some(Language::Python),
            "node" => Some(Language::JavaScript),
            "lua" | "luajit" => Some(Language::Lua),
            _ => None,
        }
    }

    /// This language's single-line comment token, for `Ctrl+/` toggle-comment
    /// — `None` for a language with no such thing: `Json` has no comment
    /// syntax at all, and the rest use `block_comment`.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Language::Rust
            | Language::Java
            | Language::JavaScript
            | Language::TypeScript
            | Language::Tsx
            | Language::Cpp
            | Language::Kotlin
            | Language::Scss
            | Language::Qml
            | Language::Swift => Some("//"),
            Language::Lua => Some("--"),
            Language::Hyprlang | Language::CMake => Some("#"),
            Language::Python | Language::Toml | Language::Yaml | Language::Ini | Language::Shell => Some("#"),
            Language::Json | Language::Xml | Language::Markdown | Language::Html | Language::Css => None,
        }
    }

    /// What `Ctrl+/` puts around the lines of a language without line
    /// comments.
    pub fn block_comment(self) -> Option<(&'static str, &'static str)> {
        match self {
            Language::Html | Language::Xml | Language::Markdown => Some(("<!--", "-->")),
            Language::Css => Some(("/*", "*/")),
            _ => None,
        }
    }

    /// Display name for the status bar's language indicator.
    pub fn label(self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::Json => "JSON",
            Language::Toml => "TOML",
            Language::Java => "Java",
            Language::Python => "Python",
            Language::JavaScript => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::Tsx => "TSX",
            Language::Cpp => "C/C++",
            Language::Yaml => "YAML",
            Language::Xml => "XML",
            Language::Ini => "INI",
            Language::Markdown => "Markdown",
            Language::Kotlin => "Kotlin",
            Language::Swift => "Swift",
            Language::Html => "HTML",
            Language::Css => "CSS",
            Language::Scss => "SCSS",
            Language::Shell => "Shell",
            Language::Qml => "QML",
            Language::Lua => "Lua",
            Language::Hyprlang => "Hyprlang",
            Language::CMake => "CMake",
        }
    }
}

/// A highlighted region of the document, in byte offsets (tree-sitter's
/// native unit). Non-overlapping and in document order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: HighlightKind,
}

/// `base` with `overlay` laid over it: wherever an overlay span sits, it
/// replaces whatever `base` had there. Both must be sorted and
/// non-overlapping, and so is the result. `base` is tree-sitter's spans,
/// which cover the whole text, so the result does too. Used to lay a
/// language server's semantic tokens over tree-sitter's colours.
pub fn overlay_spans(base: &[Span], overlay: &[Span]) -> Vec<Span> {
    let mut out = Vec::with_capacity(base.len() + overlay.len());
    let mut first = 0;
    for span in base {
        let mut cursor = span.start;
        while first < overlay.len() && overlay[first].end <= cursor {
            first += 1;
        }
        for over in overlay[first..].iter().take_while(|o| o.start < span.end) {
            if over.start > cursor {
                out.push(Span { start: cursor, end: over.start, kind: span.kind });
            }
            cursor = cursor.max(over.end);
            if cursor >= span.end {
                break;
            }
        }
        if cursor < span.end {
            out.push(Span { start: cursor, end: span.end, kind: span.kind });
        }
    }
    out.extend_from_slice(overlay);
    out.sort_by_key(|span| span.start);
    out
}

/// The capture names every `HighlightConfiguration` below is `configure`d
/// with; a `Highlight(i)` tree-sitter-highlight returns is an index into
/// this slice, so `HIGHLIGHT_KINDS[i]` (same order) is the resolved kind.
/// `configure`'s dot-part subset matching means e.g. a `type.builtin`
/// capture still matches the `"type"` entry even though it's not listed
/// verbatim, so this list stays short.
#[allow(dead_code)] // only with every grammar feature off
const HIGHLIGHT_NAMES: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "constant",
    "constant.builtin",
    "function",
    "function.macro",
    "keyword",
    "number",
    "operator",
    "property",
    "punctuation",
    "string",
    "string.escape",
    "tag",
    "type",
    "variable",
    "text.title",
    "text.literal",
    "text.uri",
    "text.reference",
    "text.strong",
    "text.emphasis",
];

const HIGHLIGHT_KINDS: &[HighlightKind] = &[
    HighlightKind::Attribute,
    HighlightKind::Constant,
    HighlightKind::Comment,
    HighlightKind::Constant,
    HighlightKind::Constant,
    HighlightKind::Function,
    HighlightKind::Macro,
    HighlightKind::Keyword,
    HighlightKind::Number,
    HighlightKind::Punctuation,
    HighlightKind::Default,
    HighlightKind::Punctuation,
    HighlightKind::String,
    HighlightKind::String,
    HighlightKind::Keyword,
    HighlightKind::Type,
    HighlightKind::Default,
    // Markdown-specific (nvim-treesitter-style capture names used by
    // tree-sitter-md's shipped queries — a different taxonomy than every
    // other language here, which is why these live at the end).
    HighlightKind::Keyword,   // text.title (headings)
    HighlightKind::String,    // text.literal (code spans / fenced code)
    HighlightKind::Constant,  // text.uri (link/image destinations)
    HighlightKind::Attribute, // text.reference (link labels/text)
    HighlightKind::Function,  // text.strong (bold)
    HighlightKind::Attribute, // text.emphasis (italic)
];

#[cfg(feature = "lang-rust")]
fn rust_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_rust::LANGUAGE.into(),
            "rust",
            tree_sitter_rust::HIGHLIGHTS_QUERY,
            tree_sitter_rust::INJECTIONS_QUERY,
            "",
        )
        .expect("tree-sitter-rust ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-json")]
fn json_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_json::LANGUAGE.into(),
            "json",
            tree_sitter_json::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .expect("tree-sitter-json ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-toml")]
fn toml_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_toml_ng::LANGUAGE.into(),
            "toml",
            tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .expect("tree-sitter-toml-ng ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-java")]
fn java_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_java::LANGUAGE.into(),
            "java",
            tree_sitter_java::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .expect("tree-sitter-java ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-python")]
fn python_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_python::LANGUAGE.into(),
            "python",
            tree_sitter_python::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .expect("tree-sitter-python ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-javascript")]
fn javascript_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_javascript::LANGUAGE.into(),
            "javascript",
            &format!("{}\n{}", tree_sitter_javascript::HIGHLIGHT_QUERY, JSX_HIGHLIGHTS_QUERY),
            tree_sitter_javascript::INJECTIONS_QUERY,
            tree_sitter_javascript::LOCALS_QUERY,
        )
        .expect("tree-sitter-javascript ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// TypeScript's own `HIGHLIGHTS_QUERY` only adds TS-specific captures (type
/// annotations, TS-only keywords like `interface`/`enum`) — the TypeScript
/// and TSX grammars are both JavaScript supersets that reuse its node types
/// for everything else (strings, comments, functions, `let`/`const`/`if`...),
/// so the JS query has to be layered underneath or all of that goes
/// uncolored. Mirrors how nvim-treesitter's own `typescript` query declares
/// `; inherits: ecma`.
#[cfg(feature = "lang-typescript")]
fn ts_base_highlights_query() -> String {
    format!(
        "{}\n{}",
        tree_sitter_javascript::HIGHLIGHT_QUERY,
        tree_sitter_typescript::HIGHLIGHTS_QUERY
    )
}

/// Tag/attribute captures for JSX nodes. Neither the JavaScript nor the
/// TypeScript crate ships a JSX-aware `highlights.scm` (JSX support is
/// purely grammar-level for them), so JavaScript and `.tsx` need this query on
/// top of their base one to get tag names and prop names colored
/// instead of falling through to plain text.
#[cfg(any(feature = "lang-javascript", feature = "lang-typescript"))]
const JSX_HIGHLIGHTS_QUERY: &str = r#"
(jsx_opening_element name: [(identifier) (member_expression)] @tag)
(jsx_closing_element name: [(identifier) (member_expression)] @tag)
(jsx_self_closing_element name: [(identifier) (member_expression)] @tag)
(jsx_attribute (property_identifier) @attribute)
"#;

#[cfg(feature = "lang-typescript")]
fn typescript_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "typescript",
            &ts_base_highlights_query(),
            tree_sitter_javascript::INJECTIONS_QUERY,
            tree_sitter_typescript::LOCALS_QUERY,
        )
        .expect("tree-sitter-typescript ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-typescript")]
fn tsx_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let highlights_query = format!("{}\n{}", ts_base_highlights_query(), JSX_HIGHLIGHTS_QUERY);
        let mut config = HighlightConfiguration::new(
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            "tsx",
            &highlights_query,
            tree_sitter_javascript::INJECTIONS_QUERY,
            tree_sitter_typescript::LOCALS_QUERY,
        )
        .expect("tree-sitter-typescript ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-cpp")]
fn cpp_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_cpp::LANGUAGE.into(),
            "cpp",
            tree_sitter_cpp::HIGHLIGHT_QUERY,
            "",
            "",
        )
        .expect("tree-sitter-cpp ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-yaml")]
fn yaml_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_yaml::LANGUAGE.into(),
            "yaml",
            tree_sitter_yaml::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .expect("tree-sitter-yaml ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-xml")]
fn xml_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_xml::LANGUAGE_XML.into(),
            "xml",
            tree_sitter_xml::XML_HIGHLIGHT_QUERY,
            "",
            "",
        )
        .expect("tree-sitter-xml ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-html")]
fn html_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_html::LANGUAGE.into(),
            "html",
            tree_sitter_html::HIGHLIGHTS_QUERY,
            // `<script>` and `<style>` contents — see `injection_config`.
            tree_sitter_html::INJECTIONS_QUERY,
            "",
        )
        .expect("tree-sitter-html ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// The CSS grammar's own query, with colors for the selectors and property
/// names it lumps together as `@property`, which are most of a stylesheet.
/// The SCSS grammar extends the CSS one, so this fits it too.
#[cfg(feature = "lang-css")]
fn css_highlights_query() -> String {
    tree_sitter_css::HIGHLIGHTS_QUERY
        .replace("(class_name) @property", "(class_name) @type")
        .replace("(id_name) @property", "(id_name) @type")
        .replace("(property_name) @property", "(property_name) @attribute")
        .replace("(feature_name) @property", "(feature_name) @attribute")
}

/// What SCSS adds to CSS. The query the grammar ships is neither complete
/// without the CSS one nor meant for this crate's precedence.
#[cfg(feature = "lang-css")]
const SCSS_HIGHLIGHTS_QUERY: &str = r#"
(js_comment) @comment
(variable) @constant
[
  "@at-root" "@debug" "@error" "@extend" "@forward" "@mixin" "@use" "@warn"
  "@function" "@return" "@include" "@while" "@each" "@for" "from" "through" "in"
] @keyword
(mixin_statement name: (identifier) @function)
(function_statement name: (identifier) @function)
(include_statement (identifier) @function)
"#;

#[cfg(feature = "lang-css")]
fn css_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config =
            HighlightConfiguration::new(tree_sitter_css::LANGUAGE.into(), "css", &css_highlights_query(), "", "")
                .expect("tree-sitter-css ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-css")]
fn scss_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let query = format!("{}\n{SCSS_HIGHLIGHTS_QUERY}", css_highlights_query());
        let mut config =
            HighlightConfiguration::new(tree_sitter_scss::language(), "scss", &query, "", "")
                .expect("the CSS and SCSS queries fit tree-sitter-scss");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-ini")]
fn ini_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        // tree-sitter-ini's shipped query tags `(comment)` with both
        // `@comment` and `@spell`; the second, unrecognized capture on the
        // same node makes tree-sitter-highlight drop the highlight for that
        // node entirely rather than falling back to the first. We don't use
        // `@spell` for anything, so strip it before compiling.
        let highlights_query = tree_sitter_ini::HIGHLIGHTS_QUERY.replace(" @spell", "");
        let mut config = HighlightConfiguration::new(
            tree_sitter_ini::LANGUAGE.into(),
            "ini",
            &highlights_query,
            "",
            "",
        )
        .expect("tree-sitter-ini ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// Markdown's grammar is split into a block grammar (headings, lists, code
/// fences, blockquotes) and a separate inline grammar (bold, italic, inline
/// code, links) that the block grammar's own query pulls in via a language
/// injection named `"markdown_inline"` — see the injection callback in
/// `Highlighter::highlight` below, which is what actually resolves it.
#[cfg(feature = "lang-markdown")]
fn markdown_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        // The block grammar's own tokenizer still emits each inline
        // delimiter (`` ` ``, `*`, etc.) as an anonymous child of the
        // `(inline)` node it hands off for injection. Without
        // `injection.include-children`, tree-sitter-highlight's default
        // "exclude the content node's children" behavior excises exactly
        // those delimiter bytes from the range it re-parses with the inline
        // grammar — which then can't see its own delimiters and silently
        // produces no structure at all (no bold/italic/code-span captures,
        // just inert plain text). Patching in the directive here fixes it;
        // see `ini_config` for the same "shipped query needs a tweak"
        // pattern applied to a different crate's quirk.
        let injections_query = tree_sitter_md::INJECTION_QUERY_BLOCK.replace(
            "(#set! injection.language \"markdown_inline\"))",
            "(#set! injection.language \"markdown_inline\")\n  (#set! injection.include-children))",
        );
        let mut config = HighlightConfiguration::new(
            tree_sitter_md::LANGUAGE.into(),
            "markdown",
            tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
            &injections_query,
            "",
        )
        .expect("tree-sitter-md ships a valid block highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-markdown")]
fn markdown_inline_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_md::INLINE_LANGUAGE.into(),
            "markdown_inline",
            tree_sitter_md::HIGHLIGHT_QUERY_INLINE,
            tree_sitter_md::INJECTION_QUERY_INLINE,
            "",
        )
        .expect("tree-sitter-md ships a valid inline highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// Hand-written — `tree-sitter-kotlin-ng` (the actively-maintained grammar
/// compatible with our tree-sitter version; the crates.io `tree-sitter-kotlin`
/// pins `tree-sitter <0.23`, and its own HEAD ships a `highlights.scm`
/// written for a differently-named node set) ships no `highlights.scm` of
/// its own at all — its release doesn't include a `queries/` directory.
/// Node names below are verified against its `node-types.json` (e.g.
/// `identifier` where the older grammar has `simple_identifier`,
/// `navigation_expression` with no separate `navigation_suffix`). Ordered
/// least-to-most specific: `tree-sitter-highlight` resolves multiple
/// captures on the exact same node by keeping the *last* one in the query,
/// so the blanket `(identifier) @variable` up top is overridden by the more
/// specific patterns below it wherever they also match.
#[cfg(feature = "lang-kotlin")]
const KOTLIN_HIGHLIGHTS_QUERY: &str = r#"
(identifier) @variable

[(line_comment) (block_comment) (shebang)] @comment

[(string_literal) (multiline_string_literal) (character_literal)] @string
(escape_sequence) @string.escape
[(number_literal) (float_literal)] @number

(user_type (identifier) @type)
(class_declaration name: (identifier) @type)
(object_declaration name: (identifier) @type)
(type_alias type: (identifier) @type)
(enum_entry (identifier) @constant)

(function_declaration name: (identifier) @function)
(call_expression . (identifier) @function)
(call_expression (navigation_expression (identifier) @function .))

(annotation) @attribute
(file_annotation) @attribute

[
  (class_modifier)
  (function_modifier)
  (inheritance_modifier)
  (member_modifier)
  (parameter_modifier)
  (platform_modifier)
  (property_modifier)
  (reification_modifier)
  (variance_modifier)
  (visibility_modifier)
] @keyword

[
  "val" "var" "fun" "class" "interface" "object" "enum" "typealias" "annotation"
  "if" "else" "when" "for" "do" "while"
  "try" "catch" "finally" "throw"
  "return" "return@"
  "import" "package"
  "is" "!is" "in" "!in" "as" "as?"
  "constructor" "init" "get" "set" "companion" "by" "suspend"
  "this" "this@" "super" "super@"
  "where" "dynamic"
] @keyword

["(" ")" "[" "]" "{" "}"] @punctuation.bracket
["." "," ";" ":" "::"] @punctuation.delimiter
"#;

#[cfg(feature = "lang-kotlin")]
fn kotlin_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_kotlin_ng::LANGUAGE.into(),
            "kotlin",
            KOTLIN_HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .expect("KOTLIN_HIGHLIGHTS_QUERY is valid for tree-sitter-kotlin-ng's grammar");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

#[cfg(feature = "lang-swift")]
fn swift_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        // Same fix as `ini_config`: the shipped query tags `(comment)` /
        // `(multiline_comment)` with both `@comment` and `@spell` in one
        // pattern; the second, unrecognized capture on the same node makes
        // tree-sitter-highlight drop the highlight entirely rather than
        // falling back to the first (see `ini_config`'s own comment).
        let highlights_query = tree_sitter_swift::HIGHLIGHTS_QUERY.replace(" @spell", "");
        let mut config = HighlightConfiguration::new(
            tree_sitter_swift::LANGUAGE.into(),
            "swift",
            &highlights_query,
            tree_sitter_swift::INJECTIONS_QUERY,
            tree_sitter_swift::LOCALS_QUERY,
        )
        .expect("tree-sitter-swift ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// Added after tree-sitter-bash's own query, which leaves out `local` and
/// friends, `$VAR` inside strings, and the less common string forms. Later
/// patterns win on the same node, so `return` and co. (plain commands to the
/// grammar) end up as keywords rather than function calls.
#[cfg(feature = "lang-shell")]
const SHELL_EXTRA_HIGHLIGHTS_QUERY: &str = r#"
["declare" "local" "readonly" "typeset" "unsetenv"] @keyword
((command_name) @keyword
  (#match? @keyword "^(return|exit|break|continue)$"))

[(ansi_c_string) (translated_string) (regex) (heredoc_end)] @string
(number) @number
(test_operator) @operator

["[" "]" "[[" "]]" "(" ")" "((" "))" "{" "}" ";" ";;" "$(" "<(" ">("] @punctuation
["||" "|&" "&" "&>" "&>>" ">&" "<&" ">|" "<<" "<<-" "<<<" "=" "+=" "==" "!=" "=~" "!"] @operator

[(simple_expansion) (expansion)] @constant
(simple_expansion ["$" (variable_name)] @constant)
(expansion ["${" "}" (variable_name)] @constant)
(expansion (subscript (variable_name) @constant))
"#;

#[cfg(feature = "lang-shell")]
fn shell_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_bash::LANGUAGE.into(),
            "bash",
            &format!("{}\n{}", tree_sitter_bash::HIGHLIGHT_QUERY, SHELL_EXTRA_HIGHLIGHTS_QUERY),
            "",
            "",
        )
        .expect("the shell highlight queries are valid for tree-sitter-bash's grammar");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// The QML grammar extends TypeScript's, and its own query only has what QML
/// adds to it.
#[cfg(feature = "lang-qml")]
fn qml_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(
            tree_sitter_qmljs::LANGUAGE.into(),
            "qml",
            &format!("{}\n{}\n{}", ts_base_highlights_query(), tree_sitter_qmljs::HIGHLIGHTS_QUERY, QML_EXTRA_HIGHLIGHTS_QUERY),
            "",
            "",
        )
        .expect("the QML highlight queries are valid for tree-sitter-qmljs's grammar");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// The names of objects, and of the properties set on them.
#[cfg(feature = "lang-qml")]
const QML_EXTRA_HIGHLIGHTS_QUERY: &str = r#"
(ui_object_definition type_name: [(identifier) (nested_identifier)] @type)
(ui_object_definition_binding type_name: [(identifier) (nested_identifier)] @type)
(ui_inline_component name: (identifier) @type)
(ui_binding name: [(identifier) (nested_identifier)] @attribute)
(ui_property name: (identifier) @attribute)
(ui_signal name: (identifier) @function)
"#;

#[cfg(feature = "lang-lua")]
fn lua_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        // Names from another editor's list, for what has one in ours.
        let query = tree_sitter_lua::HIGHLIGHTS_QUERY
            .replace("@keyword.function", "@keyword")
            .replace("@keyword.operator", "@keyword")
            .replace("@repeat", "@keyword")
            .replace("@conditional", "@keyword")
            .replace("@method", "@function")
            .replace("@preproc", "@comment");
        let mut config = HighlightConfiguration::new(tree_sitter_lua::LANGUAGE.into(), "lua", &query, "", "")
            .expect("tree-sitter-lua ships a valid highlights.scm");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// The grammar's own query needs an editor that has Lua patterns.
#[cfg(feature = "lang-cmake")]
const CMAKE_HIGHLIGHTS_QUERY: &str = r#"
[(bracket_comment) (line_comment)] @comment
[(quoted_argument) (bracket_argument)] @string
(variable) @constant
(normal_command (identifier) @function)
[(function) (endfunction) (macro) (endmacro) (if) (elseif) (else) (endif) (foreach) (endforeach) (while) (endwhile) (block) (endblock)] @keyword
["(" ")"] @punctuation
"#;

#[cfg(feature = "lang-cmake")]
fn cmake_config() -> &'static HighlightConfiguration {
    static CONFIG: OnceLock<HighlightConfiguration> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut config = HighlightConfiguration::new(tree_sitter_cmake::LANGUAGE.into(), "cmake", CMAKE_HIGHLIGHTS_QUERY, "", "")
            .expect("the CMake highlight query is valid for tree-sitter-cmake's grammar");
        config.configure(HIGHLIGHT_NAMES);
        config
    })
}

/// `None` when `language`'s grammar was left out of this build (see the
/// `lang-*` features in devscribe-core's Cargo.toml): the file then shows as
/// plain text.
fn config_for(language: Language) -> Option<&'static HighlightConfiguration> {
    // With every feature on (the default) the trailing `_` arm can't match;
    // with some off it is what covers the missing ones.
    #[allow(unreachable_patterns)]
    match language {
        #[cfg(feature = "lang-rust")]
        Language::Rust => Some(rust_config()),
        #[cfg(feature = "lang-json")]
        Language::Json => Some(json_config()),
        #[cfg(feature = "lang-toml")]
        Language::Toml => Some(toml_config()),
        #[cfg(feature = "lang-java")]
        Language::Java => Some(java_config()),
        #[cfg(feature = "lang-python")]
        Language::Python => Some(python_config()),
        #[cfg(feature = "lang-javascript")]
        Language::JavaScript => Some(javascript_config()),
        #[cfg(feature = "lang-typescript")]
        Language::TypeScript => Some(typescript_config()),
        #[cfg(feature = "lang-typescript")]
        Language::Tsx => Some(tsx_config()),
        #[cfg(feature = "lang-cpp")]
        Language::Cpp => Some(cpp_config()),
        #[cfg(feature = "lang-yaml")]
        Language::Yaml => Some(yaml_config()),
        #[cfg(feature = "lang-xml")]
        Language::Xml => Some(xml_config()),
        #[cfg(feature = "lang-html")]
        Language::Html => Some(html_config()),
        #[cfg(feature = "lang-css")]
        Language::Css => Some(css_config()),
        #[cfg(feature = "lang-css")]
        Language::Scss => Some(scss_config()),
        #[cfg(feature = "lang-ini")]
        Language::Ini => Some(ini_config()),
        #[cfg(feature = "lang-markdown")]
        Language::Markdown => Some(markdown_config()),
        #[cfg(feature = "lang-kotlin")]
        Language::Kotlin => Some(kotlin_config()),
        #[cfg(feature = "lang-swift")]
        Language::Swift => Some(swift_config()),
        #[cfg(feature = "lang-shell")]
        Language::Shell => Some(shell_config()),
        #[cfg(feature = "lang-qml")]
        Language::Qml => Some(qml_config()),
        #[cfg(feature = "lang-lua")]
        Language::Lua => Some(lua_config()),
        #[cfg(feature = "lang-cmake")]
        Language::CMake => Some(cmake_config()),
        _ => None,
    }
}

/// Resolves a language injection by name: Markdown hands inline spans to its
/// separate inline grammar, and HTML its scripts and styles to theirs.
fn injection_config(name: &str) -> Option<&'static HighlightConfiguration> {
    #[cfg(feature = "lang-markdown")]
    if name == "markdown_inline" {
        return Some(markdown_inline_config());
    }
    #[cfg(feature = "lang-javascript")]
    if name == "javascript" {
        return Some(javascript_config());
    }
    #[cfg(feature = "lang-css")]
    if name == "css" {
        return Some(css_config());
    }
    let _ = name;
    None
}

/// Highlights the whole of `rope` and finds its bracket nesting depths: the
/// expensive half of a settle, as one call that can run on a background
/// thread (the rope is a cheap, immutable clone). Each thread keeps its own
/// `Highlighter`.
pub fn highlight_rope(language: Language, rope: &ropey::Rope) -> (Vec<Span>, Vec<crate::bracket::BracketDepth>) {
    thread_local! {
        static HIGHLIGHTER: std::cell::RefCell<Highlighter> = std::cell::RefCell::new(Highlighter::new());
    }
    let text = rope.to_string();
    let spans = HIGHLIGHTER.with(|h| h.borrow_mut().highlight(language, &text));
    let depths = crate::bracket::bracket_depths(rope, &spans);
    (spans, depths)
}

/// Wraps a `tree-sitter-highlight` highlighter. Reused across calls (the
/// crate's own docs recommend this for performance — it holds the parser).
pub struct Highlighter {
    inner: TsHighlighter,
}

impl Highlighter {
    pub fn new() -> Self {
        Self {
            inner: TsHighlighter::new(),
        }
    }

    /// Highlights `source` from scratch, returning non-overlapping,
    /// document-ordered spans. Returns an empty vec if the source has a
    /// parse/query error tree-sitter can't recover from.
    pub fn highlight(&mut self, language: Language, source: &str) -> Vec<Span> {
        if language == Language::Hyprlang {
            return crate::hyprlang::highlight(source);
        }
        let Some(config) = config_for(language) else {
            return Vec::new();
        };
        // Passing the function itself doesn't satisfy the callback's lifetimes.
        #[allow(clippy::redundant_closure)]
        let Ok(events) = self.inner.highlight(config, source.as_bytes(), None, |name| injection_config(name)) else {
            return Vec::new();
        };

        let mut spans: Vec<Span> = Vec::new();
        let mut stack: Vec<HighlightKind> = Vec::new();

        for event in events {
            match event {
                Ok(HighlightEvent::Source { start, end }) => {
                    if start < end {
                        let kind = stack.last().copied().unwrap_or(HighlightKind::Default);
                        // Coalesce with the previous span when it is the same
                        // kind and directly abutting. tree-sitter emits a
                        // `Source` event per token boundary, so an ordinary
                        // run of unhighlighted code arrives as dozens of
                        // separate `Default` spans. Rendering is identical
                        // either way, but `editor_canvas` issues one
                        // `fill_text` — one text-shaping run — per span, on
                        // every frame.
                        match spans.last_mut() {
                            Some(last) if last.kind == kind && last.end == start => {
                                last.end = end;
                            }
                            _ => spans.push(Span { start, end, kind }),
                        }
                    }
                }
                Ok(HighlightEvent::HighlightStart(Highlight(i))) => {
                    stack.push(
                        HIGHLIGHT_KINDS
                            .get(i)
                            .copied()
                            .unwrap_or(HighlightKind::Default),
                    );
                }
                Ok(HighlightEvent::HighlightEnd) => {
                    stack.pop();
                }
                Err(_) => break,
            }
        }

        spans
    }
}

impl Default for Highlighter {
    fn default() -> Self {
        Self::new()
    }
}

// These tests check real highlighting/parsing, so they need every grammar.
#[cfg(all(test, feature = "all-languages"))]
#[path = "tests/syntax.rs"]
mod tests;
