use super::*;

fn rules(text: &str, path: &str) -> EditorConfig {
    let mut raw = Raw::default();
    raw.apply(text, Path::new(path));
    raw.resolve()
}

#[test]
fn sections_match_like_the_spec() {
    let size = |glob: &str, path: &str| rules(&format!("[{glob}]\nindent_size = 3"), path).indent_size.is_some();
    assert!(size("*", "a/b/c.rs"));
    assert!(size("*.{js,ts}", "src/x.ts") && !size("*.{js,ts}", "src/x.rs"));
    assert!(size("Makefile", "sub/Makefile"));
    assert!(size("lib/**.js", "lib/a/b.js") && !size("lib/*.js", "lib/a/b.js"));
    assert!(size("/a.txt", "a.txt") && !size("/a.txt", "b/a.txt"));
    assert!(size("v{1..3}.txt", "v2.txt") && !size("v{1..3}.txt", "v4.txt"));
    assert!(size("a/**/b.c", "a/b.c") && size("a/**/b.c", "a/x/y/b.c"));
    assert!(size("{single}.b", "{single}.b") && size("{a,b{c,d}}.x", "bd.x"));
    assert!(size("[!a].c", "b.c") && !size("[!a].c", "a.c"));
}

#[test]
fn later_sections_win_and_unset_clears() {
    let text = "; comment\n[*]\nindent_style = TAB\ntab_width = 8\nend_of_line = crlf\n\n[*.md]\nindent_style = space\nindent_size = 2\nend_of_line = unset\ntrim_trailing_whitespace = false\n";
    let rust = rules(text, "x.rs");
    assert_eq!((rust.indent_style, rust.indent_size, rust.end_of_line), (Some(IndentStyle::Tab), Some(8), Some(Eol::CrLf)));
    let md = rules(text, "x.md");
    assert_eq!((md.indent_style, md.indent_size, md.end_of_line), (Some(IndentStyle::Space), Some(2), None));
    assert_eq!(md.trim_trailing_whitespace, Some(false));
    assert_eq!(rules("[*]\nindent_size = tab\ntab_width = 4", "x").indent_size, Some(4));
}

#[test]
fn files_up_to_the_root_one_apply_and_the_closest_wins() {
    let dir = std::env::temp_dir().join(format!("devscribe-editorconfig-{}", std::process::id()));
    let inner = dir.join("project/src");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(dir.join(".editorconfig"), "[*]\ncharset = latin1\n").unwrap();
    std::fs::write(dir.join("project/.editorconfig"), "root = true\n[*]\nindent_size = 2\ninsert_final_newline = true\n").unwrap();
    std::fs::write(inner.join(".editorconfig"), "[*.rs]\nindent_size = 4\n").unwrap();
    let config = EditorConfig::for_path(&inner.join("a.rs"));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!((config.indent_size, config.insert_final_newline, config.charset), (Some(4), Some(true), None));
}
