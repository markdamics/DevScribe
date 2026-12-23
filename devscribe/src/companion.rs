//! Finds and starts the other DevScribe app. The code editor (`devscribe`)
//! and DevScribe Notes (`devscribe-notes`) are installed separately, so each
//! has to work without the other: buttons that lead to the other app only
//! show when it is there (`State::companion_installed`).

use crate::state::AppMode;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The executable of the app that runs in `mode`.
pub fn binary_name(mode: AppMode) -> &'static str {
    match mode {
        AppMode::Code => "devscribe",
        AppMode::Markdown => "devscribe-notes",
    }
}

/// Where the app for `mode` is installed: next to this executable (both
/// packages use the same folder, which may not be on a desktop session's
/// `PATH`), else on the `PATH`.
pub fn find(mode: AppMode) -> Option<PathBuf> {
    let own_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    find_in(mode, own_dir, std::env::var_os("PATH").as_deref())
}

fn find_in(mode: AppMode, own_dir: Option<PathBuf>, path: Option<&OsStr>) -> Option<PathBuf> {
    let file = format!("{}{}", binary_name(mode), std::env::consts::EXE_SUFFIX);
    own_dir
        .into_iter()
        .chain(path.into_iter().flat_map(std::env::split_paths))
        .map(|dir| dir.join(&file))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Starts the app for `mode` on `path`. The error is ready to show.
pub fn launch(mode: AppMode, path: Option<&Path>) -> Result<(), String> {
    let name = match mode {
        AppMode::Code => "the DevScribe code editor",
        AppMode::Markdown => "DevScribe Notes",
    };
    let Some(exe) = find(mode) else {
        return Err(format!("Couldn't find {name}. It's a separate download."));
    };
    Command::new(&exe).args(path).spawn().map(|_| ()).map_err(|err| {
        crate::logging::error(format!("failed to start {}: {err}", exe.display()));
        format!("Couldn't open {name}.")
    })
}

/// Turns this process into DevScribe Notes with `args`. Only returns if that
/// isn't installed or can't be started.
pub fn become_notes(args: &[String]) {
    let Some(exe) = find(AppMode::Markdown) else { return };
    let mut command = Command::new(exe);
    command.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = command.exec();
        eprintln!("couldn't start DevScribe Notes: {err}");
    }
    #[cfg(not(unix))]
    if command.spawn().is_ok() {
        std::process::exit(0);
    }
}

#[cfg(test)]
#[path = "tests/companion.rs"]
mod tests;
