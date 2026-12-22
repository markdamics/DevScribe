use super::*;

fn seq(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|k| k.to_string()).collect()
}

#[test]
fn resolve_distinguishes_actions_prefixes_and_unknowns() {
    assert_eq!(resolve(&seq(&["t", "e"])), Resolve::Action(LeaderAction::NewTab));
    assert_eq!(resolve(&seq(&["t"])), Resolve::Prefix);
    assert_eq!(resolve(&seq(&["t", "x"])), Resolve::Unknown);
    assert_eq!(resolve(&seq(&["\\"])), Resolve::Action(LeaderAction::PickBuffers));
    assert_eq!(resolve(&seq(&["K"])), Resolve::Action(LeaderAction::Hover));
    assert_eq!(resolve(&seq(&["k"])), Resolve::Unknown, "keys are case-sensitive, like Neovim's");
}

/// Every binding must be reachable: no two share keys, and none is a
/// prefix of another (that one could never fire — `resolve` would run the
/// shorter binding first).
#[test]
fn bindings_are_unique_and_prefix_free() {
    for (i, a) in BINDINGS.iter().enumerate() {
        for b in &BINDINGS[i + 1..] {
            let shared = a.keys.len().min(b.keys.len());
            assert!(a.keys[..shared] != b.keys[..shared], "{:?} and {:?} collide", a.keys, b.keys);
        }
    }
}

/// Every multi-key binding's first key needs a group label, or which-key
/// would show `+more` for it.
#[test]
fn every_prefix_key_has_a_group_label() {
    for b in BINDINGS.iter().filter(|b| b.keys.len() > 1) {
        assert!(GROUPS.iter().any(|(k, _)| *k == b.keys[0]), "no group for {:?}", b.keys[0]);
    }
}

#[test]
fn continuations_list_groups_at_the_root_and_actions_inside_a_group() {
    let root = continuations(&[]);
    assert!(root.contains(&("t", "+tabs")));
    assert!(root.contains(&("K", "Hover docs")));
    assert_eq!(root.iter().filter(|(k, _)| *k == "g").count(), 1, "one row per next key");

    let pickers = continuations(&seq(&[";"]));
    assert_eq!(pickers, vec![("f", "Find files"), ("r", "Search text"), ("e", "Diagnostics"), (";", "Reopen last picker")]);
}

#[test]
fn display_keys_spells_named_keys() {
    assert_eq!(display_keys(&["<S-Tab>"]), "Shift+Tab");
    assert_eq!(display_keys(&[";", "f"]), "; f");
}

fn chord(text: &str) -> Chord {
    Chord::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
}

#[test]
fn chords_read_back_what_they_write() {
    for text in ["Ctrl+K", "Ctrl+Alt+Shift+F", "Alt+]", "Shift+F12", "Ctrl++", "Ctrl+\\", "Ctrl+PageUp"] {
        assert_eq!(chord(text).id(), text);
    }
    assert_eq!(chord("cmd+shift+f"), chord("Ctrl+Shift+F"));
    for bad in ["", "Ctrl+", "Hyper+K", "Ctrl+Nope"] {
        assert_eq!(Chord::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn the_default_table_is_sound() {
    let mut ids = std::collections::HashSet::new();
    let mut chords = std::collections::HashMap::new();
    for s in all_shortcuts() {
        assert!(ids.insert(s.id), "{} is used twice", s.id);
        if s.default.is_empty() {
            continue;
        }
        let default = chord(s.default);
        assert_eq!(default.problem(), None, "{}", s.id);
        assert_eq!(chords.insert((default.clone(), s.scope == Scope::Editor), s.id), None, "{} clashes", s.id);
        assert_eq!(Keymap::default().action(&default, s.scope), Some(s.action));
    }
}

#[test]
fn shift_counts_for_letters_but_not_for_symbols() {
    let keymap = Keymap::default();
    assert_eq!(keymap.action(&chord("Ctrl+Shift+F"), Scope::Anywhere), Some(ShortcutAction::FindInProject));
    assert_eq!(keymap.action(&chord("Ctrl+Shift+Q"), Scope::Anywhere), None);
    assert_eq!(keymap.action(&chord("Ctrl+Shift+K"), Scope::Anywhere), Some(ShortcutAction::InlineEdit));
    // A layout where `/` is typed with Shift.
    assert_eq!(keymap.action(&chord("Ctrl+Shift+/"), Scope::Editor), Some(ShortcutAction::ToggleComment));
    assert_eq!(keymap.action(&chord("Ctrl+Shift+["), Scope::Editor), Some(ShortcutAction::Fold));
}

#[test]
fn assigning_keys_in_use_moves_them() {
    let mut keymap = Keymap::default();
    assert_eq!(keymap.assign(ShortcutAction::Save, chord("Ctrl+D")), vec![ShortcutAction::NextOccurrence]);
    assert_eq!(keymap.action(&chord("Ctrl+D"), Scope::Anywhere), Some(ShortcutAction::Save));
    assert_eq!(keymap.action(&chord("Ctrl+D"), Scope::Editor), None);
    assert_eq!(keymap.action(&chord("Ctrl+S"), Scope::Anywhere), None);

    // Resetting takes the keys back.
    assert_eq!(keymap.reset(ShortcutAction::NextOccurrence), vec![ShortcutAction::Save]);
    assert_eq!(keymap.chord(ShortcutAction::Save), None);
    assert!(keymap.reset(ShortcutAction::Save).is_empty());
    assert!(!keymap.has_custom());
}

#[test]
fn resetting_one_half_of_a_shared_default_leaves_the_other() {
    let mut keymap = Keymap::default();
    keymap.assign(ShortcutAction::ToggleComment, chord("Ctrl+Alt+7"));
    assert!(keymap.reset(ShortcutAction::ToggleComment).is_empty());
    assert_eq!(keymap, Keymap::default());
    assert_eq!(keymap.chord(ShortcutAction::ShortcutsHelp), Some(chord("Ctrl+/")));
}

#[test]
fn keys_that_would_break_typing_are_refused() {
    for bad in ["A", "Shift+A", "Enter", "Shift+Home", "Ctrl+C", "Ctrl+Tab", "F2"] {
        assert!(chord(bad).problem().is_some(), "{bad}");
    }
    for good in ["F5", "Shift+F5", "Alt+A", "Ctrl+Alt+Up"] {
        assert_eq!(chord(good).problem(), None, "{good}");
    }
}

#[test]
fn settings_keep_changes_and_ignore_nonsense() {
    let mut keymap = Keymap::default();
    keymap.assign(ShortcutAction::RunTest, chord("F5"));
    keymap.unassign(ShortcutAction::ChatToggle);
    assert_eq!(Keymap::from_settings(&keymap.to_settings()), keymap);

    let edited = [("save", "Ctrl+C"), ("no-such-thing", "Ctrl+Q"), ("open", "banana")];
    let edited = edited.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    assert_eq!(Keymap::from_settings(&edited), Keymap::default());
}
