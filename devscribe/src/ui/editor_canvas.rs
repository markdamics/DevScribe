//! A from-scratch code editor pane: `ropey`-backed text on a monospace grid,
//! drawn directly with `iced::widget::canvas` (gutter, selection, caret,
//! tree-sitter-driven per-span coloring, LSP diagnostics) and driven by real
//! mouse/keyboard input.
use devscribe_core::conflict::Resolution;
use devscribe_core::diff::GutterMark;
use devscribe_core::lsp::DiagnosticSeverity;
use devscribe_core::syntax::{HighlightKind, Span};
use devscribe_core::theme::{Palette, Rgba};
use devscribe_core::Document;
use iced::alignment::Vertical;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, Style, Text};
use iced::widget::text::{Alignment, LineHeight};
use iced::{keyboard, mouse, Color, Pixels, Point, Rectangle, Renderer, Size, Theme};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::color::color;
use crate::fonts;
use crate::keymap::{Chord, Keymap, Scope, ShortcutAction};
use crate::state::{
    first_word_occurrence, word_range_at, word_text_at, CursorPos, Direction, EditorDiagnostic, EditorInlayHint,
    LineMarkers, LineShape, MdLive, MdRole, MdStyle, Message, Pane, ROW_UNITS,
};

/// The font-size-to-`line_height`/`char_width` ratios the original static
/// design used (22/13 and 0.6 respectively) — kept fixed so the editor's
/// proportions stay the same as `font_size` changes via the settings panel.
const LINE_HEIGHT_RATIO: f32 = 22.0 / 13.0;
const CHAR_WIDTH_RATIO: f32 = 0.6;
pub const GUTTER_WIDTH: f32 = 52.0;
const TEXT_INSET: f32 = 4.0;
const TOP_PAD: f32 = 12.0;


/// The Neovim-inspired rendering toggles from Settings → Editor, bundled so
/// the canvas (and its `CacheSig`) take one value rather than four loose
/// flags. Every field only changes how already-known text is painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditorLook {
    /// Comments and keywords in `fonts::mono_italic`.
    pub italic_syntax: bool,
    /// Hybrid gutter numbers — see `gutter_number`.
    pub relative_line_numbers: bool,
    /// `TODO:`-style badges inside comments — see `scan_todo_keywords`.
    pub todo_highlights: bool,
    /// Color-literal swatches — see `scan_color_literals`.
    pub color_previews: bool,
}

pub struct EditorCanvas {
    pub look: EditorLook,
    /// A leader sequence is open (`state::LeaderState`): every key this
    /// canvas would otherwise type goes to `Message::LeaderKey` instead.
    pub leader_active: bool,
    pub keymap: std::sync::Arc<Keymap>,
    /// The settings window is in front, so no key is meant for this canvas.
    pub keys_off: bool,
    /// `state::State::focus_request` — `(pane, generation)`. The canvas
    /// applies a generation it hasn't seen on the next key event: focus if
    /// it names this pane, release focus otherwise. iced gives a canvas no
    /// way to be focused from outside, so this is how `s h`/`s l` move it.
    pub focus_request: Option<(Pane, u64)>,
    /// mini.diff's overlay (`g d`) — see `draw_diff_overlay_band`.
    pub diff_overlay: bool,
    pub document: Document,
    pub cursor: CursorPos,
    pub selection: Option<(usize, usize)>,
    pub palette: Palette,
    pub caret_visible: bool,
    /// Document-ordered, non-overlapping byte-range spans from
    /// `devscribe_core::syntax`. Empty for files with no wired grammar,
    /// in which case lines fall back to a single flat color.
    pub highlights: Rc<Vec<Span>>,
    pub diagnostics: Rc<Vec<EditorDiagnostic>>,
    /// Every bracket character's nesting depth, document-ordered — see
    /// `devscribe_core::bracket::bracket_depths`. Read only when
    /// `bracket_colorization_enabled` is set; otherwise brackets render with
    /// their ordinary syntax color like any other punctuation.
    pub bracket_depths: Rc<Vec<devscribe_core::bracket::BracketDepth>>,
    pub bracket_colorization_enabled: bool,
    /// Inline type hints (roadmap item 13) — document-ordered by
    /// `(line, col)`, drawn as dimmed ghost text right after each position.
    /// Empty whenever the language server hasn't replied yet, the language
    /// doesn't support them, or they're turned off (`EditorState::
    /// inlay_hints`'s own doc comment covers the lifecycle; the on/off
    /// switch happens before this ever gets populated, in
    /// `request_inlay_hints_for`).
    pub inlay_hints: Rc<Vec<EditorInlayHint>>,
    /// Per-buffer-line added/modified/removed marker, from `EditorState`'s
    /// diff against `HEAD` — drawn as a small colored gutter bar, and what a
    /// gutter click's `Message::RevertLine` acts on. Empty for a file with
    /// no diff (no repo, untracked, or unchanged).
    pub gutter_marks: Rc<Vec<Option<GutterMark>>>,
    /// `EditorState::revision()` as of this frame — bumped on every buffer
    /// mutation, and the cheapest available proxy for "has the document
    /// changed" (comparing `document` itself would mean walking the whole
    /// rope). Part of `CacheSig`, below.
    pub content_revision: u64,
    pub pending_revert_line: Option<usize>,
    /// Toggled from the settings panel. Only hides the inline `// message`
    /// annotation — the wavy underline stays either way.
    pub problem_lens_enabled: bool,
    /// Toggled from the settings panel. Only hides the gutter's line-number
    /// digits — the gutter itself (git-diff marks, revert clicks) still
    /// works either way, and an armed line's "Revert" prompt still shows.
    pub show_line_numbers: bool,
    /// Toggled from the settings panel. When on, a buffer line wider than
    /// the pane renders as several visual rows instead of scrolling
    /// sideways — see the module-level wrap functions (`wrap_row_starts`,
    /// `row_offsets`) for how `draw`/`hit_test` share one code path
    /// with the unwrapped case (a line is just "one row" there) rather than
    /// duplicating all the position math per mode.
    pub word_wrap: bool,
    /// Cumulative height before each buffer line, in `ROW_UNITS`ths of a
    /// row, plus a trailing total (`row_offsets`'s own doc comment) — `shell.rs` computes
    /// this once per view rebuild (it needs `Document` access anyway, to
    /// size the canvas) and both `draw` and `hit_test` reuse the same copy
    /// rather than each re-deriving it. Empty and unused while every line is
    /// one normal row (no word wrap, folds or Markdown headings).
    pub wrap_offsets: Rc<Vec<u32>>,
    /// Live Markdown styling and row heights; empty for other languages.
    pub md: Rc<MdLive>,
    /// Set from the settings panel's font-size stepper.
    pub font_size: f32,
    /// In-file find (Ctrl+F) match ranges, as absolute char ranges — same
    /// coordinate space as `selection`. Empty when find is closed.
    pub find_matches: Vec<(usize, usize)>,
    /// Index into `find_matches` of the current (more prominently
    /// highlighted) match. Meaningless when `find_matches` is empty.
    pub find_current: usize,
    /// The bracket pair (absolute char indices, same coordinate space as
    /// `selection`/`find_matches`) touching the cursor — see
    /// `devscribe_core::bracket::matching_bracket_pair`, which `shell.rs`
    /// calls fresh on every `view()` rebuild (cheap and bounded, same
    /// reasoning as recomputing `find_matches` there rather than caching it
    /// on `EditorState`). `None` when the cursor isn't touching a bracket,
    /// the bracket has no partner, or one of them is inside a string/comment.
    pub bracket_match: Option<(usize, usize)>,
    /// Every occurrence of the identifier under the cursor, as absolute char
    /// ranges — same coordinate space as `selection`/`find_matches`. Empty
    /// whenever the cursor isn't on an identifier, or a selection is active
    /// (see `code_area`'s own call site for why). See
    /// `EditorState::word_occurrences`.
    pub occurrences: Vec<(usize, usize)>,
    pub scroll_offset: f32,
    pub viewport_height: f32,
    /// The active GitHub Copilot inline suggestion's first line, already
    /// position-validated against the current cursor by the caller (`None`
    /// whenever `editor.ghost_completion` doesn't match `editor.cursor`) —
    /// see `EditorState::ghost_completion`'s own doc comment for why only
    /// the first line is shown even for a multi-line suggestion (accepting
    /// still inserts the whole thing; this is a rendering-only limitation).
    pub ghost_text: Option<String>,
    /// Which pane this instance renders — stamped onto every `Message` it
    /// publishes (see `Pane`'s own doc comment) and used to gate the
    /// primary-only interactions below (go to definition, hover, gutter
    /// revert) to `Pane::Primary`.
    pub pane: Pane,
    /// Multi-cursor state (`Ctrl+D` / Alt-drag column select) beyond the
    /// primary `cursor`/`selection` above — each entry is an additional
    /// caret plus its own selection range, if any. Drawn in the same
    /// uncached overlay pass as the primary caret (`draw_extra_cursors`)
    /// rather than through `text_cache`, so this doesn't need its own entry
    /// in `CacheSig`: it already redraws every frame regardless. Empty
    /// outside multi-cursor mode, the overwhelmingly common case.
    pub extra_cursors: Vec<(CursorPos, Option<(usize, usize)>)>,
    /// Lines with a `Ctrl+Shift+M` bookmark — drawn as a small gutter dot.
    /// Small and infrequently-changing enough to compare by value in
    /// `CacheSig` rather than needing an `Rc` pointer-identity shortcut like
    /// `highlights`/`diagnostics`/`gutter_marks`.
    pub bookmarks: std::collections::BTreeSet<usize>,
    /// The line to draw the quick-fix lightbulb on: the caret's line, when
    /// it has a diagnostic and a language server is ready to offer fixes.
    /// Clicking it opens the code-action menu (`Message::ShowCodeActions`).
    pub lightbulb_line: Option<usize>,
    /// The language server's semantic tokens — only `mutable` is read
    /// here (underlined); their colours are already merged into
    /// `highlights`.
    pub semantic: Rc<crate::state::SemanticOverlay>,
    /// Every range that can fold and the folded ones (see `EditorState::
    /// fold_ranges`/`folded`), for the gutter chevrons and the `⋯` marker
    /// after a folded line. The lines they hide are already left out of
    /// `wrap_offsets`.
    pub fold_ranges: Rc<Vec<(usize, usize)>>,
    pub folded: Rc<std::collections::BTreeMap<usize, usize>>,
    /// Merge conflicts (tinted, with buttons to resolve them) and tests
    /// (with a run button in the gutter).
    pub markers: Rc<LineMarkers>,
    /// Take mouse-wheel notches from the scrollable and animate them
    /// (`Message::EditorWheel`). Not for solo views, whose scroll position
    /// only lives in the shared editor for the span of one message.
    pub smooth_scrolling: bool,
    /// Glide the caret to a new position rather than jumping (see
    /// `CaretGlide`).
    pub smooth_caret: bool,
    /// Sticky-scroll headers (roadmap item 18) — `(header, start_line)`
    /// pairs, outermost first, for whichever enclosing scopes have scrolled
    /// above the viewport. Precomputed by `shell.rs`'s `code_area` (it needs
    /// `EditorState::sticky_scopes_at_line`, which this struct has no access
    /// to — it only ever holds a bare `Document`) from `first_visible_line`.
    /// Always empty under word wrap: a wrapped row and a buffer line aren't
    /// the same thing, and `first_visible_line`'s plain scroll-offset math
    /// doesn't account for that.
    pub sticky_scopes: Vec<(String, usize)>,
    /// The Markdown Notes window: Ctrl+B / Ctrl+I / Ctrl+Shift+K /
    /// Ctrl+Shift+X format text (`Message::MdFormat`) instead of falling
    /// through to the app-wide shortcuts.
    pub markdown_keys: bool,
}

/// The text size one buffer line is drawn at.
#[derive(Debug, Clone, Copy)]
struct LineMetrics {
    font_size: f32,
    char_width: f32,
    line_height: f32,
}

impl LineMetrics {
    fn new(font_size: f32, shape: LineShape) -> Self {
        let font_size = font_size * shape.scale();
        Self { font_size, char_width: font_size * CHAR_WIDTH_RATIO, line_height: font_size * LINE_HEIGHT_RATIO }
    }
}

/// How one run of text is painted.
#[derive(Clone, Copy)]
struct Ink {
    color: Color,
    font: iced::Font,
    /// Draw it twice, a hair apart: there's no bold italic face bundled.
    embolden: bool,
    /// Let bracket-pair colours override `color`.
    brackets: bool,
}

/// Local interaction state, plus the tessellated-geometry cache — neither is
/// ever synced back into `State` directly. Real edits flow out as
/// `Message`s; the interaction fields only track "does this canvas currently
/// have focus" and "what modifiers are held", the same pattern
/// `iced::widget::text_input` uses internally. The cache fields exist purely
/// as a rendering optimization (see `CacheSig`) and never affect behavior.
#[derive(Default)]
pub struct CanvasState {
    focused: bool,
    /// The last `EditorCanvas::focus_request` generation applied.
    focus_gen_seen: u64,
    modifiers: keyboard::Modifiers,
    /// `true` from a left-button press until its matching release — while
    /// set, further `CursorMoved` events extend the selection (drag-select).
    dragging: bool,
    /// `(when, line, col)` of the last left-button press, for double/triple
    /// click detection — a same-cell press within `CLICK_STREAK_WINDOW`
    /// advances `click_streak`; anything else resets it to a fresh single.
    last_click: Option<(Instant, usize, usize)>,
    /// `Some((line, col))` the drag started at, from an Alt+press until its
    /// matching release — while set, `CursorMoved` events publish
    /// `Message::EditorColumnSelect` (a rectangular block selection) instead
    /// of the ordinary `EditorClick { extend: true, .. }` drag-select.
    column_select_anchor: Option<(usize, usize)>,
    /// 1 = plain click, 2 = double (select word), 3 = triple (select line),
    /// wrapping back to 1 on a fourth same-cell click.
    click_streak: u8,
    /// The `(line, col)` the mouse was last resting over — lets hover
    /// tracking publish `Message::EditorHoverMove` only on an actual cell
    /// change, not on every sub-pixel `CursorMoved` a stationary mouse can
    /// still generate.
    hover_cell: Option<(usize, usize)>,
    /// Tessellated text/highlights/gutter/diagnostics geometry from the last
    /// `draw` whose `CacheSig` still matches — everything in `draw` except
    /// the caret and ghost-text overlay (see `draw`'s own doc comment on why
    /// those are split out). `iced`'s `Cache` already re-tessellates for
    /// free on a bounds/size change, so `CacheSig` only needs to track the
    /// *content* inputs `draw_content` reads.
    text_cache: canvas::Cache,
    /// The `CacheSig` `text_cache` was last populated from. `RefCell` because
    /// `canvas::Program::draw` only gets `&Self::State` — same interior-
    /// mutability shape `canvas::Cache` itself already relies on to be
    /// usable from behind a shared reference.
    cached_sig: RefCell<Option<CacheSig>>,
    /// Where the caret was last laid out, and the buffer revision then —
    /// see `track_caret`.
    caret_at: Option<(Point, u64)>,
    caret_glide: Option<CaretGlide>,
}

/// The caret gliding from `from` to `to`, started at `start` and lasting
/// `CARET_GLIDE`. Only moves that leave the text unchanged glide (arrow
/// keys, clicks, jumps); typing moves the caret instantly, which is VS
/// Code's "explicit" smooth-caret mode.
#[derive(Debug, Clone, Copy)]
struct CaretGlide {
    from: Point,
    to: Point,
    start: Instant,
}

const CARET_GLIDE: Duration = Duration::from_millis(90);

const CLICK_STREAK_WINDOW: Duration = Duration::from_millis(450);

/// Every input `draw_content` reads, snapshotted once per `draw` call and
/// compared against the previous frame's — a change here is what earns a
/// `text_cache.clear()`. Deliberately excludes anything caret-blink-only
/// (`caret_visible`) or hover-only (`ghost_text` follows the cursor, but
/// dwell-hover state doesn't touch `draw_content` at all): those redraw via
/// the small, uncached overlay frame in `draw` instead, so a 530ms caret
/// blink no longer re-tessellates every glyph in the visible viewport.
#[derive(Clone, PartialEq)]
struct CacheSig {
    look: EditorLook,
    diff_overlay: bool,
    /// Together with `content_revision`, distinguishes one open file from
    /// another reusing the same `CanvasState` (tab switches reuse one canvas
    /// widget instance) — two distinct files can otherwise land on the same
    /// revision number (e.g. both freshly opened, at 0).
    path: Option<PathBuf>,
    content_revision: u64,
    highlights_ptr: usize,
    diagnostics_ptr: usize,
    gutter_marks_ptr: usize,
    bracket_depths_ptr: usize,
    bracket_colorization_enabled: bool,
    inlay_hints_ptr: usize,
    pending_revert_line: Option<usize>,
    problem_lens_enabled: bool,
    show_line_numbers: bool,
    word_wrap: bool,
    font_size: f32,
    find_matches: Vec<(usize, usize)>,
    find_current: usize,
    bracket_match: Option<(usize, usize)>,
    occurrences: Vec<(usize, usize)>,
    scroll_offset: f32,
    viewport_height: f32,
    selection: Option<(usize, usize)>,
    /// Only the cursor's *line* — its column only ever affects the caret and
    /// ghost text, both drawn in the uncached overlay, so plain horizontal
    /// cursor movement no longer re-tessellates the whole viewport either.
    cursor_line: usize,
    palette: Palette,
    pane: Pane,
    bookmarks: std::collections::BTreeSet<usize>,
    lightbulb_line: Option<usize>,
    semantic_ptr: usize,
    fold_ranges_ptr: usize,
    folded_ptr: usize,
    markers_ptr: usize,
    md_ptr: usize,
    sticky_scopes: Vec<(String, usize)>,
}

impl EditorCanvas {
    fn metrics(&self, line: usize) -> LineMetrics {
        LineMetrics::new(self.font_size, self.md.shape(line))
    }

    /// Where the caret before `(line, col)` is drawn: the top-left corner
    /// of that cell, in canvas coordinates.
    fn cell_point(&self, line: usize, col: usize, canvas_width: f32) -> Point {
        let wrap_cols = self.word_wrap.then(|| self.row_cols(canvas_width));
        let row = row_position(&self.document, &self.md, wrap_cols, line, col);
        let shape = self.md.shape(line);
        Point::new(
            GUTTER_WIDTH + TEXT_INSET + row.visual_col(col) as f32 * self.metrics(line).char_width,
            units_top(line_units_top(&self.wrap_offsets, line) + row.row_in_line as u32 * shape.units, self.font_size),
        )
    }

    /// The caret's top-left corner in canvas coordinates.
    fn caret_point(&self, bounds_width: f32) -> Point {
        self.cell_point(self.cursor.line, self.cursor.col, bounds_width)
    }

    /// Runs on every frame this canvas draws: notices the caret has moved
    /// since the last one and, if the text didn't change, starts a glide
    /// from wherever it's showing now. Keeps asking for frames until the
    /// glide ends.
    fn track_caret(&self, state: &mut CanvasState, now: Instant, bounds_width: f32) -> Option<canvas::Action<Message>> {
        let target = self.caret_point(bounds_width);
        if let Some((previous, revision)) = state.caret_at
            && previous != target
        {
            state.caret_glide = (self.smooth_caret && revision == self.content_revision).then(|| CaretGlide {
                from: displayed_caret(state.caret_glide, previous, now),
                to: target,
                start: now,
            });
        }
        state.caret_at = Some((target, self.content_revision));
        match state.caret_glide {
            Some(glide) if now.saturating_duration_since(glide.start) < CARET_GLIDE => Some(canvas::Action::request_redraw()),
            _ => {
                state.caret_glide = None;
                None
            }
        }
    }

    /// Whether lines and visual rows differ (word wrap, folded lines or
    /// enlarged headings), so positions go through `wrap_offsets`.
    fn has_row_map(&self) -> bool {
        !self.wrap_offsets.is_empty()
    }

    /// Whether `line` takes no rows (it's inside a fold).
    fn line_is_hidden(&self, line: usize) -> bool {
        self.has_row_map() && self.wrap_offsets.get(line + 1).is_some_and(|&next| next == self.wrap_offsets[line])
    }

    /// The wrap width in normal-sized chars, or effectively unlimited
    /// without word wrap.
    fn row_cols(&self, canvas_width: f32) -> usize {
        if self.word_wrap {
            wrap_cols_for(canvas_width - GUTTER_WIDTH - TEXT_INSET, self.font_size * CHAR_WIDTH_RATIO)
        } else {
            usize::MAX
        }
    }

    /// See `CacheSig`'s own doc comment for what this is and why each field
    /// is (or isn't) in it. Notably absent: `wrap_offsets` — `shell.rs`
    /// rebuilds it fresh (a new `Rc::new`) on every `view()` call rather
    /// than storing it in `EditorState`, so its *pointer* changes every
    /// frame regardless of content; its actual derivation (document +
    /// `word_wrap` + pane width + `font_size`) is already covered by
    /// `content_revision`/`path`, `word_wrap`, and `font_size` here, plus
    /// `canvas::Cache`'s own automatic invalidation on a `bounds` (i.e. pane
    /// width) change — so leaving it out doesn't miss anything, and keying
    /// on the pointer instead would have made the cache never hit.
    fn cache_signature(&self) -> CacheSig {
        CacheSig {
            look: self.look,
            diff_overlay: self.diff_overlay,
            path: self.document.path().map(std::path::Path::to_path_buf),
            content_revision: self.content_revision,
            highlights_ptr: Rc::as_ptr(&self.highlights) as usize,
            diagnostics_ptr: Rc::as_ptr(&self.diagnostics) as usize,
            gutter_marks_ptr: Rc::as_ptr(&self.gutter_marks) as usize,
            bracket_depths_ptr: Rc::as_ptr(&self.bracket_depths) as usize,
            bracket_colorization_enabled: self.bracket_colorization_enabled,
            inlay_hints_ptr: Rc::as_ptr(&self.inlay_hints) as usize,
            pending_revert_line: self.pending_revert_line,
            problem_lens_enabled: self.problem_lens_enabled,
            show_line_numbers: self.show_line_numbers,
            word_wrap: self.word_wrap,
            font_size: self.font_size,
            find_matches: self.find_matches.clone(),
            find_current: self.find_current,
            bracket_match: self.bracket_match,
            occurrences: self.occurrences.clone(),
            scroll_offset: self.scroll_offset,
            viewport_height: self.viewport_height,
            selection: self.selection,
            cursor_line: self.cursor.line,
            palette: self.palette,
            pane: self.pane,
            bookmarks: self.bookmarks.clone(),
            lightbulb_line: self.lightbulb_line,
            semantic_ptr: Rc::as_ptr(&self.semantic) as usize,
            fold_ranges_ptr: Rc::as_ptr(&self.fold_ranges) as usize,
            folded_ptr: Rc::as_ptr(&self.folded) as usize,
            markers_ptr: Rc::as_ptr(&self.markers) as usize,
            md_ptr: Rc::as_ptr(&self.md) as usize,
            sticky_scopes: self.sticky_scopes.clone(),
        }
    }

    /// `canvas_width` is `bounds.width` from whichever `canvas::Event`
    /// handler called this — needed only for `word_wrap`'s column math
    /// (`wrap_cols_for`), since unwrapped hit-testing never had to know the
    /// canvas's own width (a line's column is just `x / char_width`
    /// regardless of how wide the canvas is).
    fn hit_test(&self, position: Point, canvas_width: f32) -> (usize, usize) {
        let total_lines = self.document.line_count().max(1);
        let x = (position.x - GUTTER_WIDTH - TEXT_INSET).max(0.0);

        if self.has_row_map() {
            let total_units = self.wrap_offsets.last().copied().unwrap_or(ROW_UNITS).max(1);
            let unit = units_at(position.y, self.font_size).min(total_units - 1);
            let line = line_at_unit(&self.wrap_offsets, unit).min(total_lines - 1);
            let shape = self.md.shape(line);
            let col_in_row = (x / self.metrics(line).char_width).round() as usize;
            if !self.word_wrap {
                return (line, col_in_row.min(self.document.line_len_chars(line)));
            }

            let row_in_line = ((unit - self.wrap_offsets[line]) / shape.units) as usize;
            let (cols, hang) = wrap_budget(shape, self.row_cols(canvas_width));
            let text = self.document.line_text_capped(line, crate::state::MAX_RENDERED_LINE_CHARS);
            let row_starts = wrap_row_starts(&text, cols, hang);
            let row_in_line = row_in_line.min(row_starts.len() - 1);
            let row_start_char = byte_to_char(&text, row_starts[row_in_line]);
            let row_end_char = row_starts
                .get(row_in_line + 1)
                .map(|&b| byte_to_char(&text, b))
                .unwrap_or_else(|| text.chars().count());
            let col_in_row = if row_in_line > 0 { col_in_row.saturating_sub(hang) } else { col_in_row };
            return (line, row_start_char + col_in_row.min(row_end_char - row_start_char));
        }

        let line = ((units_at(position.y, self.font_size) / ROW_UNITS) as usize).min(total_lines - 1);
        let col = (x / self.metrics(line).char_width).round() as usize;
        (line, col.min(self.document.line_len_chars(line)))
    }

    /// Draws `content` (the exact bytes `[content_start_byte,
    /// content_start_byte + content.len())` of the document) at `(base_x,
    /// y)`, splitting out any bracket character `self.bracket_depths` knows
    /// about into its own rainbow-colored `fill_text` call — everything else
    /// keeps `base_color`. Falls back to a single `fill_text` call (no split
    /// at all) whenever colorization is off or no bracket falls in this
    /// segment, so an ordinary non-bracket span (the overwhelming majority)
    /// costs exactly what it did before this existed.
    #[allow(clippy::too_many_arguments)]
    fn fill_span_text(
        &self,
        frame: &mut Frame,
        content: &str,
        content_start_byte: usize,
        base_x: f32,
        y: f32,
        metrics: LineMetrics,
        ink: Ink,
    ) {
        let base_color = ink.color;
        let fill = |frame: &mut Frame, piece: &str, x: f32, color: Color| {
            let mut draw = |x: f32| {
                frame.fill_text(Text {
                    // One cell like any other char: left to the text engine,
                    // a tab would push what follows away from the caret.
                    content: piece.replace('\t', " "),
                    position: Point::new(x, y),
                    color,
                    size: Pixels(metrics.font_size),
                    line_height: LineHeight::Absolute(Pixels(metrics.line_height)),
                    font: ink.font,
                    align_y: Vertical::Top,
                    ..Text::default()
                });
            };
            draw(x);
            if ink.embolden {
                draw(x + metrics.font_size * 0.04);
            }
        };

        if !ink.brackets || !self.bracket_colorization_enabled || self.bracket_depths.is_empty() {
            fill(frame, content, base_x, base_color);
            return;
        }
        let content_end_byte = content_start_byte + content.len();
        let start_idx = self.bracket_depths.partition_point(|b| b.byte_idx < content_start_byte);
        if self.bracket_depths.get(start_idx).is_none_or(|b| b.byte_idx >= content_end_byte) {
            fill(frame, content, base_x, base_color);
            return;
        }

        let char_width = metrics.char_width;
        let palette = self.palette.bracket_pair_colors;
        let mut cursor_byte = 0usize;
        let mut cursor_chars = 0usize;
        let mut i = start_idx;
        while i < self.bracket_depths.len() && self.bracket_depths[i].byte_idx < content_end_byte {
            let rel = self.bracket_depths[i].byte_idx - content_start_byte;
            // Defensive: an offset that's gone stale relative to the text
            // (it should never, see `EditorState::shift_highlights`) must not
            // be sliced at — inside a multi-byte char that panics and takes
            // the whole editor down. An ASCII bracket byte is always its own
            // char, so checking for one also guarantees `rel..rel + 1` is safe.
            if rel < cursor_byte || !matches!(content.as_bytes()[rel], b'(' | b')' | b'[' | b']' | b'{' | b'}') {
                i += 1;
                continue;
            }
            if rel > cursor_byte {
                let piece = &content[cursor_byte..rel];
                fill(frame, piece, base_x + cursor_chars as f32 * char_width, base_color);
                cursor_chars += piece.chars().count();
            }
            let depth = self.bracket_depths[i].depth;
            let bracket_color = color(palette[(depth.saturating_sub(1) as usize) % palette.len()]);
            fill(frame, &content[rel..rel + 1], base_x + cursor_chars as f32 * char_width, bracket_color);
            cursor_chars += 1;
            cursor_byte = rel + 1;
            i += 1;
        }
        if cursor_byte < content.len() {
            fill(frame, &content[cursor_byte..], base_x + cursor_chars as f32 * char_width, base_color);
        }
    }

    /// Draws one visual row of a Markdown buffer from its live styling:
    /// `row_text` starts at buffer byte `row_start`, drawn from `x0`.
    fn draw_markdown_row(&self, frame: &mut Frame, row_text: &str, row_start: usize, x0: f32, y: f32, metrics: LineMetrics) {
        let p = self.palette;
        let LineMetrics { char_width, line_height, .. } = metrics;
        let row_end = row_start + row_text.len();
        let first = self.md.spans.partition_point(|s| s.end <= row_start);
        let mut x = x0;
        for span in self.md.spans[first..].iter().take_while(|s| s.start < row_end) {
            let (start, end) = (span.start.max(row_start), span.end.min(row_end));
            // Same guard as `fill_span_text`'s: never slice off a boundary.
            let Some(piece) = row_text.get(start - row_start..end - row_start) else { continue };
            let width = piece.chars().count() as f32 * char_width;
            if !piece.trim().is_empty() {
                let ink = markdown_ink(span.style, p);
                if span.style.role == MdRole::Code {
                    // Translucent, so a selection or find match under it
                    // still shows.
                    let pill = Path::rounded_rectangle(
                        Point::new(x - 2.0, y + line_height * 0.08),
                        Size::new(width + 4.0, line_height * 0.84),
                        (line_height * 0.22).into(),
                    );
                    frame.fill(&pill, tint(p.text_muted, 0.12));
                    frame.stroke(
                        &pill,
                        Stroke { style: Style::Solid(tint(p.text_muted, 0.3)), width: 1.0, ..Stroke::default() },
                    );
                }
                self.fill_span_text(frame, piece, start, x, y, metrics, ink);
                if span.style.strike {
                    frame.fill(&Path::rectangle(Point::new(x, y + line_height * 0.52), Size::new(width, 1.0)), ink.color);
                }
            }
            x += width;
        }
    }

    /// mini.diff's overlay, body half: a full-width tint behind a changed
    /// line — green for added, the warning hue for modified — and a red rule
    /// along the top of a line that has `HEAD` lines deleted above it.
    fn draw_diff_overlay_band(&self, frame: &mut Frame, line: usize, y: f32, width: f32) {
        let p = self.palette;
        let line_height = self.metrics(line).line_height;
        let Some(mark) = self.gutter_marks.get(line).and_then(Option::as_ref) else {
            return;
        };
        let text_w = width - GUTTER_WIDTH;
        match mark {
            GutterMark::Added => {
                frame.fill(&Path::rectangle(Point::new(GUTTER_WIDTH, y), Size::new(text_w, line_height)), tint(p.status_success, 0.14));
            }
            GutterMark::Modified { .. } => {
                frame.fill(&Path::rectangle(Point::new(GUTTER_WIDTH, y), Size::new(text_w, line_height)), tint(p.status_warning, 0.12));
            }
            GutterMark::RemovedAbove { .. } => {
                frame.fill(&Path::rectangle(Point::new(GUTTER_WIDTH, y), Size::new(text_w, 1.5)), tint(p.status_danger, 0.8));
            }
        }
    }

    /// Tints a line that's part of a merge conflict by the side it's on.
    fn draw_conflict_band(&self, frame: &mut Frame, line: usize, y: f32, width: f32) {
        let p = self.palette;
        let conflicts = &self.markers.conflicts;
        let Some(conflict) = conflicts.get(conflicts.partition_point(|c| c.end < line)).filter(|c| c.start <= line) else {
            return;
        };
        let band = if line < conflict.base.unwrap_or(conflict.middle) {
            tint(p.status_success, if line == conflict.start { 0.22 } else { 0.10 })
        } else if line <= conflict.middle {
            tint(p.text_muted, 0.10)
        } else {
            tint(p.status_info, if line == conflict.end { 0.22 } else { 0.10 })
        };
        frame.fill(&Path::rectangle(Point::new(GUTTER_WIDTH, y), Size::new(width - GUTTER_WIDTH, self.metrics(line).line_height)), band);
    }

    /// Where the buttons on a conflict's first line are: after its text, or
    /// as far right as they fit.
    fn conflict_buttons(&self, line: usize, canvas_width: f32) -> [(Resolution, &'static str, Rectangle); 3] {
        let LineMetrics { char_width, line_height, .. } = self.metrics(line);
        let end = self.cell_point(line, self.document.line_len_chars(line), canvas_width);
        let width = |label: &str| (label.len() + 2) as f32 * char_width;
        let labels = [
            (Resolution::Ours, "Accept ours"),
            (Resolution::Theirs, "Accept theirs"),
            (Resolution::Both, "Accept both"),
        ];
        let total: f32 = labels.iter().map(|(_, label)| width(label) + char_width).sum();
        let mut x = (end.x + 2.0 * char_width).min(canvas_width - total).max(GUTTER_WIDTH);
        labels.map(|(resolution, label)| {
            let bounds = Rectangle { x, y: end.y + 1.0, width: width(label), height: line_height - 2.0 };
            x += bounds.width + char_width;
            (resolution, label, bounds)
        })
    }

    fn draw_conflict_buttons(&self, frame: &mut Frame, line: usize, canvas_width: f32) {
        let p = self.palette;
        let LineMetrics { font_size, char_width, line_height } = self.metrics(line);
        for (resolution, label, bounds) in self.conflict_buttons(line, canvas_width) {
            let accent = match resolution {
                Resolution::Ours => p.status_success,
                Resolution::Theirs => p.status_info,
                Resolution::Both => p.text_muted,
            };
            let shape = Path::rounded_rectangle(bounds.position(), bounds.size(), 3.0.into());
            // Opaque: it can cover the end of a long branch name.
            frame.fill(&shape, color(p.surface_raised));
            frame.stroke(&shape, Stroke { style: Style::Solid(color(accent)), width: 1.0, ..Stroke::default() });
            frame.fill_text(Text {
                content: label.to_string(),
                position: Point::new(bounds.x + char_width, bounds.y - 1.0),
                color: color(p.text_strong),
                size: Pixels(font_size),
                line_height: LineHeight::Absolute(Pixels(line_height)),
                font: fonts::mono(iced::font::Weight::Normal),
                align_y: Vertical::Top,
                ..Text::default()
            });
        }
    }

    fn is_test_line(&self, line: usize) -> bool {
        self.markers.tests.binary_search_by_key(&line, |t| t.line).is_ok()
    }

    /// What a click at `position` (on `line`) does if a button is there.
    fn marker_button_at(&self, position: Point, line: usize, canvas_width: f32) -> Option<Message> {
        let pane = self.pane;
        if position.x < LIGHTBULB_X + 8.0 && self.lightbulb_line != Some(line) && self.is_test_line(line) {
            return Some(Message::RunTest { line, pane });
        }
        self.markers.conflicts.iter().find(|c| c.start == line)?;
        let buttons = self.conflict_buttons(line, canvas_width);
        let (resolution, ..) = buttons.into_iter().find(|(_, _, bounds)| bounds.contains(position))?;
        Some(Message::ResolveConflict { line, resolution, pane })
    }

    /// mini.diff's overlay, text half: what the line replaced in `HEAD`,
    /// dimmed after the line's end — `− old text` for a modified line,
    /// `− N deleted: first line` above a deletion. The canvas lays out one
    /// row per buffer line, so the removed text rides alongside rather than
    /// as real virtual lines; mini.diff's `╱` filler marks the gap.
    fn draw_diff_overlay_ghost(&self, frame: &mut Frame, line: usize, end_x: f32, y: f32, width: f32) {
        let p = self.palette;
        let label = match self.gutter_marks.get(line).and_then(Option::as_ref) {
            Some(GutterMark::Modified { head_text }) => format!("\u{2571}  \u{2212} {}", head_text.trim_end()),
            Some(GutterMark::RemovedAbove { head_lines }) => {
                let first = head_lines.first().map(|l| l.trim()).unwrap_or("");
                format!("\u{2571}  \u{2212}{} deleted: {first}", head_lines.len())
            }
            _ => return,
        };
        let metrics = self.metrics(line);
        let x = end_x + metrics.char_width * 2.0;
        if x > width {
            return;
        }
        frame.fill_text(Text {
            content: label,
            position: Point::new(x, y),
            color: tint(p.status_danger, 0.75),
            size: Pixels(metrics.font_size),
            line_height: LineHeight::Absolute(Pixels(metrics.line_height)),
            font: fonts::mono_italic(),
            align_y: Vertical::Top,
            ..Text::default()
        });
    }

    /// The `HighlightKind` of the syntax span covering absolute byte `byte`
    /// — `highlight_kind_at`'s byte-offset twin, for the per-row overlay
    /// pass, which already works in bytes.
    fn highlight_kind_at_byte(&self, byte: usize) -> Option<HighlightKind> {
        let idx = self.highlights.partition_point(|s| s.end <= byte);
        self.highlights.get(idx).filter(|s| s.start <= byte).map(|s| s.kind)
    }

    /// Paints `EditorLook`'s badge-style highlights over one already-drawn
    /// visual row (`row_text`, starting at absolute byte
    /// `row_start_byte_abs`): todo-comments' keyword badges and
    /// nvim-highlight-colors' swatches. Both are an opaque fill with the
    /// matched text redrawn on top in a contrasting color, so they fully
    /// cover the syntax-colored glyphs underneath rather than blending
    /// with them — which is also why this runs after the row's text, not
    /// before it.
    #[allow(clippy::too_many_arguments)]
    fn draw_row_overlays(
        &self,
        frame: &mut Frame,
        row_text: &str,
        row_start_byte_abs: usize,
        x0: f32,
        y: f32,
        max_x: f32,
        metrics: LineMetrics,
    ) {
        if !self.look.todo_highlights && !self.look.color_previews {
            return;
        }
        let p = self.palette;
        let mut badges: Vec<(usize, usize, Rgba, Rgba)> = Vec::new();
        if self.look.todo_highlights {
            // Only inside comments: a `TODO:` in a string or identifier is
            // data, not a note. With no grammar at all there's nothing to
            // tell the two apart, so plain-text files get no badges.
            for (start, end, slot) in scan_todo_keywords(row_text) {
                if self.highlight_kind_at_byte(row_start_byte_abs + start) == Some(HighlightKind::Comment) {
                    let fill = p.todo_colors[slot];
                    badges.push((start, end, fill, Rgba { a: 1.0, ..p.editor_bg }));
                }
            }
        }
        if self.look.color_previews {
            for (start, end, swatch) in scan_color_literals(row_text) {
                badges.push((start, end, swatch, contrast_text(swatch)));
            }
        }
        if badges.is_empty() {
            return;
        }

        let LineMetrics { font_size, char_width, line_height } = metrics;
        let bold = fonts::mono(iced::font::Weight::Bold);
        for (start, end, fill, fg) in badges {
            let col = row_text[..start].chars().count();
            let bx = x0 + col as f32 * char_width;
            if bx > max_x {
                continue;
            }
            let piece = &row_text[start..end];
            let width = piece.chars().count() as f32 * char_width;
            frame.fill(
                &Path::rounded_rectangle(Point::new(bx - 1.0, y + 1.0), Size::new(width + 2.0, line_height - 2.0), 2.5.into()),
                color(fill),
            );
            frame.fill_text(Text {
                content: piece.to_string(),
                position: Point::new(bx, y),
                color: color(fg),
                size: Pixels(font_size),
                line_height: LineHeight::Absolute(Pixels(line_height)),
                font: bold,
                align_y: Vertical::Top,
                ..Text::default()
            });
        }
    }

    /// The `HighlightKind` of the syntax span covering `char_idx`, if any —
    /// used by Ctrl+Click to tell "this looks like a function/type/macro
    /// name" apart from everything else (see `update`'s `ButtonPressed`
    /// arm). `self.highlights` is sorted and non-overlapping in byte
    /// offsets, so this is a binary search — the same `partition_point`
    /// pattern `draw_content`'s own per-line span lookup uses.
    /// Underlines the mutable bindings (semantic tokens with the `mutable`
    /// modifier) in one visual row — `row_text` starts at buffer byte
    /// `row_start`, drawn from `x0`.
    fn draw_mutable_underlines(&self, frame: &mut Frame, row_text: &str, row_start: usize, x0: f32, y: f32, metrics: LineMetrics) {
        let ranges = &self.semantic.mutable;
        if ranges.is_empty() {
            return;
        }
        let row_end = row_start + row_text.len();
        let char_width = metrics.char_width;
        let underline_y = y + metrics.line_height - 3.0;
        let first = ranges.partition_point(|&(_, end)| end <= row_start);
        for &(start, end) in ranges[first..].iter().take_while(|&&(start, _)| start < row_end) {
            let (start, end) = (start.max(row_start) - row_start, end.min(row_end) - row_start);
            if start >= end || !row_text.is_char_boundary(start) || !row_text.is_char_boundary(end) {
                continue;
            }
            let x = x0 + row_text[..start].chars().count() as f32 * char_width;
            let width = row_text[start..end].chars().count() as f32 * char_width;
            frame.fill(&Path::rectangle(Point::new(x, underline_y), Size::new(width, 1.0)), tint(self.palette.syntax_text, 0.55));
        }
    }

    fn highlight_kind_at(&self, char_idx: usize) -> Option<HighlightKind> {
        let byte = self.document.text().char_to_byte(char_idx);
        let idx = self.highlights.partition_point(|s| s.end <= byte);
        self.highlights.get(idx).filter(|s| s.start <= byte).map(|s| s.kind)
    }

    /// The Markdown Notes formatting key for this press, if it is one.
    fn markdown_format(&self, key: &keyboard::Key, modifiers: keyboard::Modifiers) -> Option<crate::state::MdFormat> {
        use crate::state::MdFormat;
        if !self.markdown_keys || !modifiers.command() || modifiers.alt() {
            return None;
        }
        let keyboard::Key::Character(c) = key.as_ref() else { return None };
        match (c.to_ascii_lowercase().as_str(), modifiers.shift()) {
            ("b", false) => Some(MdFormat::Bold),
            ("i", false) => Some(MdFormat::Italic),
            ("k", true) => Some(MdFormat::Link),
            ("x", true) => Some(MdFormat::Strikethrough),
            _ => None,
        }
    }

    /// What one of the editor's own shortcuts sends from this pane. The
    /// language-server ones only work in the primary pane, see `Pane`.
    fn shortcut_message(&self, action: ShortcutAction) -> Option<Message> {
        use ShortcutAction as A;
        let pane = self.pane;
        let (line, col) = (self.cursor.line, self.cursor.col);
        let primary = pane == Pane::Primary;
        Some(match action {
            A::ToggleComment => Message::EditorToggleComment { pane },
            A::ToggleBookmark => Message::EditorToggleBookmark { pane },
            A::NextOccurrence => Message::EditorSelectNextOccurrence { pane },
            A::JumpNextOccurrence => Message::EditorJumpOccurrence { forward: true, pane },
            A::JumpPrevOccurrence => Message::EditorJumpOccurrence { forward: false, pane },
            A::Fold => Message::FoldAtCursor { pane },
            A::Unfold => Message::UnfoldAtCursor { pane },
            A::Format => Message::FormatDocument,
            A::CodeActions if primary => Message::ShowCodeActions { line, col },
            A::GoToDefinition if primary => Message::GoToDefinition { line, col },
            A::PeekDefinition if primary => Message::PeekDefinition { line, col },
            A::FindReferences if primary => Message::FindReferences { line, col },
            _ => return None,
        })
    }

    fn handle_key(
        &self,
        key: &keyboard::Key,
        modifiers: keyboard::Modifiers,
        text: Option<&str>,
    ) -> Option<canvas::Action<Message>> {
        use keyboard::key::{Key, Named};

        let publish = |message: Message| Some(canvas::Action::publish(message).and_capture());

        // Command/control/alt-modified keys are shortcuts, not text or
        // navigation. This has to be decided *before* the named-key branch
        // below, which returns unconditionally: with the check left until
        // after it, Ctrl+Enter inserted a newline, Ctrl+Tab typed four
        // spaces, Ctrl+Backspace ate a character, and any app-wide shortcut
        // on a named key was silently swallowed by this canvas.
        //
        // Shift is deliberately absent: it is what turns the arrow/Home/End
        // keys into selection-extending moves.
        let plain = !(modifiers.command() || modifiers.control() || modifiers.alt());

        let pane = self.pane;

        // Markdown Notes' formatting keys go before the default shortcuts,
        // but not before one the user picked.
        let chord = Chord::from_key(key, modifiers);
        let formats = self.markdown_format(key, modifiers);
        if let Some(format) = formats.filter(|_| !chord.as_ref().is_some_and(|c| self.keymap.is_custom_chord(c))) {
            return publish(Message::MdFormat(format));
        }
        if let Some(chord) = &chord {
            if let Some(action) = self.keymap.action(chord, Scope::Editor) {
                return self.shortcut_message(action).and_then(publish);
            }
            // Left for the app's own shortcut handler (`global_keys`).
            if self.keymap.action(chord, Scope::Anywhere).is_some() {
                return None;
            }
        }

        if plain && let Key::Named(named) = key {
            let extend = modifiers.shift();
            return match named {
                Named::Enter => publish(Message::EditorInsertText { text: "\n".into(), pane }),
                Named::Space => publish(Message::EditorInsertText { text: " ".into(), pane }),
                Named::Backspace => publish(Message::EditorBackspace { pane }),
                Named::Delete => publish(Message::EditorDelete { pane }),
                Named::Tab => {
                    if extend {
                        publish(Message::EditorDedent { pane })
                    } else {
                        publish(Message::EditorIndent { pane })
                    }
                }
                Named::ArrowLeft => publish(Message::EditorMove {
                    dir: Direction::Left,
                    extend,
                    pane,
                }),
                Named::ArrowRight => publish(Message::EditorMove {
                    dir: Direction::Right,
                    extend,
                    pane,
                }),
                Named::ArrowUp => publish(Message::EditorMove {
                    dir: Direction::Up,
                    extend,
                    pane,
                }),
                Named::ArrowDown => publish(Message::EditorMove {
                    dir: Direction::Down,
                    extend,
                    pane,
                }),
                Named::Home => publish(Message::EditorMove {
                    dir: Direction::LineStart,
                    extend,
                    pane,
                }),
                Named::End => publish(Message::EditorMove {
                    dir: Direction::LineEnd,
                    extend,
                    pane,
                }),
                // Only captured while a ghost-text suggestion is actually
                // showing — an unguarded arm here would swallow Escape even
                // with nothing to dismiss, keeping it from ever reaching the
                // app-wide Escape handling (`iced::keyboard::listen()` only
                // sees events no focused widget captured). Ghost text is
                // primary-pane-only (see `Pane`), so this is never true for
                // the split pane in practice.
                Named::Escape if self.ghost_text.is_some() => publish(Message::DismissGhostCompletion),
                _ => None,
            };
        }

        if modifiers.command()
            && let Key::Character(c) = key.as_ref()
        {
            return if c.eq_ignore_ascii_case("a") {
                publish(Message::EditorSelectAll { pane })
            } else if c.eq_ignore_ascii_case("c") {
                publish(Message::EditorCopy { pane })
            } else if c.eq_ignore_ascii_case("x") {
                publish(Message::EditorCut { pane })
            } else if c.eq_ignore_ascii_case("v") {
                publish(Message::EditorPaste { pane })
            } else if c.eq_ignore_ascii_case("z") {
                if modifiers.shift() {
                    publish(Message::EditorRedo { pane })
                } else {
                    publish(Message::EditorUndo { pane })
                }
            } else if c.eq_ignore_ascii_case("y") {
                publish(Message::EditorRedo { pane })
            } else {
                None
            };
        }

        // `Ctrl`/`Cmd`+`Left`/`Right` jumps by word (roadmap item 19);
        // holding `Shift` too extends the selection the same word at a
        // time, same "Shift turns a move into a select" convention the
        // plain arrow keys above already follow. Checked separately from
        // the `Key::Character` shortcuts above since arrow keys are
        // `Key::Named` — `modifiers.alt()` is excluded so this doesn't
        // collide with a future Alt-modified binding on the same keys.
        if modifiers.command()
            && !modifiers.alt()
            && let Key::Named(named) = key
        {
            let extend = modifiers.shift();
            return match named {
                Named::ArrowLeft => publish(Message::EditorMove { dir: Direction::WordLeft, extend, pane }),
                Named::ArrowRight => publish(Message::EditorMove { dir: Direction::WordRight, extend, pane }),
                _ => None,
            };
        }

        // Same reasoning as `plain` above, now for the `text` payload: Ctrl+S
        // shouldn't type an "s".
        if !plain {
            return None;
        }

        let text = text?;
        if text.is_empty() || text.chars().any(|c| c.is_control()) {
            return None;
        }
        // A lone char is a genuine physical keystroke — route it through
        // `EditorTypeChar` so auto-pairing (`EditorState::type_char`) gets a
        // chance at it. Anything longer (rare — some IME composition
        // sequences) is left as a literal `EditorInsertText`, same as
        // before; auto-pairing only ever makes sense for one character
        // typed at a time.
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => publish(Message::EditorTypeChar { ch, pane }),
            _ => publish(Message::EditorInsertText { text: text.to_string(), pane }),
        }
    }

    /// Everything `draw` shows *except* the caret and ghost-text overlay —
    /// text, syntax highlights, selection, find matches, the gutter, and
    /// diagnostics. Split out so `draw` can run this behind `CanvasState`'s
    /// `text_cache`: this is the expensive part (one `fill_text` per syntax
    /// span, per visible row), and unlike the caret it never needs to redraw
    /// just because 530ms passed.
    fn draw_content(&self, frame: &mut Frame, bounds: Rectangle) {
        let p = self.palette;
        // Normal-sized rows; each line's own metrics shadow these below.
        let LineMetrics { char_width, line_height, .. } = LineMetrics::new(self.font_size, LineShape::default());

        let mono = fonts::mono(iced::font::Weight::Normal);
        let mono_italic = fonts::mono_italic();

        // Only the lines that could plausibly be visible need geometry —
        // `bounds` covers the whole (fixed-height) document, so without
        // this a large file would re-shape/tessellate every line on every
        // scroll tick.
        const OVERSCAN_LINES: usize = 8;
        let total_lines = self.document.line_count();
        let line_x0 = GUTTER_WIDTH + TEXT_INSET;
        let wrap_cols = self.row_cols(bounds.width);

        // Visible range in *normal-height rows* — for an unwrapped document a row
        // is a buffer line, so `total_rows == total_lines` and
        // `first_line..last_line` below is identical to the pre-wrap
        // arithmetic; wrapping just means the two can diverge.
        let total_rows = if self.has_row_map() {
            self.wrap_offsets.last().copied().unwrap_or(0).div_ceil(ROW_UNITS) as usize
        } else {
            total_lines
        };
        let first_onscreen_row =
            ((self.scroll_offset - TOP_PAD).max(0.0) / line_height).floor() as usize;
        let onscreen_rows = (self.viewport_height.max(0.0) / line_height).ceil() as usize + 1;
        let first_row = first_onscreen_row.saturating_sub(OVERSCAN_LINES);
        let last_row = (first_onscreen_row + onscreen_rows + OVERSCAN_LINES).min(total_rows);

        let (first_line, last_line) = if self.has_row_map() {
            let (first_unit, last_unit) = (first_row * ROW_UNITS as usize, last_row * ROW_UNITS as usize);
            let first_line = self
                .wrap_offsets
                .partition_point(|&o| (o as usize) <= first_unit)
                .saturating_sub(1)
                .min(total_lines.saturating_sub(1));
            let last_line = self
                .wrap_offsets
                .partition_point(|&o| (o as usize) < last_unit)
                .min(total_lines);
            (first_line, last_line.max(first_line))
        } else {
            (first_row, last_row)
        };

        // Spans are sorted and document-ordered; walk them alongside lines
        // rather than rescanning from the start each time. Jump straight to
        // `first_line` via binary search rather than a linear fast-forward,
        // since that line can be far into the document.
        let mut span_cursor = if first_line == 0 {
            0
        } else {
            let first_line_byte = self.document.text().line_to_byte(first_line);
            self.highlights
                .partition_point(|s| s.end <= first_line_byte)
        };

        // Horizontal culling. Without word wrap, the canvas is sized to the
        // document's widest line (`shell.rs`'s `content_width`, from
        // `EditorState::max_line_chars`) so it can scroll sideways — but
        // that width is itself capped at `MAX_RENDERED_LINE_CHARS`, so
        // `bounds.width` here is bounded too. With word wrap there's no
        // horizontal scroll at all (the canvas is exactly the pane's
        // width), so every wrapped row is fully on-screen by construction —
        // only the pathological-line cap still matters there. Without a cap
        // somewhere, a project can hold lines with hundreds of thousands of
        // chars (a minified bundle, a generated blob), and materializing
        // one whole such line as a `String` and handing it to the text
        // shaper on *every* frame — with the per-span column arithmetic
        // below quadratic in the line's length on top of that — was enough
        // to wedge the app just by landing on one via Find navigation.
        let max_cols = if self.word_wrap {
            crate::state::MAX_RENDERED_LINE_CHARS
        } else {
            // +1 so a glyph straddling the right edge is still drawn, not
            // clipped to nothing.
            (((bounds.width - line_x0).max(0.0) / char_width).ceil() as usize) + 1
        };
        // Clamps a column-derived x to the visible strip, so a rect or
        // underline spanning a pathological line stays a screen wide rather
        // than a million pixels wide.
        let clamp_x = |x: f32| x.min(bounds.width);

        // Only the find matches and diagnostics that touch the drawn line
        // range matter. Both used to be re-scanned in full for every visible
        // line — O(visible_lines × total), which the 200-match/200-diagnostic
        // caps kept survivable but never cheap. Narrow each once instead.
        let drawn_start_idx = self.document.char_index(first_line, 0);
        let drawn_end_idx = self
            .document
            .char_index(last_line.saturating_sub(1), usize::MAX)
            + 1;
        // `find_matches` is document-ordered (built by scanning line by line),
        // so the relevant window is a contiguous slice. `find_base` keeps the
        // original index, which is what `find_current` is measured against.
        let find_base = self
            .find_matches
            .partition_point(|(_, end)| *end <= drawn_start_idx);
        // `.max(find_base)` only matters if the two partitions ever disagree
        // (they shouldn't — both clamp to the same line); slicing backwards
        // would panic, and this is the render path.
        let find_end = self
            .find_matches
            .partition_point(|(start, _)| *start < drawn_end_idx)
            .max(find_base);
        let find_visible = &self.find_matches[find_base..find_end];
        // `occurrences` is document-ordered too (built by a single
        // left-to-right scan) — same windowing as `find_matches` above.
        let occ_base = self
            .occurrences
            .partition_point(|(_, end)| *end <= drawn_start_idx);
        let occ_end = self
            .occurrences
            .partition_point(|(start, _)| *start < drawn_end_idx)
            .max(occ_base);
        let occ_visible = &self.occurrences[occ_base..occ_end];
        // Diagnostics arrive in whatever order the server sent them, so
        // filter rather than slice.
        let diags_visible: Vec<&EditorDiagnostic> = self
            .diagnostics
            .iter()
            .filter(|d| d.start.line < last_line && d.end.line >= first_line)
            .collect();
        // Inlay hints (roadmap item 13) arrive in whatever order the server
        // sent them too — same "filter rather than slice" reasoning as
        // diagnostics just above.
        let inlay_hints_visible: Vec<&EditorInlayHint> = self
            .inlay_hints
            .iter()
            .filter(|h| h.line >= first_line && h.line < last_line)
            .collect();

        for line in first_line..last_line {
            if self.line_is_hidden(line) {
                continue;
            }
            let shape = self.md.shape(line);
            let metrics = self.metrics(line);
            let LineMetrics { font_size, char_width, line_height } = metrics;
            let (line_cols, hang) = wrap_budget(shape, wrap_cols);
            let is_cursor_line = line == self.cursor.line;
            let line_start_idx = self.document.char_index(line, 0);
            let line_len = self.document.line_len_chars(line);
            let line_end_idx = line_start_idx + line_len;
            // Treat the line terminator as one extra selectable column so a
            // selection spanning multiple lines visibly covers each line's end.
            let selectable_end = line_end_idx + 1;
            let line_start_byte = self.document.text().line_to_byte(line);

            while span_cursor < self.highlights.len()
                && self.highlights[span_cursor].end <= line_start_byte
            {
                span_cursor += 1;
            }

            // Only the columns that fit on screen (or, wrapped, up to the
            // pathological-line cap) — see `max_cols`.
            let text = self.document.line_text_capped(line, max_cols);
            // A single row spanning the whole (capped) line when unwrapped —
            // the degenerate case that keeps this one loop correct for both
            // modes instead of duplicating everything below per mode. See
            // `wrap_row_starts`'s own doc comment for the wrapped case.
            let row_starts: Vec<usize> =
                if self.word_wrap { wrap_row_starts(&text, line_cols, hang) } else { vec![0] };
            let base_units = line_units_top(&self.wrap_offsets, line);
            let text_len_bytes = text.len();
            // This line's inlay hints: the ones at its end draw in place,
            // the rest move past the code (see `place_inlay_hints`).
            let line_hints: Vec<&EditorInlayHint> = inlay_hints_visible.iter().copied().filter(|h| h.line == line).collect();
            let (hints_in_place, hints_after) = place_inlay_hints(&text, &line_hints);

            for (row_in_line, &row_start_byte) in row_starts.iter().enumerate() {
                let row_is_last = row_in_line + 1 == row_starts.len();
                let row_end_byte = row_starts.get(row_in_line + 1).copied().unwrap_or(text_len_bytes);
                let row_start_char = byte_to_char(&text, row_start_byte);
                let row_end_char = if row_is_last { line_len.min(byte_to_char(&text, text_len_bytes)) } else { byte_to_char(&text, row_end_byte) };
                let y = units_top(base_units + row_in_line as u32 * shape.units, self.font_size);
                let text_x0 = if row_in_line > 0 { line_x0 + hang as f32 * char_width } else { line_x0 };

                if is_cursor_line {
                    frame.fill(
                        &Path::rectangle(
                            Point::new(GUTTER_WIDTH, y),
                            Size::new(bounds.width - GUTTER_WIDTH, line_height),
                        ),
                        color(p.editor_cursor_line),
                    );
                }

                if self.diff_overlay {
                    self.draw_diff_overlay_band(frame, line, y, bounds.width);
                }
                self.draw_conflict_band(frame, line, y, bounds.width);

                let row_start_idx = line_start_idx + row_start_char;
                let row_end_idx = line_start_idx + row_end_char;
                let row_selectable_end = if row_is_last { selectable_end } else { row_end_idx };

                if let Some((start, end)) = self.selection
                    && start < row_selectable_end
                    && end > row_start_idx
                {
                    let sel_start_col = start.saturating_sub(row_start_idx);
                    let sel_end_col = (end.saturating_sub(row_start_idx))
                        .min(row_end_char - row_start_char + if row_is_last { 1 } else { 0 });
                    let x0 = text_x0 + sel_start_col as f32 * char_width;
                    let x1 = clamp_x(text_x0 + sel_end_col as f32 * char_width);
                    // 0.35, not the old 0.22 — text paints on top of this
                    // fill later in the same frame (see the glyph-drawing
                    // pass below), so raising the alpha only makes the
                    // selection itself easier to spot against syntax-colored
                    // text; it can't hurt legibility. Matches the alpha
                    // `command_palette.rs`'s own text-input selection uses,
                    // rather than picking a new one-off value.
                    let rect = Path::rectangle(
                        Point::new(x0, y),
                        Size::new((x1 - x0).max(char_width * 0.4), line_height),
                    );
                    frame.fill(&rect, color(p.editor_selection));
                }

                for (i, (start, end)) in find_visible.iter().enumerate() {
                    if *start >= row_end_idx || *end <= row_start_idx {
                        continue;
                    }
                    let match_start_col = start.saturating_sub(row_start_idx);
                    if text_x0 + match_start_col as f32 * char_width > bounds.width {
                        continue;
                    }
                    let is_current = find_base + i == self.find_current;
                    let match_end_col = (end.saturating_sub(row_start_idx)).min(row_end_char - row_start_char);
                    let x0 = text_x0 + match_start_col as f32 * char_width;
                    let x1 = clamp_x(text_x0 + match_end_col as f32 * char_width);
                    let rect = Path::rectangle(
                        Point::new(x0, y + 1.0),
                        Size::new((x1 - x0).max(char_width * 0.4), line_height - 2.0),
                    );
                    if is_current {
                        frame.fill(&rect, tint(p.status_warning, 0.35));
                        frame.stroke(
                            &rect,
                            Stroke {
                                style: Style::Solid(color(p.status_warning)),
                                width: 1.0,
                                ..Stroke::default()
                            },
                        );
                    } else {
                        frame.fill(&rect, tint(p.status_warning, 0.16));
                    }
                }

                // Bracket-pair match: an outline (not a fill, unlike
                // selection/find above) around each half, so it reads as its
                // own distinct kind of highlight rather than a third flavor
                // of the same filled-rectangle look.
                if let Some((a, b)) = self.bracket_match {
                    for pos in [a, b] {
                        let pos_end = pos + 1;
                        if pos >= row_end_idx || pos_end <= row_start_idx {
                            continue;
                        }
                        let col = pos.saturating_sub(row_start_idx);
                        let x0 = text_x0 + col as f32 * char_width;
                        if x0 > bounds.width {
                            continue;
                        }
                        let x1 = clamp_x(x0 + char_width);
                        let rect = Path::rectangle(
                            Point::new(x0, y + 1.0),
                            Size::new((x1 - x0).max(char_width * 0.4), line_height - 2.0),
                        );
                        frame.stroke(
                            &rect,
                            Stroke {
                                style: Style::Solid(color(p.accent_solid)),
                                width: 1.2,
                                ..Stroke::default()
                            },
                        );
                    }
                }

                // Occurrences of the identifier under the cursor: a subtle
                // outlined box around each match (including the one the
                // caret itself sits on), distinct from selection's solid
                // fill and find's warm fill so it doesn't read as either of
                // those.
                for (start, end) in occ_visible {
                    if *start >= row_end_idx || *end <= row_start_idx {
                        continue;
                    }
                    let match_start_col = start.saturating_sub(row_start_idx);
                    if text_x0 + match_start_col as f32 * char_width > bounds.width {
                        continue;
                    }
                    let match_end_col = (end.saturating_sub(row_start_idx)).min(row_end_char - row_start_char);
                    let x0 = text_x0 + match_start_col as f32 * char_width;
                    let x1 = clamp_x(text_x0 + match_end_col as f32 * char_width);
                    let rect = Path::rectangle(
                        Point::new(x0, y + 1.0),
                        Size::new((x1 - x0).max(char_width * 0.4), line_height - 2.0),
                    );
                    frame.fill(&rect, tint(p.text_muted, 0.16));
                    frame.stroke(
                        &rect,
                        Stroke {
                            style: Style::Solid(tint(p.text_muted, 0.55)),
                            width: 1.0,
                            ..Stroke::default()
                        },
                    );
                }

                // The gutter's per-line git-diff marker and line number only
                // belong on a line's first visual row — both are per-buffer-
                // line concepts (`update()`'s gutter click handling reverts
                // a whole line, not a wrapped fragment of one), so
                // continuation rows leave the gutter blank rather than
                // repeating either.
                if row_in_line == 0 {
                    // The gutter's per-line git-diff marker: a tinted background
                    // across the whole gutter cell plus a solid accent bar at its
                    // left edge for a line that's added/modified (a lone 3px sliver
                    // at the frame's own edge, tried first, was too easy to miss —
                    // this reads unmistakably as "this line has a pending action"
                    // the way the cursor-line highlight already reads as "this is
                    // the active line"), or a solid bar at the line's top edge for
                    // `RemovedAbove` (deleted `HEAD` lines don't occupy a line of
                    // their own in the new buffer, so they can't get a full-height
                    // mark). Clicking anywhere in the gutter on a marked line
                    // (`update()`, above) reverts it to `HEAD`.
                    let armed = self.pending_revert_line == Some(line);
                    if let Some(mark) = self.gutter_marks.get(line).and_then(Option::as_ref) {
                        let accent = match mark {
                            GutterMark::Added => p.status_success,
                            GutterMark::Modified { .. } => p.status_warning,
                            GutterMark::RemovedAbove { .. } => p.status_danger,
                        };
                        // Armed (one click already landed here, waiting on the
                        // confirming second one) reads as an unmistakably different,
                        // stronger-danger cell than the passive added/modified/
                        // removed tint above — see `update()`'s gutter click
                        // handling for the two-click shape this is confirming.
                        frame.fill(
                            &Path::rectangle(Point::new(0.0, y), Size::new(GUTTER_WIDTH, line_height)),
                            tint(if armed { p.status_danger } else { accent }, if armed { 0.30 } else { 0.16 }),
                        );
                        match mark {
                            GutterMark::Added | GutterMark::Modified { .. } => {
                                frame.fill(
                                    &Path::rectangle(Point::new(0.0, y), Size::new(4.0, line_height)),
                                    color(accent),
                                );
                            }
                            GutterMark::RemovedAbove { .. } => {
                                frame.fill(
                                    &Path::rectangle(Point::new(0.0, y), Size::new(GUTTER_WIDTH, 3.0)),
                                    color(accent),
                                );
                            }
                        }
                    }

                    // Armed lines swap their line number for a "Revert" prompt —
                    // the same marker cell doubles as the confirm button a second
                    // click on it fires (`update()`), so labeling it is what makes
                    // that second click legible rather than a guess. This still
                    // shows with `show_line_numbers` off: it's a pending action, not
                    // a line number.
                    if armed || self.show_line_numbers {
                        frame.fill_text(Text {
                            content: if armed {
                                "Revert".to_string()
                            } else {
                                gutter_number(line, self.cursor.line, self.look.relative_line_numbers).to_string()
                            },
                            position: Point::new(GUTTER_WIDTH - if armed { 4.0 } else { 14.0 }, y),
                            color: if armed {
                                color(p.status_danger)
                            } else if is_cursor_line {
                                color(p.editor_line_number_active)
                            } else {
                                color(p.editor_line_number)
                            },
                            size: Pixels(if armed { 10.0 } else { 11.0 }),
                            line_height: LineHeight::Absolute(Pixels(line_height)),
                            font: if armed { fonts::sans(iced::font::Weight::Medium) } else { mono },
                            align_x: Alignment::Right,
                            align_y: Vertical::Top,
                            ..Text::default()
                        });
                    }

                    // `Ctrl+Shift+M` bookmark marker: a small dot in the
                    // gutter's left margin, clear of both the git-diff bar
                    // (`x` in `0.0..4.0` above) and the line number (right-
                    // aligned against `GUTTER_WIDTH`) — shown regardless of
                    // `show_line_numbers`, same as the git-diff marker,
                    // since it's a navigation aid, not a line number.
                    if self.bookmarks.contains(&line) {
                        frame.fill(&Path::circle(Point::new(10.0, y + line_height / 2.0), 2.5), color(p.status_info));
                    }
                    if self.lightbulb_line == Some(line) {
                        draw_lightbulb(frame, Point::new(LIGHTBULB_X, y + line_height / 2.0), p);
                    } else if self.is_test_line(line) {
                        draw_run_button(frame, Point::new(LIGHTBULB_X, y + line_height / 2.0), p);
                    }
                    if self.fold_ranges.binary_search_by_key(&line, |&(start, _)| start).is_ok() {
                        let folded = self.folded.contains_key(&line);
                        draw_fold_chevron(frame, Point::new(FOLD_CHEVRON_X, y + line_height / 2.0), folded, p);
                    }
                }

                let row_text = &text[row_start_byte..row_end_byte];
                if !row_text.is_empty() {
                    let row_start_byte_abs = line_start_byte + row_start_byte;
                    let row_end_byte_abs = line_start_byte + row_end_byte;

                    if !self.md.spans.is_empty() {
                        self.draw_markdown_row(frame, row_text, row_start_byte_abs, text_x0, y, metrics);
                    } else if self.highlights.is_empty() {
                        self.fill_span_text(
                            frame,
                            row_text,
                            row_start_byte_abs,
                            text_x0,
                            y,
                            metrics,
                            Ink { color: color(p.syntax_text), font: mono, embolden: false, brackets: true },
                        );
                    } else {
                        // Spans are document-ordered and non-overlapping, so a
                        // running (byte, char) cursor converts each span's byte
                        // offset to a column in one forward pass over the row.
                        // Counting `text[..seg_start].chars()` afresh per span
                        // instead made this quadratic in the row's length. `idx`
                        // is a fresh local walk from `span_cursor` every row (not
                        // written back to it) — `span_cursor` only advances at
                        // line granularity above, so a span straddling a wrap
                        // boundary is walked again, once per row it touches,
                        // clipped to that row's own byte range each time.
                        let mut walked_bytes = row_start_byte;
                        let mut walked_chars = row_start_char;
                        let mut idx = span_cursor;
                        while idx < self.highlights.len() && self.highlights[idx].start < row_end_byte_abs
                        {
                            let span = self.highlights[idx];
                            let seg_start = span.start.max(row_start_byte_abs) - line_start_byte;
                            let seg_end = span.end.min(row_end_byte_abs) - line_start_byte;
                            // Same defensive guard as `fill_span_text`'s: a
                            // span boundary off a char boundary is skipped
                            // for this frame rather than panicking.
                            if seg_start < seg_end && text.is_char_boundary(seg_start) && text.is_char_boundary(seg_end) {
                                if seg_start < walked_bytes {
                                    // Defensive: an out-of-order span would make
                                    // the forward walk wrong, so restart it.
                                    walked_bytes = row_start_byte;
                                    walked_chars = row_start_char;
                                }
                                walked_chars += text[walked_bytes..seg_start].chars().count();
                                walked_bytes = seg_start;
                                let content = &text[seg_start..seg_end];
                                self.fill_span_text(
                                    frame,
                                    content,
                                    line_start_byte + seg_start,
                                    text_x0 + (walked_chars - row_start_char) as f32 * char_width,
                                    y,
                                    metrics,
                                    Ink {
                                        color: highlight_color(span.kind, p),
                                        font: if self.look.italic_syntax
                                            && matches!(span.kind, HighlightKind::Comment | HighlightKind::Keyword)
                                        {
                                            mono_italic
                                        } else {
                                            mono
                                        },
                                        embolden: false,
                                        brackets: true,
                                    },
                                );
                            }
                            idx += 1;
                        }
                    }
                    self.draw_row_overlays(frame, row_text, row_start_byte_abs, text_x0, y, bounds.width, metrics);
                    self.draw_mutable_underlines(frame, row_text, row_start_byte_abs, text_x0, y, metrics);
                }
                if row_is_last && self.folded.contains_key(&line) {
                    let end_x = text_x0 + (row_end_char - row_start_char) as f32 * char_width;
                    draw_fold_marker(frame, Point::new(end_x + char_width * 0.6, y), char_width, line_height, p);
                }
                if self.diff_overlay && row_is_last {
                    let end_x = text_x0 + (row_end_char - row_start_char) as f32 * char_width;
                    self.draw_diff_overlay_ghost(frame, line, end_x, y, bounds.width);
                }

                // Inline type hints (roadmap item 13) — dimmed ghost text.
                // The canvas lays code out on a fixed column grid, so a hint
                // can't push the code after it aside: one drawn mid-line
                // would sit on top of that code. Only hints at the end of
                // the line draw at their own column (on whichever visual
                // row it falls, since word wrap can split the line); the
                // others go past the end of the line's last row, named
                // after their binding (`err: Error`).
                let hint_text = |content: String, x: f32| Text {
                    content,
                    position: Point::new(x, y),
                    color: tint(p.text_muted, 0.7),
                    size: Pixels(font_size - 1.0),
                    line_height: LineHeight::Absolute(Pixels(line_height)),
                    font: mono,
                    align_y: Vertical::Top,
                    ..Text::default()
                };
                // Columns past the row's end that hints use, so the problem
                // lens starts after them instead of on top.
                let mut eol_used = 0;
                for hint in &hints_in_place {
                    if hint.col < row_start_char || hint.col > row_end_char || (hint.col == row_end_char && !row_is_last) {
                        continue;
                    }
                    let x = text_x0 + (hint.col - row_start_char) as f32 * char_width;
                    if row_is_last {
                        eol_used = eol_used.max(hint.col.saturating_sub(row_end_char) + hint.text.chars().count());
                    }
                    if x <= bounds.width {
                        frame.fill_text(hint_text(hint.text.clone(), x));
                    }
                }
                if row_is_last && !hints_after.is_empty() {
                    let col = (row_end_char - row_start_char) + eol_used + 2;
                    let x = text_x0 + col as f32 * char_width;
                    eol_used += 2 + hints_after.chars().count();
                    if x <= bounds.width {
                        frame.fill_text(hint_text(hints_after.clone(), x));
                    }
                }

                let mut lens: Option<(&str, Rgba)> = None;
                for diag in &diags_visible {
                    if diag.start.line > line || diag.end.line < line {
                        continue;
                    }
                    let seg_start_col = if diag.start.line == line { diag.start.col } else { 0 };
                    let seg_end_col = if diag.end.line == line {
                        diag.end.col.max(seg_start_col + 1)
                    } else {
                        line_len.max(seg_start_col + 1)
                    };
                    let clip_start = seg_start_col.max(row_start_char);
                    let clip_end = seg_end_col.min(row_end_char);
                    let sev_color = severity_color(diag.severity, p);
                    if clip_start < clip_end {
                        let x0 = text_x0 + (clip_start - row_start_char) as f32 * char_width;
                        // A diagnostic covering a whole pathological line would
                        // otherwise squiggle its way across a million pixels, one
                        // `PERIOD`-wide segment at a time.
                        let x1 = clamp_x(text_x0 + (clip_end - row_start_char) as f32 * char_width);
                        if x0 <= bounds.width {
                            draw_wavy_underline(frame, x0, x1, y + line_height - 5.0, color(sev_color));
                        }
                    }

                    // The inline `// message` lens only ever shows once per
                    // line, past its very last visual row — showing it after
                    // every wrapped row would repeat the same annotation
                    // several times over for one diagnostic.
                    if row_is_last && self.problem_lens_enabled && lens.is_none() {
                        lens = Some((diag.message.as_str(), sev_color));
                    }
                }
                if let Some((message, sev_color)) = lens {
                    let lens_col = (row_end_char - row_start_char) + eol_used + 3;
                    let lens_x = text_x0 + lens_col as f32 * char_width;
                    // Past the canvas's own (capped) width the annotation is
                    // unreachable even via horizontal scroll, so shaping it
                    // would be pure waste — only bites on the rare line long
                    // enough to hit `MAX_RENDERED_LINE_CHARS`.
                    if lens_x <= bounds.width {
                        frame.fill_text(Text {
                            content: format!("// {message}"),
                            position: Point::new(lens_x, y),
                            color: tint(sev_color, 0.65),
                            size: Pixels(font_size - 1.0),
                            line_height: LineHeight::Absolute(Pixels(line_height)),
                            font: mono,
                            align_y: Vertical::Top,
                            ..Text::default()
                        });
                    }
                }

            }
        }

        for conflict in &self.markers.conflicts {
            if (first_line..last_line).contains(&conflict.start) && !self.line_is_hidden(conflict.start) {
                self.draw_conflict_buttons(frame, conflict.start, bounds.width);
            }
        }
        self.draw_sticky_scroll(frame, bounds);
    }

    /// Sticky-scroll headers (roadmap item 18) — one fixed-position row per
    /// `sticky_scopes` entry, pinned to the top of the viewport regardless
    /// of `scroll_offset` (unlike every line drawn above, which scrolls),
    /// painted last so its opaque background occludes whatever content line
    /// would otherwise show through underneath. A plain flat header, not
    /// the real per-span syntax highlighting the line loop above draws —
    /// distinguishing "this is a pinned scope name" from real code is the
    /// point (VS Code's own sticky scroll shows plain text too), and it
    /// keeps this from needing its own span-slicing pass.
    fn draw_sticky_scroll(&self, frame: &mut Frame, bounds: Rectangle) {
        if self.sticky_scopes.is_empty() {
            return;
        }
        let p = self.palette;
        let font_size = self.font_size;
        let line_height = line_height_px(font_size);
        let mono = fonts::mono(iced::font::Weight::Medium);
        let text_x0 = GUTTER_WIDTH + TEXT_INSET;

        for (i, (header, _line)) in self.sticky_scopes.iter().enumerate() {
            let y = i as f32 * line_height;
            frame.fill(
                &Path::rectangle(Point::new(0.0, y), Size::new(bounds.width, line_height)),
                color(p.surface_raised),
            );
            frame.fill_text(Text {
                content: header.clone(),
                position: Point::new(text_x0, y),
                color: color(p.text_body),
                size: Pixels(font_size),
                line_height: LineHeight::Absolute(Pixels(line_height)),
                font: mono,
                align_y: Vertical::Top,
                ..Text::default()
            });
        }
        let total_height = self.sticky_scopes.len() as f32 * line_height;
        frame.fill(
            &Path::rectangle(Point::new(0.0, total_height - 1.0), Size::new(bounds.width, 1.0)),
            color(p.border_hairline),
        );
    }

    /// The caret and ghost-text suggestion — the only parts of the editor
    /// that change on their own (the 530ms `CaretTick` blink) without any
    /// other input changing, so they're drawn fresh every `draw` call
    /// instead of through `CanvasState`'s `text_cache`. Only ever one line
    /// (the cursor's), so recomputing its wrap row from scratch here rather
    /// than reusing `draw_content`'s loop is cheap and keeps the two passes
    /// independent.
    fn draw_caret_and_ghost(&self, frame: &mut Frame, bounds: Rectangle, glide: Option<CaretGlide>) {
        self.draw_extra_cursors(frame, bounds);
        if !self.caret_visible && self.ghost_text.is_none() {
            return;
        }
        let line = self.cursor.line;
        if line >= self.document.line_count() {
            return;
        }
        let p = self.palette;
        let LineMetrics { font_size, line_height, .. } = self.metrics(line);
        let Point { x, y } = self.cell_point(line, self.cursor.col, bounds.width);
        if x > bounds.width {
            return;
        }

        if self.caret_visible {
            let shown = displayed_caret(glide, Point::new(x, y), Instant::now());
            frame.fill(
                &Path::rectangle(Point::new(shown.x, shown.y + 1.0), Size::new(2.0, line_height - 4.0)),
                color(p.accent_solid),
            );
        }
        // Ghost text steadily shown (not gated on `caret_visible`) — VS
        // Code's own inline suggestions don't blink either, only the caret
        // drawn in front of them does.
        if let Some(ghost) = &self.ghost_text {
            frame.fill_text(Text {
                content: ghost.clone(),
                position: Point::new(x, y),
                color: tint(p.text_muted, 0.6),
                size: Pixels(font_size),
                line_height: LineHeight::Absolute(Pixels(line_height)),
                font: fonts::mono(iced::font::Weight::Normal),
                align_y: Vertical::Top,
                ..Text::default()
            });
        }
    }

    /// Every additional caret/selection from multi-cursor editing (`Ctrl+D`
    /// / Alt-drag column select) — drawn in the same uncached overlay pass
    /// as the primary caret, every frame, same reasoning `draw_caret_and_ghost`
    /// itself gives (there are never more than `MAX_EXTRA_CURSORS` of these,
    /// so redoing this on every 530ms blink tick is cheap). Selections
    /// almost always span a single line in practice (a `Ctrl+D` match is a
    /// literal substring, never containing a newline; a column selection is
    /// one cursor per line by construction) — the multi-line loop below only
    /// exists so a pathological or future case degrades gracefully instead
    /// of drawing something wrong.
    fn draw_extra_cursors(&self, frame: &mut Frame, bounds: Rectangle) {
        if self.extra_cursors.is_empty() {
            return;
        }
        let p = self.palette;

        for (cursor, selection) in &self.extra_cursors {
            if let Some((start, end)) = selection {
                let (start_line, start_col) = self.document.line_col(*start);
                let (end_line, end_col) = self.document.line_col(*end);
                for line in start_line..=end_line {
                    let line_len = self.document.line_len_chars(line);
                    let col0 = if line == start_line { start_col } else { 0 };
                    let col1 = if line == end_line { end_col } else { line_len + 1 };
                    let LineMetrics { char_width, line_height, .. } = self.metrics(line);
                    let Point { x: x0, y } = self.cell_point(line, col0, bounds.width);
                    if x0 > bounds.width {
                        continue;
                    }
                    let x1 = x0 + col1.saturating_sub(col0) as f32 * char_width;
                    frame.fill(
                        &Path::rectangle(Point::new(x0, y), Size::new((x1 - x0).max(char_width * 0.4), line_height)),
                        tint(p.accent_solid, 0.6),
                    );
                }
            }
            if !self.caret_visible || cursor.line >= self.document.line_count() {
                continue;
            }
            let line_height = self.metrics(cursor.line).line_height;
            let Point { x, y } = self.cell_point(cursor.line, cursor.col, bounds.width);
            if x > bounds.width {
                continue;
            }
            frame.fill(
                &Path::rectangle(Point::new(x, y + 1.0), Size::new(2.0, line_height - 4.0)),
                color(p.accent_solid),
            );
        }
    }
}

impl canvas::Program<Message> for EditorCanvas {
    type State = CanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            canvas::Event::Window(iced::window::Event::RedrawRequested(now)) => {
                self.track_caret(state, *now, bounds.width)
            }
            // Mouse wheels (whole notches, `Lines`) glide; touchpads already
            // send smooth `Pixels` and keep the scrollable's own handling,
            // as does Ctrl+wheel.
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta: mouse::ScrollDelta::Lines { x, y } })
                if self.smooth_scrolling
                    && !matches!(self.pane, Pane::Solo(_))
                    && !state.modifiers.command()
                    && cursor.position_in(bounds).is_some() =>
            {
                // The scrollable's own mapping: Shift turns vertical into
                // horizontal.
                let (x, y) = if state.modifiers.shift() { (*y, *x) } else { (*x, *y) };
                let notch = crate::state::WHEEL_NOTCH_PX;
                Some(
                    canvas::Action::publish(Message::EditorWheel { pane: self.pane, dx: -x * notch, dy: -y * notch })
                        .and_capture(),
                )
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                // A press outside this canvas hands focus away. Nothing used
                // to clear `focused` at all, and `handle_key` captures every
                // keystroke while it is set — so after one click in the
                // editor, typing into the chat panel's input (which sits
                // *after* `code_area` in the shell's row, and so only sees
                // events this canvas declines) went into the source file
                // instead. Focus has to be released explicitly, because an
                // outside click is exactly the event that never reaches the
                // branch below.
                let Some(position) = cursor.position_in(bounds) else {
                    state.focused = false;
                    return None;
                };
                state.focused = true;
                let (line, col) = self.hit_test(position, bounds.width);
                if let Some(message) = self.marker_button_at(position, line, bounds.width) {
                    return Some(canvas::Action::publish(message).and_capture());
                }

                // Ctrl/Cmd+Click's behavior depends on what's under it: a
                // function/type/macro name is worth seeing every reference
                // of (`Message::FindReferences`, a real project-wide LSP
                // lookup — same as its own doc comment reasons), while a
                // plain variable (or anything the syntax highlighter didn't
                // specifically classify — no grammar wired up, say) instead
                // jumps straight to its own first occurrence in this file,
                // no LSP round trip needed (`first_word_occurrence`).
                // Checked before the gutter/revert handling below since
                // it's meant to apply anywhere over the text, not just
                // plain clicks. Primary-pane only (see `Pane`). Clicking
                // punctuation/whitespace falls through to a plain click
                // below — same as the split pane always does.
                if state.modifiers.command()
                    && self.pane == Pane::Primary
                    && let Some(word) = word_text_at(&self.document, line, col)
                {
                    let char_idx = self.document.char_index(line, col);
                    let is_function_or_type = matches!(
                        self.highlight_kind_at(char_idx),
                        Some(HighlightKind::Function | HighlightKind::Type | HighlightKind::Macro)
                    );
                    let action = if is_function_or_type {
                        Some(Message::FindReferences { line, col })
                    } else {
                        first_word_occurrence(&self.document, &word).map(|(start, _)| {
                            let (line, col) = self.document.line_col(start);
                            Message::JumpToFirstOccurrence { line, col, pane: self.pane }
                        })
                    };
                    if let Some(action) = action {
                        return Some(canvas::Action::publish(action).and_capture());
                    }
                }

                // A click on a changed line's gutter marker arms that line
                // for revert instead of placing the cursor or starting a
                // drag-select — the marker itself is the affordance (unlike
                // a Changes-panel row, a changed line's bar is always
                // visible, so there's no separate hover-reveal step
                // needed). A second click on the same already-armed marker
                // confirms and actually reverts it (drawn as a "Revert"
                // label in place of the line number — see `draw`), so a
                // stray click can't silently discard edits. Unmarked-line
                // gutter clicks fall through unchanged, to today's
                // cursor-to-column-0. Primary-pane only, same as go to
                // definition above.
                // A fold chevron, or the `⋯` after a folded line.
                if self.fold_ranges.binary_search_by_key(&line, |&(start, _)| start).is_ok() {
                    let on_chevron = (FOLD_CHEVRON_X - 6.0..GUTTER_WIDTH).contains(&position.x);
                    let text_end = col_left(self.document.line_len_chars(line), self.metrics(line).font_size);
                    let on_marker = self.folded.contains_key(&line) && position.x > text_end;
                    if on_chevron || on_marker {
                        return Some(canvas::Action::publish(Message::ToggleFold { line, pane: self.pane }).and_capture());
                    }
                }

                // The quick-fix lightbulb, on the caret's line.
                if self.lightbulb_line == Some(line) && position.x < LIGHTBULB_X + 8.0 {
                    return Some(
                        canvas::Action::publish(Message::ShowCodeActions { line, col: self.cursor.col }).and_capture(),
                    );
                }

                if self.pane == Pane::Primary
                    && position.x < GUTTER_WIDTH
                    && self.gutter_marks.get(line).and_then(Option::as_ref).is_some()
                {
                    let message = if self.pending_revert_line == Some(line) {
                        Message::RevertLine { line }
                    } else {
                        Message::PromptRevertLine { line }
                    };
                    return Some(canvas::Action::publish(message).and_capture());
                }

                // Any other click while a revert is armed just dismisses the
                // prompt, the same "click away to cancel" shape as a context
                // menu — a stray click can't both cancel the prompt and move
                // the cursor/selection in one motion, so the next click
                // always lands where the user actually meant it to.
                if self.pending_revert_line.is_some() {
                    return Some(canvas::Action::publish(Message::CancelRevertLine).and_capture());
                }
                state.dragging = true;
                let pane = self.pane;

                // Shift-click always just extends, same as shift+arrow —
                // doesn't participate in double/triple-click detection.
                if state.modifiers.shift() {
                    state.last_click = None;
                    state.click_streak = 0;
                    state.column_select_anchor = None;
                    return Some(
                        canvas::Action::publish(Message::EditorClick { line, col, extend: true, pane })
                            .and_capture(),
                    );
                }

                // Alt-drag starts a column/block selection: remember where
                // the drag began (the subsequent `CursorMoved` arm below
                // reads it) and place a plain single cursor there for now,
                // same as an ordinary click — doesn't participate in
                // double/triple-click detection either, since Alt+click
                // means something different from a repeated plain click.
                if state.modifiers.alt() {
                    state.last_click = None;
                    state.click_streak = 0;
                    state.column_select_anchor = Some((line, col));
                    return Some(
                        canvas::Action::publish(Message::EditorClick { line, col, extend: false, pane })
                            .and_capture(),
                    );
                }
                state.column_select_anchor = None;

                let now = Instant::now();
                let repeats_last = state.last_click.is_some_and(|(at, l, c)| {
                    l == line && c == col && now.duration_since(at) < CLICK_STREAK_WINDOW
                });
                state.click_streak = if repeats_last { state.click_streak % 3 + 1 } else { 1 };
                state.last_click = Some((now, line, col));

                let message = match state.click_streak {
                    2 => Message::EditorSelectWord { line, col, pane },
                    3 => Message::EditorSelectLine { line, pane },
                    _ => Message::EditorClick { line, col, extend: false, pane },
                };
                Some(canvas::Action::publish(message).and_capture())
            }
            // Drag-select: every cursor move while the button is still down
            // extends the selection from wherever it started, the same way
            // shift-click does. Computed from the cursor's absolute
            // position (not `position_in`, which is `None` once the cursor
            // strays outside the canvas's own bounds) so a drag past either
            // edge still keeps extending rather than freezing — `hit_test`
            // already clamps whatever it's given to a valid line/col.
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) if state.dragging => {
                let position = cursor.position().map(|p| Point::new(p.x - bounds.x, p.y - bounds.y))?;
                let (line, col) = self.hit_test(position, bounds.width);
                let pane = self.pane;
                if let Some((anchor_line, anchor_col)) = state.column_select_anchor {
                    return Some(
                        canvas::Action::publish(Message::EditorColumnSelect {
                            anchor_line,
                            anchor_col,
                            to_line: line,
                            to_col: col,
                            pane,
                        })
                        .and_capture(),
                    );
                }
                Some(canvas::Action::publish(Message::EditorClick { line, col, extend: true, pane }).and_capture())
            }
            // Passive hover tracking (dwell-based `textDocument/hover`) —
            // only published on an actual cell change, so a stationary
            // mouse's sub-pixel `CursorMoved` noise doesn't restart the
            // dwell timer or force a `view()` rebuild every frame.
            // Primary-pane only, same as go to definition above — the split
            // pane never requests hover info.
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) if !state.dragging && self.pane == Pane::Primary => {
                match cursor.position_in(bounds) {
                    Some(position) => {
                        let cell = self.hit_test(position, bounds.width);
                        if state.hover_cell == Some(cell) {
                            None
                        } else {
                            state.hover_cell = Some(cell);
                            Some(canvas::Action::publish(Message::EditorHoverMove {
                                line: cell.0,
                                col: cell.1,
                            }))
                        }
                    }
                    None if state.hover_cell.take().is_some() => {
                        Some(canvas::Action::publish(Message::EditorHoverLeave))
                    }
                    None => None,
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.dragging = false;
                state.column_select_anchor = None;
                None
            }
            // A right-click over the text opens the code-actions context
            // menu (Rename Symbol, Go to Definition, Find All References,
            // Search Symbol in Project) at the click position — primary
            // pane only, same as the other LSP-assisted interactions (see
            // `Pane`'s own doc comment). One outside the canvas, or over the
            // split pane, falls through to the generic case right below,
            // same "outside click releases focus" behavior as a left-click.
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
                if self.pane == Pane::Primary && cursor.position_in(bounds).is_some() =>
            {
                let position = cursor.position_in(bounds)?;
                let (line, col) = self.hit_test(position, bounds.width);
                let screen = cursor.position()?;
                state.focused = true;
                Some(
                    canvas::Action::publish(Message::OpenEditorContext {
                        line,
                        col,
                        x: screen.x,
                        y: screen.y,
                    })
                    .and_capture(),
                )
            }
            // Right/middle presses outside the canvas give focus away too —
            // same reason as the left-button case above (a right-click into
            // the sidebar opens its context menu, and shouldn't leave this
            // canvas still eating the keyboard).
            canvas::Event::Mouse(mouse::Event::ButtonPressed(_)) => {
                if cursor.position_in(bounds).is_none() {
                    state.focused = false;
                }
                None
            }
            canvas::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
                None
            }
            canvas::Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                text,
                ..
            }) => {
                state.modifiers = *modifiers;
                if let Some((pane, generation)) = self.focus_request
                    && generation != state.focus_gen_seen
                {
                    state.focus_gen_seen = generation;
                    state.focused = pane == self.pane;
                }
                if !state.focused || self.keys_off {
                    return None;
                }
                if self.leader_active {
                    use keyboard::key::{Key, Named};
                    if matches!(key, Key::Named(Named::Escape)) {
                        return Some(canvas::Action::publish(Message::LeaderCancel).and_capture());
                    }
                    // Modifier-held keys still reach the app's own
                    // shortcuts; everything else is swallowed so a sequence
                    // never types into the buffer.
                    if modifiers.command() || modifiers.control() || modifiers.alt() {
                        return None;
                    }
                    return Some(match crate::state::leader_key_from(key, *modifiers, text.as_deref()) {
                        Some(leader_key) => canvas::Action::publish(Message::LeaderKey(leader_key)).and_capture(),
                        None => canvas::Action::capture(),
                    });
                }
                self.handle_key(key, *modifiers, text.as_deref())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let sig = self.cache_signature();
        if state.cached_sig.borrow().as_ref() != Some(&sig) {
            state.text_cache.clear();
            *state.cached_sig.borrow_mut() = Some(sig);
        }
        let content = state
            .text_cache
            .draw(renderer, bounds.size(), |frame| self.draw_content(frame, bounds));

        // Uncached: recomputed every call, including the 530ms caret blink,
        // but it's one rectangle and at most one short text fill — cheap
        // enough that caching it would only add bookkeeping.
        let mut overlay = Frame::new(renderer, bounds.size());
        self.draw_caret_and_ghost(&mut overlay, bounds, state.caret_glide);

        vec![content, overlay.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        // Ctrl/Cmd-hovering an identifier previews the same jump-to-first-
        // occurrence-or-find-references gesture Ctrl/Cmd+Click acts on
        // (`update`'s `ButtonPressed` arm, above — either behavior is
        // "clickable", so this doesn't need to know which one applies) — a
        // pointer cursor is the usual affordance editors use to signal
        // "this is clickable" before the click actually happens.
        // Primary-pane only, same restriction that gesture itself has.
        if self.pane == Pane::Primary
            && state.modifiers.command()
            && let Some(position) = cursor.position_in(bounds)
        {
            let (line, col) = self.hit_test(position, bounds.width);
            if word_range_at(&self.document, line, col).is_some() {
                return mouse::Interaction::Pointer;
            }
        }

        if let Some(position) = cursor.position_in(bounds)
            && !(self.markers.conflicts.is_empty() && self.markers.tests.is_empty())
        {
            let (line, _) = self.hit_test(position, bounds.width);
            if self.marker_button_at(position, line, bounds.width).is_some() {
                return mouse::Interaction::Pointer;
            }
        }

        if cursor.is_over(bounds) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }
}

/// The run button next to a test.
fn draw_run_button(frame: &mut Frame, center: Point, p: Palette) {
    let triangle = Path::new(|path| {
        path.move_to(Point::new(center.x - 3.5, center.y - 4.5));
        path.line_to(Point::new(center.x + 4.5, center.y));
        path.line_to(Point::new(center.x - 3.5, center.y + 4.5));
        path.close();
    });
    frame.fill(&triangle, color(p.status_success));
}

/// Where the fold chevron's center sits: between the line number and the
/// text.
const FOLD_CHEVRON_X: f32 = GUTTER_WIDTH - 6.0;

/// The gutter's fold chevron: pointing down over an open range, right
/// over a folded one (drawn stronger, since it's hiding something).
fn draw_fold_chevron(frame: &mut Frame, center: Point, folded: bool, p: Palette) {
    let r = 3.0;
    let path = Path::new(|b| {
        if folded {
            b.move_to(Point::new(center.x - r / 2.0, center.y - r));
            b.line_to(Point::new(center.x + r / 2.0, center.y));
            b.line_to(Point::new(center.x - r / 2.0, center.y + r));
        } else {
            b.move_to(Point::new(center.x - r, center.y - r / 2.0));
            b.line_to(Point::new(center.x, center.y + r / 2.0));
            b.line_to(Point::new(center.x + r, center.y - r / 2.0));
        }
    });
    let stroke_color = if folded { color(p.text_body) } else { tint(p.editor_line_number, 0.7) };
    frame.stroke(&path, Stroke::default().with_width(1.3).with_color(stroke_color));
}

/// The `⋯` box drawn after a folded line's text.
/// Splits one line's inlay hints into the ones that draw at their own
/// column (at the line's end, past its last non-blank character, where
/// there's no code to cover) and one combined label for the rest, drawn
/// after the line. A mid-line type hint (`: Error` right after `err` in
/// `Err(err) if …`) gets its binding's name in front, so it still reads
/// on its own out there: `err: Error, meta: Metadata`.
fn place_inlay_hints<'h>(line: &str, hints: &[&'h EditorInlayHint]) -> (Vec<&'h EditorInlayHint>, String) {
    let chars: Vec<char> = line.chars().collect();
    let code_end = chars.iter().rposition(|c| !c.is_whitespace()).map_or(0, |i| i + 1);
    let mut sorted = hints.to_vec();
    sorted.sort_by_key(|h| h.col);
    let mut in_place = Vec::new();
    let mut after: Vec<String> = Vec::new();
    for hint in sorted {
        if hint.col >= code_end {
            in_place.push(hint);
            continue;
        }
        let label = hint.text.trim();
        let col = hint.col.min(chars.len());
        let ident_start = chars[..col].iter().rposition(|c| !(c.is_alphanumeric() || *c == '_')).map_or(0, |i| i + 1);
        let ident: String = chars[ident_start..col].iter().collect();
        after.push(if label.starts_with(':') && !ident.is_empty() { format!("{ident}{label}") } else { label.to_owned() });
    }
    (in_place, after.join(", "))
}

fn draw_fold_marker(frame: &mut Frame, origin: Point, char_width: f32, line_height: f32, p: Palette) {
    let size = Size::new(char_width * 3.0, line_height - 6.0);
    let top_left = Point::new(origin.x, origin.y + 3.0);
    frame.fill(&Path::rounded_rectangle(top_left, size, 3.0.into()), tint(p.text_muted, 0.18));
    let dot_y = top_left.y + size.height / 2.0;
    for i in 0..3 {
        let dot_x = top_left.x + size.width * (0.27 + 0.23 * i as f32);
        frame.fill(&Path::circle(Point::new(dot_x, dot_y), 1.1), color(p.text_muted));
    }
}

/// Where the quick-fix lightbulb's center sits in the gutter: left of the
/// line number, clear of the git-diff bar.
const LIGHTBULB_X: f32 = 13.0;

/// A small lightbulb: a round bulb over a two-line base.
fn draw_lightbulb(frame: &mut Frame, center: Point, p: Palette) {
    let bulb = color(p.status_warning);
    let top = Point::new(center.x, center.y - 1.5);
    frame.fill(&Path::circle(top, 4.0), bulb);
    frame.fill(&Path::rectangle(Point::new(center.x - 2.0, top.y + 3.0), Size::new(4.0, 2.5)), bulb);
    frame.fill(&Path::rectangle(Point::new(center.x - 1.5, top.y + 6.0), Size::new(3.0, 1.0)), bulb);
}

/// Where a caret laid out at `target` shows at `now`: partway along `glide`
/// if one is heading there (eased out, so it settles gently), otherwise
/// right at `target`.
fn displayed_caret(glide: Option<CaretGlide>, target: Point, now: Instant) -> Point {
    match glide {
        Some(glide) if glide.to == target => {
            let t = (now.saturating_duration_since(glide.start).as_secs_f32() / CARET_GLIDE.as_secs_f32()).min(1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            Point::new(glide.from.x + (glide.to.x - glide.from.x) * eased, glide.from.y + (glide.to.y - glide.from.y) * eased)
        }
        _ => target,
    }
}

fn tint(c: Rgba, alpha: f32) -> Color {
    color(Rgba { a: alpha, ..c })
}

fn severity_color(severity: DiagnosticSeverity, p: Palette) -> Rgba {
    if severity == DiagnosticSeverity::ERROR {
        p.status_danger
    } else if severity == DiagnosticSeverity::WARNING {
        p.status_warning
    } else if severity == DiagnosticSeverity::INFORMATION {
        p.status_info
    } else {
        p.text_muted
    }
}

/// A small squiggle under `[x0, x1)` at baseline `y`, in the rustc/VS Code
/// "wavy underline" style the mockup uses for inline diagnostics.
fn draw_wavy_underline(frame: &mut Frame, x0: f32, x1: f32, y: f32, color: Color) {
    const AMPLITUDE: f32 = 1.6;
    const PERIOD: f32 = 4.0;

    // Belt-and-braces against a caller handing in a span thousands of
    // screens wide: the loop below advances `PERIOD` px at a time, so an
    // unbounded `x1` is an unbounded number of path segments.
    const MAX_SEGMENTS: usize = 4096;
    let x1 = x1.min(x0 + MAX_SEGMENTS as f32 * PERIOD);

    let path = Path::new(|p| {
        p.move_to(Point::new(x0, y));
        let mut x = x0;
        let mut up = true;
        while x < x1 {
            let next_x = (x + PERIOD).min(x1);
            let next_y = if up { y - AMPLITUDE } else { y + AMPLITUDE };
            p.line_to(Point::new(next_x, next_y));
            x = next_x;
            up = !up;
        }
    });
    frame.stroke(
        &path,
        Stroke {
            style: Style::Solid(color),
            width: 1.2,
            ..Stroke::default()
        },
    );
}

/// The gutter digit for `line` (0-based): its own 1-based number, or —
/// with `relative` on, Neovim's `number` + `relativenumber` hybrid — its
/// distance from `cursor_line`, keeping the real number on the cursor line
/// itself so the absolute position is never lost.
pub(crate) fn gutter_number(line: usize, cursor_line: usize, relative: bool) -> usize {
    if relative && line != cursor_line { line.abs_diff(cursor_line) } else { line + 1 }
}

/// todo-comments.nvim's default keyword set, mapped onto
/// `Palette::todo_colors`'s `[FIX, TODO, HACK, NOTE]` slots.
fn todo_keyword(word: &str) -> Option<usize> {
    Some(match word {
        "FIX" | "FIXME" | "BUG" | "FIXIT" | "ISSUE" => 0,
        "TODO" => 1,
        "HACK" | "WARN" | "WARNING" | "XXX" => 2,
        "NOTE" | "INFO" | "PERF" | "OPTIM" | "PERFORMANCE" | "OPTIMIZE" | "TEST" | "TESTING" | "PASSED" | "FAILED" => 3,
        _ => return None,
    })
}

/// Every `KEYWORD:` in `text` (todo-comments' own default pattern: an
/// uppercase keyword from `todo_keyword`, at a word boundary, directly
/// followed by a colon) as `(byte_start, byte_end, color_slot)`. The range
/// covers the colon too, so the badge reads as `TODO:` rather than a bare
/// word floating before its punctuation.
pub(crate) fn scan_todo_keywords(text: &str) -> Vec<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    let mut hits = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_uppercase() || (i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_uppercase() {
            i += 1;
        }
        if i < bytes.len()
            && bytes[i] == b':'
            && let Some(slot) = todo_keyword(&text[start..i])
        {
            hits.push((start, i + 1, slot));
            i += 1;
        }
    }
    hits
}

/// Every color literal in `text` nvim-highlight-colors would paint, as
/// `(byte_start, byte_end, color)`: `#rgb`, `#rrggbb` and `#rrggbbaa` hex
/// (not glued to a preceding word char, so `a#b12` or an HTML entity
/// `&#123;` isn't one; not followed by another word char, so `#deadbeef1`
/// isn't either), and CSS `rgb(r, g, b)` / `rgba(r, g, b, a)` with 0–255
/// channels, comma- or space-separated. Also Hyprland's `rgb(rrggbb)` and
/// `rgba(rrggbbaa)`.
pub(crate) fn scan_color_literals(text: &str) -> Vec<(usize, usize, Rgba)> {
    let bytes = text.as_bytes();
    let mut hits = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'&')) {
            let digits = bytes[i + 1..].iter().take_while(|b| b.is_ascii_hexdigit()).count();
            let glued = bytes.get(i + 1 + digits).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
            if !glued && matches!(digits, 3 | 6 | 8) {
                let hex = &text[i + 1..i + 1 + digits];
                let full = if digits == 3 { hex.chars().flat_map(|c| [c, c]).collect::<String>() } else { hex.to_string() };
                if let Ok(v) = u32::from_str_radix(&full[..6], 16) {
                    let a = if digits == 8 { u8::from_str_radix(&full[6..8], 16).map_or(1.0, |a| a as f32 / 255.0) } else { 1.0 };
                    hits.push((i, i + 1 + digits, Rgba::hex_a(v, a)));
                }
                i += 1 + digits;
                continue;
            }
        }
        // Compared as bytes, not `text[i..]`: `i` walks every byte, so it
        // regularly sits inside a multi-byte char, where slicing `text`
        // panics. A match starts on ASCII `r`, so every slice below it is
        // on a char boundary.
        if (bytes[i..].starts_with(b"rgb(") || bytes[i..].starts_with(b"rgba("))
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
            && let Some(close) = text[i..].find(')')
        {
            let open = text[i..].find('(').unwrap_or(0);
            let args: Vec<&str> =
                text[i + open + 1..i + close].split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|a| !a.is_empty()).collect();
            let digits = if bytes[i + 3] == b'a' { 8 } else { 6 };
            if let [hex] = args[..]
                && hex.len() == digits
                && hex.bytes().all(|b| b.is_ascii_hexdigit())
                && let Ok(value) = u32::from_str_radix(hex, 16)
            {
                let (rgb, alpha) = if digits == 8 { (value >> 8, (value & 0xff) as f32 / 255.0) } else { (value, 1.0) };
                hits.push((i, i + close + 1, Rgba::hex_a(rgb, alpha)));
                i += close + 1;
                continue;
            }
            let channels: Vec<u8> = args.iter().take(3).filter_map(|a| a.parse::<u8>().ok()).collect();
            if channels.len() == 3 && (args.len() == 3 || args.len() == 4) {
                let alpha = args.get(3).and_then(|a| a.parse::<f32>().ok()).unwrap_or(1.0).clamp(0.0, 1.0);
                hits.push((i, i + close + 1, Rgba { a: alpha, ..Rgba::from_rgb8(channels[0], channels[1], channels[2]) }));
                i += close + 1;
                continue;
            }
        }
        i += 1;
    }
    hits
}

/// Black or white, whichever reads better on `bg` — the swatch label color.
/// Relative luminance with the sRGB coefficients; a translucent swatch is
/// judged as if opaque, since its fill is what the eye reads the text on.
fn contrast_text(bg: Rgba) -> Rgba {
    let luminance = 0.2126 * bg.r + 0.7152 * bg.g + 0.0722 * bg.b;
    if luminance > 0.5 { Rgba::BLACK } else { Rgba::WHITE }
}

/// Maps a syntax category onto the current theme's dedicated `syntax_*`
/// tokens — a wider, more mutually-distinct hue set than the chrome tokens
/// (`accent_solid`, `status_info`, etc.) it used to borrow, which collapsed
/// several kinds onto the same color (keyword and type were identical).
pub(crate) fn highlight_color(kind: HighlightKind, p: Palette) -> Color {
    match kind {
        HighlightKind::Default => color(p.syntax_text),
        HighlightKind::Keyword => color(p.syntax_keyword),
        HighlightKind::Type => color(p.syntax_type),
        HighlightKind::Function => color(p.syntax_function),
        HighlightKind::Macro => color(p.syntax_macro),
        HighlightKind::String => color(p.syntax_string),
        HighlightKind::Number => color(p.syntax_number),
        HighlightKind::Comment => color(p.syntax_comment),
        HighlightKind::Constant => color(p.syntax_constant),
        HighlightKind::Attribute => color(p.syntax_attribute),
        HighlightKind::Punctuation => color(p.syntax_punctuation),
    }
}

/// The color and face a piece of live-styled Markdown is drawn in.
fn markdown_ink(style: MdStyle, p: Palette) -> Ink {
    let ink = match style.role {
        MdRole::Text if style.bold => p.text_strong,
        MdRole::Text => p.syntax_text,
        MdRole::Marker => p.text_muted,
        MdRole::Bullet => p.accent_solid,
        MdRole::Heading => p.syntax_keyword,
        MdRole::Code | MdRole::CodeBlock => p.syntax_string,
        MdRole::Link => p.syntax_attribute,
    };
    Ink {
        color: color(ink),
        font: match (style.italic, style.bold) {
            (true, _) => fonts::mono_italic(),
            (false, true) => fonts::mono(iced::font::Weight::Bold),
            (false, false) => fonts::mono(iced::font::Weight::Normal),
        },
        embolden: style.italic && style.bold,
        // Muted link and task brackets shouldn't turn rainbow.
        brackets: matches!(style.role, MdRole::Text | MdRole::CodeBlock),
    }
}

/// Total content height for `line_count` lines at `font_size` — used to size
/// the `Canvas` so it can sit inside a `scrollable` for vertical scrolling.
pub fn content_height(line_count: usize, font_size: f32) -> f32 {
    TOP_PAD * 2.0 + line_count as f32 * font_size * LINE_HEIGHT_RATIO
}

/// `content_height` through `row_offsets`' output.
pub fn content_height_in(offsets: &[u32], line_count: usize, font_size: f32) -> f32 {
    match offsets.last() {
        Some(&units) => units_top(units, font_size) + TOP_PAD,
        None => content_height(line_count, font_size),
    }
}

/// Total content width for a document whose longest line is
/// `max_line_chars` (already capped — see `EditorState::max_line_chars`) at
/// `font_size` — the horizontal sibling of `content_height`, sizing the
/// canvas so it can scroll sideways within a `scrollable` instead of
/// clipping anything past the pane's own width.
pub fn content_width(max_line_chars: usize, font_size: f32) -> f32 {
    let char_width = font_size * CHAR_WIDTH_RATIO;
    // A little slack past the last char so the caret sitting right at
    // end-of-line, and a diagnostic's inline `// message` lens past it,
    // both stay fully reachable rather than landing exactly on the
    // scrollable's own right edge.
    GUTTER_WIDTH + TEXT_INSET + max_line_chars as f32 * char_width + char_width * 24.0
}

/// Absolute y-position (canvas/document coordinates, i.e. what
/// `scroll_offset` is measured against) of the top of `line` at `font_size`.
/// Used by Find navigation to decide whether a match is already within the
/// visible scroll range before scrolling to it.
pub fn line_top(line: usize, font_size: f32) -> f32 {
    TOP_PAD + line as f32 * font_size * LINE_HEIGHT_RATIO
}

/// Line height in px at `font_size` — see `line_top`.
pub fn line_height_px(font_size: f32) -> f32 {
    font_size * LINE_HEIGHT_RATIO
}

/// The buffer line at canvas position `y` (e.g. the scroll offset, for the
/// first visible line), given `row_offsets`' output. Not clamped to the
/// document when `offsets` is empty.
pub fn line_at_y(offsets: &[u32], y: f32, font_size: f32) -> usize {
    line_at_unit(offsets, units_at(y, font_size))
}

fn line_at_unit(offsets: &[u32], unit: u32) -> usize {
    if offsets.is_empty() {
        return (unit / ROW_UNITS) as usize;
    }
    offsets.partition_point(|&o| o <= unit).saturating_sub(1).min(offsets.len().saturating_sub(2))
}

/// How many `ROW_UNITS`ths of a row lie above canvas position `y`.
fn units_at(y: f32, font_size: f32) -> u32 {
    ((y - TOP_PAD).max(0.0) * ROW_UNITS as f32 / line_height_px(font_size)).floor() as u32
}

/// The canvas position `units` below the first row's top.
fn units_top(units: u32, font_size: f32) -> f32 {
    TOP_PAD + units as f32 / ROW_UNITS as f32 * line_height_px(font_size)
}

/// How far down `line` starts, in `ROW_UNITS`ths of a row.
fn line_units_top(offsets: &[u32], line: usize) -> u32 {
    if offsets.is_empty() {
        line as u32 * ROW_UNITS
    } else {
        offsets.get(line).copied().unwrap_or(0)
    }
}

/// The columns a wrapped row of a `shape`d line holds, given how many
/// normal-sized ones fit, and how many of them continuation rows leave
/// blank.
fn wrap_budget(shape: LineShape, wrap_cols: usize) -> (usize, usize) {
    let cols = if shape.units == ROW_UNITS {
        wrap_cols
    } else {
        (wrap_cols.saturating_mul(ROW_UNITS as usize) / shape.units as usize).max(1)
    };
    (cols, shape.hang.min(cols / 2))
}

/// Which visual row of its line a column is on.
struct RowPosition {
    row_in_line: usize,
    row_start_char: usize,
    /// Columns this row is indented by.
    hang: usize,
}

impl RowPosition {
    /// `col`'s distance from the text's left edge, in this line's columns.
    fn visual_col(&self, col: usize) -> usize {
        self.hang + col.saturating_sub(self.row_start_char)
    }
}

fn row_position(document: &Document, md: &MdLive, wrap_cols: Option<usize>, line: usize, col: usize) -> RowPosition {
    let Some(wrap_cols) = wrap_cols else {
        return RowPosition { row_in_line: 0, row_start_char: 0, hang: 0 };
    };
    let (cols, hang) = wrap_budget(md.shape(line), wrap_cols);
    let text = document.line_text_capped(line, crate::state::MAX_RENDERED_LINE_CHARS);
    let col_byte = char_to_byte(&text, col);
    let row_starts = wrap_row_starts(&text, cols, hang);
    let row_in_line = row_starts.partition_point(|&b| b <= col_byte).saturating_sub(1).min(row_starts.len() - 1);
    RowPosition {
        row_in_line,
        row_start_char: byte_to_char(&text, row_starts[row_in_line]),
        hang: if row_in_line > 0 { hang } else { 0 },
    }
}

/// Absolute x-position (canvas coordinates, what `scroll_offset_x` is
/// measured against) of the left edge of the glyph at `col`, at `font_size`
/// — the horizontal sibling of `line_top`, used by
/// `scroll_cursor_into_view`'s horizontal half.
pub fn col_left(col: usize, font_size: f32) -> f32 {
    GUTTER_WIDTH + TEXT_INSET + col as f32 * (font_size * CHAR_WIDTH_RATIO)
}

/// Char width in px at `font_size` — see `col_left`.
pub fn char_width_px(font_size: f32) -> f32 {
    font_size * CHAR_WIDTH_RATIO
}

/// Approximate window-relative pixel position of the bottom-left corner of
/// the cursor glyph, for anchoring overlay widgets (e.g. the completion
/// popup) near the typing point.
///
/// `header_height` should include everything above the editor's scrollable
/// area (title bar + tab bar). The result is approximate; sub-pixel and font
/// metric variations mean it may be off by a few pixels.
pub fn cursor_pixel_pos(
    line: usize,
    col: usize,
    font_size: f32,
    scroll_offset: f32,
    scroll_offset_x: f32,
    header_height: f32,
) -> (f32, f32) {
    let line_height = font_size * LINE_HEIGHT_RATIO;
    let char_width = font_size * CHAR_WIDTH_RATIO;
    let x = GUTTER_WIDTH + TEXT_INSET + col as f32 * char_width - scroll_offset_x;
    // +1 so the popup appears *below* the cursor line, not overlapping it.
    let y = header_height + TOP_PAD + (line as f32 + 1.0) * line_height - scroll_offset;
    (x, y)
}

/// Wrap-aware sibling of `cursor_pixel_pos`. A logical `(line, col)` no
/// longer lands at a fixed pixel row once word wrap is on — it can be on
/// any of that line's visual rows — so this additionally re-derives which
/// row `col` falls on (`wrap_row_starts`) and how many rows precede `line`
/// altogether (`row_offsets`) before doing the same "+1 row, minus
/// scroll" placement `cursor_pixel_pos` does. Falls back to the plain
/// unwrapped version when `word_wrap` is false, so callers can always go
/// through this one rather than branching themselves.
#[allow(clippy::too_many_arguments)]
pub fn cursor_pixel_pos_wrapped(
    document: &Document,
    word_wrap: bool,
    hidden: &[(usize, usize)],
    md: &MdLive,
    line: usize,
    col: usize,
    font_size: f32,
    scroll_offset: f32,
    scroll_offset_x: f32,
    header_height: f32,
    pane_width: f32,
) -> (f32, f32) {
    if !word_wrap && hidden.is_empty() && !md.scaled {
        return cursor_pixel_pos(line, col, font_size, scroll_offset, scroll_offset_x, header_height);
    }
    let LineMetrics { char_width, line_height, .. } = LineMetrics::new(font_size, md.shape(line));
    let wrap_cols = word_wrap.then(|| wrap_cols_for_pane(pane_width, font_size));
    let offsets = row_offsets(document, wrap_cols, hidden, md);
    let row_top = row_top(document, &offsets, wrap_cols, md, line, col, font_size);
    let visual_col = row_position(document, md, wrap_cols, line, col).visual_col(col);
    let x = GUTTER_WIDTH + TEXT_INSET + visual_col as f32 * char_width - scroll_offset_x;
    // +1 row so the popup appears *below* the row, not overlapping it.
    let y = header_height + row_top + line_height - scroll_offset;
    (x, y)
}

/// How far down each buffer line starts, plus a trailing total, in
/// `ROW_UNITS`ths of a normal row — for a document laid out with optional
/// word wrap (`wrap_cols`), folded lines (`hidden`: sorted, disjoint,
/// inclusive line ranges, which take no rows) and enlarged Markdown
/// headings (`md`). Empty when none apply: every line is then exactly one
/// normal row, and callers use the plain line arithmetic instead.
pub fn row_offsets(document: &Document, wrap_cols: Option<usize>, hidden: &[(usize, usize)], md: &MdLive) -> Vec<u32> {
    if wrap_cols.is_none() && hidden.is_empty() && !md.scaled {
        return Vec::new();
    }
    let line_count = document.line_count();
    let mut offsets = Vec::with_capacity(line_count + 1);
    let mut total = 0u32;
    let mut next_hidden = 0usize;
    for line in 0..line_count {
        offsets.push(total);
        while next_hidden < hidden.len() && hidden[next_hidden].1 < line {
            next_hidden += 1;
        }
        if next_hidden < hidden.len() && hidden[next_hidden].0 <= line {
            continue;
        }
        let shape = md.shape(line);
        let rows = match wrap_cols {
            Some(wrap_cols) => {
                let (cols, hang) = wrap_budget(shape, wrap_cols);
                let text = document.line_text_capped(line, crate::state::MAX_RENDERED_LINE_CHARS);
                wrap_row_starts(&text, cols, hang).len() as u32
            }
            None => 1,
        };
        total += rows * shape.units;
    }
    offsets.push(total);
    offsets
}

/// The top of the visual row `(line, col)` lands on, given `row_offsets`'
/// output for the same layout — `line_top` when `offsets` is empty.
pub fn row_top(
    document: &Document,
    offsets: &[u32],
    wrap_cols: Option<usize>,
    md: &MdLive,
    line: usize,
    col: usize,
    font_size: f32,
) -> f32 {
    if offsets.is_empty() {
        return line_top(line, font_size);
    }
    let row_in_line = row_position(document, md, wrap_cols, line, col).row_in_line as u32;
    units_top(line_units_top(offsets, line) + row_in_line * md.shape(line).units, font_size)
}

/// Characters that fit in one wrapped row, given the *text* width already
/// (gutter/inset excluded) — at least 1, so a pathologically narrow pane
/// still makes progress one char at a time instead of never breaking.
fn wrap_cols_for(text_width: f32, char_width: f32) -> usize {
    ((text_width.max(0.0)) / char_width).floor().max(1.0) as usize
}

/// `wrap_cols_for`'s public sibling for callers outside this module, which
/// only ever have the pane's *whole* width (gutter included) to hand —
/// `GUTTER_WIDTH`/`TEXT_INSET` are private to this file, so this is the one
/// place that subtracts them out.
pub fn wrap_cols_for_pane(pane_width: f32, font_size: f32) -> usize {
    wrap_cols_for(pane_width - GUTTER_WIDTH - TEXT_INSET, font_size * CHAR_WIDTH_RATIO)
}

/// Visual row boundaries within one buffer line, as **byte** offsets into
/// `text` (so callers can slice it directly without a further char→byte
/// conversion) — `[0, b1, b2, ...]`, one entry per visual row. Always
/// non-empty: an empty line still has a single, empty row starting at 0.
///
/// Greedy word-wrap: counts *chars* per row (matching the monospace
/// char-cell width the rest of this file assumes, not byte length) and
/// breaks at the byte just past the row's last space when the row has one,
/// otherwise hard-breaks at exactly `wrap_cols` chars — so one unbroken
/// token (a long URL, a minified identifier) still can't grow a row past
/// its column budget. Rows after the first hold `hang` fewer, for their
/// indent (see `LineShape::hang`). The row *count* this produces is what
/// `row_offsets` keys the vertical layout on, so any change here has
/// to stay consistent with it.
fn wrap_row_starts(text: &str, wrap_cols: usize, hang: usize) -> Vec<usize> {
    let hanging_cols = wrap_cols.saturating_sub(hang).max(1);
    let mut wrap_cols = wrap_cols.max(1);
    let mut starts = vec![0usize];
    let mut row_start_byte = 0usize;
    let mut row_chars = 0usize;
    // Byte offset just *after* the most recent space seen in the current row.
    let mut last_space: Option<usize> = None;

    for (byte_idx, ch) in text.char_indices() {
        if row_chars >= wrap_cols {
            let break_at = match last_space {
                Some(s) if s > row_start_byte => s,
                _ => byte_idx,
            };
            starts.push(break_at);
            wrap_cols = hanging_cols;
            // At most `wrap_cols` chars can sit in `[break_at, byte_idx)` —
            // the row that just ended was exactly `wrap_cols` chars, and
            // `break_at` is somewhere inside it — so this recount is
            // O(wrap_cols), not O(line length).
            row_chars = text[break_at..byte_idx].chars().count();
            row_start_byte = break_at;
            last_space = None;
        }
        if ch == ' ' {
            last_space = Some(byte_idx + ch.len_utf8());
        }
        row_chars += 1;
    }
    starts
}

/// Byte offset of the `char_idx`-th char of `text`, or `text.len()` past
/// the end — the inverse of `byte_to_char`, needed wherever a logical
/// column (char-indexed, like the rest of the document model) has to slice
/// or compare against a wrap row boundary (byte-indexed, like
/// `wrap_row_starts`'s output).
fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices().nth(char_idx).map(|(b, _)| b).unwrap_or(text.len())
}

/// Char offset of the char starting at byte `byte_idx` of `text` — the
/// inverse of `char_to_byte`.
fn byte_to_char(text: &str, byte_idx: usize) -> usize {
    text[..byte_idx.min(text.len())].chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use devscribe_core::Document;

    fn hint(col: usize, text: &str) -> EditorInlayHint {
        EditorInlayHint { line: 0, col, text: text.to_owned() }
    }

    #[test]
    fn mid_line_inlay_hints_move_past_the_code_with_their_binding() {
        let line = "        Err(err) if err.kind() == NotFound => Some(None),";
        let err = hint(line.find("err)").unwrap() + 3, ": Error");
        let (in_place, after) = place_inlay_hints(line, &[&err]);
        assert!(in_place.is_empty(), "nothing draws over the code");
        assert_eq!(after, "err: Error");
    }

    #[test]
    fn end_of_line_inlay_hints_stay_in_place() {
        let line = "    let items = list.iter()  ";
        let chain = hint(line.trim_end().len(), " Iter<'_, u8>");
        let mid = hint(line.find("items").unwrap() + 5, ": Vec<u8>");
        let (in_place, after) = place_inlay_hints(line, &[&chain, &mid]);
        assert_eq!(in_place.len(), 1);
        assert_eq!(in_place[0].text, " Iter<'_, u8>");
        assert_eq!(after, "items: Vec<u8>");
    }

    #[test]
    fn moved_inlay_hints_keep_order_and_labels_without_a_binding() {
        let line = "Ok(meta) if f(meta, x) => 1,";
        let second = hint(line.find("x)").unwrap() + 1, "-> u8");
        let first = hint(line.find("meta)").unwrap() + 4, ": Metadata");
        let (_, after) = place_inlay_hints(line, &[&second, &first]);
        assert_eq!(after, "meta: Metadata, -> u8");
    }

    #[test]
    fn wrap_row_starts_does_not_break_a_line_shorter_than_wrap_cols() {
        assert_eq!(wrap_row_starts("hello", 80, 0), vec![0]);
    }

    #[test]
    fn wrap_row_starts_does_not_break_a_line_exactly_wrap_cols_long() {
        assert_eq!(wrap_row_starts("abcde", 5, 0), vec![0]);
    }

    #[test]
    fn wrap_row_starts_hard_breaks_an_unbroken_token_with_no_space() {
        // "abcdef" has no space to break at, so it hard-breaks at exactly
        // `wrap_cols` chars rather than growing past its budget.
        assert_eq!(wrap_row_starts("abcdef", 5, 0), vec![0, 5]);
    }

    #[test]
    fn wrap_row_starts_breaks_at_the_last_space_within_the_row() {
        // wrap_cols=5: "ab cdef" overflows at the 6th char ('e'); the row's
        // last space is right after "ab", so it breaks there (byte 3) and
        // "cdef" moves to the next row, rather than hard-breaking mid-word.
        assert_eq!(wrap_row_starts("ab cdef", 5, 0), vec![0, 3]);
    }

    #[test]
    fn wrap_row_starts_treats_an_empty_line_as_a_single_row() {
        assert_eq!(wrap_row_starts("", 80, 0), vec![0]);
    }

    #[test]
    fn wrap_row_starts_clamps_wrap_cols_to_at_least_one() {
        // A pathologically narrow pane still makes progress one char per
        // row instead of never breaking (or panicking on a divide by zero).
        assert_eq!(wrap_row_starts("abc", 0, 0), vec![0, 1, 2]);
    }

    #[test]
    fn wrap_row_starts_breaks_only_on_char_boundaries_for_multibyte_text() {
        // Each of these three chars is 3 bytes; breaking at a byte offset
        // that isn't a char boundary would panic the moment `draw`/
        // `hit_test` tried to slice `text` with it.
        let starts = wrap_row_starts("日本語", 2, 0);
        assert_eq!(starts, vec![0, 6]);
        assert!("日本語".is_char_boundary(6));
    }

    #[test]
    fn wrap_row_offsets_matches_the_sum_of_each_lines_own_row_count() {
        // wrap_cols=5: "short" is 1 row, "a much longer line here" wraps
        // into several, "" is 1 row.
        let document = Document::from_str("short\na much longer line here\n\n");
        let wrap_cols = 5;
        let offsets = row_offsets(&document, Some(wrap_cols), &[], &MdLive::default());

        assert_eq!(offsets.len(), document.line_count() + 1);
        assert_eq!(offsets[0], 0);
        for line in 0..document.line_count() {
            let text = document.line_text_capped(line, MAX_RENDERED_LINE_CHARS_TEST);
            let rows = wrap_row_starts(&text, wrap_cols, 0).len() as u32;
            assert_eq!(offsets[line + 1], offsets[line] + rows * ROW_UNITS, "line {line}");
        }
    }

    #[test]
    fn the_caret_glides_with_an_ease_out_and_lands_exactly() {
        let start = Instant::now();
        let glide = CaretGlide { from: Point::new(0.0, 0.0), to: Point::new(100.0, 20.0), start };
        let target = glide.to;
        assert_eq!(displayed_caret(Some(glide), target, start), Point::new(0.0, 0.0));
        let half = displayed_caret(Some(glide), target, start + CARET_GLIDE / 2);
        assert!(half.x > 50.0 && half.x < 100.0, "eased out: past halfway at half time ({})", half.x);
        assert_eq!(displayed_caret(Some(glide), target, start + CARET_GLIDE * 2), target);
        // A glide toward somewhere else (the caret moved again) is ignored.
        assert_eq!(displayed_caret(Some(glide), Point::new(5.0, 5.0), start), Point::new(5.0, 5.0));
    }

    #[test]
    fn folded_lines_take_no_rows() {
        let document = Document::from_str("a\nb\nc\nd\ne\n");
        // Lines 1-2 hidden (a fold on line 0), and the trailing empty line.
        let offsets = row_offsets(&document, None, &[(1, 2)], &MdLive::default());
        assert_eq!(offsets, vec![0, 20, 20, 20, 40, 60, 80]);
        assert_eq!(line_at_unit(&offsets, 0), 0);
        assert_eq!(line_at_unit(&offsets, ROW_UNITS), 3, "row 1 is the first line after the fold");
        assert_eq!(line_at_unit(&offsets, 2 * ROW_UNITS), 4);
        assert_eq!(row_top(&document, &offsets, None, &MdLive::default(), 3, 0, 10.0), line_top(1, 10.0));
        assert!(row_offsets(&document, None, &[], &MdLive::default()).is_empty(), "no folds, no wrap: plain line arithmetic");
    }

    #[test]
    fn folds_and_wrap_combine() {
        let document = Document::from_str("aaaa aaaa\nb\ncccc cccc\n");
        let offsets = row_offsets(&document, Some(5), &[(1, 1)], &MdLive::default());
        // Two rows, the hidden line, two rows, the empty last line.
        assert_eq!(offsets, vec![0, 40, 40, 80, 100]);
    }

    const MAX_RENDERED_LINE_CHARS_TEST: usize = crate::state::MAX_RENDERED_LINE_CHARS;

    #[test]
    fn byte_to_char_and_char_to_byte_round_trip_through_each_other() {
        let text = "a日b本c";
        for char_idx in 0..=text.chars().count() {
            let byte_idx = char_to_byte(text, char_idx);
            assert_eq!(byte_to_char(text, byte_idx), char_idx, "char_idx {char_idx}");
        }
    }

    #[test]
    fn gutter_number_is_hybrid_relative() {
        assert_eq!(gutter_number(9, 9, true), 10, "cursor line keeps its real number");
        assert_eq!(gutter_number(6, 9, true), 3);
        assert_eq!(gutter_number(12, 9, true), 3);
        assert_eq!(gutter_number(6, 9, false), 7);
    }

    #[test]
    fn todo_keywords_need_a_colon_and_a_word_boundary() {
        let text = "// TODO: fix FIXME: now, NOTE no colon, XTODO: glued, HACK:";
        let hits: Vec<(&str, usize)> = scan_todo_keywords(text).into_iter().map(|(a, b, slot)| (&text[a..b], slot)).collect();
        assert_eq!(hits, vec![("TODO:", 1), ("FIXME:", 0), ("HACK:", 2)]);
        assert!(scan_todo_keywords("// Todo: lowercase isn't a keyword").is_empty());
    }

    #[test]
    fn color_literals_cover_hex_and_rgb_forms() {
        let text = r##"a: "#fff", b: #1a2b3c; c: #11223380 d: rgb(255, 0, 10) e: rgba(0 0 0 / 0.5)"##;
        let hits: Vec<&str> = scan_color_literals(text).into_iter().map(|(a, b, _)| &text[a..b]).collect();
        assert_eq!(hits, vec!["#fff", "#1a2b3c", "#11223380", "rgb(255, 0, 10)", "rgba(0 0 0 / 0.5)"]);

        let (_, _, short) = scan_color_literals("#f80")[0];
        assert_eq!(short, Rgba::hex(0xFF8800));
        let (_, _, alpha) = scan_color_literals("#00000080")[0];
        assert!((alpha.a - 128.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn color_literals_cover_hyprlands_forms() {
        let text = "$frost = rgba(88c0d080), rgb(2e3440)";
        let hits = scan_color_literals(text);
        assert_eq!(hits.iter().map(|&(a, b, _)| &text[a..b]).collect::<Vec<_>>(), ["rgba(88c0d080)", "rgb(2e3440)"]);
        assert_eq!(hits[0].2, Rgba::hex_a(0x88C0D0, 128.0 / 255.0));
        assert_eq!(hits[1].2, Rgba::hex(0x2E3440));
    }

    #[test]
    fn color_literals_skip_lookalikes() {
        for text in ["rgb(88c0d0ff)", "rgba(88c0d0)", "rgba($frost)", "issue #12345", "a#fff", "&#123;", "#deadbeef1", "#ggg", "rgb(300, 0, 0)", "torgb(1, 2, 3)", "#12"] {
            assert!(scan_color_literals(text).is_empty(), "{text}");
        }
    }

    /// Regression: the scanner walks bytes, and once sliced `text` at each
    /// of them, panicking the renderer on any non-ASCII line ("á").
    #[test]
    fn scanners_survive_multibyte_text() {
        let text = "// Árvíztűrő tükörfúrógép: á #fff ünnep rgb(1, 2, 3) TODO: é";
        let colors: Vec<&str> = scan_color_literals(text).into_iter().map(|(a, b, _)| &text[a..b]).collect();
        assert_eq!(colors, vec!["#fff", "rgb(1, 2, 3)"]);
        let todos: Vec<&str> = scan_todo_keywords(text).into_iter().map(|(a, b, _)| &text[a..b]).collect();
        assert_eq!(todos, vec!["TODO:"]);
        assert!(scan_color_literals("ááá#").is_empty());
    }

    #[test]
    fn swatch_text_contrasts_with_its_fill() {
        assert_eq!(contrast_text(Rgba::hex(0xFFFFFF)), Rgba::BLACK);
        assert_eq!(contrast_text(Rgba::hex(0x001419)), Rgba::WHITE);
    }

    /// A bare canvas over `text`, laid out `width` px wide like `shell.rs`
    /// does it.
    fn markdown_canvas(text: &str, word_wrap: bool, hidden: &[(usize, usize)], width: f32) -> EditorCanvas {
        use devscribe_core::theme::{palette, Accent, ThemeMode};
        let font_size = 13.0;
        let document = Document::from_str(text);
        let md = Rc::new(MdLive::parse(&document));
        let wrap_cols = word_wrap.then(|| wrap_cols_for_pane(width, font_size));
        let wrap_offsets = Rc::new(row_offsets(&document, wrap_cols, hidden, &md));
        EditorCanvas {
            look: EditorLook::default(),
            leader_active: false,
            keymap: Default::default(),
            keys_off: false,
            focus_request: None,
            diff_overlay: false,
            document,
            cursor: CursorPos::default(),
            selection: None,
            palette: palette(ThemeMode::Dark, Accent::default()),
            caret_visible: true,
            highlights: Rc::default(),
            diagnostics: Rc::default(),
            bracket_depths: Rc::default(),
            bracket_colorization_enabled: false,
            inlay_hints: Rc::default(),
            gutter_marks: Rc::default(),
            content_revision: 0,
            pending_revert_line: None,
            problem_lens_enabled: false,
            show_line_numbers: true,
            word_wrap,
            wrap_offsets,
            md,
            font_size,
            find_matches: Vec::new(),
            find_current: 0,
            bracket_match: None,
            occurrences: Vec::new(),
            scroll_offset: 0.0,
            viewport_height: 800.0,
            ghost_text: None,
            pane: Pane::Primary,
            extra_cursors: Vec::new(),
            bookmarks: Default::default(),
            lightbulb_line: None,
            semantic: Rc::default(),
            fold_ranges: Rc::default(),
            folded: Rc::default(),
            markers: Rc::default(),
            smooth_scrolling: false,
            smooth_caret: false,
            sticky_scopes: Vec::new(),
            markdown_keys: false,
        }
    }

    const MARKDOWN: &str = "# A first heading long enough that it has to wrap\n\n\
        plain **bold** text that is also long enough to wrap onto more rows\n\
        ## Second\n\
        - a list item with `code` in it, going on for long enough to wrap twice over in a narrow pane\n\
        \x20 - nested \u{e1}\u{e9}\u{65e5}\u{672c} item that also wraps around somewhere past the edge of it\n\
        ### Third\n\
        last";

    #[test]
    fn clicking_a_drawn_cell_lands_on_that_cell() {
        let width = 360.0;
        for word_wrap in [false, true] {
            for hidden in [&[][..], &[(1, 2)][..]] {
                let canvas = markdown_canvas(MARKDOWN, word_wrap, hidden, width);
                let mut previous_bottom = TOP_PAD;
                for line in 0..canvas.document.line_count() {
                    if canvas.line_is_hidden(line) {
                        continue;
                    }
                    let height = canvas.metrics(line).line_height;
                    let top = canvas.cell_point(line, 0, width).y;
                    assert!((top - previous_bottom).abs() < 0.01, "line {line} starts where the one above ends");
                    for col in 0..=canvas.document.line_len_chars(line) {
                        let point = canvas.cell_point(line, col, width);
                        for dy in [0.5, height - 0.5] {
                            let hit = canvas.hit_test(Point::new(point.x, point.y + dy), width);
                            assert_eq!(hit, (line, col), "wrap {word_wrap}, hidden {hidden:?}");
                        }
                        if word_wrap {
                            assert!(point.x <= width + 0.01, "({line}, {col}) is cut off at {}", point.x);
                        }
                        previous_bottom = point.y + height;
                    }
                }
                let total = content_height_in(&canvas.wrap_offsets, canvas.document.line_count(), canvas.font_size);
                assert!((total - TOP_PAD - previous_bottom).abs() < 0.01, "the canvas ends under the last line");
            }
        }
    }

    fn pressed(canvas: &EditorCanvas, chord: &str) -> Option<Message> {
        use keyboard::{key, Key, Modifiers};
        let chord = Chord::parse(chord).expect("chord");
        let mut modifiers = Modifiers::empty();
        modifiers.set(Modifiers::COMMAND, chord.primary);
        modifiers.set(Modifiers::ALT, chord.alt);
        modifiers.set(Modifiers::SHIFT, chord.shift);
        let key = match chord.key.as_str() {
            "F12" => Key::Named(key::Named::F12),
            "Left" => Key::Named(key::Named::ArrowLeft),
            "Enter" => Key::Named(key::Named::Enter),
            c => Key::Character(c.into()),
        };
        let text = (!chord.primary && chord.key.len() == 1).then_some(chord.key.as_str());
        canvas.handle_key(&key, modifiers, text).and_then(|action| action.into_inner().0)
    }

    #[test]
    fn keys_reach_the_editor_or_the_app() {
        let mut canvas = markdown_canvas("text", false, &[], 300.0);
        assert!(matches!(pressed(&canvas, "Ctrl+/"), Some(Message::EditorToggleComment { .. })));
        assert!(matches!(pressed(&canvas, "Ctrl+Z"), Some(Message::EditorUndo { .. })));
        assert!(matches!(pressed(&canvas, "Ctrl+Shift+Z"), Some(Message::EditorRedo { .. })));
        assert!(matches!(pressed(&canvas, "Ctrl+Left"), Some(Message::EditorMove { .. })));
        assert!(matches!(pressed(&canvas, "Alt+]"), Some(Message::EditorJumpOccurrence { forward: true, .. })));
        assert!(matches!(pressed(&canvas, "F12"), Some(Message::GoToDefinition { .. })));
        assert!(matches!(pressed(&canvas, "Shift+F12"), Some(Message::FindReferences { .. })));
        assert!(matches!(pressed(&canvas, "A"), Some(Message::EditorTypeChar { ch: 'a', .. })));
        // The app's own: left for `global_keys`.
        assert!(pressed(&canvas, "Ctrl+S").is_none());
        assert!(pressed(&canvas, "Ctrl+Shift+D").is_none());

        let mut keymap = Keymap::default();
        keymap.assign(ShortcutAction::Save, Chord::parse("Ctrl+D").expect("chord"));
        keymap.assign(ShortcutAction::ToggleComment, Chord::parse("Ctrl+B").expect("chord"));
        canvas.keymap = keymap.into();
        assert!(pressed(&canvas, "Ctrl+D").is_none());
        // The user's choice goes before Markdown Notes' Bold.
        canvas.markdown_keys = true;
        assert!(matches!(pressed(&canvas, "Ctrl+B"), Some(Message::EditorToggleComment { .. })));
        assert!(matches!(pressed(&canvas, "Ctrl+I"), Some(Message::MdFormat(crate::state::MdFormat::Italic))));
    }

    #[test]
    fn popups_open_under_the_drawn_cell() {
        let width = 360.0;
        for word_wrap in [false, true] {
            let canvas = markdown_canvas(MARKDOWN, word_wrap, &[], width);
            for (line, col) in [(0, 4), (0, 40), (4, 60), (6, 5), (7, 2)] {
                let cell = canvas.cell_point(line, col, width);
                let (x, y) = cursor_pixel_pos_wrapped(
                    &canvas.document, word_wrap, &[], &canvas.md, line, col, canvas.font_size, 0.0, 0.0, 0.0, width,
                );
                assert!((x - cell.x).abs() < 0.01, "({line}, {col})");
                assert!((y - cell.y - canvas.metrics(line).line_height).abs() < 0.01, "({line}, {col})");
            }
        }
    }

    #[test]
    fn wrapped_list_rows_hang_under_their_text() {
        let canvas = markdown_canvas("- aaaa bbbb cccc dddd eeee ffff\n", true, &[], 200.0);
        let second_row = canvas.cell_point(0, 22, 200.0);
        assert!(second_row.y > canvas.cell_point(0, 0, 200.0).y);
        assert_eq!(wrap_row_starts("- aaaa bbbb cccc", 8, 2), vec![0, 7, 12]);
        let text_x = canvas.cell_point(0, 2, 200.0).x;
        let starts = wrap_row_starts("- aaaa bbbb cccc dddd eeee ffff", wrap_cols_for_pane(200.0, 13.0), 2);
        assert_eq!(canvas.cell_point(0, starts[1], 200.0).x, text_x);
    }
}
