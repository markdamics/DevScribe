//! Walking a project and deciding which paths in it to ignore.
//!
//! Both follow git's rules via the `ignore` crate (ripgrep's): `.gitignore`
//! files at every level (with negation), `.git/info/exclude`, the global
//! excludes file, and `.ignore` files. On top of that, `SKIP_DIRS` (build and
//! dependency directories, editor metadata) are always skipped unless hidden
//! files are shown, and `.git` is skipped even then.
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::{Match, WalkBuilder, WalkState};

use crate::watcher::SKIP_DIRS;

/// Never walked or watched, whatever the settings: git's own database.
const ALWAYS_SKIP: &str = ".git";

/// One file or directory found by `walk`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkEntry {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Every file and directory under `root` (not `root` itself), in no
/// particular order, walked on several threads.
///
/// With `show_hidden` off: `SKIP_DIRS` and everything git ignores are left
/// out, and ignored directories are never descended into. Dotfiles git
/// doesn't ignore (`.gitignore`, `.github/`, `.editorconfig`, ...) are shown,
/// as in most editors. With it on: everything except `.git`. Symlinks are not followed and are left out,
/// as are other special files.
pub fn walk(root: &Path, show_hidden: bool) -> Vec<WalkEntry> {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .ignore(!show_hidden)
        .git_ignore(!show_hidden)
        .git_exclude(!show_hidden)
        .git_global(!show_hidden)
        // Honour a `.gitignore` even in a folder that isn't a repository.
        .require_git(false)
        .follow_links(false)
        .filter_entry(move |entry| {
            let name = entry.file_name().to_str().unwrap_or("");
            if entry.depth() == 0 {
                return true;
            }
            name != ALWAYS_SKIP && (show_hidden || !SKIP_DIRS.contains(&name))
        });

    let found = Mutex::new(Vec::new());
    builder.build_parallel().run(|| {
        Box::new(|result| {
            let Ok(entry) = result else {
                return WalkState::Continue;
            };
            if entry.depth() == 0 {
                return WalkState::Continue;
            }
            let Some(file_type) = entry.file_type() else {
                return WalkState::Continue;
            };
            if file_type.is_dir() || file_type.is_file() {
                let walk_entry = WalkEntry { path: entry.into_path(), is_dir: file_type.is_dir() };
                found.lock().unwrap_or_else(|e| e.into_inner()).push(walk_entry);
            }
            WalkState::Continue
        })
    });
    found.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// Answers "would `walk` (with hidden files off) have left this path out?"
/// for single paths, such as the ones in file watcher events.
pub struct IgnoreMatcher {
    root: PathBuf,
    /// One matcher per ignore file, shallowest first, so a deeper file's
    /// decision overrides a shallower one's (git's own precedence).
    layers: Vec<Gitignore>,
}

impl IgnoreMatcher {
    /// Reads every ignore file in the project. Walks the project (skipping
    /// ignored directories, whose ignore files can't matter), so build it off
    /// the UI thread.
    pub fn new(root: &Path) -> Self {
        let mut files: Vec<PathBuf> = Vec::new();
        for name in [".gitignore", ".ignore"] {
            let candidate = root.join(name);
            if candidate.is_file() {
                files.push(candidate);
            }
        }
        // Nested ignore files: walk with the normal rules but keep dotfiles
        // (ignore files are dotfiles).
        let mut builder = WalkBuilder::new(root);
        builder.hidden(false).require_git(false).follow_links(false).filter_entry(|entry| {
            let name = entry.file_name().to_str().unwrap_or("");
            entry.depth() == 0 || (name != ALWAYS_SKIP && !SKIP_DIRS.contains(&name))
        });
        for entry in builder.build().flatten() {
            if entry.depth() > 1
                && entry.file_type().is_some_and(|t| t.is_file())
                && matches!(entry.file_name().to_str(), Some(".gitignore" | ".ignore"))
            {
                files.push(entry.into_path());
            }
        }
        files.sort_by_key(|path| path.components().count());

        let mut layers = Vec::new();
        // The global excludes file (`core.excludesFile`), applied from the
        // project root.
        let (global, _) = GitignoreBuilder::new(root).build_global();
        layers.push(global);
        let exclude = root.join(".git").join("info").join("exclude");
        for file in std::iter::once(exclude).chain(files) {
            let Some(dir) = file.parent() else { continue };
            // `.git/info/exclude` applies from the repository root.
            let dir = if file.ends_with(".git/info/exclude") { root } else { dir };
            let mut builder = GitignoreBuilder::new(dir);
            if builder.add(&file).is_none()
                && let Ok(gitignore) = builder.build()
            {
                layers.push(gitignore);
            }
        }
        Self { root: root.to_path_buf(), layers }
    }

    /// Whether `path` is ignored: inside `.git` or a `SKIP_DIRS` directory,
    /// or matched (itself or through a parent directory) by an ignore file.
    /// Paths outside the project are never ignored.
    pub fn is_ignored(&self, path: &Path, is_dir: bool) -> bool {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return false;
        };
        let skipped_dir = relative.components().any(|c| {
            c.as_os_str().to_str().is_some_and(|name| name == ALWAYS_SKIP || SKIP_DIRS.contains(&name))
        });
        if skipped_dir {
            return true;
        }
        let mut ignored = false;
        for layer in &self.layers {
            if !path.starts_with(layer.path()) {
                continue;
            }
            match layer.matched_path_or_any_parents(path, is_dir) {
                Match::Ignore(_) => ignored = true,
                Match::Whitelist(_) => ignored = false,
                Match::None => {}
            }
        }
        ignored
    }

    /// Whether a change to `path` means the rules need re-reading.
    pub fn is_ignore_file(path: &Path) -> bool {
        matches!(path.file_name().and_then(|n| n.to_str()), Some(".gitignore" | ".ignore" | "exclude"))
    }
}

#[cfg(test)]
#[path = "tests/project_walk.rs"]
mod tests;
