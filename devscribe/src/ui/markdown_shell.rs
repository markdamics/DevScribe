//! The Markdown Notes window (`AppMode::Markdown`, see `state::notes`): a
//! toolbar (Notes mark, New/Open/Save, Edit|Split|Preview, Outline, zoom), the usual tab
//! strip (Markdown tabs only), the content area, and a slim status bar — no
//! sidebar, chat, title bar or project chrome. Built from the code editor's
//! own pieces: `shell::code_area` for editing, `markdown_view` for the
//! preview, `tab_bar` for tabs.

use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{button, canvas, column, container, mouse_area, row, text, Space};
use iced::{Alignment, Border, Element, Length};

use crate::color::color;
use crate::fonts;
use crate::state::{
    self, EditorState, MdLayout, Message, Pane, State, TabKey, MARKDOWN_PREVIEW_ZOOM_MAX, MARKDOWN_PREVIEW_ZOOM_MIN,
    MARKDOWN_PREVIEW_ZOOM_STEP,
};
use crate::ui::logo_mark::{LogoMark, MarkKind};
use crate::ui::{command_palette, context_menu, flash, markdown_view, settings_panel, shell, tab_bar, toast};
use crate::widgets;

const TOOLBAR_H: f32 = 40.0;

/// The Notes mark (`<≡`, see `logo_mark::MarkKind::Notes`), colored from the
/// palette's logo tokens like the code editor's title-bar mark.
fn notes_mark(size: f32, p: Palette) -> Element<'static, Message> {
    canvas(LogoMark { kind: MarkKind::Notes, left: color(p.logo_left), right: color(p.logo_right) })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

fn tool_button(label: &'static str, tip: &'static str, on_press: Option<Message>, active: bool, p: Palette) -> Element<'static, Message> {
    let enabled = on_press.is_some();
    let b = button(text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.5)))
        .padding([5.0, 10.0])
        .on_press_maybe(on_press)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if active {
                    Some(color(p.accent_quiet).into())
                } else if hovered {
                    Some(color(p.surface_raised).into())
                } else {
                    None
                },
                text_color: if !enabled {
                    color(p.text_faint)
                } else if active || hovered {
                    color(p.text_strong)
                } else {
                    color(p.text_muted)
                },
                border: Border { radius: 4.0.into(), ..Border::default() },
                ..button::Style::default()
            }
        });
    widgets::tooltip(b, tip, p)
}

/// The Edit | Split | Preview switch, one segment per `MdLayout`.
fn layout_switch(current: MdLayout, p: Palette) -> Element<'static, Message> {
    let segments = MdLayout::ALL.into_iter().map(|layout| {
        let active = layout == current;
        button(text(layout.label()).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.5)))
            .padding([4.0, 12.0])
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
                    text_color: if active { color(p.accent_on) } else { color(p.text_muted) },
                    border: Border { radius: 3.0.into(), ..Border::default() },
                    ..button::Style::default()
                }
            })
            .into()
    });
    let switch = container(row(segments).spacing(2.0))
        .padding(2.0)
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_sunken).into()),
            border: Border { color: color(p.border_hairline), width: 1.0, radius: 5.0.into() },
            ..container::Style::default()
        });
    widgets::tooltip(switch, "Layout (Ctrl+E cycles)", p)
}

fn sep(p: Palette) -> Element<'static, Message> {
    container(Space::new().width(Length::Fixed(1.0)).height(Length::Fixed(18.0)))
        .style(move |_theme| container::Style { background: Some(color(p.border_hairline).into()), ..container::Style::default() })
        .into()
}

fn toolbar<'a>(state: &'a State, editor: Option<&'a EditorState>, p: Palette) -> Element<'a, Message> {
    let zoom = state.markdown_preview_zoom;
    let has_file = editor.is_some();
    let dirty = editor.is_some_and(|e| e.document.is_dirty());
    let on_disk_dir = editor.and_then(|e| e.document.path()).and_then(|p| p.parent()).map(|d| d.to_path_buf());
    let shows_preview = state.md_layout != MdLayout::Edit;
    let outline_open = editor.is_some_and(|e| e.markdown_toc_open);
    let has_headings = editor.is_some_and(|e| !e.markdown_headings.is_empty());

    let zoom_out = (zoom - MARKDOWN_PREVIEW_ZOOM_STEP).clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX);
    let zoom_in = (zoom + MARKDOWN_PREVIEW_ZOOM_STEP).clamp(MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_MAX);

    let mut bar = row![
        container(notes_mark(20.0, p)).padding([0.0, 4.0]),
        sep(p),
        tool_button("New", "New note (Ctrl+N)", Some(Message::MdNew), false, p),
        tool_button("Open", "Open Markdown files (Ctrl+O)", Some(Message::MdOpen), false, p),
        tool_button("Save", "Save (Ctrl+S)", (has_file && dirty).then_some(Message::EditorSave), false, p),
        tool_button("Save As", "Save as… (Ctrl+Shift+S)", has_file.then_some(Message::MdSaveAs), false, p),
        sep(p),
        layout_switch(state.md_layout, p),
        sep(p),
        tool_button(
            "Outline",
            "Table of contents",
            (shows_preview && has_headings).then_some(Message::MarkdownToggleToc { pane: Pane::Primary }),
            outline_open && shows_preview,
            p,
        ),
        tool_button("Find", "Find in note (Ctrl+F)", has_file.then_some(Message::ToggleFind), false, p),
        Space::new().width(Length::Fill),
    ]
    .spacing(4.0)
    .align_y(Alignment::Center);

    if shows_preview {
        bar = bar.push(tool_button("\u{2212}", "Zoom out", Some(Message::SetMarkdownPreviewZoom(zoom_out)), false, p));
        bar = bar.push(
            text(format!("{:.0}%", zoom * 100.0))
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(12.0))
                .color(color(p.text_muted))
                .width(Length::Fixed(40.0))
                .align_x(Alignment::Center),
        );
        bar = bar.push(tool_button("+", "Zoom in", Some(Message::SetMarkdownPreviewZoom(zoom_in)), false, p));
        bar = bar.push(sep(p));
    }
    if let Some(editor) = editor {
        bar = bar.push(tool_button("Copy", "Copy the Markdown source", Some(Message::CopyText(editor.document.text().to_string())), false, p));
    }
    if let Some(dir) = on_disk_dir {
        bar = bar.push(tool_button("Code", "Open this folder in the DevScribe code editor", Some(Message::OpenFolderInEditor(dir)), false, p));
    }
    bar = bar.push(tool_button("\u{2699}", "Settings", Some(Message::ToggleSettings), false, p));

    container(bar.padding([0.0, 8.0]))
        .width(Length::Fill)
        .height(Length::Fixed(TOOLBAR_H))
        .align_y(iced::alignment::Vertical::Center)
        .style(move |_theme| container::Style { background: Some(color(p.bg_base).into()), ..container::Style::default() })
        .into()
}

/// No note open (every tab closed): New / Open, centered.
fn empty_state(p: Palette) -> Element<'static, Message> {
    let big = |label: &'static str, message: Message| {
        button(text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(14.0)))
            .padding([8.0, 16.0])
            .on_press(message)
            .style(move |_theme, status| {
                let hovered = status == button::Status::Hovered;
                button::Style {
                    background: None,
                    text_color: if hovered { color(p.accent_solid) } else { color(p.text_strong) },
                    border: Border {
                        color: if hovered { color(p.accent_solid) } else { color(p.border_strong) },
                        width: 1.5,
                        radius: 3.0.into(),
                    },
                    ..button::Style::default()
                }
            })
    };
    let content = column![
        notes_mark(56.0, p),
        Space::new().height(Length::Fixed(4.0)),
        text("NO NOTE OPEN").font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(13.0)).color(color(p.text_muted)),
        text("Create a new note or open a Markdown file.")
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_body)),
        row![big("New note  Ctrl+N", Message::MdNew), big("Open\u{2026}  Ctrl+O", Message::MdOpen)].spacing(10.0),
    ]
    .spacing(12.0)
    .align_x(Alignment::Center);
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .center(Length::Fill)
        .style(move |_theme| container::Style { background: Some(color(p.bg_canvas).into()), ..container::Style::default() })
        .into()
}

fn content<'a>(state: &'a State, editor: Option<&'a EditorState>, p: Palette) -> Element<'a, Message> {
    let Some(editor) = editor else { return empty_state(p) };
    let zoom = state.markdown_preview_zoom;
    match state.md_layout {
        MdLayout::Edit => shell::code_area(editor, state, Pane::Primary, p),
        MdLayout::Preview => markdown_view::view_with(editor, Pane::Primary, zoom, false, p),
        MdLayout::Split => row![
            container(shell::code_area(editor, state, Pane::Primary, p))
                .width(Length::Fixed(state.split_primary_width))
                .height(Length::Fill),
            shell::split_resize_handle(p),
            container(markdown_view::view_with(editor, Pane::Split, zoom, false, p)).width(Length::Fill).height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into(),
    }
}

fn status_bar(editor: Option<&EditorState>, p: Palette) -> Element<'static, Message> {
    let item = |s: String| text(s).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_muted));
    let mut bar = row![].spacing(18.0).align_y(Alignment::Center);
    if let Some(editor) = editor {
        let source = editor.document.text().to_string();
        let words = state::word_count(&source);
        let path = match editor.document.path() {
            Some(path) => path.display().to_string(),
            None => "Not saved yet".into(),
        };
        let saved = if editor.document.is_dirty() { "\u{25cf} Modified" } else { "Saved" };
        bar = bar
            .push(item(path).width(Length::Fill))
            .push(item(format!("Ln {}, Col {}", editor.cursor.line + 1, editor.cursor.col + 1)))
            .push(item(format!("{words} words")))
            .push(item(format!("{} min read", state::reading_minutes(words))))
            .push(item(saved.into()));
    } else {
        bar = bar.push(Space::new().width(Length::Fill));
    }
    container(bar.padding([0.0, 12.0]))
        .width(Length::Fill)
        .height(Length::Fixed(24.0))
        .align_y(iced::alignment::Vertical::Center)
        .style(move |_theme| container::Style { background: Some(color(p.bg_base).into()), ..container::Style::default() })
        .into()
}

pub fn view(state: &State, p: Palette) -> Element<'_, Message> {
    let editor = match state.active_tab.as_ref() {
        Some(TabKey::File(path)) => state::find_editor(state, path),
        _ => None,
    };

    let root = column![
        toolbar(state, editor, p),
        widgets::hline(color(p.border_hairline)),
        tab_bar::view(state, p),
        content(state, editor, p),
        widgets::hline(color(p.border_hairline)),
        status_bar(editor, p),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let base = container(root).width(Length::Fill).height(Length::Fill).style(move |_theme| container::Style {
        background: Some(color(p.bg_canvas).into()),
        text_color: Some(color(p.text_strong)),
        ..container::Style::default()
    });

    let mut layers: Vec<Element<'_, Message>> = vec![base.into()];
    layers.extend(command_palette::view(state));
    layers.extend(settings_panel::view(state));
    layers.extend(tab_bar::overflow_menu(state, p));
    layers.extend(tab_bar::hover_preview(state, p));
    layers.extend(tab_bar::switcher_view(state, p));
    layers.extend(context_menu::editor_menu_view(state, p));
    layers.extend(context_menu::tab_menu_view(state, p));
    layers.extend(toast::view(state));
    layers.extend(flash::view(state));

    mouse_area(iced::widget::Stack::with_children(layers)).on_move(Message::MouseMoved).into()
}
