//! A real (non-hardcoded) walk of a project directory for the sidebar's
//! file tree. Directories that are never useful to browse in an editor
//! (`.git`, `target`, build/dependency dirs) and whatever the project's
//! `.gitignore` files exclude are skipped.
use devscribe_core::theme::{Palette, Rgba};
use iced::Color;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::color::color;

use devscribe_core::project_walk::{self, WalkEntry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Json,
    Cpp,
    Header,
    Java,
    Ts,
    Tsx,
    Toml,
    Md,
    Other,
}

impl Lang {
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref()
        {
            Some("rs") => Lang::Rust,
            Some("json") => Lang::Json,
            Some("cpp" | "cc" | "cxx" | "c") => Lang::Cpp,
            Some("h" | "hpp") => Lang::Header,
            Some("java") => Lang::Java,
            Some("ts") => Lang::Ts,
            Some("tsx" | "jsx") => Lang::Tsx,
            Some("toml") => Lang::Toml,
            Some("md") => Lang::Md,
            _ => Lang::Other,
        }
    }

    /// The short badge label (mockup convention: two uppercase mono chars).
    pub fn code(self, path: &Path) -> String {
        match self {
            Lang::Rust => "RS".into(),
            Lang::Json => "JS".into(),
            Lang::Cpp => "C+".into(),
            Lang::Header => "H".into(),
            Lang::Java => "JV".into(),
            Lang::Ts => "TS".into(),
            Lang::Tsx => "TX".into(),
            Lang::Toml => "TO".into(),
            Lang::Md => "MD".into(),
            Lang::Other if special_badge(path).is_some() => special_badge(path).unwrap_or_default().into(),
            Lang::Other => path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_uppercase().chars().take(2).collect())
                .unwrap_or_else(|| "\u{2022}".into()),
        }
    }

    /// (foreground, background) matching the mockup's per-language badge tints.
    pub fn badge(self, p: Palette) -> (Color, Color) {
        match self {
            Lang::Rust => (color(p.status_warning), tint(p.status_warning, 0.16)),
            Lang::Json => (color(p.status_success), tint(p.status_success, 0.16)),
            Lang::Cpp => (color(p.status_info), tint(p.status_info, 0.18)),
            Lang::Header => (color(p.text_muted), tint(p.status_info, 0.12)),
            Lang::Java => (color(p.status_danger), tint(p.status_danger, 0.16)),
            Lang::Ts => (color(p.accent_solid), tint(p.accent_solid, 0.22)),
            Lang::Tsx => (color(p.status_info), tint(p.accent_solid, 0.22)),
            Lang::Toml => (color(p.text_muted), tint(p.text_muted, 0.14)),
            Lang::Md => (color(p.text_muted), tint(p.text_muted, 0.14)),
            Lang::Other => (color(p.text_muted), tint(p.text_muted, 0.12)),
        }
    }
}

fn tint(c: Rgba, alpha: f32) -> Color {
    color(Rgba { a: alpha, ..c })
}

/// Whether `path` names an image file — used by the sidebar to hand a click
/// off to the OS's default image viewer (`sidebar::open_file_externally`)
/// instead of opening a tab, since `Document::open`'s `Rope::from_reader`
/// can't load binary image formats as text anyway.
pub fn is_image(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "ico" | "webp" | "tiff" | "tif" | "svg" | "avif")
    )
}

/// Two-letter badges for well-known extensionless build files, which would
/// otherwise all share `Lang::Other`'s blank `•`.
fn special_badge(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    Some(match name.as_str() {
        "dockerfile" | "containerfile" => "DK",
        "makefile" | "gnumakefile" => "MK",
        "justfile" => "JF",
        "cmakelists.txt" => "CM",
        "pkgbuild" => "PK",
        _ => return None,
    })
}

/// What the sidebar tree draws in a file row's icon slot: a language badge
/// (`Lang::code`) for source files, or an outline icon for the kinds of
/// file a two-letter extension says nothing useful about (lockfiles,
/// git metadata, licenses, config, images, plain text, extensionless).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileIcon {
    Badge,
    Lock,
    Git,
    License,
    Config,
    Image,
    Text,
    Generic,
}

impl FileIcon {
    pub fn for_path(path: &Path, lang: Lang) -> Self {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
        let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        // Lockfiles first: `package-lock.json` would otherwise get JSON's badge.
        if ext.as_deref() == Some("lock")
            || ext.as_deref() == Some("lockb")
            || matches!(name.as_str(), "package-lock.json" | "pnpm-lock.yaml" | "npm-shrinkwrap.json")
        {
            return FileIcon::Lock;
        }
        if lang != Lang::Other && lang != Lang::Toml {
            return FileIcon::Badge;
        }
        if special_badge(path).is_some() {
            return FileIcon::Badge;
        }
        if name.starts_with(".git") {
            return FileIcon::Git;
        }
        if ["license", "licence", "copying", "unlicense"].iter().any(|p| name.starts_with(p)) {
            return FileIcon::License;
        }
        if is_image(path) {
            return FileIcon::Image;
        }
        let config_ext = matches!(ext.as_deref(), Some("toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "properties" | "env"));
        let config_name = name.starts_with(".env")
            || matches!(name.as_str(), ".editorconfig" | ".prettierrc" | ".eslintrc" | ".npmrc" | ".rustfmt.toml" | "rustfmt.toml" | ".clang-format");
        if config_ext || config_name {
            return FileIcon::Config;
        }
        let text_name = ["readme", "changelog", "authors", "notice", "contributing", "todo"].iter().any(|p| name.starts_with(p));
        if matches!(ext.as_deref(), Some("txt" | "log" | "rst" | "adoc")) || text_name {
            return FileIcon::Text;
        }
        if ext.is_none() || name.starts_with('.') {
            return FileIcon::Generic;
        }
        FileIcon::Badge
    }
}

#[derive(Debug, Clone)]
pub enum Node {
    Dir { name: String, path: PathBuf, children: Vec<Node> },
    File { name: String, path: PathBuf, lang: Lang },
}

/// Walks `root` and builds a `Node` tree: directories first (alphabetical),
/// then files (alphabetical). Returns an empty vec if `root` can't be read.
///
/// With `show_hidden` (the sidebar's "Show hidden files" setting) off, the
/// `SKIP_DIRS` build/dependency directories and everything `.gitignore` (and
/// friends) exclude are left out, and ignored directories are never even
/// read; dotfiles git doesn't ignore are shown. With it on, everything shows
/// except `.git`. See
/// `devscribe_core::project_walk`, which does the (multi-threaded) walk.
pub fn walk(root: &Path, show_hidden: bool) -> Vec<Node> {
    let mut children: HashMap<PathBuf, Vec<WalkEntry>> = HashMap::new();
    for entry in project_walk::walk(root, show_hidden) {
        if let Some(parent) = entry.path.parent() {
            children.entry(parent.to_path_buf()).or_default().push(entry);
        }
    }
    build(root, &mut children)
}

fn build(dir: &Path, children: &mut HashMap<PathBuf, Vec<WalkEntry>>) -> Vec<Node> {
    let Some(entries) = children.remove(dir) else {
        return Vec::new();
    };
    let named = |entry: WalkEntry| {
        let name = entry.path.file_name().and_then(|n| n.to_str()).map(str::to_string);
        name.map(|name| (name, entry.path))
    };
    let (dirs, files): (Vec<WalkEntry>, Vec<WalkEntry>) = entries.into_iter().partition(|e| e.is_dir);
    let mut dirs: Vec<(String, PathBuf)> = dirs.into_iter().filter_map(named).collect();
    let mut files: Vec<(String, PathBuf)> = files.into_iter().filter_map(named).collect();
    dirs.sort_by_key(|a| a.0.to_ascii_lowercase());
    files.sort_by_key(|a| a.0.to_ascii_lowercase());

    let mut nodes: Vec<Node> = dirs
        .into_iter()
        .map(|(name, path)| Node::Dir { children: build(&path, children), name, path })
        .collect();
    nodes.extend(files.into_iter().map(|(name, path)| {
        let lang = Lang::from_path(&path);
        Node::File { name, path, lang }
    }));
    nodes
}

/// Every file path under `nodes`, depth-first — used by project-wide search.
pub fn flatten_files(nodes: &[Node]) -> Vec<&Path> {
    let mut files = Vec::new();
    fn walk<'a>(nodes: &'a [Node], out: &mut Vec<&'a Path>) {
        for node in nodes {
            match node {
                Node::Dir { children, .. } => walk(children, out),
                Node::File { path, .. } => out.push(path.as_path()),
            }
        }
    }
    walk(nodes, &mut files);
    files
}

/// Every directory path under `nodes`, at every depth — used to seed
/// `State.collapsed_dirs` so the sidebar tree starts fully collapsed.
pub fn flatten_dirs(nodes: &[Node]) -> Vec<&Path> {
    let mut dirs = Vec::new();
    fn walk<'a>(nodes: &'a [Node], out: &mut Vec<&'a Path>) {
        for node in nodes {
            if let Node::Dir { path, children, .. } = node {
                out.push(path.as_path());
                walk(children, out);
            }
        }
    }
    walk(nodes, &mut dirs);
    dirs
}
