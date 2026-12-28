use super::*;

fn kinds(source: &str) -> Vec<(&str, HighlightKind)> {
    highlight(source).into_iter().map(|span| (&source[span.start..span.end], span.kind)).collect()
}

#[test]
fn colors_sections_keys_and_values() {
    use HighlightKind::*;
    let source = "$snow = rgba(eceff4ff)\nlabel {\n  size = -12.5 # big\n  text = \"a b\"\n  shown = true\n}\n";
    let kinds = kinds(source);
    for expected in [
        ("$snow ", Constant),
        ("rgba(eceff4ff)", Number),
        ("label ", Type),
        ("size ", Attribute),
        ("-12.5", Number),
        ("# big\n", Comment),
        ("\"a b\"", String),
        ("true", Constant),
    ] {
        assert!(kinds.contains(&expected), "{expected:?} in {kinds:?}");
    }
}

#[test]
fn covers_every_byte_of_any_text() {
    for source in ["", "a", "=", "x = 静 \"é", "}\r\n{", "a = $", "a = rgba(", "a ## b # c", "é = -\n\n", "$"] {
        let mut at = 0;
        for span in highlight(source) {
            assert_eq!(span.start, at, "{source:?}");
            assert!(source.is_char_boundary(span.end), "{source:?}");
            at = span.end;
        }
        assert_eq!(at, source.len(), "{source:?}");
    }
}

#[test]
fn a_doubled_hash_is_not_a_comment() {
    assert!(!kinds("text = a ## b").iter().any(|(_, kind)| *kind == HighlightKind::Comment));
}
