use devscribe_core::git::ChangeKind;
use devscribe_core::theme::{Palette, Rgba};
use iced::alignment::Vertical;
use iced::font::Weight;
use iced::widget::{button, column, container, mouse_area, row, scrollable, svg, text, text_editor, text_input, Space};
use iced::{keyboard, Alignment, Border, Color, Element, Length, Padding};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::color::color;
use crate::fonts;
use crate::keymap::ShortcutAction;
use crate::fs_tree::{FileIcon, Lang};
use crate::state::{self, ChangesEntry, CommitMsg, CommitScope, Draft, DraftKind, Message, RailTarget, State, TreeRow, TreeRowKind};
use crate::widgets;

fn tint(c: Rgba, alpha: f32) -> Color {
    color(Rgba { a: alpha, ..c })
}

/// The single-letter badge + its color for a `ChangeKind`, shared by the
/// Changes panel rows and the file tree's per-file badges.
fn kind_letter(kind: ChangeKind, p: Palette) -> (&'static str, Rgba) {
    match kind {
        ChangeKind::Modified => ("M", p.status_warning),
        ChangeKind::Added => ("A", p.status_success),
        ChangeKind::Untracked => ("U", p.status_info),
        ChangeKind::Deleted => ("D", p.status_danger),
        ChangeKind::Conflicted => ("!", p.status_danger),
    }
}

/// The `NEW`/`DIR`/`REN` badge glyph for a draft, matching the mockup's
/// `draftGlyph` convention.
fn draft_glyph(kind: DraftKind) -> &'static str {
    match kind {
        DraftKind::NewFile => "NEW",
        DraftKind::NewFolder => "DIR",
        DraftKind::Rename => "REN",
    }
}

fn draft_placeholder(kind: DraftKind) -> &'static str {
    match kind {
        DraftKind::NewFile => "filename.rs",
        DraftKind::NewFolder => "folder name",
        DraftKind::Rename => "new name",
    }
}

/// An inline text-input row for the open `Draft` — either inserted above a
/// directory's children (new file/folder) or standing in for an existing
/// node's own row (rename). Enter commits (`on_submit`). Escape *also*
/// cancels, but not reliably as the sole affordance: `iced`'s `text_input`
/// captures Escape itself while focused (to defocus, per its own internal
/// state) before the global `EscapePressed` listener — which only sees
/// events no widget captured — ever sees it, so a single Escape press while
/// typing just blurs the field rather than canceling the draft. The
/// explicit `cancel` button below is the reliable path.
fn draft_editor_row(draft: &Draft, depth: usize, row_h: f32, p: Palette) -> Element<'static, Message> {
    let input = text_input(draft_placeholder(draft.kind), &draft.text)
        .id(crate::state::draft_input_id())
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(15.0))
        .padding([2.0, 6.0])
        .on_input(Message::DraftTextChanged)
        .on_submit(Message::CommitDraft)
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
            selection: tint(p.accent_solid, 0.35),
        });

    let cancel = button(widgets::center_fill(text("\u{2715}").size(crate::text_scale::px(11.0))))
        .padding(0.0)
        .width(Length::Fixed(15.0))
        .height(Length::Fixed(15.0))
        .on_press(Message::CancelDraft)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if hovered {
                    Some(color(p.surface_raised).into())
                } else {
                    None
                },
                text_color: if hovered { color(p.text_strong) } else { color(p.text_muted) },
                ..button::Style::default()
            }
        });

    let content = row![
        widgets::lang_badge(draft_glyph(draft.kind), color(p.accent_solid), tint(p.accent_solid, 0.22)),
        input,
        text("\u{21b5}")
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(11.0))
            .color(color(p.text_muted)),
        cancel,
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    container(content)
        .width(Length::Fill)
        .height(Length::Fixed(row_h))
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: TREE_LEFT + depth as f32 * TREE_INDENT + CHEVRON_W + 4.0,
        })
        .align_y(Vertical::Center)
        .style(move |_theme| container::Style {
            background: Some(tint(p.accent_solid, 0.12).into()),
            ..container::Style::default()
        })
        .into()
}

/// Horizontal layout of a tree row: left inset, then one `TREE_INDENT`
/// column per depth level (holding that level's indent guide), the
/// chevron column, the icon column, then the name.
const TREE_LEFT: f32 = 6.0;
const TREE_INDENT: f32 = 14.0;
const CHEVRON_W: f32 = 12.0;
const ICON_W: f32 = 18.0;

macro_rules! svg_handle {
    ($name:ident, $path:literal) => {
        static $name: LazyLock<svg::Handle> = LazyLock::new(|| svg::Handle::from_memory(&include_bytes!($path)[..]));
    };
}
svg_handle!(FOLDER, "../../assets/icons/tree/folder.svg");
svg_handle!(FOLDER_OPEN, "../../assets/icons/tree/folder-open.svg");
svg_handle!(CHEVRON_RIGHT, "../../assets/icons/tree/chevron-right.svg");
svg_handle!(CHEVRON_DOWN, "../../assets/icons/tree/chevron-down.svg");
svg_handle!(FILE_GENERIC, "../../assets/icons/tree/file.svg");
svg_handle!(FILE_TEXT, "../../assets/icons/tree/file-text.svg");
svg_handle!(FILE_LOCK, "../../assets/icons/tree/lock.svg");
svg_handle!(FILE_GIT, "../../assets/icons/tree/git.svg");
svg_handle!(FILE_LICENSE, "../../assets/icons/tree/license.svg");
svg_handle!(FILE_CONFIG, "../../assets/icons/tree/config.svg");
svg_handle!(FILE_IMAGE, "../../assets/icons/tree/image.svg");
svg_handle!(RAIL_FILES, "../../assets/icons/sidebar/files.svg");
svg_handle!(RAIL_SEARCH, "../../assets/icons/sidebar/search.svg");
svg_handle!(RAIL_CHANGES, "../../assets/icons/sidebar/changes.svg");
svg_handle!(RAIL_CHAT, "../../assets/icons/sidebar/chat.svg");
svg_handle!(SETTINGS_ICON, "../../assets/icons/sidebar/settings.svg");
svg_handle!(BRANCH_ICON, "../../assets/icons/sidebar/branch.svg");

/// A recolored outline icon, `size` square.
fn icon(handle: &svg::Handle, size: f32, tint_color: Color) -> Element<'static, Message> {
    svg(handle.clone())
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme, _status| svg::Style { color: Some(tint_color) })
        .into()
}

/// The faint vertical indent guides for a row `depth` levels deep, each
/// lined up under its ancestor folder's chevron.
fn indent_guides(depth: usize, p: Palette) -> Element<'static, Message> {
    let guide_color = tint(p.border_hairline, 0.9);
    row((0..depth).map(|_| {
        row![
            Space::new().width(Length::Fixed(CHEVRON_W / 2.0 - 0.5)),
            container(Space::new().width(Length::Fixed(1.0)).height(Length::Fill))
                .width(Length::Fixed(1.0))
                .height(Length::Fill)
                .style(move |_theme| container::Style {
                    background: Some(guide_color.into()),
                    ..container::Style::default()
                }),
            Space::new().width(Length::Fixed(TREE_INDENT - CHEVRON_W / 2.0 - 0.5)),
        ]
        .height(Length::Fill)
        .into()
    }))
    .height(Length::Fill)
    .into()
}

/// The icon-column glyph for a file: its language badge, or an outline
/// icon for lockfiles, git metadata, licenses, config, images and text.
fn file_icon(path: &Path, lang: Lang, p: Palette) -> Element<'static, Message> {
    let (handle, tint_color) = match FileIcon::for_path(path, lang) {
        FileIcon::Badge => {
            let (fg, bg) = lang.badge(p);
            return widgets::lang_badge(lang.code(path), fg, bg);
        }
        FileIcon::Lock => (&FILE_LOCK, color(p.text_muted)),
        FileIcon::Git => (&FILE_GIT, color(p.status_danger)),
        FileIcon::License => (&FILE_LICENSE, color(p.status_warning)),
        FileIcon::Config => (&FILE_CONFIG, color(p.text_muted)),
        FileIcon::Image => (&FILE_IMAGE, color(p.status_info)),
        FileIcon::Text => (&FILE_TEXT, color(p.text_muted)),
        FileIcon::Generic => (&FILE_GENERIC, color(p.text_muted)),
    };
    container(icon(handle, 15.0, tint_color)).center(Length::Fixed(ICON_W)).into()
}

/// Per-`view()` lookups shared by every tree row.
struct RowCtx<'a> {
    state: &'a State,
    selected: Option<PathBuf>,
    file_changes: HashMap<PathBuf, ChangeKind>,
    dir_changes: HashMap<PathBuf, ChangeKind>,
    drop_target: Option<PathBuf>,
    dragging: Option<&'a Path>,
    row_h: f32,
    p: Palette,
}

fn entry_row(row_data: &TreeRow, ctx: &RowCtx<'_>) -> Element<'static, Message> {
    let p = ctx.p;
    let state = ctx.state;
    let path = row_data.path.clone();
    let (is_dir, collapsed) = match row_data.kind {
        TreeRowKind::Dir { collapsed } => (true, collapsed),
        _ => (false, false),
    };
    let change = if is_dir { ctx.dir_changes.get(&path) } else { ctx.file_changes.get(&path) }.copied();
    let is_cut = state.tree_clipboard.as_ref().is_some_and(|c| c.cut && c.path == path);
    let dim = is_cut || ctx.dragging == Some(path.as_path());
    let mut name_color = color(change.map_or(p.text_strong, |k| kind_letter(k, p).1));
    if dim {
        name_color.a *= 0.45;
    }

    let chevron: Element<'static, Message> = if is_dir {
        let handle = if collapsed { &CHEVRON_RIGHT } else { &CHEVRON_DOWN };
        container(icon(handle, 12.0, color(p.text_muted))).center(Length::Fixed(CHEVRON_W)).into()
    } else {
        Space::new().width(Length::Fixed(CHEVRON_W)).into()
    };
    let glyph: Element<'static, Message> = match &row_data.kind {
        TreeRowKind::Dir { .. } => {
            let handle = if collapsed { &FOLDER } else { &FOLDER_OPEN };
            container(icon(handle, 15.0, color(p.accent_solid))).center(Length::Fixed(ICON_W)).into()
        }
        TreeRowKind::File { lang } => file_icon(&path, *lang, p),
        _ => Space::new().width(Length::Fixed(ICON_W)).into(),
    };
    let trailing: Element<'static, Message> = match change {
        Some(kind) if is_dir => {
            let kind_color = kind_letter(kind, p).1;
            container(widgets::dot(color(kind_color), 6.0)).center(Length::Fixed(18.0)).into()
        }
        Some(kind) => {
            let (letter, kind_color) = kind_letter(kind, p);
            widgets::lang_badge(letter, color(kind_color), tint(kind_color, 0.16))
        }
        None => Space::new().width(Length::Fixed(0.0)).into(),
    };

    let content = row![
        Space::new().width(Length::Fixed(TREE_LEFT)),
        indent_guides(row_data.depth, p),
        chevron,
        Space::new().width(Length::Fixed(4.0)),
        glyph,
        Space::new().width(Length::Fixed(8.0)),
        text(row_data.label.clone())
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(name_color)
            .wrapping(text::Wrapping::None)
            .width(Length::Fill),
        trailing,
        Space::new().width(Length::Fixed(8.0)),
    ]
    .height(Length::Fill)
    .align_y(Alignment::Center);

    let is_selected = ctx.selected.as_ref() == Some(&path);
    let is_drop_target = ctx.drop_target.as_ref() == Some(&path);
    let is_hovered = ctx.dragging.is_none() && state.tree_hover.as_ref() == Some(&path);
    let is_cursor = state.tree_focused && state.tree_cursor.as_ref() == Some(&path);
    let background: Option<Color> = if is_drop_target {
        Some(tint(p.accent_solid, 0.22))
    } else if is_selected {
        Some(color(p.surface_raised))
    } else if is_hovered {
        Some(tint(p.surface_raised, 0.6))
    } else {
        None
    };
    let row_box = container(content).width(Length::Fill).height(Length::Fixed(ctx.row_h)).style(move |_theme| container::Style {
        background: background.map(Into::into),
        border: Border {
            color: if is_cursor || is_drop_target { color(p.border_accent) } else { Color::TRANSPARENT },
            width: if is_cursor || is_drop_target { 1.0 } else { 0.0 },
            radius: 3.0.into(),
        },
        ..container::Style::default()
    });

    mouse_area(row_box)
        .on_press(Message::TreePress(path.clone()))
        .on_release(Message::TreeDragFinish)
        .on_right_press(Message::OpenTreeContext(Some(path.clone())))
        .on_enter(Message::TreeHover(path.clone()))
        .on_exit(Message::TreeHoverEnd(path))
        .interaction(if ctx.dragging.is_some() { iced::mouse::Interaction::Grabbing } else { iced::mouse::Interaction::Pointer })
        .into()
}

/// The inline "Delete this?" confirmation a keyboard Delete puts in place
/// of the row — Enter confirms, Esc (or any other key) cancels.
fn confirm_delete_tree_row(row_data: &TreeRow, ctx: &RowCtx<'_>) -> Element<'static, Message> {
    let p = ctx.p;
    let small = |label: &'static str, message: Message, danger: bool| {
        button(text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)))
            .padding([2.0, 8.0])
            .on_press(message)
            .style(move |_theme, status| {
                let hovered = status == button::Status::Hovered;
                let base = if danger { p.status_danger } else { p.text_muted };
                button::Style {
                    background: Some(tint(base, if hovered { 0.3 } else { 0.16 }).into()),
                    text_color: if danger { color(p.status_danger) } else { color(p.text_strong) },
                    border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
                    ..button::Style::default()
                }
            })
    };
    let content = row![
        Space::new().width(Length::Fixed(TREE_LEFT + row_data.depth as f32 * TREE_INDENT + CHEVRON_W + 4.0)),
        text(format!("Delete {}?", row_data.label))
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(14.0))
            .color(color(p.status_danger))
            .wrapping(text::Wrapping::None)
            .width(Length::Fill),
        small("Cancel", Message::TreeCancelDelete, false),
        small("Delete", Message::TreeConfirmDelete(row_data.path.clone()), true),
        Space::new().width(Length::Fixed(4.0)),
    ]
    .spacing(6.0)
    .height(Length::Fill)
    .align_y(Alignment::Center);
    container(content)
        .width(Length::Fill)
        .height(Length::Fixed(ctx.row_h))
        .style(move |_theme| container::Style {
            background: Some(tint(p.status_danger, 0.10).into()),
            border: Border { color: tint(p.status_danger, 0.5), width: 1.0, radius: 3.0.into() },
            ..container::Style::default()
        })
        .into()
}

/// The file tree itself: every `visible_rows` row in a scrollable.
fn tree_list(state: &State, p: Palette) -> Element<'static, Message> {
    let file_changes: HashMap<PathBuf, ChangeKind> = if state.git_status_in_tree {
        state.changed_files.iter().map(|e| (e.path.clone(), e.kind)).collect()
    } else {
        HashMap::new()
    };
    let dir_changes = if state.git_status_in_tree { state::dir_change_kinds(state) } else { HashMap::new() };
    let ctx = RowCtx {
        state,
        selected: state::active_file_path(state),
        file_changes,
        dir_changes,
        drop_target: state::drop_target(state),
        dragging: state.tree_drag.as_ref().filter(|d| d.moved).map(|d| d.source.as_path()),
        row_h: state.density.sidebar_row_h(),
        p,
    };

    let rows = state::visible_rows(state);
    let mut elements: Vec<Element<'static, Message>> = Vec::with_capacity(rows.len());
    for row_data in &rows {
        let element = match row_data.kind {
            TreeRowKind::NewDraft | TreeRowKind::RenameDraft => match state.draft.as_ref() {
                Some(draft) => draft_editor_row(draft, row_data.depth, ctx.row_h, p),
                None => continue,
            },
            TreeRowKind::ConfirmDelete => confirm_delete_tree_row(row_data, &ctx),
            _ => entry_row(row_data, &ctx),
        };
        elements.push(element);
    }
    if elements.is_empty() && state.tree_filter.as_deref().is_some_and(|f| !f.trim().is_empty()) {
        elements.push(
            container(text("No matching files").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(14.0)).color(color(p.text_muted)))
                .padding([8.0, 12.0])
                .into(),
        );
    }

    // Bottom padding keeps the last rows clear of the floating collapse
    // button in the sidebar's bottom-left corner.
    let list = column(elements).padding(Padding {
        top: state::TREE_PAD_TOP,
        right: 4.0,
        bottom: state.density.status_bar_h() + 4.0,
        left: 4.0,
    });
    mouse_area(
        scrollable(list)
            .id(state::tree_scroll_id())
            .on_scroll(|viewport| Message::TreeScrolled(viewport.absolute_offset().y, viewport.bounds().height))
            .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
            .style(widgets::scrollbar_style(p))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    // Right-click / drop on empty tree space targets the project root —
    // a row's own handlers fire first when the pointer is over one.
    .on_right_press(Message::OpenTreeContext(None))
    .on_release(Message::TreeDragFinish)
    .on_enter(Message::TreeAreaHover(true))
    .on_exit(Message::TreeAreaHover(false))
    .into()
}

/// A small square icon button with a hover tooltip — the header's
/// settings button and the collapsed rail's section buttons.
fn icon_button(handle: &svg::Handle, message: Message, tip: &'static str, active: bool, size: f32, p: Palette) -> Element<'static, Message> {
    let handle = handle.clone();
    let glyph = svg(handle)
        .width(Length::Fixed(size * 0.55))
        .height(Length::Fixed(size * 0.55))
        .style(move |_theme, status| svg::Style {
            color: Some(if active || status == svg::Status::Hovered { color(p.accent_solid) } else { color(p.text_muted) }),
        });
    let b = button(widgets::center_fill(glyph))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .padding(0.0)
        .on_press(message)
        .style(move |_theme, status| button::Style {
            background: if active {
                Some(tint(p.accent_solid, 0.16).into())
            } else if status == button::Status::Hovered {
                Some(color(p.surface_hover).into())
            } else {
                None
            },
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
            ..button::Style::default()
        });
    widgets::tooltip(b, tip, p)
}

/// A flat text button for the git row (branch name, ▲/▼ counters).
fn git_row_button<'a>(content: impl Into<Element<'a, Message>>, message: Message, p: Palette) -> button::Button<'a, Message> {
    button(content).padding([2.0, 6.0]).on_press(message).style(move |_theme, status| button::Style {
        background: (status == button::Status::Hovered).then(|| color(p.surface_hover).into()),
        border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
        ..button::Style::default()
    })
}

/// The header's second line: the branch (click to switch) and the
/// ahead/behind counters (▲ pushes, ▼ pulls), or "No repository".
fn git_status_row(state: &State, p: Palette) -> Element<'static, Message> {
    let mono = |label: String, c: Color| text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(14.0)).color(c);
    let Some(repo) = state.repo.as_ref() else {
        return container(mono("No repository".into(), color(p.text_muted))).padding([2.0, 6.0]).into();
    };

    let branch = repo.branch_name().unwrap_or_else(|| "detached HEAD".to_string());
    let branch_open = state.branch_menu.is_some();
    let branch_button = git_row_button(
        row![
            icon(&BRANCH_ICON, 13.0, color(if branch_open { p.accent_solid } else { p.text_muted })),
            mono(branch, color(p.text_strong)).wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
        Message::ToggleBranchMenu,
        p,
    );
    let mut contents = row![widgets::tooltip(branch_button, "Switch branch", p), Space::new().width(Length::Fill)]
        .spacing(2.0)
        .align_y(Alignment::Center);

    if let Some(busy) = state.git_busy {
        contents = contents.push(mono(busy.to_string(), color(p.text_muted)));
    } else if let Some((ahead, behind)) = state.ahead_behind {
        let counter_color = |n: usize| color(if n > 0 { p.accent_solid } else { p.text_muted });
        let push = git_row_button(mono(format!("\u{25b2}{ahead}"), counter_color(ahead)), Message::GitPush, p);
        let pull = git_row_button(mono(format!("\u{25bc}{behind}"), counter_color(behind)), Message::GitPull, p);
        contents = contents.push(widgets::tooltip(push, "Push", p)).push(widgets::tooltip(pull, "Pull (fast-forward only)", p));
    }

    contents.into()
}

/// The project's initial, for its badge (the header and the collapsed rail).
fn project_initial(state: &State) -> String {
    state
        .root
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.chars().find(|c| c.is_alphanumeric()))
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "P".to_string())
}

fn project_switcher(state: &State, p: Palette) -> Element<'static, Message> {
    let root = &state.root;
    let (badge_fg, badge_bg) = (color(p.accent_solid), tint(p.accent_solid, 0.18));
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".into());
    let path_label = state::shorten_home(root);

    let header = button(
        row![
            widgets::lang_badge(project_initial(state), badge_fg, badge_bg),
            text(name)
                .font(fonts::display(Weight::Semibold))
                .size(crate::text_scale::px(18.0))
                .color(color(p.text_strong))
                .wrapping(text::Wrapping::None),
            icon(&CHEVRON_DOWN, 12.0, color(p.text_muted)),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([4.0, 6.0])
    .on_press(Message::ToggleProjects)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered {
                Some(color(p.surface_raised).into())
            } else {
                None
            },
            text_color: color(p.text_strong),
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
            ..button::Style::default()
        }
    });

    let top = container(widgets::tooltip(header, path_label, p)).width(Length::Fill);

    column![top, git_status_row(state, p)].spacing(4.0).padding([8.0, 10.0]).into()
}

fn project_row(row_data: &state::WelcomeRow, is_current: bool, p: Palette) -> Element<'static, Message> {
    let (fg, bg) = row_data.lang.badge(p);
    let right: Element<'static, Message> = if is_current {
        text("open")
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .color(color(p.accent_solid))
            .into()
    } else {
        text(row_data.last_opened_label.clone())
            .font(fonts::mono(Weight::Light))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_muted))
            .into()
    };

    let content = row![
        widgets::lang_badge(row_data.lang.code(&row_data.path), fg, bg),
        text(row_data.name.clone())
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_strong))
            .width(Length::Fill),
        right,
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let path = row_data.path.clone();
    button(content)
        .width(Length::Fill)
        .padding([6.0, 8.0])
        .on_press(Message::RecentProjectPicked(path))
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if is_current {
                    Some(tint(p.accent_solid, 0.16).into())
                } else if hovered {
                    Some(color(p.bg_base).into())
                } else {
                    None
                },
                text_color: color(p.text_strong),
                border: Border { color: color(p.border_hairline), width: 0.0, radius: 3.0.into() },
                ..button::Style::default()
            }
        })
        .into()
}

fn projects_menu_row(glyph: &'static str, label: &'static str, message: Message, p: Palette) -> Element<'static, Message> {
    button(
        row![
            text(glyph).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)).width(Length::Fixed(18.0)),
            text(label).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(15.0)),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6.0, 8.0])
    .on_press(message)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered { Some(color(p.bg_base).into()) } else { None },
            text_color: if hovered { color(p.text_strong) } else { color(p.text_muted) },
            border: Border { color: color(p.border_hairline), width: 0.0, radius: 3.0.into() },
            ..button::Style::default()
        }
    })
    .into()
}

/// The project switcher header's dropdown: every recent project (current
/// one pinned first, marked "open"; picking another switches straight to
/// it), then "Open folder…" and "Close project" (back to the welcome
/// screen) — matches the mockup's `PROJECTS` dropdown. Same backdrop +
/// positioned-`container` pattern as `tab_bar::overflow_menu`, anchored
/// top-left under this header instead of top-right under the tab bar's
/// `⋯` button.
pub fn projects_menu(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    if !state.projects_open {
        return None;
    }

    let mut rows: Vec<Element<'static, Message>> = Vec::new();
    if !state.root.as_os_str().is_empty() {
        let current_name = state.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        let current = state::WelcomeRow {
            path: state.root.clone(),
            name: current_name,
            lang: crate::recent_projects::detect_lang(&state.root),
            subtitle: String::new(),
            last_opened_label: String::new(),
        };
        rows.push(project_row(&current, true, p));
    }
    for row_data in state.welcome_rows.iter().filter(|r| r.path != state.root).take(5) {
        rows.push(project_row(row_data, false, p));
    }

    let menu = container(
        column![
            text("PROJECTS")
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(11.0))
                .color(color(p.text_muted)),
            column(rows).spacing(2.0),
            widgets::hline(color(p.border_hairline)),
            projects_menu_row("+", "Open folder\u{2026}", Message::OpenFolderDialog, p),
            projects_menu_row("\u{25a3}", "Open file\u{2026}", Message::OpenFileDialog, p),
            projects_menu_row("\u{21a9}", "Close project", Message::CloseProject, p),
        ]
        .spacing(8.0)
        .padding(6.0),
    )
    .width(Length::Fixed(260.0))
    .style(move |_theme| container::Style {
        background: Some(color(p.surface_raised).into()),
        border: Border { color: color(p.border_hairline), width: 1.5, radius: 3.0.into() },
        ..container::Style::default()
    });

    let positioned = container(menu).width(Length::Fill).height(Length::Fill).padding(Padding {
        top: state.density.title_bar_h() + 48.0,
        right: 0.0,
        bottom: 0.0,
        left: 12.0,
    });

    let backdrop = mouse_area(container(Space::new().width(Length::Fill).height(Length::Fill)).width(Length::Fill).height(Length::Fill))
        .on_press(Message::ToggleProjects);

    Some(iced::widget::stack![backdrop, positioned].into())
}

/// The confirm/cancel step shown once the rollback icon's been clicked once
/// (`State::pending_discard`) — same two-step shape as the file tree's
/// `confirm_delete_rows`, condensed to fit the row's fixed height since the
/// Changes panel has no menu-popup surface to expand into.
fn discard_confirm_row(path: &Path, row_h: f32, p: Palette) -> Element<'static, Message> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    row![
        text(format!("Discard changes to {name}?"))
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_strong))
            .width(Length::Fill),
        button(
            text("Cancel")
                .font(fonts::sans(Weight::Medium))
                .size(crate::text_scale::px(13.0))
                .color(color(p.text_muted)),
        )
        .padding([4.0, 8.0])
        .on_press(Message::CancelDiscardChange)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if hovered { Some(color(p.surface_hover).into()) } else { None },
                ..button::Style::default()
            }
        }),
        button(
            text("Discard")
                .font(fonts::sans(Weight::Medium))
                .size(crate::text_scale::px(13.0))
                .color(color(p.status_danger)),
        )
        .padding([4.0, 8.0])
        .on_press(Message::ConfirmDiscardChange(path.to_path_buf()))
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if hovered { Some(tint(p.status_danger, 0.16).into()) } else { None },
                ..button::Style::default()
            }
        }),
    ]
    .spacing(4.0)
    .padding(Padding {
        top: 0.0,
        right: 8.0,
        bottom: 0.0,
        left: 22.0,
    })
    .height(Length::Fixed(row_h))
    .align_y(Alignment::Center)
    .into()
}

/// The message box and commit button above the changed files.
fn commit_box(state: &State, p: Palette) -> Element<'_, Message> {
    let mut input = text_editor(&state.commit.message)
        .id(state::commit_input_id())
        .placeholder("Commit message\u{2026} (Ctrl+Enter to commit)")
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(13.0))
        .padding(8.0)
        .min_height(34.0)
        .max_height(140.0)
        .key_binding(|press| {
            let enter = press.key == keyboard::Key::Named(keyboard::key::Named::Enter);
            if enter && press.modifiers.command() {
                Some(text_editor::Binding::Custom(Message::Commit(CommitMsg::Commit)))
            } else {
                text_editor::Binding::from_key_press(press)
            }
        })
        .style(move |_theme, status| text_editor::Style {
            background: color(p.surface_inset).into(),
            border: Border {
                color: if matches!(status, text_editor::Status::Focused { .. }) {
                    color(p.border_focus)
                } else {
                    color(p.border_hairline)
                },
                width: 1.0,
                radius: 3.0.into(),
            },
            placeholder: color(p.text_muted),
            value: color(p.text_strong),
            selection: tint(p.accent_solid, 0.35),
        });
    let busy = state.git_busy.is_some();
    if !busy {
        input = input.on_action(|action| Message::Commit(CommitMsg::Edit(action)));
    }

    let (label, possible) = match state::commit_scope(state) {
        CommitScope::Staged(n) => (format!("Commit {n} staged"), true),
        CommitScope::All(n) => (format!("Commit all ({n})"), n > 0),
        CommitScope::Conflicts(n) => (format!("{n} to resolve first"), false),
    };
    let ready = possible && !busy && !state.commit.message.text().trim().is_empty();
    let button = widgets::small_button(label, ready.then_some(Message::Commit(CommitMsg::Commit)), p);

    let mut content = column![input].spacing(6.0);
    let unsaved = state::unsaved_changes(state);
    if unsaved > 0 {
        let files = if unsaved == 1 { "1 file has" } else { "Some files have" };
        content = content.push(
            text(format!("{files} unsaved edits, which won't be in the commit"))
                .font(fonts::sans(Weight::Medium))
                .size(crate::text_scale::px(12.0))
                .color(color(p.status_warning)),
        );
    }
    container(content.push(button)).padding(Padding { top: 4.0, right: 10.0, bottom: 8.0, left: 10.0 }).into()
}

fn changes_row(entry: &ChangesEntry, row_h: f32, pending_discard: bool, p: Palette) -> Element<'static, Message> {
    if pending_discard {
        return discard_confirm_row(&entry.path, row_h, p);
    }

    let (letter, kind_color) = kind_letter(entry.kind, p);
    let name = entry
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let contents = row![
        text(name)
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_strong))
            .width(Length::Fill),
        widgets::lang_badge(letter, color(kind_color), tint(kind_color, 0.16)),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let path = entry.path.clone();
    let rollback_path = entry.path.clone();

    // Two sibling buttons rather than one nested in the other — iced buttons
    // can't nest (see `tab_bar.rs`'s `tab_shell`, same shape for its select/
    // close pair). The rollback icon is always present (there's no
    // widget-level hover-enter/exit tracking in this codebase to hide it
    // until the row's hovered — see `tab_bar.rs`'s close button, muted the
    // same way), but stays muted until directly hovered, so it doesn't
    // compete with the filename at rest.
    let select = button(
        container(contents)
            .padding(Padding {
                top: 0.0,
                right: 4.0,
                bottom: 0.0,
                left: 22.0,
            })
            .height(Length::Fill)
            .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(row_h))
    .padding(0.0)
    .on_press(if matches!(entry.kind, ChangeKind::Added | ChangeKind::Untracked | ChangeKind::Conflicted) {
        Message::SelectFile(path)
    } else {
        Message::OpenDiffFor(path)
    })
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered {
                Some(tint(p.surface_raised, 0.6).into())
            } else {
                None
            },
            text_color: color(p.text_strong),
            ..button::Style::default()
        }
    });

    let rollback = button(widgets::center_fill(
        text("\u{21BA}").size(crate::text_scale::px(14.0)),
    ))
    .padding(0.0)
    .width(Length::Fixed(24.0))
    .height(Length::Fixed(row_h))
    .on_press(Message::PromptDiscardChange(rollback_path))
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if hovered { Some(tint(p.status_danger, 0.16).into()) } else { None },
            text_color: if hovered { color(p.status_danger) } else { tint(p.text_muted, 0.55) },
            ..button::Style::default()
        }
    });

    let (mark, tip, mark_color) = match (entry.staged, entry.unstaged) {
        (true, false) => ("\u{2713}", "Staged \u{2014} click to unstage", p.status_success),
        (true, true) => ("\u{b1}", "Partly staged \u{2014} click to stage the rest", p.status_warning),
        _ if entry.kind == ChangeKind::Conflicted => ("+", "Stage, once its conflicts are resolved", p.text_muted),
        _ => ("+", "Stage", p.text_muted),
    };
    let stage = button(widgets::center_fill(text(mark).font(fonts::mono(Weight::Bold)).size(crate::text_scale::px(14.0))))
        .padding(0.0)
        .width(Length::Fixed(24.0))
        .height(Length::Fixed(row_h))
        .on_press(Message::Commit(CommitMsg::ToggleStage(entry.path.clone())))
        .style(move |_theme, status| button::Style {
            background: (status == button::Status::Hovered).then(|| color(p.surface_hover).into()),
            text_color: color(mark_color),
            ..button::Style::default()
        });

    row![select, widgets::tooltip(stage, tip, p), rollback].align_y(Alignment::Center).into()
}

/// Shown in place of the (hidden-when-empty) CHANGES section for a git repo
/// with nothing changed — otherwise a clean tree just left a gap there with
/// no indication of *why* CHANGES wasn't showing.
fn clean_tree_row(p: Palette) -> Element<'static, Message> {
    row![
        widgets::dot(color(p.status_success), 6.0),
        text("Working tree clean")
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_muted)),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .padding([8.0, 12.0])
    .into()
}

/// The "CHANGES [n]" toggle header, always `Shrink`-height — sized before
/// the tree gets whatever's left, so it never eats into the 50% cap the rows
/// list gets (see `changes_rows`). `None` when there's nothing to show — an
/// empty, always-visible "Changes 0" header would just be clutter on a
/// clean working tree.
fn changes_header(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    if state.changed_files.is_empty() {
        return None;
    }

    let row_h = state.density.sidebar_row_h();
    let glyph = if state.changes_panel_open { "▾" } else { "▸" };
    let (total_ins, total_del) = state
        .changed_files
        .iter()
        .fold((0usize, 0usize), |(i, d), e| (i + e.insertions, d + e.deletions));

    Some(
        button(widgets::center_v(
            row![
                text(glyph).size(crate::text_scale::px(15.0)).color(color(p.text_muted)),
                text(format!("CHANGES [{}]", state.changed_files.len()))
                    .font(fonts::mono(Weight::Semibold))
                    .size(crate::text_scale::px(15.0))
                    .color(color(p.text_muted)),
                text(format!("+{total_ins}"))
                    .font(fonts::mono(Weight::Medium))
                    .size(crate::text_scale::px(15.0))
                    .color(color(p.status_success)),
                text(format!("\u{2212}{total_del}"))
                    .font(fonts::mono(Weight::Medium))
                    .size(crate::text_scale::px(15.0))
                    .color(color(p.status_danger)),
            ]
            .spacing(8.0)
            .align_y(Alignment::Center),
        ))
        .width(Length::Fill)
        .height(Length::Fixed(row_h))
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 8.0,
        })
        .on_press(Message::ToggleChangesPanel)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if hovered {
                    Some(tint(p.surface_raised, 0.6).into())
                } else {
                    None
                },
                ..button::Style::default()
            }
        })
        .into(),
    )
}

/// The scrollable list of changed-file rows, shown under the header when
/// `changes_panel_open`. Callers give this `Length::FillPortion(1)` against
/// the file tree's matching `FillPortion(1)` — an even split of whatever
/// vertical space is left after the header, which structurally caps this
/// list at half the sidebar (scrolling internally past that) rather than
/// letting a long changed-file list push the tree out of view.
fn changes_rows(state: &State, p: Palette) -> Element<'static, Message> {
    let row_h = state.density.sidebar_row_h();
    let rows: Vec<Element<'static, Message>> = state
        .changed_files
        .iter()
        .map(|entry| {
            let pending_discard = state.pending_discard.as_deref() == Some(entry.path.as_path());
            changes_row(entry, row_h, pending_discard, p)
        })
        .collect();
    // Right-padded so the scrollbar (drawn over the content rather than
    // reserving its own space — see the file tree's `[8.0, 4.0]` for the
    // same fix) doesn't sit on top of the rollback icon at the row's right
    // edge.
    scrollable(column(rows).padding(Padding {
        top: 0.0,
        right: 8.0,
        bottom: 0.0,
        left: 0.0,
    }))
    .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
    .style(widgets::scrollbar_style(p))
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// A small icon-glyph button (Collapse sidebar / Expand sidebar). Has a
/// solid background even at rest: the collapse button floats over the
/// tree's bottom-left corner.
fn footer_icon_button(label: &'static str, message: Message, size: f32, p: Palette) -> Element<'static, Message> {
    button(widgets::center_fill(text(label).size(crate::text_scale::px((size * 0.62).max(15.0)))))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .padding(0.0)
        .on_press(message)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: Some(if hovered { color(p.surface_raised) } else { color(p.bg_base) }.into()),
                text_color: if hovered {
                    color(p.accent_solid)
                } else {
                    color(p.text_muted)
                },
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
                ..button::Style::default()
            }
        })
        .into()
}

/// The collapse (left) and settings (right) buttons, floating in the
/// sidebar's bottom corners and vertically centered on the status
/// bar's band, so they line up with the main panel's bottom bar without a
/// footer strip of their own.
fn floating_collapse_button(state: &State, p: Palette) -> Element<'static, Message> {
    let bar_h = state.density.status_bar_h();
    let size = (bar_h - 2.0).min(30.0);
    let collapse = widgets::tooltip(footer_icon_button("\u{ab}", Message::CollapseSidebar, size, p), "Collapse sidebar", p);
    let settings = icon_button(&SETTINGS_ICON, Message::ToggleSettings, "Settings", state.settings_open, size, p);
    let settings = container(settings).style(move |_theme| container::Style {
        background: Some(color(p.bg_base).into()),
        border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
        ..container::Style::default()
    });
    container(row![collapse, Space::new().width(Length::Fill), settings].align_y(Alignment::Center))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_bottom(Length::Fill)
        .padding(Padding { top: 0.0, right: 10.0, bottom: (bar_h - size) / 2.0, left: 10.0 })
        .into()
}

/// The narrow activity rail shown in place of the full sidebar when
/// `state.sidebar_collapsed`: one button per sidebar section (each opens
/// the sidebar or view on it), then Settings and "expand".
fn collapsed_rail(state: &State, p: Palette) -> Element<'static, Message> {
    let (badge_fg, badge_bg) = (color(p.accent_solid), tint(p.accent_solid, 0.18));
    let expand = widgets::tooltip(footer_icon_button("\u{bb}", Message::ExpandSidebar, 24.0, p), "Expand sidebar", p);
    let search_active = state.active_tab == Some(state::TabKey::Search);
    let chat_active = state.chat_mode == state::ChatMode::Docked;
    let changes_tip = if state.changed_files.is_empty() { "Changes" } else { "Changes (uncommitted)" };

    let body = column![
        widgets::lang_badge(project_initial(state), badge_fg, badge_bg),
        widgets::hline(color(p.border_hairline)),
        icon_button(&RAIL_FILES, Message::RailOpen(RailTarget::Explorer), "Explorer", false, 30.0, p),
        icon_button(&RAIL_SEARCH, Message::RailOpen(RailTarget::Search), "Search", search_active, 30.0, p),
        icon_button(&RAIL_CHANGES, Message::RailOpen(RailTarget::Changes), changes_tip, !state.changed_files.is_empty(), 30.0, p),
        icon_button(&RAIL_CHAT, Message::RailOpen(RailTarget::Chat), "Assistant", chat_active, 30.0, p),
        Space::new().height(Length::Fill),
        icon_button(&SETTINGS_ICON, Message::ToggleSettings, "Settings", state.settings_open, 30.0, p),
        widgets::hline(color(p.border_hairline)),
        expand,
    ]
    .spacing(8.0)
    .align_x(Alignment::Center)
    .padding(Padding { top: 12.0, right: 0.0, bottom: (state.density.status_bar_h() - 24.0) / 2.0, left: 0.0 });

    container(body)
        .width(Length::Fixed(40.0))
        .height(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_base).into()),
            ..container::Style::default()
        })
        .into()
}

/// Raw SVG bytes for the EXPLORER header's icon buttons, embedded the same
/// way as the window icon (`main.rs`'s `ICON_RGBA`) — no filesystem lookup
/// at runtime. Single-color outline glyphs: `svg::Handle`'s rasterized
/// alpha mask is what the color-filter in `header_icon_button` recolors, so
/// the stroke color baked into these files is irrelevant to how they render.
const NEW_FILE_ICON: &[u8] = include_bytes!("../../assets/icons/explorer/new-file.svg");
const NEW_FOLDER_ICON: &[u8] = include_bytes!("../../assets/icons/explorer/new-folder.svg");
const TERMINAL_ICON: &[u8] = include_bytes!("../../assets/icons/explorer/terminal.svg");
const OPEN_FOLDER_ICON: &[u8] = include_bytes!("../../assets/icons/explorer/open-folder.svg");
const COLLAPSE_ALL_ICON: &[u8] = include_bytes!("../../assets/icons/explorer/collapse-all.svg");
const FILTER_ICON: &[u8] = include_bytes!("../../assets/icons/explorer/filter.svg");

/// A small SVG-icon header button with a tooltip. The `svg` widget tracks
/// its own hover [`svg::Status`] independent of the wrapping `button`
/// (both derive it from the same cursor-over-bounds check), so its
/// color-filter style swaps in lockstep with the button's own hover
/// background below. `active` keeps it accent-colored (the filter toggle).
fn header_icon_button(icon: &'static [u8], message: Message, tip: impl Into<String>, active: bool, p: Palette) -> Element<'static, Message> {
    let b = button(widgets::center_fill(
        svg(svg::Handle::from_memory(icon))
            .width(Length::Fixed(16.0))
            .height(Length::Fixed(16.0))
            .style(move |_theme, status| svg::Style {
                color: Some(if active || status == svg::Status::Hovered { color(p.accent_solid) } else { color(p.text_muted) }),
            }),
    ))
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(0.0)
    .on_press(message)
    .style(move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: if active {
                Some(tint(p.accent_solid, 0.16).into())
            } else if hovered {
                Some(color(p.surface_hover).into())
            } else {
                None
            },
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
            ..button::Style::default()
        }
    });
    widgets::tooltip(b, tip.into(), p)
}

/// The tree's "EXPLORER" header row: Filter / New file (⌘N) / New folder
/// (⇧⌘N) / Open terminal / Open project folder (in the OS file manager) /
/// Collapse all.
fn explorer_header(state: &State, p: Palette) -> Element<'static, Message> {
    // Six 28px buttons leave no room for the label in a narrow sidebar;
    // drop it there rather than let it run under the icons.
    let label: Element<'static, Message> = if state.sidebar_width >= 300.0 {
        text("EXPLORER")
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_muted))
            .wrapping(text::Wrapping::None)
            .width(Length::Fill)
            .into()
    } else {
        Space::new().width(Length::Fill).into()
    };
    row![
        label,
        header_icon_button(FILTER_ICON, Message::TreeFilterToggle, "Filter files (or just start typing)", state.tree_filter.is_some(), p),
        header_icon_button(NEW_FILE_ICON, Message::BeginDraft(DraftKind::NewFile), state.keymap.hint("New file", ShortcutAction::NewFile), false, p),
        header_icon_button(NEW_FOLDER_ICON, Message::BeginDraft(DraftKind::NewFolder), state.keymap.hint("New folder", ShortcutAction::NewFolder), false, p),
        header_icon_button(TERMINAL_ICON, Message::OpenTerminal, "Open terminal in project", false, p),
        header_icon_button(OPEN_FOLDER_ICON, Message::OpenProjectFolder, "Open in file manager", false, p),
        header_icon_button(COLLAPSE_ALL_ICON, Message::CollapseAllDirs, "Collapse all folders", false, p),
    ]
    .spacing(2.0)
    .align_y(Alignment::Center)
    .padding(Padding {
        top: 6.0,
        right: 8.0,
        bottom: 6.0,
        left: 12.0,
    })
    .into()
}

/// The filter box under the EXPLORER header, while `tree_filter` is `Some`.
fn filter_row(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let query = state.tree_filter.as_ref()?;
    let input = text_input("Filter files\u{2026}  (use / to match paths)", query)
        .id(state::tree_filter_input_id())
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(14.0))
        .padding([4.0, 8.0])
        .on_input(Message::TreeFilterChanged)
        .on_submit(Message::TreeFilterSubmit)
        .style(move |_theme, status| text_input::Style {
            background: color(p.surface_inset).into(),
            border: Border {
                color: if matches!(status, text_input::Status::Focused { .. }) { color(p.border_accent) } else { color(p.border_hairline) },
                width: 1.0,
                radius: 3.0.into(),
            },
            icon: color(p.text_muted),
            placeholder: color(p.text_muted),
            value: color(p.text_strong),
            selection: tint(p.accent_solid, 0.35),
        });
    let clear = widgets::tooltip(footer_icon_button("\u{2715}", Message::TreeFilterClear, 24.0, p), "Clear filter (Esc)", p);
    Some(
        row![input, clear]
            .spacing(6.0)
            .align_y(Alignment::Center)
            .padding(Padding { top: 0.0, right: 10.0, bottom: 8.0, left: 12.0 })
            .into(),
    )
}

pub fn view(state: &State, p: Palette) -> Element<'_, Message> {
    if state.sidebar_collapsed {
        return collapsed_rail(state, p);
    }

    // Everything below the project switcher — the changes header/rows, the
    // Explorer header and filter, and the file tree — shares one `Fill`
    // region so the tree always gets whatever the (optional, capped)
    // changes list doesn't use.
    let mut middle = column![];
    if let Some(header) = changes_header(state, p) {
        middle = middle.push(header);
        if state.changes_panel_open {
            middle = middle
                .push(commit_box(state, p))
                .push(container(changes_rows(state, p)).height(Length::FillPortion(1)))
                .push(widgets::hline(color(p.border_hairline)));
        } else {
            middle = middle.push(widgets::hline(color(p.border_hairline)));
        }
    } else if state.repo.is_some() {
        // A git repo with nothing to show in CHANGES — say so, rather than
        // just leaving a gap where that section would otherwise be.
        middle = middle.push(clean_tree_row(p)).push(widgets::hline(color(p.border_hairline)));
    }
    middle = middle.push(explorer_header(state, p));
    if let Some(filter) = filter_row(state, p) {
        middle = middle.push(filter);
    }
    middle = middle
        .push(widgets::hline(color(p.border_hairline)))
        .push(container(tree_list(state, p)).height(Length::FillPortion(1)));

    let body = column![
        project_switcher(state, p),
        widgets::hline(color(p.border_hairline)),
        middle.height(Length::Fill),
    ];

    container(iced::widget::stack![body, floating_collapse_button(state, p)])
        .width(Length::Fixed(state.sidebar_width))
        .height(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_base).into()),
            ..container::Style::default()
        })
        .into()
}

/// The branch switcher dropdown, under the header's branch name.
pub fn branch_menu(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let branches = state.branch_menu.as_ref()?;
    if state.sidebar_collapsed {
        return None;
    }
    let current = state.repo.as_ref().and_then(|r| r.branch_name());
    let rows: Vec<Element<'static, Message>> = branches
        .iter()
        .map(|branch| {
            let is_current = current.as_deref() == Some(branch.as_str());
            let mark = if is_current { "\u{2713}" } else { "" };
            button(
                row![
                    text(mark).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)).color(color(p.accent_solid)).width(Length::Fixed(14.0)),
                    text(branch.clone()).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(14.0)).wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([5.0, 8.0])
            .on_press_maybe((!is_current).then(|| Message::SwitchBranch(branch.clone())))
            .style(move |_theme, status| button::Style {
                background: if is_current {
                    Some(tint(p.accent_solid, 0.16).into())
                } else if status == button::Status::Hovered {
                    Some(color(p.bg_base).into())
                } else {
                    None
                },
                text_color: color(p.text_strong),
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
                ..button::Style::default()
            })
            .into()
        })
        .collect();

    let menu = container(
        column![
            text("BRANCHES").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(11.0)).color(color(p.text_muted)),
            scrollable(column(rows).spacing(2.0))
                .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
                .style(widgets::scrollbar_style(p))
                .height(Length::Shrink),
        ]
        .spacing(6.0)
        .padding(6.0),
    )
    .width(Length::Fixed((state.sidebar_width - 20.0).clamp(200.0, 300.0)))
    .max_height(360.0)
    .style(move |_theme| container::Style {
        background: Some(color(p.surface_raised).into()),
        border: Border { color: color(p.border_hairline), width: 1.5, radius: 3.0.into() },
        ..container::Style::default()
    });

    let positioned = container(menu).width(Length::Fill).height(Length::Fill).padding(Padding {
        top: state.density.title_bar_h() + 76.0,
        right: 0.0,
        bottom: 0.0,
        left: 10.0,
    });
    let backdrop = mouse_area(container(Space::new().width(Length::Fill).height(Length::Fill)).width(Length::Fill).height(Length::Fill))
        .on_press(Message::CloseBranchMenu);
    Some(iced::widget::stack![backdrop, positioned].into())
}

/// The label that follows the pointer while dragging a tree entry.
pub fn drag_ghost(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let drag = state.tree_drag.as_ref().filter(|d| d.moved)?;
    let name = drag.source.file_name()?.to_string_lossy().into_owned();
    let target = state::drop_target(state).map(|t| {
        let rel = t.strip_prefix(&state.root).unwrap_or(&t).display().to_string();
        if rel.is_empty() { "project root".to_string() } else { format!("{rel}/") }
    });
    let label = match target {
        Some(target) => format!("{name}  \u{2192}  {target}"),
        None => name,
    };
    let pill = container(text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)).color(color(p.text_strong)))
        .padding([4.0, 8.0])
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_raised).into()),
            border: Border { color: color(p.border_accent), width: 1.0, radius: 3.0.into() },
            ..container::Style::default()
        });
    Some(
        container(pill)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding { top: state.mouse_pos.y + 14.0, right: 0.0, bottom: 0.0, left: state.mouse_pos.x + 14.0 })
            .into(),
    )
}

/// A thin drag handle on the sidebar's right edge — pressing it starts a
/// resize (`Message::SidebarResizeStarted`); the actual drag is then driven
/// by the window-wide cursor subscription in `state::subscription`, since
/// this handle is far narrower than the mouse can move between frames.
pub fn resize_handle(p: Palette) -> Element<'static, Message> {
    mouse_area(
        container(Space::new().width(Length::Fixed(4.0)).height(Length::Fill))
            .width(Length::Fixed(4.0))
            .height(Length::Fill)
            .style(move |_theme| container::Style {
                background: Some(color(p.border_hairline).into()),
                ..container::Style::default()
            }),
    )
    .interaction(iced::mouse::Interaction::ResizingHorizontally)
    .on_press(Message::SidebarResizeStarted)
    .into()
}
