//! The inline AI edit / "Fix with AI" panel (kit #76, #77): an instruction
//! box and, once the answer is back, the proposed change as a diff against
//! the selected lines, with Accept / Retry / Reject. Floats over the editor
//! right under the code it edits — `shell::code_area` places it. State
//! lives in `state::inline_edit`.
use devscribe_core::diff::{self, DiffLineKind};
use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{column, container, row, scrollable, text, text_input, Space};
use iced::{Alignment, Border, Color, Element, Length};

use crate::color::color;
use crate::fonts;
use crate::state::{inline_edit_input_id, InlineEdit, InlineEditMsg, Message};
use crate::ui::ai_review::{diff_line, small_button};
use crate::widgets;

/// The widest the panel gets.
pub const MAX_WIDTH: f32 = 760.0;
/// The tallest the diff gets before it scrolls.
const DIFF_MAX_HEIGHT: f32 = 280.0;

fn msg(message: InlineEditMsg) -> Message {
    Message::InlineEdit(message)
}

pub fn view(edit: &InlineEdit, p: Palette) -> Element<'static, Message> {
    let title = if edit.fix.is_some() { "\u{2726} Fix with AI" } else { "\u{2726} Edit with AI" };
    let lines = edit.last_line - edit.first_line + 1;
    let scope = if lines == 1 { format!("line {}", edit.first_line + 1) } else { format!("lines {}\u{2013}{}", edit.first_line + 1, edit.last_line + 1) };
    let header = row![
        text(title).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(13.0)).color(color(p.accent_solid)),
        text(scope).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)),
        Space::new().width(Length::Fill),
        widgets::tooltip(small_button("\u{2715}", Some(msg(InlineEditMsg::Cancel)), false, p), "Close (Esc)", p),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let input = text_input("Describe the change, then press Enter\u{2026}", &edit.instruction)
        .id(inline_edit_input_id())
        .on_input(|text| msg(InlineEditMsg::Input(text)))
        .on_submit(msg(InlineEditMsg::Submit))
        .font(fonts::sans(Weight::Normal))
        .size(crate::text_scale::px(14.0))
        .padding([5.0, 8.0])
        .style(move |_theme, status| text_input::Style {
            background: color(p.surface_sunken).into(),
            border: Border {
                color: color(if matches!(status, text_input::Status::Focused { .. }) { p.border_focus } else { p.border_hairline }),
                width: 1.0,
                radius: 3.0.into(),
            },
            icon: color(p.text_muted),
            placeholder: color(p.text_faint),
            value: color(p.text_strong),
            selection: Color { a: 0.35, ..color(p.accent_solid) },
        });

    let mut body: Vec<Element<'static, Message>> = vec![header.into(), input.into()];

    if edit.busy {
        body.push(note("Thinking\u{2026}", p.text_muted));
    }
    match &edit.proposal {
        Some(Err(err)) => body.push(note(err, p.status_danger)),
        Some(Ok(proposal)) => {
            let rows: Vec<Element<'static, Message>> = diff::diff_lines(&edit.original, proposal)
                .into_iter()
                .map(|line| {
                    let sign = match line.kind {
                        DiffLineKind::Delete => '-',
                        DiffLineKind::Insert => '+',
                        DiffLineKind::Equal => ' ',
                    };
                    diff_line(sign, &line.text, p)
                })
                .collect();
            if edit.original == *proposal {
                body.push(note("No change suggested.", p.text_muted));
            } else {
                body.push(
                    container(
                        scrollable(column(rows).width(Length::Fill))
                            .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
                            .style(widgets::scrollbar_style(p)),
                    )
                    .max_height(DIFF_MAX_HEIGHT)
                    .width(Length::Fill)
                    .style(move |_theme| container::Style {
                        background: Some(color(p.editor_bg).into()),
                        border: Border { color: color(p.border_hairline), width: 1.0, radius: 3.0.into() },
                        ..container::Style::default()
                    })
                    .into(),
                );
            }
            let accept_hint = if edit.ready_to_accept() { "Accept \u{23ce}" } else { "Accept" };
            body.push(
                row![
                    small_button(accept_hint, Some(msg(InlineEditMsg::Accept)), true, p),
                    small_button("Retry", Some(msg(InlineEditMsg::Retry)), false, p),
                    small_button("Reject", Some(msg(InlineEditMsg::Cancel)), false, p),
                    Space::new().width(Length::Fill),
                    text("Edit the instruction and press Enter to ask again")
                        .font(fonts::sans(Weight::Normal))
                        .size(crate::text_scale::px(12.0))
                        .color(color(p.text_faint)),
                ]
                .spacing(8.0)
                .align_y(Alignment::Center)
                .into(),
            );
        }
        None => {}
    }

    container(column(body).spacing(8.0))
        .max_width(MAX_WIDTH)
        .width(Length::Fill)
        .padding(10.0)
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_card).into()),
            border: Border { color: color(p.border_accent), width: 1.0, radius: p.popup_radius.into() },
            shadow: iced::Shadow { color: Color { a: 0.25, ..Color::BLACK }, offset: iced::Vector::new(0.0, 4.0), blur_radius: 14.0 },
            ..container::Style::default()
        })
        .into()
}

fn note(message: &str, fg: devscribe_core::theme::Rgba) -> Element<'static, Message> {
    text(message.to_string()).font(fonts::sans(Weight::Normal)).size(crate::text_scale::px(13.0)).color(color(fg)).into()
}
