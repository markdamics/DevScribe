use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("devscribe-logging-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn utc_stamps_match_known_dates() {
    assert_eq!(utc_stamp(0), "19700101-000000");
    assert_eq!(utc_stamp(951_782_400), "20000229-000000");
    assert_eq!(utc_stamp(1_700_000_000), "20231114-221320");
}

#[test]
fn nothing_is_created_until_something_is_logged() {
    let dir = TempDir::new("lazy");
    let mut log = Log { dir: dir.0.clone(), current: None, failed: false };
    assert!(!dir.0.exists());

    log.write("first");
    log.write("second");

    let files = log_files(&dir.0);
    assert_eq!(files.len(), 1, "one run writes one file");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with(concat!("DevScribe ", env!("CARGO_PKG_VERSION"))));
    assert!(text.ends_with("first\nsecond\n"));
}

#[test]
fn only_the_newest_logs_are_kept() {
    let dir = TempDir::new("keep");
    for i in 0..KEEP as u64 + 3 {
        create(&dir.0, i * 60, 1).unwrap();
    }
    std::fs::write(dir.0.join("unrelated.txt"), "mine").unwrap();
    create(&dir.0, 10_000, 1).unwrap();

    let files = log_files(&dir.0);
    assert_eq!(files.len(), KEEP);
    assert!(files.last().unwrap().ends_with(format!("devscribe-{}-1.log", utc_stamp(10_000))));
    assert!(dir.0.join("unrelated.txt").exists(), "only our own logs are removed");
}

#[test]
fn two_processes_starting_together_get_their_own_files() {
    let dir = TempDir::new("processes");
    create(&dir.0, 60, 1).unwrap();
    create(&dir.0, 60, 2).unwrap();
    assert_eq!(log_files(&dir.0).len(), 2);
}

#[test]
fn tail_returns_the_last_lines() {
    let dir = TempDir::new("tail");
    std::fs::create_dir_all(&dir.0).unwrap();
    let path = dir.0.join("a.log");
    std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
    assert_eq!(tail(&path, 2), "two\nthree");
    assert_eq!(tail(&path, 10), "one\ntwo\nthree");
    assert_eq!(tail(&dir.0.join("missing.log"), 10), "");
}
