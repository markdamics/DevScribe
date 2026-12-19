//! Find stepping/replacing and keeping the cursor scrolled into view.

use super::*;

/// Assumed editor viewport height (px) when `EditorState::viewport_height`
/// hasn't been reported yet (no `on_scroll` has fired for this tab) — used
/// so the very first `FindNext`/`FindPrev` still scrolls sensibly instead of
/// treating an unknown height as "nothing is visible".
pub const ASSUMED_VIEWPORT_HEIGHT: f32 = 400.0;

/// Moves the active file tab's find selection by `delta` (wrapping), moves
/// the cursor to the newly-current match, and — if that match isn't already
/// within the visible scroll range — scrolls it into view, centered in the
/// viewport.
pub fn find_step(state: &mut State, delta: i32) -> iced::Task<Message> {
    let Some(path) = active_file_path(state) else {
        return iced::Task::none();
    };
    let font_size = state.editor_font_size;
    let word_wrap = state.word_wrap;
    let Some(editor) = find_editor_mut(state, &path) else {
        return iced::Task::none();
    };
    let Some(find) = editor.find.as_mut() else {
        return iced::Task::none();
    };
    if find.matches.is_empty() {
        return iced::Task::none();
    }
    let len = find.matches.len() as i32;
    let next = (find.current as i32 + delta).rem_euclid(len) as usize;
    find.just_wrapped = if delta > 0 {
        next < find.current
    } else {
        next > find.current
    };
    find.current = next;
    let target = find.matches[find.current];
    let cursor: CursorPos = editor.document.line_col(target.start).into();
    editor.cursor = cursor;
    editor.selection_anchor = None;
    center_line_in_viewport(editor, font_size, word_wrap, cursor.line)
}

/// The active file tab's "Replace" button: replaces the current find match,
/// then scrolls whichever match now sits at `find.current` into view — see
/// `EditorState::replace_current` for why that's already "the next one"
/// without any extra bookkeeping here.
pub fn replace_current_match(state: &mut State) -> iced::Task<Message> {
    let Some(path) = active_file_path(state) else {
        return iced::Task::none();
    };
    let font_size = state.editor_font_size;
    let word_wrap = state.word_wrap;
    let Some(editor) = find_editor_mut(state, &path) else {
        return iced::Task::none();
    };
    editor.replace_current();
    let Some(find) = editor.find.as_ref() else {
        return iced::Task::none();
    };
    let Some(target) = find.matches.get(find.current).copied() else {
        return iced::Task::none();
    };
    let line = editor.document.line_col(target.start).0;
    center_line_in_viewport(editor, font_size, word_wrap, line)
}

/// The active file tab's "Replace All" button.
pub fn replace_all_matches(state: &mut State) {
    let Some(path) = active_file_path(state) else {
        return;
    };
    let Some(editor) = find_editor_mut(state, &path) else {
        return;
    };
    editor.replace_all();
}

/// Scrolls `editor`'s viewport just enough to center `line`, if it isn't
/// already fully visible — shared by Find's "jump to next match" and Go to
/// Line, which both want "leave it alone if visible, otherwise recenter"
/// rather than `scroll_cursor_into_view`'s minimal nudge.
pub fn center_line_in_viewport(
    editor: &mut EditorState,
    font_size: f32,
    word_wrap: bool,
    line: usize,
) -> iced::Task<Message> {
    let line_height = editor_canvas::line_height_px(font_size * editor.md_live().shape(line).scale());
    editor.reveal_line(line);
    editor.scroll_anim = None;
    let line_top = row_top_in(editor, font_size, word_wrap, line, 0);
    let line_bottom = line_top + line_height;
    let viewport_height = if editor.viewport_height > 0.0 {
        editor.viewport_height
    } else {
        ASSUMED_VIEWPORT_HEIGHT
    };
    let visible_top = editor.scroll_offset;
    let visible_bottom = visible_top + viewport_height;

    if line_top >= visible_top && line_bottom <= visible_bottom {
        return iced::Task::none();
    }

    let target_offset = (line_top - viewport_height / 2.0).max(0.0);
    // Updated by hand, same reasoning as `scroll_cursor_into_view`: the next
    // caller in the same tick (e.g. a held Find-next) must see this scroll
    // as already applied, not recompute against the pre-scroll viewport.
    editor.scroll_offset = target_offset;
    // Also resets horizontal scroll back to the line's start, rather than
    // trying to horizontally center on whatever column the jump landed on —
    // simpler, and right often enough (most lines worth jumping to fit
    // on-screen once scrolled to their start); a match deep inside an
    // unusually long line may still need a manual scroll right afterward.
    editor.scroll_offset_x = 0.0;
    iced::widget::operation::scroll_to(
        editor_scroll_id(),
        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: target_offset },
    )
}

/// The top of the visual row `(line, col)` is drawn on in `editor`,
/// through word wrap and folded lines.
pub(crate) fn row_top_in(editor: &EditorState, font_size: f32, word_wrap: bool, line: usize, col: usize) -> f32 {
    let md = editor.md_live();
    if !word_wrap && editor.hidden.is_empty() && !md.scaled {
        return editor_canvas::line_top(line, font_size);
    }
    let wrap_cols = word_wrap.then(|| {
        editor_canvas::wrap_cols_for_pane(
            if editor.viewport_width > 0.0 { editor.viewport_width } else { ASSUMED_VIEWPORT_WIDTH },
            font_size,
        )
    });
    let offsets = editor_canvas::row_offsets(&editor.document, wrap_cols, &editor.hidden, &md);
    editor_canvas::row_top(&editor.document, &offsets, wrap_cols, &md, line, col, font_size)
}

/// Assumed editor viewport width (px) when `EditorState::viewport_width`
/// hasn't been reported yet — the horizontal sibling of
/// `ASSUMED_VIEWPORT_HEIGHT`, same reasoning.
pub const ASSUMED_VIEWPORT_WIDTH: f32 = 700.0;

/// Scrolls the active file tab's editor just far enough to put the caret on
/// screen, in whichever axis (or both) it isn't already.
///
/// Without this the view never followed the cursor at all — `scroll_to` was
/// reachable only from `find_step` (now `center_line_in_viewport`) — so
/// holding Down, or typing past the bottom or right edge, walked the caret
/// off-screen and left you editing blind.
///
/// Scrolls *minimally*, unlike `center_line_in_viewport`'s deliberate
/// centering: arrowing one line past the edge should nudge the view one
/// line, not fling the caret into the middle of the screen. A no-op in both
/// axes while the caret is already fully visible, which matters because
/// this runs on every cursor move and every keystroke — it must never fight
/// the user's own scrolling.
pub fn scroll_cursor_into_view(state: &mut State, pane: Pane) -> iced::Task<Message> {
    let Some(path) = pane_file_path(state, pane) else {
        return iced::Task::none();
    };
    let font_size = state.editor_font_size;
    let word_wrap = state.word_wrap;
    let Some(editor) = find_editor_mut(state, &path) else {
        return iced::Task::none();
    };
    let scroll_id = match pane {
        Pane::Primary => editor_scroll_id(),
        Pane::Split => split_editor_scroll_id(),
        Pane::Solo(id) => solo_editor_scroll_id(id),
    };

    editor.reveal_line(editor.cursor.line);
    let line_top = row_top_in(editor, font_size, word_wrap, editor.cursor.line, editor.cursor.col);
    // The size this line's text is drawn at: bigger for a Markdown heading.
    let line_font_size = font_size * editor.md_live().shape(editor.cursor.line).scale();
    let line_bottom = line_top + editor_canvas::line_height_px(line_font_size);
    let viewport_height = if editor.viewport_height > 0.0 {
        editor.viewport_height
    } else {
        ASSUMED_VIEWPORT_HEIGHT
    };
    let visible_top = editor.scroll_offset;
    let visible_bottom = visible_top + viewport_height;
    let target_y = if line_top < visible_top {
        Some(line_top)
    } else if line_bottom > visible_bottom {
        Some(line_bottom - viewport_height)
    } else {
        None
    };

    // Word wrap has no horizontal scroll at all (the canvas is exactly the
    // pane's width — see `shell.rs`'s `code_area`), so there is nothing for
    // this half to do: every column of a wrapped row is already on-screen
    // by construction.
    let (target_x, visible_left) = if word_wrap {
        (None, 0.0)
    } else {
        // Treats the caret as one char wide rather than a zero-width point,
        // so the char just typed at the far edge is fully in view, not just
        // the caret's own leading pixel.
        let char_width = editor_canvas::char_width_px(line_font_size);
        let col_left = editor_canvas::col_left(editor.cursor.col, line_font_size);
        let col_right = col_left + char_width;
        let viewport_width = if editor.viewport_width > 0.0 {
            editor.viewport_width
        } else {
            ASSUMED_VIEWPORT_WIDTH
        };
        let visible_left = editor.scroll_offset_x;
        let visible_right = visible_left + viewport_width;
        let target_x = if col_left < visible_left {
            Some(col_left)
        } else if col_right > visible_right {
            Some(col_right - viewport_width)
        } else {
            None
        };
        (target_x, visible_left)
    };

    if target_y.is_none() && target_x.is_none() {
        return iced::Task::none();
    }
    let target_y = target_y.unwrap_or(visible_top).max(0.0);
    let target_x = target_x.unwrap_or(visible_left).max(0.0);
    // The gutter lives in the same scrollable canvas as the text (columns
    // `0..text_x0`), so scrolling to exactly `col_left` of an early column
    // would leave a sliver of it (or all of it, for column 0 itself)
    // permanently hidden to the left of the viewport for no benefit — there
    // is nothing useful *between* 0 and `text_x0` to reveal by stopping
    // short of it. Snap to 0 instead whenever the target would do that.
    let text_x0 = editor_canvas::col_left(0, font_size);
    let target_x = if word_wrap || target_x <= text_x0 { 0.0 } else { target_x };

    // Updated by hand rather than waiting for the scrollable's `on_scroll` to
    // report back: the next keystroke of a held arrow key redoes this same
    // arithmetic, and a `scroll_offset`/`scroll_offset_x` still describing
    // the pre-scroll viewport would make it scroll a second time for
    // something already visible.
    editor.scroll_offset = target_y;
    editor.scroll_offset_x = target_x;
    // Following the caret wins over a wheel scroll still gliding.
    editor.scroll_anim = None;
    iced::widget::operation::scroll_to(
        scroll_id,
        iced::widget::scrollable::AbsoluteOffset { x: target_x, y: target_y },
    )
}

/// A mouse-wheel notch over `pane`'s editor with smooth scrolling on: moves
/// the scroll target by (`dx`, `dy`) pixels, clamped to the content, and
/// lets `advance_scroll_animations` glide the view there frame by frame.
pub fn begin_wheel_scroll(state: &mut State, pane: Pane, dx: f32, dy: f32) {
    let font_size = state.editor_font_size;
    let word_wrap = state.word_wrap;
    let Some(path) = pane_file_path(state, pane) else {
        return;
    };
    let Some(editor) = find_editor_mut(state, &path) else {
        return;
    };
    let (max_x, max_y) = max_scroll(editor, font_size, word_wrap);
    let (x, y) = (editor.scroll_offset_x, editor.scroll_offset);
    let anim = match editor.scroll_anim.as_mut() {
        Some(anim) if anim.pane == pane => anim,
        _ => editor.scroll_anim.insert(ScrollAnimation { pane, target_x: x, target_y: y, last_frame: Instant::now() }),
    };
    anim.target_x = (anim.target_x + dx).clamp(0.0, max_x);
    anim.target_y = (anim.target_y + dy).clamp(0.0, max_y);
}

/// One display frame of every smooth scroll in progress: each view moves
/// part of the way to its target (closer the longer the frame took, so the
/// glide takes the same time at any frame rate), and snaps onto it once
/// within half a pixel.
pub fn advance_scroll_animations(state: &mut State, now: Instant) -> iced::Task<Message> {
    let mut tasks = Vec::new();
    for tab in state.open_tabs.iter_mut() {
        let OpenTab::File(editor) = tab else { continue };
        let Some(anim) = editor.scroll_anim.as_mut() else { continue };
        let dt = now.saturating_duration_since(anim.last_frame).min(Duration::from_millis(100));
        anim.last_frame = now;
        let step = 1.0 - (-dt.as_secs_f32() / SCROLL_EASE.as_secs_f32()).exp();
        let mut x = editor.scroll_offset_x + (anim.target_x - editor.scroll_offset_x) * step;
        let mut y = editor.scroll_offset + (anim.target_y - editor.scroll_offset) * step;
        let (pane, target_x, target_y) = (anim.pane, anim.target_x, anim.target_y);
        if (target_x - x).abs() < 0.5 && (target_y - y).abs() < 0.5 {
            (x, y) = (target_x, target_y);
            editor.scroll_anim = None;
        }
        editor.scroll_offset = y;
        editor.scroll_offset_x = x;
        let scroll_id = match pane {
            Pane::Primary => editor_scroll_id(),
            Pane::Split => split_editor_scroll_id(),
            Pane::Solo(id) => solo_editor_scroll_id(id),
        };
        tasks.push(iced::widget::operation::scroll_to(
            scroll_id,
            iced::widget::scrollable::AbsoluteOffset { x, y },
        ));
    }
    iced::Task::batch(tasks)
}

/// Whether any editor has a smooth scroll in progress (and so needs
/// `Message::ScrollFrame` every frame).
pub fn scroll_animating(state: &State) -> bool {
    state.open_tabs.iter().any(|tab| matches!(tab, OpenTab::File(editor) if editor.scroll_anim.is_some()))
}

/// How far `editor` can scroll, `(x, y)`, through word wrap and folds —
/// the same content size `shell.rs` gives the canvas.
pub(crate) fn max_scroll(editor: &EditorState, font_size: f32, word_wrap: bool) -> (f32, f32) {
    let viewport_width = if editor.viewport_width > 0.0 { editor.viewport_width } else { ASSUMED_VIEWPORT_WIDTH };
    let viewport_height = if editor.viewport_height > 0.0 { editor.viewport_height } else { ASSUMED_VIEWPORT_HEIGHT };
    let wrap_cols = word_wrap.then(|| editor_canvas::wrap_cols_for_pane(viewport_width, font_size));
    let md = editor.md_live();
    let offsets = editor_canvas::row_offsets(&editor.document, wrap_cols, &editor.hidden, &md);
    let max_y = editor_canvas::content_height_in(&offsets, editor.document.line_count(), font_size) - viewport_height;
    let max_x = if word_wrap {
        0.0
    } else {
        editor_canvas::content_width(editor.max_line_chars().max(md.max_cols), font_size) - viewport_width
    };
    (max_x.max(0.0), max_y.max(0.0))
}

pub fn hold_scroll_position(editor: &EditorState, pane: Pane) -> iced::Task<Message> {
    let scroll_id = match pane {
        Pane::Primary => editor_scroll_id(),
        Pane::Split => split_editor_scroll_id(),
        Pane::Solo(id) => solo_editor_scroll_id(id),
    };
    iced::widget::operation::scroll_to(
        scroll_id,
        iced::widget::scrollable::AbsoluteOffset { x: editor.scroll_offset_x, y: editor.scroll_offset },
    )
}

pub const MAX_PALETTE_RESULTS: usize = 50;

/// Cap on `State::recent_files` (roadmap item 17) — same rough budget as
/// `MAX_PALETTE_RESULTS`, just for a list that's appended to constantly
/// (every file activation) rather than rebuilt fresh per query.
pub const MAX_RECENT_FILES: usize = 50;

/// The path of the active tab, if it's a `File` tab (not `Diff` or `Search`).
pub fn active_file_path(state: &State) -> Option<PathBuf> {
    match state.active_tab.as_ref()? {
        TabKey::File(path) => Some(path.clone()),
        _ => None,
    }
}

/// The file a given pane is currently showing — `Pane::Primary` is just
/// `active_file_path`; `Pane::Split` reads `state.split_tab` instead. Every
/// editing `Message` resolves its target buffer through this rather than
/// `active_file_path` directly, so a keystroke in the split pane mutates
/// the split pane's file, not the primary one.
pub fn pane_file_path(state: &State, pane: Pane) -> Option<PathBuf> {
    match pane {
        Pane::Primary => active_file_path(state),
        // The Notes window's side-by-side preview shows the active tab.
        Pane::Split if state.app_mode == AppMode::Markdown => active_file_path(state),
        Pane::Split => match state.split_tab.as_ref()? {
            TabKey::File(path) => Some(path.clone()),
            _ => None,
        },
        Pane::Solo(id) => state.solo_windows.get(&id).map(|w| w.path.clone()),
    }
}
