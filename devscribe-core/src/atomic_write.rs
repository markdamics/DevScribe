//! Writing a file so that a crash, a full disk or an I/O error can't leave
//! it empty or half-written: the new content goes to a temporary file next
//! to the target, which then replaces it in a single rename. Until that
//! rename the old content is untouched, and any error before it is reported
//! with the original still in place.
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Whether to wait until the content has physically reached the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    /// Survives a power cut. For the user's own files.
    Synced,
    /// Only guards against a half-written file. For small config files that
    /// are rewritten often (every step of a dragged slider), where a sync
    /// per write would stutter.
    Fast,
}

/// Replaces `path` with whatever `fill` writes.
///
/// A symlink is followed, so the file it points at is replaced and the link
/// survives. The existing file's permissions are kept, and one that isn't
/// writable is still refused, though a rename would technically get past it.
///
/// Where a rename would lose something (a hard-linked file, one owned by
/// another user, a device, a folder that doesn't accept new files) the file
/// is rewritten in place instead.
pub fn write_with(
    path: &Path,
    durability: Durability,
    fill: impl Fn(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let target = resolve_symlinks(path)?;
    let existing = match std::fs::metadata(&target) {
        Ok(meta) => {
            // Asks the OS for write access without touching the content.
            OpenOptions::new().write(true).open(&target)?;
            Some(meta)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    if existing.as_ref().is_some_and(|meta| !meta.is_file() || is_hard_linked(meta)) {
        return write_in_place(&target, durability, &fill);
    }
    let Ok((temp_path, temp)) = create_temp(&target) else {
        return write_in_place(&target, durability, &fill);
    };
    if let Some(meta) = &existing
        && !copy_attributes(&temp, meta)
    {
        drop(temp);
        let _ = std::fs::remove_file(&temp_path);
        return write_in_place(&target, durability, &fill);
    }
    let result = write_out(temp, durability, &fill).and_then(|()| std::fs::rename(&temp_path, &target));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

/// `write_with` for content that's already in memory.
pub fn write(path: &Path, durability: Durability, content: &[u8]) -> io::Result<()> {
    write_with(path, durability, |out| out.write_all(content))
}

fn write_out(file: File, durability: Durability, fill: &impl Fn(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
    let mut out = BufWriter::new(file);
    fill(&mut out)?;
    // `BufWriter` swallows errors when it's merely dropped, which is how a
    // full disk used to pass for a successful save.
    out.flush()?;
    if durability == Durability::Synced {
        out.get_ref().sync_all()?;
    }
    Ok(())
}

fn write_in_place(
    path: &Path,
    durability: Durability,
    fill: &impl Fn(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    write_out(File::create(path)?, durability, fill)
}

/// The file `path` really names, following links by hand rather than with
/// `canonicalize` so that a link to a file that doesn't exist yet works too.
fn resolve_symlinks(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        match std::fs::read_link(&path) {
            Ok(link) => path = path.parent().unwrap_or(Path::new("")).join(link),
            Err(_) => return Ok(path),
        }
    }
    Err(io::Error::other("too many levels of symbolic links"))
}

/// A new, empty file in `target`'s folder: a rename is only atomic within
/// one filesystem.
fn create_temp(target: &Path) -> io::Result<(PathBuf, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = target.parent().unwrap_or(Path::new(""));
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    // Not derived from the target's name, which may already be as long as
    // the filesystem allows.
    let path = dir.join(format!(".devscribe-{}-{id}.tmp", std::process::id()));
    let file = OpenOptions::new().write(true).create_new(true).open(&path)?;
    Ok((path, file))
}

#[cfg(unix)]
fn is_hard_linked(meta: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() > 1
}

#[cfg(not(unix))]
fn is_hard_linked(_meta: &Metadata) -> bool {
    false
}

/// Gives `temp` the owner, group and permissions in `wanted`. `false` if it
/// can't have them.
fn copy_attributes(temp: &File, wanted: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, fchown};
        let Ok(have) = temp.metadata() else {
            return false;
        };
        if (have.uid(), have.gid()) != (wanted.uid(), wanted.gid())
            && fchown(temp, Some(wanted.uid()), Some(wanted.gid())).is_err()
        {
            return false;
        }
    }
    temp.set_permissions(wanted.permissions()).is_ok()
}

#[cfg(test)]
#[path = "tests/atomic_write.rs"]
mod tests;
