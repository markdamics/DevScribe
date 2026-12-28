use super::*;
use crate::web_project::tests::TempDir;

#[test]
fn the_nearest_configured_and_installed_formatter_wins() {
    let dir = TempDir::new(
        "formatter",
        &[
            ("package.json", r#"{"devDependencies": {"prettier": "3"}}"#),
            ("node_modules/.bin/prettier", ""),
            ("node_modules/.bin/biome", ""),
            ("apps/web/biome.json", "{}"),
            ("other/a.ts", ""),
        ],
    );
    let name = |file: &str| Formatter::find(&dir.0.join(file), &dir.0).map(|f| f.name);
    assert_eq!(name("src/a.ts"), Some("Prettier"));
    assert_eq!(name("apps/web/a.ts"), Some("Biome"));
    assert_eq!(name("apps/web/a.md"), Some("Prettier"), "Biome doesn't do Markdown");
    assert_eq!(name("src/a.rs"), None);
    std::fs::remove_file(dir.0.join("node_modules/.bin/prettier")).unwrap();
    assert_eq!(name("src/a.ts"), None, "configured but not installed");
}

#[cfg(unix)]
#[test]
fn runs_the_formatter_and_reports_its_error() {
    let sh = |script: &str| Formatter { name: "x", program: "sh".into(), args: vec!["-c".into(), script.into()], dir: std::env::temp_dir() };
    assert_eq!(sh("tr a b").run("a\r\na\r\n").as_deref(), Ok("b\r\nb\r\n"));
    assert_eq!(sh("cat >/dev/null; printf '\\n[error] bad\\n' >&2; exit 2").run("a"), Err("[error] bad".into()));
    let long = "x\n".repeat(200_000);
    assert_eq!(sh("cat").run(&long).as_deref(), Ok(long.as_str()));
}

#[test]
fn edits_touch_only_the_changed_lines() {
    let edits = edits_between("a\nb\nc\nd", "a\nB\nc\nd\n");
    let at = |line, character| Position { line, character };
    assert_eq!(edits.len(), 2);
    assert_eq!((edits[0].range.start, edits[0].range.end, edits[0].new_text.as_str()), (at(1, 0), at(2, 0), "B\n"));
    assert_eq!((edits[1].range.start, edits[1].range.end, edits[1].new_text.as_str()), (at(3, 0), at(3, 1), "d\n"));
    assert!(edits_between("a\n", "a\n").is_empty());
}

/// Formats with a real Prettier and Biome:
/// `WEB_PROJECT=<a folder with both installed> cargo test -p devscribe-core -- --ignored real_formatters`
#[cfg(unix)]
#[test]
#[ignore = "needs a project with Prettier and Biome installed"]
fn real_formatters_format() {
    let modules = std::path::PathBuf::from(std::env::var("WEB_PROJECT").unwrap()).join("node_modules");
    for (name, config) in [("Prettier", ".prettierrc"), ("Biome", "biome.json")] {
        let dir = TempDir::new(&format!("real-{name}"), &[(config, "{}")]);
        std::os::unix::fs::symlink(&modules, dir.0.join("node_modules")).unwrap();
        let formatter = Formatter::find(&dir.0.join("a.ts"), &dir.0).unwrap();
        assert_eq!(formatter.name, name);
        assert_eq!(formatter.run("const a   =  1").as_deref(), Ok("const a = 1;\n"), "{name}");
        assert!(!formatter.run("const = (").unwrap_err().is_empty(), "{name}");
        // Removing the project must not reach through the link.
        std::fs::remove_file(dir.0.join("node_modules")).unwrap();
    }
}
