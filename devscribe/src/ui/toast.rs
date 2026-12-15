//! Toast notifications: stacked bottom-right, auto-pruned after a few
//! seconds by `Message::PruneToasts` (see `state::subscription`), dismissible
//! by hand too. Rendered as a `stack!` layer over the whole shell.
use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Border, Element, Length, Padding};

use crate::color::color;
use crate::fonts;
use crate::state::{Message, State, Toast, ToastKind};
use crate::widgets;

fn toast_card(toast: &Toast, p: Palette) -> Element<'static, Message> {
    let accent = match toast.kind {
        ToastKind::Success => p.status_success,
        ToastKind::Warning => p.status_warning,
        ToastKind::Error => p.status_danger,
    };

    let dismiss = button(widgets::center_fill(
        text("\u{2715}").size(crate::text_scale::px(13.0)).color(color(p.text_muted)),
    ))
    .padding(0.0)
    .width(Length::Fixed(16.0))
    .height(Length::Fixed(16.0))
    .on_press(Message::DismissToast(toast.id))
        .style(|_theme, _status| button::Style::default());

    let mut content = row![
        text(toast.message.clone())
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_strong))
            .width(Length::Fill),
    ]
    .spacing(12.0)
    .align_y(Alignment::Center);
    if let Some(action) = &toast.action {
        content = content.push(
            button(
                text(action.label.clone())
                    .font(fonts::mono(Weight::Semibold))
                    .size(crate::text_scale::px(13.0))
                    .color(color(p.accent_solid)),
            )
            .padding([3.0, 8.0])
            .on_press(Message::ToastAction(toast.id))
            .style(move |_theme, status| button::Style {
                background: Some(
                    color(devscribe_core::theme::Rgba { a: if status == button::Status::Hovered { 0.28 } else { 0.16 }, ..p.accent_solid })
                        .into(),
                ),
                border: Border { color: iced::Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
                ..button::Style::default()
            }),
        );
    }
    let content = content.push(dismiss);

    container(content)
        .width(Length::Fixed(320.0))
        .padding(Padding {
            top: 10.0,
            right: 10.0,
            bottom: 10.0,
            left: 12.0,
        })
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_base).into()),
            border: Border {
                color: color(accent),
                width: 1.5,
                radius: 3.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

pub fn view(state: &State) -> Option<Element<'static, Message>> {
    if state.toasts.is_empty() {
        return None;
    }
    let p = crate::state::active_palette(state);

    let cards: Vec<Element<'static, Message>> =
        state.toasts.iter().map(|toast| toast_card(toast, p)).collect();

    Some(
        container(column(cards).spacing(8.0))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_right(Length::Fill)
            .align_bottom(Length::Fill)
            .padding(16.0)
            .into(),
    )
}
