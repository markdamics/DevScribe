use std::path::PathBuf;

use iced::advanced::layout::{Limits, Node};
use iced::advanced::widget::Tree;
use iced::{Pixels, Size};

use super::*;
use crate::state::{ClosePrompt, DiskConflict, TabKey};

const WINDOW: Size = Size::new(900.0, 600.0);

/// The dialog's panel, laid out with the software renderer.
fn panel(state: &State) -> Node {
    let mut element = view(state, state::active_palette(state)).expect("a dialog is open");
    let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(iced::Font::DEFAULT, Pixels(16.0)));
    let mut tree = Tree::new(element.as_widget());
    let root = element.as_widget_mut().layout(&mut tree, &renderer, &Limits::new(Size::ZERO, WINDOW));
    root.children()[1].children()[0].clone()
}

fn assert_fits(state: &State) {
    let bounds = panel(state).bounds();
    assert!(bounds.x >= 0.0 && bounds.y >= 0.0, "{bounds:?}");
    assert!(bounds.x + bounds.width <= WINDOW.width && bounds.y + bounds.height <= WINDOW.height, "{bounds:?}");
    assert!(bounds.width > 300.0 && bounds.height > 100.0, "{bounds:?}");
}

#[test]
fn no_dialog_without_a_question() {
    assert!(view(&State::default(), state::active_palette(&State::default())).is_none());
}

#[test]
fn dialogs_fit_the_window_with_many_files_and_long_diffs() {
    let unsaved: Vec<PathBuf> = (0..40).map(|i| format!("/p/some/file-{i}.rs").into()).collect();
    let action = CloseAction::Tabs(unsaved.iter().cloned().map(TabKey::File).collect());
    let mut state = State::default();
    state.close_prompt = Some(ClosePrompt { action, unsaved });
    assert_fits(&state);

    let rows = (0..400).map(|i| CompareRow::Line(DiffLineKind::Insert, format!("line {i} {}", "x".repeat(200)))).collect();
    state.disk_conflict = Some(DiskConflict { path: "/p/a.rs".into(), comparison: Some(rows) });
    assert_fits(&state);
}
