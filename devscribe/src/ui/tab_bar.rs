use devscribe_core::theme::Palette;
use iced::alignment::Vertical;
use iced::font::Weight;
use iced::widget::{button, canvas, column, container, mouse_area, row, scrollable, text, Space};
use iced::{Alignment, Border, Color, Element, Length, Padding};
use std::time::Duration;

use crate::color::color;
use crate::density::Density;
use crate::fonts;
use crate::state::{self, EditorState, Message, OpenTab, State, TabKey};
use crate::ui::search_icon::SearchIcon;
use crate::widgets;

/// Transparent rather than `border_hairline` when inactive — an active tab
/// is the only one that gets an underline at all (matching the reference
/// editor mockup, where unselected tabs sit flush with no dividing line),
/// so the color/active split doesn't compete with a second, always-on line
/// underneath every tab regardless of state.
fn underline_color(active: bool, p: Palette) -> Color {
    if active {
        color(p.accent_solid)
    } else {
        Color::TRANSPARENT
    }
}

/// Wraps `content` with a 3px active/inactive indicator along its bottom
/// edge, sized to `content`'s own natural width rather than stretching to
/// fill the tab bar.
///
/// Deliberately *not* a `Length::Fill`-width strip stacked below `content`
/// in a `column!` — a `Fill` child inside a `Shrink` column still expands to
/// whatever (generous) max-width limit the ancestor `Row` hands it, so with
/// this tab as the last/only item in the bar, that stacked-underline version
/// stretched all the way to the far edge instead of tracking the tab. This
/// version paints the indicator as the *container's own background*, showing
/// through only the 3px of bottom padding `content` doesn't cover — so the
/// container's width is simply `content`'s width, no `Fill` involved.
const UNDERLINE_THICKNESS: f32 = 3.0;

fn with_underline(content: Element<'static, Message>, active: bool, p: Palette) -> Element<'static, Message> {
    container(content)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: UNDERLINE_THICKNESS,
            left: 0.0,
        })
        .style(move |_theme| container::Style {
            background: Some(underline_color(active, p).into()),
            ..container::Style::default()
        })
        .into()
}

/// Wraps a tab's element with hover tracking (`State::tab_hover`) that
/// drives the hover-preview card (`hover_preview`, roadmap item 2) — every
/// real tab (file, diff, chat) gets this; the fixed search icon doesn't,
/// since there's no "content" of its own to preview.
fn hoverable(element: Element<'static, Message>, key: TabKey) -> Element<'static, Message> {
    mouse_area(element)
        .on_enter(Message::TabHoverStart(key.clone()))
        .on_exit(Message::TabHoverEnd(key))
        .into()
}

/// The fixed, always-visible project-search icon — not a closeable tab (see
/// `OpenTab`'s doc), just a pinned entry point into the search view.
fn search_icon_tab(active: bool, p: Palette, density: Density) -> Element<'static, Message> {
    let tab_h = density.tab_bar_h() - 1.0;
    let icon_color = if active { color(p.text_strong) } else { color(p.text_muted) };
    let icon = canvas(SearchIcon { color: icon_color })
        .width(Length::Fixed(14.0))
        .height(Length::Fixed(14.0));

    let select = button(widgets::center_fill(icon))
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(tab_h))
        .padding(0.0)
        .on_press(Message::FocusSearchTab)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if active {
                    Some(color(p.bg_canvas).into())
                } else if hovered {
                    Some(color(p.surface_hover).into())
                } else {
                    None
                },
                ..button::Style::default()
            }
        });

    with_underline(select.into(), active, p)
}

/// The select-button + close-button + active-underline shell shared by every
/// tab kind. `content` is whatever that tab kind wants to show as its label.
///
/// The active background is painted once, by the outer `container` wrapping
/// both buttons — not by each button individually. Two adjacent buttons each
/// only fill their own (content-sized) bounds, so painting the "active" fill
/// on both left a visible gap between the label and the close button instead
/// of one continuous highlighted tab. Buttons can't nest in iced, so this
/// container is the only shared surface both can sit on.
/// `select`/`close` are passed in as full `Message`s rather than derived
/// from a `TabKey` here, so this can back both real `open_tabs`-backed tabs
/// (`Message::SelectOpenTab`/`CloseTab`) *and* the virtual `Chat` tab
/// (`Message::ChatOpenTab`/`ChatCloseTab`, since `close_tab` only ever
/// looks tabs up in `open_tabs`, which `Chat` is never part of — see
/// `TabKey::Chat`'s own doc comment).
fn tab_shell(
    select: Message,
    close: Message,
    active: bool,
    pinned: Option<Message>,
    p: Palette,
    density: Density,
    content: Element<'static, Message>,
) -> Element<'static, Message> {
    let tab_h = density.tab_bar_h() - 1.0;

    let select = button(widgets::center_v(content))
        .height(Length::Fixed(tab_h))
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 16.0,
        })
        .on_press(select)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if !active && hovered {
                    Some(color(p.surface_hover).into())
                } else {
                    None
                },
                // `accent_on`: the readable text color on `accent_solid`,
                // which the active tab is filled with below.
                text_color: if active {
                    color(p.accent_on)
                } else {
                    color(p.text_muted)
                },
                ..button::Style::default()
            }
        });

    // A pinned tab swaps its close (X) button for a pin icon: clicking it
    // unpins rather than closing outright, so getting rid of a pinned tab
    // always takes two deliberate clicks (unpin, then the now-restored X) —
    // never one, which is the whole point of pinning it (see
    // `close_tab_unless_pinned`'s own doc comment). `widgets::pin_icon`
    // rather than a Unicode pin glyph — see its own doc comment for why a
    // glyph risks either a missing-glyph box or a stray splash of color in
    // an otherwise monochrome icon set.
    let (close_content, close_message, close_tip): (Element<'static, Message>, Message, &'static str) = match pinned {
        Some(unpin) => (widgets::pin_icon(color(p.text_muted), 10.0), unpin, "Pinned \u{2014} click to unpin"),
        None => (text("\u{2715}").size(crate::text_scale::px(13.0)).into(), close, "Close tab"),
    };
    let close = button(widgets::center_fill(close_content))
        .padding(0.0)
        .width(Length::Fixed(20.0))
        .height(Length::Fixed(tab_h))
        .on_press(close_message)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if hovered {
                    Some(color(p.surface_hover).into())
                } else {
                    None
                },
                // Only affects the close-X text (`text_color` inherits into
                // a `Text` child, not `pin_icon`'s own fixed-color shapes) —
                // the pin icon stays a flat, non-hover-reactive color, an
                // accepted trade-off for not needing per-frame hover state
                // threaded into `pin_icon`'s construction.
                text_color: if hovered {
                    color(p.text_strong)
                } else if active {
                    color(p.accent_on)
                } else {
                    color(p.text_muted)
                },
                ..button::Style::default()
            }
        });
    let close = widgets::tooltip(close, close_tip, p);

    let inner = container(row![select, close].align_y(Alignment::Center))
        .height(Length::Fixed(tab_h))
        .style(move |_theme| container::Style {
            // The active tab is a solid block of the accent color, so it
            // reads at a glance which file is in front.
            background: active.then(|| color(p.accent_solid).into()),
            ..container::Style::default()
        });

    with_underline(inner.into(), active, p)
}

fn file_tab_label(editor: &EditorState, p: Palette) -> Element<'static, Message> {
    // An untitled buffer (no file on disk yet — `editor.path` is a
    // synthetic "Untitled-N", see `state::begin_untitled_buffer`) gets the
    // mockup's accent-tinted `TXT` glyph rather than a language badge:
    // `Lang::from_path` would otherwise fall through to `Lang::Other`'s
    // generic "no extension" glyph, indistinguishable from any other
    // unrecognized real file.
    let (fg, bg, code) = if editor.document.path().is_none() {
        (color(p.accent_solid), Color { a: 0.22, ..color(p.accent_solid) }, "TXT".to_string())
    } else {
        let lang = crate::fs_tree::Lang::from_path(&editor.path);
        let (fg, bg) = lang.badge(p);
        (fg, bg, lang.code(&editor.path))
    };
    let name = editor
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut contents = row![
        widgets::lang_badge(code, fg, bg),
        text(name)
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0)),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);
    if editor.document.is_dirty() {
        contents = contents.push(widgets::dot(color(p.status_warning), 5.0));
    }
    contents.into()
}

fn diff_tab_label(path: &std::path::Path) -> Element<'static, Message> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    row![text(format!("{name} \u{2194} HEAD"))
        .font(fonts::sans(Weight::Medium))
        .size(crate::text_scale::px(15.0))]
    .into()
}

/// A closed tab's label, fading out in place (`State::tab_closing_ghosts`)
/// — plain text, no button/close/pin affordance of its own, since there's
/// nothing left underneath it to act on.
fn closing_ghost_view(ghost: &state::ClosingTabGhost, bar_h: f32, p: Palette) -> Element<'static, Message> {
    let progress = (ghost.started_at.elapsed().as_secs_f32() / state::TAB_ANIM_DURATION.as_secs_f32()).min(1.0);
    let alpha = 1.0 - progress;
    container(
        text(ghost.label.clone())
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(Color { a: alpha, ..color(p.text_muted) }),
    )
    .height(Length::Fixed(bar_h))
    .align_y(Vertical::Center)
    .padding(Padding { top: 0.0, right: 16.0, bottom: 0.0, left: 16.0 })
    .into()
}

fn chat_tab_label(p: Palette) -> Element<'static, Message> {
    row![
        widgets::dot(color(p.accent_solid), 6.0),
        text("Chat").font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(15.0)),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .into()
}

pub fn view(state: &State, p: Palette) -> Element<'static, Message> {
    let bar_h = state.density.tab_bar_h();

    let search_active = state.active_tab.as_ref() == Some(&TabKey::Search);
    let mut tab_elements: Vec<Element<'static, Message>> =
        vec![search_icon_tab(search_active, p, state.density)];
    // Chat, when opened in tab view, is pinned immediately after the search
    // icon rather than appended after every file tab — keeping it visible
    // near the fixed search entry point instead of drifting off past
    // however many file tabs happen to be scrolled open.
    if state.chat_tab_open {
        let active = state.active_tab.as_ref() == Some(&TabKey::Chat);
        // Never pinnable (see `State::pinned_tabs`'s own doc comment).
        let shell = tab_shell(Message::ChatOpenTab, Message::ChatCloseTab, active, None, p, state.density, chat_tab_label(p));
        tab_elements.push(hoverable(shell, TabKey::Chat));
    }
    tab_elements.extend(state.open_tabs.iter().flat_map(|tab| {
        let key = tab.key();
        let active = state.active_tab.as_ref() == Some(&key);
        let label = match tab {
            OpenTab::File(editor) => file_tab_label(editor, p),
            OpenTab::Diff(path) => diff_tab_label(path),
        };
        let pinned = state::is_tab_pinned(state, &key).then(|| Message::ToggleTabPinned(key.clone()));
        let shell = tab_shell(Message::SelectOpenTab(key.clone()), Message::CloseTab(key.clone()), active, pinned, p, state.density, label);

        let mut items: Vec<Element<'static, Message>> = Vec::with_capacity(2);
        // A shrinking leading spacer stands in for a real slide-in: the tab
        // itself renders at full size from frame one (no clipping/reflow
        // tricks needed), while the gap it's sliding out of collapses to 0
        // over `TAB_ANIM_DURATION`. See `TabAnimTick`'s own doc comment for
        // why this needs its own tick instead of piggybacking on
        // `TabPreviewTick`.
        if let Some(started) = state.tab_opening.get(&key) {
            let progress = (started.elapsed().as_secs_f32() / state::TAB_ANIM_DURATION.as_secs_f32()).min(1.0);
            let width = state::TAB_SLIDE_PX * (1.0 - progress);
            if width > 0.0 {
                items.push(Space::new().width(Length::Fixed(width)).into());
            }
        }
        items.push(hoverable(shell, key));
        items
    }));
    for ghost in &state.tab_closing_ghosts {
        tab_elements.push(closing_ghost_view(ghost, bar_h, p));
    }

    let tabs = scrollable(row(tab_elements).height(Length::Fixed(bar_h)))
        .direction(scrollable::Direction::Horizontal(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .width(Length::Fill)
        .height(Length::Fixed(bar_h));

    let overflow_open = state.overflow_open;
    let overflow = button(widgets::center_fill(text("\u{22ef}").size(crate::text_scale::px(15.0))))
        .width(Length::Fixed(bar_h))
        .height(Length::Fixed(bar_h))
        .padding(0.0)
        .on_press(Message::ToggleOverflow)
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                text_color: if hovered || overflow_open {
                    color(p.text_strong)
                } else {
                    color(p.text_muted)
                },
                ..button::Style::default()
            }
        });
    let overflow = widgets::tooltip(overflow, "More tab actions", p);

    let bar = row![tabs, overflow].align_y(Alignment::Center);

    container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(bar_h))
        .align_y(Vertical::Center)
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_base).into()),
            ..container::Style::default()
        })
        .into()
}

fn overflow_row(label: &'static str, shortcut: &'static str, message: Message, p: Palette) -> Element<'static, Message> {
    button(
        row![
            text(label)
                .font(fonts::sans(Weight::Medium))
                .size(crate::text_scale::px(15.0))
                .color(color(p.text_strong))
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

/// The `⋯` button's dropdown: Close others / Reveal in tree / Reopen closed
/// tab — real, undecorated actions (see `state.rs`'s `close_other_tabs`/
/// `reveal_active_in_tree`/`reopen_closed_tab`). Deliberately omits the
/// mockup's "Split right" row: no split-pane state exists anywhere, and the
/// mockup's own `onClick` for it just closes the menu — same
/// not-a-real-build-target treatment as the window control buttons (see the
/// roadmap's item 7). Rendered as a top-level `stack!` layer, same
/// backdrop-close pattern as `settings_panel`/`command_palette`/
/// `context_menu`, positioned under the tab bar's own `⋯` button.
pub fn overflow_menu(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    if !state.overflow_open {
        return None;
    }

    let mut rows: Vec<Element<'static, Message>> =
        vec![
            overflow_row("Close all other tabs", "\u{2325}\u{2318}W", Message::CloseOtherTabs, p),
            overflow_row("Close saved tabs", "\u{2303}\u{2423} b d", Message::CloseSavedTabs, p),
        ];
    // Only a `File` tab is pinnable (see `State::pinned_tabs`) — omitted
    // entirely rather than shown disabled when the active tab is
    // `Diff`/`Search`/`Chat`/nothing.
    if let Some(key @ TabKey::File(_)) = state.active_tab.clone() {
        let label = if state::is_tab_pinned(state, &key) { "Unpin tab" } else { "Pin tab" };
        rows.push(overflow_row(label, "", Message::ToggleTabPinned(key), p));
    }
    let menu = container(
        column(rows)
        .spacing(2.0)
        .padding(6.0),
    )
    .width(Length::Fixed(214.0))
    .style(move |_theme| container::Style {
        background: Some(color(p.surface_raised).into()),
        border: Border {
            color: color(p.border_hairline),
            width: 1.5,
            radius: 3.0.into(),
        },
        ..container::Style::default()
    });

    let positioned = container(menu)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_right(Length::Fill)
        .padding(Padding {
            top: state.density.title_bar_h() + state.density.tab_bar_h() + 4.0,
            right: 8.0,
            bottom: 0.0,
            left: 0.0,
        });

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::ToggleOverflow);

    Some(iced::widget::stack![backdrop, positioned].into())
}

/// How long the mouse has to rest on a tab before its preview appears — long
/// enough that sweeping across the bar to reach a different tab doesn't
/// flash a preview for every tab passed over, but still within the same
/// 200-300ms responsiveness band every other hover popup in the app uses
/// (see `state::editor::HOVER_DWELL`, the LSP hover popup).
pub const TAB_PREVIEW_DWELL: Duration = Duration::from_millis(250);

/// Roadmap item 2: a small floating card previewing whichever tab the mouse
/// has rested on for `TAB_PREVIEW_DWELL` — the first few lines for a file
/// tab, the same label the tab itself shows for diff/chat. Anchored near the
/// tab bar's own left edge (accounting for the sidebar's width) rather than
/// tracking the hovered tab's exact on-screen x — the same "don't chase
/// pixel-perfect placement" call `overflow_menu` above already makes for its
/// own popup, which only needs to land *near* the control that opened it.
pub fn hover_preview(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let (key, since) = state.tab_hover.as_ref()?;
    if since.elapsed() < TAB_PREVIEW_DWELL {
        return None;
    }

    let body: Element<'static, Message> = match key {
        TabKey::File(path) => {
            let editor = state::find_editor(state, path)?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // A handful of lines is enough to recognize the file, and stays
            // cheap to shape — this reruns on every hover-move, not just once.
            let preview_lines: Vec<Element<'static, Message>> = (0..editor.document.line_count().min(8))
                .map(|line| {
                    text(editor.document.line_text_capped(line, 90))
                        .font(fonts::mono(Weight::Normal))
                        .size(crate::text_scale::px(12.0))
                        .color(color(p.text_muted))
                        .into()
                })
                .collect();
            column![
                text(name).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(13.5)).color(color(p.text_strong)),
                column(preview_lines).spacing(2.0),
            ]
            .spacing(6.0)
            .into()
        }
        TabKey::Diff(path) => diff_tab_label(path),
        TabKey::Chat => chat_tab_label(p),
        // Not a hoverable tab (`hoverable` is never applied to it) — never
        // actually reached, but exhaustive rather than assuming so.
        TabKey::Search => return None,
    };

    let card = container(body)
        .padding(10.0)
        .max_width(320.0)
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_raised).into()),
            border: Border {
                color: color(p.border_hairline),
                width: 1.5,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        });

    // Same `sidebar_width`/collapsed-rail-width math the resize handle
    // itself is sized against (`sidebar.rs`) — the tab bar starts right
    // after the sidebar, not at the window's own left edge.
    let left = if state.sidebar_collapsed { 40.0 } else { state.sidebar_width + 4.0 };
    let positioned = container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: state.density.title_bar_h() + state.density.tab_bar_h() + 4.0,
            right: 0.0,
            bottom: 0.0,
            left: left + 12.0,
        });

    Some(positioned.into())
}

fn switcher_row(state: &State, key: &TabKey, selected: bool, p: Palette) -> Element<'static, Message> {
    let label: Element<'static, Message> = match key {
        TabKey::File(path) => {
            state::find_editor(state, path).map(|e| file_tab_label(e, p)).unwrap_or_else(|| text("").into())
        }
        TabKey::Diff(path) => diff_tab_label(path),
        TabKey::Chat => chat_tab_label(p),
        TabKey::Search => text("Search").into(),
    };

    button(container(label).width(Length::Fill).padding([8.0, 14.0]))
        .width(Length::Fill)
        .padding(0.0)
        .on_press(Message::SelectTabSwitcherEntry(key.clone()))
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if selected {
                    Some(color(p.surface_hover).into())
                } else if hovered {
                    Some(color(p.surface_hover).into())
                } else {
                    None
                },
                text_color: if selected {
                    color(p.text_strong)
                } else {
                    color(p.text_muted)
                },
                // The switcher's current pick used to be conveyed by text
                // color alone — a background tint plus a left accent bar
                // now marks it visibly too (accessibility pass, item 12).
                border: if selected {
                    Border { color: color(p.border_focus), width: 1.5, radius: 0.0.into() }
                } else {
                    Border::default()
                },
                ..button::Style::default()
            }
        })
        .into()
}

/// Roadmap item 2's Ctrl+Tab quick switcher — distinct from the `⌘K`
/// command palette (`command_palette.rs`): no query box, no fuzzy search,
/// just the open-tab list with the current pick highlighted, meant to be
/// driven entirely by holding Ctrl and tapping Tab (`Message::StepTabSwitcher`)
/// rather than typing. A direct click on an entry still works too
/// (`Message::SelectTabSwitcherEntry`), for anyone who let go of Ctrl to
/// reach for the mouse instead.
pub fn switcher_view(state: &State, p: Palette) -> Option<Element<'static, Message>> {
    let switcher = state.tab_switcher.as_ref()?;

    let rows: Vec<Element<'static, Message>> = switcher
        .entries
        .iter()
        .enumerate()
        .map(|(i, key)| switcher_row(state, key, i == switcher.selected, p))
        .collect();

    let panel = container(column![
        container(
            text("SWITCH TAB")
                .font(fonts::mono(Weight::Semibold))
                .size(crate::text_scale::px(12.0))
                .color(color(p.text_muted)),
        )
        .padding(Padding {
            top: 10.0,
            right: 14.0,
            bottom: 6.0,
            left: 14.0,
        }),
        scrollable(column(rows))
            .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
            .style(widgets::scrollbar_style(p))
            .height(Length::Shrink),
    ])
    .width(Length::Fixed(360.0))
    .style(move |_theme| container::Style {
        background: Some(color(p.bg_base).into()),
        border: Border {
            color: color(p.border_accent),
            width: 1.5,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    });

    // Same click-shield pattern `command_palette.rs`'s own panel uses —
    // without it, a click on the header label or any other dead space would
    // fall through to the backdrop and close the switcher.
    let panel = mouse_area(panel).on_press(Message::Noop);

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_theme| container::Style {
                background: Some(
                    Color {
                        a: 0.35,
                        ..color(p.bg_canvas)
                    }
                    .into(),
                ),
                ..container::Style::default()
            }),
    )
    .on_press(Message::CloseTabSwitcher);

    let centered = container(panel).width(Length::Fill).height(Length::Fill).center(Length::Fill);

    Some(iced::widget::stack![backdrop, centered].into())
}
