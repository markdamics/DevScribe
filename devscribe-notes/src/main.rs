//! DevScribe Notes: the standalone Markdown app. It shares its code with
//! the DevScribe code editor (the `devscribe` library), but is built,
//! packaged and installed on its own.

// No console window next to the app in Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> iced::Result {
    devscribe::run_notes()
}
