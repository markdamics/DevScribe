use super::*;

/// A scratch dir with two files, for tests that need real paths
/// `Document::open` can read. Cleaned up on drop.
struct TempFiles {
    dir: PathBuf,
    pub a: PathBuf,
    pub b: PathBuf,
}

impl TempFiles {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "devscribe-tabs-test-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id(),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        Self { dir, a, b }
    }
}

impl Drop for TempFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn open_or_focus_file_dedups_and_is_additive() {
    let files = TempFiles::new("dedup");
    let mut state = State::default();

    open_or_focus_file(&mut state, files.a.clone());
    assert_eq!(state.open_tabs.len(), 1);
    assert_eq!(state.active_tab, Some(TabKey::File(files.a.clone())));

    open_or_focus_file(&mut state, files.b.clone());
    assert_eq!(state.open_tabs.len(), 2, "opening a second file should be additive, not a replace");
    assert_eq!(state.active_tab, Some(TabKey::File(files.b.clone())));

    open_or_focus_file(&mut state, files.a.clone());
    assert_eq!(state.open_tabs.len(), 2, "reopening an already-open file must not duplicate its tab");
    assert_eq!(state.active_tab, Some(TabKey::File(files.a.clone())));
}

#[test]
fn opening_a_new_file_tab_starts_its_slide_in_animation() {
    let files = TempFiles::new("anim-open");
    let mut state = State::default();
    let key = TabKey::File(files.a.clone());

    open_or_focus_file(&mut state, files.a.clone());
    assert!(state.tab_opening.contains_key(&key));
}

#[test]
fn refocusing_an_already_open_tab_does_not_restart_its_animation() {
    let files = TempFiles::new("anim-refocus");
    let mut state = State::default();
    let key = TabKey::File(files.a.clone());

    open_or_focus_file(&mut state, files.a.clone());
    // Pretend its slide-in already finished (a real `TabAnimTick` would have
    // pruned it by now).
    state.tab_opening.clear();

    open_or_focus_file(&mut state, files.a.clone());
    assert!(!state.tab_opening.contains_key(&key), "refocusing an already-open tab must not make it slide in again");
}

#[test]
fn restoring_a_session_does_not_animate_any_restored_tab() {
    let files = TempFiles::new("anim-restore");
    let mut state = State::default();
    state.restoring_session = true;

    open_or_focus_file(&mut state, files.a.clone());
    assert!(state.tab_opening.is_empty(), "tabs reopened from a saved session should already be in place, not sliding in");
}

#[test]
fn closing_a_tab_stops_its_opening_animation_and_starts_a_fading_ghost() {
    let files = TempFiles::new("anim-close");
    let mut state = State::default();
    let key = TabKey::File(files.a.clone());
    open_or_focus_file(&mut state, files.a.clone());
    assert!(state.tab_opening.contains_key(&key));

    close_tab(&mut state, &key);

    assert!(!state.tab_opening.contains_key(&key), "a tab closed mid-slide-in shouldn't keep animating in");
    assert_eq!(state.tab_closing_ghosts.len(), 1);
    assert_eq!(state.tab_closing_ghosts[0].label, "a.txt");
}

#[test]
fn tab_anim_tick_prunes_only_finished_animations() {
    let mut state = State::default();
    let fresh_key = TabKey::File(PathBuf::from("fresh.txt"));
    let stale_key = TabKey::File(PathBuf::from("stale.txt"));
    state.tab_opening.insert(fresh_key.clone(), Instant::now());
    state.tab_opening.insert(stale_key.clone(), Instant::now() - TAB_ANIM_DURATION - Duration::from_millis(10));
    state.tab_closing_ghosts.push(ClosingTabGhost {
        label: "stale.txt".to_string(),
        started_at: Instant::now() - TAB_ANIM_DURATION - Duration::from_millis(10),
    });
    state.tab_closing_ghosts.push(ClosingTabGhost { label: "fresh.txt".to_string(), started_at: Instant::now() });

    let _ = update(&mut state, Message::TabAnimTick);

    assert!(state.tab_opening.contains_key(&fresh_key));
    assert!(!state.tab_opening.contains_key(&stale_key));
    assert_eq!(state.tab_closing_ghosts.len(), 1);
    assert_eq!(state.tab_closing_ghosts[0].label, "fresh.txt");
}

#[test]
fn tab_switcher_entries_orders_most_recently_activated_first() {
    let files = TempFiles::new("mru");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    // Re-focusing `a` should move it back to the front, ahead of `b` even
    // though `b` was opened more recently in tab-bar order.
    open_or_focus_file(&mut state, files.a.clone());

    let entries = tab_switcher_entries(&state);
    assert_eq!(entries, vec![TabKey::File(files.a.clone()), TabKey::File(files.b.clone())]);
}

#[test]
fn tab_switcher_entries_falls_back_to_tab_bar_order_for_never_activated_tabs() {
    let files = TempFiles::new("mru-fallback");
    let mut state = State::default();
    // Pushed directly rather than through `open_or_focus_file`, so neither
    // ever earns a `tab_last_activated` entry — both tie at "never
    // activated," and the sort must leave them in `open_tabs` order instead
    // of reordering ties arbitrarily.
    state.open_tabs.push(OpenTab::File(Box::new(EditorState::new(Document::open(&files.a).unwrap(), files.a.clone()))));
    state.open_tabs.push(OpenTab::File(Box::new(EditorState::new(Document::open(&files.b).unwrap(), files.b.clone()))));

    let entries = tab_switcher_entries(&state);
    assert_eq!(entries, vec![TabKey::File(files.a.clone()), TabKey::File(files.b.clone())]);
}

#[test]
fn switch_to_tab_and_tab_press_both_update_mru_like_open_or_focus_file() {
    let files = TempFiles::new("mru-switch");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());

    // `TabPressed`'s handler and `switch_to_tab` both mirror
    // `open_or_focus_file`'s "just activated" bookkeeping (see their own
    // doc comments) — a direct tab-bar click on `a` should reorder the
    // switcher exactly the same as reopening it would.
    let _ = update(&mut state, Message::TabPressed(TabKey::File(files.a.clone())));
    let _ = update(&mut state, Message::TabDragEnded);
    assert_eq!(
        tab_switcher_entries(&state),
        vec![TabKey::File(files.a.clone()), TabKey::File(files.b.clone())]
    );

    let _ = switch_to_tab(&mut state, &TabKey::File(files.b.clone()));
    assert_eq!(
        tab_switcher_entries(&state),
        vec![TabKey::File(files.b.clone()), TabKey::File(files.a.clone())]
    );
}

#[test]
fn recent_files_is_most_recent_first_deduped_and_survives_a_tab_close() {
    let files = TempFiles::new("recent-files");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    // Reactivating `a` should move it back to the front, same MRU rule
    // `tab_switcher_entries` follows — but unlike that list, `recent_files`
    // must not lose `a` once its tab is later closed.
    open_or_focus_file(&mut state, files.a.clone());
    assert_eq!(state.recent_files, vec![files.a.clone(), files.b.clone()]);

    let _ = update(&mut state, Message::CloseActiveTab);
    assert_eq!(
        state.recent_files,
        vec![files.a.clone(), files.b.clone()],
        "closing a tab must not drop it from the session's file history — Ctrl+E's whole point \
         is finding files that aren't open anymore"
    );
}

#[test]
fn filtered_quick_open_entries_fuzzy_matches_and_falls_back_to_recency() {
    let files = TempFiles::new("quick-open-filter");
    let mut state = State::default();
    // Labels are relative to `state.root` (see `filtered_quick_open_entries`),
    // same as the command palette's own "Open: " entries — without this the
    // label falls back to `files.a`'s full temp-dir path, which both
    // filenames are a fuzzy subsequence of.
    state.root = files.dir.clone();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());

    // Empty query: every score ties at 0, so the stable sort leaves
    // `recent_files`' own most-recent-first order untouched.
    assert_eq!(filtered_quick_open_entries(&state), vec![files.b.clone(), files.a.clone()]);

    // "a.txt" only subsequence-matches `a.txt`, not `b.txt`.
    let _ = update(&mut state, Message::QuickOpenQueryChanged("a.txt".to_string()));
    assert_eq!(filtered_quick_open_entries(&state), vec![files.a.clone()]);
}

#[test]
fn toggle_quick_open_resets_the_query_and_is_mutually_exclusive_with_the_palette() {
    let mut state = State::default();
    state.palette_open = true;

    let _ = update(&mut state, Message::ToggleQuickOpen);
    assert!(state.quick_open_open);
    assert!(!state.palette_open, "opening quick-open should close the command palette");

    let _ = update(&mut state, Message::QuickOpenQueryChanged("x".to_string()));
    let _ = update(&mut state, Message::ToggleQuickOpen);
    assert!(!state.quick_open_open);

    let _ = update(&mut state, Message::ToggleQuickOpen);
    assert_eq!(state.quick_open_query, "", "reopening should start from a blank query, not the last one");
}

#[test]
fn quick_open_execute_opens_the_selected_entry_and_closes_the_overlay() {
    let files = TempFiles::new("quick-open-execute");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    let _ = update(&mut state, Message::CloseActiveTab); // `b` is now closed, but still "recent"

    let _ = update(&mut state, Message::ToggleQuickOpen);
    // Most-recent-first with an empty query, so index 0 is `b`.
    let _ = update(&mut state, Message::QuickOpenExecute);

    assert!(!state.quick_open_open);
    assert_eq!(state.active_tab, Some(TabKey::File(files.b.clone())));
}

#[test]
fn close_tab_is_blocked_for_a_pinned_tab_until_unpinned() {
    let files = TempFiles::new("pin-close-guard");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let key = TabKey::File(files.a.clone());

    let _ = update(&mut state, Message::ToggleTabPinned(key.clone()));
    assert!(is_tab_pinned(&state, &key));

    close_tab_unless_pinned(&mut state, &key);
    assert_eq!(state.open_tabs.len(), 1, "a pinned tab must survive a close attempt");
    assert!(
        state.flash.as_ref().is_some_and(|f| f.text.contains("PINNED")),
        "a blocked close should tell the user why, not just silently do nothing"
    );

    let _ = update(&mut state, Message::ToggleTabPinned(key.clone()));
    assert!(!is_tab_pinned(&state, &key));
    close_tab_unless_pinned(&mut state, &key);
    assert!(state.open_tabs.is_empty(), "unpinning must let the very next close through");
}

#[test]
fn toggle_tab_pinned_is_a_noop_for_a_tab_key_with_no_backing_file() {
    let mut state = State::default();
    let _ = update(&mut state, Message::ToggleTabPinned(TabKey::Search));
    assert!(state.pinned_tabs.is_empty(), "Search/Chat/Diff have no independent pinned state");
}

#[test]
fn close_other_tabs_leaves_pinned_tabs_open() {
    let files = TempFiles::new("pin-close-others");
    let dir = files.a.parent().unwrap();
    let c = dir.join("c.txt");
    std::fs::write(&c, "c").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    open_or_focus_file(&mut state, c.clone());
    let _ = update(&mut state, Message::ToggleTabPinned(TabKey::File(files.b.clone())));
    // `c` is active; closing "others" should skip pinned `b` but still take `a`.
    let _ = close_other_tabs(&mut state);

    assert!(state.open_tabs.iter().any(|t| t.key() == TabKey::File(files.b.clone())), "pinned tab must survive close-others");
    assert!(!state.open_tabs.iter().any(|t| t.key() == TabKey::File(files.a.clone())), "unpinned tab must still close");
    assert!(state.open_tabs.iter().any(|t| t.key() == TabKey::File(c.clone())), "the active tab is never a close-others target");
}

#[test]
fn close_tab_still_force_closes_a_pinned_tab_when_its_file_is_gone() {
    // `close_tab` (unconditional) is what `discard_file`/sidebar-delete use
    // once the underlying file is actually gone — a pin shouldn't keep a
    // tab open for a file that no longer exists. Only the user-facing
    // `close_tab_unless_pinned` enforces the guard.
    let files = TempFiles::new("pin-force-close");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let key = TabKey::File(files.a.clone());
    let _ = update(&mut state, Message::ToggleTabPinned(key.clone()));

    close_tab(&mut state, &key);
    assert!(state.open_tabs.is_empty());
}

#[test]
fn restore_session_reopens_pinned_tabs_as_still_pinned() {
    let files = TempFiles::new("pin-restore");
    let root = files.a.parent().unwrap().to_path_buf();
    session::save(
        &root,
        &session::Session {
            open_tabs: vec![
                session::SessionTab { path: files.a.clone(), is_diff: false, cursor_line: 0, cursor_col: 0, pinned: true },
                session::SessionTab { path: files.b.clone(), is_diff: false, cursor_line: 0, cursor_col: 0, pinned: false },
            ],
            active_tab: Some(0),
            sidebar_width: 300.0,
            split_primary_width: 640.0,
            sidebar_collapsed: false,
            collapsed_dirs: Vec::new(),
            problems_panel_open: false,
            chat_mode: String::new(),
            chat_tab_open: false,
            chat_tab_active: false,
            last_find_query: String::new(),
            task_command: String::new(),
        },
    );

    let mut state = state_with_project_open(root);
    restore_session(&mut state);

    assert!(is_tab_pinned(&state, &TabKey::File(files.a.clone())));
    assert!(!is_tab_pinned(&state, &TabKey::File(files.b.clone())));
}

#[test]
fn close_tab_also_closes_its_diff_tab_and_refocuses() {
    let files = TempFiles::new("close");
    let mut state = State::default();

    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    open_or_focus_diff(&mut state, files.a.clone());
    assert_eq!(state.open_tabs.len(), 3);
    assert_eq!(state.active_tab, Some(TabKey::Diff(files.a.clone())));

    close_tab(&mut state, &TabKey::File(files.a.clone()));

    assert_eq!(
        state.open_tabs.iter().map(OpenTab::key).collect::<Vec<_>>(),
        vec![TabKey::File(files.b.clone())],
        "closing a file tab must also close its now-orphaned diff tab"
    );
    assert_eq!(
        state.active_tab,
        Some(TabKey::File(files.b.clone())),
        "closing the active tab (even indirectly, via its diff tab) must refocus a remaining tab"
    );
}

#[test]
fn closing_last_tab_clears_active_tab() {
    let files = TempFiles::new("last");
    let mut state = State::default();

    open_or_focus_file(&mut state, files.a.clone());
    close_tab(&mut state, &TabKey::File(files.a.clone()));

    assert!(state.open_tabs.is_empty());
    assert_eq!(state.active_tab, None);
}

#[test]
fn utf16_col_ascii_matches_char_col() {
    assert_eq!(utf16_col_to_char_col("let x = 1;", 4), 4);
    assert_eq!(utf16_col_to_char_col("let x = 1;", 0), 0);
}

#[test]
fn utf16_col_past_end_clamps_to_line_length() {
    assert_eq!(utf16_col_to_char_col("abc", 99), 3);
}

#[test]
fn utf16_col_bmp_multibyte_char_counts_as_one_unit() {
    // 'é' is 1 UTF-16 code unit but 2 UTF-8 bytes — this must track
    // chars/UTF-16 units, not bytes.
    let line = "café!";
    assert_eq!(utf16_col_to_char_col(line, 4), 4);
}

#[test]
fn utf16_col_surrogate_pair_counts_as_two_units() {
    // An emoji outside the BMP is 1 char but 2 UTF-16 code units, so an
    // LSP column pointing just past it is offset by 2, not 1.
    let line = "a\u{1F600}b";
    assert_eq!(utf16_col_to_char_col(line, 0), 0);
    assert_eq!(utf16_col_to_char_col(line, 1), 1);
    assert_eq!(utf16_col_to_char_col(line, 3), 2);
}

#[test]
fn commit_draft_new_file_writes_to_disk_and_opens_tab() {
    let files = TempFiles::new("draft-new-file");
    let dir = files.a.parent().unwrap().to_path_buf();
    let mut state = State {
        draft: Some(Draft {
            kind: DraftKind::NewFile,
            dir: dir.clone(),
            target: None,
            text: "new.txt".to_string(),
        }),
        ..State::default()
    };

    commit_draft(&mut state);

    assert!(state.draft.is_none(), "a successful commit should clear the draft");
    let new_path = dir.join("new.txt");
    assert!(new_path.exists(), "commit_draft should actually write the file to disk");
    assert_eq!(state.active_tab, Some(TabKey::File(new_path)));
    assert!(
        state.flash.as_ref().is_some_and(|f| f.text.contains("FILE CREATED")),
        "a successful new-file commit should fire the flash pill"
    );
}

#[test]
fn commit_draft_rename_updates_open_tab_path_in_place() {
    let files = TempFiles::new("draft-rename");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let new_path = files.a.with_file_name("renamed.txt");
    state.draft = Some(Draft {
        kind: DraftKind::Rename,
        dir: files.a.parent().unwrap().to_path_buf(),
        target: Some(files.a.clone()),
        text: "renamed.txt".to_string(),
    });

    commit_draft(&mut state);

    assert!(!files.a.exists(), "the old path should no longer exist after a rename");
    assert!(new_path.exists());
    assert_eq!(
        state.active_tab,
        Some(TabKey::File(new_path.clone())),
        "the active tab's key should follow the rename, not go stale"
    );
    let editor = find_editor(&state, &new_path).expect("the renamed file's tab should still be open, under its new path");
    assert_eq!(editor.path, new_path);
    assert_eq!(
        editor.document.path(),
        Some(new_path.as_path()),
        "the document's own path must be repointed too, or a later save would write to the old (now gone) path"
    );
}

#[test]
fn close_other_tabs_keeps_only_the_active_tab() {
    let files = TempFiles::new("close-others");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    assert_eq!(state.open_tabs.len(), 2);
    assert_eq!(state.active_tab, Some(TabKey::File(files.b.clone())));

    let _ = close_other_tabs(&mut state);

    assert_eq!(state.open_tabs.len(), 1);
    assert_eq!(
        state.active_tab,
        Some(TabKey::File(files.b.clone())),
        "the active tab itself must survive Close Others"
    );
}

#[test]
fn reopen_closed_tab_restores_the_most_recently_closed() {
    let files = TempFiles::new("reopen");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    close_tab(&mut state, &TabKey::File(files.a.clone()));
    assert_eq!(state.open_tabs.len(), 0);

    reopen_closed_tab(&mut state);

    assert_eq!(state.open_tabs.len(), 1);
    assert_eq!(state.active_tab, Some(TabKey::File(files.a.clone())));
}

#[test]
fn reveal_active_in_tree_uncollapses_ancestor_dirs() {
    let files = TempFiles::new("reveal");
    let root = files.a.parent().unwrap().to_path_buf();
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let nested = sub.join("nested.txt");
    std::fs::write(&nested, "x").unwrap();

    let mut state = State {
        root: root.clone(),
        ..State::default()
    };
    state.collapsed_dirs.insert(sub.clone());
    open_or_focus_file(&mut state, nested.clone());

    reveal_active_in_tree(&mut state);

    assert!(
        !state.collapsed_dirs.contains(&sub),
        "the active file's parent directory should be expanded so it's actually visible"
    );
}

#[test]
fn collapse_sidebar_sets_collapsed_and_closes_menus_anchored_to_it() {
    let mut state = State {
        projects_open: true,
        ctx_menu: Some(ContextMenu { target: None, confirm_delete: false, x: 0.0, y: 0.0 }),
        ..State::default()
    };

    let _ = update(&mut state, Message::CollapseSidebar);

    assert!(state.sidebar_collapsed);
    assert!(!state.projects_open, "the projects dropdown is anchored to sidebar content that's about to disappear");
    assert!(state.ctx_menu.is_none(), "the tree context menu is anchored to sidebar content that's about to disappear");
}

#[test]
fn expand_sidebar_clears_collapsed_without_touching_other_state() {
    let mut state = State {
        sidebar_collapsed: true,
        projects_open: true,
        ..State::default()
    };

    let _ = update(&mut state, Message::ExpandSidebar);

    assert!(!state.sidebar_collapsed);
    assert!(state.projects_open, "expanding shouldn't have any side effects beyond un-collapsing");
}

#[test]
fn view_working_tree_diff_prefers_the_active_file() {
    let files = TempFiles::new("wtd-active");
    // `changed_files` starts empty rather than trusting `State::default()`'s
    // real-repo introspection — this test runs inside DevScribe's own
    // (often locally-modified) working tree, so that would make the
    // fallback ordering asserted below nondeterministic.
    let mut state = State {
        changed_files: Vec::new(),
        ..State::default()
    };
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    // b is active; a stand-in "changed_files" entry for a different file
    // must NOT win over the active tab.
    state.changed_files.push(ChangesEntry {
        path: files.a.clone(),
        kind: ChangeKind::Modified,
        insertions: 1,
        deletions: 0, staged: false, unstaged: true,
    });

    view_working_tree_diff(&mut state);

    assert_eq!(state.active_tab, Some(TabKey::Diff(files.b.clone())));
}

#[test]
fn view_working_tree_diff_falls_back_to_first_changed_file_with_no_active_tab() {
    let files = TempFiles::new("wtd-fallback");
    let mut state = State {
        changed_files: vec![ChangesEntry {
            path: files.a.clone(),
            kind: ChangeKind::Modified,
            insertions: 1,
            deletions: 0, staged: false, unstaged: true,
        }],
        ..State::default()
    };
    assert_eq!(state.active_tab, None);

    view_working_tree_diff(&mut state);

    assert_eq!(state.active_tab, Some(TabKey::Diff(files.a.clone())));
}

#[test]
fn view_working_tree_diff_is_a_noop_with_nothing_to_diff() {
    let mut state = State {
        changed_files: Vec::new(),
        ..State::default()
    };

    view_working_tree_diff(&mut state);

    assert!(state.open_tabs.is_empty());
    assert_eq!(state.active_tab, None);
}

#[test]
fn diff_working_tree_palette_entry_is_gated_on_having_something_to_diff() {
    let mut state = State {
        changed_files: Vec::new(),
        ..State::default()
    };
    assert!(
        !all_palette_entries(&state).iter().any(|e| e.label == "Diff: open working tree changes"),
        "no active file and a clean tree means there's nothing to diff — the entry shouldn't be offered"
    );

    state.changed_files.push(ChangesEntry {
        path: PathBuf::from("changed.rs"),
        kind: ChangeKind::Modified,
        insertions: 1,
        deletions: 0, staged: false, unstaged: true,
    });
    assert!(
        all_palette_entries(&state).iter().any(|e| e.label == "Diff: open working tree changes"),
        "a changed file with no active tab is still something to diff, via the changed_files fallback"
    );
}

#[test]
fn save_all_dirty_files_saves_only_dirty_files_with_one_summary_toast() {
    let files = TempFiles::new("save-all-dirty");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    find_editor_mut(&mut state, &files.a).unwrap().insert_text("edited");

    save_all_dirty_files(&mut state);

    assert_eq!(std::fs::read_to_string(&files.a).unwrap(), "editeda", "the dirty file's edit should be on disk");
    assert_eq!(std::fs::read_to_string(&files.b).unwrap(), "b", "the untouched file must not be rewritten");
    assert!(!find_editor(&state, &files.a).unwrap().document.is_dirty());
    assert_eq!(state.toasts.len(), 1, "saving one dirty file should produce exactly one toast, not per-file spam");
    assert!(state.toasts[0].message.contains("Saved 1 file"));
}

#[test]
fn window_unfocused_only_saves_when_the_toggle_is_on() {
    let files = TempFiles::new("save-on-blur");
    let mut state = State::default();
    assert!(!state.save_on_focus_loss, "off by default — see the field's doc comment for why");
    open_or_focus_file(&mut state, files.a.clone());
    find_editor_mut(&mut state, &files.a).unwrap().insert_text("x");

    let _ = update(&mut state, Message::WindowUnfocused);
    assert!(
        find_editor(&state, &files.a).unwrap().document.is_dirty(),
        "the toggle is off, so losing focus must not save"
    );

    let _ = update(&mut state, Message::ToggleSaveOnFocusLoss);
    let _ = update(&mut state, Message::WindowUnfocused);
    assert!(
        !find_editor(&state, &files.a).unwrap().document.is_dirty(),
        "with the toggle on, losing focus should save every dirty file"
    );
}

#[test]
fn autosave_tick_saves_every_dirty_file_regardless_of_the_interval_value() {
    // `AutosaveTick`'s handler doesn't itself check `autosave_interval_secs`
    // — that field only gates whether `subscription()` ever fires the tick
    // at all (see its own doc comment) — so this only needs to check the
    // message's own effect, same shape as `WindowUnfocused`'s test above.
    let files = TempFiles::new("autosave-tick");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    find_editor_mut(&mut state, &files.a).unwrap().insert_text("x");

    let _ = update(&mut state, Message::AutosaveTick);
    assert!(
        !find_editor(&state, &files.a).unwrap().document.is_dirty(),
        "an autosave tick should save every dirty open file"
    );
}

#[test]
fn set_autosave_interval_persists_the_value() {
    let mut state = State::default();
    assert_eq!(state.autosave_interval_secs, 0, "off by default, same reasoning as save_on_focus_loss");
    let _ = update(&mut state, Message::SetAutosaveInterval(60));
    assert_eq!(state.autosave_interval_secs, 60);
}

/// Drives the real `git` CLI — same rationale as
/// `devscribe_core::git::tests::git`: simplest way to get a realistic
/// index/worktree/HEAD combination without hand-assembling `gix` objects.
fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .expect("git must be on PATH for this test");
    assert!(status.success(), "`git {args:?}` failed");
}

#[test]
fn window_focused_catches_up_a_change_the_watcher_never_saw() {
    // The regression this guards: a `git commit` (or `push`, or `checkout`
    // of a branch that touches no tracked file) never fires the file
    // watcher, since `.git` itself is in `SKIP_DIRS`. Before `WindowFocused`
    // existed, `state.changed_files` had no way to learn about that until
    // the next save.
    let dir = std::env::temp_dir().join(format!("devscribe-window-focused-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    std::fs::write(dir.join("f.txt"), "one\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "initial"]);

    let mut state = State { root: dir.clone(), repo: Repo::open(&dir), welcome_open: false, ..State::default() };
    assert!(state.changed_files.is_empty(), "sanity: nothing changed yet");

    // Simulate an external edit + commit that never touched the watcher,
    // landing while `state.changed_files` is still the stale, pre-edit
    // snapshot from before this "terminal" round-trip.
    std::fs::write(dir.join("f.txt"), "two\n").unwrap();

    let _ = update(&mut state, Message::WindowFocused);

    assert_eq!(state.changed_files.len(), 1, "regaining focus should have re-scanned git status");
    assert_eq!(state.changed_files[0].path, dir.join("f.txt"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn window_focused_is_a_noop_before_a_project_is_open() {
    let mut state = State { welcome_open: true, ..State::default() };
    state.changed_files = vec![ChangesEntry {
        path: PathBuf::from("stale.txt"),
        kind: ChangeKind::Modified,
        insertions: 1,
        deletions: 0, staged: false, unstaged: true,
    }];

    let _ = update(&mut state, Message::WindowFocused);

    assert_eq!(state.changed_files.len(), 1, "no project open — must not touch changed_files");
}

#[test]
fn recompute_search_caps_a_single_file_with_many_matches_on_one_line() {
    // The real-world failure mode this guards: one file with many
    // matches on a single long line (a minified bundle, a lockfile, a
    // log) would otherwise have every match's *entire line* cloned into
    // a `SearchHit::preview` before the global `MAX_SEARCH_RESULTS` cap
    // ever got a chance to apply — for a long line matched thousands of
    // times, that's an unbounded, multiplicative memory spike on every
    // keystroke, not just a slow search. A single small file with one
    // line of 500 "e"s (well under `MAX_SEARCH_FILE_BYTES`, so this
    // isolates the match-count cap from the separate file-size guard)
    // already produces 500 matches, past `MAX_SEARCH_RESULTS`.
    let files = TempFiles::new("search-cap");
    let dir = files.a.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("many_matches.txt"), "e".repeat(500)).unwrap();

    let files_in_dir: Vec<PathBuf> = fs_tree::flatten_files(&fs_tree::walk(&dir, false)).into_iter().map(Path::to_path_buf).collect();

    let outcome = run_search(&files_in_dir, &SearchRequest { query: "e".into(), ..SearchRequest::default() });

    assert_eq!(outcome.results.len(), MAX_SEARCH_RESULTS);
}

#[test]
fn search_query_changed_does_not_start_a_search() {
    // The actual fix for "typing lags/kills the app": a query change
    // alone must never trigger the project-wide scan — it only
    // records *when*, for `SearchDebounceTick` to act on later.
    let mut state = State::default();

    let _ = update(&mut state, Message::SearchQueryChanged("needle".to_string()));

    assert_eq!(state.search_query, "needle");
    assert!(!state.search_in_progress, "typing alone must never start a search");
    assert!(state.search_results.is_empty());
    assert!(state.search_query_changed_at.is_some(), "the debounce tick needs this to know when to fire");
}

#[test]
fn search_debounce_tick_waits_for_the_delay_to_elapse() {
    let mut state = State {
        search_query: "needle".to_string(),
        search_query_changed_at: Some(Instant::now()),
        ..State::default()
    };

    let _ = update(&mut state, Message::SearchDebounceTick);

    assert!(!state.search_in_progress, "the delay hasn't elapsed yet — this tick should be a no-op");
}

#[test]
fn search_debounce_tick_starts_a_search_once_the_delay_elapses() {
    let files = TempFiles::new("search-debounce-fire");
    let dir = files.a.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("match.txt"), "needle").unwrap();
    let mut state = State {
        root: dir.clone(),
        tree: fs_tree::walk(&dir, false),
        search_query: "needle".to_string(),
        search_query_changed_at: Instant::now().checked_sub(SEARCH_DEBOUNCE_DELAY * 2),
        ..State::default()
    };

    let _ = update(&mut state, Message::SearchDebounceTick);

    assert!(state.search_in_progress, "the delay elapsed — this tick should have started the search");
    assert!(state.search_task_handle.is_some());
    assert!(state.search_query_changed_at.is_none(), "shouldn't keep re-checking a search that's already started");
}

#[test]
fn search_submit_bypasses_the_debounce_and_starts_immediately() {
    let files = TempFiles::new("search-submit-now");
    let dir = files.a.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("match.txt"), "needle").unwrap();
    let mut state = State {
        root: dir.clone(),
        tree: fs_tree::walk(&dir, false),
        search_query: "needle".to_string(),
        search_query_changed_at: Some(Instant::now()), // well within the debounce window
        ..State::default()
    };

    let _ = update(&mut state, Message::SearchSubmit);

    assert!(state.search_in_progress, "Enter should start the search right away, not wait for the debounce");
}

#[test]
fn search_completed_applies_results_only_for_the_still_current_query() {
    let mut state = State {
        search_query: "current".to_string(),
        search_in_progress: true,
        ..State::default()
    };

    // Stale: this search was for a query the user has since changed.
    let _ = update(
        &mut state,
        Message::SearchCompleted(SearchOutcome {
            query: "stale".to_string(),
            results: vec![SearchResult {
                path: PathBuf::from("x.txt"),
                hit: SearchHit { line: 0, col: 0, preview: "x".to_string(), preview_col: 0, len: 1, start: 0, groups: Vec::new() },
            }],
            elapsed: Duration::ZERO,
            ..SearchOutcome::default()
        }),
    );
    assert!(state.search_results.is_empty(), "a stale completion must not overwrite newer state");
    assert!(state.search_in_progress, "a stale completion belongs to a search that isn't the current one at all");

    // Current: matches what's actually in the search box right now.
    let _ = update(
        &mut state,
        Message::SearchCompleted(SearchOutcome {
            query: "current".to_string(),
            results: vec![SearchResult {
                path: PathBuf::from("y.txt"),
                hit: SearchHit { line: 0, col: 0, preview: "y".to_string(), preview_col: 0, len: 1, start: 0, groups: Vec::new() },
            }],
            elapsed: Duration::ZERO,
            ..SearchOutcome::default()
        }),
    );
    assert_eq!(state.search_results.len(), 1);
    assert_eq!(state.search_last_query, "current");
    assert!(!state.search_in_progress);
}

#[test]
fn starting_a_new_search_aborts_the_previous_ones_handle() {
    let files = TempFiles::new("search-cancel");
    let dir = files.a.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("match.txt"), "needle").unwrap();
    let mut state = State {
        root: dir.clone(),
        tree: fs_tree::walk(&dir, false),
        search_query: "first".to_string(),
        ..State::default()
    };

    let _ = update(&mut state, Message::SearchSubmit);
    let first_handle = state.search_task_handle.clone().expect("first search should have a handle");
    assert!(!first_handle.is_aborted());

    state.search_query = "second".to_string();
    let _ = update(&mut state, Message::SearchSubmit);

    assert!(first_handle.is_aborted(), "starting a second search must cancel the first");
}

#[test]
fn repeating_the_current_search_query_reuses_cached_results_without_rescanning() {
    let files = TempFiles::new("search-cache-hit");
    let dir = files.a.parent().unwrap().to_path_buf();
    let mut state = State {
        root: dir.clone(),
        tree: fs_tree::walk(&dir, false),
        search_query: "needle".to_string(),
        search_last_query: "needle".to_string(),
        search_results: vec![SearchResult {
            path: dir.join("stale.txt"),
            hit: SearchHit { line: 0, col: 0, preview: "cached".to_string(), preview_col: 0, len: 1, start: 0, groups: Vec::new() },
        }],
        ..State::default()
    };

    let _ = update(&mut state, Message::SearchSubmit);

    assert!(state.search_task_handle.is_none(), "an exact repeat of the last query must not spawn a rescan");
    assert_eq!(state.search_results[0].hit.preview, "cached", "the already-cached results must be left untouched");
}

#[test]
fn files_changed_invalidates_the_repeated_query_cache() {
    let files = TempFiles::new("search-cache-invalidate");
    let dir = files.a.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("match.txt"), "needle").unwrap();
    let mut state = State {
        root: dir.clone(),
        tree: fs_tree::walk(&dir, false),
        search_query: "needle".to_string(),
        search_last_query: "needle".to_string(),
        ..State::default()
    };

    let _ = update(&mut state, Message::FilesChanged(vec![WatchEvent::Changed(dir.join("match.txt"))]));
    assert!(state.search_last_query.is_empty(), "a file change must invalidate the cached query");

    let _ = update(&mut state, Message::SearchSubmit);
    assert!(state.search_task_handle.is_some(), "the next repeat of the query must actually rescan after invalidation");
}

#[test]
fn recompute_search_skips_files_over_the_size_limit() {
    let files = TempFiles::new("search-file-size-cap");
    let dir = files.a.parent().unwrap().to_path_buf();
    // One byte over the limit — read+scan is skipped entirely rather
    // than paying the cost of a file this large regardless of whether
    // it even matches.
    let oversized = "e".repeat((MAX_SEARCH_FILE_BYTES + 1) as usize);
    std::fs::write(dir.join("too_big.txt"), oversized).unwrap();
    let files_in_dir: Vec<PathBuf> = fs_tree::flatten_files(&fs_tree::walk(&dir, false)).into_iter().map(Path::to_path_buf).collect();

    let outcome = run_search(&files_in_dir, &SearchRequest { query: "e".into(), ..SearchRequest::default() });

    assert!(outcome.results.is_empty(), "an over-the-limit file should be skipped, not partially scanned");
}

#[test]
fn recompute_search_stops_after_max_files_scanned() {
    // A dedicated, otherwise-empty directory — not `TempFiles` (which
    // also creates its own a.txt/b.txt) — so the file count below is
    // exact and this test isn't sensitive to walk ordering.
    let dir = std::env::temp_dir().join(format!(
        "devscribe-search-file-count-cap-{}-{:?}",
        std::process::id(),
        std::thread::current().id(),
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // `MAX_SEARCH_FILES_SCANNED` filler files that don't match, plus
    // one that does — zero-padded and named to sort alphabetically
    // *after* every filler file, so `fs_tree::walk`'s alphabetical
    // ordering guarantees it's the one file past the cap. A single
    // possible match keeps this independent of `MAX_SEARCH_RESULTS`
    // (which a many-matches version of this test would hit first).
    let width = MAX_SEARCH_FILES_SCANNED.to_string().len();
    for i in 0..MAX_SEARCH_FILES_SCANNED {
        std::fs::write(dir.join(format!("a{i:0width$}.txt")), "no match here").unwrap();
    }
    std::fs::write(dir.join("zzz_needle.txt"), "needle").unwrap();

    let files_in_dir: Vec<PathBuf> = fs_tree::flatten_files(&fs_tree::walk(&dir, false)).into_iter().map(Path::to_path_buf).collect();

    let outcome = run_search(&files_in_dir, &SearchRequest { query: "needle".into(), ..SearchRequest::default() });

    assert!(
        outcome.results.is_empty(),
        "the one matching file sorts after MAX_SEARCH_FILES_SCANNED filler files, \
         so the cap should stop the scan before ever reaching it"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn run_search_stays_fast_and_bounded_against_a_file_with_a_gigantic_line() {
    // The actual root cause behind a real, repeated "the app hangs/
    // crashes" report chased across several earlier passes: this
    // project's own `design/DevScribe.html` has a single line over a
    // million characters long, and searching a term that happened to
    // appear on it used to render that entire line as one text widget
    // — not a framework bug, genuinely catastrophic work for any
    // text-shaping pipeline. This drives the exact same file-reading
    // path (`run_search`, not just `search::search_text` in isolation)
    // a real search hits, so it also exercises `MAX_SEARCH_FILE_BYTES`
    // — this file is deliberately sized just *under* that cap, since a
    // huge line inside an otherwise-reasonably-sized file is the actual
    // failure mode, not a huge file being skipped outright.
    let files = TempFiles::new("search-huge-line");
    let dir = files.a.parent().unwrap().to_path_buf();
    let huge_line = format!("{}needle{}", "x".repeat(700_000), "y".repeat(700_000));
    assert!((huge_line.len() as u64) < MAX_SEARCH_FILE_BYTES, "must stay under the file-size cap to prove this case");
    std::fs::write(dir.join("huge_line.txt"), &huge_line).unwrap();

    let started = Instant::now();
    let outcome = run_search(&[dir.join("huge_line.txt")], &SearchRequest { query: "needle".into(), ..SearchRequest::default() });
    let elapsed = started.elapsed();

    assert_eq!(outcome.results.len(), 1);
    assert!(
        outcome.results[0].hit.preview.len() < 1000,
        "the preview must be capped regardless of how long the real line is"
    );
    assert!(
        elapsed < Duration::from_secs(1),
        "matching a huge line should still be fast — got {elapsed:?}"
    );
}

#[test]
fn default_state_has_no_project_open() {
    // The test build never touches the real persisted recent-projects file
    // (see `startup`'s `#[cfg(test)]` doc) — every test gets a
    // deterministic "no project open" seed, not whatever this machine's
    // user last had open in the real app.
    let state = State::default();
    assert!(state.welcome_open);
    assert_eq!(state.root, PathBuf::new());
    assert!(state.tree.is_empty());
    assert!(state.repo.is_none());
    assert!(state.recent_projects.is_empty());
}

#[test]
fn reset_project_scoped_state_clears_everything_tied_to_the_previous_project() {
    let mut state = State {
        open_tabs: vec![OpenTab::Diff(PathBuf::from("/old/a.txt"))],
        active_tab: Some(TabKey::Diff(PathBuf::from("/old/a.txt"))),
        closed_tabs: vec![TabKey::Diff(PathBuf::from("/old/b.txt"))],
        draft: Some(Draft { kind: DraftKind::NewFile, dir: PathBuf::from("/old"), target: None, text: "x".into() }),
        ctx_menu: Some(ContextMenu { target: None, confirm_delete: false, x: 0.0, y: 0.0 }),
        changes_panel_open: true,
        search_query: "needle".into(),
        search_in_progress: true,
        search_last_query: "needle".into(),
        search_results: vec![SearchResult {
            path: PathBuf::from("/old/a.txt"),
            hit: SearchHit { line: 0, col: 0, preview: "x".into(), preview_col: 0, len: 1, start: 0, groups: Vec::new() },
        }],
        search_elapsed: Duration::from_millis(5),
        toasts: vec![Toast { id: 0, kind: ToastKind::Success, message: "old".into(), created_at: Instant::now(), action: None }],
        flash: Some(Flash { text: "old".into(), created_at: Instant::now() }),
        ..State::default()
    };

    reset_project_scoped_state(&mut state);

    assert!(state.open_tabs.is_empty());
    assert!(state.active_tab.is_none());
    assert!(state.closed_tabs.is_empty());
    assert!(state.draft.is_none());
    assert!(state.ctx_menu.is_none());
    assert!(!state.changes_panel_open);
    assert!(state.search_query.is_empty());
    assert!(!state.search_in_progress);
    assert!(state.search_last_query.is_empty());
    assert!(state.search_results.is_empty());
    assert_eq!(state.search_elapsed, Duration::ZERO);
    assert!(state.toasts.is_empty());
    assert!(state.flash.is_none());
    assert!(matches!(active_lsp_status(&state), LspStatus::NotNeeded));
}

#[test]
fn close_project_returns_to_the_welcome_screen() {
    let mut state = State {
        welcome_open: false,
        root: PathBuf::from("/some/project"),
        tree: vec![Node::File { name: "a.txt".into(), path: PathBuf::from("/some/project/a.txt"), lang: fs_tree::Lang::Other }],
        projects_open: true,
        ..State::default()
    };

    close_project(&mut state);

    assert!(state.welcome_open);
    assert_eq!(state.root, PathBuf::new());
    assert!(state.tree.is_empty());
    assert!(!state.projects_open);
}

#[test]
fn recent_project_picked_prompts_instead_of_replacing_an_already_open_project() {
    let mut state = State { welcome_open: false, root: PathBuf::from("/some/project"), ..State::default() };

    let _ = update(&mut state, Message::RecentProjectPicked(PathBuf::from("/other/project")));

    // Still on the original project — no load kicked off — and the choice
    // is now pending instead.
    assert_eq!(state.root, PathBuf::from("/some/project"));
    assert!(state.loading_project.is_none());
    match state.pending_project_open {
        Some(PendingProjectOpen::Recent(ref path)) => assert_eq!(path, &PathBuf::from("/other/project")),
        ref other => panic!("expected a pending Recent pick, got {other:?}"),
    }
}

#[test]
fn recent_project_picked_loads_straight_through_from_the_welcome_screen() {
    let mut state = State { welcome_open: true, ..State::default() };

    let _ = update(&mut state, Message::RecentProjectPicked(PathBuf::from("/other/project")));

    assert!(state.pending_project_open.is_none());
    assert!(state.loading_project.is_some());
}

#[test]
fn confirming_this_window_loads_the_pending_project_and_clears_the_prompt() {
    let mut state = State {
        welcome_open: false,
        root: PathBuf::from("/some/project"),
        pending_project_open: Some(PendingProjectOpen::Recent(PathBuf::from("/other/project"))),
        ..State::default()
    };

    let _ = update(&mut state, Message::OpenPendingProjectInThisWindow);

    assert!(state.pending_project_open.is_none());
    assert!(state.loading_project.is_some());
}

#[test]
fn escape_dismisses_the_pending_project_open_prompt_without_loading_anything() {
    let mut state = State {
        welcome_open: false,
        root: PathBuf::from("/some/project"),
        pending_project_open: Some(PendingProjectOpen::Recent(PathBuf::from("/other/project"))),
        ..State::default()
    };

    let _ = update(&mut state, Message::EscapePressed);

    assert!(state.pending_project_open.is_none());
    assert!(state.loading_project.is_none());
    assert_eq!(state.root, PathBuf::from("/some/project"));
}

#[test]
fn begin_untitled_buffer_gives_each_call_a_distinct_name_and_focuses_it() {
    let mut state = State::default();

    begin_untitled_buffer(&mut state);
    let first = state.active_tab.clone();
    begin_untitled_buffer(&mut state);
    let second = state.active_tab.clone();

    assert_ne!(first, second, "two untitled buffers must not collide on tab identity");
    assert_eq!(first, Some(TabKey::File(PathBuf::from("Untitled-1"))));
    assert_eq!(second, Some(TabKey::File(PathBuf::from("Untitled-2"))));
    assert_eq!(state.open_tabs.len(), 2);

    let editor = find_editor(&state, &PathBuf::from("Untitled-2")).expect("just-created buffer must be findable");
    assert!(editor.document.path().is_none(), "a fresh untitled buffer has no real path yet");
    assert!(!editor.document.is_dirty(), "an empty, untouched buffer isn't dirty");
}

#[test]
fn typing_into_an_untitled_buffer_marks_it_dirty() {
    let mut state = State::default();
    begin_untitled_buffer(&mut state);

    let editor = find_editor_mut(&mut state, &PathBuf::from("Untitled-1")).unwrap();
    editor.document.insert(0, "hello");

    assert!(editor.document.is_dirty());
}

#[test]
fn saving_an_untitled_buffer_does_not_error_it_just_has_nothing_to_write_to_yet() {
    // Before the Save As branch existed, `save_current_file` called
    // `document.save()` unconditionally, which errors with "document has
    // no path" for an untitled buffer — surfaced as an error toast. This
    // proves that path is no longer taken: no toast, dirty state
    // untouched, path still unset (the real dialog is what would resolve
    // that, and isn't invoked by this call itself — see `save_file_as`).
    let mut state = State::default();
    begin_untitled_buffer(&mut state);
    let editor = find_editor_mut(&mut state, &PathBuf::from("Untitled-1")).unwrap();
    editor.document.insert(0, "hello");

    let _ = save_current_file(&mut state);

    assert!(state.toasts.is_empty(), "no error toast — this should hand off to Save As instead");
    let editor = find_editor(&state, &PathBuf::from("Untitled-1")).unwrap();
    assert!(editor.document.is_dirty(), "still unsaved — nothing actually wrote yet");
    assert!(editor.document.path().is_none());
}

#[test]
fn complete_save_as_repoints_the_tab_and_writes_the_content_in_place() {
    let files = TempFiles::new("save-as");
    let new_path = files.dir.join("saved.rs");

    let mut state = State::default();
    begin_untitled_buffer(&mut state);
    let old_path = PathBuf::from("Untitled-1");
    {
        let editor = find_editor_mut(&mut state, &old_path).unwrap();
        editor.document.insert(0, "fn main() {}");
        editor.cursor = CursorPos { line: 0, col: 5 };
    }

    complete_save_as(&mut state, old_path.clone(), new_path.clone());

    assert!(find_editor(&state, &old_path).is_none(), "the synthetic-path identity must be gone, not duplicated");
    let editor = find_editor(&state, &new_path).expect("the tab must now be findable at its real path");
    assert_eq!(editor.document.path(), Some(new_path.as_path()));
    assert!(!editor.document.is_dirty(), "a successful save clears dirty");
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 5 }, "cursor position must survive the repoint, not reset");
    assert_eq!(state.active_tab, Some(TabKey::File(new_path.clone())), "the active tab must follow the repoint");
    assert_eq!(
        std::fs::read_to_string(&new_path).unwrap(),
        "fn main() {}",
        "the content must actually be written to the new real path"
    );
}

#[test]
fn begin_draft_is_a_noop_on_the_welcome_screen() {
    // Regression test for a latent gap found while building this feature:
    // `⌘N` wasn't gated on a project being open, so it could start an
    // invisible draft targeting `state.root` (`PathBuf::new()` while
    // `welcome_open`), which would write into the process's CWD if ever
    // committed.
    let mut state = State { welcome_open: true, ..State::default() };

    let _ = update(&mut state, Message::BeginDraft(DraftKind::NewFile));

    assert!(state.draft.is_none(), "no draft should start while no project is open");
}

#[test]
fn delete_path_removes_a_file_and_closes_its_open_tab() {
    let files = TempFiles::new("delete-file");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    assert_eq!(state.active_tab, Some(TabKey::File(files.a.clone())), "sanity: the tab opened");

    delete_path(&mut state, files.a.clone());

    assert!(!files.a.exists(), "the file must actually be removed from disk");
    assert!(find_editor(&state, &files.a).is_none(), "the tab for the deleted file must be closed");
    assert!(state.ctx_menu.is_none(), "the context menu should close after a delete");
    assert!(
        state.flash.as_ref().is_some_and(|f| f.text.contains("DELETED")),
        "a successful delete should fire the flash pill"
    );
}

#[test]
fn delete_path_on_a_directory_removes_it_recursively_and_closes_tabs_under_it() {
    let files = TempFiles::new("delete-dir");
    let sub = files.dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let nested = sub.join("nested.txt");
    std::fs::write(&nested, "nested").unwrap();

    let mut state = State::default();
    open_or_focus_file(&mut state, nested.clone());
    assert!(find_editor(&state, &nested).is_some(), "sanity: the nested file's tab opened");

    delete_path(&mut state, sub.clone());

    assert!(!sub.exists(), "the whole directory must be removed");
    assert!(find_editor(&state, &nested).is_none(), "a tab for a file under the deleted directory must be closed too");
}

#[test]
fn delete_path_on_a_missing_path_toasts_an_error_instead_of_panicking() {
    let mut state = State::default();
    let missing = std::env::temp_dir().join("devscribe-delete-test-does-not-exist");

    delete_path(&mut state, missing);

    assert!(
        state.toasts.iter().any(|t| t.kind == ToastKind::Error),
        "a delete that can't happen should surface as an error toast"
    );
}

// --- AI Chat Assist: state/message handling (no real subprocess — that
// end of the pipeline is proven separately, by `devscribe_core::
// claude_agent`'s own `#[ignore]`d end-to-end test against the real
// `claude` CLI). What's exercised here is purely the reducer logic: does
// `update()` translate `ClaudeEvent`s and UI actions into the right
// `ChatThread`/`ChatMode` changes.

#[test]
fn chat_toggle_opens_as_a_tab_from_fully_closed() {
    let mut state = State { chat_mode: ChatMode::Closed, chat_tab_open: false, ..State::default() };
    let _ = update(&mut state, Message::ChatToggle);
    assert_eq!(state.chat_mode, ChatMode::Closed);
    assert!(state.chat_tab_open);
    assert_eq!(state.active_tab, Some(TabKey::Chat));
}

#[test]
fn chat_toggle_closes_from_any_open_presentation() {
    for mode in [ChatMode::Docked, ChatMode::Collapsed] {
        let mut state = State { chat_mode: mode, ..State::default() };
        let _ = update(&mut state, Message::ChatToggle);
        assert_eq!(state.chat_mode, ChatMode::Closed, "toggling off from {mode:?} should fully close");
    }
}

#[test]
fn chat_focus_opens_the_panel_from_fully_closed_like_chat_toggle_does() {
    let mut state = State { chat_mode: ChatMode::Closed, chat_tab_open: false, ..State::default() };
    let _ = update(&mut state, Message::ChatFocus);
    assert!(state.chat_tab_open);
    assert_eq!(state.active_tab, Some(TabKey::Chat));
}

#[test]
fn chat_focus_leaves_an_already_open_panel_open_unlike_chat_toggle() {
    let mut state = State { chat_mode: ChatMode::Docked, ..State::default() };
    let _ = update(&mut state, Message::ChatFocus);
    assert_eq!(state.chat_mode, ChatMode::Docked, "ChatFocus must never close an already-open panel");
}

#[test]
fn returning_to_the_chat_tab_re_pins_to_the_latest_message() {
    let mut state = State { chat_tab_open: true, chat_mode: ChatMode::Closed, active_tab: None, ..State::default() };
    let _ = update(&mut state, Message::ChatScrolled(CHAT_SCROLL_PIN_SLACK + 100.0));
    assert!(!state.chat_pinned_to_bottom);
    let _ = update(&mut state, Message::SelectTabSwitcherEntry(TabKey::Chat));
    assert_eq!(state.active_tab, Some(TabKey::Chat));
    assert!(state.chat_pinned_to_bottom, "switching back to the chat tab must land on the latest message");
}

#[test]
fn chat_scrolled_pins_within_slack_of_the_bottom_and_unpins_past_it() {
    let mut state = State::default();
    let _ = update(&mut state, Message::ChatScrolled(CHAT_SCROLL_PIN_SLACK));
    assert!(state.chat_pinned_to_bottom, "still within slack of the bottom");
    let _ = update(&mut state, Message::ChatScrolled(CHAT_SCROLL_PIN_SLACK + 1.0));
    assert!(!state.chat_pinned_to_bottom, "scrolled up past the slack, reading older output");
    let _ = update(&mut state, Message::ChatScrolled(0.0));
    assert!(state.chat_pinned_to_bottom, "scrolling back down to the bottom re-pins");
}

#[test]
fn chat_new_session_resets_pinned_to_bottom_even_if_the_user_had_scrolled_up() {
    let mut state = State { chat_mode: ChatMode::Docked, chat_pinned_to_bottom: false, ..State::default() };
    let _ = update(&mut state, Message::ChatNewSession);
    assert!(state.chat_pinned_to_bottom);
}

#[test]
fn chat_toggle_from_tab_mode_closes_both_instead_of_leaving_a_dual_presentation() {
    // Opening as a tab sets `chat_mode` to `Closed` already (see
    // `Message::ChatOpenTab`), so a naive "flip chat_mode" toggle would
    // turn it back to `Docked` while `chat_tab_open` was still `true` —
    // showing the panel both docked *and* as a tab at once.
    let mut state = State { chat_mode: ChatMode::Closed, chat_tab_open: true, ..State::default() };
    assert!(chat_is_active(&state));

    let _ = update(&mut state, Message::ChatToggle);

    assert_eq!(state.chat_mode, ChatMode::Closed);
    assert!(!state.chat_tab_open);
    assert!(!chat_is_active(&state));
}

#[test]
fn chat_is_active_true_while_open_as_a_tab_even_though_chat_mode_is_closed() {
    let state = State { chat_mode: ChatMode::Closed, chat_tab_open: true, ..State::default() };
    assert!(chat_is_active(&state), "a live session as a tab must still count as active");
}

#[test]
fn chat_open_tab_switches_presentation_and_focuses_the_chat_tab() {
    let mut state = State::default();
    let _ = update(&mut state, Message::ChatOpenTab);
    assert!(state.chat_tab_open);
    assert_eq!(state.chat_mode, ChatMode::Closed);
    assert_eq!(state.active_tab, Some(TabKey::Chat));
}

#[test]
fn chat_dock_from_tab_returns_to_docked_and_refocuses_away_from_the_chat_tab() {
    let mut state = State {
        chat_tab_open: true,
        chat_mode: ChatMode::Closed,
        active_tab: Some(TabKey::Chat),
        ..State::default()
    };
    let _ = update(&mut state, Message::ChatDockFromTab);
    assert!(!state.chat_tab_open);
    assert_eq!(state.chat_mode, ChatMode::Docked);
    assert_ne!(state.active_tab, Some(TabKey::Chat));
}

#[test]
fn chat_toggle_view_menu_flips_the_field() {
    let mut state = State::default();
    assert!(!state.chat_view_menu_open);

    let _ = update(&mut state, Message::ChatToggleViewMenu);
    assert!(state.chat_view_menu_open);

    let _ = update(&mut state, Message::ChatToggleViewMenu);
    assert!(!state.chat_view_menu_open);
}

/// The "View" popup now offers every destination from every view,
/// including switching straight to Collapsed from Tab — so `ChatCollapse`
/// (not just `ChatDockFromTab`) must also leave tab presentation cleanly,
/// the same correction `chat_dock_from_tab_*` exercises for docking.
/// Otherwise picking "Collapse" from Tab's own menu would show the chat
/// both as a tab and as the collapsed rail at once.
#[test]
fn chat_collapse_leaves_tab_presentation_cleanly_when_triggered_from_a_tab() {
    let mut state = State { chat_tab_open: true, chat_mode: ChatMode::Closed, active_tab: Some(TabKey::Chat), ..State::default() };
    let _ = update(&mut state, Message::ChatCollapse);
    assert!(!state.chat_tab_open, "ChatCollapse should clear chat_tab_open");
    assert_ne!(state.active_tab, Some(TabKey::Chat), "ChatCollapse should refocus away from the now-closed chat tab");
}

#[test]
fn every_view_switching_message_closes_the_view_menu() {
    for message in [Message::ChatDock, Message::ChatCollapse, Message::ChatOpenTab, Message::ChatDockFromTab] {
        let mut state = State { chat_view_menu_open: true, ..State::default() };
        let _ = update(&mut state, message.clone());
        assert!(!state.chat_view_menu_open, "{message:?} should close the view menu");
    }
}

#[test]
fn chat_ready_event_installs_the_sender_without_touching_the_transcript() {
    // `Ready` no longer resets the thread — `SessionStarting` does that,
    // specifically *before* a resume's history-replay events arrive (see
    // the test below), so `Ready` arriving afterward must leave whatever
    // was just replayed alone.
    let mut state = State::default();
    state.chat.messages.push(ChatMessage::Assistant { text: "replayed history".to_string(), streaming: false });
    let (tx, _rx) = mpsc::channel::<ClaudeCommand>(4);

    let _ = update(&mut state, Message::Chat(ClaudeEvent::Ready(tx)));

    assert!(state.chat.sender.is_some());
    assert_eq!(state.chat.status, ChatStatus::Ready);
    assert_eq!(state.chat.messages.len(), 1, "Ready must not clear a transcript that was just replayed");
}

#[test]
fn chat_session_starting_event_clears_any_prior_thread() {
    let mut state = State::default();
    state.chat.messages.push(ChatMessage::Assistant { text: "leftover from a previous worker instance".to_string(), streaming: false });
    state.chat.cost_usd = 1.23;

    let _ = update(&mut state, Message::Chat(ClaudeEvent::SessionStarting));

    assert!(state.chat.messages.is_empty());
    assert_eq!(state.chat.cost_usd, 0.0);
    assert!(state.chat.sender.is_none());
}

/// Toggling Shell Access or the Manual/Auto-Edit/Plan/Auto permission mode
/// both respawn the `claude` subprocess (they're spawn-time-only CLI flags —
/// see `State::chat_permission_mode`'s own doc comment), which fires this
/// same `SessionStarting` event. An unsent draft the user is mid-typing has
/// nothing to do with the session being reset and must survive it.
#[test]
fn chat_session_starting_event_preserves_an_unsent_composer_draft() {
    let mut state = State::default();
    state.chat.input = iced::widget::text_editor::Content::with_text("an unsent draft");
    state.chat.messages.push(ChatMessage::Assistant { text: "leftover from a previous worker instance".to_string(), streaming: false });

    let _ = update(&mut state, Message::Chat(ClaudeEvent::SessionStarting));

    assert_eq!(state.chat.input.text(), "an unsent draft", "the in-progress draft must not be wiped out by a session respawn");
    assert!(state.chat.messages.is_empty(), "the transcript itself must still reset as before");
}

#[test]
fn chat_operator_text_event_appends_a_transcript_entry() {
    let mut state = State::default();
    let _ = update(&mut state, Message::Chat(ClaudeEvent::OperatorText("what does this do?".to_string())));
    assert!(matches!(state.chat.messages.as_slice(), [ChatMessage::Operator(t)] if t == "what does this do?"));
}

#[test]
fn chat_session_init_records_session_id_and_model() {
    let mut state = State::default();
    let _ = update(
        &mut state,
        Message::Chat(ClaudeEvent::SessionInit { session_id: "sess-1".to_string(), model: "claude-sonnet-5".to_string() }),
    );
    assert_eq!(state.chat.session_id.as_deref(), Some("sess-1"));
    assert_eq!(state.chat.model.as_deref(), Some("claude-sonnet-5"));
}

#[test]
fn chat_assistant_text_appends_a_transcript_entry() {
    let mut state = State::default();
    let _ = update(&mut state, Message::Chat(ClaudeEvent::AssistantText("hello".to_string())));
    assert!(matches!(state.chat.messages.as_slice(), [ChatMessage::Assistant { text, streaming: false }] if text == "hello"));
}

#[test]
fn chat_assistant_text_delta_accumulates_into_one_streaming_bubble() {
    let mut state = State::default();
    let _ = update(&mut state, Message::Chat(ClaudeEvent::AssistantTextDelta("Hel".to_string())));
    let _ = update(&mut state, Message::Chat(ClaudeEvent::AssistantTextDelta("lo".to_string())));
    assert!(
        matches!(state.chat.messages.as_slice(), [ChatMessage::Assistant { text, streaming: true }] if text == "Hello"),
        "deltas should accumulate into a single still-streaming bubble, got {:?}",
        state.chat.messages
    );

    // The block's final `AssistantText` finalizes that same bubble rather
    // than appending a duplicate.
    let _ = update(&mut state, Message::Chat(ClaudeEvent::AssistantText("Hello".to_string())));
    assert!(
        matches!(state.chat.messages.as_slice(), [ChatMessage::Assistant { text, streaming: false }] if text == "Hello"),
        "AssistantText should finalize the streamed bubble in place, got {:?}",
        state.chat.messages
    );
}

#[test]
fn chat_assistant_text_delta_after_a_finalized_bubble_starts_a_new_one() {
    let mut state = State::default();
    let _ = update(&mut state, Message::Chat(ClaudeEvent::AssistantText("first".to_string())));
    let _ = update(&mut state, Message::Chat(ClaudeEvent::AssistantTextDelta("sec".to_string())));

    assert!(matches!(
        state.chat.messages.as_slice(),
        [
            ChatMessage::Assistant { text: first, streaming: false },
            ChatMessage::Assistant { text: second, streaming: true },
        ] if first == "first" && second == "sec"
    ));
}

#[test]
fn chat_tool_use_and_result_correlate_by_id_into_one_entry() {
    let mut state = State::default();
    let _ = update(
        &mut state,
        Message::Chat(ClaudeEvent::ToolUseStarted {
            id: "toolu_1".to_string(),
            name: "Read".to_string(),
            input: serde_json::json!({"file_path": "/tmp/x.rs"}),
        }),
    );
    let _ = update(&mut state, Message::Chat(ClaudeEvent::ToolResult { id: "toolu_1".to_string(), is_error: false }));

    assert_eq!(state.chat.messages.len(), 1, "the result should update the existing entry, not add a second one");
    let ChatMessage::Tool(tool) = &state.chat.messages[0] else { panic!("expected a Tool entry") };
    assert_eq!(tool.name, "Read");
    assert!(tool.permission.is_none(), "Read never needed a permission decision");
    let result = tool.result.as_ref().expect("result should be attached");
    assert!(!result.is_error);
}

#[test]
fn chat_history_truncated_flag_is_set_then_cleared_once_full_history_loads() {
    let mut state = State::default();
    let _ = update(&mut state, Message::Chat(ClaudeEvent::HistoryTruncated));
    assert!(state.chat.history_truncated, "the resumed session's capped replay must flag more history exists");

    // Only the two capped lines happened to be replayed live; the "full"
    // load below stands in for what a bigger, uncapped re-read would
    // return — an earlier operator line the capped replay never saw.
    let _ = update(&mut state, Message::Chat(ClaudeEvent::OperatorText("recent".to_string())));
    assert_eq!(state.chat.messages.len(), 1);

    let _ = update(
        &mut state,
        Message::ChatFullHistoryLoaded(vec![
            ClaudeEvent::OperatorText("earlier".to_string()),
            ClaudeEvent::OperatorText("recent".to_string()),
        ]),
    );

    assert!(!state.chat.history_truncated, "loading the full history must clear the flag");
    assert_eq!(state.chat.messages.len(), 2, "the full replay must replace, not append to, the capped one");
    assert!(matches!(&state.chat.messages[0], ChatMessage::Operator(t) if t == "earlier"));
    assert!(matches!(&state.chat.messages[1], ChatMessage::Operator(t) if t == "recent"));
}

#[test]
fn chat_permission_request_marks_the_matching_tool_pending() {
    let mut state = State::default();
    let _ = update(
        &mut state,
        Message::Chat(ClaudeEvent::ToolUseStarted {
            id: "toolu_2".to_string(),
            name: "Edit".to_string(),
            input: serde_json::json!({"file_path": "/tmp/x.rs"}),
        }),
    );
    let _ = update(
        &mut state,
        Message::Chat(ClaudeEvent::PermissionRequest {
            id: "toolu_2".to_string(),
            tool_name: "Edit".to_string(),
            tool_input: serde_json::json!({"file_path": "/tmp/x.rs"}),
        }),
    );

    assert_eq!(state.chat.messages.len(), 1);
    let ChatMessage::Tool(tool) = &state.chat.messages[0] else { panic!("expected a Tool entry") };
    assert_eq!(tool.permission, Some(PermissionState::Pending));
}

#[test]
fn chat_permission_request_with_no_prior_tool_use_still_surfaces_defensively() {
    // Every real capture has `ToolUseStarted` arrive first, but the handler
    // shouldn't silently drop a pending permission if that's ever not true.
    let mut state = State::default();
    let _ = update(
        &mut state,
        Message::Chat(ClaudeEvent::PermissionRequest {
            id: "toolu_3".to_string(),
            tool_name: "Write".to_string(),
            tool_input: serde_json::json!({"file_path": "/tmp/y.rs"}),
        }),
    );
    assert_eq!(state.chat.messages.len(), 1);
    let ChatMessage::Tool(tool) = &state.chat.messages[0] else { panic!("expected a Tool entry") };
    assert_eq!(tool.name, "Write");
    assert_eq!(tool.permission, Some(PermissionState::Pending));
}

#[test]
fn chat_approve_permission_records_the_decision_and_forwards_it_to_the_worker() {
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);
    state.chat.messages.push(ChatMessage::Tool(ToolActivity {
        id: "toolu_4".to_string(),
        name: "Edit".to_string(),
        input: serde_json::Value::Null,
        permission: Some(PermissionState::Pending),
        result: None,
    }));

    let _ = update(&mut state, Message::ChatApprovePermission("toolu_4".to_string()));

    let ChatMessage::Tool(tool) = &state.chat.messages[0] else { panic!("expected a Tool entry") };
    assert_eq!(tool.permission, Some(PermissionState::Approved));
    match rx.try_recv() {
        Ok(ClaudeCommand::RespondPermission { id, approve, .. }) => {
            assert_eq!(id, "toolu_4");
            assert!(approve);
        }
        other => panic!("expected RespondPermission{{approve: true}}, got {other:?}"),
    }
}

#[test]
fn chat_deny_permission_records_the_decision_and_forwards_it_to_the_worker() {
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);
    state.chat.messages.push(ChatMessage::Tool(ToolActivity {
        id: "toolu_5".to_string(),
        name: "Edit".to_string(),
        input: serde_json::Value::Null,
        permission: Some(PermissionState::Pending),
        result: None,
    }));

    let _ = update(&mut state, Message::ChatDenyPermission("toolu_5".to_string()));

    let ChatMessage::Tool(tool) = &state.chat.messages[0] else { panic!("expected a Tool entry") };
    assert_eq!(tool.permission, Some(PermissionState::Denied));
    match rx.try_recv() {
        Ok(ClaudeCommand::RespondPermission { id, approve, .. }) => {
            assert_eq!(id, "toolu_5");
            assert!(!approve);
        }
        other => panic!("expected RespondPermission{{approve: false}}, got {other:?}"),
    }
}

#[test]
fn chat_turn_result_accumulates_cost_and_replaces_token_counts() {
    let mut state = State::default();
    let _ = update(&mut state, Message::Chat(ClaudeEvent::TurnResult { cost_usd: 0.01, input_tokens: 100, output_tokens: 20 }));
    let _ = update(&mut state, Message::Chat(ClaudeEvent::TurnResult { cost_usd: 0.02, input_tokens: 150, output_tokens: 40 }));

    assert!((state.chat.cost_usd - 0.03).abs() < f64::EPSILON, "cost should accumulate across turns");
    assert_eq!(state.chat.input_tokens, 150, "token counts reflect the latest turn, not a running total");
    assert_eq!(state.chat.output_tokens, 40);
}

#[test]
fn chat_unavailable_event_clears_the_sender_and_records_the_reason() {
    let mut state = State::default();
    let (tx, _rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);

    let _ = update(&mut state, Message::Chat(ClaudeEvent::Unavailable("claude not found".to_string())));

    assert!(state.chat.sender.is_none());
    assert_eq!(state.chat.status, ChatStatus::Unavailable("claude not found".to_string()));
}

#[test]
fn chat_submit_pushes_an_operator_message_clears_the_draft_and_sends_the_prompt() {
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);
    state.chat.input = iced::widget::text_editor::Content::with_text("  explain this bug  ");

    let _ = update(&mut state, Message::ChatSubmit);

    assert!(state.chat.input.is_empty());
    assert!(matches!(state.chat.messages.as_slice(), [ChatMessage::Operator(text)] if text == "explain this bug"));
    match rx.try_recv() {
        Ok(ClaudeCommand::SendPrompt(text)) => assert_eq!(text, "explain this bug"),
        other => panic!("expected SendPrompt, got {other:?}"),
    }
}

#[test]
fn chat_submit_with_no_live_session_does_nothing() {
    let mut state = State::default();
    state.chat.input = iced::widget::text_editor::Content::with_text("hello");
    let _ = update(&mut state, Message::ChatSubmit);
    assert_eq!(state.chat.input.text(), "hello", "nothing to send to, so the draft should be left alone");
    assert!(state.chat.messages.is_empty());
}

#[test]
fn chat_submit_ignores_a_blank_draft() {
    let mut state = State::default();
    let (tx, _rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);
    state.chat.input = iced::widget::text_editor::Content::with_text("   ");
    let _ = update(&mut state, Message::ChatSubmit);
    assert!(state.chat.messages.is_empty());
}

#[test]
fn chat_send_prompt_sends_text_verbatim_without_touching_the_draft() {
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);
    state.chat.input = iced::widget::text_editor::Content::with_text("unrelated draft");

    let _ = update(&mut state, Message::ChatSendPrompt("Summarize this project.".to_string()));

    assert_eq!(state.chat.input.text(), "unrelated draft", "ChatSendPrompt bypasses the draft entirely");
    assert!(matches!(state.chat.messages.as_slice(), [ChatMessage::Operator(text)] if text == "Summarize this project."));
    match rx.try_recv() {
        Ok(ClaudeCommand::SendPrompt(text)) => assert_eq!(text, "Summarize this project."),
        other => panic!("expected SendPrompt, got {other:?}"),
    }
}

#[test]
fn chat_send_prompt_with_no_live_session_does_nothing() {
    let mut state = State::default();
    let _ = update(&mut state, Message::ChatSendPrompt("hello".to_string()));
    assert!(state.chat.messages.is_empty());
}

#[test]
fn chat_retry_connection_bumps_the_restart_token_and_resets_status_to_starting() {
    let mut state = State { chat: ChatThread { status: ChatStatus::Unavailable("claude CLI not found".to_string()), ..Default::default() }, ..State::default() };
    let before = state.chat_restart_token;
    let _ = update(&mut state, Message::ChatRetryConnection);
    assert_eq!(state.chat_restart_token, before + 1);
    assert_eq!(state.chat.status, ChatStatus::Starting);
}

#[test]
fn last_operator_text_finds_the_most_recent_operator_message_past_later_activity() {
    let messages = vec![
        ChatMessage::Operator("first".to_string()),
        ChatMessage::Assistant { text: "reply".to_string(), streaming: false },
        ChatMessage::Operator("second".to_string()),
        ChatMessage::Tool(ToolActivity { id: "1".to_string(), name: "Read".to_string(), input: serde_json::json!({}), permission: None, result: None }),
    ];
    assert_eq!(last_operator_text(&messages), Some("second".to_string()));
}

#[test]
fn last_operator_text_is_none_with_no_operator_message_yet() {
    assert_eq!(last_operator_text(&[]), None);
}

#[test]
fn ask_about_file_prompt_mentions_the_open_file() {
    let files = TempFiles::new("ask-about-file");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let prompt = ask_about_file_prompt(&state).expect("a file is open");
    assert!(prompt.contains("@"), "should mention the file so claude folds it into context");
    assert!(prompt.contains("a.txt"));
}

#[test]
fn ask_about_file_prompt_is_none_with_no_file_open() {
    let state = State::default();
    assert_eq!(ask_about_file_prompt(&state), None);
}

#[test]
fn fix_bug_prompt_prefers_the_selection_over_the_whole_file() {
    let files = TempFiles::new("fix-bug-selection");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let editor = find_editor_mut(&mut state, &files.a).unwrap();
    editor.click(0, 0, false);
    editor.click(0, 1, true);

    let prompt = fix_bug_prompt(&state);
    assert!(prompt.contains("```"), "a selection should be folded in as a fenced code block");
}

#[test]
fn fix_bug_prompt_falls_back_to_the_file_then_the_project() {
    let files = TempFiles::new("fix-bug-file");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    assert!(fix_bug_prompt(&state).contains("a.txt"), "no selection, so it should fall back to the whole file");

    let empty_state = State::default();
    assert_eq!(fix_bug_prompt(&empty_state), "Help me find and fix a bug in this project.");
}

#[test]
fn chat_toggle_actions_flips_the_field() {
    let mut state = State { chat_mode: ChatMode::Docked, ..State::default() };
    assert!(!state.chat_actions_open);
    let _ = update(&mut state, Message::ChatToggleActions);
    assert!(state.chat_actions_open);
    let _ = update(&mut state, Message::ChatToggleActions);
    assert!(!state.chat_actions_open);
}

#[test]
fn chat_toggle_actions_is_a_no_op_while_the_panel_is_not_active() {
    // `⇧⌘U`'s global shortcut fires this message with no way to know
    // whether the panel is even on screen — it must not flip the flag
    // while inactive, or the popup would pop open unprompted the next time
    // the panel does open.
    let mut state = State::default();
    assert!(!crate::state::chat_is_active(&state));
    let _ = update(&mut state, Message::ChatToggleActions);
    assert!(!state.chat_actions_open);
}

#[test]
fn chat_show_model_and_usage_are_no_ops_with_no_live_session() {
    for message in [Message::ChatShowModel, Message::ChatShowUsage] {
        let mut state = State { chat_actions_open: true, ..State::default() };
        let _ = update(&mut state, message);
        assert!(state.chat.messages.is_empty(), "nothing to send to, so no operator entry should appear");
        assert!(!state.chat_actions_open, "should still close the popup even when it can't send");
    }
}

#[test]
fn chat_show_model_pushes_an_operator_entry_and_sends_the_slash_command() {
    let mut state = State { chat_actions_open: true, ..State::default() };
    let (tx, mut rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);

    let _ = update(&mut state, Message::ChatShowModel);

    assert!(!state.chat_actions_open);
    assert!(matches!(state.chat.messages.as_slice(), [ChatMessage::Operator(text)] if text == "/model"));
    match rx.try_recv() {
        Ok(ClaudeCommand::SendPrompt(text)) => assert_eq!(text, "/model"),
        other => panic!("expected SendPrompt(\"/model\"), got {other:?}"),
    }
}

#[test]
fn chat_show_usage_sends_the_usage_slash_command() {
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);

    let _ = update(&mut state, Message::ChatShowUsage);

    assert!(matches!(state.chat.messages.as_slice(), [ChatMessage::Operator(text)] if text == "/usage"));
    match rx.try_recv() {
        Ok(ClaudeCommand::SendPrompt(text)) => assert_eq!(text, "/usage"),
        other => panic!("expected SendPrompt(\"/usage\"), got {other:?}"),
    }
}

#[test]
fn chat_toggle_thinking_flips_the_field_closes_the_popup_and_sends_effort() {
    let mut state = State { chat_actions_open: true, ..State::default() };
    let (tx, mut rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);
    assert!(!state.chat_thinking_enabled, "sanity: off by default");

    let _ = update(&mut state, Message::ChatToggleThinking);
    assert!(state.chat_thinking_enabled);
    assert!(!state.chat_actions_open);
    match rx.try_recv() {
        Ok(ClaudeCommand::SendPrompt(text)) => assert_eq!(text, "/effort high"),
        other => panic!("expected SendPrompt(\"/effort high\"), got {other:?}"),
    }

    let _ = update(&mut state, Message::ChatToggleThinking);
    assert!(!state.chat_thinking_enabled);
    match rx.try_recv() {
        Ok(ClaudeCommand::SendPrompt(text)) => assert_eq!(text, "/effort auto"),
        other => panic!("expected SendPrompt(\"/effort auto\"), got {other:?}"),
    }
}

#[test]
fn chat_toggle_thinking_still_flips_locally_with_no_live_session() {
    let mut state = State::default();
    let _ = update(&mut state, Message::ChatToggleThinking);
    assert!(state.chat_thinking_enabled, "the button's own on/off state should still track clicks even before a session exists");
}

#[test]
fn chat_toggle_shell_access_flips_the_field_and_closes_the_popup() {
    let mut state = State { chat_actions_open: true, ..State::default() };
    assert!(!state.chat_shell_access_enabled, "sanity: off by default");

    let _ = update(&mut state, Message::ChatToggleShellAccess);
    assert!(state.chat_shell_access_enabled);
    assert!(!state.chat_actions_open);

    let _ = update(&mut state, Message::ChatToggleShellAccess);
    assert!(!state.chat_shell_access_enabled);
}

#[test]
fn chat_file_dialog_result_mentions_a_project_file_relative_to_root() {
    let mut state = State { root: PathBuf::from("/some/project"), ..State::default() };
    let _ = update(&mut state, Message::ChatFileDialogResult(Some(PathBuf::from("/some/project/src/engine.rs")), true));
    assert_eq!(state.chat.input.text(), "@src/engine.rs ");
}

#[test]
fn chat_file_dialog_result_attaches_by_absolute_path_when_not_relative() {
    let mut state = State { root: PathBuf::from("/some/project"), ..State::default() };
    let _ = update(&mut state, Message::ChatFileDialogResult(Some(PathBuf::from("/elsewhere/notes.txt")), false));
    assert_eq!(state.chat.input.text(), "@/elsewhere/notes.txt ");
}

#[test]
fn chat_file_dialog_result_falls_back_to_absolute_when_outside_the_project() {
    let mut state = State { root: PathBuf::from("/some/project"), ..State::default() };
    let _ = update(&mut state, Message::ChatFileDialogResult(Some(PathBuf::from("/elsewhere/notes.txt")), true));
    assert_eq!(state.chat.input.text(), "@/elsewhere/notes.txt ");
}

#[test]
fn chat_file_dialog_result_appends_with_a_leading_space_to_an_existing_draft() {
    let mut state = State { root: PathBuf::from("/some/project"), ..State::default() };
    state.chat.input = iced::widget::text_editor::Content::with_text("look at");
    let _ = update(&mut state, Message::ChatFileDialogResult(Some(PathBuf::from("/some/project/README.md")), true));
    assert_eq!(state.chat.input.text(), "look at @README.md ");
}

#[test]
fn chat_file_dialog_result_is_a_no_op_when_the_dialog_was_cancelled() {
    let mut state = State { root: PathBuf::from("/some/project"), ..State::default() };
    let _ = update(&mut state, Message::ChatFileDialogResult(None, true));
    assert!(state.chat.input.text().is_empty());
}

#[test]
fn chat_resize_dragged_computes_width_from_the_right_edge_and_clamps() {
    let mut state = State { chat_resizing: true, window_width: 1280.0, ..State::default() };

    let _ = update(&mut state, Message::ChatResizeDragged(1000.0));
    assert_eq!(state.chat_panel_width, 280.0, "1280 - 1000 == 280, within bounds");

    let _ = update(&mut state, Message::ChatResizeDragged(0.0));
    assert_eq!(state.chat_panel_width, CHAT_MAX_WIDTH, "1280 - 0 would exceed the max, so it clamps");

    let _ = update(&mut state, Message::ChatResizeDragged(1200.0));
    assert_eq!(state.chat_panel_width, CHAT_MIN_WIDTH, "1280 - 1200 would be under the min, so it clamps");
}

#[test]
fn chat_resize_dragged_is_ignored_when_not_resizing() {
    let mut state = State { chat_resizing: false, window_width: 1280.0, chat_panel_width: 340.0, ..State::default() };
    let _ = update(&mut state, Message::ChatResizeDragged(1000.0));
    assert_eq!(state.chat_panel_width, 340.0);
}

#[test]
fn split_resize_dragged_subtracts_the_sidebar_offset_and_clamps() {
    let mut state = State { split_resizing: true, sidebar_width: 272.0, sidebar_collapsed: false, ..State::default() };

    // Content area starts at 272 + 4 (sidebar + its handle), so a cursor at
    // 872 puts the primary pane at 872 - 276 == 596, within bounds.
    let _ = update(&mut state, Message::SplitResizeDragged(872.0));
    assert_eq!(state.split_primary_width, 596.0);

    let _ = update(&mut state, Message::SplitResizeDragged(0.0));
    assert_eq!(state.split_primary_width, SPLIT_MIN_WIDTH, "a cursor left of the content area would go negative, so it clamps to the min");

    let _ = update(&mut state, Message::SplitResizeDragged(9000.0));
    assert_eq!(state.split_primary_width, SPLIT_MAX_WIDTH, "an implausibly wide drag clamps to the max rather than growing unbounded");
}

#[test]
fn split_resize_dragged_ignores_the_sidebar_offset_while_collapsed() {
    let mut state = State { split_resizing: true, sidebar_width: 272.0, sidebar_collapsed: true, ..State::default() };
    let _ = update(&mut state, Message::SplitResizeDragged(600.0));
    assert_eq!(state.split_primary_width, 600.0, "a collapsed sidebar contributes no offset, unlike sidebar_width alone");
}

#[test]
fn split_resize_dragged_is_ignored_when_not_resizing() {
    let mut state = State { split_resizing: false, split_primary_width: 640.0, ..State::default() };
    let _ = update(&mut state, Message::SplitResizeDragged(1000.0));
    assert_eq!(state.split_primary_width, 640.0);
}

#[test]
fn references_panel_resize_dragged_computes_height_from_the_status_bar_and_clamps() {
    let mut state = State { references_panel_resizing: true, window_height: 800.0, ..State::default() };
    // Comfortable density (the default) has a 28px status bar, so the
    // panel's bottom edge sits at 800 - 28 == 772.
    let _ = update(&mut state, Message::ReferencesPanelResizeDragged(472.0));
    assert_eq!(state.references_panel_height, 300.0, "772 - 472 == 300, within bounds");

    let _ = update(&mut state, Message::ReferencesPanelResizeDragged(772.0 - DOCK_PANEL_MAX_HEIGHT - 50.0));
    assert_eq!(state.references_panel_height, DOCK_PANEL_MAX_HEIGHT, "dragging far up exceeds the max, so it clamps");

    let _ = update(&mut state, Message::ReferencesPanelResizeDragged(772.0 - DOCK_PANEL_MIN_HEIGHT + 50.0));
    assert_eq!(state.references_panel_height, DOCK_PANEL_MIN_HEIGHT, "dragging past the bottom would go under the min, so it clamps");
}

#[test]
fn references_panel_resize_dragged_is_ignored_when_not_resizing() {
    let mut state = State { references_panel_resizing: false, window_height: 800.0, references_panel_height: 250.0, ..State::default() };
    let _ = update(&mut state, Message::ReferencesPanelResizeDragged(400.0));
    assert_eq!(state.references_panel_height, 250.0);
}

#[test]
fn problems_panel_resize_dragged_accounts_for_an_open_references_panel_beneath_it() {
    let mut state = State {
        problems_panel_resizing: true,
        window_height: 800.0,
        references_open: true,
        references_panel_height: 200.0,
        ..State::default()
    };
    // Bottom edge is the status bar (28) plus the open References panel
    // (200) stacked directly beneath this one, so 800 - 28 - 200 == 572.
    let _ = update(&mut state, Message::ProblemsPanelResizeDragged(372.0));
    assert_eq!(state.problems_panel_height, 200.0, "572 - 372 == 200, within bounds");
}

#[test]
fn problems_panel_resize_dragged_ignores_the_references_panel_when_it_is_closed() {
    let mut state = State {
        problems_panel_resizing: true,
        window_height: 800.0,
        references_open: false,
        references_panel_height: 200.0, // stale/irrelevant while closed
        ..State::default()
    };
    let _ = update(&mut state, Message::ProblemsPanelResizeDragged(472.0));
    assert_eq!(state.problems_panel_height, 300.0, "772 - 472 == 300, same as if References had never been open");
}

#[test]
fn chat_new_session_picks_a_fresh_id_and_clears_the_transcript() {
    let mut state = State::default();
    let old_id = state.chat_session_id.clone();
    state.chat.messages.push(ChatMessage::Assistant { text: "old conversation".to_string(), streaming: false });
    state.chat_sessions_open = true;

    let _ = update(&mut state, Message::ChatNewSession);

    assert_ne!(state.chat_session_id, old_id, "should be a genuinely new id, not reuse the old one");
    assert!(!state.chat_session_id.is_empty());
    assert!(state.chat.messages.is_empty());
    assert!(!state.chat_sessions_open, "picking a session (new or resumed) should close the picker");
}

#[test]
fn chat_new_session_also_closes_the_actions_popup() {
    // "Clear conversation" in the Actions popup is just `ChatNewSession` —
    // it should close that popup like every other action in it does,
    // rather than leaving it floating over the now-empty transcript.
    let mut state = State { chat_actions_open: true, ..State::default() };
    let _ = update(&mut state, Message::ChatNewSession);
    assert!(!state.chat_actions_open);
}

#[test]
fn chat_resume_session_switches_the_target_id_and_clears_the_transcript() {
    let mut state = State::default();
    state.chat.messages.push(ChatMessage::Assistant { text: "wrong conversation".to_string(), streaming: false });
    state.chat_sessions_open = true;

    let _ = update(&mut state, Message::ChatResumeSession("some-other-session-id".to_string()));

    assert_eq!(state.chat_session_id, "some-other-session-id");
    assert!(state.chat.messages.is_empty());
    assert!(!state.chat_sessions_open);
}

#[test]
fn chat_toggle_sessions_flips_the_picker_open_flag() {
    let mut state = State::default();
    assert!(!state.chat_sessions_open);
    let _ = update(&mut state, Message::ChatToggleSessions);
    assert!(state.chat_sessions_open);
}

#[test]
fn chat_sessions_loaded_replaces_the_list() {
    let mut state = State::default();
    let sessions = vec![devscribe_core::claude_agent::SessionSummary {
        id: "s1".to_string(),
        title: "A past chat".to_string(),
        last_active: std::time::SystemTime::now(),
    }];
    let _ = update(&mut state, Message::ChatSessionsLoaded(sessions.clone()));
    assert_eq!(state.chat_sessions, sessions);
}

/// A scratch project root for tests that exercise Copilot session
/// persistence, which writes real files under `dirs::data_dir()` keyed by
/// this path (see `copilot_agent`'s own session-history section) — no
/// injectable data dir to fake this with, so a PID/thread-suffixed unique
/// path avoids colliding with a real project, cleaned up on drop.
struct FakeCopilotChatProject {
    root: PathBuf,
}

impl FakeCopilotChatProject {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "devscribe-copilot-chat-test-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id(),
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }
}

impl Drop for FakeCopilotChatProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        // Mirrors `copilot_agent::copilot_sessions_dir`'s own (private)
        // path scheme — nothing public to call instead, and duplicating
        // one string-replace here is simpler than exposing a test-only hook.
        if let Some(data_dir) = dirs::data_dir() {
            let encoded = self.root.to_string_lossy().replace('/', "-");
            let _ = std::fs::remove_dir_all(data_dir.join("devscribe").join("copilot_sessions").join(encoded));
        }
    }
}

#[test]
fn chat_submit_persists_the_operator_message_for_the_copilot_provider() {
    let project = FakeCopilotChatProject::new("submit");
    let mut state = State { root: project.root.clone(), chat_provider: ChatProvider::Copilot, ..State::default() };
    state.chat_session_id = "s1".to_string();
    let (tx, _rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);
    state.chat.input = iced::widget::text_editor::Content::with_text("what does this do?");

    let _ = update(&mut state, Message::ChatSubmit);

    assert!(devscribe_core::copilot_agent::copilot_session_exists(&project.root, "s1"));
    let sessions = devscribe_core::copilot_agent::list_copilot_sessions(&project.root);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title, "what does this do?");
}

#[test]
fn chat_assistant_text_persists_the_finalized_reply_for_the_copilot_provider() {
    let project = FakeCopilotChatProject::new("assistant");
    let mut state = State { root: project.root.clone(), chat_provider: ChatProvider::Copilot, ..State::default() };
    state.chat_session_id = "s1".to_string();
    state.chat.messages.push(ChatMessage::Operator("hi".to_string()));

    let _ = update(&mut state, Message::Chat(ClaudeEvent::AssistantText("hello there".to_string())));

    let events = devscribe_core::copilot_agent::load_copilot_session_history(&project.root, "s1");
    assert_eq!(events.len(), 2);
    assert!(matches!(&events[0], ClaudeEvent::OperatorText(t) if t == "hi"));
    assert!(matches!(&events[1], ClaudeEvent::AssistantText(t) if t == "hello there"));
}

#[test]
fn chat_submit_does_not_persist_anything_for_the_claude_provider() {
    // `ChatProvider::Claude` persists its own transcripts via the `claude`
    // CLI — `persist_copilot_session` must stay a no-op for it, or a Claude
    // session would spuriously show up as a Copilot one too.
    let project = FakeCopilotChatProject::new("claude-no-op");
    let mut state = State { root: project.root.clone(), chat_provider: ChatProvider::Claude, ..State::default() };
    state.chat_session_id = "s1".to_string();
    let (tx, _rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);
    state.chat.input = iced::widget::text_editor::Content::with_text("hello");

    let _ = update(&mut state, Message::ChatSubmit);

    assert!(!devscribe_core::copilot_agent::copilot_session_exists(&project.root, "s1"));
}

#[test]
fn chat_set_permission_mode_updates_the_field() {
    let mut state = State::default();
    assert_eq!(state.chat_permission_mode, devscribe_core::claude_agent::PermissionMode::Manual, "sanity: the documented default");

    let _ = update(&mut state, Message::ChatSetPermissionMode(devscribe_core::claude_agent::PermissionMode::Plan));

    assert_eq!(state.chat_permission_mode, devscribe_core::claude_agent::PermissionMode::Plan);
}

#[test]
fn chat_set_provider_updates_the_field() {
    let mut state = State::default();
    assert_eq!(state.chat_provider, crate::state::ChatProvider::Claude, "sanity: the documented default");

    let _ = update(&mut state, Message::ChatSetProvider(crate::state::ChatProvider::Copilot));

    assert_eq!(state.chat_provider, crate::state::ChatProvider::Copilot);
}

#[test]
fn toggle_copilot_inline_flips_the_field_and_resets_status() {
    let mut state = State::default();
    assert!(!state.copilot_inline_enabled, "sanity: off by default — see Settings::default's own doc comment");

    let _ = update(&mut state, Message::ToggleCopilotInline);
    assert!(state.copilot_inline_enabled);
    assert!(matches!(state.copilot_completion_status, CopilotCompletionStatus::Starting));

    let _ = update(&mut state, Message::ToggleCopilotInline);
    assert!(!state.copilot_inline_enabled);
    assert!(matches!(state.copilot_completion_status, CopilotCompletionStatus::Disabled));
}

#[test]
fn chat_input_action_edits_the_draft_content() {
    use iced::widget::text_editor;

    let mut state = State::default();
    assert!(state.chat.input.is_empty());

    let _ = update(&mut state, Message::ChatInputAction(text_editor::Action::Edit(text_editor::Edit::Insert('h'))));
    let _ = update(&mut state, Message::ChatInputAction(text_editor::Action::Edit(text_editor::Edit::Insert('i'))));

    assert_eq!(state.chat.input.text(), "hi");
}

#[test]
fn chat_input_action_enter_inserts_a_newline_not_a_submit() {
    // Shift+Enter's actual key detection lives in `chat_panel::input_bar`'s
    // `key_binding` closure (a UI-layer concern, not reducer logic) — what
    // belongs here is confirming the reducer side does the right thing
    // once that closure decides a newline is wanted: `Edit::Enter` must
    // insert a line break, not be confused with `Message::ChatSubmit`.
    use iced::widget::text_editor;

    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel::<ClaudeCommand>(4);
    state.chat.sender = Some(tx);

    let _ = update(&mut state, Message::ChatInputAction(text_editor::Action::Edit(text_editor::Edit::Insert('a'))));
    let _ = update(&mut state, Message::ChatInputAction(text_editor::Action::Edit(text_editor::Edit::Enter)));
    let _ = update(&mut state, Message::ChatInputAction(text_editor::Action::Edit(text_editor::Edit::Insert('b'))));

    assert_eq!(state.chat.input.line_count(), 2);
    assert!(state.chat.messages.is_empty(), "inserting a newline must not submit anything");
    assert!(rx.try_recv().is_err(), "nothing should have been sent to the worker");
}

#[test]
fn an_edit_updates_find_immediately_and_the_rest_once_the_buffer_settles() {
    // The split that keeps typing responsive: find matches must track the
    // buffer keystroke by keystroke (their highlight sits on screen), while
    // the tree-sitter reparse and JSON reparse — 33 ms on an 850-line file
    // in a debug build — wait for `EDIT_SETTLE`. A regression in either
    // direction matters: matches going stale is a visible bug, and the
    // reparse creeping back onto the keystroke path is the freeze.
    let dir = std::env::temp_dir().join(format!("devscribe-resync-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("f.json");
    std::fs::write(&path, "{\"a\": 1}").unwrap();

    let mut editor = EditorState::new(Document::open(&path).unwrap(), path.clone());
    editor.find = Some(FindState { query: "a".into(), matches: Vec::new(), current: 0, ..FindState::default() });
    editor.refind();
    assert_eq!(editor.find.as_ref().unwrap().matches.len(), 1);
    assert!(editor.json.as_ref().unwrap().is_ok(), "sanity: valid JSON parses");
    assert!(!editor.highlights.is_empty(), "sanity: .json has a wired grammar");

    // Type a second "a" at the end: adds a find match, and breaks the JSON.
    editor.cursor = editor.document.line_col(editor.document.text().len_chars()).into();
    editor.insert_text("a");

    assert_eq!(
        editor.find.as_ref().unwrap().matches.len(),
        2,
        "find matches must be recomputed against the edited buffer immediately"
    );
    assert!(editor.needs_reparse, "the edit must have armed a deferred reparse");
    assert!(
        editor.json.as_ref().unwrap().is_ok(),
        "the JSON tree is deliberately still the pre-edit one until the buffer settles"
    );

    editor.reparse_now();
    assert!(!editor.needs_reparse);
    assert!(
        editor.json.as_ref().unwrap().is_err(),
        "settling must reparse against the edited buffer"
    );
    assert!(!editor.highlights.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn find_matches_stay_document_ordered_so_the_canvas_can_binary_search_them() {
    // `EditorCanvas::draw` narrows `find_matches` to the visible range with
    // `partition_point`, which is only correct while the list is sorted by
    // position. Nothing else enforces that, so pin it here.
    let mut editor = EditorState::new(
        Document::from_str("token a\nb token\ntoken token\n"),
        PathBuf::from("t.txt"),
    );
    editor.find = Some(FindState { query: "token".into(), matches: Vec::new(), current: 0, ..FindState::default() });
    editor.refind();

    let matches = &editor.find.as_ref().unwrap().matches;
    assert_eq!(matches.len(), 4);
    assert!(
        matches.windows(2).all(|w| w[0].start <= w[1].start && w[0].end <= w[1].end),
        "matches must be ascending in both start and end: {matches:?}"
    );
}

#[test]
fn toggle_find_reopens_with_the_last_query_when_nothing_is_selected() {
    let files = TempFiles::new("find-last-query");
    let root = files.a.parent().unwrap().to_path_buf();
    let mut state = state_with_project_open(root);
    open_or_focus_file(&mut state, files.a.clone());

    let _ = update(&mut state, Message::ToggleFind);
    let _ = update(&mut state, Message::FindQueryChanged("needle".to_string()));
    let _ = update(&mut state, Message::CloseFind);
    assert!(find_editor(&state, &files.a).unwrap().find.is_none());

    let _ = update(&mut state, Message::ToggleFind);
    assert_eq!(
        find_editor(&state, &files.a).unwrap().find.as_ref().unwrap().query,
        "needle",
        "reopening find with nothing selected should recall the last query, not start empty"
    );
}

#[test]
fn close_find_holds_the_current_scroll_position() {
    let files = TempFiles::new("close-find-scroll");
    let contents: String = (0..200).map(|i| format!("line{i}\n")).collect();
    std::fs::write(&files.a, &contents).unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    {
        let editor = find_editor_mut(&mut state, &files.a).unwrap();
        editor.viewport_width = 800.0;
        editor.viewport_height = 400.0;
        editor.scroll_offset = 500.0;
    }

    let _ = update(&mut state, Message::ToggleFind);
    let task = update(&mut state, Message::CloseFind);

    assert!(task.units() > 0, "closing find must re-pin the scroll rather than leaving it to iced");
    let editor = find_editor(&state, &files.a).unwrap();
    assert_eq!(editor.scroll_offset, 500.0, "closing find must not move the recorded scroll position");
    assert_eq!(editor.cursor, CursorPos::default(), "sanity: the cursor never moved off the top");
}

#[test]
fn toggle_find_prefers_the_active_selection_over_the_last_query() {
    let files = TempFiles::new("find-selection-over-last-query");
    let root = files.a.parent().unwrap().to_path_buf();
    let mut state = state_with_project_open(root);
    open_or_focus_file(&mut state, files.a.clone());
    state.last_find_query = "stale".to_string();

    let editor = find_editor_mut(&mut state, &files.a).unwrap();
    editor.document = Document::from_str("hello world\n");
    editor.cursor = CursorPos { line: 0, col: 5 };
    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });

    let _ = update(&mut state, Message::ToggleFind);
    assert_eq!(
        find_editor(&state, &files.a).unwrap().find.as_ref().unwrap().query,
        "hello",
        "an active selection must win over the remembered last query"
    );
}

#[test]
fn replace_current_drops_the_replaced_match_so_current_lands_on_the_next_one() {
    // Replacing the active match removes it from `find.matches` on the very
    // next `refind_with`, which shifts every later match's index down by
    // one — that's what should make `find.current` land on "the next match"
    // for free, with no separate advance step in `replace_current` itself.
    let mut editor = EditorState::new(Document::from_str("cat cat cat\n"), PathBuf::from("t.txt"));
    editor.find = Some(FindState {
        query: "cat".into(),
        replace_query: "dog".into(),
        matches: Vec::new(),
        current: 0,
        ..FindState::default()
    });
    editor.refind();
    assert_eq!(editor.find.as_ref().unwrap().matches.len(), 3);

    editor.replace_current();

    assert_eq!(editor.document.text().to_string(), "dog cat cat\n");
    let find = editor.find.as_ref().unwrap();
    assert_eq!(find.matches.len(), 2, "the replaced occurrence must drop out of the results");
    assert_eq!(find.current, 0, "index 0 now points at what used to be the second match");
}

#[test]
fn replace_current_is_a_noop_with_no_active_match() {
    let mut editor = EditorState::new(Document::from_str("cat\n"), PathBuf::from("t.txt"));
    editor.find = Some(FindState {
        query: "dog".into(),
        replace_query: "cat".into(),
        ..FindState::default()
    });
    editor.refind();
    assert!(editor.find.as_ref().unwrap().matches.is_empty());

    editor.replace_current();

    assert_eq!(editor.document.text().to_string(), "cat\n", "nothing to replace, buffer untouched");
}

#[test]
fn replace_all_replaces_every_match_as_a_single_undo_step() {
    let mut editor = EditorState::new(Document::from_str("cat cat cat\n"), PathBuf::from("t.txt"));
    editor.find = Some(FindState {
        query: "cat".into(),
        replace_query: "dog".into(),
        matches: Vec::new(),
        current: 0,
        ..FindState::default()
    });
    editor.refind();

    editor.replace_all();

    assert_eq!(editor.document.text().to_string(), "dog dog dog\n");
    assert!(editor.find.as_ref().unwrap().matches.is_empty(), "no more \"cat\" left to match");

    assert!(editor.undo(), "replace-all must undo in one step");
    assert_eq!(editor.document.text().to_string(), "cat cat cat\n");
}

#[test]
fn markdown_files_get_a_parsed_preview_and_other_files_do_not() {
    let md = EditorState::new(Document::from_str("# Title\n"), PathBuf::from("t.md"));
    assert!(md.markdown.is_some(), ".md files must get a parsed markdown::Content");

    let txt = EditorState::new(Document::from_str("# Title\n"), PathBuf::from("t.txt"));
    assert!(txt.markdown.is_none(), "a non-Markdown file must not get one, even with the same text");
}

#[test]
fn saving_a_markdown_file_in_edit_mode_stays_in_edit_mode() {
    let files = TempFiles::new("md-save-keeps-edit-mode");
    let md = files.a.parent().unwrap().join("notes.md");
    std::fs::write(&md, "# Title\n").unwrap();
    let mut state = state_with_project_open(files.a.parent().unwrap().to_path_buf());
    open_or_focus_file(&mut state, md.clone());

    let editor = find_editor_mut(&mut state, &md).unwrap();
    editor.markdown_text_mode = true;
    editor.cursor = editor.document.line_col(editor.document.text().len_chars()).into();
    editor.insert_text("More text.\n");
    let cursor_before = editor.cursor;
    let _ = save_current_file(&mut state);

    // The watcher then echoes our own write back as an external change.
    let _ = update(&mut state, Message::FilesChanged(vec![WatchEvent::Changed(md.clone())]));

    let editor = find_editor(&state, &md).unwrap();
    assert!(editor.markdown_text_mode, "saving must not flip a Markdown tab back to preview");
    assert_eq!(editor.cursor, cursor_before, "the save echo must not rebuild the editor and reset the cursor");
}

#[test]
fn external_change_to_a_markdown_file_keeps_its_view_mode() {
    let files = TempFiles::new("md-external-keeps-edit-mode");
    let md = files.a.parent().unwrap().join("notes.md");
    std::fs::write(&md, "# Title\n").unwrap();
    let mut state = state_with_project_open(files.a.parent().unwrap().to_path_buf());
    open_or_focus_file(&mut state, md.clone());
    find_editor_mut(&mut state, &md).unwrap().markdown_text_mode = true;

    std::fs::write(&md, "# Title\n\nChanged elsewhere.\n").unwrap();
    let _ = update(&mut state, Message::FilesChanged(vec![WatchEvent::Changed(md.clone())]));

    let editor = find_editor(&state, &md).unwrap();
    assert!(editor.document.text().to_string().contains("Changed elsewhere."), "a real external change must still reload");
    assert!(editor.markdown_text_mode, "reloading must keep the tab in edit mode");
}

#[test]
fn editing_a_markdown_buffer_reparses_the_preview_only_once_settled() {
    let mut editor = EditorState::new(Document::from_str("# Title\n"), PathBuf::from("t.md"));
    let before = editor.markdown.as_ref().unwrap().items().len();

    editor.cursor = editor.document.line_col(editor.document.text().len_chars()).into();
    editor.insert_text("\n\nAnother paragraph.\n");

    assert_eq!(
        editor.markdown.as_ref().unwrap().items().len(),
        before,
        "the preview is deliberately still the pre-edit one until the buffer settles"
    );

    editor.reparse_now();
    assert!(editor.markdown.as_ref().unwrap().items().len() > before, "settling must reparse the edited buffer");
}

#[test]
fn markdown_headings_are_extracted_in_order_with_deduped_slugs() {
    let text = "\
# Title

Intro paragraph.

## Setup

Setup text.

## Setup

Duplicate heading text.
";
    let editor = EditorState::new(Document::from_str(text), PathBuf::from("t.md"));

    let headings: Vec<(u8, &str, &str)> =
        editor.markdown_headings.iter().map(|h| (h.level, h.text.as_str(), h.slug.as_str())).collect();
    assert_eq!(
        headings,
        vec![(1, "Title", "title"), (2, "Setup", "setup"), (2, "Setup", "setup-1")],
        "duplicate heading text must get a de-duplicated slug, GitHub-anchor style"
    );

    let offsets: Vec<f32> = editor.markdown_headings.iter().map(|h| h.offset).collect();
    assert!(
        offsets.windows(2).all(|w| w[0] < w[1]),
        "headings must be offset in increasing, document order: {offsets:?}"
    );
    assert!(offsets.iter().all(|&o| (0.0..1.0).contains(&o)), "offsets must stay within [0, 1): {offsets:?}");
}

/// A scratch dir for `handle_markdown_link` tests, which (unlike
/// `TempFiles`) needs a nested directory so a `../`-relative link has
/// somewhere real to resolve against. Cleaned up on drop, same as
/// `TempFiles`.
struct TempMarkdownProject {
    dir: PathBuf,
}

impl TempMarkdownProject {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "devscribe-markdown-link-test-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id(),
        ));
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        Self { dir }
    }
}

impl Drop for TempMarkdownProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn markdown_link_click_resolves_a_relative_path_to_a_new_tab() {
    let project = TempMarkdownProject::new("relative");
    let guide = project.dir.join("docs").join("guide.md");
    let readme = project.dir.join("README.md");
    std::fs::write(&guide, "# Guide\n\nSee [readme](../README.md).\n").unwrap();
    std::fs::write(&readme, "# Readme\n").unwrap();

    let mut state = State { root: project.dir.clone(), ..State::default() };
    open_or_focus_file(&mut state, guide.clone());
    assert_eq!(state.open_tabs.len(), 1);

    let _task = handle_markdown_link(&mut state, Pane::Primary, "../README.md");

    assert_eq!(state.open_tabs.len(), 2, "a resolvable relative link opens a new tab instead of shelling out");
    assert_eq!(state.active_tab, Some(TabKey::File(readme.canonicalize().unwrap())));
}

#[test]
fn markdown_link_click_same_document_anchor_does_not_open_a_new_tab() {
    let project = TempMarkdownProject::new("anchor");
    let guide = project.dir.join("guide.md");
    std::fs::write(&guide, "# Guide\n\n## Conclusion\n\nThe end.\n").unwrap();

    let mut state = State { root: project.dir.clone(), ..State::default() };
    open_or_focus_file(&mut state, guide.clone());
    assert_eq!(state.open_tabs.len(), 1);

    let _task = handle_markdown_link(&mut state, Pane::Primary, "#conclusion");
    assert_eq!(state.open_tabs.len(), 1, "an in-document anchor must not open a new tab");
    assert_eq!(state.active_tab, Some(TabKey::File(guide.clone())));

    // An anchor matching nothing in the document is just as much a no-op.
    let _task = handle_markdown_link(&mut state, Pane::Primary, "#no-such-heading");
    assert_eq!(state.open_tabs.len(), 1);
}

#[test]
fn resolve_local_markdown_path_accepts_relative_files_and_rejects_schemes_and_missing_files() {
    let project = TempMarkdownProject::new("resolve");
    let image = project.dir.join("docs").join("cover.png");
    std::fs::write(&image, "not a real png, just bytes for path resolution").unwrap();
    let resolved = image.canonicalize().unwrap();

    assert_eq!(resolve_local_markdown_path(&project.dir.join("docs"), "cover.png"), Some(resolved.clone()));
    assert_eq!(resolve_local_markdown_path(&project.dir, "docs/cover.png"), Some(resolved));
    assert_eq!(
        resolve_local_markdown_path(&project.dir, "https://example.com/cover.png"),
        None,
        "a URL scheme must never resolve to a local file, however plausible-looking the path part"
    );
    assert_eq!(resolve_local_markdown_path(&project.dir, "docs/missing.png"), None, "a nonexistent file must not resolve");
}

#[test]
fn typing_defers_the_expensive_work_and_one_settle_covers_the_whole_burst() {
    // The freeze this guards: a tree-sitter reparse, a `HEAD` blob read and
    // a whole-file LSP `didChange` on *every* keystroke measured ~37 ms per
    // character on an 850-line file in a debug build. A burst of typing must
    // arm the timer once and leave exactly one path queued, not N.
    let files = TempFiles::new("settle");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());

    assert!(state.edit_settled_at.is_none(), "nothing pending before any edit");

    for _ in 0..5 {
        let _ = update(&mut state, Message::EditorInsertText { text: "x".into(), pane: Pane::Primary });
    }
    assert!(state.edit_settled_at.is_some(), "typing must arm the settle timer");
    assert_eq!(
        state.pending_edits,
        vec![files.a.clone()],
        "a burst on one file must queue that file once, not once per keystroke"
    );
    assert!(
        find_editor(&state, &files.a).unwrap().needs_reparse,
        "the reparse must still be pending, not already done"
    );

    // A tick before the buffer has settled must not fire.
    let _ = update(&mut state, Message::EditSettleTick);
    assert!(state.edit_settled_at.is_some(), "must not flush before EDIT_SETTLE elapses");

    state.edit_settled_at = Some(Instant::now() - EDIT_SETTLE);
    let _ = update(&mut state, Message::EditSettleTick);
    assert!(state.edit_settled_at.is_none(), "a settled buffer must flush");
    assert!(state.pending_edits.is_empty());
    assert!(!find_editor(&state, &files.a).unwrap().needs_reparse);
}

#[test]
fn saving_flushes_pending_work_so_the_diff_is_not_left_stale() {
    // Deferred work must never outlive the moment it matters. Save is one
    // such moment: the on-disk file changes, so a diff computed from the
    // pre-edit buffer would be wrong and would stay wrong.
    let files = TempFiles::new("settle-save");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let _ = update(&mut state, Message::EditorInsertText { text: "x".into(), pane: Pane::Primary });
    assert!(state.edit_settled_at.is_some());

    let _ = save_current_file(&mut state);
    assert!(state.edit_settled_at.is_none(), "save must flush the settle queue");
    assert!(state.pending_edits.is_empty());
}

#[test]
fn highlight_spans_slide_across_an_edit_instead_of_going_out_of_register() {
    // Between a keystroke and the deferred reparse, spans point into a
    // buffer that has moved. A typing burst never lets the debounce fire, so
    // without this shift the colouring of everything after the cursor would
    // drift further out of alignment with every character typed.
    let mut editor = EditorState::new(
        Document::from_str("let a = 1;
let b = 2;
"),
        PathBuf::from("t.rs"),
    );
    let second_line_byte = editor.document.text().line_to_byte(1);
    let before: Vec<_> = editor
        .highlights
        .iter()
        .filter(|s| s.start >= second_line_byte)
        .copied()
        .collect();
    assert!(!before.is_empty(), "sanity: the second line is highlighted");

    // Insert 3 chars at the very start of the buffer.
    editor.cursor = CursorPos { line: 0, col: 0 };
    editor.insert_text("xyz");

    let after: Vec<_> = editor
        .highlights
        .iter()
        .filter(|s| s.start >= second_line_byte + 3)
        .copied()
        .collect();
    assert_eq!(after.len(), before.len());
    for (b, a) in before.iter().zip(&after) {
        assert_eq!(a.start, b.start + 3, "every span past the edit shifts by the insert");
        assert_eq!(a.end, b.end + 3);
        assert_eq!(a.kind, b.kind);
    }

    // And a deletion pulls them back.
    editor.cursor = CursorPos { line: 0, col: 3 };
    for _ in 0..3 {
        editor.backspace();
    }
    let restored: Vec<_> = editor
        .highlights
        .iter()
        .filter(|s| s.start >= second_line_byte)
        .copied()
        .collect();
    assert_eq!(restored, before, "deleting what was typed must restore the offsets");
}

#[test]
fn breadcrumbs_do_not_touch_the_whole_buffer_on_every_cursor_move() {
    // The regression this guards against: `outline::breadcrumbs_at` reads
    // small ranges straight off the rope via `get_byte_slice`. Materializing
    // the whole buffer here — the mistake `resync_after_edit` was built to
    // stop making — would put a per-frame full-document allocation back on
    // the cursor-move path this whole feature runs on (every `view()`).
    let dir = std::env::temp_dir().join(format!("devscribe-breadcrumb-perf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.rs");
    // A large-ish file so a whole-buffer copy would show up in the timing,
    // not just be lost in noise.
    let body: String = (0..2000).map(|i| format!("fn f{i}() {{\n    let x = {i};\n}}\n")).collect();
    std::fs::write(&path, &body).unwrap();

    let mut editor = EditorState::new(Document::open(&path).unwrap(), path.clone());
    assert!(!editor.needs_reparse, "a fresh EditorState must already have parsed once");
    let last_line = editor.document.line_count() - 1;

    let start = Instant::now();
    for line in 0..last_line {
        editor.cursor = CursorPos { line, col: 4 };
        let _ = std::hint::black_box(editor.breadcrumbs());
    }
    let elapsed = start.elapsed();
    // Generous budget (a real whole-buffer copy here would run into
    // milliseconds per call on a file this size, i.e. seconds total) — this
    // is a regression tripwire, not a tight perf assertion.
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "computing breadcrumbs for every line took {elapsed:?} — looks like it's touching the whole buffer"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn breadcrumbs_go_empty_mid_edit_and_come_back_after_settling() {
    let dir = std::env::temp_dir().join(format!("devscribe-breadcrumb-settle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("f.rs");
    std::fs::write(&path, "fn settle_batch() {\n    let a = 1;\n}\n").unwrap();

    let mut editor = EditorState::new(Document::open(&path).unwrap(), path.clone());
    editor.cursor = CursorPos { line: 1, col: 4 };
    assert_eq!(
        editor.breadcrumbs().iter().map(|c| c.label.clone()).collect::<Vec<_>>(),
        vec!["settle_batch".to_string()],
        "sanity: breadcrumbs resolve before any edit"
    );

    editor.insert_text("x");
    assert!(editor.needs_reparse);
    assert!(
        editor.breadcrumbs().is_empty(),
        "must not show a breadcrumb computed against a tree the live cursor may have outrun"
    );

    editor.reparse_now();
    assert_eq!(
        editor.breadcrumbs().iter().map(|c| c.label.clone()).collect::<Vec<_>>(),
        vec!["settle_batch".to_string()],
        "must come back once the tree is back in sync"
    );
}

#[test]
fn sticky_scopes_at_line_only_shows_scopes_whose_definition_line_has_scrolled_past() {
    let dir = std::env::temp_dir().join(format!("devscribe-sticky-scroll-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("f.rs");
    std::fs::write(&path, "fn outer() {\n    let a = 1;\n    let b = 2;\n}\n").unwrap();
    let editor = EditorState::new(Document::open(&path).unwrap(), path.clone());

    assert!(
        editor.sticky_scopes_at_line(0).is_empty(),
        "line 0 is the function's own definition line, still visible on screen — nothing to pin above it"
    );
    let scopes = editor.sticky_scopes_at_line(2);
    assert_eq!(
        scopes.iter().map(|(header, _)| header.clone()).collect::<Vec<_>>(),
        vec!["fn outer()".to_string()],
        "line 2 has scrolled past the function's own opening line, so it should be pinned"
    );
    assert_eq!(scopes[0].1, 0, "the pinned header should point back at its own definition line");

    let _ = std::fs::remove_dir_all(&dir);
}

/// Builds an `EditorState` whose `diff`/`gutter_marks`/`hunks` are already
/// populated as if `recompute_diff_for` had run `old` against `new`'s text —
/// the diff view's "revert selected changes" tests don't need a real git
/// repo, just this derived state.
fn editor_with_diff(old: &str, new: &str, path: PathBuf) -> EditorState {
    let mut editor = EditorState::new(Document::from_str(new), path);
    let lines = devscribe_core::diff::diff_lines(old, new);
    let line_count = editor.document.line_count();
    editor.gutter_marks = Rc::new(devscribe_core::diff::gutter_marks(&lines, line_count));
    editor.hunks = Rc::new(devscribe_core::diff::hunks(&lines, line_count));
    editor.diff = DiffStatus::Changed(lines);
    editor
}

#[test]
fn revert_lines_reverts_every_target_as_a_single_undo_step() {
    let mut editor = editor_with_diff("a\nb\nc\nd\ne\n", "a\nx\nc\ny\ne\n", PathBuf::from("t.txt"));
    let targets: Vec<usize> = editor.hunks.iter().flat_map(|h| h.marks.iter().map(|(l, _)| *l)).collect();
    assert_eq!(targets.len(), 2, "sanity: two separate one-line replacements");

    assert!(editor.revert_lines(&targets));
    assert_eq!(editor.document.text().to_string(), "a\nb\nc\nd\ne\n");
    assert_eq!(editor.undo_stack.len(), 1, "a batch revert must be one undo step, not one per hunk");

    assert!(editor.undo());
    assert_eq!(editor.document.text().to_string(), "a\nx\nc\ny\ne\n", "undo should restore the pre-revert buffer in one step");
}

#[test]
fn word_at_returns_the_identifier_under_the_cursor() {
    let editor = EditorState::new(Document::from_str("let foo_bar = 1;\n"), PathBuf::from("t.rs"));
    assert_eq!(editor.word_at(0, 5), Some("foo_bar".to_string()), "middle of the word");
    assert_eq!(editor.word_at(0, 4), Some("foo_bar".to_string()), "leading edge");
    assert_eq!(editor.word_at(0, 10), Some("foo_bar".to_string()), "trailing edge");
}

#[test]
fn word_at_is_none_over_whitespace_or_punctuation() {
    let editor = EditorState::new(Document::from_str("let foo_bar = 1;\n"), PathBuf::from("t.rs"));
    assert_eq!(editor.word_at(0, 3), None, "the space after \"let\"");
    assert_eq!(editor.word_at(0, 12), None, "the \"=\" itself");
}

#[test]
fn word_occurrences_finds_every_reference_to_the_identifier_under_the_cursor() {
    let editor = EditorState::new(Document::from_str("let foo = 1;\nlet bar = foo + foo;\n"), PathBuf::from("t.rs"));
    // Cursor on the declaration's `foo` (chars 4..7 on line 0).
    let occurrences = editor.word_occurrences(0, 5);
    let text = editor.document.text();
    let words: Vec<String> = occurrences.iter().map(|&(s, e)| text.slice(s..e).to_string()).collect();
    assert_eq!(words, vec!["foo", "foo", "foo"], "the declaration plus both later reads");
}

#[test]
fn word_occurrences_does_not_match_a_longer_identifier_sharing_the_same_prefix() {
    let editor = EditorState::new(Document::from_str("let foo = 1;\nlet foobar = 2;\n"), PathBuf::from("t.rs"));
    let occurrences = editor.word_occurrences(0, 5);
    assert_eq!(occurrences.len(), 1, "foobar is a different identifier, not another occurrence of foo");
}

#[test]
fn word_occurrences_is_empty_when_the_cursor_is_not_on_an_identifier() {
    let editor = EditorState::new(Document::from_str("let foo = 1;\n"), PathBuf::from("t.rs"));
    assert_eq!(editor.word_occurrences(0, 3), Vec::new(), "the space after \"let\"");
}

#[test]
fn first_word_occurrence_finds_the_earliest_match_regardless_of_where_it_is_clicked() {
    let document = Document::from_str("let foo = 1;\nlet bar = foo + foo;\n");
    // Clicking any of the three usages should resolve to the same
    // declaration-site range (chars 4..7 on line 0).
    assert_eq!(first_word_occurrence(&document, "foo"), Some((4, 7)));
}

#[test]
fn first_word_occurrence_does_not_match_a_longer_identifier_sharing_the_same_prefix() {
    let document = Document::from_str("let foobar = 1;\nlet foo = 2;\n");
    // "foo" doesn't occur at all until line 1 — "foobar" on line 0 isn't a match.
    let (start, end) = first_word_occurrence(&document, "foo").unwrap();
    assert_eq!(document.line_col(start), (1, 4));
    assert_eq!(document.line_col(end), (1, 7));
}

#[test]
fn first_word_occurrence_is_none_for_a_word_that_never_occurs() {
    let document = Document::from_str("let foo = 1;\n");
    assert_eq!(first_word_occurrence(&document, "bar"), None);
}

#[test]
fn apply_text_edits_replaces_ranges_as_one_undo_step() {
    let mut editor = EditorState::new(Document::from_str("let foo = 1;\nlet bar = foo;\n"), PathBuf::from("t.rs"));
    // Renaming `foo` to `renamed` — two edits, same shape a `WorkspaceEdit`
    // for a two-usage local variable would carry.
    let edits = vec![
        lsp::TextEdit {
            range: lsp::Range { start: lsp::Position { line: 0, character: 4 }, end: lsp::Position { line: 0, character: 7 } },
            new_text: "renamed".to_string(),
        },
        lsp::TextEdit {
            range: lsp::Range { start: lsp::Position { line: 1, character: 10 }, end: lsp::Position { line: 1, character: 13 } },
            new_text: "renamed".to_string(),
        },
    ];
    assert!(editor.apply_text_edits(&edits));
    assert_eq!(editor.document.text().to_string(), "let renamed = 1;\nlet bar = renamed;\n");
    assert_eq!(editor.undo_stack.len(), 1, "every edit in one `WorkspaceEdit` must land as a single undo step");

    assert!(editor.undo());
    assert_eq!(editor.document.text().to_string(), "let foo = 1;\nlet bar = foo;\n");
}

#[test]
fn apply_text_edits_processes_descending_so_an_earlier_edit_does_not_shift_a_later_ones_offsets() {
    // Both edits are on the same line; applying the first (lower-column) one
    // first would shift where the second one's own pre-computed char offset
    // actually lands, corrupting it — same reasoning `revert_lines`'
    // descending-order test above exercises for line-level reverts.
    let mut editor = EditorState::new(Document::from_str("aa bb cc\n"), PathBuf::from("t.rs"));
    let edits = vec![
        lsp::TextEdit {
            range: lsp::Range { start: lsp::Position { line: 0, character: 0 }, end: lsp::Position { line: 0, character: 2 } },
            new_text: "xx".to_string(),
        },
        lsp::TextEdit {
            range: lsp::Range { start: lsp::Position { line: 0, character: 6 }, end: lsp::Position { line: 0, character: 8 } },
            new_text: "yy".to_string(),
        },
    ];
    assert!(editor.apply_text_edits(&edits));
    assert_eq!(editor.document.text().to_string(), "xx bb yy\n");
}

#[test]
fn apply_text_edits_is_a_noop_for_an_empty_list() {
    let mut editor = EditorState::new(Document::from_str("unchanged\n"), PathBuf::from("t.rs"));
    assert!(!editor.apply_text_edits(&[]));
    assert_eq!(editor.document.text().to_string(), "unchanged\n");
    assert!(editor.undo_stack.is_empty());
}

#[test]
fn revert_lines_processes_descending_so_an_earlier_target_does_not_shift_a_later_ones_line_number() {
    // A `RemovedAbove` revert re-inserts a line above its target, shifting
    // every line at or below it down by one. If targets were applied in
    // ascending order, reverting the first (lowest) target here would push
    // the second target's line number out from under it.
    let mut editor = editor_with_diff("a\nb\nc\nd\n", "a\nc\n", PathBuf::from("t.txt"));
    let targets: Vec<usize> = editor.hunks.iter().flat_map(|h| h.marks.iter().map(|(l, _)| *l)).collect();

    assert!(editor.revert_lines(&targets));
    assert_eq!(editor.document.text().to_string(), "a\nb\nc\nd\n");
}

#[test]
fn revert_lines_is_a_noop_for_targets_with_no_mark() {
    let mut editor = editor_with_diff("a\nb\n", "a\nx\n", PathBuf::from("t.txt"));
    assert!(!editor.revert_lines(&[5, 6]), "no such lines have a gutter mark");
    assert_eq!(editor.document.text().to_string(), "a\nx\n");
}

#[test]
fn toggle_diff_hunk_selected_flips_membership() {
    let files = TempFiles::new("diff-toggle");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    *find_editor_mut(&mut state, &files.a).unwrap() = editor_with_diff("a\n", "x\n", files.a.clone());
    let hunk_id = find_editor(&state, &files.a).unwrap().hunks[0].range.start;

    let _ = update(&mut state, Message::ToggleDiffHunkSelected { path: files.a.clone(), hunk_id });
    assert!(find_editor(&state, &files.a).unwrap().diff_selected_hunks.contains(&hunk_id));

    let _ = update(&mut state, Message::ToggleDiffHunkSelected { path: files.a.clone(), hunk_id });
    assert!(!find_editor(&state, &files.a).unwrap().diff_selected_hunks.contains(&hunk_id));
}

#[test]
fn confirm_revert_selected_hunks_reverts_only_the_checked_hunks() {
    let files = TempFiles::new("diff-revert-selected");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    *find_editor_mut(&mut state, &files.a).unwrap() =
        editor_with_diff("a\nb\nc\nd\ne\n", "a\nx\nc\ny\ne\n", files.a.clone());
    let path = files.a.clone();
    let first_hunk_id = find_editor(&state, &path).unwrap().hunks[0].range.start;

    let _ = update(&mut state, Message::ToggleDiffHunkSelected { path: path.clone(), hunk_id: first_hunk_id });
    let _ = update(&mut state, Message::PromptRevertSelectedHunks(path.clone()));
    assert!(find_editor(&state, &path).unwrap().pending_hunk_revert);

    let _ = update(&mut state, Message::ConfirmRevertSelectedHunks(path.clone()));

    let editor = find_editor(&state, &path).unwrap();
    assert!(!editor.pending_hunk_revert);
    assert!(editor.diff_selected_hunks.is_empty());
    assert_eq!(
        editor.document.text().to_string(),
        "a\nb\nc\ny\ne\n",
        "only the checked hunk (b -> x) should revert; the other (d -> y) stays"
    );
}

#[test]
fn cancel_revert_selected_hunks_leaves_the_buffer_and_selection_untouched() {
    let files = TempFiles::new("diff-revert-cancel");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    *find_editor_mut(&mut state, &files.a).unwrap() = editor_with_diff("a\nb\n", "a\nx\n", files.a.clone());
    let path = files.a.clone();
    let hunk_id = find_editor(&state, &path).unwrap().hunks[0].range.start;

    let _ = update(&mut state, Message::ToggleDiffHunkSelected { path: path.clone(), hunk_id });
    let _ = update(&mut state, Message::PromptRevertSelectedHunks(path.clone()));
    let _ = update(&mut state, Message::CancelRevertSelectedHunks(path.clone()));

    let editor = find_editor(&state, &path).unwrap();
    assert!(!editor.pending_hunk_revert);
    assert!(editor.diff_selected_hunks.contains(&hunk_id), "cancel must not clear the checked hunks, only the confirm step");
    assert_eq!(editor.document.text().to_string(), "a\nx\n");
}

/// A `State` primed as if a real project were open at `root` — `State::default()`
/// always builds with `welcome_open: true` in test builds (see `startup`'s
/// `#[cfg(test)]` doc), so session persistence tests flip these two fields
/// by hand afterward rather than going through the real project-loading
/// path.
fn state_with_project_open(root: PathBuf) -> State {
    let mut state = State::default();
    state.welcome_open = false;
    state.root = root;
    state
}

#[test]
fn capture_session_records_open_tabs_active_tab_and_cursor() {
    let files = TempFiles::new("capture");
    let mut state = state_with_project_open(files.a.parent().unwrap().to_path_buf());

    open_or_focus_file(&mut state, files.a.clone());
    find_editor_mut(&mut state, &files.a).unwrap().cursor = CursorPos { line: 0, col: 1 };
    open_or_focus_file(&mut state, files.b.clone());
    open_or_focus_diff(&mut state, files.a.clone());

    let session = capture_session(&state);
    assert_eq!(session.open_tabs.len(), 3);
    assert_eq!(session.open_tabs[0], session::SessionTab { path: files.a.clone(), is_diff: false, cursor_line: 0, cursor_col: 1, pinned: false });
    assert_eq!(session.open_tabs[1].path, files.b);
    assert!(!session.open_tabs[1].is_diff);
    assert_eq!(session.open_tabs[2], session::SessionTab { path: files.a.clone(), is_diff: true, cursor_line: 0, cursor_col: 0, pinned: false });
    assert_eq!(session.active_tab, Some(2), "the diff tab, opened last, should be active");
}

#[test]
fn capture_session_skips_untitled_buffers() {
    let files = TempFiles::new("capture-untitled");
    let mut state = state_with_project_open(files.a.parent().unwrap().to_path_buf());

    open_or_focus_file(&mut state, files.a.clone());
    begin_untitled_buffer(&mut state);

    let session = capture_session(&state);
    assert_eq!(session.open_tabs.len(), 1, "an untitled buffer has no disk identity to restore, so it must not be recorded");
    assert_eq!(session.open_tabs[0].path, files.a);
    assert_eq!(session.active_tab, None, "the active tab (untitled) isn't in open_tabs, so there's no index to record");
}

#[test]
fn restore_session_reopens_tabs_places_cursor_and_restores_layout() {
    let files = TempFiles::new("restore");
    let root = files.a.parent().unwrap().to_path_buf();
    session::save(
        &root,
        &session::Session {
            open_tabs: vec![
                session::SessionTab { path: files.a.clone(), is_diff: false, cursor_line: 0, cursor_col: 1, pinned: false },
                session::SessionTab { path: files.b.clone(), is_diff: false, cursor_line: 0, cursor_col: 0, pinned: false },
            ],
            active_tab: Some(1),
            sidebar_width: 400.0,
            split_primary_width: 640.0,
            sidebar_collapsed: true,
            collapsed_dirs: vec![root.join("target")],
            problems_panel_open: true,
            chat_mode: "Docked".to_string(),
            chat_tab_open: false,
            chat_tab_active: false,
            last_find_query: String::new(),
            task_command: String::new(),
        },
    );

    let mut state = state_with_project_open(root.clone());
    let session_id_before_restore = state.chat_session_id.clone();
    restore_session(&mut state);

    assert_eq!(state.open_tabs.len(), 2);
    assert_eq!(state.active_tab, Some(TabKey::File(files.b.clone())));
    assert_eq!(find_editor(&state, &files.a).unwrap().cursor, CursorPos { line: 0, col: 1 });
    assert_eq!(state.sidebar_width, 400.0);
    assert!(state.sidebar_collapsed);
    assert!(state.collapsed_dirs.contains(&root.join("target")));
    // CHANGES isn't part of the session: it always starts collapsed.
    assert!(!state.changes_panel_open);
    assert!(state.problems_panel_open);
    assert_eq!(state.chat_mode, ChatMode::Docked);
    assert_eq!(
        state.chat_session_id, session_id_before_restore,
        "the conversation itself must never resume across a restore — only its presentation does"
    );
}

#[test]
fn restore_session_reopens_the_chat_tab_and_makes_it_active() {
    let files = TempFiles::new("restore-chat-tab");
    let root = files.a.parent().unwrap().to_path_buf();
    session::save(
        &root,
        &session::Session {
            open_tabs: vec![session::SessionTab { path: files.a.clone(), is_diff: false, cursor_line: 0, cursor_col: 0, pinned: false }],
            active_tab: Some(0),
            sidebar_width: 300.0,
            split_primary_width: 640.0,
            sidebar_collapsed: false,
            collapsed_dirs: Vec::new(),
            problems_panel_open: false,
            chat_mode: "Closed".to_string(),
            chat_tab_open: true,
            chat_tab_active: true,
            last_find_query: String::new(),
            task_command: String::new(),
        },
    );

    let mut state = state_with_project_open(root);
    let session_id_before_restore = state.chat_session_id.clone();
    restore_session(&mut state);

    assert!(state.chat_tab_open);
    assert_eq!(state.active_tab, Some(TabKey::Chat), "the chat tab was active at save time, so it must win over the last-opened file tab");
    assert_eq!(
        state.chat_session_id, session_id_before_restore,
        "reopening the chat tab on restore must start a new conversation, not resume the old one"
    );
}

#[test]
fn capture_session_records_chat_presentation() {
    let files = TempFiles::new("capture-chat");
    let mut state = state_with_project_open(files.a.parent().unwrap().to_path_buf());
    state.chat_tab_open = true;
    state.chat_mode = ChatMode::Closed;
    state.active_tab = Some(TabKey::Chat);

    let session = capture_session(&state);
    assert_eq!(session.chat_mode, "Closed");
    assert!(session.chat_tab_open);
    assert!(session.chat_tab_active);
    assert_eq!(session.active_tab, None, "TabKey::Chat has no backing OpenTab entry to index");
}

#[test]
fn restore_session_is_a_noop_when_nothing_was_ever_saved() {
    let files = TempFiles::new("restore-fresh");
    let root = files.a.parent().unwrap().to_path_buf();

    let mut state = state_with_project_open(root);
    let sidebar_width_before = state.sidebar_width;
    restore_session(&mut state);

    assert!(state.open_tabs.is_empty(), "nothing was ever saved for this root, so no tabs should open");
    assert_eq!(state.sidebar_width, sidebar_width_before, "must leave the fresh-snapshot default in place, not an unclamped 0.0");
}

#[test]
fn restore_session_clamps_a_cursor_past_the_files_current_end() {
    let files = TempFiles::new("restore-clamp");
    let root = files.a.parent().unwrap().to_path_buf();
    session::save(
        &root,
        &session::Session {
            open_tabs: vec![session::SessionTab { path: files.a.clone(), is_diff: false, cursor_line: 50, cursor_col: 50, pinned: false }],
            active_tab: Some(0),
            sidebar_width: 300.0,
            split_primary_width: 640.0,
            sidebar_collapsed: false,
            collapsed_dirs: Vec::new(),
            problems_panel_open: false,
            chat_mode: String::new(),
            chat_tab_open: false,
            chat_tab_active: false,
            last_find_query: String::new(),
            task_command: String::new(),
        },
    );

    let mut state = state_with_project_open(root);
    restore_session(&mut state);

    let cursor = find_editor(&state, &files.a).unwrap().cursor;
    assert_eq!(cursor.line, 0, "a.txt is a single line, so line 50 must clamp down to the last real line");
    assert!(cursor.col <= 1, "a.txt's only line is one char (\"a\"), so col must clamp down to it");
}

#[test]
fn open_and_close_a_tab_round_trips_through_the_real_session_file() {
    let files = TempFiles::new("round-trip");
    let root = files.a.parent().unwrap().to_path_buf();
    let mut state = state_with_project_open(root.clone());

    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());

    let mut reopened = state_with_project_open(root);
    restore_session(&mut reopened);
    assert_eq!(reopened.open_tabs.len(), 2, "both real message-driven opens must have persisted, not just the direct capture_session call");
    assert_eq!(reopened.active_tab, Some(TabKey::File(files.b.clone())));
}

#[test]
fn the_caret_can_cross_a_crlf_line_ending_in_both_directions() {
    // `Document::open` reads files verbatim, so CRLF buffers are ordinary.
    // `line_len_chars` excludes both terminator chars, which means
    // `char_index` clamps the position between `\r` and `\n` straight back
    // onto the `\r` — so a naive `idx + 1` landed there and then bounced off
    // it forever, leaving the caret unable to leave the line at all.
    let mut editor = EditorState::new(Document::from_str("ab\r\ncd"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 2 };

    editor.move_cursor(Direction::Right, false);
    assert_eq!(editor.cursor, CursorPos { line: 1, col: 0 }, "Right at end-of-line must reach the next line, not stall inside the \\r\\n");

    editor.move_cursor(Direction::Left, false);
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 2 }, "and Left must come straight back, not stall either");
}

#[test]
fn word_right_lands_on_the_next_words_own_end_skipping_trailing_space() {
    let mut editor = EditorState::new(Document::from_str("foo  bar.baz"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 0 };

    editor.move_cursor(Direction::WordRight, false);
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 5 }, "past `foo` and the run of spaces after it, to the start of `bar`");

    editor.move_cursor(Direction::WordRight, false);
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 8 }, "stops at the `.` boundary rather than treating `bar.baz` as one word");

    editor.move_cursor(Direction::WordRight, false);
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 9 }, "a punctuation run (`.`) is its own word too");

    editor.move_cursor(Direction::WordRight, false);
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 12 }, "and finally to the end of `baz`");
}

#[test]
fn word_left_is_word_rights_own_inverse_and_crosses_line_boundaries() {
    let mut editor = EditorState::new(Document::from_str("foo\nbar"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 1, col: 0 };

    editor.move_cursor(Direction::WordLeft, false);
    assert_eq!(
        editor.cursor,
        CursorPos { line: 0, col: 0 },
        "Left at column 0 should cross the newline to the previous line's own last word, same as most editors"
    );
}

#[test]
fn shift_word_right_extends_the_selection_one_word_at_a_time() {
    let mut editor = EditorState::new(Document::from_str("foo bar"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 0 };

    editor.move_cursor(Direction::WordRight, true);
    assert_eq!(editor.selection(), Some((0, 4)), "Shift+word-right should select rather than just move");
}

#[test]
fn backspace_at_a_crlf_line_start_takes_the_whole_terminator() {
    // Deleting only the `\n` would leave an orphaned `\r` behind as a stray
    // char on the joined line.
    let mut editor = EditorState::new(Document::from_str("ab\r\ncd"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 1, col: 0 };

    assert!(editor.backspace());
    assert_eq!(editor.document.text().to_string(), "abcd");
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn up_and_down_keep_a_goal_column_across_a_short_line() {
    let mut editor = EditorState::new(
        Document::from_str("aaaaaaaa\nbb\ncccccccc\n"),
        PathBuf::from("t.txt"),
    );
    editor.cursor = CursorPos { line: 0, col: 6 };

    editor.move_cursor(Direction::Down, false);
    assert_eq!(editor.cursor, CursorPos { line: 1, col: 2 }, "the short line clamps the column, as it must");

    editor.move_cursor(Direction::Down, false);
    assert_eq!(
        editor.cursor,
        CursorPos { line: 2, col: 6 },
        "passing through a short line must not truncate the column for good — the caret walked diagonally down the file without this"
    );

    // A horizontal move is the user picking a new column, so the next
    // vertical run re-seeds from there rather than resurrecting the old goal.
    editor.move_cursor(Direction::Left, false);
    editor.move_cursor(Direction::Up, false);
    editor.move_cursor(Direction::Up, false);
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 5 }, "Left reset the goal column to 5, not the stale 6");
}

#[test]
fn a_backspace_with_nothing_to_delete_leaves_the_undo_history_alone() {
    // `record_undo_boundary` unconditionally clears the redo stack, so
    // running it before the "is there anything to delete?" check meant an
    // inert keystroke silently threw away a pending redo.
    let mut editor = EditorState::new(Document::from_str("abc"), PathBuf::from("t.txt"));
    editor.insert_text("x");
    assert!(editor.undo());
    assert_eq!(editor.document.text().to_string(), "abc");
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 0 }, "sanity: undo put the caret back at the buffer start");

    assert!(!editor.backspace(), "there is nothing before the first char to delete");
    assert_eq!(editor.redo_stack.len(), 1, "the inert Backspace must not have discarded the redo");
    assert!(editor.redo());
    assert_eq!(editor.document.text().to_string(), "xabc");
}

#[test]
fn undoing_past_a_save_marks_the_buffer_dirty_again() {
    // An `UndoSnapshot` carries the `dirty` flag its `Document` clone had
    // when it was taken. For any snapshot predating a save that flag is
    // `false`, so restoring it verbatim claimed a buffer matching nothing on
    // disk was unmodified — no modified dot, and nothing to warn on close.
    let files = TempFiles::new("undo-dirty");
    let mut editor = EditorState::new(Document::open(&files.a).unwrap(), files.a.clone());

    // Two-char inserts so each is its own undo step (a single char coalesces).
    editor.insert_text("hi");
    editor.save().unwrap();
    assert!(!editor.document.is_dirty(), "sanity: a fresh save is clean");

    editor.insert_text("yo");
    assert!(editor.document.is_dirty());

    assert!(editor.undo());
    assert_eq!(editor.document.text().to_string(), "hia");
    assert!(!editor.document.is_dirty(), "undone back to exactly the saved revision — genuinely clean again");

    assert!(editor.undo());
    assert_eq!(editor.document.text().to_string(), "a");
    assert!(
        editor.document.is_dirty(),
        "undone *past* the save point: the buffer no longer matches the file on disk and must say so"
    );
}

#[test]
fn enter_carries_over_the_current_lines_indentation() {
    let mut editor = EditorState::new(Document::from_str("    let a = 1;"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 14 }; // end of the line

    editor.insert_text("\n");

    assert_eq!(editor.document.text().to_string(), "    let a = 1;\n    ");
    assert_eq!(editor.cursor, CursorPos { line: 1, col: 4 }, "the caret must land after the copied indent, not at column 0");
}

#[test]
fn enter_inside_the_indent_only_copies_up_to_the_cursor() {
    // Pressing Enter with the caret still inside the leading whitespace (not
    // yet at the first real char) must not grab whitespace the split is
    // about to move onto the new line on its own.
    let mut editor = EditorState::new(Document::from_str("    let a = 1;"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 2 };

    editor.insert_text("\n");

    // 2 copied spaces before the break, then the original line's own
    // untouched 2 remaining leading spaces after it — 4 total, not merged.
    assert_eq!(editor.document.text().to_string(), "  \n    let a = 1;");
}

#[test]
fn smart_enter_indents_one_level_deeper_after_an_opening_brace() {
    let mut editor = EditorState::new(Document::from_str("fn f() {"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 8 };

    editor.insert_newline_smart(4);

    assert_eq!(editor.document.text().to_string(), "fn f() {\n    ");
    assert_eq!(editor.cursor, CursorPos { line: 1, col: 4 });
}

#[test]
fn smart_enter_splits_a_bracket_pair_typed_together() {
    // `{}` with the caret sitting between them (as auto-pairing leaves it) —
    // Enter must not just indent once and leave `}` dangling a level deep;
    // it should land the closer back at the opener's own indent.
    let mut editor = EditorState::new(Document::from_str("fn f() {}"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 8 };

    editor.insert_newline_smart(4);

    assert_eq!(editor.document.text().to_string(), "fn f() {\n    \n}");
    assert_eq!(editor.cursor, CursorPos { line: 1, col: 4 }, "caret lands on the deeper-indented middle line");
}

#[test]
fn smart_enter_indents_after_a_python_colon() {
    let mut editor = EditorState::new(Document::from_str("if x:"), PathBuf::from("t.py"));
    editor.cursor = CursorPos { line: 0, col: 5 };

    editor.insert_newline_smart(4);

    assert_eq!(editor.document.text().to_string(), "if x:\n    ");
}

#[test]
fn smart_enter_does_not_treat_a_rust_colon_as_a_block_opener() {
    // A trailing `:` only means "indent deeper" in Python — the same shape
    // in a Rust buffer must not trigger it.
    let mut editor = EditorState::new(Document::from_str("let x:"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 6 };

    editor.insert_newline_smart(4);

    assert_eq!(editor.document.text().to_string(), "let x:\n");
}

#[test]
fn smart_enter_on_an_ordinary_line_just_carries_over_indent() {
    let mut editor = EditorState::new(Document::from_str("    let a = 1;"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 14 };

    editor.insert_newline_smart(4);

    assert_eq!(editor.document.text().to_string(), "    let a = 1;\n    ");
}

#[test]
fn typing_a_lone_closing_brace_dedents_to_match_its_opener() {
    // As if `{` + Enter had just landed the caret one level deeper than
    // `fn f() {`'s own indent (column 4) — typing `}` there should snap
    // back to column 0, matching the opener's line, not stay at column 4.
    let mut editor = EditorState::new(Document::from_str("fn f() {\n    "), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 1, col: 4 };

    editor.type_char('}');

    assert_eq!(editor.document.text().to_string(), "fn f() {\n}");
    assert_eq!(editor.cursor, CursorPos { line: 1, col: 1 });
}

#[test]
fn typing_a_closing_bracket_mid_expression_does_not_dedent() {
    // `}` here is closing a call's arguments, not standing alone as the
    // first thing on its line — smart-dedent must leave it alone.
    let mut editor = EditorState::new(Document::from_str("    foo(a"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 9 };

    editor.type_char(')');

    assert_eq!(editor.document.text().to_string(), "    foo(a)");
}

#[test]
fn organize_imports_sorts_a_contiguous_run_of_rust_use_lines() {
    let mut editor = EditorState::new(
        Document::from_str("use std::io;\nuse std::collections::HashMap;\nuse crate::foo;\n\nfn main() {}\n"),
        PathBuf::from("t.rs"),
    );

    assert!(editor.organize_imports());

    assert_eq!(
        editor.document.text().to_string(),
        "use crate::foo;\nuse std::collections::HashMap;\nuse std::io;\n\nfn main() {}\n"
    );
}

#[test]
fn organize_imports_sorts_python_import_and_from_lines_and_dedupes() {
    let mut editor = EditorState::new(
        Document::from_str("import sys\nfrom os import path\nimport os\nimport os\n"),
        PathBuf::from("t.py"),
    );

    assert!(editor.organize_imports());

    assert_eq!(editor.document.text().to_string(), "from os import path\nimport os\nimport sys\n");
}

#[test]
fn organize_imports_keeps_blank_separated_groups_independent() {
    // Two groups, already each internally sorted but in the "wrong" overall
    // order relative to each other — a global sort across the blank line
    // would merge them; each group must instead stay exactly where it is.
    let mut editor = EditorState::new(
        Document::from_str("use zeta::a;\n\nuse alpha::b;\n"),
        PathBuf::from("t.rs"),
    );

    assert!(!editor.organize_imports(), "each group is already sorted on its own, so nothing should change");
    assert_eq!(editor.document.text().to_string(), "use zeta::a;\n\nuse alpha::b;\n");
}

#[test]
fn organize_imports_is_a_no_op_for_a_language_with_no_import_syntax() {
    let mut editor = EditorState::new(Document::from_str("{\"b\": 1, \"a\": 2}"), PathBuf::from("t.json"));
    assert!(!editor.organize_imports());
}

#[test]
fn remove_unused_imports_deletes_only_lines_flagged_and_shaped_like_an_import() {
    let mut editor = EditorState::new(
        Document::from_str("use std::io;\nuse std::fmt;\n\nfn main() {}\n"),
        PathBuf::from("t.rs"),
    );
    editor.diagnostics = std::rc::Rc::new(vec![
        EditorDiagnostic {
            start: CursorPos { line: 1, col: 0 },
            end: CursorPos { line: 1, col: 13 },
            severity: lsp::DiagnosticSeverity::WARNING,
            message: "unused import: `std::fmt`".to_string(),
        },
        // Same wording, but on a line that isn't actually an import — must
        // not be deleted just because the message alone looks like a match.
        EditorDiagnostic {
            start: CursorPos { line: 3, col: 0 },
            end: CursorPos { line: 3, col: 1 },
            severity: lsp::DiagnosticSeverity::WARNING,
            message: "unused import: `std::fmt`".to_string(),
        },
    ]);

    assert!(editor.remove_unused_imports());

    assert_eq!(editor.document.text().to_string(), "use std::io;\n\nfn main() {}\n");
}

#[test]
fn remove_unused_imports_is_a_no_op_when_nothing_matches() {
    let mut editor = EditorState::new(Document::from_str("use std::io;\n"), PathBuf::from("t.rs"));
    assert!(!editor.remove_unused_imports());
}

#[test]
fn convert_inlay_hints_maps_utf16_columns_and_sorts_by_position() {
    let document = Document::from_str("let x = 1;\nlet y = 2;\n");
    let hints = vec![
        lsp::InlayHintEntry { line: 1, character: 5, text: ": i32".to_string() },
        lsp::InlayHintEntry { line: 0, character: 5, text: ": i32".to_string() },
    ];

    let converted = convert_inlay_hints(&document, hints);

    assert_eq!(converted.len(), 2);
    assert_eq!((converted[0].line, converted[0].col), (0, 5), "sorted into document order");
    assert_eq!((converted[1].line, converted[1].col), (1, 5));
    assert_eq!(converted[0].text, ": i32");
}

#[test]
fn tab_block_indents_a_multi_line_selection_instead_of_replacing_it() {
    let mut editor = EditorState::new(Document::from_str("a\nb\nc\n"), PathBuf::from("t.txt"));
    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });
    editor.cursor = CursorPos { line: 2, col: 0 };

    editor.indent(4);

    assert_eq!(
        editor.document.text().to_string(),
        "    a\n    b\nc\n",
        "every line the selection touches gets indented; the selected text itself must survive, not get replaced by four spaces"
    );
}

#[test]
fn tab_indents_rather_than_replaces_even_a_single_line_selection() {
    // Any active selection indents, even one that never crosses a line
    // break — losing selected text to a Tab press would be surprising
    // regardless of how many lines it spans.
    let mut editor = EditorState::new(Document::from_str("abc"), PathBuf::from("t.txt"));
    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });
    editor.cursor = CursorPos { line: 0, col: 3 };

    editor.indent(4);

    assert_eq!(editor.document.text().to_string(), "    abc");
}

#[test]
fn tab_with_no_selection_inserts_four_spaces_at_the_cursor() {
    let mut editor = EditorState::new(Document::from_str("ab"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 1 };

    editor.indent(4);

    assert_eq!(editor.document.text().to_string(), "a    b");
}

#[test]
fn tab_with_no_selection_honors_a_custom_tab_size() {
    let mut editor = EditorState::new(Document::from_str("ab"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 1 };

    editor.indent(2);

    assert_eq!(editor.document.text().to_string(), "a  b");
}

#[test]
fn shift_tab_dedents_by_a_custom_tab_size_but_never_more_than_that() {
    let mut editor = EditorState::new(Document::from_str("      a\n"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 0 };

    assert!(editor.dedent(2));

    assert_eq!(editor.document.text().to_string(), "    a\n", "only two of the six leading spaces should be removed");
}

#[test]
fn shift_tab_dedents_every_selected_line_by_one_level() {
    let mut editor = EditorState::new(Document::from_str("    a\n  b\nc\n"), PathBuf::from("t.txt"));
    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });
    editor.cursor = CursorPos { line: 2, col: 0 };

    assert!(editor.dedent(4));
    assert_eq!(
        editor.document.text().to_string(),
        "a\nb\nc\n",
        "each line loses up to one indent level (4 spaces or a tab), never more"
    );
}

#[test]
fn shift_tab_on_lines_with_no_leading_whitespace_is_a_no_op() {
    let mut editor = EditorState::new(Document::from_str("abc"), PathBuf::from("t.txt"));
    editor.insert_text("x");
    assert!(editor.undo());

    assert!(!editor.dedent(4), "nothing to remove");
    assert_eq!(editor.redo_stack.len(), 1, "an inert Shift+Tab must not have discarded the pending redo");
}

#[test]
fn ctrl_slash_comments_then_uncomments_a_block() {
    // `col: 999` on each end just means "end of that line" — `char_index`
    // clamps it, so the exact line length doesn't need recomputing after the
    // first toggle changes it.
    let mut editor = EditorState::new(Document::from_str("let a = 1;\nlet b = 2;\n"), PathBuf::from("t.rs"));
    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });
    editor.cursor = CursorPos { line: 1, col: 999 };

    assert!(editor.toggle_comment());
    assert_eq!(editor.document.text().to_string(), "// let a = 1;\n// let b = 2;\n");

    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });
    editor.cursor = CursorPos { line: 1, col: 999 };
    assert!(editor.toggle_comment());
    assert_eq!(
        editor.document.text().to_string(),
        "let a = 1;\nlet b = 2;\n",
        "toggling an already-commented block must remove exactly what was added"
    );
}

#[test]
fn ctrl_slash_on_a_mixed_block_comments_only_the_uncommented_lines() {
    let mut editor = EditorState::new(
        Document::from_str("// already\nnot yet\n"),
        PathBuf::from("t.rs"),
    );
    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });
    editor.cursor = CursorPos { line: 1, col: 999 };

    assert!(editor.toggle_comment());
    assert_eq!(
        editor.document.text().to_string(),
        "// already\n// not yet\n",
        "a mixed block converges to fully commented, without doubling up the line that already had a marker"
    );
}

#[test]
fn ctrl_slash_does_nothing_for_a_language_with_no_comment_syntax() {
    let mut editor = EditorState::new(Document::from_str("{}"), PathBuf::from("t.json"));
    assert!(!editor.toggle_comment());
    assert_eq!(editor.document.text().to_string(), "{}");
}

#[test]
fn palette_colon_query_offers_a_go_to_line_entry_and_running_it_moves_the_cursor() {
    let files = TempFiles::new("goto-line");
    std::fs::write(&files.a, "one\ntwo\nthree\nfour\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());

    state.palette_query = ":3".to_string();
    let entries = filtered_palette_entries(&state);
    assert_eq!(entries.len(), 1, "a `:N` query must offer exactly the one synthetic entry, not fall through to substring filtering");
    assert_eq!(entries[0].label, "Go to line 3");

    let _ = run_palette_action(&mut state, entries[0].action.clone());
    let editor = find_editor(&state, &files.a).unwrap();
    assert_eq!(editor.cursor, CursorPos { line: 2, col: 0 }, "line 3 is index 2");
}

#[test]
fn palette_colon_query_clamps_past_the_last_line() {
    let files = TempFiles::new("goto-line-clamp");
    std::fs::write(&files.a, "one\ntwo\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());

    let _ = run_palette_action(&mut state, PaletteAction::GoToLine(999));
    let editor = find_editor(&state, &files.a).unwrap();
    // `document.line_count()` counts the trailing empty line a file ending in
    // `\n` has, same as `move_cursor`'s own Down-arrow bound does — line
    // index 2 (not 1) is genuinely the last line this document has.
    assert_eq!(editor.cursor, CursorPos { line: 2, col: 0 }, "clamped to the document's actual last line, not left past its end");
}

#[test]
fn palette_colon_query_is_empty_with_no_file_open() {
    let mut state = State::default();
    state.palette_query = ":1".to_string();
    assert!(
        filtered_palette_entries(&state).is_empty(),
        "nothing to jump to without an active file tab"
    );
}

#[test]
fn typing_an_opening_bracket_with_no_selection_pairs_it() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.rs"));

    editor.type_char('(');

    assert_eq!(editor.document.text().to_string(), "()");
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 1 }, "the caret must land between the two halves");
}

#[test]
fn typing_a_quote_with_no_selection_pairs_it_too() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.rs"));

    editor.type_char('"');

    assert_eq!(editor.document.text().to_string(), "\"\"");
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 1 });
}

#[test]
fn typing_the_closer_right_before_its_auto_inserted_partner_skips_over_it() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.rs"));
    editor.type_char('(');
    assert_eq!(editor.document.text().to_string(), "()");

    editor.type_char(')');

    assert_eq!(
        editor.document.text().to_string(),
        "()",
        "typing the closer must not insert a second one"
    );
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 2 }, "the caret steps past the existing closer instead");
}

#[test]
fn typing_a_quote_right_before_its_own_auto_inserted_partner_skips_over_it() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.rs"));
    editor.type_char('"');

    editor.type_char('"');

    assert_eq!(editor.document.text().to_string(), "\"\"");
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn typing_a_closer_with_no_matching_partner_nearby_inserts_it_literally() {
    let mut editor = EditorState::new(Document::from_str("abc"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 3 };

    editor.type_char(')');

    assert_eq!(editor.document.text().to_string(), "abc)");
}

#[test]
fn typing_an_opener_with_an_active_selection_wraps_it_instead_of_pairing() {
    let mut editor = EditorState::new(Document::from_str("hello"), PathBuf::from("t.rs"));
    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });
    editor.cursor = CursorPos { line: 0, col: 5 };

    editor.type_char('(');

    assert_eq!(editor.document.text().to_string(), "(hello)");
    assert_eq!(
        editor.selection(),
        Some((1, 6)),
        "the original text stays selected — wrapped, not replaced or deselected"
    );
}

#[test]
fn wrapping_a_multi_line_selection_still_lands_the_closer_at_the_right_end() {
    let mut editor = EditorState::new(Document::from_str("a\nbc\n"), PathBuf::from("t.rs"));
    editor.selection_anchor = Some(CursorPos { line: 0, col: 0 });
    editor.cursor = CursorPos { line: 1, col: 2 };

    editor.type_char('{');

    assert_eq!(editor.document.text().to_string(), "{a\nbc}\n");
}

#[test]
fn typing_an_ordinary_character_is_unaffected_by_auto_pairing() {
    let mut editor = EditorState::new(Document::from_str("ab"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 1 };

    editor.type_char('x');

    assert_eq!(editor.document.text().to_string(), "axb");
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn max_line_chars_grows_as_a_line_grows() {
    let mut editor = EditorState::new(Document::from_str("ab\nc\n"), PathBuf::from("t.txt"));
    assert_eq!(editor.max_line_chars(), 2, "sanity: starts at the longest existing line");

    editor.cursor = CursorPos { line: 1, col: 1 };
    editor.insert_text("hello");

    assert_eq!(editor.max_line_chars(), 6, "typing a longer line must grow the tracked max immediately, not wait for settle");
}

#[test]
fn max_line_chars_is_capped_even_for_a_pathologically_long_line() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.txt"));
    editor.insert_text(&"x".repeat(5000));

    assert_eq!(
        editor.max_line_chars(),
        MAX_RENDERED_LINE_CHARS,
        "the canvas must never be sized to fit a whole minified-bundle-style line verbatim"
    );
}

#[test]
fn max_line_chars_shrinks_back_once_the_longest_line_is_deleted_and_reparsed() {
    let mut editor = EditorState::new(Document::from_str("short\nreally long line here\n"), PathBuf::from("t.txt"));
    assert_eq!(editor.max_line_chars(), 21);

    // Delete the whole second (longest) line.
    editor.cursor = CursorPos { line: 1, col: 0 };
    let range = editor.document.line_char_range_with_terminator(1);
    editor.document.remove(range);
    editor.resync_after_edit();
    assert_eq!(
        editor.max_line_chars(),
        21,
        "grow-only tracking must not shrink immediately — it's stale until the next reparse, by design"
    );

    editor.reparse_now();
    assert_eq!(editor.max_line_chars(), 5, "a full reparse must correct the stale, now-too-large cached max");
}

#[test]
fn undo_immediately_corrects_max_line_chars_without_waiting_for_settle() {
    let mut editor = EditorState::new(Document::from_str("ab"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 2 };
    editor.insert_text(&"x".repeat(20));
    assert_eq!(editor.max_line_chars(), 22);

    assert!(editor.undo());

    assert_eq!(
        editor.max_line_chars(),
        2,
        "undo/redo are discrete, infrequent actions — they recompute immediately rather than waiting for the settle debounce"
    );
}

#[test]
fn typing_past_the_right_edge_of_a_narrow_viewport_scrolls_right() {
    let files = TempFiles::new("hscroll-right");
    std::fs::write(&files.a, "").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    find_editor_mut(&mut state, &files.a).unwrap().viewport_width = 100.0;

    for _ in 0..20 {
        let _ = update(&mut state, Message::EditorTypeChar { ch: 'x', pane: Pane::Primary });
    }

    let editor = find_editor(&state, &files.a).unwrap();
    assert!(editor.scroll_offset_x > 0.0, "typing past a 100px-wide viewport must scroll right to keep the caret visible");
}

#[test]
fn moving_back_to_column_zero_resets_horizontal_scroll_to_show_the_gutter_again() {
    let files = TempFiles::new("hscroll-home");
    std::fs::write(&files.a, "x".repeat(60)).unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    {
        let editor = find_editor_mut(&mut state, &files.a).unwrap();
        editor.viewport_width = 100.0;
        editor.cursor = CursorPos { line: 0, col: 60 };
    }
    let _ = update(&mut state, Message::EditorMove { dir: Direction::LineEnd, extend: false, pane: Pane::Primary });
    assert!(
        find_editor(&state, &files.a).unwrap().scroll_offset_x > 0.0,
        "sanity: starting scrolled right"
    );

    let _ = update(&mut state, Message::EditorMove { dir: Direction::LineStart, extend: false, pane: Pane::Primary });

    assert_eq!(
        find_editor(&state, &files.a).unwrap().scroll_offset_x,
        0.0,
        "column 0 must fully reset the scroll, not stop just short of it and leave the gutter hidden"
    );
}

#[test]
fn scroll_cursor_into_view_is_a_no_op_when_already_visible() {
    let files = TempFiles::new("hscroll-noop");
    std::fs::write(&files.a, "hello").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    {
        let editor = find_editor_mut(&mut state, &files.a).unwrap();
        editor.viewport_width = 800.0;
        editor.viewport_height = 800.0;
    }

    let task = scroll_cursor_into_view(&mut state, Pane::Primary);

    assert_eq!(task.units(), 0, "a fully-visible caret must not produce a scroll task");
    let editor = find_editor(&state, &files.a).unwrap();
    assert_eq!(editor.scroll_offset_x, 0.0);
    assert_eq!(editor.scroll_offset, 0.0);
}

#[test]
fn jump_to_first_occurrence_scrolls_the_target_into_view() {
    // Unlike an ordinary click (always somewhere already on screen), the
    // target of a Ctrl+Click jump can easily be off-screen above wherever
    // was actually clicked — this is the regression `JumpToFirstOccurrence`
    // exists to fix over just reusing plain `EditorClick`, which never
    // scrolled.
    let files = TempFiles::new("jump-scroll");
    let contents: String = (0..200).map(|i| format!("line{i}\n")).collect();
    std::fs::write(&files.a, &contents).unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    {
        let editor = find_editor_mut(&mut state, &files.a).unwrap();
        editor.viewport_width = 800.0;
        editor.viewport_height = 400.0;
    }

    let task = update(&mut state, Message::JumpToFirstOccurrence { line: 150, col: 0, pane: Pane::Primary });

    let editor = find_editor(&state, &files.a).unwrap();
    assert_eq!(editor.cursor, CursorPos { line: 150, col: 0 }, "cursor must land on the jump target");
    assert!(task.units() > 0, "a target far below the viewport must produce a scroll task");
    assert!(editor.scroll_offset > 0.0, "the view must actually scroll down to reveal line 150");
}

fn completion_item(label: &str) -> CompletionItem {
    CompletionItem { label: label.to_string(), ..Default::default() }
}

#[test]
fn set_completions_shows_the_full_response_before_anything_is_typed() {
    let mut editor = EditorState::new(Document::from_str("foo.\n"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 4 };
    editor.completion_anchor = CursorPos { line: 0, col: 4 };

    editor.set_completions(vec![completion_item("close"), completion_item("open")]);

    assert_eq!(editor.completions.as_ref().map(Vec::len), Some(2));
    assert!(editor.completions_active());
}

#[test]
fn set_completions_with_an_empty_response_closes_the_session_outright() {
    let mut editor = EditorState::new(Document::from_str("foo.\n"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 4 };
    editor.completion_anchor = CursorPos { line: 0, col: 4 };

    editor.set_completions(vec![]);

    assert!(editor.completions.is_none());
    assert!(!editor.completions_active());
}

#[test]
fn refilter_completions_narrows_matches_as_the_user_types() {
    let mut editor = EditorState::new(Document::from_str("foo.\n"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 4 };
    editor.completion_anchor = CursorPos { line: 0, col: 4 };
    editor.set_completions(vec![completion_item("close"), completion_item("collect"), completion_item("open")]);

    editor.insert_text("cl");
    editor.refilter_completions();

    let labels: Vec<&str> = editor.completions.as_ref().unwrap().iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, vec!["close", "collect"], "only items matching the typed prefix remain, best match first");
}

#[test]
fn refilter_completions_closes_the_session_once_the_cursor_backs_up_past_the_anchor() {
    let mut editor = EditorState::new(Document::from_str("foo.\n"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 4 };
    editor.completion_anchor = CursorPos { line: 0, col: 4 };
    editor.set_completions(vec![completion_item("close")]);

    // Simulates backspacing away the trigger `.` itself.
    editor.cursor = CursorPos { line: 0, col: 3 };
    editor.refilter_completions();

    assert!(editor.completions.is_none());
    assert!(!editor.completions_active(), "the whole session must be discarded, not just hidden");
}

#[test]
fn refilter_completions_recovers_after_backspacing_away_a_non_matching_prefix() {
    let mut editor = EditorState::new(Document::from_str("foo.\n"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 4 };
    editor.completion_anchor = CursorPos { line: 0, col: 4 };
    editor.set_completions(vec![completion_item("close")]);

    editor.insert_text("z");
    editor.refilter_completions();
    assert!(editor.completions.is_none(), "\"z\" matches nothing in the list");
    assert!(editor.completions_active(), "the session survives so a Backspace can recover it");

    assert!(editor.backspace());
    editor.refilter_completions();
    assert!(editor.completions.is_some(), "back to a matching prefix must bring the popup back without a fresh request");
}

#[test]
fn close_completions_discards_the_full_response_too() {
    let mut editor = EditorState::new(Document::from_str("foo.\n"), PathBuf::from("t.rs"));
    editor.cursor = CursorPos { line: 0, col: 4 };
    editor.completion_anchor = CursorPos { line: 0, col: 4 };
    editor.set_completions(vec![completion_item("close")]);

    editor.close_completions();

    assert!(editor.completions.is_none());
    assert!(!editor.completions_active());
    assert_eq!(editor.completion_selected, 0);
}

#[test]
fn begin_snippet_selects_the_first_placeholder() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.rs"));
    editor.insert_text("[aa][bb]");

    editor.begin_snippet(vec![(1, 3), (5, 7)]);

    assert_eq!(editor.selection(), Some((1, 3)), "the first stop's default text must already be selected");
    assert!(editor.snippet_active());
}

#[test]
fn begin_snippet_with_a_single_stop_places_the_cursor_without_starting_a_tab_walk() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.rs"));
    editor.insert_text("foo()");

    editor.begin_snippet(vec![(4, 4)]);

    assert!(editor.selection().is_none(), "a zero-width stop is a cursor position, not a selection");
    assert_eq!(editor.cursor, editor.document.line_col(4).into());
    assert!(!editor.snippet_active(), "nothing to Tab between with only one stop");
}

#[test]
fn advance_snippet_jumps_through_stops_and_rebases_later_ones_after_a_retype() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.rs"));
    editor.insert_text("[aa][bb]");
    editor.begin_snippet(vec![(1, 3), (5, 7)]);
    assert_eq!(editor.selection(), Some((1, 3)));

    // Retype the 2-char placeholder "aa" with the 1-char "x" — everything
    // after it must shift left by exactly 1, not stay at its original spot.
    editor.insert_text("x");
    assert_eq!(editor.document.text().to_string(), "[x][bb]");

    assert!(editor.advance_snippet(), "Tab must consume and move to the next stop");
    assert_eq!(editor.selection(), Some((4, 6)), "the second stop must be rebased by the retype's length delta");
    assert_eq!(editor.document.text().slice(4..6).to_string(), "bb");

    assert!(!editor.advance_snippet(), "there is no third stop to jump to");
    assert!(!editor.snippet_active(), "the walk must end once every stop has been visited");
}

#[test]
fn advance_snippet_with_no_active_walk_is_a_no_op() {
    let mut editor = EditorState::new(Document::from_str("abc"), PathBuf::from("t.rs"));
    assert!(!editor.advance_snippet());
}

#[test]
fn close_snippet_ends_the_walk_without_touching_the_buffer() {
    let mut editor = EditorState::new(Document::from_str(""), PathBuf::from("t.rs"));
    editor.insert_text("[aa][bb]");
    editor.begin_snippet(vec![(1, 3), (5, 7)]);

    editor.close_snippet();

    assert!(!editor.snippet_active());
    assert!(!editor.advance_snippet(), "a closed walk must not still be jumpable");
    assert_eq!(editor.document.text().to_string(), "[aa][bb]");
}

#[test]
fn completion_select_expands_a_snippet_with_no_literal_dollar_syntax_left_in_the_buffer() {
    let files = TempFiles::new("snippet-select");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let path = files.a.clone();

    {
        let editor = find_editor_mut(&mut state, &path).unwrap();
        editor.completion_anchor = editor.cursor;
        editor.set_completions(vec![CompletionItem {
            label: "fn".into(),
            insert_text: Some("fn ${1:name}() {\n    $0\n}".into()),
            insert_text_format: Some(lsp::InsertTextFormat::SNIPPET),
            ..Default::default()
        }]);
    }

    let _ = update(&mut state, Message::CompletionSelect);

    let editor = find_editor(&state, &path).unwrap();
    let text = editor.document.text().to_string();
    assert!(!text.contains('$'), "no literal snippet syntax must land in the buffer: {text:?}");
    assert!(text.contains("fn name() {"), "the snippet's plain text must be inserted: {text:?}");
    assert_eq!(
        editor.selection().map(|(s, e)| editor.document.text().slice(s..e).to_string()),
        Some("name".to_string()),
        "the first placeholder must already be selected"
    );
    assert!(editor.snippet_active(), "a snippet with more than one stop must start a Tab walk");

    let _ = update(&mut state, Message::EditorIndent { pane: Pane::Primary });

    let editor = find_editor(&state, &path).unwrap();
    assert!(editor.selection().is_none(), "$0 is a bare cursor position, not a selection");
    assert!(!editor.snippet_active(), "the walk must end once $0 (the last stop) is reached");
}

fn ghost_item(insert_text: &str) -> serde_json::Value {
    serde_json::json!({"insertText": insert_text})
}

#[test]
fn accept_ghost_completion_inserts_text_and_notifies_the_worker() {
    let files = TempFiles::new("ghost-accept");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let path = files.a.clone();
    let (tx, mut rx) = iced::futures::channel::mpsc::channel::<CopilotCompletionCommand>(8);
    state.copilot_completion_sender = Some(tx);

    let cursor = find_editor(&state, &path).unwrap().cursor;
    {
        let editor = find_editor_mut(&mut state, &path).unwrap();
        editor.ghost_completion = Some(GhostCompletion { at: cursor, insert_text: "bc".to_string(), item: ghost_item("bc") });
    }

    let _ = update(&mut state, Message::AcceptGhostCompletion);

    let editor = find_editor(&state, &path).unwrap();
    assert_eq!(editor.document.text().to_string(), "bca", "'bc' inserted before the file's own initial 'a'");
    assert!(editor.ghost_completion.is_none(), "accepting must clear it, same as `close_ghost_completion`");
    assert!(
        matches!(rx.try_recv(), Ok(CopilotCompletionCommand::Accepted { .. })),
        "acceptance telemetry must be sent to the worker"
    );
}

#[test]
fn accept_ghost_completion_is_a_noop_once_the_cursor_has_moved_off_it() {
    let files = TempFiles::new("ghost-stale-accept");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let path = files.a.clone();

    {
        let editor = find_editor_mut(&mut state, &path).unwrap();
        // A position the cursor is *not* currently at.
        editor.ghost_completion =
            Some(GhostCompletion { at: CursorPos { line: 0, col: 99 }, insert_text: "bc".to_string(), item: ghost_item("bc") });
    }

    let _ = update(&mut state, Message::AcceptGhostCompletion);

    let editor = find_editor(&state, &path).unwrap();
    assert_eq!(editor.document.text().to_string(), "a", "nothing must be inserted for a suggestion at a stale position");
}

#[test]
fn dismiss_ghost_completion_clears_it_without_touching_the_buffer() {
    let files = TempFiles::new("ghost-dismiss");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let path = files.a.clone();
    let cursor = find_editor(&state, &path).unwrap().cursor;
    {
        let editor = find_editor_mut(&mut state, &path).unwrap();
        editor.ghost_completion = Some(GhostCompletion { at: cursor, insert_text: "bc".to_string(), item: ghost_item("bc") });
    }

    let _ = update(&mut state, Message::DismissGhostCompletion);

    let editor = find_editor(&state, &path).unwrap();
    assert!(editor.ghost_completion.is_none());
    assert_eq!(editor.document.text().to_string(), "a");
}

#[test]
fn editor_indent_accepts_a_showing_ghost_completion_instead_of_indenting() {
    let files = TempFiles::new("ghost-tab-precedence");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let path = files.a.clone();
    let cursor = find_editor(&state, &path).unwrap().cursor;
    {
        let editor = find_editor_mut(&mut state, &path).unwrap();
        editor.ghost_completion = Some(GhostCompletion { at: cursor, insert_text: "bc".to_string(), item: ghost_item("bc") });
    }

    let _ = update(&mut state, Message::EditorIndent { pane: Pane::Primary });

    let editor = find_editor(&state, &path).unwrap();
    assert_eq!(editor.document.text().to_string(), "bca", "Tab must accept the suggestion, not insert a real indent");
    assert!(editor.ghost_completion.is_none());
}

#[test]
fn copilot_completion_suggestion_event_is_applied_only_at_the_matching_cursor() {
    let files = TempFiles::new("ghost-suggestion-event");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let path = files.a.clone();
    let uri = lsp_uri(&path).unwrap();
    let cursor = find_editor(&state, &path).unwrap().cursor;

    // Stale: for a position the cursor has since moved away from.
    let _ = update(
        &mut state,
        Message::CopilotCompletion(CopilotCompletionEvent::Suggestion {
            uri: uri.clone(),
            line: cursor.line as u32,
            character: cursor.col as u32 + 5,
            item: Some(ghost_item("stale")),
        }),
    );
    assert!(find_editor(&state, &path).unwrap().ghost_completion.is_none(), "a stale-position response must be dropped");

    // Matching: applied.
    let _ = update(
        &mut state,
        Message::CopilotCompletion(CopilotCompletionEvent::Suggestion {
            uri,
            line: cursor.line as u32,
            character: cursor.col as u32,
            item: Some(ghost_item("bc")),
        }),
    );
    let editor = find_editor(&state, &path).unwrap();
    assert_eq!(editor.ghost_completion.as_ref().map(|g| g.insert_text.as_str()), Some("bc"));
    assert_eq!(editor.ghost_completion.as_ref().map(|g| g.at), Some(cursor));
}

#[test]
fn completion_select_inserts_plain_text_items_verbatim() {
    let files = TempFiles::new("plain-select");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let path = files.a.clone();

    {
        let editor = find_editor_mut(&mut state, &path).unwrap();
        editor.completion_anchor = editor.cursor;
        editor.set_completions(vec![completion_item("collect")]);
    }

    let _ = update(&mut state, Message::CompletionSelect);

    let editor = find_editor(&state, &path).unwrap();
    assert!(editor.document.text().to_string().contains("collect"));
    assert!(!editor.snippet_active(), "a plain-text item must never start a snippet Tab walk");
}

fn location_at(path: &Path, line: u32, character: u32) -> lsp::Location {
    lsp::Location {
        uri: lsp::Url::from_file_path(path).unwrap(),
        range: lsp::Range {
            start: lsp::Position { line, character },
            end: lsp::Position { line, character },
        },
    }
}

#[test]
fn apply_locations_with_a_single_result_jumps_directly() {
    let files = TempFiles::new("goto-def-single");
    std::fs::write(&files.b, "fn target() {}\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());

    let _ = apply_locations(&mut state, vec![location_at(&files.b, 0, 3)], "Definition");

    assert_eq!(state.active_tab, Some(TabKey::File(files.b.clone())), "a single result must jump there directly");
    let editor = find_editor(&state, &files.b).unwrap();
    assert_eq!(editor.cursor, CursorPos { line: 0, col: 3 });
    assert!(!state.references_open, "a single result must not open the picker panel");
}

#[test]
fn apply_locations_with_multiple_results_opens_the_locations_panel() {
    let files = TempFiles::new("goto-def-multi");
    std::fs::write(&files.a, "impl A for X {}\n").unwrap();
    std::fs::write(&files.b, "impl A for Y {}\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let starting_tab = state.active_tab.clone();

    let _ = apply_locations(
        &mut state,
        vec![location_at(&files.a, 0, 0), location_at(&files.b, 0, 0)],
        "Definition",
    );

    assert!(state.references_open, "more than one candidate must open the picker rather than guessing");
    assert_eq!(state.references_results.len(), 2);
    assert!(state.references_label.contains("2 results"), "label was: {}", state.references_label);
    assert_eq!(state.active_tab, starting_tab, "must not navigate anywhere on its own");
}

#[test]
fn apply_locations_with_no_results_shows_a_toast_instead_of_doing_nothing() {
    let files = TempFiles::new("goto-def-none");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());

    let _ = apply_locations(&mut state, vec![], "Definition");

    assert!(!state.references_open);
    assert_eq!(state.toasts.len(), 1);
    assert!(state.toasts[0].message.to_lowercase().contains("no definition found"), "message was: {}", state.toasts[0].message);
}

#[test]
fn apply_locations_prefers_the_live_open_buffer_over_a_stale_disk_read() {
    let files = TempFiles::new("goto-def-dirty");
    std::fs::write(&files.b, "on disk\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    {
        let editor = find_editor_mut(&mut state, &files.b).unwrap();
        editor.cursor = CursorPos { line: 0, col: 0 };
        editor.insert_text("edited in the live buffer");
    }
    open_or_focus_file(&mut state, files.a.clone());

    // A second location alongside it just to force the multi-result branch,
    // whose panel entries expose the `preview` text this test checks.
    let _ = apply_locations(
        &mut state,
        vec![location_at(&files.a, 0, 0), location_at(&files.b, 0, 0)],
        "Definition",
    );

    let entry = state.references_results.iter().find(|e| e.path == files.b).unwrap();
    assert!(
        entry.preview.contains("edited in the live buffer"),
        "must reflect the live, unsaved buffer rather than what's on disk: {:?}",
        entry.preview
    );
}

#[test]
fn build_peek_preview_reads_a_few_lines_of_context_from_the_open_buffer() {
    let files = TempFiles::new("peek-open-buffer");
    std::fs::write(&files.b, "one\ntwo\nthree\nfour\nfive\nsix\nseven\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());

    let preview = build_peek_preview(&state, &location_at(&files.b, 3, 0)).unwrap();

    assert_eq!(preview.path, files.b);
    assert_eq!(preview.target_line, 3);
    assert_eq!(preview.lines[preview.target_line - preview.start_line], "four");
}

#[test]
fn build_peek_preview_falls_back_to_disk_for_a_file_that_is_not_open() {
    let files = TempFiles::new("peek-disk");
    std::fs::write(&files.b, "alpha\nbeta\ngamma\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());

    let preview = build_peek_preview(&state, &location_at(&files.b, 1, 0)).unwrap();

    assert_eq!(preview.target_line, 1);
    assert_eq!(preview.lines[preview.target_line - preview.start_line], "beta");
}

#[test]
fn apply_peek_response_discards_a_reply_that_does_not_match_the_requested_position() {
    let files = TempFiles::new("peek-mismatch");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let editor = find_editor_mut(&mut state, &files.a).unwrap();
    editor.mark_peek_requested(CursorPos { line: 0, col: 0 });

    let preview = PeekPreview { path: files.b.clone(), start_line: 0, target_line: 0, lines: vec!["x".into()] };
    editor.apply_peek_response(5, 0, Some(preview));

    assert!(editor.peek.is_none(), "a reply for a different position must not populate peek");
    assert!(!editor.peek_requested_at(0, 0), "must be consumed either way, matched or not");
}

#[test]
fn apply_peek_response_suppresses_a_preview_of_the_line_already_under_the_mouse() {
    let files = TempFiles::new("peek-self");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let editor = find_editor_mut(&mut state, &files.a).unwrap();
    editor.mark_peek_requested(CursorPos { line: 0, col: 0 });

    let preview = PeekPreview { path: files.a.clone(), start_line: 0, target_line: 0, lines: vec!["a".into()] };
    editor.apply_peek_response(0, 0, Some(preview));

    assert!(editor.peek.is_none(), "peeking a symbol at its own definition line shouldn't show anything");
}

#[test]
fn apply_peek_response_keeps_a_preview_resolved_to_a_different_file() {
    let files = TempFiles::new("peek-elsewhere");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let editor = find_editor_mut(&mut state, &files.a).unwrap();
    editor.mark_peek_requested(CursorPos { line: 0, col: 0 });

    let preview = PeekPreview { path: files.b.clone(), start_line: 0, target_line: 0, lines: vec!["fn target() {}".into()] };
    editor.apply_peek_response(0, 0, Some(preview));

    assert!(editor.peek.is_some());
}

#[test]
fn definition_event_routes_to_a_peek_when_one_is_pending_for_that_position() {
    let files = TempFiles::new("definition-peek-routing");
    std::fs::write(&files.b, "fn target() {}\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let uri = lsp::Url::from_file_path(&files.a).unwrap();
    {
        let editor = find_editor_mut(&mut state, &files.a).unwrap();
        editor.mark_peek_requested(CursorPos { line: 0, col: 0 });
    }

    let _ = update(
        &mut state,
        Message::Lsp(test_lsp_key(), LspEvent::Definition { uri, line: 0, character: 0, locations: vec![location_at(&files.b, 0, 3)] }),
    );

    assert_eq!(state.active_tab, Some(TabKey::File(files.a.clone())), "a peek reply must not navigate anywhere");
    assert!(!state.references_open);
    let editor = find_editor(&state, &files.a).unwrap();
    assert!(editor.peek.is_some(), "must populate the peek preview instead");
}

#[test]
fn definition_event_still_routes_to_a_peek_after_the_mouse_has_since_left() {
    // Regression test: the mouse leaving the position a peek's
    // `GotoDefinition` was sent for (e.g. because the user clicked a
    // different file in the sidebar while the request was still in flight)
    // used to make the late-arriving reply get misread as an explicit "Go
    // to Definition" query with zero results, surfacing a spurious "No
    // definition found" toast right as the new file finished opening.
    let files = TempFiles::new("definition-peek-outlives-hover-leave");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let uri = lsp::Url::from_file_path(&files.a).unwrap();
    {
        let editor = find_editor_mut(&mut state, &files.a).unwrap();
        editor.mark_peek_requested(CursorPos { line: 0, col: 0 });
        editor.clear_hover();
    }

    let _ = update(&mut state, Message::Lsp(test_lsp_key(), LspEvent::Definition { uri, line: 0, character: 0, locations: vec![] }));

    assert!(state.toasts.is_empty(), "a stale peek reply must never surface a toast, got: {:?}", state.toasts);
}

#[test]
fn definition_event_jumps_normally_when_no_peek_is_pending() {
    let files = TempFiles::new("definition-jump-routing");
    std::fs::write(&files.b, "fn target() {}\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    let uri = lsp::Url::from_file_path(&files.a).unwrap();

    let _ = update(
        &mut state,
        Message::Lsp(test_lsp_key(), LspEvent::Definition { uri, line: 0, character: 0, locations: vec![location_at(&files.b, 0, 3)] }),
    );

    assert_eq!(state.active_tab, Some(TabKey::File(files.b.clone())), "with nothing peek-pending, this must be a normal jump");
}

#[test]
fn go_to_definition_clears_any_pending_peek_so_its_own_reply_is_not_swallowed() {
    let files = TempFiles::new("go-to-definition-clears-peek");
    let rs = files.dir.join("main.rs");
    std::fs::write(&rs, "fn main() {}\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, rs.clone());
    state.lsp_servers.insert((state.root.clone(), LspLanguage::Rust), LspServer::ready_for_test());
    {
        let editor = find_editor_mut(&mut state, &rs).unwrap();
        editor.mark_peek_requested(CursorPos { line: 0, col: 0 });
    }

    let _ = update(&mut state, Message::GoToDefinition { line: 0, col: 0 });

    let editor = find_editor(&state, &rs).unwrap();
    assert!(!editor.peek_requested_at(0, 0), "an explicit Go to Definition must win the race against a passive peek");
}

#[test]
fn select_next_occurrence_with_no_selection_selects_the_word_under_the_cursor() {
    let mut editor = EditorState::new(Document::from_str("let cat = 1;\n"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 5 };
    editor.select_next_occurrence();
    assert_eq!(editor.selected_text().as_deref(), Some("cat"));
    assert!(editor.extra_cursors.is_empty(), "the first press only selects, it doesn't add a cursor yet");
}

#[test]
fn select_next_occurrence_adds_a_cursor_per_further_match_and_stops_once_all_are_taken() {
    let mut editor = EditorState::new(Document::from_str("cat cat cat\n"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 1 };

    editor.select_next_occurrence();
    assert_eq!(editor.selected_text().as_deref(), Some("cat"));
    assert!(editor.extra_cursors.is_empty());

    editor.select_next_occurrence();
    assert_eq!(editor.extra_cursors.len(), 1, "the first match becomes an extra cursor, the second is now primary");
    assert_eq!(editor.selected_text().as_deref(), Some("cat"));

    editor.select_next_occurrence();
    assert_eq!(editor.extra_cursors.len(), 2, "all three occurrences are now active cursors");

    editor.select_next_occurrence();
    assert_eq!(editor.extra_cursors.len(), 2, "every occurrence already has a cursor, so a further press is a no-op");
}

#[test]
fn typing_with_multiple_cursors_edits_every_cursor_as_one_undo_step() {
    let mut editor = EditorState::new(Document::from_str("cat cat cat\n"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 1 };
    editor.select_next_occurrence();
    editor.select_next_occurrence();
    editor.select_next_occurrence();
    assert_eq!(editor.extra_cursors.len(), 2);

    editor.type_char('x');
    assert_eq!(editor.document.text().to_string(), "x x x\n", "each selected occurrence is replaced in place");

    assert!(editor.undo(), "there must be something to undo");
    assert_eq!(
        editor.document.text().to_string(),
        "cat cat cat\n",
        "one Ctrl+Z must undo every cursor's edit at once, not just the primary's"
    );
}

#[test]
fn backspace_with_multiple_cursors_deletes_at_every_cursor() {
    let mut editor = EditorState::new(Document::from_str("cat cat cat\n"), PathBuf::from("t.txt"));
    editor.cursor = CursorPos { line: 0, col: 1 };
    editor.select_next_occurrence();
    editor.select_next_occurrence();
    editor.select_next_occurrence();

    assert!(editor.backspace());
    assert_eq!(editor.document.text().to_string(), "  \n", "each selected \"cat\" is deleted, not just replaced");
}

#[test]
fn column_selection_creates_one_cursor_per_line_clamped_to_a_short_lines_own_length() {
    let mut editor = EditorState::new(Document::from_str("aaaa\nbb\ncccccc\n"), PathBuf::from("t.txt"));
    editor.set_column_selection(0, 2, 2, 2);

    assert_eq!(editor.cursor, CursorPos { line: 2, col: 2 }, "the line the drag ended on is the primary cursor");
    assert_eq!(editor.extra_cursors.len(), 2);
    let line1 = editor.extra_cursors.iter().find(|(c, _)| c.line == 1).expect("line 1 has a cursor too");
    assert_eq!(line1.0.col, 2, "\"bb\" is only 2 chars long, so column 2 clamps to its own end rather than being skipped");
}

#[test]
fn typing_across_a_column_selection_inserts_at_every_line() {
    let mut editor = EditorState::new(Document::from_str("aaaa\nbb\ncccccc\n"), PathBuf::from("t.txt"));
    editor.set_column_selection(0, 2, 2, 2);

    editor.type_char('X');

    assert_eq!(editor.document.text().to_string(), "aaXaa\nbbX\nccXcccc\n");
}

#[test]
fn toggle_bookmark_adds_then_removes_the_line() {
    let mut editor = EditorState::new(Document::from_str("a\nb\nc\n"), PathBuf::from("t.txt"));
    editor.toggle_bookmark(1);
    assert!(editor.bookmarks.contains(&1));
    editor.toggle_bookmark(1);
    assert!(!editor.bookmarks.contains(&1));
}

#[test]
fn a_plain_click_ends_multi_cursor_mode() {
    let files = TempFiles::new("multi-cursor-click");
    std::fs::write(&files.a, "cat cat cat\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    {
        let editor = find_editor_mut(&mut state, &files.a).unwrap();
        editor.cursor = CursorPos { line: 0, col: 1 };
        editor.select_next_occurrence();
        editor.select_next_occurrence();
        assert_eq!(editor.extra_cursors.len(), 1);
    }

    let _ = update(&mut state, Message::EditorClick { line: 0, col: 0, extend: false, pane: Pane::Primary });

    let editor = find_editor(&state, &files.a).unwrap();
    assert!(editor.extra_cursors.is_empty(), "an ordinary click must collapse multi-cursor mode back to one caret");
}

#[test]
fn ctrl_shift_m_toggles_a_bookmark_through_the_message_handler() {
    let files = TempFiles::new("bookmark-toggle");
    std::fs::write(&files.a, "one\ntwo\nthree\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    find_editor_mut(&mut state, &files.a).unwrap().cursor = CursorPos { line: 1, col: 0 };

    let _ = update(&mut state, Message::EditorToggleBookmark { pane: Pane::Primary });
    assert!(find_editor(&state, &files.a).unwrap().bookmarks.contains(&1));

    let _ = update(&mut state, Message::EditorToggleBookmark { pane: Pane::Primary });
    assert!(!find_editor(&state, &files.a).unwrap().bookmarks.contains(&1));
}

/// What `EditorCanvas::draw_content`/`fill_span_text` rely on when slicing
/// each line's text: every rainbow-bracket offset points at an actual
/// (single-byte) bracket, and every highlight span boundary is a char
/// boundary. Either one failing is a `byte index N is not a char boundary`
/// panic on the next frame, which takes the whole editor down.
fn assert_render_offsets_valid(editor: &EditorState, context: &str) {
    let text = editor.document.text().to_string();
    for b in editor.bracket_depths.iter() {
        assert!(
            matches!(text.as_bytes().get(b.byte_idx), Some(b'(' | b')' | b'[' | b']' | b'{' | b'}')),
            "{context}: bracket offset {} doesn't point at a bracket in {text:?}",
            b.byte_idx
        );
    }
    for span in editor.highlights.iter() {
        assert!(
            text.is_char_boundary(span.start) && text.is_char_boundary(span.end),
            "{context}: highlight span {}..{} isn't on char boundaries in {text:?}",
            span.start,
            span.end
        );
    }
}

#[test]
fn typing_over_a_selection_keeps_bracket_offsets_on_brackets() {
    // Regression test: `bracket_depths` was only recomputed on the debounced
    // reparse, never shifted by an edit, so replacing a multi-char selection
    // left every later bracket offset pointing however many bytes off —
    // often into the middle of a multi-byte char (`—`, `é`), which the
    // renderer then sliced at and panicked, closing the editor.
    let src = "fn a() { let s = 1; }\n// é — ü\nfn b(x: [u8; 2]) {}\n";
    let mut editor = EditorState::new(Document::from_str(src), PathBuf::from("t.rs"));
    assert!(!editor.bracket_depths.is_empty(), "test needs a highlighted Rust buffer");
    editor.click(0, 9, false);
    editor.click(0, 19, true);
    editor.type_char('x');
    assert_render_offsets_valid(&editor, "after typing over a selection");
    editor.backspace();
    assert_render_offsets_valid(&editor, "after backspace");
    editor.select_all();
    editor.click(0, 2, false);
    editor.click(1, 4, true);
    editor.insert_text("ééé");
    assert_render_offsets_valid(&editor, "after pasting over a multi-line selection");
}

#[test]
fn typing_over_multiple_selections_keeps_bracket_offsets_on_brackets() {
    let src = "let ab = f(ab);\n// — é —\nlet ab2 = [ab];\n";
    let mut editor = EditorState::new(Document::from_str(src), PathBuf::from("t.rs"));
    editor.click(0, 5, false);
    editor.select_next_occurrence();
    editor.select_next_occurrence();
    editor.select_next_occurrence();
    assert!(!editor.extra_cursors.is_empty(), "test needs a multi-cursor selection");
    editor.type_char('z');
    assert_render_offsets_valid(&editor, "after typing over several selections");
    editor.type_char('(');
    assert_render_offsets_valid(&editor, "after wrapping several selections in brackets");
}

#[test]
fn undo_and_redo_keep_render_offsets_in_step_with_the_restored_buffer() {
    // `restore` swaps the whole document out but used to leave `highlights`
    // and `bracket_depths` describing the pre-undo text until the next
    // reparse — same char-boundary panic, via Ctrl+Z/Ctrl+Y.
    let src = "fn a() { let s = \"é—ü\"; }\nfn b(x: [u8; 2]) {}\n";
    let mut editor = EditorState::new(Document::from_str(src), PathBuf::from("t.rs"));
    editor.click(0, 0, false);
    editor.click(0, 9, true);
    editor.type_char('x');
    editor.reparse_now();
    assert!(editor.undo());
    assert_render_offsets_valid(&editor, "after undo");
    editor.reparse_now();
    assert!(editor.redo());
    assert_render_offsets_valid(&editor, "after redo");
}

/// `active_palette` is what every view reads, so the syntax scheme has to be
/// folded in there — and on top of high contrast, not discarded by it. Sets
/// the field directly rather than sending `SetSyntaxTheme`, since that
/// message persists to the real settings file.
#[test]
fn active_palette_applies_the_syntax_theme_over_high_contrast() {
    let mut state = State::default();
    state.high_contrast = true;
    state.syntax_theme = SyntaxTheme::SolarizedOsaka;
    let osaka = active_palette(&state);
    state.syntax_theme = SyntaxTheme::Maho;
    let maho = active_palette(&state);

    assert_eq!(osaka.syntax_keyword, theme::Rgba::hex(0x849900));
    assert_ne!(osaka.syntax_keyword, maho.syntax_keyword);
    assert_eq!(osaka.text_muted, maho.text_muted, "chrome must not depend on the syntax theme");
}

#[test]
fn palette_lists_every_syntax_theme() {
    let state = State::default();
    let entries = all_palette_entries(&state);
    for syntax in SyntaxTheme::ALL {
        assert!(
            entries.iter().any(|e| matches!(e.action, PaletteAction::SetSyntaxTheme(s) if s == syntax)),
            "no palette entry for {syntax}"
        );
    }
}

#[test]
fn jump_to_occurrence_cycles_forward_and_back_with_wraparound() {
    let mut editor = EditorState::new(Document::from_str("let foo = 1;\nlet bar = foo + foo;\n"), PathBuf::from("t.rs"));
    editor.click(0, 5, false);
    assert!(editor.jump_to_occurrence(true));
    assert_eq!((editor.cursor.line, editor.cursor.col), (1, 10));
    assert!(editor.jump_to_occurrence(true));
    assert_eq!((editor.cursor.line, editor.cursor.col), (1, 16));
    assert!(editor.jump_to_occurrence(true), "wraps past the last one");
    assert_eq!((editor.cursor.line, editor.cursor.col), (0, 4));
    assert!(editor.jump_to_occurrence(false), "and backwards past the first");
    assert_eq!((editor.cursor.line, editor.cursor.col), (1, 16));
}

#[test]
fn jump_to_occurrence_stays_put_on_a_lone_identifier() {
    let mut editor = EditorState::new(Document::from_str("let foo = 1;\n"), PathBuf::from("t.rs"));
    editor.click(0, 5, false);
    assert!(!editor.jump_to_occurrence(true));
    assert_eq!((editor.cursor.line, editor.cursor.col), (0, 5));
}

/// With "Theme background" off, Osaka still recolors the cursor line and
/// gutter but the pane keeps the chrome's own background.
#[test]
fn active_palette_can_keep_the_chrome_background_under_osaka() {
    let mut state = State::default();
    state.syntax_theme = SyntaxTheme::SolarizedOsaka;
    state.syntax_theme_background = true;
    let themed = active_palette(&state);
    state.syntax_theme_background = false;
    let plain = active_palette(&state);
    assert_eq!(themed.editor_bg, theme::Rgba::hex(0x001419));
    assert_eq!(plain.editor_bg, theme::palette(state.theme_mode, state.accent).editor_bg);
    assert_eq!(plain.editor_cursor_line, themed.editor_cursor_line);
}

#[test]
fn active_palette_derives_popup_tokens_last() {
    let state = State::default();
    let p = active_palette(&state);
    assert_eq!(p.popup_radius, 4.0);
    assert_eq!(p.popup_bg, p.bg_base);
    assert_eq!(p.popup_border, p.border_hairline);
}

#[test]
fn leader_sequence_runs_its_binding_and_closes() {
    let files = TempFiles::new("leader-seq");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    let _ = update(&mut state, Message::LeaderStart);
    assert!(state.leader.is_some());
    let _ = update(&mut state, Message::LeaderKey("<Tab>".into()));
    assert!(state.leader.is_none(), "a complete sequence closes the layer");
    assert_eq!(state.active_tab, Some(TabKey::File(files.a.clone())), "Tab wraps from the last tab to the first");
}

#[test]
fn leader_prefix_waits_and_unknown_sequence_cancels() {
    let mut state = State::default();
    let _ = update(&mut state, Message::LeaderStart);
    let _ = update(&mut state, Message::LeaderKey("g".into()));
    assert_eq!(state.leader.as_ref().map(|l| l.seq.clone()), Some(vec!["g".to_string()]), "g is a prefix");
    let _ = update(&mut state, Message::LeaderKey("z".into()));
    assert!(state.leader.is_none(), "g z isn't bound");
}

#[test]
fn stray_keys_without_a_leader_are_dropped() {
    let mut state = State::default();
    let _ = update(&mut state, Message::LeaderKey("t".into()));
    assert!(state.leader.is_none());
}

#[test]
fn escape_cancels_the_leader_before_anything_else() {
    let mut state = State::default();
    let _ = update(&mut state, Message::LeaderStart);
    let _ = update(&mut state, Message::EscapePressed);
    assert!(state.leader.is_none());
}

#[test]
fn cycle_tab_steps_both_ways_with_wraparound() {
    let files = TempFiles::new("cycle");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    open_or_focus_file(&mut state, files.b.clone());
    let _ = cycle_tab(&mut state, -1);
    assert_eq!(state.active_tab, Some(TabKey::File(files.a.clone())));
    let _ = cycle_tab(&mut state, -1);
    assert_eq!(state.active_tab, Some(TabKey::File(files.b.clone())), "wraps backwards");
}

#[test]
fn close_saved_tabs_keeps_active_dirty_and_pinned_tabs() {
    let dir = std::env::temp_dir().join(format!("devscribe-close-saved-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let paths: Vec<PathBuf> = ["clean.txt", "dirty.txt", "pinned.txt", "active.txt"].iter().map(|n| dir.join(n)).collect();
    for p in &paths {
        std::fs::write(p, "x").unwrap();
    }
    let mut state = State::default();
    for p in &paths {
        open_or_focus_file(&mut state, p.clone());
    }
    find_editor_mut(&mut state, &paths[1]).unwrap().insert_text("edit");
    let _ = update(&mut state, Message::ToggleTabPinned(TabKey::File(paths[2].clone())));
    close_saved_tabs(&mut state);
    let open: Vec<TabKey> = state.open_tabs.iter().map(OpenTab::key).collect();
    assert!(!open.contains(&TabKey::File(paths[0].clone())), "the clean background tab closes");
    for kept in &paths[1..] {
        assert!(open.contains(&TabKey::File(kept.clone())), "{kept:?} stays");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jump_to_hunk_visits_each_run_of_changes_once() {
    let mut editor = EditorState::new(Document::from_str("a\nb\nc\nd\ne\nf\n"), PathBuf::from("t.txt"));
    editor.gutter_marks = Rc::new(vec![
        None,
        Some(GutterMark::Added),
        Some(GutterMark::Added),
        None,
        Some(GutterMark::Modified { head_text: "old".into() }),
        None,
    ]);
    assert!(editor.jump_to_hunk(true));
    assert_eq!(editor.cursor.line, 1);
    assert!(editor.jump_to_hunk(true));
    assert_eq!(editor.cursor.line, 4, "skips the rest of the first run");
    assert!(editor.jump_to_hunk(true));
    assert_eq!(editor.cursor.line, 1, "wraps");
    assert!(editor.jump_to_hunk(false));
    assert_eq!(editor.cursor.line, 4, "wraps backwards");

    let mut clean = EditorState::new(Document::from_str("a\n"), PathBuf::from("t.txt"));
    assert!(!clean.jump_to_hunk(true));
}

#[test]
fn path_with_line_formats_relative_and_absolute() {
    let root = PathBuf::from("/proj");
    let path = PathBuf::from("/proj/src/main.rs");
    assert_eq!(path_with_line(&path, &root, 11, false), "src/main.rs#L12");
    assert_eq!(path_with_line(&path, &root, 0, true), "/proj/src/main.rs#L1");
}

#[test]
fn markdown_code_block_tags_file_and_line_and_outfences_backticks() {
    let root = PathBuf::from("/proj");
    let block = markdown_code_block(&PathBuf::from("/proj/web/App.tsx"), &root, 4, "const a = 1;\n");
    assert_eq!(block, "```tsx filename=\"web/App.tsx\" line=5\nconst a = 1;\n```\n");
    let nested = markdown_code_block(&PathBuf::from("/proj/README.md"), &root, 0, "```sh\nls\n```");
    assert!(nested.starts_with("````markdown "), "a fence longer than the content's own: {nested}");
    assert_eq!(fence_language(&PathBuf::from("x.rs")), "rust");
    assert_eq!(fence_language(&PathBuf::from("x.py")), "python");
}

#[test]
fn completion_wants_parens_only_for_bare_callables() {
    use devscribe_core::lsp::CompletionItemKind;
    let mut editor = EditorState::new(Document::from_str("foo\nbar(x)\n"), PathBuf::from("t.rs"));
    let item = |kind| CompletionItem { kind: Some(kind), ..CompletionItem::default() };
    editor.click(0, 3, false);
    assert!(completion_wants_parens(&item(CompletionItemKind::FUNCTION), "foo", &editor));
    assert!(completion_wants_parens(&item(CompletionItemKind::METHOD), "foo", &editor));
    assert!(!completion_wants_parens(&item(CompletionItemKind::FIELD), "foo", &editor), "not callable");
    assert!(!completion_wants_parens(&item(CompletionItemKind::FUNCTION), "foo($1)", &editor), "already has parens");
    editor.click(1, 3, false);
    assert!(!completion_wants_parens(&item(CompletionItemKind::FUNCTION), "bar", &editor), "a ( already follows");
}

#[test]
fn quick_open_scopes_list_recent_all_files_or_buffers() {
    let files = TempFiles::new("scopes");
    let mut state = State::default();
    open_or_focus_file(&mut state, files.a.clone());
    state.quick_open_scope = QuickOpenScope::Buffers;
    assert_eq!(filtered_quick_open_entries(&state), vec![files.a.clone()]);
    state.quick_open_scope = QuickOpenScope::AllFiles;
    state.tree = vec![crate::fs_tree::Node::File {
        name: "b.txt".into(),
        path: files.b.clone(),
        lang: crate::fs_tree::Lang::from_path(&files.b),
    }];
    let all = filtered_quick_open_entries(&state);
    assert_eq!(all.first(), Some(&files.a), "recent files lead");
    assert!(all.contains(&files.b), "then every file in the tree");
    let _ = update(&mut state, Message::CloseQuickOpen);
    assert_eq!(state.quick_open_scope, QuickOpenScope::Recent, "closing resets the scope");
}

#[test]
fn pane_focus_requests_bump_their_generation() {
    let mut state = State::default();
    request_pane_focus(&mut state, Pane::Split);
    let first = state.focus_request;
    request_pane_focus(&mut state, Pane::Split);
    assert_ne!(first, state.focus_request, "a repeat request is a new generation, so it applies again");
    assert_eq!(state.active_pane, Pane::Split);
    assert_eq!(leader_pane(&state), Pane::Primary, "no split open: actions fall back to the primary pane");
}

/// Plain text of a parsed preview cell, for asserting on `markdown_tables`.
fn md_cell_text(items: &[iced::widget::markdown::Item]) -> String {
    use iced::widget::markdown::Item;
    let style = iced::widget::markdown::Style::from(iced::Theme::Light);
    items
        .iter()
        .map(|item| match item {
            Item::Paragraph(text) | Item::Heading(_, text) => text.spans(style).iter().map(|s| s.text.to_string()).collect(),
            _ => String::new(),
        })
        .collect()
}

#[test]
fn markdown_tables_reads_every_cell_in_document_order() {
    let text = "Intro\n\n| Name | Notes |\n|:--|--:|\n| `a` | a **very** long note |\n| b |  |\n\nmiddle\n\n| One |\n|---|\n| x |\n";
    let tables = markdown_tables(text);
    assert_eq!(tables.len(), 2);
    let first = &tables[0];
    assert_eq!(first.header.iter().map(|c| md_cell_text(c)).collect::<Vec<_>>(), vec!["Name", "Notes"]);
    assert_eq!(first.rows.len(), 2);
    assert_eq!(md_cell_text(&first.rows[0][0]), "a", "inline code keeps its text, pipes stripped");
    assert_eq!(md_cell_text(&first.rows[0][1]), "a very long note", "inline formatting parses inside the cell");
    assert_eq!(first.rows[1].len(), 2, "an empty cell is still a cell");
    assert!(first.rows[1][1].is_empty());
    assert_eq!(md_cell_text(&tables[1].rows[0][0]), "x");
}

/// The preview matches its re-parsed tables to iced's by count and shape,
/// so the two parsers must agree on both for the wrapping layout to apply.
#[test]
fn markdown_tables_agree_with_iceds_own_table_items() {
    use iced::widget::markdown::Item;
    let text = "| a | b | c |\n|---|---|---|\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |\n\n> | quoted | t |\n> |---|---|\n> | p | q |\n";
    let content = iced::widget::markdown::Content::parse(text);
    fn shapes(items: &[Item], out: &mut Vec<(usize, usize)>) {
        for item in items {
            match item {
                Item::Table { columns, rows } => out.push((columns.len(), rows.len())),
                Item::Quote(items) => shapes(items, out),
                _ => {}
            }
        }
    }
    let mut iced_shapes = Vec::new();
    shapes(content.items(), &mut iced_shapes);
    let ours: Vec<(usize, usize)> = markdown_tables(text).iter().map(|t| (t.header.len(), t.rows.len())).collect();
    assert_eq!(ours, iced_shapes);
}

#[test]
fn code_fence_language_maps_names_and_extensions() {
    use devscribe_core::syntax::Language;
    assert_eq!(code_fence_language("rust"), Some(Language::Rust));
    assert_eq!(code_fence_language("rs"), Some(Language::Rust));
    assert_eq!(code_fence_language("Python title=\"x.py\""), Some(Language::Python));
    assert_eq!(code_fence_language("ts,linenos"), Some(Language::TypeScript));
    assert_eq!(code_fence_language("json"), Some(Language::Json));
    assert_eq!(code_fence_language("bash"), Some(Language::Shell));
    assert_eq!(code_fence_language("shell"), Some(Language::Shell));
    assert_eq!(code_fence_language("go"), None);
    assert_eq!(code_fence_language(""), None);
}

#[test]
fn split_highlighted_lines_fills_gaps_and_splits_on_newlines() {
    use devscribe_core::syntax::{HighlightKind as K, Span};
    let code = "let x = 1;\n\nfoo\n";
    let spans = [Span { start: 0, end: 3, kind: K::Keyword }, Span { start: 8, end: 9, kind: K::Number }];
    let lines = split_highlighted_lines(code, &spans);
    assert_eq!(
        lines,
        vec![
            vec![("let".to_owned(), K::Keyword), (" x = ".to_owned(), K::Default), ("1".to_owned(), K::Number), (";".to_owned(), K::Default)],
            vec![],
            vec![("foo".to_owned(), K::Default)],
        ],
        "gaps become Default runs, the blank line survives, the trailing newline adds no line"
    );
}

#[test]
fn markdown_code_highlights_covers_nested_blocks_and_reuses_previous() {
    use devscribe_core::syntax::HighlightKind;
    let text = "```rust\nfn main() {}\n```\n\n- item\n\n  ```py\n  x = 1\n  ```\n\n```go\nfunc main() {}\n```\n";
    let content = iced::widget::markdown::Content::parse(text);
    let first = markdown_code_highlights(&content, MarkdownCodeHighlights::new());
    assert_eq!(first.len(), 2, "rust + the nested python block; go isn't highlightable");
    let rust = first.iter().find(|((lang, _), _)| lang.as_deref() == Some("rust")).expect("rust block").1;
    assert_eq!(rust.len(), 1);
    assert!(rust[0].iter().any(|(t, k)| t == "fn" && *k == HighlightKind::Keyword), "{rust:?}");

    // Reuse: a previous entry for the same block is carried over as-is,
    // stale entries are dropped.
    let mut previous = first.clone();
    let key = previous.keys().find(|(lang, _)| lang.as_deref() == Some("rust")).unwrap().clone();
    previous.insert(key.clone(), vec![vec![("sentinel".to_owned(), HighlightKind::Default)]]);
    previous.insert((Some("rust".into()), "gone".into()), Vec::new());
    let second = markdown_code_highlights(&content, previous);
    assert_eq!(second.len(), 2);
    assert_eq!(second[&key][0][0].0, "sentinel");
}

#[test]
fn markdown_html_to_md_turns_readme_html_into_markdown() {
    let text = "<div align=\"center\">\n\n# Title\n\n[![A](https://x/a.svg)](https://a)\n<br>\n[![B](https://x/b.svg)](https://b)\n\n</div>\n\n<p align=\"center\">\n  <img src=\"docs/shot one.png\" alt=\"Main view\" width=\"100%\">\n</p>\n\n<table>\n<tr>\n<td>\n<img src=\"docs/a.png\" alt=\"AI\"><br>\n<b>AI assist</b><br>\n<sub>See <a href=\"https://x\">here</a></sub>\n</td>\n</tr>\n</table>\n";
    let md = markdown_html_to_md(text);
    assert!(!md.contains('<') || md.contains("(<docs/"), "every tag rewritten: {md}");
    assert!(md.contains("![Main view](<docs/shot one.png>)"), "{md}");
    assert!(md.contains("**AI assist**"), "{md}");
    assert!(md.contains("[here](<https://x>)"), "{md}");

    use iced::widget::markdown::Item;
    let content = iced::widget::markdown::Content::parse(&md);
    let images: Vec<&str> = content
        .items()
        .iter()
        .filter_map(|item| match item {
            Item::Image { url, .. } => Some(url.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(images, vec!["https://x/a.svg", "https://x/b.svg", "docs/shot one.png", "docs/a.png"]);
    assert!(content.items().iter().any(|i| matches!(i, Item::Heading(..))), "markdown inside the div still parses");

    // The `<br>` between badges is a hard break, which iced leaves at the
    // start of the next image's alt text — what starts a new badge row.
    let style = iced::widget::markdown::Style::from(iced::Theme::Light);
    let second = content.items().iter().filter(|i| matches!(i, Item::Image { .. })).nth(1).unwrap();
    let Item::Image { alt, .. } = second else { unreachable!() };
    assert!(alt.spans(style).iter().any(|s| s.text.contains('\n')), "hard break survives");
    assert_eq!(alt.spans(style).iter().find_map(|s| s.link.clone()).as_deref(), Some("https://b"), "badge link kept");
}

#[test]
fn markdown_html_to_md_leaves_plain_markdown_alone() {
    assert!(matches!(markdown_html_to_md("# Hi\n\nplain `<b>` text\n"), std::borrow::Cow::Borrowed(_)));
}

#[test]
fn shields_badge_decodes_static_badge_urls() {
    let b = shields_badge("https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square").unwrap();
    assert_eq!((b.label.as_deref(), b.message.as_str(), b.color, b.rounded), (Some("built with"), "Rust", (0xDE, 0xA5, 0x84), false));
    let b = shields_badge("https://img.shields.io/badge/syntax-tree--sitter-1f6feb").unwrap();
    assert_eq!((b.label.as_deref(), b.message.as_str(), b.rounded), (Some("syntax"), "tree-sitter", true));
    let b = shields_badge("https://img.shields.io/badge/AI-Claude%20%7C%20Copilot-d97757").unwrap();
    assert_eq!(b.message, "Claude | Copilot");
    let b = shields_badge("https://img.shields.io/badge/edition-2024-informational").unwrap();
    assert_eq!(b.color, (0x00, 0x7E, 0xC6));
    let b = shields_badge("https://img.shields.io/badge/just_a__message-red.svg").unwrap();
    assert_eq!((b.label, b.message.as_str()), (None, "just a_message"));
    assert!(shields_badge("https://img.shields.io/crates/v/serde").is_none(), "dynamic badges aren't decodable");
    assert!(shields_badge("https://example.com/badge/a-b-c").is_none());
}

/// A wallpaper scheme with recognizably distinct roles per mode, built
/// directly rather than parsed (parsing is `devscribe_core::wallpaper`'s
/// own tests' job).
fn test_wallpaper_scheme(mode: ThemeMode) -> devscribe_core::wallpaper::WallpaperScheme {
    use devscribe_core::wallpaper::{MaterialRoles, WallpaperScheme};
    let roles = |base: u32| MaterialRoles {
        primary: theme::Rgba::hex(base + 1),
        on_primary: theme::Rgba::hex(base + 2),
        primary_container: theme::Rgba::hex(base + 3),
        tertiary: theme::Rgba::hex(base + 4),
        error: theme::Rgba::hex(base + 5),
        surface: theme::Rgba::hex(base + 6),
        surface_container_lowest: theme::Rgba::hex(base + 7),
        surface_container_low: theme::Rgba::hex(base + 8),
        surface_container: theme::Rgba::hex(base + 9),
        surface_container_high: theme::Rgba::hex(base + 10),
        surface_container_highest: theme::Rgba::hex(base + 11),
        on_surface: theme::Rgba::hex(base + 12),
        on_surface_variant: theme::Rgba::hex(base + 13),
        outline: theme::Rgba::hex(base + 14),
        outline_variant: theme::Rgba::hex(base + 15),
    };
    let terminal = |base: u32| std::array::from_fn(|i| theme::Rgba::hex(base + i as u32));
    WallpaperScheme {
        mode,
        dark: roles(0x100000),
        light: roles(0x200000),
        terminal_dark: Some(terminal(0x300000)),
        terminal_light: Some(terminal(0x400000)),
    }
}

/// Off by default, and with the toggle off a loaded scheme changes nothing —
/// the feature is strictly opt-in.
#[test]
fn wallpaper_scheme_is_ignored_unless_follow_wallpaper_is_on() {
    let mut state = State::default();
    assert!(!state.follow_wallpaper && !state.wallpaper_syntax);
    let before = active_palette(&state);
    state.wallpaper_scheme = Some(test_wallpaper_scheme(ThemeMode::Light));
    assert_eq!(active_palette(&state), before);
    assert_eq!(active_theme(&state).0, state.theme_mode);
}

/// Following the wallpaper takes DMS's mode over the app's own (and over a
/// hovered Dark/Light preview), and its colors over both the accent and the
/// syntax theme's editor background — but not the syntax token colors.
#[test]
fn following_the_wallpaper_takes_its_mode_and_chrome_colors() {
    let mut state = State::default();
    state.theme_mode = ThemeMode::Dark;
    state.syntax_theme = SyntaxTheme::SolarizedOsaka;
    let osaka_light = active_palette(&State { theme_mode: ThemeMode::Light, ..State::default() });
    let scheme = test_wallpaper_scheme(ThemeMode::Light);
    state.wallpaper_scheme = Some(scheme);
    state.follow_wallpaper = true;

    assert_eq!(active_theme(&state).0, ThemeMode::Light);
    state.theme_preview = Some(ThemePreview {
        theme_mode: ThemeMode::Dark,
        accent: state.accent,
        custom_accent: None,
        high_contrast: false,
    });
    assert_eq!(active_theme(&state).0, ThemeMode::Light, "DMS's mode wins over a hover preview too");
    state.theme_preview = None;

    let p = active_palette(&state);
    assert_eq!(p.accent_solid, scheme.light.primary);
    assert_eq!(p.editor_bg, scheme.light.surface, "wallpaper replaces Osaka's own editor background");
    assert_eq!(p.tab_active_bg, scheme.light.primary);
    assert_eq!(p.syntax_keyword, osaka_light.syntax_keyword, "code colors stay the syntax theme's");
}

#[test]
fn wallpaper_syntax_colors_need_follow_wallpaper_and_replace_the_syntax_theme() {
    let mut state = State::default();
    state.syntax_theme = SyntaxTheme::SolarizedOsaka;
    let scheme = test_wallpaper_scheme(ThemeMode::Dark);
    state.wallpaper_scheme = Some(scheme);
    state.wallpaper_syntax = true;
    let osaka = active_palette(&State { syntax_theme: SyntaxTheme::SolarizedOsaka, ..State::default() });
    assert_eq!(active_palette(&state).syntax_string, osaka.syntax_string, "no effect without Follow wallpaper");

    state.follow_wallpaper = true;
    let p = active_palette(&state);
    let terminal = scheme.terminal_dark.unwrap();
    assert_eq!(p.syntax_string, terminal[2]);
    assert_eq!(p.syntax_type, terminal[3]);
    assert_eq!(p.syntax_keyword, scheme.dark.tertiary);
}

/// High contrast must still apply on top of the wallpaper's text/border
/// colors rather than being overwritten by them.
#[test]
fn high_contrast_applies_after_the_wallpaper() {
    let mut state = State::default();
    let scheme = test_wallpaper_scheme(ThemeMode::Dark);
    state.wallpaper_scheme = Some(scheme);
    state.follow_wallpaper = true;
    let plain = active_palette(&state);
    state.high_contrast = true;
    let contrast = active_palette(&state);
    assert_eq!(plain.text_muted, scheme.dark.on_surface_variant);
    assert_ne!(contrast.text_muted, plain.text_muted);
    assert_eq!(contrast.border_hairline.a, 1.0);
}

/// A failed re-read (DMS mid-rewrite) keeps the last good scheme; a good
/// one replaces it. Safe to send through `update`: unlike the toggles, this
/// message doesn't persist settings.
#[test]
fn wallpaper_scheme_changed_keeps_the_last_good_scheme() {
    let mut state = State::default();
    let first = test_wallpaper_scheme(ThemeMode::Dark);
    let _ = update(&mut state, Message::WallpaperSchemeChanged(Some(first)));
    assert_eq!(state.wallpaper_scheme, Some(first));
    let _ = update(&mut state, Message::WallpaperSchemeChanged(None));
    assert_eq!(state.wallpaper_scheme, Some(first));
    let second = test_wallpaper_scheme(ThemeMode::Light);
    let _ = update(&mut state, Message::WallpaperSchemeChanged(Some(second)));
    assert_eq!(state.wallpaper_scheme, Some(second));
}

#[test]
fn palette_offers_follow_wallpaper() {
    let entries = all_palette_entries(&State::default());
    assert!(entries.iter().any(|e| matches!(e.action, PaletteAction::ToggleFollowWallpaper)));
}

#[test]
fn toggle_rust_analyzer_low_memory_restarts_only_rust_servers() {
    let root = PathBuf::from("/some/project");
    let mut state = State {
        welcome_open: false,
        lsp_enabled: true,
        rust_analyzer_low_memory: false,
        root: root.clone(),
        active_tab: Some(TabKey::File(root.join("notes.py"))),
        ..State::default()
    };
    state.lsp_servers.insert((root.clone(), LspLanguage::Python), LspServer::ready_for_test());
    state.lsp_servers.insert((root.clone(), LspLanguage::Rust), LspServer::ready_for_test());

    // pyright's worker key doesn't include the flag, so it keeps running;
    // the background rust-analyzer is respawned even though it isn't active.
    let _ = update(&mut state, Message::ToggleRustAnalyzerLowMemory);
    assert!(state.rust_analyzer_low_memory);
    assert!(matches!(active_lsp_status(&state), LspStatus::Ready));
    assert!(matches!(lsp_status_for_language(&state, LspLanguage::Rust), Some(LspStatus::Starting)));
}

#[test]
fn fill_reparse_text_copies_the_rope_and_reuses_its_allocation() {
    let mut buf = String::new();
    let doc = Document::from_str("fn main() {}\nlet x = 1;\n");
    editor::fill_reparse_text(&mut buf, &doc);
    assert_eq!(buf, "fn main() {}\nlet x = 1;\n");

    // Refilled with something shorter: same contents as a fresh copy, and
    // no reallocation since the old capacity already fits.
    let ptr = buf.as_ptr();
    let doc = Document::from_str("ab");
    editor::fill_reparse_text(&mut buf, &doc);
    assert_eq!(buf, "ab");
    assert_eq!(buf.as_ptr(), ptr);
}

#[test]
fn fill_reparse_text_shrinks_a_buffer_left_far_oversized() {
    let mut buf = String::with_capacity(4 * 1024 * 1024);
    editor::fill_reparse_text(&mut buf, &Document::from_str("tiny"));
    assert_eq!(buf, "tiny");
    assert!(buf.capacity() < 4 * 1024 * 1024);
}

#[test]
fn reparse_now_reuses_its_buffer_across_settles() {
    let mut editor = EditorState::new(Document::from_str("fn a() {}\n"), PathBuf::from("a.rs"));
    editor.insert_text("fn b() {}\n");
    editor.reparse_now();
    assert!(!editor.highlights.is_empty());
    editor.insert_text("x");
    editor.reparse_now();
    assert!(editor.highlights.iter().any(|s| s.kind == syntax::HighlightKind::Keyword));
}

#[test]
fn window_unfocus_parks_the_caret_visible_and_focus_resumes_blinking() {
    let mut state = State::default();
    assert!(state.window_focused);
    state.caret_visible = false;
    let _ = update(&mut state, Message::WindowUnfocused);
    assert!(!state.window_focused);
    assert!(state.caret_visible, "caret must not freeze hidden while the blink timer is stopped");
    let _ = update(&mut state, Message::WindowFocused);
    assert!(state.window_focused);
}

#[test]
fn moving_focus_between_two_windows_leaves_the_app_focused() {
    let mut state = State::default();
    let _ = update(&mut state, Message::WindowUnfocused);
    let _ = update(&mut state, Message::WindowFocused);
    assert!(state.window_focused);
}

fn test_lsp_key() -> LspKey {
    (PathBuf::new(), LspLanguage::Rust)
}

/// A project dir with one Rust and one Python file, open in `State` with
/// language servers on.
fn two_language_project(tag: &str) -> (TempFiles, State, PathBuf, PathBuf) {
    let files = TempFiles::new(tag);
    let rs = files.dir.join("main.rs");
    let py = files.dir.join("tool.py");
    std::fs::write(&rs, "fn main() {}\n").unwrap();
    std::fs::write(&py, "print(1)\n").unwrap();
    let state = State { welcome_open: false, lsp_enabled: true, root: files.dir.clone(), ..State::default() };
    (files, state, rs, py)
}

#[test]
fn switching_tabs_between_languages_keeps_both_servers_running() {
    let (_files, mut state, rs, py) = two_language_project("lsp-pool-switch");
    open_or_focus_file(&mut state, rs.clone());
    let _ = update(&mut state, Message::Noop);
    open_or_focus_file(&mut state, py.clone());
    let _ = update(&mut state, Message::Noop);

    assert!(state.lsp_servers.contains_key(&(state.root.clone(), LspLanguage::Rust)));
    assert!(state.lsp_servers.contains_key(&(state.root.clone(), LspLanguage::Python)));
    // Two workers plus the idle-expiry tick.
    assert_eq!(lsp_subscriptions(&state).len(), 3);
}

#[test]
fn no_language_server_runs_while_they_are_switched_off() {
    let (_files, mut state, rs, _py) = two_language_project("lsp-pool-off");
    open_or_focus_file(&mut state, rs);
    let _ = update(&mut state, Message::Noop);
    let _ = update(&mut state, Message::ToggleLspEnabled);
    assert!(!state.lsp_enabled);
    assert!(state.lsp_servers.is_empty());
    assert!(lsp_subscriptions(&state).is_empty());
    assert!(matches!(active_lsp_status(&state), LspStatus::Disabled));
}

#[test]
fn idle_tick_stops_only_background_servers_past_the_timeout() {
    let (_files, mut state, rs, py) = two_language_project("lsp-pool-idle");
    open_or_focus_file(&mut state, py.clone());
    let root = state.root.clone();
    let long_ago = LSP_IDLE_TIMEOUT + Duration::from_secs(1);
    state.lsp_servers.insert((root.clone(), LspLanguage::Rust), LspServer::ready_for_test().idle_since_for_test(long_ago));
    // The active server is never stopped, however long ago it was touched.
    state.lsp_servers.insert((root.clone(), LspLanguage::Python), LspServer::ready_for_test().idle_since_for_test(long_ago));
    state.lsp_servers.insert((PathBuf::from("/other"), LspLanguage::Cpp), LspServer::ready_for_test());

    let _ = update_impl(&mut state, Message::LspIdleTick);

    assert!(!state.lsp_servers.contains_key(&(root.clone(), LspLanguage::Rust)));
    assert!(state.lsp_servers.contains_key(&(root, LspLanguage::Python)));
    assert!(state.lsp_servers.contains_key(&(PathBuf::from("/other"), LspLanguage::Cpp)), "recently used: kept");
    let _ = rs;
}

#[test]
fn documents_are_opened_on_their_own_languages_server_once() {
    let (_files, mut state, rs, py) = two_language_project("lsp-pool-routing");
    let root = state.root.clone();
    let (rust_tx, mut rust_rx) = mpsc::channel(16);
    let (py_tx, mut py_rx) = mpsc::channel(16);
    state.lsp_servers.insert((root.clone(), LspLanguage::Rust), LspServer::ready_for_test().with_sender_for_test(rust_tx));
    state.lsp_servers.insert((root.clone(), LspLanguage::Python), LspServer::ready_for_test().with_sender_for_test(py_tx));

    open_or_focus_file(&mut state, rs.clone());
    open_or_focus_file(&mut state, py.clone());
    send_did_open_for(&mut state, &rs); // already open there: not sent again

    let rust_uri = lsp_uri(&rs).unwrap();
    let py_uri = lsp_uri(&py).unwrap();
    let mut rust_opens = Vec::new();
    while let Ok(cmd) = rust_rx.try_recv() {
        if let LspCommand::DidOpen { uri, .. } = cmd {
            rust_opens.push(uri);
        }
    }
    let mut py_opens = Vec::new();
    while let Ok(cmd) = py_rx.try_recv() {
        if let LspCommand::DidOpen { uri, .. } = cmd {
            py_opens.push(uri);
        }
    }
    assert_eq!(rust_opens, vec![rust_uri]);
    assert_eq!(py_opens, vec![py_uri]);
}

/// A web project with `name` open, and a ready server for each of `servers`.
fn web_project(
    tag: &str,
    name: &str,
    text: &str,
    servers: &[LspLanguage],
) -> (TempFiles, State, PathBuf, HashMap<LspLanguage, mpsc::Receiver<LspCommand>>) {
    let files = TempFiles::new(tag);
    std::fs::write(files.dir.join("package.json"), r#"{"devDependencies": {"tailwindcss": "4"}}"#).unwrap();
    std::fs::write(files.dir.join("eslint.config.js"), "").unwrap();
    let path = files.dir.join(name);
    std::fs::write(&path, text).unwrap();
    let mut state = State { welcome_open: false, lsp_enabled: true, root: files.dir.clone(), ..State::default() };
    lsp_pool::refresh_project_tools(&mut state);
    let mut receivers = HashMap::new();
    for &server in servers {
        let (tx, rx) = mpsc::channel(64);
        state.lsp_servers.insert((state.root.clone(), server), LspServer::ready_for_test().with_sender_for_test(tx));
        receivers.insert(server, rx);
    }
    open_or_focus_file(&mut state, path.clone());
    (files, state, path, receivers)
}

fn sent(rx: &mut mpsc::Receiver<LspCommand>) -> Vec<LspCommand> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

fn web_editor(name: &str, text: &str, line: usize, col: usize) -> EditorState {
    let mut editor = EditorState::new(Document::from_str(text), PathBuf::from(name));
    editor.cursor = CursorPos { line, col };
    editor
}

fn text_of(editor: &EditorState) -> String {
    editor.document.text().to_string()
}

#[test]
fn a_file_goes_to_every_server_that_helps_with_it() {
    use LspLanguage::*;
    let (files, mut state, _path, mut rx) = web_project("web-servers", "App.tsx", "const a = 1;\n", &[TypeScript, Eslint, Tailwind]);
    let servers = |state: &State, name: &str| -> Vec<LspLanguage> {
        lsp_pool::lsp_keys_for(state, &files.dir.join(name)).into_iter().map(|(_, lang)| lang).collect()
    };
    assert_eq!(servers(&state, "App.tsx"), [TypeScript, Eslint, Tailwind, Emmet]);
    assert_eq!(servers(&state, "a.ts"), [TypeScript, Eslint]);
    assert_eq!(servers(&state, "a.css"), [Css, Tailwind, Emmet]);
    assert_eq!(servers(&state, "package.json"), [Json]);
    assert_eq!(servers(&state, "main.rs"), [Rust]);

    for server in [TypeScript, Eslint, Tailwind] {
        let commands = sent(rx.get_mut(&server).unwrap());
        assert_eq!(commands.iter().filter(|c| matches!(c, LspCommand::DidOpen { .. })).count(), 1, "{server:?}");
        assert_eq!(commands.iter().any(|c| matches!(c, LspCommand::PullDiagnostics { .. })), server == Eslint);
    }

    // Outside a web project a JSON file has no server.
    std::fs::remove_file(files.dir.join("package.json")).unwrap();
    let _ = update(&mut state, Message::FilesChanged(vec![WatchEvent::Removed(files.dir.join("package.json"))]));
    assert_eq!(servers(&state, "other.json"), []);
}

#[test]
fn the_web_servers_say_once_that_they_are_installed() {
    let mut state = State::default();
    for server in [LspLanguage::Html, LspLanguage::Tailwind, LspLanguage::Emmet] {
        let _ = update_impl(&mut state, Message::ServerInstallComplete(server, Ok(())));
    }
    assert_eq!(state.toasts.len(), 1);
}

#[test]
fn problems_from_two_servers_are_kept_apart() {
    use LspLanguage::*;
    let (_files, mut state, path, _rx) = web_project("web-diagnostics", "a.ts", "a\nb\nc\n", &[TypeScript, Eslint]);
    let report = |state: &mut State, server, diagnostics| {
        let key = (state.root.clone(), server);
        let _ = update_impl(state, Message::Lsp(key, LspEvent::Diagnostics { uri: lsp_uri(&path).unwrap(), diagnostics }));
    };
    report(&mut state, TypeScript, vec![diagnostic_on(0, "type")]);
    report(&mut state, Eslint, vec![diagnostic_on(1, "lint")]);
    report(&mut state, TypeScript, vec![]);
    let messages: Vec<String> = find_editor(&state, &path).unwrap().diagnostics.iter().map(|d| d.message.clone()).collect();
    assert_eq!(messages, ["lint"]);

    let key = (state.root.clone(), Eslint);
    let _ = update_impl(&mut state, Message::Lsp(key, LspEvent::Exited("x".into())));
    assert!(find_editor(&state, &path).unwrap().diagnostics.is_empty(), "nothing would ever clear them");
}

#[test]
fn quick_fixes_from_two_servers_share_the_menu_and_run_where_they_came_from() {
    use LspLanguage::*;
    let (_files, mut state, path, mut rx) = web_project("web-actions", "a.ts", "var a = 1;\n", &[TypeScript, Eslint]);
    let uri = lsp_uri(&path).unwrap();
    let _ = update_impl(&mut state, Message::ShowCodeActions { line: 0, col: 0 });
    let reply = |state: &mut State, server, actions| {
        let key = (state.root.clone(), server);
        let _ = update_impl(state, Message::Lsp(key, LspEvent::CodeActions { uri: uri.clone(), line: 0, character: 0, actions }));
    };
    reply(&mut state, TypeScript, vec![]);
    assert!(state.code_actions.is_some(), "ESLint hasn't answered yet");
    reply(&mut state, Eslint, vec![quick_fix("Fix no-var", lsp::CodeActionKind::QUICKFIX, true)]);
    for receiver in rx.values_mut() {
        sent(receiver);
    }
    let _ = update_impl(&mut state, Message::RunCodeAction(0));
    assert!(sent(rx.get_mut(&TypeScript).unwrap()).is_empty());
    assert!(matches!(sent(rx.get_mut(&Eslint).unwrap())[..], [LspCommand::RunCodeAction { .. }]));
}

fn completion_with_edit(label: &str, new_text: &str, line: u32, start: u32, end: u32, snippet: bool) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        insert_text_format: snippet.then_some(lsp::InsertTextFormat::SNIPPET),
        text_edit: Some(devscribe_core::lsp::CompletionTextEdit::Edit(text_edit(line, start, end, new_text))),
        ..CompletionItem::default()
    }
}

#[test]
fn web_completions_come_while_typing_from_every_server() {
    use LspLanguage::*;
    let (_files, mut state, path, mut rx) = web_project("web-completion", "a.html", "  ul>li*\n", &[Html, Emmet]);
    find_editor_mut(&mut state, &path).unwrap().cursor = CursorPos { line: 0, col: 8 };
    let _ = update_impl(&mut state, Message::EditorTypeChar { ch: '2', pane: Pane::Primary });
    let asked = sent(rx.get_mut(&Emmet).unwrap()).into_iter().find_map(|command| match command {
        LspCommand::Completion { character, line_prefix, .. } => Some((character, line_prefix)),
        _ => None,
    });
    assert_eq!(asked, Some((9, "  ul>li*2".to_string())));

    let uri = lsp_uri(&path).unwrap();
    let reply = |state: &mut State, server, items| {
        let key = (state.root.clone(), server);
        let _ = update_impl(state, Message::Lsp(key, LspEvent::Completions { uri: uri.clone(), line: 0, character: 9, items }));
    };
    let expanded = "<ul>\n\t<li>${1}</li>\n\t<li>${0}</li>\n</ul>";
    reply(&mut state, Emmet, vec![completion_with_edit("ul>li*2", expanded, 0, 2, 9, true)]);
    reply(&mut state, Html, vec![]);
    let editor = find_editor(&state, &path).unwrap();
    assert_eq!(editor.completions.as_ref().unwrap().len(), 1, "an empty reply doesn't take away the other server's");

    let _ = update_impl(&mut state, Message::CompletionSelect);
    let editor = find_editor_mut(&mut state, &path).unwrap();
    assert_eq!(text_of(editor), "  <ul>\n      <li></li>\n      <li></li>\n  </ul>\n");
    assert_eq!(editor.cursor, CursorPos { line: 1, col: 10 });
    editor.undo();
    assert_eq!(text_of(editor), "  ul>li*2\n", "one undo step");
}

#[test]
fn a_completion_can_replace_the_auto_closed_quote() {
    let mut editor = web_editor("tsconfig.json", "{ \"co\" }", 0, 5);
    editor.completion_requested = editor.cursor;
    let item = completion_with_edit("compilerOptions", "\"compilerOptions\"", 0, 2, 6, false);
    editor.add_completions(LspLanguage::Json, vec![CompletionItem { filter_text: Some("\"compilerOptions\"".into()), ..item }]);
    let item = editor.completions.as_ref().unwrap()[0].clone();
    editor.accept_completion(&item, 4);
    assert_eq!(text_of(&editor), "{ \"compilerOptions\" }");
}

#[test]
fn typing_a_tag_closes_it_and_enter_opens_it_up() {
    let mut editor = web_editor("a.html", "<div", 0, 4);
    editor.type_char('>');
    assert_eq!((text_of(&editor).as_str(), editor.cursor.col), ("<div></div>", 5));
    editor.insert_newline_smart(2);
    assert_eq!(text_of(&editor), "<div>\n  \n</div>");
    assert_eq!(editor.cursor, CursorPos { line: 1, col: 2 });

    let mut editor = web_editor("a.ts", "f<string", 0, 8);
    editor.type_char('>');
    assert_eq!(text_of(&editor), "f<string>");
}

#[test]
fn renaming_a_tag_renames_its_other_half() {
    let mut editor = web_editor("a.html", "<div>\n<p>x</p></div>", 0, 4);
    for _ in 0..3 {
        editor.backspace();
    }
    assert_eq!(text_of(&editor), "<>\n<p>x</p></d>");
    for ch in "main".chars() {
        editor.type_char(ch);
    }
    assert_eq!(text_of(&editor), "<main>\n<p>x</p></main>");
    editor.type_char(' ');
    assert_eq!(text_of(&editor), "<main >\n<p>x</p></main>", "an attribute isn't part of the name");

    // From the closing tag, on the same line, with the name selected.
    let mut editor = web_editor("a.html", "<b>x</b>", 0, 7);
    editor.selection_anchor = Some(CursorPos { line: 0, col: 6 });
    editor.type_char('e');
    editor.type_char('m');
    assert_eq!((text_of(&editor).as_str(), editor.cursor.col), ("<em>x</em>", 9));
}

#[test]
fn comments_fit_the_language_and_the_place() {
    let toggled = |name: &str, text: &str, line: usize| {
        let mut editor = web_editor(name, text, line, 0);
        editor.reparse_deferred();
        assert!(editor.toggle_comment(), "{name}");
        let commented = text_of(&editor);
        editor.reparse_deferred();
        editor.toggle_comment();
        assert_eq!(text_of(&editor), text, "toggles back");
        commented
    };
    assert_eq!(toggled("a.html", "  <p>x</p>\n", 0), "  <!-- <p>x</p> -->\n");
    assert_eq!(toggled("a.css", "a { color: red }", 0), "/* a { color: red } */");
    assert_eq!(toggled("a.scss", "a {}", 0), "// a {}");
    assert_eq!(toggled("a.html", "<script>\nlet a;\n</script>", 1), "<script>\n// let a;\n</script>");
    assert_eq!(toggled("a.html", "<style>\nb {}\n</style>", 1), "<style>\n/* b {} */\n</style>");
    let jsx = "const a = (\n  <div>\n    <p>x</p>\n  </div>\n);\n";
    assert_eq!(toggled("a.tsx", jsx, 2), jsx.replace("<p>x</p>", "{/* <p>x</p> */}"));
    assert_eq!(toggled("a.tsx", jsx, 0), format!("// {jsx}"));
}

#[test]
fn the_projects_formatter_is_used_before_the_language_server() {
    let (files, mut state, path, mut rx) = web_project("web-format", "a.ts", "a\nb\n", &[LspLanguage::TypeScript]);
    std::fs::write(files.dir.join(".prettierrc"), "").unwrap();
    std::fs::create_dir_all(files.dir.join("node_modules/.bin")).unwrap();
    std::fs::write(files.dir.join("node_modules/.bin/prettier"), "").unwrap();
    let _ = update_impl(&mut state, Message::FormatDocument);
    assert!(next_formatting_request(rx.get_mut(&LspLanguage::TypeScript).unwrap()).is_none());

    let result = Ok(devscribe_core::formatter::edits_between("a\nb\n", "a\nB\n"));
    let _ = update_impl(&mut state, Message::FormatterFinished { path: path.clone(), name: "Prettier", result });
    assert_eq!(text_of(find_editor(&state, &path).unwrap()), "a\nB\n");

    // A failure while saving still saves.
    let _ = request_format(&mut state, &path, true);
    let _ = update_impl(&mut state, Message::FormatterFinished { path: path.clone(), name: "Prettier", result: Err("bad".into()) });
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\nB\n");
}

#[test]
fn javascript_and_typescript_files_share_one_server() {
    let mut state = State::default();
    state.root = PathBuf::from("/web");
    let key = (state.root.clone(), LspLanguage::TypeScript);
    for name in ["a.js", "a.jsx", "a.ts", "a.tsx"] {
        assert_eq!(lsp_key_for(&state, &state.root.join(name)), Some(key.clone()), "{name}");
    }
    state.lsp_enabled = true;
    state.lsp_servers.insert(key, LspServer::ready_for_test());
    assert!(matches!(lsp_status_for_language(&state, LspLanguage::JavaScript), Some(LspStatus::Ready)));
}

#[test]
fn ready_from_a_server_no_longer_in_the_pool_is_ignored() {
    let (_files, mut state, _rs, _py) = two_language_project("lsp-pool-stale-ready");
    let (tx, _rx) = mpsc::channel(16);
    let key = (state.root.clone(), LspLanguage::Rust);
    let _ = update_impl(&mut state, Message::Lsp(key.clone(), LspEvent::Ready(tx)));
    assert!(!state.lsp_servers.contains_key(&key));
}

#[test]
fn ready_opens_only_the_tabs_that_server_handles() {
    let (_files, mut state, rs, py) = two_language_project("lsp-pool-ready");
    open_or_focus_file(&mut state, rs.clone());
    open_or_focus_file(&mut state, py.clone());
    let key = (state.root.clone(), LspLanguage::Python);
    state.lsp_servers.insert(key.clone(), LspServer::ready_for_test().idle_since_for_test(Duration::ZERO));
    // Back to `Starting` as a freshly spawned worker would be.
    restart_lsp_servers_for(&mut state, LspLanguage::Python);
    let (tx, _rx) = mpsc::channel(16);

    let _ = update_impl(&mut state, Message::Lsp(key.clone(), LspEvent::Ready(tx)));

    let server = &state.lsp_servers[&key];
    assert!(matches!(server.status, LspStatus::Ready));
    assert_eq!(server.opened_for_test().iter().cloned().collect::<Vec<_>>(), vec![py]);
}

#[test]
fn leaving_a_project_closes_its_documents_but_keeps_the_servers() {
    let (_files, mut state, rs, _py) = two_language_project("lsp-pool-leave");
    let key = (state.root.clone(), LspLanguage::Rust);
    let (tx, mut rx) = mpsc::channel(16);
    state.lsp_servers.insert(key.clone(), LspServer::ready_for_test().with_sender_for_test(tx));
    open_or_focus_file(&mut state, rs.clone());

    reset_project_scoped_state(&mut state);

    assert!(state.lsp_servers.contains_key(&key));
    assert!(state.lsp_servers[&key].opened_for_test().is_empty());
    let mut closed = false;
    while let Ok(cmd) = rx.try_recv() {
        closed |= matches!(cmd, LspCommand::DidClose { .. });
    }
    assert!(closed);
}

#[test]
fn parallel_search_returns_the_same_first_hits_in_file_order_as_a_serial_scan() {
    let files = TempFiles::new("parallel-search-order");
    // 40 files with 10 hits each: 400 hits, past MAX_SEARCH_RESULTS (200),
    // so the cut-off has to land on exactly the first 20 files.
    let mut paths = Vec::new();
    for i in 0..40 {
        let path = files.dir.join(format!("f{i:02}.txt"));
        std::fs::write(&path, "needle\n".repeat(10)).unwrap();
        paths.push(path);
    }

    let outcome = run_search(&paths, &SearchRequest { query: "needle".into(), ..SearchRequest::default() });

    assert_eq!(outcome.results.len(), MAX_SEARCH_RESULTS);
    let mut expected = Vec::new();
    for path in &paths[..MAX_SEARCH_RESULTS / 10] {
        for line in 0..10 {
            expected.push((path.clone(), line));
        }
    }
    let got: Vec<(PathBuf, usize)> = outcome.results.iter().map(|r| (r.path.clone(), r.hit.line)).collect();
    assert_eq!(got, expected);
}

#[test]
fn deferred_reparse_hands_highlighting_to_a_job_and_applies_only_a_current_result() {
    let mut editor = EditorState::new(Document::from_str("fn a() {}\n"), PathBuf::from("a.rs"));
    editor.cursor = CursorPos { line: 1, col: 0 };
    editor.insert_text("fn b() { let x = (1); }\n");
    let before = editor.highlights.clone();

    let job = editor.reparse_deferred().expect("a highlighted language queues a job");
    assert!(!editor.needs_reparse);
    assert!(Rc::ptr_eq(&before, &editor.highlights), "highlighting is not done on this thread");

    let result = job.clone().run();
    assert!(editor.apply_highlights(result));
    let full = {
        let mut sync = EditorState::new(editor.document.clone(), PathBuf::from("a.rs"));
        sync.reparse_now();
        (sync.highlights.clone(), sync.bracket_depths.clone())
    };
    assert_eq!(*editor.highlights, *full.0, "same spans as a synchronous reparse");
    assert_eq!(editor.bracket_depths.len(), full.1.len());

    // A result computed before a further edit is dropped.
    let stale = job.run();
    editor.insert_text("x");
    assert!(!editor.apply_highlights(stale));
}

#[test]
fn a_highlight_result_from_before_an_undo_is_dropped() {
    let mut editor = EditorState::new(Document::from_str("fn a() {}\n"), PathBuf::from("a.rs"));
    editor.cursor = CursorPos { line: 0, col: 0 };
    editor.insert_text("// é\n");
    let job = editor.reparse_deferred().unwrap();
    assert!(editor.undo());
    // Same `revision` as some earlier state, but not the text the job saw.
    assert!(!editor.apply_highlights(job.run()));
    assert_render_offsets_valid(&editor, "after undo");
}

#[test]
fn deferred_reparse_keeps_the_outline_tree_current() {
    let mut editor = EditorState::new(Document::from_str("fn outer() {\n    \n}\n"), PathBuf::from("a.rs"));
    editor.cursor = CursorPos { line: 1, col: 4 };
    editor.insert_text("let v = 1;");
    let _ = editor.reparse_deferred();
    let crumbs = editor.breadcrumbs();
    assert!(crumbs.iter().any(|c| c.header.contains("outer")), "cursor is inside `outer`: {crumbs:?}");
}

#[test]
fn converting_line_endings_drops_stale_bracket_offsets() {
    let mut editor = EditorState::new(Document::from_str("fn a() {\n}\nfn b() {}\n"), PathBuf::from("a.rs"));
    assert!(!editor.bracket_depths.is_empty());
    editor.convert_eol(Eol::CrLf);
    assert_render_offsets_valid(&editor, "after converting to CRLF");
}

#[test]
fn settling_queues_a_background_highlight_instead_of_highlighting_inline() {
    let files = TempFiles::new("settle-queues-highlight");
    let rs = files.dir.join("main.rs");
    std::fs::write(&rs, "fn main() {}\n").unwrap();
    let mut state = State::default();
    open_or_focus_file(&mut state, rs.clone());
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "x".into(), pane: Pane::Primary });
    flush_pending_edits(&mut state);
    assert_eq!(state.highlight_jobs.len(), 1);
    assert_eq!(state.highlight_jobs[0].path, rs);

    let result = state.highlight_jobs.pop().unwrap().run();
    let _ = update_impl(&mut state, Message::HighlightsReady(Box::new(result)));
    assert!(!find_editor(&state, &rs).unwrap().highlights.is_empty());
}

// --- Format Document / format on save (kit #10) ---

/// A Rust file open in a project whose rust-analyzer is ready and talking
/// over `rx`.
fn formatting_project(tag: &str, text: &str) -> (TempFiles, State, PathBuf, mpsc::Receiver<LspCommand>) {
    let (files, mut state, rs, _py) = two_language_project(tag);
    std::fs::write(&rs, text).unwrap();
    let (tx, rx) = mpsc::channel(64);
    state.lsp_servers.insert((state.root.clone(), LspLanguage::Rust), LspServer::ready_for_test().with_sender_for_test(tx));
    open_or_focus_file(&mut state, rs.clone());
    (files, state, rs, rx)
}

fn next_formatting_request(rx: &mut mpsc::Receiver<LspCommand>) -> Option<(u32, bool)> {
    while let Ok(command) = rx.try_recv() {
        if let LspCommand::Formatting { tab_size, insert_spaces, .. } = command {
            return Some((tab_size, insert_spaces));
        }
    }
    None
}

fn formatted(state: &mut State, path: &Path, edits: Option<Vec<lsp::TextEdit>>) {
    let uri = lsp::Url::from_file_path(path).unwrap();
    let key = (state.root.clone(), LspLanguage::Rust);
    let _ = update_impl(state, Message::Lsp(key, LspEvent::Formatted { uri, edits }));
}

fn text_edit(line: u32, start: u32, end: u32, new_text: &str) -> lsp::TextEdit {
    lsp::TextEdit {
        range: lsp::Range {
            start: lsp::Position { line, character: start },
            end: lsp::Position { line, character: end },
        },
        new_text: new_text.to_string(),
    }
}

#[test]
fn format_document_applies_the_servers_edits() {
    let (_files, mut state, rs, mut rx) = formatting_project("format-apply", "fn main(){}\n");
    state.tab_size = 2;

    let _ = update_impl(&mut state, Message::FormatDocument);
    assert_eq!(next_formatting_request(&mut rx), Some((2, true)));
    formatted(&mut state, &rs, Some(vec![text_edit(0, 9, 9, " ")]));

    let editor = find_editor(&state, &rs).unwrap();
    assert_eq!(editor.document.text().to_string(), "fn main() {}\n");
    assert!(editor.document.is_dirty(), "formatting alone doesn't save");
    assert_eq!(std::fs::read_to_string(&rs).unwrap(), "fn main(){}\n");
}

#[test]
fn formatting_keeps_a_tab_indented_file_on_tabs() {
    let (_files, mut state, _rs, mut rx) = formatting_project("format-tabs", "fn main() {\n\tlet a = 1;\n\tlet b = 2;\n}\n");
    let _ = update_impl(&mut state, Message::FormatDocument);
    assert_eq!(next_formatting_request(&mut rx).map(|(_, spaces)| spaces), Some(false));
}

#[test]
fn a_formatting_reply_for_older_text_is_dropped() {
    let (_files, mut state, rs, mut rx) = formatting_project("format-stale", "fn main(){}\n");
    let _ = update_impl(&mut state, Message::FormatDocument);
    assert!(next_formatting_request(&mut rx).is_some());
    // Typed while the server was formatting.
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "// x\n".into(), pane: Pane::Primary });
    let before = find_editor(&state, &rs).unwrap().document.text().to_string();

    formatted(&mut state, &rs, Some(vec![text_edit(0, 9, 9, " ")]));

    assert_eq!(find_editor(&state, &rs).unwrap().document.text().to_string(), before);
    assert!(find_editor(&state, &rs).unwrap().format_request.is_none());
}

#[test]
fn format_on_save_formats_then_writes_the_file() {
    let (_files, mut state, rs, mut rx) = formatting_project("format-on-save", "fn main(){}\n");
    state.format_on_save = true;
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "\n".into(), pane: Pane::Primary });

    let _ = save_current_file(&mut state);
    // Nothing is written until the server answers.
    assert_eq!(std::fs::read_to_string(&rs).unwrap(), "fn main(){}\n");
    assert!(next_formatting_request(&mut rx).is_some());

    formatted(&mut state, &rs, Some(vec![text_edit(1, 9, 9, " ")]));

    assert_eq!(std::fs::read_to_string(&rs).unwrap(), "\nfn main() {}\n");
    assert!(!find_editor(&state, &rs).unwrap().document.is_dirty());
}

#[test]
fn format_on_save_still_saves_when_the_server_cant_format() {
    let (_files, mut state, rs, mut rx) = formatting_project("format-on-save-none", "fn main(){}\n");
    state.format_on_save = true;
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "\n".into(), pane: Pane::Primary });
    let _ = save_current_file(&mut state);
    assert!(next_formatting_request(&mut rx).is_some());

    formatted(&mut state, &rs, None);

    assert_eq!(std::fs::read_to_string(&rs).unwrap(), "\nfn main(){}\n");
}

#[test]
fn format_on_save_saves_unformatted_when_the_server_never_answers() {
    let (_files, mut state, rs, _rx) = formatting_project("format-on-save-timeout", "fn main(){}\n");
    state.format_on_save = true;
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "\n".into(), pane: Pane::Primary });
    let _ = save_current_file(&mut state);
    let edit_seq = find_editor(&state, &rs).unwrap().format_request.unwrap().edit_seq;

    let _ = update_impl(&mut state, Message::FormatSaveTimeout { path: rs.clone(), edit_seq });
    assert_eq!(std::fs::read_to_string(&rs).unwrap(), "\nfn main(){}\n");

    // The late reply changes nothing and saves nothing twice.
    formatted(&mut state, &rs, Some(vec![text_edit(1, 9, 9, " ")]));
    assert_eq!(find_editor(&state, &rs).unwrap().document.text().to_string(), "\nfn main(){}\n");
}

#[test]
fn saving_without_a_ready_server_skips_formatting() {
    let (_files, mut state, rs, _py) = two_language_project("format-on-save-no-server");
    state.format_on_save = true;
    open_or_focus_file(&mut state, rs.clone());
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "\n".into(), pane: Pane::Primary });
    let _ = save_current_file(&mut state);
    assert_eq!(std::fs::read_to_string(&rs).unwrap(), "\nfn main() {}\n");
}

// --- Code actions / quick fixes (kit #9) ---

fn quick_fix(title: &str, kind: lsp::CodeActionKind, preferred: bool) -> lsp::CodeActionOrCommand {
    lsp::CodeActionOrCommand::CodeAction(lsp::CodeAction {
        title: title.to_string(),
        kind: Some(kind),
        is_preferred: Some(preferred),
        ..lsp::CodeAction::default()
    })
}

fn next_code_action_request(rx: &mut mpsc::Receiver<LspCommand>) -> Option<(lsp::Range, Vec<lsp::Diagnostic>)> {
    while let Ok(command) = rx.try_recv() {
        if let LspCommand::CodeAction { range, diagnostics, .. } = command {
            return Some((range, diagnostics));
        }
    }
    None
}

fn diagnostic_on(line: u32, message: &str) -> lsp::Diagnostic {
    lsp::Diagnostic {
        range: lsp::Range {
            start: lsp::Position { line, character: 0 },
            end: lsp::Position { line, character: 3 },
        },
        message: message.to_string(),
        ..lsp::Diagnostic::default()
    }
}

#[test]
fn ctrl_dot_sends_the_diagnostics_on_the_caret_line_and_shows_the_reply() {
    let (_files, mut state, rs, mut rx) = formatting_project("code-actions", "fn main() {\n    let x = 1;\n}\n");
    let key = (state.root.clone(), LspLanguage::Rust);
    let uri = lsp::Url::from_file_path(&rs).unwrap();
    let diagnostics = vec![diagnostic_on(1, "unused variable"), diagnostic_on(2, "elsewhere")];
    let _ = update_impl(&mut state, Message::Lsp(key.clone(), LspEvent::Diagnostics { uri: uri.clone(), diagnostics }));

    let _ = update_impl(&mut state, Message::ShowCodeActions { line: 1, col: 8 });
    let (range, sent) = next_code_action_request(&mut rx).unwrap();
    assert_eq!((range.start.line, range.start.character), (1, 8));
    assert_eq!(sent.iter().map(|d| d.message.as_str()).collect::<Vec<_>>(), vec!["unused variable"]);
    assert!(state.code_actions.as_ref().unwrap().actions.is_none(), "nothing shows before the reply");

    let actions = vec![
        quick_fix("Extract into variable", lsp::CodeActionKind::REFACTOR_EXTRACT, false),
        quick_fix("Remove unused variable", lsp::CodeActionKind::QUICKFIX, false),
        quick_fix("Prefix with underscore", lsp::CodeActionKind::QUICKFIX, true),
    ];
    let _ = update_impl(&mut state, Message::Lsp(key, LspEvent::CodeActions { uri, line: 1, character: 8, actions }));

    let titles: Vec<&str> =
        state.code_actions.as_ref().unwrap().actions.as_ref().unwrap().iter().map(|(_, a)| code_action_title(a)).collect();
    assert_eq!(titles, vec!["Prefix with underscore", "Remove unused variable", "Extract into variable"]);
}

#[test]
fn a_code_action_reply_for_another_position_is_ignored() {
    let (_files, mut state, rs, _rx) = formatting_project("code-actions-stale", "fn main() {}\n");
    let _ = update_impl(&mut state, Message::ShowCodeActions { line: 0, col: 3 });
    let uri = lsp::Url::from_file_path(&rs).unwrap();
    let actions = vec![quick_fix("Stale", lsp::CodeActionKind::QUICKFIX, false)];
    let key = (state.root.clone(), LspLanguage::Rust);
    let _ = update_impl(&mut state, Message::Lsp(key, LspEvent::CodeActions { uri, line: 0, character: 9, actions }));
    assert!(state.code_actions.as_ref().unwrap().actions.is_none());
}

#[test]
fn enter_runs_the_selected_code_action_and_its_edit_applies() {
    let (_files, mut state, rs, mut rx) = formatting_project("code-actions-run", "fn main() {\n    let x = 1;\n}\n");
    let key = (state.root.clone(), LspLanguage::Rust);
    let uri = lsp::Url::from_file_path(&rs).unwrap();
    let _ = update_impl(&mut state, Message::ShowCodeActions { line: 1, col: 8 });
    let actions = vec![
        quick_fix("First", lsp::CodeActionKind::QUICKFIX, false),
        quick_fix("Second", lsp::CodeActionKind::QUICKFIX, false),
    ];
    let _ = update_impl(&mut state, Message::Lsp(key.clone(), LspEvent::CodeActions { uri: uri.clone(), line: 1, character: 8, actions }));

    let _ = update_impl(&mut state, Message::EditorMove { dir: Direction::Down, extend: false, pane: Pane::Primary });
    assert_eq!(find_editor(&state, &rs).unwrap().cursor.line, 0, "arrows move the menu, not the caret");
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "\n".into(), pane: Pane::Primary });

    let run = std::iter::from_fn(|| rx.try_recv().ok()).find_map(|command| match command {
        LspCommand::RunCodeAction { action } => Some(code_action_title(&action).to_string()),
        _ => None,
    });
    assert_eq!(run.as_deref(), Some("Second"));
    assert!(state.code_actions.is_none());
    assert_eq!(find_editor(&state, &rs).unwrap().document.text().to_string(), "fn main() {\n    let x = 1;\n}\n", "Enter didn't type a newline");

    // The server's edit comes back as `ApplyEdit`.
    let edits = vec![(uri, vec![text_edit(1, 8, 8, "_")])];
    let _ = update_impl(&mut state, Message::Lsp(key, LspEvent::ApplyEdit { label: "Second".into(), edits }));
    assert_eq!(find_editor(&state, &rs).unwrap().document.text().to_string(), "fn main() {\n    let _x = 1;\n}\n");
}

#[test]
fn escape_and_typing_close_the_code_action_menu() {
    let (_files, mut state, _rs, _rx) = formatting_project("code-actions-close", "fn main() {}\n");
    let _ = update_impl(&mut state, Message::ShowCodeActions { line: 0, col: 3 });
    let _ = update_impl(&mut state, Message::EscapePressed);
    assert!(state.code_actions.is_none());

    let _ = update_impl(&mut state, Message::ShowCodeActions { line: 0, col: 3 });
    let _ = update_impl(&mut state, Message::EditorTypeChar { ch: 'a', pane: Pane::Primary });
    assert!(state.code_actions.is_none());
}

// --- Semantic tokens (kit #12) ---

use devscribe_core::syntax::HighlightKind;

fn semantic_tokens(state: &mut State, path: &Path, tokens: Vec<lsp::SemanticTokenEntry>) {
    let uri = lsp::Url::from_file_path(path).unwrap();
    let key = (state.root.clone(), LspLanguage::Rust);
    let _ = update_impl(state, Message::Lsp(key, LspEvent::SemanticTokens { uri, tokens }));
}

fn token(line: u32, start: u32, length: u32, kind: Option<HighlightKind>, mutable: bool) -> lsp::SemanticTokenEntry {
    lsp::SemanticTokenEntry { line, start, length, kind, mutable }
}

fn kind_at(editor: &EditorState, byte: usize) -> Option<HighlightKind> {
    editor.highlights.iter().find(|s| s.start <= byte && byte < s.end).map(|s| s.kind)
}

fn semantic_requested(rx: &mut mpsc::Receiver<LspCommand>) -> bool {
    std::iter::from_fn(|| rx.try_recv().ok()).any(|c| matches!(c, LspCommand::SemanticTokens { .. }))
}

const SEMANTIC_SRC: &str = "fn main() {\n    let mut é = vec![1];\n}\n";

#[test]
fn semantic_tokens_are_requested_on_open_and_laid_over_tree_sitter() {
    let (_files, mut state, rs, mut rx) = formatting_project("semantic-apply", SEMANTIC_SRC);
    assert!(semantic_requested(&mut rx), "asked for when the document opens");
    let line1 = SEMANTIC_SRC.find("let").unwrap();

    // `é` (2 bytes, 1 UTF-16 unit) is a mutable variable, `vec` a macro.
    semantic_tokens(&mut state, &rs, vec![
        token(1, 12, 1, Some(HighlightKind::Default), true),
        token(1, 16, 3, Some(HighlightKind::Macro), false),
    ]);

    let editor = find_editor(&state, &rs).unwrap();
    let vec_byte = line1 + "let mut é = ".len();
    assert_eq!(kind_at(editor, vec_byte), Some(HighlightKind::Macro));
    assert_eq!(kind_at(editor, line1), Some(HighlightKind::Keyword), "tree-sitter's colours stay elsewhere");
    let e_byte = line1 + "let mut ".len();
    assert_eq!(editor.semantic.mutable, vec![(e_byte, e_byte + 'é'.len_utf8())]);
    // Still covers every byte, which the canvas relies on.
    let covered: usize = editor.highlights.iter().map(|s| s.end - s.start).sum();
    assert_eq!(covered, SEMANTIC_SRC.len());
}

#[test]
fn semantic_tokens_slide_with_edits_and_a_stale_reply_is_dropped() {
    let (_files, mut state, rs, mut rx) = formatting_project("semantic-edit", SEMANTIC_SRC);
    semantic_tokens(&mut state, &rs, vec![token(1, 16, 3, Some(HighlightKind::Macro), false)]);
    let line1 = SEMANTIC_SRC.find("let").unwrap();
    let vec_byte = line1 + "let mut é = ".len();

    // Type at the start of the file; the macro colour moves with `vec`.
    {
        let editor = find_editor_mut(&mut state, &rs).unwrap();
        editor.cursor = CursorPos { line: 0, col: 0 };
    }
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "//\n".into(), pane: Pane::Primary });
    assert_eq!(kind_at(find_editor(&state, &rs).unwrap(), vec_byte + 3), Some(HighlightKind::Macro));

    // A reply for the text before that edit is ignored...
    semantic_tokens(&mut state, &rs, vec![token(0, 0, 2, Some(HighlightKind::Type), false)]);
    assert_ne!(kind_at(find_editor(&state, &rs).unwrap(), 0), Some(HighlightKind::Type));

    // ...and the settled edit asks again.
    let _ = semantic_requested(&mut rx);
    flush_pending_edits(&mut state);
    assert!(semantic_requested(&mut rx));
    semantic_tokens(&mut state, &rs, vec![token(0, 0, 2, Some(HighlightKind::Type), false)]);
    assert_eq!(kind_at(find_editor(&state, &rs).unwrap(), 0), Some(HighlightKind::Type));
}

#[test]
fn switching_semantic_highlighting_off_restores_tree_sitter_colours() {
    let (_files, mut state, rs, mut rx) = formatting_project("semantic-toggle", SEMANTIC_SRC);
    semantic_tokens(&mut state, &rs, vec![token(1, 16, 3, Some(HighlightKind::Macro), true)]);
    let base = find_editor(&state, &rs).unwrap().base_highlights.clone();

    let _ = update_impl(&mut state, Message::ToggleSemanticHighlighting);

    let editor = find_editor(&state, &rs).unwrap();
    assert_eq!(*editor.highlights, *base);
    assert!(editor.semantic.is_empty());
    let _ = semantic_requested(&mut rx);
    flush_pending_edits(&mut state);
    let _ = update_impl(&mut state, Message::EditorInsertText { text: " ".into(), pane: Pane::Primary });
    flush_pending_edits(&mut state);
    assert!(!semantic_requested(&mut rx), "not asked for while off");
}

#[test]
fn undo_drops_semantic_tokens_that_described_other_text() {
    let (_files, mut state, rs, _rx) = formatting_project("semantic-undo", SEMANTIC_SRC);
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "x".into(), pane: Pane::Primary });
    semantic_tokens(&mut state, &rs, vec![]);
    flush_pending_edits(&mut state);
    let seq = find_editor(&state, &rs).unwrap().edit_seq();
    find_editor_mut(&mut state, &rs).unwrap().semantic_request = Some(seq);
    semantic_tokens(&mut state, &rs, vec![token(1, 16, 3, Some(HighlightKind::Macro), true)]);
    assert!(!find_editor(&state, &rs).unwrap().semantic.is_empty());

    let _ = update_impl(&mut state, Message::EditorUndo { pane: Pane::Primary });

    assert!(find_editor(&state, &rs).unwrap().semantic.is_empty());
}

// --- Code folding (kit #11) ---

const FOLD_SRC: &str = "fn a() {\n    one();\n    two();\n}\n\nfn b() {\n    three();\n}\n";

fn fold_project(tag: &str) -> (TempFiles, State, PathBuf) {
    let (files, mut state, rs, _py) = two_language_project(tag);
    std::fs::write(&rs, FOLD_SRC).unwrap();
    open_or_focus_file(&mut state, rs.clone());
    (files, state, rs)
}

fn fold_editor<'a>(state: &'a State, path: &Path) -> &'a EditorState {
    find_editor(state, path).unwrap()
}

#[test]
fn fold_ranges_come_from_the_syntax_tree() {
    let (_files, state, rs) = fold_project("fold-ranges");
    assert_eq!(*fold_editor(&state, &rs).fold_ranges, vec![(0, 2), (5, 6)]);
}

#[test]
fn folding_hides_the_body_and_the_caret_steps_over_it() {
    let (_files, mut state, rs) = fold_project("fold-toggle");
    let _ = update_impl(&mut state, Message::ToggleFold { line: 0, pane: Pane::Primary });
    let editor = fold_editor(&state, &rs);
    assert_eq!(*editor.hidden, vec![(1, 2)]);
    assert!(editor.is_line_hidden(1) && !editor.is_line_hidden(3));

    let _ = update_impl(&mut state, Message::EditorMove { dir: Direction::Down, extend: false, pane: Pane::Primary });
    assert_eq!(fold_editor(&state, &rs).cursor.line, 3, "Down goes past the folded lines");
    let _ = update_impl(&mut state, Message::EditorMove { dir: Direction::Up, extend: false, pane: Pane::Primary });
    assert_eq!(fold_editor(&state, &rs).cursor.line, 0, "Up lands on the fold's first line");

    let _ = update_impl(&mut state, Message::ToggleFold { line: 0, pane: Pane::Primary });
    assert!(fold_editor(&state, &rs).hidden.is_empty());
}

#[test]
fn fold_at_cursor_folds_the_innermost_range_and_moves_a_hidden_caret_up() {
    let (_files, mut state, rs) = fold_project("fold-at-cursor");
    find_editor_mut(&mut state, &rs).unwrap().cursor = CursorPos { line: 6, col: 6 };
    let _ = update_impl(&mut state, Message::FoldAtCursor { pane: Pane::Primary });
    let editor = fold_editor(&state, &rs);
    assert_eq!(editor.folded.iter().map(|(&s, &e)| (s, e)).collect::<Vec<_>>(), vec![(5, 6)]);
    assert_eq!(editor.cursor, CursorPos { line: 5, col: 6 });

    let _ = update_impl(&mut state, Message::UnfoldAtCursor { pane: Pane::Primary });
    assert!(fold_editor(&state, &rs).folded.is_empty());
}

#[test]
fn folds_move_with_lines_inserted_above_and_open_when_their_body_is_edited() {
    let (_files, mut state, rs) = fold_project("fold-edit");
    let _ = update_impl(&mut state, Message::ToggleFold { line: 5, pane: Pane::Primary });
    // A new line at the top pushes the fold down a line.
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "// x\n".into(), pane: Pane::Primary });
    assert_eq!(*fold_editor(&state, &rs).hidden, vec![(7, 7)]);
    assert_eq!(fold_editor(&state, &rs).fold_range_at(6), Some((6, 7)));

    // Typing on the folded header keeps it folded.
    find_editor_mut(&mut state, &rs).unwrap().cursor = CursorPos { line: 6, col: 4 };
    let _ = update_impl(&mut state, Message::EditorTypeChar { ch: 'z', pane: Pane::Primary });
    assert_eq!(*fold_editor(&state, &rs).hidden, vec![(7, 7)]);

    // An edit inside the hidden body (a replace-all, a server edit) opens it.
    let edits = vec![text_edit(7, 4, 9, "four")];
    assert!(find_editor_mut(&mut state, &rs).unwrap().apply_text_edits(&edits));
    assert!(fold_editor(&state, &rs).hidden.is_empty());
}

#[test]
fn jumping_to_a_hidden_line_unfolds_it() {
    let (_files, mut state, rs) = fold_project("fold-reveal");
    let _ = update_impl(&mut state, Message::FoldAll);
    assert_eq!(*fold_editor(&state, &rs).hidden, vec![(1, 2), (6, 6)]);

    let _ = goto_line(&mut state, 7);

    let editor = fold_editor(&state, &rs);
    assert_eq!(editor.cursor.line, 6);
    assert_eq!(*editor.hidden, vec![(1, 2)], "only the fold hiding the target opened");
}

#[test]
fn a_settled_reparse_keeps_folds_whose_range_still_exists() {
    let (_files, mut state, rs) = fold_project("fold-settle");
    let _ = update_impl(&mut state, Message::ToggleFold { line: 0, pane: Pane::Primary });
    find_editor_mut(&mut state, &rs).unwrap().cursor = CursorPos { line: 7, col: 1 };
    let _ = update_impl(&mut state, Message::EditorInsertText { text: "\nfn c() {\n    four();\n}".into(), pane: Pane::Primary });
    flush_pending_edits(&mut state);
    let result = state.highlight_jobs.pop().unwrap().run();
    let _ = update_impl(&mut state, Message::HighlightsReady(Box::new(result)));

    let editor = fold_editor(&state, &rs);
    assert_eq!(*editor.fold_ranges, vec![(0, 2), (5, 6), (8, 9)]);
    assert_eq!(*editor.hidden, vec![(1, 2)]);
}

// --- Smooth scrolling (kit #16) ---

fn long_file_project(tag: &str) -> (TempFiles, State, PathBuf) {
    let (files, mut state, rs, _py) = two_language_project(tag);
    std::fs::write(&rs, "fn x() {}\n".repeat(400)).unwrap();
    open_or_focus_file(&mut state, rs.clone());
    let editor = find_editor_mut(&mut state, &rs).unwrap();
    editor.viewport_height = 400.0;
    editor.viewport_width = 600.0;
    (files, state, rs)
}

#[test]
fn wheel_notches_add_up_and_the_view_glides_to_them() {
    let (_files, mut state, rs) = long_file_project("smooth-wheel");
    let _ = update_impl(&mut state, Message::EditorWheel { pane: Pane::Primary, dx: 0.0, dy: 60.0 });
    let _ = update_impl(&mut state, Message::EditorWheel { pane: Pane::Primary, dx: 0.0, dy: 60.0 });
    let anim = find_editor(&state, &rs).unwrap().scroll_anim.unwrap();
    assert_eq!(anim.target_y, 120.0);
    assert!(scroll_animating(&state));

    let start = anim.last_frame;
    let _ = update_impl(&mut state, Message::ScrollFrame(start + Duration::from_millis(16)));
    let partway = find_editor(&state, &rs).unwrap().scroll_offset;
    assert!(partway > 0.0 && partway < 120.0, "moved partway: {partway}");

    // About a third of a second of 60 Hz frames gets there.
    for frame in 2..=20u64 {
        let _ = update_impl(&mut state, Message::ScrollFrame(start + Duration::from_millis(16 * frame)));
    }
    let editor = find_editor(&state, &rs).unwrap();
    assert_eq!(editor.scroll_offset, 120.0);
    assert!(editor.scroll_anim.is_none(), "done once it arrives");
    assert!(!scroll_animating(&state));
}

#[test]
fn wheel_scrolling_stops_at_the_top_and_bottom() {
    let (_files, mut state, rs) = long_file_project("smooth-wheel-clamp");
    let _ = update_impl(&mut state, Message::EditorWheel { pane: Pane::Primary, dx: -60.0, dy: -60.0 });
    let anim = find_editor(&state, &rs).unwrap().scroll_anim.unwrap();
    assert_eq!((anim.target_x, anim.target_y), (0.0, 0.0));

    let _ = update_impl(&mut state, Message::EditorWheel { pane: Pane::Primary, dx: 0.0, dy: 1_000_000.0 });
    let target = find_editor(&state, &rs).unwrap().scroll_anim.unwrap().target_y;
    let bottom = editor_canvas::content_height(401, state.editor_font_size) - 400.0;
    assert_eq!(target, bottom);
}

#[test]
fn moving_the_caret_off_screen_takes_over_from_a_wheel_glide() {
    let (_files, mut state, rs) = long_file_project("smooth-wheel-caret");
    let _ = update_impl(&mut state, Message::EditorWheel { pane: Pane::Primary, dx: 0.0, dy: 600.0 });
    let _ = goto_line(&mut state, 300);
    assert!(find_editor(&state, &rs).unwrap().scroll_anim.is_none());
}

// --- Peek Definition (kit #16) ---

/// `main.rs` (open, with a ready rust-analyzer on `rx`) calling into
/// `lib.rs` (on disk, not open).
fn peek_project(tag: &str) -> (TempFiles, State, PathBuf, PathBuf, mpsc::Receiver<LspCommand>) {
    let (files, state, rs, rx) = formatting_project(tag, "fn main() {\n    helper();\n}\n");
    let lib = files.dir.join("lib.rs");
    std::fs::write(&lib, "// lib\n\npub fn helper() {\n    println!(\"hi\");\n}\n").unwrap();
    (files, state, rs, lib, rx)
}

fn definition_reply(state: &mut State, from: &Path, line: u32, character: u32, target: &Path, target_line: u32) {
    let key = (state.root.clone(), LspLanguage::Rust);
    let location = lsp::Location {
        uri: lsp::Url::from_file_path(target).unwrap(),
        range: lsp::Range {
            start: lsp::Position { line: target_line, character: 7 },
            end: lsp::Position { line: target_line, character: 13 },
        },
    };
    let uri = lsp::Url::from_file_path(from).unwrap();
    let _ = update_impl(state, Message::Lsp(key, LspEvent::Definition { uri, line, character, locations: vec![location] }));
}

#[test]
fn peek_definition_opens_an_editable_inline_view_without_leaving_the_file() {
    let (_files, mut state, rs, lib, mut rx) = peek_project("peek-open");
    let _ = update_impl(&mut state, Message::PeekDefinition { line: 1, col: 6 });
    let asked = std::iter::from_fn(|| rx.try_recv().ok())
        .any(|c| matches!(c, LspCommand::GotoDefinition { line: 1, character: 6, .. }));
    assert!(asked);

    definition_reply(&mut state, &rs, 1, 6, &lib, 2);

    let peek = state.peek.clone().expect("peek open");
    assert_eq!(peek.path, lib);
    assert_eq!(active_file_path(&state), Some(rs.clone()), "still on the file it was opened from");
    assert_eq!(state.active_pane, Pane::Solo(peek.id), "the peek has the keyboard");
    let view = effective_view(&state, find_editor(&state, &lib).unwrap(), Pane::Solo(peek.id));
    assert_eq!(view.cursor, CursorPos { line: 2, col: 7 });

    // It's a real editor: typing in it edits lib.rs.
    let _ = update(&mut state, Message::EditorTypeChar { ch: 'x', pane: Pane::Solo(peek.id) });
    assert!(find_editor(&state, &lib).unwrap().document.line_text(2).starts_with("pub fn xhelper"));
}

#[test]
fn escape_closes_the_peek_and_the_tab_it_opened() {
    let (_files, mut state, rs, lib, _rx) = peek_project("peek-close");
    let _ = update_impl(&mut state, Message::PeekDefinition { line: 1, col: 6 });
    definition_reply(&mut state, &rs, 1, 6, &lib, 2);
    let id = state.peek.as_ref().unwrap().id;

    let _ = update_impl(&mut state, Message::EscapePressed);

    assert!(state.peek.is_none());
    assert!(!state.solo_windows.contains_key(&id));
    assert!(find_editor(&state, &lib).is_none(), "the background tab went with it");
    assert!(!state.closed_tabs.contains(&TabKey::File(lib)), "not offered as a closed tab to reopen");
    assert_eq!(state.active_pane, Pane::Primary);
}

#[test]
fn an_edited_peek_keeps_its_tab_when_closed() {
    let (_files, mut state, rs, lib, _rx) = peek_project("peek-close-dirty");
    let _ = update_impl(&mut state, Message::PeekDefinition { line: 1, col: 6 });
    definition_reply(&mut state, &rs, 1, 6, &lib, 2);
    let id = state.peek.as_ref().unwrap().id;
    let _ = update(&mut state, Message::EditorTypeChar { ch: 'x', pane: Pane::Solo(id) });

    let _ = update_impl(&mut state, Message::ClosePeek);

    assert!(find_editor(&state, &lib).is_some_and(|e| e.document.is_dirty()));
}

#[test]
fn open_moves_to_the_definition_where_the_peek_caret_was() {
    let (_files, mut state, rs, lib, _rx) = peek_project("peek-open-tab");
    let _ = update_impl(&mut state, Message::PeekDefinition { line: 1, col: 6 });
    definition_reply(&mut state, &rs, 1, 6, &lib, 2);
    let id = state.peek.as_ref().unwrap().id;
    let _ = update(&mut state, Message::EditorMove { dir: Direction::Down, extend: false, pane: Pane::Solo(id) });

    let _ = update_impl(&mut state, Message::OpenPeekedDefinition);

    assert!(state.peek.is_none());
    assert_eq!(active_file_path(&state), Some(lib.clone()));
    assert_eq!(find_editor(&state, &lib).unwrap().cursor.line, 3);
}

#[test]
fn switching_tabs_closes_the_peek_and_plain_go_to_definition_still_navigates() {
    let (_files, mut state, rs, lib, _rx) = peek_project("peek-switch");
    let _ = update(&mut state, Message::PeekDefinition { line: 1, col: 6 });
    definition_reply(&mut state, &rs, 1, 6, &lib, 2);
    assert!(state.peek.is_some());

    let _ = update(&mut state, Message::GoToDefinition { line: 1, col: 6 });
    definition_reply(&mut state, &rs, 1, 6, &lib, 2);
    let _ = update(&mut state, Message::Noop);

    assert_eq!(active_file_path(&state), Some(lib));
    assert!(state.peek.is_none(), "closed once its file isn't the one showing");
}

/// `n` files `f0.txt..` in a fresh temp dir, removed on drop.
struct ManyFiles {
    dir: PathBuf,
    paths: Vec<PathBuf>,
}

impl ManyFiles {
    fn new(tag: &str, n: usize) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "devscribe-many-test-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id(),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = (0..n)
            .map(|i| {
                let path = dir.join(format!("f{i}.txt"));
                std::fs::write(&path, format!("{i}")).unwrap();
                path
            })
            .collect();
        Self { dir, paths }
    }

    fn key(&self, i: usize) -> TabKey {
        TabKey::File(self.paths[i].clone())
    }
}

impl Drop for ManyFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn tab_order(state: &State) -> Vec<TabKey> {
    state.open_tabs.iter().map(|t| t.key()).collect()
}

#[test]
fn dragging_a_tab_onto_another_moves_it_there() {
    let files = ManyFiles::new("drag", 3);
    let mut state = State::default();
    for path in &files.paths {
        open_or_focus_file(&mut state, path.clone());
    }

    let _ = update(&mut state, Message::TabPressed(files.key(0)));
    assert_eq!(state.active_tab, Some(files.key(0)), "a press selects the tab");
    let _ = update(&mut state, Message::TabHoverStart(files.key(2)));
    assert_eq!(tab_order(&state), vec![files.key(1), files.key(2), files.key(0)]);
    assert!(state.tab_hover.is_none(), "no hover preview while dragging");

    // The tab that slid under the cursor after the move doesn't bounce it back.
    let _ = update(&mut state, Message::TabHoverStart(files.key(2)));
    assert_eq!(tab_order(&state), vec![files.key(1), files.key(2), files.key(0)]);

    let _ = update(&mut state, Message::TabDragEnded);
    let _ = update(&mut state, Message::TabHoverStart(files.key(1)));
    assert_eq!(
        tab_order(&state),
        vec![files.key(1), files.key(2), files.key(0)],
        "hovering after the release moves nothing"
    );
}

#[test]
fn dragging_back_over_a_tab_after_returning_to_the_dragged_one_moves_it_again() {
    let files = ManyFiles::new("drag-back", 2);
    let mut state = State::default();
    for path in &files.paths {
        open_or_focus_file(&mut state, path.clone());
    }
    let _ = update(&mut state, Message::TabPressed(files.key(0)));
    let _ = update(&mut state, Message::TabHoverStart(files.key(1)));
    assert_eq!(tab_order(&state), vec![files.key(1), files.key(0)]);
    let _ = update(&mut state, Message::TabHoverStart(files.key(0)));
    let _ = update(&mut state, Message::TabHoverStart(files.key(1)));
    assert_eq!(tab_order(&state), vec![files.key(0), files.key(1)]);
}

#[test]
fn close_tabs_to_right_skips_pinned_tabs() {
    let files = ManyFiles::new("close-right", 4);
    let mut state = State::default();
    for path in &files.paths {
        open_or_focus_file(&mut state, path.clone());
    }
    state.pinned_tabs.insert(files.paths[3].clone());
    let _ = close_tabs_to_right(&mut state, &files.key(1));
    assert_eq!(tab_order(&state), vec![files.key(0), files.key(1), files.key(3)]);
}

#[test]
fn tab_limit_closes_the_least_recently_used_saved_unpinned_tab() {
    let files = ManyFiles::new("limit", 4);
    let mut state = State::default();
    state.tab_limit = 3;
    for path in &files.paths[..3] {
        open_or_focus_file(&mut state, path.clone());
    }
    // f0 is the oldest, but pinned; f1 is next, but dirty.
    state.pinned_tabs.insert(files.paths[0].clone());
    find_editor_mut(&mut state, &files.paths[1]).unwrap().insert_text("x");

    open_or_focus_file(&mut state, files.paths[3].clone());
    assert_eq!(tab_order(&state), vec![files.key(0), files.key(1), files.key(3)]);
    assert_eq!(state.closed_tabs.last(), Some(&files.key(2)), "reopenable like any other close");
}

#[test]
fn tab_limit_is_exceeded_rather_than_closing_unsaved_work() {
    let files = ManyFiles::new("limit-dirty", 3);
    let mut state = State::default();
    state.tab_limit = 2;
    for path in &files.paths[..2] {
        open_or_focus_file(&mut state, path.clone());
        find_editor_mut(&mut state, path).unwrap().insert_text("x");
    }
    open_or_focus_file(&mut state, files.paths[2].clone());
    assert_eq!(state.open_tabs.len(), 3);
}

#[test]
fn lowering_the_tab_limit_closes_extra_tabs_right_away() {
    let files = ManyFiles::new("limit-lower", 4);
    let mut state = State::default();
    for path in &files.paths {
        open_or_focus_file(&mut state, path.clone());
    }
    let _ = update(&mut state, Message::SetTabLimit(2));
    assert_eq!(tab_order(&state), vec![files.key(2), files.key(3)]);
}

#[test]
fn tab_context_menu_opens_at_the_cursor_and_acts_on_its_own_tab() {
    let files = ManyFiles::new("tab-menu", 3);
    let mut state = State::default();
    for path in &files.paths {
        open_or_focus_file(&mut state, path.clone());
    }
    state.mouse_pos = iced::Point::new(120.0, 30.0);
    let _ = update(&mut state, Message::OpenTabContext(files.key(0)));
    let menu = state.tab_ctx_menu.clone().unwrap();
    assert_eq!((menu.key, menu.x, menu.y), (files.key(0), 120.0, 30.0));

    let _ = update(&mut state, Message::TabMenu(TabMenuAction::CloseToRight));
    assert!(state.tab_ctx_menu.is_none(), "running a row closes the menu");
    assert_eq!(tab_order(&state), vec![files.key(0)]);
}

#[test]
fn tab_context_menu_close_others_keeps_the_clicked_tab_and_focuses_it() {
    let files = ManyFiles::new("tab-menu-others", 3);
    let mut state = State::default();
    for path in &files.paths {
        open_or_focus_file(&mut state, path.clone());
    }
    let _ = update(&mut state, Message::OpenTabContext(files.key(1)));
    let _ = update(&mut state, Message::TabMenu(TabMenuAction::CloseOthers));
    assert_eq!(tab_order(&state), vec![files.key(1)]);
    assert_eq!(state.active_tab, Some(files.key(1)));
}

#[test]
fn escape_closes_the_tab_context_menu() {
    let files = ManyFiles::new("tab-menu-esc", 1);
    let mut state = State::default();
    open_or_focus_file(&mut state, files.paths[0].clone());
    let _ = update(&mut state, Message::OpenTabContext(files.key(0)));
    let _ = update(&mut state, Message::EscapePressed);
    assert!(state.tab_ctx_menu.is_none());
}

#[test]
fn double_click_on_empty_tab_bar_opens_an_untitled_tab() {
    let mut state = State::default();
    let _ = update(&mut state, Message::NewUntitledTab);
    assert_eq!(state.open_tabs.len(), 1);
    assert!(matches!(&state.active_tab, Some(TabKey::File(p)) if p.to_string_lossy().starts_with("Untitled-")));
}

#[test]
fn tab_bar_viewport_reports_which_ends_hide_tabs() {
    let vp = TabBarViewport { offset: 0.0, width: 300.0, content_width: 300.0 };
    assert!(!vp.hidden_left() && !vp.hidden_right());
    let vp = TabBarViewport { offset: 0.0, width: 300.0, content_width: 500.0 };
    assert!(!vp.hidden_left() && vp.hidden_right());
    let vp = TabBarViewport { offset: 200.0, width: 300.0, content_width: 500.0 };
    assert!(vp.hidden_left() && !vp.hidden_right());
}

#[test]
fn exited_after_ready_marks_the_server_crashed_and_drops_its_connection() {
    let (_files, mut state, rs, _py) = two_language_project("lsp-crash");
    open_or_focus_file(&mut state, rs.clone());
    let key = (state.root.clone(), LspLanguage::Rust);
    let (tx, _rx) = mpsc::channel(16);
    state.lsp_servers.insert(key.clone(), LspServer::ready_for_test().with_sender_for_test(tx));
    assert!(lsp_ready_for(&state, &rs));

    let _ = update_impl(&mut state, Message::Lsp(key.clone(), LspEvent::Exited("exited unexpectedly — see log".into())));

    assert!(matches!(&state.lsp_servers[&key].status, LspStatus::Crashed(reason) if reason.contains("see log")));
    assert!(!lsp_ready_for(&state, &rs), "a crashed server must not be sent requests");
    assert!(state.toasts.iter().any(|t| t.message.contains("rust-analyzer crashed")));
    let (_, label) = active_lsp_status(&state).describe(active_server_name(&state), active_palette(&state));
    assert_eq!(label, "rust-analyzer crashed");
}

#[test]
fn exited_from_a_worker_that_was_already_restarted_is_ignored() {
    let (_files, mut state, _rs, _py) = two_language_project("lsp-crash-stale");
    let key = (state.root.clone(), LspLanguage::Rust);
    state.lsp_servers.insert(key.clone(), LspServer::starting_for_test());

    let _ = update_impl(&mut state, Message::Lsp(key.clone(), LspEvent::Exited("old worker".into())));

    assert!(matches!(state.lsp_servers[&key].status, LspStatus::Starting));
    assert!(state.toasts.is_empty());
}

#[test]
fn restarting_a_server_gives_it_a_new_worker_and_starts_it_over() {
    let (_files, mut state, rs, _py) = two_language_project("lsp-restart");
    open_or_focus_file(&mut state, rs.clone());
    let key = (state.root.clone(), LspLanguage::Rust);
    state.lsp_servers.insert(key.clone(), LspServer::ready_for_test());
    let _ = update_impl(&mut state, Message::Lsp(key.clone(), LspEvent::Exited("boom".into())));
    let before = state.lsp_servers[&key].restart_token_for_test();

    let _ = update_impl(&mut state, Message::RestartLanguageServer(key.clone()));

    let server = &state.lsp_servers[&key];
    assert_eq!(server.restart_token_for_test(), before + 1, "a new token changes the subscription key");
    assert!(matches!(server.status, LspStatus::Starting));
}

#[test]
fn restarting_a_server_not_in_the_pool_does_nothing() {
    let (_files, mut state, _rs, _py) = two_language_project("lsp-restart-missing");
    let key = (state.root.clone(), LspLanguage::Rust);
    let _ = update_impl(&mut state, Message::RestartLanguageServer(key.clone()));
    assert!(!state.lsp_servers.contains_key(&key));
}

#[test]
fn background_servers_are_counted_apart_from_the_active_one() {
    let (_files, mut state, rs, _py) = two_language_project("lsp-background");
    open_or_focus_file(&mut state, rs.clone());
    let root = state.root.clone();
    // The active server's own trouble isn't the background chip's business.
    state.lsp_servers.insert((root.clone(), LspLanguage::Rust), LspServer::starting_for_test());
    state.lsp_servers.insert((root.clone(), LspLanguage::Python), LspServer::ready_for_test().with_progress_for_test("1", "Indexing"));
    state.lsp_servers.insert((root.clone(), LspLanguage::Cpp), LspServer::ready_for_test());
    state.lsp_servers.insert((PathBuf::from("/other"), LspLanguage::Java), LspServer::ready_for_test());
    let java = (PathBuf::from("/other"), LspLanguage::Java);
    let _ = update_impl(&mut state, Message::Lsp(java, LspEvent::Exited("boom".into())));

    assert_eq!(background_lsp(&state), BackgroundLsp { count: 3, failed: 1, busy: 1 });
}

#[test]
fn server_summaries_list_the_active_one_first_then_this_project_then_others() {
    let (_files, mut state, _rs, py) = two_language_project("lsp-summaries");
    open_or_focus_file(&mut state, py.clone());
    let root = state.root.clone();
    state.lsp_servers.insert((PathBuf::from("/other"), LspLanguage::Cpp), LspServer::ready_for_test());
    state.lsp_servers.insert((root.clone(), LspLanguage::Rust), LspServer::ready_for_test());
    state.lsp_servers.insert((root.clone(), LspLanguage::Python), LspServer::ready_for_test());

    let summaries = lsp_server_summaries(&state);
    let order: Vec<_> = summaries.iter().map(|s| (s.key.1, s.active, s.other_project)).collect();
    assert_eq!(
        order,
        vec![(LspLanguage::Python, true, false), (LspLanguage::Rust, false, false), (LspLanguage::Cpp, false, true)]
    );

    state.lsp_enabled = false;
    assert!(lsp_server_summaries(&state).is_empty(), "nothing to list with servers switched off");
}

#[test]
fn palette_offers_restarting_the_active_files_server_once_it_exists() {
    let (_files, mut state, rs, _py) = two_language_project("lsp-palette-restart");
    open_or_focus_file(&mut state, rs.clone());
    let label = "Restart Language Server (rust-analyzer)";
    assert!(!all_palette_entries(&state).iter().any(|e| e.label == label), "no server yet, nothing to restart");

    let key = (state.root.clone(), LspLanguage::Rust);
    state.lsp_servers.insert(key.clone(), LspServer::ready_for_test());
    let _ = update_impl(&mut state, Message::Lsp(key, LspEvent::Exited("boom".into())));
    assert!(all_palette_entries(&state).iter().any(|e| e.label == label), "offered for a crashed server too");
}

/// `f0` in the primary pane, `f1` in the split, `f2` (and `f3`) only in the tab bar.
fn split_state(files: &ManyFiles) -> State {
    let mut state = State::default();
    for path in &files.paths {
        open_or_focus_file(&mut state, path.clone());
    }
    let _ = update(&mut state, Message::TabPressed(files.key(0)));
    let _ = update(&mut state, Message::TabDragEnded);
    open_or_focus_file_in_split(&mut state, files.paths[1].clone());
    state
}

fn panes(state: &State) -> (Option<TabKey>, Option<TabKey>) {
    (state.active_tab.clone(), state.split_tab.clone())
}

#[test]
fn a_pressed_tab_replaces_the_focused_panes_file() {
    let files = ManyFiles::new("split-press", 4);
    let mut state = split_state(&files);

    let _ = update(&mut state, Message::EditorClick { line: 0, col: 0, extend: false, pane: Pane::Split });
    let _ = update(&mut state, Message::TabPressed(files.key(2)));
    assert_eq!(panes(&state), (Some(files.key(0)), Some(files.key(2))), "right pane focused: only it changes");
    assert_eq!(state.active_pane, Pane::Split, "and it stays focused");

    let _ = update(&mut state, Message::EditorClick { line: 0, col: 0, extend: false, pane: Pane::Primary });
    let _ = update(&mut state, Message::TabPressed(files.key(3)));
    assert_eq!(panes(&state), (Some(files.key(3)), Some(files.key(2))), "left pane focused: only it changes");
}

#[test]
fn pressing_the_other_panes_tab_moves_focus_and_keeps_the_split() {
    let files = ManyFiles::new("split-other", 2);
    let mut state = split_state(&files);
    let both = (Some(files.key(0)), Some(files.key(1)));

    let _ = update(&mut state, Message::TabPressed(files.key(1)));
    assert_eq!((panes(&state), state.active_pane), (both.clone(), Pane::Split));
    let _ = update(&mut state, Message::TabPressed(files.key(0)));
    assert_eq!((panes(&state), state.active_pane), (both, Pane::Primary));
}

#[test]
fn files_opened_by_any_route_land_in_the_focused_pane() {
    let files = ManyFiles::new("split-open", 4);
    let mut state = split_state(&files);
    // A preview has no text editor to click; pressing its pane is enough.
    let _ = update(&mut state, Message::PaneFocused(Pane::Split));

    let _ = update(&mut state, Message::SelectFile(files.paths[2].clone()));
    assert_eq!(panes(&state), (Some(files.key(0)), Some(files.key(2))));
    let _ = cycle_tab(&mut state, 1);
    assert_eq!(panes(&state), (Some(files.key(0)), Some(files.key(3))), "cycling starts from the focused pane's tab");
}

#[test]
fn diff_and_search_open_in_the_primary_pane_and_leave_the_split_alone() {
    let files = ManyFiles::new("split-diff", 3);
    let mut state = split_state(&files);
    let _ = update(&mut state, Message::PaneFocused(Pane::Split));

    let diff = TabKey::Diff(files.paths[2].clone());
    let _ = update(&mut state, Message::OpenDiffFor(files.paths[2].clone()));
    assert_eq!(panes(&state), (Some(diff), Some(files.key(1))));
    assert_eq!(state.active_pane, Pane::Primary);

    let _ = update(&mut state, Message::PaneFocused(Pane::Split));
    let _ = update(&mut state, Message::FocusSearchTab);
    assert_eq!(panes(&state), (Some(TabKey::Search), Some(files.key(1))));
    assert_eq!(state.active_pane, Pane::Primary);
}

#[test]
fn closing_the_split_returns_focus_to_the_primary_pane() {
    let files = ManyFiles::new("split-close", 3);
    let mut state = split_state(&files);
    let _ = update(&mut state, Message::PaneFocused(Pane::Split));
    let _ = update(&mut state, Message::ToggleSplitView);
    assert_eq!(state.active_pane, Pane::Primary);

    let _ = update(&mut state, Message::TabPressed(files.key(2)));
    assert_eq!(panes(&state), (Some(files.key(2)), None));
}

#[test]
fn a_quickshell_config_is_offered_its_settings_file_once() {
    let files = TempFiles::new("qmlls-ini");
    let path = files.dir.join("shell.qml");
    std::fs::write(&path, "import QtQuick\n").unwrap();
    let mut state = State { welcome_open: false, lsp_enabled: true, root: files.dir.clone(), ..State::default() };
    state.qmlls_ini_offered.clear();
    open_or_focus_file(&mut state, path);
    touch_active_lsp(&mut state);
    touch_active_lsp(&mut state);
    let offers: Vec<_> = state.toasts.iter().filter_map(|toast| toast.action.as_ref()).map(|action| (*action.message).clone()).collect();
    let [Message::CreateQmllsIni(config)] = offers.as_slice() else { panic!("{offers:?}") };
    assert_eq!(*config, files.dir);
    let in_palette = |state: &State| all_palette_entries(state).iter().any(|entry| entry.label.starts_with("QML: Create"));
    assert!(in_palette(&state), "still there once the notice is gone");

    let _ = update(&mut state, offers[0].clone());
    assert_eq!(std::fs::read_to_string(files.dir.join(".qmlls.ini")).unwrap(), "");
    assert!(!in_palette(&state));
}

#[test]
fn other_module_folders_restart_the_qml_server() {
    let files = TempFiles::new("qml-folders");
    let path = files.dir.join("shell.qml");
    std::fs::write(&path, "").unwrap();
    let mut state = State { welcome_open: false, lsp_enabled: true, root: files.dir.clone(), ..State::default() };
    lsp_pool::refresh_project_tools(&mut state);
    let key = (files.dir.clone(), LspLanguage::Qml);
    let ready = |state: &State| matches!(state.lsp_servers[&key].status, LspStatus::Ready);
    state.lsp_servers.insert(key.clone(), LspServer::ready_for_test().with_folders_for_test(state.desktop_project.qml_folders()));
    refresh_server_folders(&mut state);
    assert!(ready(&state), "nothing changed");

    let modules = files.dir.join("vfs/id");
    std::fs::create_dir_all(modules.join("qs")).unwrap();
    std::os::unix::fs::symlink(modules.join(".qmlls.ini"), files.dir.join(".qmlls.ini")).unwrap();
    refresh_server_folders(&mut state);
    assert!(!ready(&state), "Quickshell has generated the modules");
}

#[test]
fn a_new_project_from_a_template_is_opened() {
    let files = TempFiles::new("template-open");
    let mut state = State { welcome_open: true, ..State::default() };
    let template = devscribe_core::templates::Template::Quickshell;
    let _ = update(&mut state, Message::TemplateFolderPicked(template, Some(files.dir.clone())));
    assert!(files.dir.join("shell.qml").is_file());
    assert_eq!(state.loading_project.as_ref().map(|loading| loading.path.clone()), Some(files.dir.clone()));

    // A second time would overwrite it.
    state.loading_project = None;
    let _ = update(&mut state, Message::TemplateFolderPicked(template, Some(files.dir.clone())));
    assert!(state.loading_project.is_none());
    assert_eq!(state.toasts.last().unwrap().kind, ToastKind::Error);
}

#[test]
fn a_file_without_a_language_server_says_so() {
    let files = TempFiles::new("no-server");
    for name in ["hyprlock.conf", "a.py"] {
        std::fs::write(files.dir.join(name), "").unwrap();
    }
    let mut state = State { welcome_open: false, lsp_enabled: true, root: files.dir.clone(), ..State::default() };
    let label = |state: &State| active_lsp_status(state).describe(active_server_name(state), active_palette(state)).1;
    open_or_focus_file(&mut state, files.dir.join("hyprlock.conf"));
    assert_eq!(label(&state), "no language server");
    open_or_focus_file(&mut state, files.dir.join("a.py"));
    assert!(label(&state).contains("starting"));
}

#[test]
fn a_checkers_problems_stay_apart_from_the_servers() {
    let files = TempFiles::new("file-check");
    let path = files.dir.join("a.service");
    std::fs::write(&path, "[Unit]\nBogus=1\n").unwrap();
    let mut state = State { welcome_open: false, root: files.dir.clone(), ..State::default() };
    open_or_focus_file(&mut state, path.clone());
    assert!(after_save_tasks(&mut state).is_some(), "checked when opened");
    assert!(after_save_tasks(&mut state).is_none(), "and only then");

    let problem = |message: &str| lsp::Diagnostic { message: message.into(), ..Default::default() };
    let _ = update(&mut state, Message::FileChecked(path.clone(), vec![problem("unit")]));
    let editor = find_editor_mut(&mut state, &path).unwrap();
    editor.set_server_diagnostics(LspLanguage::Shell, vec![problem("server")]);
    assert_eq!(editor.diagnostics.len(), 2);
    editor.clear_server_diagnostics();
    assert_eq!(editor.diagnostics.len(), 1);

    assert!(save_file_now(&mut state, &path));
    assert!(after_save_tasks(&mut state).is_some(), "checked again after saving");
}

#[test]
fn saving_a_plugins_file_reloads_it_only_when_asked_to() {
    let files = TempFiles::new("dms-reload");
    std::fs::write(files.dir.join("plugin.json"), r#"{"id": "devscribe-test", "component": "./A.qml"}"#).unwrap();
    let path = files.dir.join("A.qml");
    std::fs::write(&path, "").unwrap();
    let mut state = State { welcome_open: false, root: files.dir.clone(), reload_dms_plugins: false, ..State::default() };
    open_or_focus_file(&mut state, path.clone());
    assert!(save_file_now(&mut state, &path));
    assert!(after_save_tasks(&mut state).is_none());

    state.reload_dms_plugins = true;
    assert!(after_save_tasks(&mut state).is_none(), "nothing was saved since");
    assert!(save_file_now(&mut state, &path));
    assert!(after_save_tasks(&mut state).is_some());
}
