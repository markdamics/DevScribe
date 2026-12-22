//! The chat panel's AI change controls (kit #74, #75): the strip above the
//! composer with "Undo last turn" and "Review changes", the undo
//! confirmation, and the review itself — every file the agent changed,
//! hunk by hunk, each with Accept and Reject. State lives in
//! `state::ai_changes`.
use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{button, column, container, row, scrollable, text, Space};
use iced::{Alignment, Border, Color, Element, Length};

use crate::color::color;
use crate::fonts;
use crate::state::{review_hunk_lines, AiChangesMsg, Message, ReviewFile, State};
use crate::widgets;

/// Most lines of one hunk shown before "… N more".
const HUNK_LINE_LIMIT: usize = 40;

fn msg(message: AiChangesMsg) -> Message {
    Message::AiChanges(message)
}

/// A small bordered button; `accent` fills it with the accent color.
pub fn small_button(label: impl Into<String>, message: Option<Message>, accent: bool, p: Palette) -> Element<'static, Message> {
    let enabled = message.is_some();
    let mut b = button(text(label.into()).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)))
        .padding([2.0, 8.0])
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered && enabled;
            button::Style {
                background: Some(color(match (accent, hovered) {
                    (true, false) => p.accent_solid,
                    (true, true) => p.accent_solid_hover,
                    (false, true) => p.surface_hover,
                    (false, false) => p.surface_raised,
                }).into()),
                text_color: if !enabled {
                    color(p.text_faint)
                } else if accent {
                    color(p.accent_on)
                } else {
                    color(p.text_strong)
                },
                border: Border { color: color(p.border_hairline), width: if accent { 0.0 } else { 1.0 }, radius: 3.0.into() },
                ..button::Style::default()
            }
        });
    if let Some(message) = message {
        b = b.on_press(message);
    }
    b.into()
}

/// One diff line: a `-`/`+`/` ` sign and the text, tinted.
pub fn diff_line(sign: char, line: &str, p: Palette) -> Element<'static, Message> {
    let (tint, fg) = match sign {
        '-' => (Some(p.status_danger), p.status_danger),
        '+' => (Some(p.status_success), p.status_success),
        _ => (None, p.text_muted),
    };
    container(
        row![
            text(sign.to_string()).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(13.0)).color(color(fg)),
            text(line.replace('\t', "    ")).font(fonts::mono(Weight::Normal)).size(crate::text_scale::px(13.0)).color(color(p.text_body)),
        ]
        .spacing(6.0),
    )
    .width(Length::Fill)
    .padding([0.0, 6.0])
    .style(move |_theme| container::Style {
        background: tint.map(|t| Color { a: 0.12, ..color(t) }.into()),
        ..container::Style::default()
    })
    .into()
}

fn more_lines(count: usize, p: Palette) -> Element<'static, Message> {
    text(format!("\u{2026} {count} more line{}", if count == 1 { "" } else { "s" }))
        .font(fonts::mono(Weight::Normal))
        .size(crate::text_scale::px(12.0))
        .color(color(p.text_faint))
        .into()
}

/// The strip above the composer: undo the last turn, open the review, or
/// confirm an undo that would overwrite newer changes. `None` when there's
/// nothing to offer.
pub fn changes_strip(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let changes = &state.ai_changes;
    if let Some(confirm) = &changes.confirm_undo {
        let names: Vec<String> = confirm
            .changed
            .iter()
            .take(3)
            .map(|path| path.strip_prefix(&state.root).unwrap_or(path).display().to_string())
            .collect();
        let more = confirm.changed.len().saturating_sub(names.len());
        let list = if more > 0 { format!("{} and {more} more", names.join(", ")) } else { names.join(", ") };
        let row = row![
            text(format!("Changed since that turn: {list}. Undo anyway?"))
                .font(fonts::sans(Weight::Medium))
                .size(crate::text_scale::px(13.0))
                .color(color(p.status_warning))
                .width(Length::Fill),
            small_button("Undo anyway", Some(msg(AiChangesMsg::UndoTurn { id: confirm.id, force: true })), true, p),
            small_button("Cancel", Some(msg(AiChangesMsg::CancelUndo)), false, p),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center);
        return Some(strip_container(row.into(), p));
    }

    let undo = changes.last_undoable().filter(|_| !state.chat.turn_active);
    let (files, added, removed) = changes.review_totals();
    if undo.is_none() && files == 0 {
        return None;
    }
    let mut items: Vec<Element<'static, Message>> = Vec::new();
    if let Some(turn) = undo {
        let count = turn.files.len();
        let label = format!("\u{21b6} Undo last turn \u{b7} {count} file{}", if count == 1 { "" } else { "s" });
        items.push(widgets::tooltip(
            small_button(label, Some(msg(AiChangesMsg::UndoTurn { id: turn.id, force: false })), false, p),
            "Put every file the AI changed in its last turn back the way it was",
            p,
        ));
    }
    items.push(Space::new().width(Length::Fill).into());
    if files > 0 {
        let label = if changes.review_open {
            "Back to chat".to_string()
        } else {
            format!("Review changes \u{b7} {files} file{} +{added} \u{2212}{removed}", if files == 1 { "" } else { "s" })
        };
        items.push(small_button(label, Some(msg(AiChangesMsg::ToggleReview)), !changes.review_open, p));
    }
    Some(strip_container(row(items).spacing(8.0).align_y(Alignment::Center).into(), p))
}

fn strip_container(content: Element<'static, Message>, p: Palette) -> Element<'static, Message> {
    container(content)
        .width(Length::Fill)
        .padding([6.0, 12.0])
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_sunken).into()),
            border: Border { color: color(p.border_hairline), width: 1.0, radius: 0.0.into() },
            ..container::Style::default()
        })
        .into()
}

fn file_section(state: &State, path: &std::path::Path, file: &ReviewFile, p: Palette) -> Element<'static, Message> {
    let shown = path.strip_prefix(&state.root).unwrap_or(path).display().to_string();
    let status = match (&file.baseline, &file.current) {
        (None, _) => " (new file)",
        (_, None) => " (deleted)",
        _ => "",
    };
    let header = row![
        button(text(format!("{shown}{status}")).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(13.0)))
            .padding(0.0)
            .on_press(msg(AiChangesMsg::Open(path.to_path_buf(), file.hunks.first().map_or(0, |h| h.new.start))))
            .style(move |_theme, status| button::Style {
                text_color: if status == button::Status::Hovered { color(p.accent_solid) } else { color(p.text_strong) },
                ..button::Style::default()
            }),
        text(format!("+{} \u{2212}{}", file.added, file.removed)).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)),
        Space::new().width(Length::Fill),
        small_button("Accept file", Some(msg(AiChangesMsg::AcceptFile(path.to_path_buf()))), false, p),
        small_button("Reject file", Some(msg(AiChangesMsg::RejectFile(path.to_path_buf()))), false, p),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let mut body: Vec<Element<'static, Message>> = vec![header.into()];
    if file.hunks.is_empty() {
        body.push(text("Empty file").font(fonts::mono(Weight::Normal)).size(crate::text_scale::px(12.0)).color(color(p.text_faint)).into());
    }
    for (index, hunk) in file.hunks.iter().enumerate() {
        let (removed, added) = review_hunk_lines(file, hunk);
        let line_label = format!("line {}", hunk.new.start + 1);
        let hunk_header = row![
            button(text(line_label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)))
                .padding(0.0)
                .on_press(msg(AiChangesMsg::Open(path.to_path_buf(), hunk.new.start)))
                .style(move |_theme, status| button::Style {
                    text_color: if status == button::Status::Hovered { color(p.accent_solid) } else { color(p.text_muted) },
                    ..button::Style::default()
                }),
            Space::new().width(Length::Fill),
            small_button("Accept", Some(msg(AiChangesMsg::AcceptHunk(path.to_path_buf(), index))), false, p),
            small_button("Reject", Some(msg(AiChangesMsg::RejectHunk(path.to_path_buf(), index))), false, p),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center);
        let mut lines: Vec<Element<'static, Message>> = Vec::new();
        let total = removed.len() + added.len();
        for line in removed.iter().map(|l| ('-', *l)).chain(added.iter().map(|l| ('+', *l))).take(HUNK_LINE_LIMIT) {
            lines.push(diff_line(line.0, line.1, p));
        }
        if total > HUNK_LINE_LIMIT {
            lines.push(more_lines(total - HUNK_LINE_LIMIT, p));
        }
        body.push(
            container(column![hunk_header, column(lines)].spacing(4.0))
                .width(Length::Fill)
                .padding(6.0)
                .style(move |_theme| container::Style {
                    background: Some(color(p.surface_card).into()),
                    border: Border { color: color(p.border_hairline), width: 1.0, radius: 3.0.into() },
                    ..container::Style::default()
                })
                .into(),
        );
    }
    column(body).spacing(6.0).into()
}

fn section_label(label: &'static str, p: Palette) -> Element<'static, Message> {
    text(label).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)).into()
}

/// The review, shown in place of the transcript while
/// `AiChanges::review_open`.
pub fn review_view(state: &State, p: Palette) -> Element<'static, Message> {
    let changes = &state.ai_changes;
    let (files, added, removed) = changes.review_totals();
    let header = row![
        text(format!("AI CHANGES \u{2014} {files} file{} +{added} \u{2212}{removed}", if files == 1 { "" } else { "s" }))
            .font(fonts::mono(Weight::Bold))
            .size(crate::text_scale::px(13.0))
            .color(color(p.accent_solid)),
        Space::new().width(Length::Fill),
        small_button("Accept all", Some(msg(AiChangesMsg::AcceptAll)), true, p),
        small_button("Reject all", Some(msg(AiChangesMsg::RejectAll)), false, p),
        small_button("\u{2715}", Some(msg(AiChangesMsg::CloseReview)), false, p),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let mut items: Vec<Element<'static, Message>> = vec![
        header.into(),
        text("Accept keeps a change; Reject puts the old lines back in the file. Files the AI changed since you last reviewed are listed here.")
            .font(fonts::sans(Weight::Normal))
            .size(crate::text_scale::px(12.0))
            .color(color(p.text_muted))
            .into(),
    ];
    if changes.review.is_empty() {
        items.push(text("Nothing left to review.").font(fonts::sans(Weight::Normal)).size(crate::text_scale::px(13.0)).color(color(p.text_faint)).into());
    }
    for (path, file) in &changes.review {
        items.push(widgets::hline(color(p.border_hairline)));
        items.push(file_section(state, path, file, p));
    }

    let turns: Vec<_> = changes.checkpoints.iter().rev().filter(|c| !c.files.is_empty()).collect();
    if !turns.is_empty() {
        items.push(widgets::hline(color(p.border_hairline)));
        items.push(section_label("TURNS", p));
        for turn in turns {
            let count = turn.files.len();
            let label = format!("{} \u{b7} {count} file{}", turn.prompt, if count == 1 { "" } else { "s" });
            let action: Element<'static, Message> = if turn.undone {
                text("undone").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_faint)).into()
            } else {
                let enabled = turn.finished && !state.chat.turn_active;
                widgets::tooltip(
                    small_button("Undo", enabled.then(|| msg(AiChangesMsg::UndoTurn { id: turn.id, force: false })), false, p),
                    "Undo this turn and every turn after it",
                    p,
                )
            };
            items.push(
                row![
                    text(label)
                        .font(fonts::sans(Weight::Normal))
                        .size(crate::text_scale::px(13.0))
                        .color(color(if turn.undone { p.text_faint } else { p.text_body }))
                        .width(Length::Fill),
                    action,
                ]
                .spacing(8.0)
                .align_y(Alignment::Center)
                .into(),
            );
        }
    }

    scrollable(column(items).spacing(10.0).padding(16.0).width(Length::Fill))
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
