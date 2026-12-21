use super::*;

fn names(language: Language, file: &str, text: &str) -> Vec<(usize, String)> {
    find_tests(language, Path::new(file), text.lines()).into_iter().map(|t| (t.line, t.name)).collect()
}

#[test]
fn finds_tests_per_language() {
    let rust = "#[test]\n#[ignore]\nfn a() {}\nfn helper() {}\n#[tokio::test]\nasync fn b() {}\n#[cfg(test)]\nmod tests {}\nfn c() {}";
    assert_eq!(names(Language::Rust, "x.rs", rust), [(2, "a".into()), (5, "b".into())]);
    let java = "@Test\npublic void adds() {}\nvoid helper() {}";
    assert_eq!(names(Language::Java, "T.java", java), [(1, "adds".into())]);
    assert_eq!(names(Language::Kotlin, "T.kt", "@Test fun `adds two`() {}"), [(0, "adds two".into())]);
    let js = "describe('math', () => {\n  it(\"adds\", () => {})\n  test.only(`x`, f)\n  submit('no')\n";
    assert_eq!(names(Language::TypeScript, "a.test.ts", js), [(0, "math".into()), (1, "adds".into()), (2, "x".into())]);
    assert!(names(Language::TypeScript, "a.ts", js).is_empty());
}

#[test]
fn python_tests_know_their_class() {
    let text = "class TestA:\n    def test_one(self):\n        pass\n\ndef test_two():\n    pass\nx = 1\n";
    let found = find_tests(Language::Python, Path::new("test_x.py"), text.lines());
    assert_eq!(found.iter().map(|t| (t.name.as_str(), t.class.as_deref())).collect::<Vec<_>>(), [("test_one", Some("TestA")), ("test_two", None)]);
}

#[test]
fn builds_the_command_from_the_nearest_build_file() {
    let root = std::env::temp_dir().join(format!("devscribe-test-targets-{}", std::process::id()));
    let file = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    };
    file("crate/Cargo.toml", "");
    file("package.json", r#"{"devDependencies": {"vitest": "1"}}"#);
    file("web/package.json", "{}");
    let target = |name: &str, class: Option<&str>| TestTarget { line: 0, name: name.into(), class: class.map(Into::into) };

    let rust = command_for(Language::Rust, &root.join("crate/src/a.rs"), &root, &target("works", None)).unwrap();
    assert_eq!((rust.command.as_str(), rust.dir), ("cargo test works", root.join("crate")));
    let js = command_for(Language::TypeScript, &root.join("web/a.test.ts"), &root, &target("it's 1+1", None)).unwrap();
    assert_eq!((js.command.as_str(), js.dir), (r"npx --no-install vitest run a.test.ts -t 'it'\''s 1\+1'", root.join("web")));
    let python = command_for(Language::Python, &root.join("t/test_x.py"), &root, &target("test_a", Some("TestA"))).unwrap();
    assert_eq!(python.command, "python3 -m pytest t/test_x.py::TestA::test_a");
    assert!(command_for(Language::Java, &root.join("T.java"), &root, &target("x", None)).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}
