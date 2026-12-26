use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::page::Page;
use crate::render::render_page;

/// A site on disk: its settings and every page found under `content/`.
#[derive(Debug)]
pub struct Site {
    root: PathBuf,
    title: String,
    pages: Vec<Page>,
}

impl Site {
    /// Reads every page. Drafts are kept, and skipped when building.
    pub fn load(root: &Path) -> io::Result<Self> {
        let mut pages = Vec::new();
        for entry in fs::read_dir(root.join("content"))? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "md") {
                let text = fs::read_to_string(&path)?;
                pages.push(Page::parse(&path, &text));
            }
        }
        pages.sort_by(|a, b| a.title.cmp(&b.title));
        Ok(Self { root: root.to_path_buf(), title: "Field Notes".into(), pages })
    }

    /// Writes every finished page to `public/` and returns how many.
    pub fn build(&self) -> io::Result<usize> {
        let out = self.root.join("public");
        fs::create_dir_all(&out)?;
        // TODO: render pages in parallel once sites get bigger
        for page in &self.pages {
            let name = page.output_path();
            let html = render_page(page, &self.title);
            fs::write(out.join(name.file_name().unwrap()), html)?;
        }
        Ok(self.pages.len())
    }
}
