use super::*;
use async_lsp::lsp_types::InlayHintLabelPart;

#[test]
fn language_from_extension() {
    assert_eq!(LspLanguage::from_extension("rs"), Some(LspLanguage::Rust));
    assert_eq!(LspLanguage::from_extension("RS"), Some(LspLanguage::Rust));
    assert_eq!(LspLanguage::from_extension("json"), None);
    assert_eq!(LspLanguage::from_extension("kt"), Some(LspLanguage::Kotlin));
    assert_eq!(LspLanguage::from_extension("kts"), Some(LspLanguage::Kotlin));
    assert_eq!(LspLanguage::from_extension("swift"), Some(LspLanguage::Swift));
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
