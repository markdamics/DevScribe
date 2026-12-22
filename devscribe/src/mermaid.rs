//! Mermaid diagrams: a ```` ```mermaid ```` fence in the Markdown preview
//! renders as the diagram instead of its source. Rendering is pure Rust
//! (`mermaid-rs-renderer`): no browser, no Node, nothing sent anywhere. It
//! takes about a tenth of a millisecond per diagram, so the preview renders
//! them while it builds its view, through a cache keyed by source, colors
//! and zoom. The one slow step is the renderer's first text measurement,
//! which loads the system font list (a few hundred ms). `warm_up` does that
//! on a background thread as soon as a document with a diagram is parsed.
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, Once};

use devscribe_core::theme::{Palette, Rgba};
use iced::widget::svg;
use mermaid_rs_renderer::{LayoutConfig, RenderOptions, Theme};

/// Whether a fence's info string (` ```mermaid `, ` ```Mermaid title=x `)
/// names a Mermaid diagram.
pub fn is_mermaid_fence(info: Option<&str>) -> bool {
    info.and_then(|i| i.split_whitespace().next()).is_some_and(|w| w.eq_ignore_ascii_case("mermaid"))
}

/// Whether Markdown `source` likely has a Mermaid fence. A cheap text scan
/// for `warm_up`; the preview itself goes by the parsed fences.
pub fn has_mermaid_fence(source: &str) -> bool {
    source.lines().any(|line| {
        let line = line.trim_start();
        let rest = line.trim_start_matches('`');
        let rest = if rest.len() == line.len() { line.trim_start_matches('~') } else { rest };
        line.len() - rest.len() >= 3 && is_mermaid_fence(Some(rest))
    })
}

/// A rendered diagram: SVG markup and its natural size in pixels.
#[derive(Debug, Clone)]
pub struct Diagram {
    pub svg: String,
    pub width: f32,
    pub height: f32,
}

/// Renders `code` with `theme`. `Err` carries the parser's message. A
/// panic inside the renderer (it's young, and the input is whatever the
/// user is halfway through typing) becomes an error too, rather than
/// taking the whole window down from inside `view`.
pub fn render(code: &str, theme: Theme) -> Result<Diagram, String> {
    let options = RenderOptions { theme, layout: LayoutConfig::default() };
    let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mermaid_rs_renderer::render_strict(code, options)));
    let svg = match rendered {
        Ok(Ok(svg)) => svg,
        Ok(Err(err)) => return Err(err.to_string()),
        Err(_) => return Err("the diagram renderer failed on this input".to_owned()),
    };
    let (width, height) = svg_size(&svg).ok_or_else(|| "the diagram renderer produced no size".to_owned())?;
    Ok(Diagram { svg, width, height })
}

/// `svg`'s root element: its byte range in `svg`.
fn root_tag(svg: &str) -> Option<std::ops::Range<usize>> {
    let start = svg.find("<svg")?;
    Some(start..start + svg[start..].find('>')?)
}

/// The value of attribute `name` in the element `tag`.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let marker = format!(" {name}=\"");
    let from = tag.find(&marker)? + marker.len();
    Some(&tag[from..from + tag[from..].find('"')?])
}

/// `svg`'s natural size: its `viewBox`, which every diagram type sets
/// (some give `width="100%"` and no height), else plain `width`/`height`.
fn svg_size(svg: &str) -> Option<(f32, f32)> {
    let tag = &svg[root_tag(svg)?];
    let positive = |v: f32| v.is_finite() && v > 0.0;
    if let Some(view_box) = attr(tag, "viewBox") {
        let nums: Vec<f32> = view_box.split([' ', ',']).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
        if let [_, _, w, h] = nums[..]
            && positive(w)
            && positive(h)
        {
            return Some((w, h));
        }
    }
    let px = |name| attr(tag, name)?.parse::<f32>().ok().filter(|v| positive(*v));
    Some((px("width")?, px("height")?))
}

/// `diagram`'s SVG with an explicit root `width`/`height` of its natural
/// size times `scale`. The `viewBox` stays the same, so the drawing scales
/// to fill the new size. This is how the preview's zoom reaches the
/// diagram: iced lays an SVG out at its declared size, never larger.
pub fn scaled(diagram: &Diagram, scale: f32) -> String {
    let Some(range) = root_tag(&diagram.svg) else { return diagram.svg.clone() };
    let mut tag = diagram.svg[range.clone()].to_owned();
    for name in ["width", "height"] {
        if let Some(value) = attr(&tag, name) {
            tag = tag.replacen(&format!(" {name}=\"{value}\""), "", 1);
        }
    }
    let tag = tag.replacen("<svg", &format!("<svg width=\"{}\" height=\"{}\"", diagram.width * scale, diagram.height * scale), 1);
    format!("{}{}{}", &diagram.svg[..range.start], tag, &diagram.svg[range.end..])
}

fn mix(top: Rgba, amount: f32, base: Rgba) -> Rgba {
    let a = amount.clamp(0.0, 1.0);
    Rgba { r: top.r * a + base.r * (1.0 - a), g: top.g * a + base.g * (1.0 - a), b: top.b * a + base.b * (1.0 - a), a: 1.0 }
}

/// `#rrggbb`, with any translucency flattened over `base`.
fn hex(c: Rgba, base: Rgba) -> String {
    let c = mix(Rgba { a: 1.0, ..c }, c.a, base);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

fn is_dark(p: Palette) -> bool {
    let c = p.bg_canvas;
    0.299 * c.r + 0.587 * c.g + 0.114 * c.b < 0.5
}

/// Mermaid colors from the app's `Palette`, so a diagram sits in the
/// preview like the rest of the page: the code-block background behind it,
/// accent-tinted nodes, body-colored text and muted lines. Git graph
/// branch colors keep the renderer's own dark or light set.
pub fn theme(p: Palette, block_bg: Rgba) -> Theme {
    let dark = is_dark(p);
    let mut t = if dark { Theme::dark() } else { Theme::modern() };
    let bg = block_bg;
    let h = |c: Rgba| hex(c, bg);
    let node = h(mix(p.accent_solid, if dark { 0.18 } else { 0.10 }, bg));
    let node_border = h(mix(p.accent_solid, 0.65, bg));
    let secondary = h(mix(p.text_body, 0.12, bg));

    t.font_family = Theme::modern().font_family;
    t.font_size = 14.0;
    t.background = h(bg);
    t.primary_color = node.clone();
    t.primary_text_color = h(p.text_strong);
    t.primary_border_color = node_border.clone();
    t.line_color = h(p.text_muted);
    t.secondary_color = secondary.clone();
    t.tertiary_color = h(mix(p.text_body, 0.04, bg));
    t.edge_label_background = h(bg);
    t.cluster_background = h(mix(p.text_body, 0.05, bg));
    t.cluster_border = h(p.border_strong);
    t.sequence_actor_fill = node;
    t.sequence_actor_border = node_border.clone();
    t.sequence_actor_line = h(p.text_muted);
    t.sequence_note_fill = h(mix(p.status_warning, 0.16, bg));
    t.sequence_note_border = h(mix(p.status_warning, 0.6, bg));
    t.sequence_activation_fill = secondary;
    t.sequence_activation_border = node_border;
    t.text_color = h(p.text_body);
    // Pie slices: the bracket-pair hues (six picked to tell apart), then
    // the accent and status colors, softened toward the background so the
    // percentage labels (body text) stay readable on them.
    let series = p.bracket_pair_colors.into_iter().chain([
        p.accent_solid,
        p.status_success,
        p.status_warning,
        p.status_danger,
        p.status_info,
        p.syntax_string,
    ]);
    for (slot, c) in t.pie_colors.iter_mut().zip(series) {
        *slot = h(mix(c, if dark { 0.62 } else { 0.5 }, bg));
    }
    t.pie_opacity = 1.0;
    t.pie_title_text_color = h(p.text_strong);
    t.pie_section_text_color = h(p.text_strong);
    t.pie_legend_text_color = h(p.text_body);
    t.pie_stroke_color = h(bg);
    t.pie_outer_stroke_color = h(p.border_strong);
    t
}

/// What the preview shows for one fence: the diagram, or why it couldn't.
#[derive(Debug, Clone)]
pub enum Preview {
    Diagram { handle: svg::Handle, width: f32 },
    Error(String),
}

type CacheKey = (String, u64, u32);

static CACHE: Mutex<Option<HashMap<CacheKey, Preview>>> = Mutex::new(None);
/// More than any one document needs, so scrolling never re-renders; the
/// overflow is mostly intermediate sources from typing in a diagram.
const CACHE_LIMIT: usize = 96;

/// The preview's diagram for `code` in `p`'s colors over `block_bg`, at
/// `scale` (preview zoom times text scale). Cached, so a frame that
/// changes nothing renders nothing.
pub fn preview(code: &str, p: Palette, block_bg: Rgba, scale: f32) -> Preview {
    let theme = theme(p, block_bg);
    let theme_key = {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        format!("{theme:?}").hash(&mut hasher);
        hasher.finish()
    };
    let key = (code.to_owned(), theme_key, scale.to_bits());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    let preview = match render(code, theme) {
        Ok(diagram) => Preview::Diagram {
            handle: svg::Handle::from_memory(scaled(&diagram, scale).into_bytes()),
            width: diagram.width * scale,
        },
        Err(err) => Preview::Error(err),
    };
    if cache.len() >= CACHE_LIMIT {
        cache.clear();
    }
    cache.insert(key, preview.clone());
    preview
}

/// Loads the renderer's font list on a background thread, once per run,
/// so the first diagram doesn't stall the preview while it does.
pub fn warm_up() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("mermaid-warm-up".into()).spawn(|| {
            let _ = render("flowchart LR\n  A --> B", Theme::modern());
        });
    });
}

/// A diagram for a standalone HTML export: light colors on white (the
/// export's printable default), as an `<img>` with the SVG inlined as a
/// data URI. Each diagram stays self-contained that way: inline `<svg>`s
/// would share their marker ids across the page.
pub fn export_img(code: &str) -> Option<String> {
    use base64::Engine as _;
    let diagram = render(code, Theme::modern()).ok()?;
    let data = base64::engine::general_purpose::STANDARD.encode(diagram.svg.as_bytes());
    Some(format!(
        "<p class=\"mermaid\"><img alt=\"Mermaid diagram\" width=\"{}\" src=\"data:image/svg+xml;base64,{data}\"></p>\n",
        diagram.width.round()
    ))
}

#[cfg(test)]
#[path = "tests/mermaid.rs"]
mod tests;
