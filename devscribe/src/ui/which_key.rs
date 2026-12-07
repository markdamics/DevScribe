//! which-key: once a leader sequence (`Ctrl+Space`, then keys) pauses for
//! `state::WHICH_KEY_DELAY`, a panel along the bottom lists every key that
//! can come next and what it does — read straight from `crate::keymap`, so
//! it can never disagree with what the keys actually run. Rendered as a
//! `stack!` layer over the shell, non-interactive: the keyboard drives it.
use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{column, container, row, text, Space};
use iced::{Alignment, Border, Element, Length, Padding};

use crate::color::color;
use crate::fonts;
use crate::keymap;
use crate::state::{Message, State};

/// Entries per column — which-key's own default layout fills columns top
/// to bottom, then wraps right.
const ROWS_PER_COLUMN: usize = 7;

fn entry(key: &'static str, desc: &'static str, p: Palette) -> Element<'static, Message> {
    let is_group = desc.starts_with('+');
    row![
        container(
            text(keymap::display_keys(&[key]))
                .font(fonts::mono(Weight::Bold))
                .size(crate::text_scale::px(13.0))
                .color(color(p.syntax_type)),
        )
        .width(Length::Fixed(72.0))
        .align_x(Alignment::End),
        text("\u{2192}").font(fonts::mono(Weight::Normal)).size(crate::text_scale::px(13.0)).color(color(p.text_faint)),
        text(desc)
            .font(fonts::mono(if is_group { Weight::Bold } else { Weight::Medium }))
            .size(crate::text_scale::px(13.0))
            .color(color(if is_group { p.syntax_keyword } else { p.text_body })),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .into()
}

pub fn view(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let leader = state.leader.as_ref()?;
    if !leader.which_key_due() {
        return None;
    }
    let options = keymap::continuations(&leader.seq);
    let typed: Vec<&str> = leader.seq.iter().map(String::as_str).collect();
    let title = if typed.is_empty() { "Ctrl+Space".to_string() } else { format!("Ctrl+Space {}", keymap::display_keys(&typed)) };

    let columns: Vec<Element<'static, Message>> = options
        .chunks(ROWS_PER_COLUMN)
        .map(|chunk| column(chunk.iter().map(|(k, d)| entry(k, d, p))).spacing(6.0).width(Length::Fixed(300.0)).into())
        .collect();

    let panel = container(
        column![
            row![
                text(title).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(13.0)).color(color(p.text_accent)),
                Space::new().width(Length::Fill),
                text("Esc to cancel").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)),
            ]
            .align_y(Alignment::Center),
            row(columns).spacing(16.0),
        ]
        .spacing(12.0),
    )
    .padding(Padding { top: 12.0, right: 18.0, bottom: 14.0, left: 18.0 })
    .max_width(980.0)
    .style(move |_theme| container::Style {
        background: Some(color(p.popup_bg).into()),
        border: Border { color: color(p.popup_border), width: 1.0, radius: p.popup_radius.into() },
        ..container::Style::default()
    });

    // Bottom-centered, just clear of the status bar.
    Some(
        container(panel)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::End)
            .padding(Padding { top: 0.0, right: 24.0, bottom: state.density.status_bar_h() + 10.0, left: 24.0 })
            .into(),
    )
}
