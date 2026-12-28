# DevScribe Architecture

DevScribe is a Rust desktop editor built on [iced](https://iced.rs) 0.14. The
workspace has three crates:

| Crate | Kind | Role |
|-------|------|------|
| `devscribe-core` | library | UI-free engine: text buffer, syntax, LSP, git, search, diff, AI agents, themes, file watching |
| `devscribe` | library + binary | The code editor, and the code both apps share: state machine (`state/`), views (`ui/`), settings, sessions, crash recovery, helper subprocess modes |
| `devscribe-notes` | binary | The DevScribe Notes app: calls `devscribe::run_notes()` |

The diagrams below use Mermaid, which GitHub and DevScribe's own Markdown preview render inline.

---

## 1. Layered overview

```mermaid
flowchart TB
    subgraph OS["Operating system / external tools"]
        direction LR
        FS[(Files on disk)]
        LSPBIN["Language servers<br/>rust-analyzer · pyright · jdtls<br/>tsserver · clangd · qmlls · lua · bash<br/>web servers"]
        CLAUDE["claude CLI<br/>(Claude Code)"]
        COPILOT["copilot-language-server"]
        GIT["git CLI / repo"]
        TOOLS["chromium · wl-paste/xclip<br/>terminal emulator · Hunspell dicts"]
        DMS["DMS wallpaper scheme<br/>~/.cache/dms/dms-colors.json"]
    end

    subgraph BIN["devscribe (library; binaries devscribe and devscribe-notes)"]
        direction TB
        MAIN["lib.rs<br/>run_editor / run_notes · arg parsing · iced::daemon"]
        subgraph APP["iced application (Elm architecture)"]
            direction LR
            STATE["state/<br/>State + update()"]
            UI["ui/<br/>view() widgets"]
            SUBS["state/subscriptions.rs<br/>keyboard · window · watchers · workers"]
        end
        SUPPORT["settings · session · recovery · keymap<br/>server_install · md_instance · companion · external_open<br/>terminal · fs_tree · recent_projects"]
        HOOK["claude_permission_hook.rs<br/>(--claude-permission-hook / --claude-snapshot-hook)"]
    end

    subgraph CORE["devscribe-core (library crate)"]
        direction LR
        DOC["document · encoding<br/>atomic_write · editorconfig"]
        SYN["syntax (tree-sitter) · hyprlang<br/>outline · bracket"]
        LSP["lsp (async-lsp)"]
        VCS["git (gix) · git_cli<br/>diff (similar) · conflict"]
        SRCH["search · project_walk<br/>(ignore / regex / globset)"]
        AI["claude_agent<br/>copilot_agent · copilot_completion"]
        RUN["tasks · task_runner<br/>web_project · desktop_project<br/>templates · test_targets"]
        LOOK["theme · wallpaper · watcher (notify)"]
    end

    MAIN --> APP
    MAIN --> HOOK
    APP --> SUPPORT
    APP --> CORE

    DOC <--> FS
    LSP <--> LSPBIN
    AI <--> CLAUDE
    AI <--> COPILOT
    VCS <--> GIT
    LOOK <--> DMS
    LOOK <--> FS
    SUPPORT <--> TOOLS
    HOOK <-. Unix socket .-> AI
```

---

## 2. The two apps (`lib.rs`)

Each app has its own binary and package, and works without the other. `AppMode` tells the shared
code which one it is in; `companion.rs` finds and starts the other app when it is installed:

```mermaid
flowchart LR
    START([devscribe args]) --> H1{--claude-permission-hook?}
    H1 -- yes --> PH["claude_permission_hook::run<br/>relay a tool-permission request<br/>to the session socket, then exit"]
    H1 -- no --> H2{--claude-snapshot-hook?}
    H2 -- yes --> SH["claude_permission_hook::run_snapshot<br/>send pre-edit file snapshot, then exit"]
    H2 -- no --> H3{"--markdown, and<br/>Notes installed?"}
    H3 -- "yes (companion::become_notes)" --> NSTART
    NSTART([devscribe-notes args]) --> MI{"md_instance::try_hand_off<br/>(Notes window already running?)"}
    MI -- yes --> EXIT([pass the files over the socket, exit])
    MI -- no --> NOTES["AppMode::Markdown<br/>Notes window: ui/markdown_shell.rs"]
    H3 -- no --> CODE["AppMode::Code<br/>Code editor: ui/shell.rs"]
    NOTES --> DAEMON["iced::daemon(boot, state::update, view)<br/>.subscription(state::subscription)"]
    CODE --> DAEMON
```

---

## 3. Elm-style runtime loop

All logic flows through one `Message` enum (`state/message.rs`) and one
`update(&mut State, Message) -> Task<Message>` (`state/mod.rs`). Slow work never
runs on the UI thread: it goes into `Task::perform`, `task::blocking` or
long-lived `Subscription::run_with` streams.

```mermaid
sequenceDiagram
    autonumber
    participant User
    participant View as ui::view (&State)
    participant Iced as iced runtime
    participant Update as state::update
    participant Bg as Tasks / Subscriptions
    participant Core as devscribe-core

    User->>Iced: key / mouse / window event
    Iced->>Update: Message (global_keys → keymap → Message)
    Note over Update: notes::route reroutes shortcuts in Notes mode
    Update->>Update: mutate State (buffers, tabs, panels…)
    Update-->>Bg: Task::perform / task::blocking
    Bg->>Core: LSP request, search, git, save, AI turn
    Core-->>Bg: result / stream item
    Bg-->>Iced: Message (e.g. Lsp*, SearchResults, Chat)
    Iced->>Update: Message
    Note over Update: post-message normalization<br/>(split pane, scroll sync, safety checks)
    Iced->>View: redraw
    View-->>User: canvas editor + widgets
```

---

## 4. State and UI modules (`devscribe` crate)

```mermaid
flowchart TB
    subgraph STATE["state/ — State + update()"]
        direction TB
        MOD["mod.rs<br/>State struct · update · update_impl"]
        MSG["message.rs<br/>Message enum"]
        subgraph ED["editor/ — EditorState per buffer"]
            direction LR
            BUF["buffer · editing · text_utils"]
            NAV["navigation · find_scroll · folding<br/>line_markers · layout · panes · tabs"]
            IO["open · files · disk · file_rules"]
            LG["lsp_glue · popups"]
            MD["markdown · md_live · md_format"]
        end
        PROJ["tree · sidebar · project_search<br/>git_panel · file_history · diagnostics"]
        LSPP["lsp_pool<br/>servers per (root, language), 10 min idle<br/>several per file (ESLint, Tailwind, Emmet)"]
        AIS["chat · ai_changes · inline_edit"]
        NOTESS["notes · notes_index · notes_tools · spell"]
        CMD["palette · shortcuts · leader · dock"]
        SAFE["safety · persistence"]
        SUBS2["subscriptions"]
    end

    subgraph UI["ui/ — views"]
        direction TB
        SHELL["shell.rs (Code) · markdown_shell.rs (Notes)<br/>solo_window · welcome"]
        CANVAS["editor_canvas.rs<br/>hand-drawn iced canvas editor"]
        CHROME["tab_bar · title_bar · breadcrumb_bar · status_bar<br/>sidebar · dock · overview_ruler"]
        POP["completions · hover_popup · peek_view · context_menu<br/>find_bar · quick_open · command_palette · which_key"]
        PANELS["search_view · diff_view · history_view · references_panel<br/>settings_panel · json_view · markdown_view"]
        AIUI["chat_panel · ai_review · inline_edit_panel"]
        MISC["toast · flash · safety_prompts · open_project_prompt"]
    end

    MOD --- MSG
    MOD --> ED
    MOD --> PROJ
    MOD --> LSPP
    MOD --> AIS
    MOD --> NOTESS
    MOD --> CMD
    MOD --> SAFE
    MOD --> SUBS2

    SHELL --> CANVAS
    SHELL --> CHROME
    SHELL --> POP
    SHELL --> PANELS
    SHELL --> AIUI
    SHELL --> MISC

    STATE -. "&State (read only)" .-> UI
    UI -. "Message" .-> STATE
```

---

## 5. Editing pipeline (one buffer)

```mermaid
flowchart LR
    KEY["Key press in<br/>editor_canvas"] --> MSGE["Message::Edit…"]
    MSGE --> EDIT["state/editor/editing.rs"]
    EDIT --> ROPE["core::document<br/>ropey::Rope + undo"]
    ROPE --> TS["core::syntax<br/>tree-sitter reparse<br/>→ highlight spans"]
    ROPE --> DIDCHANGE["lsp_glue → lsp_pool<br/>textDocument/didChange"]
    DIDCHANGE --> SERVER["language server"]
    SERVER -->|diagnostics · completion · hover| LG2["Message::Lsp…"]
    LG2 --> ESTATE["EditorState<br/>diagnostics · completion popup"]
    ROPE --> REC["recovery.rs<br/>unsaved-buffer copies"]
    ROPE -->|save| AW["core::atomic_write<br/>+ encoding / editorconfig"]
    TS --> PAINT["editor_canvas draws<br/>text, squiggles, gutter, folds"]
    ESTATE --> PAINT
```

---

## 6. AI subsystem

```mermaid
flowchart TB
    subgraph APPAI["devscribe"]
        CP["ui/chat_panel"] --> CHAT["state/chat.rs"]
        CHAT --> WORKER["chat_worker subscription<br/>(one per session)"]
        IE["ui/inline_edit_panel<br/>Ctrl+Shift+K · Alt+."] --> IES["state/inline_edit.rs"]
        NT["notes_tools AI actions"] --> ONESHOT["notes_tools::run_claude_once_untrimmed<br/>claude -p, no tools (one-shot)"]
        AICH["state/ai_changes.rs<br/>turn checkpoints · review baselines"] --> REV["ui/ai_review<br/>per-hunk accept / reject"]
        CPC["copilot_completion_worker<br/>inline ghost text"]
    end

    subgraph COREAI["devscribe-core"]
        CA["claude_agent<br/>stream-json over stdio<br/>generate_settings (hooks)"]
        CO["copilot_agent<br/>LSP + conversation/*"]
        CC["copilot_completion"]
        DF["diff::change_hunks / splice_lines"]
    end

    WORKER -->|ChatProvider::Claude| CA
    WORKER -->|ChatProvider::Copilot| CO
    CPC --> CC
    IES --> ONESHOT
    ONESHOT -->|spawn per request| CLI
    REV --> DF

    CA <-->|stdin / stdout| CLI["claude CLI process"]
    CLI -->|PreToolUse hook| HK["devscribe --claude-permission-hook<br/>devscribe --claude-snapshot-hook"]
    HK -->|Unix session socket| CA
    CA -->|"ClaudeEvent::FileSnapshot"| AICH
    CO <--> CLS["copilot-language-server"]
    CC <--> CLS
```

---

## 7. Background streams (subscriptions)

| Subscription | Source | Message | Active when |
|---|---|---|---|
| `global_keys` | keyboard events + `Keymap` | shortcut messages | always |
| `window_events` | iced window events | close / focus / resize | always |
| `file_watcher` (project) | `core::watcher` (notify) | `FilesChanged` | project open |
| `file_watcher` (notes folder) | `core::watcher` | `NotesFolderChanged` | Notes sidebar on |
| `wallpaper_watcher` | DMS colors file | `WallpaperSchemeChanged` | `follow_wallpaper` on |
| `md_instance::listen` | Unix socket in `$XDG_RUNTIME_DIR` | `MdOpenPaths` | Notes mode |
| `chat_worker` | `claude_agent` / `copilot_agent` | `Chat` | chat panel session live |
| `copilot_completion_worker` | `copilot_completion` | `CopilotCompletion` | Code mode + inline Copilot on |
| drag / resize handlers | raw iced events | tab, tree and panel drag messages | while dragging |

---

## 8. Persistence

```mermaid
flowchart LR
    STATE3["State"] -->|settings::save| SET["settings.json<br/>theme, fonts, keymap, AI, notes"]
    STATE3 -->|session.rs| SES["per-project session<br/>(hash of root): tabs, cursors, layout"]
    STATE3 -->|recovery.rs| RECV["per-process recovery folder<br/>unsaved buffers"]
    STATE3 -->|recent_projects.rs| RP["recent projects list"]
    STATE3 -->|server_install.rs| SRV["downloaded language servers"]
    SET --> BOOT["boot()"]
    SES --> BOOT
    RECV --> BOOT
    RP --> BOOT
```
