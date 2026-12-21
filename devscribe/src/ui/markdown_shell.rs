//! The Markdown Notes window (`AppMode::Markdown`, see `state::notes`): a
//! toolbar (Notes mark, Files, New/Open/Save, Edit|Split|Preview, Sync,
//! Outline, zoom), an optional notes-folder sidebar, the usual tab strip
//! (Markdown tabs only), a formatting bar while editing, the content area,
//! and a slim status bar — no chat, title bar or project chrome. Built from
//! the code editor's own pieces: `shell::code_area` for editing,
//! `markdown_view` for the preview, `tab_bar` for tabs.

use devscribe_core::theme::Palette;
use iced::font::Weight;
use std::path::Path;

use iced::widget::{button, canvas, column, container, mouse_area, row, scrollable, text, text_input, Space};
use iced::{Alignment, Border, Element, Length};

use crate::color::color;
use crate::fonts;
use crate::keymap::ShortcutAction;
use crate::state::{
    self, EditorState, MdFormat, MdLayout, Message, NotesEntry, Pane, State, TabKey, MARKDOWN_PREVIEW_ZOOM_MAX,
    MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_STEP, NOTES_SIDEBAR_WIDTH,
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

fn tool_button(label: &'static str, tip: impl Into<String>, on_press: Option<Message>, active: bool, p: Palette) -> Element<'static, Message> {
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
    widgets::tooltip(b, tip.into(), p)
}

/// The Edit | Split | Preview switch, one segment per `MdLayout`.
fn layout_switch(state: &State, p: Palette) -> Element<'static, Message> {
    let segments = MdLayout::ALL.into_iter().map(|layout| {
        let active = layout == state.md_layout;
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
    widgets::tooltip(switch, state.keymap.hint("Next layout", ShortcutAction::QuickOpen), p)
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
        tool_button("Files", state.keymap.hint("Notes folder", ShortcutAction::RevealInTree), Some(Message::NotesToggleSidebar), state.notes_sidebar_open, p),
        sep(p),
        tool_button("New", state.keymap.hint("New note", ShortcutAction::NewFile), Some(Message::MdNew), false, p),
        tool_button("Open", state.keymap.hint("Open Markdown files", ShortcutAction::Open), Some(Message::MdOpen), false, p),
        tool_button("Save", state.keymap.hint("Save", ShortcutAction::Save), (has_file && dirty).then_some(Message::EditorSave), false, p),
        tool_button("Save As", state.keymap.hint("Save as…", ShortcutAction::SaveAs), has_file.then_some(Message::MdSaveAs), false, p),
        sep(p),
        layout_switch(state, p),
    ]
    .spacing(4.0)
    .align_y(Alignment::Center);
    if state.md_layout == MdLayout::Split {
        bar = bar.push(tool_button(
            "Sync",
            "Scroll the editor and preview together",
            Some(Message::MdToggleScrollSync),
            state.notes_scroll_sync,
            p,
        ));
    }
    bar = bar.push(sep(p)).push(row![
        tool_button(
            "Outline",
            "Table of contents",
            (shows_preview && has_headings).then_some(Message::MarkdownToggleToc { pane: Pane::Primary }),
            outline_open && shows_preview,
            p,
        ),
        tool_button("Find", state.keymap.hint("Find in note", ShortcutAction::FindInFile), has_file.then_some(Message::ToggleFind), false, p),
    ]
    .spacing(4.0)
    .align_y(Alignment::Center));
    bar = bar.push(Space::new().width(Length::Fill));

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

/// A formatting-bar button. `font` styles the label like what it does
/// (bold "B", italic "I", ...).
fn format_button(label: &'static str, tip: &'static str, format: MdFormat, font: iced::Font, p: Palette) -> Element<'static, Message> {
    let b = button(text(label).font(font).size(crate::text_scale::px(12.5)))
        .padding([3.0, 8.0])
        .on_press(Message::MdFormat(format))
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: hovered.then(|| color(p.surface_raised).into()),
                text_color: if hovered { color(p.text_strong) } else { color(p.text_muted) },
                border: Border { radius: 4.0.into(), ..Border::default() },
                ..button::Style::default()
            }
        });
    widgets::tooltip(b, tip, p)
}

/// The formatting toolbar, shown while the editor is on screen (Edit and
/// Split). Every button is a `Message::MdFormat`.
fn format_bar(p: Palette) -> Element<'static, Message> {
    let mono = fonts::mono(Weight::Medium);
    let bold = fonts::mono(Weight::Bold);
    let italic = iced::Font { style: iced::font::Style::Italic, ..mono };
    let f = |label, tip, format| format_button(label, tip, format, mono, p);
    let bar = row![
        format_button("B", "Bold (Ctrl+B)", MdFormat::Bold, bold, p),
        format_button("I", "Italic (Ctrl+I)", MdFormat::Italic, italic, p),
        f("S", "Strikethrough (Ctrl+Shift+X)", MdFormat::Strikethrough),
        f("`code`", "Inline code", MdFormat::InlineCode),
        f("Link", "Link (Ctrl+Shift+K)", MdFormat::Link),
        sep(p),
        f("H1", "Heading 1", MdFormat::Heading(1)),
        f("H2", "Heading 2", MdFormat::Heading(2)),
        f("H3", "Heading 3", MdFormat::Heading(3)),
        sep(p),
        f("\u{2022} List", "Bulleted list", MdFormat::BulletList),
        f("1. List", "Numbered list", MdFormat::NumberedList),
        f("[ ] Task", "Task list", MdFormat::TaskList),
        f("> Quote", "Quote", MdFormat::Quote),
        sep(p),
        f("```", "Code block", MdFormat::CodeBlock),
        f("\u{2015}", "Horizontal rule", MdFormat::Rule),
        f("Table", "Table", MdFormat::Table),
    ]
    .spacing(2.0)
    .align_y(Alignment::Center);
    container(bar.padding([0.0, 8.0]))
        .width(Length::Fill)
        .height(Length::Fixed(32.0))
        .align_y(iced::alignment::Vertical::Center)
        .style(move |_theme| container::Style { background: Some(color(p.bg_base).into()), ..container::Style::default() })
        .into()
}

/// One sidebar row: a folder (folds on click) or a note (opens on click).
/// `flat` is the filtered view, which shows each note's folder instead of
/// indenting.
fn notes_row<'a>(state: &'a State, entry: &'a NotesEntry, active: Option<&Path>, flat: bool, p: Palette) -> Element<'a, Message> {
    let is_active = !entry.is_dir && active == Some(entry.path.as_path());
    let size = crate::text_scale::px(13.0);
    let mut line = row![].spacing(6.0).align_y(Alignment::Center);
    if !flat {
        line = line.push(Space::new().width(Length::Fixed(entry.depth as f32 * 14.0)));
    }
    let label = if entry.is_dir {
        let collapsed = state.notes_collapsed.contains(&entry.path);
        line = line.push(
            text(if collapsed { "\u{25b8}" } else { "\u{25be}" })
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(10.0))
                .color(color(p.text_muted)),
        );
        entry.name.clone()
    } else {
        Path::new(&entry.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| entry.name.clone())
    };
    let weight = if entry.is_dir { Weight::Semibold } else { Weight::Medium };
    line = line.push(text(label).font(fonts::sans(weight)).size(size).wrapping(text::Wrapping::None));
    if flat
        && let Some(parent) = state
            .notes_folder
            .as_deref()
            .and_then(|root| entry.path.parent()?.strip_prefix(root).ok())
            .filter(|rel| !rel.as_os_str().is_empty())
    {
        line = line.push(
            text(parent.display().to_string())
                .font(fonts::sans(Weight::Medium))
                .size(crate::text_scale::px(11.5))
                .color(color(p.text_faint))
                .wrapping(text::Wrapping::None),
        );
    }
    let message = if entry.is_dir { Message::NotesToggleDir(entry.path.clone()) } else { Message::NotesOpenFile(entry.path.clone()) };
    button(line)
        .width(Length::Fill)
        .padding([4.0, 8.0])
        .on_press(message)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if is_active {
                    Some(color(p.accent_quiet).into())
                } else if hovered {
                    Some(color(p.surface_hover).into())
                } else {
                    None
                },
                text_color: if is_active || hovered { color(p.text_strong) } else { color(p.text_body) },
                border: Border { radius: 4.0.into(), ..Border::default() },
                ..button::Style::default()
            }
        })
        .into()
}

/// The notes-folder sidebar: the folder's name with New / Refresh / Change
/// folder, a filter box, and its Markdown files as a foldable tree.
fn notes_sidebar<'a>(state: &'a State, active: Option<&'a Path>, p: Palette) -> Element<'a, Message> {
    let title = state
        .notes_folder
        .as_deref()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().to_uppercase())
        .unwrap_or_else(|| "NOTES".into());
    let has_folder = state.notes_folder.is_some();
    let header = row![
        text(title)
            .font(fonts::mono(Weight::Bold))
            .size(crate::text_scale::px(11.5))
            .color(color(p.text_muted))
            .wrapping(text::Wrapping::None)
            .width(Length::Fill),
        tool_button("+", "New note in this folder", has_folder.then_some(Message::NotesNewInFolder), false, p),
        tool_button("\u{21bb}", "Refresh", has_folder.then_some(Message::NotesRescan), false, p),
        tool_button("\u{2026}", "Choose notes folder", Some(Message::NotesChooseFolder), false, p),
    ]
    .spacing(2.0)
    .align_y(Alignment::Center)
    .padding([6.0, 6.0]);

    let body: Element<'a, Message> = if !has_folder {
        let choose = button(text("Choose folder\u{2026}").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)))
            .padding([6.0, 12.0])
            .on_press(Message::NotesChooseFolder)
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
            });
        container(
            column![
                text("Pick a folder of Markdown notes to browse it here.")
                    .font(fonts::sans(Weight::Medium))
                    .size(crate::text_scale::px(13.0))
                    .color(color(p.text_body))
                    .align_x(Alignment::Center),
                choose,
            ]
            .spacing(12.0)
            .align_x(Alignment::Center),
        )
        .padding(16.0)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .into()
    } else {
        let filter = text_input("Filter notes\u{2026}", &state.notes_filter)
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .padding([5.0, 8.0])
            .on_input(Message::NotesFilterChanged)
            .style(move |_theme, status| text_input::Style {
                background: color(p.surface_inset).into(),
                border: if matches!(status, text_input::Status::Focused { .. }) {
                    Border { color: color(p.border_focus), width: 1.5, radius: 4.0.into() }
                } else {
                    Border { color: color(p.border_hairline), width: 1.0, radius: 4.0.into() }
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
        let flat = !state.notes_filter.trim().is_empty();
        let rows = state::visible_notes_entries(state);
        let list: Element<'a, Message> = if rows.is_empty() {
            let note = if flat { "No notes match" } else { "No Markdown files in this folder" };
            container(text(note).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(13.0)).color(color(p.text_muted)))
                .padding(16.0)
                .width(Length::Fill)
                .center_x(Length::Fill)
                .into()
        } else {
            scrollable(column(rows.into_iter().map(|entry| notes_row(state, entry, active, flat, p))).spacing(1.0).padding([2.0, 6.0]))
                .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
                .style(widgets::scrollbar_style(p))
                .height(Length::Fill)
                .into()
        };
        column![container(filter).padding([0.0, 6.0]), Space::new().height(Length::Fixed(6.0)), list].height(Length::Fill).into()
    };

    container(column![header, body].height(Length::Fill))
        .width(Length::Fixed(NOTES_SIDEBAR_WIDTH))
        .height(Length::Fill)
        .clip(true)
        .style(move |_theme| container::Style { background: Some(color(p.bg_base).into()), ..container::Style::default() })
        .into()
}

/// No note open (every tab closed): New / Open, centered.
fn empty_state(state: &State, p: Palette) -> Element<'static, Message> {
    let big = |label: String, message: Message| {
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
        row![big(state.keymap.hint("New note", ShortcutAction::NewFile), Message::MdNew), big(state.keymap.hint("Open\u{2026}", ShortcutAction::Open), Message::MdOpen)].spacing(10.0),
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
    let Some(editor) = editor else { return empty_state(state, p) };
    let zoom = state.markdown_preview_zoom;
    match state.md_layout {
        MdLayout::Edit => shell::code_area(editor, state, Pane::Primary, p),
        MdLayout::Preview => markdown_view::view_with(editor, Pane::Primary, zoom, false, false, p),
        MdLayout::Split => row![
            container(shell::code_area(editor, state, Pane::Primary, p))
                .width(Length::Fixed(state.split_primary_width))
                .height(Length::Fill),
            shell::split_resize_handle(p),
            container(markdown_view::view_with(editor, Pane::Split, zoom, false, state.notes_scroll_sync, p))
                .width(Length::Fill)
                .height(Length::Fill),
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

    let mut main = column![tab_bar::view(state, p)];
    if editor.is_some() && state.md_layout != MdLayout::Preview {
        main = main.push(format_bar(p)).push(widgets::hline(color(p.border_hairline)));
    }
    let main = main.push(content(state, editor, p)).width(Length::Fill).height(Length::Fill);
    let middle: Element<'_, Message> = if state.notes_sidebar_open {
        let active = editor.and_then(|e| e.document.path());
        row![notes_sidebar(state, active, p), widgets::vline(color(p.border_hairline)), main].height(Length::Fill).into()
    } else {
        main.into()
    };

    let root = column![
        toolbar(state, editor, p),
        widgets::hline(color(p.border_hairline)),
        middle,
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
    layers.extend(crate::ui::safety_prompts::view(state, p));
    layers.extend(toast::view(state));
    layers.extend(flash::view(state));

    mouse_area(iced::widget::Stack::with_children(layers)).on_move(Message::MouseMoved).into()
}

#[cfg(test)]
mod tests {
    use iced::advanced::layout::{Limits, Node};
    use iced::advanced::widget::Tree;
    use iced::{Pixels, Size};

    use crate::state::{self, MdLayout, State};

    /// Lays the whole Notes window out at 1100×800 with iced's software
    /// renderer — real widget layout, no window.
    fn layout(state: &State) -> Node {
        let p = devscribe_core::theme::palette_custom(
            devscribe_core::theme::ThemeMode::Dark,
            devscribe_core::theme::Accent::default(),
            None,
        );
        let mut element = super::view(state, p);
        let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(iced::Font::DEFAULT, Pixels(16.0)));
        let mut tree = Tree::new(element.as_widget());
        element.as_widget_mut().layout(&mut tree, &renderer, &Limits::new(Size::ZERO, Size::new(1100.0, 800.0)))
    }

    #[test]
    fn every_layout_with_sidebar_and_format_bar_fits_the_window() {
        let dir = std::env::temp_dir().join(format!("devscribe-notes-shell-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let note = dir.join("note.md");
        std::fs::write(&note, "# Title\n\nSome **text**.\n\n- a\n- b\n").unwrap();
        std::fs::write(dir.join("sub/other.md"), "x\n").unwrap();

        let mut state = State::default();
        state::enter_markdown_mode(&mut state, vec![note]);
        for sidebar in [false, true] {
            state.notes_sidebar_open = sidebar;
            state.notes_folder = sidebar.then(|| dir.clone());
            state.notes_entries = if sidebar { state::scan_notes_folder(&dir) } else { Vec::new() };
            for md_layout in MdLayout::ALL {
                state.md_layout = md_layout;
                let size = layout(&state).size();
                assert_eq!(size, Size::new(1100.0, 800.0), "{md_layout:?}, sidebar {sidebar}");
            }
        }
        // No folder chosen yet: the sidebar's "Choose folder…" state.
        state.notes_folder = None;
        state.notes_sidebar_open = true;
        assert_eq!(layout(&state).size(), Size::new(1100.0, 800.0));

        crate::session::forget(&state.root);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
