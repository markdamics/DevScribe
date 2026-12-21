//! Noticing that a file changed on disk behind an open buffer's back.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskStamp {
    modified: Option<std::time::SystemTime>,
    len: u64,
}

impl DiskStamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self { modified: meta.modified().ok(), len: meta.len() })
    }
}

/// The file's content as this buffer last loaded or saved it. Lives outside
/// `Document` because undo swaps that out, and undoing doesn't change what's
/// on disk.
#[derive(Debug, Clone, Default)]
pub struct DiskBase {
    /// Spares reading the file again while it's untouched.
    stamp: Option<DiskStamp>,
    text: Option<ropey::Rope>,
}

impl DiskBase {
    /// For a buffer that was just loaded or saved.
    pub fn current(document: &Document) -> Self {
        match document.path() {
            Some(path) => Self { stamp: DiskStamp::of(path), text: Some(document.text().clone()) },
            None => Self::default(),
        }
    }
}

impl EditorState {
    /// Whether the file holds something this buffer has never seen, so that
    /// saving would destroy it. A file that merely got touched, that already
    /// matches the buffer, or that's gone is no conflict.
    pub fn changed_on_disk(&mut self) -> bool {
        let Some(path) = self.document.path() else {
            return false;
        };
        let Some(stamp) = DiskStamp::of(path) else {
            return false;
        };
        if self.disk.stamp.as_ref() == Some(&stamp) {
            return false;
        }
        // Unreadable now (say, replaced by a binary file) is a change too.
        let Ok(on_disk) = self.document.reread() else {
            return true;
        };
        if on_disk.text() != self.document.text() && self.disk.text.as_ref() != Some(on_disk.text()) {
            return true;
        }
        self.disk = DiskBase { stamp: Some(stamp), text: Some(on_disk.text().clone()) };
        false
    }

    /// The buffer wasn't loaded from what's on disk now (it came out of a
    /// recovery backup made before the file changed): the next save asks.
    pub fn forget_disk_base(&mut self) {
        self.disk = DiskBase::default();
    }

    /// The content the buffer was last in step with.
    pub fn disk_text(&self) -> Option<&ropey::Rope> {
        self.disk.text.as_ref()
    }

    /// Whether closing this buffer would lose something. An untitled buffer
    /// with nothing in it has nothing to lose.
    pub fn has_unsaved_work(&self) -> bool {
        self.document.is_dirty() && (self.document.path().is_some() || self.document.text().len_chars() > 0)
    }

    /// Replaces the whole buffer as one undoable edit.
    pub fn replace_text(&mut self, text: &str) {
        self.record_undo_boundary(EditKind::Other);
        self.edit_remove(0..self.document.text().len_chars());
        self.edit_insert(0, text);
        self.cursor = CursorPos::default();
        self.selection_anchor = None;
        self.extra_cursors.clear();
        self.resync_after_edit();
        self.recompute_max_line_chars();
    }
}
