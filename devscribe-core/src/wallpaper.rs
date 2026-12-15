//! Wallpaper-following colors, read from DankMaterialShell's generated
//! scheme rather than derived here: with DMS's "dynamic" theme on, every
//! wallpaper change runs matugen and rewrites `~/.cache/dms/dms-colors.json`
//! with a full Material You role set for both modes, the mode DMS itself is
//! in, and a 16-color terminal palette ("dank16", what kitty's theme reads).
//! Reading that file keeps the editor free of image decoding and of any
//! knowledge of which wallpaper daemon is running.
//!
//! Two independent passes over an already-built `Palette`:
//! `apply_wallpaper` recolors the chrome and editor surface from the
//! Material roles, and `apply_wallpaper_syntax` additionally recolors code
//! from the terminal palette. Both are opt-in Settings toggles on the app
//! side; nothing here runs unless one of them is on and the file parsed.
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::theme::{Palette, Rgba, ThemeMode};

/// The subset of Material You's color roles the palette mapping reads, for
/// one mode. Every role here is required: a file missing any of them is
/// treated as unusable rather than half-applied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialRoles {
    pub primary: Rgba,
    pub on_primary: Rgba,
    pub primary_container: Rgba,
    pub tertiary: Rgba,
    pub error: Rgba,
    pub surface: Rgba,
    pub surface_container_lowest: Rgba,
    pub surface_container_low: Rgba,
    pub surface_container: Rgba,
    pub surface_container_high: Rgba,
    pub surface_container_highest: Rgba,
    pub on_surface: Rgba,
    pub on_surface_variant: Rgba,
    pub outline: Rgba,
    pub outline_variant: Rgba,
}

/// One parsed `dms-colors.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallpaperScheme {
    /// The mode DMS is in — followed instead of the app's own Dark/Light
    /// setting while the scheme is active, so the editor flips with the
    /// rest of the desktop.
    pub mode: ThemeMode,
    pub dark: MaterialRoles,
    pub light: MaterialRoles,
    /// `dank16`, ANSI order (0 black … 7 white, 8–15 the bright set), per
    /// mode. Optional: the chrome mapping works without it, only
    /// `apply_wallpaper_syntax` needs it.
    pub terminal_dark: Option<[Rgba; 16]>,
    pub terminal_light: Option<[Rgba; 16]>,
}

impl WallpaperScheme {
    pub fn roles(&self, mode: ThemeMode) -> &MaterialRoles {
        match mode {
            ThemeMode::Dark => &self.dark,
            ThemeMode::Light => &self.light,
        }
    }

    pub fn terminal(&self, mode: ThemeMode) -> Option<&[Rgba; 16]> {
        match mode {
            ThemeMode::Dark => self.terminal_dark.as_ref(),
            ThemeMode::Light => self.terminal_light.as_ref(),
        }
    }
}

/// Where DMS writes its generated scheme: `$XDG_CACHE_HOME/dms/dms-colors.json`.
pub fn dms_colors_path() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("dms").join("dms-colors.json"))
}

/// Reads and parses `path`. `None` for a missing file, a half-written one
/// (DMS rewrites it in place, so a read can land mid-write), or one missing
/// any required role — callers keep whatever scheme they had before.
pub fn load(path: &Path) -> Option<WallpaperScheme> {
    parse_dms_colors(&std::fs::read_to_string(path).ok()?)
}

pub fn parse_dms_colors(json: &str) -> Option<WallpaperScheme> {
    let root: Value = serde_json::from_str(json).ok()?;
    let colors = root.get("colors")?;
    let mode = match root.get("mode").and_then(Value::as_str) {
        Some("light") => ThemeMode::Light,
        _ => ThemeMode::Dark,
    };
    Some(WallpaperScheme {
        mode,
        dark: parse_roles(colors.get("dark")?)?,
        light: parse_roles(colors.get("light")?)?,
        terminal_dark: root.get("dank16").and_then(|t| parse_terminal(t, "dark")),
        terminal_light: root.get("dank16").and_then(|t| parse_terminal(t, "light")),
    })
}

fn parse_roles(roles: &Value) -> Option<MaterialRoles> {
    let role = |name: &str| roles.get(name).and_then(Value::as_str).and_then(parse_hex);
    Some(MaterialRoles {
        primary: role("primary")?,
        on_primary: role("on_primary")?,
        primary_container: role("primary_container")?,
        tertiary: role("tertiary")?,
        error: role("error")?,
        surface: role("surface")?,
        surface_container_lowest: role("surface_container_lowest")?,
        surface_container_low: role("surface_container_low")?,
        surface_container: role("surface_container")?,
        surface_container_high: role("surface_container_high")?,
        surface_container_highest: role("surface_container_highest")?,
        on_surface: role("on_surface")?,
        on_surface_variant: role("on_surface_variant")?,
        outline: role("outline")?,
        outline_variant: role("outline_variant")?,
    })
}

/// `dank16.colorN.<mode>`, falling back to `colorN.default` when an entry
/// has no per-mode value. All sixteen or nothing.
fn parse_terminal(dank16: &Value, mode: &str) -> Option<[Rgba; 16]> {
    let mut out = [Rgba::BLACK; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        let entry = dank16.get(format!("color{i}"))?;
        let hex = entry.get(mode).or_else(|| entry.get("default"))?.as_str()?;
        *slot = parse_hex(hex)?;
    }
    Some(out)
}

/// `#rrggbb` (the `#` optional).
fn parse_hex(s: &str) -> Option<Rgba> {
    let digits = s.strip_prefix('#').unwrap_or(s);
    if digits.len() != 6 {
        return None;
    }
    Some(Rgba::hex(u32::from_str_radix(digits, 16).ok()?))
}

/// Recolors `p`'s chrome and editor surface from `r`, the roles for `mode`.
/// Runs after `theme::apply_syntax_theme`, so it also replaces the editor
/// background, tab and status-line colors a syntax scheme like Osaka sets —
/// the code's own token colors are left to the syntax theme (or to
/// `apply_wallpaper_syntax`). Status success/warning and the seal color
/// stay put: Material has no matching roles, and they're semantic.
///
/// Surfaces follow Maho's own ordering per mode: in dark the canvas is the
/// darkest layer and cards step lighter; in light the canvas is a tinted
/// grey and cards are the brightest layer.
///
/// Two tokens are reused by the editor's overview ruler in ways that
/// constrain them: the ruler's strip is `surface_sunken`, so that matches
/// `editor_bg` (as it does in every built-in theme) or the strip shows up
/// as a second scrollbar track; and its viewport band is `surface_hover`
/// re-tinted to 90% opacity, so the hover tone is a *surface* color (subtle
/// at any opacity), never the text color, which turned the band into a
/// bright second scrollbar thumb.
pub fn apply_wallpaper(mut p: Palette, r: &MaterialRoles, mode: ThemeMode) -> Palette {
    let dark = mode == ThemeMode::Dark;
    let with_alpha = |c: Rgba, a: f32| Rgba { a, ..c };

    if dark {
        p.bg_canvas = r.surface;
        p.bg_base = r.surface_container_low;
        p.surface_card = r.surface_container;
        p.surface_raised = r.surface_container_high;
        p.surface_sunken = r.surface;
        p.surface_inset = with_alpha(r.surface_container_low, 0.5);
        p.surface_hover = with_alpha(r.surface_container_highest, 0.6);
        p.overlay_scrim = with_alpha(r.surface_container_lowest, 0.79);
        p.border_hairline = with_alpha(r.outline_variant, 0.6);
        p.border_strong = r.outline_variant;
        p.accent_quiet = with_alpha(r.primary, 0.12);
    } else {
        p.bg_canvas = r.surface_container;
        p.bg_base = r.surface_container_low;
        p.surface_card = r.surface_container_lowest;
        p.surface_raised = r.surface_container_lowest;
        p.surface_sunken = r.surface;
        p.surface_inset = with_alpha(r.surface_container, 0.7);
        p.surface_hover = with_alpha(r.surface_container_highest, 0.6);
        p.overlay_scrim = with_alpha(r.on_surface, 0.65);
        p.border_hairline = with_alpha(r.outline_variant, 0.5);
        p.border_strong = r.outline;
        p.accent_quiet = with_alpha(r.primary, 0.10);
    }

    p.text_strong = r.on_surface;
    p.text_body = r.on_surface.lerp(r.on_surface_variant, 0.25);
    p.text_muted = r.on_surface_variant;
    p.text_faint = r.outline;
    p.text_inverse = r.surface;
    p.text_accent = r.primary;

    p.border_accent = r.primary;
    p.border_focus = r.primary;

    p.accent_solid = r.primary;
    // Toward the text color: lighter in dark mode, darker in light.
    p.accent_solid_hover = r.primary.lerp(r.on_surface, 0.2);
    p.accent_on = r.on_primary;

    // Material's own mode-tuned roles (tone ~80 on dark, ~40 on light), so
    // both chevrons sit legibly on either background.
    p.logo_left = r.primary;
    p.logo_right = r.tertiary;

    p.status_danger = r.error;
    p.status_info = r.primary;
    p.todo_colors[0] = r.error;
    p.todo_colors[1] = r.primary;

    p.editor_bg = r.surface;
    p.editor_cursor_line = r.surface_container;
    p.editor_selection = r.primary_container;
    p.editor_line_number = r.outline;
    p.editor_line_number_active = r.primary;

    p.tab_active_bg = r.primary;
    p.tab_active_fg = r.on_primary;
    p.tab_inactive_bg = r.surface_container_high;
    p.tab_inactive_fg = r.on_surface_variant;

    p.statusline_bg = r.surface_container_low;
    p.statusline_section_bg = r.surface_container_high;
    p.statusline_fg = r.on_surface_variant;
    p.mode_normal = r.primary;
    p.mode_fg = r.on_primary;
    p
}

/// Recolors code from the terminal palette `t` (dank16, ANSI order) plus a
/// few Material roles, the way a terminal editor under kitty's DMS theme
/// would look: red macros/attributes, green strings, yellow types, bright
/// red numbers/constants, primary functions, tertiary keywords. Comments
/// and punctuation take the neutral outline/variant tones so they recede.
pub fn apply_wallpaper_syntax(mut p: Palette, r: &MaterialRoles, t: &[Rgba; 16]) -> Palette {
    const RED: usize = 1;
    const GREEN: usize = 2;
    const YELLOW: usize = 3;
    const BLUE: usize = 4;
    const BRIGHT_RED: usize = 9;

    p.syntax_text = r.on_surface;
    p.syntax_keyword = r.tertiary;
    p.syntax_type = t[YELLOW];
    p.syntax_function = t[BLUE];
    p.syntax_macro = t[RED];
    p.syntax_string = t[GREEN];
    p.syntax_number = t[BRIGHT_RED];
    p.syntax_comment = r.outline;
    p.syntax_constant = t[BRIGHT_RED];
    p.syntax_attribute = t[RED];
    p.syntax_punctuation = r.on_surface_variant;
    p.bracket_pair_colors = [t[YELLOW], r.primary, r.tertiary, t[BRIGHT_RED], t[GREEN], t[BLUE]];
    p.todo_colors = [r.error, r.primary, t[YELLOW], t[GREEN]];
    p.mode_insert = t[GREEN];
    p.mode_visual = r.tertiary;
    p
}

#[cfg(test)]
#[path = "tests/wallpaper.rs"]
mod tests;
