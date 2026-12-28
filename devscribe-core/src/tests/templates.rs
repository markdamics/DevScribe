use super::*;
use crate::desktop_project::{DesktopProject, plugin_id};
use crate::web_project::tests::TempDir;

#[test]
fn a_plugin_is_named_after_its_folder() {
    let dir = TempDir::new("template-plugin", &[("my-cool_bar/.gitignore", "")]);
    let folder = dir.0.join("my-cool_bar");
    Template::DmsPlugin.create(&folder).unwrap();
    assert_eq!(plugin_id(&folder).as_deref(), Some("myCoolBar"));
    let json = crate::web_project::read_json(&folder.join("plugin.json"));
    assert_eq!(json["name"], "My Cool Bar");
    assert!(folder.join(json["component"].as_str().unwrap()).is_file());
    assert!(!std::fs::read_to_string(folder.join("README.md")).unwrap().contains('@'));
}

#[test]
fn a_folder_name_without_letters_still_gives_a_valid_component() {
    let dir = TempDir::new("template-odd", &[("静/x", ""), ("3d/x", "")]);
    for (folder, id) in [("静", "my"), ("3d", "my3d")] {
        Template::DmsPlugin.create(&dir.0.join(folder)).unwrap();
        assert_eq!(plugin_id(&dir.0.join(folder)).as_deref(), Some(id));
    }
}

#[test]
fn a_config_is_set_up_for_the_language_server() {
    let dir = TempDir::new("template-shell", &[("x", "")]);
    Template::Quickshell.create(&dir.0).unwrap();
    let project = DesktopProject::detect(&dir.0);
    assert_eq!(project.quickshell, std::slice::from_ref(&dir.0));
    assert_eq!(project.config_without_qmlls_ini(&dir.0.join("shell.qml")), None);
}

#[test]
fn nothing_is_written_over_existing_files() {
    let dir = TempDir::new("template-taken", &[("README.md", "mine")]);
    let error = Template::DmsPlugin.create(&dir.0).unwrap_err();
    assert!(error.contains("README.md"), "{error}");
    assert_eq!(std::fs::read_to_string(dir.0.join("README.md")).unwrap(), "mine");
    assert!(!dir.0.join("plugin.json").exists());
}
