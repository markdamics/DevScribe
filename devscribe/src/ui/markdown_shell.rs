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

use iced::widget::{button, canvas, column, container, mouse_area, rich_text, row, scrollable, span, text, text_input, Space};
use iced::{Alignment, Border, Element, Length, Padding};

use crate::color::color;
use crate::fonts;
use crate::keymap::ShortcutAction;
use crate::state::{
    self, EditorState, ExportFormat, MdFormat, MdLayout, Message, NotesAiAction, NotesEntry, NotesMenu, Pane, State, TabKey,
    MARKDOWN_PREVIEW_ZOOM_MAX, MARKDOWN_PREVIEW_ZOOM_MIN, MARKDOWN_PREVIEW_ZOOM_STEP, NOTES_SIDEBAR_WIDTH,
};
use crate::ui::logo_mark::{LogoMark, MarkKind};
use crate::ui::{command_palette, completions, context_menu, flash, markdown_view, settings_panel, shell, tab_bar, toast};
use crate::widgets;

const TOOLBAR_H: f32 = 40.0;
const FORMAT_BAR_H: f32 = 32.0;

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
    let menu_open = |menu: NotesMenu| state.notes_menu == Some(menu);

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
        tool_button("Today", state.keymap.hint("Today's daily note", ShortcutAction::WorkingTreeDiff), Some(Message::NotesDaily), false, p),
        tool_button("Template \u{25be}", "New note from a template", Some(Message::NotesToggleMenu(NotesMenu::Templates)), menu_open(NotesMenu::Templates), p),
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
        tool_button("Links", "Backlinks to this note", has_file.then_some(Message::NotesToggleLinks), state.notes_links_open, p),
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
    bar = bar.push(tool_button("Focus", "Focus mode (F11)", has_file.then_some(Message::NotesToggleFocus), false, p));
    bar = bar.push(tool_button("Export \u{25be}", "Export or copy this note", has_file.then_some(Message::NotesToggleMenu(NotesMenu::Export)), menu_open(NotesMenu::Export), p));
    if state.notes_ai_enabled {
        bar = bar.push(tool_button("AI \u{25be}", "Summarize, rewrite, ask your notes", has_file.then_some(Message::NotesToggleMenu(NotesMenu::Ai)), menu_open(NotesMenu::Ai), p));
    }
    if let Some(dir) = on_disk_dir.filter(|_| state.companion_installed) {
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

/// One row of a toolbar dropdown.
fn menu_item(label: String, hint: String, message: Option<Message>, p: Palette) -> Element<'static, Message> {
    let enabled = message.is_some();
    button(
        row![
            text(label).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(13.5)).width(Length::Fill),
            text(hint).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(11.5)).color(color(p.text_muted)),
        ]
        .spacing(10.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6.0, 10.0])
    .on_press_maybe(message)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: hovered.then(|| color(p.surface_hover).into()),
            text_color: if !enabled { color(p.text_faint) } else if hovered { color(p.text_strong) } else { color(p.text_body) },
            border: Border { radius: 4.0.into(), ..Border::default() },
            ..button::Style::default()
        }
    })
    .into()
}

fn menu_note(label: String, p: Palette) -> Element<'static, Message> {
    container(text(label).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(12.5)).color(color(p.text_muted)))
        .padding([6.0, 10.0])
        .into()
}

/// The open toolbar dropdown, right-aligned under the toolbar (where
/// Export and AI sit) or left-aligned for Templates, over a backdrop that
/// closes it.
fn menu_layer(state: &State, editor: Option<&EditorState>, p: Palette) -> Option<Element<'static, Message>> {
    let menu = state.notes_menu?;
    let mut items: Vec<Element<'static, Message>> = Vec::new();
    match menu {
        NotesMenu::Templates => {
            let templates = state::list_templates(state);
            if state.notes_folder.is_none() {
                items.push(menu_note("Choose a notes folder to use templates.".into(), p));
            } else if templates.is_empty() {
                items.push(menu_note(format!("No templates yet. Add notes to {}/.", state::TEMPLATES_FOLDER), p));
            }
            for template in templates {
                let name = template.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                items.push(menu_item(name, String::new(), Some(Message::NotesNewFromTemplate(template)), p));
            }
            items.push(widgets::hline(color(p.border_hairline)));
            items.push(menu_item(
                format!("Open {} folder", state::TEMPLATES_FOLDER),
                String::new(),
                state.notes_folder.is_some().then_some(Message::NotesOpenTemplatesFolder),
                p,
            ));
            items.push(menu_note("Placeholders: {{title}} {{date}} {{time}} {{weekday}} {{cursor}}".into(), p));
        }
        NotesMenu::Export => {
            items.push(menu_item("Export as HTML\u{2026}".into(), String::new(), Some(Message::NotesExport(ExportFormat::Html)), p));
            items.push(menu_item("Export as PDF\u{2026}".into(), String::new(), Some(Message::NotesExport(ExportFormat::Pdf)), p));
            items.push(widgets::hline(color(p.border_hairline)));
            items.push(menu_item(
                "Copy Markdown".into(),
                String::new(),
                editor.map(|e| Message::CopyText(e.document.text().to_string())),
                p,
            ));
        }
        NotesMenu::Ai => {
            let has_selection = editor.and_then(EditorState::selection).is_some_and(|(a, b)| a < b);
            for action in [NotesAiAction::Summarize, NotesAiAction::Rewrite, NotesAiAction::Ask] {
                let enabled = action != NotesAiAction::Rewrite || has_selection;
                items.push(menu_item(action.label().into(), String::new(), enabled.then_some(Message::NotesAiStart(action)), p));
            }
            items.push(menu_note("Sends note text to Claude (Claude Code CLI).".into(), p));
        }
    }
    let width = 270.0;
    let panel = container(column(items).spacing(2.0).padding(6.0)).width(Length::Fixed(width)).style(move |_theme| container::Style {
        background: Some(color(p.surface_raised).into()),
        border: Border { color: color(p.border_hairline), width: 1.0, radius: 6.0.into() },
        ..container::Style::default()
    });
    let panel = mouse_area(panel).on_press(Message::Noop);
    let (left, align_right) = match menu {
        NotesMenu::Templates => (400.0, false),
        _ => (0.0, true),
    };
    let positioned = container(panel)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding { top: TOOLBAR_H, left: if align_right { 0.0 } else { left }, right: if align_right { 60.0 } else { 0.0 }, bottom: 0.0 });
    let positioned = if align_right { positioned.align_right(Length::Fill) } else { positioned };
    let backdrop = mouse_area(container(Space::new().width(Length::Fill).height(Length::Fill)).width(Length::Fill).height(Length::Fill))
        .on_press(Message::NotesToggleMenu(menu));
    Some(iced::widget::stack![backdrop, positioned].into())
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
        .height(Length::Fixed(FORMAT_BAR_H))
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
    if !entry.is_dir
        && let Some(rename) = state.notes_rename.as_ref().filter(|r| r.path == entry.path)
    {
        return container(
            text_input("Note name", &rename.name)
                .id(state::notes_rename_id())
                .font(fonts::sans(Weight::Medium))
                .size(size)
                .padding([3.0, 6.0])
                .on_input(Message::NotesRenameChanged)
                .on_submit(Message::NotesCommitRename)
                .style(input_style(p)),
        )
        .padding([1.0, 4.0])
        .into();
    }
    let message = if entry.is_dir { Message::NotesToggleDir(entry.path.clone()) } else { Message::NotesOpenFile(entry.path.clone()) };
    let row_button = button(line)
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
        });
    if entry.is_dir {
        row_button.into()
    } else {
        // Right-click renames (links to it follow along).
        mouse_area(row_button).on_right_press(Message::NotesBeginRename(Some(entry.path.clone()))).into()
    }
}

fn input_style(p: Palette) -> impl Fn(&iced::Theme, text_input::Status) -> text_input::Style {
    move |_theme, status| text_input::Style {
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
    }
}

fn section_header(label: String, p: Palette) -> Element<'static, Message> {
    container(text(label).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(10.5)).color(color(p.text_muted)))
        .padding(Padding { top: 8.0, right: 8.0, bottom: 4.0, left: 8.0 })
        .into()
}

/// One full-text search hit: the note's name over the matching line, the
/// match in the accent color.
fn hit_row<'a>(hit: &'a state::NotesHit, show_name: bool, p: Palette) -> Element<'a, Message> {
    let chars: Vec<char> = hit.snippet.chars().collect();
    let (a, b) = (hit.matched.start.min(chars.len()), hit.matched.end.min(chars.len()));
    let before: String = chars[..a].iter().collect();
    let matched: String = chars[a..b].iter().collect();
    let after: String = chars[b..].iter().collect();
    let size = crate::text_scale::px(12.0);
    let spans: Vec<text::Span<'static, ()>> = vec![
        span(before).color(color(p.text_muted)),
        span(matched).color(color(p.accent_solid)).font(fonts::sans(Weight::Bold)),
        span(after).color(color(p.text_muted)),
    ];
    let snippet = rich_text(spans)
    .font(fonts::sans(Weight::Normal))
    .size(size)
    .wrapping(text::Wrapping::WordOrGlyph);
    let mut body = column![].spacing(1.0);
    if show_name {
        let name = hit.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        body = body.push(text(name).font(fonts::sans(Weight::Semibold)).size(crate::text_scale::px(13.0)).wrapping(text::Wrapping::None));
    }
    body = body.push(snippet);
    button(body)
        .width(Length::Fill)
        .padding([3.0, 8.0])
        .on_press(Message::NotesOpenHit(hit.path.clone(), hit.line, hit.col))
        .style(move |_theme, status| button::Style {
            background: (status == button::Status::Hovered).then(|| color(p.surface_hover).into()),
            text_color: color(p.text_body),
            border: Border { radius: 4.0.into(), ..Border::default() },
            ..button::Style::default()
        })
        .into()
}

/// A tag chip: click filters the sidebar by it.
fn tag_chip(tag: String, count: Option<usize>, active: bool, p: Palette) -> Element<'static, Message> {
    let label = match count {
        Some(n) => format!("#{tag} {n}"),
        None => format!("#{tag}"),
    };
    button(text(label).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(12.0)))
        .padding([2.0, 8.0])
        .on_press(Message::NotesFilterTag(tag))
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: Some(if active || hovered { color(p.accent_quiet) } else { color(p.surface_raised) }.into()),
                text_color: if active || hovered { color(p.text_strong) } else { color(p.accent_solid) },
                border: Border { radius: 999.0.into(), ..Border::default() },
                ..button::Style::default()
            }
        })
        .into()
}

/// The sidebar's TAGS section: every tag in the folder, foldable.
fn tags_section(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let tags = state::tag_counts(&state.notes_index);
    if tags.is_empty() {
        return None;
    }
    let open = state.notes_tags_open;
    let header = button(
        row![
            text(if open { "\u{25be}" } else { "\u{25b8}" }).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(10.0)),
            text(format!("TAGS \u{00b7} {}", tags.len())).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(10.5)),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6.0, 8.0])
    .on_press(Message::NotesToggleTags)
    .style(move |_theme, status| button::Style {
        background: (status == button::Status::Hovered).then(|| color(p.surface_hover).into()),
        text_color: color(p.text_muted),
        ..button::Style::default()
    });
    let mut col = column![widgets::hline(color(p.border_hairline)), header];
    if open {
        let chips: Vec<Element<'static, Message>> = tags.into_iter().map(|(tag, n)| tag_chip(tag, Some(n), false, p)).collect();
        col = col.push(
            scrollable(container(row(chips).spacing(4.0).wrap().vertical_spacing(4.0)).padding([2.0, 8.0]))
                .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
                .style(widgets::scrollbar_style(p))
                .height(Length::Shrink),
        );
        col = col.push(Space::new().height(Length::Fixed(8.0)));
    }
    Some(container(col).max_height(220.0).into())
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
        let filter = text_input("Search notes, #tags\u{2026}", &state.notes_filter)
            .id(state::notes_filter_id())
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .padding([5.0, 8.0])
            .on_input(Message::NotesFilterChanged)
            .style(input_style(p));
        let query = state.notes_filter.trim();
        let flat = !query.is_empty();
        let rows = state::visible_notes_entries(state);
        let mut items: Vec<Element<'a, Message>> = Vec::new();
        if flat && query.starts_with('#') && query.len() > 1 {
            items.push(section_header(format!("{} \u{00b7} {} NOTE{}", query.to_uppercase(), rows.len(), if rows.len() == 1 { "" } else { "S" }), p));
        } else if flat && !rows.is_empty() {
            items.push(section_header("TITLES".into(), p));
        }
        items.extend(rows.iter().map(|entry| notes_row(state, entry, active, flat, p)));
        if flat && !query.starts_with('#') && !state.notes_hits.is_empty() {
            items.push(section_header(format!("IN CONTENT \u{00b7} {}", state.notes_hits.len()), p));
            let mut last: Option<&Path> = None;
            for hit in &state.notes_hits {
                let first = last != Some(hit.path.as_path());
                last = Some(hit.path.as_path());
                items.push(hit_row(hit, first, p));
            }
        }
        let list: Element<'a, Message> = if items.is_empty() {
            let note = if flat { "No notes match" } else { "No Markdown files in this folder" };
            container(text(note).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(13.0)).color(color(p.text_muted)))
                .padding(16.0)
                .width(Length::Fill)
                .center_x(Length::Fill)
                .into()
        } else {
            scrollable(column(items).spacing(1.0).padding([2.0, 6.0]))
                .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
                .style(widgets::scrollbar_style(p))
                .height(Length::Fill)
                .into()
        };
        let mut body = column![container(filter).padding([0.0, 6.0]), Space::new().height(Length::Fixed(6.0)), list].height(Length::Fill);
        if !flat && let Some(tags) = tags_section(state, p) {
            body = body.push(tags);
        }
        body.into()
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
    let main: Element<'a, Message> = match state.md_layout {
        MdLayout::Edit if state.notes_focus => {
            // A readable column in the middle of the screen.
            container(container(shell::code_area(editor, state, Pane::Primary, p)).max_width(FOCUS_COLUMN).height(Length::Fill))
                .center_x(Length::Fill)
                .height(Length::Fill)
                .style(move |_theme| container::Style { background: Some(color(p.editor_bg).into()), ..container::Style::default() })
                .into()
        }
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
    };
    if state.notes_focus {
        return main;
    }
    let mut out = row![main].width(Length::Fill).height(Length::Fill);
    if state.notes_links_open {
        out = out.push(widgets::vline(color(p.border_hairline))).push(links_panel(state, editor, p));
    }
    if state.notes_ai.action.is_some() {
        out = out.push(widgets::vline(color(p.border_hairline))).push(ai_panel(state, p));
    }
    out.into()
}

/// The readable width of focus mode's editor column.
const FOCUS_COLUMN: f32 = 860.0;
const SIDE_PANEL_WIDTH: f32 = 280.0;

fn panel_frame<'a>(title: String, close: Message, body: Element<'a, Message>, p: Palette) -> Element<'a, Message> {
    let header = row![
        text(title).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(11.5)).color(color(p.text_muted)).width(Length::Fill),
        tool_button("\u{2715}", "Close", Some(close), false, p),
    ]
    .align_y(Alignment::Center)
    .padding([4.0, 6.0]);
    container(column![header, body].height(Length::Fill))
        .width(Length::Fixed(SIDE_PANEL_WIDTH))
        .height(Length::Fill)
        .clip(true)
        .style(move |_theme| container::Style { background: Some(color(p.bg_base).into()), ..container::Style::default() })
        .into()
}

fn link_row<'a>(name: String, context: String, message: Message, p: Palette) -> Element<'a, Message> {
    let mut body = column![text(name).font(fonts::sans(Weight::Semibold)).size(crate::text_scale::px(13.0)).wrapping(text::Wrapping::None)].spacing(1.0);
    if !context.is_empty() {
        body = body.push(
            text(context).font(fonts::sans(Weight::Normal)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)).wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    button(body)
        .width(Length::Fill)
        .padding([4.0, 8.0])
        .on_press(message)
        .style(move |_theme, status| button::Style {
            background: (status == button::Status::Hovered).then(|| color(p.surface_hover).into()),
            text_color: color(p.text_body),
            border: Border { radius: 4.0.into(), ..Border::default() },
            ..button::Style::default()
        })
        .into()
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The "Links" panel: notes linking here (with the line that does), this
/// note's own outgoing links, and its tags.
fn links_panel<'a>(state: &'a State, editor: &'a EditorState, p: Palette) -> Element<'a, Message> {
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    let path = editor.document.path().map(Path::to_path_buf);
    if path.is_none() {
        items.push(menu_note("Save this note to see what links to it.".into(), p));
    }
    if state.notes_folder.is_none() {
        items.push(menu_note("Choose a notes folder (Files) to find backlinks across your notes.".into(), p));
    }
    items.push(section_header(format!("BACKLINKS \u{00b7} {}", state.notes_backlinks.len()), p));
    if state.notes_backlinks.is_empty() {
        items.push(menu_note("No other note links here yet. Link to it with [[".to_string() + &stem(&editor.path) + "]].", p));
    }
    for link in &state.notes_backlinks {
        items.push(link_row(stem(&link.from), link.context.clone(), Message::NotesOpenHit(link.from.clone(), link.line, 0), p));
    }
    if let Some(path) = path.as_ref() {
        // Outgoing links and tags from the buffer as it is now.
        let meta = state::note_meta(&editor.document.text().to_string());
        let notes = state::known_notes(state);
        let root = state.notes_folder.as_deref();
        let mut outgoing: Vec<(String, Option<std::path::PathBuf>)> = Vec::new();
        for link in &meta.links {
            let resolved = state::resolve_link(&link.target, path, root, &notes).filter(|p| p.is_file());
            let name = match &link.target {
                state::LinkTarget::Wiki(target) => target.clone(),
                state::LinkTarget::Path(rel) => rel.clone(),
            };
            if !outgoing.iter().any(|(n, _)| *n == name) {
                outgoing.push((name, resolved));
            }
        }
        if !outgoing.is_empty() {
            items.push(section_header(format!("OUTGOING \u{00b7} {}", outgoing.len()), p));
            for (name, resolved) in outgoing {
                let message = match resolved {
                    Some(target) => Message::NotesOpenHit(target, 0, 0),
                    None => Message::OpenMarkdownLink { pane: Pane::Primary, url: format!("{}{}", state::WIKILINK_SCHEME, name) },
                };
                let hint = if matches!(message, Message::OpenMarkdownLink { .. }) { "not created yet \u{2014} click to create".to_string() } else { String::new() };
                items.push(link_row(name, hint, message, p));
            }
        }
        if !meta.tags.is_empty() {
            items.push(section_header("TAGS".into(), p));
            let chips: Vec<Element<'a, Message>> = meta.tags.into_iter().map(|t| tag_chip(t, None, false, p)).collect();
            items.push(container(row(chips).spacing(4.0).wrap().vertical_spacing(4.0)).padding([2.0, 8.0]).into());
        }
    }
    let body = scrollable(column(items).spacing(1.0).padding([2.0, 6.0]))
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .height(Length::Fill);
    panel_frame("LINKS".into(), Message::NotesToggleLinks, body.into(), p)
}

/// The AI panel: the question box (Ask), progress, the answer, and what to
/// do with it.
fn ai_panel<'a>(state: &'a State, p: Palette) -> Element<'a, Message> {
    let ai = &state.notes_ai;
    let action = ai.action.unwrap_or(NotesAiAction::Summarize);
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    if action == NotesAiAction::Ask {
        let input = text_input("Ask something about your notes\u{2026}", &ai.question)
            .id(state::notes_ai_question_id())
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .padding([6.0, 8.0])
            .on_input(Message::NotesAiQuestionChanged)
            .on_submit(Message::NotesAiSubmit)
            .style(input_style(p));
        items.push(input.into());
        items.push(
            row![
                Space::new().width(Length::Fill),
                tool_button("Ask", "Send the question", (!ai.busy && !ai.question.trim().is_empty()).then_some(Message::NotesAiSubmit), false, p)
            ]
            .into(),
        );
    }
    if ai.busy {
        items.push(menu_note("Thinking\u{2026}".into(), p));
    }
    match &ai.output {
        Some(Ok(answer)) => {
            items.push(
                container(text(answer.as_str()).font(fonts::sans(Weight::Normal)).size(crate::text_scale::px(13.0)).color(color(p.text_body)))
                    .padding(8.0)
                    .width(Length::Fill)
                    .style(move |_theme| container::Style {
                        background: Some(color(p.surface_inset).into()),
                        border: Border { color: color(p.border_hairline), width: 1.0, radius: 4.0.into() },
                        ..container::Style::default()
                    })
                    .into(),
            );
            let apply = if action == NotesAiAction::Rewrite { "Replace selection" } else { "Insert at cursor" };
            items.push(
                row![
                    tool_button(apply, "Put this into the note", Some(Message::NotesAiApply), false, p),
                    tool_button("Copy", "Copy to the clipboard", Some(Message::CopyText(answer.clone())), false, p),
                    tool_button("Again", "Ask again", (!ai.busy).then_some(Message::NotesAiSubmit), false, p),
                ]
                .spacing(4.0)
                .into(),
            );
        }
        Some(Err(err)) => {
            items.push(
                container(text(err.as_str()).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(12.5)).color(color(p.status_danger)))
                    .padding(8.0)
                    .into(),
            );
            items.push(tool_button("Try again", "Send it again", (!ai.busy).then_some(Message::NotesAiSubmit), false, p));
        }
        None => {}
    }
    let body = scrollable(column(items).spacing(8.0).padding(8.0))
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .height(Length::Fill);
    panel_frame(action.label().to_uppercase(), Message::NotesAiClose, body.into(), p)
}

fn status_bar(state: &State, editor: Option<&EditorState>, p: Palette) -> Element<'static, Message> {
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
            .push(item(format!("{} min read", state::reading_minutes(words))));
        if state.notes_spellcheck && let Some(dict) = state.spell_dict.as_ref() {
            let n = editor.spelling.len();
            let label = if n == 0 { format!("{} \u{2713}", dict.language) } else { format!("{} \u{00b7} {n} misspelled", dict.language) };
            bar = bar.push(item(label));
        }
        if state.notes_links_open || !state.notes_backlinks.is_empty() {
            let n = state.notes_backlinks.len();
            bar = bar.push(item(format!("{n} backlink{}", if n == 1 { "" } else { "s" })));
        }
        bar = bar.push(item(saved.into()));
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

    let root: Element<'_, Message> = if state.notes_focus {
        // Focus mode: the note alone.
        content(state, editor, p)
    } else {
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
        column![
            toolbar(state, editor, p),
            widgets::hline(color(p.border_hairline)),
            middle,
            widgets::hline(color(p.border_hairline)),
            status_bar(state, editor, p),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    let base = container(root).width(Length::Fill).height(Length::Fill).style(move |_theme| container::Style {
        background: Some(color(p.bg_canvas).into()),
        text_color: Some(color(p.text_strong)),
        ..container::Style::default()
    });

    let mut layers: Vec<Element<'_, Message>> = vec![base.into()];
    if state.notes_focus {
        layers.push(focus_exit_hint(p));
    }
    layers.extend(rename_layer(state, p));
    let (top, left) = editor_origin(state);
    layers.extend(completions::view_at(state, p, top, left));
    layers.extend(menu_layer(state, editor, p));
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

/// Where the editor's text area starts in the window — what the `[[`
/// completion popup is positioned from.
fn editor_origin(state: &State) -> (f32, f32) {
    if state.notes_focus {
        let left = if state.md_layout == MdLayout::Edit { ((state.window_width - FOCUS_COLUMN) / 2.0).max(0.0) } else { 0.0 };
        return (0.0, left);
    }
    let mut top = TOOLBAR_H + 1.0 + state.density.tab_bar_h();
    if state.md_layout != MdLayout::Preview {
        top += FORMAT_BAR_H + 1.0;
    }
    let left = if state.notes_sidebar_open { NOTES_SIDEBAR_WIDTH + 1.0 } else { 0.0 };
    (top, left)
}

/// The rename box, when the note being renamed has no row on screen in the
/// sidebar to edit it in (the sidebar is closed, filtered, or the note is
/// outside the notes folder): floating under the toolbar instead.
fn rename_layer(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let rename = state.notes_rename.as_ref()?;
    let in_sidebar = state.notes_sidebar_open
        && !state.notes_focus
        && state::visible_notes_entries(state).iter().any(|e| e.path == rename.path);
    if in_sidebar {
        return None;
    }
    let input = text_input("Note name", &rename.name)
        .id(state::notes_rename_id())
        .font(fonts::sans(Weight::Medium))
        .size(crate::text_scale::px(14.0))
        .padding([6.0, 8.0])
        .on_input(Message::NotesRenameChanged)
        .on_submit(Message::NotesCommitRename)
        .style(input_style(p));
    let card = container(
        column![
            text("RENAME NOTE").font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(11.0)).color(color(p.text_muted)),
            input,
            text("Enter renames and updates links to it \u{00b7} Esc cancels")
                .font(fonts::sans(Weight::Medium))
                .size(crate::text_scale::px(12.0))
                .color(color(p.text_muted)),
        ]
        .spacing(8.0),
    )
    .padding(12.0)
    .width(Length::Fixed(380.0))
    .style(move |_theme| container::Style {
        background: Some(color(p.surface_raised).into()),
        border: Border { color: color(p.border_accent), width: 1.0, radius: 6.0.into() },
        ..container::Style::default()
    });
    Some(
        container(mouse_area(card).on_press(Message::Noop))
            .width(Length::Fill)
            .padding(Padding { top: TOOLBAR_H + 48.0, ..Padding::ZERO })
            .center_x(Length::Fill)
            .into(),
    )
}

/// Focus mode's only chrome: a faint way back out, top right.
fn focus_exit_hint(p: Palette) -> Element<'static, Message> {
    let exit = button(text("Exit focus  \u{00b7}  F11 / Esc").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(11.5)))
        .padding([4.0, 10.0])
        .on_press(Message::NotesToggleFocus)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: hovered.then(|| color(p.surface_raised).into()),
                text_color: if hovered { color(p.text_strong) } else { color(p.text_faint) },
                border: Border { radius: 4.0.into(), ..Border::default() },
                ..button::Style::default()
            }
        });
    container(exit).width(Length::Fill).align_right(Length::Fill).padding(Padding { top: 8.0, right: 24.0, bottom: 0.0, left: 0.0 }).into()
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
