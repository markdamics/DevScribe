use super::*;

#[test]
fn language_from_extension() {
    assert_eq!(Language::from_extension("rs"), Some(Language::Rust));
    assert_eq!(Language::from_extension("RS"), Some(Language::Rust));
    assert_eq!(Language::from_extension("json"), Some(Language::Json));
    assert_eq!(Language::from_extension("html"), Some(Language::Html));
    assert_eq!(Language::from_extension("css"), Some(Language::Css));
    assert_eq!(Language::from_extension("less"), Some(Language::Scss));
    assert_eq!(Language::from_extension("toml"), Some(Language::Toml));
    assert_eq!(Language::from_extension("java"), Some(Language::Java));
    assert_eq!(Language::from_extension("py"), Some(Language::Python));
    assert_eq!(Language::from_extension("js"), Some(Language::JavaScript));
    assert_eq!(Language::from_extension("jsx"), Some(Language::JavaScript));
    assert_eq!(Language::from_extension("ts"), Some(Language::TypeScript));
    assert_eq!(Language::from_extension("tsx"), Some(Language::Tsx));
    assert_eq!(Language::from_extension("cpp"), Some(Language::Cpp));
    assert_eq!(Language::from_extension("h"), Some(Language::Cpp));
    assert_eq!(Language::from_extension("yml"), Some(Language::Yaml));
    assert_eq!(Language::from_extension("yaml"), Some(Language::Yaml));
    assert_eq!(Language::from_extension("xml"), Some(Language::Xml));
    assert_eq!(Language::from_extension("svg"), Some(Language::Xml));
    assert_eq!(Language::from_extension("ini"), Some(Language::Ini));
    assert_eq!(Language::from_extension("cfg"), Some(Language::Ini));
    assert_eq!(Language::from_extension("properties"), Some(Language::Ini));
    assert_eq!(Language::from_extension("md"), Some(Language::Markdown));
    assert_eq!(Language::from_extension("markdown"), Some(Language::Markdown));
    assert_eq!(Language::from_extension("kt"), Some(Language::Kotlin));
    assert_eq!(Language::from_extension("kts"), Some(Language::Kotlin));
    assert_eq!(Language::from_extension("swift"), Some(Language::Swift));
    assert_eq!(Language::from_extension("sh"), Some(Language::Shell));
    assert_eq!(Language::from_extension("bash"), Some(Language::Shell));
    assert_eq!(Language::from_extension("zsh"), Some(Language::Shell));
}

#[test]
fn highlights_jsx_tags_and_attributes_in_javascript() {
    let source = "const a = <Card title=\"x\">hi</Card>;";
    let spans = Highlighter::new().highlight(Language::JavaScript, source);
    let kind_of = |text: &str| spans.iter().find(|s| &source[s.start..s.end] == text).map(|s| s.kind);
    assert_eq!(kind_of("title"), Some(HighlightKind::Attribute));
    let tsx = Highlighter::new().highlight(Language::Tsx, source);
    assert_eq!(kind_of("Card"), tsx.iter().find(|s| &source[s.start..s.end] == "Card").map(|s| s.kind));
}

#[test]
fn highlights_html_with_its_scripts_and_styles() {
    let source = "<p class=\"a\">x</p><style>b { color: red; }</style><script>const c = 1;</script><!-- d -->";
    let spans = Highlighter::new().highlight(Language::Html, source);
    let kind_of = |text: &str| spans.iter().find(|s| source[s.start..s.end].contains(text)).map(|s| s.kind);
    assert_eq!(kind_of("class"), Some(HighlightKind::Attribute));
    assert_eq!(kind_of("const"), Some(HighlightKind::Keyword));
    assert_eq!(kind_of("<!-- d"), Some(HighlightKind::Comment));
    assert_ne!(kind_of("color"), Some(HighlightKind::Default));
}

#[test]
fn highlights_css_and_scss() {
    for (language, source) in [
        (Language::Css, "/* c */ a { color: #fff; width: 10px; }"),
        (Language::Scss, "// c\n$x: 10px;\n.a { &:hover { width: $x; } }"),
    ] {
        let spans = Highlighter::new().highlight(language, source);
        let kinds: std::collections::HashSet<_> = spans.iter().map(|s| format!("{:?}", s.kind)).collect();
        assert!(kinds.contains("Comment") && kinds.contains("Number") && kinds.len() > 3, "{language:?}: {kinds:?}");
    }
}

#[test]
fn highlights_rust_keywords_and_types() {
    let mut highlighter = Highlighter::new();
    let source = "fn main() {\n    let x: u32 = 1;\n}\n";
    let spans = highlighter.highlight(Language::Rust, source);

    assert!(!spans.is_empty());
    // Spans are non-overlapping and in document order.
    for pair in spans.windows(2) {
        assert!(pair[0].end <= pair[1].start);
    }

    let fn_span = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "fn")
        .expect("`fn` should be highlighted");
    assert_eq!(fn_span.kind, HighlightKind::Keyword);

    let let_span = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "let")
        .expect("`let` should be highlighted");
    assert_eq!(let_span.kind, HighlightKind::Keyword);
}

#[test]
fn highlights_rust_comment() {
    let mut highlighter = Highlighter::new();
    let source = "// hello\nfn f() {}\n";
    let spans = highlighter.highlight(Language::Rust, source);

    let comment_span = spans
        .iter()
        .find(|s| source[s.start..s.end].starts_with("//"))
        .expect("comment should be highlighted");
    assert_eq!(comment_span.kind, HighlightKind::Comment);
}

#[test]
fn highlights_json_string_and_number() {
    let mut highlighter = Highlighter::new();
    let source = r#"{"a": 1, "b": "two"}"#;
    let spans = highlighter.highlight(Language::Json, source);

    assert!(spans
        .iter()
        .any(|s| s.kind == HighlightKind::String && source[s.start..s.end].contains("two")));
    assert!(spans
        .iter()
        .any(|s| s.kind == HighlightKind::Number && &source[s.start..s.end] == "1"));
}

#[test]
fn highlights_toml_keys_and_strings() {
    let mut highlighter = Highlighter::new();
    let source = "[package]\nname = \"devscribe\"\n";
    let spans = highlighter.highlight(Language::Toml, source);

    assert!(spans
        .iter()
        .any(|s| source[s.start..s.end].contains("devscribe")
            && s.kind == HighlightKind::String));
}

#[test]
fn highlights_yaml_strings_and_comments() {
    let mut highlighter = Highlighter::new();
    let source = "# a comment\nname: \"devscribe\"\nenabled: true\n";
    let spans = highlighter.highlight(Language::Yaml, source);

    assert!(spans
        .iter()
        .any(|s| source[s.start..s.end].starts_with('#') && s.kind == HighlightKind::Comment));
    assert!(spans
        .iter()
        .any(|s| source[s.start..s.end].contains("devscribe") && s.kind == HighlightKind::String));
}

#[test]
fn highlights_xml_tags_and_comments() {
    let mut highlighter = Highlighter::new();
    let source = "<!-- hi -->\n<note><to>Tove</to></note>\n";
    let spans = highlighter.highlight(Language::Xml, source);

    assert!(spans
        .iter()
        .any(|s| source[s.start..s.end].contains("hi") && s.kind == HighlightKind::Comment));
    assert!(spans
        .iter()
        .any(|s| &source[s.start..s.end] == "note" && s.kind == HighlightKind::Keyword));
}

#[test]
fn highlights_ini_sections_and_comments() {
    let mut highlighter = Highlighter::new();
    let source = "; a comment\n[section]\nkey = value\n";
    let spans = highlighter.highlight(Language::Ini, source);

    assert!(spans
        .iter()
        .any(|s| source[s.start..s.end].starts_with(';') && s.kind == HighlightKind::Comment));
    assert!(spans
        .iter()
        .any(|s| &source[s.start..s.end] == "section" && s.kind == HighlightKind::Type));
}

#[test]
fn highlights_markdown_heading_and_inline_code() {
    let mut highlighter = Highlighter::new();
    let source = "# Title\n\nSome `code` and **bold** text.\n";
    let spans = highlighter.highlight(Language::Markdown, source);

    assert!(spans
        .iter()
        .any(|s| source[s.start..s.end].contains("Title") && s.kind == HighlightKind::Keyword));
    // These two only appear if the block grammar's "markdown_inline"
    // injection actually resolved to the inline grammar's config.
    assert!(spans
        .iter()
        .any(|s| &source[s.start..s.end] == "code" && s.kind == HighlightKind::String));
    assert!(spans
        .iter()
        .any(|s| &source[s.start..s.end] == "bold" && s.kind == HighlightKind::Function));
}

#[test]
fn highlights_kotlin_keywords_types_and_strings() {
    let mut highlighter = Highlighter::new();
    let source = "// hi\nclass Foo(val name: String) {\n    fun greet() = \"hi $name\"\n}\n";
    let spans = highlighter.highlight(Language::Kotlin, source);

    assert!(!spans.is_empty());
    for pair in spans.windows(2) {
        assert!(pair[0].end <= pair[1].start);
    }

    let comment_span = spans
        .iter()
        .find(|s| source[s.start..s.end].starts_with("//"))
        .expect("comment should be highlighted");
    assert_eq!(comment_span.kind, HighlightKind::Comment);

    let class_kw = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "class")
        .expect("`class` should be highlighted");
    assert_eq!(class_kw.kind, HighlightKind::Keyword);

    let type_span = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "Foo")
        .expect("class name should be highlighted as a type");
    assert_eq!(type_span.kind, HighlightKind::Type);

    let string_type = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "String")
        .expect("parameter type should be highlighted as a type");
    assert_eq!(string_type.kind, HighlightKind::Type);

    let fn_span = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "greet")
        .expect("function name should be highlighted");
    assert_eq!(fn_span.kind, HighlightKind::Function);

    assert!(spans
        .iter()
        .any(|s| source[s.start..s.end].contains("hi") && s.kind == HighlightKind::String));
}

#[test]
fn highlights_swift_keywords_types_and_strings() {
    let mut highlighter = Highlighter::new();
    let source = "// hi\nclass Foo {\n    func greet(name: String) -> String {\n        return \"hi\"\n    }\n}\n";
    let spans = highlighter.highlight(Language::Swift, source);

    assert!(!spans.is_empty());
    for pair in spans.windows(2) {
        assert!(pair[0].end <= pair[1].start);
    }

    let comment_span = spans
        .iter()
        .find(|s| source[s.start..s.end].starts_with("//"))
        .expect("comment should be highlighted");
    assert_eq!(comment_span.kind, HighlightKind::Comment);

    let class_kw = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "class")
        .expect("`class` should be highlighted");
    assert_eq!(class_kw.kind, HighlightKind::Keyword);

    let type_span = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "String")
        .expect("`String` should be highlighted as a type");
    assert_eq!(type_span.kind, HighlightKind::Type);

    let fn_span = spans
        .iter()
        .find(|s| &source[s.start..s.end] == "greet")
        .expect("function name should be highlighted");
    assert_eq!(fn_span.kind, HighlightKind::Function);

    assert!(spans
        .iter()
        .any(|s| source[s.start..s.end].contains("hi") && s.kind == HighlightKind::String));
}

#[test]
fn highlights_shell_scripts() {
    let mut highlighter = Highlighter::new();
    let source = r#"#!/bin/sh
# setup
greet() {
    local name="$1"
    if [ -n "$name" ]; then
        echo -e "hi ${name} and $(whoami)" 2>&1
    fi
    return 0
}
cat <<EOF
body $HOME
EOF
printf $'tab' || exit 1
"#;
    let spans = highlighter.highlight(Language::Shell, source);

    for pair in spans.windows(2) {
        assert!(pair[0].end <= pair[1].start);
    }
    // The kind of the first `needle` at or after `context`.
    let kind_of = |context: &str, needle: &str| {
        let from = source.find(context).expect("context is in the source");
        let at = from + source[from..].find(needle).expect("needle is in the source");
        let span = spans.iter().find(|s| s.start <= at && at < s.end).expect("spans cover the source");
        assert!(at + needle.len() <= span.end, "{needle:?} is split across spans");
        span.kind
    };

    assert_eq!(kind_of("#!/bin/sh", "#!/bin/sh"), HighlightKind::Comment);
    assert_eq!(kind_of("# setup", "# setup"), HighlightKind::Comment);
    assert_eq!(kind_of("greet()", "greet"), HighlightKind::Function);
    assert_eq!(kind_of("local name", "local"), HighlightKind::Keyword);
    assert_eq!(kind_of("if [", "if"), HighlightKind::Keyword);
    assert_eq!(kind_of("return 0", "return"), HighlightKind::Keyword);
    assert_eq!(kind_of("|| exit", "exit"), HighlightKind::Keyword);
    assert_eq!(kind_of("echo -e", "echo"), HighlightKind::Function);
    assert_eq!(kind_of("echo -e", "-e"), HighlightKind::Constant);
    // Variables and commands stand out from the string around them.
    assert_eq!(kind_of("\"hi ", "\"hi "), HighlightKind::String);
    assert_eq!(kind_of("\"hi ", "${name}"), HighlightKind::Constant);
    assert_eq!(kind_of("\"hi ", "and"), HighlightKind::String);
    assert_eq!(kind_of("\"hi ", "whoami"), HighlightKind::Function);
    assert_eq!(kind_of("body $HOME", "body"), HighlightKind::String);
    assert_eq!(kind_of("body $HOME", "HOME"), HighlightKind::Constant);
    assert_eq!(kind_of("$'tab'", "$'tab'"), HighlightKind::String);
}

#[test]
fn overlay_spans_replace_what_they_cover_and_keep_the_rest() {
    let span = |start, end, kind| Span { start, end, kind };
    let base = vec![
        span(0, 2, HighlightKind::Keyword),
        span(2, 10, HighlightKind::Default),
        span(10, 12, HighlightKind::Punctuation),
    ];
    let overlay = vec![span(3, 5, HighlightKind::Macro), span(8, 11, HighlightKind::Type)];

    assert_eq!(
        overlay_spans(&base, &overlay),
        vec![
            span(0, 2, HighlightKind::Keyword),
            span(2, 3, HighlightKind::Default),
            span(3, 5, HighlightKind::Macro),
            span(5, 8, HighlightKind::Default),
            span(8, 11, HighlightKind::Type),
            span(11, 12, HighlightKind::Punctuation),
        ]
    );
    assert_eq!(overlay_spans(&base, &[]), base);
}

#[test]
fn language_from_path_uses_the_name_the_folder_and_the_first_line() {
    let of = |path: &str, line: &str| Language::from_path(std::path::Path::new(path), line);
    for (path, line, expected) in [
        ("a/Bar.qml", "", Some(Language::Qml)),
        ("hyprland.lua", "", Some(Language::Lua)),
        ("x/hyprlock.conf", "", Some(Language::Hyprlang)),
        ("hypr/colors.conf", "", Some(Language::Hyprlang)),
        ("kitty/kitty.conf", "", Some(Language::Ini)),
        ("a.service", "", Some(Language::Ini)),
        ("a.desktop", "", Some(Language::Ini)),
        (".qmlls.ini", "", Some(Language::Ini)),
        ("CMakeLists.txt", "", Some(Language::CMake)),
        ("notes.txt", "#!/bin/sh", None),
        ("PKGBUILD", "", Some(Language::Shell)),
        (".zshrc", "", Some(Language::Shell)),
        ("bin/run", "#!/usr/bin/env -S bash -e\n", Some(Language::Shell)),
        ("bin/run", "#!/usr/bin/python3.13\n", Some(Language::Python)),
        ("bin/run", "#!", None),
        ("LICENSE", "MIT", None),
    ] {
        assert_eq!(of(path, line), expected, "{path} {line}");
    }
}

/// Every `text` is colored as `kind` in `source`.
fn assert_kinds(language: Language, source: &str, expected: &[(&str, HighlightKind)]) {
    let spans = Highlighter::new().highlight(language, source);
    assert_eq!(spans.last().map(|span| span.end), Some(source.len()));
    for (text, kind) in expected {
        let at = source.find(text).unwrap();
        let span = spans.iter().find(|span| span.start <= at && at < span.end).unwrap();
        assert_eq!(span.kind, *kind, "{text} in {language:?}");
    }
}

#[test]
fn highlights_desktop_languages() {
    use HighlightKind::*;
    assert_kinds(
        Language::Qml,
        "import QtQuick\n// note\nItem {\n    id: root\n    property int size: 12\n    signal picked(string name)\n    Text { text: \"hi\" }\n    function go(a) {\n        if (a) return null;\n    }\n}\n",
        &[
            ("import", Keyword),
            ("// note", Comment),
            ("Item", Type),
            ("id:", Attribute),
            ("property", Keyword),
            ("size", Attribute),
            ("12", Number),
            ("signal", Keyword),
            ("picked", Function),
            ("\"hi\"", String),
            ("function", Keyword),
            ("go(", Function),
            ("if", Keyword),
            ("return", Keyword),
        ],
    );
    assert_kinds(
        Language::Lua,
        "-- note\nlocal gap = 5\nfunction M.go(x)\n  if x then hl.bind(\"SUPER\") end\n  for i = 1, 2 do end\n  return true\nend\n",
        &[
            ("-- note", Comment),
            ("local", Keyword),
            ("5", Number),
            ("function", Keyword),
            ("go", Function),
            ("if", Keyword),
            ("bind", Function),
            ("\"SUPER\"", String),
            ("for", Keyword),
            ("true", Constant),
        ],
    );
    assert_kinds(
        Language::CMake,
        "# note\nif(WIN32)\n  add_library(foo \"a.cpp\" ${SRC})\nendif()\n",
        &[("# note", Comment), ("if", Keyword), ("add_library", Function), ("\"a.cpp\"", String), ("SRC", Constant), ("endif", Keyword)],
    );
    assert_kinds(Language::Hyprlang, "# note\ngeneral {\n  a = 1\n}\n", &[("# note", Comment), ("general", Type), ("1", Number)]);
    assert_kinds(
        Language::Ini,
        "[Unit]\n# note\nDescription=A thing\n\n[Service]\nExecStart=/usr/bin/x --a=b\nExecStart=\nName[de]=Ding\n",
        &[("# note", Comment)],
    );
}
