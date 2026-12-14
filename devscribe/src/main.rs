// Release builds on Windows are GUI apps: no console window opening
// alongside the editor. (Piped stdout, which `--claude-permission-hook`
// answers on, still works.)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod claude_permission_hook;
mod color;
mod density;
mod fonts;
mod fs_tree;
mod fuzzy;
mod keymap;
mod logging;
mod recent_projects;
mod server_install;
mod session;
mod settings;
mod snippet;
mod state;
mod text_scale;
mod ui;
mod widgets;

use std::path::{Path, PathBuf};

use iced::font::Weight;
use iced::window;
use iced::{Element, Task};
use state::{Message, State};

const ICON_RGBA: &[u8] = include_bytes!("../assets/icons/devscribe-icon-64.rgba");
const ICON_SIZE: u32 = 64;

/// Opens the main window itself, since a `Daemon` (unlike the old
/// single-window `Application`) doesn't open one automatically — see
/// `state::State::main_window_id`'s own doc comment for why `update` needs
/// to know this id, and `main`'s own comment for why this is a `Daemon` at
/// all rather than `Application`.
///
/// `project_path`, when given, is a directory to open instead of whatever
/// `State::default()` auto-reopens — this is how `spawn_project_window`'s
/// "Open in New Window" prompt actually gets its new window onto the right
/// project: it launches a second copy of this same binary with the target
/// path as its one CLI argument (see `main`), and that argument flows here.
/// Window settings that let the desktop match our windows to
/// `devscribe.desktop` (dock icon, grouping). On Wayland this sets the
/// `app_id`, on X11 the `WM_CLASS` — iced leaves both empty by default, which
/// makes docks show a generic "unknown" icon.
pub fn platform_specific() -> window::settings::PlatformSpecific {
    #[allow(clippy::needless_update)]
    window::settings::PlatformSpecific {
        #[cfg(target_os = "linux")]
        application_id: "devscribe".to_string(),
        ..Default::default()
    }
}

fn boot(project_path: Option<PathBuf>) -> (State, Task<Message>) {
    let mut state = State::default();
    let (id, opened) = window::open(window::Settings {
        icon: Some(window_icon()),
        maximized: true,
        size: (1280.0, 800.0).into(),
        platform_specific: platform_specific(),
        ..window::Settings::default()
    });
    state.main_window_id = Some(id);
    let mut tasks = vec![opened.map(|_| Message::Noop)];
    // The explicit CLI path wins over the "last session" guess. Either way
    // the project loads in the background: the window opens on the welcome
    // screen with a loading overlay instead of blank until the walk is done.
    let reopen = state.startup_reopen.take();
    if let Some(path) = project_path.or(reopen) {
        tasks.push(state::start_loading_project(&mut state, path, false));
    }
    (state, Task::batch(tasks))
}

fn view(state: &State, window: window::Id) -> Element<'_, Message> {
    ui::shell::view(state, window)
}

fn title(state: &State, window: window::Id) -> String {
    match state.solo_windows.get(&window) {
        Some(solo) => solo.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "DevScribe".into()),
        None => "DevScribe".into(),
    }
}

fn window_icon() -> window::Icon {
    window::icon::from_rgba(ICON_RGBA.to_vec(), ICON_SIZE, ICON_SIZE)
        .expect("devscribe-icon-64.rgba must be exactly ICON_SIZE x ICON_SIZE RGBA8 pixels")
}

pub fn main() -> iced::Result {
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

    logging::init();

    // A single positional argument, `devscribe <path>` — the only way this
    // binary is ever invoked with one (see `--claude-permission-hook`
    // above, handled and returned from already): `spawn_project_window`
    // relaunching itself for "Open in New Window." Not a general CLI, just
    // enough for `boot` to bypass its own auto-reopened project.
    let project_path = args.get(1).map(PathBuf::from).filter(|p| p.is_dir());

    // `daemon` rather than `application`: `Message::OpenInNewWindow` needs a
    // second, independently-titled OS window (see `ui::solo_window`), and
    // `application`'s `view`/`title` builders only ever take `&State` — no
    // `window::Id` — so there's no way to tell which window is which. `boot`
    // opens the main window itself, and `Message::WindowClosed` calls
    // `iced::exit()` when it goes away, since a `Daemon` otherwise keeps
    // running once every window has closed.
    let mut app = iced::daemon(move || boot(project_path.clone()), state::update, view)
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
