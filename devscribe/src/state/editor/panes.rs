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
    fn view_snapshot(&self) -> ViewSnapshot {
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
