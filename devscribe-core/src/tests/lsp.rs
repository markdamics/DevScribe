use super::*;
use async_lsp::lsp_types::InlayHintLabelPart;

#[test]
fn language_from_extension() {
    assert_eq!(LspLanguage::from_extension("rs"), Some(LspLanguage::Rust));
    assert_eq!(LspLanguage::from_extension("RS"), Some(LspLanguage::Rust));
    assert_eq!(LspLanguage::from_extension("json"), Some(LspLanguage::Json));
    assert_eq!(LspLanguage::from_extension("less"), Some(LspLanguage::Css));
    assert_eq!(LspLanguage::from_extension("txt"), None);
    assert_eq!(LspLanguage::from_extension("qml"), Some(LspLanguage::Qml));
    assert_eq!(LspLanguage::from_extension("zsh"), None, "its server can't read zsh");
    assert_eq!(LspLanguage::from_path(std::path::Path::new("/home/a/.bashrc")), Some(LspLanguage::Shell));
    assert_eq!(LspLanguage::from_path(std::path::Path::new("/home/a/.zshrc")), None);
    assert_eq!(LspLanguage::from_extension("kt"), Some(LspLanguage::Kotlin));
    assert_eq!(LspLanguage::from_extension("kts"), Some(LspLanguage::Kotlin));
    assert_eq!(LspLanguage::from_extension("swift"), Some(LspLanguage::Swift));
}

#[test]
fn react_files_are_opened_with_their_react_language_id() {
    let id = |name: &str, server| document_language_id(&Url::parse(&format!("file:///p.x/{name}")).unwrap(), server);
    assert_eq!(id("App.tsx", LspLanguage::TypeScript), "typescriptreact");
    assert_eq!(id("App.jsx", LspLanguage::TypeScript), "javascriptreact");
    assert_eq!(id("a.ts", LspLanguage::TypeScript), "typescript");
    assert_eq!(id("a.mjs", LspLanguage::TypeScript), "javascript");
    assert_eq!(id("a.scss", LspLanguage::Tailwind), "scss");
    assert_eq!(id("tsconfig.app.json", LspLanguage::Json), "jsonc");
    assert_eq!(id("package.json", LspLanguage::Json), "json");
    assert_eq!(id("main.rs", LspLanguage::Rust), "rust");
    assert_eq!(LspLanguage::from_extension("jsx"), Some(LspLanguage::JavaScript));
}

#[test]
fn a_server_gets_the_settings_it_asks_for() {
    let settings = serde_json::json!({ "css": { "lint": { "x": 1 } } });
    assert_eq!(settings_section(&settings, "css.lint"), serde_json::json!({ "x": 1 }));
    assert_eq!(settings_section(&settings, ""), settings);
    assert_eq!(settings_section(&settings, "html"), serde_json::Value::Null);
}

#[test]
fn completions_are_narrowed_down_to_what_is_typed() {
    let item = |label: &str, start: Option<u32>| CompletionItem {
        label: label.into(),
        text_edit: start.map(|start| {
            CompletionTextEdit::Edit(TextEdit {
                range: Range { start: Position { line: 0, character: start }, end: Position { line: 0, character: 9 } },
                new_text: label.into(),
            })
        }),
        ..CompletionItem::default()
    };
    let labels = |items: Vec<CompletionItem>, prefix: &str| -> Vec<String> {
        fitting_completions(items, prefix).into_iter().map(|i| i.label).collect()
    };
    let mut css: Vec<CompletionItem> = (0..900).map(|i| item(&format!("a{i}"), Some(2))).collect();
    css.extend([item("grid-display", Some(2)), item("display", Some(2)), item("drop-its", None)]);
    assert_eq!(labels(css, "  Dis"), ["display", "grid-display", "drop-its"]);
    // Emmet replaces more than the last word.
    assert_eq!(labels(vec![item("ul>li*2", Some(0))], "ul>li*2"), ["ul>li*2"]);
    assert_eq!(labels((0..900).map(|i| item(&format!("a{i}"), None)).collect(), "").len(), 50);
}

fn sample_hint(label: InlayHintLabel, kind: Option<InlayHintKind>) -> InlayHint {
    InlayHint {
        position: Position { line: 4, character: 9 },
        label,
        kind,
        text_edits: None,
        tooltip: None,
        padding_left: None,
        padding_right: None,
        data: None,
    }
}

#[test]
fn inlay_hint_to_entry_keeps_a_type_hint() {
    let hint = sample_hint(InlayHintLabel::String(": String".into()), Some(InlayHintKind::TYPE));
    let entry = inlay_hint_to_entry(hint).expect("a type hint must survive");
    assert_eq!(entry.line, 4);
    assert_eq!(entry.character, 9);
    assert_eq!(entry.text, ": String");
}

#[test]
fn inlay_hint_to_entry_drops_a_parameter_hint() {
    // Roadmap item 13 asks for inferred *types*, not parameter names — a
    // separate, out-of-scope feature this must not also surface.
    let hint = sample_hint(InlayHintLabel::String("name:".into()), Some(InlayHintKind::PARAMETER));
    assert!(inlay_hint_to_entry(hint).is_none());
}

#[test]
fn inlay_hint_to_entry_keeps_a_hint_with_no_kind_at_all() {
    // The spec allows an absent `kind`; a server that omits it must not be
    // silently treated as a parameter hint and dropped.
    let hint = sample_hint(InlayHintLabel::String(": i32".into()), None);
    assert!(inlay_hint_to_entry(hint).is_some());
}

#[test]
fn inlay_hint_to_entry_joins_label_parts_and_applies_padding() {
    let mut hint = sample_hint(
        InlayHintLabel::LabelParts(vec![
            InlayHintLabelPart { value: ":".into(), tooltip: None, location: None, command: None },
            InlayHintLabelPart { value: " String".into(), tooltip: None, location: None, command: None },
        ]),
        Some(InlayHintKind::TYPE),
    );
    hint.padding_left = Some(true);
    let entry = inlay_hint_to_entry(hint).unwrap();
    assert_eq!(entry.text, " : String");
}

#[test]
fn inlay_hint_to_entry_drops_an_empty_label() {
    let hint = sample_hint(InlayHintLabel::String("   ".into()), Some(InlayHintKind::TYPE));
    assert!(inlay_hint_to_entry(hint).is_none());
}

#[test]
fn initialization_options_only_set_for_rust() {
    assert_eq!(initialization_options(LspLanguage::Python, true), None);
    assert_eq!(initialization_options(LspLanguage::Cpp, false), None);
    assert!(initialization_options(LspLanguage::Rust, false).is_some());
    assert!(initialization_options(LspLanguage::Rust, true).is_some());
}

#[test]
fn rust_analyzer_default_options_are_lighter_but_keep_features() {
    let opts = rust_analyzer_options(false, 16);
    assert_eq!(opts["numThreads"], 4);
    assert_eq!(opts["cachePriming"]["numThreads"], 2);
    assert_eq!(opts["check"]["extraArgs"], serde_json::json!(["--jobs", "8"]));
    assert!(opts["cachePriming"].get("enable").is_none(), "startup indexing stays on");
    assert!(opts.get("procMacro").is_none(), "derive completions stay on");
    assert!(opts.get("lru").is_none());
    assert!(opts.get("checkOnSave").is_none(), "on-save diagnostics stay on");
}

#[test]
fn rust_analyzer_low_memory_options_trade_features_for_ram() {
    let opts = rust_analyzer_options(true, 16);
    assert_eq!(opts["numThreads"], 2);
    assert_eq!(opts["cachePriming"]["enable"], false);
    assert_eq!(opts["procMacro"]["enable"], false);
    assert_eq!(opts["lru"]["capacity"], 64);
    assert_eq!(opts["check"]["extraArgs"], serde_json::json!(["--jobs", "2"]));
    assert!(opts.get("checkOnSave").is_none(), "on-save diagnostics stay on");
}

#[test]
fn rust_analyzer_options_never_ask_for_zero_threads() {
    for low_memory in [false, true] {
        let opts = rust_analyzer_options(low_memory, 1);
        assert_eq!(opts["numThreads"], 1);
        assert_eq!(opts["check"]["extraArgs"], serde_json::json!(["--jobs", "1"]));
    }
}

#[test]
fn workspace_edits_in_document_changes_are_flattened_too() {
    use async_lsp::lsp_types::{
        AnnotatedTextEdit, CreateFile, DocumentChangeOperation, DocumentChanges, OptionalVersionedTextDocumentIdentifier,
        ResourceOp, TextDocumentEdit, WorkspaceEdit,
    };
    let a = Url::parse("file:///p/a.rs").unwrap();
    let b = Url::parse("file:///p/b.rs").unwrap();
    let edit = |text: &str| TextEdit { range: Range::default(), new_text: text.into() };
    let workspace_edit = WorkspaceEdit {
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            DocumentChangeOperation::Op(ResourceOp::Create(CreateFile { uri: b.clone(), options: None, annotation_id: None })),
            DocumentChangeOperation::Edit(TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier { uri: a.clone(), version: Some(3) },
                edits: vec![
                    OneOf::Left(edit("one")),
                    OneOf::Right(AnnotatedTextEdit { text_edit: edit("two"), annotation_id: "x".into() }),
                ],
            }),
        ])),
        change_annotations: None,
    };

    let changes = workspace_edit_to_changes(workspace_edit);

    assert_eq!(changes.len(), 1, "file creation is skipped");
    assert_eq!(changes[0].0, a);
    assert_eq!(changes[0].1.iter().map(|e| e.new_text.as_str()).collect::<Vec<_>>(), vec!["one", "two"]);
}

#[test]
fn semantic_tokens_decode_from_relative_positions() {
    use async_lsp::lsp_types::{SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
    let legend = SemanticTokensLegend {
        token_types: vec![SemanticTokenType::FUNCTION, SemanticTokenType::VARIABLE, SemanticTokenType::OPERATOR, SemanticTokenType::new("trait")],
        token_modifiers: vec![SemanticTokenModifier::DECLARATION, SemanticTokenModifier::new("mutable")],
    };
    let token = |delta_line, delta_start, length, token_type, token_modifiers_bitset| SemanticToken {
        delta_line,
        delta_start,
        length,
        token_type,
        token_modifiers_bitset,
    };
    let data = [
        token(0, 3, 4, 0, 0b01), // line 0, col 3: function
        token(0, 6, 1, 2, 0),    // line 0, col 9: operator — dropped
        token(2, 8, 1, 1, 0b10), // line 2, col 8: mutable variable
        token(0, 4, 5, 3, 0),    // line 2, col 12: trait
        token(0, 9, 1, 7, 0),    // unknown type index — skipped
    ];

    let tokens = decode_semantic_tokens(&data, &legend);

    let entry = |line, start, length, kind, mutable| SemanticTokenEntry { line, start, length, kind, mutable };
    assert_eq!(
        tokens,
        vec![
            entry(0, 3, 4, Some(HighlightKind::Function), false),
            entry(2, 8, 1, Some(HighlightKind::Default), true),
            entry(2, 12, 5, Some(HighlightKind::Type), false),
        ]
    );
}

#[test]
fn semantic_token_kinds() {
    assert_eq!(semantic_token_kind("macro", &[]), Some(HighlightKind::Macro));
    assert_eq!(semantic_token_kind("trait", &[]), Some(HighlightKind::Type));
    assert_eq!(semantic_token_kind("variable", &["constant"]), Some(HighlightKind::Constant));
    assert_eq!(semantic_token_kind("property", &["static", "readonly"]), Some(HighlightKind::Constant));
    assert_eq!(semantic_token_kind("variable", &["readonly"]), Some(HighlightKind::Default));
    assert_eq!(semantic_token_kind("operator", &[]), None);
    assert_eq!(semantic_token_kind("unresolvedReference", &[]), None);
}

#[test]
fn exit_notice_reports_exited_when_dropped_armed() {
    let (tx, mut rx) = mpsc::channel(1);
    drop(ExitNotice { output: tx, log_path: PathBuf::from("/tmp/rust.stderr.log"), armed: true });
    match rx.try_recv() {
        Ok(LspEvent::Exited(reason)) => assert!(reason.contains("/tmp/rust.stderr.log"), "{reason}"),
        other => panic!("expected Exited, got {other:?}"),
    }
}

#[test]
fn exit_notice_stays_silent_once_disarmed() {
    let (tx, mut rx) = mpsc::channel(1);
    let mut notice = ExitNotice { output: tx, log_path: PathBuf::from("/tmp/x.log"), armed: true };
    notice.disarm();
    drop(notice);
    // Channel closed with nothing in it.
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Closed)));
}

#[test]
fn exit_notice_does_not_panic_when_the_app_is_gone() {
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    drop(ExitNotice { output: tx, log_path: PathBuf::from("/tmp/x.log"), armed: true });
}

/// Talks to the real web servers. Needs a `node_modules/.bin` with them and
/// a sample project using ESLint and Tailwind:
/// `WEB_SERVERS=… WEB_PROJECT=… cargo test -p devscribe-core -- --ignored --nocapture real_web_servers`
#[test]
#[ignore = "needs the web servers and a sample project"]
fn real_web_servers_answer() {
    let bin = PathBuf::from(std::env::var("WEB_SERVERS").unwrap());
    let root = PathBuf::from(std::env::var("WEB_PROJECT").unwrap());
    // (server, file, its text, line, column to complete at, a label expected)
    let cases = [
        (LspLanguage::Html, "t.html", "<p>\n<di\n</p>", 1, 3, "div"),
        (LspLanguage::Css, "t.css", "a {\n  dis\n}", 1, 5, "display"),
        (LspLanguage::Json, "tsconfig.json", "{\n  \"comp\"\n}", 1, 7, "compilerOptions"),
        (LspLanguage::Emmet, "t.html", "ul>li*2", 0, 7, "ul>li*2"),
        (LspLanguage::Emmet, "t.css", "a {\n  m10\n}", 1, 5, "margin: 10px;"),
        (LspLanguage::Tailwind, "t.html", "<p class=\"fle\"></p>", 0, 13, "flex"),
        (LspLanguage::Eslint, "t.js", "export var a = 1;\n", 0, 0, ""),
    ];
    let checks = cases.map(|(server, file, text, line, col, label)| {
        check_server(bin.join(server.command()), root.clone(), Vec::new(), (server, file, text, line, col, label))
    });
    for check in checks {
        check.join().unwrap();
    }
}

/// Talks to the real QML, Lua and shell servers, about copies of a Quickshell
/// config, a DMS plugin or a Hyprland config in `DESKTOP_PROJECT`:
/// `QMLLS=… LUALS=… BASHLS=… DESKTOP_PROJECT=… cargo test -p devscribe-core -- --ignored --nocapture real_desktop_servers`
#[test]
#[ignore = "needs the servers and a sample project"]
fn real_desktop_servers_answer() {
    let root = PathBuf::from(std::env::var("DESKTOP_PROJECT").unwrap());
    let project = crate::desktop_project::DesktopProject::detect(&root);
    let (qml, lua) = (project.qml_folders(), project.lua_folders());
    println!("{project:?}\nQML: {qml:?}\nLua: {lua:?}");
    let cases = [
        ("QMLLS", qml.clone(), (LspLanguage::Qml, "plugin/T.qml", "import QtQuick\nimport Quickshell\nPanelWindow {\n    exclu\n}\n", 3, 9, "exclusiveZone")),
        ("QMLLS", qml, (LspLanguage::Qml, "plugin/T.qml", "import QtQuick\nimport qs.Common\nItem {\n    property color c: Theme.surfaceT\n}\n", 3, 36, "surfaceText")),
        ("LUALS", lua, (LspLanguage::Lua, "hypr/t.lua", "hl.bin\n", 0, 6, "bind")),
        ("BASHLS", Vec::new(), (LspLanguage::Shell, "hypr/t.sh", "#!/bin/bash\nmy_function() { :; }\nmy_f\n", 2, 4, "my_function")),
    ];
    let checks = cases.map(|(bin, folders, case)| check_server(std::env::var(bin).unwrap().into(), root.clone(), folders, case));
    for check in checks {
        check.join().unwrap();
    }
}

/// A server, a file and its text, the line and column to complete at, and a
/// label expected there.
type ServerCase = (LspLanguage, &'static str, &'static str, usize, usize, &'static str);

fn check_server(bin: PathBuf, root: PathBuf, folders: Vec<PathBuf>, (server, file, text, line, col, label): ServerCase) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            futures::executor::block_on(async move {
                let (tx, mut rx) = mpsc::channel(32);
                let uri = Url::from_file_path(root.join(file)).unwrap();
                let worker = run(root, server, bin, initialization_options(server, false), folders, tx).fuse();
                futures::pin_mut!(worker);
                let mut commands = None;
                let ask = |commands: &mut Option<mpsc::Sender<LspCommand>>| {
                    let command = if server == LspLanguage::Eslint {
                        LspCommand::PullDiagnostics { uri: uri.clone() }
                    } else {
                        let line_prefix = text.lines().nth(line).unwrap()[..col].to_string();
                        LspCommand::Completion { uri: uri.clone(), line: line as u32, character: col as u32, line_prefix }
                    };
                    commands.as_mut().unwrap().try_send(command).unwrap();
                    std::time::Instant::now()
                };
                let (mut asked, mut tries) = (std::time::Instant::now(), 0);
                loop {
                    let event = futures::select! { event = rx.next() => event, () = worker => panic!("{server:?} ended") };
                    match event.unwrap() {
                        LspEvent::Ready(sender) => {
                            commands = Some(sender);
                            commands.as_mut().unwrap().try_send(LspCommand::DidOpen { uri: uri.clone(), text: text.into() }).unwrap();
                            asked = ask(&mut commands);
                        }
                        LspEvent::Completions { items, .. } => {
                            println!("{server:?} {file}: {} items in {:?}", items.len(), asked.elapsed());
                            if items.iter().any(|item| item.label == label || item.label.starts_with(&format!("{label}("))) {
                                assert!(items.len() <= 50);
                                return;
                            }
                            // Tailwind answers with nothing until it has read the project.
                            tries += 1;
                            assert!(tries < 40, "{server:?}: no {label} in {:?}", items.iter().map(|i| &i.label).take(5).collect::<Vec<_>>());
                            std::thread::sleep(std::time::Duration::from_millis(200));
                            asked = ask(&mut commands);
                        }
                        LspEvent::Diagnostics { diagnostics, .. } if server == LspLanguage::Eslint => {
                            assert!(diagnostics.iter().any(|d| d.message.contains("var")), "{diagnostics:?}");
                            let range = diagnostics[0].range;
                            commands.as_mut().unwrap().try_send(LspCommand::CodeAction { uri: uri.clone(), range, diagnostics }).unwrap();
                        }
                        LspEvent::CodeActions { actions, .. } => {
                            println!("ESLint: {} actions", actions.len());
                            assert!(!actions.is_empty());
                            return commands.as_mut().unwrap().try_send(LspCommand::RunCodeAction { action: actions[0].clone() }).unwrap();
                        }
                        LspEvent::Unavailable(why) | LspEvent::Exited(why) => panic!("{server:?}: {why}"),
                        _ => {}
                    }
                }
            })
        })
}
