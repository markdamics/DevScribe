//! Small reusable visual primitives shared across shell panels.
use crate::color::color;
use crate::fonts;
use devscribe_core::theme::Palette;
use iced::alignment::Vertical;
use iced::border;
use iced::widget::{button, column, container, scrollable, text, text_input, Space};
use iced::{Alignment, Border, Color, Element, Length, Theme};

/// Every scrollbar in the app shares this thickness — slim enough to read as
/// a hairline rather than a chrome-wide gutter.
const SCROLLBAR_THICKNESS: f32 = 4.0;

/// A slim scrollbar rail — pass to `.direction(scrollable::Direction::...)`
/// alongside `scrollbar_style` so every scrollable in the app shares the same
/// thin gutter.
pub fn thin_scrollbar() -> scrollable::Scrollbar {
    scrollable::Scrollbar::default()
        .width(SCROLLBAR_THICKNESS)
        .margin(0.0)
        .scroller_width(SCROLLBAR_THICKNESS)
}

/// Tints the scroller with the active accent color — dimmed at rest so it
/// reads as a quiet hint rather than a bright UI element, brightening to the
/// full accent while hovered/dragged. Pass to `.style(...)` alongside
/// `thin_scrollbar` so every scrollable in the app matches the current
/// theme's accent.
pub fn scrollbar_style(p: Palette) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |theme, status| {
        let dragged = matches!(status, scrollable::Status::Dragged { .. });
        let hovered = matches!(status, scrollable::Status::Hovered { .. }) || dragged;
        let scroller_color = if hovered {
            color(p.accent_solid)
        } else {
            let mut idle = p.accent_solid;
            idle.a *= 0.45;
            color(idle)
        };
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller { background: scroller_color.into(), border: Border::default() },
        };
        scrollable::Style {
            horizontal_rail: rail,
            vertical_rail: rail,
            ..scrollable::default(theme, status)
        }
    }
}

/// Centers `content` in both axes, filling whatever space its parent (e.g. a
/// fixed-size `button`) allocates. `iced`'s `button`/`container` don't center
/// their content by default, they lay it out top-left, so every fixed-size
/// icon-only control needs this.
pub fn center_fill<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(content).center(Length::Fill).into()
}

/// Centers `content` vertically only, leaving its width at `Shrink` — for
/// controls that should auto-size horizontally (e.g. a pill button sized by
/// its label) but still need vertical centering within a taller fixed-height box.
pub fn center_v<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(content)
        .height(Length::Fill)
        .align_y(Vertical::Center)
        .into()
}

/// A small circular status marker (git-status dot, LSP/problem indicator).
pub fn dot<'a, Message: 'a>(color: Color, size: f32) -> Element<'a, Message> {
    container(Space::new().width(Length::Fixed(size)).height(Length::Fixed(size)))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme| container::Style {
            background: Some(color.into()),
            border: border::rounded(size / 2.0),
            ..container::Style::default()
        })
        .into()
}

/// A small pin/thumbtack silhouette (head + stem) for the tab bar's "this
/// tab is pinned" indicator — drawn from plain styled rectangles, the same
/// `dot`-above idiom, rather than a Unicode pin glyph (`\u{1F4CC}` and
/// similar are in the emoji block; the app only bundles JetBrains Mono,
/// which has no emoji coverage at all, so that glyph would either fall back
/// to a missing-glyph box or, on a platform with an emoji fallback font,
/// render in color — the one thing every other icon in this app deliberately
/// avoids). `size` is the head's diameter; the stem is sized off it.
pub fn pin_icon<'a, Message: 'a>(color: Color, size: f32) -> Element<'a, Message> {
    let head = container(Space::new().width(Length::Fixed(size)).height(Length::Fixed(size)))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme| container::Style {
            background: Some(color.into()),
            border: border::rounded(size / 2.0),
            ..container::Style::default()
        });
    let stem_width = (size * 0.3).max(1.5);
    let stem_height = size * 0.65;
    let stem = container(Space::new().width(Length::Fixed(stem_width)).height(Length::Fixed(stem_height)))
        .width(Length::Fixed(stem_width))
        .height(Length::Fixed(stem_height))
        .style(move |_theme| container::Style {
            background: Some(color.into()),
            border: border::rounded(stem_width / 3.0),
            ..container::Style::default()
        });
    column![head, stem].align_x(Alignment::Center).spacing(1.0).into()
}

/// A two-letter monospace language badge on a tinted square (e.g. `RS`, `TS`, `JV`).
pub fn lang_badge<'a, Message: 'a>(
    label: impl text::IntoFragment<'a>,
    fg: Color,
    bg: Color,
) -> Element<'a, Message> {
    container(
        text(label)
            .font(fonts::mono(iced::font::Weight::Bold))
            .size(crate::text_scale::px(10.0))
            .color(fg),
    )
    .center(Length::Fixed(18.0))
    .style(move |_theme| container::Style {
        background: Some(bg.into()),
        border: border::rounded(2.0),
        ..container::Style::default()
    })
    .into()
}

/// A `--type-micro` uppercase mono label: the system's most-used text treatment.
pub fn micro<'a, Message: 'a>(content: impl text::IntoFragment<'a>, color: Color) -> Element<'a, Message> {
    text(content)
        .font(fonts::mono(iced::font::Weight::Medium))
        .size(crate::text_scale::px(13.0))
        .color(color)
        .into()
}

/// A 1px horizontal hairline, filling its parent's width.
pub fn hline<'a, Message: 'a>(color: Color) -> Element<'a, Message> {
    container(Space::new().width(Length::Fill).height(Length::Fixed(1.0)))
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_theme| container::Style {
            background: Some(color.into()),
            ..container::Style::default()
        })
        .into()
}

/// A 1px vertical hairline, filling its parent's height — e.g. the divider
/// between the settings modal's category nav and its content pane.
pub fn vline<'a, Message: 'a>(color: Color) -> Element<'a, Message> {
    container(Space::new().width(Length::Fixed(1.0)).height(Length::Fill))
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(color.into()),
            ..container::Style::default()
        })
        .into()
}

/// The look of a one-line text field in a panel.
pub fn field_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_theme, status| text_input::Style {
        background: color(p.bg_canvas).into(),
        border: Border {
            // A visible sign of keyboard focus.
            color: if matches!(status, text_input::Status::Focused { .. }) {
                color(p.border_focus)
            } else {
                color(p.border_hairline)
            },
            width: 1.5,
            radius: 3.0.into(),
        },
        icon: color(p.text_muted),
        placeholder: color(p.text_muted),
        value: color(p.text_strong),
        selection: color(devscribe_core::theme::Rgba { a: 0.35, ..p.accent_solid }),
    }
}

/// A one-line text field in a panel.
pub fn field<'a, Message: Clone + 'a>(
    placeholder: &str,
    value: &str,
    on_input: impl Fn(String) -> Message + 'a,
    p: Palette,
) -> text_input::TextInput<'a, Message> {
    text_input(placeholder, value)
        .font(fonts::mono(iced::font::Weight::Medium))
        .size(crate::text_scale::px(13.0))
        .padding([6.0, 10.0])
        .on_input(on_input)
        .style(field_style(p))
}

/// A small outlined button with a text label; greyed out without `on_press`.
pub fn small_button<'a, Message: Clone + 'a>(
    label: impl text::IntoFragment<'a>,
    on_press: Option<Message>,
    p: Palette,
) -> Element<'a, Message> {
    chip(label, on_press, false, p)
}

/// A `small_button` that can be shown as switched on.
pub fn chip<'a, Message: Clone + 'a>(
    label: impl text::IntoFragment<'a>,
    on_press: Option<Message>,
    active: bool,
    p: Palette,
) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    button(text(label).font(fonts::mono(iced::font::Weight::Medium)).size(crate::text_scale::px(12.0)))
        .padding([5.0, 10.0])
        .on_press_maybe(on_press)
        .style(move |_theme, status| button::Style {
            background: if active {
                Some(color(p.accent_quiet).into())
            } else if enabled && status == button::Status::Hovered {
                Some(color(p.surface_hover).into())
            } else {
                None
            },
            text_color: if active {
                color(p.text_accent)
            } else if enabled {
                color(p.text_body)
            } else {
                color(p.text_faint)
            },
            border: Border {
                color: color(if active { p.border_accent } else { p.border_hairline }),
                width: 1.0,
                radius: 3.0.into(),
            },
            ..button::Style::default()
        })
        .into()
}

/// A button that's just its text, for use inside rows and headers.
pub fn text_button<'a, Message: Clone + 'a>(
    label: impl text::IntoFragment<'a>,
    on_press: Message,
    p: Palette,
) -> Element<'a, Message> {
    button(text(label).font(fonts::mono(iced::font::Weight::Medium)).size(crate::text_scale::px(12.0)))
        .padding([1.0, 6.0])
        .on_press(on_press)
        .style(move |_theme, status| button::Style {
            text_color: color(if status == button::Status::Hovered { p.text_strong } else { p.text_muted }),
            ..button::Style::default()
        })
        .into()
}

/// A muted, centered message filling its panel — "nothing to show here" for
/// any tab (no file open, not JSON, no diff, empty search).
pub fn placeholder<'a, Message: 'a>(
    label: impl text::IntoFragment<'a>,
    p: Palette,
) -> Element<'a, Message> {
    container(
        text(label)
            .font(fonts::mono(iced::font::Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_muted)),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center(Length::Fill)
    .style(move |_theme| container::Style {
        background: Some(color(p.bg_canvas).into()),
        ..container::Style::default()
    })
    .into()
}

/// Wraps `content` (an icon-only control — a bare "\u{2715}"/"\u{2191}" glyph
/// button, with no text label of its own) with a small hover tooltip naming
/// what it does. iced 0.14 has no accessibility-tree/screen-reader API to
/// hook into at all (no `accesskit` anywhere in this dependency tree), so
/// this can't be a real ARIA-style hint for assistive tech — it's the
/// closest working equivalent this framework actually offers: a visible,
/// hoverable label for a control that otherwise has none, which is exactly
/// the same information a screen reader's own accessible-name lookup would
/// need if one were available (accessibility pass, item 12).
pub fn tooltip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    label: impl text::IntoFragment<'a>,
    p: Palette,
) -> Element<'a, Message> {
    iced::widget::Tooltip::new(
        content,
        container(
            text(label)
                .font(fonts::mono(iced::font::Weight::Medium))
                .size(crate::text_scale::px(12.0))
                .color(color(p.text_strong)),
        )
        .padding([4.0, 8.0])
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_raised).into()),
            border: Border { color: color(p.border_hairline), width: 1.0, radius: 3.0.into() },
            ..container::Style::default()
        }),
        iced::widget::tooltip::Position::Bottom,
    )
    .gap(6.0)
    .into()
}

/// Shorthand for an unfilled rectangular border, e.g. panel dividers.
#[allow(dead_code)]
pub fn border_1(color: Color) -> Border {
    Border {
        color,
        width: 1.0,
        radius: 0.0.into(),
    }
}
