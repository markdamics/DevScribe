//! HTML and JSX tags in a text that may be half typed: which ones belong
//! together, for closing a tag automatically and renaming a pair at once.
//! A small scanner of its own, since a syntax tree of the text *before* a
//! keystroke can't answer for the text after it.
use std::ops::Range;

/// Longer texts are left alone, as they're scanned on a keystroke.
pub const MAX_SCAN_CHARS: usize = 400_000;

/// Elements that never have a closing tag in HTML.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Html,
    Xml,
    /// Tags mixed into JavaScript, where `<` can also mean "less than" or
    /// start a type argument.
    Jsx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open,
    Close,
    SelfClosing,
}

/// Positions are indices into the scanned chars.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Tag {
    name: Range<usize>,
    kind: Kind,
    /// Just past the `>`.
    end: usize,
}

pub fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')
}

fn find(text: &[char], from: usize, what: &str) -> Option<usize> {
    let what: Vec<char> = what.chars().collect();
    (from..text.len().saturating_sub(what.len() - 1)).find(|&i| text[i..].starts_with(&what))
}

/// The char after the string that starts at `at`, if it ends.
fn skip_string(text: &[char], at: usize, escapes: bool) -> Option<usize> {
    let quote = text[at];
    let mut i = at + 1;
    while i < text.len() {
        if escapes && text[i] == '\\' {
            i += 1;
        } else if text[i] == quote {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// The char after the `{...}` that starts at `at`, if it ends.
fn skip_braces(text: &[char], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = at;
    while i < text.len() {
        match text[i] {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            '"' | '\'' | '`' => {
                i = skip_string(text, i, true)?;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The end of the tag whose attributes start at `i`, and whether it closes
/// itself. `None` if it isn't a complete tag.
fn tag_end(text: &[char], mut i: usize, syntax: Syntax) -> Option<(usize, bool)> {
    while i < text.len() {
        match text[i] {
            '>' => return Some((i + 1, text[i - 1] == '/')),
            '<' => return None,
            '"' | '\'' => i = skip_string(text, i, false)?,
            '{' if syntax == Syntax::Jsx => i = skip_braces(text, i)?,
            // `<T,>(x: T) => x` and `a <b; c>` aren't tags.
            ',' | ';' | '(' | ')' if syntax == Syntax::Jsx => return None,
            _ => i += 1,
        }
    }
    None
}

fn scan(text: &[char], syntax: Syntax) -> Vec<Tag> {
    let mut tags = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text[i] != '<' {
            i += 1;
            continue;
        }
        if syntax != Syntax::Jsx && text[i..].starts_with(&['<', '!', '-', '-']) {
            i = find(text, i + 4, "-->").map_or(text.len(), |end| end + 3);
            continue;
        }
        let closing = text.get(i + 1) == Some(&'/');
        // `Array<Item>` and `call<Item>()` are types.
        let is_type = syntax == Syntax::Jsx && !closing && i > 0 && (text[i - 1].is_alphanumeric() || matches!(text[i - 1], '_' | '$' | ')'));
        let start = i + 1 + usize::from(closing);
        let mut end = start;
        while end < text.len() && is_name_char(text[end]) {
            end += 1;
        }
        let named = end > start && text[start].is_alphabetic();
        let fragment = syntax == Syntax::Jsx && end == start && text.get(end) == Some(&'>');
        if is_type || !(named || fragment) {
            i += 1;
            continue;
        }
        let Some((tag_end, closes_itself)) = tag_end(text, end, syntax) else {
            i = end;
            continue;
        };
        let name: String = text[start..end].iter().collect::<String>().to_ascii_lowercase();
        let kind = if closing {
            Kind::Close
        } else if closes_itself || (syntax == Syntax::Html && VOID.contains(&name.as_str())) {
            Kind::SelfClosing
        } else {
            Kind::Open
        };
        tags.push(Tag { name: start..end, kind, end: tag_end });
        i = tag_end;
        // What's inside these isn't markup.
        if syntax == Syntax::Html && kind == Kind::Open && matches!(name.as_str(), "script" | "style") {
            let mut from = i;
            i = loop {
                match find(text, from, "</") {
                    None => break text.len(),
                    Some(at) if text[at + 2..].iter().take(name.len()).collect::<String>().eq_ignore_ascii_case(&name) => break at,
                    Some(at) => from = at + 2,
                }
            };
        }
    }
    tags
}

/// The index of each tag's other half.
fn pairs(text: &[char], tags: &[Tag], syntax: Syntax) -> Vec<Option<usize>> {
    let same = |a: &Tag, b: &Tag| {
        let (a, b) = (&text[a.name.clone()], &text[b.name.clone()]);
        if syntax == Syntax::Html {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.eq_ignore_ascii_case(b))
        } else {
            a == b
        }
    };
    let mut partner = vec![None; tags.len()];
    let mut open: Vec<usize> = Vec::new();
    for (i, tag) in tags.iter().enumerate() {
        match tag.kind {
            Kind::Open => open.push(i),
            Kind::Close => {
                // Tags in between were never closed.
                if let Some(at) = open.iter().rposition(|&o| same(&tags[o], tag)) {
                    partner[open[at]] = Some(i);
                    partner[i] = Some(open[at]);
                    open.truncate(at);
                }
            }
            Kind::SelfClosing => {}
        }
    }
    partner
}

/// The closing tag to add after the `>` just typed before `at`, if it ends
/// an opening tag that isn't closed anywhere.
pub fn closing_tag(text: &str, at: usize, syntax: Syntax) -> Option<String> {
    let text: Vec<char> = text.chars().collect();
    let tags = scan(&text, syntax);
    let this = tags.iter().position(|tag| tag.end == at && tag.kind == Kind::Open)?;
    let name = &text[tags[this].name.clone()];
    // A pair further out can take over this tag's closing one, so any
    // unclosed tag of the same name counts.
    let unclosed = pairs(&text, &tags, syntax)
        .iter()
        .zip(&tags)
        .any(|(partner, tag)| partner.is_none() && tag.kind == Kind::Open && text[tag.name.clone()] == *name);
    unclosed.then(|| format!("</{}>", name.iter().collect::<String>()))
}

/// The tag name `at` is in or next to, and the same name in its other half.
pub fn linked_names(text: &str, at: usize, syntax: Syntax) -> Option<(Range<usize>, Range<usize>)> {
    let text: Vec<char> = text.chars().collect();
    let tags = scan(&text, syntax);
    let this = tags.iter().position(|tag| tag.name.start <= at && at <= tag.name.end)?;
    let other = pairs(&text, &tags, syntax)[this]?;
    Some((tags[this].name.clone(), tags[other].name.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` marks the cursor.
    fn split(marked: &str) -> (String, usize) {
        (marked.replacen('|', "", 1), marked.chars().position(|c| c == '|').unwrap())
    }

    fn closes(marked: &str, syntax: Syntax) -> Option<String> {
        let (text, at) = split(marked);
        closing_tag(&text, at, syntax)
    }

    #[test]
    fn closes_only_what_needs_closing() {
        assert_eq!(closes("<div>|", Syntax::Html).as_deref(), Some("</div>"));
        assert_eq!(closes("<div class=\"a > b\">|", Syntax::Html).as_deref(), Some("</div>"));
        assert_eq!(closes("<div><div>|</div>", Syntax::Html).as_deref(), Some("</div>"));
        for done in ["<div>|</div>", "<br>|", "<br/>|", "</div>|", "a >|", "<!-- <b>| -->", "<script>a <b>| c</script>"] {
            assert_eq!(closes(done, Syntax::Html), None, "{done}");
        }
        assert_eq!(closes("<br>|", Syntax::Xml).as_deref(), Some("</br>"));
    }

    #[test]
    fn jsx_tells_tags_from_types_and_comparisons() {
        let jsx = |marked| closes(marked, Syntax::Jsx);
        assert_eq!(jsx("return <Card.Item onClick={() => a > \"}\"}>|").as_deref(), Some("</Card.Item>"));
        assert_eq!(jsx("return <>|").as_deref(), Some("</>"));
        for not_a_tag in ["useState<string>|", "const f = <T,>|", "if (a <b && c()>|", "() =>|", "a < b >|", "<Item />|"] {
            assert_eq!(jsx(not_a_tag), None, "{not_a_tag}");
        }
    }

    #[test]
    fn links_a_name_with_its_other_half() {
        let link = |marked: &str| {
            let (text, at) = split(marked);
            linked_names(&text, at, Syntax::Html)
        };
        assert_eq!(link("<di|v><div></div></div>"), Some((1..4, 18..21)));
        assert_eq!(link("<div><div></div></div|>"), Some((18..21, 1..4)));
        assert_eq!(link("<div><p></di|v>"), Some((10..13, 1..4)));
        assert_eq!(link("<div>te|xt</div>"), None);
        assert_eq!(link("<di|v>"), None);
    }
}
