//! Formatting with the project's own Prettier or Biome, in the version its
//! `node_modules` has.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use async_lsp::lsp_types::{Position, Range, TextEdit};

use crate::web_project::{depends_on, read_json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatter {
    pub name: &'static str,
    program: PathBuf,
    args: Vec<String>,
    dir: PathBuf,
}

const PRETTIER: &[&str] = &[
    "js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx", "json", "jsonc", "json5", "css", "scss", "less", "html", "htm",
    "vue", "md", "markdown", "mdx", "yaml", "yml", "graphql", "gql", "hbs",
];
const BIOME: &[&str] = &["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx", "json", "jsonc", "css", "graphql", "gql"];

impl Formatter {
    /// The formatter the project set up for `path`: whichever is configured
    /// in the nearest folder up to `root`, and installed.
    pub fn find(path: &Path, root: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let folders: Vec<&Path> = path.parent()?.ancestors().take_while(|dir| dir.starts_with(root)).collect();
        let installed = |from: &Path, name: &str| {
            from.ancestors().take_while(|dir| dir.starts_with(root)).map(|dir| dir.join("node_modules/.bin").join(name)).find(|bin| bin.is_file())
        };
        let file = path.to_string_lossy();
        folders.iter().find_map(|dir| {
            if BIOME.contains(&ext.as_str())
                && ["biome.json", "biome.jsonc"].iter().any(|name| dir.join(name).is_file())
                && let Some(program) = installed(dir, "biome")
            {
                let args = vec!["format".into(), format!("--stdin-file-path={file}")];
                return Some(Self { name: "Biome", program, args, dir: dir.to_path_buf() });
            }
            if PRETTIER.contains(&ext.as_str())
                && uses_prettier(dir)
                && let Some(program) = installed(dir, "prettier")
            {
                let args = vec!["--stdin-filepath".into(), file.to_string()];
                return Some(Self { name: "Prettier", program, args, dir: dir.to_path_buf() });
            }
            None
        })
    }

    /// `text` formatted. Blocks until the formatter is done.
    pub fn run(&self, text: &str) -> Result<String, String> {
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .current_dir(&self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| err.to_string())?;
        // From a thread of its own: a formatter that writes before it has
        // read everything would block both sides.
        let mut stdin = child.stdin.take().ok_or("no input")?;
        let input = text.to_string();
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        let output = child.wait_with_output().map_err(|err| err.to_string())?;
        let _ = writer.join();
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            let line = error.lines().map(crate::tasks::clean_line).find(|line| !line.trim().is_empty());
            return Err(line.map_or_else(|| "it failed".into(), |line| line.trim().to_string()));
        }
        let formatted = String::from_utf8(output.stdout).map_err(|_| "its output isn't text".to_string())?;
        // The file keeps its own line endings.
        let formatted = formatted.replace("\r\n", "\n");
        Ok(if text.contains("\r\n") { formatted.replace('\n', "\r\n") } else { formatted })
    }
}

fn uses_prettier(dir: &Path) -> bool {
    let has_config = std::fs::read_dir(dir).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name == ".prettierrc" || name.starts_with(".prettierrc.") || name.starts_with("prettier.config.")
    });
    has_config || {
        let json = read_json(&dir.join("package.json"));
        json.get("prettier").is_some() || depends_on(&json, |package| package == "prettier")
    }
}

/// The edits that turn `old` into `new`, line by line, so that everything
/// that stays the same isn't touched. Lines are the buffer's own (`ropey`
/// also breaks them at a form feed, for example).
pub fn edits_between(old: &str, new: &str) -> Vec<TextEdit> {
    let lines = |text: &str| -> Vec<String> { ropey::Rope::from_str(text).lines().map(|line| line.to_string()).collect() };
    let (old, new) = (lines(old), lines(new));
    let old_refs: Vec<&str> = old.iter().map(String::as_str).collect();
    let new_refs: Vec<&str> = new.iter().map(String::as_str).collect();
    // The last line has no line break, so there's no line after it to end at.
    let position = |line: usize| match old.last() {
        Some(last) if line == old.len() => Position { line: line as u32 - 1, character: last.encode_utf16().count() as u32 },
        _ => Position { line: line as u32, character: 0 },
    };
    similar::TextDiff::from_slices(&old_refs, &new_refs)
        .ops()
        .iter()
        .filter(|op| op.tag() != similar::DiffTag::Equal)
        .map(|op| TextEdit {
            range: Range { start: position(op.old_range().start), end: position(op.old_range().end) },
            new_text: new[op.new_range()].concat(),
        })
        .collect()
}

#[cfg(test)]
#[path = "tests/formatter.rs"]
mod tests;
