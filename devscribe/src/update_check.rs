//! Looks up the newest DevScribe release on GitHub, so the app can say when
//! there is one. It only ever reads the version number: nothing is
//! downloaded or installed, and the request carries no details about the
//! user or their machine.
//!
//! The automatic check runs at startup but asks GitHub at most once a day;
//! the answer is kept in `~/.local/state/devscribe/update-check.json`, which
//! also remembers which version was already announced.
use devscribe_core::atomic_write::{self, Durability};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/markdamics/DevScribe/releases/latest";
/// The page the notice opens.
pub const RELEASE_PAGE: &str = "https://github.com/markdamics/DevScribe/releases/latest";

const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;
const TIMEOUT: Duration = Duration::from_secs(15);

/// How this copy was installed, which decides what to say about an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallSource {
    /// A file from the release page.
    Download,
    /// A distro repository. It may get a release later than GitHub does.
    Repository,
    /// Flatpak updates apps itself, so there is nothing to check.
    Flatpak,
}

/// Packages built for a repository set `DEVSCRIBE_REPO_INSTALL=1` while
/// compiling.
pub fn install_source() -> InstallSource {
    if Path::new("/.flatpak-info").exists() {
        InstallSource::Flatpak
    } else if option_env!("DEVSCRIBE_REPO_INSTALL").is_some_and(|flag| !matches!(flag, "" | "0")) {
        InstallSource::Repository
    } else {
        InstallSource::Download
    }
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The newest release, if it is newer than this build ("1.6.0").
    pub newer: Option<String>,
    /// Whether to show a notice: once per version, or always when the user
    /// asked for the check.
    pub announce: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Record {
    #[serde(default)]
    checked_at: u64,
    #[serde(default)]
    latest: Option<String>,
    #[serde(default)]
    announced: Option<String>,
}

/// Blocking: run it through `iced_runtime::task::blocking`. `manual` skips
/// the once-a-day limit.
pub fn check(manual: bool) -> Result<Report, String> {
    let store = crate::logging::state_dir().map(|dir| dir.join("update-check.json"));
    check_with(store.as_deref(), env!("CARGO_PKG_VERSION"), manual, crate::logging::unix_seconds(), fetch_latest)
}

fn check_with(
    store: Option<&Path>,
    current: &str,
    manual: bool,
    now: u64,
    fetch: impl FnOnce() -> Result<String, String>,
) -> Result<Report, String> {
    let before: Record = store
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut record = before.clone();

    // A time in the future means the clock was changed: ask again.
    let recent = record.checked_at <= now && now - record.checked_at < CHECK_EVERY_SECS;
    if manual || !recent || record.latest.is_none() {
        let tag = fetch()?;
        let version = tag.trim().trim_start_matches('v');
        if parse(version).is_none() {
            return Err(format!("unexpected version {tag:?}"));
        }
        record.latest = Some(version.to_string());
        record.checked_at = now;
    }

    let newer = record.latest.clone().filter(|latest| is_newer(latest, current));
    let announce = newer.is_some() && (manual || record.announced != newer);
    if announce {
        record.announced = newer.clone();
    }
    if record != before
        && let Some(path) = store
        && let Ok(json) = serde_json::to_vec_pretty(&record)
    {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = atomic_write::write(path, Durability::Fast, &json);
    }
    Ok(Report { newer, announce })
}

fn fetch_latest() -> Result<String, String> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }
    let body = ureq::get(LATEST_RELEASE_API)
        .header("User-Agent", "devscribe-update-check")
        .header("Accept", "application/vnd.github+json")
        .config()
        .timeout_global(Some(TIMEOUT))
        .build()
        .call()
        .map_err(|err| err.to_string())?
        .into_body()
        .read_to_string()
        .map_err(|err| err.to_string())?;
    let release: Release = serde_json::from_str(&body).map_err(|err| err.to_string())?;
    Ok(release.tag_name)
}

/// "1.5.4" as numbers. `None` for anything else, pre-releases included.
fn parse(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.').map(|part| part.parse().ok());
    let parsed = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(parsed)
}

fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse(candidate), parse(current)), (Some(candidate), Some(current)) if candidate > current)
}

#[cfg(test)]
#[path = "tests/update_check.rs"]
mod tests;
