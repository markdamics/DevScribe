use super::*;
use crate::web_project::tests::TempDir;

const PLUGIN: &str = r#"{"id": "my plugin", "component": "./W.qml"}"#;

#[test]
fn finds_configs_and_plugins() {
    let dir = TempDir::new(
        "desktop",
        &[("app/shell.qml", ""), ("bar/plugin.json", PLUGIN), ("other/plugin.json", r#"{"id": "x"}"#), ("config/hypr/hyprland.lua", "")],
    );
    let project = DesktopProject::detect(&dir.0);
    assert_eq!(project.quickshell, [dir.0.join("app")]);
    assert_eq!(project.plugins, [dir.0.join("bar")]);
    assert_eq!(project.hyprland, [dir.0.join("config/hypr")]);
}

#[test]
fn a_config_without_the_settings_file_is_noticed_until_its_created() {
    let dir = TempDir::new("desktop-ini", &[("app/shell.qml", ""), ("app/a/B.qml", ""), ("C.qml", "")]);
    let project = DesktopProject::detect(&dir.0);
    let app = dir.0.join("app");
    assert_eq!(project.config_without_qmlls_ini(&app.join("a/B.qml")), Some(app.as_path()));
    assert_eq!(project.config_without_qmlls_ini(&dir.0.join("C.qml")), None);
    create_qmlls_ini(&app).unwrap();
    assert_eq!(project.config_without_qmlls_ini(&app.join("a/B.qml")), None);

    std::fs::write(app.join(QMLLS_INI), "mine").unwrap();
    assert!(create_qmlls_ini(&app).is_err());
    assert_eq!(std::fs::read_to_string(app.join(QMLLS_INI)).unwrap(), "mine");
}

#[cfg(unix)]
#[test]
fn finds_the_modules_quickshell_generated() {
    let dir = TempDir::new(
        "desktop-vfs",
        &[
            ("app/shell.qml", ""),
            ("quickshell/vfs/app/qs/qmldir", ""),
            ("quickshell/vfs/app/.qmlls.ini", ""),
            ("quickshell/vfs/dms/qs/Modules/Plugins/qmldir", ""),
            ("quickshell/by-shell/dms/instance", ""),
            ("quickshell/vfs/old/qs/Modules/Plugins/qmldir", ""),
        ],
    );
    let vfs = dir.0.join("quickshell/vfs");
    assert_eq!(dms_modules(&dir.0), Some(vfs.join("dms")));

    let app = dir.0.join("app");
    assert_eq!(generated_modules(&app), None);
    std::os::unix::fs::symlink(vfs.join("app/.qmlls.ini"), app.join(QMLLS_INI)).unwrap();
    assert_eq!(generated_modules(&app), Some(vfs.join("app")));
    std::fs::remove_dir_all(&vfs).unwrap();
    assert_eq!(generated_modules(&app), None, "a link left from an earlier session");
}

#[test]
fn import_paths_of_the_settings_file_are_kept() {
    let dir = TempDir::new("desktop-paths", &[("lib/x.qml", ""), (QMLLS_INI, "[General]\nimportPaths=\"lib:/nowhere\"\n")]);
    assert_eq!(import_paths(&dir.0), [dir.0.join("lib")]);
    assert!(DesktopProject::detect(&dir.0).qml_folders().contains(&dir.0.join("lib")));
    assert!(import_paths(&dir.0.join("lib")).is_empty());
}

#[test]
fn offers_commands_for_installed_programs_only() {
    let dir = TempDir::new("desktop-tasks", &[("shell.qml", ""), ("plugin.json", PLUGIN), ("hyprland.lua", "")]);
    assert!(commands_in(&dir.0, |_| false).is_empty());
    let commands = commands_in(&dir.0, |_| true);
    for expected in ["qs -p .", "dms ipc call plugins reload 'my plugin'", "Hyprland --verify-config --config hyprland.lua", "hyprctl reload"] {
        assert!(commands.iter().any(|command| command == expected), "{expected} in {commands:?}");
    }
    assert!(commands.iter().any(|command| command.contains("qmllint6")));
}

#[test]
fn finds_the_plugin_a_file_is_part_of() {
    let dir = TempDir::new("desktop-part", &[("bar/plugin.json", PLUGIN), ("bar/a/B.qml", ""), ("C.qml", "")]);
    let of = |name: &str| plugin_with(&dir.0.join(name), &dir.0);
    assert_eq!(of("bar/a/B.qml").as_deref(), Some("my plugin"));
    assert_eq!(of("bar/plugin.json").as_deref(), Some("my plugin"));
    assert_eq!(of("bar/README.md"), None);
    assert_eq!(of("C.qml"), None);
}

#[test]
fn only_a_loaded_plugin_is_reloaded() {
    let dms = |status: &'static str, reload: Option<&'static str>| {
        reload_if_loaded(move |action| match action {
            "status" => Ok(status.to_string()),
            "reload" => Ok(reload.expect("it must not be asked to").to_string()),
            other => panic!("{other}"),
        })
    };
    assert_eq!(dms("loaded", Some("PLUGIN_RELOAD_SUCCESS: a")), Ok(true));
    assert!(dms("loaded", Some("PLUGIN_RELOAD_FAILED: a")).unwrap_err().contains("FAILED"));
    assert_eq!(dms("disabled", None), Ok(false));
    assert_eq!(dms("PLUGIN_NOT_FOUND: a", None), Ok(false));
    assert!(reload_if_loaded(|_| Err("DMS isn't running".into())).is_err());
}
