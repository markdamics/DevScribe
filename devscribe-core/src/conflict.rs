//! Git's merge-conflict markers in a buffer.

/// One conflict, as 0-based line numbers of its markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conflict {
    /// `<<<<<<<`
    pub start: usize,
    /// `|||||||`, with the diff3 and zdiff3 styles.
    pub base: Option<usize>,
    /// `=======`
    pub middle: usize,
    /// `>>>>>>>`
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Ours,
    Theirs,
    Both,
}

impl Conflict {
    /// The lines `resolution` keeps, in order.
    pub fn kept(&self, resolution: Resolution) -> Vec<std::ops::Range<usize>> {
        let ours = self.start + 1..self.base.unwrap_or(self.middle);
        let theirs = self.middle + 1..self.end;
        match resolution {
            Resolution::Ours => vec![ours],
            Resolution::Theirs => vec![theirs],
            Resolution::Both => vec![ours, theirs],
        }
    }
}

/// Every complete conflict among `lines`. A lone `=======` (a Markdown or
/// reST underline) or a marker without its partners isn't one.
pub fn find_conflicts<S: AsRef<str>>(lines: impl Iterator<Item = S>) -> Vec<Conflict> {
    let mut out = Vec::new();
    let mut start = None;
    let mut base = None;
    let mut middle = None;
    for (index, line) in lines.enumerate() {
        let line = line.as_ref().trim_end_matches(['\n', '\r']);
        if is_marker(line, "<<<<<<<") {
            (start, base, middle) = (Some(index), None, None);
        } else if start.is_some() && middle.is_none() && base.is_none() && is_marker(line, "|||||||") {
            base = Some(index);
        } else if start.is_some() && middle.is_none() && line == "=======" {
            middle = Some(index);
        } else if is_marker(line, ">>>>>>>")
            && let (Some(s), Some(m)) = (start, middle)
        {
            out.push(Conflict { start: s, base, middle: m, end: index });
            (start, base, middle) = (None, None, None);
        }
    }
    out
}

/// The marker alone, or followed by a space and a label.
fn is_marker(line: &str, marker: &str) -> bool {
    line.strip_prefix(marker).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_both_marker_styles_and_ignores_strays() {
        let text = "Title\n=======\n<<<<<<< HEAD\na\n=======\nb\nc\n>>>>>>> topic\n<<<<<<< x\n1\n||||||| base\n0\n=======\n>>>>>>> y\n<<<<<<< open\n";
        let found = find_conflicts(text.lines());
        assert_eq!(
            found,
            [Conflict { start: 2, base: None, middle: 4, end: 7 }, Conflict { start: 8, base: Some(10), middle: 12, end: 13 }]
        );
        assert_eq!(found[0].kept(Resolution::Both), [3..4, 5..7]);
        assert_eq!(found[1].kept(Resolution::Ours), vec![9..10; 1]);
        assert_eq!(found[1].kept(Resolution::Theirs), vec![13..13; 1]);
    }
}
