use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-atomic-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn creates_and_replaces_without_leaving_temp_files() {
    let dir = TempDir::new("replace");
    let path = dir.0.join("a.txt");
    write(&path, Durability::Synced, b"one").unwrap();
    write(&path, Durability::Fast, b"two").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
    assert_eq!(dir.names(), ["a.txt"]);
}

#[test]
fn a_failed_write_keeps_the_old_content() {
    let dir = TempDir::new("failed");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, "precious").unwrap();
    let result = write_with(&path, Durability::Synced, |out| {
        out.write_all(b"half of the new con")?;
        Err(io::Error::other("disk full"))
    });
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "precious");
    assert_eq!(dir.names(), ["a.txt"]);
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_is_reported_even_for_content_smaller_than_the_buffer() {
    // `/dev/full` fails every write with ENOSPC, but only once the buffer
    // is flushed.
    assert!(write(Path::new("/dev/full"), Durability::Fast, b"small").is_err());
}

#[cfg(unix)]
#[test]
fn keeps_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("mode");
    let path = dir.0.join("run.sh");
    std::fs::write(&path, "old").unwrap();
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o751)).unwrap();
    write(&path, Durability::Fast, b"new").unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o751);
}

#[cfg(unix)]
#[test]
fn writes_through_a_relative_symlink_and_keeps_it() {
    let dir = TempDir::new("link");
    std::fs::create_dir(dir.0.join("real")).unwrap();
    let real = dir.0.join("real/a.txt");
    std::fs::write(&real, "old").unwrap();
    let link = dir.0.join("link.txt");
    std::os::unix::fs::symlink("real/a.txt", &link).unwrap();
    write(&link, Durability::Fast, b"new").unwrap();
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
}

#[cfg(unix)]
#[test]
fn keeps_hard_links_connected() {
    let dir = TempDir::new("hard");
    let (a, b) = (dir.0.join("a"), dir.0.join("b"));
    std::fs::write(&a, "old").unwrap();
    std::fs::hard_link(&a, &b).unwrap();
    write(&a, Durability::Fast, b"new").unwrap();
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "new");
}

#[cfg(unix)]
#[test]
fn still_refuses_a_read_only_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("readonly");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, "old").unwrap();
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o444)).unwrap();
    if OpenOptions::new().write(true).open(&path).is_ok() {
        return; // running as root, where nothing is read-only
    }
    assert!(write(&path, Durability::Fast, b"new").is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
}
