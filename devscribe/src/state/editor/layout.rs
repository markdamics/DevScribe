//! Size limits and defaults for the sidebar, chat panel, split pane and dock panels.

/// Sidebar width bounds for the drag handle — narrow enough to still show
/// file names, wide enough to leave room for the editor.
pub const SIDEBAR_MIN_WIDTH: f32 = 180.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 560.0;
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 272.0;

/// AI Chat Assist docked-panel width bounds — same drag-handle idiom as the
/// sidebar's, just anchored to the right edge instead of the left.
pub const CHAT_MIN_WIDTH: f32 = 280.0;
pub const CHAT_MAX_WIDTH: f32 = 560.0;
pub const CHAT_DEFAULT_WIDTH: f32 = 340.0;

/// Split-pane primary-side width bounds — same drag-handle idiom as the
/// sidebar/chat panel's own resize, just anchored where the primary pane
/// meets the split pane instead of a window edge; the split pane itself is
/// always whatever's left (`Length::Fill`), same as the editor area next to
/// the sidebar/chat panel. `SPLIT_DEFAULT_WIDTH` is a flat guess at "roughly
/// half a typical window," same spirit as the sidebar/chat defaults above —
/// not computed from the actual window width, which would need to be
/// re-derived (and re-clamped) on every resize instead of being one settled
/// number.
pub const SPLIT_MIN_WIDTH: f32 = 320.0;
pub const SPLIT_MAX_WIDTH: f32 = 2400.0;
pub const SPLIT_DEFAULT_WIDTH: f32 = 640.0;

/// Bottom dock panel (Problems, References/Locations) height bounds — same
/// drag-handle idiom as the sidebar/chat panel's own resize, just anchored
/// to whatever sits directly below the panel being dragged (the status bar,
/// or — for the Problems panel specifically, when the References panel is
/// also open beneath it — the References panel's own current height)
/// instead of a window edge. See `Message::ProblemsPanelResizeDragged`/
/// `ReferencesPanelResizeDragged`.
pub const DOCK_PANEL_MIN_HEIGHT: f32 = 100.0;
pub const DOCK_PANEL_MAX_HEIGHT: f32 = 640.0;
pub const DOCK_PANEL_DEFAULT_HEIGHT: f32 = 196.0;
