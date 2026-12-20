//! Minimal, always-on error logging to a file. Added while chasing a
//! recurring "the app hangs/crashes" report; kept afterward, scoped down
//! to error conditions only.
//!
//! [`init`] installs a process-wide panic hook that writes every panic —
//! on *any* thread, including the background search thread from
//! `state::start_search` — to the log file, in addition to (not instead
//! of) the default stderr hook a terminal launch would already show; the
//! app's usually launched from a desktop icon, not a terminal, so
//! `eprintln!` alone goes nowhere the user can find it. [`error`] is for
//! any other genuine failure worth a permanent record.
//!
//! Each run that logs anything gets its own file in
//! `~/.local/state/devscribe/logs/`, created at its first error. A run
//! without errors leaves no file, so the few files kept are all useful, and
//! several DevScribe processes at once never write over each other.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// How many log files are kept, the newest included.
const KEEP: usize = 10;

struct Log {
    dir: PathBuf,
    /// This run's file, once something has been logged.
    current: Option<(PathBuf, File)>,
    /// Creating the file failed; don't try again on every error.
    failed: bool,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();

/// `~/.local/state/devscribe`. `None` in tests, which must never touch the
/// developer's own files.
pub fn state_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(dirs::state_dir().or_else(dirs::data_local_dir)?.join("devscribe"))
}

/// Installs the panic hook and decides where errors go. Call once, at the
/// very start of `main`. Creates nothing on disk by itself.
pub fn init() {
    let _ = START.set(Instant::now());
    if let Some(dir) = state_dir() {
        let _ = LOG.set(Mutex::new(Log { dir: dir.join("logs"), current: None, failed: false }));
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        error(format!("PANIC on thread {:?}: {info}", std::thread::current().name().unwrap_or("<unnamed>")));
        default_hook(info);
    }));
}

/// Appends one timestamped (seconds since [`init`]) line to the log file,
/// and to stderr for a terminal launch. Safe to call from any thread. Only
/// for genuine error conditions — a panic (via the hook [`init`] installs),
/// a background task failing, or similar — not routine/expected events.
pub fn error(message: impl std::fmt::Display) {
    let elapsed = START.get().map(|s| s.elapsed().as_secs_f64()).unwrap_or(0.0);
    let line = format!("[+{elapsed:9.3}s] {message}");
    eprintln!("{line}");
    if let Some(mutex) = LOG.get()
        && let Ok(mut log) = mutex.lock()
    {
        log.write(&line);
    }
}

/// The log to show the user: this run's, or the newest earlier one.
pub fn latest() -> Option<PathBuf> {
    let log = LOG.get()?.lock().ok()?;
    match &log.current {
        Some((path, _)) => Some(path.clone()),
        None => log_files(&log.dir).pop(),
    }
}

/// The last `count` lines of the log at `path`.
pub fn tail(path: &Path, count: usize) -> String {
    let bytes = std::fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

impl Log {
    fn write(&mut self, line: &str) {
        if self.current.is_none() && !self.failed {
            self.current = create(&self.dir, unix_seconds(), std::process::id()).ok();
            self.failed = self.current.is_none();
        }
        if let Some((_, file)) = &mut self.current {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }
}

/// Starts a new log file in `dir` and removes the oldest ones past [`KEEP`].
fn create(dir: &Path, now: u64, pid: u32) -> std::io::Result<(PathBuf, File)> {
    std::fs::create_dir_all(dir)?;
    let started = utc_stamp(now);
    let path = dir.join(format!("devscribe-{started}-{pid}.log"));
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(
        file,
        "DevScribe {} on {} {}, first error at {started} UTC",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )?;
    let files = log_files(dir);
    for old in &files[..files.len().saturating_sub(KEEP)] {
        let _ = std::fs::remove_file(old);
    }
    Ok((path, file))
}

/// Every log in `dir`, oldest first (the names start with the date).
fn log_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("devscribe-") && name.ends_with(".log"))
        })
        .collect();
    files.sort();
    files
}

/// Seconds since 1970.
pub fn unix_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `YYYYMMDD-HHMMSS` in UTC, using Howard Hinnant's days-to-date algorithm.
fn utc_stamp(seconds: u64) -> String {
    let z = seconds / 86_400 + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // Months counted from March, so the leap day comes last.
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    let time = seconds % 86_400;
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", time / 3_600, time % 3_600 / 60, time % 60)
}

#[cfg(test)]
#[path = "tests/logging.rs"]
mod tests;
