use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{button, column, container, mouse_area, row, text, text_input, Space};
use iced::{Alignment, Border, Element, Length, Padding};
use std::path::Path;

use crate::color::color;
use crate::fonts;
use crate::keymap::{Chord, ShortcutAction};
use crate::state::{self, DraftKind, Message, State, TabKey, TabMenuAction, TreeClipOp};
use crate::widgets;

fn menu_row(label: impl Into<String>, shortcut: impl Into<String>, message: Message, p: Palette) -> Element<'static, Message> {
    styled_menu_row(label.into(), shortcut.into(), message, color(p.text_strong), p)
}

/// How a shortcut that can't be changed is written on this platform.
fn fixed(chord: &str) -> String {
    Chord::parse(chord).map(|c| c.label()).unwrap_or_default()
}

/// "Delete"'s own row, in `status_danger` rather than the normal text
/// color — the one destructive entry in this menu, colored to stand apart
/// from New file/New folder/Rename/Copy path the way the mockup's other
/// danger-tinted UI (e.g. the sidebar's `Deleted` change badge) already
/// does.
fn danger_menu_row(label: impl Into<String>, message: Message, p: Palette) -> Element<'static, Message> {
    styled_menu_row(label.into(), String::new(), message, color(p.status_danger), p)
}

fn styled_menu_row(
    label: String,
    shortcut: String,
    message: Message,
    text_color: iced::Color,
    p: Palette,
) -> Element<'static, Message> {
    button(
        row![
            text(label)
                .font(fonts::sans(iced::font::Weight::Medium))
                .size(crate::text_scale::px(15.0))
                .color(text_color)
                .width(Length::Fill),
            text(shortcut)
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(13.0))
                .color(color(p.text_muted)),
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6.0, 8.0])
    .on_press(message)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered {
                Some(color(p.bg_base).into())
            } else {
                None
            },
            ..button::Style::default()
        }
    })
    .into()
}

/// The confirm/cancel step shown once "Delete" has been clicked once
/// (`ContextMenu::confirm_delete`) — a plain-text warning plus two rows,
/// replacing the normal New file/New folder/Rename/Copy path/Delete rows
/// entirely rather than layering a second menu on top.
fn confirm_delete_rows(target: &Path, p: Palette) -> Vec<Element<'static, Message>> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let noun = if target.is_dir() { "folder and everything in it" } else { "file" };
    vec![
        text(format!("Delete this {noun}?"))
            .font(fonts::sans(iced::font::Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_strong))
            .into(),
        text(name)
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_muted))
            .into(),
        text("You can get it back from the trash.")
            .font(fonts::sans(iced::font::Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_muted))
            .into(),
        widgets::hline(color(p.border_hairline)),
        menu_row("Cancel", "", Message::CloseTreeContext, p),
        danger_menu_row("Move to trash", Message::DeletePath(target.to_path_buf()), p),
    ]
}

const TREE_MENU_WIDTH: f32 = 214.0;

/// A rough per-row height (button padding + text line height, or the
/// hairline's own sliver) used only to clamp the tree/editor context menus
/// to the bottom edge — see `clamp_menu_origin`. Doesn't need to be exact,
/// just close enough that the menu doesn't render mostly off-screen.
const MENU_ROW_HEIGHT: f32 = 32.0;

/// Clamps a menu's top-left corner so a box of `width`x`height` opening at
/// `(x, y)` stays fully inside a `window_width`x`window_height` viewport —
/// shared by the tree context menu and `editor_menu_view`, both of which
/// otherwise just open at the click position with no idea whether the menu
/// itself fits below/right of it.
fn clamp_menu_origin(x: f32, y: f32, width: f32, height: f32, window_width: f32, window_height: f32) -> (f32, f32) {
    let left = x.clamp(0.0, (window_width - width - 8.0).max(0.0));
    let top = y.clamp(0.0, (window_height - height - 8.0).max(0.0));
    (left, top)
}

pub fn view(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let ctx = state.ctx_menu.as_ref()?;

    let keys = |action| state.keymap.label(action);
    let target_label = ctx
        .target
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "PROJECT ROOT".to_string());

    let dir = match ctx.target.as_ref() {
        Some(path) if path.is_dir() => path.clone(),
        Some(path) => path.parent().map(Path::to_path_buf).unwrap_or_else(|| state.root.clone()),
        None => state.root.clone(),
    };

    let rows: Vec<Element<'static, Message>> = if let Some(target) = ctx.target.as_ref().filter(|_| ctx.confirm_delete) {
        confirm_delete_rows(target, p)
    } else {
        let mut rows: Vec<Element<'static, Message>> = vec![
            text(target_label.to_uppercase())
                .font(fonts::mono(Weight::Semibold))
                .size(crate::text_scale::px(13.0))
                .color(color(p.text_muted))
                .into(),
            menu_row("New file", keys(ShortcutAction::NewFile), Message::BeginDraftIn(DraftKind::NewFile, dir.clone()), p),
            menu_row("New folder", keys(ShortcutAction::NewFolder), Message::BeginDraftIn(DraftKind::NewFolder, dir.clone()), p),
            widgets::hline(color(p.border_hairline)),
        ];
        let paste = state.tree_clipboard.as_ref().map(|clip| {
            let verb = if clip.cut { "Paste (move)" } else { "Paste" };
            menu_row(verb, fixed("Ctrl+V"), Message::TreeClipboard(TreeClipOp::Paste, Some(dir.clone())), p)
        });
        match ctx.target.clone() {
            Some(target) => {
                rows.push(menu_row("Cut", fixed("Ctrl+X"), Message::TreeClipboard(TreeClipOp::Cut, Some(target.clone())), p));
                rows.push(menu_row("Copy", fixed("Ctrl+C"), Message::TreeClipboard(TreeClipOp::Copy, Some(target.clone())), p));
                rows.extend(paste);
                rows.push(menu_row("Duplicate", "", Message::TreeDuplicate(target.clone()), p));
                rows.push(widgets::hline(color(p.border_hairline)));
                rows.push(menu_row("Rename", "F2", Message::BeginRename(target.clone()), p));
                rows.push(menu_row("Copy path", "", Message::CopyPath(target.clone()), p));
                rows.push(menu_row("Copy relative path", "", Message::CopyRelativePath(target.clone()), p));
                rows.push(widgets::hline(color(p.border_hairline)));
                rows.push(menu_row("Open terminal here", "", Message::OpenTerminalAt(target.clone()), p));
                rows.push(menu_row("Reveal in file manager", "", Message::RevealInFileManager(target.clone()), p));
                if state.repo.is_some() && target.is_file() {
                    let message = Message::History(state::HistoryMsg::Open(Some(target.clone())));
                    rows.push(menu_row("File history", "", message, p));
                }
                if !target.is_dir() {
                    rows.push(menu_row("Open in New Window", "", Message::OpenInNewWindow(target.clone()), p));
                }
                rows.push(widgets::hline(color(p.border_hairline)));
                rows.push(danger_menu_row("Delete", Message::PromptDeletePath, p));
            }
            None => {
                rows.extend(paste);
                rows.push(menu_row("Open terminal here", "", Message::OpenTerminalAt(dir.clone()), p));
                rows.push(menu_row("Reveal in file manager", "", Message::RevealInFileManager(dir), p));
            }
        }
        rows
    };

    let row_count = rows.len();
    let menu = container(column(rows).spacing(2.0).padding(6.0))
        .width(Length::Fixed(TREE_MENU_WIDTH))
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_raised).into()),
            border: Border {
                color: color(p.border_hairline),
                width: 1.5,
                radius: 3.0.into(),
            },
            ..container::Style::default()
        });

    let estimated_height = 12.0 + row_count as f32 * MENU_ROW_HEIGHT;
    let (left, top) = clamp_menu_origin(
        ctx.x,
        ctx.y,
        TREE_MENU_WIDTH,
        estimated_height,
        state.window_width,
        state.window_height,
    );
    let positioned = container(menu).width(Length::Fill).height(Length::Fill).padding(Padding {
        top,
        right: 0.0,
        bottom: 0.0,
        left,
    });

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::CloseTreeContext)
    .on_right_press(Message::CloseTreeContext);

    Some(iced::widget::stack![backdrop, positioned].into())
}

const EDITOR_MENU_WIDTH: f32 = 230.0;

/// The editor canvas's right-click code-actions menu — distinct from
/// `view`, the sidebar tree's own, and positioned at the click itself
/// (clamped to stay fully on screen via `clamp_menu_origin`, now that
/// `State` tracks window height too) rather than `view`'s fixed spot, since
/// it can open anywhere in a scrolled, possibly very long file.
/// "Rename Symbol"/"Go to Definition"/"Find All References" only show
/// while a language server is actually ready — same guard those already
/// have from the keyboard/click paths — so this never offers an action
/// that would silently do nothing.
pub fn editor_menu_view(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let menu = state.editor_ctx_menu.as_ref()?;
    let lsp_ready = state::active_lsp_ready(state);

    let mut rows: Vec<Element<'static, Message>> = Vec::new();
    if lsp_ready {
        rows.push(menu_row("Rename Symbol\u{2026}", "", Message::BeginRenameSymbol, p));
        rows.push(menu_row(
            "Go to Definition",
            format!("{}Click", fixed("Ctrl+X").trim_end_matches('X')),
            Message::GoToDefinition { line: menu.line, col: menu.col },
            p,
        ));
        rows.push(menu_row(
            "Peek Definition",
            state.keymap.label(ShortcutAction::PeekDefinition),
            Message::PeekDefinition { line: menu.line, col: menu.col },
            p,
        ));
        rows.push(menu_row(
            "Find All References",
            state.keymap.label(ShortcutAction::FindReferences),
            Message::FindReferences { line: menu.line, col: menu.col },
            p,
        ));
        rows.push(menu_row(
            "Quick Fix\u{2026}",
            state.keymap.label(ShortcutAction::CodeActions),
            Message::ShowCodeActions { line: menu.line, col: menu.col },
            p,
        ));
        rows.push(menu_row("Format Document", state.keymap.label(ShortcutAction::Format), Message::FormatDocument, p));
        rows.push(widgets::hline(color(p.border_hairline)));
    }
    // Roadmap item 14 — a pure client-side text operation, so this doesn't
    // need `lsp_ready` the way the rows above it do.
    if state::active_file_path(state)
        .and_then(|path| state::find_editor(state, &path).and_then(|e| e.language))
        .is_some_and(state::language_supports_imports)
    {
        rows.push(menu_row("Organize Imports", "", Message::OrganizeImports, p));
        rows.push(widgets::hline(color(p.border_hairline)));
    }
    // Inline AI edit and "Fix with AI" (code editor only: Notes has its own
    // AI menu).
    if state.app_mode != state::AppMode::Markdown
        && let Some(path) = state::active_file_path(state)
    {
        rows.push(menu_row("Edit with AI\u{2026}", state.keymap.label(ShortcutAction::InlineEdit), Message::InlineEdit(state::InlineEditMsg::Start), p));
        let pos = state::CursorPos { line: menu.line, col: menu.col };
        if state::find_editor(state, &path).and_then(|e| state::diagnostic_at(e, pos)).is_some() {
            rows.push(menu_row(
                "Fix with AI",
                state.keymap.label(ShortcutAction::FixWithAi),
                Message::InlineEdit(state::InlineEditMsg::FixAt(path, pos)),
                p,
            ));
        }
        rows.push(widgets::hline(color(p.border_hairline)));
    }
    if state.app_mode == state::AppMode::Markdown {
        // Notes: spelling suggestions for the word under the click, else a
        // couple of note actions.
        if let Some(spell) = state.spell_menu.as_ref() {
            if spell.suggestions.is_empty() {
                rows.push(menu_row("No suggestions", "", Message::Noop, p));
            }
            for suggestion in &spell.suggestions {
                rows.push(menu_row(suggestion.clone(), "", Message::SpellReplace(suggestion.clone()), p));
            }
            rows.push(widgets::hline(color(p.border_hairline)));
            rows.push(menu_row(format!("Add \u{201c}{}\u{201d} to dictionary", spell.word), "", Message::SpellAddWord, p));
        } else {
            rows.push(menu_row("Rename note\u{2026}", "F2", Message::NotesBeginRename(None), p));
            rows.push(menu_row("Export as HTML\u{2026}", "", Message::NotesExport(state::ExportFormat::Html), p));
            rows.push(menu_row("Export as PDF\u{2026}", "", Message::NotesExport(state::ExportFormat::Pdf), p));
        }
    } else {
        rows.push(menu_row("Search Symbol in Project\u{2026}", "", Message::SearchSymbolInProject, p));
    }
    let row_count = rows.len();

    let menu_box = container(column(rows).spacing(2.0).padding(6.0))
        .width(Length::Fixed(EDITOR_MENU_WIDTH))
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_raised).into()),
            border: Border {
                color: color(p.border_hairline),
                width: 1.5,
                radius: 3.0.into(),
            },
            ..container::Style::default()
        });

    let estimated_height = 12.0 + row_count as f32 * MENU_ROW_HEIGHT;
    let (left, top) = clamp_menu_origin(
        menu.x,
        menu.y,
        EDITOR_MENU_WIDTH,
        estimated_height,
        state.window_width,
        state.window_height,
    );
    let positioned = container(menu_box).width(Length::Fill).height(Length::Fill).padding(Padding {
        top,
        right: 0.0,
        bottom: 0.0,
        left,
    });

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::CloseEditorContext)
    .on_right_press(Message::CloseEditorContext);

    Some(iced::widget::stack![backdrop, positioned].into())
}

/// The "Rename Symbol" floating prompt — a small `text_input` seeded with
/// whatever the click "Rename Symbol" was opened from turned out to be
/// (`EditorState::word_at`). Centered near the top of the window, same
/// fixed-spot idiom `command_palette.rs` itself uses, rather than following
/// the click the way `editor_menu_view` does — `editor_ctx_menu` (which
/// carries the click's screen position) is already gone by the time this
/// shows (`Message::BeginRenameSymbol` consumes it), and a small input
/// box benefits less from being right under the cursor than a menu of
/// click targets does.
pub fn rename_prompt_view(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let prompt = state.rename_prompt.as_ref()?;

    let input = text_input("new name\u{2026}", &prompt.query)
        .id(state::rename_prompt_id())
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(15.0))
        .padding([6.0, 8.0])
        .on_input(Message::RenameQueryChanged)
        .on_submit(Message::ConfirmRenameSymbol)
        .style(move |_theme, _status| text_input::Style {
            background: color(p.surface_inset).into(),
            border: Border {
                color: color(p.border_accent),
                width: 1.5,
                radius: 3.0.into(),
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

    let hint = text("Enter to rename \u{2022} Esc to cancel")
        .font(fonts::sans(Weight::Medium))
        .size(crate::text_scale::px(12.0))
        .color(color(p.text_muted));

    let prompt_box = container(
        column![
            text("RENAME SYMBOL")
                .font(fonts::mono(Weight::Semibold))
                .size(crate::text_scale::px(12.0))
                .color(color(p.text_muted)),
            input,
            hint,
        ]
        .spacing(6.0),
    )
    .width(Length::Fixed(260.0))
    .padding(10.0)
    .style(move |_theme| container::Style {
        background: Some(color(p.surface_raised).into()),
        border: Border {
            color: color(p.border_accent),
            width: 1.5,
            radius: 5.0.into(),
        },
        ..container::Style::default()
    });

    // Shields the prompt from the backdrop below, same reasoning
    // `command_palette.rs`'s own `panel` shield gives — the hint text is
    // plain, non-capturing, so without this a click on it would fall
    // through to the backdrop's `on_press` and cancel the prompt.
    let prompt_box = mouse_area(prompt_box).on_press(Message::Noop);

    let centered = container(prompt_box)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .padding(Padding { top: 160.0, right: 0.0, bottom: 0.0, left: 0.0 });

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::CancelRenameSymbol);

    Some(iced::widget::stack![backdrop, centered].into())
}

const TAB_MENU_WIDTH: f32 = 230.0;

/// A tab's right-click menu (`State::tab_ctx_menu`), opened at the click.
/// Rows that need a file on disk (copy path, reveal, new window) are left
/// out for an untitled buffer and the chat tab; "Open in Split" only shows
/// for a file tab that isn't already the primary pane's.
pub fn tab_menu_view(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let menu = state.tab_ctx_menu.as_ref()?;
    let key = &menu.key;
    let act = |action| Message::TabMenu(action);
    let file_path = match key {
        TabKey::File(path) => Some(path),
        _ => None,
    };
    let on_disk = match key {
        TabKey::File(path) | TabKey::Diff(path) => {
            state::find_editor(state, path).is_some_and(|e| e.document.path().is_some())
        }
        TabKey::History(_) | TabKey::Search | TabKey::Chat => false,
    };
    let is_last = state.open_tabs.last().is_some_and(|t| &t.key() == key);

    let mut rows: Vec<Element<'static, Message>> = vec![
        menu_row("Close", state.keymap.label(ShortcutAction::CloseTab), act(TabMenuAction::Close), p),
        menu_row("Close Others", "", act(TabMenuAction::CloseOthers), p),
    ];
    if !is_last {
        rows.push(menu_row("Close to the Right", "", act(TabMenuAction::CloseToRight), p));
    }
    rows.push(menu_row("Close Saved", "", act(TabMenuAction::CloseSaved), p));
    if file_path.is_some() {
        rows.push(widgets::hline(color(p.border_hairline)));
        let pin = if state::is_tab_pinned(state, key) { "Unpin" } else { "Pin" };
        rows.push(menu_row(pin, "", act(TabMenuAction::TogglePin), p));
        if state.active_tab.as_ref() != Some(key) && state.app_mode == state::AppMode::Code {
            rows.push(menu_row("Open in Split", "", act(TabMenuAction::OpenInSplit), p));
        }
    }
    if on_disk && state.app_mode == state::AppMode::Markdown {
        rows.push(widgets::hline(color(p.border_hairline)));
        rows.push(menu_row("Copy Path", "", act(TabMenuAction::CopyPath), p));
        if let Some(dir) = file_path.and_then(|f| f.parent()).filter(|_| state.companion_installed) {
            rows.push(menu_row("Open Folder in DevScribe", "", Message::OpenFolderInEditor(dir.to_path_buf()), p));
        }
    } else if on_disk {
        rows.push(widgets::hline(color(p.border_hairline)));
        rows.push(menu_row("Copy Path", "", act(TabMenuAction::CopyPath), p));
        rows.push(menu_row("Copy Relative Path", "", act(TabMenuAction::CopyRelativePath), p));
        rows.push(menu_row("Reveal in Tree", "", act(TabMenuAction::RevealInTree), p));
        rows.push(menu_row("Open in New Window", "", act(TabMenuAction::OpenInNewWindow), p));
        if state.companion_installed && file_path.is_some_and(|f| state::is_markdown_path(f)) {
            rows.push(menu_row("Open in Markdown Notes", "", Message::OpenInNotes(file_path.cloned()), p));
        }
    }
    let row_count = rows.len();

    let menu_box = container(column(rows).spacing(2.0).padding(6.0))
        .width(Length::Fixed(TAB_MENU_WIDTH))
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_raised).into()),
            border: Border {
                color: color(p.border_hairline),
                width: 1.5,
                radius: 3.0.into(),
            },
            ..container::Style::default()
        });

    let estimated_height = 12.0 + row_count as f32 * MENU_ROW_HEIGHT;
    let (left, top) = clamp_menu_origin(
        menu.x,
        menu.y,
        TAB_MENU_WIDTH,
        estimated_height,
        state.window_width,
        state.window_height,
    );
    let positioned = container(menu_box).width(Length::Fill).height(Length::Fill).padding(Padding {
        top,
        right: 0.0,
        bottom: 0.0,
        left,
    });

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::CloseTabContext)
    .on_right_press(Message::CloseTabContext);

    Some(iced::widget::stack![backdrop, positioned].into())
}
