use super::*;
use crate::theme::{apply_syntax_theme, palette, Accent, SyntaxTheme};

/// Every role `parse_roles` requires, with a distinct value per role so a
/// mapping that reads the wrong one shows up as a wrong color.
fn roles_json(base: u32) -> String {
    const NAMES: [&str; 15] = [
        "primary",
        "on_primary",
        "primary_container",
        "tertiary",
        "error",
        "surface",
        "surface_container_lowest",
        "surface_container_low",
        "surface_container",
        "surface_container_high",
        "surface_container_highest",
        "on_surface",
        "on_surface_variant",
        "outline",
        "outline_variant",
    ];
    let fields: Vec<String> = NAMES
        .iter()
        .enumerate()
        .map(|(i, name)| format!("\"{name}\": \"#{:06x}\"", base + i as u32))
        // Extra roles DMS writes that the mapping doesn't read must not
        // trip the parser.
        .chain(std::iter::once("\"scrim\": \"#000000\"".to_string()))
        .collect();
    format!("{{{}}}", fields.join(","))
}

fn dank16_json() -> String {
    let entries: Vec<String> = (0..16)
        .map(|i| format!("\"color{i}\": {{\"dark\": \"#{:06x}\", \"light\": \"#{:06x}\", \"default\": \"#000000\"}}", 0xA00000 + i, 0x0A0000 + i))
        .collect();
    format!("{{{}}}", entries.join(","))
}

fn sample(mode: &str) -> String {
    format!(
        "{{\"dank16\": {}, \"mode\": \"{mode}\", \"colors\": {{\"dark\": {}, \"light\": {}}}}}",
        dank16_json(),
        roles_json(0x100000),
        roles_json(0x200000),
    )
}

#[test]
fn parses_both_modes_the_active_mode_and_the_terminal_palette() {
    let scheme = parse_dms_colors(&sample("light")).expect("valid sample parses");
    assert_eq!(scheme.mode, ThemeMode::Light);
    assert_eq!(scheme.dark.primary, Rgba::hex(0x100000));
    assert_eq!(scheme.dark.outline_variant, Rgba::hex(0x10000E));
    assert_eq!(scheme.light.primary, Rgba::hex(0x200000));
    assert_eq!(scheme.terminal(ThemeMode::Dark).unwrap()[3], Rgba::hex(0xA00003));
    assert_eq!(scheme.terminal(ThemeMode::Light).unwrap()[15], Rgba::hex(0x0A000F));
}

#[test]
fn unknown_mode_falls_back_to_dark() {
    assert_eq!(parse_dms_colors(&sample("sepia")).unwrap().mode, ThemeMode::Dark);
}

/// DMS rewrites the file in place, so a read can catch it half-written;
/// that and a file missing a role must both read as "no scheme" (the app
/// keeps its previous one) rather than a partially applied palette.
#[test]
fn truncated_or_incomplete_files_are_rejected() {
    let full = sample("dark");
    assert_eq!(parse_dms_colors(&full[..full.len() / 2]), None);
    assert_eq!(parse_dms_colors(&full.replace("\"primary\"", "\"primary_renamed\"")), None);
    assert_eq!(parse_dms_colors(&full.replace("\"#100005\"", "\"not-a-color\"")), None);
    assert_eq!(parse_dms_colors(""), None);
}

/// The chrome works without `dank16`; only the syntax pass needs it.
#[test]
fn missing_terminal_palette_still_parses() {
    let without = sample("dark").replacen(&format!("\"dank16\": {},", dank16_json()), "", 1);
    let scheme = parse_dms_colors(&without).expect("parses without dank16");
    assert_eq!(scheme.terminal(ThemeMode::Dark), None);
}

#[test]
fn per_mode_terminal_entry_falls_back_to_default() {
    let json = sample("dark").replace("\"dark\": \"#a00007\", ", "");
    let scheme = parse_dms_colors(&json).unwrap();
    assert_eq!(scheme.terminal(ThemeMode::Dark).unwrap()[7], Rgba::hex(0x000000));
}

#[test]
fn hex_parsing_accepts_an_optional_hash_and_only_six_digits() {
    assert_eq!(parse_hex("#b6c7ed"), Some(Rgba::hex(0xB6C7ED)));
    assert_eq!(parse_hex("b6c7ed"), Some(Rgba::hex(0xB6C7ED)));
    assert_eq!(parse_hex("#fff"), None);
    assert_eq!(parse_hex("#b6c7edff"), None);
    assert_eq!(parse_hex("#zzzzzz"), None);
}

#[test]
fn chrome_and_editor_surface_follow_the_material_roles() {
    let scheme = parse_dms_colors(&sample("dark")).unwrap();
    let r = scheme.roles(ThemeMode::Dark);
    // Osaka first, the way `active_palette` orders it: the wallpaper pass
    // must win over the syntax theme's editor background and tab colors.
    let base = apply_syntax_theme(palette(ThemeMode::Dark, Accent::Tsuki), ThemeMode::Dark, SyntaxTheme::SolarizedOsaka);
    let p = apply_wallpaper(base, r, ThemeMode::Dark);

    assert_eq!(p.accent_solid, r.primary);
    assert_eq!(p.accent_on, r.on_primary);
    assert_eq!(p.logo_left, r.primary);
    assert_eq!(p.logo_right, r.tertiary);
    assert_eq!(p.text_strong, r.on_surface);
    assert_eq!(p.text_muted, r.on_surface_variant);
    assert_eq!(p.editor_bg, r.surface);
    assert_eq!(p.editor_selection, r.primary_container);
    assert_eq!(p.tab_active_bg, r.primary);
    assert_eq!(p.status_danger, r.error);
    assert_eq!(p.border_hairline, Rgba { a: 0.6, ..r.outline_variant });
    // Code colors are the syntax theme's business unless the syntax pass runs.
    assert_eq!(p.syntax_keyword, base.syntax_keyword);
    assert_eq!(p.syntax_string, base.syntax_string);
    // Semantic statuses without a Material counterpart stay put.
    assert_eq!(p.status_success, base.status_success);
}

/// Maho's layering: dark canvases are the darkest layer, light cards the
/// brightest — the mapping must pick different roles per mode to keep that.
#[test]
fn surface_layering_differs_per_mode() {
    let scheme = parse_dms_colors(&sample("dark")).unwrap();
    let base = palette(ThemeMode::Dark, Accent::Tsuki);

    let d = apply_wallpaper(base, &scheme.dark, ThemeMode::Dark);
    assert_eq!(d.bg_canvas, scheme.dark.surface);
    assert_eq!(d.surface_card, scheme.dark.surface_container);

    let l = apply_wallpaper(base, &scheme.light, ThemeMode::Light);
    assert_eq!(l.bg_canvas, scheme.light.surface_container);
    assert_eq!(l.surface_card, scheme.light.surface_container_lowest);
}

#[test]
fn syntax_pass_reads_the_terminal_palette() {
    let scheme = parse_dms_colors(&sample("dark")).unwrap();
    let r = scheme.roles(ThemeMode::Dark);
    let t = scheme.terminal(ThemeMode::Dark).unwrap();
    let p = apply_wallpaper_syntax(palette(ThemeMode::Dark, Accent::Tsuki), r, t);

    assert_eq!(p.syntax_string, t[2]);
    assert_eq!(p.syntax_type, t[3]);
    assert_eq!(p.syntax_function, t[4]);
    assert_eq!(p.syntax_macro, t[1]);
    assert_eq!(p.syntax_keyword, r.tertiary);
    assert_eq!(p.syntax_text, r.on_surface);
    assert_eq!(p.syntax_comment, r.outline);
}

/// The real file on this machine, when there is one — a guard against the
/// fixture above drifting from what DMS actually writes. Skips silently
/// elsewhere (CI, machines without DMS).
#[test]
fn the_installed_dms_file_parses_when_present() {
    let Some(path) = dms_colors_path().filter(|p| p.exists()) else {
        return;
    };
    let scheme = load(&path).expect("the real dms-colors.json should parse");
    assert!(scheme.terminal_dark.is_some() && scheme.terminal_light.is_some());
}

/// The overview ruler paints its strip with `surface_sunken` and its
/// viewport band with `surface_hover` at 90% opacity. With the wallpaper
/// mapping those once came out as a black strip with a near-white band —
/// a second scrollbar beside the real one. The strip must match the editor
/// and the band must be a surface tone, in both modes. Checked against the
/// real DMS file too when one is installed, since the fixture's colors are
/// arbitrary.
#[test]
fn overview_ruler_tokens_blend_with_the_editor() {
    let mut schemes = vec![parse_dms_colors(&sample("dark")).unwrap()];
    if let Some(real) = dms_colors_path().and_then(|p| load(&p)) {
        schemes.push(real);
    }
    let luminance = |c: Rgba| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    for scheme in schemes {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let r = scheme.roles(mode);
            let p = apply_wallpaper(palette(mode, Accent::Tsuki), r, mode);
            assert_eq!(p.surface_sunken, p.editor_bg, "{mode}: ruler strip must match the editor");
            let band = Rgba { a: 1.0, ..p.surface_hover };
            assert_eq!(band, r.surface_container_highest, "{mode}: band is a surface tone");
            assert_ne!(band, r.on_surface);
        }
    }
    // On a real scheme, the band must sit near the editor's own brightness,
    // nowhere near the text's (the fixture's colors aren't perceptual).
    if let Some(real) = dms_colors_path().and_then(|p| load(&p)) {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let r = real.roles(mode);
            let band = luminance(r.surface_container_highest) - luminance(r.surface);
            let text = luminance(r.on_surface) - luminance(r.surface);
            assert!(band.abs() < text.abs() / 3.0, "{mode}: band contrast {band} vs text {text}");
        }
    }
}
