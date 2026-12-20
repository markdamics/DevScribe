//! The dialogs that guard unsaved work (`state::safety`): "Save changes?",
//! "changed on disk" and "recover unsaved changes?". Same centered panel
//! over a backdrop as `open_project_prompt`, but with a dimmed backdrop:
//! nothing behind them reacts until they're answered.
use devscribe_core::diff::DiffLineKind;
use devscribe_core::theme::{Palette, Rgba};
use iced::font::Weight;
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, text};
use iced::{Alignment, Border, Color, Element, Length};

use crate::color::color;
use crate::fonts;
use crate::state::{self, CloseAction, CompareRow, Message, State};

/// File names listed before the rest are summed up.
const MAX_NAMES: usize = 6;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Plain,
    Danger,
}

fn tint(c: Rgba, alpha: f32) -> Color {
    Color { a: alpha, ..color(c) }
}

pub fn view(state: &State, p: Palette) -> Option<Element<'_, Message>> {
    // At most one at a time. A conflict can come up while closing, and has
    // to be settled before that can go on.
    disk_conflict(state, p).or_else(|| close_prompt(state, p)).or_else(|| recovery(state, p))
}

fn close_prompt(state: &State, p: Palette) -> Option<Element<'_, Message>> {
    let prompt = state.close_prompt.as_ref()?;
    let names: Vec<String> = prompt.unsaved.iter().map(|path| file_name(path)).collect();
    let title = match names.as_slice() {
        [name] => format!("Save changes to {name}?"),
        names => format!("Save changes to {} files?", names.len()),
    };
    let what = match prompt.action {
        CloseAction::Tabs(_) => "before closing",
        CloseAction::Window => "before closing the window",
        CloseAction::Project => "before closing the project",
        CloseAction::OpenProject(_) | CloseAction::ShowLoadedProject(_) => "before opening the other project",
    };
    let mut body = column![note(format!("Your edits are lost if you don't save them {what}."), p)].spacing(8.0);
    if names.len() > 1 {
        body = body.push(name_list(names, p));
    }
    let save = if prompt.unsaved.len() > 1 { "Save all" } else { "Save" };
    Some(dialog(
        title,
        body.into(),
        vec![
            action("Don't save", Message::ClosePromptDiscard, Kind::Danger, p),
            Space::new().width(Length::Fill).into(),
            action("Cancel", Message::SafetyPromptDismiss, Kind::Plain, p),
            action(save, Message::ClosePromptSave, Kind::Primary, p),
        ],
        440.0,
        p,
    ))
}

fn disk_conflict(state: &State, p: Palette) -> Option<Element<'_, Message>> {
    let conflict = state.disk_conflict.as_ref()?;
    let mut body = column![
        note("Another program changed this file while you had unsaved edits. Which version do you want to keep?", p),
        text(state::shorten_home(&conflict.path))
            .font(fonts::mono(Weight::Light))
            .size(crate::text_scale::px(12.0))
            .color(color(p.text_muted)),
    ]
    .spacing(8.0);
    let mut actions = Vec::new();
    let mut width = 560.0;
    if let Some(rows) = &conflict.comparison {
        width = 760.0;
        body = body.push(comparison(rows, p));
    } else {
        actions.push(action("Compare", Message::DiskConflictCompare, Kind::Plain, p));
    }
    actions.extend([
        Space::new().width(Length::Fill).into(),
        action("Cancel", Message::SafetyPromptDismiss, Kind::Plain, p),
        action("Use version on disk", Message::DiskConflictReload, Kind::Danger, p),
        action("Keep mine", Message::DiskConflictOverwrite, Kind::Primary, p),
    ]);
    Some(dialog(format!("{} changed on disk", file_name(&conflict.path)), body.into(), actions, width, p))
}

fn recovery(state: &State, p: Palette) -> Option<Element<'_, Message>> {
    let offer = state.recovery_offer.as_ref()?;
    let names = offer.backups.iter().map(|b| b.name.clone()).collect();
    let body = column![
        note("DevScribe didn't close normally last time. These had changes that weren't saved:", p),
        name_list(names, p),
        note("Restoring opens them as unsaved tabs. The files themselves aren't touched.", p),
    ]
    .spacing(8.0);
    Some(dialog(
        "Recover unsaved changes?".into(),
        body.into(),
        vec![
            action("Discard", Message::RecoveryDiscard, Kind::Danger, p),
            Space::new().width(Length::Fill).into(),
            action("Not now", Message::SafetyPromptDismiss, Kind::Plain, p),
            action("Restore", Message::RecoveryRestore, Kind::Primary, p),
        ],
        480.0,
        p,
    ))
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

fn note<'a>(content: impl text::IntoFragment<'a>, p: Palette) -> Element<'a, Message> {
    text(content).font(fonts::sans(Weight::Normal)).size(crate::text_scale::px(14.0)).color(color(p.text_muted)).into()
}

fn name_list(names: Vec<String>, p: Palette) -> Element<'static, Message> {
    let more = names.len().saturating_sub(MAX_NAMES);
    let mut list: Vec<String> = names.into_iter().take(MAX_NAMES).collect();
    if more > 0 {
        list.push(format!("\u{2026} and {more} more"));
    }
    column(list.into_iter().map(|name| {
        text(name).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)).color(color(p.text_strong)).into()
    }))
    .spacing(3.0)
    .into()
}

fn comparison(rows: &[CompareRow], p: Palette) -> Element<'_, Message> {
    let line = |content: String, text_color, background: Option<Color>| -> Element<'_, Message> {
        container(
            text(content)
                .font(fonts::mono(Weight::Normal))
                .size(crate::text_scale::px(12.5))
                .color(text_color)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .width(Length::Fill)
        .padding([1.0, 8.0])
        .style(move |_theme| container::Style { background: background.map(Into::into), ..container::Style::default() })
        .into()
    };
    let lines = column(rows.iter().map(|row| match row {
        CompareRow::Gap => line("\u{22ef}".into(), color(p.text_faint), None),
        CompareRow::Line(DiffLineKind::Equal, s) => line(format!("  {s}"), color(p.text_muted), None),
        CompareRow::Line(DiffLineKind::Delete, s) => {
            line(format!("- {s}"), color(p.text_strong), Some(tint(p.status_danger, 0.16)))
        }
        CompareRow::Line(DiffLineKind::Insert, s) => {
            line(format!("+ {s}"), color(p.text_strong), Some(tint(p.status_success, 0.16)))
        }
    }));
    column![
        text("- on disk    + yours").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)),
        container(scrollable(lines).width(Length::Fill)).max_height(340.0).style(move |_theme| container::Style {
            background: Some(color(p.editor_bg).into()),
            border: Border { color: color(p.border_hairline), width: 1.0, radius: 3.0.into() },
            ..container::Style::default()
        }),
    ]
    .spacing(4.0)
    .into()
}

fn action(label: &'static str, message: Message, kind: Kind, p: Palette) -> Element<'static, Message> {
    button(text(label).font(fonts::sans(Weight::Semibold)).size(crate::text_scale::px(13.5)))
        .padding([7.0, 14.0])
        .on_press(message)
        .style(move |_theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (background, text_color, border) = match kind {
                Kind::Primary => (Some(color(p.accent_solid)), color(p.accent_on), color(p.accent_solid)),
                Kind::Plain => (hovered.then(|| color(p.surface_hover)), color(p.text_strong), color(p.border_strong)),
                Kind::Danger => {
                    (hovered.then(|| tint(p.status_danger, 0.16)), color(p.status_danger), color(p.border_strong))
                }
            };
            button::Style {
                background: background.map(Into::into),
                text_color,
                border: Border { color: border, width: 1.5, radius: 3.0.into() },
                ..button::Style::default()
            }
        })
        .into()
}

fn dialog<'a>(
    title: String,
    body: Element<'a, Message>,
    actions: Vec<Element<'a, Message>>,
    width: f32,
    p: Palette,
) -> Element<'a, Message> {
    let panel = container(
        column![
            text(title).font(fonts::display(Weight::Bold)).size(crate::text_scale::px(18.0)).color(color(p.text_strong)),
            body,
            Space::new().height(Length::Fixed(4.0)),
            row(actions).spacing(8.0).align_y(Alignment::Center),
        ]
        .spacing(10.0),
    )
    .max_width(width)
    .padding(18.0)
    .style(move |_theme| container::Style {
        background: Some(color(p.surface_raised).into()),
        border: Border { color: color(p.border_accent), width: 1.5, radius: 5.0.into() },
        ..container::Style::default()
    });
    let centered = container(mouse_area(panel).on_press(Message::Noop))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(20.0)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center);
    // `opaque` keeps clicks, scrolling and hovering from reaching the editor.
    let backdrop = iced::widget::opaque(
        mouse_area(container(Space::new()).width(Length::Fill).height(Length::Fill).style(|_theme| container::Style {
            background: Some(Color { a: 0.45, ..Color::BLACK }.into()),
            ..container::Style::default()
        }))
        .on_press(Message::SafetyPromptDismiss),
    );
    iced::widget::stack![backdrop, centered].into()
}

#[cfg(test)]
#[path = "../tests/safety_prompts.rs"]
mod tests;
