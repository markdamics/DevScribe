//! Spell checking for the Notes window: Hunspell dictionaries (the system's
//! `/usr/share/hunspell` ones) read by the pure-Rust `spellbook`, plus a
//! personal word list in `~/.config/devscribe/dictionary.txt`. Misspelled
//! words become hint-level diagnostics on the note's `EditorState`, so the
//! canvas underlines them the way it does a language server's.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::*;

/// A loaded dictionary, shared with the background task that loads it.
#[derive(Clone)]
pub struct SpellDict {
    pub language: String,
    dict: Arc<Mutex<spellbook::Dictionary>>,
}

impl std::fmt::Debug for SpellDict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpellDict").field("language", &self.language).finish_non_exhaustive()
    }
}

impl SpellDict {
    pub fn from_strings(language: &str, aff: &str, dic: &str) -> Result<Self, String> {
        let dict = spellbook::Dictionary::new(aff, dic).map_err(|e| e.to_string())?;
        Ok(Self { language: language.to_string(), dict: Arc::new(Mutex::new(dict)) })
    }

    pub fn check(&self, word: &str) -> bool {
        self.dict.lock().map(|d| d.check(word)).unwrap_or(true)
    }

    pub fn suggest(&self, word: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(d) = self.dict.lock() {
            d.suggest(word, &mut out);
        }
        out.truncate(6);
        out
    }
}

/// Folders Hunspell dictionaries are installed in.
fn dictionary_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(data) = dirs::data_dir() {
        dirs.push(data.join("hunspell"));
    }
    dirs.extend(
        ["/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts", "/usr/local/share/hunspell", "/run/current-system/sw/share/hunspell"]
            .into_iter()
            .map(PathBuf::from),
    );
    dirs
}

/// `en_US` from `LC_ALL`/`LC_MESSAGES`/`LANG` (`en_US.UTF-8`).
pub fn system_language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|var| std::env::var(var).ok())
        .map(|v| v.split(['.', '@']).next().unwrap_or_default().to_string())
        .find(|v| !v.is_empty() && v != "C" && v != "POSIX")
        .unwrap_or_else(|| "en_US".to_string())
}

/// The `.aff`/`.dic` pair for `language`, else for its base language
/// (`de` for `de_AT`), else `en_US`, else whatever is installed.
pub fn find_dictionary(language: &str) -> Option<(String, PathBuf, PathBuf)> {
    let dirs = dictionary_dirs();
    let pair = |lang: &str| {
        dirs.iter().find_map(|dir| {
            let (aff, dic) = (dir.join(format!("{lang}.aff")), dir.join(format!("{lang}.dic")));
            (aff.is_file() && dic.is_file()).then(|| (lang.to_string(), aff, dic))
        })
    };
    let base = language.split(['_', '-']).next().unwrap_or(language);
    pair(language).or_else(|| {
        dirs.iter()
            .filter_map(|dir| std::fs::read_dir(dir).ok())
            .flat_map(|read| read.flatten().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "dic"))
            .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .find(|stem| stem.split(['_', '-']).next() == Some(base))
            .and_then(|lang| pair(&lang))
    })
    .or_else(|| pair("en_US"))
}

/// Loads the system dictionary. Blocking (~tens of ms): run off the UI
/// thread.
pub fn load_spell_dict() -> Result<SpellDict, String> {
    let language = system_language();
    let (lang, aff, dic) = find_dictionary(&language).ok_or_else(|| format!("no Hunspell dictionary found for {language}"))?;
    let read = |p: &Path| std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| e.to_string());
    SpellDict::from_strings(&lang, &read(&aff)?, &read(&dic)?)
}

pub fn personal_dictionary_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    dirs::config_dir().map(|d| d.join("devscribe").join("dictionary.txt"))
}

pub fn load_personal_words() -> BTreeSet<String> {
    personal_dictionary_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|text| text.lines().map(str::trim).filter(|w| !w.is_empty()).map(str::to_lowercase).collect())
        .unwrap_or_default()
}

fn save_personal_words(words: &BTreeSet<String>) {
    let Some(path) = personal_dictionary_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text: String = words.iter().map(|w| format!("{w}\n")).collect();
    let _ = std::fs::write(path, text);
}

/// Whether `word` (one token of prose) is worth checking at all: no digits,
/// not an all-caps acronym, not camelCase or with inner capitals (code,
/// brand names), at least two letters.
fn checkable(word: &str) -> bool {
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 2 || word.chars().any(|c| c.is_ascii_digit() || c == '_') {
        return false;
    }
    if word.chars().filter(|c| c.is_alphabetic()).all(char::is_uppercase) {
        return false;
    }
    !word.chars().skip(1).any(char::is_uppercase)
}

/// A whitespace-separated chunk that isn't prose: a URL, address, path,
/// file name, or `code_like.this`.
fn chunk_is_technical(chunk: &str) -> bool {
    let chunk = chunk.trim_matches(|c: char| !c.is_alphanumeric());
    chunk.contains("://")
        || chunk.contains('@')
        || chunk.starts_with("www.")
        || chunk.contains(['/', '\\', '_', '=', '<', '>', '{', '}', '|', '~', '`', '$'])
        || chunk.char_indices().any(|(i, c)| c == '.' && chunk[i + 1..].starts_with(|n: char| n.is_alphanumeric()))
}

/// Every misspelled word in `source`'s prose (code, links' targets, HTML,
/// front matter, wikilinks and tags skipped), as byte ranges.
pub fn misspellings(source: &str, is_correct: impl Fn(&str) -> bool) -> Vec<Range<usize>> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let protected = protected_ranges(source);
    let skip: Vec<Range<usize>> = find_wikilinks(source)
        .into_iter()
        .map(|w| w.range)
        .chain(find_tags(source).into_iter().map(|(r, _)| r))
        .collect();
    let mut out = Vec::new();
    let mut in_code = 0usize;
    for (event, range) in Parser::new_ext(source, Options::all() - Options::ENABLE_SMART_PUNCTUATION).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_code += 1,
            Event::End(TagEnd::CodeBlock) => in_code = in_code.saturating_sub(1),
            Event::Text(_) if in_code == 0 => {
                if protected.iter().any(|p| p.start <= range.start && range.end <= p.end) {
                    continue;
                }
                let text = &source[range.clone()];
                let mut pos = 0;
                for chunk in text.split_inclusive(char::is_whitespace) {
                    let chunk_start = range.start + pos;
                    pos += chunk.len();
                    if chunk_is_technical(chunk.trim()) {
                        continue;
                    }
                    let mut word_start = None;
                    let bytes_iter = chunk.char_indices().chain(std::iter::once((chunk.len(), ' ')));
                    for (i, c) in bytes_iter {
                        let part = c.is_alphabetic() || ((c == '\'' || c == '\u{2019}') && word_start.is_some());
                        match (part, word_start) {
                            (true, None) => word_start = Some(i),
                            (false, Some(s)) => {
                                let word = chunk[s..i].trim_end_matches(['\'', '\u{2019}']);
                                let abs = chunk_start + s..chunk_start + s + word.len();
                                word_start = None;
                                // Glued to a number (`3rd`, `10km`, `v2beta`).
                                let touches_digit = chunk[..s].chars().next_back().is_some_and(|c| c.is_ascii_digit())
                                    || chunk[i..].chars().next().is_some_and(|c| c.is_ascii_digit());
                                if touches_digit || !checkable(word) || skip.iter().any(|r| r.contains(&abs.start)) {
                                    continue;
                                }
                                if !is_correct(word) {
                                    out.push(abs);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// `word` passes the dictionary or the personal list. Typographic
/// apostrophes are read as plain ones, and a capitalized word may also be
/// its lowercase form (sentence starts).
pub fn word_is_correct(dict: &SpellDict, personal: &BTreeSet<String>, word: &str) -> bool {
    let word = word.replace('\u{2019}', "'");
    if personal.contains(&word.to_lowercase()) {
        return true;
    }
    dict.check(&word) || (word.chars().next().is_some_and(char::is_uppercase) && dict.check(&word.to_lowercase()))
}

/// Notes past this size aren't spell checked (it runs on the UI thread).
const SPELL_MAX_BYTES: usize = 400_000;

/// Recomputes the active note's misspellings once typing has settled and
/// its text changed since the last check. Runs after every `update`.
pub fn refresh_spelling(state: &mut State) {
    if state.app_mode != AppMode::Markdown || !state.notes_spellcheck || state.edit_settled_at.is_some() {
        return;
    }
    let Some(dict) = state.spell_dict.clone() else { return };
    let Some(path) = active_file_path(state) else { return };
    let personal = &state.spell_personal;
    let Some(editor) = state.open_tabs.iter_mut().find_map(|t| match t {
        OpenTab::File(e) if e.path == path => Some(e.as_mut()),
        _ => None,
    }) else {
        return;
    };
    let revision = editor.revision();
    if editor.spell_revision == Some(revision) {
        return;
    }
    editor.spell_revision = Some(revision);
    let source = editor.document.text().to_string();
    if source.len() > SPELL_MAX_BYTES || editor.language != Some(syntax::Language::Markdown) {
        editor.spelling = Rc::new(Vec::new());
        return;
    }
    let rope = editor.document.text();
    let diags = misspellings(&source, |w| word_is_correct(&dict, personal, w))
        .into_iter()
        .map(|range| {
            let start = rope.byte_to_char(range.start);
            let end = rope.byte_to_char(range.end);
            let (sl, sc) = editor.document.line_col(start);
            let (el, ec) = editor.document.line_col(end);
            EditorDiagnostic {
                start: CursorPos { line: sl, col: sc },
                end: CursorPos { line: el, col: ec },
                // Red, the way every word processor marks spelling.
                severity: lsp::DiagnosticSeverity::ERROR,
                message: format!("Unknown word: {}", &source[range]),
            }
        })
        .collect();
    editor.spelling = Rc::new(diags);
}

/// Forgets every note's spelling results, so the next `refresh_spelling`
/// redoes them (the dictionary or the personal list changed).
pub fn invalidate_spelling(state: &mut State) {
    for tab in &mut state.open_tabs {
        if let OpenTab::File(editor) = tab {
            editor.spell_revision = None;
            if !state.notes_spellcheck {
                editor.spelling = Rc::new(Vec::new());
            }
        }
    }
}

/// Starts loading the dictionary, if spell checking is on and it isn't
/// loaded (or loading) yet.
pub fn ensure_spell_dict(state: &mut State) -> iced::Task<Message> {
    if state.app_mode != AppMode::Markdown || !state.notes_spellcheck || state.spell_dict.is_some() || state.spell_loading {
        return iced::Task::none();
    }
    state.spell_loading = true;
    state.spell_personal = load_personal_words();
    iced::Task::perform(async { load_spell_dict() }, Message::SpellDictLoaded)
}

/// The misspelled word at `line`/`col` of the active note, with suggestions
/// — for the editor's right-click menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellMenu {
    pub path: PathBuf,
    pub word: String,
    pub start: CursorPos,
    pub end: CursorPos,
    pub suggestions: Vec<String>,
}

pub fn spell_menu_at(state: &State, line: usize, col: usize) -> Option<SpellMenu> {
    if state.app_mode != AppMode::Markdown || !state.notes_spellcheck {
        return None;
    }
    let dict = state.spell_dict.as_ref()?;
    let path = active_file_path(state)?;
    let editor = find_editor(state, &path)?;
    let diag = editor
        .spelling
        .iter()
        .find(|d| d.start.line == line && d.start.col <= col && col <= d.end.col)?;
    let start = editor.document.char_index(diag.start.line, diag.start.col);
    let end = editor.document.char_index(diag.end.line, diag.end.col);
    let word = editor.document.text().slice(start..end).to_string();
    Some(SpellMenu { path, suggestions: dict.suggest(&word), word, start: diag.start, end: diag.end })
}

/// `Message::SpellReplace`: swaps the misspelled word for a suggestion.
pub fn spell_replace(state: &mut State, replacement: String) -> iced::Task<Message> {
    state.editor_ctx_menu = None;
    let Some(menu) = state.spell_menu.take() else { return iced::Task::none() };
    let Some(editor) = find_editor_mut(state, &menu.path) else { return iced::Task::none() };
    let start = editor.document.char_index(menu.start.line, menu.start.col);
    let end = editor.document.char_index(menu.end.line, menu.end.col);
    let rope = editor.document.text();
    if end > rope.len_chars() || rope.slice(start..end).to_string() != menu.word {
        return iced::Task::none();
    }
    let (a, b) = (rope.char_to_byte(start), rope.char_to_byte(end));
    editor.replace_byte_ranges(&[(a..b, replacement.clone())]);
    editor.cursor = editor.document.line_col(start + replacement.chars().count()).into();
    mark_edited(state, &menu.path);
    iced::Task::none()
}

/// `Message::SpellAddWord`: adds the word to the personal dictionary.
pub fn spell_add_word(state: &mut State) {
    state.editor_ctx_menu = None;
    let Some(menu) = state.spell_menu.take() else { return };
    state.spell_personal.insert(menu.word.replace('\u{2019}', "'").to_lowercase());
    save_personal_words(&state.spell_personal);
    invalidate_spelling(state);
    push_flash(state, format!("ADDED TO DICTIONARY // {}", menu.word.to_uppercase()));
}

pub fn toggle_spellcheck(state: &mut State) -> iced::Task<Message> {
    state.notes_spellcheck = !state.notes_spellcheck;
    persist_settings(state);
    invalidate_spelling(state);
    ensure_spell_dict(state)
}

#[cfg(test)]
#[path = "../tests/spell.rs"]
mod tests;
