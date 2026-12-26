//! Demo views for the README's screenshots (`--features demo`, run through
//! `examples/screenshots.rs`).
//!
//! Each `Scene` starts a fresh `State` on the sample project or notes in
//! `devscribe/demo/`, sends it the messages a user's clicks would, and draws
//! the app's real `view` into a PNG, offscreen. It needs a GPU (or a software
//! Vulkan driver like lavapipe), but no window or display server.
//!
//! Nothing here runs subscriptions: no language server, AI agent or file
//! watcher starts. What those would report is sent as messages instead.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use devscribe_core::claude_agent::{ClaudeCommand, ClaudeEvent};
use devscribe_core::lsp::{LspCommand, LspEvent, LspLanguage};
use iced::advanced::renderer::{Headless, Style};
use iced::advanced::widget::operation::Outcome;
use iced::advanced::{clipboard, mouse};
use iced::font::Weight;
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use iced::{Event, Pixels, Size, Task, Theme, window};
use iced_runtime::user_interface::{Cache, UserInterface};
use iced_runtime::{Action, task};

use crate::color::color;
use crate::state::{self, CursorPos, MdLayout, Message, State};
use crate::{fonts, ui};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// The size of the demo window, in logical pixels.
const WINDOW: Size = Size::new(1360.0, 850.0);

/// How often a scene may redraw before it has to have settled.
const MAX_FRAMES: usize = 20;

pub struct Options {
    /// Where the PNGs go; each scene adds its own subfolder and name.
    pub out: PathBuf,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    /// The scenes to draw, or all of them when empty.
    pub only: Vec<String>,
}

struct Scene {
    name: &'static str,
    /// Relative to `Options::out`.
    file: &'static str,
    set_up: fn(&mut Demo, &Home),
}

const SCENES: &[Scene] = &[
    Scene { name: "main_screen", file: "code_editor/main_screen.png", set_up: main_screen },
    Scene { name: "ai_assist", file: "code_editor/ai_assist.png", set_up: ai_assist },
    Scene { name: "search", file: "code_editor/search.png", set_up: search },
    Scene { name: "settings", file: "code_editor/settings.png", set_up: settings },
    Scene { name: "notes_edit", file: "markdown_notes/edit.png", set_up: |demo, home| notes(demo, home, MdLayout::Edit) },
    Scene { name: "notes_split", file: "markdown_notes/split.png", set_up: |demo, home| notes(demo, home, MdLayout::Split) },
    Scene { name: "notes_preview", file: "markdown_notes/preview.png", set_up: |demo, home| notes(demo, home, MdLayout::Preview) },
    Scene { name: "notes_empty", file: "markdown_notes/empty.png", set_up: notes_empty },
];

pub fn scene_names() -> impl Iterator<Item = &'static str> {
    SCENES.iter().map(|scene| scene.name)
}

/// Draws the scenes. Call it first thing in `main`: it changes this process's
/// environment, so no other thread may be running yet.
pub fn run(options: &Options) -> Result<()> {
    let home = Home::create()?;
    for scene in SCENES.iter().filter(|scene| options.only.is_empty() || options.only.iter().any(|name| name == scene.name)) {
        // Every scene starts as a first launch, whatever the last one saved.
        home.forget_app_data()?;
        let mut demo = Demo::new()?;
        (scene.set_up)(&mut demo, &home);
        let file = options.out.join(scene.file);
        demo.save(&file, options.scale)?;
        println!("{}", file.display());
    }
    Ok(())
}

// --- The scenes --------------------------------------------------------------

fn main_screen(demo: &mut Demo, home: &Home) {
    open_project(demo, home);
    // On `pages`, which highlights its other uses.
    demo.send(Message::OpenDiagnosticAt(home.project.join("src/site.rs"), CursorPos { line: 18, col: 16 }));
}

fn ai_assist(demo: &mut Demo, home: &Home) {
    open_project(demo, home);
    demo.send(Message::ChatOpenTab);
    let (sender, _) = mpsc::channel::<ClaudeCommand>(8);
    let events = [
        ClaudeEvent::SessionStarting,
        ClaudeEvent::Ready(sender),
        ClaudeEvent::SessionInit { session_id: "demo".into(), model: "claude-opus-5-6".into() },
        ClaudeEvent::OperatorText("Drafts still end up in public/. Can you fix that?".into()),
        ClaudeEvent::ToolUseStarted {
            id: "read".into(),
            name: "Read".into(),
            input: serde_json::json!({ "file_path": "src/site.rs" }),
        },
        ClaudeEvent::ToolResult { id: "read".into(), is_error: false },
        ClaudeEvent::AssistantText(
            "`Site::build` writes every page and never looks at `page.draft`. I'll filter the drafts out first, \
             and count only the pages that were written."
                .into(),
        ),
        ClaudeEvent::ToolUseStarted { id: "edit".into(), name: "Edit".into(), input: draft_edit() },
        ClaudeEvent::PermissionRequest { id: "edit".into(), tool_name: "Edit".into(), tool_input: draft_edit() },
    ];
    for event in events {
        demo.send(Message::Chat(event));
    }
}

fn draft_edit() -> serde_json::Value {
    serde_json::json!({
        "file_path": "src/site.rs",
        "old_string": "        for page in &self.pages {",
        "new_string": "        let finished: Vec<&Page> = self.pages.iter().filter(|page| !page.draft).collect();\n        for page in &finished {",
    })
}

fn search(demo: &mut Demo, home: &Home) {
    open_project(demo, home);
    demo.send(Message::FocusSearchTab);
    demo.send(Message::SearchQueryChanged("page".into()));
    demo.send(Message::SearchSubmit);
    // The real time differs from run to run.
    demo.state.search_elapsed = Duration::from_millis(2);
}

fn settings(demo: &mut Demo, home: &Home) {
    open_project(demo, home);
    demo.send(Message::ToggleSettings);
}

fn notes(demo: &mut Demo, home: &Home, layout: MdLayout) {
    demo.state.notes_folder = Some(home.notes.clone());
    demo.state.notes_sidebar_open = layout != MdLayout::Split;
    state::enter_markdown_mode(&mut demo.state, vec![home.notes.join("Reading list.md"), home.notes.join("Projects/Lantern.md")]);
    let scan = state::rescan_notes_folder(&demo.state);
    demo.run(scan);
    demo.send(Message::SetMdLayout(layout));
}

fn notes_empty(demo: &mut Demo, _home: &Home) {
    state::enter_markdown_mode(&mut demo.state, Vec::new());
    // Notes starts with an untitled note.
    demo.send(Message::CloseActiveTab);
}

/// The sample project with a few tabs open and its language server ready.
fn open_project(demo: &mut Demo, home: &Home) {
    let loading = state::start_loading_project(&mut demo.state, home.project.clone(), false);
    demo.run(loading);
    for file in ["Cargo.toml", "src/main.rs", "src/page.rs", "src/site.rs"] {
        demo.send(Message::SelectFile(home.project.join(file)));
    }
    let (sender, _) = mpsc::channel::<LspCommand>(8);
    demo.send(Message::Lsp((home.project.clone(), LspLanguage::Rust), LspEvent::Ready(sender)));
}

// --- The runtime -------------------------------------------------------------

/// The part of iced's event loop a still image needs: updates, the tasks they
/// return, widget operations (focus, scrolling) and drawing.
struct Demo {
    state: State,
    window: window::Id,
    executor: iced::executor::Default,
    renderer: iced::Renderer,
    /// The widgets' own state. `None` only while a frame is being built.
    cache: Option<Cache>,
}

impl Demo {
    fn new() -> Result<Self> {
        let mut state = State::default();
        let window = window::Id::unique();
        state.main_window_id = Some(window);
        state.window_width = WINDOW.width;
        state.window_height = WINDOW.height;
        state.companion_installed = true;
        // The one called "Default" in the settings.
        state.syntax_theme = devscribe_core::theme::SyntaxTheme::Maho;
        // Both would leave the image mid-animation.
        state.smooth_scrolling = false;
        state.smooth_caret = false;
        let executor = iced::executor::Default::new()?;
        // Not iced's software renderer, which is the fallback: as of 0.14 it
        // draws canvases (the code area, the logo) in the wrong place.
        let renderer = executor
            .block_on(<iced::Renderer as Headless>::new(fonts::sans(Weight::Normal), Pixels(16.0), Some("wgpu")))
            .ok_or("no GPU found (a software Vulkan driver such as lavapipe works too)")?;
        Ok(Self {
            state,
            window,
            executor,
            renderer,
            cache: Some(Cache::new()),
        })
    }

    fn send(&mut self, message: Message) {
        let task = state::update(&mut self.state, message);
        self.run(task);
    }

    /// Runs `task` to its end, along with everything its messages start.
    fn run(&mut self, task: Task<Message>) {
        let Some(mut stream) = task::into_stream(task) else {
            return;
        };
        while let Some(action) = self.executor.block_on(stream.next()) {
            match action {
                Action::Output(message) => self.send(message),
                Action::Widget(operation) => self.with_ui(|ui, renderer| {
                    let mut next = Some(operation);
                    while let Some(mut operation) = next.take() {
                        ui.operate(renderer, operation.as_mut());
                        if let Outcome::Chain(chained) = operation.finish() {
                            next = Some(chained);
                        }
                    }
                }),
                // No window, clipboard or system to act on.
                _ => {}
            }
        }
    }

    fn with_ui<T>(&mut self, f: impl FnOnce(&mut UserInterface<'_, Message, Theme, iced::Renderer>, &mut iced::Renderer) -> T) -> T {
        let cache = self.cache.take().unwrap_or_default();
        let mut ui = UserInterface::build(ui::shell::view(&self.state, self.window), WINDOW, cache, &mut self.renderer);
        let result = f(&mut ui, &mut self.renderer);
        self.cache = Some(ui.into_cache());
        result
    }

    /// Redraws until the widgets have nothing more to report: they measure
    /// themselves and pick their styles while handling a redraw.
    fn settle(&mut self) -> Result<()> {
        for _ in 0..MAX_FRAMES {
            self.state.tab_opening.clear();
            self.state.tab_closing_ghosts.clear();
            self.state.toasts.clear();
            self.state.caret_visible = true;
            let messages = self.with_ui(|ui, renderer| {
                let mut messages = Vec::new();
                let redraw = [Event::Window(window::Event::RedrawRequested(Instant::now()))];
                let _ = ui.update(&redraw, mouse::Cursor::Unavailable, renderer, &mut clipboard::Null, &mut messages);
                messages
            });
            if messages.is_empty() {
                return Ok(());
            }
            for message in messages {
                self.send(message);
            }
        }
        Err(format!("still changing after {MAX_FRAMES} frames").into())
    }

    fn save(&mut self, file: &Path, scale: f32) -> Result<()> {
        self.settle()?;
        let p = state::active_palette(&self.state);
        let theme = match state::active_theme(&self.state).0 {
            devscribe_core::theme::ThemeMode::Dark => Theme::Dark,
            devscribe_core::theme::ThemeMode::Light => Theme::Light,
        };
        self.with_ui(|ui, renderer| {
            ui.draw(renderer, &theme, &Style { text_color: color(p.text_strong) }, mouse::Cursor::Unavailable);
        });
        let size = Size::new((WINDOW.width * scale).round() as u32, (WINDOW.height * scale).round() as u32);
        let pixels = self.renderer.screenshot(size, scale, color(p.bg_canvas));

        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(file)?), size.width, size.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Balanced);
        encoder.write_header()?.write_image_data(&pixels)?;
        Ok(())
    }
}

// --- The files ---------------------------------------------------------------

/// A throwaway home folder, so paths read as `~/Projects/lantern` and the
/// real settings, sessions and recent projects are neither shown nor changed.
struct Home {
    dir: PathBuf,
    project: PathBuf,
    notes: PathBuf,
}

impl Home {
    fn create() -> Result<Self> {
        let dir = std::env::temp_dir().canonicalize()?.join("devscribe-demo");
        // Always the same name, since the path shows up in the images.
        std::fs::create_dir(&dir).map_err(|err| {
            format!("couldn't create {}: {err}. If no other run is going, an earlier one was killed: delete the folder", dir.display())
        })?;
        let home = Self { project: dir.join("Projects/lantern"), notes: dir.join("Notes"), dir };
        // SAFETY: `run` is documented to be called before any thread starts.
        unsafe {
            std::env::set_var("HOME", &home.dir);
            for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"] {
                std::env::remove_var(name);
            }
        }
        for bytes in fonts::BYTES {
            let mut fonts = iced::advanced::graphics::text::font_system().write().expect("the font system is usable");
            fonts.load_font((*bytes).into());
        }

        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("demo");
        copy_dir(&fixtures.join("notes"), &home.notes)?;
        copy_dir(&fixtures.join("project"), &home.project)?;
        home.git(&["init", "--quiet", "--initial-branch=main"])?;
        home.git(&["add", "."])?;
        home.git(&["commit", "--quiet", "--message=Skip pages without a title"])?;
        // On top of the commit, so the git views have something to show.
        copy_dir(&fixtures.join("changes"), &home.project)?;
        Ok(home)
    }

    fn git(&self, args: &[&str]) -> Result<()> {
        let status = Command::new("git")
            .args(["-c", "user.name=Demo", "-c", "user.email=demo@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.project)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()?;
        if status.success() { Ok(()) } else { Err(format!("git {} failed", args.join(" ")).into()) }
    }

    fn forget_app_data(&self) -> std::io::Result<()> {
        for name in [".config", ".local", ".cache"] {
            match std::fs::remove_dir_all(self.dir.join(name)) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
        Ok(())
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
