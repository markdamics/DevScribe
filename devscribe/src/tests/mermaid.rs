use super::*;
use devscribe_core::theme::{palette, Accent, Palette, ThemeMode};

fn dark() -> Palette {
    palette(ThemeMode::Dark, Accent::ALL[0])
}

#[test]
fn recognizes_mermaid_fences() {
    assert!(is_mermaid_fence(Some("mermaid")));
    assert!(is_mermaid_fence(Some("Mermaid title=x")));
    assert!(!is_mermaid_fence(Some("rust")));
    assert!(!is_mermaid_fence(Some("mermaidx")));
    assert!(!is_mermaid_fence(None));

    assert!(has_mermaid_fence("# T\n\n```mermaid\nflowchart LR\n```\n"));
    assert!(has_mermaid_fence("  ~~~ mermaid\n"));
    assert!(!has_mermaid_fence("```rust\nlet mermaid = 1;\n```\n"));
    assert!(!has_mermaid_fence("``mermaid``"));
}

#[test]
fn renders_common_diagram_types() {
    for code in [
        "flowchart LR\n  A[Start] --> B{Ok?}\n  B -->|Yes| C[Done]",
        "sequenceDiagram\n  Alice->>Bob: Hi\n  Bob-->>Alice: Hello",
        "classDiagram\n  Animal <|-- Duck",
        "stateDiagram-v2\n  [*] --> Still\n  Still --> [*]",
        "erDiagram\n  CUSTOMER ||--o{ ORDER : places",
        "pie title Pets\n  \"Dogs\" : 386\n  \"Cats\" : 85",
    ] {
        let diagram = render(code, Theme::modern()).unwrap_or_else(|e| panic!("{code}: {e}"));
        assert!(diagram.svg.contains("<svg"), "{code}");
        assert!(diagram.width > 0.0 && diagram.height > 0.0, "{code}");
    }
}

#[test]
fn bad_input_is_an_error_not_a_panic() {
    assert!(render("flowchart TD\n  A -->", Theme::modern()).is_err());
    assert!(render("not a diagram", Theme::modern()).is_err());
    assert!(render("", Theme::modern()).is_err());
}

#[test]
fn scaling_sets_an_explicit_root_size() {
    // Flowcharts declare a pixel size; pie charts only `width="100%"`.
    for code in ["flowchart LR\n  A --> B", "pie\n  \"A\" : 1\n  \"B\" : 2"] {
        let diagram = render(code, Theme::modern()).unwrap();
        let doubled = scaled(&diagram, 2.0);
        let tag = &doubled[root_tag(&doubled).unwrap()];
        let num = |name| attr(tag, name).unwrap().parse::<f32>().unwrap();
        assert_eq!((num("width"), num("height")), (diagram.width * 2.0, diagram.height * 2.0), "{code}");
        assert_eq!(tag.matches(" width=").count(), 1, "{code}");
        assert_eq!(attr(tag, "viewBox"), attr(&diagram.svg[root_tag(&diagram.svg).unwrap()], "viewBox"), "{code}");
    }
}

#[test]
fn theme_follows_the_palette() {
    let p = dark();
    let bg = p.bg_canvas;
    let t = theme(p, bg);
    assert_eq!(t.background, hex(bg, bg));
    assert_eq!(t.text_color, hex(p.text_body, bg));
    let svg = render("flowchart LR\n  A --> B", t).unwrap().svg;
    assert!(svg.contains(&hex(bg, bg)), "diagram background comes from the palette");
}

#[test]
fn preview_caches_and_reports_errors() {
    let p = dark();
    let first = preview("flowchart LR\n  X --> Y", p, p.bg_canvas, 1.0);
    let again = preview("flowchart LR\n  X --> Y", p, p.bg_canvas, 1.0);
    match (first, again) {
        (Preview::Diagram { handle: a, .. }, Preview::Diagram { handle: b, .. }) => assert_eq!(a.id(), b.id()),
        other => panic!("expected two diagrams, got {other:?}"),
    }
    assert!(matches!(preview("flowchart LR\n  X -->", p, p.bg_canvas, 1.0), Preview::Error(_)));
}

#[test]
fn export_embeds_an_image_or_nothing() {
    let img = export_img("flowchart LR\n  A --> B").unwrap();
    assert!(img.contains("src=\"data:image/svg+xml;base64,"));
    assert!(export_img("flowchart LR\n  A -->").is_none());
}

