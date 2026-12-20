//! Split view and solo (Open in New Window) windows.

use super::*;

/// `⌘\` / the palette's "Split Editor" — opens the split pane showing
/// whichever other open file tab comes first, or closes it if already open.
/// A no-op (past a flash telling the user why) when there's no primary file
/// to compare against, or no *other* file open to fill the split with —
/// `split_tab` must never equal `active_tab` (see its own doc comment).
pub fn toggle_split_view(state: &mut State) {
    if state.split_tab.is_some() {
        state.split_tab = None;
        return;
    }
    let Some(primary) = active_file_path(state) else {
        return;
    };
    let other = state.open_tabs.iter().find_map(|t| match t {
        OpenTab::File(editor) if editor.path != primary => Some(editor.path.clone()),
        _ => None,
    });
    match other {
        Some(path) => state.split_tab = Some(TabKey::File(path)),
        None => push_flash(state, "OPEN ANOTHER FILE TO SPLIT"),
    }
}

/// The tab shown in the pane the user is working in (`leader_pane`): the
/// split pane's while it has focus, the primary pane's otherwise.
pub fn focused_tab(state: &State) -> Option<&TabKey> {
    match leader_pane(state) {
        Pane::Split => state.split_tab.as_ref(),
        _ => state.active_tab.as_ref(),
    }
}

/// Shows the already-open tab `key` in the focused pane, replacing what was
/// there. The one place that decides which pane a tab lands in, for tab-bar
/// clicks, tab cycling and every file open alike.
///
/// Two exceptions: a tab already on screen in the *other* pane just moves
/// focus there (both panes can't show one file, see `State::split_tab`), and
/// anything but a `File` tab goes to the primary pane, the only one that can
/// show it.
pub fn show_tab(state: &mut State, key: TabKey) {
    // A restored session only ever describes the primary pane.
    if state.split_tab.is_some() && !state.restoring_session {
        let focused = leader_pane(state);
        if state.split_tab.as_ref() == Some(&key) {
            if focused != Pane::Split {
                request_pane_focus(state, Pane::Split);
            }
            return;
        }
        if focused == Pane::Split {
            if state.active_tab.as_ref() != Some(&key) && matches!(key, TabKey::File(_)) {
                state.split_tab = Some(key);
                return;
            }
            request_pane_focus(state, Pane::Primary);
        }
    }
    state.active_tab = Some(key);
}

/// Drives an in-progress split-pane drag (see `Message::SplitResizeStarted`)
/// with window-wide cursor tracking — same reasoning as
/// `sidebar_resize_events`: the handle itself is only a few pixels wide, far
/// narrower than a fast drag's mouse movement. Only subscribed while
/// `state.split_resizing`.
pub fn split_resize_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::SplitResizeDragged(position.x)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(_)) => Some(Message::SplitResizeEnded),
        _ => None,
    }
}

/// Shows `path` in the split pane — from the palette's "Open in Split: ..."
/// entries. Opens it as a tab first if it isn't already one, mirroring
/// `open_or_focus_file`, but sets `split_tab` instead of `active_tab`. A
/// no-op if `path` is already the primary pane's file, same reasoning as
/// `toggle_split_view`.
pub fn open_or_focus_file_in_split(state: &mut State, path: PathBuf) {
    if active_file_path(state).as_deref() == Some(path.as_path()) {
        return;
    }
    let key = TabKey::File(path.clone());
    if !state.open_tabs.iter().any(|t| t.key() == key) {
        let Ok(document) = Document::open(&path) else {
            return;
        };
        state.open_tabs.push(OpenTab::File(Box::new(EditorState::new(document, path.clone()))));
        send_did_open_for(state, &path);
        send_copilot_did_open_for(state, &path);
        recompute_diff_for(state, &path);
    }
    state.split_tab = Some(key);
    enforce_tab_limit(state);
    persist_session(state);
}

/// The per-window slice of `EditorState` — cursor/selection/scroll/goal
/// column — as opposed to the document/diagnostics/undo history/highlights
/// every view of a file shares. `Default` is "top of file, nothing
/// selected, unscrolled," used both for a freshly opened solo window and as
/// the placeholder `with_solo_view` swaps into `state.solo_windows` while it
/// briefly owns the real value.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewSnapshot {
    pub cursor: CursorPos,
    pub selection_anchor: Option<CursorPos>,
    pub scroll_offset: f32,
    scroll_offset_x: f32,
    viewport_height: f32,
    viewport_width: f32,
    goal_col: Option<usize>,
}

/// The cursor/selection/scroll `shell::code_area` should actually render for
/// `pane` — `editor`'s own fields for `Primary`/`Split` (unchanged), or
/// `state.solo_windows[id]`'s independent, persisted copy for `Solo`. Needed
/// because the shared `EditorState` only ever holds a solo window's view
/// transiently, for the span of one message (`with_solo_view`) — by the time
/// any `view()` runs again, its fields are back to whichever tab actually
/// owns them, so rendering has to read the persisted copy instead.
pub fn effective_view(state: &State, editor: &EditorState, pane: Pane) -> ViewSnapshot {
    match pane {
        Pane::Primary | Pane::Split => editor.view_snapshot(),
        Pane::Solo(id) => state.solo_windows.get(&id).map(|w| w.view).unwrap_or_default(),
    }
}

impl EditorState {
    pub(super) fn view_snapshot(&self) -> ViewSnapshot {
        ViewSnapshot {
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
            scroll_offset: self.scroll_offset,
            scroll_offset_x: self.scroll_offset_x,
            viewport_height: self.viewport_height,
            viewport_width: self.viewport_width,
            goal_col: self.goal_col,
        }
    }

    /// Puts `view` back after the buffer was reloaded with possibly shorter
    /// content.
    pub(super) fn restore_view(&mut self, view: ViewSnapshot) {
        let line = view.cursor.line.min(self.document.line_count().saturating_sub(1));
        let col = view.cursor.col.min(self.document.line_len_chars(line));
        self.swap_view(ViewSnapshot { cursor: CursorPos { line, col }, selection_anchor: None, goal_col: None, ..view });
    }

    /// Swaps `view`'s fields in, returning whatever was there before — the
    /// "borrow this shared `EditorState` for one window's own view, then
    /// give it back" half of `with_solo_view`. Every other field (document,
    /// diagnostics, undo history, ...) is untouched, since those are shared
    /// by every view of this file, solo window or not.
    fn swap_view(&mut self, view: ViewSnapshot) -> ViewSnapshot {
        let previous = self.view_snapshot();
        self.cursor = view.cursor;
        self.selection_anchor = view.selection_anchor;
        self.scroll_offset = view.scroll_offset;
        self.scroll_offset_x = view.scroll_offset_x;
        self.viewport_height = view.viewport_height;
        self.viewport_width = view.viewport_width;
        self.goal_col = view.goal_col;
        previous
    }
}

/// A solo window's own entry in `state.solo_windows` — the file it shows,
/// plus its independent cursor/selection/scroll (`ViewSnapshot`). See
/// `Pane::Solo`/`with_solo_view` for how the latter gets swapped into the
/// shared `EditorState` for the span of one message.
pub struct SoloWindow {
    pub path: PathBuf,
    pub(super) view: ViewSnapshot,
}

/// Opens `path` in a new, minimal OS window (`Message::OpenInNewWindow`) —
/// added to `open_tabs` like any background tab (`ensure_file_open`), never
/// touching `active_tab`/`split_tab`, so the main window's own view is
/// completely unaffected. `window::open` hands back the new window's id
/// synchronously (the `Task` only resolves once it's actually on screen), so
/// `solo_windows` is updated immediately rather than waiting on that task.
/// The new window's view starts wherever the shared editor's cursor/scroll
/// already were (a fresh `ViewSnapshot::default()` would instead always
/// reopen at the top of the file), then diverges independently from there.
pub fn open_in_new_window(state: &mut State, path: PathBuf) -> iced::Task<Message> {
    ensure_file_open(state, &path);
    let view = find_editor(state, &path).map(EditorState::view_snapshot).unwrap_or_default();
    let (id, opened) = iced::window::open(iced::window::Settings {
        size: iced::Size::new(900.0, 700.0),
        platform_specific: crate::platform_specific(),
        ..iced::window::Settings::default()
    });
    state.solo_windows.insert(id, SoloWindow { path, view });
    opened.map(|_| Message::Noop)
}

/// Swaps `id`'s solo window's own cursor/selection/scroll into the shared
/// `EditorState` for its file, so the rest of `update()` — in particular
/// whichever handler `pane_file_path`/`find_editor_mut` end up in — mutates
/// that window's own view rather than whichever tab's happened to be
/// resident there. The "enter" half of the pair `pub fn update` wraps every
/// `Pane::Solo`-tagged message in; `exit_solo_view` is the other half. Not a
/// single closure-taking function (unlike this pair's read-side counterpart,
/// `effective_view`) because the thing being wrapped is `update_impl` itself,
/// which takes `&mut State` wholesale rather than `&mut EditorState`.
/// Returns the file's path and whatever view was there before (the main
/// window's own tab, if the same file happens to be open there too) — both
/// needed by `exit_solo_view` afterward. `None` if the window's file isn't
/// open, e.g. closed from the main window in the same instant this message
/// was already in flight; the wrapped call then just no-ops on that path,
/// same as any other message naming one with no matching tab.
pub fn enter_solo_view(state: &mut State, id: iced::window::Id) -> Option<(PathBuf, ViewSnapshot)> {
    let path = state.solo_windows.get(&id)?.path.clone();
    let incoming = std::mem::take(&mut state.solo_windows.get_mut(&id)?.view);
    let editor = find_editor_mut(state, &path)?;
    let stashed = editor.swap_view(incoming);
    Some((path, stashed))
}

/// The "exit" half of `enter_solo_view` — persists whatever the wrapped call
/// left in the shared `EditorState`'s view fields back into `id`'s own
/// `solo_windows` entry, then restores `stashed` so the tab `enter_solo_view`
/// borrowed it from is left exactly as it found it.
pub fn exit_solo_view(state: &mut State, id: iced::window::Id, path: PathBuf, stashed: ViewSnapshot) {
    let Some(editor) = find_editor_mut(state, &path) else { return };
    let produced = editor.swap_view(stashed);
    if let Some(window) = state.solo_windows.get_mut(&id) {
        window.view = produced;
    }
}

/// `State::peek` — "Peek Definition" (`Alt+F12`): the definition shown in a
/// real, editable editor inline under the line it was asked from. It's a
/// solo view (`Pane::Solo(id)`) with no OS window behind it, so it gets its
/// own cursor, selection and scroll over the target file's shared buffer,
/// exactly like a "Open in New Window" window, and every edit lands in that
/// file's tab.
#[derive(Debug, Clone)]
pub struct PeekEditor {
    /// The solo-view id its canvas is tagged with.
    pub id: iced::window::Id,
    /// The file being peeked at.
    pub path: PathBuf,
    /// The file and line the peek hangs under.
    pub anchor_path: PathBuf,
    pub anchor_line: usize,
    /// The target file wasn't open before the peek, so its tab goes away
    /// with the peek (unless it was edited meanwhile).
    opened_tab: bool,
}

/// How many lines of the target file the peek shows.
pub const PEEK_ROWS: usize = 12;

/// Opens the peek for `target`, under `anchor_line` of `anchor_path`, and
/// gives it the keyboard.
pub fn open_peek(state: &mut State, anchor_path: PathBuf, anchor_line: usize, target: LocationEntry) -> iced::Task<Message> {
    close_peek(state);
    let key = TabKey::File(target.path.clone());
    let opened_tab = !state.open_tabs.iter().any(|t| t.key() == key);
    ensure_file_open(state, &target.path);
    let font_size = state.editor_font_size;
    let word_wrap = state.word_wrap;
    let width = find_editor(state, &anchor_path).map(|e| e.viewport_width).filter(|w| *w > 0.0).unwrap_or(ASSUMED_VIEWPORT_WIDTH);
    let Some(editor) = find_editor_mut(state, &target.path) else {
        push_toast(state, ToastKind::Warning, "Couldn't open the definition's file");
        return iced::Task::none();
    };
    editor.reveal_line(target.line);
    // A couple of lines of context above the definition.
    let scroll_offset = (row_top_in(editor, font_size, word_wrap, target.line.saturating_sub(2), 0)
        - editor_canvas::line_top(0, font_size))
    .max(0.0);
    let view = ViewSnapshot {
        cursor: CursorPos { line: target.line, col: target.col },
        selection_anchor: None,
        scroll_offset,
        scroll_offset_x: 0.0,
        viewport_height: PEEK_ROWS as f32 * editor_canvas::line_height_px(font_size),
        viewport_width: width,
        goal_col: None,
    };
    let id = iced::window::Id::unique();
    state.solo_windows.insert(id, SoloWindow { path: target.path.clone(), view });
    state.peek = Some(PeekEditor { id, path: target.path, anchor_path, anchor_line, opened_tab });
    request_pane_focus(state, Pane::Solo(id));
    iced::widget::operation::scroll_to(
        solo_editor_scroll_id(id),
        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: scroll_offset },
    )
}

/// Closes the peek, handing the keyboard back to the main editor. A tab
/// the peek opened goes too, unless it has unsaved edits or has since
/// become a tab the user is looking at.
pub fn close_peek(state: &mut State) {
    let Some(peek) = state.peek.take() else {
        return;
    };
    state.solo_windows.remove(&peek.id);
    let key = TabKey::File(peek.path.clone());
    let in_view = state.active_tab.as_ref() == Some(&key) || state.split_tab.as_ref() == Some(&key);
    let dirty = find_editor(state, &peek.path).is_some_and(|e| e.document.is_dirty());
    if peek.opened_tab && !in_view && !dirty {
        close_tab(state, &key);
        // Not something the user closed, so not one to reopen.
        state.closed_tabs.retain(|k| k != &key);
    }
    if state.active_pane == Pane::Solo(peek.id) {
        request_pane_focus(state, Pane::Primary);
    }
}

/// The peek's "Open" button: the definition becomes the active tab, with
/// the caret wherever it was in the peek, and the peek closes.
pub fn open_peeked_definition(state: &mut State) -> iced::Task<Message> {
    let Some(peek) = state.peek.clone() else {
        return iced::Task::none();
    };
    let cursor = state.solo_windows.get(&peek.id).map(|w| w.view.cursor).unwrap_or_default();
    // Keeps its tab: it's about to be the active one.
    if let Some(open) = state.peek.as_mut() {
        open.opened_tab = false;
    }
    close_peek(state);
    open_or_focus_file(state, peek.path.clone());
    if let Some(editor) = find_editor_mut(state, &peek.path) {
        editor.click(cursor.line, cursor.col, false);
    }
    let pane = leader_pane(state);
    request_pane_focus(state, pane);
    scroll_cursor_into_view(state, pane)
}

/// Keeps the peek tied to where it was opened: switching to another tab,
/// or closing the peeked file's tab, closes it.
pub fn close_stale_peek(state: &mut State) {
    let Some(peek) = state.peek.as_ref() else {
        return;
    };
    let anchor_active = active_file_path(state).as_deref() == Some(peek.anchor_path.as_path());
    let target_open = find_editor(state, &peek.path).is_some();
    if !anchor_active || !target_open {
        close_peek(state);
    }
}
