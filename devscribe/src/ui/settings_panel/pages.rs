//! What's on each settings page.
use devscribe_core::lsp::LspLanguage;
use devscribe_core::theme::Palette;
use iced::font::Weight;
use iced::widget::{column, row, text};
use iced::{Alignment, Element, Length};

use super::controls::*;
use super::shortcuts;
use crate::color::color;
use crate::fonts;
use crate::server_install;
use crate::state::{self, AppMode, Message, SettingsCategory, State};
use crate::widgets;

/// One setting, or a line that goes with the ones around it.
pub(super) struct Item<'a> {
    /// `None` for a line that search shouldn't find.
    pub title: Option<&'static str>,
    /// Only to be found by, for a control that doesn't show it.
    pub description: &'static str,
    view: Box<dyn FnOnce(Palette) -> Element<'static, Message> + 'a>,
}

impl<'a> Item<'a> {
    pub fn new(title: &'static str, description: &'static str, view: impl FnOnce(Palette) -> Element<'static, Message> + 'a) -> Self {
        Self { title: Some(title), description, view: Box::new(view) }
    }

    pub fn note(view: impl FnOnce(Palette) -> Element<'static, Message> + 'a) -> Self {
        Self { title: None, description: "", view: Box::new(view) }
    }

    fn toggle(title: &'static str, description: &'static str, enabled: bool, message: Message) -> Self {
        Self::new(title, description, move |p| toggle_row(title, description, enabled, message, p))
    }

    /// A control with its name and description next to it.
    fn labelled(title: &'static str, description: &'static str, control: impl FnOnce(Palette) -> Element<'static, Message> + 'a) -> Self {
        Self::new(title, description, move |p| labelled(title, description, control(p), p))
    }
}

pub(super) struct Section<'a> {
    pub title: &'static str,
    pub items: Vec<Item<'a>>,
    spacing: f32,
}

impl<'a> Section<'a> {
    pub fn new(title: &'static str, items: Vec<Item<'a>>) -> Self {
        Self { title, items, spacing: 8.0 }
    }

    /// Without space between the items, for long lists.
    pub fn list(title: &'static str, items: Vec<Item<'a>>) -> Self {
        Self { title, items, spacing: 0.0 }
    }

    pub fn view(self, title: String, p: Palette) -> Element<'static, Message> {
        let rows = column(self.items.into_iter().map(|item| (item.view)(p))).spacing(self.spacing);
        if title.is_empty() { rows.into() } else { column![section_label(title, p), rows].spacing(8.0).into() }
    }
}

pub(super) fn sections(state: &State, category: SettingsCategory) -> Vec<Section<'_>> {
    let notes = state.app_mode == AppMode::Markdown;
    match category {
        SettingsCategory::Appearance => appearance(state),
        SettingsCategory::Editor if notes => notes_editor(state),
        SettingsCategory::Editor => editor(state),
        SettingsCategory::Files => files(state),
        SettingsCategory::Explorer => explorer(state),
        SettingsCategory::Languages => languages(state),
        SettingsCategory::Ai => ai(state),
        SettingsCategory::Shortcuts if notes => shortcuts::notes_sections(state),
        SettingsCategory::Shortcuts => shortcuts::sections(state),
        SettingsCategory::About => about(state),
        SettingsCategory::Notes => notes_page(state),
    }
}

/// How the app itself looks, in both apps.
fn appearance(state: &State) -> Vec<Section<'_>> {
    vec![
        wallpaper(state),
        Section::new("THEME", vec![Item::new("Theme", "dark light mode", |p| theme_mode_row(state, p))]),
        Section::new("ACCENT", vec![Item::new("Accent", "color", |p| accent_row(state, p))]),
        Section::new("CUSTOM ACCENT", vec![Item::new("Custom accent", "color rgb", |p| custom_accent_picker(state, p))]),
        Section::new(
            "INTERFACE",
            vec![
                Item::labelled("UI text size", "Everything except the code and the preview", |p| ui_scale_row(state, p)),
                Item::labelled("Row density", "Space around rows", |p| density_row(state, p)),
                Item::toggle(
                    "High contrast",
                    "Stronger text and border contrast throughout the app",
                    state.high_contrast,
                    Message::ToggleHighContrast,
                ),
            ],
        ),
    ]
}

/// "Follow wallpaper" plus, once it's on, a line saying whether DMS's color
/// file was actually found (so a missing DMS doesn't look like a broken
/// toggle) and the dependent "Wallpaper syntax colors" switch, which does
/// nothing on its own and so stays hidden until then.
fn wallpaper(state: &State) -> Section<'_> {
    let mut items = vec![Item::toggle(
        "Follow wallpaper",
        "Use DankMaterialShell's wallpaper colors and light/dark mode",
        state.follow_wallpaper,
        Message::ToggleFollowWallpaper,
    )];
    if state.follow_wallpaper {
        items.push(Item::note(|p| {
            let path = devscribe_core::wallpaper::dms_colors_path().map(|path| short_path(&path)).unwrap_or_else(|| "dms-colors.json".to_string());
            let (status, tone) = match &state.wallpaper_scheme {
                Some(scheme) => (
                    format!("Following {path} ({}). Theme and accent below are overridden.", scheme.mode.label().to_lowercase()),
                    p.status_success,
                ),
                None => (format!("No colors found at {path}. Using the theme and accent below."), p.status_warning),
            };
            colored_note(status, color(tone))
        }));
        items.push(Item::toggle(
            "Wallpaper syntax colors",
            "Color code with the wallpaper's terminal palette instead of the syntax theme",
            state.wallpaper_syntax,
            Message::ToggleWallpaperSyntax,
        ));
    }
    Section::new("WALLPAPER", items)
}

/// `path`, with `~` for the home folder.
fn short_path(path: &std::path::Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(|rel| rel.to_path_buf())) {
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
    }
}

fn editor(state: &State) -> Vec<Section<'_>> {
    let mut syntax = syntax_theme(state);
    syntax.items.extend([
        Item::toggle(
            "Theme background",
            "Paint the editor with the syntax theme's own background color",
            state.syntax_theme_background,
            Message::ToggleSyntaxThemeBackground,
        ),
        Item::toggle("Italic comments & keywords", "Draw comments and keywords in the italic face", state.italic_syntax, Message::ToggleItalicSyntax),
    ]);
    vec![
        syntax,
        Section::new(
            "TEXT",
            vec![
                font_size(state),
                Item::labelled("Tab size", "Columns per indent", |p| tab_size_row(state, p)),
                word_wrap(state),
            ],
        ),
        Section::new(
            "GUTTER",
            vec![
                line_numbers(state),
                Item::toggle(
                    "Relative line numbers",
                    "Show each line's distance from the cursor, with the real number on the cursor line",
                    state.relative_line_numbers,
                    Message::ToggleRelativeLineNumbers,
                ),
            ],
        ),
        Section::new(
            "HIGHLIGHTING",
            vec![
                Item::toggle(
                    "Semantic highlighting",
                    "Let the language server colour macros, traits and mutable variables",
                    state.semantic_highlighting,
                    Message::ToggleSemanticHighlighting,
                ),
                Item::toggle(
                    "Rainbow bracket pairs",
                    "Color matching brackets by nesting depth",
                    state.bracket_pair_colorization,
                    Message::ToggleBracketColorization,
                ),
                color_previews(state),
                Item::toggle(
                    "TODO comments",
                    "Badge TODO, FIXME, HACK and NOTE keywords inside comments",
                    state.todo_highlights,
                    Message::ToggleTodoHighlights,
                ),
                Item::toggle(
                    "Inline problem lens",
                    "Show diagnostics at the end of the offending line",
                    state.problem_lens_enabled,
                    Message::ToggleProblemLens,
                ),
            ],
        ),
        Section::new("MOTION", motion(state)),
        markdown_preview(state),
    ]
}

/// The Editor page in Notes: what applies to writing notes, without
/// language-server, bracket and code-specific switches.
fn notes_editor(state: &State) -> Vec<Section<'_>> {
    vec![
        syntax_theme(state),
        Section::new("TEXT", vec![font_size(state), line_numbers(state), color_previews(state)]),
        Section::new("MOTION", motion(state)),
        markdown_preview(state),
        Section::new("SAVING", saving(state)),
        Section::new("TABS", vec![tab_limit(state)]),
    ]
}

fn syntax_theme(state: &State) -> Section<'_> {
    let mut items = vec![Item::new("Syntax theme", "code colors", |p| syntax_theme_row(state, p))];
    // Says why the picker does nothing.
    if state.wallpaper_syntax && state::active_wallpaper(state).is_some_and(|scheme| scheme.terminal(scheme.mode).is_some()) {
        items.push(Item::note(|p| note_line("Overridden by wallpaper syntax colors (Settings \u{203a} Appearance \u{203a} Wallpaper)".into(), p)));
    }
    Section::new("SYNTAX THEME", items)
}

fn font_size(state: &State) -> Item<'_> {
    Item::labelled("Font size", "Text in the editor", |p| font_size_row(state, p))
}

fn word_wrap(state: &State) -> Item<'_> {
    Item::toggle("Word wrap", "Wrap long lines to the pane width instead of scrolling sideways", state.word_wrap, Message::ToggleWordWrap)
}

fn line_numbers(state: &State) -> Item<'_> {
    Item::toggle("Show line numbers", "Line number digits in the editor gutter", state.show_line_numbers, Message::ToggleShowLineNumbers)
}

fn color_previews(state: &State) -> Item<'_> {
    Item::toggle("Color previews", "Paint #rrggbb and rgb() literals in the color they name", state.color_previews, Message::ToggleColorPreviews)
}

fn motion(state: &State) -> Vec<Item<'_>> {
    vec![
        Item::toggle("Smooth scrolling", "Animate mouse-wheel scrolling in the editor", state.smooth_scrolling, Message::ToggleSmoothScrolling),
        Item::toggle("Smooth caret", "Glide the caret when arrow keys or clicks move it", state.smooth_caret, Message::ToggleSmoothCaret),
    ]
}

fn markdown_preview(state: &State) -> Section<'_> {
    Section::new("MARKDOWN PREVIEW", vec![Item::labelled("Preview zoom", "Text in the rendered document", |p| markdown_zoom_row(state, p))])
}

fn saving(state: &State) -> Vec<Item<'_>> {
    vec![
        Item::toggle("Save on focus loss", "Write unsaved files when the window loses focus", state.save_on_focus_loss, Message::ToggleSaveOnFocusLoss),
        Item::labelled("Auto-save on a timer", "Write unsaved files on a fixed interval", |p| autosave_row(state, p)),
    ]
}

fn tab_limit(state: &State) -> Item<'_> {
    Item::labelled("Max open tabs", "Past this, the tab you used least recently closes", |p| tab_limit_row(state, p))
}

fn files(state: &State) -> Vec<Section<'_>> {
    vec![
        Section::new("SAVING", saving(state)),
        Section::new(
            "ON SAVE",
            vec![
                Item::toggle("Format on save", "Run the language server's formatter on Ctrl+S", state.format_on_save, Message::ToggleFormatOnSave),
                Item::toggle(
                    "Reload DMS plugins on save",
                    "Have the running DMS reload a plugin when you save one of its files",
                    state.reload_dms_plugins,
                    Message::ToggleReloadDmsPlugins,
                ),
            ],
        ),
        Section::new("TABS", vec![tab_limit(state)]),
    ]
}

fn explorer(state: &State) -> Vec<Section<'_>> {
    vec![
        Section::new(
            "FILE TREE",
            vec![
                Item::toggle(
                    "Show hidden files",
                    "Gitignored files and build folders in the tree",
                    state.show_hidden_files,
                    Message::ToggleShowHiddenFiles,
                ),
                Item::toggle(
                    "Compact folders",
                    "Show single-child folder chains as one row (src/app/ui)",
                    state.compact_folders,
                    Message::ToggleCompactFolders,
                ),
                Item::toggle(
                    "Reveal active file",
                    "Expand and scroll the tree to the file you switch to",
                    state.auto_reveal_in_tree,
                    Message::ToggleAutoReveal,
                ),
            ],
        ),
        Section::new(
            "GIT",
            vec![Item::toggle(
                "Git status in tree",
                "Dirty dots, staged marks, ahead/behind counts",
                state.git_status_in_tree,
                Message::ToggleGitStatusInTree,
            )],
        ),
    ]
}

/// The language servers, with what to find each by.
const SERVERS: [(LspLanguage, &str, &str); 16] = [
    (LspLanguage::Rust, "RUST-ANALYZER", "rust"),
    (LspLanguage::Java, "JDTLS", "java"),
    (LspLanguage::Python, "PYRIGHT", "python"),
    (LspLanguage::TypeScript, "TYPESCRIPT-LANGUAGE-SERVER", "ts js javascript"),
    (LspLanguage::Cpp, "CLANGD", "c c++"),
    (LspLanguage::Kotlin, "KOTLIN-LANGUAGE-SERVER", "kotlin"),
    (LspLanguage::Swift, "SOURCEKIT-LSP", "swift"),
    (LspLanguage::Html, "HTML", "html"),
    (LspLanguage::Css, "CSS", "css scss less"),
    (LspLanguage::Json, "JSON", "json"),
    (LspLanguage::Qml, "QMLLS", "qml"),
    (LspLanguage::Lua, "LUA-LANGUAGE-SERVER", "lua"),
    (LspLanguage::Shell, "BASH-LANGUAGE-SERVER", "sh bash shell"),
    (LspLanguage::Eslint, "ESLINT", "js ts javascript typescript"),
    (LspLanguage::Tailwind, "TAILWIND CSS", "html css jsx"),
    (LspLanguage::Emmet, "EMMET", "html css jsx"),
];

fn languages(state: &State) -> Vec<Section<'_>> {
    let mut servers = vec![Item::toggle(
        "Language servers",
        "Run language servers, and install missing ones when a file needs them",
        state.lsp_enabled,
        Message::ToggleLspEnabled,
    )];
    servers.extend(SERVERS.iter().map(|&(language, name, words)| Item::new(name, words, move |p| server_status(state, language, name, p))));
    // A blocklist, so a switch that's on is one that isn't in it.
    let hints = LspLanguage::ALL.into_iter().filter(|language| language.has_type_hints()).map(|language| {
        let enabled = !state.inlay_hints_disabled_languages.contains(language.language_id());
        Item::toggle(language.label(), "Show inferred types for variables", enabled, Message::ToggleInlayHintsLanguage(language))
    });
    vec![
        Section::new("LANGUAGE SERVERS", servers),
        Section::new(
            "RUST",
            vec![Item::toggle(
                "Low-memory rust-analyzer",
                "Skip cache priming and proc-macro expansion, smaller cache, fewer threads — far less RAM, but derive-generated items lose completions. Restarts rust-analyzer",
                state.rust_analyzer_low_memory,
                Message::ToggleRustAnalyzerLowMemory,
            )],
        ),
        Section::new("INLINE TYPE HINTS", hints.collect()),
    ]
}

/// What a language server is doing, or whether it's installed if it isn't
/// running.
fn server_status(state: &State, language: LspLanguage, name: &'static str, p: Palette) -> Element<'static, Message> {
    let active = state::active_lsp_language(state).map(LspLanguage::server) == Some(language);
    let (dot_color, label) = if active {
        state::active_lsp_status(state).describe(name, p)
    } else if let Some(status) = state::lsp_status_for_language(state, language) {
        // Still running in the background (see `lsp_pool`).
        status.describe(name, p)
    } else if server_install::resolve_binary(&server_install::spec_for(language)).is_some() {
        (p.status_success, format!("{name} installed"))
    } else {
        (p.text_muted, format!("{name} not installed"))
    };
    status_row(name, color(dot_color), label, p)
}

fn ai(state: &State) -> Vec<Section<'_>> {
    let mut items = vec![Item::toggle(
        "Inline suggestions",
        "GitHub Copilot ghost-text completions as you type — requires copilot-language-server on PATH and a signed-in account",
        state.copilot_inline_enabled,
        Message::ToggleCopilotInline,
    )];
    if state.copilot_inline_enabled {
        items.push(Item::note(|p| {
            let (dot_color, label) = state.copilot_completion_status.describe(p);
            status_row("GITHUB COPILOT", color(dot_color), label, p)
        }));
    }
    vec![Section::new("COPILOT", items)]
}

/// A real BUILD/PLATFORM/TOOLCHAIN table — not the mockup's BUILD/RUNTIME/
/// TOOLCHAINS/LICENSE. `RUNTIME` (the compiling rustc's version) and
/// `LICENSE` are dropped rather than faked: neither is tracked anywhere in
/// this workspace.
fn about(state: &State) -> Vec<Section<'_>> {
    let banner = |p: Palette| {
        column![
            text("DEVSCRIBE").font(fonts::display(Weight::ExtraBold)).size(crate::text_scale::px(22.0)).color(color(p.text_strong)),
            text(concat!("v", env!("CARGO_PKG_VERSION")))
                .font(fonts::mono(Weight::Medium))
                .size(crate::text_scale::px(13.0))
                .color(color(p.text_muted)),
        ]
        .spacing(2.0)
        .into()
    };
    vec![
        Section::new("", vec![Item::note(banner)]),
        Section::new(
            "BUILD",
            vec![
                Item::new("VERSION", "", |p| status_row("VERSION", color(p.text_strong), env!("CARGO_PKG_VERSION").to_string(), p)),
                Item::new("PLATFORM", "", |p| {
                    status_row("PLATFORM", color(p.text_strong), format!("{} // {}", std::env::consts::OS, std::env::consts::ARCH), p)
                }),
            ],
        ),
        Section::new(
            "TOOLCHAIN",
            vec![Item::note(|p| {
                let (status_color, label) = state::active_lsp_status(state).describe(state::active_server_name(state), p);
                status_row("ACTIVE FILE", color(status_color), label, p)
            })],
        ),
        updates(state),
    ]
}

/// What the update check found, and its switch. The newer version stays
/// listed here after its toast is gone.
fn updates(state: &State) -> Section<'_> {
    use crate::update_check::{InstallSource, install_source};
    let source = install_source();
    if source == InstallSource::Flatpak {
        return Section::new("UPDATES", vec![Item::note(|p| note_line("Flatpak keeps DevScribe up to date.".into(), p))]);
    }
    let newer = matches!(state.update_status, state::UpdateStatus::Newer(_));
    let mut items = vec![Item::new("Newest release", "", |p| {
        let (status_color, status) = match &state.update_status {
            _ if state.checking_for_updates => (color(p.text_muted), "CHECKING\u{2026}".to_string()),
            state::UpdateStatus::Unknown => (color(p.text_muted), "NOT CHECKED YET".to_string()),
            state::UpdateStatus::UpToDate => (color(p.status_success), "UP TO DATE".to_string()),
            state::UpdateStatus::Newer(version) => (color(p.accent_solid), format!("{version} IS AVAILABLE")),
        };
        status_row("NEWEST RELEASE", status_color, status, p)
    })];
    if newer && source == InstallSource::Repository {
        items.push(Item::note(|p| note_line("Update with your package manager. Its repository may get new releases a little later.".into(), p)));
    }
    items.push(Item::note(move |p| {
        let check = about_button("Check for Updates", (!state.checking_for_updates).then_some(Message::CheckForUpdates), p);
        let release = newer.then(|| about_button("View Release", Some(Message::OpenReleasePage), p));
        row![check].extend(release).spacing(8.0).into()
    }));
    items.push(Item::toggle(
        "Check for updates",
        "Asks GitHub for the newest version at startup, at most once a day",
        state.check_for_updates,
        Message::ToggleCheckForUpdates,
    ));
    Section::new("UPDATES", items)
}

/// The Notes window's own settings page.
fn notes_page(state: &State) -> Vec<Section<'_>> {
    let folder = |p: Palette| {
        let folder = state.notes_folder.as_deref().map_or_else(|| "No notes folder chosen".to_string(), short_path);
        row![
            text(folder).font(fonts::mono(Weight::Medium)).size(crate::text_scale::px(14.0)).color(color(p.text_strong)).width(Length::Fill),
            widgets::small_button("Choose\u{2026}", Some(Message::NotesChooseFolder), p),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center)
        .padding([0.0, 10.0])
        .into()
    };
    let spelling = |p: Palette| {
        let status = match (&state.spell_dict, state.notes_spellcheck, state.spell_loading) {
            (_, false, _) => "Off".to_string(),
            (Some(dict), true, _) => format!("Checking with the {} Hunspell dictionary. Right-click a word for suggestions.", dict.language),
            (None, true, true) => "Loading the dictionary\u{2026}".to_string(),
            (None, true, false) => "No Hunspell dictionary found (install hunspell-en_US or similar).".to_string(),
        };
        note_line(status, p)
    };
    vec![
        Section::new(
            "LAYOUT",
            vec![
                Item::new("Layout", "edit split preview", |p| notes_layout_row(state, p)),
                Item::note(|p| note_line("Ctrl+E cycles Preview \u{2192} Edit \u{2192} Split.".into(), p)),
                Item::toggle(
                    "Scroll sync",
                    "In Split, keep the editor and the preview on the same part of the note",
                    state.notes_scroll_sync,
                    Message::MdToggleScrollSync,
                ),
            ],
        ),
        Section::new(
            "NOTES FOLDER",
            vec![
                Item::new("Notes folder", "daily notes templates pasted images", folder),
                Item::note(|p| {
                    let places = format!(
                        "Daily notes go in {}/, templates in {}/, pasted images in assets/ next to each note.",
                        state::DAILY_FOLDER,
                        state::TEMPLATES_FOLDER
                    );
                    note_line(places, p)
                }),
            ],
        ),
        Section::new(
            "WRITING",
            vec![
                Item::toggle("Spell check", "Underline misspelled words while you write", state.notes_spellcheck, Message::ToggleSpellcheck),
                Item::note(spelling),
                word_wrap(state),
            ],
        ),
        Section::new(
            "AI",
            vec![
                Item::toggle(
                    "AI helpers",
                    "Summarize a note, rewrite a selection, ask questions about your notes",
                    state.notes_ai_enabled,
                    Message::ToggleNotesAi,
                ),
                Item::note(|p| {
                    note_line("Off by default. Uses the Claude Code CLI (claude), and sends the note text to Anthropic when you use it.".into(), p)
                }),
            ],
        ),
    ]
}
