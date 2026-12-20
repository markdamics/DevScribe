use super::*;
use std::path::PathBuf;

const DAY: u64 = CHECK_EVERY_SECS;

struct Store(PathBuf);

impl Store {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("devscribe-update-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn check(&self, manual: bool, now: u64, fetch: impl FnOnce() -> Result<String, String>) -> Result<Report, String> {
        check_with(Some(&self.0.join("update-check.json")), "1.5.4", manual, now, fetch)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn no_request() -> Result<String, String> {
    panic!("must not ask GitHub");
}

fn report(newer: Option<&str>, announce: bool) -> Result<Report, String> {
    Ok(Report { newer: newer.map(str::to_string), announce })
}

#[test]
fn versions_compare_as_numbers() {
    assert!(is_newer("1.10.0", "1.9.9"));
    assert!(is_newer("2.0.0", "1.99.99"));
    assert!(!is_newer("1.5.4", "1.5.4"));
    assert!(!is_newer("1.5.3", "1.5.4"));
    for odd in ["", "1.6", "1.6.0.1", "1.6.0-beta", "nightly"] {
        assert!(!is_newer(odd, "1.5.4"), "{odd:?} is not a release version");
    }
}

#[test]
fn a_new_version_is_announced_once() {
    let store = Store::new("once");
    assert_eq!(store.check(false, 10 * DAY, || Ok("v1.6.0".into())), report(Some("1.6.0"), true));
    assert_eq!(store.check(false, 10 * DAY + 5, no_request), report(Some("1.6.0"), false));
    assert_eq!(store.check(false, 12 * DAY, || Ok("v1.6.0".into())), report(Some("1.6.0"), false));
    assert_eq!(store.check(false, 14 * DAY, || Ok("v1.7.0".into())), report(Some("1.7.0"), true));
}

#[test]
fn a_manual_check_always_asks_and_always_announces() {
    let store = Store::new("manual");
    let _ = store.check(false, 10 * DAY, || Ok("v1.6.0".into()));
    assert_eq!(store.check(true, 10 * DAY + 5, || Ok("v1.6.0".into())), report(Some("1.6.0"), true));
}

#[test]
fn being_up_to_date_is_not_announced() {
    let store = Store::new("current");
    assert_eq!(store.check(true, 10 * DAY, || Ok("v1.5.4".into())), report(None, false));
    assert_eq!(store.check(false, 10 * DAY + 5, no_request), report(None, false));
}

#[test]
fn a_failed_check_is_tried_again_next_time() {
    let store = Store::new("failed");
    assert!(store.check(false, 10 * DAY, || Err("offline".into())).is_err());
    assert!(store.check(false, 10 * DAY + 1, || Ok("latest".into())).is_err(), "not a version");
    assert_eq!(store.check(false, 10 * DAY + 2, || Ok("v1.6.0".into())), report(Some("1.6.0"), true));
}
