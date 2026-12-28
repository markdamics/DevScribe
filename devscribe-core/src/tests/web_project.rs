use super::*;

pub(crate) struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-web-{tag}-{}", std::process::id()));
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
fn finds_the_folders_with_build_files() {
    let dir = TempDir::new(
        "folders",
        &[
            ("package.json", "{}"),
            ("apps/web/package.json", "{}"),
            ("android/build.gradle", ""),
            ("node_modules/x/package.json", "{}"),
            ("dist/package.json", "{}"),
            (".gitignore", "dist\n"),
            ("a/b/c/d/package.json", "{}"),
            ("docs/readme.md", ""),
        ],
    );
    let root = &dir.0;
    assert_eq!(folders(root), [root.clone(), root.join("android"), root.join("apps/web")]);
}

#[test]
fn eslint_and_tailwind_apply_below_their_config() {
    let dir = TempDir::new(
        "tools",
        &[
            ("apps/web/package.json", r#"{"devDependencies": {"@tailwindcss/vite": "4"}}"#),
            ("apps/web/eslint.config.mjs", ""),
            ("apps/api/package.json", "{}"),
            ("old/.eslintrc.json", "{}"),
        ],
    );
    let project = WebProject::detect(&dir.0);
    let at = |name: &str| dir.0.join(name);
    assert!(project.is_web);
    assert!(project.uses_eslint(&at("apps/web/src/a.ts")) && project.uses_tailwind(&at("apps/web/src/a.ts")));
    assert!(!project.uses_eslint(&at("apps/api/a.ts")) && !project.uses_tailwind(&at("apps/api/a.ts")));
    assert!(project.uses_eslint(&at("old/a.js")));
    assert!(!WebProject::detect(&at("old")).is_web);
}
