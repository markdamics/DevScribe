//! A rendered preview for the currently open `.md`/`.markdown` file, using
//! iced's own `widget::markdown` renderer (headings, lists, code blocks,
//! links, ...) restyled from this app's `Palette` instead of iced's built-in
//! `Theme` — every other widget in the app already sources its colors the
//! same way. Distinct from `json_view.rs`'s tree in shape, but the same
//! idea: a read-only rendering of the buffer that defaults over the plain
//! `code_area`, with an "Edit as Text" escape hatch back to it.
use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::text::{LineHeight, Wrapping};
use iced::widget::{
    button, checkbox, column, container, image, markdown, mouse_area, rich_text, row, rule, scrollable, span, stack, text, Space,
};
use iced::{mouse, Alignment, Border, Color, ContentFit, Element, Font, Length, Padding};
use std::cell::Cell;
use std::path::Path;

use crate::color::color;
use crate::fonts;
use crate::state::{
    self, layout_marker_with, resolve_local_markdown_path, shields_badge, EditorState, LayoutMarker, MarkdownCodeHighlights, MarkdownHeading, MarkdownTable, Message, Pane,
    MARKDOWN_PREVIEW_ZOOM_MAX, MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_STEP,
};
use crate::widgets;

/// Mirrors `json_view.rs::edit_button` — same affordance, its own message
/// variant since Markdown's text-mode flag is independent of JSON's.
fn edit_button(pane: Pane, p: Palette) -> Element<'static, Message> {
    badge_button("Edit as Text", Message::MarkdownToggleTextMode { pane }, p)
}

/// The table-of-contents panel's expand/collapse toggle, same affordance as
/// `edit_button` one spot over in the badge row.
fn toc_button(pane: Pane, open: bool, p: Palette) -> Element<'static, Message> {
    badge_button(if open { "Hide Outline" } else { "Outline" }, Message::MarkdownToggleToc { pane }, p)
}

/// Copies the document's raw Markdown source to the clipboard — iced's
/// `rich_text`-backed preview renderer has no click-drag text selection (see
/// `Message::CopyText`'s own doc comment), so this is the preview's own
/// "copyable" affordance rather than a selection-then-Ctrl+C flow.
fn copy_button(raw_text: String, p: Palette) -> Element<'static, Message> {
    badge_button("Copy", Message::CopyText(raw_text), p)
}

fn badge_button(label: &'static str, on_press: Message, p: Palette) -> Element<'static, Message> {
    button(
        text(label)
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(12.0))
            .color(color(p.text_muted)),
    )
    .padding([4.0, 10.0])
    .on_press(on_press)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered {
                Some(color(p.surface_raised).into())
            } else {
                None
            },
            border: Border {
                color: color(p.border_hairline),
                width: 1.0,
                radius: 3.0.into(),
            },
            ..button::Style::default()
        }
    })
    .into()
}

/// A `-`/`+` stepper for `State::markdown_preview_zoom`, right in the
/// preview's own header — the Settings panel's "Markdown Preview Zoom" row
/// (`settings_panel::controls::markdown_zoom_row`) drives the same
/// `Message::SetMarkdownPreviewZoom`, just further away. Compact (no
/// boxed value between the buttons, unlike Settings' `stepper_row`) since
/// this has to share a single header row with PREVIEW/Outline/Edit.
fn zoom_control(zoom: f32, p: Palette) -> Element<'static, Message> {
    row![
        zoom_step_button(
            "\u{2212}",
            Message::SetMarkdownPreviewZoom(
                (zoom - MARKDOWN_PREVIEW_ZOOM_STEP).clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX)
            ),
            p,
        ),
        text(format!("{:.0}%", zoom * 100.0))
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(12.0))
            .color(color(p.text_muted))
            .width(Length::Fixed(36.0))
            .align_x(Alignment::Center),
        zoom_step_button(
            "+",
            Message::SetMarkdownPreviewZoom(
                (zoom + MARKDOWN_PREVIEW_ZOOM_STEP).clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX)
            ),
            p,
        ),
    ]
    .spacing(2.0)
    .align_y(Alignment::Center)
    .into()
}

fn zoom_step_button(label: &'static str, on_press: Message, p: Palette) -> Element<'static, Message> {
    button(
        text(label)
            .font(fonts::mono(Weight::Bold))
            .size(crate::text_scale::px(12.0))
            .color(color(p.text_muted)),
    )
    .padding([2.0, 8.0])
    .on_press(on_press)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered {
                Some(color(p.surface_raised).into())
            } else {
                None
            },
            border: Border {
                color: color(p.border_hairline),
                width: 1.0,
                radius: 3.0.into(),
            },
            ..button::Style::default()
        }
    })
    .into()
}

/// The table-of-contents panel itself: one row per heading, indented by
/// level, each a link to its own `#slug` — routed through the same
/// `Message::OpenMarkdownLink` (and so the same `handle_markdown_link`
/// anchor-resolution/scroll) an in-document `[text](#heading)` link would
/// use, rather than a separate scroll-only message.
fn toc_panel<'a>(pane: Pane, headings: &'a [MarkdownHeading], p: Palette) -> Element<'a, Message> {
    let entries = headings.iter().map(|heading| {
        button(
            text(heading.text.as_str())
                .font(fonts::sans(Weight::Normal))
                .size(crate::text_scale::px(12.0))
                .color(color(p.text_muted)),
        )
        .padding(Padding { top: 3.0, right: 6.0, bottom: 3.0, left: 6.0 + f32::from(heading.level - 1) * 10.0 })
        .width(Length::Fill)
        .on_press(Message::OpenMarkdownLink { pane, url: format!("#{}", heading.slug) })
        .style(move |_theme, status| button::Style {
            background: (status == button::Status::Hovered).then(|| color(p.surface_hover).into()),
            text_color: color(p.text_muted),
            ..button::Style::default()
        })
        .into()
    });

    scrollable(column(entries).width(Length::Fill).padding([8.0, 4.0]))
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .width(Length::Fixed(200.0))
        .height(Length::Fill)
        .into()
}

/// What the preview's own widgets emit, before `view` maps them into app
/// `Message`s (that's where the destination pane becomes known).
#[derive(Debug, Clone)]
enum PreviewMsg {
    Link(markdown::Uri),
    Copy(String),
    /// The Nth task checkbox in document order was clicked.
    Task(usize),
}

/// Prose font: the system's proportional sans-serif, the way GitHub (and
/// every other rendered-Markdown view) sets body text. The rest of the app
/// is all JetBrains Mono, but a whole document of monospace prose is the
/// single biggest reason the preview read like a terminal dump rather than
/// a rendered page. Code (inline and fenced) stays monospace.
const fn prose(weight: Weight) -> Font {
    Font { weight, ..Font::DEFAULT }
}

/// GitHub's body line height (`line-height: 1.5`) — iced's default 1.3
/// packs lines noticeably tighter.
const PROSE_LINE_HEIGHT: LineHeight = LineHeight::Relative(1.5);
/// GitHub's code-block line height (`1.45`).
const CODE_LINE_HEIGHT: LineHeight = LineHeight::Relative(1.45);

/// The readable column's width at 100% zoom — GitHub's article body tops
/// out around 980px minus padding; past that, lines get too long to read.
const CONTENT_MAX_WIDTH: f32 = 880.0;

/// A tint of the body text over the canvas — how GitHub derives its code
/// and table-stripe backgrounds (a translucent gray over the page), so they
/// stay subtle in both light and dark themes.
fn tint(p: Palette, amount: f32) -> Color {
    crate::color::mix(p.text_body, amount, p.bg_canvas)
}

fn is_dark(p: Palette) -> bool {
    let c = p.bg_canvas;
    0.299 * c.r + 0.587 * c.g + 0.114 * c.b < 0.5
}

/// Colors/fonts for iced's markdown renderer, sourced from this app's own
/// `Palette` rather than `iced::Theme` — built by hand (not the crate's
/// `Style::from_palette`, which converts iced's own unrelated `theme::Palette`
/// type of the same name) so it matches the rest of the app's styling.
fn style(p: Palette, text_size: f32) -> markdown::Style {
    markdown::Style {
        font: prose(Weight::Normal),
        inline_code_highlight: markdown::Highlight {
            background: tint(p, 0.12).into(),
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 6.0.into() },
        },
        inline_code_padding: Padding { top: 0.0, right: text_size * 0.3, bottom: 0.0, left: text_size * 0.3 },
        inline_code_color: color(p.text_strong),
        inline_code_font: fonts::mono(Weight::Normal),
        code_block_font: fonts::mono(Weight::Normal),
        link_color: color(p.accent_solid),
    }
}

/// GitHub's heading/code scale relative to body text, replacing iced's
/// (2.0/1.75/1.5/1.25/1/1, code 0.75): `h1 2em, h2 1.5em, h3 1.25em,
/// h4 1em, h5 .875em, h6 .85em`, code `85%`, `16px` block spacing.
fn settings(text_size: f32, p: Palette) -> markdown::Settings {
    let mut s = markdown::Settings::with_text_size(text_size, style(p, text_size));
    s.h1_size = (text_size * 2.0).into();
    s.h2_size = (text_size * 1.5).into();
    s.h3_size = (text_size * 1.25).into();
    s.h4_size = text_size.into();
    s.h5_size = (text_size * 0.875).into();
    s.h6_size = (text_size * 0.85).into();
    s.code_size = (text_size * 0.85).into();
    s.spacing = text_size.into();
    s
}

/// The preview's block structure once `LayoutMarker`s are folded in: plain
/// Markdown items, centered regions, and HTML tables of cells.
enum Node<'a> {
    Item(&'a markdown::Item),
    Center(Vec<Node<'a>>),
    Table(Vec<Vec<LayoutCell<'a>>>),
}

struct LayoutCell<'a> {
    center: bool,
    colspan: u16,
    nodes: Vec<Node<'a>>,
}

/// What `layout_nodes` is collecting — decides which markers end it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Root,
    Center,
    Cell,
}

type Tagged<'a, I> = std::iter::Peekable<I>;

/// Folds `items` (paired with their `LayoutMarker`, if any) into `Node`s
/// until the marker that closes `ctx`. Tolerant of sloppy HTML: a stray
/// closing marker is skipped at the root; inside a region or cell, any
/// table-structure marker ends it without being consumed, so the enclosing
/// table sees it. The root always consumes, so this never stalls.
fn layout_nodes<'a, I>(items: &mut Tagged<'a, I>, ctx: Ctx) -> Vec<Node<'a>>
where
    I: Iterator<Item = (&'a markdown::Item, Option<LayoutMarker>)>,
{
    let mut out = Vec::new();
    while let Some(&(item, marker)) = items.peek() {
        match marker {
            None => {
                items.next();
                out.push(Node::Item(item));
            }
            Some(LayoutMarker::CenterStart) => {
                items.next();
                out.push(Node::Center(layout_nodes(items, Ctx::Center)));
            }
            Some(LayoutMarker::CenterEnd) => {
                items.next();
                if ctx == Ctx::Center {
                    return out;
                }
            }
            Some(LayoutMarker::TableStart) => {
                items.next();
                out.push(layout_table_nodes(items));
            }
            Some(other) => {
                if ctx == Ctx::Root {
                    items.next();
                } else {
                    if ctx == Ctx::Cell && other == LayoutMarker::CellEnd {
                        items.next();
                    }
                    return out;
                }
            }
        }
    }
    out
}

/// A table's rows of cells, up to its `TableEnd`. Content sitting outside
/// any `<td>` gets a cell of its own rather than being dropped.
fn layout_table_nodes<'a, I>(items: &mut Tagged<'a, I>) -> Node<'a>
where
    I: Iterator<Item = (&'a markdown::Item, Option<LayoutMarker>)>,
{
    let mut rows: Vec<Vec<LayoutCell<'a>>> = Vec::new();
    while let Some(&(_, marker)) = items.peek() {
        match marker {
            Some(LayoutMarker::RowStart) => {
                items.next();
                rows.push(Vec::new());
            }
            Some(LayoutMarker::RowEnd | LayoutMarker::CellEnd) => {
                items.next();
            }
            Some(LayoutMarker::TableEnd) => {
                items.next();
                break;
            }
            Some(LayoutMarker::CellStart { center, colspan }) => {
                items.next();
                let nodes = layout_nodes(items, Ctx::Cell);
                if rows.is_empty() {
                    rows.push(Vec::new());
                }
                rows.last_mut().expect("just ensured").push(LayoutCell { center, colspan, nodes });
            }
            _ => {
                let nodes = layout_nodes(items, Ctx::Cell);
                if nodes.is_empty() {
                    // Only reachable on a marker `layout_nodes` won't take
                    // in a cell; skip it so the loop always progresses.
                    items.next();
                    continue;
                }
                if rows.is_empty() {
                    rows.push(Vec::new());
                }
                rows.last_mut().expect("just ensured").push(LayoutCell { center: false, colspan: 1, nodes });
            }
        }
    }
    rows.retain(|row| !row.is_empty());
    Node::Table(rows)
}

/// How preview text breaks: at word boundaries, and inside a word only when
/// one alone is wider than the pane (a long URL, a hash, a path) — so no
/// line is ever wider than the preview and nothing needs scrolling sideways.
const PREVIEW_WRAPPING: Wrapping = Wrapping::WordOrGlyph;

/// A `markdown::Viewer` styled after GitHub's rendered Markdown: prose in a
/// proportional font, semibold headings with an underline rule under
/// `h1`/`h2`, code blocks highlighted with the editor's own tree-sitter
/// grammars and theme colors (plus a Copy button), bordered and striped
/// tables, muted blockquotes with a side bar, depth-aware list markers, and
/// real local images. Every block stays within the pane's width: iced's
/// defaults put code blocks and tables in horizontal scrollables and break
/// text only at spaces.
struct PreviewViewer<'a> {
    p: Palette,
    /// The previewed file's own directory — `None` for a buffer with no
    /// real path yet (an untitled scratch file), in which case every image
    /// falls back to the alt-text placeholder, same as an unresolvable one.
    base_dir: Option<&'a Path>,
    /// `State::markdown_preview_zoom` — images render at
    /// `IMAGE_BASE_WIDTH * zoom` (clamped down to whatever room the pane
    /// actually has), same multiplier `view` already applies to text size.
    zoom: f32,
    /// `EditorState::markdown_tables` — every table's cells, in document
    /// order. iced keeps `markdown::Row`'s cells private, so `table` below
    /// lays each table out from these instead, matched up by `next_table`.
    tables: &'a [MarkdownTable],
    /// How many `table` calls this render has made so far — the index of
    /// the next table in `tables`. The renderer visits items in document
    /// order, the same order `markdown_tables` collected them in.
    next_table: Cell<usize>,
    /// `EditorState::markdown_code` — tree-sitter-highlighted code blocks.
    code: &'a MarkdownCodeHighlights,
    /// How many blockquotes enclose what's being rendered right now (iced
    /// builds child elements eagerly, inside the parent's call), so
    /// paragraphs inside a quote can take GitHub's muted quote color.
    quote_depth: Cell<u32>,
    /// Same idea for list nesting: picks the bullet glyph (• ◦ ▪).
    list_depth: Cell<u32>,
    /// How many centered regions (`<div align="center">`, a centered
    /// `<td>`) enclose what's being rendered; see `with_centering`.
    center_depth: Cell<u32>,
    /// How many task checkboxes this render has drawn so far — the next
    /// one's index into `EditorState::markdown_tasks`, which a click
    /// toggles.
    next_task: Cell<usize>,
}

/// A local image's width at 100% zoom, before the pane's own available
/// width (via normal layout clamping) or `PreviewViewer::zoom` scale it.
const IMAGE_BASE_WIDTH: f32 = 640.0;

impl<'a> PreviewViewer<'a> {
    /// Prose width: the full column normally, but only the text's own width
    /// inside a centered region, which `render_nodes` then centers as a
    /// box. A `Fill`-wide centered `rich_text` draws its glyphs shifted by
    /// half the unused width, but iced 0.14 doesn't apply that shift to the
    /// link-hover underline or link hit-testing (both use the widget's left
    /// edge), so they landed left of the words. At `Shrink` there's no
    /// unused width, so all three agree; multi-line text still centers each
    /// line within the widest one.
    fn text_width(&self) -> Length {
        if self.centered() { Length::Shrink } else { Length::Fill }
    }

    fn text_align(&self) -> text::Alignment {
        if self.centered() { text::Alignment::Center } else { text::Alignment::Default }
    }

    fn text_color(&self) -> Color {
        if self.quote_depth.get() > 0 { color(self.p.text_muted) } else { color(self.p.text_body) }
    }

    /// Runs `f` one level deeper in `depth`, restoring it afterwards.
    fn nested<T>(depth: &Cell<u32>, f: impl FnOnce() -> T) -> T {
        depth.set(depth.get() + 1);
        let out = f();
        depth.set(depth.get() - 1);
        out
    }

    /// A list item's body: its blocks, spaced tighter than top-level ones.
    fn list_item_body(&self, settings: markdown::Settings, items: &'a [markdown::Item]) -> Element<'a, PreviewMsg> {
        Self::nested(&self.list_depth, || {
            self.blocks(markdown::Settings { spacing: settings.spacing * 0.5, ..settings }, items)
        })
    }

    /// One list: `marker(i, bullet)` on the left of each item, GitHub's
    /// `2em` indent and `.25em` between items.
    fn list(
        &self,
        settings: markdown::Settings,
        bullets: &'a [markdown::Bullet],
        marker_width: f32,
        marker: impl Fn(usize, &markdown::Bullet) -> Element<'a, PreviewMsg>,
    ) -> Element<'a, PreviewMsg> {
        let rows: Vec<Element<'a, PreviewMsg>> = bullets
            .iter()
            .enumerate()
            .map(|(i, bullet)| {
                let (markdown::Bullet::Point { items } | markdown::Bullet::Task { items, .. }) = bullet;
                row![
                    container(marker(i, bullet)).width(Length::Fixed(marker_width)).align_x(Alignment::End),
                    self.list_item_body(settings, items),
                ]
                .spacing(settings.text_size.0 * 0.5)
                .into()
            })
            .collect();
        column(rows)
            .spacing(settings.text_size.0 * 0.25)
            .padding(Padding { left: (settings.text_size.0 * 2.0 - marker_width).max(0.0), ..Padding::ZERO })
            .into()
    }

    /// A task-list checkbox, styled from the palette (iced's default uses
    /// its own theme's colors), vertically centered on the first line.
    fn task_box(&self, settings: markdown::Settings, done: bool) -> Element<'a, PreviewMsg> {
        let p = self.p;
        let index = self.next_task.get();
        self.next_task.set(index + 1);
        let check = checkbox(done)
            .size(settings.text_size.0 * 0.9)
            .on_toggle(move |_| PreviewMsg::Task(index))
            .style(move |_theme, status| {
                let hovered = matches!(status, checkbox::Status::Hovered { .. });
                checkbox::Style {
                    background: if done { color(p.accent_solid).into() } else { color(p.bg_canvas).into() },
                    icon_color: color(p.accent_on),
                    border: Border {
                        color: if done || hovered { color(p.accent_solid) } else { color(p.border_strong) },
                        width: if hovered { 1.5 } else { 1.0 },
                        radius: 3.0.into(),
                    },
                    text_color: None,
                }
            });
        container(check)
        .center_y(PROSE_LINE_HEIGHT.to_absolute(settings.text_size))
        .into()
    }

    fn marker_text(&self, settings: markdown::Settings, label: String) -> Element<'a, PreviewMsg> {
        text(label)
            .font(prose(Weight::Normal))
            .size(settings.text_size)
            .line_height(PROSE_LINE_HEIGHT)
            .color(color(self.p.text_muted))
            .into()
    }

    /// A code block's lines: the editor's own highlighting when the fence
    /// names a language it knows; otherwise iced's (Base16 Ocean, a dark
    /// scheme) on dark themes, or plain text on light ones where Ocean's
    /// pale colors would wash out.
    fn code_lines(
        &self,
        settings: markdown::Settings,
        language: Option<&'a str>,
        code: &'a str,
        lines: &'a [markdown::Text],
    ) -> Vec<Element<'a, PreviewMsg>> {
        let p = self.p;
        let line = |spans: Vec<text::Span<'a, PreviewMsg>>| -> Element<'a, PreviewMsg> {
            rich_text(spans)
                .font(settings.style.code_block_font)
                .size(settings.code_size)
                .line_height(CODE_LINE_HEIGHT)
                .color(color(p.syntax_text))
                .wrapping(PREVIEW_WRAPPING)
                .width(Length::Fill)
                .into()
        };
        // An empty line still needs a line's height.
        let or_blank = |spans: Vec<text::Span<'a, PreviewMsg>>| if spans.is_empty() { vec![span(" ")] } else { spans };

        if let Some(highlighted) = self.code.get(&(language.map(str::to_owned), code.to_owned())) {
            return highlighted
                .iter()
                .map(|runs| {
                    line(or_blank(
                        runs.iter()
                            .map(|(t, kind)| span(t.as_str()).color(crate::ui::editor_canvas::highlight_color(*kind, p)))
                            .collect(),
                    ))
                })
                .collect();
        }
        if is_dark(p) && language.is_some() {
            return lines
                .iter()
                .map(|l| {
                    rich_text(l.spans(settings.style))
                        .on_link_click(PreviewMsg::Link)
                        .font(settings.style.code_block_font)
                        .size(settings.code_size)
                        .line_height(CODE_LINE_HEIGHT)
                        .wrapping(PREVIEW_WRAPPING)
                        .width(Length::Fill)
                        .into()
                })
                .collect();
        }
        code.strip_suffix('\n')
            .unwrap_or(code)
            .split('\n')
            .map(|l| line(or_blank(if l.is_empty() { Vec::new() } else { vec![span(l.trim_end_matches('\r'))] })))
            .collect()
    }

    fn local_image(&self, url: &str) -> Option<std::path::PathBuf> {
        self.base_dir.and_then(|dir| resolve_local_markdown_path(dir, url))
    }

    /// Makes `content` clickable when the image sat inside a link
    /// (`[![alt](img)](target)`), as badges almost always do.
    fn linked(content: Element<'a, PreviewMsg>, link: Option<markdown::Uri>) -> Element<'a, PreviewMsg> {
        match link {
            Some(url) => mouse_area(content).on_press(PreviewMsg::Link(url)).interaction(mouse::Interaction::Pointer).into(),
            None => content,
        }
    }

    /// An image that flows inline, side by side with its neighbors (see
    /// `blocks`): a shields.io badge drawn natively from its URL, at
    /// GitHub's 20px badge height, or else a small chip with the alt text.
    fn inline_image(
        &self,
        settings: markdown::Settings,
        url: &str,
        alt: &[text::Span<'static, markdown::Uri>],
    ) -> Element<'a, PreviewMsg> {
        let p = self.p;
        let z = settings.text_size.0 / 16.0;
        let link = image_link(alt);
        let alt_text: String = alt.iter().map(|s| s.text.as_ref()).collect::<String>().trim().to_owned();

        let content: Element<'a, PreviewMsg> = if let Some(badge) = shields_badge(url) {
            let half = |label: String, bg: Color| -> Element<'a, PreviewMsg> {
                let luminance = 0.299 * bg.r + 0.587 * bg.g + 0.114 * bg.b;
                container(
                    text(label)
                        .font(prose(Weight::Normal))
                        .size(11.0 * z)
                        .color(if luminance > 0.7 { Color::from_rgb8(0x33, 0x33, 0x33) } else { Color::WHITE }),
                )
                .padding([0.0, 6.0 * z])
                .height(Length::Fixed(20.0 * z))
                .center_y(Length::Fixed(20.0 * z))
                .style(move |_theme| container::Style { background: Some(bg.into()), ..container::Style::default() })
                .into()
            };
            let (r, g, b) = badge.color;
            let mut pill = row![];
            if let Some(label) = badge.label {
                pill = pill.push(half(label, Color::from_rgb8(0x55, 0x55, 0x55)));
            }
            pill = pill.push(half(badge.message, Color::from_rgb8(r, g, b)));
            let radius = if badge.rounded { 3.0 * z } else { 0.0 };
            // Clip the halves to the rounded outline.
            container(pill)
                .clip(true)
                .style(move |_theme| container::Style {
                    border: Border { color: Color::TRANSPARENT, width: 0.0, radius: radius.into() },
                    ..container::Style::default()
                })
                .into()
        } else {
            let label = if alt_text.is_empty() {
                url.rsplit('/').next().unwrap_or(url).to_owned()
            } else {
                alt_text
            };
            container(text(label).font(prose(Weight::Normal)).size(12.0 * z).color(color(p.text_muted)))
                .padding([2.0 * z, 6.0 * z])
                .style(move |_theme| container::Style {
                    background: Some(tint(p, 0.06).into()),
                    border: Border { color: color(p.border_hairline), width: 1.0, radius: 3.0.into() },
                    ..container::Style::default()
                })
                .into()
        };
        Self::linked(content, link)
    }

    /// `items` as a column of blocks, like `markdown::view_with`, plus the
    /// layout GitHub gets from raw HTML: `LayoutMarker`s become centered
    /// regions and side-by-side table cells (`layout_tree`), and runs of
    /// consecutive inline images (badge rows) flow side by side and wrap.
    fn blocks(&self, settings: markdown::Settings, items: &'a [markdown::Item]) -> Element<'a, PreviewMsg> {
        let mut tagged = items.iter().map(|item| (item, layout_marker_with(item, settings.style))).peekable();
        self.render_nodes(settings, layout_nodes(&mut tagged, Ctx::Root))
    }

    fn centered(&self) -> bool {
        self.center_depth.get() > 0
    }

    /// Runs `f` with centering switched on (one level deeper) or off
    /// entirely (a left-aligned table cell inside a centered region).
    fn with_centering<T>(&self, on: bool, f: impl FnOnce() -> T) -> T {
        let prev = self.center_depth.get();
        self.center_depth.set(if on { prev + 1 } else { 0 });
        let out = f();
        self.center_depth.set(prev);
        out
    }

    /// iced's parser makes every image its own block; a `<br>`/hard break
    /// between two of them shows up as a newline at the start of the next
    /// one's alt text, which starts a new row.
    fn render_nodes(&self, settings: markdown::Settings, nodes: Vec<Node<'a>>) -> Element<'a, PreviewMsg> {
        let gap = 4.0 * settings.text_size.0 / 16.0;
        let centered = self.centered();
        let mut out: Vec<Element<'a, PreviewMsg>> = Vec::new();
        let mut lines: Vec<Vec<Element<'a, PreviewMsg>>> = Vec::new();
        let flush = |lines: &mut Vec<Vec<Element<'a, PreviewMsg>>>, out: &mut Vec<Element<'a, PreviewMsg>>| {
            if !lines.is_empty() {
                let rows = lines.drain(..).map(|line| {
                    Element::from(
                        row(line)
                            .spacing(gap)
                            .width(Length::Fill)
                            .wrap()
                            .vertical_spacing(gap)
                            .align_x(if centered { Alignment::Center } else { Alignment::Start }),
                    )
                });
                out.push(column(rows).spacing(gap).width(Length::Fill).into());
            }
        };
        // Position within this container, not the document: a heading's
        // extra top margin is only skipped for the first block of a cell or
        // region, as on GitHub.
        let mut index = 0;
        for node in nodes {
            match node {
                Node::Item(markdown::Item::Image { url, alt, .. }) if self.local_image(url).is_none() => {
                    let spans = alt.spans(settings.style);
                    if lines.is_empty() || spans.iter().any(|s| s.text.contains('\n')) {
                        lines.push(Vec::new());
                    }
                    lines.last_mut().expect("just ensured").push(self.inline_image(settings, url, &spans));
                    continue;
                }
                Node::Item(item) => {
                    flush(&mut lines, &mut out);
                    let block = markdown::item(self, settings, item, index);
                    out.push(if centered { container(block).center_x(Length::Fill).into() } else { block });
                }
                Node::Center(children) => {
                    flush(&mut lines, &mut out);
                    out.push(self.with_centering(true, || self.render_nodes(settings, children)));
                }
                Node::Table(rows) => {
                    flush(&mut lines, &mut out);
                    out.push(self.layout_table(settings, rows));
                }
            }
            index += 1;
        }
        flush(&mut lines, &mut out);
        column(out).spacing(settings.spacing).width(Length::Fill).into()
    }

    /// An HTML table (GitHub READMEs use these to put content side by
    /// side): bordered like a Markdown table, each row's cells sharing its
    /// width by `colspan`, contents top-aligned.
    fn layout_table(&self, settings: markdown::Settings, rows: Vec<Vec<LayoutCell<'a>>>) -> Element<'a, PreviewMsg> {
        let border = color(self.p.border_hairline);
        let mut body = column![].width(Length::Fill);
        for (r, cells) in rows.into_iter().enumerate() {
            if r > 0 {
                body = body.push(hairline(true, border, 1.0));
            }
            let mut line = row![].width(Length::Fill);
            for (c, cell) in cells.into_iter().enumerate() {
                if c > 0 {
                    line = line.push(hairline(false, border, 1.0));
                }
                let content = self.with_centering(cell.center, || self.render_nodes(settings, cell.nodes));
                line = line.push(
                    container(content)
                        .padding([settings.text_size.0 * 0.5, settings.text_size.0 * 0.8])
                        // Shrink height: the cells set the row's height and
                        // only the hairlines stretch to it. All-`Fill`
                        // children in a `Shrink` row collapse it to zero.
                        .width(Length::FillPortion(cell.colspan)),
                );
            }
            // `Shrink` set *after* the pushes: `row::push` widens the row's
            // height to `Fill` for the stretching hairlines, which under a
            // scrollable's unbounded height made the row infinitely tall.
            // `Shrink` lets the cells set the height and the hairlines fill it.
            body = body.push(line.height(Length::Shrink));
        }
        container(body)
            .width(Length::Fill)
            .padding(1.0)
            .style(move |_theme| container::Style {
                border: Border { color: border, width: 1.0, radius: 0.0.into() },
                ..container::Style::default()
            })
            .into()
    }

    fn bordered_cell(
        content: Element<'a, PreviewMsg>,
        settings: markdown::Settings,
        align: iced::alignment::Horizontal,
    ) -> Element<'a, PreviewMsg> {
        container(content)
            .padding([settings.text_size.0 * 0.375, settings.text_size.0 * 0.8])
            .width(Length::Fill)
            .align_x(align)
            .into()
    }

    /// A ```` ```mermaid ```` fence: the diagram, centered on the same
    /// tinted box a code block gets and drawn in the theme's colors, at the
    /// preview's zoom but never wider than the pane. Copy still copies the
    /// source. A diagram that doesn't parse shows its source as a plain
    /// code block, with the renderer's message underneath.
    fn mermaid_block(
        &self,
        settings: markdown::Settings,
        language: Option<&'a str>,
        code: &'a str,
        lines: &'a [markdown::Text],
    ) -> Element<'a, PreviewMsg> {
        let p = self.p;
        let bg = tint(p, 0.06);
        let block_bg = devscribe_core::theme::Rgba { r: bg.r, g: bg.g, b: bg.b, a: 1.0 };
        let boxed = move |content: Element<'a, PreviewMsg>| {
            container(content).padding(settings.text_size.0).width(Length::Fill).style(move |_theme| container::Style {
                background: Some(tint(p, 0.06).into()),
                border: Border { color: color(p.border_hairline), width: 1.0, radius: 6.0.into() },
                ..container::Style::default()
            })
        };
        // The diagram's 14px text tracks the preview's 16px body text.
        let scale = settings.text_size.0 / 16.0;
        match crate::mermaid::preview(code, p, block_bg, scale) {
            crate::mermaid::Preview::Diagram { handle, width, .. } => {
                let picture = container(iced::widget::svg(handle).width(Length::Fill).content_fit(ContentFit::Contain))
                    .max_width(width)
                    .width(Length::Fill);
                let body = boxed(container(picture).center_x(Length::Fill).into());
                with_copy_button(settings, p, code, body.into())
            }
            crate::mermaid::Preview::Error(err) => {
                let source = column(self.code_lines(settings, language, code, lines)).width(Length::Fill);
                let message = text(format!("Mermaid: {err}"))
                    .font(prose(Weight::Normal))
                    .size(settings.code_size)
                    .color(color(p.status_danger))
                    .wrapping(PREVIEW_WRAPPING)
                    .width(Length::Fill);
                boxed(column![source, message].spacing(settings.text_size.0 * 0.75).into()).into()
            }
        }
    }
}

/// `body` (a code block's box) with GitHub's Copy button in its corner,
/// copying `code`.
fn with_copy_button<'a>(settings: markdown::Settings, p: Palette, code: &str, body: Element<'a, PreviewMsg>) -> Element<'a, PreviewMsg> {
    let copy = button(text("Copy").font(fonts::mono(Weight::Medium)).size(settings.code_size.0 * 0.85).color(color(p.text_muted)))
        .padding([2.0, 8.0])
        .on_press(PreviewMsg::Copy(code.to_owned()))
        .style(move |_theme, status| button::Style {
            background: Some(if status == button::Status::Hovered { color(p.surface_raised) } else { tint(p, 0.06) }.into()),
            border: Border { color: color(p.border_hairline), width: 1.0, radius: 4.0.into() },
            ..button::Style::default()
        });
    stack![body, container(copy).width(Length::Fill).align_x(Alignment::End).padding(6.0)].into()
}

/// The link an image sat inside (`[![alt](img)](target)`): iced keeps it
/// only on the alt text's spans.
fn image_link(alt: &[text::Span<'static, markdown::Uri>]) -> Option<markdown::Uri> {
    alt.iter().find_map(|s| s.link.clone())
}

/// A 1px palette-colored line — `rule`'s own default color comes from
/// iced's theme, not this app's palette.
fn hairline<'a>(horizontal: bool, c: Color, thickness: f32) -> Element<'a, PreviewMsg> {
    let style = move |_theme: &iced::Theme| rule::Style {
        color: c,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    };
    if horizontal { rule::horizontal(thickness).style(style).into() } else { rule::vertical(thickness).style(style).into() }
}

impl<'a> markdown::Viewer<'a, PreviewMsg> for PreviewViewer<'a> {
    fn on_link_click(url: markdown::Uri) -> PreviewMsg {
        PreviewMsg::Link(url)
    }

    /// Local images (relative or absolute, resolved the same way
    /// `handle_markdown_link` resolves a relative link) render as an actual
    /// `image` widget, scaled to the preview's width. Everything else is an
    /// inline image (`inline_image`): a natively drawn shields.io badge, or
    /// a compact alt-text chip for a remote image — there's no
    /// fetch-over-the-network pipeline here, only a local-disk read.
    fn image(
        &self,
        settings: markdown::Settings,
        url: &'a markdown::Uri,
        _title: &'a str,
        alt: &markdown::Text,
    ) -> Element<'a, PreviewMsg> {
        let spans = alt.spans(settings.style);
        let Some(path) = self.local_image(url) else {
            return self.inline_image(settings, url, &spans);
        };
        // At most `IMAGE_BASE_WIDTH * zoom`, but never wider than the pane.
        let picture = container(image::Image::new(path).width(Length::Fill).content_fit(ContentFit::Contain))
            .max_width(IMAGE_BASE_WIDTH * self.zoom);
        Self::linked(picture.into(), image_link(&spans))
    }

    fn paragraph(&self, settings: markdown::Settings, text: &markdown::Text) -> Element<'a, PreviewMsg> {
        rich_text(text.spans(settings.style))
            .size(settings.text_size)
            .line_height(PROSE_LINE_HEIGHT)
            .color(self.text_color())
            .wrapping(PREVIEW_WRAPPING)
            .width(self.text_width())
            .align_x(self.text_align())
            .on_link_click(Self::on_link_click)
            .into()
    }

    /// Semibold, in the strong text color, with GitHub's extra `24px` above
    /// (beyond the usual block spacing) and a hairline under `h1`/`h2`;
    /// `h6` is muted, as on GitHub.
    fn heading(
        &self,
        settings: markdown::Settings,
        level: &'a markdown::HeadingLevel,
        text: &'a markdown::Text,
        index: usize,
    ) -> Element<'a, PreviewMsg> {
        use markdown::HeadingLevel as H;
        let size = match level {
            H::H1 => settings.h1_size,
            H::H2 => settings.h2_size,
            H::H3 => settings.h3_size,
            H::H4 => settings.h4_size,
            H::H5 => settings.h5_size,
            H::H6 => settings.h6_size,
        };
        let heading_style = markdown::Style { font: prose(Weight::Semibold), ..settings.style };
        let title = rich_text(text.spans(heading_style))
            .size(size)
            .line_height(LineHeight::Relative(1.25))
            .color(if matches!(level, H::H6) { color(self.p.text_muted) } else { color(self.p.text_strong) })
            .wrapping(PREVIEW_WRAPPING)
            .width(self.text_width())
            .align_x(self.text_align())
            .on_link_click(Self::on_link_click);
        // Centered titles are `Shrink`-wide (see `text_width`), so center
        // the box itself; the rule underneath still spans the full width.
        let title: Element<'a, PreviewMsg> =
            if self.centered() { container(title).center_x(Length::Fill).into() } else { title.into() };
        let body: Element<'a, PreviewMsg> = if matches!(level, H::H1 | H::H2) {
            column![title, hairline(true, color(self.p.border_hairline), 1.0)]
                .spacing(size.0 * 0.3)
                .into()
        } else {
            title
        };
        container(body)
            .padding(Padding { top: if index > 0 { settings.text_size.0 * 0.5 } else { 0.0 }, ..Padding::ZERO })
            .into()
    }

    /// GitHub's code block: a subtle tinted box with `6px` corners and
    /// `16px` padding, lines wrapping instead of scrolling sideways, and a
    /// Copy button in the corner.
    fn code_block(
        &self,
        settings: markdown::Settings,
        language: Option<&'a str>,
        code: &'a str,
        lines: &'a [markdown::Text],
    ) -> Element<'a, PreviewMsg> {
        let p = self.p;
        if crate::mermaid::is_mermaid_fence(language) {
            return self.mermaid_block(settings, language, code, lines);
        }
        let body = container(column(self.code_lines(settings, language, code, lines)).width(Length::Fill))
            .padding(settings.text_size.0)
            .width(Length::Fill)
            .style(move |_theme| container::Style {
                background: Some(tint(p, 0.06).into()),
                border: Border { color: color(p.border_hairline), width: 1.0, radius: 6.0.into() },
                ..container::Style::default()
            });
        with_copy_button(settings, p, code, body.into())
    }

    fn unordered_list(&self, settings: markdown::Settings, bullets: &'a [markdown::Bullet]) -> Element<'a, PreviewMsg> {
        let glyph = match self.list_depth.get() % 3 {
            0 => "\u{2022}", // •
            1 => "\u{25E6}", // ◦
            _ => "\u{25AA}", // ▪
        };
        self.list(settings, bullets, settings.text_size.0 * 1.25, |_, bullet| match bullet {
            markdown::Bullet::Point { .. } => self.marker_text(settings, glyph.to_owned()),
            markdown::Bullet::Task { done, .. } => self.task_box(settings, *done),
        })
    }

    fn ordered_list(
        &self,
        settings: markdown::Settings,
        start: u64,
        bullets: &'a [markdown::Bullet],
    ) -> Element<'a, PreviewMsg> {
        let last = start + bullets.len().saturating_sub(1) as u64;
        let digits = last.max(1).to_string().len() as f32;
        self.list(settings, bullets, settings.text_size.0 * (0.6 * digits + 0.6), |i, bullet| match bullet {
            markdown::Bullet::Task { done, .. } => self.task_box(settings, *done),
            markdown::Bullet::Point { .. } => self.marker_text(settings, format!("{}.", start + i as u64)),
        })
    }

    /// A `.25em` bar in the strong border color, `1em` gap, muted text.
    fn quote(&self, settings: markdown::Settings, contents: &'a [markdown::Item]) -> Element<'a, PreviewMsg> {
        let body = Self::nested(&self.quote_depth, || self.blocks(settings, contents));
        row![hairline(false, color(self.p.border_strong), settings.text_size.0 * 0.25), body]
            .height(Length::Shrink)
            .spacing(settings.text_size.0)
            .into()
    }

    /// GitHub's `hr`: a `.25em` bar in the hairline color, `24px` margins.
    fn rule(&self, settings: markdown::Settings) -> Element<'a, PreviewMsg> {
        container(hairline(true, color(self.p.border_hairline), settings.text_size.0 * 0.25))
            .padding([settings.text_size.0 * 0.5, 0.0])
            .into()
    }

    /// GitHub's table: every cell bordered, a semibold header, alternate
    /// body rows striped. All columns share the pane's width equally so
    /// cells wrap rather than scroll. Falls back to iced's default if this
    /// table's re-parsed cells don't line up with what iced parsed — a
    /// mismatch should never happen, but a scrolling table beats a garbled
    /// one.
    fn table(
        &self,
        settings: markdown::Settings,
        columns: &'a [markdown::Column],
        rows: &'a [markdown::Row],
    ) -> Element<'a, PreviewMsg> {
        let index = self.next_table.get();
        self.next_table.set(index + 1);
        let tables: &'a [MarkdownTable] = self.tables;
        let Some(parsed) = tables.get(index).filter(|t| t.header.len() == columns.len() && t.rows.len() == rows.len()) else {
            return markdown::table(self, settings, columns, rows);
        };
        let p = self.p;
        let border = color(p.border_hairline);
        let aligns: Vec<iced::alignment::Horizontal> = columns
            .iter()
            .map(|column| match column.alignment {
                pulldown_cmark::Alignment::Center => iced::alignment::Horizontal::Center,
                pulldown_cmark::Alignment::Right => iced::alignment::Horizontal::Right,
                pulldown_cmark::Alignment::None | pulldown_cmark::Alignment::Left => iced::alignment::Horizontal::Left,
            })
            .collect();
        let cell_settings = markdown::Settings { spacing: settings.spacing * 0.5, ..settings };
        let header_settings = markdown::Settings {
            style: markdown::Style { font: prose(Weight::Semibold), ..settings.style },
            ..cell_settings
        };

        let table_row = |cells: &'a [Vec<markdown::Item>], s: markdown::Settings, striped: bool| -> Element<'a, PreviewMsg> {
            let mut r = row![];
            for (i, align) in aligns.iter().enumerate() {
                if i > 0 {
                    r = r.push(hairline(false, border, 1.0));
                }
                let content = match cells.get(i) {
                    Some(cell) => markdown::items(self, s, cell),
                    None => text("").into(),
                };
                r = r.push(Self::bordered_cell(content, s, *align));
            }
            // `Shrink` after the pushes — see `layout_table`.
            container(r.height(Length::Shrink))
                .width(Length::Fill)
                .style(move |_theme| container::Style {
                    background: striped.then(|| tint(p, 0.04).into()),
                    ..container::Style::default()
                })
                .into()
        };

        let mut body = column![table_row(&parsed.header, header_settings, false)];
        for (i, cells) in parsed.rows.iter().enumerate() {
            body = body.push(hairline(true, border, 1.0)).push(table_row(cells, cell_settings, i % 2 == 1));
        }
        container(body)
            .width(Length::Fill)
            .padding(1.0)
            .style(move |_theme| container::Style {
                border: Border { color: border, width: 1.0, radius: 0.0.into() },
                ..container::Style::default()
            })
            .into()
    }
}

/// Renders `editor`'s Markdown preview for `pane`, at `zoom` (`State::
/// markdown_preview_zoom`, the Settings panel's "Markdown Preview Zoom"
/// stepper — a multiplier on top of the preview's own base text size, kept
/// independent of `text_scale`'s chrome-wide scale). Only called once the
/// active tab is known to be a `.md`/`.markdown` file with
/// `markdown_text_mode` off — see `shell.rs::content_area`. Tied to
/// `editor`'s own lifetime (unlike `json_view::view`'s `'static`): iced's
/// `markdown::view` ties its output to the borrow of the `Item`s it's
/// given, even though every span it builds is already an owned `String`
/// underneath.
pub fn view(editor: &EditorState, pane: Pane, zoom: f32, p: Palette) -> Element<'_, Message> {
    view_with(editor, pane, zoom, true, false, p)
}

/// `view`, optionally without its own PREVIEW/zoom/Outline/Copy/Edit header
/// row — the Markdown Notes window (`markdown_shell`) has those in its own
/// toolbar instead. The outline panel still follows `markdown_toc_open`.
/// `report_scroll` publishes `Message::MdPreviewScrolled` as it scrolls,
/// for the Notes window's Split scroll sync.
pub fn view_with(editor: &EditorState, pane: Pane, zoom: f32, header: bool, report_scroll: bool, p: Palette) -> Element<'_, Message> {
    let Some(content) = editor.markdown.as_ref() else {
        return widgets::placeholder(format!("{} isn't a Markdown file", editor.path.display()), p);
    };

    let mut badge = row![
        text("PREVIEW")
            .font(fonts::mono(Weight::Bold))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_muted)),
        Space::new().width(Length::Fill),
        zoom_control(zoom, p),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);
    if !editor.markdown_headings.is_empty() {
        badge = badge.push(toc_button(pane, editor.markdown_toc_open, p));
    }
    let badge = badge
        .push(copy_button(editor.document.text().to_string(), p))
        .push(edit_button(pane, p))
        .padding([8.0, 12.0]);

    let settings = settings(crate::text_scale::px(16.0) * zoom, p);
    let viewer = PreviewViewer {
        p,
        base_dir: editor.path.parent(),
        zoom,
        tables: &editor.markdown_tables,
        next_table: Cell::new(0),
        code: &editor.markdown_code,
        quote_depth: Cell::new(0),
        list_depth: Cell::new(0),
        center_depth: Cell::new(0),
        next_task: Cell::new(0),
    };
    let rendered = viewer.blocks(settings, content.items()).map(move |msg| match msg {
        PreviewMsg::Link(url) => Message::OpenMarkdownLink { pane, url },
        PreviewMsg::Copy(code) => Message::CopyText(code),
        PreviewMsg::Task(index) => Message::MdToggleTask { pane, index },
    });

    // GitHub-style reading column: capped width, centered, roomy padding.
    let page = container(rendered).width(Length::Fill).max_width(CONTENT_MAX_WIDTH * zoom).padding([24.0, 32.0]);
    let mut preview = scrollable(container(page).center_x(Length::Fill))
        .id(state::markdown_scroll_id(pane))
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .width(Length::Fill)
        .height(Length::Fill);
    if report_scroll {
        preview = preview.on_scroll(|viewport| Message::MdPreviewScrolled(state::PreviewScroll::from_viewport(viewport)));
    }

    let body: Element<'_, Message> = if editor.markdown_toc_open && !editor.markdown_headings.is_empty() {
        row![toc_panel(pane, &editor.markdown_headings, p), preview].height(Length::Fill).into()
    } else {
        preview.into()
    };

    let page: Element<'_, Message> = if header { column![badge, body].into() } else { body };
    container(page)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_canvas).into()),
            ..container::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::{layout_nodes, Ctx, Node};
    use crate::state::{layout_marker, markdown_html_to_md};
    use iced::widget::markdown;

    /// A compact shape of a node tree: `P` for an item, `C[..]` a centered
    /// region, `T[[..|..]]` a table (rows of cells, `*` on centered cells).
    fn shape(nodes: &[Node<'_>]) -> String {
        nodes
            .iter()
            .map(|node| match node {
                Node::Item(_) => "P".to_owned(),
                Node::Center(children) => format!("C[{}]", shape(children)),
                Node::Table(rows) => format!(
                    "T[{}]",
                    rows.iter()
                        .map(|cells| {
                            let cells: Vec<String> = cells
                                .iter()
                                .map(|c| format!("{}{}{}", if c.center { "*" } else { "" }, if c.colspan > 1 { c.colspan.to_string() } else { String::new() }, shape(&c.nodes)))
                                .collect();
                            format!("[{}]", cells.join("|"))
                        })
                        .collect::<String>()
                ),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn tree(text: &str) -> String {
        let content = markdown::Content::parse(&markdown_html_to_md(text));
        let mut tagged = content.items().iter().map(|item| (item, layout_marker(item))).peekable();
        shape(&layout_nodes(&mut tagged, Ctx::Root))
    }

    #[test]
    fn centered_div_and_two_column_table() {
        let text = "<div align=\"center\">\n\n# Title\n\ntext\n\n</div>\n\nafter\n\n<table>\n<tr>\n<td width=\"50%\">\n\n### A\n- x\n\n</td>\n<td>\n\nB\n\n</td>\n</tr>\n<tr>\n<td colspan=\"2\" align=\"center\">\n<img src=\"s.png\" alt=\"S\"><br>\n<b>Caption</b>\n</td>\n</tr>\n</table>\n";
        assert_eq!(tree(text), "C[P P] P T[[P P|P][*2P P]]");
    }

    #[test]
    fn sloppy_html_still_terminates_and_keeps_content() {
        // Unclosed `<td>`s, a stray `</div>`, a table never closed.
        let text = "</div>\n\nlead\n\n<table>\n<tr>\n<td>\n\none\n\n<td>\n\ntwo\n\n";
        assert_eq!(tree(text), "P T[[P|P]]");
    }

    #[test]
    fn plain_markdown_has_no_layout_nodes() {
        assert_eq!(tree("# H\n\npara\n\n- a\n"), "P P P");
    }

    /// Lays the preview of `text` out at `width` with iced's software
    /// renderer and returns its height — real widget layout, no window.
    fn preview_height(text: &str, width: f32) -> f32 {
        preview_layout(text, width).size().height
    }

    /// Every leaf node of the preview's layout (text runs, rules, ...), in
    /// absolute coordinates.
    fn leaf_bounds(node: &iced::advanced::layout::Node, origin: iced::Vector, out: &mut Vec<iced::Rectangle>) {
        let bounds = node.bounds() + origin;
        if node.children().is_empty() {
            out.push(bounds);
        }
        for child in node.children() {
            leaf_bounds(child, iced::Vector::new(bounds.x, bounds.y), out);
        }
    }

    /// Regression: centered paragraphs were `Fill`-wide with centered
    /// glyphs, and iced draws the link-hover underline (and hit-tests
    /// links) from the widget's left edge — so the underline sat left of
    /// the word. Centered text must be its own width, centered as a box.
    #[test]
    fn centered_text_is_a_tight_box_in_the_middle() {
        let node = preview_layout("<div align=\"center\">\n\n[Features](#f) · [Install](#i)\n\n</div>\n", 800.0);
        let mut leaves = Vec::new();
        leaf_bounds(&node, iced::Vector::ZERO, &mut leaves);
        let text = leaves.iter().find(|b| b.height > 0.0).expect("the paragraph's text node");
        assert!(text.width < 400.0, "centered text should shrink to its content: {text:?}");
        let expected_x = (800.0 - text.width) / 2.0;
        assert!((text.x - expected_x).abs() < 1.0, "centered as a box: {text:?}, expected x {expected_x}");
    }

    fn preview_layout(text: &str, width: f32) -> iced::advanced::layout::Node {
        use crate::state::{markdown_code_highlights, markdown_tables, MarkdownCodeHighlights};
        use iced::advanced::layout::Limits;
        use iced::advanced::widget::Tree;
        use iced::{Pixels, Size};

        let source = markdown_html_to_md(text).into_owned();
        let content = markdown::Content::parse(&source);
        let tables = markdown_tables(&source);
        let code = markdown_code_highlights(&content, MarkdownCodeHighlights::new());
        let p = devscribe_core::theme::palette_custom(
            devscribe_core::theme::ThemeMode::Light,
            devscribe_core::theme::Accent::default(),
            None,
        );
        let viewer = super::PreviewViewer {
            p,
            base_dir: None,
            zoom: 1.0,
            tables: &tables,
            next_table: std::cell::Cell::new(0),
            code: &code,
            quote_depth: std::cell::Cell::new(0),
            list_depth: std::cell::Cell::new(0),
            center_depth: std::cell::Cell::new(0),
            next_task: std::cell::Cell::new(0),
        };
        let settings = super::settings(16.0, p);
        let mut element = viewer.blocks(settings, content.items());
        let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(iced::Font::DEFAULT, Pixels(16.0)));
        let mut tree = Tree::new(element.as_widget());
        element.as_widget_mut().layout(&mut tree, &renderer, &Limits::new(Size::ZERO, Size::new(width, f32::INFINITY)))
    }

    /// Regression: every cell used `height(Fill)` inside a `Shrink` row,
    /// which collapsed HTML and Markdown tables to zero height.
    #[test]
    fn tables_lay_out_with_real_height_and_side_by_side() {
        let paras = |tag: &str| (1..=3).map(|i| format!("{tag} {i}")).collect::<Vec<_>>().join("\n\n");
        let stacked = preview_height(&format!("{}\n\n{}\n", paras("left"), paras("right")), 800.0);
        let html = preview_height(
            &format!("<table>\n<tr>\n<td>\n\n{}\n\n</td>\n<td>\n\n{}\n\n</td>\n</tr>\n</table>\n", paras("left"), paras("right")),
            800.0,
        );
        assert!(html > stacked * 0.4, "HTML table collapsed: {html} vs stacked {stacked}");
        assert!(html < stacked * 0.8, "HTML cells not side by side: {html} vs stacked {stacked}");

        let one_line = preview_height("text\n", 800.0);
        let gfm = preview_height("| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n", 800.0);
        assert!(gfm > one_line * 3.0, "Markdown table collapsed: {gfm} vs one line {one_line}");
    }
}
