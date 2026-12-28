//! The settings overlay: pages on the left, a search box on top. Rendered as
//! a `stack!` layer over the shell, the same backdrop-modal mechanism as
//! `command_palette`.
//!
//! `pages` lists what's on each page. The pages and the search results are
//! both drawn from that, so a setting only has to be added there.
mod controls;
mod pages;
mod shortcuts;

use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, text, text_input};
use iced::{Alignment, Border, Color, Element, Length};

use crate::color::color;
use crate::fonts;
use crate::state::{self, Message, SettingsCategory, State};
use crate::widgets;
use pages::Section;

fn category_nav_row(category: SettingsCategory, label: &'static str, active: bool, p: Palette) -> Element<'static, Message> {
    button(
        text(label)
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(if active { color(p.text_strong) } else { color(p.text_body) })
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([8.0, 12.0])
    .on_press(Message::SetSettingsCategory(category))
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if active {
                Some(color(p.surface_raised).into())
            } else if hovered {
                Some(color(p.surface_hover).into())
            } else {
                None
            },
            border: Border {
                color: if active { color(p.border_accent) } else { Color::TRANSPARENT },
                width: 1.5,
                radius: 3.0.into(),
            },
            ..button::Style::default()
        }
    })
    .into()
}

fn category_nav(state: &State, p: Palette) -> Element<'static, Message> {
    let current = state::settings_search(state).is_none().then(|| state::effective_settings_category(state));
    let rows: Vec<Element<'static, Message>> = SettingsCategory::for_mode(state.app_mode)
        .iter()
        .map(|&category| category_nav_row(category, category.label(), current == Some(category), p))
        .collect();

    container(column(rows).spacing(2.0).padding(8.0))
        .width(Length::Fixed(168.0))
        .height(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_canvas).into()),
            ..container::Style::default()
        })
        .into()
}

fn search_field(state: &State, p: Palette) -> Element<'static, Message> {
    text_input("Search settings\u{2026}", &state.settings_query)
        .id(state::settings_query_id())
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(14.0))
        .padding([5.0, 10.0])
        .width(Length::Fixed(280.0))
        .on_input(Message::SettingsQueryChanged)
        .style(move |_theme, status| {
            let focused = matches!(status, text_input::Status::Focused { .. });
            text_input::Style {
                background: color(p.bg_canvas).into(),
                border: Border { color: color(if focused { p.border_focus } else { p.border_hairline }), width: 1.5, radius: 3.0.into() },
                icon: color(p.text_muted),
                placeholder: color(p.text_muted),
                value: color(p.text_strong),
                selection: Color { a: 0.35, ..color(p.accent_solid) },
            }
        })
        .into()
}

/// The settings that have every word of `query` in their name, description,
/// section or page.
fn search<'a>(state: &'a State, query: &str) -> Vec<(SettingsCategory, Section<'a>)> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found = Vec::new();
    for &category in SettingsCategory::for_mode(state.app_mode) {
        for mut section in pages::sections(state, category) {
            let place = format!("{} {}", category.label(), section.title).to_lowercase();
            section.items.retain(|item| item.title.is_some_and(|title| {
                let text = format!("{place} {} {}", title.to_lowercase(), item.description.to_lowercase());
                words.iter().all(|word| text.contains(word))
            }));
            if !section.items.is_empty() {
                found.push((category, section));
            }
        }
    }
    found
}

fn results(state: &State, query: &str, p: Palette) -> Element<'static, Message> {
    let found = search(state, query);
    if found.is_empty() {
        return controls::note_line(format!("No settings match \u{201c}{query}\u{201d}."), p);
    }
    let mut page = column![].spacing(24.0);
    // What came of changing a shortcut from here.
    if state.shortcut_editor.note.is_some() {
        page = page.push(shortcuts::status_line(state, p));
    }
    for (category, section) in found {
        let title = format!("{} \u{203a} {}", category.label().to_uppercase(), section.title);
        page = page.push(section.view(title, p));
    }
    page.into()
}

fn content(state: &State, p: Palette) -> Element<'static, Message> {
    let content = match state::settings_search(state) {
        Some(query) => results(state, query, p),
        None => {
            let sections = pages::sections(state, state::effective_settings_category(state));
            column(sections.into_iter().map(|section| {
                let title = section.title.to_string();
                section.view(title, p)
            }))
            .spacing(24.0)
            .into()
        }
    };
    scrollable(container(content).width(Length::Fill).padding(20.0))
        .id(state::settings_scroll_id())
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

pub fn view(state: &State) -> Option<Element<'static, Message>> {
    if !state.settings_open {
        return None;
    }
    let p = crate::state::active_palette(state);

    let header = row![
        text("SETTINGS")
            .font(fonts::mono(Weight::Bold))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_strong)),
        Space::new().width(Length::Fill),
        search_field(state, p),
        button(widgets::center_fill(
            text("\u{2715}").size(crate::text_scale::px(13.0)).color(color(p.text_muted)),
        ))
            .padding(0.0)
            .width(Length::Fixed(18.0))
            .height(Length::Fixed(18.0))
            .on_press(Message::CloseSettings)
            .style(move |_theme, status| button::Style {
                background: if status == button::Status::Hovered { Some(color(p.surface_hover).into()) } else { None },
                border: Border { radius: 3.0.into(), ..Border::default() },
                ..button::Style::default()
            }),
    ]
    .spacing(16.0)
    .align_y(Alignment::Center)
    .padding([8.0, 16.0]);

    let split = row![category_nav(state, p), widgets::vline(color(p.border_hairline)), content(state, p)]
        .height(Length::Fill);

    let body = column![header, widgets::hline(color(p.border_hairline)), split];

    let panel = container(body)
        .width(Length::Fixed(860.0))
        .height(Length::Fixed(700.0))
        // Padding matching the border's own width — without it, `category_nav`'s
        // full-height `bg_void` fill (the left nav rail's distinct background,
        // zero-inset since `body`/`split` carry no padding of their own) sits
        // flush against this container's true left edge and paints over the
        // border stroke there, since children draw on top of their parent's
        // own background+border quad. The other three edges look fine only
        // because nothing else here has an opaque background reaching that far
        // out — this one child did.
        .padding(1.5)
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_base).into()),
            border: Border {
                color: color(p.border_accent),
                width: 1.5,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        });

    // Shields the panel from the backdrop below: a plain `container`/`row`
    // (e.g. `status_row`/`shortcut_row`'s reference content — most of
    // Languages/Shortcuts/About) doesn't capture clicks on its own, so
    // without this, clicking any non-button spot inside the panel — a
    // status row, a shortcut's key label, blank space between sections —
    // falls through all the way to the backdrop `mouse_area` below and
    // closes the whole modal. Real buttons/inputs inside `panel` still
    // capture their own presses first, so this only catches what they
    // don't.
    let panel = mouse_area(panel).on_press(Message::Noop);

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_theme| container::Style {
                background: Some(
                    Color {
                        a: 0.55,
                        ..color(p.bg_canvas)
                    }
                    .into(),
                ),
                ..container::Style::default()
            }),
    )
    .on_press(Message::CloseSettings);

    let centered = container(panel)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center);

    Some(iced::widget::stack![backdrop, centered].into())
}

#[cfg(test)]
#[path = "../../tests/settings_panel.rs"]
mod tests;
