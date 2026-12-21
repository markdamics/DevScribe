//! Project-wide text search: results grouped by file, each match line
//! shown plain with the matched term itself highlighted, plus a stats
//! line. Naive (re-scans every file in the sidebar tree) — see
//! `devscribe_core::search` for why that's an acceptable starting point.
//! Debounced and backgrounded, VSCode-style: typing schedules a search a
//! short pause later (`state::SEARCH_DEBOUNCE_DELAY`) rather than running
//! one per keystroke or waiting on Enter, and it runs on its own thread
//! (`state::start_search`) so it can never freeze this UI, no matter how
//! slow the underlying file reads turn out to be.
//!
//! Deliberately *not* syntax-colored (an earlier version ran the full
//! syntax highlighter once per matching file) — that was real, uncapped
//! CPU cost that scaled with how many files a broad query touched, capable
//! of making a single search hang the UI thread on a large project. See
//! `docs/differences-and-roadmap.md`'s search bug-fix writeup.
use devscribe_core::search::Matcher;
use devscribe_core::theme::{Palette, Rgba};
use iced::font::Weight;
use iced::widget::{button, column, container, row, scrollable, text};
use iced::{Alignment, Color, Element, Length, Padding};
use std::path::Path;

use crate::color::color;
use crate::fonts;
use crate::state::{self, Message, ReplaceScope, SearchMsg, SearchResult, State};
use crate::widgets;

/// How much of a long replacement the preview shows.
const MAX_REPLACEMENT_PREVIEW: usize = 160;

/// The query with its options, then the replace and file-filter rows while
/// they're open.
fn controls(state: &State, p: Palette) -> Element<'static, Message> {
    let panel = &state.search;
    let options = panel.filters.options;
    let msg = |m: SearchMsg| Some(Message::Search(m));
    let filtering = !panel.filters.include.trim().is_empty() || !panel.filters.exclude.trim().is_empty();
    let tip = |content: Element<'static, Message>, label: &'static str| widgets::tooltip(content, label, p);

    let query = widgets::field("Search project files\u{2026}", &state.search_query, Message::SearchQueryChanged, p)
        .id(state::search_query_id())
        .size(crate::text_scale::px(15.0))
        .padding([8.0, 12.0])
        .on_submit(Message::SearchSubmit);
    let mut rows = column![
        row![
            query,
            tip(widgets::chip("Aa", msg(SearchMsg::ToggleCase), options.match_case, p), "Match case"),
            tip(widgets::chip("\"ab\"", msg(SearchMsg::ToggleWholeWord), options.whole_word, p), "Whole word"),
            tip(widgets::chip(".*", msg(SearchMsg::ToggleRegex), options.regex, p), "Regular expression"),
            tip(
                widgets::chip("Files\u{2026}", msg(SearchMsg::ToggleFilters), panel.filters_open || filtering, p),
                "Search only some files"
            ),
            tip(widgets::chip("Replace", msg(SearchMsg::ToggleReplace), panel.replace_open, p), "Replace what's found"),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center)
    ]
    .spacing(8.0);

    if panel.replace_open {
        let shown = shown_results(state).len();
        let label = match shown {
            0 => "Replace all".to_string(),
            state::MAX_SEARCH_RESULTS => format!("Replace these {shown}"),
            _ => format!("Replace all {shown}"),
        };
        let hint = if options.regex { "Replace with\u{2026} ($1 for the first group)" } else { "Replace with\u{2026}" };
        rows = rows.push(
            row![
                widgets::field(hint, &panel.replacement, |t| Message::Search(SearchMsg::Replacement(t)), p),
                widgets::small_button(
                    label,
                    if shown > 0 { msg(SearchMsg::Replace(ReplaceScope::All)) } else { None },
                    p
                ),
            ]
            .spacing(6.0)
            .align_y(Alignment::Center),
        );
    }
    if panel.filters_open {
        rows = rows.push(
            row![
                widgets::field(
                    "Only in, e.g. src/**, *.rs",
                    &panel.filters.include,
                    |t| Message::Search(SearchMsg::Include(t)),
                    p
                )
                .on_submit(Message::SearchSubmit),
                widgets::field(
                    "Not in, e.g. tests/**, *.lock",
                    &panel.filters.exclude,
                    |t| Message::Search(SearchMsg::Exclude(t)),
                    p
                )
                .on_submit(Message::SearchSubmit),
            ]
            .spacing(6.0),
        );
    }
    container(rows).padding(12.0).into()
}

/// The results, if they are for what's in the search box.
fn shown_results(state: &State) -> &[SearchResult] {
    if state::results_are_current(state) || state.search.refreshing { &state.search_results } else { &[] }
}

fn stats_row(state: &State, p: Palette) -> Element<'static, Message> {
    let files = state
        .search_results
        .iter()
        .map(|r| r.path.as_path())
        .collect::<std::collections::HashSet<_>>()
        .len();
    let matches = match state.search_results.len() {
        // The search stops there, so that's not how many there are.
        state::MAX_SEARCH_RESULTS => format!("FIRST {}", state::MAX_SEARCH_RESULTS),
        n => n.to_string(),
    };
    let ms = state.search_elapsed.as_millis();

    row![
        text(format!("Results for \u{201c}{}\u{201d}", state.search_query))
            .font(fonts::sans(Weight::Semibold))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_strong)),
        text(format!("{matches} MATCHES // {files} FILES // {ms} MS"))
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_muted)),
    ]
    .spacing(12.0)
    .align_y(Alignment::Center)
    .into()
}

/// Splits `preview` into up to three plain runs at the
/// `[match_start, match_start + match_len)` char range, wrapping the
/// matched piece in an accent-tinted background. `match_start`/`match_len`
/// are char offsets (see `SearchHit::col`'s doc), so this indexes
/// char-wise via a collected `Vec<char>`, not by byte.
fn match_line_runs(
    preview: &str,
    match_start: usize,
    match_len: usize,
    replacement: Option<String>,
    p: Palette,
) -> Vec<Element<'static, Message>> {
    let chars: Vec<char> = preview.chars().collect();
    let len = chars.len();
    let run_color = color(p.text_body);

    if match_len == 0 {
        return vec![plain_run(preview.to_string(), run_color)];
    }
    let highlight = if replacement.is_some() { p.status_danger } else { p.accent_solid };

    let local_start = match_start.min(len);
    let local_end = (match_start + match_len).min(len);

    let mut out = Vec::new();
    if local_start > 0 {
        out.push(plain_run(chars[..local_start].iter().collect(), run_color));
    }
    if local_end > local_start {
        let matched: String = chars[local_start..local_end].iter().collect();
        out.push(matched_run(matched, color(p.text_strong), highlight));
    }
    if let Some(replacement) = replacement.filter(|r| !r.is_empty()) {
        out.push(matched_run(replacement, color(p.text_strong), p.status_success));
    }
    if local_end < len {
        out.push(plain_run(chars[local_end..].iter().collect(), run_color));
    }
    out
}

fn plain_run(content: String, color_val: Color) -> Element<'static, Message> {
    text(content)
        .font(fonts::mono(Weight::Normal))
        .size(crate::text_scale::px(13.5))
        .color(color_val)
        .into()
}

fn matched_run(content: String, color_val: Color, tint: Rgba) -> Element<'static, Message> {
    container(
        text(content)
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(13.5))
            .color(color_val),
    )
    .style(move |_theme| container::Style {
        background: Some(color(Rgba { a: 0.28, ..tint }).into()),
        ..container::Style::default()
    })
    .into()
}

/// What a match would become, on one line and cut short for the preview.
fn replacement_preview(matcher: &Matcher, template: &str, result: &SearchResult) -> String {
    let text = matcher.expand(template, &result.hit.groups);
    let mut shown: String = text.chars().take(MAX_REPLACEMENT_PREVIEW).collect();
    if shown.len() < text.len() {
        shown.push('\u{2026}');
    }
    shown.replace('\n', "\u{21b5}")
}

/// One match. With `replace` (the replacement text), it shows the change
/// that would make, with a button to make just that one.
fn match_row(result: &SearchResult, replace: Option<(&Matcher, &str)>, p: Palette) -> Element<'static, Message> {
    let gutter = text((result.hit.line + 1).to_string())
        .font(fonts::mono(Weight::Medium))
        .size(crate::text_scale::px(13.0))
        .color({
            let mut c = p.text_muted;
            c.a = 0.6;
            color(c)
        })
        .width(Length::Fixed(28.0));

    // `preview_col`, not `col` — `col` is the match's position in the real
    // (possibly enormous) line, for cursor placement below; `preview` is a
    // windowed, possibly-truncated snippet of it, and only `preview_col`
    // indexes correctly into that. See `SearchHit`'s doc.
    let replacement = replace.map(|(matcher, template)| replacement_preview(matcher, template, result));
    let runs = match_line_runs(&result.hit.preview, result.hit.preview_col, result.hit.len, replacement, p);

    let content = row![gutter, row(runs)].spacing(12.0).align_y(Alignment::Center);

    let path = result.path.clone();
    let line = result.hit.line;
    let col = result.hit.col;

    let open = button(content)
        .width(Length::Fill)
        .padding(Padding {
            top: 2.0,
            right: 12.0,
            bottom: 2.0,
            left: 24.0,
        })
        .on_press(Message::SearchResultSelected { path, line, col })
        .style(move |_theme, status| {
            let hovered = status == button::Status::Hovered;
            button::Style {
                background: if hovered {
                    Some(color(p.surface_hover).into())
                } else {
                    None
                },
                ..button::Style::default()
            }
        });
    if replace.is_none() {
        return open.into();
    }
    let scope = ReplaceScope::Match(result.path.clone(), result.hit.start);
    row![
        // Clipped, so a long line can't push the button off the side.
        container(open).width(Length::Fill).clip(true),
        widgets::text_button("Replace", Message::Search(SearchMsg::Replace(scope)), p)
    ]
    .align_y(Alignment::Center)
    .into()
}

fn file_group<'a>(
    path: &'a Path,
    results: &[&'a SearchResult],
    replace: Option<(&Matcher, &str)>,
    p: Palette,
) -> Element<'static, Message> {
    let lang = crate::fs_tree::Lang::from_path(path);
    let (fg, bg) = lang.badge(p);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());

    let mut header = row![
        widgets::lang_badge(lang.code(path), fg, bg),
        text(name)
            .font(fonts::sans(Weight::Medium))
            .size(crate::text_scale::px(15.0))
            .color(color(p.text_strong)),
        text(results.len().to_string())
            .font(fonts::mono(Weight::Medium))
            .size(crate::text_scale::px(13.0))
            .color(color(p.text_muted)),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    if replace.is_some() {
        let scope = ReplaceScope::File(path.to_path_buf());
        header = header.push(widgets::text_button("Replace in file", Message::Search(SearchMsg::Replace(scope)), p));
    }

    let lines: Vec<Element<'static, Message>> = results.iter().map(|r| match_row(r, replace, p)).collect();

    column![header, column(lines)].spacing(4.0).into()
}

/// Groups `results` by file, relying on `recompute_search` already visiting
/// files one at a time (so each file's hits are already contiguous) rather
/// than sorting again here.
fn group_by_file(results: &[SearchResult]) -> Vec<(&Path, Vec<&SearchResult>)> {
    let mut groups: Vec<(&Path, Vec<&SearchResult>)> = Vec::new();
    for result in results {
        match groups.last_mut() {
            Some((path, items)) if *path == result.path.as_path() => items.push(result),
            _ => groups.push((result.path.as_path(), vec![result])),
        }
    }
    groups
}

pub fn view(state: &State, p: Palette) -> Element<'static, Message> {
    let input = controls(state, p);
    let matcher = state
        .search
        .replace_open
        .then(|| Matcher::new(&state.search_query, state.search.filters.options).ok())
        .flatten();
    let replace = matcher.as_ref().map(|m| (m, state.search.replacement.as_str()));

    // Search is debounced and backgrounded (see this module's doc), so
    // `search_results`/`search_last_query` can lag behind whatever's
    // currently typed — these extra arms cover that gap. Without them,
    // editing past a query that had results would either show those stale
    // results under the *new* query's label, or (once cleared) claim "No
    // matches" for a query that was never actually searched — both
    // actively misleading, not just stale.
    let body: Element<'static, Message> = if state.search_query.is_empty() {
        widgets::placeholder("Type to search project files", p)
    } else if let Some(error) = state.search.error.clone().filter(|_| !state.search_in_progress) {
        widgets::placeholder(error, p)
    } else if state.search_in_progress && !state.search.refreshing {
        widgets::placeholder(format!("Searching for \u{201c}{}\u{201d}\u{2026}", state.search_query), p)
    } else if !state::results_are_current(state) && !state.search.refreshing {
        // Typed, but the debounce window hasn't fired yet — Enter jumps
        // straight there instead of waiting it out.
        widgets::placeholder(format!("Press Enter to search for \u{201c}{}\u{201d} now", state.search_query), p)
    } else if state.search_results.is_empty() {
        widgets::placeholder(format!("No matches for \u{201c}{}\u{201d}", state.search_query), p)
    } else {
        let mut sections: Vec<Element<'static, Message>> = vec![stats_row(state, p)];
        for (path, results) in group_by_file(&state.search_results) {
            sections.push(file_group(path, &results, replace, p));
        }
        scrollable(
            column(sections).spacing(24.0).padding(Padding {
                top: 12.0,
                right: 24.0,
                bottom: 24.0,
                left: 24.0,
            }),
        )
        .direction(scrollable::Direction::Vertical(widgets::thin_scrollbar()))
        .style(widgets::scrollbar_style(p))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    container(column![input, widgets::hline(color(p.border_hairline)), body])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(color(p.bg_canvas).into()),
            ..container::Style::default()
        })
        .into()
}
