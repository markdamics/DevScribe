use super::*;

/// A tiny Hunspell dictionary: enough words (with an `-s` suffix rule) to
/// check sentences against, without depending on what's installed.
fn dict() -> SpellDict {
    let aff = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzESIANRTOLCDUGMPHBYFVKWZ'\n\nSFX S Y 1\nSFX S 0 s .\n";
    let dic = "10\nand\nthe\nquick\nbrown\nfox/S\njump/S\nover\nlazy\ndog/S\ndon't\n";
    SpellDict::from_strings("test", aff, dic).unwrap()
}

fn words(source: &str) -> Vec<&str> {
    let dict = dict();
    let personal = std::collections::BTreeSet::from(["devscribe".to_string()]);
    misspellings(source, |w| word_is_correct(&dict, &personal, w)).into_iter().map(|r| &source[r]).collect()
}

#[test]
fn finds_misspelled_prose_words() {
    assert_eq!(words("The quick brwn fox jumps over the lazzy dogs.\n"), ["brwn", "lazzy"]);
}

#[test]
fn skips_code_links_tags_and_technical_tokens() {
    let src = "# The fox\n\n`qwrty` and\n\n```\nzzkx\n```\n\n[the dog](https://exmple.com/qqq) [[Wrongnote]] #tagg \
               fox_bar file.rs http://x.y/zz NASA iPhone 3rd DevScribe don't don\u{2019}t\n";
    assert_eq!(words(src), Vec::<&str>::new());
}

#[test]
fn front_matter_and_html_are_not_prose() {
    assert_eq!(words("---\ntitle: qqqq\n---\n<div class=\"zzz\">\n\nthe fox\n"), Vec::<&str>::new());
}

#[test]
fn capitalized_sentence_starts_pass() {
    assert_eq!(words("Quick fox. Brown dog. Xyzzy.\n"), ["Xyzzy"]);
}

#[test]
fn suggestions_come_from_the_dictionary() {
    assert!(dict().suggest("brwn").contains(&"brown".to_string()));
}

#[test]
fn system_dictionary_is_found_when_installed() {
    // Not every machine has one; when there is one, it must load.
    if find_dictionary(&system_language()).is_some() {
        let dict = load_spell_dict().expect("an installed dictionary loads");
        assert!(dict.check("hello"));
    }
}

/// The Notes window end to end: once the dictionary is in and typing has
/// settled, the active note's misspellings become diagnostics, and a
/// suggestion from the right-click menu fixes the word.
#[test]
fn notes_underline_and_fix_misspellings() {
    let dir = std::env::temp_dir().join(format!("devscribe-spell-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let note = dir.join("n.md");
    std::fs::write(&note, "the quick brwn fox\n").unwrap();
    let note = note.canonicalize().unwrap();
    let mut state = State::default();
    enter_markdown_mode(&mut state, vec![note.clone()]);
    state.notes_spellcheck = true;
    let _ = update(&mut state, Message::SpellDictLoaded(Ok(dict())));
    let editor = find_editor(&state, &note).unwrap();
    assert_eq!(editor.spelling.len(), 1);
    let diag = &editor.spelling[0];
    assert_eq!((diag.start.line, diag.start.col, diag.end.col), (0, 10, 14));
    assert_eq!(diag.severity, lsp::DiagnosticSeverity::ERROR);

    let _ = update(&mut state, Message::OpenEditorContext { line: 0, col: 11, x: 0.0, y: 0.0 });
    let menu = state.spell_menu.clone().expect("a spelling menu for the word");
    assert_eq!(menu.word, "brwn");
    assert!(menu.suggestions.contains(&"brown".to_string()));
    let _ = update(&mut state, Message::SpellReplace("brown".into()));
    assert_eq!(find_editor(&state, &note).unwrap().document.text().to_string(), "the quick brown fox\n");

    // The fix is checked again once typing settles.
    let _ = update(&mut state, Message::EditSettleTick);
    state.edit_settled_at = None;
    let _ = update(&mut state, Message::Noop);
    assert!(find_editor(&state, &note).unwrap().spelling.is_empty());

    // Turning it off clears the underlines.
    let _ = update(&mut state, Message::ToggleSpellcheck);
    assert!(find_editor(&state, &note).unwrap().spelling.is_empty());
    crate::session::forget(&state.root);
    let _ = std::fs::remove_dir_all(&dir);
}
