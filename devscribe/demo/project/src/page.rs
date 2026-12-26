use std::path::{Path, PathBuf};

/// One Markdown file under `content/`, split into its front matter and body.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub source: PathBuf,
    pub title: String,
    pub draft: bool,
    pub body: String,
}

impl Page {
    /// Parses `text`. A page with no front matter is titled after its file.
    pub fn parse(source: &Path, text: &str) -> Self {
        let (meta, body) = match text.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---\n")) {
            Some((meta, body)) => (meta, body),
            None => ("", text),
        };
        let field = |name: &str| {
            meta.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
        };
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        Self {
            source: source.to_path_buf(),
            title: field("title").unwrap_or(&stem).to_string(),
            draft: field("draft") == Some("true"),
            body: body.to_string(),
        }
    }

    /// Where the page ends up, relative to `public/`.
    pub fn output_path(&self) -> PathBuf {
        self.source.with_extension("html")
    }
}
