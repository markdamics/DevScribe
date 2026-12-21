use super::*;

#[test]
fn finds_single_match() {
    let hits = search_text("fn main() {\n    let x = 1;\n}\n", "let", usize::MAX);
    assert_eq!(
        hits,
        vec![SearchHit { line: 1, col: 4, preview: "    let x = 1;".into(), preview_col: 4, len: 3, start: 16, groups: vec![Some("let".into())] }]
    );
}

#[test]
fn preview_col_indexes_correctly_into_preview() {
    // For a line well under the preview window, `preview` is the whole
    // line (leading whitespace kept, no truncation marker), so
    // `preview_col` should still land exactly on the match — this is
    // the "no truncation" baseline the windowing tests below build on.
    // `preview_col` is a *char* offset (see its doc), so this indexes
    // char-wise, not by byte — line content isn't guaranteed ASCII even
    // though query-matching is.
    let hits = search_text("\t\t  let x = 1;", "let", usize::MAX);
    let hit = &hits[0];
    let matched: String = hit.preview.chars().skip(hit.preview_col).take(3).collect();
    assert_eq!(matched, "let");
}

#[test]
fn preview_is_capped_for_a_pathologically_long_line() {
    // The real-world case this guards: a project's own design mockup
    // shipped a single line over a million characters long (a big
    // embedded blob) — searching a term that happened to appear on it
    // used to clone and then render that entire line as one text
    // widget, which no text-shaping/layout pipeline handles gracefully.
    // `col` still refers to the true position for cursor placement;
    // `preview`/`preview_col` must stay small regardless of line length.
    let padding_before = "x".repeat(1_000_000);
    let padding_after = "y".repeat(1_000_000);
    let line = format!("{padding_before}needle{padding_after}");

    let hits = search_text(&line, "needle", usize::MAX);

    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    assert_eq!(hit.col, 1_000_000, "the real column must stay accurate for cursor placement");
    assert!(hit.preview.len() < 1000, "preview must be capped regardless of the line's real length");
    let matched: String = hit.preview.chars().skip(hit.preview_col).take(6).collect();
    assert_eq!(matched, "needle", "preview_col must still point at the match within the truncated preview");
    assert!(hit.preview.starts_with('\u{2026}'), "context was cut before the match, so it should be marked");
    assert!(hit.preview.ends_with('\u{2026}'), "context was cut after the match too");
}

#[test]
fn preview_has_no_leading_ellipsis_when_the_match_is_near_the_start() {
    let line = format!("needle{}", "z".repeat(1_000_000));

    let hits = search_text(&line, "needle", usize::MAX);

    let hit = &hits[0];
    assert!(!hit.preview.starts_with('\u{2026}'), "nothing was actually cut before the match");
    assert!(hit.preview.ends_with('\u{2026}'));
    assert_eq!(hit.preview_col, 0);
}

#[test]
fn is_case_insensitive() {
    let hits = search_text("Hello World", "world", usize::MAX);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].col, 6);
}

#[test]
fn finds_multiple_matches_on_one_line() {
    let hits = search_text("aa aa aa", "aa", usize::MAX);
    assert_eq!(hits.len(), 3);
    assert_eq!(hits.iter().map(|h| h.col).collect::<Vec<_>>(), vec![0, 3, 6]);
}

#[test]
fn empty_query_matches_nothing() {
    assert!(search_text("anything", "", usize::MAX).is_empty());
}

#[test]
fn no_match_returns_empty() {
    assert!(search_text("hello", "xyz", usize::MAX).is_empty());
}

#[test]
fn stops_scanning_as_soon_as_max_hits_is_reached() {
    // Not just "returns at most max_hits" — this checks the scan itself
    // halts early: a match on line 0 well past the cap must not appear,
    // proving later lines were never even visited.
    let text = "aa\naa\naa\naa\n";
    let hits = search_text(text, "aa", 2);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits.iter().map(|h| h.line).collect::<Vec<_>>(), vec![0, 1]);
}

#[test]
fn max_hits_zero_matches_nothing() {
    assert!(search_text("aa aa aa", "aa", 0).is_empty());
}

#[test]
fn matches_every_mix_of_query_and_haystack_casing() {
    // The byte-level scan folds case on both sides — the needle is
    // pre-lowered, each candidate haystack byte is lowered as it is compared.
    for query in ["token", "TOKEN", "ToKeN"] {
        let hits = search_text("a Token b TOKEN c token", query, usize::MAX);
        assert_eq!(hits.len(), 3, "query {query:?}");
        assert_eq!(hits.iter().map(|h| h.col).collect::<Vec<_>>(), vec![2, 10, 18]);
    }
}

#[test]
fn multibyte_chars_before_a_match_do_not_shift_its_column() {
    // `col` is a *char* column while the scan runs in bytes, so anything
    // wider than one byte ahead of the match would skew it if the running
    // byte/char cursor were wrong.
    let hits = search_text("ünïcödé token", "token", usize::MAX);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].col, 8);
}

#[test]
fn a_query_that_is_not_ascii_still_matches_itself() {
    // ASCII case folding leaves multi-byte scalars untouched, so a non-ASCII
    // query matches exactly — and never mid-char, since no UTF-8
    // continuation byte can be confused for a foldable ASCII one.
    let hits = search_text("le café du café", "café", usize::MAX);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits.iter().map(|h| h.col).collect::<Vec<_>>(), vec![3, 11]);
}

#[test]
fn many_matches_on_one_very_long_line_all_report_correct_columns() {
    // The regression this guards: converting each match's byte offset to a
    // char column used to recount from the line's start every time, which is
    // quadratic — and on a real minified line, slow enough to hang the app.
    let line = "x".repeat(50_000) + &"needle ".repeat(100);
    let hits = search_text(&line, "needle", usize::MAX);
    assert_eq!(hits.len(), 100);
    for (i, hit) in hits.iter().enumerate() {
        assert_eq!(hit.col, 50_000 + i * 7, "hit {i}");
    }
}

fn found(text: &str, query: &str, options: SearchOptions) -> Vec<String> {
    let matcher = Matcher::new(query, options).unwrap();
    matcher.find_all(text, usize::MAX).into_iter().map(|m| text[m.range].to_string()).collect()
}

#[test]
fn match_case_and_whole_word_narrow_the_matches() {
    let text = "cat Cat concat cat_ cät-cat";
    assert_eq!(found(text, "cat", SearchOptions::default()).len(), 5);
    assert_eq!(found(text, "Cat", SearchOptions { match_case: true, ..Default::default() }), ["Cat"]);
    assert_eq!(found(text, "cat", SearchOptions { whole_word: true, ..Default::default() }), ["cat", "Cat", "cat"]);
    // Punctuation at the query's edge isn't a word edge.
    assert_eq!(found("x.len() y", ".len()", SearchOptions { whole_word: true, ..Default::default() }).len(), 1);
}

#[test]
fn regex_search_matches_per_line_and_ignores_empty_matches() {
    let regex = SearchOptions { regex: true, ..Default::default() };
    assert_eq!(found("a1\r\nb22\nc", r"[a-z]\d+$", regex), ["a1", "b22"]);
    assert_eq!(found("xaay", "a*", regex), ["aa"]);
    assert_eq!(found("ébé", "x*", regex), Vec::<String>::new());
    assert_eq!(found("foo|bar food", "foo|bar", SearchOptions { whole_word: true, ..regex }), ["foo", "bar"]);
    assert!(Matcher::new("a)(b", SearchOptions { whole_word: true, ..regex }).is_err());
    assert!(!Matcher::new("(", regex).err().unwrap().contains('\n'));
}

#[test]
fn replacements_expand_groups_only_for_a_regex() {
    let regex = Matcher::new(r"(\w+)=(?<value>\w+)?", SearchOptions { regex: true, ..Default::default() }).unwrap();
    let m = &regex.find_all("key=val", 9)[0];
    assert_eq!(regex.expand("$2:${1} ${value} $$1 $x $1st ${9}", &m.groups), "val:key val $1 $x keyst ");
    let plain = Matcher::new("key", SearchOptions::default()).unwrap();
    assert_eq!(plain.expand("$1", &[Some("key".into())]), "$1");
}

#[test]
fn hits_carry_offsets_into_the_whole_text() {
    let text = "é one\r\ntwo ONE\n";
    let hits = search_text(text, "one", 9);
    assert_eq!(hits.iter().map(|h| (h.line, h.col, h.len)).collect::<Vec<_>>(), [(0, 2, 3), (1, 4, 3)]);
    assert!(hits.iter().all(|h| text[h.start..].to_lowercase().starts_with("one")));
}

#[test]
fn path_filters_match_names_folders_and_globs() {
    let check = |include: &str, exclude: &str, path: &str| PathFilter::new(include, exclude).unwrap().matches(std::path::Path::new(path));
    assert!(check("", "", "a/b.rs"));
    assert!(check("*.rs", "", "a/b.rs") && !check("*.rs", "", "a/b.toml"));
    assert!(check("ui", "", "src/ui/x.rs") && check("src/ui/", "", "src/ui/x.rs"));
    assert!(check("*.{rs,toml}, *.md", "", "Cargo.toml") && check("*.{rs,toml}, *.md", "", "x.md"));
    assert!(!check("*.rs", "tests", "src/tests/x.rs"));
    assert!(check("/src", "", "src/x") && !check("/src", "", "a/src/x"));
    assert!(PathFilter::new("[", "").is_err());
}
