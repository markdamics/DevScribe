use ropey::Rope;

use crate::atomic_write::{self, Durability};
use crate::encoding::{self, Encoding};

/// A buffer's line-ending convention — for the status bar's EOL indicator
/// (roadmap item 9). `open` never normalizes line endings (see
/// `next_char_index`'s own doc comment on why CRLF is kept verbatim), so
/// this is purely a read/convert affordance layered on top, not something
/// the buffer tracks as separate state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    CrLf,
    /// The buffer has both `\n` and `\r\n` line terminators — common right
    /// after pasting content from elsewhere, or opening a file another
    /// tool already left inconsistent. Shown as-is rather than silently
    /// picked one way, so converting via `Document::convert_eol` is an
    /// explicit choice, not a guess.
    Mixed,
}

impl Eol {
    pub fn label(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::CrLf => "CRLF",
            Eol::Mixed => "Mixed",
        }
    }
}

/// A single open file's text buffer. Positions are `(line, column)` in
/// `char`s, matching `ropey`'s indexing; byte offsets are derived on demand
/// rather than stored, since `Rope` makes that conversion cheap.
#[derive(Debug, Clone)]
pub struct Document {
    text: Rope,
    path: Option<std::path::PathBuf>,
    dirty: bool,
    encoding: Encoding,
    /// The user picked `encoding`, so rereading the file mustn't guess again.
    encoding_chosen: bool,
}

impl Document {
    pub fn empty() -> Self {
        Self {
            text: Rope::new(),
            path: None,
            dirty: false,
            encoding: Encoding::Utf8,
            encoding_chosen: false,
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(contents: &str) -> Self {
        Self {
            text: Rope::from_str(contents),
            path: None,
            dirty: false,
            encoding: Encoding::Utf8,
            encoding_chosen: false,
        }
    }

    /// Opens a text file in whatever encoding it appears to be in.
    pub fn open(path: impl Into<std::path::PathBuf>) -> std::io::Result<Self> {
        Self::open_with_default(path, None)
    }

    /// `open` for a project whose `.editorconfig` names a `charset`. That
    /// only decides what the file's own bytes leave undecided.
    pub fn open_with_default(path: impl Into<std::path::PathBuf>, charset: Option<Encoding>) -> std::io::Result<Self> {
        let path = path.into();
        let bytes = std::fs::read(&path)?;
        let (is_ascii, is_empty) = (bytes.is_ascii(), bytes.is_empty());
        let legacy = match charset {
            Some(charset @ Encoding::Legacy(_)) => charset.decode(&bytes).map(|text| (text.into_owned(), charset)),
            _ => None,
        };
        let (text, mut encoding) = encoding::decode_detected(bytes)?;
        if let Some(charset) = charset
            && (is_empty || (is_ascii && matches!(charset, Encoding::Legacy(_))))
        {
            encoding = charset;
        }
        let (text, encoding) = match (encoding, legacy) {
            (Encoding::Legacy(_), Some(legacy)) => legacy,
            (encoding, _) => (text, encoding),
        };
        Ok(Self { text: Rope::from_str(&text), path: Some(path), dirty: false, encoding, encoding_chosen: false })
    }

    /// Opens a file in an encoding the user picked.
    pub fn open_as(path: impl Into<std::path::PathBuf>, encoding: Encoding) -> std::io::Result<Self> {
        let path = path.into();
        let bytes = std::fs::read(&path)?;
        let text = encoding.decode(&bytes).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, format!("the file isn't valid {}", encoding.label()))
        })?;
        Ok(Self { text: Rope::from_str(&text), path: Some(path), dirty: false, encoding, encoding_chosen: true })
    }

    /// This document's file as it is on disk now. Sticks to this document's
    /// encoding unless the file was clearly converted to another one: a
    /// guess can come out differently once the text has been edited.
    pub fn reread(&self) -> std::io::Result<Self> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "document has no path"))?;
        let detected = Self::open(&path)?;
        let keep = self.encoding_chosen
            || (matches!(self.encoding, Encoding::Legacy(_))
                && (matches!(detected.encoding, Encoding::Legacy(_)) || detected.text.len_bytes() == detected.text.len_chars()));
        if !keep || detected.encoding == self.encoding {
            return Ok(Self { encoding_chosen: self.encoding_chosen, ..detected });
        }
        match Self::open_as(path, self.encoding) {
            Ok(document) => Ok(Self { encoding_chosen: self.encoding_chosen, ..document }),
            Err(_) => Ok(detected),
        }
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Changes what the next `save` writes, without touching the text.
    pub fn set_encoding(&mut self, encoding: Encoding) {
        self.encoding = encoding;
        self.encoding_chosen = true;
    }

    /// Takes over `other`'s encoding: undo restores whole documents, and the
    /// encoding isn't part of what it steps through.
    pub fn copy_encoding(&mut self, other: &Self) {
        self.encoding = other.encoding;
        self.encoding_chosen = other.encoding_chosen;
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    /// Writes the buffer back to `path()`, clearing the dirty flag on
    /// success. Errors (no path, permission denied, etc.) leave the buffer
    /// untouched — the caller decides how to surface that. The file is
    /// replaced in one step (`atomic_write`), so a failed save leaves the
    /// previous version on disk intact too.
    pub fn save(&mut self) -> std::io::Result<()> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "document has no path"))?;
        if self.encoding == Encoding::Utf8 {
            atomic_write::write_with(path, Durability::Synced, |out| self.text.write_to(out))?;
        } else {
            let bytes = self.encoding.encode(&self.text.to_string()).map_err(|c| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("{} has no \u{201c}{c}\u{201d}. Pick UTF-8 in the status bar to keep it.", self.encoding.label()),
                )
            })?;
            atomic_write::write(path, Durability::Synced, &bytes)?;
        }
        self.dirty = false;
        Ok(())
    }

    pub fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    /// Repoints this document at `path` without touching its buffer —
    /// used after a filesystem rename so a subsequent `save()` writes to the
    /// new location instead of the (now nonexistent) old one.
    pub fn set_path(&mut self, path: std::path::PathBuf) {
        self.path = Some(path);
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Overrides the dirty flag without touching the buffer.
    ///
    /// For undo/redo, which restores a whole `Document` snapshot — including
    /// the `dirty` it carried when it was taken. That flag can predate a
    /// save, in which case restoring it verbatim claims a buffer matching
    /// nothing on disk is unmodified. See `EditorState::undo`.
    pub fn set_dirty(&mut self, dirty: bool) {
        self.dirty = dirty;
    }

    pub fn line_count(&self) -> usize {
        self.text.len_lines()
    }

    /// Insert `text` at the given char index, marking the document dirty.
    pub fn insert(&mut self, char_idx: usize, text: &str) {
        self.text.insert(char_idx, text);
        self.dirty = true;
    }

    /// Remove the `char_range` (start..end, in chars), marking the document dirty.
    pub fn remove(&mut self, char_range: std::ops::Range<usize>) {
        self.text.remove(char_range);
        self.dirty = true;
    }

    /// The char index one position after `idx`, treating a `\r\n` pair as a
    /// single indivisible position. Clamped to the document's end.
    ///
    /// The cursor must never land *between* the `\r` and the `\n`:
    /// `line_len_chars` excludes both, so `char_index` clamps such a position
    /// straight back onto the `\r` — which means a naive `idx + 1` leaves the
    /// caret unable to cross the line ending at all, bouncing between the two
    /// forever. `open` reads files verbatim (no line-ending normalization),
    /// so CRLF buffers are ordinary, not exotic.
    pub fn next_char_index(&self, idx: usize) -> usize {
        let len = self.text.len_chars();
        if idx >= len {
            return len;
        }
        let next = idx + 1;
        if self.text.char(idx) == '\r' && next < len && self.text.char(next) == '\n' {
            next + 1
        } else {
            next
        }
    }

    /// The char index one position before `idx` — the mirror of
    /// `next_char_index`, CRLF-atomic for the same reason.
    pub fn prev_char_index(&self, idx: usize) -> usize {
        let idx = idx.min(self.text.len_chars());
        if idx == 0 {
            return 0;
        }
        let prev = idx - 1;
        if self.text.char(prev) == '\n' && prev > 0 && self.text.char(prev - 1) == '\r' {
            prev - 1
        } else {
            prev
        }
    }

    /// Number of chars on `line`, excluding its trailing line terminator
    /// (`\n` or `\r\n`). Out-of-range lines clamp to the last line.
    pub fn line_len_chars(&self, line: usize) -> usize {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let slice = self.text.line(line);
        let mut len = slice.len_chars();
        if len > 0 && slice.char(len - 1) == '\n' {
            len -= 1;
            if len > 0 && slice.char(len - 1) == '\r' {
                len -= 1;
            }
        }
        len
    }

    /// The text of `line`, excluding its trailing line terminator.
    ///
    /// A real project can hold lines with hundreds of thousands of chars
    /// (a minified bundle, a generated blob) — anything rendering only a
    /// prefix of the line should reach for `line_text_capped` instead of
    /// materializing the whole thing.
    pub fn line_text(&self, line: usize) -> String {
        self.line_text_capped(line, usize::MAX)
    }

    /// The first `max_chars` chars of `line`, excluding its trailing line
    /// terminator. Identical to `line_text` for ordinary lines; the point is
    /// pathological ones, where materializing the full line allocates
    /// megabytes per call. The editor canvas cannot show more columns than
    /// fit its width (there is no horizontal scrolling), so it asks only for
    /// what it will actually draw.
    pub fn line_text_capped(&self, line: usize, max_chars: usize) -> String {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let len = self.line_len_chars(line).min(max_chars);
        let start = self.text.line_to_char(line);
        self.text.slice(start..start + len).to_string()
    }

    /// The `col`-th char of `line`, or `None` at or past the line's end (its
    /// terminator excluded, same as `line_len_chars`).
    ///
    /// O(log n) and allocation-free — for scanning a line *in place* (e.g.
    /// double-click word expansion) rather than materializing it, which on a
    /// pathological line is megabytes per call. Same motivation as
    /// `line_text_capped`, for the callers that don't want a prefix either.
    pub fn line_char(&self, line: usize, col: usize) -> Option<char> {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        if col >= self.line_len_chars(line) {
            return None;
        }
        Some(self.text.char(self.text.line_to_char(line) + col))
    }

    /// Converts a `(line, col)` position (both clamped to valid ranges) into
    /// an absolute char index.
    pub fn char_index(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let col = col.min(self.line_len_chars(line));
        self.text.line_to_char(line) + col
    }

    /// Converts an absolute char index (clamped to the document's length)
    /// into a `(line, col)` position.
    pub fn line_col(&self, char_idx: usize) -> (usize, usize) {
        let char_idx = char_idx.min(self.text.len_chars());
        let line = self.text.char_to_line(char_idx);
        let col = char_idx - self.text.line_to_char(line);
        (line, col)
    }

    /// The char range of `line` including its trailing line terminator, so
    /// removing it deletes the line as a whole rather than leaving a blank
    /// one behind. If `line` is the last line and has no terminator of its
    /// own (the common case: files don't end with a blank line), the range
    /// extends to the document's end instead of past it.
    pub fn line_char_range_with_terminator(&self, line: usize) -> std::ops::Range<usize> {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let start = self.text.line_to_char(line);
        let end = if line + 1 < self.text.len_lines() {
            self.text.line_to_char(line + 1)
        } else {
            self.text.len_chars()
        };
        start..end
    }

    /// Scans every line terminator in the buffer to classify it as `Lf`,
    /// `CrLf`, or `Mixed` — an empty buffer, or one with no line terminator
    /// at all (a single unterminated line), reads as `Lf`, matching every
    /// other editor's default for "nothing to detect yet".
    pub fn detect_eol(&self) -> Eol {
        let mut saw_lf = false;
        let mut saw_crlf = false;
        for line in self.text.lines() {
            let len = line.len_chars();
            if len == 0 {
                continue;
            }
            if line.char(len - 1) != '\n' {
                continue;
            }
            if len >= 2 && line.char(len - 2) == '\r' {
                saw_crlf = true;
            } else {
                saw_lf = true;
            }
            if saw_lf && saw_crlf {
                return Eol::Mixed;
            }
        }
        if saw_crlf { Eol::CrLf } else { Eol::Lf }
    }

    /// Rewrites every line terminator in the buffer to `target`, as one
    /// dirtying edit — the status bar EOL picker's "convert" action.
    /// Rebuilds the whole buffer rather than patching terminators in place:
    /// same "reparse/rebuild the whole thing rather than track incremental
    /// edits" simplification the rest of this app leans on (see e.g.
    /// `syntax`'s own module doc), and a line-ending conversion touches
    /// every line anyway, so there's no cheaper partial update to make.
    pub fn convert_eol(&mut self, target: Eol) {
        let normalized = self.text.to_string().replace("\r\n", "\n");
        let converted = match target {
            Eol::Lf | Eol::Mixed => normalized,
            Eol::CrLf => normalized.replace('\n', "\r\n"),
        };
        self.text = Rope::from_str(&converted);
        self.dirty = true;
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::empty()
    }
}

#[cfg(test)]
#[path = "tests/document.rs"]
mod tests;
