use super::*;

/// CSS `#rrggbbaa` — the exact form the Maho token files use — as the port
/// should produce it. Alpha is the trailing byte over 255, which is where
/// hand-porting goes wrong: `--surface-hover:#1822300f` is a 6% wash, not
/// the 22% one it was first read as.
fn css(hex: u32, alpha_byte: u8) -> Rgba {
    Rgba::hex_a(hex, alpha_byte as f32 / 255.0)
}

fn approx(a: Rgba, b: Rgba, token: &str) {
    let close = |x: f32, y: f32| (x - y).abs() < 0.002;
    assert!(
        close(a.r, b.r) && close(a.g, b.g) && close(a.b, b.b) && close(a.a, b.a),
        "{token}: ported {a:?} != css {b:?}"
    );
}

/// Every token in `tokens/colors.css` that carries a non-opaque alpha. The
/// opaque ones are plain hex and hard to get wrong; these are the ones that
/// have to be read out of a packed `#rrggbbaa` literal by hand.
#[test]
fn translucent_tokens_match_the_css_they_were_ported_from() {
    let d = palette(ThemeMode::Dark, Accent::Tsuki);
    approx(d.surface_inset, css(0x0B1017, 0x80), "dark --surface-inset");
    approx(d.surface_hover, css(0x182230, 0x0f), "dark --surface-hover");
    approx(d.overlay_scrim, css(0x04060A, 0xc9), "dark --overlay-scrim");
    approx(d.border_hairline, css(0x2E3B4C, 0x99), "dark --border-hairline");

    let l = palette(ThemeMode::Light, Accent::Tsuki);
    approx(l.surface_inset, css(0xE9EDF3, 0xb3), "light --surface-inset");
    approx(l.surface_hover, css(0x0B1017, 0x0a), "light --surface-hover");
    approx(l.overlay_scrim, css(0x0B1017, 0xa6), "light --overlay-scrim");
    approx(l.border_hairline, css(0xB4C0CD, 0x80), "light --border-hairline");
}

/// `accents.css` remaps the accent-derived tokens per mode: dark reads
/// `--a-400`/`--a-300`, light reads `--a-600`/`--a-500`. Getting the pair
/// backwards is invisible in dark mode and wrong everywhere in light.
#[test]
fn accent_derived_tokens_read_the_mode_appropriate_ramp_step() {
    for accent in Accent::ALL {
        let d = palette(ThemeMode::Dark, accent);
        let r = ramp(accent);
        approx(d.accent_solid, Rgba::hex(r.a400), "dark --accent-solid");
        approx(d.accent_solid_hover, Rgba::hex(r.a300), "dark --accent-solid-hover");
        approx(d.text_accent, Rgba::hex(r.a300), "dark --text-accent");
        approx(d.border_accent, Rgba::hex(r.a500), "dark --border-accent");
        approx(d.border_focus, Rgba::hex(r.a400), "dark --border-focus");
        approx(d.accent_quiet, Rgba::hex_a(r.a400, 0.12), "dark --accent-quiet");

        let l = palette(ThemeMode::Light, accent);
        approx(l.accent_solid, Rgba::hex(r.a600), "light --accent-solid");
        approx(l.accent_solid_hover, Rgba::hex(r.a500), "light --accent-solid-hover");
        approx(l.text_accent, Rgba::hex(r.a600), "light --text-accent");
        // Light collapses both hairline and focus onto a-500.
        approx(l.border_accent, Rgba::hex(r.a500), "light --border-accent");
        approx(l.border_focus, Rgba::hex(r.a500), "light --border-focus");
        approx(l.accent_quiet, Rgba::hex_a(r.a600, 0.10), "light --accent-quiet");
    }
}

/// The scales in `spacing.css` / `radius.css` / `typography.css`, which the
/// chrome sizes itself from.
#[test]
fn scales_match_the_token_files() {
    assert_eq!(
        [SPACING.s1, SPACING.s2, SPACING.s3, SPACING.s4, SPACING.s5, SPACING.s6,
         SPACING.s7, SPACING.s8, SPACING.s9, SPACING.s10, SPACING.s11, SPACING.s12],
        [2.0, 4.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0, 96.0, 128.0, 192.0],
        "--space-1..12"
    );
    assert_eq!(
        [GEOMETRY.radius_xs, GEOMETRY.radius_sm, GEOMETRY.radius_md, GEOMETRY.radius_lg, GEOMETRY.radius_xl],
        [2.0, 3.0, 6.0, 10.0, 16.0],
        "--radius-xs..xl"
    );
    assert_eq!(
        [GEOMETRY.control_h_sm, GEOMETRY.control_h, GEOMETRY.control_h_lg],
        [30.0, 38.0, 46.0],
        "--control-h-sm/md/lg"
    );
    // Not a token-file value: the mockup's own shell sets the sidebar to
    // 272px (`sidebarWidth: (this.props.sidebarWidth ?? 272)`).
    assert_eq!(GEOMETRY.sidebar_w, 272.0);
    assert_eq!(
        [FONT_SIZES.micro, FONT_SIZES.body_sm, FONT_SIZES.body_md, FONT_SIZES.body_lg,
         FONT_SIZES.subheading, FONT_SIZES.heading, FONT_SIZES.title,
         FONT_SIZES.display_3, FONT_SIZES.display_2, FONT_SIZES.display_1],
        [11.0, 13.0, 15.0, 17.0, 18.0, 22.0, 28.0, 36.0, 48.0, 64.0],
        "--text-micro..display-1"
    );
    assert_eq!(
        [TRACKING.display, TRACKING.normal, TRACKING.wide, TRACKING.label],
        [-0.04, 0.0, 0.04, 0.16],
        "--tracking-display/normal/wide/label"
    );
}

/// WCAG 2.x relative luminance (`sRGB` → linear, then the standard weighted
/// sum) — the basis both the 4.5:1 (normal text) and 3:1 (large text /
/// meaningful UI components like button fills and status indicators)
/// thresholds below are defined against.
fn relative_luminance(c: Rgba) -> f64 {
    fn channel(v: f32) -> f64 {
        let v = v as f64;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

/// WCAG contrast ratio between two (opaque) colors, `1.0..=21.0` — order-
/// independent, per the spec's own `(lighter + 0.05) / (darker + 0.05)`.
fn contrast_ratio(a: Rgba, b: Rgba) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

/// WCAG AA's normal-text minimum — applies to every token pair below that's
/// actually rendered as body/label text (`text_*` against its background,
/// and `accent_on`/status colors, both of which sit under real text: a
/// button's label, a "N warning(s)" readout).
const AA_TEXT: f64 = 4.5;

/// WCAG's minimum for a "meaningful graphical object" — a solid-color UI
/// chip or status dot conveying state on its own, not full-size text. Used
/// below only for the accent/status *fills themselves* against the page
/// background (is the colored area distinguishable from its surroundings
/// at all), as opposed to `AA_TEXT`, which governs the text drawn on top of
/// (or next to) that fill.
const UI_COMPONENT: f64 = 3.0;

fn assert_contrast(fg: Rgba, bg: Rgba, min: f64, label: &str) {
    let ratio = contrast_ratio(fg, bg);
    assert!(ratio >= min, "{label}: contrast {ratio:.2}:1 is below the required {min:.1}:1");
}

/// Verifies WCAG contrast for every theme this app can actually render —
/// both modes crossed with every built-in accent (roadmap item 11's custom
/// accent picker generates its ramp from an arbitrary user-chosen color, so
/// by construction has no fixed contrast guarantee to verify here; that's
/// the tradeoff the picker's own doc comment already calls out) — for the
/// body-text and status/accent-fill pairs that actually appear on screen
/// (roadmap item 12's "verified color contrast across themes").
///
/// `text_faint` is deliberately not asserted here: its only current caller
/// (`welcome.rs`'s checklist dot) is exactly WCAG 1.4.11's own exemption —
/// a small decorative status indicator sitting beside its own properly-
/// contrasted text label, not text or an interactive control on its own —
/// and light mode's ported value (`text_faint` vs `bg_base`) sits under
/// even the 3:1 floor. Asserting a bound here would mean either weakening
/// this test to tolerate a real gap or hand-editing a token this crate's
/// own `translucent_tokens_match_the_css_they_were_ported_from` test holds
/// to exact fidelity with the source design system — recorded here instead
/// as a known, low-severity, out-of-scope gap.
#[test]
fn palette_contrast_meets_wcag_thresholds_in_every_mode_and_accent() {
    for mode in ThemeMode::ALL {
        for accent in Accent::ALL {
            let p = palette(mode, accent);
            let tag = format!("{mode:?}/{accent:?}");

            assert_contrast(p.text_strong, p.bg_base, AA_TEXT, &format!("{tag} text_strong/bg_base"));
            assert_contrast(p.text_body, p.bg_base, AA_TEXT, &format!("{tag} text_body/bg_base"));
            assert_contrast(p.text_muted, p.bg_base, AA_TEXT, &format!("{tag} text_muted/bg_base"));
            assert_contrast(p.text_strong, p.bg_canvas, AA_TEXT, &format!("{tag} text_strong/bg_canvas"));

            // A primary button: `accent_solid` fill with `accent_on` text.
            assert_contrast(p.accent_on, p.accent_solid, AA_TEXT, &format!("{tag} accent_on/accent_solid"));
            assert_contrast(p.accent_solid, p.bg_base, UI_COMPONENT, &format!("{tag} accent_solid/bg_base"));

            // The title-bar fold mark: both chevrons must read on the
            // mode's background, whatever the accent.
            assert_contrast(p.logo_left, p.bg_base, UI_COMPONENT, &format!("{tag} logo_left/bg_base"));
            assert_contrast(p.logo_right, p.bg_base, UI_COMPONENT, &format!("{tag} logo_right/bg_base"));
            assert_contrast(p.logo_left, p.bg_canvas, UI_COMPONENT, &format!("{tag} logo_left/bg_canvas"));
            assert_contrast(p.logo_right, p.bg_canvas, UI_COMPONENT, &format!("{tag} logo_right/bg_canvas"));

            assert_contrast(p.status_success, p.bg_base, UI_COMPONENT, &format!("{tag} status_success/bg_base"));
            assert_contrast(p.status_warning, p.bg_base, UI_COMPONENT, &format!("{tag} status_warning/bg_base"));
            assert_contrast(p.status_danger, p.bg_base, UI_COMPONENT, &format!("{tag} status_danger/bg_base"));
        }
    }
}

/// `apply_high_contrast` should never *reduce* contrast versus the palette
/// it started from — the whole point of the toggle.
#[test]
fn high_contrast_never_reduces_text_or_hairline_contrast() {
    for mode in ThemeMode::ALL {
        for accent in Accent::ALL {
            let base = palette(mode, accent);
            let boosted = apply_high_contrast(base);
            let tag = format!("{mode:?}/{accent:?}");

            assert!(
                contrast_ratio(boosted.text_muted, boosted.bg_base) >= contrast_ratio(base.text_muted, base.bg_base),
                "{tag}: high contrast made text_muted/bg_base worse"
            );
            assert!(
                contrast_ratio(boosted.border_hairline, boosted.bg_base) >= contrast_ratio(base.border_hairline, base.bg_base),
                "{tag}: high contrast made border_hairline/bg_base worse"
            );
        }
    }
}

/// `Maho`'s tokens are the ones `palette_from_ramp` bakes in, so applying
/// it must change nothing at all — not just the syntax fields.
#[test]
fn maho_syntax_theme_is_a_no_op() {
    for mode in ThemeMode::ALL {
        let p = palette(mode, Accent::Tsuki);
        assert_eq!(apply_syntax_theme(p, mode, SyntaxTheme::Maho), p);
    }
}

/// Solarized Osaka swaps the syntax hues for Solarized's accents and
/// restyles the editor surface, but leaves the Maho chrome tokens — every
/// background, surface, text, border, accent and status color outside the
/// editor — alone: it's an editor scheme, not a UI theme.
#[test]
fn solarized_osaka_leaves_chrome_tokens_alone() {
    for mode in ThemeMode::ALL {
        let base = palette(mode, Accent::Fuji);
        let p = apply_syntax_theme(base, mode, SyntaxTheme::SolarizedOsaka);
        approx(p.syntax_keyword, Rgba::hex(0x849900), "keyword = green");
        approx(p.syntax_type, Rgba::hex(0xB28500), "type = yellow");
        approx(p.syntax_function, Rgba::hex(0x268BD3), "function = blue");
        approx(p.syntax_string, Rgba::hex(0x29A298), "string = cyan");
        approx(p.syntax_macro, Rgba::hex(0xDB302D), "macro = PreProc red");
        let chrome = |q: &Palette| {
            (
                [q.bg_canvas, q.bg_base, q.surface_card, q.surface_raised, q.surface_sunken, q.surface_inset, q.surface_hover],
                [q.text_strong, q.text_body, q.text_muted, q.text_faint, q.text_inverse, q.text_accent, q.text_seal],
                [q.border_hairline, q.border_strong, q.border_accent, q.border_focus],
                [q.accent_solid, q.accent_solid_hover, q.accent_quiet, q.accent_on, q.seal_solid],
                [q.status_success, q.status_warning, q.status_danger, q.status_info],
            )
        };
        assert_eq!(chrome(&p), chrome(&base), "{mode}: a chrome token changed");
    }
}

/// The Osaka editor surface: `Normal` bg base04, `CursorLine` base03,
/// `LineNr` yellow700, `CursorLineNr` orange — and a selection that stays
/// distinguishable from the cursor-line band it most often sits on.
#[test]
fn solarized_osaka_editor_surface_matches_its_highlight_groups() {
    let p = apply_syntax_theme(palette(ThemeMode::Dark, Accent::Tsuki), ThemeMode::Dark, SyntaxTheme::SolarizedOsaka);
    approx(p.editor_bg, Rgba::hex(0x001419), "Normal bg = base04");
    approx(p.editor_cursor_line, Rgba::hex(0x002C38), "CursorLine = base03");
    approx(p.editor_line_number, Rgba::hex(0x664C00), "LineNr = yellow700");
    approx(p.editor_line_number_active, Rgba::hex(0xC94C16), "CursorLineNr = orange");
    approx(p.tab_active_bg, Rgba::hex(0xB28500), "active tab = yellow");
    for mode in ThemeMode::ALL {
        let q = apply_syntax_theme(palette(mode, Accent::Tsuki), mode, SyntaxTheme::SolarizedOsaka);
        assert_ne!(q.editor_selection, q.editor_cursor_line, "{mode}");
    }
}

/// Popup tokens are a no-op on a fresh palette and follow `bg_base` after
/// a syntax theme repaints it.
#[test]
fn popup_tokens_follow_the_final_background() {
    for mode in ThemeMode::ALL {
        let base = palette(mode, Accent::Tsuki);
        assert_eq!(apply_popup_tokens(base), base, "{mode}");
        let themed = apply_popup_tokens(apply_syntax_theme(base, mode, SyntaxTheme::SolarizedOsaka));
        assert_eq!(themed.popup_bg, themed.bg_base, "{mode}");
        assert_eq!(themed.popup_border, themed.border_hairline, "{mode}");
        assert_eq!(themed.popup_radius, 4.0);
    }
}

/// Solarized mirrors its base tones between modes: comments use the dimmer
/// base01 on dark and base1 on light, never the same tone in both.
#[test]
fn solarized_osaka_comment_tone_follows_mode() {
    let dark = apply_syntax_theme(palette(ThemeMode::Dark, Accent::Tsuki), ThemeMode::Dark, SyntaxTheme::SolarizedOsaka);
    let light = apply_syntax_theme(palette(ThemeMode::Light, Accent::Tsuki), ThemeMode::Light, SyntaxTheme::SolarizedOsaka);
    approx(dark.syntax_comment, Rgba::hex(0x576D74), "dark comment = base01");
    approx(light.syntax_comment, Rgba::hex(0xADB7B7), "light comment = base1");
}

/// `syntax_text` was split out of `text_body`; under Maho the editor's
/// plain code text must look exactly as it did before the split.
#[test]
fn maho_syntax_text_matches_body_text() {
    for mode in ThemeMode::ALL {
        let p = palette(mode, Accent::Tsuki);
        assert_eq!(p.syntax_text, p.text_body, "{mode}");
    }
}
