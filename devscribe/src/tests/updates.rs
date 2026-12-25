use super::*;

fn newer(announce: bool) -> Result<Report, String> {
    Ok(Report { newer: Some("99.0.0".into()), announce })
}

fn finish(state: &mut State, manual: bool, result: Result<Report, String>) {
    let _ = update(state, Message::UpdateChecked { manual, result });
}

#[test]
fn a_new_version_gets_a_toast_with_a_link() {
    let mut state = State::default();
    finish(&mut state, false, newer(true));
    assert_eq!(state.toasts.len(), 1);
    assert!(state.toasts[0].message.contains("99.0.0"));
    let action = state.toasts[0].action.as_ref().expect("a View button");
    assert!(matches!(*action.message, Message::OpenReleasePage));
    assert_eq!(state.update_status, UpdateStatus::Newer("99.0.0".into()));
}

#[test]
fn a_version_announced_before_only_shows_in_about() {
    let mut state = State::default();
    finish(&mut state, false, newer(false));
    assert!(state.toasts.is_empty());
    assert_eq!(state.update_status, UpdateStatus::Newer("99.0.0".into()));
}

#[test]
fn only_a_manual_check_reports_errors_and_being_up_to_date() {
    let current = || Ok(Report { newer: None, announce: false });
    let mut state = State::default();
    finish(&mut state, false, Err("offline".into()));
    finish(&mut state, false, current());
    assert!(state.toasts.is_empty());
    assert_eq!(state.update_status, UpdateStatus::UpToDate);

    finish(&mut state, true, Err("offline".into()));
    finish(&mut state, true, current());
    let kinds: Vec<ToastKind> = state.toasts.iter().map(|t| t.kind).collect();
    assert!(matches!(kinds[..], [ToastKind::Error, ToastKind::Success]));
}

#[test]
fn a_manual_check_can_be_repeated_once_it_is_done() {
    let mut state = State::default();
    let _ = update(&mut state, Message::CheckForUpdates);
    assert!(state.checking_for_updates);
    // The startup check coming back doesn't end the manual one.
    finish(&mut state, false, newer(false));
    assert!(state.checking_for_updates);
    finish(&mut state, true, Err("offline".into()));
    assert!(!state.checking_for_updates);
}

#[test]
fn the_notice_waits_for_the_project_being_reopened() {
    let dir = std::env::temp_dir().join(format!("devscribe-update-notice-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let loading = LoadingProject { name: "update".into(), path: dir.clone() };
    let mut state = State { loading_project: Some(loading), ..State::default() };
    finish(&mut state, false, newer(true));
    assert!(state.toasts.is_empty());

    let snapshot = sidebar::snapshot_project(&dir, false);
    apply_loaded_project(&mut state, LoadedProject { root: dir.clone(), snapshot });
    assert_eq!(state.toasts.len(), 1);
    session::forget(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repository_installs_are_told_to_use_the_package_manager() {
    assert!(notice_text("2.0.0", InstallSource::Repository).contains("package manager"));
    assert!(!notice_text("2.0.0", InstallSource::Download).contains("package manager"));
}

#[test]
fn both_apps_offer_the_check_and_the_setting() {
    for app_mode in [AppMode::Code, AppMode::Markdown] {
        let mut state = State { app_mode, ..State::default() };
        assert!(all_palette_entries(&state).iter().any(|e| e.label == "Check for Updates"), "{app_mode:?}");
        assert!(SettingsCategory::for_mode(app_mode).contains(&SettingsCategory::About));
        assert!(state.check_for_updates, "on by default");
        let _ = update(&mut state, Message::ToggleCheckForUpdates);
        assert!(!state.check_for_updates);
    }
}

#[test]
fn about_builds_for_every_update_status() {
    for app_mode in [AppMode::Code, AppMode::Markdown] {
        for update_status in [UpdateStatus::Unknown, UpdateStatus::UpToDate, UpdateStatus::Newer("99.0.0".into())] {
            let state = State { app_mode, update_status, settings_open: true, settings_category: SettingsCategory::About, ..State::default() };
            assert!(crate::ui::settings_panel::view(&state).is_some());
        }
    }
}
