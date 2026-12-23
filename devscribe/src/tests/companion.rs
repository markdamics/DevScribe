use super::*;

#[cfg(unix)]
#[test]
fn finds_the_other_app_next_to_this_one_then_on_the_path() {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join(format!("devscribe-companion-{}", std::process::id()));
    let (own, on_path) = (base.join("own"), base.join("path"));
    let install = |dir: &Path, name: &str, mode: u32| {
        std::fs::create_dir_all(dir).unwrap();
        let file = dir.join(name);
        std::fs::write(&file, "").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        file
    };
    let look = |mode| find_in(mode, Some(own.clone()), Some(on_path.as_os_str()));

    // Only the editor is installed: Notes isn't found.
    let editor = install(&own, "devscribe", 0o755);
    assert_eq!(look(AppMode::Code), Some(editor));
    assert_eq!(look(AppMode::Markdown), None);

    let elsewhere = install(&on_path, "devscribe-notes", 0o755);
    assert_eq!(look(AppMode::Markdown), Some(elsewhere.clone()));

    // A file that can't be run doesn't count.
    install(&own, "devscribe-notes", 0o644);
    assert_eq!(look(AppMode::Markdown), Some(elsewhere));
    let beside = install(&own, "devscribe-notes", 0o755);
    assert_eq!(look(AppMode::Markdown), Some(beside));

    let _ = std::fs::remove_dir_all(base);
}
