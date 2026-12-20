use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-recovery-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn unsaved(key: &str, text: &Rope) -> Unsaved {
    Unsaved { key: key.into(), path: None, root: "/p".into(), notes: false, text: text.clone(), base: None }
}

fn texts(parent: &Path) -> Vec<String> {
    find_orphans(parent, |_| true).map(|o| o.backups.iter().map(|b| b.text.clone()).collect()).unwrap_or_default()
}

#[test]
fn backups_are_offered_only_once_their_process_is_gone() {
    let dir = TempDir::new("lock");
    let mut store = Store::new(Some(dir.0.clone()));
    store.sync(vec![unsaved("Untitled-1", &Rope::from_str("draft"))]);
    store.flush();
    assert!(texts(&dir.0).is_empty(), "still running, so there's nothing to recover");
    store.finish();
    assert_eq!(texts(&dir.0), ["draft"]);
}

#[test]
fn changed_buffers_are_rewritten_and_saved_ones_removed() {
    let dir = TempDir::new("sync");
    let mut store = Store::new(Some(dir.0.clone()));
    let (a, b) = (Rope::from_str("a1"), Rope::from_str("b1"));
    store.sync(vec![unsaved("a", &a), unsaved("b", &b)]);
    store.sync(vec![unsaved("a", &Rope::from_str("a2"))]);
    store.finish();
    assert_eq!(texts(&dir.0), ["a2"]);
}

#[test]
fn a_clean_exit_leaves_nothing_behind() {
    let dir = TempDir::new("clean");
    let mut store = Store::new(Some(dir.0.clone()));
    store.sync(vec![unsaved("a", &Rope::from_str("a"))]);
    store.sync(Vec::new());
    assert!(!store.has_backups());
    store.finish();
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn an_offer_is_exclusive_and_deleting_keeps_what_was_asked_for() {
    let dir = TempDir::new("delete");
    let mut store = Store::new(Some(dir.0.clone()));
    store.sync(vec![unsaved("a", &Rope::from_str("one"))]);
    store.sync(vec![unsaved("a", &Rope::from_str("one")), unsaved("b", &Rope::from_str("two"))]);
    store.finish();
    let offer = find_orphans(&dir.0, |_| true).unwrap();
    assert!(texts(&dir.0).is_empty(), "another window must not offer the same backups");
    offer.delete(&[1]);
    let offer = find_orphans(&dir.0, |_| true).unwrap();
    assert_eq!(offer.backups[0].text, "two");
    offer.delete(&[]);
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn unwanted_and_corrupt_backups_stay_put() {
    let dir = TempDir::new("unwanted");
    let mut store = Store::new(Some(dir.0.clone()));
    store.sync(vec![unsaved("a", &Rope::from_str("other project"))]);
    store.finish();
    let own = std::fs::read_dir(&dir.0).unwrap().next().unwrap().unwrap().path();
    std::fs::write(own.join("99.json"), "{ nope").unwrap();
    assert!(find_orphans(&dir.0, |b| b.root == Path::new("/elsewhere")).is_none());
    assert_eq!(texts(&dir.0), ["other project"]);
    assert!(own.join("99.json").exists());
}

#[test]
fn a_backup_matching_the_saved_file_is_dropped() {
    let dir = TempDir::new("same");
    let file = dir.0.join("a.txt");
    std::fs::write(&file, "saved").unwrap();
    let backups = dir.0.join("recovery");
    let mut store = Store::new(Some(backups.clone()));
    store.sync(vec![Unsaved { path: Some(file), ..unsaved("a", &Rope::from_str("saved")) }]);
    store.finish();
    assert!(find_orphans(&backups, |_| true).is_none());
}

#[cfg(unix)]
#[test]
fn backups_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("private");
    let mut store = Store::new(Some(dir.0.clone()));
    store.sync(vec![unsaved("a", &Rope::from_str("secret"))]);
    store.finish();
    let own = std::fs::read_dir(&dir.0).unwrap().next().unwrap().unwrap();
    assert_eq!(own.metadata().unwrap().permissions().mode() & 0o777, 0o700);
}
