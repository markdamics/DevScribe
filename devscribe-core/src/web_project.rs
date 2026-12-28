//! What a project's folders are built with: the folders that have build files
//! of their own (a monorepo's apps and packages), and which of them use
//! ESLint or Tailwind, so their language servers only run where they apply.
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

use crate::watcher::SKIP_DIRS;

/// How deep below the root a build file is looked for: `apps/web/package.json`.
const MAX_DEPTH: usize = 3;
/// A folder of a hundred projects doesn't need a list of all of their tasks.
const MAX_FOLDERS: usize = 60;

const BUILD_FILES: &[&str] = &[
    "Cargo.toml", "package.json", "Makefile", "makefile", "GNUmakefile", "CMakeLists.txt", "gradlew", "build.gradle",
    "build.gradle.kts", "pom.xml", "pyproject.toml", "setup.py", "pytest.ini", "tox.ini", "Package.swift", "go.mod",
    "shell.qml", "plugin.json", "hyprland.lua",
];

fn is_eslint_config(name: &str) -> bool {
    name.starts_with("eslint.config.") || name == ".eslintrc" || name.starts_with(".eslintrc.")
}

fn is_tailwind_config(name: &str) -> bool {
    name.starts_with("tailwind.config.")
}

/// Whether a change to `path` can change what `folders`, `WebProject::detect`
/// or `DesktopProject::detect` find.
pub fn is_project_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| BUILD_FILES.contains(&name) || name == crate::desktop_project::QMLLS_INI || is_eslint_config(name) || is_tailwind_config(name))
}

/// Every project file up to `MAX_DEPTH`, leaving out what git ignores.
pub(crate) fn project_files(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .max_depth(Some(MAX_DEPTH))
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            entry.depth() == 0 || !entry.file_type().is_some_and(|t| t.is_dir()) || !(name.starts_with('.') || SKIP_DIRS.contains(&&*name))
        })
        .build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_file()))
        .map(|entry| entry.into_path())
        .filter(|path| is_project_file(path))
        .collect();
    files.sort();
    files
}

/// `root`, then every folder below it with a build file of its own.
pub fn folders(root: &Path) -> Vec<PathBuf> {
    let mut folders = vec![root.to_path_buf()];
    for file in project_files(root) {
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if let Some(dir) = file.parent()
            && BUILD_FILES.contains(&name)
            && !folders.iter().any(|known| known == dir)
        {
            folders.push(dir.to_path_buf());
        }
    }
    folders[1..].sort();
    folders.truncate(MAX_FOLDERS);
    folders
}

/// Which web tools a project uses, and where.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebProject {
    pub root: PathBuf,
    /// There's a `package.json` somewhere.
    pub is_web: bool,
    eslint: Vec<PathBuf>,
    tailwind: Vec<PathBuf>,
}

impl WebProject {
    pub fn detect(root: &Path) -> Self {
        let mut project = Self { root: root.to_path_buf(), ..Self::default() };
        for file in project_files(root) {
            let (Some(dir), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str())) else { continue };
            if name == "package.json" {
                project.is_web = true;
                let json = read_json(&file);
                if json.get("eslintConfig").is_some() {
                    project.eslint.push(dir.to_path_buf());
                }
                if depends_on(&json, |package| package == "tailwindcss" || package.starts_with("@tailwindcss/")) {
                    project.tailwind.push(dir.to_path_buf());
                }
            } else if is_eslint_config(name) {
                project.eslint.push(dir.to_path_buf());
            } else if is_tailwind_config(name) {
                project.tailwind.push(dir.to_path_buf());
            }
        }
        project
    }

    pub fn uses_eslint(&self, path: &Path) -> bool {
        self.eslint.iter().any(|dir| path.starts_with(dir))
    }

    pub fn uses_tailwind(&self, path: &Path) -> bool {
        self.tailwind.iter().any(|dir| path.starts_with(dir))
    }
}

pub(crate) fn read_json(path: &Path) -> serde_json::Value {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Whether a `package.json` lists a package matching `wanted`.
pub(crate) fn depends_on(json: &serde_json::Value, wanted: impl Fn(&str) -> bool) -> bool {
    ["dependencies", "devDependencies", "peerDependencies"]
        .iter()
        .filter_map(|key| json.get(key)?.as_object())
        .any(|packages| packages.keys().any(|package| wanted(package)))
}

#[cfg(test)]
#[path = "tests/web_project.rs"]
pub(crate) mod tests;
