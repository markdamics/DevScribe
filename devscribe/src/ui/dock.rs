//! The bottom dock: tasks with their output (`state::dock`). Its line list
//! is shared with the history tab (`history_view`).
use devscribe_core::tasks::LineKind;
use devscribe_core::theme::{Palette, Rgba};
use iced::font::Weight;
use iced::widget::{button, column, container, mouse_area, responsive, row, scrollable, text, Space};
use iced::{Alignment, Border, Color, Element, Length};

use crate::color::color;
use crate::fonts;
use crate::state::{self, DockMsg, DockTab, Message, State, TaskMsg, TaskRun, TaskStatus};
use crate::widgets;

/// One output or patch line. Fixed, so only the lines in view are built.
const LINE_HEIGHT: f32 = 19.0;
const TEXT_SIZE: f32 = 13.0;
const OVERSCAN: usize = 6;
/// Longer lines are cut off; the whole text can be copied.
const MAX_LINE_CHARS: usize = 600;

fn resize_handle(p: Palette) -> Element<'static, Message> {
    mouse_area(container(Space::new().width(Length::Fill).height(Length::Fixed(4.0))).width(Length::Fill).style(move |_theme| {
        container::Style { background: Some(color(p.border_hairline).into()), ..container::Style::default() }
    }))
    .interaction(iced::mouse::Interaction::ResizingVertically)
    .on_press(Message::Dock(DockMsg::ResizeStarted))
    .into()
}

pub fn view(state: &State, p: Palette) -> Option<Element<'_, Message>> {
    let DockTab::Tasks = state.dock?;
    let title = text("TASKS").font(fonts::mono(Weight::Semibold)).size(crate::text_scale::px(12.0)).color(color(p.text_muted));
    let header = row![title].spacing(6.0).align_y(Alignment::Center);
    let header = tasks_header(state, header, p).push(widgets::text_button("\u{2715}", Message::Dock(DockMsg::Close), p));
    let body = tasks_body(state, p);
    let panel = container(column![container(header).padding([6.0, 12.0]), widgets::hline(color(p.border_hairline)), body])
        .width(Length::Fill)
        .height(Length::Fixed(state.dock_height - 4.0))
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_base).into()),
            border: Border { color: color(p.border_hairline), width: 1.0, radius: 0.0.into() },
            ..container::Style::default()
        });
    Some(column![resize_handle(p), panel].width(Length::Fill).into())
}

pub(super) fn label(content: String, tint: Rgba) -> Element<'static, Message> {
    text(content)
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(12.5))
        .color(color(tint))
        .wrapping(text::Wrapping::None)
        .into()
}

type Header<'a> = iced::widget::Row<'a, Message>;

/// How a task is doing, in a few words.
pub fn task_status(run: &TaskRun, p: Palette) -> (String, Rgba) {
    match &run.status {
        TaskStatus::Running if run.stopping => ("stopping\u{2026}".into(), p.status_warning),
        TaskStatus::Running => ("running\u{2026}".into(), p.status_info),
        TaskStatus::Finished(Some(0), took) => (format!("done in {:.1} s", took.as_secs_f32()), p.status_success),
        TaskStatus::Finished(Some(code), took) => {
            (format!("failed (exit code {code}) after {:.1} s", took.as_secs_f32()), p.status_danger)
        }
        TaskStatus::Finished(None, _) => ("stopped".into(), p.status_warning),
        TaskStatus::Failed(error) => (format!("couldn't start: {error}"), p.status_danger),
    }
}

fn tasks_header<'a>(state: &'a State, mut header: Header<'a>, p: Palette) -> Header<'a> {
    let input = widgets::field("Run a command\u{2026}", &state.tasks.input, |t| Message::Task(TaskMsg::Input(t)), p)
        .on_submit(Message::Task(TaskMsg::RunInput))
        .width(Length::Fixed(260.0));
    header = header.push(Space::new().width(Length::Fixed(6.0))).push(input);

    let Some(run) = &state.tasks.run else {
        return header.push(Space::new().width(Length::Fill));
    };
    let (status, tint) = task_status(run, p);
    header = header
        .push(container(label(format!("{} \u{2014} {status}", run.task.label), tint)).width(Length::Fill).clip(true));
    if run.status == TaskStatus::Running {
        if let Some(url) = &run.url {
            let open = Message::Task(TaskMsg::OpenUrl(url.clone()));
            header = header.push(widgets::small_button("Open in browser", Some(open), p));
        }
        let stop = if run.stopping { "Force stop" } else { "Stop" };
        header = header.push(widgets::small_button(stop, Some(Message::Task(TaskMsg::Stop)), p));
    } else {
        header = header.push(widgets::small_button("Run again", Some(Message::Task(TaskMsg::Rerun)), p));
    }
    header.push(widgets::small_button("Copy", (!run.lines.is_empty()).then_some(Message::Task(TaskMsg::CopyOutput)), p))
}

fn tasks_body(state: &State, p: Palette) -> Element<'_, Message> {
    let commands: Vec<Element<'_, Message>> = state
        .tasks
        .detected
        .iter()
        .map(|task| {
            let running = state.tasks.run.as_ref().is_some_and(|run| run.task == *task && run.status == TaskStatus::Running);
            let content = text(&task.label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(TEXT_SIZE));
            list_row(content.into(), running, Message::Task(TaskMsg::Run(task.clone())), p)
        })
        .collect();
    let list = scrollable(column(commands).padding([4.0, 0.0]))
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .width(Length::Fixed(200.0))
        .height(Length::Fill);

    let output: Element<'_, Message> = match &state.tasks.run {
        None => widgets::placeholder("Pick a command on the left, or type one above", p),
        Some(run) if run.lines.is_empty() => {
            let waiting = if run.status == TaskStatus::Running { "No output yet" } else { "No output" };
            widgets::placeholder(waiting, p)
        }
        Some(run) => output_view(state, run, p),
    };
    let mut body = row![].height(Length::Fill);
    if !state.tasks.detected.is_empty() {
        body = body.push(list).push(widgets::vline(color(p.border_hairline)));
    }
    body.push(output).into()
}

pub(super) fn list_row<'a>(content: Element<'a, Message>, active: bool, message: Message, p: Palette) -> Element<'a, Message> {
    button(content)
        .width(Length::Fill)
        .padding([4.0, 12.0])
        .on_press(message)
        .style(move |_theme, status| button::Style {
            background: if active {
                Some(color(Rgba { a: 0.16, ..p.accent_solid }).into())
            } else if status == button::Status::Hovered {
                Some(color(p.surface_hover).into())
            } else {
                None
            },
            text_color: color(if active { p.text_strong } else { p.text_body }),
            ..button::Style::default()
        })
        .into()
}

/// One line of text in a `lines_view`, and what clicking it does.
pub(super) struct Line {
    pub text: String,
    pub tint: Rgba,
    pub background: Option<Color>,
    pub open: Option<Message>,
}

/// The rows of a long list that are in view, with blank space standing in
/// for the rest. `from_end` is for a list being kept scrolled to its end.
fn visible_rows(total: usize, offset: f32, height: f32, from_end: bool) -> std::ops::Range<usize> {
    let shown = (height / LINE_HEIGHT).ceil() as usize + 2 * OVERSCAN;
    if from_end {
        return total.saturating_sub(shown)..total;
    }
    let first = ((offset / LINE_HEIGHT) as usize).saturating_sub(OVERSCAN).min(total.saturating_sub(shown));
    first..(first + shown).min(total)
}

fn line_row(line: Line, p: Palette) -> Element<'static, Message> {
    let mut shown: String = line.text.chars().take(MAX_LINE_CHARS).collect();
    if shown.len() < line.text.len() {
        shown.push('\u{2026}');
    }
    let clickable = line.open.is_some();
    let content = text(shown.replace('\t', "    "))
        .font(fonts::mono(Weight::Normal))
        .size(TEXT_SIZE)
        .color(color(line.tint))
        .wrapping(text::Wrapping::None);
    let content = container(content).height(Length::Fixed(LINE_HEIGHT)).align_y(Alignment::Center);
    let background = line.background;
    button(content)
        .padding([0.0, 12.0])
        .height(Length::Fixed(LINE_HEIGHT))
        .on_press_maybe(line.open)
        .style(move |_theme, status| button::Style {
            background: if clickable && status == button::Status::Hovered {
                Some(color(p.surface_hover).into())
            } else {
                background.map(Into::into)
            },
            ..button::Style::default()
        })
        .into()
}

pub(super) fn lines_view(total: usize, range: std::ops::Range<usize>, line: impl Fn(usize) -> Line, p: Palette) -> Element<'static, Message> {
    let space = |lines: usize| Space::new().height(Length::Fixed(lines as f32 * LINE_HEIGHT));
    let mut rows = column![space(range.start)];
    for index in range.clone() {
        rows = rows.push(line_row(line(index), p));
    }
    rows.push(space(total - range.end)).into()
}

pub(super) fn both_scrollbars() -> scrollable::Direction {
    scrollable::Direction::Both { vertical: widgets::thin_scrollbar(), horizontal: widgets::thin_scrollbar() }
}

fn output_view<'a>(state: &'a State, run: &'a TaskRun, p: Palette) -> Element<'a, Message> {
    let (offset, scrolled_back) = (state.tasks.scroll_offset, state.tasks.scrolled_back);
    let view = responsive(move |size| {
        let total = run.lines.len();
        let content = lines_view(
            total,
            visible_rows(total, offset, size.height, !scrolled_back),
            |index| {
                let line = &run.lines[index];
                let tint = match line.kind {
                    LineKind::Error => p.status_danger,
                    LineKind::Warning => p.status_warning,
                    LineKind::Success => p.status_success,
                    LineKind::Plain if line.location.is_some() || line.url.is_some() => p.text_accent,
                    LineKind::Plain => p.text_body,
                };
                let open = line.location.clone().map(TaskMsg::Open).or_else(|| line.url.clone().map(TaskMsg::OpenUrl));
                let open = open.map(Message::Task);
                Line { text: line.text.clone(), tint, background: None, open }
            },
            p,
        );
        scrollable(content)
            .id(state::task_output_id())
            .direction(both_scrollbars())
            .style(widgets::scrollbar_style(p))
            .on_scroll(|viewport| {
                let (offset, bounds, content) = (viewport.absolute_offset(), viewport.bounds(), viewport.content_bounds());
                let at_end = offset.y + bounds.height >= content.height - LINE_HEIGHT;
                Message::Task(TaskMsg::Scrolled { offset: offset.y, at_end })
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    });
    if run.dropped == 0 {
        return view.into();
    }
    let note = label(format!("The first {} lines are no longer kept", run.dropped), p.text_muted);
    column![container(note).padding([2.0, 12.0]), view].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rows_in_view_are_built() {
        assert_eq!(visible_rows(3, 0.0, 190.0, false), 0..3);
        assert_eq!(visible_rows(1000, 0.0, 190.0, false), 0..22);
        assert_eq!(visible_rows(1000, 100.0 * LINE_HEIGHT, 190.0, false), 94..116);
        assert_eq!(visible_rows(1000, 0.0, 190.0, true), 978..1000);
        // Scrolled past the end because lines went away.
        assert_eq!(visible_rows(30, 5000.0, 190.0, false), 8..30);
    }
}
