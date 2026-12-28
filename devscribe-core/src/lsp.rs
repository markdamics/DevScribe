//! A minimal `async-lsp` client: spawns one language server per language,
//! forwards `didOpen`/`didChange` notifications to it, streams
//! `publishDiagnostics` back out, and handles `textDocument/completion`
//! requests. Full-text sync only (no incremental `TextDocumentContentChangeEvent`
//! ranges) — same "reparse the whole thing" simplification as `syntax`, and
//! always spec-legal regardless of what the server advertises.
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::process::Stdio;

use async_lsp::lsp_types::{
    ClientCapabilities, CompletionClientCapabilities, CompletionItemCapability, ConfigurationParams,
    DidChangeConfigurationParams, DocumentDiagnosticParams, DocumentDiagnosticReport, DocumentDiagnosticReportResult, RegistrationParams, CompletionParams, CompletionResponse,
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DocumentFormattingParams, FormattingOptions, ApplyWorkspaceEditParams, ApplyWorkspaceEditResponse,
    CodeActionCapabilityResolveSupport, CodeActionClientCapabilities, CodeActionContext,
    CodeActionKindLiteralSupport, CodeActionLiteralSupport, CodeActionParams,
    DocumentChangeOperation, DocumentChanges, ExecuteCommandParams, WorkspaceEditClientCapabilities,
    SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokensClientCapabilities,
    SemanticTokensClientCapabilitiesRequests, SemanticTokensFullOptions, SemanticTokensLegend,
    SemanticTokensParams, SemanticTokensResult, SemanticTokensServerCapabilities, TokenFormat,
    DynamicRegistrationClientCapabilities, GotoCapability, GotoDefinitionParams,
    GotoDefinitionResponse, Hover, HoverClientCapabilities, HoverContents, HoverParams,
    InitializeParams, InitializedParams, InlayHint, InlayHintClientCapabilities, InlayHintKind,
    InlayHintLabel, InlayHintParams, LocationLink, LogMessageParams, MarkedString,
    OneOf, PartialResultParams, ProgressParams, PublishDiagnosticsParams, ReferenceContext,
    NumberOrString, ProgressParamsValue, ReferenceParams, RenameClientCapabilities, RenameParams,
    ShowMessageParams, SignatureHelpClientCapabilities, SignatureHelpParams,
    TextDocumentClientCapabilities, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentPositionParams, VersionedTextDocumentIdentifier,
    WorkDoneProgress, WorkDoneProgressParams, WorkspaceClientCapabilities, WorkspaceFolder,
    WorkspaceSymbolClientCapabilities, WorkspaceSymbolParams, WorkspaceSymbolResponse,
};
use async_lsp::router::Router;

use crate::syntax::HighlightKind;
use async_lsp::{LanguageClient, LanguageServer, MainLoop, ResponseError};
use futures::channel::mpsc;
use futures::{FutureExt, SinkExt, StreamExt};

pub use async_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, CompletionItem, CompletionItemKind, CompletionTextEdit, Diagnostic, DiagnosticSeverity, Documentation,
    InsertTextFormat, Location, MarkupContent, ParameterInformation, ParameterLabel, Position,
    Range, SignatureInformation, SymbolKind, TextEdit, Url,
};

/// A language DevScribe knows how to talk to a language server for. The last
/// three aren't languages of their own: their servers work on files that also
/// have another server (`is_companion`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LspLanguage {
    Rust,
    Java,
    Python,
    JavaScript,
    TypeScript,
    Cpp,
    Kotlin,
    Swift,
    Html,
    /// CSS, SCSS and Less.
    Css,
    Json,
    Qml,
    Lua,
    /// sh and bash, but not zsh, which its server can't read.
    Shell,
    Eslint,
    Tailwind,
    Emmet,
}

impl LspLanguage {
    /// Every language this crate talks to a server for.
    pub const ALL: [LspLanguage; 17] = [
        LspLanguage::Rust,
        LspLanguage::Java,
        LspLanguage::Python,
        LspLanguage::JavaScript,
        LspLanguage::TypeScript,
        LspLanguage::Cpp,
        LspLanguage::Kotlin,
        LspLanguage::Swift,
        LspLanguage::Html,
        LspLanguage::Css,
        LspLanguage::Json,
        LspLanguage::Qml,
        LspLanguage::Lua,
        LspLanguage::Shell,
        LspLanguage::Eslint,
        LspLanguage::Tailwind,
        LspLanguage::Emmet,
    ];

    /// Display name for the settings panel's per-language toggles.
    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Java => "Java",
            Self::Python => "Python",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Cpp => "C/C++",
            Self::Kotlin => "Kotlin",
            Self::Swift => "Swift",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Json => "JSON",
            Self::Qml => "QML",
            Self::Lua => "Lua",
            Self::Shell => "Shell",
            Self::Eslint => "ESLint",
            Self::Tailwind => "Tailwind CSS",
            Self::Emmet => "Emmet",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "rs" => Some(Self::Rust),
            "java" => Some(Self::Java),
            "py" | "pyi" => Some(Self::Python),
            "js" | "mjs" | "cjs" | "jsx" => Some(Self::JavaScript),
            "ts" | "mts" | "cts" | "tsx" => Some(Self::TypeScript),
            "cpp" | "cc" | "cxx" | "c" | "h" | "hpp" | "hxx" => Some(Self::Cpp),
            "kt" | "kts" => Some(Self::Kotlin),
            "swift" => Some(Self::Swift),
            "html" | "htm" => Some(Self::Html),
            "css" | "scss" | "less" => Some(Self::Css),
            "json" | "jsonc" => Some(Self::Json),
            "qml" => Some(Self::Qml),
            "lua" => Some(Self::Lua),
            "sh" | "bash" => Some(Self::Shell),
            _ => None,
        }
    }

    /// `from_extension`, and bash's own config files.
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        match path.file_name()?.to_str()? {
            ".bashrc" | ".bash_profile" | ".bash_aliases" | ".bash_logout" | ".profile" => Some(Self::Shell),
            _ => Self::from_extension(path.extension()?.to_str()?),
        }
    }

    /// The language whose server handles this one. JavaScript shares
    /// TypeScript's, so a mixed project runs one server that sees every
    /// open file.
    pub fn server(self) -> Self {
        match self {
            Self::JavaScript => Self::TypeScript,
            other => other,
        }
    }

    /// Whether this server only adds to what a file's own server does.
    pub fn is_companion(self) -> bool {
        matches!(self, Self::Eslint | Self::Tailwind | Self::Emmet)
    }

    /// Whether this is one of the web servers, which complete while typing
    /// words rather than only after a `.`, and are asked again at every
    /// letter.
    pub fn is_web(self) -> bool {
        matches!(self, Self::Html | Self::Css | Self::Json) || self.is_companion()
    }

    /// Whether the server is asked for completions while typing a word, not
    /// only after a `.`. Their answers are narrowed down here.
    pub fn completes_words(self) -> bool {
        self.is_web() || matches!(self, Self::Qml | Self::Lua | Self::Shell)
    }

    /// Whether the server asks for its settings (`server_settings`).
    fn reads_settings(self) -> bool {
        self.is_web() || matches!(self, Self::Lua | Self::Shell)
    }

    /// What to call the server where there's little room. The web servers'
    /// own names are long and say no more than this.
    pub fn server_name(self) -> &'static str {
        if self.is_web() { self.label() } else { self.command() }
    }

    /// Whether the server can have types to show inline.
    pub fn has_type_hints(self) -> bool {
        !self.is_web() && !matches!(self, Self::Qml | Self::Lua | Self::Shell)
    }

    pub fn command(self) -> &'static str {
        match self {
            Self::Rust => "rust-analyzer",
            Self::Java => "jdtls",
            Self::Python => "pyright-langserver",
            Self::JavaScript | Self::TypeScript => "typescript-language-server",
            Self::Cpp => "clangd",
            Self::Kotlin => "kotlin-language-server",
            Self::Swift => "sourcekit-lsp",
            Self::Html => "vscode-html-language-server",
            Self::Css => "vscode-css-language-server",
            Self::Json => "vscode-json-language-server",
            Self::Qml => "qmlls",
            Self::Lua => "lua-language-server",
            Self::Shell => "bash-language-server",
            Self::Eslint => "vscode-eslint-language-server",
            Self::Tailwind => "tailwindcss-language-server",
            Self::Emmet => "emmet-language-server",
        }
    }

    /// Extra args passed after the binary name (e.g. `--stdio` for servers
    /// that require it).
    pub fn args(self) -> &'static [&'static str] {
        match self {
            Self::Python => &["--stdio"],
            Self::JavaScript | Self::TypeScript => &["--stdio"],
            _ if self.is_web() => &["--stdio"],
            Self::Shell => &["start"],
            _ => &[],
        }
    }

    pub fn language_id(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Java => "java",
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
            Self::Cpp => "cpp",
            Self::Kotlin => "kotlin",
            Self::Swift => "swift",
            Self::Html => "html",
            Self::Css => "css",
            Self::Json => "json",
            Self::Qml => "qml",
            Self::Lua => "lua",
            Self::Shell => "shellscript",
            Self::Eslint => "eslint",
            Self::Tailwind => "tailwindcss",
            Self::Emmet => "emmet",
        }
    }
}

/// The LSP `languageId` for the document `uri` on `server`'s connection. It
/// can differ from the server's own language: typescript-language-server also
/// serves JavaScript, and only parses JSX in a `.tsx` file when told it's
/// `typescriptreact`.
fn document_language_id(uri: &Url, server: LspLanguage) -> &'static str {
    let ext = uri.path().rsplit_once('.').map_or(String::new(), |(_, ext)| ext.to_ascii_lowercase());
    match ext.as_str() {
        "tsx" => "typescriptreact",
        "jsx" => "javascriptreact",
        "scss" => "scss",
        "less" => "less",
        "json" if allows_json_comments(uri) => "jsonc",
        "jsonc" => "jsonc",
        ext => LspLanguage::from_extension(ext).unwrap_or(server).language_id(),
    }
}

/// Config files that are read with comments and trailing commas allowed.
fn allows_json_comments(uri: &Url) -> bool {
    let name = uri.path().rsplit('/').next().unwrap_or_default();
    name.starts_with("tsconfig") || name.starts_with("jsconfig") || name == ".eslintrc.json" || uri.path().contains("/.vscode/")
}

/// A command the app sends into a running worker (see `run`).
#[derive(Debug, Clone)]
pub enum LspCommand {
    DidOpen { uri: Url, text: String },
    DidChange { uri: Url, text: String },
    DidClose { uri: Url },
    /// `line_prefix` is the line up to the caret. Web servers answer with
    /// everything they know, thousands of entries for CSS and Tailwind, so
    /// the reply is narrowed down to what fits it.
    Completion { uri: Url, line: u32, character: u32, line_prefix: String },
    /// `textDocument/diagnostic`, for a server that reports problems when
    /// asked instead of by itself (ESLint). Answered with
    /// `LspEvent::Diagnostics`.
    PullDiagnostics { uri: Url },
    Hover { uri: Url, line: u32, character: u32 },
    /// `textDocument/signatureHelp` — requested on `(`/`,` while typing a
    /// call, mirroring `Completion`'s "one request per trigger keystroke"
    /// shape rather than tracking paren depth client-side; the server
    /// already computes `active_signature`/`active_parameter` for whatever
    /// position it's given.
    SignatureHelp { uri: Url, line: u32, character: u32 },
    /// `textDocument/definition` — "Go to Definition".
    GotoDefinition { uri: Url, line: u32, character: u32 },
    /// `textDocument/references` — "Find All References", across the whole
    /// project (every server this app talks to indexes the workspace, not
    /// just the open file).
    References { uri: Url, line: u32, character: u32 },
    /// `textDocument/rename` — "Rename Symbol". `new_name` is whatever the
    /// user typed into the context menu's rename prompt; the server is
    /// trusted to reject an invalid one via a `ResponseError` (surfaced as
    /// `LspEvent::Unavailable`-style silence — see the `run` loop's handler).
    Rename { uri: Url, line: u32, character: u32, new_name: String },
    /// `workspace/symbol` — "Search Symbol in Project", the command
    /// palette's `#query` mode. Every server this app talks to indexes the
    /// whole workspace for this the same way `References` does, not just
    /// open files.
    WorkspaceSymbol { query: String },
    /// `textDocument/inlayHint` — inline type hints (roadmap item 13),
    /// requested for the whole document (`start`/`end` cover line 0 through
    /// the last line) rather than just the visible viewport, the same
    /// "simplify, the server can handle it" trade-off `DidChange`'s
    /// full-text sync already makes. `devscribe`'s state layer re-requests
    /// this whenever a buffer settles after an edit (`flush_pending_edits`),
    /// mirroring how it re-sends `DidChange` there.
    InlayHint { uri: Url, start_line: u32, start_character: u32, end_line: u32, end_character: u32 },
    /// `textDocument/formatting` — "Format Document", and format on save.
    /// Answered with `LspEvent::Formatted` every time, even when the server
    /// has no formatter or the request fails, so a save waiting on it is
    /// never left hanging.
    Formatting { uri: Url, tab_size: u32, insert_spaces: bool },
    /// `textDocument/codeAction` — the quick fixes and refactors on offer
    /// for `range` (the caret, or the selection). `diagnostics` are the
    /// ones touching that range, sent back as the server reported them:
    /// most quick fixes are keyed on a diagnostic's `code`/`data`.
    CodeAction { uri: Url, range: Range, diagnostics: Vec<Diagnostic> },
    /// Runs one action from a `LspEvent::CodeActions` reply: resolves its
    /// edit first if the server deferred it (`codeAction/resolve`), applies
    /// the edit (`LspEvent::ApplyEdit`), then runs its command, if any
    /// (`workspace/executeCommand`; whatever the command changes comes back
    /// as more `ApplyEdit`s through `workspace/applyEdit`).
    RunCodeAction { action: CodeActionOrCommand },
    /// `textDocument/semanticTokens/full` — the server's own classification
    /// of every identifier (a macro vs a function, a trait vs a struct, a
    /// mutable binding), laid over tree-sitter's colours. Answered with
    /// `LspEvent::SemanticTokens`, unless the server doesn't offer them.
    SemanticTokens { uri: Url },
}

/// An event a running worker reports back to the app.
#[derive(Debug, Clone)]
pub enum LspEvent {
    /// The server is initialized; `sender` accepts `LspCommand`s.
    Ready(mpsc::Sender<LspCommand>),
    Diagnostics {
        uri: Url,
        diagnostics: Vec<Diagnostic>,
    },
    Completions {
        uri: Url,
        line: u32,
        character: u32,
        items: Vec<CompletionItem>,
    },
    /// The hover documentation for the position a `LspCommand::Hover`
    /// request asked about, already flattened to plain text (see
    /// `hover_to_text`) — `None` if the server had nothing to say about that
    /// position, which is a normal, common response, not an error.
    Hover {
        uri: Url,
        line: u32,
        character: u32,
        text: Option<String>,
    },
    /// The result of a `LspCommand::SignatureHelp` request — empty
    /// `signatures` means the server had nothing to offer at that position
    /// (the cursor isn't inside a call it recognizes), not an error.
    SignatureHelp {
        uri: Url,
        line: u32,
        character: u32,
        signatures: Vec<SignatureInformation>,
        active_signature: Option<u32>,
        active_parameter: Option<u32>,
    },
    /// The result of a `LspCommand::GotoDefinition` request, already
    /// normalized to a flat list regardless of which of the three shapes
    /// `textDocument/definition` is allowed to reply with (see
    /// `goto_definition_to_locations`). Empty means the server had nothing
    /// to offer for that position, not an error.
    Definition {
        uri: Url,
        line: u32,
        character: u32,
        locations: Vec<Location>,
    },
    /// The result of a `LspCommand::References` request.
    References {
        uri: Url,
        line: u32,
        character: u32,
        locations: Vec<Location>,
    },
    /// The result of a `LspCommand::Rename` request — `edits` is the
    /// server's `WorkspaceEdit.changes` flattened to a plain list (this
    /// client never advertises `documentChanges` support, so a
    /// spec-conforming server replies with `changes` alone). Empty means
    /// either the server had nothing to rename at that position or rejected
    /// `new_name` outright; both look the same to the caller (a no-op,
    /// nothing applied) since a `ResponseError`'s message isn't worth a
    /// whole new event variant just to surface here.
    RenameResult {
        uri: Url,
        line: u32,
        character: u32,
        edits: Vec<(Url, Vec<TextEdit>)>,
    },
    /// The result of a `LspCommand::WorkspaceSymbol` request, already
    /// flattened past `WorkspaceSymbolResponse`'s two response shapes (see
    /// `workspace_symbol_response_to_entries`) — entries with no concrete
    /// `Location` (a `WorkspaceSymbol` resolved lazily, which this client
    /// never requests — see `symbol` capability below) are dropped rather
    /// than shown as unreachable.
    WorkspaceSymbols { query: String, symbols: Vec<SymbolEntry> },
    /// The result of a `LspCommand::InlayHint` request, already flattened
    /// past `InlayHint`'s own richer shape to just what the editor canvas
    /// renders — see `InlayHintEntry`. A parameter-name hint
    /// (`InlayHintKind::PARAMETER`) is dropped rather than kept: roadmap
    /// item 13 asks for inferred *types*, a separate (and separately-scoped)
    /// feature from parameter-name hints. Empty means the server had
    /// nothing to offer for this range, not an error.
    InlayHints { uri: Url, hints: Vec<InlayHintEntry> },
    /// The result of a `LspCommand::Formatting` request. `edits: None`
    /// means the server can't format this file (no formatting provider, or
    /// the request failed); `Some(vec![])` means it's already formatted.
    Formatted { uri: Url, edits: Option<Vec<TextEdit>> },
    /// The result of a `LspCommand::CodeAction` request, for the caret
    /// position `line`/`character` it was made for. Empty means nothing is
    /// on offer there.
    CodeActions { uri: Url, line: u32, character: u32, actions: Vec<CodeActionOrCommand> },
    /// The result of a `LspCommand::SemanticTokens` request, decoded to
    /// absolute positions and already mapped to highlight kinds — see
    /// `SemanticTokenEntry`.
    SemanticTokens { uri: Url, tokens: Vec<SemanticTokenEntry> },
    /// Edits to apply, from a code action or a server's
    /// `workspace/applyEdit` request. `label` says what they're for.
    ApplyEdit { label: String, edits: Vec<(Url, Vec<TextEdit>)> },
    /// Binary not found anywhere — the app should auto-install it.
    NeedsInstall,
    /// The server binary couldn't be spawned, or the connection died
    /// before `Ready`.
    Unavailable(String),
    /// The server got to `Ready` and then its connection ended without the
    /// app asking for that: the process crashed, was killed, or closed its
    /// pipes. Sent at most once, as the worker's last event. The `String`
    /// says where the server's stderr log is.
    Exited(String),
    /// A `$/progress` notification (`textDocument/... ` work-done progress —
    /// rust-analyzer's own "Indexing", "Fetching metadata", etc.), for the
    /// status bar's visual-feedback pass. `percentage`/`message` are
    /// whatever `Report` last carried for this `token` (`None` for
    /// indeterminate progress); `done: true` on the matching `End` says
    /// this token's operation finished, so the app can clear it rather than
    /// leaving a stale "Indexing…" on screen forever. Every server this app
    /// talks to may report zero, one, or several concurrently-running
    /// tokens; each gets its own `Progress` event, keyed by `token`, rather
    /// than trying to merge them into one line here.
    Progress {
        token: String,
        title: Option<String>,
        message: Option<String>,
        percentage: Option<u32>,
        done: bool,
    },
}

/// One semantic token, decoded from the LSP's relative encoding. `line`,
/// `start` and `length` are in UTF-16 code units, like every LSP position.
/// `kind` is the colour to draw it in (`None`: leave tree-sitter's), and
/// `mutable` marks a mutable binding, which is underlined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemanticTokenEntry {
    pub line: u32,
    pub start: u32,
    pub length: u32,
    pub kind: Option<HighlightKind>,
    pub mutable: bool,
}

/// Which colour a semantic token gets, from its type and modifiers (names
/// from the server's legend: the LSP's standard ones, plus the extras
/// rust-analyzer, clangd and jdtls send). `None` leaves tree-sitter's colour
/// alone — punctuation, operators and anything not worth overriding.
pub fn semantic_token_kind(token_type: &str, modifiers: &[&str]) -> Option<HighlightKind> {
    let constant = modifiers.contains(&"constant") || (modifiers.contains(&"static") && modifiers.contains(&"readonly"));
    Some(match token_type {
        "namespace" | "type" | "class" | "enum" | "interface" | "struct" | "typeParameter" | "typeAlias"
        | "builtinType" | "union" | "trait" | "selfTypeKeyword" | "concept" => HighlightKind::Type,
        "function" | "method" => HighlightKind::Function,
        "macro" | "macroBang" | "procMacro" => HighlightKind::Macro,
        "enumMember" | "boolean" | "constParameter" => HighlightKind::Constant,
        "variable" | "property" | "parameter" if constant => HighlightKind::Constant,
        "variable" | "property" | "parameter" => HighlightKind::Default,
        "keyword" | "modifier" | "selfKeyword" => HighlightKind::Keyword,
        "decorator" | "attribute" | "builtinAttribute" | "derive" | "deriveHelper" | "lifetime" | "label"
        | "annotation" => HighlightKind::Attribute,
        "string" | "character" | "regexp" => HighlightKind::String,
        "number" => HighlightKind::Number,
        "comment" => HighlightKind::Comment,
        _ => return None,
    })
}

/// Decodes `data` (each token's position relative to the previous one)
/// using `legend`, dropping tokens that change nothing.
fn decode_semantic_tokens(data: &[SemanticToken], legend: &SemanticTokensLegend) -> Vec<SemanticTokenEntry> {
    let (mut line, mut start) = (0u32, 0u32);
    let mut out = Vec::with_capacity(data.len());
    for token in data {
        if token.delta_line > 0 {
            line += token.delta_line;
            start = token.delta_start;
        } else {
            start += token.delta_start;
        }
        let Some(token_type) = legend.token_types.get(token.token_type as usize) else {
            continue;
        };
        let modifiers: Vec<&str> = legend
            .token_modifiers
            .iter()
            .enumerate()
            .filter(|(bit, _)| *bit < 32 && token.token_modifiers_bitset & (1 << bit) != 0)
            .map(|(_, modifier)| modifier.as_str())
            .collect();
        let kind = semantic_token_kind(token_type.as_str(), &modifiers);
        let mutable = modifiers.contains(&"mutable");
        if kind.is_some() || mutable {
            out.push(SemanticTokenEntry { line, start, length: token.length, kind, mutable });
        }
    }
    out
}

/// One `workspace/symbol` search result, flattened from whichever of
/// `SymbolInformation`/`WorkspaceSymbol` the server replied with — see
/// `workspace_symbol_response_to_entries`.
#[derive(Debug, Clone)]
pub struct SymbolEntry {
    pub name: String,
    pub kind: SymbolKind,
    /// The enclosing scope's name, if the server sent one (e.g. the class a
    /// method belongs to) — shown as secondary context, not used for
    /// matching.
    pub container_name: Option<String>,
    pub location: Location,
}

/// One `textDocument/inlayHint` result, flattened to just what the editor
/// canvas needs to draw it — `text` already has `padding_left`/
/// `padding_right`'s spacing folded in (see `inlay_hint_to_entry`), and
/// `InlayHintLabel`'s two shapes (a plain string or several label parts)
/// are joined to one string, since this client never requests per-part
/// hover/navigation (`InlayHintLabelPart`'s own `location`/`tooltip`), which
/// is the only reason to keep them separate.
#[derive(Debug, Clone)]
pub struct InlayHintEntry {
    pub line: u32,
    pub character: u32,
    pub text: String,
}

struct ClientState {
    diagnostics_tx: mpsc::UnboundedSender<PublishDiagnosticsParams>,
    progress_tx: mpsc::UnboundedSender<ProgressParams>,
    apply_edit_tx: mpsc::UnboundedSender<ApplyWorkspaceEditParams>,
    refresh_tx: mpsc::UnboundedSender<()>,
    /// What `workspace/configuration` is answered from.
    settings: serde_json::Value,
}

impl LanguageClient for ClientState {
    type Error = ResponseError;
    type NotifyResult = ControlFlow<async_lsp::Result<()>>;

    fn publish_diagnostics(&mut self, params: PublishDiagnosticsParams) -> Self::NotifyResult {
        let _ = self.diagnostics_tx.unbounded_send(params);
        ControlFlow::Continue(())
    }

    fn progress(&mut self, params: ProgressParams) -> Self::NotifyResult {
        let _ = self.progress_tx.unbounded_send(params);
        ControlFlow::Continue(())
    }

    /// A server asking the editor to change files — what most code-action
    /// commands do instead of returning an edit. The edit is forwarded to
    /// the app and reported as applied: the app applies it to the open
    /// buffer (opening the file first if needed) without asking.
    fn apply_edit(
        &mut self,
        params: ApplyWorkspaceEditParams,
    ) -> futures::future::BoxFuture<'static, Result<ApplyWorkspaceEditResponse, Self::Error>> {
        let sent = self.apply_edit_tx.unbounded_send(params).is_ok();
        Box::pin(async move {
            Ok(ApplyWorkspaceEditResponse { applied: sent, failure_reason: None, failed_change: None })
        })
    }

    fn configuration(
        &mut self,
        params: ConfigurationParams,
    ) -> futures::future::BoxFuture<'static, Result<Vec<serde_json::Value>, Self::Error>> {
        let values = params.items.iter().map(|item| settings_section(&self.settings, item.section.as_deref().unwrap_or(""))).collect();
        Box::pin(async move { Ok(values) })
    }

    /// Accepted without doing anything, as Tailwind's server gives up when
    /// it's refused.
    fn register_capability(&mut self, _params: RegistrationParams) -> futures::future::BoxFuture<'static, Result<(), Self::Error>> {
        Box::pin(async { Ok(()) })
    }

    /// Asks for the problems of every open file again.
    fn workspace_diagnostic_refresh(&mut self, _params: ()) -> futures::future::BoxFuture<'static, Result<(), Self::Error>> {
        let _ = self.refresh_tx.unbounded_send(());
        Box::pin(async { Ok(()) })
    }

    fn show_message(&mut self, _params: ShowMessageParams) -> Self::NotifyResult {
        ControlFlow::Continue(())
    }

    fn log_message(&mut self, _params: LogMessageParams) -> Self::NotifyResult {
        ControlFlow::Continue(())
    }
}

/// The part of `settings` a server asks for by its dotted name. An empty name
/// is all of it.
fn settings_section(settings: &serde_json::Value, name: &str) -> serde_json::Value {
    name.split('.').filter(|part| !part.is_empty()).try_fold(settings, |value, part| value.get(part)).cloned().unwrap_or_default()
}

/// The settings of a server that expects an editor to have some.
fn server_settings(language: LspLanguage, root: &Url, folders: &[PathBuf]) -> serde_json::Value {
    use serde_json::json;
    match language {
        LspLanguage::Css => {
            // `@tailwind`, `@apply` and the like aren't mistakes.
            let lint = json!({ "validate": true, "lint": { "unknownAtRules": "ignore" } });
            json!({ "css": lint, "scss": lint, "less": lint })
        }
        LspLanguage::Json => {
            let schema = |files: &[&str], name: &str| json!({ "fileMatch": files, "url": format!("https://www.schemastore.org/{name}.json") });
            json!({ "json": {
                "validate": { "enable": true },
                "format": { "enable": true },
                "schemas": [
                    schema(&["package.json"], "package"),
                    schema(&["tsconfig.json", "tsconfig.*.json"], "tsconfig"),
                    schema(&["jsconfig.json", "jsconfig.*.json"], "jsconfig"),
                    schema(&[".eslintrc.json"], "eslintrc"),
                    schema(&[".prettierrc.json"], "prettierrc"),
                ],
            }})
        }
        LspLanguage::Eslint => json!({
            "validate": "on",
            "run": "onType",
            "quiet": false,
            "format": false,
            "onIgnoredFiles": "off",
            "options": {},
            "rulesCustomizations": [],
            "problems": { "shortenToSingleLine": false },
            "experimental": { "useFlatConfig": false },
            "nodePath": null,
            "useESLintClass": false,
            "codeActionOnSave": { "enable": false, "mode": "all" },
            "codeAction": {
                "disableRuleComment": { "enable": true, "location": "separateLine" },
                "showDocumentation": { "enable": false },
            },
            "workingDirectory": { "mode": "auto" },
            "workspaceFolder": { "uri": root, "name": "root" },
        }),
        LspLanguage::Lua => json!({ "Lua": {
            // It would ask whether to set itself up for libraries it knows.
            "workspace": { "library": folders, "checkThirdParty": false },
            "telemetry": { "enable": false },
        }}),
        LspLanguage::Shell => json!({ "bashIde": {} }),
        LspLanguage::Tailwind => json!({ "tailwindCSS": {}, "editor": {} }),
        _ => json!({}),
    }
}

/// How well `candidate` fits what's typed, lower being better: starting with
/// it, containing it, or having its letters in order.
fn completion_rank(typed: &str, candidate: &str) -> Option<u8> {
    let candidate = candidate.to_lowercase();
    if candidate.starts_with(typed) {
        return Some(0);
    }
    if candidate.contains(typed) {
        return Some(1);
    }
    let mut rest = candidate.chars();
    typed.chars().all(|c| rest.any(|other| other == c)).then_some(2)
}

/// The entries that fit the text before the caret, best first.
fn fitting_completions(items: Vec<CompletionItem>, line_prefix: &str) -> Vec<CompletionItem> {
    let units: Vec<u16> = line_prefix.encode_utf16().collect();
    let word = line_prefix.chars().rev().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).count();
    let word: String = line_prefix.chars().skip(line_prefix.chars().count() - word).collect();
    let mut ranked: Vec<(u8, CompletionItem)> = items
        .into_iter()
        .filter_map(|item| {
            // An entry says itself which text it replaces.
            let typed = match completion_edit(&item) {
                Some((range, _)) => String::from_utf16_lossy(units.get(range.start.character as usize..)?),
                None => word.clone(),
            };
            let rank = completion_rank(&typed.to_lowercase(), item.filter_text.as_deref().unwrap_or(&item.label))?;
            Some((rank, item))
        })
        .collect();
    ranked.sort_by(|(a_rank, a), (b_rank, b)| {
        let key = |item: &CompletionItem| item.sort_text.clone().unwrap_or_else(|| item.label.clone());
        a_rank.cmp(b_rank).then_with(|| key(a).cmp(&key(b)))
    });
    ranked.into_iter().take(50).map(|(_, item)| item).collect()
}

/// The text a completion replaces and what it puts there, if it says so.
pub fn completion_edit(item: &CompletionItem) -> Option<(Range, &str)> {
    match item.text_edit.as_ref()? {
        CompletionTextEdit::Edit(edit) => Some((edit.range, &edit.new_text)),
        CompletionTextEdit::InsertAndReplace(edit) => Some((edit.insert, &edit.new_text)),
    }
}

/// `initializationOptions` sent with the `initialize` request. `None` (the
/// server's own defaults) for every server except rust-analyzer, whose
/// defaults are sized for a machine that runs nothing else. Left alone, it
/// uses one cache-priming worker per physical core and runs `cargo check`
/// on save with one rustc job per logical CPU. On an iced/wgpu-sized
/// dependency tree, that plus a `cargo build`/`cargo run` in a terminal
/// (or a second editor window with its own rust-analyzer) is enough to fill
/// RAM and swap. So we always ask for lighter settings
/// ([`rust_analyzer_options`]) that keep every feature:
/// - `numThreads` — at most 4 main-loop workers, so fewer requests run in
///   parallel, each holding its own analysis state.
/// - `cachePriming.numThreads: 2` — startup indexing still happens, just
///   with less in flight at once, which lowers the startup peak.
/// - `check.extraArgs: --jobs N` — on-save `cargo check` uses half the
///   CPUs, so it leaves room for a build running alongside it.
///
/// `low_memory` (Settings → "Low-memory rust-analyzer") goes further and
/// trades features for a much smaller resident set (the defaults easily
/// reach 3+ GB here):
/// - `cachePriming.enable: false` — no up-front indexing of every crate;
///   items get analysed lazily as files are opened, which cuts the startup
///   peak (at the cost of slower first completions in a not-yet-seen crate).
/// - `procMacro.enable: false` — no `rust-analyzer-proc-macro-srv` process
///   and no expanded derive output kept in memory; items generated by
///   proc macros (`#[derive(Serialize)]` impls, etc.) are invisible to
///   completion/type inference.
/// - `lru.capacity: 64` — half the default parse-tree cache.
/// - 2 main-loop workers and `cargo check --jobs 2`.
///
/// `checkOnSave` stays on in both modes: losing on-save diagnostics would
/// hurt far more than capping the job count saves.
pub fn initialization_options(language: LspLanguage, low_memory: bool) -> Option<serde_json::Value> {
    match language {
        LspLanguage::Rust => {
            let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
            Some(rust_analyzer_options(low_memory, cpus))
        }
        LspLanguage::Html => Some(serde_json::json!({
            "provideFormatter": true,
            "embeddedLanguages": { "css": true, "javascript": true },
        })),
        LspLanguage::Css | LspLanguage::Json => Some(serde_json::json!({ "provideFormatter": true })),
        _ => None,
    }
}

/// rust-analyzer's options for a machine with `cpus` logical CPUs. Split
/// out of [`initialization_options`] so tests can pin the CPU count.
pub fn rust_analyzer_options(low_memory: bool, cpus: usize) -> serde_json::Value {
    let half = (cpus / 2).max(1);
    if low_memory {
        serde_json::json!({
            "numThreads": half.min(2),
            "cachePriming": { "enable": false },
            "procMacro": { "enable": false },
            "lru": { "capacity": 64 },
            "check": { "extraArgs": ["--jobs", half.min(2).to_string()] },
        })
    } else {
        serde_json::json!({
            "numThreads": half.min(4),
            "cachePriming": { "numThreads": half.min(2) },
            "check": { "extraArgs": ["--jobs", half.to_string()] },
        })
    }
}

/// Sends `LspEvent::Exited` when dropped, unless `disarm`ed. Created once
/// `run` has sent `Ready`, so every later way out of `run` (the main loop
/// ending, a request losing its server half way, a notification channel
/// closing, a panic) reports the server gone without each exit path having
/// to remember to. `try_send` is enough: each `Sender` clone has its own
/// guaranteed slot, and if the app already dropped the receiver (the
/// subscription went away) there is nobody left to tell.
struct ExitNotice {
    output: mpsc::Sender<LspEvent>,
    log_path: PathBuf,
    armed: bool,
}

impl ExitNotice {
    /// The app closed its end on purpose: not a crash.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ExitNotice {
    fn drop(&mut self) {
        if self.armed {
            let _ = self
                .output
                .try_send(LspEvent::Exited(format!("exited unexpectedly — see {}", self.log_path.display())));
        }
    }
}

/// Spawns a language server for `root` and drives it until the process dies
/// or `output` is dropped. `binary` is the resolved absolute path (or bare
/// name) of the server executable — callers (see `devscribe`'s `lsp_worker`)
/// are responsible for locating it first and emitting `NeedsInstall` if it
/// isn't found. `init_options` is passed through verbatim as
/// `initializationOptions` — see `initialization_options`. `folders` is where
/// QML modules or Lua definitions are (`DesktopProject`).
pub async fn run(
    root: PathBuf,
    language: LspLanguage,
    binary: PathBuf,
    init_options: Option<serde_json::Value>,
    folders: Vec<PathBuf>,
    mut output: mpsc::Sender<LspEvent>,
) {
    // Redirect stderr to a per-language log file so startup errors are
    // diagnosable. Path: ~/.local/share/devscribe/logs/<lang>.stderr.log
    let log_path = dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("devscribe")
        .join("logs")
        .join(format!("{}.stderr.log", language.language_id()));
    let _ = std::fs::create_dir_all(log_path.parent().unwrap());
    let stderr_cfg = std::fs::File::create(&log_path)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());

    // Build the command. Managed jdtls installs pass the install *directory*
    // as `binary`; we launch via `java -jar` directly instead of the Python
    // wrapper, matching how VS Code / Zed integrate jdtls.
    let mut cmd = if language == LspLanguage::Java && binary.is_dir() {
        match jdtls_command(&binary, &root) {
            Some(cmd) => cmd,
            None => {
                let _ = output
                    .send(LspEvent::Unavailable(format!(
                        "jdtls: java not found on PATH or launcher JAR missing \
                         — see {}",
                        log_path.display()
                    )))
                    .await;
                return;
            }
        }
    } else {
        let mut cmd = async_process::Command::new(&binary);
        for arg in language.args() {
            cmd.arg(arg);
        }
        if language == LspLanguage::Qml {
            for folder in &folders {
                cmd.arg("-I").arg(folder);
            }
        }
        // For managed JS/TS installs, set NODE_PATH so Node can find the
        // typescript peer package. npm -g --prefix puts modules in either
        // <prefix>/lib/node_modules/ (npm ≥7) or <prefix>/node_modules/.
        if matches!(language, LspLanguage::TypeScript | LspLanguage::JavaScript)
            && binary.is_absolute()
            && let Some(prefix) = binary.parent().and_then(|p| p.parent()) {
                for modules_dir in &[
                    prefix.join("lib").join("node_modules"),
                    prefix.join("node_modules"),
                ] {
                    if modules_dir.join("typescript").exists() {
                        cmd.env("NODE_PATH", modules_dir);
                        break;
                    }
                }
            }
        cmd
    };

    cmd.current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr_cfg)
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let _ = output
                .send(LspEvent::Unavailable(format!(
                    "{} not available: {err}",
                    language.command()
                )))
                .await;
            return;
        }
    };
    let child_stdout = child.stdout.take().expect("piped stdout");
    let child_stdin = child.stdin.take().expect("piped stdin");

    let (diagnostics_tx, mut diagnostics_rx) = mpsc::unbounded();
    let (progress_tx, mut progress_rx) = mpsc::unbounded();
    let (apply_edit_tx, mut apply_edit_rx) = mpsc::unbounded();
    let (refresh_tx, mut refresh_rx) = mpsc::unbounded();
    let Some(root_uri) = Url::from_file_path(&root).ok() else {
        let _ = output
            .send(LspEvent::Unavailable("project root has no file:// URI".into()))
            .await;
        return;
    };
    let settings = server_settings(language, &root_uri, &folders);
    let client_settings = settings.clone();
    let (mainloop, mut server) = MainLoop::new_client(|_server| {
        let mut router = Router::from_language_client(ClientState {
            diagnostics_tx,
            progress_tx,
            apply_edit_tx,
            refresh_tx,
            settings: client_settings,
        });
        // Ignore any server notifications we don't explicitly handle (e.g.
        // jdtls sends language/status, language/actionableNotification, etc.).
        router.unhandled_notification(|_, _| ControlFlow::Continue(()));
        router
    });

    // async-lsp requires the MainLoop and its `server` handle to live in the
    // same task — splitting them across tokio::spawn causes a "Sender is alive"
    // panic when iced drops the subscription future. We keep both here and use
    // futures::select! to drive the mainloop concurrently with server calls.
    let mainloop_fut = mainloop.run_buffered(child_stdout, child_stdin).fuse();
    futures::pin_mut!(mainloop_fut);

    // Poll mainloop alongside initialize so it can process server messages
    // during the handshake. root_uri is deprecated in favour of
    // workspaceFolders but jdtls still reads it to locate the project.
    let init = {
        #[allow(deprecated)] // jdtls still reads root_uri — see the comment above.
        let init_fut = server
            .initialize(InitializeParams {
                root_uri: Some(root_uri.clone()),
                workspace_folders: Some(vec![WorkspaceFolder {
                    uri: root_uri,
                    name: "root".into(),
                }]),
                capabilities: ClientCapabilities {
                    text_document: Some(TextDocumentClientCapabilities {
                        completion: Some(CompletionClientCapabilities {
                            completion_item: language.is_web().then(|| CompletionItemCapability {
                                snippet_support: Some(true),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }),
                        hover: Some(HoverClientCapabilities {
                            ..Default::default()
                        }),
                        signature_help: Some(SignatureHelpClientCapabilities {
                            ..Default::default()
                        }),
                        definition: Some(GotoCapability {
                            ..Default::default()
                        }),
                        references: Some(DynamicRegistrationClientCapabilities {
                            ..Default::default()
                        }),
                        rename: Some(RenameClientCapabilities {
                            ..Default::default()
                        }),
                        inlay_hint: Some(InlayHintClientCapabilities {
                            ..Default::default()
                        }),
                        formatting: Some(DynamicRegistrationClientCapabilities {
                            ..Default::default()
                        }),
                        semantic_tokens: Some(SemanticTokensClientCapabilities {
                            dynamic_registration: None,
                            requests: SemanticTokensClientCapabilitiesRequests {
                                range: Some(false),
                                full: Some(SemanticTokensFullOptions::Bool(true)),
                            },
                            token_types: [
                                SemanticTokenType::NAMESPACE,
                                SemanticTokenType::TYPE,
                                SemanticTokenType::CLASS,
                                SemanticTokenType::ENUM,
                                SemanticTokenType::INTERFACE,
                                SemanticTokenType::STRUCT,
                                SemanticTokenType::TYPE_PARAMETER,
                                SemanticTokenType::PARAMETER,
                                SemanticTokenType::VARIABLE,
                                SemanticTokenType::PROPERTY,
                                SemanticTokenType::ENUM_MEMBER,
                                SemanticTokenType::EVENT,
                                SemanticTokenType::FUNCTION,
                                SemanticTokenType::METHOD,
                                SemanticTokenType::MACRO,
                                SemanticTokenType::KEYWORD,
                                SemanticTokenType::MODIFIER,
                                SemanticTokenType::COMMENT,
                                SemanticTokenType::STRING,
                                SemanticTokenType::NUMBER,
                                SemanticTokenType::REGEXP,
                                SemanticTokenType::OPERATOR,
                                SemanticTokenType::DECORATOR,
                            ]
                            .to_vec(),
                            token_modifiers: [
                                SemanticTokenModifier::DECLARATION,
                                SemanticTokenModifier::DEFINITION,
                                SemanticTokenModifier::READONLY,
                                SemanticTokenModifier::STATIC,
                                SemanticTokenModifier::DEPRECATED,
                                SemanticTokenModifier::ABSTRACT,
                                SemanticTokenModifier::ASYNC,
                                SemanticTokenModifier::MODIFICATION,
                                SemanticTokenModifier::DOCUMENTATION,
                                SemanticTokenModifier::DEFAULT_LIBRARY,
                                SemanticTokenModifier::new("mutable"),
                                SemanticTokenModifier::new("constant"),
                            ]
                            .to_vec(),
                            formats: vec![TokenFormat::RELATIVE],
                            overlapping_token_support: Some(false),
                            multiline_token_support: Some(false),
                            server_cancel_support: None,
                            augments_syntax_tokens: Some(true),
                        }),
                        code_action: Some(CodeActionClientCapabilities {
                            code_action_literal_support: Some(CodeActionLiteralSupport {
                                code_action_kind: CodeActionKindLiteralSupport {
                                    value_set: [
                                        CodeActionKind::EMPTY,
                                        CodeActionKind::QUICKFIX,
                                        CodeActionKind::REFACTOR,
                                        CodeActionKind::REFACTOR_EXTRACT,
                                        CodeActionKind::REFACTOR_INLINE,
                                        CodeActionKind::REFACTOR_REWRITE,
                                        CodeActionKind::SOURCE,
                                        CodeActionKind::SOURCE_ORGANIZE_IMPORTS,
                                    ]
                                    .into_iter()
                                    .map(|kind| kind.as_str().to_string())
                                    .collect(),
                                },
                            }),
                            is_preferred_support: Some(true),
                            disabled_support: Some(true),
                            data_support: Some(true),
                            resolve_support: Some(CodeActionCapabilityResolveSupport {
                                properties: vec!["edit".into()],
                            }),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    workspace: Some(WorkspaceClientCapabilities {
                        apply_edit: Some(true),
                        configuration: language.reads_settings().then_some(true),
                        workspace_edit: Some(WorkspaceEditClientCapabilities {
                            document_changes: Some(true),
                            ..Default::default()
                        }),
                        symbol: Some(WorkspaceSymbolClientCapabilities {
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                initialization_options: init_options,
                ..InitializeParams::default()
            })
            .fuse();
        futures::pin_mut!(init_fut);
        futures::select! {
            r = init_fut => r,
            r = mainloop_fut => {
                if let Err(err) = r {
                    let line = format!("\n[lsp-mainloop] error: {err:?}\n");
                    let _ = std::fs::OpenOptions::new()
                        .append(true)
                        .open(&log_path)
                        .and_then(|mut f| { use std::io::Write; f.write_all(line.as_bytes()) });
                }
                let _ = output
                    .send(LspEvent::Unavailable(format!(
                        "initialize failed: service stopped — see {}",
                        log_path.display()
                    )))
                    .await;
                return;
            }
        }
    };
    let server_caps = match init {
        Ok(result) => result.capabilities,
        Err(err) => {
            let _ = output
                .send(LspEvent::Unavailable(format!(
                    "initialize failed: {err} — see {}",
                    log_path.display()
                )))
                .await;
            return;
        }
    };
    // The legend names the token types and modifiers by index; `None` if
    // the server can't produce whole-document tokens.
    let semantic_legend = match &server_caps.semantic_tokens_provider {
        Some(SemanticTokensServerCapabilities::SemanticTokensOptions(options)) => Some(options),
        Some(SemanticTokensServerCapabilities::SemanticTokensRegistrationOptions(options)) => {
            Some(&options.semantic_tokens_options)
        }
        None => None,
    }
    .filter(|options| !matches!(options.full, None | Some(SemanticTokensFullOptions::Bool(false))))
    .map(|options| options.legend.clone());
    let can_format = server_caps
        .document_formatting_provider
        .as_ref()
        .is_some_and(|provider| !matches!(provider, OneOf::Left(false)));
    if server.initialized(InitializedParams {}).is_err() {
        let _ = output
            .send(LspEvent::Unavailable(format!(
                "server stopped during startup — see {}",
                log_path.display()
            )))
            .await;
        return;
    }

    if language.reads_settings() {
        let _ = server.did_change_configuration(DidChangeConfigurationParams { settings });
    }

    let (cmd_tx, mut cmd_rx) = mpsc::channel(32);
    if output.send(LspEvent::Ready(cmd_tx)).await.is_err() {
        return;
    }
    let mut exit_notice = ExitNotice { output: output.clone(), log_path: log_path.clone(), armed: true };

    // Per-document version counter: `didChange` versions must strictly
    // increase (LSP spec, section 3.1.4) or the server treats the
    // notification as stale and drops it, silently freezing diagnostics
    // after the first edit.
    let mut doc_versions: HashMap<Url, i32> = HashMap::new();

    // Drives `$fut` (a server request) alongside the main loop until it
    // answers. If the main loop ends first (the server died), the error is
    // logged and `run` returns, the same as every request arm below.
    macro_rules! request {
        ($fut:expr) => {{
            let fut = $fut.fuse();
            futures::pin_mut!(fut);
            let result = futures::select! {
                r = fut => Some(r),
                r = mainloop_fut => {
                    if let Err(err) = r {
                        let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                        let _ = std::fs::OpenOptions::new()
                            .append(true)
                            .open(&log_path)
                            .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                    }
                    None
                }
            };
            match result {
                Some(r) => r,
                None => return,
            }
        }};
    }

    loop {
        futures::select! {
            r = mainloop_fut => {
                if let Err(err) = r {
                    let line = format!("\n[lsp-mainloop] error: {err:?}\n");
                    let _ = std::fs::OpenOptions::new()
                        .append(true)
                        .open(&log_path)
                        .and_then(|mut f| { use std::io::Write; f.write_all(line.as_bytes()) });
                }
                break;
            }
            diag = diagnostics_rx.next() => {
                let Some(params) = diag else { break };
                let event = LspEvent::Diagnostics {
                    uri: params.uri,
                    diagnostics: params.diagnostics,
                };
                if output.send(event).await.is_err() {
                    break;
                }
            }
            params = apply_edit_rx.next() => {
                let Some(params) = params else { break };
                let event = LspEvent::ApplyEdit {
                    label: params.label.unwrap_or_else(|| "Code action".into()),
                    edits: workspace_edit_to_changes(params.edit),
                };
                if output.send(event).await.is_err() {
                    break;
                }
            }
            refresh = refresh_rx.next() => {
                if refresh.is_none() {
                    break;
                }
                for uri in doc_versions.keys().cloned().collect::<Vec<_>>() {
                    let result = request!(server.document_diagnostic(document_diagnostic_params(uri.clone())));
                    if let Some(diagnostics) = result.ok().and_then(reported_diagnostics) {
                        let _ = output.send(LspEvent::Diagnostics { uri, diagnostics }).await;
                    }
                }
            }
            progress = progress_rx.next() => {
                let Some(params) = progress else { break };
                if output.send(progress_params_to_event(params)).await.is_err() {
                    break;
                }
            }
            cmd = cmd_rx.next() => {
                // The app dropped its sender: the pool entry was reset or
                // removed, so this ending is expected.
                let Some(cmd) = cmd else {
                    exit_notice.disarm();
                    break;
                };
                match cmd {
                    LspCommand::DidOpen { uri, text } => {
                        doc_versions.insert(uri.clone(), 0);
                        let language_id = document_language_id(&uri, language).into();
                        let _ = server.did_open(DidOpenTextDocumentParams {
                            text_document: TextDocumentItem {
                                uri,
                                language_id,
                                version: 0,
                                text,
                            },
                        });
                    }
                    LspCommand::DidChange { uri, text } => {
                        let version = doc_versions.entry(uri.clone()).or_insert(0);
                        *version += 1;
                        let _ = server.did_change(DidChangeTextDocumentParams {
                            text_document: VersionedTextDocumentIdentifier { uri, version: *version },
                            content_changes: vec![TextDocumentContentChangeEvent {
                                range: None,
                                range_length: None,
                                text,
                            }],
                        });
                    }
                    LspCommand::DidClose { uri } => {
                        doc_versions.remove(&uri);
                        let _ = server.did_close(DidCloseTextDocumentParams {
                            text_document: TextDocumentIdentifier { uri },
                        });
                    }
                    LspCommand::PullDiagnostics { uri } => {
                        let result = request!(server.document_diagnostic(document_diagnostic_params(uri.clone())));
                        if let Some(diagnostics) = result.ok().and_then(reported_diagnostics) {
                            let _ = output.send(LspEvent::Diagnostics { uri, diagnostics }).await;
                        }
                    }
                    LspCommand::Completion { uri, line, character, line_prefix } => {
                        // Drive mainloop alongside the completion request so
                        // the server can process our request and send a reply.
                        let comp_fut = server
                            .completion(CompletionParams {
                                text_document_position: TextDocumentPositionParams {
                                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                                    position: Position { line, character },
                                },
                                work_done_progress_params: WorkDoneProgressParams::default(),
                                partial_result_params: PartialResultParams::default(),
                                context: None,
                            })
                            .fuse();
                        futures::pin_mut!(comp_fut);
                        let result = futures::select! {
                            r = comp_fut => Some(r),
                            r = mainloop_fut => {
                                if let Err(err) = r {
                                    let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                                    let _ = std::fs::OpenOptions::new()
                                        .append(true)
                                        .open(&log_path)
                                        .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                                }
                                None
                            }
                        };
                        let Some(result) = result else { return; };
                        if let Ok(response) = result {
                            let items = match response {
                                Some(CompletionResponse::Array(v)) => v,
                                Some(CompletionResponse::List(l)) => l.items,
                                None => Vec::new(),
                            };
                            let capped: Vec<_> = if language.completes_words() {
                                fitting_completions(items, &line_prefix)
                            } else {
                                items.into_iter().take(50).collect()
                            };
                            let _ = output
                                .send(LspEvent::Completions {
                                    uri,
                                    line,
                                    character,
                                    items: capped,
                                })
                                .await;
                        }
                    }
                    LspCommand::Hover { uri, line, character } => {
                        // Same "drive mainloop alongside the request" shape
                        // as `LspCommand::Completion` above.
                        let hover_fut = server
                            .hover(HoverParams {
                                text_document_position_params: TextDocumentPositionParams {
                                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                                    position: Position { line, character },
                                },
                                work_done_progress_params: WorkDoneProgressParams::default(),
                            })
                            .fuse();
                        futures::pin_mut!(hover_fut);
                        let result = futures::select! {
                            r = hover_fut => Some(r),
                            r = mainloop_fut => {
                                if let Err(err) = r {
                                    let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                                    let _ = std::fs::OpenOptions::new()
                                        .append(true)
                                        .open(&log_path)
                                        .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                                }
                                None
                            }
                        };
                        let Some(result) = result else { return; };
                        if let Ok(response) = result {
                            let text = response.map(hover_to_text).filter(|s| !s.trim().is_empty());
                            let _ = output
                                .send(LspEvent::Hover { uri, line, character, text })
                                .await;
                        }
                    }
                    LspCommand::SignatureHelp { uri, line, character } => {
                        // Same "drive mainloop alongside the request" shape
                        // as `LspCommand::Completion`/`Hover` above.
                        let sig_fut = server
                            .signature_help(SignatureHelpParams {
                                text_document_position_params: TextDocumentPositionParams {
                                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                                    position: Position { line, character },
                                },
                                work_done_progress_params: WorkDoneProgressParams::default(),
                                context: None,
                            })
                            .fuse();
                        futures::pin_mut!(sig_fut);
                        let result = futures::select! {
                            r = sig_fut => Some(r),
                            r = mainloop_fut => {
                                if let Err(err) = r {
                                    let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                                    let _ = std::fs::OpenOptions::new()
                                        .append(true)
                                        .open(&log_path)
                                        .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                                }
                                None
                            }
                        };
                        let Some(result) = result else { return; };
                        if let Ok(Some(response)) = result {
                            let _ = output
                                .send(LspEvent::SignatureHelp {
                                    uri,
                                    line,
                                    character,
                                    signatures: response.signatures,
                                    active_signature: response.active_signature,
                                    active_parameter: response.active_parameter,
                                })
                                .await;
                        }
                    }
                    LspCommand::GotoDefinition { uri, line, character } => {
                        let def_fut = server
                            .definition(GotoDefinitionParams {
                                text_document_position_params: TextDocumentPositionParams {
                                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                                    position: Position { line, character },
                                },
                                work_done_progress_params: WorkDoneProgressParams::default(),
                                partial_result_params: PartialResultParams::default(),
                            })
                            .fuse();
                        futures::pin_mut!(def_fut);
                        let result = futures::select! {
                            r = def_fut => Some(r),
                            r = mainloop_fut => {
                                if let Err(err) = r {
                                    let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                                    let _ = std::fs::OpenOptions::new()
                                        .append(true)
                                        .open(&log_path)
                                        .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                                }
                                None
                            }
                        };
                        let Some(result) = result else { return; };
                        if let Ok(response) = result {
                            let locations = response.map(goto_definition_to_locations).unwrap_or_default();
                            let _ = output
                                .send(LspEvent::Definition { uri, line, character, locations })
                                .await;
                        }
                    }
                    LspCommand::References { uri, line, character } => {
                        let refs_fut = server
                            .references(ReferenceParams {
                                text_document_position: TextDocumentPositionParams {
                                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                                    position: Position { line, character },
                                },
                                work_done_progress_params: WorkDoneProgressParams::default(),
                                partial_result_params: PartialResultParams::default(),
                                // Include the declaration itself as one of
                                // the results — same as VS Code's "Find All
                                // References" list, which shows the
                                // declaration alongside every usage rather
                                // than only the usages.
                                context: ReferenceContext { include_declaration: true },
                            })
                            .fuse();
                        futures::pin_mut!(refs_fut);
                        let result = futures::select! {
                            r = refs_fut => Some(r),
                            r = mainloop_fut => {
                                if let Err(err) = r {
                                    let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                                    let _ = std::fs::OpenOptions::new()
                                        .append(true)
                                        .open(&log_path)
                                        .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                                }
                                None
                            }
                        };
                        let Some(result) = result else { return; };
                        if let Ok(response) = result {
                            let locations = response.unwrap_or_default();
                            let _ = output
                                .send(LspEvent::References { uri, line, character, locations })
                                .await;
                        }
                    }
                    LspCommand::Rename { uri, line, character, new_name } => {
                        let rename_fut = server
                            .rename(RenameParams {
                                text_document_position: TextDocumentPositionParams {
                                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                                    position: Position { line, character },
                                },
                                new_name,
                                work_done_progress_params: WorkDoneProgressParams::default(),
                            })
                            .fuse();
                        futures::pin_mut!(rename_fut);
                        let result = futures::select! {
                            r = rename_fut => Some(r),
                            r = mainloop_fut => {
                                if let Err(err) = r {
                                    let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                                    let _ = std::fs::OpenOptions::new()
                                        .append(true)
                                        .open(&log_path)
                                        .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                                }
                                None
                            }
                        };
                        let Some(result) = result else { return; };
                        if let Ok(response) = result {
                            let edits = response.map(workspace_edit_to_changes).unwrap_or_default();
                            let _ = output
                                .send(LspEvent::RenameResult { uri, line, character, edits })
                                .await;
                        }
                    }
                    LspCommand::WorkspaceSymbol { query } => {
                        let symbol_fut = server
                            .symbol(WorkspaceSymbolParams {
                                query: query.clone(),
                                partial_result_params: PartialResultParams::default(),
                                work_done_progress_params: WorkDoneProgressParams::default(),
                            })
                            .fuse();
                        futures::pin_mut!(symbol_fut);
                        let result = futures::select! {
                            r = symbol_fut => Some(r),
                            r = mainloop_fut => {
                                if let Err(err) = r {
                                    let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                                    let _ = std::fs::OpenOptions::new()
                                        .append(true)
                                        .open(&log_path)
                                        .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                                }
                                None
                            }
                        };
                        let Some(result) = result else { return; };
                        if let Ok(response) = result {
                            let symbols = response.map(workspace_symbol_response_to_entries).unwrap_or_default();
                            let _ = output.send(LspEvent::WorkspaceSymbols { query, symbols }).await;
                        }
                    }
                    LspCommand::InlayHint { uri, start_line, start_character, end_line, end_character } => {
                        let hint_fut = server
                            .inlay_hint(InlayHintParams {
                                work_done_progress_params: WorkDoneProgressParams::default(),
                                text_document: TextDocumentIdentifier { uri: uri.clone() },
                                range: Range {
                                    start: Position { line: start_line, character: start_character },
                                    end: Position { line: end_line, character: end_character },
                                },
                            })
                            .fuse();
                        futures::pin_mut!(hint_fut);
                        let result = futures::select! {
                            r = hint_fut => Some(r),
                            r = mainloop_fut => {
                                if let Err(err) = r {
                                    let line_str = format!("\n[lsp-mainloop] error: {err:?}\n");
                                    let _ = std::fs::OpenOptions::new()
                                        .append(true)
                                        .open(&log_path)
                                        .and_then(|mut f| { use std::io::Write; f.write_all(line_str.as_bytes()) });
                                }
                                None
                            }
                        };
                        let Some(result) = result else { return; };
                        if let Ok(Some(hints)) = result {
                            let hints = hints.into_iter().filter_map(inlay_hint_to_entry).collect();
                            let _ = output.send(LspEvent::InlayHints { uri, hints }).await;
                        }
                    }
                    LspCommand::Formatting { uri, tab_size, insert_spaces } => {
                        let edits = if can_format {
                            let result = request!(server.formatting(DocumentFormattingParams {
                                text_document: TextDocumentIdentifier { uri: uri.clone() },
                                options: FormattingOptions {
                                    tab_size,
                                    insert_spaces,
                                    trim_trailing_whitespace: Some(true),
                                    insert_final_newline: Some(true),
                                    trim_final_newlines: Some(true),
                                    ..FormattingOptions::default()
                                },
                                work_done_progress_params: WorkDoneProgressParams::default(),
                            }));
                            result.ok().map(Option::unwrap_or_default)
                        } else {
                            None
                        };
                        let _ = output.send(LspEvent::Formatted { uri, edits }).await;
                    }
                    LspCommand::SemanticTokens { uri } => {
                        let Some(legend) = semantic_legend.as_ref() else { continue };
                        let result = request!(server.semantic_tokens_full(SemanticTokensParams {
                            work_done_progress_params: WorkDoneProgressParams::default(),
                            partial_result_params: PartialResultParams::default(),
                            text_document: TextDocumentIdentifier { uri: uri.clone() },
                        }));
                        let data = match result {
                            Ok(Some(SemanticTokensResult::Tokens(tokens))) => tokens.data,
                            Ok(Some(SemanticTokensResult::Partial(partial))) => partial.data,
                            _ => continue,
                        };
                        let tokens = decode_semantic_tokens(&data, legend);
                        let _ = output.send(LspEvent::SemanticTokens { uri, tokens }).await;
                    }
                    LspCommand::CodeAction { uri, range, diagnostics } => {
                        let result = request!(server.code_action(CodeActionParams {
                            text_document: TextDocumentIdentifier { uri: uri.clone() },
                            range,
                            context: CodeActionContext { diagnostics, only: None, trigger_kind: None },
                            work_done_progress_params: WorkDoneProgressParams::default(),
                            partial_result_params: PartialResultParams::default(),
                        }));
                        let actions = result.ok().flatten().unwrap_or_default();
                        let event = LspEvent::CodeActions {
                            uri,
                            line: range.start.line,
                            character: range.start.character,
                            actions,
                        };
                        let _ = output.send(event).await;
                    }
                    LspCommand::RunCodeAction { action } => {
                        let (title, edit, command) = match action {
                            CodeActionOrCommand::Command(command) => (command.title.clone(), None, Some(command)),
                            CodeActionOrCommand::CodeAction(mut action) => {
                                if action.edit.is_none() && action.data.is_some()
                                    && let Ok(resolved) = request!(server.code_action_resolve(action.clone())) {
                                        action = resolved;
                                    }
                                (action.title, action.edit, action.command)
                            }
                        };
                        if let Some(edit) = edit {
                            let edits = workspace_edit_to_changes(edit);
                            let _ = output.send(LspEvent::ApplyEdit { label: title, edits }).await;
                        }
                        if let Some(command) = command {
                            // Any edits the command makes arrive through
                            // `workspace/applyEdit` while this waits.
                            let _ = request!(server.execute_command(ExecuteCommandParams {
                                command: command.command,
                                arguments: command.arguments.unwrap_or_default(),
                                work_done_progress_params: WorkDoneProgressParams::default(),
                            }));
                        }
                    }
                }
            }
        }
    }
}

fn document_diagnostic_params(uri: Url) -> DocumentDiagnosticParams {
    DocumentDiagnosticParams {
        text_document: TextDocumentIdentifier { uri },
        identifier: None,
        previous_result_id: None,
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    }
}

/// `None` if nothing changed since the last report.
fn reported_diagnostics(result: DocumentDiagnosticReportResult) -> Option<Vec<Diagnostic>> {
    match result {
        DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(report)) => {
            Some(report.full_document_diagnostic_report.items)
        }
        _ => None,
    }
}

/// Flattens any of `textDocument/definition`'s three legal response shapes
/// into a plain list — a single scalar `Location`, an array of them, or (for
/// servers advertising the newer `LocationLink` capability, which this
/// client's capabilities never actually request — see the `definition`
/// capability above — so this arm is defensive rather than expected in
/// practice) a list of links, each reduced to its target's selection range.
fn goto_definition_to_locations(response: GotoDefinitionResponse) -> Vec<Location> {
    match response {
        GotoDefinitionResponse::Scalar(loc) => vec![loc],
        GotoDefinitionResponse::Array(locs) => locs,
        GotoDefinitionResponse::Link(links) => links
            .into_iter()
            .map(|link: LocationLink| Location {
                uri: link.target_uri,
                range: link.target_selection_range,
            })
            .collect(),
    }
}

/// Flattens `workspace/symbol`'s two legal response shapes into a plain
/// list. A `WorkspaceSymbol` (the newer, "Nested" shape) resolving to a bare
/// `WorkspaceLocation` (uri only, no range — legal only when the client
/// advertises `resolveSupport`, which this one doesn't request) has nowhere
/// to jump to, so it's dropped rather than kept with a fabricated range.
fn workspace_symbol_response_to_entries(response: WorkspaceSymbolResponse) -> Vec<SymbolEntry> {
    match response {
        WorkspaceSymbolResponse::Flat(items) => items
            .into_iter()
            .map(|item| SymbolEntry {
                name: item.name,
                kind: item.kind,
                container_name: item.container_name,
                location: item.location,
            })
            .collect(),
        WorkspaceSymbolResponse::Nested(items) => items
            .into_iter()
            .filter_map(|item| match item.location {
                OneOf::Left(location) => Some(SymbolEntry {
                    name: item.name,
                    kind: item.kind,
                    container_name: item.container_name,
                    location,
                }),
                OneOf::Right(_) => None,
            })
            .collect(),
    }
}

/// Flattens `WorkspaceEdit.changes` (this client never advertises
/// `documentChanges` support, so a spec-conforming server always populates
/// this field rather than the alternative `document_changes` one) into a
/// plain list, dropping the `HashMap`'s unspecified iteration order in
/// favor of one the caller can treat deterministically if it ever needs to
/// (applying edits file-by-file doesn't actually care about the order, but
/// a flat `Vec` is still simpler for `devscribe`'s state layer to fold over
/// than re-deriving this same "handle `None`, iterate the map" dance
/// itself).
fn workspace_edit_to_changes(edit: async_lsp::lsp_types::WorkspaceEdit) -> Vec<(Url, Vec<TextEdit>)> {
    let mut changes: Vec<(Url, Vec<TextEdit>)> = edit.changes.map(|m| m.into_iter().collect()).unwrap_or_default();
    // `documentChanges` (which this client advertises, since code actions
    // commonly use it) carries the same text edits with a version per
    // file. File creates/renames/deletes are skipped: the editor only
    // changes text.
    let text_document_edits = match edit.document_changes {
        Some(DocumentChanges::Edits(edits)) => edits,
        Some(DocumentChanges::Operations(ops)) => ops
            .into_iter()
            .filter_map(|op| match op {
                DocumentChangeOperation::Edit(edit) => Some(edit),
                DocumentChangeOperation::Op(_) => None,
            })
            .collect(),
        None => Vec::new(),
    };
    for doc_edit in text_document_edits {
        let edits = doc_edit
            .edits
            .into_iter()
            .map(|edit| match edit {
                OneOf::Left(edit) => edit,
                OneOf::Right(annotated) => annotated.text_edit,
            })
            .collect();
        changes.push((doc_edit.text_document.uri, edits));
    }
    changes
}

/// Flattens any of `HoverContents`' three shapes into plain text for the
/// editor's tooltip — which doesn't render Markdown, so no distinction is
/// made between a `Markup`'s Markdown/plaintext `kind` and a
/// `MarkedString::LanguageString`'s embedded language tag; both just
/// contribute their raw text.
fn hover_to_text(hover: Hover) -> String {
    match hover.contents {
        HoverContents::Scalar(marked) => marked_string_to_text(marked),
        HoverContents::Array(list) => list
            .into_iter()
            .map(marked_string_to_text)
            .collect::<Vec<_>>()
            .join("\n\n"),
        HoverContents::Markup(markup) => markup.value,
    }
}

/// Flattens a raw `$/progress` notification to `LspEvent::Progress` —
/// `token` is stringified once here (`NumberOrString` isn't `Hash`-friendly
/// for a caller-side map key the way a plain `String` is) so `devscribe`'s
/// state layer can key its per-token progress map on it directly.
fn progress_params_to_event(params: ProgressParams) -> LspEvent {
    let token = match params.token {
        NumberOrString::Number(n) => n.to_string(),
        NumberOrString::String(s) => s,
    };
    let ProgressParamsValue::WorkDone(progress) = params.value;
    match progress {
        WorkDoneProgress::Begin(begin) => LspEvent::Progress {
            token,
            title: Some(begin.title),
            message: begin.message,
            percentage: begin.percentage,
            done: false,
        },
        WorkDoneProgress::Report(report) => LspEvent::Progress {
            token,
            title: None,
            message: report.message,
            percentage: report.percentage,
            done: false,
        },
        WorkDoneProgress::End(end) => LspEvent::Progress {
            token,
            title: None,
            message: end.message,
            percentage: None,
            done: true,
        },
    }
}

/// Flattens one `textDocument/inlayHint` result to an `InlayHintEntry`, or
/// drops it — a parameter-name hint (`InlayHintKind::PARAMETER`) is out of
/// this feature's scope (see `LspEvent::InlayHints`'s own doc comment), and
/// a hint whose label is empty after joining has nothing to draw anyway
/// (the spec already forbids an empty label, but a defensive server is
/// still cheaper to handle here than to trust).
fn inlay_hint_to_entry(hint: InlayHint) -> Option<InlayHintEntry> {
    if hint.kind == Some(InlayHintKind::PARAMETER) {
        return None;
    }
    let label = match hint.label {
        InlayHintLabel::String(s) => s,
        InlayHintLabel::LabelParts(parts) => parts.into_iter().map(|p| p.value).collect::<Vec<_>>().join(""),
    };
    if label.trim().is_empty() {
        return None;
    }
    let mut text = String::new();
    if hint.padding_left == Some(true) {
        text.push(' ');
    }
    text.push_str(&label);
    if hint.padding_right == Some(true) {
        text.push(' ');
    }
    Some(InlayHintEntry { line: hint.position.line, character: hint.position.character, text })
}

fn marked_string_to_text(marked: MarkedString) -> String {
    match marked {
        MarkedString::String(s) => s,
        MarkedString::LanguageString(ls) => ls.value,
    }
}

/// Flattens a `CompletionItem::documentation` (either a bare string or
/// `MarkupContent`) to plain text for the completion popup's doc-preview
/// panel — same "just take the raw value, don't render Markdown" choice
/// `hover_to_text` makes for the hover popup.
pub fn documentation_to_text(doc: Documentation) -> String {
    match doc {
        Documentation::String(s) => s,
        Documentation::MarkupContent(m) => m.value,
    }
}

/// The active parameter's label text within `SignatureInformation::label`,
/// for bolding it in the signature-help popup. `ParameterLabel::LabelOffsets`
/// indexes UTF-16 code units into the label (LSP's usual string-indexing
/// unit); `label` is ASCII-heavy source-code-like text in every server this
/// app talks to, so a UTF-16-unit count and a `char` count coincide in
/// practice, but this still walks UTF-16 units to stay correct if that ever
/// stops being true.
pub fn active_parameter_label(sig: &SignatureInformation, param_index: usize) -> Option<String> {
    let param = sig.parameters.as_ref()?.get(param_index)?;
    match &param.label {
        ParameterLabel::Simple(s) => Some(s.clone()),
        ParameterLabel::LabelOffsets([start, end]) => {
            let units: Vec<u16> = sig.label.encode_utf16().collect();
            let start = *start as usize;
            let end = *end as usize;
            if start <= end && end <= units.len() {
                String::from_utf16(&units[start..end]).ok()
            } else {
                None
            }
        }
    }
}

/// Builds a `java -jar` command that launches jdtls the same way VS Code /
/// Zed do — bypassing the Python wrapper script that is fragile to env issues.
///
/// `install_dir` is `~/.local/share/devscribe/servers/jdtls/` (the directory
/// produced by `TarGzDirectory` extraction). Returns `None` if `java` is not
/// on PATH or the launcher JAR cannot be found.
fn jdtls_command(install_dir: &std::path::Path, root: &std::path::Path) -> Option<async_process::Command> {
    // Equinox launcher JAR — filename contains a version number, so we glob.
    let launcher = std::fs::read_dir(install_dir.join("plugins"))
        .ok()?
        .filter_map(|e| e.ok())
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("org.eclipse.equinox.launcher_")
        })?
        .path();

    let config_dir = install_dir.join(jdtls_config_dir());

    let workspace = dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("devscribe")
        .join("jdtls-workspaces")
        .join(fnv_hex(&root.to_string_lossy()));
    let _ = std::fs::create_dir_all(&workspace);

    let mut cmd = async_process::Command::new("java");
    cmd.args([
        "-Declipse.application=org.eclipse.jdt.ls.core.id1",
        "-Dosgi.bundles.defaultStartLevel=4",
        "-Declipse.product=org.eclipse.jdt.ls.core.product",
        "-Dlog.level=ALL",
        "-Xmx1G",
        "--add-modules=ALL-SYSTEM",
        // Two-arg form required; the = form is not universally accepted.
        "--add-opens", "java.base/java.util=ALL-UNNAMED",
        "--add-opens", "java.base/java.lang=ALL-UNNAMED",
        "--add-opens", "java.base/sun.nio.fs=ALL-UNNAMED",
        "-jar",
    ])
    .arg(&launcher)
    .arg("-configuration")
    .arg(&config_dir)
    .arg("-data")
    .arg(&workspace);

    Some(cmd)
}

fn jdtls_config_dir() -> &'static str {
    if cfg!(target_os = "macos") {
        "config_mac"
    } else if cfg!(target_os = "windows") {
        "config_win"
    } else if cfg!(target_arch = "aarch64") {
        "config_linux_arm"
    } else {
        "config_linux"
    }
}

/// FNV-1a hash of `s` as a short hex string — used to derive stable,
/// filesystem-safe directory names from arbitrary paths.
fn fnv_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[cfg(test)]
#[path = "tests/lsp.rs"]
mod tests;
