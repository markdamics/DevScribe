//! Naive in-memory text search: one file's content in, every match's
//! position out. The caller (the app, which already walks the project tree
//! for the sidebar) is responsible for iterating files — this stays a pure,
//! headlessly-testable function with no filesystem access of its own. Start
//! naive; an index can replace this later if it's ever too slow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// 0-based line number.
    pub line: usize,
    /// 0-based char column of the match's start in the **original line** —
    /// for placing a cursor in the real buffer (`SearchResultSelected`).
    /// Not an offset into `preview` — see `preview_col` for that. A real
    /// project can have a line with hundreds of thousands or millions of
    /// characters (a minified bundle, a huge generated/embedded blob — this
    /// crate's own design mockup is one such file), so `preview` is
    /// deliberately *not* "the whole line" the way `col` still refers to
    /// the whole line; the two used to share one offset back when preview
    /// always was the full line, but that made a single match on a
    /// pathological line render as a text widget with over a million
    /// characters in it — no text-shaping/layout engine handles that
    /// gracefully, GPU-accelerated or not.
    pub col: usize,
    /// A short, render-safe snippet of the line *around* the match — never
    /// the whole line — with leading whitespace kept and trailing
    /// whitespace trimmed. Truncated ends get a `…` marker.
    pub preview: String,
    /// 0-based char column of the match's start **within `preview`**
    /// (distinct from `col` whenever the window doesn't start at the
    /// original line's own start — i.e. almost always once a leading `…`
    /// is involved). This is what actually indexes into `preview` for
    /// highlighting; `col` no longer safely does.
    pub preview_col: usize,
    /// The match's length in chars.
    pub len: usize,
    /// The match's byte offset in the whole text.
    pub start: usize,
    /// See [`Match::groups`].
    pub groups: Vec<Option<String>>,
}

/// Chars of context kept on each side of the match within `preview` — small
/// enough that even a worst-case line (all 4-byte UTF-8 chars either side)
/// keeps `preview` at a few hundred bytes, not a few hundred thousand.
const PREVIEW_CONTEXT_CHARS: usize = 60;

/// How a query is matched. The default is what the in-file find uses: plain
/// text, any case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SearchOptions {
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
}

enum Pattern {
    Text { needle: Vec<u8>, match_case: bool, whole_word: bool },
    Regex(regex::Regex),
}

/// A compiled query.
pub struct Matcher(Pattern);

/// One match: where it is, and what a replacement needs to know about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// 0-based line number.
    pub line: usize,
    /// Byte range within the whole text.
    pub range: std::ops::Range<usize>,
    /// The matched text, then a regex's capture groups.
    pub groups: Vec<Option<String>>,
}

impl Matcher {
    /// `Err` with a one-line reason if `query` is a broken regex.
    pub fn new(query: &str, options: SearchOptions) -> Result<Self, String> {
        if !options.regex {
            let needle = if options.match_case { query.to_string() } else { query.to_ascii_lowercase() };
            return Ok(Self(Pattern::Text {
                needle: needle.into_bytes(),
                match_case: options.match_case,
                whole_word: options.whole_word,
            }));
        }
        // Compiled on its own first, so that an error is about what was
        // typed and an unbalanced `)` can't close the group added below.
        let check = regex::Regex::new(query).map_err(|err| regex_error(&err))?;
        let regex = if options.whole_word || !options.match_case {
            let source = if options.whole_word { format!(r"\b(?:{query})\b") } else { query.to_string() };
            regex::RegexBuilder::new(&source)
                .case_insensitive(!options.match_case)
                .build()
                .map_err(|err| regex_error(&err))?
        } else {
            check
        };
        Ok(Self(Pattern::Regex(regex)))
    }

    /// The first non-empty match at or after byte `from` of `line`.
    fn find_at(&self, line: &str, mut from: usize) -> Option<(std::ops::Range<usize>, Vec<Option<String>>)> {
        match &self.0 {
            Pattern::Text { needle, match_case, whole_word } => loop {
                let haystack = line.as_bytes().get(from..)?;
                let pos = if *match_case { memchr::memmem::find(haystack, needle) } else { find_ascii_ci(haystack, needle) }?;
                let range = from + pos..from + pos + needle.len();
                if !whole_word || is_whole_word(line, &range) {
                    let matched = line[range.clone()].to_string();
                    return Some((range, vec![Some(matched)]));
                }
                from = range.start + line[range.start..].chars().next().map_or(1, char::len_utf8);
            },
            Pattern::Regex(regex) => loop {
                if from > line.len() {
                    return None;
                }
                let captures = regex.captures_at(line, from)?;
                let found = captures.get(0)?;
                if found.is_empty() {
                    from = found.end() + line[found.end()..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                let groups = captures.iter().map(|group| group.map(|g| g.as_str().to_string())).collect();
                return Some((found.range(), groups));
            },
        }
    }

    /// What replaces a match with these `groups`. In a regex search the
    /// template can use `$1`, `${1}`, `${name}` and `$$`; otherwise it's
    /// inserted as it is.
    pub fn expand(&self, template: &str, groups: &[Option<String>]) -> String {
        let Pattern::Regex(regex) = &self.0 else {
            return template.to_string();
        };
        let group = |name: &str| -> String {
            let index = name.parse().ok().or_else(|| regex.capture_names().position(|n| n == Some(name)));
            index.and_then(|i: usize| groups.get(i).cloned().flatten()).unwrap_or_default()
        };
        let mut out = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            if let Some(after) = rest.strip_prefix('$') {
                out.push('$');
                rest = after;
            } else if let Some((name, after)) = rest.strip_prefix('{').and_then(|r| r.split_once('}')) {
                out.push_str(&group(name));
                rest = after;
            } else {
                // Digits only: `$1st` is group 1 followed by "st".
                let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
                if end == 0 {
                    out.push('$');
                } else {
                    out.push_str(&group(&rest[..end]));
                    rest = &rest[end..];
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// Every match in `text`, at most `max` of them. Matches never span
    /// lines.
    pub fn find_all(&self, text: &str, max: usize) -> Vec<Match> {
        let mut out = Vec::new();
        self.scan(text, max, |line, line_start, _, range, groups| {
            out.push(Match { line, range: line_start + range.start..line_start + range.end, groups });
        });
        out
    }

    /// [`search_text`] for this query.
    pub fn search(&self, text: &str, max: usize) -> Vec<SearchHit> {
        let mut hits: Vec<SearchHit> = Vec::new();
        // Running `(line, byte, char)` position, so a line with many matches
        // isn't recounted from its start for each of them.
        let mut walked = (0usize, 0usize, 0usize);
        self.scan(text, max, |line_idx, line_start, line, range, groups| {
            if walked.0 != line_idx {
                walked = (line_idx, 0, 0);
            }
            walked.2 += line[walked.1..range.start].chars().count();
            walked.1 = range.start;
            let (preview, preview_col) = windowed_preview(line, range.start, range.len());
            hits.push(SearchHit {
                line: line_idx,
                col: walked.2,
                len: line[range.clone()].chars().count(),
                preview,
                preview_col,
                start: line_start + range.start,
                groups,
            });
        });
        hits
    }

    /// Calls `found(line number, line's byte offset, line, range in line,
    /// groups)` for each match, stopping after `max`.
    fn scan(&self, text: &str, max: usize, mut found: impl FnMut(usize, usize, &str, std::ops::Range<usize>, Vec<Option<String>>)) {
        if max == 0 || matches!(&self.0, Pattern::Text { needle, .. } if needle.is_empty()) {
            return;
        }
        let mut count = 0;
        let mut line_start = 0;
        for (line_idx, raw) in text.split_inclusive('\n').enumerate() {
            let line = raw.strip_suffix('\n').map_or(raw, |l| l.strip_suffix('\r').unwrap_or(l));
            let mut from = 0;
            while let Some((range, groups)) = self.find_at(line, from) {
                from = range.end;
                found(line_idx, line_start, line, range, groups);
                count += 1;
                if count >= max {
                    return;
                }
            }
            line_start += raw.len();
        }
    }
}

/// The last line of a regex error: the ones before it draw an arrow under
/// the pattern, which only works in a terminal.
fn regex_error(err: &regex::Error) -> String {
    let text = err.to_string();
    let last = text.lines().last().unwrap_or("invalid pattern").trim();
    last.strip_prefix("error: ").unwrap_or(last).to_string()
}

fn is_whole_word(line: &str, range: &std::ops::Range<usize>) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let matched = &line[range.clone()];
    // A query that starts or ends with punctuation has no word edge there.
    let edge = |outer: Option<char>, inner: Option<char>| !(outer.is_some_and(word) && inner.is_some_and(word));
    edge(line[..range.start].chars().next_back(), matched.chars().next())
        && edge(line[range.end..].chars().next(), matched.chars().next_back())
}

/// "Files to include" / "files to exclude": comma-separated globs against
/// project-relative paths. A pattern matches at any depth and covers
/// everything under a folder it names, so `tests`, `*.rs` and `src/**/ui`
/// all do what they look like; a leading `/` or `./` ties it to the root.
#[derive(Default)]
pub struct PathFilter {
    include: Option<globset::GlobSet>,
    exclude: Option<globset::GlobSet>,
}

impl PathFilter {
    /// `Err` with a one-line reason for a malformed glob.
    pub fn new(include: &str, exclude: &str) -> Result<Self, String> {
        Ok(Self { include: glob_set(include)?, exclude: glob_set(exclude)? })
    }

    pub fn matches(&self, relative: &std::path::Path) -> bool {
        self.include.as_ref().is_none_or(|set| set.is_match(relative))
            && !self.exclude.as_ref().is_some_and(|set| set.is_match(relative))
    }
}

fn glob_set(patterns: &str) -> Result<Option<globset::GlobSet>, String> {
    let mut set = globset::GlobSetBuilder::new();
    let mut any = false;
    for pattern in split_globs(patterns) {
        let anchored = pattern.strip_prefix("./").or_else(|| pattern.strip_prefix('/'));
        let body = anchored.unwrap_or(pattern).trim_end_matches('/');
        if body.is_empty() {
            continue;
        }
        let prefix = if anchored.is_some() || body.starts_with("**/") { "" } else { "**/" };
        for glob in [format!("{prefix}{body}"), format!("{prefix}{body}/**")] {
            let glob = globset::GlobBuilder::new(&glob)
                .literal_separator(true)
                .build()
                .map_err(|err| format!("{pattern}: {}", err.kind()))?;
            set.add(glob);
        }
        any = true;
    }
    if !any {
        return Ok(None);
    }
    set.build().map(Some).map_err(|err| err.to_string())
}

/// Splits on commas outside `{a,b}`.
fn split_globs(patterns: &str) -> Vec<&str> {
    let mut depth = 0usize;
    patterns
        .split(move |c: char| {
            match c {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            c == ',' && depth == 0
        })
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect()
}

/// Case-insensitive (ASCII-only, to keep byte/char offsets in lockstep)
/// substring search across every line of `text`, stopping once `max_hits`
/// matches have been found.
///
/// `max_hits` isn't just a nicety for a huge project — it bounds the *work*
/// this function does, not merely how many results a caller keeps. Without
/// a cap applied *during* the scan, one large file matched many times would
/// fully materialize every match before a caller's own results cap ever
/// got a chance to apply — a real crash risk, not a hypothetical one,
/// since this runs on every search.
pub fn search_text(text: &str, query: &str, max_hits: usize) -> Vec<SearchHit> {
    Matcher::new(query, SearchOptions::default()).map(|m| m.search(text, max_hits)).unwrap_or_default()
}

/// First offset in `haystack` where `needle` (already ASCII-lowercased)
/// matches under ASCII case folding, or `None`.
///
/// Scans bytes rather than lowercasing a copy of the line first. That copy
/// was the single biggest cost of find-as-you-type: every keystroke
/// allocated and rewrote the entire document, line by line, before looking
/// at any of it — on a multi-megabyte file, per keystroke. Skipping it is
/// also *faster*, not merely leaner, because `memchr2` finds the candidate
/// starts (either case of the needle's first byte) with SIMD.
///
/// Byte-wise matching stays UTF-8-safe: ASCII case folding only ever touches
/// `0x41..=0x5A`, and no UTF-8 continuation byte falls in that range, so a
/// byte-sequence match can only begin on a char boundary — the same property
/// the `to_ascii_lowercase` version relied on to keep byte and char offsets
/// in lockstep.
fn find_ascii_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let first = needle[0];
    let first_upper = first.to_ascii_uppercase();
    let last_start = haystack.len() - needle.len();
    let mut i = 0;
    while i <= last_start {
        i += memchr::memchr2(first, first_upper, &haystack[i..=last_start])?;
        if haystack[i + 1..i + needle.len()]
            .iter()
            .zip(&needle[1..])
            .all(|(h, n)| h.to_ascii_lowercase() == *n)
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Builds a bounded `(preview, preview_col)` around the match at byte
/// offset `match_start`/length `match_len` in `line` — up to
/// `PREVIEW_CONTEXT_CHARS` of context on each side, with a `…` marker
/// wherever a side got cut. Windowing happens in *bytes* first (cheap: no
/// scan of the whole line needed, just nudging two candidate offsets to the
/// nearest valid UTF-8 boundary), which already upper-bounds the resulting
/// char count — a byte-bounded slice can never contain more chars than
/// bytes — so there's no separate char-length pass needed after.
fn windowed_preview(line: &str, match_start: usize, match_len: usize) -> (String, usize) {
    // 4 bytes/char covers every UTF-8 scalar value, so this many bytes of
    // context can never be trimmed down to fewer than `PREVIEW_CONTEXT_CHARS`
    // chars by the boundary-nudging below.
    let context_bytes = PREVIEW_CONTEXT_CHARS * 4;

    let mut window_start = match_start.saturating_sub(context_bytes);
    while window_start < match_start && !line.is_char_boundary(window_start) {
        window_start += 1;
    }
    let mut window_end = (match_start + match_len + context_bytes).min(line.len());
    while window_end < line.len() && !line.is_char_boundary(window_end) {
        window_end += 1;
    }

    let truncated_start = window_start > 0;
    // Trimming trailing whitespace can only move this earlier, never past
    // `window_end`, so it can't undo the truncation check above.
    let slice = line[window_start..window_end].trim_end();
    let truncated_end = window_end < line.len();

    let mut preview = String::with_capacity(slice.len() + 6);
    let mut preview_col = 0;
    if truncated_start {
        preview.push('\u{2026}');
        preview_col += 1;
    }
    preview_col += line[window_start..match_start].chars().count();
    preview.push_str(slice);
    if truncated_end {
        preview.push('\u{2026}');
    }

    (preview, preview_col)
}

#[cfg(test)]
#[path = "tests/search.rs"]
mod tests;
