//! Telling the user what went wrong: the "Open Log" and "Copy Diagnostics"
//! commands, and the notice about a settings file that couldn't be used.

use super::*;

/// How much of the log goes into "Copy Diagnostics".
const LOG_LINES: usize = 50;

pub(super) fn open_log(state: &mut State) -> iced::Task<Message> {
    match crate::logging::latest() {
        Some(path) => open_app_file(state, path),
        None => {
            push_toast(state, ToastKind::Success, "Nothing has gone wrong yet, so there is no log");
            iced::Task::none()
        }
    }
}

/// Opens one of DevScribe's own files (a log, a settings backup): in a tab,
/// or in the default app where there are no tabs for it.
pub(super) fn open_app_file(state: &mut State, path: PathBuf) -> iced::Task<Message> {
    if state.app_mode == AppMode::Markdown || state.welcome_open {
        return sidebar::open_externally(state, path, "Couldn't open the file.");
    }
    open_or_focus_file(state, path);
    iced::Task::none()
}

pub(super) fn copy_diagnostics(state: &mut State) -> iced::Task<Message> {
    let log = crate::logging::latest().map(|path| (crate::logging::tail(&path, LOG_LINES), path));
    let text = diagnostics_text(state, log, dirs::home_dir().as_deref());
    push_toast(state, ToastKind::Success, "Copied diagnostics");
    iced::clipboard::write(text)
}

/// Markdown, ready to paste into a bug report. The home folder is written as
/// `~` so the user's name doesn't end up in there.
fn diagnostics_text(state: &State, log: Option<(String, PathBuf)>, home: Option<&Path>) -> String {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| "unknown".to_string());
    let mut lines = vec![
        format!("DevScribe {}", env!("CARGO_PKG_VERSION")),
        format!("- System: {} {}", std::env::consts::OS, std::env::consts::ARCH),
        format!("- Desktop: {} ({})", env("XDG_CURRENT_DESKTOP"), env("XDG_SESSION_TYPE")),
        format!("- Window: {}", if state.app_mode == AppMode::Markdown { "Notes" } else { "code editor" }),
    ];
    if state.app_mode == AppMode::Code && !state.lsp_enabled {
        lines.push("- Language servers: off".to_string());
    }
    for server in lsp_server_summaries(state) {
        lines.push(format!("- {}: {:?}", server.key.1.command(), server.status));
    }
    match log {
        Some((tail, path)) => lines.push(format!("\nLog ({}):\n```\n{tail}\n```", path.display())),
        None => lines.push("- Log: none".to_string()),
    }
    let text = lines.join("\n");
    match home.and_then(Path::to_str).filter(|home| home.len() > 1) {
        Some(home) => text.replace(home, "~"),
        None => text,
    }
}

/// Says that the settings were reset, once. At startup this waits for the
/// project that is being reopened, since loading one clears the toasts.
pub fn show_settings_problem(state: &mut State) {
    if state.loading_project.is_some() {
        return;
    }
    let Some(problem) = state.settings_problem.take() else {
        return;
    };
    match problem.backup {
        Some(backup) => push_toast_with_action(
            state,
            ToastKind::Warning,
            format!("Settings were reset: settings.json is broken ({}). Your old file is in settings.json.bak", problem.reason),
            "Open",
            Message::OpenAppFile(backup),
        ),
        None => push_toast(
            state,
            ToastKind::Error,
            format!("Using default settings, and changes won't be saved: settings.json can't be used ({})", problem.reason),
        ),
    }
}

#[cfg(test)]
#[path = "../tests/diagnostics.rs"]
mod tests;
