//! Project-wide search and replace: the options next to the search box, the
//! background search itself, and applying a replacement.

use super::*;

/// One project-wide search hit, with the file it was found in.
///
/// Deliberately carries no syntax-color data: highlighting every matching
/// file used to make one broad query hang the app.
#[derive(Debug, Clone)]
pub struct SearchResult {
    pub path: PathBuf,
    pub hit: SearchHit,
}

/// What narrows a search besides its text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchFilters {
    pub options: search::SearchOptions,
    /// Comma-separated globs a file must match one of (empty: every file).
    pub include: String,
    /// Comma-separated globs that rule a file out.
    pub exclude: String,
}

/// The search tab's state beyond the query and its results.
#[derive(Debug, Clone, Default)]
pub struct SearchPanel {
    pub filters: SearchFilters,
    pub filters_open: bool,
    /// What `search_results` were found with. Differs from `filters` while
    /// a change to them hasn't been searched for yet.
    pub last_filters: SearchFilters,
    pub replace_open: bool,
    pub replacement: String,
    /// Why the last search couldn't run: a bad regular expression or glob.
    pub error: Option<String>,
    /// The same search is being repeated because files changed, so its old
    /// results stay up until the new ones arrive.
    pub refreshing: bool,
    pub(super) undo: Vec<ReplacedFile>,
}

#[derive(Debug, Clone)]
pub enum SearchMsg {
    ToggleCase,
    ToggleWholeWord,
    ToggleRegex,
    ToggleFilters,
    Include(String),
    Exclude(String),
    ToggleReplace,
    /// `Ctrl+Shift+H`: shows the search tab with its replace box open.
    OpenReplace,
    Replacement(String),
    Replace(ReplaceScope),
    UndoReplace,
}

/// Which of the results on screen to replace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplaceScope {
    All,
    File(PathBuf),
    /// The one match starting at this byte of the file.
    Match(PathBuf, usize),
}

/// One file changed by the last replace, for its Undo button.
#[derive(Debug, Clone)]
pub enum ReplacedFile {
    /// Open in a tab: undone there, if nothing was typed since.
    Open { path: PathBuf, edit_seq: u64 },
    /// Written straight to disk.
    OnDisk { path: PathBuf, before: String, after: String },
}

/// Everything a background search needs, detached from `State`.
#[derive(Debug, Clone, Default)]
pub struct SearchRequest {
    pub query: String,
    pub filters: SearchFilters,
    /// What the include/exclude globs are relative to.
    pub root: PathBuf,
    /// Files with unsaved edits are searched as they are on screen.
    pub unsaved: HashMap<PathBuf, ropey::Rope>,
}

/// A finished background search's payload — see `run_search` and
/// `Message::SearchCompleted`. Carries the query and filters so the handler
/// can tell a stale result (from a search since superseded by further
/// typing) from the one that still matters.
#[derive(Debug, Clone, Default)]
pub struct SearchOutcome {
    pub query: String,
    pub filters: SearchFilters,
    pub results: Vec<SearchResult>,
    pub elapsed: Duration,
    pub error: Option<String>,
}

/// How long the search box has to sit still before `SearchDebounceTick`
/// starts a search for it — VSCode-style search-as-you-type, not a search
/// per keystroke. `SearchSubmit` (Enter) bypasses this entirely.
pub const SEARCH_DEBOUNCE_DELAY: Duration = Duration::from_millis(300);

/// Naive project-wide search: reads every file the sidebar already walked
/// and scans it. Capped so even one search can't run away — see
/// `devscribe_core::search` for the "start naive, index later if slow"
/// rationale. Briefly lowered to 50 while chasing what turned out to be an
/// unrelated, now-fixed root cause (see `SearchHit::preview`'s doc and the
/// roadmap's search bug-fix writeup, "ninth pass") — restored to 200 now
/// that every result's render cost is genuinely bounded regardless of the
/// underlying line's real length, so there's no reason left to show fewer.
pub const MAX_SEARCH_RESULTS: usize = 200;

/// Files larger than this are skipped entirely rather than read and
/// scanned. This is naive search — unlike an indexed tool (ripgrep, an
/// LSP), it has no way to bound the cost of one huge file (a lockfile, a
/// bundle, a log) other than not reading it. `MAX_SEARCH_RESULTS`/
/// `search_text`'s own `max_hits` cap the *match count*, but a
/// many-megabyte file that matches nothing would still pay the full
/// read+scan cost without this.
pub const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Hard ceiling on how many files a single search examines (read + scanned
/// — not just how many are *skipped* by the size check above), regardless
/// of how many actually match. Without this, a query that's rare or absent
/// across a very large project would still walk, stat, and read every file
/// the sidebar tree has before `MAX_SEARCH_RESULTS` (which only counts
/// *hits*) ever got a chance to end the search early. Now runs on a
/// background thread (`start_search`), so this no longer bounds UI-thread
/// latency directly — it still matters, since an unbounded scan is still
/// real work an abandoned/cancelled search's thread keeps doing, and still
/// real wall-clock time before a *relevant* search's own results land.
pub const MAX_SEARCH_FILES_SCANNED: usize = 3_000;

/// The actual file-reading/scanning work, decoupled from `State` so it can
/// run on a background thread (see `start_search`).
///
/// Files are read and scanned on one thread per core. Each thread takes the
/// next unclaimed file in order, so the files examined are always a prefix
/// of `files`; once that prefix holds `MAX_SEARCH_RESULTS` hits, no new
/// files are started. The hits are then put back in file order and cut to
/// `MAX_SEARCH_RESULTS`, which gives exactly what a one-file-at-a-time scan
/// would have.
pub fn run_search(files: &[PathBuf], request: &SearchRequest) -> SearchOutcome {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let started = Instant::now();
    let filters = &request.filters;
    let outcome = SearchOutcome { query: request.query.clone(), filters: filters.clone(), ..SearchOutcome::default() };
    let matcher = search::Matcher::new(&request.query, filters.options);
    let (matcher, path_filter) = match (matcher, search::PathFilter::new(&filters.include, &filters.exclude)) {
        (Ok(matcher), Ok(path_filter)) => (matcher, path_filter),
        (Err(error), _) | (_, Err(error)) => return SearchOutcome { error: Some(error), ..outcome },
    };
    let files: Vec<&PathBuf> = files
        .iter()
        .filter(|path| path_filter.matches(path.strip_prefix(&request.root).unwrap_or(path)))
        .take(MAX_SEARCH_FILES_SCANNED)
        .collect();

    let next = AtomicUsize::new(0);
    let found = AtomicUsize::new(0);
    // (file index, that file's hits)
    let per_file: Mutex<Vec<(usize, Vec<SearchHit>)>> = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(files.len().max(1));

    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    if found.load(Ordering::Relaxed) >= MAX_SEARCH_RESULTS {
                        return;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(index) else {
                        return;
                    };
                    let content = if let Some(unsaved) = request.unsaved.get(*path) {
                        unsaved.to_string()
                    } else {
                        let is_small_enough =
                            std::fs::metadata(path).map(|meta| meta.len() <= MAX_SEARCH_FILE_BYTES).unwrap_or(false);
                        if !is_small_enough {
                            continue;
                        }
                        let Ok((content, _)) = devscribe_core::encoding::read_text(path) else {
                            continue;
                        };
                        content
                    };
                    // Capped per file too: every hit carries a preview, so
                    // an uncapped scan of one large file full of matches is
                    // an unbounded-memory risk, not just a slow one.
                    let hits = matcher.search(&content, MAX_SEARCH_RESULTS);
                    if !hits.is_empty() {
                        found.fetch_add(hits.len(), Ordering::Relaxed);
                        per_file.lock().unwrap_or_else(|e| e.into_inner()).push((index, hits));
                    }
                }
            });
        }
    });

    let mut per_file = per_file.into_inner().unwrap_or_else(|e| e.into_inner());
    per_file.sort_by_key(|(index, _)| *index);
    let results = per_file
        .into_iter()
        .flat_map(|(index, hits)| {
            let path = files[index];
            hits.into_iter().map(move |hit| SearchResult { path: path.clone(), hit })
        })
        .take(MAX_SEARCH_RESULTS)
        .collect();

    SearchOutcome { results, elapsed: started.elapsed(), ..outcome }
}

/// Starts a background search for `state.search_query`, cancelling
/// whatever search was already in flight first. Runs on its own OS thread
/// (`iced_runtime::task::blocking`) rather than as ordinary `async` work,
/// so a stalled file read (a network mount, a cloud-sync placeholder that
/// has to download on open) blocks only that thread.
///
/// "Cancelling" the previous search only stops its `SearchCompleted` from
/// being delivered. Its thread can't be interrupted; it finishes the file
/// it's on and its result goes nowhere.
pub fn start_search(state: &mut State) -> iced::Task<Message> {
    if let Some(handle) = state.search_task_handle.take() {
        handle.abort();
    }
    state.search_query_changed_at = None;
    if state.search_query.is_empty() {
        state.search_in_progress = false;
        return iced::Task::none();
    }
    // `search_results` already holds this exact search's answer, and nothing
    // has touched the project since: `Message::FilesChanged` clears
    // `search_last_query` when something does.
    if results_are_current(state) {
        state.search_in_progress = false;
        return iced::Task::none();
    }

    let request = SearchRequest {
        query: state.search_query.clone(),
        filters: state.search.filters.clone(),
        root: state.root.clone(),
        unsaved: state
            .open_tabs
            .iter()
            .filter_map(|tab| match tab {
                OpenTab::File(e) if e.document.is_dirty() => Some((e.path.clone(), e.document.text().clone())),
                _ => None,
            })
            .collect(),
    };
    let files: Vec<PathBuf> = fs_tree::flatten_files(&state.tree).into_iter().map(Path::to_path_buf).collect();
    state.search_in_progress = true;

    let (task, handle) = iced_runtime::task::blocking(move |mut sender| {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_search(&files, &request))) {
            Ok(outcome) => {
                let _ = sender.try_send(outcome);
            }
            Err(_) => {
                crate::logging::error("start_search: run_search panicked — see the panic hook's log line above for details");
            }
        }
    })
    .map(Message::SearchCompleted)
    .abortable();
    state.search_task_handle = Some(handle);
    task
}

/// Whether `search_results` answer what the search tab is asking now.
pub fn results_are_current(state: &State) -> bool {
    state.search_query == state.search_last_query && state.search.filters == state.search.last_filters
}

/// A finished search. One superseded by further typing still runs to the
/// end; this is what discards its result. `search_in_progress` and the task
/// handle are left alone then: they belong to the search still running.
pub fn search_completed(state: &mut State, outcome: SearchOutcome) {
    if outcome.query != state.search_query || outcome.filters != state.search.filters {
        return;
    }
    state.search_results = outcome.results;
    state.search_last_query = outcome.query;
    state.search.last_filters = outcome.filters;
    state.search.error = outcome.error;
    state.search.refreshing = false;
    state.search_elapsed = outcome.elapsed;
    state.search_in_progress = false;
    state.search_task_handle = None;
}

/// Files changed, so the same search could now find something else. Repeats
/// it if its results are on screen, and otherwise whenever it's next run.
pub fn invalidate_search(state: &mut State) {
    let showing = state.active_tab == Some(TabKey::Search) && !state.search_query.is_empty();
    if showing && (results_are_current(state) || state.search.refreshing) {
        state.search.refreshing = true;
        state.search_query_changed_at = Some(Instant::now());
    }
    state.search_last_query.clear();
}

pub fn update_search(state: &mut State, message: SearchMsg) -> iced::Task<Message> {
    let filters = &mut state.search.filters;
    match message {
        SearchMsg::ToggleCase => filters.options.match_case ^= true,
        SearchMsg::ToggleWholeWord => filters.options.whole_word ^= true,
        SearchMsg::ToggleRegex => filters.options.regex ^= true,
        SearchMsg::ToggleFilters => {
            state.search.filters_open ^= true;
            return iced::Task::none();
        }
        SearchMsg::Include(globs) => {
            filters.include = globs;
            return search_soon(state);
        }
        SearchMsg::Exclude(globs) => {
            filters.exclude = globs;
            return search_soon(state);
        }
        SearchMsg::ToggleReplace => {
            state.search.replace_open ^= true;
            return iced::Task::none();
        }
        SearchMsg::OpenReplace => {
            focus_search(state);
            state.search.replace_open = true;
            return iced::widget::operation::focus(search_query_id());
        }
        SearchMsg::Replacement(text) => {
            state.search.replacement = text;
            return iced::Task::none();
        }
        SearchMsg::Replace(scope) => return replace_matches(state, &scope),
        SearchMsg::UndoReplace => return undo_replace(state),
    }
    state.search.refreshing = false;
    start_search(state)
}

/// Lets the globs settle before searching, like the query itself.
fn search_soon(state: &mut State) -> iced::Task<Message> {
    state.search.refreshing = false;
    if !state.search_query.is_empty() {
        state.search_query_changed_at = Some(Instant::now());
    }
    iced::Task::none()
}

pub fn search_query_id() -> iced::widget::Id {
    iced::widget::Id::new("project-search-query")
}

/// Replaces the previewed matches in `scope`, and only those: each file is
/// read again first, and one whose matches aren't all where the preview
/// showed them is left alone. An open file is changed in its tab as one
/// undoable edit and not saved; any other is written to disk.
fn replace_matches(state: &mut State, scope: &ReplaceScope) -> iced::Task<Message> {
    if !results_are_current(state) && !state.search.refreshing {
        return iced::Task::none();
    }
    let Ok(matcher) = search::Matcher::new(&state.search_query, state.search.filters.options) else {
        return iced::Task::none();
    };
    let mut by_file: Vec<(PathBuf, Vec<SearchHit>)> = Vec::new();
    for SearchResult { path, hit } in &state.search_results {
        let wanted = match scope {
            ReplaceScope::All => true,
            ReplaceScope::File(file) => file == path,
            ReplaceScope::Match(file, start) => file == path && *start == hit.start,
        };
        if !wanted {
            continue;
        }
        match by_file.last_mut() {
            Some((last, hits)) if last == path => hits.push(hit.clone()),
            _ => by_file.push((path.clone(), vec![hit.clone()])),
        }
    }

    let template = state.search.replacement.clone();
    let (mut replaced, mut unsaved) = (0usize, 0usize);
    let mut undo = Vec::new();
    let mut problems = Vec::new();
    for (path, hits) in by_file {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let document = match find_editor(state, &path) {
            Some(editor) => Ok(editor.document.clone()),
            None => Document::open(&path),
        };
        let mut document = match document {
            Ok(document) => document,
            Err(err) => {
                problems.push(format!("Couldn't read {name}: {err}"));
                continue;
            }
        };
        let before = document.text().to_string();
        let found = matcher.find_all(&before, MAX_SEARCH_RESULTS);
        let edits: Vec<(std::ops::Range<usize>, String)> = hits
            .iter()
            .filter_map(|hit| found.iter().find(|m| m.range.start == hit.start && m.groups == hit.groups))
            .map(|m| (m.range.clone(), matcher.expand(&template, &m.groups)))
            .collect();
        if edits.len() != hits.len() {
            problems.push(format!("{name} changed since the search, so it was left alone"));
            continue;
        }
        if let Some(editor) = find_editor_mut(state, &path) {
            editor.replace_byte_ranges(&edits);
            undo.push(ReplacedFile::Open { path: path.clone(), edit_seq: editor.edit_seq() });
            mark_edited(state, &path);
            unsaved += 1;
        } else {
            let mut after = before.clone();
            for (range, text) in edits.iter().rev() {
                after.replace_range(range.clone(), text);
            }
            if let Err(err) = write_document(&mut document, &after) {
                problems.push(format!("Couldn't save {name}: {err}"));
                continue;
            }
            undo.push(ReplacedFile::OnDisk { path, before, after });
        }
        replaced += edits.len();
    }

    if replaced > 0 {
        let mut message = format!("Replaced {} in {}", count(replaced, "match", "matches"), count(undo.len(), "file", "files"));
        if unsaved > 0 {
            message.push_str(&format!(" \u{2014} {} open in tabs, not saved yet", count(unsaved, "is", "are")));
        }
        state.search.undo = undo;
        push_toast_with_action(state, ToastKind::Success, message, "Undo", Message::Search(SearchMsg::UndoReplace));
    }
    for problem in problems {
        push_toast(state, ToastKind::Warning, problem);
    }
    after_replace(state)
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn write_document(document: &mut Document, text: &str) -> std::io::Result<()> {
    document.remove(0..document.text().len_chars());
    document.insert(0, text);
    document.save()
}

/// Puts back every file the last replace changed that hasn't been changed
/// again since.
fn undo_replace(state: &mut State) -> iced::Task<Message> {
    let mut left_alone = 0usize;
    for file in std::mem::take(&mut state.search.undo) {
        let undone = match file {
            ReplacedFile::Open { path, edit_seq } => {
                let undone =
                    find_editor_mut(state, &path).is_some_and(|editor| editor.edit_seq() == edit_seq && editor.undo());
                if undone {
                    mark_edited(state, &path);
                }
                undone
            }
            ReplacedFile::OnDisk { path, before, after } => match Document::open(&path) {
                // Opened and edited meanwhile: its tab has the last word.
                Ok(_) if find_editor(state, &path).is_some_and(|e| e.document.is_dirty()) => false,
                Ok(mut document) if *document.text() == after.as_str() => {
                    let written = write_document(&mut document, &before).is_ok();
                    reload_editor_from_disk(state, &path);
                    written
                }
                _ => false,
            },
        };
        left_alone += usize::from(!undone);
    }
    if left_alone > 0 {
        let message = format!("{} changed since and couldn't be put back", count(left_alone, "file has", "files have"));
        push_toast(state, ToastKind::Warning, message);
    } else {
        push_flash(state, "REPLACE UNDONE");
    }
    after_replace(state)
}

fn after_replace(state: &mut State) -> iced::Task<Message> {
    refresh_changed_files(state);
    state.search.refreshing = true;
    state.search_last_query.clear();
    start_search(state)
}

#[cfg(test)]
#[path = "../tests/project_search.rs"]
mod tests;
