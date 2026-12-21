use super::*;
use crate::keymap::{all_shortcuts, Chord, Scope, ShortcutAction};
use iced::keyboard::{key, Key, Location, Modifiers};

fn press(key: Key, modifiers: Modifiers) -> keyboard::Event {
    keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
        location: Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    }
}

fn send(state: &mut State, message: ShortcutMsg) {
    let _ = update(state, Message::Shortcut(message));
}

#[test]
fn every_shortcut_outside_the_editor_does_something() {
    for s in all_shortcuts() {
        assert_eq!(shortcut_message(s.action).is_some(), s.scope == Scope::Anywhere, "{}", s.id);
    }
}

#[test]
fn recording_changes_what_a_key_does() {
    let mut state = State::default();
    let _ = update(&mut state, Message::OpenShortcutsHelp);
    let f5 = press(Key::Named(key::Named::F5), Modifiers::empty());
    assert!(matches!(global_keys((state.keymap.clone(), f5.clone())), Message::Noop));

    send(&mut state, ShortcutMsg::Record(ShortcutAction::Save));
    assert_eq!(recording_shortcut(&state), Some(ShortcutAction::Save));
    // A refused key says why and keeps waiting.
    send(&mut state, ShortcutMsg::Pressed(Chord::parse("A").unwrap()));
    assert!(state.shortcut_editor.note.is_some());
    assert_eq!(recording_shortcut(&state), Some(ShortcutAction::Save));

    send(&mut state, ShortcutMsg::Pressed(Chord::parse("F5").unwrap()));
    assert_eq!(recording_shortcut(&state), None);
    assert!(matches!(global_keys((state.keymap.clone(), f5)), Message::EditorSave));
    let ctrl_s = press(Key::Character("s".into()), Modifiers::COMMAND);
    assert!(matches!(global_keys((state.keymap.clone(), ctrl_s)), Message::Noop));
}

#[test]
fn recording_only_lasts_while_its_page_shows() {
    let mut state = State::default();
    let _ = update(&mut state, Message::OpenShortcutsHelp);
    send(&mut state, ShortcutMsg::Record(ShortcutAction::Save));
    let _ = update(&mut state, Message::CloseSettings);
    assert_eq!(recording_shortcut(&state), None);
}

#[test]
fn taking_keys_from_another_shortcut_says_so() {
    let mut state = State::default();
    let _ = update(&mut state, Message::OpenShortcutsHelp);
    send(&mut state, ShortcutMsg::Record(ShortcutAction::Save));
    send(&mut state, ShortcutMsg::Pressed(Chord::parse("Ctrl+K").unwrap()));
    assert!(state.shortcut_editor.note.as_deref().is_some_and(|n| n.contains("Command palette")));
    assert_eq!(palette_shortcut(&state, &PaletteAction::SaveFile).as_deref(), state.keymap.chord(ShortcutAction::Save).map(|c| c.label()).as_deref());
}

#[test]
fn the_fixed_keys_still_work() {
    let keymap = State::default().keymap;
    let run = |key, modifiers| global_keys((keymap.clone(), press(key, modifiers)));
    assert!(matches!(run(Key::Named(key::Named::Escape), Modifiers::empty()), Message::EscapePressed));
    assert!(matches!(run(Key::Named(key::Named::Tab), Modifiers::CTRL), Message::StepTabSwitcher(1)));
    assert!(matches!(run(Key::Character("c".into()), Modifiers::COMMAND), Message::TreeClipboard(TreeClipOp::Copy, None)));
    assert!(matches!(run(Key::Named(key::Named::F2), Modifiers::empty()), Message::NavKey(NavKey::Rename)));
}

#[test]
fn the_palette_offers_the_project_tools_only_in_the_code_editor() {
    let mut state = State::default();
    state.tasks.detected = vec![devscribe_core::tasks::Task::new("make all", Path::new("/"))];
    let labels = |state: &State| all_palette_entries(state).into_iter().map(|e| e.label).collect::<Vec<_>>();
    assert!(labels(&state).contains(&"Run: make all".to_string()));
    assert!(labels(&state).contains(&"Replace in Project".to_string()));
    state.app_mode = AppMode::Markdown;
    assert!(!labels(&state).iter().any(|l| l.starts_with("Run: ") || l == "Replace in Project"));
}
