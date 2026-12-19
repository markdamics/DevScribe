//! "Peek Definition" (`Alt+F12`): the definition's file in a real editor,
//! hung under the line it was asked from — see `state::PeekEditor`. The
//! editor itself is `shell::code_area` for the peek's own solo view, so it
//! edits, selects and scrolls like any other pane.
use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{button, column, container, mouse_area, row, text, Space};
use iced::{Alignment, Border, Element, Length, Padding};

use crate::color::color;
use crate::fonts;
use crate::state::{self, Message, Pane, State};
use crate::ui::{completions, editor_canvas, shell};
use crate::widgets;

pub fn view(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let peek = state.peek.as_ref()?;
    let anchor = state::find_editor(state, &peek.anchor_path)?;
    let target = state::find_editor(state, &peek.path)?;
    let font_size = state.editor_font_size;
    let width = if anchor.viewport_width > 0.0 { anchor.viewport_width } else { state::ASSUMED_VIEWPORT_WIDTH };
    // Just below the anchor line, following it as the editor scrolls.
    let (_, top) = editor_canvas::cursor_pixel_pos_wrapped(
        &anchor.document,
        state.word_wrap,
        &anchor.hidden,
        &anchor.md_live(),
        peek.anchor_line,
        0,
        font_size,
        anchor.scroll_offset,
        anchor.scroll_offset_x,
        completions::HEADER_HEIGHT,
        width,
    );
    let line_height = editor_canvas::line_height_px(font_size);
    // Hidden while the anchor line is scrolled out of the editor.
    if top < completions::HEADER_HEIGHT + line_height || top > state.window_height - 3.0 * line_height {
        return None;
    }
    let left = if state.sidebar_collapsed { 40.0 } else { state.sidebar_width + 4.0 };

    let line = state
        .solo_windows
        .contains_key(&peek.id)
        .then(|| state::effective_view(state, target, Pane::Solo(peek.id)).cursor.line + 1);
    let name = peek.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = peek
        .path
        .parent()
        .and_then(|dir| dir.strip_prefix(&state.root).ok().or(Some(dir)))
        .map(|dir| dir.display().to_string())
        .unwrap_or_default();
    let header = row![
        text(match line {
            Some(line) => format!("{name}:{line}"),
            None => name,
        })
        .font(fonts::mono(Weight::Semibold))
        .size(crate::text_scale::px(12.5))
        .color(color(p.text_strong)),
        text(dir).size(crate::text_scale::px(12.0)).color(color(p.text_muted)),
        Space::new().width(Length::Fill),
        header_button("Open", Message::OpenPeekedDefinition, p),
        header_button("\u{2715}", Message::ClosePeek, p),
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .padding(Padding { top: 3.0, right: 6.0, bottom: 3.0, left: 10.0 });

    let body_height = state::PEEK_ROWS as f32 * line_height + 8.0;
    let editor = container(shell::code_area(target, state, Pane::Solo(peek.id), p))
        .width(Length::Fill)
        .height(Length::Fixed(body_height));
    let panel = container(column![header, widgets::hline(color(p.border_hairline)), editor])
        .width(Length::Fixed(width))
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_canvas).into()),
            border: Border { color: color(p.border_accent), width: 1.5, radius: 3.0.into() },
            ..container::Style::default()
        });
    // Clicks on the panel's own chrome stay in the panel.
    let shielded = mouse_area(panel).on_press(Message::Noop);
    Some(
        container(shielded)
            .padding(Padding { top, left, right: 0.0, bottom: 0.0 })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    )
}

fn header_button(label: &'static str, message: Message, p: Palette) -> Element<'static, Message> {
    button(text(label).size(crate::text_scale::px(12.0)))
        .padding([2.0, 8.0])
        .on_press(message)
        .style(move |_theme, status| button::Style {
            background: (status == button::Status::Hovered).then(|| color(p.surface_hover).into()),
            text_color: color(if status == button::Status::Hovered { p.accent_solid } else { p.text_body }),
            border: Border { radius: 3.0.into(), ..Border::default() },
            ..button::Style::default()
        })
        .into()
}
