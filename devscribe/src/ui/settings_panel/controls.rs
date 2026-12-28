//! The controls the settings pages are made of.
use devscribe_core::theme::{self, Accent, Palette, Rgba, SyntaxTheme, ThemeMode};
use iced::font::Weight;
use iced::widget::{Space, button, column, container, mouse_area, row, slider, text};
use iced::{Alignment, Border, Color, Element, Length};

use crate::color::color;
use crate::density::Density;
use crate::fonts;
use crate::state::{
    self, EDITOR_FONT_SIZE_MAX, EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_STEP, MARKDOWN_PREVIEW_ZOOM_MAX, MARKDOWN_PREVIEW_ZOOM_MIN,
    MARKDOWN_PREVIEW_ZOOM_STEP, Message, State, TAB_SIZE_MAX, TAB_SIZE_MIN, TAB_SIZE_STEP, ThemePreview, UI_FONT_SCALE_MAX, UI_FONT_SCALE_MIN,
    UI_FONT_SCALE_STEP,
};
use crate::widgets;

/// A stepper's `-`/`+` button. Always has an `on_press` — even sitting at
/// the min/max, it re-sends the same clamped value rather than going
/// disabled. A disabled `on_press_maybe(None)` button doesn't capture the
/// click, so it falls through to whatever is stacked underneath; here
/// that's the settings modal's backdrop `mouse_area`, which would close the
/// whole panel on a click that was only ever meant to hit a floor/ceiling.
pub(super) fn stepper_button(label: &'static str, p: Palette, message: Message, enabled: bool) -> Element<'static, Message> {
    button(widgets::center_fill(
        text(label)
            .font(fonts::mono(Weight::Bold))
            .size(crate::text_scale::px(15.0))
            .color(if enabled { color(p.text_strong) } else { color(p.text_muted) }),
    ))
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(0.0)
    .on_press(message)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered {
                Some(color(p.surface_hover).into())
            } else {
                None
            },
            border: Border {
                color: color(p.border_hairline),
                width: 1.5,
                radius: 3.0.into(),
            },
            ..button::Style::default()
        }
    })
    .into()
}

pub(super) fn stepper_row(
    value_label: String,
    dec_message: Message,
    inc_message: Message,
    dec_enabled: bool,
    inc_enabled: bool,
    p: Palette,
) -> Element<'static, Message> {
    row![
        stepper_button("\u{2212}", p, dec_message, dec_enabled),
        container(
            text(value_label)
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(15.0))
                .color(color(p.text_strong)),
        )
        .width(Length::Fixed(48.0))
        .align_x(Alignment::Center),
        stepper_button("+", p, inc_message, inc_enabled),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .into()
}

pub(super) fn font_size_row(state: &State, p: Palette) -> Element<'static, Message> {
    let size = state.editor_font_size;
    stepper_row(
        format!("{size:.0}px"),
        Message::SetEditorFontSize((size - EDITOR_FONT_SIZE_STEP).clamp(EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX)),
        Message::SetEditorFontSize((size + EDITOR_FONT_SIZE_STEP).clamp(EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX)),
        size > EDITOR_FONT_SIZE_MIN + f32::EPSILON,
        size < EDITOR_FONT_SIZE_MAX - f32::EPSILON,
        p,
    )
}

pub(super) fn tab_size_row(state: &State, p: Palette) -> Element<'static, Message> {
    let size = state.tab_size;
    stepper_row(
        format!("{size}"),
        Message::SetTabSize(size.saturating_sub(TAB_SIZE_STEP).clamp(TAB_SIZE_MIN, TAB_SIZE_MAX)),
        Message::SetTabSize(size.saturating_add(TAB_SIZE_STEP).clamp(TAB_SIZE_MIN, TAB_SIZE_MAX)),
        size > TAB_SIZE_MIN,
        size < TAB_SIZE_MAX,
        p,
    )
}

/// Presets `tab_limit_row`'s stepper cycles through — `0` is "Off" (no
/// limit), the default.
pub(super) const TAB_LIMIT_PRESETS: [u32; 6] = [0, 5, 8, 12, 20, 30];

/// The open-tab limit (`State::tab_limit`): past it, opening a tab closes
/// the least-recently-used saved, unpinned one.
pub(super) fn tab_limit_row(state: &State, p: Palette) -> Element<'static, Message> {
    let limit = state.tab_limit;
    let idx = TAB_LIMIT_PRESETS.iter().position(|&l| l == limit).unwrap_or(0);
    let dec = TAB_LIMIT_PRESETS[idx.saturating_sub(1)];
    let inc = TAB_LIMIT_PRESETS[(idx + 1).min(TAB_LIMIT_PRESETS.len() - 1)];
    let label = if limit == 0 { "Off".to_string() } else { limit.to_string() };
    stepper_row(
        label,
        Message::SetTabLimit(dec),
        Message::SetTabLimit(inc),
        idx > 0,
        idx + 1 < TAB_LIMIT_PRESETS.len(),
        p,
    )
}

pub(super) fn ui_scale_row(state: &State, p: Palette) -> Element<'static, Message> {
    let scale = state.ui_font_scale;
    stepper_row(
        format!("{:.0}%", scale * 100.0),
        Message::SetUiFontScale((scale - UI_FONT_SCALE_STEP).clamp(UI_FONT_SCALE_MIN, UI_FONT_SCALE_MAX)),
        Message::SetUiFontScale((scale + UI_FONT_SCALE_STEP).clamp(UI_FONT_SCALE_MIN, UI_FONT_SCALE_MAX)),
        scale > UI_FONT_SCALE_MIN + f32::EPSILON,
        scale < UI_FONT_SCALE_MAX - f32::EPSILON,
        p,
    )
}

/// Presets `autosave_row`'s stepper cycles through — `0` is "Off", the
/// default; the rest are common autosave cadences (VS Code's own default is
/// 1000ms "afterDelay", but this app has no debounced-typing autosave, only
/// a flat timer, so seconds-to-minutes presets fit better than sub-second
/// ones).
pub(super) const AUTOSAVE_PRESETS: [u32; 4] = [0, 30, 60, 300];

pub(super) fn autosave_label(secs: u32) -> String {
    match secs {
        0 => "Off".to_string(),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

pub(super) fn autosave_row(state: &State, p: Palette) -> Element<'static, Message> {
    let secs = state.autosave_interval_secs;
    let idx = AUTOSAVE_PRESETS.iter().position(|&s| s == secs).unwrap_or(0);
    let dec = AUTOSAVE_PRESETS[idx.saturating_sub(1)];
    let inc = AUTOSAVE_PRESETS[(idx + 1).min(AUTOSAVE_PRESETS.len() - 1)];
    stepper_row(
        autosave_label(secs),
        Message::SetAutosaveInterval(dec),
        Message::SetAutosaveInterval(inc),
        idx > 0,
        idx + 1 < AUTOSAVE_PRESETS.len(),
        p,
    )
}

/// A setting's name and what it does, with a control other than a switch on
/// the right.
pub(super) fn labelled(title: &'static str, description: &'static str, control: Element<'static, Message>, p: Palette) -> Element<'static, Message> {
    row![
        column![
            text(title).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(15.0)).color(color(p.text_strong)),
            text(description).font(fonts::mono(Weight::Normal)).size(crate::text_scale::px(13.0)).color(color(p.text_muted)),
        ]
        .spacing(2.0)
        .width(Length::Fill),
        control,
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .padding([8.0, 10.0])
    .into()
}

pub(super) fn markdown_zoom_row(state: &State, p: Palette) -> Element<'static, Message> {
    let zoom = state.markdown_preview_zoom;
    stepper_row(
        format!("{:.0}%", zoom * 100.0),
        Message::SetMarkdownPreviewZoom(
            (zoom - MARKDOWN_PREVIEW_ZOOM_STEP).clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX),
        ),
        Message::SetMarkdownPreviewZoom(
            (zoom + MARKDOWN_PREVIEW_ZOOM_STEP).clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX),
        ),
        zoom > MARKDOWN_PREVIEW_ZOOM_MIN + f32::EPSILON,
        zoom < MARKDOWN_PREVIEW_ZOOM_MAX - f32::EPSILON,
        p,
    )
}

/// Dark/Light toggle (2 buttons) — replaces the old ten-named-theme grid.
/// Hovering either button live-previews it app-wide (roadmap item 11)
/// before `on_press` actually commits it.
pub(super) fn theme_mode_row(state: &State, p: Palette) -> Element<'static, Message> {
    let buttons: Vec<Element<'static, Message>> = ThemeMode::ALL
        .into_iter()
        .map(|mode| {
            let active = state.theme_mode == mode;
            let preview = ThemePreview {
                theme_mode: mode,
                accent: state.accent,
                custom_accent: state.custom_accent,
                high_contrast: state.high_contrast,
            };
            let btn = button(
                text(mode.label())
                    .font(fonts::mono(Weight::Medium))
                    .size(crate::text_scale::px(13.0))
                    .color(if active { color(p.accent_solid) } else { color(p.text_body) }),
            )
            .width(Length::Fill)
            .padding([6.0, 10.0])
            .on_press(Message::SetThemeMode(mode))
            .style(move |_theme, status| {
                let hovered = status == button::Status::Hovered;
                button::Style {
                    background: if active {
                        Some(color(p.accent_quiet).into())
                    } else if hovered {
                        Some(color(p.surface_hover).into())
                    } else {
                        None
                    },
                    border: Border {
                        color: if active { color(p.border_accent) } else { color(p.border_hairline) },
                        width: 1.5,
                        radius: 3.0.into(),
                    },
                    ..button::Style::default()
                }
            });
            mouse_area(btn).on_enter(Message::PreviewTheme(preview)).on_exit(Message::ClearThemePreview).into()
        })
        .collect();

    row(buttons).spacing(8.0).into()
}

/// Accent swatch row (6 buttons, one per `Accent` variant) — Maho's
/// dark/light-orthogonal replacement for the old fixed named-theme colors.
pub(super) fn accent_row(state: &State, p: Palette) -> Element<'static, Message> {
    let rows: Vec<Element<'static, Message>> = Accent::ALL
        .chunks(3)
        .map(|chunk| {
            let buttons: Vec<Element<'static, Message>> = chunk
                .iter()
                .map(|&accent| {
                    let active = state.accent == accent && state.custom_accent.is_none();
                    let swatch = devscribe_core::theme::palette(state.theme_mode, accent).accent_solid;
                    let preview = ThemePreview {
                        theme_mode: state.theme_mode,
                        accent,
                        custom_accent: None,
                        high_contrast: state.high_contrast,
                    };
                    let btn = button(
                        row![
                            widgets::dot(color(swatch), 6.0),
                            text(accent.label())
                                .font(fonts::mono(Weight::Medium))
                                .size(crate::text_scale::px(13.0))
                                .color(if active { color(p.accent_solid) } else { color(p.text_body) }),
                        ]
                        .spacing(8.0)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6.0, 10.0])
                    .on_press(Message::SetAccent(accent))
                    .style(move |_theme, status| {
                        let hovered = status == button::Status::Hovered;
                        button::Style {
                            background: if active {
                                Some(color(p.accent_quiet).into())
                            } else if hovered {
                                Some(color(p.surface_hover).into())
                            } else {
                                None
                            },
                            border: Border {
                                color: if active { color(p.border_accent) } else { color(p.border_hairline) },
                                width: 1.5,
                                radius: 3.0.into(),
                            },
                            ..button::Style::default()
                        }
                    });
                    mouse_area(btn).on_enter(Message::PreviewTheme(preview)).on_exit(Message::ClearThemePreview).into()
                })
                .collect();
            row(buttons).spacing(8.0).into()
        })
        .collect();

    column(rows).spacing(8.0).into()
}

/// One RGB channel's labeled slider (0..=255) — dragging it fires
/// `Message::AdjustCustomAccentDraft` with the other two channels held at
/// their current draft value, live-previewing app-wide as it moves
/// (roadmap item 11).
pub(super) fn rgb_slider_row(label: &'static str, draft: (u8, u8, u8), channel: u8, p: Palette) -> Element<'static, Message> {
    let value = match channel {
        0 => draft.0,
        1 => draft.1,
        _ => draft.2,
    };
    row![
        text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)).width(Length::Fixed(14.0)),
        slider(0..=255, value, move |v| {
            let next = match channel {
                0 => (v, draft.1, draft.2),
                1 => (draft.0, v, draft.2),
                _ => (draft.0, draft.1, v),
            };
            Message::AdjustCustomAccentDraft(next.0, next.1, next.2)
        })
        .width(Length::Fill)
        .style(move |_theme, _status| iced::widget::slider::Style {
            rail: iced::widget::slider::Rail {
                backgrounds: (color(p.accent_solid).into(), color(p.surface_raised).into()),
                width: 4.0,
                border: Border { color: color(p.border_hairline), width: 1.0, radius: 2.0.into() },
            },
            handle: iced::widget::slider::Handle {
                shape: iced::widget::slider::HandleShape::Circle { radius: 7.0 },
                background: color(p.bg_base).into(),
                border_width: 1.5,
                border_color: color(p.accent_solid),
            },
        }),
        text(value.to_string()).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)).width(Length::Fixed(28.0)),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .into()
}

/// The custom accent color picker (roadmap item 11) — three RGB sliders
/// live-previewing app-wide as they're dragged, a swatch showing the
/// draft color, and "Apply"/"Reset to preset" actions. Distinct from
/// `accent_row`'s fixed presets above it — this is the "not just presets"
/// half of the item.
pub(super) fn custom_accent_picker(state: &State, p: Palette) -> Element<'static, Message> {
    let draft = state.custom_accent_draft;
    let swatch_color = Rgba::from_rgb8(draft.0, draft.1, draft.2);

    let swatch = container(Space::new().width(Length::Fixed(28.0)).height(Length::Fixed(28.0)))
        .style(move |_theme| container::Style {
            background: Some(color(swatch_color).into()),
            border: Border { color: color(p.border_hairline), width: 1.0, radius: 4.0.into() },
            ..container::Style::default()
        });

    let active = state.custom_accent.is_some();
    let apply = button(text("Apply").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)).color(color(p.bg_base)))
        .padding([5.0, 12.0])
        .on_press(Message::SetCustomAccent(draft.0, draft.1, draft.2))
        .style(move |_theme, _status| button::Style {
            background: Some(color(p.accent_solid).into()),
            border: Border { radius: 3.0.into(), ..Border::default() },
            ..button::Style::default()
        });

    let reset = button(text("Reset to preset").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)).color(color(p.text_muted)))
        .padding([5.0, 12.0])
        .on_press_maybe(active.then_some(Message::ClearCustomAccent))
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if hovered { Some(color(p.surface_hover).into()) } else { None },
                border: Border { color: color(p.border_hairline), width: 1.0, radius: 3.0.into() },
                ..button::Style::default()
            }
        });

    column![
        row![
            swatch,
            column![
                rgb_slider_row("R", draft, 0, p),
                rgb_slider_row("G", draft, 1, p),
                rgb_slider_row("B", draft, 2, p),
            ]
            .spacing(4.0)
            .width(Length::Fill),
        ]
        .spacing(10.0)
        .align_y(Alignment::Center),
        row![apply, reset].spacing(8.0),
    ]
    .spacing(10.0)
    .into()
}

pub(super) fn section_label(label: String, p: Palette) -> Element<'static, Message> {
    text(label)
        .font(fonts::mono(Weight::Bold))
        .size(crate::text_scale::px(13.0))
        .color(color(p.text_muted))
        .into()
}

pub(super) fn density_row(state: &State, p: Palette) -> Element<'static, Message> {
    let options: Vec<Element<'static, Message>> = Density::ALL
        .into_iter()
        .map(|density| {
            let active = state.density == density;
            button(
                text(density.label())
                    .font(fonts::mono(Weight::Medium))
                    .size(crate::text_scale::px(15.0))
                    .color(if active { color(p.accent_solid) } else { color(p.text_body) }),
            )
            .padding([6.0, 14.0])
            .on_press(Message::SetDensity(density))
            .style(move |_theme, status| {
                let hovered = status == button::Status::Hovered;
                button::Style {
                    background: if active {
                        Some(color(p.accent_quiet).into())
                    } else if hovered {
                        Some(color(p.surface_hover).into())
                    } else {
                        None
                    },
                    border: Border {
                        color: if active { color(p.border_accent) } else { color(p.border_hairline) },
                        width: 1.5,
                        radius: 3.0.into(),
                    },
                    ..button::Style::default()
                }
            })
            .into()
        })
        .collect();

    row(options).spacing(8.0).into()
}

/// The syntax color scheme picker — `density_row`'s option-button shape,
/// with each option led by a strip of that scheme's own keyword/type/
/// function/string/number colors (resolved for the current mode) so the
/// choice reads before it's made.
pub(super) fn syntax_theme_row(state: &State, p: Palette) -> Element<'static, Message> {
    let (mode, ..) = state::active_theme(state);
    let options: Vec<Element<'static, Message>> = SyntaxTheme::ALL
        .into_iter()
        .map(|syntax| {
            let active = state.syntax_theme == syntax;
            let sp = theme::apply_syntax_theme(p, mode, syntax);
            let swatches = row([sp.syntax_keyword, sp.syntax_type, sp.syntax_function, sp.syntax_string, sp.syntax_number]
                .into_iter()
                .map(|c| {
                    container(Space::new().width(8.0).height(12.0))
                        .style(move |_| container::Style {
                            background: Some(color(c).into()),
                            border: Border { radius: 1.5.into(), ..Border::default() },
                            ..container::Style::default()
                        })
                        .into()
                }))
            .spacing(2.0);
            button(
                row![
                    swatches,
                    text(syntax.label())
                        .font(fonts::mono(Weight::Medium))
                        .size(crate::text_scale::px(15.0))
                        .color(if active { color(p.accent_solid) } else { color(p.text_body) }),
                ]
                .spacing(10.0)
                .align_y(Alignment::Center),
            )
            .padding([6.0, 14.0])
            .on_press(Message::SetSyntaxTheme(syntax))
            .style(move |_theme, status| {
                let hovered = status == button::Status::Hovered;
                button::Style {
                    background: if active {
                        Some(color(p.accent_quiet).into())
                    } else if hovered {
                        Some(color(p.surface_hover).into())
                    } else {
                        None
                    },
                    border: Border {
                        color: if active { color(p.border_accent) } else { color(p.border_hairline) },
                        width: 1.5,
                        radius: 3.0.into(),
                    },
                    ..button::Style::default()
                }
            })
            .into()
        })
        .collect();

    row(options).spacing(8.0).into()
}

/// One settings switch, as the mockup lays it out: a `--text-body-md`
/// title over a `--text-body-sm`/`--text-muted` line saying what the switch
/// actually does, with the control on the right. The app used to show a
/// single label carrying the *description's* wording ("Show inline problem
/// hints"), which lost the mockup's title ("Inline problem lens") and with
/// it the name the rest of the UI uses for the same feature.
pub(super) fn toggle_row(
    title: &'static str,
    description: &'static str,
    enabled: bool,
    message: Message,
    p: Palette,
) -> Element<'static, Message> {
    button(
        row![
            widgets::dot(if enabled { color(p.accent_solid) } else { color(p.text_muted) }, 6.0),
            column![
                text(title)
                    .font(fonts::mono(Weight::Medium))
                    .size(crate::text_scale::px(15.0))
                    .color(color(p.text_strong)),
                text(description)
                    .font(fonts::mono(Weight::Normal))
                    .size(crate::text_scale::px(13.0))
                    .color(color(p.text_muted)),
            ]
            .spacing(2.0),
            iced::widget::Space::new().width(Length::Fill),
            text(if enabled { "ON" } else { "OFF" })
                .font(fonts::mono(Weight::Bold))
                .size(crate::text_scale::px(13.0))
                .color(if enabled { color(p.status_success) } else { color(p.text_muted) }),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([8.0, 10.0])
    .on_press(message)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered {
                Some(color(p.surface_hover).into())
            } else {
                None
            },
            border: Border {
                color: color(p.border_hairline),
                width: 1.5,
                radius: 3.0.into(),
            },
            ..button::Style::default()
        }
    })
    .into()
}

/// A non-interactive status row: a colored dot, a name, and a status label
/// pushed to the right — shared by Languages' language-server row and
/// About's matching summary row, both driven by the same
/// `LspStatus::describe`.
pub(super) fn status_row(name: &'static str, status_color: Color, status_label: String, p: Palette) -> Element<'static, Message> {
    container(
        row![
            widgets::dot(status_color, 6.0),
            text(name)
                .font(fonts::mono(Weight::Semibold))
                .size(crate::text_scale::px(15.0))
                .color(color(p.text_strong))
                .width(Length::Fill),
            text(status_label)
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(13.0))
                .color(status_color),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([8.0, 10.0])
    .style(move |_theme| container::Style {
        border: Border {
            color: color(p.border_hairline),
            width: 1.5,
            radius: 3.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

pub(super) fn about_button(label: &'static str, message: Option<Message>, p: Palette) -> Element<'static, Message> {
    let text_color = if message.is_some() { color(p.text_strong) } else { color(p.text_muted) };
    button(text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)).color(text_color))
        .padding([6.0, 12.0])
        .on_press_maybe(message)
        .style(move |_theme, status| button::Style {
            background: (status == button::Status::Hovered).then(|| color(p.surface_hover).into()),
            border: Border { color: color(p.border_hairline), width: 1.5, radius: 3.0.into() },
            ..button::Style::default()
        })
        .into()
}

/// A line of explanatory text under a section.
pub(super) fn note_line(label: String, p: Palette) -> Element<'static, Message> {
    colored_note(label, color(p.text_muted))
}

pub(super) fn colored_note(label: String, tone: Color) -> Element<'static, Message> {
    container(text(label).font(fonts::mono(Weight::Normal)).size(crate::text_scale::px(13.0)).color(tone))
        .padding([0.0, 10.0])
        .into()
}

/// Which of Edit/Split/Preview Notes shows.
pub(super) fn notes_layout_row(state: &State, p: Palette) -> Element<'static, Message> {
    row(state::MdLayout::ALL.into_iter().map(|layout| {
        let active = state.md_layout == layout;
        button(text(layout.label()).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(14.0)))
            .padding([6.0, 14.0])
            .on_press(Message::SetMdLayout(layout))
            .style(move |_theme, status| {
                let hovered = status == button::Status::Hovered;
                button::Style {
                    background: if active {
                        Some(color(p.accent_solid).into())
                    } else if hovered {
                        Some(color(p.surface_hover).into())
                    } else {
                        None
                    },
                    text_color: if active { color(p.accent_on) } else { color(p.text_body) },
                    border: Border { color: color(p.border_hairline), width: 1.0, radius: 3.0.into() },
                    ..button::Style::default()
                }
            })
            .into()
    }))
    .spacing(6.0)
    .into()
}
