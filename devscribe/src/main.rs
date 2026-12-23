//! The DevScribe code editor. Everything lives in the library, which the
//! separate DevScribe Notes app (`devscribe-notes`) is built from too.

// Release builds on Windows are GUI apps: no console window opening
// alongside the editor. (Piped stdout, which `--claude-permission-hook`
// answers on, still works.)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> iced::Result {
    devscribe::run_editor()
}
