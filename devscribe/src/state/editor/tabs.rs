//! Opening, closing, switching and reopening tabs.

use super::*;

/// Finishes a Save As (`save_file_as`'s dialog result): repoints the tab
/// from `old_path` to `new_path` in place — no close/reopen, so no lost
/// cursor/undo/find state — then actually writes the content, since
/// (unlike a real on-disk rename) nothing existed at `new_path` before.
///
/// Reuses `rename_open_tab` for the repointing rather than duplicating it:
/// it already does exactly "update `editor.path`/`editor.document`'s path,
/// re-notify LSP old-close/new-open, fix up `active_tab`/any matching
/// `Diff` tab key," which is precisely the bookkeeping "turn a
/// synthetic-path tab into a real-path tab" needs too. The one thing it
/// doesn't do — `EditorState::new` only derives `language`/`highlights`
/// (and JSON parsing) once, at construction, from whatever path was
/// current then — matters much more here than for an ordinary rename
/// (going from no-extension-so-no-highlighting to a real language is the
/// whole point of this flow), so those get explicitly recomputed after.
/// Returns whether the file was written.
pub fn complete_save_as(state: &mut State, old_path: PathBuf, new_path: PathBuf) -> bool {
    let untitled = find_editor(state, &old_path).is_some_and(|e| e.document.path().is_none());
    rename_open_tab(state, &old_path, &new_path);
    let Some(editor) = find_editor_mut(state, &new_path) else {
        return false;
    };
    if let Some(charset) = editor.config.charset
        && untitled
        && editor.document.encoding() == devscribe_core::encoding::Encoding::Utf8
    {
        editor.document.set_encoding(charset);
    }
    editor.apply_save_rules(false);
    editor.language = new_path.extension().and_then(|e| e.to_str()).and_then(syntax::Language::from_extension);
    editor.resync_after_edit();

    let name = new_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match editor.save() {
        Ok(()) => {
            refresh_tree(state);
            refresh_changed_files(state);
            push_toast(state, ToastKind::Success, format!("Saved {name}"));
            true
        }
        Err(err) => {
            push_toast(state, ToastKind::Error, format!("Couldn't save {name}: {err}"));
            false
        }
    }
}

/// Whether `key` is currently on screen somewhere — the primary pane, the
/// split pane, or a solo window. A `File` tab also counts as visible when
/// its `Diff` tab is, since closing the file would take the diff with it.
fn tab_is_visible(state: &State, key: &TabKey) -> bool {
    let shown = |k: &TabKey| state.active_tab.as_ref() == Some(k) || state.split_tab.as_ref() == Some(k);
    if shown(key) {
        return true;
    }
    match key {
        TabKey::File(path) => {
            shown(&TabKey::Diff(path.clone())) || state.solo_windows.values().any(|w| &w.path == path)
        }
        _ => false,
    }
}

/// Whether `enforce_tab_limit` may close a tab on its own: not pinned, not on screen, no unsaved changes.
fn tab_is_auto_closable(state: &State, tab: &OpenTab) -> bool {
    let key = tab.key();
    let dirty = matches!(tab, OpenTab::File(editor) if editor.document.is_dirty());
    !dirty && !is_tab_pinned(state, &key) && !tab_is_visible(state, &key)
}

/// Keeps `open_tabs` within `State::tab_limit` (`0` = no limit) by closing
/// the least-recently-activated tabs that `tab_is_auto_closable` allows.
/// Closed tabs go on the reopen stack like any other close. If nothing
/// qualifies (everything dirty/pinned/visible), the limit is exceeded
/// rather than losing work.
pub fn enforce_tab_limit(state: &mut State) {
    let limit = state.tab_limit as usize;
    if limit == 0 || state.restoring_session {
        return;
    }
    while state.open_tabs.len() > limit {
        let victim = state
            .open_tabs
            .iter()
            .filter(|t| tab_is_auto_closable(state, t))
            .map(|t| t.key())
            .min_by_key(|k| state.tab_last_activated.get(k).copied().unwrap_or(0));
        let Some(victim) = victim else {
            return;
        };
        close_tab(state, &victim);
    }
}

/// Closes every tab to the right of `key` in the tab bar (pinned ones
/// excepted, same as `close_other_tabs`).
pub fn close_tabs_to_right(state: &mut State, key: &TabKey) -> iced::Task<Message> {
    let Some(pos) = state.open_tabs.iter().position(|t| &t.key() == key) else {
        return iced::Task::none();
    };
    let right: Vec<TabKey> = state.open_tabs[pos + 1..]
        .iter()
        .map(|t| t.key())
        .filter(|k| !is_tab_pinned(state, k))
        .collect();
    request_close(state, CloseAction::Tabs(right))
}

/// Moves the tab `from` so it sits where `to` currently is (dragging a tab
/// onto another one). A no-op if either isn't an open tab.
pub fn move_tab(state: &mut State, from: &TabKey, to: &TabKey) {
    if from == to {
        return;
    }
    let Some(src) = state.open_tabs.iter().position(|t| &t.key() == from) else {
        return;
    };
    let Some(dst) = state.open_tabs.iter().position(|t| &t.key() == to) else {
        return;
    };
    let tab = state.open_tabs.remove(src);
    state.open_tabs.insert(dst, tab);
    persist_session(state);
}

pub fn close_other_tabs(state: &mut State) -> iced::Task<Message> {
    let Some(active) = state.active_tab.clone() else {
        return iced::Task::none();
    };
    // Pinned tabs are exempt, same as a direct close click on one of them —
    // "close others" shouldn't be a back door around the pin.
    let others: Vec<TabKey> = state
        .open_tabs
        .iter()
        .map(|t| t.key())
        .filter(|k| *k != active && !is_tab_pinned(state, k))
        .collect();
    request_close(state, CloseAction::Tabs(others))
}

/// Pops and reopens the most recently closed tab — the tab-bar overflow
/// menu's "Reopen closed tab". Only tabs explicitly closed via `close_tab`
/// are on this stack (see `State::closed_tabs`), not ones closed only as a
/// side effect (a `Diff` tab auto-closed with its backing `File` tab).
pub fn reopen_closed_tab(state: &mut State) {
    while let Some(key) = state.closed_tabs.pop() {
        match key {
            TabKey::File(path) => {
                open_or_focus_file(state, path);
                return;
            }
            TabKey::Diff(path) => {
                open_or_focus_diff(state, path);
                return;
            }
            // Reading it again needs Git: `Message::History` does that.
            TabKey::History(_) | TabKey::Search | TabKey::Chat => {}
        }
    }
}

/// Opens a diff tab for `path`, or focuses it if already open. Always
/// ensures a backing `File` tab exists first (opening one if needed) since
/// that's where the actual `DiffStatus` is computed and cached.
pub fn open_or_focus_diff(state: &mut State, path: PathBuf) {
    // Not `open_or_focus_file`: that would also swap the file itself into
    // the focused pane, when only the diff is wanted on screen.
    if !open_file_tab(state, &path) {
        // The file failed to open (e.g. deleted on disk) — nothing to diff.
        return;
    }
    touch_tab_mru(state, &TabKey::File(path.clone()));
    let key = TabKey::Diff(path.clone());
    if !state.open_tabs.iter().any(|t| t.key() == key) {
        state.open_tabs.push(OpenTab::Diff(path));
        if !state.restoring_session {
            state.tab_opening.insert(key.clone(), Instant::now());
        }
    }
    show_tab(state, key.clone());
    touch_tab_mru(state, &key);
    enforce_tab_limit(state);
    persist_session(state);
}

/// Opens a blank tab with no file on disk yet — command palette's "New
/// untitled file." Mirrors `open_or_focus_file`'s shape but starts from
/// `Document::empty()` (already `path: None` internally) instead of
/// `Document::open`.
///
/// `EditorState.path` still gets a real, unique `PathBuf` — just a
/// synthetic one (`Untitled-N`, a bare name with no directory component,
/// so it can never collide with a real project file: those are always
/// absolute, from `fs_tree::walk(&state.root)`). This keeps every existing
/// path-keyed mechanism (tab identity/lookup/close/reopen) working
/// unchanged; "untitled-ness" is tracked separately, via
/// `editor.document.path().is_none()`, checked only where it actually
/// matters (`save_current_file`). No LSP `didOpen` (no extension ⇒
/// `is_lsp_language` already says no) and no diff tab — both correctly
/// inapplicable to a buffer with no disk identity yet.
pub fn begin_untitled_buffer(state: &mut State) {
    state.next_untitled_id += 1;
    let extension = if state.app_mode == AppMode::Markdown { ".md" } else { "" };
    let name = format!("Untitled-{}{extension}", state.next_untitled_id);
    let path = PathBuf::from(name);
    let key = TabKey::File(path.clone());
    state.open_tabs.push(OpenTab::File(Box::new(EditorState::new(Document::empty(), path))));
    state.tab_opening.insert(key.clone(), Instant::now());
    show_tab(state, key.clone());
    touch_tab_mru(state, &key);
    enforce_tab_limit(state);
}

/// The global `⇧⌘D` / palette "Diff: open working tree changes" handler:
/// diffs the active file if one's open, else falls back to the first entry
/// in the sidebar's Changes list — so the command is reachable (and does
/// something useful) even with no file tab open at all, not just a faster
/// path to the same thing `ViewDiffOfActiveFile` already covers. A no-op
/// when there's neither an active file nor any changed file to fall back to
/// (clean tree, or no repo).
pub fn view_working_tree_diff(state: &mut State) {
    if let Some(path) = active_file_path(state) {
        open_or_focus_diff(state, path);
    } else if let Some(entry) = state.changed_files.first() {
        open_or_focus_diff(state, entry.path.clone());
    }
}

/// Whether `key` is a pinned `File` tab (`State::pinned_tabs`) — always
/// `false` for `Diff`/`Search`/`Chat`, which are never pinnable.
pub fn is_tab_pinned(state: &State, key: &TabKey) -> bool {
    matches!(key, TabKey::File(path) if state.pinned_tabs.contains(path))
}

/// The pin guard for *user-initiated* closes, which get here through
/// `request_close_tab` (it asks about unsaved changes) — a no-op (with
/// a flash explaining why) for a pinned tab, which must be explicitly
/// unpinned first. Closes that happen because the underlying file is gone
/// (a discard that deletes a newly-added file, deleting the file from the
/// sidebar) go straight through `close_tab` instead, since a tab for a file
/// that no longer exists shouldn't be kept open just because it was pinned.
pub fn close_tab_unless_pinned(state: &mut State, key: &TabKey) {
    if is_tab_pinned(state, key) {
        push_flash(state, "PINNED \u{2014} UNPIN TO CLOSE");
        return;
    }
    close_tab(state, key);
}

/// A plain-text label for `tab`'s closing-fade ghost (`ClosingTabGhost`) —
/// deliberately simpler than the tab bar's real `file_tab_label`/
/// `diff_tab_label` (no language badge, no dirty dot): the tab is already
/// gone by the time this renders, so there's nothing live left to reflect.
fn tab_ghost_label(tab: &OpenTab) -> String {
    match tab {
        OpenTab::File(editor) => editor.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        OpenTab::Diff(path) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            format!("{name} \u{2194} HEAD")
        }
        OpenTab::History(panel) => crate::ui::history_view::tab_title(&panel.path),
    }
}

/// Closes the tab matching `key`. Closing a `File` tab also closes its diff
/// tab, if any (a `Diff` tab has no content without its backing `File`
/// tab), and notifies the LSP server. If the active tab was closed, focuses
/// the tab that's now in its place, or `None` if that was the last one.
/// Unconditional — most callers want `close_tab_unless_pinned` instead;
/// see its own doc comment for the distinction.
pub fn close_tab(state: &mut State, key: &TabKey) {
    let Some(pos) = state.open_tabs.iter().position(|t| &t.key() == key) else {
        return;
    };
    state.closed_tabs.retain(|k| k != key);
    state.closed_tabs.push(key.clone());
    if state.closed_tabs.len() > MAX_CLOSED_TABS {
        state.closed_tabs.remove(0);
    }
    let removed = state.open_tabs.remove(pos);
    // Gone before its slide-in even finished — stop animating a tab that no
    // longer exists. A fade-out ghost still starts fresh below either way.
    state.tab_opening.remove(key);
    state.tab_closing_ghosts.push(ClosingTabGhost { label: tab_ghost_label(&removed), started_at: Instant::now() });
    if let OpenTab::File(editor) = &removed {
        lsp_close_document(state, &editor.path);
        if let Some(sender) = state.copilot_completion_sender.as_mut() {
            send_copilot_did_close(sender, &editor.path);
        }
        let diff_key = TabKey::Diff(editor.path.clone());
        state.open_tabs.retain(|t| t.key() != diff_key);
    }

    // The active tab may no longer exist — either it was the one closed, or
    // (if it was a `Diff` tab) it was closed as a side effect of its
    // backing `File` tab closing just above.
    let active_still_open = state
        .active_tab
        .as_ref()
        .is_some_and(|active| state.open_tabs.iter().any(|t| &t.key() == active));
    if !active_still_open {
        state.active_tab = state
            .open_tabs
            .get(pos.min(state.open_tabs.len().saturating_sub(1)))
            .map(|t| t.key());
    }
    persist_session(state);
}

/// Records `key` as just-activated — the single hook `tab_switcher_entries`
/// sorts by, called from every place a tab becomes active through
/// deliberate navigation (`open_or_focus_file`/`open_or_focus_diff`,
/// `begin_untitled_buffer`, a tab-bar click, confirming the switcher itself,
/// opening the chat tab). Deliberately *not* called from `close_tab`'s own
/// "focus whatever's now in the closed tab's place" fallback — that's an
/// automatic reassignment, not a real navigation, and reordering the
/// switcher because of it would be surprising.
pub fn touch_tab_mru(state: &mut State, key: &TabKey) {
    state.tab_activation_seq += 1;
    state.tab_last_activated.insert(key.clone(), state.tab_activation_seq);
    // `Ctrl+E` quick-open's per-session file history (roadmap item 17) —
    // deliberately never pruned when a tab closes, unlike `tab_last_activated`:
    // the whole point over the Ctrl+Tab switcher (only ever open tabs) is
    // surfacing files the user *isn't* looking at anymore. Most-recent-first,
    // deduped so reopening an already-recent file just moves it back to the
    // top instead of listing it twice.
    if let TabKey::File(path) = key {
        state.recent_files.retain(|p| p != path);
        state.recent_files.insert(0, path.clone());
        state.recent_files.truncate(MAX_RECENT_FILES);
    }
}

/// The Ctrl+Tab quick switcher's (roadmap item 2) candidate list, most-
/// recently-activated first (`touch_tab_mru`/`tab_last_activated`) so a
/// first press lands on "whatever I was on before this" the way every other
/// editor's Ctrl+Tab does — Chat included, at whatever position its own
/// recency earns it, if it's pinned open. Ties (never explicitly activated)
/// keep `open_tabs`' own tab-bar order, since `sort_by_key` is stable.
/// `Search` is deliberately excluded — it's a fixed entry point, not an
/// "open tab" a user would be cycling back to.
pub fn tab_switcher_entries(state: &State) -> Vec<TabKey> {
    let mut entries = Vec::with_capacity(state.open_tabs.len() + 1);
    if state.chat_tab_open {
        entries.push(TabKey::Chat);
    }
    entries.extend(state.open_tabs.iter().map(|t| t.key()));
    entries.sort_by_key(|key| std::cmp::Reverse(state.tab_last_activated.get(key).copied().unwrap_or(0)));
    entries
}

/// Actually switches to `key` — shared by `ConfirmTabSwitcher` and a direct
/// click on a switcher entry. Mirrors `Message::TabPressed`'s and
/// `Message::ChatOpenTab`'s own handling rather than calling them
/// recursively (`update()` isn't set up for that), so any change to either
/// needs to stay in sync with this.
pub fn switch_to_tab(state: &mut State, key: &TabKey) -> iced::Task<Message> {
    match key {
        TabKey::Chat => {
            state.chat_tab_open = true;
            state.chat_mode = ChatMode::Closed;
            state.active_tab = Some(TabKey::Chat);
            touch_tab_mru(state, key);
            state.chat_view_menu_open = false;
            persist_settings(state);
            persist_session(state);
            focus_chat_input()
        }
        _ => {
            if state.open_tabs.iter().any(|t| &t.key() == key) {
                show_tab(state, key.clone());
                touch_tab_mru(state, key);
                persist_session(state);
            }
            iced::Task::none()
        }
    }
}
