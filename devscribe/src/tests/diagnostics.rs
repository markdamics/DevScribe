use super::*;

fn problem(backup: Option<&str>) -> Option<settings::LoadProblem> {
    Some(settings::LoadProblem { reason: "expected value at line 1".into(), backup: backup.map(PathBuf::from) })
}

#[test]
fn diagnostics_list_versions_servers_and_the_log_without_the_home_folder() {
    let mut state = State { root: PathBuf::from("/home/ada/app"), welcome_open: false, ..State::default() };
    state.lsp_servers.insert((state.root.clone(), LspLanguage::Rust), LspServer::ready_for_test());
    let log = ("[+1.0s] couldn't read /home/ada/app/a.rs".to_string(), PathBuf::from("/home/ada/.local/state/x.log"));

    let text = diagnostics_text(&state, Some(log), Some(Path::new("/home/ada")));

    assert!(text.starts_with(concat!("DevScribe ", env!("CARGO_PKG_VERSION"))), "{text}");
    assert!(text.contains("- rust-analyzer: Ready"), "{text}");
    assert!(text.contains("couldn't read ~/app/a.rs"), "{text}");
    assert!(!text.contains("ada"), "{text}");
}

#[test]
fn open_log_without_a_log_says_so() {
    let mut state = State::default();
    let _ = update(&mut state, Message::OpenLog);
    assert_eq!(state.toasts.len(), 1);
}

#[test]
fn both_commands_are_in_the_palette_in_both_modes() {
    for app_mode in [AppMode::Code, AppMode::Markdown] {
        let state = State { app_mode, ..State::default() };
        let labels: Vec<String> = all_palette_entries(&state).into_iter().map(|entry| entry.label).collect();
        for label in ["Open Log", "Copy Diagnostics"] {
            assert!(labels.iter().any(|l| l == label), "{label} in {app_mode:?}");
        }
    }
}

#[test]
fn the_settings_notice_is_shown_once_and_offers_the_backup() {
    let mut state = State { settings_problem: problem(Some("/tmp/settings.json.bak")), ..State::default() };
    show_settings_problem(&mut state);
    show_settings_problem(&mut state);
    assert_eq!(state.toasts.len(), 1);
    let action = state.toasts[0].action.as_ref().expect("a button to open the backup");
    assert!(matches!(&*action.message, Message::OpenAppFile(path) if path.ends_with("settings.json.bak")));
}

#[test]
fn the_settings_notice_waits_for_the_project_being_reopened() {
    let dir = std::env::temp_dir().join(format!("devscribe-notice-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let loading = LoadingProject { name: "notice".into(), path: dir.clone() };
    let mut state = State { settings_problem: problem(None), loading_project: Some(loading), ..State::default() };
    show_settings_problem(&mut state);
    assert!(state.toasts.is_empty());

    let snapshot = sidebar::snapshot_project(&dir, false);
    apply_loaded_project(&mut state, LoadedProject { root: dir.clone(), snapshot });

    assert_eq!(state.toasts.len(), 1, "loading a project clears toasts, so it has to come after");
    session::forget(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}
