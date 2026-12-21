//! A history tab: the commits that changed one file on the left, what the
//! selected one changed on the right (`state::file_history`).
use std::path::Path;

use devscribe_core::theme::{Palette, Rgba};
use iced::font::Weight;
use iced::widget::{column, container, row, scrollable, text};
use iced::{Alignment, Element, Length};

use super::dock::{both_scrollbars, label, lines_view, list_row, Line};
use crate::color::color;
use crate::fonts;
use crate::state::{self, HistoryMsg, HistoryPanel, Message, State};
use crate::widgets;

/// The tab's name in the tab bar: `"lib.rs — history"`.
pub fn tab_title(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{name} \u{2014} history")
}

pub fn view<'a>(state: &'a State, path: &Path, p: Palette) -> Element<'a, Message> {
    let Some(panel) = state::find_history(state, path) else {
        return widgets::placeholder("This history tab is gone", p);
    };
    let name = panel.path.strip_prefix(&state.root).unwrap_or(&panel.path).display().to_string();
    let title = text(format!("History of {name}"))
        .font(fonts::sans(Weight::Semibold))
        .size(crate::text_scale::px(15.0))
        .color(color(p.text_strong))
        .wrapping(text::Wrapping::None);
    let restore = panel.selected_commit().map(|_| Message::History(HistoryMsg::Restore(panel.path.clone())));
    let refresh = (!panel.loading).then(|| Message::History(HistoryMsg::Open(Some(panel.path.clone()))));
    let header = row![
        container(title).width(Length::Fill).clip(true),
        widgets::small_button("Refresh", refresh, p),
        widgets::small_button("Restore this version", restore, p),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let content = column![container(header).padding([10.0, 16.0]), widgets::hline(color(p.border_hairline)), body(panel, p)];
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme| container::Style { background: Some(color(p.editor_bg).into()), ..container::Style::default() })
        .into()
}

fn body(panel: &HistoryPanel, p: Palette) -> Element<'_, Message> {
    if panel.commits.is_empty() {
        let note = match &panel.error {
            _ if panel.loading => "Reading history\u{2026}".to_string(),
            Some(error) => error.clone(),
            None => "This file hasn't been committed yet".to_string(),
        };
        return widgets::placeholder(note, p);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let commits: Vec<Element<'_, Message>> = panel
        .commits
        .iter()
        .enumerate()
        .map(|(index, commit)| {
            let when = devscribe_core::git_cli::relative_time(now - commit.time);
            let id: String = commit.id.chars().take(7).collect();
            let content = column![
                text(&commit.summary)
                    .font(fonts::sans(Weight::Medium))
                    .size(crate::text_scale::px(14.0))
                    .wrapping(text::Wrapping::None),
                label(format!("{} \u{b7} {when} \u{b7} {id}", commit.author), p.text_muted),
            ]
            .spacing(2.0);
            let message = Message::History(HistoryMsg::Select(panel.path.clone(), index));
            let row = container(content).padding([3.0, 0.0]).clip(true);
            list_row(row.into(), panel.selected == Some(index), message, p)
        })
        .collect();
    let list = scrollable(column(commits).padding([4.0, 0.0]))
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .width(Length::Fixed(360.0))
        .height(Length::Fill);

    let patch: Element<'_, Message> = match &panel.patch {
        None => widgets::placeholder("", p),
        Some(Err(error)) => widgets::placeholder(error.clone(), p),
        Some(Ok(patch)) => patch_view(patch, p),
    };
    row![list, widgets::vline(color(p.border_hairline)), patch].height(Length::Fill).into()
}

/// How many lines of a patch are shown.
const MAX_PATCH_LINES: usize = 5_000;

fn patch_view(patch: &str, p: Palette) -> Element<'static, Message> {
    let tinted = |tint: Rgba| Some(color(Rgba { a: 0.14, ..tint }));
    // Past the file names and index line, which the list already says.
    let lines: Vec<&str> = patch.lines().skip_while(|l| !l.starts_with("@@")).take(MAX_PATCH_LINES).collect();
    if lines.is_empty() {
        return widgets::placeholder("No changes to the text in this commit", p);
    }
    let content = lines_view(
        lines.len(),
        0..lines.len(),
        |index| {
            let text = lines[index];
            let (tint, background) = match text.as_bytes().first() {
                Some(b'+') => (p.text_strong, tinted(p.status_success)),
                Some(b'-') => (p.text_strong, tinted(p.status_danger)),
                Some(b'@') => (p.text_muted, None),
                _ => (p.text_body, None),
            };
            Line { text: text.to_string(), tint, background, open: None }
        },
        p,
    );
    let mut content = column![content].padding([4.0, 0.0]);
    if patch.lines().count() > MAX_PATCH_LINES {
        content = content.push(container(label("The rest isn't shown".into(), p.text_muted)).padding([4.0, 12.0]));
    }
    scrollable(content).direction(both_scrollbars()).style(widgets::scrollbar_style(p)).width(Length::Fill).height(Length::Fill).into()
}
