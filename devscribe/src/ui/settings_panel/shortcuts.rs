//! The Shortcuts page: the keys as keycaps, and changing them.
use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{button, canvas, container, row, text};
use iced::{Alignment, Border, Color, Element, Length, Padding};

use super::pages::{Item, Section};
use crate::color::color;
use crate::fonts;
use crate::keymap::Shortcut;
use crate::state::{Message, ShortcutMsg, State};
use crate::ui::modifier_icon::{ModifierGlyph, ModifierIcon};
use crate::widgets;

/// One physical key or modifier in a shortcut combo, platform-agnostic —
/// `key_chip` below turns each into the right label (or, on macOS, icon)
/// for whichever OS this binary is actually running on, rather than the old
/// approach of hardcoding one Mac-only Unicode string per shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// The app's primary modifier — `Cmd` on macOS, `Ctrl` on Windows/Linux.
    /// Matches `iced::keyboard::Modifiers::command()`'s own per-OS split,
    /// which is what every `Primary`-tagged binding in this table is
    /// actually wired against (`state::global_keys`, `editor_canvas::handle_key`).
    Primary,
    Shift,
    /// `Option` on macOS, `Alt` on Windows/Linux.
    Alt,
    /// The literal physical Control key — stays "Ctrl" on every platform,
    /// including macOS. Only `Ctrl+Tab` (cycle tabs) uses this; see
    /// `state::global_keys`'s own doc comment on why that one binding is
    /// never translated to Cmd the way `Primary` is everywhere else.
    Control,
    /// Anything that isn't a modifier: a letter, a symbol, or a named key.
    Lit(&'static str),
}

/// `true` on macOS, where `Primary`/`Shift`/`Alt`/`Control` render as the
/// small drawn glyphs (⌘⇧⌥⌃) — the bundled font has no glyphs for those
/// codepoints, so drawing them (`modifier_icon.rs`) is the only option that
/// doesn't produce tofu boxes. Windows/Linux instead spell every modifier
/// out as plain "Ctrl"/"Shift"/"Alt" text, which needs no icon at all: it's
/// both more legible (nobody's keyboard has a ⌘ key to recognize the symbol
/// from) and sidesteps the missing-glyph problem entirely.
const USE_MODIFIER_GLYPHS: bool = cfg!(target_os = "macos");

/// One key rendered as a small pill/"keycap" badge — an icon for a macOS
/// modifier, plain text for everything else (a letter, a named key, or a
/// Windows/Linux modifier).
fn key_chip(key: Key, p: Palette) -> Element<'static, Message> {
    let content: Element<'static, Message> = if USE_MODIFIER_GLYPHS {
        let glyph = match key {
            Key::Primary => Some(ModifierGlyph::Command),
            Key::Shift => Some(ModifierGlyph::Shift),
            Key::Alt => Some(ModifierGlyph::Option),
            Key::Control => Some(ModifierGlyph::Control),
            Key::Lit(_) => None,
        };
        if let Some(glyph) = glyph {
            canvas(ModifierIcon { glyph, color: color(p.text_strong) })
                .width(Length::Fixed(13.0))
                .height(Length::Fixed(13.0))
                .into()
        } else {
            keycap_label(key, p)
        }
    } else {
        keycap_label(key, p)
    };

    keycap_frame(content, p)
}

/// A keycap for a key from a user's shortcut.
fn keycap(label: String, p: Palette) -> Element<'static, Message> {
    let glyph = match label.as_str() {
        _ if !USE_MODIFIER_GLYPHS => None,
        "Cmd" => Some(ModifierGlyph::Command),
        "Alt" => Some(ModifierGlyph::Option),
        "Shift" => Some(ModifierGlyph::Shift),
        _ => None,
    };
    let content: Element<'static, Message> = match glyph {
        Some(glyph) => canvas(ModifierIcon { glyph, color: color(p.text_strong) })
            .width(Length::Fixed(13.0))
            .height(Length::Fixed(13.0))
            .into(),
        None => text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_strong)).into(),
    };
    keycap_frame(content, p)
}

fn keycap_frame(content: Element<'static, Message>, p: Palette) -> Element<'static, Message> {
    container(content)
        .padding(Padding { top: 4.0, right: 7.0, bottom: 4.0, left: 7.0 })
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_theme| container::Style {
            background: Some(color(p.surface_raised).into()),
            border: Border { color: color(p.border_hairline), width: 1.0, radius: 5.0.into() },
            ..container::Style::default()
        })
        .into()
}

/// `key_chip`'s text fallback — every `Lit`, plus every modifier on
/// Windows/Linux (`USE_MODIFIER_GLYPHS` is `false` there).
fn keycap_label(key: Key, p: Palette) -> Element<'static, Message> {
    let label = match key {
        Key::Primary | Key::Control => "Ctrl",
        Key::Shift => "Shift",
        Key::Alt => "Alt",
        Key::Lit(s) => s,
    };
    text(label)
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(12.0))
        .color(color(p.text_strong))
        .into()
}

/// A row of `key_chip`s for one shortcut, generously spaced (`spacing(6.0)`)
/// rather than the old glued-together Unicode string — each key now reads as
/// its own distinct cap instead of a blurred run of symbols.
fn key_row(keys: &'static [Key], p: Palette) -> Element<'static, Message> {
    row(keys.iter().map(|&key| key_chip(key, p))).spacing(6.0).align_y(Alignment::Center).into()
}

fn shortcut_row(label: &'static str, keys: &'static [Key], p: Palette) -> Element<'static, Message> {
    row![
        text(label)
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_body))
            .width(Length::Fill),
        key_row(keys, p),
    ]
    .align_y(Alignment::Center)
    .padding([7.0, 0.0])
    .into()
}

/// `shortcut_row`'s variant for a binding with two independent ways to
/// trigger it ("Go to definition" — a click gesture, or a plain function
/// key) — a `key_row` per alternative, joined by a plain "/" the way the two
/// used to be joined inside one glued string.
fn shortcut_row_alt(label: &'static str, alternatives: &'static [&'static [Key]], p: Palette) -> Element<'static, Message> {
    let mut keys_row = row![].spacing(8.0).align_y(Alignment::Center);
    for (i, combo) in alternatives.iter().enumerate() {
        if i > 0 {
            keys_row = keys_row.push(
                text("/").font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(13.0)).color(color(p.text_muted)),
            );
        }
        keys_row = keys_row.push(key_row(combo, p));
    }
    row![
        text(label)
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_body))
            .width(Length::Fill),
        keys_row,
    ]
    .align_y(Alignment::Center)
    .padding([7.0, 0.0])
    .into()
}

/// One shortcut the user can change: its keys are a button that waits for
/// new ones.
fn shortcut_edit_row(state: &State, shortcut: &'static Shortcut, p: Palette) -> Element<'static, Message> {
    let action = shortcut.action;
    let recording = state.shortcut_editor.recording == Some(action);
    let chord = state.keymap.chord(action);
    let quiet = |label: &'static str| -> Element<'static, Message> {
        // As tall as a keycap, so a row keeps its height.
        container(text(label).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(12.0)).color(color(p.text_muted)))
            .padding([4.0, 0.0])
            .into()
    };
    let keys: Element<'static, Message> = match &chord {
        _ if recording => quiet("Press the new keys\u{2026} (Esc cancels)"),
        Some(chord) => row(chord.parts().into_iter().map(|key| keycap(key, p))).spacing(6.0).align_y(Alignment::Center).into(),
        None => quiet("None"),
    };
    let keys = button(keys).padding([2.0, 4.0]).on_press(Message::Shortcut(ShortcutMsg::Record(action))).style(move |_theme, status| {
        let lit = recording || status == button::Status::Hovered;
        button::Style {
            background: lit.then(|| color(p.surface_hover).into()),
            border: Border {
                color: if recording { color(p.border_focus) } else { Color::TRANSPARENT },
                width: 1.0,
                radius: 5.0.into(),
            },
            ..button::Style::default()
        }
    });

    let mut line = row![
        text(shortcut.label)
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_body))
            .width(Length::Fill)
    ]
    .spacing(6.0)
    .align_y(Alignment::Center);
    if state.keymap.is_custom(action) {
        line = line.push(widgets::text_button("Reset", Message::Shortcut(ShortcutMsg::Reset(action)), p));
    }
    if chord.is_some() && !recording {
        line = line.push(widgets::text_button("Remove", Message::Shortcut(ShortcutMsg::Remove(action)), p));
    }
    line.push(keys).padding([3.0, 0.0]).into()
}

fn chord_row(label: &'static str, chord: String, p: Palette) -> Element<'static, Message> {
    let keys = row(chord.split('+').map(|k| keycap(k.to_string(), p))).spacing(6.0).align_y(Alignment::Center);
    row![
        text(label).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(15.0)).color(color(p.text_body)).width(Length::Fill),
        keys,
    ]
    .align_y(Alignment::Center)
    .padding([7.0, 0.0])
    .into()
}

/// What the last change did, or how to make one.
pub(super) fn status_line(state: &State, p: Palette) -> Element<'static, Message> {
    let note = match &state.shortcut_editor.note {
        Some(note) => text(note.clone()).color(color(p.status_warning)),
        None => text("Click a shortcut to change it.").color(color(p.text_muted)),
    };
    let mut top = row![note.font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(14.0)).width(Length::Fill)]
        .spacing(12.0)
        .align_y(Alignment::Center);
    if state.keymap.has_custom() {
        top = top.push(widgets::small_button("Reset all", Some(Message::Shortcut(ShortcutMsg::ResetAll)), p));
    }
    top.into()
}

/// Every shortcut: first the ones in `crate::keymap::SHORTCUTS`, which can
/// be changed here, then the ones with a fixed meaning. Both the keys and
/// this page read that table, so they can't disagree.
pub(super) fn sections(state: &State) -> Vec<Section<'_>> {
    use Key::{Alt, Control, Lit, Primary, Shift};
    let fixed = |label: &'static str, keys: &'static [Key]| Item::new(label, "", move |p| shortcut_row(label, keys, p));
    let either = |label: &'static str, keys: &'static [&'static [Key]]| Item::new(label, "", move |p| shortcut_row_alt(label, keys, p));
    let mut sections = vec![Section::new("", vec![Item::note(|p| status_line(state, p))])];
    for (title, shortcuts) in crate::keymap::SHORTCUTS {
        let rows = shortcuts.iter().map(|s| Item::new(s.label, "", move |p| shortcut_edit_row(state, s, p)));
        sections.push(Section::list(title, rows.collect()));
    }
    sections.extend([
        Section::list(
            "ALWAYS THE SAME",
            vec![
                fixed("Cycle tabs", &[Control, Lit("Tab")]),
                either("Next / previous tab", &[&[Control, Lit("PgDn")], &[Control, Lit("PgUp")]]),
                fixed("Escape / close", &[Lit("Esc")]),
                fixed("Undo", &[Primary, Lit("Z")]),
                either("Redo", &[&[Primary, Shift, Lit("Z")], &[Primary, Lit("Y")]]),
                fixed("Go to definition", &[Primary, Lit("Click")]),
                fixed("Indent / block indent", &[Lit("Tab")]),
                fixed("Dedent / block dedent", &[Shift, Lit("Tab")]),
                either("Move / select by word", &[&[Primary, Lit("\u{2190}\u{2192}")], &[Primary, Shift, Lit("\u{2190}\u{2192}")]]),
                fixed("Column/block selection", &[Alt, Lit("Drag")]),
                fixed("Commit (in the message box)", &[Primary, Lit("Enter")]),
                fixed("Send chat message", &[Lit("Enter")]),
                fixed("New line in chat", &[Shift, Lit("Enter")]),
            ],
        ),
        Section::list(
            "FILE TREE (AFTER CLICKING IN IT)",
            vec![
                fixed("Move up / down", &[Lit("\u{2191}\u{2193}")]),
                fixed("Collapse / expand folder", &[Lit("\u{2190}\u{2192}")]),
                fixed("Open file / toggle folder", &[Lit("Enter")]),
                fixed("Rename", &[Lit("F2")]),
                fixed("Delete (Enter confirms)", &[Lit("Del")]),
                fixed("Cut / copy / paste", &[Primary, Lit("X C V")]),
                fixed("Filter (just start typing)", &[Lit("a\u{2013}z")]),
                fixed("Clear filter / cancel", &[Lit("Esc")]),
                fixed("Move file or folder", &[Lit("Drag")]),
            ],
        ),
        Section::list(
            "LEADER  (CTRL+SPACE, THEN KEYS)",
            crate::keymap::BINDINGS.iter().map(|b| Item::new(b.desc, "", move |p| leader_row(b, p))).collect(),
        ),
    ]);
    sections
}

/// A leader binding, straight from `crate::keymap::BINDINGS`: the same table
/// the keys dispatch on and which-key lists, so this page can't fall out of
/// date with either.
fn leader_row(b: &'static crate::keymap::LeaderBinding, p: Palette) -> Element<'static, Message> {
    let keys = b.keys.iter().map(|k| match *k {
        "<Tab>" => "Tab",
        "<S-Tab>" => "Shift+Tab",
        other => other,
    });
    let chips = [Key::Control, Key::Lit("Space")].into_iter().chain(keys.map(Key::Lit)).map(|key| key_chip(key, p));
    row![
        text(b.desc).font(fonts::sans(Weight::Medium)).size(crate::text_scale::px(15.0)).color(color(p.text_body)).width(Length::Fill),
        row(chips).spacing(6.0).align_y(Alignment::Center),
    ]
    .align_y(Alignment::Center)
    .padding([7.0, 0.0])
    .into()
}

/// The Shortcuts page in Notes: what each key does in this window (several
/// of the code editor's shortcuts mean something else here).
pub(super) fn notes_sections(state: &State) -> Vec<Section<'_>> {
    use crate::keymap::ShortcutAction as A;
    let key = |action: A| state.keymap.label(action);
    let chord = |label: &'static str, keys: String| Item::new(label, "", move |p| chord_row(label, keys, p));
    vec![
        Section::list(
            "NOTES",
            vec![
                chord("New note", key(A::NewFile)),
                chord("Open Markdown files", key(A::Open)),
                chord("Save", key(A::Save)),
                chord("Save as", key(A::SaveAs)),
                chord("Today's daily note", key(A::WorkingTreeDiff)),
                chord("Rename note", "F2".into()),
                chord("Notes folder sidebar", key(A::RevealInTree)),
                chord("Search all notes", key(A::FindInProject)),
                chord("Command palette", key(A::CommandPalette)),
            ],
        ),
        Section::list(
            "VIEW",
            vec![
                chord("Cycle Preview / Edit / Split", key(A::QuickOpen)),
                chord("Toggle Split", key(A::SplitEditor)),
                chord("Focus mode", "F11".into()),
                chord("Find in note", key(A::FindInFile)),
                chord("Close tab", key(A::CloseTab)),
            ],
        ),
        Section::list(
            "WRITING",
            vec![
                chord("Bold", "Ctrl+B".into()),
                chord("Italic", "Ctrl+I".into()),
                chord("Link", "Ctrl+Shift+K".into()),
                chord("Strikethrough", "Ctrl+Shift+X".into()),
                chord("Link to a note (autocomplete)", "[[".into()),
                chord("Paste image into assets/", "Ctrl+V".into()),
            ],
        ),
    ]
}
