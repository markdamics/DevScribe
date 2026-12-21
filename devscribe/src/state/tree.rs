//! The sidebar file tree's behavior: the flattened list of visible rows
//! (filter, compact folder chains, inline drafts), keyboard navigation,
//! drag-and-drop moves with undo, cut/copy/paste/duplicate, auto-reveal of
//! the active file, and the branch / pull / push actions behind the
//! sidebar header's git row.
//!
//! Rendering lives in `ui/sidebar.rs`; it draws exactly the rows
//! `visible_rows` returns, in order, each `sidebar_row_h` tall — which is
//! what lets keyboard navigation and scroll-into-view work out a row's
//! position without measuring the widget tree.

use super::*;
use crate::fs_tree::Lang;

/// Padding above the first tree row inside the tree's scrollable. Shared
/// with `ui/sidebar.rs` so scroll-into-view math matches the layout.
pub const TREE_PAD_TOP: f32 = 8.0;

/// How far (px) the pointer must travel with the button held on a tree row
/// before it counts as a drag rather than a click.
const DRAG_THRESHOLD: f32 = 5.0;

/// A tree row being dragged — see `State::tree_drag`.
#[derive(Debug, Clone)]
pub struct TreeDrag {
    pub source: PathBuf,
    pub origin: iced::Point,
    /// Only once this is set (the pointer travelled past `DRAG_THRESHOLD`)
    /// does a release count as a drop.
    pub moved: bool,
}

/// A path cut or copied in the tree, waiting for a paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeClipboard {
    pub path: PathBuf,
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeClipOp {
    Cut,
    Copy,
    Paste,
}

/// The non-text keys `global_keys` forwards when no widget captured them —
/// the tree consumes them while it has focus; Up/Down otherwise still move
/// the palette/quick-open selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Rename,
    Delete,
}

/// Which section a collapsed-sidebar rail icon opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailTarget {
    Explorer,
    Search,
    Changes,
    Chat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRowKind {
    Dir { collapsed: bool },
    File { lang: Lang },
    /// The inline new-file/new-folder input, placed first in `path`'s
    /// children (`path` is the target directory).
    NewDraft,
    /// The inline rename input standing in for `path`'s own row.
    RenameDraft,
    /// "Delete this?" confirm row standing in for `path`'s own row.
    ConfirmDelete,
}

/// One rendered tree row. For a compacted folder chain (`a/b/c`), `path`
/// is the deepest folder and `label` the joined names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub label: String,
    pub depth: usize,
    pub kind: TreeRowKind,
}

impl TreeRow {
    /// Rows keyboard navigation can land on (not drafts/confirm rows).
    pub fn is_entry(&self) -> bool {
        matches!(self.kind, TreeRowKind::Dir { .. } | TreeRowKind::File { .. })
    }
}

pub fn tree_scroll_id() -> iced::widget::Id {
    iced::widget::Id::new("tree-scroll")
}

pub fn tree_filter_input_id() -> iced::widget::Id {
    iced::widget::Id::new("tree-filter-input")
}

/// The active filter query, lowercased — `None` when there's no filter or
/// it's blank.
fn filter_query(state: &State) -> Option<String> {
    state.tree_filter.as_deref().map(str::trim).filter(|q| !q.is_empty()).map(str::to_lowercase)
}

struct Filter<'a> {
    query: String,
    root: &'a Path,
    /// Directories with at least one matching descendant.
    has_match: HashSet<PathBuf>,
}

impl Filter<'_> {
    /// A query containing `/` matches against the project-relative path,
    /// anything else against the entry's own name.
    fn matches(&self, path: &Path, name: &str) -> bool {
        if self.query.contains('/') {
            let rel = path.strip_prefix(self.root).unwrap_or(path);
            rel.to_string_lossy().to_lowercase().contains(&self.query)
        } else {
            name.to_lowercase().contains(&self.query)
        }
    }

    fn mark(&mut self, nodes: &[Node]) -> bool {
        let mut any = false;
        for node in nodes {
            match node {
                Node::File { name, path, .. } => any |= self.matches(path, name),
                Node::Dir { name, path, children } => {
                    if self.mark(children) {
                        self.has_match.insert(path.clone());
                        any = true;
                    }
                    any |= self.matches(path, name);
                }
            }
        }
        any
    }

    fn shows(&self, node: &Node) -> bool {
        match node {
            Node::File { name, path, .. } => self.matches(path, name),
            Node::Dir { name, path, .. } => self.has_match.contains(path) || self.matches(path, name),
        }
    }
}

struct RowsCtx<'a> {
    state: &'a State,
    filter: Option<Filter<'a>>,
    out: Vec<TreeRow>,
}

impl RowsCtx<'_> {
    /// `filtered`: whether `nodes` are still subject to the filter (false
    /// inside a folder whose own name matched — its whole subtree shows).
    fn push(&mut self, nodes: &[Node], depth: usize, filtered: bool) {
        for node in nodes {
            let active_filter = self.filter.as_ref().filter(|_| filtered);
            if active_filter.is_some_and(|f| !f.shows(node)) {
                continue;
            }
            match node {
                Node::File { name, path, lang } => {
                    let kind = self.entry_kind(path, TreeRowKind::File { lang: *lang });
                    self.out.push(TreeRow { path: path.clone(), label: name.clone(), depth, kind });
                }
                Node::Dir { name, path, children } => self.push_dir(name, path, children, depth, filtered),
            }
        }
    }

    fn push_dir(&mut self, name: &str, path: &Path, children: &[Node], depth: usize, filtered: bool) {
        let state = self.state;
        let mut label = name.to_string();
        let (mut path, mut children, mut filtered) = (path, children, filtered);
        // Whether the filter forces this folder open: it has matches below.
        let mut forced_open = false;
        loop {
            let filter = self.filter.as_ref().filter(|_| filtered);
            if let Some(f) = filter {
                forced_open = f.has_match.contains(path);
                // A folder matched by its own name shows its whole subtree.
                if f.matches(path, path.file_name().and_then(|n| n.to_str()).unwrap_or_default()) {
                    filtered = false;
                }
            }
            if !state.compact_folders || draft_targets_dir(state, path) || draft_renames(state, path) {
                break;
            }
            let filter = self.filter.as_ref().filter(|_| filtered);
            let mut visible = children.iter().filter(|c| filter.is_none_or(|f| f.shows(c)));
            let (Some(Node::Dir { name: child_name, path: child_path, children: grandchildren }), None) = (visible.next(), visible.next()) else {
                break;
            };
            // Don't fold a chain through a folder the user can see is
            // collapsed — the collapse would be invisible.
            if !forced_open && state.collapsed_dirs.contains(path) {
                break;
            }
            label.push('/');
            label.push_str(child_name);
            path = child_path;
            children = grandchildren;
        }
        let collapsed = !forced_open && state.collapsed_dirs.contains(path);
        let kind = self.entry_kind(path, TreeRowKind::Dir { collapsed });
        self.out.push(TreeRow { path: path.to_path_buf(), label, depth, kind });
        if !collapsed {
            if draft_targets_dir(state, path) {
                self.out.push(TreeRow { path: path.to_path_buf(), label: String::new(), depth: depth + 1, kind: TreeRowKind::NewDraft });
            }
            self.push(children, depth + 1, filtered);
        }
    }

    fn entry_kind(&self, path: &Path, normal: TreeRowKind) -> TreeRowKind {
        if draft_renames(self.state, path) {
            TreeRowKind::RenameDraft
        } else if self.state.tree_pending_delete.as_deref() == Some(path) {
            TreeRowKind::ConfirmDelete
        } else {
            normal
        }
    }
}

fn draft_targets_dir(state: &State, dir: &Path) -> bool {
    state.draft.as_ref().is_some_and(|d| d.kind != DraftKind::Rename && d.dir == dir)
}

fn draft_renames(state: &State, path: &Path) -> bool {
    state.draft.as_ref().is_some_and(|d| d.kind == DraftKind::Rename && d.target.as_deref() == Some(path))
}

/// Every tree row to draw, top to bottom.
pub fn visible_rows(state: &State) -> Vec<TreeRow> {
    let filter = filter_query(state).map(|query| {
        let mut f = Filter { query, root: &state.root, has_match: HashSet::new() };
        f.mark(&state.tree);
        f
    });
    let mut ctx = RowsCtx { state, filter, out: Vec::new() };
    if draft_targets_dir(state, &state.root) {
        ctx.out.push(TreeRow { path: state.root.clone(), label: String::new(), depth: 0, kind: TreeRowKind::NewDraft });
    }
    ctx.push(&state.tree, 0, true);
    ctx.out
}

/// The git status to show on each folder: the kind shared by every changed
/// file under it, or `Modified` when they differ.
pub fn dir_change_kinds(state: &State) -> HashMap<PathBuf, ChangeKind> {
    let mut out: HashMap<PathBuf, ChangeKind> = HashMap::new();
    for entry in &state.changed_files {
        let mut dir = entry.path.parent();
        while let Some(d) = dir {
            if !d.starts_with(&state.root) || d == state.root {
                break;
            }
            out.entry(d.to_path_buf())
                .and_modify(|k| {
                    if *k != entry.kind {
                        *k = ChangeKind::Modified;
                    }
                })
                .or_insert(entry.kind);
            dir = d.parent();
        }
    }
    out
}

/// Best guess at the tree viewport's height before the scrollable has
/// reported one (it only does once its content overflows).
fn viewport_height(state: &State) -> f32 {
    state.tree_viewport_h.unwrap_or_else(|| (state.window_height - 320.0).max(120.0))
}

/// Scrolls the tree just enough to bring `path`'s row into view. A no-op
/// when it's already visible or not in the tree at all.
pub fn scroll_tree_to(state: &mut State, path: &Path) -> iced::Task<Message> {
    let rows = visible_rows(state);
    let Some(index) = rows.iter().position(|r| r.path == path && r.is_entry()) else {
        return iced::Task::none();
    };
    let row_h = state.density.sidebar_row_h();
    let top = TREE_PAD_TOP + index as f32 * row_h;
    let bottom = top + row_h;
    let view_h = viewport_height(state);
    let offset = state.tree_scroll_offset;
    let target = if top < offset {
        top - TREE_PAD_TOP
    } else if bottom > offset + view_h {
        bottom - view_h + TREE_PAD_TOP
    } else {
        return iced::Task::none();
    };
    let target = target.max(0.0);
    state.tree_scroll_offset = target;
    iced::widget::operation::scroll_to(tree_scroll_id(), iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: target })
}

/// Expands every folder above `path` and scrolls it into view.
pub fn reveal_in_tree(state: &mut State, path: &Path) -> iced::Task<Message> {
    if !path.starts_with(&state.root) {
        return iced::Task::none();
    }
    let mut dir = path.parent();
    while let Some(d) = dir {
        if !d.starts_with(&state.root) || d == state.root {
            break;
        }
        state.collapsed_dirs.remove(d);
        dir = d.parent();
    }
    scroll_tree_to(state, path)
}

/// Called by `update` whenever the active file changes: with the setting
/// on, the tree follows it.
pub fn auto_reveal(state: &mut State, path: &Path) -> iced::Task<Message> {
    if !state.auto_reveal_in_tree || state.app_mode != AppMode::Code || state.welcome_open {
        return iced::Task::none();
    }
    state.tree_cursor = Some(path.to_path_buf());
    reveal_in_tree(state, path)
}

/// Opens a file row (or hands an image to the OS viewer), toggles a
/// folder row.
fn activate(state: &mut State, path: &Path) -> iced::Task<Message> {
    if path.is_dir() {
        if !state.collapsed_dirs.remove(path) {
            state.collapsed_dirs.insert(path.to_path_buf());
        }
        persist_session(state);
        iced::Task::none()
    } else if fs_tree::is_image(path) {
        iced::Task::done(Message::OpenImageExternally(path.to_path_buf()))
    } else {
        open_or_focus_file(state, path.to_path_buf());
        iced::Task::none()
    }
}

/// A left press on a tree row: focus the tree, move the cursor there,
/// activate the row, and arm a possible drag.
pub fn tree_press(state: &mut State, path: PathBuf) -> iced::Task<Message> {
    state.tree_focused = true;
    state.tree_pending_delete = None;
    state.tree_cursor = Some(path.clone());
    state.tree_drag = Some(TreeDrag { source: path.clone(), origin: state.mouse_pos, moved: false });
    activate(state, &path)
}

/// Promotes an armed drag to a real one once the pointer has travelled
/// far enough — called on every `MouseMoved`.
pub fn tree_drag_moved(state: &mut State) {
    let pos = state.mouse_pos;
    if let Some(drag) = state.tree_drag.as_mut()
        && !drag.moved
        && (pos.x - drag.origin.x).hypot(pos.y - drag.origin.y) > DRAG_THRESHOLD
    {
        drag.moved = true;
    }
}

/// Where a drop would land right now: the hovered folder, a hovered
/// file's folder, or the project root over empty tree space. `None` when
/// that's not a valid destination for `source` (its own folder, or inside
/// itself).
pub fn drop_target(state: &State) -> Option<PathBuf> {
    let drag = state.tree_drag.as_ref().filter(|d| d.moved)?;
    let target = match &state.tree_hover {
        Some(path) if path.is_dir() => path.clone(),
        Some(path) => path.parent()?.to_path_buf(),
        None if state.tree_area_hovered => state.root.clone(),
        None => return None,
    };
    let invalid = drag.source.parent() == Some(target.as_path()) || target.starts_with(&drag.source);
    (!invalid).then_some(target)
}

/// A mouse release (on a row, the tree background, or anywhere in the
/// window): performs the drop if a drag was in progress. Idempotent, since
/// one release can arrive through several of those routes.
pub fn tree_drag_finish(state: &mut State) {
    let target = drop_target(state);
    let Some(drag) = state.tree_drag.take() else {
        return;
    };
    if let Some(target) = target.filter(|_| drag.moved) {
        move_into(state, &drag.source, &target);
    }
}

/// Moves `source` into `dir`, keeping open tabs and folder collapse state
/// attached, and offers an undo.
pub fn move_into(state: &mut State, source: &Path, dir: &Path) {
    let Some(name) = source.file_name() else {
        return;
    };
    let dest = dir.join(name);
    let label = name.to_string_lossy().into_owned();
    if dest.exists() {
        push_toast(state, ToastKind::Error, format!("{label} already exists there"));
        return;
    }
    if let Err(err) = std::fs::rename(source, &dest) {
        push_toast(state, ToastKind::Error, format!("Couldn't move {label}: {err}"));
        return;
    }
    after_move(state, source, &dest);
    let rel_dir = dir.strip_prefix(&state.root).unwrap_or(dir).display().to_string();
    let rel_dir = if rel_dir.is_empty() { "project root".to_string() } else { format!("{rel_dir}/") };
    push_toast_with_action(
        state,
        ToastKind::Success,
        format!("Moved {label} to {rel_dir}"),
        "Undo",
        Message::TreeUndoMove { from: dest, to: source.to_path_buf() },
    );
}

/// Moves `from` back to `to` — the move toast's "Undo".
pub fn undo_move(state: &mut State, from: PathBuf, to: PathBuf) {
    if to.exists() {
        push_toast(state, ToastKind::Error, "Can't undo: something already exists at the original location");
        return;
    }
    match std::fs::rename(&from, &to) {
        Ok(()) => {
            after_move(state, &from, &to);
            push_flash(state, "MOVE UNDONE");
        }
        Err(err) => push_toast(state, ToastKind::Error, format!("Couldn't undo the move: {err}")),
    }
}

/// Bookkeeping after `old` was renamed/moved to `new` on disk.
pub fn after_move(state: &mut State, old: &Path, new: &Path) {
    rename_open_tabs_under(state, old, new);
    let moved: Vec<PathBuf> = state.collapsed_dirs.iter().filter(|p| p.starts_with(old)).cloned().collect();
    for path in moved {
        state.collapsed_dirs.remove(&path);
        if let Ok(rel) = path.strip_prefix(old) {
            state.collapsed_dirs.insert(new.join(rel));
        }
    }
    if let Some(parent) = new.parent() {
        state.collapsed_dirs.remove(parent);
    }
    if state.tree_cursor.as_deref().is_some_and(|c| c.starts_with(old)) {
        state.tree_cursor = Some(new.to_path_buf());
    }
    if state.tree_clipboard.as_ref().is_some_and(|c| c.path.starts_with(old)) {
        state.tree_clipboard = None;
    }
    refresh_tree(state);
    refresh_changed_files(state);
    persist_session(state);
}

/// `rename_open_tab` for every open tab at or under `old` — a folder
/// rename/move carries the files open inside it along.
pub fn rename_open_tabs_under(state: &mut State, old: &Path, new: &Path) {
    let mut paths: Vec<PathBuf> = state
        .open_tabs
        .iter()
        .filter_map(|t| match t.key() {
            TabKey::File(p) | TabKey::Diff(p) | TabKey::History(p) => Some(p),
            TabKey::Search | TabKey::Chat => None,
        })
        .filter(|p| p.starts_with(old))
        .collect();
    paths.sort();
    paths.dedup();
    for path in paths {
        let Ok(rel) = path.strip_prefix(old) else {
            continue;
        };
        let target = if rel.as_os_str().is_empty() { new.to_path_buf() } else { new.join(rel) };
        rename_open_tab(state, &path, &target);
    }
}

/// `dir/name` if that's free, else `dir/"stem copy.ext"`,
/// `dir/"stem copy 2.ext"`, … — for paste and duplicate.
pub fn unique_destination(dir: &Path, source: &Path) -> PathBuf {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let first = dir.join(&name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match (source.is_dir(), name.rfind('.')) {
        (false, Some(i)) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    (1..)
        .map(|n| if n == 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {n}{ext}") })
        .map(|candidate| dir.join(candidate))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Copies a file, or a folder recursively.
pub fn copy_recursive(source: &Path, dest: &Path) -> std::io::Result<()> {
    if dest.starts_with(source) {
        return Err(std::io::Error::other("can't copy a folder into itself"));
    }
    if source.is_dir() {
        std::fs::create_dir(dest)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(source, dest).map(|_| ())
    }
}

/// The folder an action on `target` works in: the folder itself, a file's
/// parent, or the root.
pub fn target_dir(state: &State, target: Option<&Path>) -> PathBuf {
    match target {
        Some(path) if path.is_dir() => path.to_path_buf(),
        Some(path) => path.parent().map(Path::to_path_buf).unwrap_or_else(|| state.root.clone()),
        None => state.root.clone(),
    }
}

/// Cut / Copy / Paste. `target` is the context-menu row; `None` means a
/// keyboard shortcut, which acts on the tree cursor and only while the
/// tree has focus.
pub fn tree_clipboard_op(state: &mut State, op: TreeClipOp, target: Option<PathBuf>) -> iced::Task<Message> {
    state.ctx_menu = None;
    let from_keyboard = target.is_none();
    if from_keyboard && (!state.tree_focused || state.app_mode != AppMode::Code) {
        return iced::Task::none();
    }
    let target = target.or_else(|| state.tree_cursor.clone());
    match op {
        TreeClipOp::Cut | TreeClipOp::Copy => {
            let Some(path) = target else {
                return iced::Task::none();
            };
            let cut = op == TreeClipOp::Cut;
            let name = path.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_default();
            push_flash(state, format!("{} // {name}", if cut { "CUT" } else { "COPIED" }));
            state.tree_clipboard = Some(TreeClipboard { path, cut });
            iced::Task::none()
        }
        TreeClipOp::Paste => paste(state, target.as_deref()),
    }
}

fn paste(state: &mut State, target: Option<&Path>) -> iced::Task<Message> {
    let Some(clip) = state.tree_clipboard.clone() else {
        return iced::Task::none();
    };
    let dir = target_dir(state, target);
    let name = clip.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !clip.path.exists() {
        state.tree_clipboard = None;
        push_toast(state, ToastKind::Error, format!("{name} no longer exists"));
        return iced::Task::none();
    }
    if dir.starts_with(&clip.path) {
        push_toast(state, ToastKind::Error, format!("Can't paste {name} into itself"));
        return iced::Task::none();
    }
    let dest = if clip.cut {
        if clip.path.parent() == Some(dir.as_path()) {
            state.tree_clipboard = None;
            return iced::Task::none();
        }
        let dest = dir.join(&name);
        if dest.exists() {
            push_toast(state, ToastKind::Error, format!("{name} already exists there"));
            return iced::Task::none();
        }
        if let Err(err) = std::fs::rename(&clip.path, &dest) {
            push_toast(state, ToastKind::Error, format!("Couldn't move {name}: {err}"));
            return iced::Task::none();
        }
        state.tree_clipboard = None;
        after_move(state, &clip.path, &dest);
        dest
    } else {
        let dest = unique_destination(&dir, &clip.path);
        if let Err(err) = copy_recursive(&clip.path, &dest) {
            push_toast(state, ToastKind::Error, format!("Couldn't paste {name}: {err}"));
            return iced::Task::none();
        }
        refresh_tree(state);
        refresh_changed_files(state);
        dest
    };
    let label = dest.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_default();
    push_flash(state, format!("PASTED // {label}"));
    state.tree_cursor = Some(dest.clone());
    reveal_in_tree(state, &dest)
}

/// Copies `path` next to itself as "name copy".
pub fn duplicate(state: &mut State, path: PathBuf) -> iced::Task<Message> {
    state.ctx_menu = None;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| state.root.clone());
    let dest = unique_destination(&dir, &path);
    if let Err(err) = copy_recursive(&path, &dest) {
        push_toast(state, ToastKind::Error, format!("Couldn't duplicate: {err}"));
        return iced::Task::none();
    }
    refresh_tree(state);
    refresh_changed_files(state);
    let label = dest.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_default();
    push_flash(state, format!("DUPLICATED // {label}"));
    state.tree_cursor = Some(dest.clone());
    reveal_in_tree(state, &dest)
}

/// Arrow keys & co. while the tree has focus.
pub fn tree_nav(state: &mut State, key: NavKey) -> iced::Task<Message> {
    if let Some(pending) = state.tree_pending_delete.take() {
        if key == NavKey::Enter {
            delete_path(state, pending);
        }
        return iced::Task::none();
    }
    let rows: Vec<TreeRow> = visible_rows(state).into_iter().filter(TreeRow::is_entry).collect();
    if rows.is_empty() {
        return iced::Task::none();
    }
    let current = state.tree_cursor.as_ref().and_then(|c| rows.iter().position(|r| &r.path == c));
    let Some(index) = current else {
        // First key press: land on the active file (or the top) without moving.
        let start = active_file_path(state).and_then(|a| rows.iter().position(|r| r.path == a)).unwrap_or(0);
        let path = rows[start].path.clone();
        state.tree_cursor = Some(path.clone());
        return scroll_tree_to(state, &path);
    };
    let row = rows[index].clone();
    let page = (viewport_height(state) / state.density.sidebar_row_h()).floor().max(1.0) as usize;
    let last = rows.len() - 1;
    let new_index = match key {
        NavKey::Up => index.saturating_sub(1),
        NavKey::Down => (index + 1).min(last),
        NavKey::Home => 0,
        NavKey::End => last,
        NavKey::PageUp => index.saturating_sub(page),
        NavKey::PageDown => (index + page).min(last),
        NavKey::Left => match row.kind {
            TreeRowKind::Dir { collapsed: false } => {
                state.collapsed_dirs.insert(row.path.clone());
                persist_session(state);
                index
            }
            _ => rows[..index].iter().rposition(|r| r.depth + 1 == row.depth).unwrap_or(index),
        },
        NavKey::Right => match row.kind {
            TreeRowKind::Dir { collapsed: true } => {
                state.collapsed_dirs.remove(&row.path);
                persist_session(state);
                index
            }
            TreeRowKind::Dir { collapsed: false } if rows.get(index + 1).is_some_and(|r| r.depth > row.depth) => index + 1,
            _ => index,
        },
        NavKey::Enter => return activate(state, &row.path),
        NavKey::Rename => return begin_rename(state, row.path),
        NavKey::Delete => {
            state.tree_pending_delete = Some(row.path);
            return iced::Task::none();
        }
    };
    let path = rows[new_index].path.clone();
    state.tree_cursor = Some(path.clone());
    scroll_tree_to(state, &path)
}

/// Esc while the tree has focus backs out one level: a pending delete,
/// then a drag, then the filter. Returns whether it consumed the key.
pub fn tree_escape(state: &mut State) -> bool {
    if !state.tree_focused {
        return false;
    }
    if state.tree_pending_delete.take().is_some() || state.tree_drag.take().is_some() {
        return true;
    }
    if state.tree_filter.take().is_some() {
        return true;
    }
    false
}

/// A printable key typed while the tree has focus starts filtering, the
/// way typing into a list does in most file managers.
pub fn tree_type_to_filter(state: &mut State, key: &str) -> Option<iced::Task<Message>> {
    let overlay_open = state.palette_open || state.quick_open_open || state.settings_open || state.ctx_menu.is_some();
    if !state.tree_focused || overlay_open || state.app_mode != AppMode::Code || state.welcome_open || state.draft.is_some() {
        return None;
    }
    if key.chars().count() != 1 || key.trim().is_empty() {
        return None;
    }
    state.tree_filter = Some(format!("{}{key}", state.tree_filter.as_deref().unwrap_or_default()));
    Some(focus_filter_input())
}

pub fn focus_filter_input() -> iced::Task<Message> {
    iced::Task::batch([
        iced::widget::operation::focus(tree_filter_input_id()),
        iced::widget::operation::move_cursor_to_end(tree_filter_input_id()),
    ])
}

/// Enter in the filter box: opens the cursor row if it's a visible file,
/// else the first matching file.
pub fn tree_filter_submit(state: &mut State) -> iced::Task<Message> {
    let rows = visible_rows(state);
    let is_file = |r: &&TreeRow| matches!(r.kind, TreeRowKind::File { .. });
    let pick = state
        .tree_cursor
        .as_ref()
        .and_then(|c| rows.iter().filter(is_file).find(|r| &r.path == c))
        .or_else(|| rows.iter().find(is_file))
        .map(|r| r.path.clone());
    match pick {
        Some(path) => {
            state.tree_cursor = Some(path.clone());
            activate(state, &path)
        }
        None => iced::Task::none(),
    }
}

/// Opens the sidebar on the section a collapsed-rail icon names.
pub fn rail_open(state: &mut State, target: RailTarget) -> iced::Task<Message> {
    match target {
        RailTarget::Explorer => {
            state.sidebar_collapsed = false;
            state.tree_focused = true;
            persist_session(state);
            iced::Task::none()
        }
        RailTarget::Changes => {
            state.sidebar_collapsed = false;
            state.changes_panel_open = true;
            persist_session(state);
            iced::Task::none()
        }
        RailTarget::Search => iced::Task::done(Message::FocusSearchTab),
        RailTarget::Chat => iced::Task::done(Message::ChatToggle),
    }
}

/// Re-reads everything git-derived after a branch switch / pull / push.
pub fn refresh_git(state: &mut State) {
    state.repo = Repo::open(&state.root);
    refresh_changed_files(state);
    refresh_tree(state);
}

pub fn git_task(
    state: &mut State,
    label: &'static str,
    run: impl Future<Output = Result<String, String>> + Send + 'static,
) -> iced::Task<Message> {
    if state.git_busy.is_some() {
        return iced::Task::none();
    }
    state.git_busy = Some(label);
    state.branch_menu = None;
    iced::Task::perform(run, Message::GitOpDone)
}

#[cfg(test)]
#[path = "../tests/tree.rs"]
mod tests;
