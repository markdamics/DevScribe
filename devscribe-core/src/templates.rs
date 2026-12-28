//! Starter files for new desktop projects.
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    Quickshell,
    DmsPlugin,
}

impl Template {
    pub const ALL: [Template; 2] = [Template::Quickshell, Template::DmsPlugin];

    pub fn label(self) -> &'static str {
        match self {
            Self::Quickshell => "New Quickshell Config",
            Self::DmsPlugin => "New DMS Plugin",
        }
    }

    /// Writes the files into `dir`, named after it. Does nothing if one of
    /// them is already there.
    pub fn create(self, dir: &Path) -> Result<(), String> {
        let folder = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let words: Vec<String> = folder.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).map(capitalized).collect();
        // A QML component's name has to start with a capital letter.
        let mut component = words.concat();
        if !component.starts_with(|c: char| c.is_ascii_alphabetic()) {
            component.insert_str(0, "My");
        }
        let files = match self {
            // Empty: Quickshell links it to the settings qmlls needs.
            Self::Quickshell => vec![("shell.qml".to_string(), SHELL_QML.to_string()), (crate::desktop_project::QMLLS_INI.to_string(), String::new())],
            Self::DmsPlugin => {
                let id = component[..1].to_ascii_lowercase() + &component[1..];
                let name = if words.is_empty() { component.clone() } else { words.join(" ") };
                let fill = |text: &str| text.replace("@ID@", &id).replace("@NAME@", &name).replace("@COMPONENT@", &component);
                vec![
                    ("plugin.json".to_string(), fill(PLUGIN_JSON)),
                    (format!("{component}Widget.qml"), fill(WIDGET_QML)),
                    ("README.md".to_string(), fill(PLUGIN_README)),
                ]
            }
        };
        if let Some((name, _)) = files.iter().find(|(name, _)| dir.join(name).symlink_metadata().is_ok()) {
            return Err(format!("{folder} already has a {name}"));
        }
        for (name, text) in files {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dir.join(&name))
                .and_then(|mut file| file.write_all(text.as_bytes()))
                .map_err(|err| format!("couldn't write {name}: {err}"))?;
        }
        Ok(())
    }
}

fn capitalized(word: &str) -> String {
    word[..1].to_ascii_uppercase() + &word[1..]
}

const SHELL_QML: &str = r##"import QtQuick
import Quickshell

ShellRoot {
    PanelWindow {
        implicitHeight: 32
        color: "#2e3440"

        anchors {
            top: true
            left: true
            right: true
        }

        SystemClock {
            id: clock
            precision: SystemClock.Minutes
        }

        Text {
            anchors.centerIn: parent
            color: "#eceff4"
            text: Qt.formatDateTime(clock.date, "ddd d MMM  hh:mm")
        }
    }
}
"##;

const PLUGIN_JSON: &str = r#"{
    "id": "@ID@",
    "name": "@NAME@",
    "description": "A bar widget",
    "version": "0.1.0",
    "author": "",
    "type": "widget",
    "capabilities": ["dankbar-widget"],
    "component": "./@COMPONENT@Widget.qml",
    "icon": "widgets",
    "permissions": []
}
"#;

const WIDGET_QML: &str = r#"import QtQuick
import qs.Common
import qs.DCommon.Widgets
import qs.Modules.Plugins

PluginComponent {
    id: root

    horizontalBarPill: Component {
        StyledText {
            text: "@NAME@"
            color: Theme.surfaceText
        }
    }

    verticalBarPill: Component {
        StyledText {
            text: "@NAME@".charAt(0)
            color: Theme.surfaceText
        }
    }
}
"#;

const PLUGIN_README: &str = r#"# @NAME@

A DMS plugin. To try it, link this folder into DMS's plugins and turn it on:

```sh
ln -s "$PWD" ~/.config/dms/plugins/@ID@
dms ipc call plugin-scan scan
dms ipc call plugins enable @ID@
```

Then add the widget to the bar in DMS's settings. After a change:

```sh
dms ipc call plugins reload @ID@
```
"#;

#[cfg(test)]
#[path = "tests/templates.rs"]
mod tests;
