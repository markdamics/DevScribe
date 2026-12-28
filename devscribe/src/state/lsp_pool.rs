//! The pool of running language servers: one per `(project root, language)`.
//!
//! Each server used to live only as long as its language was the *active*
//! tab's, so flipping from a `.rs` tab to a `.py` tab killed rust-analyzer and
//! flipping back started it again with a full re-index. Now every server that
//! has been active in the last `LSP_IDLE_TIMEOUT` keeps running (see
//! `lsp_subscriptions`), and requests are routed to the server for the file
//! they are about rather than to "whichever one is running".

use super::*;
use devscribe_core::desktop_project::{self, DesktopProject};
use devscribe_core::web_project::WebProject;

/// How long a server that is no longer the active tab's stays alive.
pub const LSP_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// How often idle servers are checked for expiry. Only subscribed while
/// there is a background server to expire.
const LSP_IDLE_CHECK: Duration = Duration::from_secs(60);

/// A server's identity: the project root it was started in and its language
/// (`LspLanguage::server`, so JavaScript files are under TypeScript).
pub type LspKey = (PathBuf, LspLanguage);

/// One pooled language server's state as the UI sees it.
#[derive(Debug)]
pub struct LspServer {
    pub status: LspStatus,
    /// In-flight `$/progress` operations this server has reported
    /// (rust-analyzer's "Indexing", ...), keyed by the server's own token so
    /// an `End` for one token clears only that entry. Cleared at every status
    /// transition: a respawn or install invalidates the old token space.
    pub progress: std::collections::BTreeMap<String, LspProgressEntry>,
    /// `Some` once the server sent `Ready`.
    sender: Option<mpsc::Sender<LspCommand>>,
    /// Part of the worker's subscription key: bumped after a successful
    /// auto-install so iced respawns the worker and it finds the new binary.
    restart_token: u64,
    /// Where it finds QML modules or Lua definitions, part of the
    /// subscription key too.
    folders: Vec<PathBuf>,
    /// Last time this server's language was the active tab's.
    last_active: Instant,
    /// Documents this server has been sent `didOpen` for (and not yet
    /// `didClose`), so each file is opened once per server and every
    /// `didChange`/`didClose` goes to a server that knows the file.
    opened: HashSet<PathBuf>,
}

impl LspServer {
    fn new() -> Self {
        Self {
            status: LspStatus::Starting,
            progress: std::collections::BTreeMap::new(),
            sender: None,
            restart_token: 0,
            folders: Vec::new(),
            last_active: Instant::now(),
            opened: HashSet::new(),
        }
    }

    /// Forgets the connection: the worker is about to be respawned.
    fn reset(&mut self, status: LspStatus) {
        self.status = status;
        self.progress.clear();
        self.sender = None;
        self.opened.clear();
    }
}

/// The language server language for `path`, from its name.
pub fn file_lsp_language(path: &Path) -> Option<LspLanguage> {
    LspLanguage::from_path(path)
}

/// `file_lsp_language`, but only where its server is of use: JSON files are
/// everywhere, and outside web projects there's little a server could say
/// about them.
pub fn served_language(state: &State, path: &Path) -> Option<LspLanguage> {
    file_lsp_language(path).filter(|&lang| lang != LspLanguage::Json || web_project(state).is_some_and(|web| web.is_web))
}

/// What's known about the current project's web tools. `None` until
/// `touch_active_lsp` has looked at it.
fn web_project(state: &State) -> Option<&WebProject> {
    (state.web_project.root == state.root).then_some(&state.web_project)
}

/// The server that handles `path` in the current project.
pub fn lsp_key_for(state: &State, path: &Path) -> Option<LspKey> {
    served_language(state, path).map(|lang| (state.root.clone(), lang.server()))
}

/// Every server that works on `path`: its own first, then the ones that add
/// to it (`LspLanguage::is_companion`).
pub fn lsp_keys_for(state: &State, path: &Path) -> Vec<LspKey> {
    let mut keys: Vec<LspKey> = lsp_key_for(state, path).into_iter().collect();
    let Some(web) = web_project(state) else {
        return keys;
    };
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    let script = matches!(ext.as_str(), "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx");
    let styled = matches!(ext.as_str(), "html" | "htm" | "css" | "scss" | "less" | "jsx" | "tsx");
    let mut add = |lang| keys.push((state.root.clone(), lang));
    if script && web.uses_eslint(path) {
        add(LspLanguage::Eslint);
    }
    if styled && web.uses_tailwind(path) {
        add(LspLanguage::Tailwind);
    }
    if styled {
        add(LspLanguage::Emmet);
    }
    keys
}

/// The servers the active tab's file needs.
fn active_lsp_keys(state: &State) -> Vec<LspKey> {
    active_file_path(state).map(|path| lsp_keys_for(state, &path)).unwrap_or_default()
}

/// Looks at the project's web tools and desktop configs again: another
/// project was opened, or one of its config files changed.
pub(super) fn refresh_project_tools(state: &mut State) {
    state.web_project = WebProject::detect(&state.root);
    state.desktop_project = DesktopProject::detect(&state.root);
    refresh_server_folders(state);
}

/// The folders `language`'s server needs to know about in this project.
fn server_folders(state: &State, language: LspLanguage) -> Vec<PathBuf> {
    match language {
        LspLanguage::Qml => state.desktop_project.qml_folders(),
        LspLanguage::Lua => state.desktop_project.lua_folders(),
        _ => Vec::new(),
    }
}

/// Restarts this project's servers whose folders are others than before.
pub(super) fn refresh_server_folders(state: &mut State) {
    if state.desktop_project.root != state.root {
        return;
    }
    for language in [LspLanguage::Qml, LspLanguage::Lua] {
        let key = (state.root.clone(), language);
        if !state.lsp_servers.contains_key(&key) {
            continue;
        }
        let folders = server_folders(state, language);
        if let Some(server) = state.lsp_servers.get_mut(&key).filter(|server| server.folders != folders) {
            server.folders = folders;
            server.reset(LspStatus::Starting);
        }
    }
}

/// The Quickshell config the active QML file is in, if its own modules can't
/// be found for want of a `.qmlls.ini`.
pub(super) fn active_config_without_qmlls_ini(state: &State) -> Option<PathBuf> {
    let path = active_file_path(state).filter(|path| file_lsp_language(path) == Some(LspLanguage::Qml))?;
    state.desktop_project.config_without_qmlls_ini(&path).map(Path::to_path_buf)
}

/// Offers to create that file, once for each config.
fn offer_qmlls_ini(state: &mut State) {
    if active_file_path(state).and_then(|path| file_lsp_language(&path)) != Some(LspLanguage::Qml) {
        return;
    }
    let Some(config) = active_config_without_qmlls_ini(state).filter(|config| !state.qmlls_ini_offered.contains(config)) else {
        return;
    };
    state.qmlls_ini_offered.insert(config.clone());
    persist_settings(state);
    let message = "Completion for this config's own qs.* modules needs a .qmlls.ini next to shell.qml";
    push_toast_with_action(state, ToastKind::Warning, message, "Create it", Message::CreateQmllsIni(config));
}

pub(super) fn create_qmlls_ini(state: &mut State, config: &Path) {
    match desktop_project::create_qmlls_ini(config) {
        Ok(()) => {
            refresh_tree(state);
            let message = "Created .qmlls.ini. Start or reload this config and Quickshell fills it in. It's only for this computer, so leave it out of git";
            push_toast(state, ToastKind::Success, message);
        }
        Err(err) => push_toast(state, ToastKind::Error, format!("Couldn't create .qmlls.ini: {err}")),
    }
}

/// The server for the active tab's file.
pub fn active_lsp_key(state: &State) -> Option<LspKey> {
    active_lsp_language(state).map(|lang| (state.root.clone(), lang.server()))
}

/// The active tab's language server status, for the status bar and settings.
/// `Disabled` while language servers are switched off; `NotNeeded` for a file
/// that has none; `Starting` before the
/// active file's server exists.
pub fn active_lsp_status(state: &State) -> LspStatus {
    if !state.lsp_enabled {
        return LspStatus::Disabled;
    }
    let Some(key) = active_lsp_key(state) else {
        return LspStatus::NotNeeded;
    };
    state.lsp_servers.get(&key).map(|server| server.status.clone()).unwrap_or_default()
}

/// Live status of `language`'s server in the current project, if one is
/// running (or starting) in the pool.
pub fn lsp_status_for_language(state: &State, language: LspLanguage) -> Option<LspStatus> {
    if !state.lsp_enabled {
        return None;
    }
    state.lsp_servers.get(&(state.root.clone(), language.server())).map(|server| server.status.clone())
}

/// The active server's in-flight `$/progress` operations.
pub fn active_lsp_progress(state: &State) -> impl Iterator<Item = &LspProgressEntry> {
    active_lsp_key(state)
        .and_then(|key| state.lsp_servers.get(&key))
        .into_iter()
        .flat_map(|server| server.progress.values())
}

/// Whether the server for `path` is up and accepting requests.
pub fn lsp_ready_for(state: &State, path: &Path) -> bool {
    lsp_key_for(state, path)
        .and_then(|key| state.lsp_servers.get(&key))
        .is_some_and(|server| matches!(server.status, LspStatus::Ready))
}

/// Whether the active tab's server is up and accepting requests.
pub fn active_lsp_ready(state: &State) -> bool {
    active_file_path(state).is_some_and(|path| lsp_ready_for(state, &path))
}

/// The connection to the server that handles `path`, once it is ready.
pub(super) fn lsp_sender_for<'a>(state: &'a mut State, path: &Path) -> Option<&'a mut mpsc::Sender<LspCommand>> {
    let key = lsp_key_for(state, path)?;
    state.lsp_servers.get_mut(&key)?.sender.as_mut()
}

/// The connection to the server `key`, once it is ready.
pub(super) fn lsp_sender<'a>(state: &'a mut State, key: &LspKey) -> Option<&'a mut mpsc::Sender<LspCommand>> {
    state.lsp_servers.get_mut(key)?.sender.as_mut()
}

/// The connection to the active tab's server, for project-wide requests
/// (workspace symbols).
pub(super) fn active_lsp_sender(state: &mut State) -> Option<&mut mpsc::Sender<LspCommand>> {
    let key = active_lsp_key(state)?;
    state.lsp_servers.get_mut(&key)?.sender.as_mut()
}

/// The servers for `path` that are ready but haven't been sent it yet.
pub(super) fn lsp_keys_to_open(state: &State, path: &Path) -> Vec<LspKey> {
    let mut keys = lsp_keys_for(state, path);
    keys.retain(|key| state.lsp_servers.get(key).is_some_and(|server| server.sender.is_some() && !server.opened.contains(path)));
    keys
}

/// The servers that have `path` open.
pub(super) fn lsp_keys_with_open(state: &State, path: &Path) -> Vec<LspKey> {
    let mut keys = lsp_keys_for(state, path);
    keys.retain(|key| state.lsp_servers.get(key).is_some_and(|server| server.sender.is_some() && server.opened.contains(path)));
    keys
}

/// Sends `didOpen` for `path` to the server `key`.
pub(super) fn lsp_open_document(state: &mut State, key: &LspKey, path: &Path, text: String) {
    if let Some(uri) = lsp_uri(path)
        && let Some(server) = state.lsp_servers.get_mut(key)
        && let Some(sender) = server.sender.as_mut()
        && server.opened.insert(path.to_path_buf())
    {
        let _ = sender.try_send(LspCommand::DidOpen { uri, text });
    }
}

/// Whether `path`'s server has been sent `didOpen` for it.
pub(super) fn lsp_document_open(state: &State, path: &Path) -> bool {
    lsp_key_for(state, path)
        .and_then(|key| state.lsp_servers.get(&key))
        .is_some_and(|server| server.opened.contains(path))
}

/// Sends `didClose` for `path` to every server that has it open.
pub(super) fn lsp_close_document(state: &mut State, path: &Path) {
    for server in state.lsp_servers.values_mut() {
        if server.opened.remove(path)
            && let Some(sender) = server.sender.as_mut()
        {
            send_did_close(sender, path);
        }
    }
}

/// `didClose` for every document on every server — the open tabs are about
/// to be replaced (project switch/close). The servers themselves keep
/// running so switching back to the project within the idle timeout skips
/// the re-index.
pub(super) fn lsp_close_all_documents(state: &mut State) {
    for server in state.lsp_servers.values_mut() {
        let opened = std::mem::take(&mut server.opened);
        if let Some(sender) = server.sender.as_mut() {
            for path in &opened {
                send_did_close(sender, path);
            }
        }
    }
}

/// Marks the active tab's servers as in use, creating their pool entries (and so,
/// via `lsp_subscriptions`, starting it) the first time. Run after every
/// `update`.
pub(super) fn touch_active_lsp(state: &mut State) {
    if !state.lsp_enabled || state.welcome_open {
        return;
    }
    if state.web_project.root != state.root {
        refresh_project_tools(state);
    }
    for key in active_lsp_keys(state) {
        if !state.lsp_servers.contains_key(&key) {
            let folders = server_folders(state, key.1);
            state.lsp_servers.insert(key.clone(), LspServer { folders, ..LspServer::new() });
        }
        if let Some(server) = state.lsp_servers.get_mut(&key) {
            server.last_active = Instant::now();
        }
    }
    offer_qmlls_ini(state);
}

/// Drops servers that haven't been the active tab's for `LSP_IDLE_TIMEOUT`.
/// Removing the entry removes its subscription, which drops the worker and
/// kills the server process (`kill_on_drop`).
pub(super) fn prune_idle_lsp_servers(state: &mut State) {
    let active = active_lsp_keys(state);
    state
        .lsp_servers
        .retain(|key, server| active.contains(key) || server.last_active.elapsed() < LSP_IDLE_TIMEOUT);
}

/// Stops every server (language servers switched off).
pub(super) fn stop_all_lsp_servers(state: &mut State) {
    state.lsp_servers.clear();
}

/// Marks every running server of `language` as restarting — its subscription
/// key is about to change (e.g. rust-analyzer's low-memory flag), so iced
/// will respawn it. `true` if there was one.
pub(super) fn restart_lsp_servers_for(state: &mut State, language: LspLanguage) -> bool {
    let mut any = false;
    for (_, server) in state.lsp_servers.iter_mut().filter(|((_, lang), _)| *lang == language) {
        server.reset(LspStatus::Starting);
        any = true;
    }
    any
}

/// Restarts the server `key`: a new `restart_token` changes its
/// subscription key, so iced drops the old worker (killing its process, if
/// it's still alive) and spawns a fresh one. Needed even when the old
/// worker already ended (a crash): iced never re-runs a finished stream
/// whose key is unchanged. `false` if `key` isn't in the pool.
pub(super) fn restart_lsp_server(state: &mut State, key: &LspKey) -> bool {
    let Some(server) = state.lsp_servers.get_mut(key) else {
        return false;
    };
    server.restart_token += 1;
    server.reset(LspStatus::Starting);
    true
}

/// One pooled server as the Background Tasks popover lists it.
#[derive(Debug, Clone)]
pub struct LspServerSummary {
    pub key: LspKey,
    /// Serves the active tab's file.
    pub active: bool,
    /// Belongs to a project other than the open one (kept warm after a
    /// project switch, until the idle timeout).
    pub other_project: bool,
    pub status: LspStatus,
    pub progress: Vec<LspProgressEntry>,
}

/// Every pooled server, the active tab's first, then this project's, then
/// other projects' — each group by language name. Empty while language
/// servers are switched off.
pub fn lsp_server_summaries(state: &State) -> Vec<LspServerSummary> {
    if !state.lsp_enabled {
        return Vec::new();
    }
    let active = active_lsp_key(state);
    let mut out: Vec<LspServerSummary> = state
        .lsp_servers
        .iter()
        .map(|(key, server)| LspServerSummary {
            key: key.clone(),
            active: Some(key) == active.as_ref(),
            other_project: key.0 != state.root,
            status: server.status.clone(),
            progress: server.progress.values().cloned().collect(),
        })
        .collect();
    out.sort_by(|a, b| {
        (!a.active, a.other_project, a.key.1.command(), &a.key.0).cmp(&(!b.active, b.other_project, b.key.1.command(), &b.key.0))
    });
    out
}

/// What the status bar says about the servers that *aren't* the active
/// tab's — it only has room to spell out the active one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackgroundLsp {
    pub count: usize,
    /// Crashed or unavailable: needs the user.
    pub failed: usize,
    /// Starting, installing, or reporting `$/progress`.
    pub busy: usize,
}

pub fn background_lsp(state: &State) -> BackgroundLsp {
    let mut out = BackgroundLsp::default();
    for summary in lsp_server_summaries(state).into_iter().filter(|s| !s.active) {
        out.count += 1;
        match summary.status {
            LspStatus::Crashed(_) | LspStatus::Unavailable(_) => out.failed += 1,
            LspStatus::Starting | LspStatus::Installing => out.busy += 1,
            LspStatus::Ready if !summary.progress.is_empty() => out.busy += 1,
            _ => {}
        }
    }
    out
}

/// After an auto-install of `language`'s server: respawn its workers so
/// they find the new binary, or mark them unavailable if it failed.
pub(super) fn finish_lsp_install(state: &mut State, language: LspLanguage, result: &Result<(), String>) {
    for (_, server) in state.lsp_servers.iter_mut().filter(|((_, lang), _)| *lang == language) {
        match result {
            Ok(()) => {
                server.restart_token += 1;
                server.reset(LspStatus::Starting);
            }
            Err(reason) => server.reset(LspStatus::Unavailable(reason.clone())),
        }
    }
}

/// Handles the lifecycle events (`Ready`, `Progress`, `NeedsInstall`,
/// `Unavailable`, `Exited`) for the server `key`. Every other event is about a
/// document (by URI) and is handled the same whichever server sent it, so
/// it is handed back as `Err` for the caller to handle.
pub(super) fn handle_lsp_lifecycle(state: &mut State, key: &LspKey, event: LspEvent) -> Result<iced::Task<Message>, LspEvent> {
    let name = key.1.server_name();
    match event {
        LspEvent::Ready(sender) => {
            // An entry pruned or reset while this worker was starting: its
            // subscription is gone or about to be, so ignore it.
            let Some(server) = state.lsp_servers.get_mut(key) else {
                return Ok(iced::Task::none());
            };
            let was_starting = matches!(server.status, LspStatus::Starting);
            server.status = LspStatus::Ready;
            server.progress.clear();
            server.sender = Some(sender);
            server.opened.clear();
            // Only the open files this server handles.
            for path in open_file_paths(state) {
                if lsp_keys_for(state, &path).contains(key) {
                    send_did_open_for(state, &path);
                }
            }
            // One toast per file type is enough.
            if was_starting && !key.1.is_companion() {
                push_toast(state, ToastKind::Success, format!("{name} ready"));
            }
        }
        LspEvent::Progress { token, title, message, percentage, done } => {
            let Some(server) = state.lsp_servers.get_mut(key) else {
                return Ok(iced::Task::none());
            };
            if done {
                server.progress.remove(&token);
            } else {
                let entry = server.progress.entry(token).or_insert_with(|| LspProgressEntry {
                    title: title.clone().unwrap_or_default(),
                    message: None,
                    percentage: None,
                });
                if let Some(title) = title {
                    entry.title = title;
                }
                if message.is_some() {
                    entry.message = message;
                }
                if percentage.is_some() {
                    entry.percentage = percentage;
                }
            }
        }
        LspEvent::NeedsInstall => {
            // Binary not on PATH and not in the managed dir: install it in
            // the background. One install per language, even if servers for
            // several projects asked.
            let installing = state
                .lsp_servers
                .iter()
                .any(|((_, lang), server)| *lang == key.1 && matches!(server.status, LspStatus::Installing));
            let Some(server) = state.lsp_servers.get_mut(key) else {
                return Ok(iced::Task::none());
            };
            server.reset(LspStatus::Installing);
            if !installing {
                return Ok(start_server_install(key.1));
            }
        }
        LspEvent::Exited(reason) => {
            let Some(server) = state.lsp_servers.get_mut(key) else {
                return Ok(iced::Task::none());
            };
            // Only a live server can crash; anything else means this event
            // raced a restart and belongs to the old worker.
            if !matches!(server.status, LspStatus::Ready) {
                return Ok(iced::Task::none());
            }
            server.reset(LspStatus::Crashed(reason));
            forget_companion_diagnostics(state, key.1);
            push_toast(state, ToastKind::Error, format!("{name} crashed \u{2014} restart it from the status bar"));
        }
        LspEvent::Unavailable(reason) => {
            let Some(server) = state.lsp_servers.get_mut(key) else {
                return Ok(iced::Task::none());
            };
            server.reset(LspStatus::Unavailable(reason.clone()));
            forget_companion_diagnostics(state, key.1);
            push_toast(state, ToastKind::Warning, format!("{name} unavailable: {reason}"));
        }
        other => return Err(other),
    }
    Ok(iced::Task::none())
}

/// What a companion server reported goes with it: nothing would ever update
/// it again.
fn forget_companion_diagnostics(state: &mut State, language: LspLanguage) {
    if !language.is_companion() {
        return;
    }
    for tab in &mut state.open_tabs {
        if let OpenTab::File(editor) = tab {
            editor.set_server_diagnostics(language, Vec::new());
        }
    }
}

/// One worker subscription per pooled server, plus the active tab's servers
/// if `touch_active_lsp` hasn't created their entries yet (the very first frame),
/// and a slow tick to expire idle ones.
pub(super) fn lsp_subscriptions(state: &State) -> Vec<iced::Subscription<Message>> {
    if state.welcome_open || !state.lsp_enabled || state.app_mode == AppMode::Markdown {
        return Vec::new();
    }
    let mut keys: Vec<(LspKey, u64, Vec<PathBuf>)> =
        state.lsp_servers.iter().map(|(key, server)| (key.clone(), server.restart_token, server.folders.clone())).collect();
    // These two wait for their entry, which knows their folders.
    let missing = |key: &LspKey| !state.lsp_servers.contains_key(key) && !matches!(key.1, LspLanguage::Qml | LspLanguage::Lua);
    keys.extend(active_lsp_keys(state).into_iter().filter(missing).map(|key| (key, 0, Vec::new())));
    let background = keys.len() > 1;
    let mut subs: Vec<iced::Subscription<Message>> = keys
        .into_iter()
        .map(|((root, lang), token, folders)| {
            // Only Rust reads the low-memory flag; keeping it `false` for
            // other languages means toggling it doesn't restart them.
            let low_memory = lang == LspLanguage::Rust && state.rust_analyzer_low_memory;
            iced::Subscription::run_with((root.clone(), lang, token, low_memory, folders), lsp_worker)
                .with((root, lang))
                .map(|(key, event)| Message::Lsp(key, event))
        })
        .collect();
    if background {
        subs.push(iced::time::every(LSP_IDLE_CHECK).map(|_| Message::LspIdleTick));
    }
    subs
}

#[cfg(test)]
impl LspServer {
    /// A server already past its handshake, for tests.
    pub(super) fn ready_for_test() -> Self {
        let mut server = Self::new();
        server.status = LspStatus::Ready;
        server
    }

    pub(super) fn idle_since_for_test(mut self, ago: Duration) -> Self {
        self.last_active = Instant::now() - ago;
        self
    }

    pub(super) fn with_sender_for_test(mut self, sender: mpsc::Sender<LspCommand>) -> Self {
        self.sender = Some(sender);
        self
    }

    pub(super) fn with_folders_for_test(mut self, folders: Vec<PathBuf>) -> Self {
        self.folders = folders;
        self
    }

    pub(super) fn restart_token_for_test(&self) -> u64 {
        self.restart_token
    }

    pub(super) fn starting_for_test() -> Self {
        Self::new()
    }

    pub(super) fn with_progress_for_test(mut self, token: &str, title: &str) -> Self {
        self.progress.insert(
            token.to_string(),
            LspProgressEntry { title: title.to_string(), message: None, percentage: None },
        );
        self
    }

    pub(super) fn opened_for_test(&self) -> &HashSet<PathBuf> {
        &self.opened
    }
}
