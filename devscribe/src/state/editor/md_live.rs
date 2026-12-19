//! Live Markdown styling for the edit view: which parts of the source are
//! bold, italic, code and so on, and how tall each line is drawn (headings
//! are bigger). The syntax itself (`##`, `**`) stays visible.
//!
//! Parsed straight from the buffer rather than read off the tree-sitter
//! spans: those only settle in the background after typing, and row heights
//! can't lag behind the text.

use std::cell::RefCell;

use super::md_format::parse_list_marker;
use super::*;

/// Row heights are counted in these: 20 to a normal row. Integers, so the
/// running totals in `editor_canvas::row_offsets` never drift.
pub const ROW_UNITS: u32 = 20;

/// Above this many bytes a file is shown as plain highlighted source, since
/// the whole text is reparsed on every edit.
const MAX_LIVE_BYTES: usize = 1024 * 1024;

/// The furthest a wrapped line's continuation rows are indented, in chars.
const MAX_HANG: usize = 40;

/// How one buffer line is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineShape {
    /// Height of each visual row, in `ROW_UNITS`ths of a normal one. The
    /// text is scaled by the same factor.
    pub units: u32,
    /// Columns the rows after the first are indented by under word wrap, so
    /// a list item's text lines up with itself.
    pub hang: usize,
}

impl Default for LineShape {
    fn default() -> Self {
        Self { units: ROW_UNITS, hang: 0 }
    }
}

impl LineShape {
    pub fn scale(self) -> f32 {
        self.units as f32 / ROW_UNITS as f32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdRole {
    Text,
    /// Syntax: `##`, `**`, backticks, `](url)`, fences, table pipes.
    Marker,
    /// A list bullet, number or task box.
    Bullet,
    Heading,
    /// The inside of an inline code span.
    Code,
    CodeBlock,
    Link,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MdStyle {
    pub role: MdRole,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
}

impl MdStyle {
    const fn plain(role: MdRole) -> Self {
        Self { role, bold: false, italic: false, strike: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MdSpan {
    pub start: usize,
    pub end: usize,
    pub style: MdStyle,
}

/// The whole buffer's live styling. The default (empty) value means "not
/// Markdown": every line has the default shape.
#[derive(Debug, Default)]
pub struct MdLive {
    /// One per buffer line.
    shapes: Vec<LineShape>,
    /// Document-ordered byte ranges covering the whole text without gaps.
    pub spans: Vec<MdSpan>,
    /// Whether any line is taller than normal.
    pub scaled: bool,
    /// The widest enlarged line, in normal-sized columns. Other lines are
    /// covered by `EditorState::max_line_chars`.
    pub max_cols: usize,
}

impl MdLive {
    pub fn shape(&self, line: usize) -> LineShape {
        self.shapes.get(line).copied().unwrap_or_default()
    }

    pub fn parse(document: &Document) -> Self {
        let rope = document.text();
        if rope.len_bytes() > MAX_LIVE_BYTES {
            return Self::default();
        }
        let source = rope.to_string();
        let mut shapes: Vec<LineShape> = rope
            .lines()
            .map(|line| LineShape { hang: hang_of(&std::borrow::Cow::from(line)), ..LineShape::default() })
            .collect();
        let mut max_cols = 0;
        let spans = parse_spans(&source, |byte, level| {
            let units = heading_units(level);
            let line = rope.byte_to_line(byte);
            if units != ROW_UNITS && let Some(shape) = shapes.get_mut(line) {
                *shape = LineShape { units, hang: 0 };
                let cols = (document.line_len_chars(line) as f32 * shape.scale()).ceil() as usize;
                max_cols = max_cols.max(cols.min(MAX_RENDERED_LINE_CHARS));
            }
        });
        let scaled = shapes.iter().any(|shape| shape.units != ROW_UNITS);
        Self { shapes, spans, scaled, max_cols }
    }
}

fn heading_units(level: u8) -> u32 {
    match level {
        1 => 32,
        2 => 27,
        3 => 23,
        _ => ROW_UNITS,
    }
}

/// Where `line`'s own text starts, past its indent, `>`s and list marker.
fn hang_of(line: &str) -> usize {
    let lead = line.chars().take_while(|c| matches!(c, ' ' | '\t' | '>')).count();
    // Everything counted is ASCII, so `lead` is a byte offset too.
    let marker = parse_list_marker(&line[lead..]).map_or(0, |(_, len)| len);
    (lead + marker).min(MAX_HANG)
}

/// The length of a `---` front matter block opening `source`, which isn't
/// Markdown: a `#` in it is a YAML comment.
fn front_matter_len(source: &str) -> usize {
    let mut pos = 0;
    for (i, line) in source.split_inclusive('\n').enumerate() {
        let is_fence = line.trim_end() == "---";
        if i == 0 && !is_fence {
            return 0;
        }
        pos += line.len();
        if i > 0 && is_fence {
            return pos;
        }
    }
    0
}

/// Accumulates contiguous spans, merging equal neighbours.
struct Painter {
    spans: Vec<MdSpan>,
    pos: usize,
}

impl Painter {
    fn paint_to(&mut self, end: usize, style: MdStyle) {
        if end <= self.pos {
            return;
        }
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.end = end,
            _ => self.spans.push(MdSpan { start: self.pos, end, style }),
        }
        self.pos = end;
    }
}

/// One open element.
struct Open {
    style: MdStyle,
    /// Where a list item starts: the syntax right there is its bullet.
    item_start: Option<usize>,
}

/// Splits `source` into styled spans, reporting each `#` heading's byte
/// offset and level. Whatever the parser doesn't report as content is
/// syntax, so it's painted as a marker.
fn parse_spans(source: &str, mut on_heading: impl FnMut(usize, u8)) -> Vec<MdSpan> {
    use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag};

    let base = front_matter_len(source);
    let mut painter = Painter { spans: Vec::new(), pos: 0 };
    painter.paint_to(base, MdStyle::plain(MdRole::Marker));

    let mut open: Vec<Open> = Vec::new();
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;

    for (event, range) in Parser::new_ext(&source[base..], options).into_offset_iter() {
        let (start, end) = (range.start + base, range.end + base);
        let current = open.last().map_or(MdStyle::plain(MdRole::Text), |o| o.style);
        let gap = gap_style(open.last(), painter.pos);
        match event {
            Event::Start(tag) => {
                painter.paint_to(start, gap);
                let mut style = current;
                let mut item_start = None;
                match tag {
                    Tag::Heading { level, .. } => {
                        // Underlined headings keep their size: typing `-`
                        // under a paragraph makes one for a moment, and the
                        // page would jump. `===` has no such second meaning.
                        let atx = source[start..end].trim_start().starts_with('#');
                        if atx {
                            on_heading(start, level as u8);
                        }
                        if atx || level == HeadingLevel::H1 {
                            style = MdStyle { role: MdRole::Heading, bold: true, ..style };
                        }
                    }
                    Tag::Strong => style.bold = true,
                    Tag::Emphasis => style.italic = true,
                    Tag::Strikethrough => style.strike = true,
                    Tag::Link { .. } | Tag::Image { .. } => style.role = MdRole::Link,
                    Tag::CodeBlock(_) => style = MdStyle::plain(MdRole::CodeBlock),
                    Tag::TableHead => style.bold = true,
                    Tag::Item => item_start = Some(painter.pos),
                    _ => {}
                }
                open.push(Open { style, item_start });
            }
            Event::End(_) => {
                painter.paint_to(end, gap);
                open.pop();
            }
            Event::Code(_) => {
                painter.paint_to(start, gap);
                let text = &source[start..end];
                let ticks = text.bytes().take_while(|&b| b == b'`').count().min(text.len() / 2);
                let marker = gap_style(None, 0);
                painter.paint_to(start + ticks, marker);
                painter.paint_to(end - ticks, MdStyle { role: MdRole::Code, ..current });
                painter.paint_to(end, marker);
            }
            Event::TaskListMarker(_) => {
                painter.paint_to(start, gap);
                painter.paint_to(end, MdStyle::plain(MdRole::Bullet));
            }
            Event::Rule => {
                painter.paint_to(start, gap);
                painter.paint_to(end, MdStyle::plain(MdRole::Marker));
            }
            _ => {
                painter.paint_to(start, gap);
                painter.paint_to(end, current);
            }
        }
    }
    painter.paint_to(source.len(), MdStyle::plain(MdRole::Marker));
    painter.spans
}

/// The style of syntax sitting directly inside `open`, from byte `pos`.
fn gap_style(open: Option<&Open>, pos: usize) -> MdStyle {
    match open {
        Some(o) if o.item_start == Some(pos) => MdStyle::plain(MdRole::Bullet),
        // `##` matches the weight of its heading.
        Some(o) if o.style.role == MdRole::Heading => MdStyle { bold: true, ..MdStyle::plain(MdRole::Marker) },
        _ => MdStyle::plain(MdRole::Marker),
    }
}

/// `EditorState`'s cached `MdLive`.
#[derive(Default)]
pub(super) struct MdLiveCache(RefCell<Option<(u64, Rc<MdLive>)>>);

impl EditorState {
    /// The buffer's live Markdown styling (empty for other languages),
    /// reparsed when the text has changed since the last call.
    pub fn md_live(&self) -> Rc<MdLive> {
        // By path too, for `.mdx`, which has no grammar wired up.
        if self.language != Some(syntax::Language::Markdown) && !is_markdown_path(&self.path) {
            return Rc::new(MdLive::default());
        }
        let mut cache = self.md_live_cache.0.borrow_mut();
        // `edit_seq`, not `revision`: undo rewinds that one, so the same
        // number can stand for two different texts.
        match cache.as_ref() {
            Some((seq, live)) if *seq == self.edit_seq => live.clone(),
            _ => {
                let live = Rc::new(MdLive::parse(&self.document));
                *cache = Some((self.edit_seq, live.clone()));
                live
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(text: &str) -> MdLive {
        MdLive::parse(&Document::from_str(text))
    }

    /// The style of the first occurrence of `needle`, which must sit inside
    /// one span.
    fn style_of(text: &str, needle: &str) -> MdStyle {
        let at = text.find(needle).unwrap();
        let live = live(text);
        let span = live.spans.iter().find(|s| s.start <= at && at < s.end).unwrap();
        assert!(at + needle.len() <= span.end, "{needle:?} is split across spans in {text:?}: {:?}", live.spans);
        span.style
    }

    #[test]
    fn inline_styles_apply_to_the_text_and_mute_the_syntax() {
        let text = "a **bold** b *it* c ~~gone~~ d ***both*** `co de` [label](http://x)\n";
        assert_eq!(style_of(text, "bold"), MdStyle { bold: true, ..MdStyle::plain(MdRole::Text) });
        assert_eq!(style_of(text, "it"), MdStyle { italic: true, ..MdStyle::plain(MdRole::Text) });
        assert_eq!(style_of(text, "gone"), MdStyle { strike: true, ..MdStyle::plain(MdRole::Text) });
        assert_eq!(style_of(text, "both"), MdStyle { bold: true, italic: true, ..MdStyle::plain(MdRole::Text) });
        assert_eq!(style_of(text, "co de").role, MdRole::Code);
        assert_eq!(style_of(text, "label").role, MdRole::Link);
        for syntax in ["**", "~~", "`", "](http://x)"] {
            assert_eq!(style_of(text, syntax), MdStyle::plain(MdRole::Marker), "{syntax}");
        }
        assert_eq!(style_of(text, "a "), MdStyle::plain(MdRole::Text));
    }

    #[test]
    fn only_hash_headings_grow() {
        let live_ = live("# One\n## Two\n### Three\n#### Four\ntext\n-\nTop\n===\n");
        let units: Vec<u32> = (0..9).map(|line| live_.shape(line).units).collect();
        assert_eq!(units, [32, 27, 23, 20, 20, 20, 20, 20, 20]);
        assert!(live_.scaled);
        assert_eq!(live_.max_cols, 11, "`### Three` at 1.15x");
        assert_eq!(style_of("#### Four\n", "Four"), MdStyle { bold: true, ..MdStyle::plain(MdRole::Heading) });
        assert_eq!(style_of("text\n-\n", "text"), MdStyle::plain(MdRole::Text), "mid-typing a list");
    }

    #[test]
    fn hashes_in_code_and_front_matter_are_not_headings() {
        let text = "---\n# yaml\n---\n```sh\n# shell\n```\n# Real\n";
        let parsed = live(text);
        assert_eq!((0..7).filter(|&l| parsed.shape(l).units != ROW_UNITS).collect::<Vec<_>>(), [6]);
        assert_eq!(style_of(text, "# shell").role, MdRole::CodeBlock);
        assert_eq!(style_of(text, "# yaml").role, MdRole::Marker);
    }

    #[test]
    fn list_markers_stand_out_and_set_the_hang() {
        let text = "- one\n  - two\n- [ ] task\n12. num\n> quote\nplain\n";
        let parsed = live(text);
        assert_eq!((0..6).map(|l| parsed.shape(l).hang).collect::<Vec<_>>(), [2, 4, 6, 4, 2, 0]);
        assert_eq!(style_of(text, "- one".split('o').next().unwrap()).role, MdRole::Bullet);
        assert_eq!(style_of(text, "[ ]").role, MdRole::Bullet);
        assert_eq!(style_of(text, "12.").role, MdRole::Bullet);
        assert_eq!(style_of(text, ">").role, MdRole::Marker);
        for word in ["one", "two", "task", "num", "quote", "plain"] {
            assert_eq!(style_of(text, word).role, MdRole::Text, "{word}");
        }
    }

    #[test]
    fn spans_cover_everything_on_char_boundaries() {
        for text in [
            "",
            "\n\n",
            "# Árvíztűrő **tükör** `fúró`\r\n- 日本 *語* ~~é~~\r\n\r\n> > - `` a`b ``\n",
            "| a | **b** |\n|---|---|\n| `x` | é |\n\n[ref]: http://x\n<b>é</b> &amp; \\* ![i](u)\n",
            "`unclosed **é\n\n```\nopen fence é",
            "---\nnot: closed é",
            "- a\n\n  ```\n  é\n  ```\n- \n1. **é\n   é** b\n",
        ] {
            let mut pos = 0;
            for span in live(text).spans {
                assert_eq!(span.start, pos, "{text:?}");
                assert!(span.end > span.start && text.is_char_boundary(span.end), "{text:?}");
                pos = span.end;
            }
            assert_eq!(pos, text.len(), "{text:?}");
        }
    }

    #[test]
    fn huge_files_stay_plain() {
        let parsed = live(&"# x\n".repeat(MAX_LIVE_BYTES / 4 + 1));
        assert!(!parsed.scaled && parsed.spans.is_empty());
    }

    #[test]
    fn the_cache_follows_edits_through_undo() {
        let mut editor = EditorState::new(Document::from_str("x\n"), PathBuf::from("note.md"));
        assert!(!editor.md_live().scaled);
        assert!(Rc::ptr_eq(&editor.md_live(), &editor.md_live()), "unchanged text isn't reparsed");
        editor.insert_text("# ");
        assert!(editor.md_live().scaled);
        editor.undo();
        // The same number of edits as before the undo, with other text.
        editor.insert_text("a ");
        assert!(!editor.md_live().scaled);

        let code = EditorState::new(Document::from_str("# x\n"), PathBuf::from("x.py"));
        assert!(!code.md_live().scaled);
    }

    #[test]
    fn scrolling_accounts_for_tall_headings() {
        let font_size = 13.0;
        let mut editor = EditorState::new(Document::from_str(&"# x\n".repeat(50)), PathBuf::from("note.md"));
        editor.viewport_height = 300.0;
        for word_wrap in [false, true] {
            let last_top = row_top_in(&editor, font_size, word_wrap, 49, 0);
            assert!(last_top > editor_canvas::line_top(49, font_size) * 1.5);
            let (_, max_y) = max_scroll(&editor, font_size, word_wrap);
            assert!(max_y + 300.0 > last_top + editor_canvas::line_height_px(font_size) * 1.6, "the last line is reachable");
        }
    }
}
