use devscribe_core::lsp;
use devscribe_core::theme::Palette;
use iced::advanced::widget::operation::scrollable::Scrollable;
use iced::advanced::widget::operation::Outcome;
use iced::advanced::widget::{Id, Operation};
use iced::alignment::Vertical;
use iced::font::Weight;
use iced::gradient::Linear;
use iced::widget::{button, canvas, column, container, mouse_area, row, scrollable, stack, text, Space};
use iced::mouse;
use iced::{Alignment, Border, Color, Degrees, Element, Gradient, Length, Padding, Rectangle, Vector};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::color::color;
use crate::density::Density;
use crate::fonts;
use crate::state::{self, EditorState, Message, OpenTab, Pane, State, TabBarViewport, TabKey};
use crate::ui::search_icon::SearchIcon;
use crate::widgets;

/// Thickness of the active tab's outline.
const ACTIVE_BORDER_WIDTH: f32 = 1.0;
/// Corner radius of the active tab's outline.
const ACTIVE_BORDER_RADIUS: f32 = 4.0;
/// Gap between the bar's top/bottom edges and a tab's outline.
const TAB_INSET: f32 = 4.0;
/// Width of the close / dirty-dot / pin slot at a tab's right end.
const CLOSE_SLOT_W: f32 = 20.0;
/// Width of the fades over the strip's ends that hint at more tabs
/// scrolled out of view.
const EDGE_FADE_W: f32 = 28.0;
/// Pixels one notch of a vertical mouse wheel scrolls the strip sideways —
/// the same step `scrollable` itself uses for a line of wheel movement.
const WHEEL_LINE_PX: f32 = 60.0;

pub fn scroll_id() -> Id {
    Id::new("tab-bar-scroll")
}

fn active_tab_id() -> Id {
    Id::new("tab-bar-active")
}

/// How a tab's outline is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Highlight {
    /// Not shown in any pane: no outline.
    None,
    /// Shown in the pane with keyboard focus: accent outline.
    Focused,
    /// Shown in the other (split) pane: neutral outline.
    Unfocused,
}

impl Highlight {
    fn is_shown(self) -> bool {
        self != Highlight::None
    }
}

/// The outline for `key`: the primary pane's tab and the split pane's tab
/// are both outlined, but only the one in the focused pane gets the accent.
fn highlight_for(state: &State, key: &TabKey) -> Highlight {
    let split_focused = state.split_tab.is_some() && state.active_pane == Pane::Split;
    if state.active_tab.as_ref() == Some(key) {
        if split_focused { Highlight::Unfocused } else { Highlight::Focused }
    } else if state.split_tab.as_ref() == Some(key) {
        if split_focused { Highlight::Focused } else { Highlight::Unfocused }
    } else {
        Highlight::None
    }
}

/// Wraps `content` in a thin outline when it's shown in a pane (accent for
/// the focused pane, neutral for the other); other tabs get a transparent
/// border of the same width, so switching tabs never shifts any label by a
/// pixel. No fill: the outline alone marks the tab that's in front.
///
/// The outline is inset `TAB_INSET` from the bar's top/bottom edges (so it
/// never looks clipped by them), and `content` is padded by the border width
/// so a hovered close button's fill can't paint over the outline. The
/// focused pane's tab gets `active_tab_id`, which `measure` looks for to
/// scroll it into view.
fn framed(
    content: Element<'static, Message>,
    highlight: Highlight,
    background: Option<Color>,
    is_focused: bool,
    p: Palette,
    density: Density,
) -> Element<'static, Message> {
    let mut frame = container(content).padding(ACTIVE_BORDER_WIDTH).style(move |_theme| container::Style {
        background: background.map(Into::into),
        border: Border {
            color: match highlight {
                Highlight::Focused => color(p.accent_solid),
                Highlight::Unfocused => color(p.border_strong),
                Highlight::None => Color::TRANSPARENT,
            },
            width: ACTIVE_BORDER_WIDTH,
            radius: ACTIVE_BORDER_RADIUS.into(),
        },
        ..container::Style::default()
    });
    if is_focused {
        frame = frame.id(active_tab_id());
    }
    container(frame)
        .height(Length::Fixed(density.tab_bar_h()))
        .padding(Padding { top: 0.0, right: 1.0, bottom: 0.0, left: 1.0 })
        .align_y(Vertical::Center)
        .into()
}

/// Inner height of a tab's clickable area: the bar height minus a small
/// top/bottom inset and the outline itself.
fn tab_inner_h(density: Density) -> f32 {
    density.tab_bar_h() - 2.0 * TAB_INSET - 2.0 * ACTIVE_BORDER_WIDTH
}

/// The fixed, always-visible project-search icon — not a closeable tab (see
/// `OpenTab`'s doc), just a pinned entry point into the search view.
fn search_icon_tab(active: bool, p: Palette, density: Density) -> Element<'static, Message> {
    let tab_h = tab_inner_h(density);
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
                background: if !active && hovered {
                    Some(color(p.surface_hover).into())
                } else {
                    None
                },
                ..button::Style::default()
            }
        });

    let highlight = if active { Highlight::Focused } else { Highlight::None };
    framed(select.into(), highlight, None, false, p, density)
}

/// Everything about one tab that `tab_shell` draws.
struct TabSpec {
    key: TabKey,
    /// Left press: select (and, for a real tab, start a drag).
    select: Message,
    close: Message,
    /// `Some(unpin)` for a pinned tab — see the close slot below.
    pinned: Option<Message>,
    highlight: Highlight,
    hovered: bool,
    dirty: bool,
    /// Being dragged to a new position (`State::tab_drag`, after it moved).
    dragging: bool,
    content: Element<'static, Message>,
}

/// The close slot at a tab's right end. It always takes the same width, so
/// labels never shift, and shows, in order of precedence:
/// - a pinned tab's pin (click to unpin: closing a pinned tab always takes
///   two deliberate clicks, see `close_tab_unless_pinned`);
/// - the close ✕ while the tab is hovered;
/// - the unsaved-changes dot;
/// - the close ✕ on a shown (outlined) tab;
/// - nothing, on any other tab, to keep the bar calm.
fn close_slot(spec: &TabSpec, p: Palette, tab_h: f32) -> Element<'static, Message> {
    let shown = spec.highlight.is_shown();
    let close_button = |content: Element<'static, Message>, message: Message, tip: &'static str| {
        let b = button(widgets::center_fill(content))
            .padding(0.0)
            .width(Length::Fixed(CLOSE_SLOT_W))
            .height(Length::Fixed(CLOSE_SLOT_W))
            .on_press(message)
            .style(move |_theme, status| {
                let hovered = status == button::Status::Hovered;
                button::Style {
                    background: hovered.then(|| color(p.surface_hover).into()),
                    border: Border { radius: 3.0.into(), ..Border::default() },
                    text_color: if hovered || shown { color(p.text_strong) } else { color(p.text_muted) },
                    ..button::Style::default()
                }
            });
        widgets::tooltip(b, tip, p)
    };
    let slot: Element<'static, Message> = if let Some(unpin) = spec.pinned.clone() {
        close_button(widgets::pin_icon(color(p.text_muted), 10.0), unpin, "Pinned \u{2014} click to unpin")
    } else if spec.hovered || (shown && !spec.dirty) {
        close_button(text("\u{2715}").size(crate::text_scale::px(13.0)).into(), spec.close.clone(), "Close tab")
    } else if spec.dirty {
        widgets::center_fill(widgets::dot(color(p.status_warning), 7.0))
    } else {
        Space::new().into()
    };
    container(slot)
        .width(Length::Fixed(CLOSE_SLOT_W))
        .height(Length::Fixed(tab_h))
        .align_y(Vertical::Center)
        .into()
}

/// The label + close-slot shell shared by every tab kind, wrapped in its
/// outline (`framed`) and in a `mouse_area` that handles the tab's mouse
/// gestures: left press selects (and starts a drag), middle press closes,
/// right press opens the tab's context menu, enter/exit track hover (style,
/// preview card, drag targets). The close/pin button captures its own left
/// press, so clicking it never also selects the tab.
fn tab_shell(spec: TabSpec, is_focused: bool, p: Palette, density: Density) -> Element<'static, Message> {
    let tab_h = tab_inner_h(density);
    let shown = spec.highlight.is_shown();
    let text_color = if shown || spec.dragging {
        color(p.text_strong)
    } else if spec.hovered {
        color(p.text_body)
    } else {
        color(p.text_muted)
    };
    let close = close_slot(&spec, p, tab_h);
    let label = container(widgets::center_v(spec.content))
        .height(Length::Fixed(tab_h))
        .padding(Padding { top: 0.0, right: 4.0, bottom: 0.0, left: 12.0 })
        .style(move |_theme| container::Style { text_color: Some(text_color), ..container::Style::default() });
    let inner = row![label, close, Space::new().width(Length::Fixed(4.0))]
        .align_y(Alignment::Center)
        .height(Length::Fixed(tab_h));

    let background = if spec.dragging {
        Some(color(p.surface_raised))
    } else if spec.hovered && !shown {
        Some(color(p.surface_hover))
    } else {
        None
    };
    let framed = framed(inner.into(), spec.highlight, background, is_focused, p, density);

    let key = spec.key;
    let context = Message::OpenTabContext(key.clone());
    mouse_area(framed)
        .on_press(spec.select)
        // A quick click can release before `tab_drag_events` is subscribed;
        // ending the drag here too means it can never outlive the click.
        .on_release(Message::TabDragEnded)
        .on_middle_press(spec.close)
        .on_right_press(context)
        .on_enter(Message::TabHoverStart(key.clone()))
        .on_exit(Message::TabHoverEnd(key))
        .interaction(if spec.dragging { mouse::Interaction::Grabbing } else { mouse::Interaction::Pointer })
        .into()
}

/// The shortest trailing run of parent folders that tells apart open files
/// sharing a name (`mod.rs`, `index.ts`, ...) — `src/state` vs `src/ui` —
/// keyed by path. Files with a unique name get no entry.
fn disambiguators(paths: &[PathBuf]) -> HashMap<PathBuf, String> {
    let mut by_name: HashMap<String, Vec<&PathBuf>> = HashMap::new();
    for path in paths {
        if let Some(name) = path.file_name() {
            by_name.entry(name.to_string_lossy().into_owned()).or_default().push(path);
        }
    }
    let mut out = HashMap::new();
    for group in by_name.values().filter(|g| g.len() > 1) {
        let parents: Vec<Vec<String>> = group
            .iter()
            .map(|path| {
                path.parent()
                    .map(|dir| dir.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect())
                    .unwrap_or_default()
            })
            .collect();
        let max_depth = parents.iter().map(Vec::len).max().unwrap_or(0).max(1);
        let suffix = |dirs: &Vec<String>, depth: usize| dirs[dirs.len().saturating_sub(depth)..].join("/");
        let depth = (1..=max_depth)
            .find(|&depth| {
                let mut seen = std::collections::HashSet::new();
                parents.iter().all(|dirs| seen.insert(suffix(dirs, depth)))
            })
            .unwrap_or(max_depth);
        for (path, dirs) in group.iter().zip(&parents) {
            let s = suffix(dirs, depth);
            if !s.is_empty() {
                out.insert((*path).clone(), s);
            }
        }
    }
    out
}

/// `(errors, warnings)` the language server reports for `editor`.
fn diagnostic_counts(editor: &EditorState) -> (usize, usize) {
    editor.diagnostics.iter().fold((0, 0), |(e, w), d| {
        if d.severity == lsp::DiagnosticSeverity::ERROR {
            (e + 1, w)
        } else if d.severity == lsp::DiagnosticSeverity::WARNING {
            (e, w + 1)
        } else {
            (e, w)
        }
    })
}

fn file_tab_label(editor: &EditorState, hint: Option<&String>, p: Palette) -> Element<'static, Message> {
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

    // Errors/warnings tint the name (danger beats warning) and add a count.
    let (errors, warnings) = diagnostic_counts(editor);
    let problem = if errors > 0 {
        Some((color(p.status_danger), errors))
    } else if warnings > 0 {
        Some((color(p.status_warning), warnings))
    } else {
        None
    };

    let mut name_text = text(name).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(15.0));
    if let Some((tint, _)) = problem {
        name_text = name_text.color(tint);
    }
    let mut contents = row![widgets::lang_badge(code, fg, bg), name_text].spacing(8.0).align_y(Alignment::Center);
    if let Some(hint) = hint {
        contents = contents.push(
            text(hint.clone())
                .font(fonts::sans(Weight::Normal))
                .size(crate::text_scale::px(13.0))
                .color(color(p.text_faint)),
        );
    }
    if let Some((tint, count)) = problem {
        contents = contents.push(
            text(count.to_string())
                .font(fonts::mono(Weight::Semibold))
                .size(crate::text_scale::px(12.0))
                .color(tint),
        );
    }
    contents.into()
}

fn diff_tab_label(path: &Path) -> Element<'static, Message> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    row![text(format!("{name} \u{2194} HEAD"))
        .font(fonts::sans(Weight::Medium))
        .size(crate::text_scale::px(15.0))]
    .into()
}

fn history_tab_label(path: &Path) -> Element<'static, Message> {
    text(super::history_view::tab_title(path)).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(15.0)).into()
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

/// A fade from the bar's background to transparent, laid over one end of
/// the tab strip while tabs are scrolled out of view past that end.
fn edge_fade(left: bool, visible: bool, p: Palette, bar_h: f32) -> Element<'static, Message> {
    let base = color(p.bg_base);
    let clear = Color { a: 0.0, ..base };
    let (from, to) = if left { (base, clear) } else { (clear, base) };
    container(Space::new())
        .width(Length::Fixed(EDGE_FADE_W))
        .height(Length::Fixed(bar_h))
        .style(move |_theme| container::Style {
            background: visible.then(|| {
                Gradient::Linear(Linear::new(Degrees(90.0)).add_stop(0.0, from).add_stop(1.0, to)).into()
            }),
            ..container::Style::default()
        })
        .into()
}

pub fn view(state: &State, p: Palette) -> Element<'static, Message> {
    let bar_h = state.density.tab_bar_h();
    let density = state.density;
    let hovered = |key: &TabKey| state.tab_under_cursor.as_ref() == Some(key);
    let dragging = |key: &TabKey| state.tab_drag.as_ref().is_some_and(|d| d.moved && &d.key == key);
    let is_focused = |key: &TabKey| state::focused_tab(state) == Some(key);

    let search_active = state.active_tab.as_ref() == Some(&TabKey::Search);
    // The Markdown Notes window has no project search or chat: its strip is
    // Markdown file tabs only.
    let notes = state.app_mode == state::AppMode::Markdown;
    let mut tab_elements: Vec<Element<'static, Message>> =
        if notes { Vec::new() } else { vec![search_icon_tab(search_active, p, density)] };
    // Chat, when opened in tab view, is pinned immediately after the search
    // icon rather than appended after every file tab — keeping it visible
    // near the fixed search entry point instead of drifting off past
    // however many file tabs happen to be scrolled open. Never pinnable
    // (see `State::pinned_tabs`) and never dragged.
    if state.chat_tab_open && !notes {
        let key = TabKey::Chat;
        let spec = TabSpec {
            select: Message::ChatOpenTab,
            close: Message::ChatCloseTab,
            pinned: None,
            highlight: highlight_for(state, &key),
            hovered: hovered(&key),
            dirty: false,
            dragging: false,
            content: chat_tab_label(p),
            key: key.clone(),
        };
        tab_elements.push(tab_shell(spec, is_focused(&key), p, density));
    }

    let file_paths: Vec<PathBuf> = state
        .open_tabs
        .iter()
        .filter_map(|t| match t {
            OpenTab::File(editor) if editor.document.path().is_some() => Some(editor.path.clone()),
            _ => None,
        })
        .collect();
    let hints = disambiguators(&file_paths);

    tab_elements.extend(state.open_tabs.iter().flat_map(|tab| {
        let key = tab.key();
        let (label, dirty) = match tab {
            OpenTab::File(editor) => (file_tab_label(editor, hints.get(&editor.path), p), editor.document.is_dirty()),
            OpenTab::Diff(path) => (diff_tab_label(path), false),
            OpenTab::History(panel) => (history_tab_label(&panel.path), false),
        };
        let pinned = state::is_tab_pinned(state, &key).then(|| Message::ToggleTabPinned(key.clone()));
        let spec = TabSpec {
            select: Message::TabPressed(key.clone()),
            close: Message::CloseTab(key.clone()),
            pinned,
            highlight: highlight_for(state, &key),
            hovered: hovered(&key),
            dirty,
            dragging: dragging(&key),
            content: label,
            key: key.clone(),
        };
        let shell = tab_shell(spec, is_focused(&key), p, density);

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
        items.push(shell);
        items
    }));
    for ghost in &state.tab_closing_ghosts {
        tab_elements.push(closing_ghost_view(ghost, bar_h, p));
    }

    let tabs = scrollable(row(tab_elements).height(Length::Fixed(bar_h)))
        .id(scroll_id())
        .direction(scrollable::Direction::Horizontal(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .on_scroll(|viewport| {
            Message::TabBarScrolled(TabBarViewport {
                offset: viewport.absolute_offset().x,
                width: viewport.bounds().width,
                content_width: viewport.content_bounds().width,
            })
        })
        .width(Length::Fill)
        .height(Length::Fixed(bar_h));

    let vp = state.tab_bar_viewport;
    let fades = row![
        edge_fade(true, vp.hidden_left(), p, bar_h),
        Space::new().width(Length::Fill),
        edge_fade(false, vp.hidden_right(), p, bar_h),
    ]
    .height(Length::Fixed(bar_h));

    // A plain vertical wheel scrolls the strip sideways: `scrollable` only
    // does that with Shift held, and leaves an unshifted vertical wheel
    // uncaptured (there's nothing vertical to scroll), so it reaches here.
    let strip = mouse_area(stack![tabs, fades].width(Length::Fill).height(Length::Fixed(bar_h))).on_scroll(|delta| {
        let dx = match delta {
            mouse::ScrollDelta::Lines { x, y } if y.abs() > x.abs() => -y * WHEEL_LINE_PX,
            mouse::ScrollDelta::Pixels { x, y } if y.abs() > x.abs() => -y,
            _ => 0.0,
        };
        Message::TabBarWheel(dx)
    });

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

    let bar = row![strip, overflow].align_y(Alignment::Center);

    // Tabs and buttons capture their own presses, so a double-click that
    // reaches this landed on empty bar space.
    mouse_area(
        container(bar)
            .width(Length::Fill)
            .height(Length::Fixed(bar_h))
            .align_y(Vertical::Center)
            .style(move |_theme| container::Style {
                background: Some(color(p.bg_base).into()),
                ..container::Style::default()
            }),
    )
    .on_double_click(Message::NewUntitledTab)
    .on_release(Message::TabDragEnded)
    .into()
}

/// Measures the tab strip (for the edge fades) and, with `reveal`, works out
/// how far to scroll so the primary pane's tab is fully visible, clear of
/// the fades. Runs as a widget operation, against the layout `view` just
/// produced; the answer comes back as `Message::TabBarMeasured`.
pub fn measure(reveal: bool) -> iced::Task<Message> {
    iced::advanced::widget::operate(MeasureTabs { reveal, strip: None, active: None })
}

struct MeasureTabs {
    reveal: bool,
    /// The strip's `(bounds, content_bounds, translation)`.
    strip: Option<(Rectangle, Rectangle, Vector)>,
    /// The primary tab's bounds, in the strip's (unscrolled) content space.
    active: Option<Rectangle>,
}

impl Operation<Message> for MeasureTabs {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Message>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if id == Some(&scroll_id()) {
            self.strip = Some((bounds, content_bounds, translation));
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&active_tab_id()) {
            self.active = Some(bounds);
        }
    }

    fn finish(&self) -> Outcome<Message> {
        let Some((bounds, content, translation)) = self.strip else {
            return Outcome::None;
        };
        let viewport = TabBarViewport { offset: translation.x, width: bounds.width, content_width: content.width };
        let max_offset = (content.width - bounds.width).max(0.0);
        let reveal = self.active.filter(|_| self.reveal).and_then(|tab| {
            let left = tab.x - content.x;
            let right = left + tab.width;
            if left < viewport.offset + EDGE_FADE_W {
                Some((left - EDGE_FADE_W).clamp(0.0, max_offset))
            } else if right > viewport.offset + viewport.width - EDGE_FADE_W {
                Some((right - viewport.width + EDGE_FADE_W).clamp(0.0, max_offset))
            } else {
                None
            }
        });
        // Already as far as it can go that way (a tab at either end of the
        // strip): nothing to scroll.
        let reveal = reveal.filter(|offset| (offset - viewport.offset).abs() > 0.5);
        Outcome::Some(Message::TabBarMeasured(viewport, reveal))
    }
}

fn overflow_row(label: &'static str, shortcut: String, message: Message, p: Palette) -> Element<'static, Message> {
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
            overflow_row("Close all other tabs", state.keymap.label(crate::keymap::ShortcutAction::CloseOtherTabs), Message::CloseOtherTabs, p),
            overflow_row("Close saved tabs", "Ctrl+Space b d".to_string(), Message::CloseSavedTabs, p),
        ];
    // Only a `File` tab is pinnable (see `State::pinned_tabs`) — omitted
    // entirely rather than shown disabled when the active tab is
    // `Diff`/`Search`/`Chat`/nothing.
    if let Some(key @ TabKey::File(_)) = state.active_tab.clone() {
        let label = if state::is_tab_pinned(state, &key) { "Unpin tab" } else { "Pin tab" };
        rows.push(overflow_row(label, String::new(), Message::ToggleTabPinned(key), p));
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
        TabKey::History(path) => history_tab_label(path),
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
            state::find_editor(state, path).map(|e| file_tab_label(e, None, p)).unwrap_or_else(|| text("").into())
        }
        TabKey::Diff(path) => diff_tab_label(path),
        TabKey::History(path) => history_tab_label(path),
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
                background: if selected || hovered {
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

#[cfg(test)]
mod tests {
    use super::disambiguators;
    use std::path::PathBuf;

    #[test]
    fn unique_names_get_no_hint() {
        let paths = vec![PathBuf::from("/p/src/a.rs"), PathBuf::from("/p/src/b.rs")];
        assert!(disambiguators(&paths).is_empty());
    }

    #[test]
    fn shared_names_get_the_shortest_distinguishing_parent_folders() {
        let paths = vec![
            PathBuf::from("/p/src/state/mod.rs"),
            PathBuf::from("/p/src/ui/mod.rs"),
            PathBuf::from("/p/a/x/index.ts"),
            PathBuf::from("/p/b/x/index.ts"),
            PathBuf::from("/p/main.rs"),
        ];
        let hints = disambiguators(&paths);
        assert_eq!(hints.get(&paths[0]).map(String::as_str), Some("state"));
        assert_eq!(hints.get(&paths[1]).map(String::as_str), Some("ui"));
        assert_eq!(hints.get(&paths[2]).map(String::as_str), Some("a/x"));
        assert_eq!(hints.get(&paths[3]).map(String::as_str), Some("b/x"));
        assert!(!hints.contains_key(&paths[4]));
    }
}
