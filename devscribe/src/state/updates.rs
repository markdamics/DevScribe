//! The notice that a newer release is out (`crate::update_check` does the
//! asking). The automatic check runs once at startup and stays quiet unless
//! there is something new; "Check for Updates" always reports back.

use super::*;
use crate::update_check::{self, InstallSource, Report};

/// What the checks have found so far, for Settings › About.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Unknown,
    UpToDate,
    /// This version is out.
    Newer(String),
}

/// The check at startup, unless it's turned off or updates come from Flatpak.
pub fn check_for_updates_at_startup(state: &State) -> iced::Task<Message> {
    if state.check_for_updates && update_check::install_source() != InstallSource::Flatpak {
        run_check(false)
    } else {
        iced::Task::none()
    }
}

/// "Check for Updates".
pub(super) fn check_for_updates_now(state: &mut State) -> iced::Task<Message> {
    if state.checking_for_updates || update_check::install_source() == InstallSource::Flatpak {
        return iced::Task::none();
    }
    state.checking_for_updates = true;
    run_check(true)
}

fn run_check(manual: bool) -> iced::Task<Message> {
    iced_runtime::task::blocking(move |mut sender| {
        // An answer always comes back, or the button would stay on "Checking".
        let result = std::panic::catch_unwind(|| update_check::check(manual)).unwrap_or_else(|_| Err("the check crashed".into()));
        let _ = sender.try_send(result);
    })
    .map(move |result| Message::UpdateChecked { manual, result })
}

pub(super) fn finish_update_check(state: &mut State, manual: bool, result: Result<Report, String>) {
    if manual {
        state.checking_for_updates = false;
    }
    match result {
        Ok(Report { newer: Some(version), announce }) => {
            state.update_status = UpdateStatus::Newer(version.clone());
            if announce {
                state.update_notice = Some(version);
                show_update_notice(state);
            }
        }
        Ok(Report { newer: None, .. }) => {
            state.update_status = UpdateStatus::UpToDate;
            if manual {
                push_toast(state, ToastKind::Success, concat!("DevScribe ", env!("CARGO_PKG_VERSION"), " is the newest version"));
            }
        }
        Err(err) => {
            crate::logging::error(format!("update check failed: {err}"));
            if manual {
                push_toast(state, ToastKind::Error, format!("Couldn't check for updates: {err}"));
            }
        }
    }
}

/// Shows the notice once. Like `show_settings_problem`, it waits for a
/// project that is still loading, since that clears the toasts.
pub(super) fn show_update_notice(state: &mut State) {
    if state.loading_project.is_some() {
        return;
    }
    if let Some(version) = state.update_notice.take() {
        let text = notice_text(&version, update_check::install_source());
        push_toast_with_action(state, ToastKind::Success, text, "View", Message::OpenReleasePage);
    }
}

fn notice_text(version: &str, source: InstallSource) -> String {
    match source {
        InstallSource::Repository => format!("DevScribe {version} is available. Update with your package manager"),
        InstallSource::Download | InstallSource::Flatpak => format!("DevScribe {version} is available"),
    }
}

pub(super) fn open_release_page(state: &mut State) {
    if let Err(err) = opener::open(update_check::RELEASE_PAGE) {
        crate::logging::error(format!("failed to open the release page: {err}"));
        push_toast(state, ToastKind::Error, format!("Couldn't open {}", update_check::RELEASE_PAGE));
    }
}

#[cfg(test)]
#[path = "../tests/updates.rs"]
mod tests;
