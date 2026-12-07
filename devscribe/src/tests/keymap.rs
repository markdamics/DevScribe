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
