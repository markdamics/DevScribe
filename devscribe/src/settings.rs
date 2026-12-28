//! Persisted app-level settings: every value the Settings panel exposes —
//! theme mode + accent, syntax theme + its editor-look toggles, chrome
//! style, chrome density, UI/editor font size, tab size,
//! line-number visibility, word wrap, and the Explorer/Editor/Toolchains
//! toggles — in one JSON file under
//! `~/.config/devscribe/`, loaded once at startup, best-effort on write (a
//! failure here is never a hard error — the app just falls back to
//! defaults). `state.rs`'s `persist_settings` is the single place any of
//! this gets written, called at the end of every settings-changing
//! `Message` arm, so no such change can silently forget to save.
use crate::density::Density;
use crate::state::ChatMode;
use devscribe_core::theme::{Accent, SyntaxTheme, ThemeMode};
use devscribe_core::atomic_write::{self, Durability};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Every persisted setting, decoupled from `State` so this module doesn't
/// need to know about tabs/trees/LSP/etc. — just the values the Settings
/// panel actually controls.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub theme_mode: ThemeMode,
    pub accent: Accent,
    /// Overrides `accent`'s built-in ramp with one derived from a custom
    /// RGB color (roadmap item 11's color picker) — `None` uses `accent`'s
    /// preset ramp as before. See `theme::palette_custom`.
    pub custom_accent: Option<(u8, u8, u8)>,
    /// The "High Contrast" toggle (roadmap item 11) — see
    /// `theme::apply_high_contrast`.
    pub high_contrast: bool,
    /// The editor's syntax-highlighting color scheme — see
    /// `theme::apply_syntax_theme`.
    pub syntax_theme: SyntaxTheme,
    /// Paints the editor pane with the syntax theme's own background
    /// (`Palette::editor_bg`) instead of the chrome's `bg_canvas`.
    pub syntax_theme_background: bool,
    /// Comments and keywords in the bundled italic face, the way
    /// solarized-osaka.nvim styles them.
    pub italic_syntax: bool,
    /// Hybrid gutter numbers (Neovim `number` + `relativenumber`): the
    /// cursor line shows its real number, every other line its distance.
    pub relative_line_numbers: bool,
    /// todo-comments.nvim-style badges on `TODO`/`FIXME`/`HACK`/`NOTE`
    /// and friends inside comments.
    pub todo_highlights: bool,
    /// nvim-highlight-colors-style swatches: `#rrggbb`/`rgb(...)` literals
    /// painted in the color they name.
    pub color_previews: bool,
    /// Take the chrome's colors and light/dark mode from DankMaterialShell's
    /// wallpaper scheme (`~/.cache/dms/dms-colors.json`) instead of
    /// `theme_mode`/`accent` — see `devscribe_core::wallpaper`. Those two
    /// stay as the fallback whenever the file is missing or unreadable.
    pub follow_wallpaper: bool,
    /// With `follow_wallpaper`, also color code from the scheme's terminal
    /// palette instead of `syntax_theme` — see
    /// `wallpaper::apply_wallpaper_syntax`. No effect on its own.
    pub wallpaper_syntax: bool,
    pub density: Density,
    pub ui_font_scale: f32,
    pub editor_font_size: f32,
    /// Multiplies the Markdown preview's base text size (`markdown_view.rs`)
    /// — independent of `editor_font_size` (that's the plain-text `code_area`
    /// the preview replaces) and `ui_font_scale` (chrome only, never the
    /// previewed document itself).
    pub markdown_preview_zoom: f32,
    /// Which of Edit/Split/Preview the Markdown Notes window shows — see
    /// `state::MdLayout`.
    pub notes_layout: crate::state::MdLayout,
    /// The Notes window's folder sidebar root — `None` until one is chosen.
    pub notes_folder: Option<PathBuf>,
    /// Whether the Notes window shows its folder sidebar.
    pub notes_sidebar: bool,
    /// Whether the Notes window's Split layout keeps the preview scrolled
    /// alongside the editor (and vice versa).
    pub notes_scroll_sync: bool,
    /// Underline misspelled words in Notes (`state::spell`).
    pub notes_spellcheck: bool,
    /// The Notes window's optional AI helpers (summarize, rewrite, ask) —
    /// off by default: Notes is meant to be distraction-free, and they send
    /// note text to Claude.
    pub notes_ai: bool,
    /// Look for a newer release at startup, at most once a day
    /// (`update_check`).
    pub check_for_updates: bool,
    pub git_status_in_tree: bool,
    pub show_hidden_files: bool,
    /// Show single-child folder chains in the tree as one `a/b/c` row.
    pub compact_folders: bool,
    /// Expand and scroll the tree to the active file when it changes.
    pub auto_reveal_in_tree: bool,
    pub problem_lens_enabled: bool,
    pub save_on_focus_loss: bool,
    /// Glide the caret to where arrow keys and clicks move it (typing still moves it instantly).
    pub smooth_caret: bool,
    /// Animate mouse-wheel scrolling in the editor instead of jumping a notch at a time (touchpads scroll smoothly either way).
    pub smooth_scrolling: bool,
    /// Colour identifiers by what the language server says they are (semantic tokens) on top of tree-sitter's syntax colours.
    pub semantic_highlighting: bool,
    /// Run the language server's formatter before each explicit save (`Ctrl+S`). Off by default: it rewrites the file.
    pub format_on_save: bool,
    /// Have DMS reload a plugin when one of its files is saved. Off by
    /// default: it acts on the running desktop.
    pub reload_dms_plugins: bool,
    /// `0` disables the timer entirely (the default); otherwise the number
    /// of seconds between auto-saves of every dirty open file — see
    /// `State::autosave_interval_secs`'s own doc comment.
    pub autosave_interval_secs: u32,
    /// `0` (the default) means no limit; otherwise the most tabs kept open
    /// before the least-recently-used saved, unpinned one is closed — see
    /// `State::tab_limit`.
    pub tab_limit: u32,
    pub lsp_enabled: bool,
    /// See `State::rust_analyzer_low_memory`.
    pub rust_analyzer_low_memory: bool,
    pub copilot_inline_enabled: bool,
    pub chat_mode: ChatMode,
    pub chat_panel_width: f32,
    /// Height of the Problems/References dock panels — same "set by
    /// dragging, persisted here rather than in the Settings panel's own UI"
    /// treatment as `chat_panel_width`.
    pub problems_panel_height: f32,
    pub references_panel_height: f32,
    pub dock_height: f32,
    pub tab_size: u8,
    pub show_line_numbers: bool,
    pub word_wrap: bool,
    /// Rainbow bracket-pair colorization (roadmap item 15) — see
    /// `devscribe_core::bracket::bracket_depths`.
    pub bracket_pair_colorization: bool,
    /// Language ids (`devscribe_core::lsp::LspLanguage::language_id()`) with
    /// inline type hints (roadmap item 13) turned off. A blocklist rather
    /// than an allowlist so every LSP language defaults to hints *on*
    /// without needing an entry here, and a language added later doesn't
    /// need this updated to also default on.
    pub inlay_hints_disabled_languages: std::collections::BTreeSet<String>,
    /// Quickshell configs the user has been told need a `.qmlls.ini`.
    pub qmlls_ini_offered: std::collections::BTreeSet<PathBuf>,
    /// The shortcuts the user changed, see `Keymap::to_settings`.
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

impl Default for Settings {
    /// Mirrors `State::default()`'s own literal defaults for these same
    /// fields — the two must be kept in sync by hand, since `State` has a
    /// great deal else besides settings and can't just delegate to this.
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::default(),
            accent: Accent::default(),
            custom_accent: None,
            high_contrast: false,
            syntax_theme: SyntaxTheme::default(),
            syntax_theme_background: true,
            italic_syntax: true,
            relative_line_numbers: false,
            todo_highlights: true,
            color_previews: true,
            follow_wallpaper: false,
            wallpaper_syntax: false,
            density: Density::default(),
            ui_font_scale: crate::state::UI_FONT_SCALE_DEFAULT,
            editor_font_size: crate::state::EDITOR_FONT_SIZE_DEFAULT,
            markdown_preview_zoom: crate::state::MARKDOWN_PREVIEW_ZOOM_DEFAULT,
            notes_layout: crate::state::MdLayout::Preview,
            notes_folder: None,
            notes_sidebar: false,
            notes_scroll_sync: true,
            notes_spellcheck: true,
            notes_ai: false,
            check_for_updates: true,
            git_status_in_tree: true,
            show_hidden_files: false,
            compact_folders: true,
            auto_reveal_in_tree: true,
            problem_lens_enabled: true,
            save_on_focus_loss: false,
            smooth_caret: true,
            smooth_scrolling: true,
            semantic_highlighting: true,
            format_on_save: false,
            reload_dms_plugins: false,
            autosave_interval_secs: 0,
            tab_limit: 0,
            lsp_enabled: true,
            rust_analyzer_low_memory: false,
            // Off by default, unlike `lsp_enabled`: inline completions need
            // an external binary plus a signed-in GitHub Copilot account, so
            // this is opt-in rather than assumed — see
            // `State::copilot_inline_enabled`'s own doc comment.
            copilot_inline_enabled: false,
            // Not `Docked`: a freshly opened session's default presentation
            // is now the tab view (see `state.rs`'s `toggle_chat`), which
            // `ChatMode` can't represent on its own (see `chat_tab_open`) —
            // so nothing auto-opens on a brand-new install; the first
            // `ChatToggle` press is what actually shows it, as a tab.
            chat_mode: ChatMode::Closed,
            chat_panel_width: crate::state::CHAT_DEFAULT_WIDTH,
            problems_panel_height: crate::state::DOCK_PANEL_DEFAULT_HEIGHT,
            references_panel_height: crate::state::DOCK_PANEL_DEFAULT_HEIGHT,
            dock_height: crate::state::DOCK_PANEL_DEFAULT_HEIGHT,
            tab_size: crate::state::TAB_SIZE_DEFAULT,
            show_line_numbers: true,
            word_wrap: false,
            bracket_pair_colorization: true,
            inlay_hints_disabled_languages: std::collections::BTreeSet::new(),
            qmlls_ini_offered: std::collections::BTreeSet::new(),
            shortcuts: std::collections::BTreeMap::new(),
        }
    }
}

/// The on-disk shape. Enums round-trip through their own stable string keys
/// (the Rust variant name, not `label()` — a *display* string, free to
/// change for wording reasons; using it here would silently reset the
/// setting the day a label gets reworded) rather than serde's derived
/// representation, so renaming/reordering variants doesn't reshuffle the
/// file format. Every field defaults independently on load (`#[serde(default...)]`)
/// so a file from before some later field existed — or with one
/// unrecognized/corrupt value — degrades one field at a time instead of the
/// whole load failing.
#[derive(Serialize, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    theme_mode: String,
    #[serde(default)]
    accent: String,
    #[serde(default)]
    custom_accent: Option<(u8, u8, u8)>,
    #[serde(default)]
    high_contrast: bool,
    #[serde(default)]
    syntax_theme: String,
    #[serde(default = "default_true")]
    syntax_theme_background: bool,
    #[serde(default = "default_true")]
    italic_syntax: bool,
    #[serde(default)]
    relative_line_numbers: bool,
    #[serde(default = "default_true")]
    todo_highlights: bool,
    #[serde(default = "default_true")]
    color_previews: bool,
    #[serde(default)]
    follow_wallpaper: bool,
    #[serde(default)]
    wallpaper_syntax: bool,
    #[serde(default)]
    density: String,
    #[serde(default = "default_ui_font_scale")]
    ui_font_scale: f32,
    #[serde(default = "default_editor_font_size")]
    editor_font_size: f32,
    #[serde(default = "default_markdown_preview_zoom")]
    markdown_preview_zoom: f32,
    #[serde(default)]
    notes_layout: String,
    #[serde(default)]
    notes_folder: Option<PathBuf>,
    #[serde(default)]
    notes_sidebar: bool,
    #[serde(default = "default_true")]
    notes_scroll_sync: bool,
    #[serde(default = "default_true")]
    notes_spellcheck: bool,
    #[serde(default)]
    notes_ai: bool,
    #[serde(default = "default_true")]
    check_for_updates: bool,
    #[serde(default = "default_true")]
    git_status_in_tree: bool,
    #[serde(default)]
    show_hidden_files: bool,
    #[serde(default = "default_true")]
    compact_folders: bool,
    #[serde(default = "default_true")]
    auto_reveal_in_tree: bool,
    #[serde(default = "default_true")]
    problem_lens_enabled: bool,
    #[serde(default)]
    save_on_focus_loss: bool,
    #[serde(default = "default_true")]
    smooth_caret: bool,
    #[serde(default = "default_true")]
    smooth_scrolling: bool,
    #[serde(default = "default_true")]
    semantic_highlighting: bool,
    #[serde(default)]
    format_on_save: bool,
    #[serde(default)]
    reload_dms_plugins: bool,
    #[serde(default)]
    autosave_interval_secs: u32,
    #[serde(default)]
    tab_limit: u32,
    #[serde(default = "default_true")]
    lsp_enabled: bool,
    #[serde(default)]
    rust_analyzer_low_memory: bool,
    #[serde(default)]
    copilot_inline_enabled: bool,
    #[serde(default)]
    chat_mode: String,
    #[serde(default = "default_chat_panel_width")]
    chat_panel_width: f32,
    #[serde(default = "default_dock_panel_height")]
    problems_panel_height: f32,
    #[serde(default = "default_dock_panel_height")]
    references_panel_height: f32,
    #[serde(default = "default_dock_panel_height")]
    dock_height: f32,
    #[serde(default = "default_tab_size")]
    tab_size: u8,
    #[serde(default = "default_true")]
    show_line_numbers: bool,
    #[serde(default)]
    word_wrap: bool,
    #[serde(default = "default_true")]
    bracket_pair_colorization: bool,
    #[serde(default)]
    inlay_hints_disabled_languages: std::collections::BTreeSet<String>,
    #[serde(default)]
    qmlls_ini_offered: std::collections::BTreeSet<PathBuf>,
    #[serde(default)]
    shortcuts: std::collections::BTreeMap<String, String>,
}

fn default_true() -> bool {
    true
}

fn default_ui_font_scale() -> f32 {
    crate::state::UI_FONT_SCALE_DEFAULT
}

fn default_editor_font_size() -> f32 {
    crate::state::EDITOR_FONT_SIZE_DEFAULT
}

fn default_markdown_preview_zoom() -> f32 {
    crate::state::MARKDOWN_PREVIEW_ZOOM_DEFAULT
}

fn default_chat_panel_width() -> f32 {
    crate::state::CHAT_DEFAULT_WIDTH
}

fn default_dock_panel_height() -> f32 {
    crate::state::DOCK_PANEL_DEFAULT_HEIGHT
}

fn default_tab_size() -> u8 {
    crate::state::TAB_SIZE_DEFAULT
}

fn store_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("devscribe").join("settings.json"))
}

fn mode_key(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => "Dark",
        ThemeMode::Light => "Light",
    }
}

fn mode_from_key(key: &str) -> Option<ThemeMode> {
    ThemeMode::ALL.into_iter().find(|mode| mode_key(*mode) == key)
}

fn accent_key(accent: Accent) -> &'static str {
    match accent {
        Accent::Tsuki => "Tsuki",
        Accent::Seiji => "Seiji",
        Accent::Matcha => "Matcha",
        Accent::Fuji => "Fuji",
        Accent::Kohaku => "Kohaku",
        Accent::Nezu => "Nezu",
    }
}

fn accent_from_key(key: &str) -> Option<Accent> {
    Accent::ALL.into_iter().find(|accent| accent_key(*accent) == key)
}

fn syntax_theme_key(syntax: SyntaxTheme) -> &'static str {
    match syntax {
        SyntaxTheme::SolarizedOsaka => "SolarizedOsaka",
        SyntaxTheme::Maho => "Maho",
    }
}

fn syntax_theme_from_key(key: &str) -> Option<SyntaxTheme> {
    SyntaxTheme::ALL.into_iter().find(|syntax| syntax_theme_key(*syntax) == key)
}

fn density_key(density: Density) -> &'static str {
    match density {
        Density::Compact => "Compact",
        Density::Comfortable => "Comfortable",
        Density::Spacious => "Spacious",
    }
}

fn density_from_key(key: &str) -> Option<Density> {
    Density::ALL.into_iter().find(|density| density_key(*density) == key)
}

/// `pub(crate)`, not private — `state.rs`'s `capture_session`/`restore_session`
/// reuse this same stable-key round-trip for the per-project persisted
/// session's `chat_mode` field, rather than duplicating the mapping.
pub(crate) fn chat_mode_key(mode: ChatMode) -> &'static str {
    match mode {
        ChatMode::Docked => "Docked",
        ChatMode::Collapsed => "Collapsed",
        ChatMode::Closed => "Closed",
    }
}

pub(crate) fn chat_mode_from_key(key: &str) -> Option<ChatMode> {
    ChatMode::ALL.into_iter().find(|mode| chat_mode_key(*mode) == key)
}

/// What [`load`] found.
pub struct Loaded {
    pub settings: Settings,
    /// Set when there was a file but it couldn't be used.
    pub problem: Option<LoadProblem>,
}

/// Why the settings were reset, for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadProblem {
    pub reason: String,
    /// Where the unusable file was copied to; `None` if that failed too, in
    /// which case [`save`] leaves the file alone.
    pub backup: Option<PathBuf>,
}

/// The persisted settings, falling back to `Settings::default()` wholesale
/// (missing file, or a broken one, which is backed up and reported) or
/// field-by-field (an unrecognized enum key — including every key from the
/// pre-Maho ten-named-theme era). Only called from `state.rs`'s non-test
/// `startup_settings()` (see that function's doc), so this is unreachable
/// dead code in the test build specifically, not in the real binary.
#[cfg_attr(test, allow(dead_code))]
pub fn load() -> Loaded {
    match store_path() {
        Some(path) => load_or_back_up(&path),
        None => Loaded { settings: Settings::default(), problem: None },
    }
}

fn load_or_back_up(path: &Path) -> Loaded {
    match load_from(path) {
        Ok(settings) => Loaded { settings: settings.unwrap_or_default(), problem: None },
        Err(reason) => {
            let backup = back_up(path).inspect_err(|err| crate::logging::error(format!("couldn't back up {}: {err}", path.display())));
            crate::logging::error(format!("couldn't load {}: {reason}", path.display()));
            Loaded { settings: Settings::default(), problem: Some(LoadProblem { reason, backup: backup.ok() }) }
        }
    }
}

/// Copies an unusable settings file to `settings.json.bak`.
fn back_up(path: &Path) -> std::io::Result<PathBuf> {
    let backup = path.with_extension("json.bak");
    std::fs::copy(path, &backup)?;
    Ok(backup)
}

/// `Ok(None)` if there's no file yet, `Err` if there is one that can't be
/// read or parsed.
fn load_from(path: &Path) -> Result<Option<Settings>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    let file: SettingsFile = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    let defaults = Settings::default();
    Ok(Some(Settings {
        theme_mode: mode_from_key(&file.theme_mode).unwrap_or(defaults.theme_mode),
        accent: accent_from_key(&file.accent).unwrap_or(defaults.accent),
        custom_accent: file.custom_accent,
        high_contrast: file.high_contrast,
        syntax_theme: syntax_theme_from_key(&file.syntax_theme).unwrap_or(defaults.syntax_theme),
        syntax_theme_background: file.syntax_theme_background,
        italic_syntax: file.italic_syntax,
        relative_line_numbers: file.relative_line_numbers,
        todo_highlights: file.todo_highlights,
        color_previews: file.color_previews,
        follow_wallpaper: file.follow_wallpaper,
        wallpaper_syntax: file.wallpaper_syntax,
        density: density_from_key(&file.density).unwrap_or(defaults.density),
        ui_font_scale: file.ui_font_scale,
        editor_font_size: file.editor_font_size,
        markdown_preview_zoom: file.markdown_preview_zoom,
        notes_layout: crate::state::MdLayout::from_key(&file.notes_layout).unwrap_or(defaults.notes_layout),
        notes_folder: file.notes_folder,
        notes_sidebar: file.notes_sidebar,
        notes_scroll_sync: file.notes_scroll_sync,
        notes_spellcheck: file.notes_spellcheck,
        notes_ai: file.notes_ai,
        check_for_updates: file.check_for_updates,
        git_status_in_tree: file.git_status_in_tree,
        show_hidden_files: file.show_hidden_files,
        compact_folders: file.compact_folders,
        auto_reveal_in_tree: file.auto_reveal_in_tree,
        problem_lens_enabled: file.problem_lens_enabled,
        save_on_focus_loss: file.save_on_focus_loss,
        smooth_caret: file.smooth_caret,
        smooth_scrolling: file.smooth_scrolling,
        semantic_highlighting: file.semantic_highlighting,
        format_on_save: file.format_on_save,
        reload_dms_plugins: file.reload_dms_plugins,
        autosave_interval_secs: file.autosave_interval_secs,
        tab_limit: file.tab_limit,
        lsp_enabled: file.lsp_enabled,
        rust_analyzer_low_memory: file.rust_analyzer_low_memory,
        copilot_inline_enabled: file.copilot_inline_enabled,
        chat_mode: chat_mode_from_key(&file.chat_mode).unwrap_or(defaults.chat_mode),
        chat_panel_width: file.chat_panel_width,
        problems_panel_height: file.problems_panel_height,
        references_panel_height: file.references_panel_height,
        dock_height: file.dock_height,
        tab_size: file.tab_size,
        show_line_numbers: file.show_line_numbers,
        word_wrap: file.word_wrap,
        bracket_pair_colorization: file.bracket_pair_colorization,
        inlay_hints_disabled_languages: file.inlay_hints_disabled_languages,
        qmlls_ini_offered: file.qmlls_ini_offered,
        shortcuts: file.shortcuts,
    }))
}

/// Best-effort: a write failure (read-only config dir, disk full) is
/// silently swallowed — settings just won't survive the next restart, not a
/// reason to interrupt the user with an error.
///
/// A no-op in test builds: `persist_settings` runs at the end of every
/// settings-changing `Message`, and plenty of state tests send those
/// (chat presentation, autosave, Copilot…), which used to overwrite the
/// developer's real `~/.config/devscribe/settings.json` on every
/// `cargo test`. Persistence itself is tested through `save_to`/`load_from`
/// with a temp path.
pub fn save(settings: &Settings) {
    if cfg!(test) {
        return;
    }
    if let Some(path) = store_path() {
        save_to(&path, settings);
    }
}

fn save_to(path: &Path, settings: &Settings) {
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    // Someone may have broken the file by hand since it was loaded. Without
    // a copy of it, don't overwrite it.
    if load_from(path).is_err()
        && let Err(err) = back_up(path)
    {
        crate::logging::error(format!("settings not saved, couldn't back up {}: {err}", path.display()));
        return;
    }
    let file = SettingsFile {
        theme_mode: mode_key(settings.theme_mode).to_string(),
        accent: accent_key(settings.accent).to_string(),
        custom_accent: settings.custom_accent,
        high_contrast: settings.high_contrast,
        syntax_theme: syntax_theme_key(settings.syntax_theme).to_string(),
        syntax_theme_background: settings.syntax_theme_background,
        italic_syntax: settings.italic_syntax,
        relative_line_numbers: settings.relative_line_numbers,
        todo_highlights: settings.todo_highlights,
        color_previews: settings.color_previews,
        follow_wallpaper: settings.follow_wallpaper,
        wallpaper_syntax: settings.wallpaper_syntax,
        density: density_key(settings.density).to_string(),
        ui_font_scale: settings.ui_font_scale,
        editor_font_size: settings.editor_font_size,
        markdown_preview_zoom: settings.markdown_preview_zoom,
        notes_layout: settings.notes_layout.key().to_string(),
        notes_folder: settings.notes_folder.clone(),
        notes_sidebar: settings.notes_sidebar,
        notes_scroll_sync: settings.notes_scroll_sync,
        notes_spellcheck: settings.notes_spellcheck,
        notes_ai: settings.notes_ai,
        check_for_updates: settings.check_for_updates,
        git_status_in_tree: settings.git_status_in_tree,
        show_hidden_files: settings.show_hidden_files,
        compact_folders: settings.compact_folders,
        auto_reveal_in_tree: settings.auto_reveal_in_tree,
        problem_lens_enabled: settings.problem_lens_enabled,
        save_on_focus_loss: settings.save_on_focus_loss,
        smooth_caret: settings.smooth_caret,
        smooth_scrolling: settings.smooth_scrolling,
        semantic_highlighting: settings.semantic_highlighting,
        format_on_save: settings.format_on_save,
        reload_dms_plugins: settings.reload_dms_plugins,
        autosave_interval_secs: settings.autosave_interval_secs,
        tab_limit: settings.tab_limit,
        lsp_enabled: settings.lsp_enabled,
        rust_analyzer_low_memory: settings.rust_analyzer_low_memory,
        copilot_inline_enabled: settings.copilot_inline_enabled,
        chat_mode: chat_mode_key(settings.chat_mode).to_string(),
        chat_panel_width: settings.chat_panel_width,
        problems_panel_height: settings.problems_panel_height,
        references_panel_height: settings.references_panel_height,
        dock_height: settings.dock_height,
        tab_size: settings.tab_size,
        show_line_numbers: settings.show_line_numbers,
        word_wrap: settings.word_wrap,
        bracket_pair_colorization: settings.bracket_pair_colorization,
        inlay_hints_disabled_languages: settings.inlay_hints_disabled_languages.clone(),
        qmlls_ini_offered: settings.qmlls_ini_offered.clone(),
        shortcuts: settings.shortcuts.clone(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&file) {
        let _ = atomic_write::write(path, Durability::Fast, json.as_bytes());
    }
}

#[cfg(test)]
#[path = "tests/settings.rs"]
mod tests;
