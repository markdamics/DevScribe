//! The `⌘K` "run anything" overlay: type to filter files/themes/actions,
//! arrow keys to move, Enter to run. Rendered as a `stack!` layer over the
//! whole shell — see `shell.rs`.
use iced::font::Weight;
use iced::widget::{button, canvas, column, container, mouse_area, row, scrollable, text, text_input, Space};
use iced::{Alignment, Border, Color, Element, Length, Padding};

use crate::color::color;
use crate::fonts;
use crate::state::{self, Message, State};
use crate::ui::search_icon::SearchIcon;
use crate::widgets;

/// A `↑↓ navigate` / `esc close`-style hint, used in the palette's footer.
fn hint(label: &'static str, p: devscribe_core::theme::Palette) -> Element<'static, Message> {
    text(label)
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(13.0))
        .color(color(p.text_muted))
        .into()
}

/// A non-interactive section label ("FILES") splitting the results list —
/// only shown for the contextual "diff" grouping below.
fn section_header(label: &'static str, p: devscribe_core::theme::Palette) -> Element<'static, Message> {
    container(
        text(label)
            .font(fonts::mono(Weight::Semibold))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_muted)),
    )
    .padding(Padding {
        top: 9.0,
        right: 12.0,
        bottom: 4.0,
        left: 12.0,
    })
    .into()
}

fn entry_row(
    i: usize,
    entry: &state::PaletteEntry,
    selected: usize,
    shortcut: Option<String>,
    p: devscribe_core::theme::Palette,
) -> Element<'static, Message> {
    let is_selected = i == selected;
    let label = text(entry.label.clone())
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(15.0))
        .width(Length::Fill)
        .color(if is_selected {
            color(p.text_strong)
        } else {
            color(p.text_body)
        });
    let mut contents = row![label].width(Length::Fill).align_y(Alignment::Center);
    if let Some(keys) = shortcut {
        contents = contents.push(
            text(keys)
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(13.0))
                .color(color(p.text_muted)),
        );
    }
    button(contents)
        .width(Length::Fill)
        .padding(Padding {
            top: 8.0,
            right: 12.0,
            bottom: 8.0,
            left: 12.0,
        })
        .on_press(Message::PaletteRun(entry.action.clone()))
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if is_selected || hovered {
                    Some(color(p.surface_hover).into())
                } else {
                    None
                },
                text_color: color(p.text_strong),
                // The keyboard-selected row also gets a left accent bar,
                // not just a background tint — a11y best practice ("don't
                // convey state through color alone"), and the same visible-
                // focus-indicator pass `text_input` fields got (accessibility
                // pass, item 12).
                border: if is_selected {
                    Border { color: color(p.border_focus), width: 1.5, radius: 0.0.into() }
                } else {
                    Border::default()
                },
                ..button::Style::default()
            }
        })
        .into()
}

pub fn view(state: &State) -> Option<Element<'static, Message>> {
    if !state.palette_open {
        return None;
    }
    let p = crate::state::active_palette(state);

    let entries = state::filtered_palette_entries(state);
    let selected = state.palette_selected.min(entries.len().saturating_sub(1));
    let is_goto_line = state.palette_query.trim_start().starts_with(':');

    // Contextual "Diff:" grouping: whenever the query contains "diff", split
    // results into commands (everything else) and a "FILES" section for the
    // `Open: ...`-labeled file entries, instead of one flat list — matching
    // the mockup's "Diff: open working tree changes" + FILES layout. Pure
    // rendering: `entries`/`selected` (and thus keyboard nav and Enter-to-run)
    // are untouched, indices just get visited in two passes instead of one.
    let is_diff_query = !state.palette_query.is_empty() && state.palette_query.to_ascii_lowercase().contains("diff");
    let rows: Vec<Element<'static, Message>> = if is_diff_query {
        let (file_idx, command_idx): (Vec<usize>, Vec<usize>) =
            (0..entries.len()).partition(|&i| entries[i].label.starts_with("Open: "));
        let mut rows: Vec<Element<'static, Message>> =
            command_idx.iter().map(|&i| entry_row(i, &entries[i], selected, state::palette_shortcut(state, &entries[i].action), p)).collect();
        if !file_idx.is_empty() {
            rows.push(section_header("FILES", p));
            rows.extend(file_idx.iter().map(|&i| entry_row(i, &entries[i], selected, state::palette_shortcut(state, &entries[i].action), p)));
        }
        rows
    } else {
        entries.iter().enumerate().map(|(i, entry)| entry_row(i, entry, selected, state::palette_shortcut(state, &entry.action), p)).collect()
    };

    let results: Element<'static, Message> = if rows.is_empty() {
        let message = if is_goto_line { "Type a line number\u{2026}" } else { "No matches" };
        container(
            text(message)
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(15.0))
                .color(color(p.text_muted)),
        )
        .padding(16.0)
        .into()
    } else {
        scrollable(column(rows))
            .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
            .style(widgets::scrollbar_style(p))
            .height(Length::Fixed(320.0))
            .into()
    };

    let input = text_input("Run anything\u{2026}", &state.palette_query)
        .id(state::palette_query_id())
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(15.0))
        .padding([10.0, 12.0])
        .on_input(Message::PaletteQueryChanged)
        .on_submit(Message::PaletteExecute)
        .style(move |_theme, status| text_input::Style {
            background: Color::TRANSPARENT.into(),
            // Visible keyboard-focus indicator (accessibility pass, item
            // 12) — every `text_input` in this app used to render
            // identically whether focused or not.
            border: if matches!(status, text_input::Status::Focused { .. }) {
                Border { color: color(p.border_focus), width: 1.5, radius: 0.0.into() }
            } else {
                Border { color: Color::TRANSPARENT, width: 0.0, radius: 0.0.into() }
            },
            icon: color(p.text_muted),
            placeholder: color(p.text_muted),
            value: color(p.text_strong),
            selection: {
                let mut c = p.accent_solid;
                c.a = 0.35;
                color(c)
            },
        });

    let mode_badge = container(
        text(if is_goto_line { "Go to Line" } else { "Commands" })
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_muted)),
    )
    .padding([2.0, 8.0])
    .style(move |_theme| container::Style {
        border: Border {
            color: color(p.border_hairline),
            width: 1.5,
            radius: 3.0.into(),
        },
        ..container::Style::default()
    });

    let header = row![
        canvas(SearchIcon { color: color(p.text_muted) })
            .width(Length::Fixed(15.0))
            .height(Length::Fixed(15.0)),
        input,
        mode_badge,
    ]
    .spacing(12.0)
    .align_y(Alignment::Center)
    .padding([10.0, 16.0]);

    let footer = row![
        hint("\u{2191}\u{2193} navigate", p),
        hint("\u{21b5} run", p),
        hint("esc close", p),
    ]
    .spacing(16.0)
    .padding([8.0, 16.0]);

    let panel = container(column![
        header,
        container(Space::new().width(Length::Fill).height(Length::Fixed(1.0))).style(move |_theme| {
            container::Style {
                background: Some(color(p.border_hairline).into()),
                ..container::Style::default()
            }
        }),
        results,
        container(Space::new().width(Length::Fill).height(Length::Fixed(1.0))).style(move |_theme| {
            container::Style {
                background: Some(color(p.border_hairline).into()),
                ..container::Style::default()
            }
        }),
        footer,
    ])
    .width(Length::Fixed(560.0))
    .style(move |_theme| container::Style {
        background: Some(color(p.bg_base).into()),
        border: Border {
            color: color(p.border_accent),
            width: 1.5,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    });

    // Shields the panel from the backdrop below — the footer hints and
    // "No matches" text are plain, non-capturing `text`/`container`, so
    // without this a click on them (or any other dead space in the panel)
    // would fall through to the backdrop's `on_press` and close the
    // palette. Same fix as `settings_panel.rs`'s `panel` shield.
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
    .on_press(Message::ClosePalette);

    let centered = container(panel)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .padding(Padding {
            top: 96.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        });

    Some(iced::widget::stack![backdrop, centered].into())
}
