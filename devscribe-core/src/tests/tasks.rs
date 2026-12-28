use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-tasks-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (name, text) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn detects_commands_from_build_files() {
    let dir = TempDir::new(
        "detect",
        &[
            ("package.json", r#"{"scripts": {"dev": "vite", "my test": "x"}}"#),
            ("yarn.lock", ""),
            ("Makefile", "CC := gcc\nall: build\n\tcc\nbuild:\n%.o: %.c\n.PHONY: all\nall: more\n"),
        ],
    );
    let commands: Vec<String> = detect(&dir.0).into_iter().map(|t| t.command).collect();
    assert_eq!(commands, ["yarn run dev", "yarn run 'my test'", "make all", "make build"]);
    assert_eq!(quote("it's"), r"'it'\''s'");
}

#[test]
fn finds_places_in_every_common_format() {
    let dir = TempDir::new("places", &[("src/a.rs", ""), ("sub/b.py", ""), ("Makefile", "")]);
    let find = |text: &str| find_location(text, &dir.0.join("sub"), &dir.0).map(|l| (l.path, l.line, l.col));
    let (a, b) = (dir.0.join("src/a.rs"), dir.0.join("sub/b.py"));
    assert_eq!(find("   --> src/a.rs:3:5"), Some((a.clone(), 2, 4)));
    assert_eq!(find("thread 'x' panicked at ./src/a.rs:7:1:"), Some((a.clone(), 6, 0)));
    assert_eq!(find("src/a.rs(12,4): error TS2304: x"), Some((a.clone(), 11, 3)));
    assert_eq!(find("    at run (src/a.rs:9:2)"), Some((a.clone(), 8, 1)));
    assert_eq!(find("  File \"b.py\", line 4, in <module>"), Some((b, 3, 0)));
    assert_eq!(find(&format!("{}:2: warning: x", a.display())), Some((a, 1, 0)));
    assert_eq!(find("Makefile:3: *** stop").map(|f| f.1), Some(2));
    assert_eq!(find("listening on 127.0.0.1:8080, see http://localhost:3000 src/gone.rs:1:1 at 12:30:01"), None);
}

#[test]
fn output_is_cleaned_and_classified() {
    assert_eq!(clean_line("\x1b[1;31merror\x1b[0m: x\r\n"), "error: x");
    assert_eq!(clean_line("10%\r50%\r100%\n"), "100%");
    assert_eq!(clean_line("\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\"), "link");
    assert_eq!(classify("error[E0308]: mismatched types"), LineKind::Error);
    assert_eq!(classify("a.c:3:5: error: expected ;"), LineKind::Error);
    assert_eq!(classify("a.ts(3,5): error TS2304: x"), LineKind::Error);
    assert_eq!(classify("test a::b ... FAILED"), LineKind::Error);
    assert_eq!(classify("warning: unused variable"), LineKind::Warning);
    assert_eq!(classify("test a::b ... ok"), LineKind::Success);
    assert_eq!(classify("   Compiling error-chain v0.1"), LineKind::Plain);
}

#[test]
fn folders_of_a_monorepo_offer_their_own_commands() {
    let dir = TempDir::new(
        "monorepo",
        &[
            ("package.json", r#"{"scripts": {"lint": "x"}}"#),
            ("pnpm-lock.yaml", ""),
            ("Cargo.toml", ""),
            ("apps/web/package.json", r#"{"scripts": {"dev": "vite"}}"#),
            ("crates/a/Cargo.toml", ""),
            ("android/gradlew", ""),
            ("android/app/build.gradle", ""),
        ],
    );
    let tasks = detect(&dir.0);
    let labels: Vec<&str> = tasks.iter().map(|t| t.label.as_str()).filter(|l| !l.starts_with("cargo")).collect();
    assert_eq!(labels, ["pnpm run lint", "android: ./gradlew build", "android: ./gradlew test", "apps/web: pnpm run dev"]);
    assert_eq!(tasks.iter().filter(|t| t.command == "cargo test").count(), 1, "a workspace's crates are covered by it");
    let dev = tasks.iter().find(|t| t.command == "pnpm run dev").unwrap();
    assert_eq!(dev.dir, dir.0.join("apps/web"));
}

#[test]
fn finds_a_dev_servers_address() {
    assert_eq!(local_url("  \u{279c}  Local:   http://localhost:5173/").as_deref(), Some("http://localhost:5173/"));
    assert_eq!(local_url("Listening on http://0.0.0.0:8000 (Press CTRL+C)").as_deref(), Some("http://localhost:8000"));
    assert_eq!(local_url("ready at https://127.0.0.1:3000/app?x=1.").as_deref(), Some("https://127.0.0.1:3000/app?x=1"));
    assert_eq!(local_url("see https://example.com and http://localhost.evil.com").as_deref(), None);
}

#[test]
fn finds_places_in_desktop_messages() {
    let dir = crate::web_project::tests::TempDir::new("desktop-places", &[("bar/Clock.qml", ""), ("hypr/hyprlock.conf", "")]);
    let find = |text: &str| find_location(text, &dir.0, &dir.0).map(|at| (at.path.strip_prefix(&dir.0).unwrap().to_path_buf(), at.line, at.col));
    let clock = Some((PathBuf::from("bar/Clock.qml"), 3, 6));
    assert_eq!(find("Warning: bar/Clock.qml:4:7: Unqualified access [unqualified]"), clock);
    assert_eq!(find("  WARN scene: @bar/Clock.qml[4:7]: TypeError"), clock);
    assert_eq!(find("Config error in file hypr/hyprlock.conf at line 2: bad"), Some((PathBuf::from("hypr/hyprlock.conf"), 1, 0)));
    assert_eq!(find("Warning: 4:1: Failed to import Quickshell."), None);
}
