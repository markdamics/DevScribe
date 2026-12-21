//! `.editorconfig` (<https://editorconfig.org>): the indentation, line ending,
//! encoding and whitespace rules a project sets for its files.
use std::path::Path;

use crate::document::Eol;
use crate::encoding::Encoding;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndentStyle {
    Space,
    Tab,
}

/// What applies to one file. `None` means the project doesn't say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditorConfig {
    pub indent_style: Option<IndentStyle>,
    /// Columns per indent level.
    pub indent_size: Option<u8>,
    pub end_of_line: Option<Eol>,
    pub charset: Option<Encoding>,
    pub trim_trailing_whitespace: Option<bool>,
    pub insert_final_newline: Option<bool>,
}

impl EditorConfig {
    /// The rules for `path`, from every `.editorconfig` between it and the
    /// nearest one marked `root = true`. Closer files win.
    pub fn for_path(path: &Path) -> Self {
        let mut files = Vec::new();
        for dir in path.ancestors().skip(1) {
            if let Ok(text) = std::fs::read_to_string(dir.join(".editorconfig")) {
                let is_root = is_root(&text);
                files.push((dir, text));
                if is_root {
                    break;
                }
            }
        }
        let mut raw = Raw::default();
        for (dir, text) in files.iter().rev() {
            if let Ok(relative) = path.strip_prefix(dir) {
                raw.apply(text, relative);
            }
        }
        raw.resolve()
    }
}

/// The properties as written, before `indent_size = tab` and friends are
/// worked out.
#[derive(Default)]
struct Raw(std::collections::HashMap<String, String>);

impl Raw {
    fn apply(&mut self, text: &str, relative: &Path) {
        let mut active = false;
        for line in text.lines() {
            match parse_line(line) {
                Some(Line::Section(glob)) => active = section_matches(glob, relative),
                Some(Line::Pair(key, value)) if active => {
                    self.0.insert(key.to_ascii_lowercase(), value.to_ascii_lowercase());
                }
                _ => {}
            }
        }
    }

    fn resolve(&self) -> EditorConfig {
        let get = |key: &str| self.0.get(key).map(String::as_str).filter(|v| *v != "unset");
        let flag = |key: &str| get(key).and_then(|v| v.parse::<bool>().ok());
        let size = |key: &str| get(key).and_then(|v| v.parse::<u8>().ok()).filter(|n| (1..=16).contains(n));
        EditorConfig {
            indent_style: match get("indent_style") {
                Some("tab") => Some(IndentStyle::Tab),
                Some("space") => Some(IndentStyle::Space),
                _ => None,
            },
            // `indent_size = tab` means "whatever `tab_width` is", and a
            // `tab_width` alone sizes tab-indented files.
            indent_size: size("indent_size").or_else(|| size("tab_width")),
            end_of_line: match get("end_of_line") {
                Some("lf") => Some(Eol::Lf),
                Some("crlf") => Some(Eol::CrLf),
                _ => None,
            },
            charset: match get("charset") {
                Some("utf-8") => Some(Encoding::Utf8),
                Some("utf-8-bom") => Some(Encoding::Utf8Bom),
                Some("utf-16le") => Some(Encoding::Utf16Le),
                Some("utf-16be") => Some(Encoding::Utf16Be),
                Some("latin1") => Some(Encoding::Legacy(encoding_rs::WINDOWS_1252)),
                _ => None,
            },
            trim_trailing_whitespace: flag("trim_trailing_whitespace"),
            insert_final_newline: flag("insert_final_newline"),
        }
    }
}

enum Line<'a> {
    Section(&'a str),
    Pair(&'a str, &'a str),
}

fn parse_line(line: &str) -> Option<Line<'_>> {
    let line = line.trim().trim_start_matches('\u{feff}');
    if line.starts_with(['#', ';']) {
        return None;
    }
    if let Some(glob) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
        return Some(Line::Section(glob));
    }
    let (key, value) = line.split_once('=')?;
    Some(Line::Pair(key.trim(), value.trim()))
}

/// `root = true` only counts above the first section.
fn is_root(text: &str) -> bool {
    text.lines()
        .filter_map(parse_line)
        .take_while(|line| !matches!(line, Line::Section(_)))
        .any(|line| matches!(line, Line::Pair(key, value) if key.eq_ignore_ascii_case("root") && value.eq_ignore_ascii_case("true")))
}

fn section_matches(glob: &str, relative: &Path) -> bool {
    let path = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
    // Without a slash the pattern matches file names at any depth.
    let (prefix, body) = match glob.strip_prefix('/') {
        Some(rest) => ("", rest),
        None if glob.contains('/') => ("", glob),
        None => ("(?:.*/)?", glob),
    };
    regex::Regex::new(&format!("^{prefix}{}$", glob_to_regex(body))).is_ok_and(|regex| regex.is_match(&path))
}

/// EditorConfig's own glob dialect, in which `**` crosses folders wherever
/// it stands and `{1..9}` is a range of numbers.
fn glob_to_regex(glob: &str) -> String {
    let mut out = String::new();
    let mut rest = glob;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        rest = after;
        match c {
            '/' if after.starts_with("**/") => {
                out.push_str("/(?:.*/)?");
                rest = &after[3..];
            }
            '*' if after.starts_with('*') => {
                out.push_str(".*");
                rest = after.trim_start_matches('*');
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '\\' => {
                let escaped = after.chars().next().unwrap_or('\\');
                out.push_str(&regex::escape(&escaped.to_string()));
                rest = after.get(escaped.len_utf8()..).unwrap_or("");
            }
            '[' => match after.split_once(']') {
                Some((set, tail)) if !set.is_empty() && !set.contains('/') => {
                    let (negate, set) = match set.strip_prefix('!') {
                        Some(set) => ("^", set),
                        None => ("", set),
                    };
                    let set = set.replace('\\', r"\\").replace('[', r"\[").replace('^', r"\^").replace('&', r"\&").replace('~', r"\~");
                    out.push_str(&format!("[{negate}{set}]"));
                    rest = tail;
                }
                _ => out.push_str(r"\["),
            },
            '{' => match closing_brace(after) {
                Some(end) => {
                    let body = &after[..end];
                    rest = &after[end + 1..];
                    let choices = split_choices(body);
                    if let Some(numbers) = number_range(body) {
                        out.push_str(&format!("(?:{numbers})"));
                    } else if choices.len() > 1 {
                        let choices: Vec<String> = choices.into_iter().map(glob_to_regex).collect();
                        out.push_str(&format!("(?:{})", choices.join("|")));
                    } else {
                        out.push_str(&format!(r"\{{{}\}}", glob_to_regex(body)));
                    }
                }
                None => out.push_str(r"\{"),
            },
            c => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    out
}

/// Where the `}` for an already consumed `{` is.
fn closing_brace(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(at),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Splits on the commas that aren't inside nested braces.
fn split_choices(body: &str) -> Vec<&str> {
    let mut depth = 0usize;
    body.split(move |c: char| {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        c == ',' && depth == 0
    })
    .collect()
}

/// `1..3` as `1|2|3`. Absurdly long ranges are treated as plain text.
fn number_range(body: &str) -> Option<String> {
    let (low, high) = body.split_once("..")?;
    let (low, high): (i64, i64) = (low.parse().ok()?, high.parse().ok()?);
    let (low, high) = (low.min(high), low.max(high));
    (high.saturating_sub(low) <= 1000).then(|| (low..=high).map(|n| n.to_string()).collect::<Vec<_>>().join("|"))
}

#[cfg(test)]
#[path = "tests/editorconfig.rs"]
mod tests;
