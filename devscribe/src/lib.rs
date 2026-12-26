//! The code behind both DevScribe apps: the code editor (`run_editor`, the
//! `devscribe` binary in `main.rs`) and DevScribe Notes (`run_notes`, the
//! `devscribe-notes` crate). They share one state machine and differ by
//! `AppMode`; each works without the other installed (`companion`).

mod claude_permission_hook;
mod color;
mod companion;
#[cfg(feature = "demo")]
pub mod demo;
mod density;
mod external_open;
mod fonts;
mod fs_tree;
mod fuzzy;
mod keymap;
mod logging;
mod md_instance;
mod mermaid;
mod recent_projects;
mod recovery;
mod server_install;
mod session;
mod settings;
mod snippet;
mod state;
mod terminal;
mod text_scale;
mod ui;
mod update_check;
mod widgets;

use std::path::Path;

use iced::font::Weight;
use iced::window;
use iced::{Element, Task};
use state::{AppMode, LaunchMode, Message, State};

const ICON_RGBA: &[u8] = include_bytes!("../assets/icons/devscribe-icon-64.rgba");
/// The Notes window's own icon: the same fold-mark `<` chevron with text
/// lines in place of the `>` (`devscribe-notes-icon-source.svg`), so the two
/// apps look related but are told apart in docks and task switchers.
const NOTES_ICON_RGBA: &[u8] = include_bytes!("../assets/icons/devscribe-notes-icon-64.rgba");
const ICON_SIZE: u32 = 64;

/// Opens the main window itself, since a `Daemon` (unlike the old
/// single-window `Application`) doesn't open one automatically — see
/// `state::State::main_window_id`'s own doc comment for why `update` needs
/// to know this id, and `run`'s own comment for why this is a `Daemon` at
/// all rather than `Application`.
///
/// `project_path`, when given, is a directory to open instead of whatever
/// `State::default()` auto-reopens — this is how `spawn_project_window`'s
/// "Open in New Window" prompt actually gets its new window onto the right
/// project: it launches a second copy of this same binary with the target
/// path as its one CLI argument (see `run_editor`), and that argument flows here.
/// Window settings that let the desktop match our windows to
/// `devscribe.desktop` (dock icon, grouping). On Wayland this sets the
/// `app_id`, on X11 the `WM_CLASS` — iced leaves both empty by default, which
/// makes docks show a generic "unknown" icon.
///
/// The Markdown Notes window gets its own `devscribe-notes` id (matching
/// `devscribe-notes.desktop`), so docks and Hyprland rules tell it apart
/// from the code editor.
pub fn platform_specific() -> window::settings::PlatformSpecific {
    platform_specific_for(APP_MODE.get().copied().unwrap_or_default())
}

pub fn platform_specific_for(mode: AppMode) -> window::settings::PlatformSpecific {
    #[cfg(not(target_os = "linux"))]
    let _ = mode;
    #[allow(clippy::needless_update)]
    window::settings::PlatformSpecific {
        #[cfg(target_os = "linux")]
        application_id: companion::binary_name(mode).to_string(),
        ..Default::default()
    }
}

/// This process's mode, for `platform_specific` (called from places with no
/// `State` at hand, like `open_in_new_window`).
static APP_MODE: std::sync::OnceLock<AppMode> = std::sync::OnceLock::new();

fn boot(launch: LaunchMode) -> (State, Task<Message>) {
    let mut state = State::default();
    let project_path = match launch {
        LaunchMode::Code { project, files } => {
            state.pending_open_files = files;
            project
        }
        LaunchMode::Markdown(files) => {
            state::enter_markdown_mode(&mut state, files);
            None
        }
    };
    let other = if state.app_mode == AppMode::Code { AppMode::Markdown } else { AppMode::Code };
    state.companion_installed = companion::find(other).is_some();
    let (id, opened) = window::open(window::Settings {
        icon: Some(window_icon(state.app_mode)),
        // The Notes window is a document window, not an IDE: a comfortable
        // reading size rather than maximized.
        maximized: state.app_mode == AppMode::Code,
        size: if state.app_mode == AppMode::Code { (1280.0, 800.0) } else { (1100.0, 820.0) }.into(),
        platform_specific: platform_specific(),
        // Closing goes through `Message::WindowCloseRequested`, which asks
        // about unsaved changes first.
        exit_on_close_request: false,
        ..window::Settings::default()
    });
    state.main_window_id = Some(id);
    let mut tasks = vec![opened.map(|_| Message::Noop)];
    tasks.push(state::rescan_notes_folder(&state));
    tasks.push(state::check_for_updates_at_startup(&state));
    // The explicit CLI path wins over the "last session" guess. Either way
    // the project loads in the background: the window opens on the welcome
    // screen with a loading overlay instead of blank until the walk is done.
    let reopen = state.startup_reopen.take();
    if state.app_mode == AppMode::Code
        && let Some(path) = project_path.or(reopen)
    {
        tasks.push(state::start_loading_project(&mut state, path, false));
    }
    state::show_settings_problem(&mut state);
    (state, Task::batch(tasks))
}

fn view(state: &State, window: window::Id) -> Element<'_, Message> {
    ui::shell::view(state, window)
}

fn title(state: &State, window: window::Id) -> String {
    if state.app_mode == AppMode::Markdown {
        let active = state::active_file_path(state).and_then(|p| state::find_editor(state, &p).map(|e| (p, e.document.is_dirty())));
        return match active {
            Some((path, dirty)) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                format!("{}{name} \u{2014} DevScribe Notes", if dirty { "\u{25cf} " } else { "" })
            }
            None => "DevScribe Notes".into(),
        };
    }
    match state.solo_windows.get(&window) {
        Some(solo) => solo.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "DevScribe".into()),
        None => "DevScribe".into(),
    }
}

fn window_icon(mode: AppMode) -> window::Icon {
    let rgba = match mode {
        AppMode::Code => ICON_RGBA,
        AppMode::Markdown => NOTES_ICON_RGBA,
    };
    window::icon::from_rgba(rgba.to_vec(), ICON_SIZE, ICON_SIZE)
        .expect("window icon .rgba files must be exactly ICON_SIZE x ICON_SIZE RGBA8 pixels")
}

/// The code editor app: `devscribe [folder | files]`.
pub fn run_editor() -> iced::Result {
    // A hidden, non-GUI entry point: `claude` (spawned by the AI Chat
    // Assist backend, `devscribe_core::claude_agent`) re-invokes this same
    // binary as its `PreToolUse` hook for every gated tool call, rather
    // than a separate shipped executable. Handled before anything
    // iced-related so a hook invocation never so much as touches a
    // window/GPU context.
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--claude-permission-hook") {
        if let Some(socket_path) = args.get(pos + 1) {
            claude_permission_hook::run(Path::new(socket_path));
        }
        return Ok(());
    }
    if let Some(pos) = args.iter().position(|a| a == "--claude-snapshot-hook") {
        if let Some(socket_path) = args.get(pos + 1) {
            claude_permission_hook::run_snapshot(Path::new(socket_path));
        }
        return Ok(());
    }
    if print_version(&args, AppMode::Code) {
        return Ok(());
    }

    // `devscribe --markdown` opened Notes when both were one program, and
    // menu entries from back then still use it.
    let wants_notes = args[1..].iter().any(|a| a == "--markdown" || a == "--notes");
    if wants_notes {
        companion::become_notes(&args[1..]);
        eprintln!("DevScribe Notes isn't installed (it's a separate download); opening the code editor instead.");
    }

    logging::init();
    run(state::parse_editor_args(&args[1..]))
}

/// The Markdown notes app: `devscribe-notes [files]`.
pub fn run_notes() -> iced::Result {
    let args: Vec<String> = std::env::args().collect();
    if print_version(&args, AppMode::Markdown) {
        return Ok(());
    }

    logging::init();
    let files = state::parse_notes_args(&args[1..]);
    // Single-instance: if a Notes window is already running, hand it these
    // files and exit before creating any window.
    if md_instance::try_hand_off(&md_instance::socket_path(), &files) {
        return Ok(());
    }
    let _ = APP_MODE.set(AppMode::Markdown);
    run(LaunchMode::Markdown(files))
}

/// `--version`. Also lets the release workflow smoke-test the installed
/// packages in headless distro containers, where no window can open.
fn print_version(args: &[String], mode: AppMode) -> bool {
    let asked = args.get(1).is_some_and(|a| a == "--version" || a == "-V");
    if asked {
        println!("{} {}", companion::binary_name(mode), env!("CARGO_PKG_VERSION"));
    }
    asked
}

fn run(launch: LaunchMode) -> iced::Result {
    // `daemon` rather than `application`: `Message::OpenInNewWindow` needs a
    // second, independently-titled OS window (see `ui::solo_window`), and
    // `application`'s `view`/`title` builders only ever take `&State` — no
    // `window::Id` — so there's no way to tell which window is which. `boot`
    // opens the main window itself, and `Message::WindowClosed` calls
    // `iced::exit()` when it goes away, since a `Daemon` otherwise keeps
    // running once every window has closed.
    let mut app = iced::daemon(move || boot(launch.clone()), state::update, view)
        .title(title)
        .default_font(fonts::sans(Weight::Normal))
        // Off by default in iced; on for the smoother glyph/vector edges
        // (caret, selection/diff-gutter shapes, rounded corners) this app's
        // small-size monospace text and dense chrome both benefit from.
        .antialiasing(true)
        .subscription(state::subscription);

    for bytes in fonts::BYTES {
        app = app.font(*bytes);
    }

    app.run()
}

#[cfg(test)]
#[path = "tests/window_icon.rs"]
mod tests;
