//! Maho design tokens, ported from the DevScribe.dc.html mockup's
//! `_ds/maho-design-system-*/tokens/*.css`. Kept UI-framework-agnostic
//! (plain floats, no `iced::Color`) so this crate has no windowing dependency.
//!
//! Maho's model is two orthogonal axes rather than Axiom HUD's ten fixed
//! named themes: a `ThemeMode` (dark "Yoru" / light "Asa") crossed with an
//! `Accent` hue (six of the mockup's nine defined ramps are exposed as
//! picker options — `tsuki`/`seiji`/`matcha`/`fuji`/`kohaku`/`nezu` — the
//! other three (`sakura`/`shu`/`wakaba`) exist in the source CSS but aren't
//! offered in the mockup's own settings, so aren't ported here either).

/// Straight port of CSS `rgb()`/`rgba()` — components in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    /// From a `#rrggbb` hex literal, e.g. `Rgba::hex(0x3c9cff)`.
    pub const fn hex(hex: u32) -> Self {
        Self::hex_a(hex, 1.0)
    }

    /// From a `#rrggbb` hex literal plus an explicit alpha, matching the
    /// CSS `rgba(r,g,b,a)` tokens (e.g. `--accent-quiet`, `--surface-inset`)
    /// and `color-mix(in srgb, X N%, transparent)`, which is just `X` at
    /// `N%` alpha.
    pub const fn hex_a(hex: u32, a: f32) -> Self {
        let r = ((hex >> 16) & 0xff) as f32 / 255.0;
        let g = ((hex >> 8) & 0xff) as f32 / 255.0;
        let b = (hex & 0xff) as f32 / 255.0;
        Self { r, g, b, a }
    }

    /// From 8-bit `(r, g, b)` components, e.g. the custom accent color
    /// picker's own RGB sliders (roadmap item 11) — same value space as
    /// `hex`, just not packed into one `u32` since the picker keeps its
    /// three channels separate.
    pub fn from_rgb8(r: u8, g: u8, b: u8) -> Self {
        Self { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
    }

    /// Linear interpolation toward `other`, `t` in `0.0..=1.0` — the custom
    /// accent ramp's only color math (`ramp_from_rgb`) and the high-contrast
    /// post-pass's (`apply_high_contrast`).
    fn lerp(self, other: Rgba, t: f32) -> Rgba {
        Rgba {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }

    pub const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    pub const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
}

/// `--bg-canvas`/`--bg-base` base — dark ("Yoru") or light ("Asa").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 2] = [ThemeMode::Dark, ThemeMode::Light];

    pub const fn label(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }
}

impl std::fmt::Display for ThemeMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// One `data-accent` scope's 5-step ramp (`tokens/accents.css`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Accent {
    /// Moonlight blue. Default.
    #[default]
    Tsuki,
    /// Muted celadon green.
    Seiji,
    /// Soft tea green.
    Matcha,
    /// Wisteria violet.
    Fuji,
    /// Amber.
    Kohaku,
    /// Warm grey.
    Nezu,
}

impl Accent {
    pub const ALL: [Accent; 6] = [
        Accent::Tsuki,
        Accent::Seiji,
        Accent::Matcha,
        Accent::Fuji,
        Accent::Kohaku,
        Accent::Nezu,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Accent::Tsuki => "Tsuki",
            Accent::Seiji => "Seiji",
            Accent::Matcha => "Matcha",
            Accent::Fuji => "Fuji",
            Accent::Kohaku => "Kohaku",
            Accent::Nezu => "Nezu",
        }
    }
}

impl std::fmt::Display for Accent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// The editor's syntax-highlighting color scheme — a third axis next to
/// `ThemeMode`/`Accent`, overriding only the `syntax_*` and
/// `bracket_pair_colors` tokens (see `apply_syntax_theme`), so the chrome
/// keeps the Maho look whichever one is picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SyntaxTheme {
    /// craftzdog's solarized-osaka.nvim: the Solarized accent hues
    /// (green keywords, yellow types, blue functions, cyan strings, red
    /// preprocessor) over muted base-tone comments and punctuation. Default.
    #[default]
    SolarizedOsaka,
    /// The original "Cool Spectrum" blue/teal/green/amber set baked into
    /// `palette_from_ramp`.
    Maho,
}

impl SyntaxTheme {
    pub const ALL: [SyntaxTheme; 2] = [SyntaxTheme::SolarizedOsaka, SyntaxTheme::Maho];

    pub const fn label(self) -> &'static str {
        match self {
            SyntaxTheme::SolarizedOsaka => "Solarized Osaka",
            SyntaxTheme::Maho => "Default",
        }
    }
}

impl std::fmt::Display for SyntaxTheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// How the app chrome around the editor is drawn — the tab bar, status
/// bar and popups. Independent of `SyntaxTheme`, which supplies the colors
/// either style paints with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ChromeStyle {
    /// Trapezoid tabs, a lualine-style status bar with a mode block, and
    /// rounded translucent popups — the look of craftzdog's Neovim setup.
    /// Default.
    #[default]
    Neovim,
    /// The original Maho chrome: underlined tabs, a flat status bar and
    /// square-cornered opaque popups.
    Maho,
}

impl ChromeStyle {
    pub const ALL: [ChromeStyle; 2] = [ChromeStyle::Neovim, ChromeStyle::Maho];

    pub const fn label(self) -> &'static str {
        match self {
            ChromeStyle::Neovim => "Neovim",
            ChromeStyle::Maho => "Default",
        }
    }
}

impl std::fmt::Display for ChromeStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Sets the popup tokens for `style` (see `Palette::popup_bg`). Neovim's
/// `pumblend = 10` is a 10% see-through popup; its border is
/// `editor_line_number`, the same tone Osaka's `FloatBorder` (yellow700)
/// shares with `LineNr`, so it follows whichever syntax theme set it.
pub const fn apply_chrome_style(mut p: Palette, style: ChromeStyle) -> Palette {
    match style {
        ChromeStyle::Maho => {
            p.popup_bg = p.bg_base;
            p.popup_border = p.border_hairline;
            p.popup_radius = 4.0;
        }
        ChromeStyle::Neovim => {
            p.popup_bg = Rgba { a: 0.92, ..p.bg_base };
            p.popup_border = Rgba { a: 1.0, ..p.editor_line_number };
            p.popup_radius = 8.0;
        }
    }
    p
}

/// solarized-osaka.nvim's palette (`lua/solarized-osaka/colors.lua`). The
/// repo writes every color as `hsl(...)`; these are those values converted
/// to hex, so they sit a step or two off Ethan Schoonover's reference
/// Solarized hex. Accents are the `*500` shades, which the light variant
/// keeps unchanged; only the base tones swap ends between modes.
mod osaka {
    pub const BASE04: u32 = 0x001419;
    pub const BASE03: u32 = 0x002C38;
    pub const BASE02: u32 = 0x063540;
    pub const BASE01: u32 = 0x576D74;
    pub const BASE00: u32 = 0x637981;
    pub const BASE0: u32 = 0x9EABAC;
    pub const BASE1: u32 = 0xADB7B7;
    pub const BASE2: u32 = 0xEDE7D3;
    pub const BASE3: u32 = 0xFDF5E2;
    pub const BASE4: u32 = 0xFFFFFF;
    pub const YELLOW: u32 = 0xB28500;
    pub const ORANGE: u32 = 0xC94C16;
    pub const RED: u32 = 0xDB302D;
    pub const MAGENTA: u32 = 0xD23681;
    pub const VIOLET: u32 = 0x6D71C4;
    pub const BLUE: u32 = 0x268BD3;
    pub const CYAN: u32 = 0x29A298;
    pub const GREEN: u32 = 0x849900;
    /// `yellow700`, Osaka's `LineNr` and `FloatBorder`.
    pub const YELLOW700: u32 = 0x664C00;
    /// `hsl(192, 81, 20)` — a step lighter than `base02`, Osaka's `Visual`.
    /// `base02` sits so close to the `base03` cursor-line band that a
    /// selection on the current line all but vanished in a GUI without a
    /// terminal's own cell inversion to lean on.
    pub const SELECTION_DARK: u32 = 0x0A4D5C;
    /// Light-mode counterpart: a step darker than `base2`, the light
    /// cursor-line band, for the same reason.
    pub const SELECTION_LIGHT: u32 = 0xDFD7BC;
}

/// Overrides `p`'s syntax tokens with `syntax`'s scheme. `Maho` is a no-op,
/// since its values are the ones `palette_from_ramp` already wrote. Applied
/// last in `active_palette`, after `apply_high_contrast`, which leaves
/// syntax tokens alone anyway.
///
/// Osaka's mapping follows its `groups/syntax.lua`/`treesitter.lua`:
/// keywords and operators green, types yellow, functions blue, strings and
/// numbers cyan, `PreProc` (macros, attributes) red, `Special` (builtin
/// constants) orange, comments base01. `HighlightKind::Punctuation` covers
/// operators and delimiters (both green there) as well as brackets
/// (orange), so it takes green; brackets get their own colors from
/// `bracket_pair_colors` when rainbow pairs are on.
pub const fn apply_syntax_theme(mut p: Palette, mode: ThemeMode, syntax: SyntaxTheme) -> Palette {
    use osaka::*;
    match syntax {
        SyntaxTheme::Maho => {}
        SyntaxTheme::SolarizedOsaka => {
            // `M.light` swaps base01<->base1 and base00<->base0, and sets
            // its own foreground to the darker base01 tone.
            let (text, comment) = match mode {
                ThemeMode::Dark => (BASE0, BASE01),
                ThemeMode::Light => (BASE01, BASE1),
            };
            p.syntax_text = Rgba::hex(text);
            p.syntax_keyword = Rgba::hex(GREEN);
            p.syntax_type = Rgba::hex(YELLOW);
            p.syntax_function = Rgba::hex(BLUE);
            p.syntax_macro = Rgba::hex(RED);
            p.syntax_string = Rgba::hex(CYAN);
            p.syntax_number = Rgba::hex(CYAN);
            p.syntax_comment = Rgba::hex(comment);
            p.syntax_constant = Rgba::hex(ORANGE);
            p.syntax_attribute = Rgba::hex(RED);
            p.syntax_punctuation = Rgba::hex(GREEN);
            // `groups/rainbow-delimiters.lua`'s hues minus red, which would
            // read as an error marker on a bracket.
            p.bracket_pair_colors = [
                Rgba::hex(YELLOW),
                Rgba::hex(BLUE),
                Rgba::hex(VIOLET),
                Rgba::hex(ORANGE),
                Rgba::hex(CYAN),
                Rgba::hex(GREEN),
            ];
            // todo-comments.nvim's defaults read Osaka's diagnostic colors:
            // error red, info blue, warning yellow, hint cyan.
            p.todo_colors = [Rgba::hex(RED), Rgba::hex(BLUE), Rgba::hex(YELLOW), Rgba::hex(CYAN)];

            // `editor.lua`, with `M.light`'s end-to-end base swap for light.
            p.mode_normal = Rgba::hex(BLUE);
            p.mode_insert = Rgba::hex(GREEN);
            p.mode_visual = Rgba::hex(MAGENTA);
            p.editor_line_number_active = Rgba::hex(ORANGE);
            p.tab_active_bg = Rgba::hex(YELLOW);
            match mode {
                ThemeMode::Dark => {
                    p.editor_bg = Rgba::hex(BASE04);
                    p.editor_cursor_line = Rgba::hex(BASE03);
                    p.editor_selection = Rgba::hex(SELECTION_DARK);
                    p.editor_line_number = Rgba::hex(YELLOW700);
                    p.tab_active_fg = Rgba::hex(BASE4);
                    p.tab_inactive_bg = Rgba::hex(BASE02);
                    p.tab_inactive_fg = Rgba::hex(BASE0);
                    p.statusline_bg = Rgba::hex(BASE03);
                    p.statusline_section_bg = Rgba::hex(BASE02);
                    p.statusline_fg = Rgba::hex(BASE1);
                    p.mode_fg = Rgba::hex(BASE04);
                }
                ThemeMode::Light => {
                    p.editor_bg = Rgba::hex(BASE3);
                    p.editor_cursor_line = Rgba::hex(BASE2);
                    p.editor_selection = Rgba::hex(SELECTION_LIGHT);
                    // Light yellow700 swaps to yellow300, which washes out
                    // on cream; the light base1 tone keeps digits legible.
                    p.editor_line_number = Rgba::hex(BASE1);
                    p.tab_active_fg = Rgba::hex(BASE04);
                    p.tab_inactive_bg = Rgba::hex(BASE2);
                    p.tab_inactive_fg = Rgba::hex(BASE00);
                    p.statusline_bg = Rgba::hex(BASE2);
                    p.statusline_section_bg = Rgba::hex(SELECTION_LIGHT);
                    p.statusline_fg = Rgba::hex(BASE01);
                    p.mode_fg = Rgba::hex(BASE4);
                }
            }
        }
    }
    p
}

/// One accent's 5-step ramp (`--a-200`..`--a-600`), as raw hex — combined
/// with `ThemeMode` in `palette()` to derive the mode-appropriate semantic
/// accent tokens (dark reads `a400`/`a300`, light reads `a600`/`a500`, per
/// `tokens/accents.css`'s `[data-theme="light"][data-accent]` override).
struct Ramp {
    a300: u32,
    a400: u32,
    a500: u32,
    a600: u32,
}

const fn ramp(accent: Accent) -> Ramp {
    match accent {
        Accent::Tsuki => Ramp { a300: 0xB7D8F0, a400: 0x8CBFE4, a500: 0x5C9BC9, a600: 0x3E7AA6 },
        Accent::Seiji => Ramp { a300: 0xB5DBD5, a400: 0x7FBFB6, a500: 0x549C93, a600: 0x3A7A72 },
        Accent::Matcha => Ramp { a300: 0xB9D8C0, a400: 0x8CBF9B, a500: 0x5F9A72, a600: 0x427857 },
        Accent::Fuji => Ramp { a300: 0xCBC1E7, a400: 0xA99BD6, a500: 0x7F6EB4, a600: 0x5E4E92 },
        Accent::Kohaku => Ramp { a300: 0xEBD3A6, a400: 0xD8A857, a500: 0xB4842F, a600: 0x8E6520 },
        Accent::Nezu => Ramp { a300: 0xC0C8D2, a400: 0x98A5B4, a500: 0x71808F, a600: 0x53616F },
    }
}

/// Packs an `Rgba` (each channel `0.0..=1.0`) back into a `0xRRGGBB` `u32` —
/// `ramp_from_rgb`'s only reason to exist is that `Ramp` stores its steps
/// packed this way (so `palette`'s `Rgba::hex(r.a400)` calls stay unchanged
/// regardless of which kind of `Ramp` produced them).
fn pack_rgb(c: Rgba) -> u32 {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 16) | (g << 8) | b
}

/// Derives a 4-step ramp from a single custom accent color (roadmap item
/// 11's color picker) — there's no hand-tuned `Ramp` for an arbitrary RGB
/// the way every built-in `Accent` has one, so this generates one instead:
/// the picked color sits at `a500` (the ramp's own visual "base," per
/// `ramp()`'s naming), lightened by mixing toward white for the two lighter
/// steps and darkened by mixing toward black for `a600`. Simple linear
/// mixing rather than a real HSL-space adjustment — good enough for a ramp
/// that only ever needs "noticeably lighter/darker," not perceptually
/// uniform steps.
fn ramp_from_rgb(rgb: (u8, u8, u8)) -> Ramp {
    let base = Rgba::from_rgb8(rgb.0, rgb.1, rgb.2);
    Ramp {
        a300: pack_rgb(base.lerp(Rgba::WHITE, 0.55)),
        a400: pack_rgb(base.lerp(Rgba::WHITE, 0.25)),
        a500: pack_rgb(base),
        a600: pack_rgb(base.lerp(Rgba::BLACK, 0.30)),
    }
}

/// One theme's full semantic color set (`colors.css`'s `:root` /
/// `[data-theme="light"]` blocks, with the accent-scope overrides from
/// `accents.css` folded in).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub bg_canvas: Rgba,
    pub bg_base: Rgba,

    pub surface_card: Rgba,
    pub surface_raised: Rgba,
    pub surface_sunken: Rgba,
    pub surface_inset: Rgba,
    pub surface_hover: Rgba,
    pub overlay_scrim: Rgba,

    pub text_strong: Rgba,
    pub text_body: Rgba,
    pub text_muted: Rgba,
    pub text_faint: Rgba,
    pub text_inverse: Rgba,
    pub text_accent: Rgba,
    pub text_seal: Rgba,

    pub border_hairline: Rgba,
    pub border_strong: Rgba,
    pub border_accent: Rgba,
    pub border_focus: Rgba,

    pub accent_solid: Rgba,
    pub accent_solid_hover: Rgba,
    pub accent_quiet: Rgba,
    pub accent_on: Rgba,
    pub seal_solid: Rgba,

    pub status_success: Rgba,
    pub status_warning: Rgba,
    pub status_danger: Rgba,
    pub status_info: Rgba,

    /// Editor syntax-highlighting hues ("Cool Spectrum"). Not part of the
    /// Maho mockup's own token set (its code samples were static,
    /// pre-colored HTML) — these are DevScribe-specific, chosen for mutual
    /// contrast against each other rather than reused from the chrome
    /// tokens above. Reusing `accent_solid`/`status_info`/etc. for this left
    /// `Keyword` and `Type` literally the same color and collapsed several
    /// other kinds together. Deliberately restricted to a blue/teal/green/
    /// amber spectrum (two shades each) for the eight semantic token kinds;
    /// `comment`/`punctuation` stay neutral cool grays since desaturated
    /// chrome for those two is conventional regardless of theme.
    /// Code text no capture claimed (identifiers, plain-text files) —
    /// `text_body`'s value under Maho, split out so a syntax scheme can set
    /// its own foreground without touching the chrome's body text.
    pub syntax_text: Rgba,
    pub syntax_keyword: Rgba,
    pub syntax_type: Rgba,
    pub syntax_function: Rgba,
    pub syntax_macro: Rgba,
    pub syntax_string: Rgba,
    pub syntax_number: Rgba,
    pub syntax_comment: Rgba,
    pub syntax_constant: Rgba,
    pub syntax_attribute: Rgba,
    pub syntax_punctuation: Rgba,

    /// Rainbow bracket-pair colorization (roadmap item 15): one color per
    /// nesting depth, wrapping via `depth % bracket_pair_colors.len()` — see
    /// `devscribe_core::bracket::bracket_depths`. Six hues so the wrap is rare
    /// in ordinary code, chosen to read distinctly from both each other and
    /// the `syntax_*` token colors above rather than reusing any of them.
    pub bracket_pair_colors: [Rgba; 6],

    /// todo-comments.nvim-style keyword badges inside comments, in
    /// `[FIX, TODO, HACK, NOTE]` order — see `editor_canvas::todo_keyword`
    /// for which words map to which slot.
    pub todo_colors: [Rgba; 4],

    /// The editor surface itself: pane background, current-line band,
    /// selection fill and gutter digits. A syntax scheme can restyle these
    /// along with its token colors (Osaka's `Normal`/`CursorLine`/`Visual`/
    /// `LineNr`/`CursorLineNr` groups) without touching the rest of the
    /// chrome, which keeps using `bg_canvas` and friends.
    pub editor_bg: Rgba,
    pub editor_cursor_line: Rgba,
    pub editor_selection: Rgba,
    pub editor_line_number: Rgba,
    pub editor_line_number_active: Rgba,

    /// `ChromeStyle::Neovim`'s tabline: the active tab is a solid block
    /// (Osaka: bold base4 on yellow), the rest a muted one.
    pub tab_active_bg: Rgba,
    pub tab_active_fg: Rgba,
    pub tab_inactive_bg: Rgba,
    pub tab_inactive_fg: Rgba,

    /// `ChromeStyle::Neovim`'s lualine-style status bar: the bar itself,
    /// the inner `b`/`y` sections, and the outer `a`/`z` mode blocks, whose
    /// color follows the editing mode (`mode_fg` is the text on them).
    pub statusline_bg: Rgba,
    pub statusline_section_bg: Rgba,
    pub statusline_fg: Rgba,
    pub mode_normal: Rgba,
    pub mode_insert: Rgba,
    pub mode_visual: Rgba,
    pub mode_fg: Rgba,

    /// Floating popups (completion, hover, signature help, palettes) — set
    /// by `apply_chrome_style`: opaque with a hairline under Maho; rounded,
    /// slightly see-through (`pumblend`) and with a `FloatBorder`-colored
    /// edge under Neovim. `popup_radius` is geometry, not a color, but it
    /// travels with the other two so every popup reads one source.
    pub popup_bg: Rgba,
    pub popup_border: Rgba,
    pub popup_radius: f32,
}

pub const fn palette(mode: ThemeMode, accent: Accent) -> Palette {
    palette_from_ramp(mode, ramp(accent))
}

/// `palette`, but for a custom accent color (roadmap item 11) instead of a
/// built-in `Accent` preset — `custom` overrides `accent` entirely when
/// `Some`, same "the override wins outright, not blended with the preset"
/// relationship `EditorState::set_language`'s override has with a file's
/// real extension.
pub fn palette_custom(mode: ThemeMode, accent: Accent, custom: Option<(u8, u8, u8)>) -> Palette {
    let r = match custom {
        Some(rgb) => ramp_from_rgb(rgb),
        None => ramp(accent),
    };
    palette_from_ramp(mode, r)
}

/// Boosts `p`'s text/border contrast (roadmap item 11's "High Contrast"
/// toggle) — pulls the low-contrast tokens (muted/faint text, hairline/
/// strong/focus borders) most of the way toward `text_strong`, and makes
/// `border_hairline` fully opaque (it's semi-transparent in every built-in
/// palette, which is exactly the kind of low-contrast chrome this toggle is
/// for). Leaves `bg`/`surface`/`accent`/`status`/`syntax` tokens alone —
/// those already carry real hue contrast against each other, unlike text
/// and hairlines, which lean on *opacity* for their hierarchy in the
/// built-in palettes and so are what actually vanishes for low-contrast
/// vision.
pub fn apply_high_contrast(mut p: Palette) -> Palette {
    p.text_muted = p.text_muted.lerp(p.text_strong, 0.55);
    p.text_faint = p.text_faint.lerp(p.text_strong, 0.55);
    p.border_hairline = Rgba { a: 1.0, ..p.border_hairline.lerp(p.text_strong, 0.35) };
    p.border_strong = p.border_strong.lerp(p.text_strong, 0.35);
    p.border_focus = p.border_focus.lerp(p.text_strong, 0.2);
    p.editor_line_number = Rgba { a: 1.0, ..p.editor_line_number.lerp(p.text_strong, 0.45) };
    p
}

const fn palette_from_ramp(mode: ThemeMode, r: Ramp) -> Palette {
    match mode {
        ThemeMode::Dark => Palette {
            bg_canvas: Rgba::hex(0x04060A),
            bg_base: Rgba::hex(0x070A0F),

            surface_card: Rgba::hex(0x0B1017),
            surface_raised: Rgba::hex(0x111823),
            surface_sunken: Rgba::hex(0x04060A),
            surface_inset: Rgba::hex_a(0x0B1017, 0.502),
            surface_hover: Rgba::hex_a(0x182230, 0.059),
            overlay_scrim: Rgba::hex_a(0x04060A, 0.788),

            text_strong: Rgba::hex(0xF5F7FA),
            text_body: Rgba::hex(0xDCE3EB),
            text_muted: Rgba::hex(0x8794A4),
            text_faint: Rgba::hex(0x5A6879),
            text_inverse: Rgba::hex(0x070A0F),
            text_accent: Rgba::hex(r.a300),
            text_seal: Rgba::hex(0xE4714D),

            border_hairline: Rgba::hex_a(0x2E3B4C, 0.6),
            border_strong: Rgba::hex(0x2E3B4C),
            border_accent: Rgba::hex(r.a500),
            border_focus: Rgba::hex(r.a400),

            accent_solid: Rgba::hex(r.a400),
            accent_solid_hover: Rgba::hex(r.a300),
            accent_quiet: Rgba::hex_a(r.a400, 0.12),
            accent_on: Rgba::hex(0x070A0F),
            seal_solid: Rgba::hex(0xCF5533),

            status_success: Rgba::hex(0x6E9E7F),
            status_warning: Rgba::hex(0xC4963F),
            status_danger: Rgba::hex(0xE4714D),
            status_info: Rgba::hex(r.a400),

            syntax_text: Rgba::hex(0xDCE3EB),
            syntax_keyword: Rgba::hex(0x5C9EE6),
            syntax_type: Rgba::hex(0x4FC7B8),
            syntax_function: Rgba::hex(0x82B8F0),
            syntax_macro: Rgba::hex(0x4FD9A0),
            syntax_string: Rgba::hex(0x8FBF6E),
            syntax_number: Rgba::hex(0xE0A25E),
            syntax_comment: Rgba::hex(0x6B7A8F),
            syntax_constant: Rgba::hex(0xE8C46C),
            syntax_attribute: Rgba::hex(0x8AD1C4),
            syntax_punctuation: Rgba::hex(0x9FADBD),

            bracket_pair_colors: [
                Rgba::hex(0xE0A25E),
                Rgba::hex(0x82B8F0),
                Rgba::hex(0x8FBF6E),
                Rgba::hex(0xD98FD9),
                Rgba::hex(0x4FC7B8),
                Rgba::hex(0xE4714D),
            ],

            todo_colors: [
                Rgba::hex(0xE4714D),
                Rgba::hex(r.a400),
                Rgba::hex(0xC4963F),
                Rgba::hex(0x6E9E7F),
            ],

            editor_bg: Rgba::hex(0x04060A),
            editor_cursor_line: Rgba::hex_a(r.a400, 0.08),
            editor_selection: Rgba::hex_a(r.a400, 0.6),
            editor_line_number: Rgba::hex_a(0x8794A4, 0.6),
            editor_line_number_active: Rgba::hex(0xF5F7FA),

            tab_active_bg: Rgba::hex(r.a400),
            tab_active_fg: Rgba::hex(0x070A0F),
            tab_inactive_bg: Rgba::hex(0x111823),
            tab_inactive_fg: Rgba::hex(0x8794A4),

            statusline_bg: Rgba::hex(0x070A0F),
            statusline_section_bg: Rgba::hex(0x111823),
            statusline_fg: Rgba::hex(0x8794A4),
            mode_normal: Rgba::hex(r.a400),
            mode_insert: Rgba::hex(0x6E9E7F),
            mode_visual: Rgba::hex(0xA99BD6),
            mode_fg: Rgba::hex(0x070A0F),

            popup_bg: Rgba::hex(0x070A0F),
            popup_border: Rgba::hex_a(0x2E3B4C, 0.6),
            popup_radius: 4.0,
        },
        ThemeMode::Light => Palette {
            bg_canvas: Rgba::hex(0xE9EDF3),
            bg_base: Rgba::hex(0xF5F7FA),

            surface_card: Rgba::hex(0xFFFFFF),
            surface_raised: Rgba::hex(0xFFFFFF),
            surface_sunken: Rgba::hex(0xE9EDF3),
            surface_inset: Rgba::hex_a(0xE9EDF3, 0.702),
            surface_hover: Rgba::hex_a(0x0B1017, 0.039),
            overlay_scrim: Rgba::hex_a(0x0B1017, 0.651),

            text_strong: Rgba::hex(0x070A0F),
            text_body: Rgba::hex(0x111823),
            text_muted: Rgba::hex(0x5A6879),
            text_faint: Rgba::hex(0x8794A4),
            text_inverse: Rgba::hex(0xF5F7FA),
            text_accent: Rgba::hex(r.a600),
            text_seal: Rgba::hex(0xA84124),

            border_hairline: Rgba::hex_a(0xB4C0CD, 0.502),
            border_strong: Rgba::hex(0x8794A4),
            border_accent: Rgba::hex(r.a500),
            border_focus: Rgba::hex(r.a500),

            accent_solid: Rgba::hex(r.a600),
            accent_solid_hover: Rgba::hex(r.a500),
            accent_quiet: Rgba::hex_a(r.a600, 0.10),
            accent_on: Rgba::hex(0xFFFFFF),
            seal_solid: Rgba::hex(0xCF5533),

            status_success: Rgba::hex(0x4E7D5F),
            status_warning: Rgba::hex(0x9C7326),
            status_danger: Rgba::hex(0xA84124),
            status_info: Rgba::hex(r.a600),

            syntax_text: Rgba::hex(0x111823),
            syntax_keyword: Rgba::hex(0x2A5DB0),
            syntax_type: Rgba::hex(0x1F8880),
            syntax_function: Rgba::hex(0x1E7FB8),
            syntax_macro: Rgba::hex(0x2E8F6B),
            syntax_string: Rgba::hex(0x3F7A3F),
            syntax_number: Rgba::hex(0xAD6420),
            syntax_comment: Rgba::hex(0x647688),
            syntax_constant: Rgba::hex(0x8F6D1C),
            syntax_attribute: Rgba::hex(0x2E7A70),
            syntax_punctuation: Rgba::hex(0x4A5A6E),

            bracket_pair_colors: [
                Rgba::hex(0xAD6420),
                Rgba::hex(0x1E7FB8),
                Rgba::hex(0x3F7A3F),
                Rgba::hex(0xA13FA1),
                Rgba::hex(0x1F8880),
                Rgba::hex(0xA84124),
            ],

            todo_colors: [
                Rgba::hex(0xA84124),
                Rgba::hex(r.a600),
                Rgba::hex(0x9C7326),
                Rgba::hex(0x4E7D5F),
            ],

            editor_bg: Rgba::hex(0xE9EDF3),
            editor_cursor_line: Rgba::hex_a(r.a600, 0.08),
            editor_selection: Rgba::hex_a(r.a600, 0.6),
            editor_line_number: Rgba::hex_a(0x5A6879, 0.6),
            editor_line_number_active: Rgba::hex(0x070A0F),

            tab_active_bg: Rgba::hex(r.a600),
            tab_active_fg: Rgba::hex(0xFFFFFF),
            tab_inactive_bg: Rgba::hex(0xFFFFFF),
            tab_inactive_fg: Rgba::hex(0x5A6879),

            statusline_bg: Rgba::hex(0xF5F7FA),
            statusline_section_bg: Rgba::hex(0xFFFFFF),
            statusline_fg: Rgba::hex(0x5A6879),
            mode_normal: Rgba::hex(r.a600),
            mode_insert: Rgba::hex(0x4E7D5F),
            mode_visual: Rgba::hex(0x5E4E92),
            mode_fg: Rgba::hex(0xFFFFFF),

            popup_bg: Rgba::hex(0xF5F7FA),
            popup_border: Rgba::hex_a(0xB4C0CD, 0.502),
            popup_radius: 4.0,
        },
    }
}

/// The `--text-*` size scale, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontSizes {
    pub micro: f32,
    pub body_sm: f32,
    pub body_md: f32,
    pub body_lg: f32,
    pub subheading: f32,
    pub heading: f32,
    pub title: f32,
    pub display_3: f32,
    pub display_2: f32,
    pub display_1: f32,
}

pub const FONT_SIZES: FontSizes = FontSizes {
    micro: 11.0,
    body_sm: 13.0,
    body_md: 15.0,
    body_lg: 17.0,
    subheading: 18.0,
    heading: 22.0,
    title: 28.0,
    display_3: 36.0,
    display_2: 48.0,
    display_1: 64.0,
};

/// Letter-spacing (`--tracking-*`), in em.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tracking {
    pub display: f32,
    pub normal: f32,
    pub wide: f32,
    pub label: f32,
}

pub const TRACKING: Tracking = Tracking {
    display: -0.04,
    normal: 0.0,
    wide: 0.04,
    label: 0.16,
};

/// The `--space-*` scale, in logical pixels (4px base unit, widening jumps
/// at the top — `tokens/spacing.css`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spacing {
    pub s1: f32,
    pub s2: f32,
    pub s3: f32,
    pub s4: f32,
    pub s5: f32,
    pub s6: f32,
    pub s7: f32,
    pub s8: f32,
    pub s9: f32,
    pub s10: f32,
    pub s11: f32,
    pub s12: f32,
}

pub const SPACING: Spacing = Spacing {
    s1: 2.0,
    s2: 4.0,
    s3: 8.0,
    s4: 12.0,
    s5: 16.0,
    s6: 24.0,
    s7: 32.0,
    s8: 48.0,
    s9: 64.0,
    s10: 96.0,
    s11: 128.0,
    s12: 192.0,
};

/// Geometry constants from `spacing.css`/`radius.css`: soft by default
/// (unlike Axiom HUD's shaved-corner sharpness), plus the control-height
/// steps `density.rs` maps its three tiers onto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub radius_xs: f32,
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
    pub radius_xl: f32,
    pub hairline: f32,
    pub control_h_sm: f32,
    pub control_h: f32,
    pub control_h_lg: f32,
    pub sidebar_w: f32,
}

pub const GEOMETRY: Geometry = Geometry {
    radius_xs: 2.0,
    radius_sm: 3.0,
    radius_md: 6.0,
    radius_lg: 10.0,
    radius_xl: 16.0,
    hairline: 1.0,
    control_h_sm: 30.0,
    control_h: 38.0,
    control_h_lg: 46.0,
    sidebar_w: 272.0,
};

/// A full theme: mode + accent, and the palette they resolve to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub mode: ThemeMode,
    pub accent: Accent,
    pub palette: Palette,
}

impl Theme {
    pub const fn new(mode: ThemeMode, accent: Accent) -> Self {
        Self {
            mode,
            accent,
            palette: palette(mode, accent),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::new(ThemeMode::default(), Accent::default())
    }
}

#[cfg(test)]
#[path = "tests/theme.rs"]
mod tests;
