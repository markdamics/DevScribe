//! Subscriptions (timers, watchers, workers) and the raw-event mappers they use.

use super::*;

/// Keyed on `root` alone, mirroring `lsp_worker`'s keying — switching
/// projects tears down and respawns the watcher on the new root.
/// DMS's current scheme, if its color file exists and parses.
pub(super) fn load_wallpaper_scheme() -> Option<WallpaperScheme> {
    wallpaper::load(&wallpaper::dms_colors_path()?)
}

/// Re-reads DMS's color file every time it changes (see
/// `watcher::watch_file`), plus once on start to close the gap between the
/// synchronous read that turned the feature on and the watch being set up.
/// Keyed on the path, so it lives exactly as long as `follow_wallpaper`.
#[allow(clippy::ptr_arg)] // `Subscription::run_with` hands over the key as stored
fn wallpaper_watcher(path: &PathBuf) -> impl iced::futures::Stream<Item = Option<WallpaperScheme>> + use<> {
    use iced::futures::{SinkExt, StreamExt};
    let path = path.clone();
    iced::stream::channel(4, async move |mut output| {
        let _ = output.send(wallpaper::load(&path)).await;
        let (tx, rx) = mpsc::channel::<()>(4);
        let forward = rx.for_each(|()| {
            let mut output = output.clone();
            let path = path.clone();
            async move {
                let _ = output.send(wallpaper::load(&path)).await;
            }
        });
        iced::futures::future::join(watcher::watch_file(path.clone(), tx), forward).await;
    })
}

#[allow(clippy::ptr_arg)] // `Subscription::run_with` hands over the key as stored
fn file_watcher(root: &PathBuf) -> impl iced::futures::Stream<Item = Vec<WatchEvent>> + use<> {
    let root = root.clone();
    iced::stream::channel(32, async move |output| {
        watcher::run(root, output).await;
    })
}

/// Ctrl/Cmd+K (palette), Ctrl/Cmd+S (save), and Escape (close whatever
/// overlay is open) — global shortcuts that work regardless of which widget
/// has focus. `keyboard::listen()` only sees events no focused widget
/// captured, so this never steals a keystroke the editor canvas wants (e.g.
/// typing a literal "k").
fn global_keys(event: keyboard::Event) -> Message {
    // Literal Ctrl, not `modifiers.command()` — `command()` is Cmd on macOS,
    // where Cmd+Tab is the OS's own app switcher and never reaches this
    // handler at all. Ctrl+Tab is the one binding that means "cycle tabs" on
    // every platform, so it's checked directly rather than through the
    // per-OS `command()` mapping the rest of this function uses.
    if let keyboard::Event::KeyPressed { key, modifiers, .. } = &event
        && modifiers.control()
        && matches!(key, keyboard::Key::Named(keyboard::key::Named::Tab))
    {
        return Message::StepTabSwitcher(if modifiers.shift() { -1 } else { 1 });
    }
    // Ctrl released while the switcher is open commits the highlighted
    // entry, the same "hold to browse, release to pick" gesture Alt-Tab
    // uses — see `Message::ConfirmTabSwitcher`'s own doc for why this is
    // safe to emit unconditionally rather than only while the switcher is
    // actually open.
    if let keyboard::Event::ModifiersChanged(modifiers) = &event
        && !modifiers.control()
    {
        return Message::ConfirmTabSwitcher;
    }
    // The leader chord. Literal Ctrl on every platform, like Ctrl+Tab
    // above: Cmd+Space is Spotlight on macOS.
    if let keyboard::Event::KeyPressed { key, modifiers, .. } = &event
        && modifiers.control()
        && matches!(key, keyboard::Key::Named(keyboard::key::Named::Space))
    {
        return Message::LeaderStart;
    }
    if let keyboard::Event::KeyPressed { key: keyboard::Key::Named(named), modifiers, .. } = &event
        && modifiers.control()
        && matches!(named, keyboard::key::Named::PageDown | keyboard::key::Named::PageUp)
    {
        return Message::CycleTab(if *named == keyboard::key::Named::PageDown { 1 } else { -1 });
    }
    // A key nothing focused captured, with no Ctrl/Cmd/Alt held, can only
    // matter to an open leader sequence — `update` drops it otherwise (see
    // `Message::LeaderKey`). Escape keeps its own route below.
    if let keyboard::Event::KeyPressed { key, modifiers, text, .. } = &event
        && !(modifiers.command() || modifiers.control() || modifiers.alt())
        && let Some(leader_key) = leader_key_from(key, *modifiers, text.as_deref())
    {
        return Message::LeaderKey(leader_key);
    }
    if let keyboard::Event::KeyPressed { key, modifiers, .. } = event {
        if modifiers.command()
            && let keyboard::Key::Character(c) = key.as_ref()
        {
            if c.eq_ignore_ascii_case("k") {
                return Message::TogglePalette;
            }
            if c.eq_ignore_ascii_case("s") {
                return if modifiers.shift() { Message::MdSaveAs } else { Message::EditorSave };
            }
            if c.eq_ignore_ascii_case("o") {
                return Message::MdOpen;
            }
            if c.eq_ignore_ascii_case("f") {
                return if modifiers.shift() {
                    Message::FocusSearchTab
                } else {
                    Message::ToggleFind
                };
            }
            if c.eq_ignore_ascii_case("w") {
                return if modifiers.alt() {
                    Message::CloseOtherTabs
                } else {
                    Message::CloseActiveTab
                };
            }
            if c.eq_ignore_ascii_case("n") {
                return Message::BeginDraft(if modifiers.shift() {
                    DraftKind::NewFolder
                } else {
                    DraftKind::NewFile
                });
            }
            if c.eq_ignore_ascii_case("e") {
                return if modifiers.shift() {
                    Message::RevealActiveInTree
                } else {
                    Message::ToggleQuickOpen
                };
            }
            if modifiers.shift() && c.eq_ignore_ascii_case("t") {
                return Message::ReopenClosedTab;
            }
            if modifiers.shift() && c.eq_ignore_ascii_case("d") {
                return Message::ViewWorkingTreeDiff;
            }
            if c.eq_ignore_ascii_case("i") {
                return if modifiers.shift() {
                    Message::ChatFocus
                } else if modifiers.alt() {
                    Message::ChatNewSession
                } else {
                    Message::ChatToggle
                };
            }
            if c.eq_ignore_ascii_case("u") {
                return if modifiers.shift() { Message::ChatToggleActions } else { Message::ChatAttachFileDialog };
            }
            if c.eq_ignore_ascii_case("g") {
                return Message::OpenGoToLine;
            }
            if c.eq_ignore_ascii_case("h") {
                return Message::ToggleReplace;
            }
            if c.eq_ignore_ascii_case("/") {
                return Message::OpenShortcutsHelp;
            }
            if c.eq_ignore_ascii_case("\\") {
                return Message::ToggleSplitView;
            }
            // Only reach here when no text field or editor captured them;
            // `tree_clipboard_op` ignores them unless the tree has focus.
            if !modifiers.shift() && !modifiers.alt() {
                if c.eq_ignore_ascii_case("c") {
                    return Message::TreeClipboard(TreeClipOp::Copy, None);
                }
                if c.eq_ignore_ascii_case("x") {
                    return Message::TreeClipboard(TreeClipOp::Cut, None);
                }
                if c.eq_ignore_ascii_case("v") {
                    return Message::TreeClipboard(TreeClipOp::Paste, None);
                }
            }
        }
        if matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape)) {
            return Message::EscapePressed;
        }
        // The editor canvas captures these itself while focused (see
        // `editor_canvas::handle_key`), so these only fire when something
        // else has focus — the palette/quick-open selection or the file
        // tree's keyboard navigation (`Message::NavKey` picks which).
        if !(modifiers.command() || modifiers.control() || modifiers.alt())
            && let keyboard::Key::Named(named) = key
        {
            use keyboard::key::Named;
            let nav = match named {
                Named::ArrowUp => Some(NavKey::Up),
                Named::ArrowDown => Some(NavKey::Down),
                Named::ArrowLeft => Some(NavKey::Left),
                Named::ArrowRight => Some(NavKey::Right),
                Named::Home => Some(NavKey::Home),
                Named::End => Some(NavKey::End),
                Named::PageUp => Some(NavKey::PageUp),
                Named::PageDown => Some(NavKey::PageDown),
                Named::Enter => Some(NavKey::Enter),
                Named::F2 => Some(NavKey::Rename),
                Named::Delete => Some(NavKey::Delete),
                _ => None,
            };
            if let Some(nav) = nav {
                return Message::NavKey(nav);
            }
        }
    }
    Message::Noop
}

/// A key press as the leader layer reads it: its typed text, or
/// `<Tab>`/`<S-Tab>`. `None` for everything else (arrows, Escape, bare
/// modifiers), which never continue a sequence.
pub fn leader_key_from(key: &keyboard::Key, modifiers: keyboard::Modifiers, text: Option<&str>) -> Option<String> {
    match key {
        keyboard::Key::Named(keyboard::key::Named::Tab) => {
            Some(if modifiers.shift() { "<S-Tab>" } else { "<Tab>" }.to_string())
        }
        keyboard::Key::Named(_) => None,
        _ => text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)).map(str::to_string),
    }
}

/// Maps `iced::window::events()` to `Message::WindowUnfocused`/`WindowFocused`/
/// `WindowResized`/`WindowClosed`, the variants anything here cares about —
/// every other window event (move, redraw…) is a no-op.
fn window_events((id, event): (iced::window::Id, iced::window::Event)) -> Message {
    match event {
        iced::window::Event::Unfocused => Message::WindowUnfocused,
        iced::window::Event::Focused => Message::WindowFocused,
        iced::window::Event::Opened { size, .. } | iced::window::Event::Resized(size) => {
            Message::WindowResized(id, size.width, size.height)
        }
        iced::window::Event::CloseRequested => Message::WindowCloseRequested(id),
        iced::window::Event::Closed => Message::WindowClosed(id),
        _ => Message::Noop,
    }
}

/// Same window-wide cursor tracking as `sidebar_resize_events`, for the
/// Problems dock panel's own top-edge drag handle. Only subscribed while
/// `state.problems_panel_resizing`.
fn problems_panel_resize_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::ProblemsPanelResizeDragged(position.y)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(_)) => Some(Message::ProblemsPanelResizeEnded),
        _ => None,
    }
}

/// Same window-wide cursor tracking as `sidebar_resize_events`, for the
/// References dock panel's own top-edge drag handle. Only subscribed while
/// `state.references_panel_resizing`.
fn references_panel_resize_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::ReferencesPanelResizeDragged(position.y)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(_)) => Some(Message::ReferencesPanelResizeEnded),
        _ => None,
    }
}

/// Ends a tab drag (`State::tab_drag`) on a release anywhere in the window,
/// not just over the tab bar. Only subscribed while a drag is in progress.
fn tab_drag_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Message::TabDragEnded),
        _ => None,
    }
}

/// Ends a tree drag on a release anywhere in the window (a drop outside
/// the tree cancels it). Only subscribed while a drag is armed.
fn tree_drag_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Message::TreeDragFinish),
        _ => None,
    }
}

/// Any press while the tree has focus — see `Message::TreePointerDown`.
fn tree_focus_events(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::ButtonPressed(_)) => Some(Message::TreePointerDown),
        _ => None,
    }
}

pub fn subscription(state: &State) -> iced::Subscription<Message> {
    let mut subs = vec![
        iced::keyboard::listen().map(global_keys),
        iced::window::events().map(window_events),
    ];
    // The caret blink is the one timer that used to run forever, waking the
    // app and rebuilding `view()` twice a second even in the background.
    // Only blink while a window actually has focus.
    if state.window_focused {
        subs.push(iced::time::every(Duration::from_millis(530)).map(|_| Message::CaretTick));
    }
    // Every display frame, but only while a smooth wheel scroll is gliding.
    if scroll_animating(state) {
        subs.push(iced::window::frames().map(Message::ScrollFrame));
    }
    // Same idea: only prune while there's a toast or flash to expire.
    if !state.toasts.is_empty() || state.flash.is_some() {
        subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::PruneToasts));
    }
    // Off by default (`autosave_interval_secs == 0`) — see the field's own
    // doc comment. No project-open gate needed: `Message::AutosaveTick`'s
    // handler (`save_all_dirty_files`) is already a no-op with nothing dirty.
    if state.autosave_interval_secs > 0 {
        subs.push(iced::time::every(Duration::from_secs(state.autosave_interval_secs as u64)).map(|_| Message::AutosaveTick));
    }
    // Only while there's something to back up, or a backup to clear away.
    if recovery_tick_needed(state) {
        subs.push(iced::time::every(crate::recovery::BACKUP_INTERVAL).map(|_| Message::RecoveryTick));
    }
    // One worker per pooled language server (none while no project is open
    // or language servers are off) — see `lsp_pool`.
    subs.extend(lsp_subscriptions(state));
    // No inline-completion worker with no project open, or while the
    // settings toggle is off — see `copilot_completion_worker`.
    if !state.welcome_open && state.app_mode == AppMode::Code && state.copilot_inline_enabled {
        let key = (state.root.clone(), state.copilot_completion_restart_token);
        subs.push(iced::Subscription::run_with(key, copilot_completion_worker).map(Message::CopilotCompletion));
    }
    // Only while following the wallpaper — not gated on a project being
    // open, since the welcome screen should follow it too.
    if state.follow_wallpaper
        && let Some(path) = wallpaper::dms_colors_path()
    {
        subs.push(iced::Subscription::run_with(path, wallpaper_watcher).map(Message::WallpaperSchemeChanged));
    }
    // No file watcher with no project open — keyed on `root` so switching
    // projects tears down and respawns it on the new one (see `file_watcher`).
    if !state.welcome_open && state.app_mode == AppMode::Code {
        subs.push(iced::Subscription::run_with(state.root.clone(), file_watcher).map(Message::FilesChanged));
    }
    // No chat worker with no project open, and none while the panel is
    // fully closed (not even as a tab) — see `chat_is_active`. Torn down
    // and respawned (see `chat_worker`'s own doc comment for exactly when)
    // whenever this becomes true again, the project changes, the target
    // session changes, or `chat_restart_token` is bumped.
    // The Notes window's single-instance socket: later `devscribe --markdown`
    // launches hand their files to this one (`md_instance`).
    if state.app_mode == AppMode::Markdown {
        subs.push(iced::Subscription::run_with(crate::md_instance::socket_path(), crate::md_instance::listen).map(Message::MdOpenPaths));
    }
    // The Notes folder sidebar follows its folder on disk while it shows.
    if state.app_mode == AppMode::Markdown
        && state.notes_sidebar_open
        && let Some(folder) = state.notes_folder.clone()
    {
        subs.push(iced::Subscription::run_with(folder, file_watcher).map(Message::NotesFolderChanged));
    }
    if !state.welcome_open && state.app_mode == AppMode::Code && chat_is_active(state) {
        let key = (
            state.root.clone(),
            state.chat_session_id.clone(),
            state.chat_provider,
            state.chat_permission_mode,
            state.chat_shell_access_enabled,
            state.chat_restart_token,
        );
        subs.push(iced::Subscription::run_with(key, chat_worker).map(Message::Chat));
    }
    // Only ticks while there's an actual pending debounce to check
    // (`search_query_changed_at` goes back to `None` the moment a search
    // starts — see `Message::SearchDebounceTick`/`SearchSubmit`), *not* a
    // permanent 10Hz subscription. A found-and-fixed regression from the
    // debounce rewrite: an unconditional 100ms tick forces a full `view()`
    // rebuild ten times a second for the *entire app*, forever, not just
    // while search is in use — with a couple hundred result rows sitting on
    // screen, that's real, sustained, unbounded-duration load, easily
    // enough to look like the app hanging even though nothing is actually
    // stuck (see the roadmap's search bug-fix writeup, "seventh pass").
    // Same shape, and for the same reason, as the search debounce below:
    // subscribed only while there is actually an edit waiting to settle.
    if state.edit_settled_at.is_some() {
        subs.push(iced::time::every(EDIT_SETTLE / 3).map(|_| Message::EditSettleTick));
    }
    // Only while a leader sequence is waiting for which-key to appear, and
    // only until it has — same "tick only while there's something to wait
    // for" shape as the debounces around it.
    if state.leader.as_ref().is_some_and(|l| !l.which_key_due()) {
        subs.push(iced::time::every(Duration::from_millis(100)).map(|_| Message::LeaderTick));
    }
    if active_editor(state).is_some_and(EditorState::completion_docs_pending) {
        subs.push(iced::time::every(Duration::from_millis(50)).map(|_| Message::CompletionDocsTick));
    }
    if state.search_query_changed_at.is_some() {
        subs.push(iced::time::every(Duration::from_millis(100)).map(|_| Message::SearchDebounceTick));
    }
    // Same shape again: only ticks while the active editor actually has a
    // rested-on position waiting on `HOVER_DWELL`/a reply, not permanently.
    let hover_pending = active_file_path(state)
        .and_then(|path| find_editor(state, &path))
        .is_some_and(|e| e.hover_pending_active());
    if hover_pending {
        subs.push(iced::time::every(Duration::from_millis(80)).map(|_| Message::HoverDebounceTick));
    }
    // Same shape again: only ticks while the mouse is actually resting on a
    // tab, waiting on `ui::tab_bar::TAB_PREVIEW_DWELL` — see
    // `Message::TabPreviewTick`'s own doc.
    if state.tab_hover.is_some() {
        subs.push(iced::time::every(Duration::from_millis(80)).map(|_| Message::TabPreviewTick));
    }
    // A faster cadence than the other ticks above — this one drives an
    // actual visual animation (not just a dwell-timer wakeup), so it needs
    // to look smooth rather than merely responsive. Only running while
    // something's actually mid-animation, same as every other tick here.
    if !state.tab_opening.is_empty() || !state.tab_closing_ghosts.is_empty() {
        subs.push(iced::time::every(Duration::from_millis(30)).map(|_| Message::TabAnimTick));
    }
    // Same shape again: only ticks while the mouse is resting on a
    // breadcrumb segment, waiting on `ui::breadcrumb_bar::HOVER_DWELL`.
    if state.breadcrumb_hover.is_some() {
        subs.push(iced::time::every(Duration::from_millis(80)).map(|_| Message::BreadcrumbPreviewTick));
    }
    if state.sidebar_resizing {
        subs.push(iced::event::listen_with(sidebar_resize_events));
    }
    if state.chat_resizing {
        subs.push(iced::event::listen_with(chat_resize_events));
    }
    if state.split_resizing {
        subs.push(iced::event::listen_with(split_resize_events));
    }
    if state.tab_drag.is_some() {
        subs.push(iced::event::listen_with(tab_drag_events));
    }
    if state.tree_drag.is_some() {
        subs.push(iced::event::listen_with(tree_drag_events));
    }
    if state.tree_focused {
        subs.push(iced::event::listen_with(tree_focus_events));
    }
    if state.problems_panel_resizing {
        subs.push(iced::event::listen_with(problems_panel_resize_events));
    }
    if state.references_panel_resizing {
        subs.push(iced::event::listen_with(references_panel_resize_events));
    }
    iced::Subscription::batch(subs)
}
