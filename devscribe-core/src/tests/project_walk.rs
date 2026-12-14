use super::*;

/// A scratch project directory, removed on drop.
struct Project(PathBuf);

impl Project {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-walk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, rel: &str, contents: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn walked(&self, show_hidden: bool) -> Vec<String> {
        let mut names: Vec<String> = walk(&self.0, show_hidden)
            .into_iter()
            .map(|e| e.path.strip_prefix(&self.0).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        names.sort();
        names
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn walk_skips_gitignored_paths_and_does_not_need_a_repository() {
    let p = Project::new("gitignore");
    p.file(".gitignore", "build/\n*.log\n!keep.log\n.env\n");
    p.file("src/main.rs", "");
    p.file("build/out.o", "");
    p.file("debug.log", "");
    p.file("keep.log", "");
    p.file("node_modules/pkg/index.js", "");
    p.file(".env", "");
    p.file(".editorconfig", "");
    p.file(".vscode/settings.json", "");

    // Dotfiles show unless ignored; `.vscode` is one of `SKIP_DIRS`.
    assert_eq!(p.walked(false), vec![".editorconfig", ".gitignore", "keep.log", "src", "src/main.rs"]);
}

#[test]
fn nested_gitignore_applies_below_its_own_directory() {
    let p = Project::new("nested");
    p.file("app/.gitignore", "generated.rs\n");
    p.file("app/generated.rs", "");
    p.file("app/lib.rs", "");
    p.file("generated.rs", "");

    assert_eq!(p.walked(false), vec!["app", "app/.gitignore", "app/lib.rs", "generated.rs"]);
}

#[test]
fn showing_hidden_files_shows_ignored_ones_too_but_never_dot_git() {
    let p = Project::new("show-hidden");
    p.file(".gitignore", "build/\n");
    p.file("build/out.o", "");
    p.file(".git/HEAD", "ref: refs/heads/main\n");
    p.file("target/x", "");

    assert_eq!(p.walked(true), vec![".gitignore", "build", "build/out.o", "target", "target/x"]);
}

#[test]
fn matcher_agrees_with_the_walk() {
    let p = Project::new("matcher");
    p.file(".gitignore", "build/\n*.log\n!keep.log\n");
    p.file("app/.gitignore", "generated.rs\n");
    let matcher = IgnoreMatcher::new(&p.0);

    assert!(matcher.is_ignored(&p.0.join("build/deep/out.o"), false));
    assert!(matcher.is_ignored(&p.0.join("build"), true));
    assert!(matcher.is_ignored(&p.0.join("debug.log"), false));
    assert!(!matcher.is_ignored(&p.0.join("keep.log"), false));
    assert!(matcher.is_ignored(&p.0.join("app/generated.rs"), false));
    assert!(!matcher.is_ignored(&p.0.join("generated.rs"), false));
    assert!(!matcher.is_ignored(&p.0.join("src/main.rs"), false));
    assert!(matcher.is_ignored(&p.0.join(".git/index"), false));
    assert!(matcher.is_ignored(&p.0.join("target/debug/app"), false));
    assert!(!matcher.is_ignored(Path::new("/elsewhere/build/x"), false), "outside the project");
}

#[test]
fn ignore_files_are_recognised() {
    assert!(IgnoreMatcher::is_ignore_file(Path::new("/p/.gitignore")));
    assert!(IgnoreMatcher::is_ignore_file(Path::new("/p/sub/.ignore")));
    assert!(!IgnoreMatcher::is_ignore_file(Path::new("/p/src/main.rs")));
}
