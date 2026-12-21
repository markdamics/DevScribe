//! The leader-key layer's state and every action it runs (see
//! `crate::keymap` for the key table itself): tab cycling, split focus,
//! pickers, hover/signature help at the cursor, the inline diff overlay and
//! hunk jumps, git blame/staging, and copy-path/copy-as-Markdown — the
//! Neovim workflow from craftzdog's "agentic coding" setup, reshaped for a
//! non-modal editor.

use super::*;
use crate::keymap::{self, LeaderAction, Resolve};
use devscribe_core::git_cli;

/// How long the leader layer waits before showing which-key — Neovim's
/// `timeoutlen` is 500ms in that setup; a little shorter reads snappier
/// when the popup is the whole point of pausing.
pub const WHICH_KEY_DELAY: Duration = Duration::from_millis(400);

/// An in-progress leader sequence: the keys typed since the leader chord.
#[derive(Debug, Clone)]
pub struct LeaderState {
    pub seq: Vec<String>,
    /// Reset on every key, so which-key waits for a pause *after* the last
    /// key, not just after the leader itself.
    pub last_key_at: Instant,
}

impl LeaderState {
    pub fn which_key_due(&self) -> bool {
        self.last_key_at.elapsed() >= WHICH_KEY_DELAY
    }
}

/// The pickers `;;` can reopen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picker {
    Files,
    Grep,
    Diagnostics,
    Buffers,
}

pub fn leader_start(state: &mut State) {
    state.leader = Some(LeaderState { seq: Vec::new(), last_key_at: Instant::now() });
}

/// Feeds one typed key to the open sequence, running the binding once the
/// sequence completes one. An unknown sequence closes the layer with a
/// flash naming what was typed, so a typo isn't silently swallowed.
pub fn leader_key(state: &mut State, key: String) -> iced::Task<Message> {
    let Some(leader) = state.leader.as_mut() else {
        return iced::Task::none();
    };
    leader.seq.push(key);
    leader.last_key_at = Instant::now();
    match keymap::resolve(&leader.seq) {
        Resolve::Prefix => iced::Task::none(),
        Resolve::Action(action) => {
            state.leader = None;
            run_leader_action(state, action)
        }
        Resolve::Unknown => {
            let typed = keymap::display_keys(&leader.seq.iter().map(String::as_str).collect::<Vec<_>>());
            state.leader = None;
            push_flash(state, format!("NO BINDING FOR {typed}"));
            iced::Task::none()
        }
    }
}

/// The pane leader actions act on: whichever one last took a click or a
/// focus move, falling back to the primary pane once the split is gone.
pub fn leader_pane(state: &State) -> Pane {
    if state.active_pane == Pane::Split && state.split_tab.is_none() { Pane::Primary } else { state.active_pane }
}

pub fn run_leader_action(state: &mut State, action: LeaderAction) -> iced::Task<Message> {
    let pane = leader_pane(state);
    match action {
        LeaderAction::NewTab => return run_palette_action(state, PaletteAction::NewUntitledFile),
        LeaderAction::NextTab => return cycle_tab(state, 1),
        LeaderAction::PrevTab => return cycle_tab(state, -1),
        LeaderAction::SplitOpen => {
            if state.split_tab.is_none() {
                toggle_split_view(state);
            }
            if state.split_tab.is_some() {
                request_pane_focus(state, Pane::Split);
            }
        }
        LeaderAction::SplitClose => {
            if state.split_tab.is_some() {
                toggle_split_view(state);
            }
            request_pane_focus(state, Pane::Primary);
        }
        LeaderAction::FocusPane(forward) => {
            if state.split_tab.is_none() {
                push_flash(state, "NO SPLIT OPEN");
            } else {
                request_pane_focus(state, if forward { Pane::Split } else { Pane::Primary });
            }
        }
        LeaderAction::CloseSavedTabs => close_saved_tabs(state),
        LeaderAction::Hover => hover_at_cursor(state),
        LeaderAction::SignatureHelp => {
            if let Some(path) = active_file_path(state) {
                request_signature_help(state, &path);
            }
        }
        LeaderAction::PickFiles => return open_picker(state, Picker::Files),
        LeaderAction::PickGrep => return open_picker(state, Picker::Grep),
        LeaderAction::PickDiagnostics => return open_picker(state, Picker::Diagnostics),
        LeaderAction::PickBuffers => return open_picker(state, Picker::Buffers),
        LeaderAction::ReopenPicker => match state.last_picker {
            Some(picker) => return open_picker(state, picker),
            None => push_flash(state, "NO PICKER YET"),
        },
        LeaderAction::ToggleDiffOverlay => {
            state.diff_overlay = !state.diff_overlay;
            push_flash(state, if state.diff_overlay { "INLINE DIFF ON" } else { "INLINE DIFF OFF" });
        }
        LeaderAction::NextHunk | LeaderAction::PrevHunk => {
            let forward = action == LeaderAction::NextHunk;
            let moved = pane_file_path(state, pane)
                .and_then(|path| find_editor_mut(state, &path))
                .is_some_and(|editor| editor.jump_to_hunk(forward));
            if !moved {
                push_flash(state, "NO CHANGES");
            }
            return scroll_cursor_into_view(state, pane);
        }
        LeaderAction::BlameLine => return blame_line(state, pane),
        LeaderAction::StageHunk => return stage(state, pane, true),
        LeaderAction::StageFile => return stage(state, pane, false),
        LeaderAction::CopyRelativePath | LeaderAction::CopyAbsolutePath => {
            let absolute = action == LeaderAction::CopyAbsolutePath;
            let Some(path) = pane_file_path(state, pane) else {
                return iced::Task::none();
            };
            let line = find_editor(state, &path).map_or(0, |e| e.cursor.line);
            let text = path_with_line(&path, &state.root, line, absolute);
            push_toast(state, ToastKind::Success, format!("Copied {text}"));
            return iced::clipboard::write(text);
        }
        LeaderAction::CopySelectionMarkdown => {
            let Some(path) = pane_file_path(state, pane) else {
                return iced::Task::none();
            };
            let Some(editor) = find_editor(state, &path) else {
                return iced::Task::none();
            };
            // No selection copies the cursor's line — the smallest
            // useful "this, right here" for pasting into a chat.
            let (start, end) = editor.selection().unwrap_or_else(|| {
                let line = editor.cursor.line;
                (editor.document.char_index(line, 0), editor.document.char_index(line, usize::MAX))
            });
            let first_line = editor.document.line_col(start).0;
            let code = editor.document.text().slice(start..end).to_string();
            let block = markdown_code_block(&path, &state.root, first_line, &code);
            push_toast(state, ToastKind::Success, "Copied selection as Markdown");
            return iced::clipboard::write(block);
        }
    }
    iced::Task::none()
}

/// Ctrl+PageDown/PageUp and leader Tab/Shift+Tab: the next or previous
/// tab in tab-bar order, wrapping — Neovim's `Tab`/`Shift-Tab` in
/// craftzdog's setup. The search icon isn't a tab, so it's skipped.
pub fn cycle_tab(state: &mut State, step: i32) -> iced::Task<Message> {
    let mut keys: Vec<TabKey> = Vec::new();
    if state.chat_tab_open {
        keys.push(TabKey::Chat);
    }
    keys.extend(state.open_tabs.iter().map(OpenTab::key));
    if keys.is_empty() {
        return iced::Task::none();
    }
    let current = focused_tab(state).and_then(|k| keys.iter().position(|x| x == k));
    let next = match current {
        Some(i) => (i as i32 + step).rem_euclid(keys.len() as i32) as usize,
        None => 0,
    };
    let key = keys[next].clone();
    switch_to_tab(state, &key)
}

/// Asks `pane`'s canvas to take keyboard focus (and every other canvas to
/// drop it) on the next key event — see `EditorCanvas::focus_request`.
pub fn request_pane_focus(state: &mut State, pane: Pane) {
    state.active_pane = pane;
    state.focus_request_gen += 1;
    state.focus_request = Some((pane, state.focus_request_gen));
}

/// craftzdog's `<leader>bd`: close every tab you aren't looking at whose
/// buffer is saved. Unsaved buffers, pinned tabs, the active tab and the
/// split pane's tab all stay.
pub fn close_saved_tabs(state: &mut State) {
    let keep_active = state.active_tab.clone();
    let keep_split = state.split_tab.clone();
    let doomed: Vec<TabKey> = state
        .open_tabs
        .iter()
        .filter(|tab| match tab {
            OpenTab::File(editor) => !editor.document.is_dirty(),
            OpenTab::Diff(_) | OpenTab::History(_) => true,
        })
        .map(OpenTab::key)
        .filter(|key| Some(key) != keep_active.as_ref() && Some(key) != keep_split.as_ref() && !is_tab_pinned(state, key))
        .collect();
    let closed = doomed.len();
    for key in &doomed {
        close_tab(state, key);
    }
    push_flash(state, format!("CLOSED {closed} SAVED TAB{}", if closed == 1 { "" } else { "S" }));
    persist_session(state);
}

/// `K`: the LSP hover for the cursor's own position, in the same popup a
/// mouse dwell opens.
fn hover_at_cursor(state: &mut State) {
    let Some(path) = active_file_path(state) else {
        return;
    };
    if !lsp_ready_for(state, &path) {
        push_flash(state, "LANGUAGE SERVER NOT READY");
        return;
    }
    let Some(uri) = lsp_uri(&path) else {
        return;
    };
    let Some(editor) = find_editor_mut(state, &path) else {
        return;
    };
    let pos = editor.cursor;
    editor.clear_hover();
    editor.mark_hover_requested(pos);
    let character = char_col_to_utf16_col(&editor.document.line_text(pos.line), pos.col);
    if let Some(sender) = lsp_sender_for(state, &path) {
        let _ = sender.try_send(LspCommand::Hover { uri, line: pos.line as u32, character });
    }
}

fn open_picker(state: &mut State, picker: Picker) -> iced::Task<Message> {
    state.last_picker = Some(picker);
    match picker {
        Picker::Files | Picker::Buffers => {
            state.quick_open_scope = if picker == Picker::Buffers { QuickOpenScope::Buffers } else { QuickOpenScope::AllFiles };
            if state.quick_open_open {
                // Already open (as the other kind): switch kinds in place
                // instead of toggling it shut.
                state.quick_open_query.clear();
                state.quick_open_selected = 0;
                return iced::widget::operation::focus(quick_open_query_id());
            }
            update(state, Message::ToggleQuickOpen)
        }
        Picker::Grep => update(state, Message::FocusSearchTab),
        Picker::Diagnostics => {
            if state.problems_panel_open {
                iced::Task::none()
            } else {
                update(state, Message::ToggleProblemsPanel)
            }
        }
    }
}

fn blame_line(state: &mut State, pane: Pane) -> iced::Task<Message> {
    let Some((path, line)) = git_target(state, pane) else {
        return iced::Task::none();
    };
    let root = state.root.clone();
    iced::Task::perform(git_cli::blame_line(root, path, line + 1), Message::GitBlameDone)
}

fn stage(state: &mut State, pane: Pane, hunk: bool) -> iced::Task<Message> {
    let Some((path, line)) = git_target(state, pane) else {
        return iced::Task::none();
    };
    let root = state.root.clone();
    if hunk {
        iced::Task::perform(git_cli::toggle_stage_hunk(root, path, line + 1), Message::GitStageDone)
    } else {
        iced::Task::perform(git_cli::toggle_stage_file(root, path), Message::GitStageDone)
    }
}

/// The saved file and 0-based cursor line a git action applies to. Git
/// reads the file on disk, so an unsaved buffer would blame or stage
/// something other than what's on screen — refuse with a flash instead.
fn git_target(state: &mut State, pane: Pane) -> Option<(PathBuf, usize)> {
    if state.repo.is_none() {
        push_flash(state, "NOT A GIT REPOSITORY");
        return None;
    }
    let path = pane_file_path(state, pane)?;
    let editor = find_editor(state, &path)?;
    // An untitled buffer has nothing on disk for git to read.
    editor.document.path()?;
    if editor.document.is_dirty() {
        push_flash(state, "SAVE FIRST \u{2014} GIT READS THE FILE ON DISK");
        return None;
    }
    Some((path, editor.cursor.line))
}

/// craftzdog's `<leader>yf` / `<leader>yp` format: `src/main.rs#L12`
/// (relative to the project root) or the absolute path, 1-based line.
pub fn path_with_line(path: &Path, root: &Path, line: usize, absolute: bool) -> String {
    let shown = if absolute { path.to_path_buf() } else { path.strip_prefix(root).unwrap_or(path).to_path_buf() };
    format!("{}#L{}", shown.display(), line + 1)
}

/// The fence language for `path`: the short names the article's
/// `<leader>cc` uses (`tsx`, `ts`, ...), otherwise the extension itself,
/// with the handful whose extension isn't the conventional fence name
/// spelled out.
pub fn fence_language(path: &Path) -> String {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "rs" => "rust".into(),
        "py" => "python".into(),
        "kt" | "kts" => "kotlin".into(),
        "md" => "markdown".into(),
        "yml" => "yaml".into(),
        "sh" | "bash" | "zsh" => "sh".into(),
        "h" | "hpp" | "cc" | "cxx" => "cpp".into(),
        other => other.into(),
    }
}

/// `<leader>cc`: `code` as a fenced block tagged with its file and
/// starting line, so an agent pasted the block knows exactly where it came
/// from: ```` ```rust filename="src/main.rs" line=12 ````.
pub fn markdown_code_block(path: &Path, root: &Path, first_line: usize, code: &str) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path).display().to_string();
    let body = code.strip_suffix('\n').unwrap_or(code);
    // A fence longer than any backtick run inside the code, so code that
    // itself contains ``` can't close the block early.
    let longest_run = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest_run.max(2) + 1);
    format!("{fence}{} filename=\"{rel}\" line={}\n{body}\n{fence}\n", fence_language(path), first_line + 1)
}

impl EditorState {
    /// `]c` / `[c`: moves the cursor to the first line of the next or
    /// previous run of changed lines (`gutter_marks`, the diff against
    /// `HEAD`), wrapping at either end. Returns whether there was one.
    pub fn jump_to_hunk(&mut self, forward: bool) -> bool {
        let starts: Vec<usize> = self
            .gutter_marks
            .iter()
            .enumerate()
            .filter(|(i, mark)| {
                mark.is_some()
                    && (*i == 0
                        || self.gutter_marks[i - 1].is_none()
                        || matches!(mark, Some(GutterMark::RemovedAbove { .. })))
            })
            .map(|(i, _)| i)
            .collect();
        if starts.is_empty() {
            return false;
        }
        let here = self.cursor.line;
        let target = if forward {
            starts.iter().copied().find(|&l| l > here).unwrap_or(starts[0])
        } else {
            starts.iter().rev().copied().find(|&l| l < here).unwrap_or(*starts.last().unwrap_or(&0))
        };
        self.click(target, 0, false);
        true
    }
}
