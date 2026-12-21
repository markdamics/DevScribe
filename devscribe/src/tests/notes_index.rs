use super::*;

/// A scratch notes folder, removed on drop.
struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-notes-index-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn wikilinks_are_found_with_heading_and_alias_outside_code() {
    let src = "See [[Plan]] and [[Ideas/Big one#Goals|the goals]].\n\n`[[not a link]]`\n\n```\n[[nor this]]\n```\n![[embed.png]] [[]] [[ Spaced.md ]]\n";
    let links = find_wikilinks(src);
    let targets: Vec<&str> = links.iter().map(|l| l.target.as_str()).collect();
    assert_eq!(targets, ["Plan", "Ideas/Big one", "Spaced"]);
    assert_eq!(links[1].heading.as_deref(), Some("Goals"));
    assert_eq!(links[1].alias.as_deref(), Some("the goals"));
    assert_eq!(&src[links[0].range.clone()], "[[Plan]]");
    assert_eq!(&src[links[1].target_range.clone()], "Ideas/Big one");
    assert_eq!(&src[links[2].target_range.clone()], "Spaced.md");
    assert_eq!(wikilink_label(&links[1]), "the goals");
}

#[test]
fn tags_skip_headings_numbers_code_and_link_targets() {
    let src = "# Heading\n\n#todo and #project/alpha, not#this, #123, `#code`, [x](#anchor) #done-\n\n## Sub\n";
    let tags: Vec<String> = find_tags(src).into_iter().map(|(_, t)| t).collect();
    assert_eq!(tags, ["todo", "project/alpha", "done"]);
}

#[test]
fn front_matter_tags_in_every_yaml_shape() {
    assert_eq!(front_matter_tags("---\ntags: [a, \"b\"]\n---\nbody #c\n"), ["a", "b"]);
    assert_eq!(front_matter_tags("---\ntitle: x\ntags:\n  - one\n  - '#two'\n---\n"), ["one", "two"]);
    assert_eq!(note_tags("---\ntags: work\n---\n#Work #home\n"), ["work", "home"]);
    // A tag inside front matter text isn't read as an inline tag.
    assert!(find_tags("---\ntitle: #nope\n---\n").is_empty());
}

#[test]
fn preview_source_turns_wikilinks_and_tags_into_links() {
    let out = notes_preview_source("Go to [[My Note#Part|there]] or [[Other]]. #idea\n\n`[[x]] #y`\n");
    assert!(out.contains("[there](<devscribe-note:My Note#Part>)"), "{out}");
    assert!(out.contains("[Other](<devscribe-note:Other>)"), "{out}");
    assert!(out.contains("[\\#idea](<devscribe-tag:idea>)") || out.contains("[#idea](<devscribe-tag:idea>)"), "{out}");
    assert!(out.contains("`[[x]] #y`"), "code stays as written: {out}");
    // Nothing to rewrite: borrowed, unchanged.
    assert!(matches!(notes_preview_source("plain text\n"), std::borrow::Cow::Borrowed(_)));
}

#[test]
fn preview_links_parse_as_links_with_the_full_target() {
    let source = notes_preview_source("[[My Note#Part]] and #tag\n").into_owned();
    let content = iced::widget::markdown::Content::parse(&source);
    let iced::widget::markdown::Item::Paragraph(text) = &content.items()[0] else { panic!("a paragraph") };
    let style = iced::widget::markdown::Style::from_palette(iced::Theme::Dark.palette());
    let mut links: Vec<String> = text.spans(style).iter().filter_map(|s| s.link.clone()).collect();
    // One link may come out as several spans (`My Note > Part`).
    links.dedup();
    assert_eq!(links, ["devscribe-note:My Note#Part", "devscribe-tag:tag"]);
}

#[test]
fn notes_resolve_by_path_then_by_name() {
    let f = Folder::new("resolve");
    let a = f.write("a.md", "");
    let deep = f.write("sub/deeper/Plan.md", "");
    let shallow = f.write("sub/Plan.md", "");
    let other = f.write("x/Other.md", "");
    let notes = vec![a.clone(), deep.clone(), shallow.clone(), other.clone()];
    let root = Some(f.0.as_path());
    // By name anywhere: the shallowest wins.
    assert_eq!(resolve_note_target("plan", Some(&f.0), root, &notes), Some(shallow.clone()));
    // A path relative to the notes folder.
    assert_eq!(resolve_note_target("sub/deeper/Plan", Some(&f.0.join("x")), root, &notes), Some(deep.clone()));
    // A path suffix.
    assert_eq!(resolve_note_target("deeper/Plan", None, root, &notes), Some(deep));
    // Relative to the linking note's folder first.
    assert_eq!(resolve_note_target("Other", Some(&f.0.join("x")), root, &notes), Some(other));
    assert_eq!(resolve_note_target("Missing", Some(&f.0), root, &notes), None);
    assert_eq!(new_note_path_for("Missing", Some(&f.0.join("x")), root), Some(f.0.join("x/Missing.md")));
    assert_eq!(new_note_path_for("../escape", Some(&f.0), root), None);
}

#[test]
fn relative_paths_walk_up_and_down() {
    assert_eq!(relative_path(Path::new("/n/a"), Path::new("/n/b/c.md")), "../b/c.md");
    assert_eq!(relative_path(Path::new("/n"), Path::new("/n/c.md")), "c.md");
    assert_eq!(normalize_path(Path::new("/n/a/../b/./c.md")), PathBuf::from("/n/b/c.md"));
}

#[test]
fn rename_rewrites_wikilinks_and_relative_links() {
    let f = Folder::new("rename");
    let old = f.write("Old Name.md", "# Old\n");
    let linker = f.write("sub/linker.md", "");
    let notes = vec![old.clone(), linker.clone()];
    let new = f.0.join("Fresh.md");
    let src = "[[Old Name]] [[old name#Top|alias]] [[Elsewhere]] [link](../Old%20Name.md#top) [keep](other.md)\n";
    let edits = rename_link_edits(src, &linker, &old, &new, Some(&f.0), &notes);
    let out = apply_edits(src, &edits);
    assert_eq!(out, "[[Fresh]] [[Fresh#Top|alias]] [[Elsewhere]] [link](../Fresh.md#top) [keep](other.md)\n");
}

#[test]
fn renamed_note_keeps_its_own_relative_links_pointing_right() {
    let f = Folder::new("self-rename");
    let old = f.write("a.md", "");
    let target = f.write("b.md", "");
    let notes = vec![old.clone(), target.clone()];
    let new = f.0.join("c.md");
    // A self link in the renamed note itself follows the rename.
    let src = "[[a]] [b](b.md)\n";
    let out = apply_edits(src, &rename_link_edits(src, &new, &old, &new, Some(&f.0), &notes));
    assert_eq!(out, "[[c]] [b](b.md)\n");
}

#[test]
fn search_finds_every_word_on_a_line_and_prefers_open_buffers() {
    let f = Folder::new("search");
    let a = f.write("a.md", "# Groceries\n\nBuy MILK and eggs\nmilk again\n");
    let b = f.write("b.md", "nothing here\n");
    let files = vec![(a.clone(), None), (b.clone(), Some("unsaved milk and honey\n".to_string()))];
    let hits = search_notes(&files, "milk and");
    let lines: Vec<(PathBuf, usize)> = hits.iter().map(|h| (h.path.clone(), h.line)).collect();
    assert_eq!(lines, [(a.clone(), 2), (b.clone(), 0)]);
    assert_eq!(&hits[0].snippet.chars().collect::<Vec<_>>()[hits[0].matched.clone()].iter().collect::<String>(), "MILK");
    assert_eq!(hits[0].col, 4);
    assert!(search_notes(&files, "   ").is_empty());
}

#[test]
fn long_lines_are_cut_around_the_match() {
    let line = format!("{} needle {}", "a ".repeat(100), "b ".repeat(100));
    let f = Folder::new("snippet");
    let a = f.write("a.md", &line);
    let hit = &search_notes(&[(a, None)], "needle")[0];
    assert!(hit.snippet.starts_with('\u{2026}') && hit.snippet.ends_with('\u{2026}'), "{}", hit.snippet);
    let matched: String = hit.snippet.chars().skip(hit.matched.start).take(hit.matched.len()).collect();
    assert_eq!(matched, "needle");
}

#[test]
fn index_collects_tags_links_and_backlinks() {
    let f = Folder::new("index");
    let target = f.write("Target.md", "# Target\n#shared\n");
    let one = f.write("one.md", "Intro\nsee [[Target]] here #shared #one\n");
    let two = f.write("deep/two.md", "[t](../Target.md)\n");
    let none = f.write("three.md", "[[Nowhere]]\n");
    let paths = vec![target.clone(), one.clone(), two.clone(), none.clone()];
    let index = build_notes_index(&paths, &NotesIndex::default());
    assert_eq!(index.notes[&one].tags, ["shared", "one"]);
    assert_eq!(tag_counts(&index), [("one".to_string(), 1), ("shared".to_string(), 2)]);
    assert!(has_tag(&index.notes[&one].tags, "#Shared"));
    let backlinks = backlinks_to(&index, &target, Some(&f.0));
    let from: Vec<(PathBuf, usize)> = backlinks.iter().map(|b| (b.from.clone(), b.line)).collect();
    assert_eq!(from, [(two.clone(), 0), (one.clone(), 1)]);
    assert_eq!(backlinks[1].context, "see [[Target]] here #shared #one");

    // Unchanged files are reused as-is on a re-index.
    let again = build_notes_index(&paths, &index);
    assert_eq!(again, index);
}

#[test]
fn nested_tags_match_their_parent() {
    let tags = vec!["project/alpha".to_string()];
    assert!(has_tag(&tags, "project"));
    assert!(has_tag(&tags, "#project/alpha"));
    assert!(!has_tag(&tags, "proj"));
}

/// The Notes window end to end: a preview wikilink to a missing note
/// creates and opens it; F2-rename from the sidebar rewrites the link.
#[test]
fn wikilink_click_creates_the_note_and_rename_updates_links() {
    let f = Folder::new("flow");
    let home = f.write("Home.md", "Link: [[Projects]]\n");
    let mut state = State::default();
    enter_markdown_mode(&mut state, vec![home.clone()]);
    state.notes_folder = Some(f.0.clone());
    state.notes_entries = scan_notes_folder(&f.0);

    let _ = update(&mut state, Message::OpenMarkdownLink { pane: Pane::Primary, url: "devscribe-note:Projects".into() });
    let created = f.0.join("Projects.md");
    assert!(created.is_file(), "the missing note is created");
    assert_eq!(std::fs::read_to_string(&created).unwrap(), "# Projects\n\n");
    assert_eq!(active_file_path(&state), Some(created.clone()));

    state.notes_entries = scan_notes_folder(&f.0);
    let _ = update(&mut state, Message::NotesBeginRename(Some(created.clone())));
    let _ = update(&mut state, Message::NotesRenameChanged("Work".into()));
    let _ = update(&mut state, Message::NotesCommitRename);
    let renamed = f.0.join("Work.md");
    assert!(renamed.is_file() && !created.exists());
    assert_eq!(active_file_path(&state), Some(renamed));
    // Home.md is open (and was clean), so it was edited and saved.
    assert_eq!(std::fs::read_to_string(&home).unwrap(), "Link: [[Work]]\n");
    crate::session::forget(&state.root);
}

#[test]
fn typing_two_brackets_offers_note_names() {
    let f = Folder::new("complete");
    let home = f.write("Home.md", "");
    f.write("Alpha.md", "");
    f.write("sub/Beta Notes.md", "");
    f.write("other/Alpha.md", "");
    let mut state = State::default();
    enter_markdown_mode(&mut state, vec![home.clone()]);
    state.notes_folder = Some(f.0.clone());
    state.notes_entries = scan_notes_folder(&f.0);

    let _ = update(&mut state, Message::EditorTypeChar { ch: '[', pane: Pane::Primary });
    let _ = update(&mut state, Message::EditorTypeChar { ch: '[', pane: Pane::Primary });
    let editor = find_editor(&state, &home).unwrap();
    let labels: Vec<String> = editor.completions.as_ref().expect("popup open").iter().map(|c| c.label.clone()).collect();
    // Same-named notes are told apart by their folder.
    assert!(labels.contains(&"Beta Notes".to_string()), "{labels:?}");
    assert!(labels.contains(&"Alpha".to_string()) && labels.contains(&"other/Alpha".to_string()), "{labels:?}");

    // A space keeps the session going (note names have spaces).
    for ch in "Beta N".chars() {
        let _ = update(&mut state, Message::EditorTypeChar { ch, pane: Pane::Primary });
    }
    let editor = find_editor(&state, &home).unwrap();
    assert_eq!(editor.completions.as_ref().map(|c| c[0].label.clone()).as_deref(), Some("Beta Notes"));
    let _ = update(&mut state, Message::CompletionSelect);
    let text = find_editor(&state, &home).unwrap().document.text().to_string();
    assert_eq!(text, "[[Beta Notes]]");
    crate::session::forget(&state.root);
}
