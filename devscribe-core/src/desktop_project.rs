//! What a project has to do with the Linux desktop: Quickshell configs, DMS
//! plugins and Hyprland configs, and where their language servers find the
//! modules and APIs those use.
use std::path::{Path, PathBuf};

use crate::web_project::{project_files, read_json};

/// Quickshell's link to the settings it writes for qmlls. It only does so
/// when a config has a file with this name.
pub const QMLLS_INI: &str = ".qmlls.ini";

const QML_FOLDERS: &[&str] = &["/usr/share/dux-qt-runtime/qml", "/usr/lib64/qt6/qml", "/usr/lib/qt6/qml", "/usr/lib/x86_64-linux-gnu/qt6/qml"];
const HYPRLAND_STUBS: &[&str] = &["/usr/share/hypr/stubs", "/usr/local/share/hypr/stubs"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopProject {
    pub root: PathBuf,
    /// Folders with a `shell.qml`.
    pub quickshell: Vec<PathBuf>,
    /// Folders of DMS plugins.
    pub plugins: Vec<PathBuf>,
    /// Folders with a `hyprland.lua`.
    pub hyprland: Vec<PathBuf>,
}

impl DesktopProject {
    pub fn detect(root: &Path) -> Self {
        let mut project = Self { root: root.to_path_buf(), ..Self::default() };
        for file in project_files(root) {
            let (Some(dir), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str())) else { continue };
            match name {
                "shell.qml" => project.quickshell.push(dir.to_path_buf()),
                "hyprland.lua" => project.hyprland.push(dir.to_path_buf()),
                "plugin.json" if plugin_id(dir).is_some() => project.plugins.push(dir.to_path_buf()),
                _ => {}
            }
        }
        project
    }

    /// Where QML modules are looked for, besides Qt's own folder. qmlls reads
    /// these instead of the ones in a `.qmlls.ini`, so they're included.
    pub fn qml_folders(&self) -> Vec<PathBuf> {
        let mut folders = system_qml_folders();
        for dir in self.quickshell.iter().chain([&self.root]) {
            for folder in import_paths(dir) {
                if !folders.contains(&folder) {
                    folders.push(folder);
                }
            }
        }
        folders.extend(self.quickshell.iter().filter_map(|dir| generated_modules(dir)));
        if !self.plugins.is_empty() {
            folders.extend(runtime_dir().and_then(|dir| dms_modules(&dir)));
        }
        folders
    }

    /// Definitions for the Lua server.
    pub fn lua_folders(&self) -> Vec<PathBuf> {
        if self.hyprland.is_empty() {
            return Vec::new();
        }
        HYPRLAND_STUBS.iter().map(PathBuf::from).filter(|dir| dir.is_dir()).take(1).collect()
    }

    /// The Quickshell config `path` is in, if it has no `.qmlls.ini`, so that
    /// its own `qs.*` modules can't be found.
    pub fn config_without_qmlls_ini(&self, path: &Path) -> Option<&Path> {
        let config = self.quickshell.iter().filter(|dir| path.starts_with(dir)).max_by_key(|dir| dir.as_os_str().len())?;
        // Also there when it's a link to settings of an earlier session.
        config.join(QMLLS_INI).symlink_metadata().is_err().then_some(config)
    }
}

/// The id of the DMS plugin in `dir`. Other programs have a `plugin.json` too.
pub fn plugin_id(dir: &Path) -> Option<String> {
    let json = read_json(&dir.join("plugin.json"));
    let is_plugin = json.get("component").or_else(|| json.get("components")).is_some();
    json.get("id")?.as_str().filter(|_| is_plugin).map(String::from)
}

fn runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
}

fn system_qml_folders() -> Vec<PathBuf> {
    let from_env = std::env::var_os("QML_IMPORT_PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&from_env).filter(|dir| dir.is_absolute()).collect();
    folders.extend(QML_FOLDERS.iter().map(PathBuf::from));
    folders.retain(|dir| dir.join("Quickshell").is_dir());
    folders.dedup();
    folders
}

/// The `importPaths` of the `.qmlls.ini` in `dir`.
fn import_paths(dir: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(dir.join(QMLLS_INI)).unwrap_or_default();
    let value = text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "importPaths").then(|| value.trim().trim_matches('"'))
    });
    let paths = std::env::split_paths(value.unwrap_or_default()).filter(|path| !path.as_os_str().is_empty());
    paths.map(|path| dir.join(path)).filter(|path| path.is_dir()).collect()
}

/// The folder with the `qs.*` modules Quickshell generated for `config`:
/// where its `.qmlls.ini` links to.
fn generated_modules(config: &Path) -> Option<PathBuf> {
    let target = std::fs::read_link(config.join(QMLLS_INI)).ok()?;
    let folder = config.join(target).parent()?.to_path_buf();
    folder.join("qs").is_dir().then_some(folder)
}

/// The same for DMS, which its plugins import from. It's there while DMS runs.
fn dms_modules(runtime_dir: &Path) -> Option<PathBuf> {
    let quickshell = runtime_dir.join("quickshell");
    let running = |id: &std::ffi::OsStr| std::fs::read_dir(quickshell.join("by-shell").join(id)).is_ok_and(|mut dir| dir.next().is_some());
    std::fs::read_dir(quickshell.join("vfs"))
        .ok()?
        .flatten()
        .filter(|entry| entry.path().join("qs/Modules/Plugins").is_dir())
        .max_by_key(|entry| (running(&entry.file_name()), entry.metadata().and_then(|meta| meta.modified()).ok()))
        .map(|entry| entry.path())
}

/// Creates the empty `.qmlls.ini` Quickshell fills in when it loads `config`.
pub fn create_qmlls_ini(config: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(config.join(QMLLS_INI)).map(|_| ())
}

/// The DMS plugin that `path`, somewhere below `root`, is part of. `None` for
/// files DMS doesn't load.
pub fn plugin_with(path: &Path, root: &Path) -> Option<String> {
    if !matches!(path.extension()?.to_str()?, "qml" | "js" | "mjs" | "json") {
        return None;
    }
    path.ancestors().skip(1).take_while(|dir| dir.starts_with(root)).find_map(plugin_id)
}

/// Has the running DMS load the plugin `id` again. `false` if it wasn't
/// loaded: reloading would turn it on. Blocks until DMS has answered.
pub fn reload_plugin(id: &str) -> Result<bool, String> {
    reload_if_loaded(|action| {
        let output = std::process::Command::new("dms").args(["ipc", "call", "plugins", action, id]).stdin(std::process::Stdio::null()).output();
        let output = output.map_err(|err| format!("couldn't run dms: {err}"))?;
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
        if output.status.success() { Ok(text(&output.stdout)) } else { Err(text(&output.stderr)) }
    })
}

/// `ask` gets DMS's answer to an action on the plugin.
fn reload_if_loaded(ask: impl Fn(&str) -> Result<String, String>) -> Result<bool, String> {
    if ask("status")? != "loaded" {
        return Ok(false);
    }
    // `dms` succeeds even if this didn't.
    let answer = ask("reload")?;
    if answer.contains("SUCCESS") { Ok(true) } else { Err(answer) }
}

/// The commands for what's in `dir`, for programs that are `installed`.
pub(crate) fn commands_in(dir: &Path, installed: impl Fn(&str) -> bool) -> Vec<String> {
    use crate::tasks::quote;
    let project = DesktopProject {
        root: dir.to_path_buf(),
        quickshell: dir.join("shell.qml").is_file().then(|| dir.to_path_buf()).into_iter().collect(),
        plugins: plugin_id(dir).map(|_| dir.to_path_buf()).into_iter().collect(),
        hyprland: Vec::new(),
    };
    let mut commands = Vec::new();
    if !project.quickshell.is_empty() && installed("qs") {
        commands.extend(["qs -p .", "qs log -p ."].map(String::from));
    }
    if let Some(id) = plugin_id(dir).filter(|_| installed("dms")) {
        commands.extend(["reload", "enable", "status"].map(|action| format!("dms ipc call plugins {action} {}", quote(&id))));
    }
    if !(project.quickshell.is_empty() && project.plugins.is_empty())
        && let Some(lint) = ["qmllint6", "qmllint"].into_iter().find(|name| installed(name))
    {
        let folders: String = project.qml_folders().iter().map(|dir| format!(" -I {}", quote(&dir.to_string_lossy()))).collect();
        commands.push(format!("find . -name '*.qml' -exec {lint}{folders} {{}} +"));
    }
    if dir.join("hyprland.lua").is_file() {
        if installed("Hyprland") {
            commands.push("Hyprland --verify-config --config hyprland.lua".into());
        }
        if installed("hyprctl") {
            commands.extend(["hyprctl reload", "hyprctl configerrors"].map(String::from));
        }
    }
    commands
}

/// Whether `program` can be run by name.
pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
#[path = "tests/desktop_project.rs"]
mod tests;
