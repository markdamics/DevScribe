use super::*;
use crate::keymap::ShortcutAction;
use crate::state::{AppMode, ShortcutMsg, recording_shortcut, update};

fn titles(state: &State, query: &str) -> Vec<&'static str> {
    search(state, query).into_iter().flat_map(|(_, section)| section.items).filter_map(|item| item.title).collect()
}

fn notes() -> State {
    let mut state = State::default();
    state.app_mode = AppMode::Markdown;
    state
}

#[test]
fn every_page_builds_and_no_setting_is_on_two() {
    for mut state in [State::default(), notes()] {
        state.settings_open = true;
        state.follow_wallpaper = true;
        state.copilot_inline_enabled = true;
        let mut seen = std::collections::BTreeSet::new();
        for &category in SettingsCategory::for_mode(state.app_mode) {
            state.settings_category = category;
            assert!(view(&state).is_some());
            if category == SettingsCategory::Shortcuts {
                continue; // Repeats keys and names on purpose.
            }
            for title in pages::sections(&state, category).into_iter().flat_map(|s| s.items).filter_map(|i| i.title) {
                assert!(seen.insert(title), "{title} is there twice");
            }
        }
    }
}

#[test]
fn search_looks_at_names_descriptions_and_places() {
    let state = State::default();
    assert_eq!(titles(&state, "CARET"), ["Smooth caret"]);
    assert_eq!(titles(&state, "tree git status"), ["Git status in tree"]);
    assert!(titles(&state, "type hints").contains(&"Rust"));
    assert!(titles(&state, "command palette").contains(&"Command palette"));
    assert!(titles(&state, "caret nonsense").is_empty());
}

#[test]
fn notes_only_finds_its_own_settings() {
    assert_eq!(titles(&notes(), "wrap"), ["Word wrap"]);
    assert_eq!(titles(&notes(), "spell"), ["Spell check"]);
    assert!(titles(&notes(), "rust-analyzer").is_empty());
    assert!(titles(&State::default(), "spell check").is_empty());
}

#[test]
fn escape_clears_the_search_before_closing() {
    let mut state = State::default();
    state.welcome_open = false;
    let _ = update(&mut state, Message::ToggleSettings);
    let _ = update(&mut state, Message::SettingsQueryChanged("caret".into()));
    assert!(view(&state).is_some());
    let _ = update(&mut state, Message::EscapePressed);
    assert!(state.settings_open && state.settings_query.is_empty());
    let _ = update(&mut state, Message::EscapePressed);
    assert!(!state.settings_open);
}

#[test]
fn a_page_or_reopening_ends_the_search() {
    let mut state = State::default();
    let _ = update(&mut state, Message::ToggleSettings);
    let _ = update(&mut state, Message::SettingsQueryChanged("caret".into()));
    let _ = update(&mut state, Message::SetSettingsCategory(SettingsCategory::Files));
    assert!(state.settings_query.is_empty());
    let _ = update(&mut state, Message::SettingsQueryChanged("caret".into()));
    let _ = update(&mut state, Message::CloseSettings);
    let _ = update(&mut state, Message::OpenShortcutsHelp);
    assert!(state.settings_query.is_empty() && state.settings_category == SettingsCategory::Shortcuts);
}

#[test]
fn a_shortcut_can_be_changed_from_the_results() {
    let mut state = State::default();
    let _ = update(&mut state, Message::ToggleSettings);
    let _ = update(&mut state, Message::SettingsQueryChanged("save".into()));
    let _ = update(&mut state, Message::Shortcut(ShortcutMsg::Record(ShortcutAction::Save)));
    assert_eq!(recording_shortcut(&state), Some(ShortcutAction::Save));
    let _ = update(&mut state, Message::SettingsQueryChanged("sav".into()));
    assert_eq!(recording_shortcut(&state), None);
}
