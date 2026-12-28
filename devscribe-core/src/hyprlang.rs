//! Highlighting for hyprlang, the config format of hyprlock, hypridle and
//! hyprpaper (and of Hyprland itself before Lua). There is no tree-sitter
//! grammar crate for it, and it's simple enough to read line by line.
use crate::syntax::{HighlightKind, Span};

/// Spans covering all of `source`, in order.
pub(crate) fn highlight(source: &str) -> Vec<Span> {
    let mut out = Spans(Vec::new());
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        highlight_line(line, start, &mut out);
        start += line.len();
    }
    out.0
}

struct Spans(Vec<Span>);

impl Spans {
    fn push(&mut self, start: usize, len: usize, kind: HighlightKind) {
        let end = start + len;
        match self.0.last_mut() {
            _ if len == 0 => {}
            Some(last) if last.kind == kind && last.end == start => last.end = end,
            _ => self.0.push(Span { start, end, kind }),
        }
    }
}

fn highlight_line(line: &str, start: usize, out: &mut Spans) {
    let code = &line[..comment_start(line)];
    let indent = code.len() - code.trim_start().len();
    out.push(start, indent, HighlightKind::Default);
    let body = &code[indent..];
    let at = start + indent;
    if let Some(equals) = body.find('=') {
        let kind = if body.starts_with('$') { HighlightKind::Constant } else { HighlightKind::Attribute };
        out.push(at, equals, kind);
        out.push(at + equals, 1, HighlightKind::Punctuation);
        highlight_value(&body[equals + 1..], at + equals + 1, out);
    } else if let Some(brace) = body.find('{') {
        out.push(at, brace, HighlightKind::Type);
        out.push(at + brace, body.len() - brace, HighlightKind::Punctuation);
    } else {
        let kind = if body.trim() == "}" { HighlightKind::Punctuation } else { HighlightKind::Default };
        out.push(at, body.len(), kind);
    }
    out.push(start + code.len(), line.len() - code.len(), HighlightKind::Comment);
}

/// Where the comment starts, or the line's length. `##` is a plain `#`.
fn comment_start(line: &str) -> usize {
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c == '#' && chars.next_if(|(_, next)| *next == '#').is_none() {
            return at;
        }
    }
    line.len()
}

fn highlight_value(value: &str, start: usize, out: &mut Spans) {
    let mut at = 0;
    while let Some(c) = value[at..].chars().next() {
        let rest = &value[at..];
        let word = |from: usize| from + rest[from..].find(|c: char| !(c.is_alphanumeric() || "_-.".contains(c))).unwrap_or(rest.len() - from);
        let (len, kind) = match c {
            '"' => (rest[1..].find('"').map_or(rest.trim_end().len(), |end| end + 2), HighlightKind::String),
            '$' => (word(1), HighlightKind::Constant),
            ',' => (1, HighlightKind::Punctuation),
            c if c.is_alphanumeric() || c == '-' || c == '_' => {
                let len = word(0).max(1);
                let text = &rest[..len];
                if matches!(text, "rgb" | "rgba") && rest[len..].starts_with('(') {
                    (rest.find(')').map_or(len, |end| end + 1), HighlightKind::Number)
                } else if matches!(text, "true" | "false" | "yes" | "no" | "on" | "off") {
                    (len, HighlightKind::Constant)
                } else if text.strip_prefix("0x").is_some_and(|hex| u64::from_str_radix(hex, 16).is_ok()) || is_number(text) {
                    (len, HighlightKind::Number)
                } else {
                    (len, HighlightKind::Default)
                }
            }
            c => (c.len_utf8(), HighlightKind::Default),
        };
        out.push(start + at, len, kind);
        at += len;
    }
}

fn is_number(text: &str) -> bool {
    text.contains(|c: char| c.is_ascii_digit()) && text.trim_start_matches('-').chars().all(|c| c.is_ascii_digit() || c == '.')
}

#[cfg(test)]
#[path = "tests/hyprlang.rs"]
mod tests;
