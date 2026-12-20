//! Crash recovery: copies of unsaved buffers, kept outside the files they
//! belong to until they're saved or deliberately thrown away.
//!
//! Every running DevScribe process owns one folder under
//! `~/.local/state/devscribe/recovery/`, holding one JSON file per unsaved
//! buffer and a `lock` file it keeps locked for as long as it lives. The OS
//! drops that lock however the process ends, so a folder whose lock is free
//! is what a crashed (or killed, or logged-out) process left behind, and
//! that is what `find_orphans` offers back. A normal exit removes the folder.
//!
//! Writing happens on one background thread, in order, so a slow disk never
//! stalls typing and a late write can't bring back an already removed copy.
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use devscribe_core::atomic_write::{self, Durability};
use ropey::Rope;
use serde::{Deserialize, Serialize};

/// How often unsaved buffers are copied while there are changes to copy.
pub const BACKUP_INTERVAL: Duration = Duration::from_secs(3);

const LOCK_FILE: &str = "lock";

/// One unsaved buffer, as stored on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    /// The file it belongs to, `None` for an untitled buffer.
    pub path: Option<PathBuf>,
    /// What to call it in the recovery prompt.
    pub name: String,
    /// The project it was open in (the Notes window has none).
    pub root: PathBuf,
    pub notes: bool,
    pub text: String,
    /// `hash_text` of the file as it was when the buffer was last in step
    /// with it, to notice that the file has changed since.
    pub base_hash: Option<u64>,
}

pub fn hash_text(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// `recovery/` in the state folder. `None` in tests, which must never touch
/// (or offer to restore) the developer's own backups.
pub fn default_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(dirs::state_dir().or_else(dirs::data_local_dir)?.join("devscribe").join("recovery"))
}

/// A buffer as handed to `Store::sync`. Cheap to make: ropes share their
/// storage, and nothing is copied out until the background thread does it.
pub struct Unsaved {
    /// The tab's path, which is also what an untitled buffer is keyed by.
    pub key: PathBuf,
    pub path: Option<PathBuf>,
    pub root: PathBuf,
    pub notes: bool,
    pub text: Rope,
    pub base: Option<Rope>,
}

enum Command {
    Write(u64, Box<Unsaved>),
    Remove(u64),
    /// Answers once everything sent before it is done.
    Flush(mpsc::Sender<()>),
}

/// This process's own backups.
#[derive(Default)]
pub struct Store {
    dir: Option<PathBuf>,
    /// The id and content last written for each buffer.
    written: HashMap<PathBuf, (u64, Rope)>,
    next_id: u64,
    writer: Option<(mpsc::Sender<Command>, std::thread::JoinHandle<()>)>,
}

impl Store {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, ..Self::default() }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Whether there are copies on disk that may need removing.
    pub fn has_backups(&self) -> bool {
        !self.written.is_empty()
    }

    /// Makes the copies match `unsaved`: changed buffers are written, and
    /// the ones no longer listed (saved, reverted, closed) are removed.
    pub fn sync(&mut self, unsaved: Vec<Unsaved>) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let mut commands = Vec::new();
        self.written.retain(|key, (id, _)| {
            let keep = unsaved.iter().any(|u| &u.key == key);
            if !keep {
                commands.push(Command::Remove(*id));
            }
            keep
        });
        for buffer in unsaved {
            let id = match self.written.get(&buffer.key) {
                Some((_, text)) if text.is_instance(&buffer.text) => continue,
                Some((id, _)) => *id,
                None => {
                    self.next_id += 1;
                    self.next_id
                }
            };
            self.written.insert(buffer.key.clone(), (id, buffer.text.clone()));
            commands.push(Command::Write(id, Box::new(buffer)));
        }
        if commands.is_empty() {
            return;
        }
        let (sender, _) = self.writer.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel();
            (sender, std::thread::spawn(move || run_writer(&dir, receiver)))
        });
        for command in commands {
            let _ = sender.send(command);
        }
    }

    /// Waits until everything handed to `sync` is on disk.
    pub fn flush(&self) {
        if let Some((sender, _)) = &self.writer {
            let (done, wait) = mpsc::channel();
            let _ = sender.send(Command::Flush(done));
            // An error means the writer is gone, so there's nothing to wait for.
            let _ = wait.recv();
        }
    }

    /// Waits until everything handed to `sync` is on disk and lets go of the
    /// folder. With nothing left in it, the folder goes too.
    pub fn finish(&mut self) {
        if let Some((sender, thread)) = self.writer.take() {
            drop(sender);
            let _ = thread.join();
        }
        self.written.clear();
    }
}

fn run_writer(parent: &Path, commands: mpsc::Receiver<Command>) {
    let (dir, _lock) = match create_own_dir(parent) {
        Ok(own) => own,
        Err(err) => {
            crate::logging::error(format!("no crash recovery: couldn't create a folder in {}: {err}", parent.display()));
            return;
        }
    };
    while let Ok(command) = commands.recv() {
        match command {
            Command::Write(id, buffer) => {
                let name = buffer.key.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let backup = Backup {
                    path: buffer.path,
                    name,
                    root: buffer.root,
                    notes: buffer.notes,
                    text: buffer.text.to_string(),
                    base_hash: buffer.base.map(|base| hash_text(&base.to_string())),
                };
                let result = serde_json::to_vec(&backup)
                    .map_err(std::io::Error::other)
                    .and_then(|json| atomic_write::write(&backup_path(&dir, id), Durability::Synced, &json));
                if let Err(err) = result {
                    crate::logging::error(format!("couldn't back up {}: {err}", backup.name));
                }
            }
            Command::Remove(id) => {
                let _ = std::fs::remove_file(backup_path(&dir, id));
            }
            Command::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
    remove_if_empty(&dir);
}

fn backup_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// A fresh, locked folder that only this user can read: unsaved buffers can
/// hold anything, including secrets.
fn create_own_dir(parent: &Path) -> std::io::Result<(PathBuf, File)> {
    std::fs::create_dir_all(parent)?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = parent.join(format!("{}-{nanos}", std::process::id()));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir)?;
    let lock = File::create(dir.join(LOCK_FILE))?;
    lock.lock()?;
    Ok((dir, lock))
}

/// Removes `dir` unless it still holds a backup.
fn remove_if_empty(dir: &Path) {
    let has_backups = std::fs::read_dir(dir)
        .map(|entries| entries.flatten().any(|e| e.path().extension().is_some_and(|ext| ext == "json")))
        .unwrap_or(true);
    if !has_backups {
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn lock_age(lock: &File) -> Duration {
    lock.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default()
}

/// Backups a dead process left behind. While this exists their folders stay
/// locked, so a second window opening at the same time doesn't offer them too.
pub struct Orphans {
    pub backups: Vec<Backup>,
    files: Vec<PathBuf>,
    locks: Vec<(PathBuf, File)>,
}

impl Orphans {
    /// Deletes the backups (they were restored, or the user doesn't want
    /// them), except for the ones at the indices in `keep`.
    pub fn delete(self, keep: &[usize]) {
        for (_, file) in self.files.iter().enumerate().filter(|(i, _)| !keep.contains(i)) {
            let _ = std::fs::remove_file(file);
        }
        for (dir, _lock) in &self.locks {
            remove_if_empty(dir);
        }
    }
}

/// The backups under `parent` whose process is gone and which `wanted`
/// accepts. Ones it turns down stay where they are (another project's, to be
/// offered when that project is opened), and so do unreadable ones.
pub fn find_orphans(parent: &Path, wanted: impl Fn(&Backup) -> bool) -> Option<Orphans> {
    let mut orphans = Orphans { backups: Vec::new(), files: Vec::new(), locks: Vec::new() };
    for dir in std::fs::read_dir(parent).ok()?.flatten().map(|e| e.path()) {
        // No lock file: a process that is just starting up.
        let Ok(lock) = File::open(dir.join(LOCK_FILE)) else { continue };
        if lock.try_lock().is_err() {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|entries| entries.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files.retain(|f| f.extension().is_some_and(|ext| ext == "json"));
        files.sort();
        let found = orphans.files.len();
        for file in files {
            let Ok(json) = std::fs::read(&file) else { continue };
            let Ok(backup) = serde_json::from_slice::<Backup>(&json) else { continue };
            if !wanted(&backup) {
                continue;
            }
            // Nothing to recover if the file already says the same, e.g.
            // after a crash right after saving.
            let saved = backup.path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
            if saved.as_ref() == Some(&backup.text) {
                let _ = std::fs::remove_file(&file);
                continue;
            }
            orphans.backups.push(backup);
            orphans.files.push(file);
        }
        if orphans.files.len() > found {
            orphans.locks.push((dir, lock));
        } else if lock_age(&lock) > Duration::from_secs(60) {
            // Too old to belong to a process that is only just locking it.
            remove_if_empty(&dir);
        }
    }
    (!orphans.backups.is_empty()).then_some(orphans)
}

#[cfg(test)]
#[path = "tests/recovery.rs"]
mod tests;
