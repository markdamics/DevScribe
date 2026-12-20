# Features

## Editor
- Canvas-based text editor (custom-drawn, not a native textarea)
- Multi-tab editing
- Large files stay responsive while typing: syntax highlighting runs in the background and the syntax tree is re-parsed incrementally
- Multi-language syntax highlighting (Rust, JSON, TOML, Java, Python, JavaScript, TypeScript, C++)
- Line numbers
- Code folding: gutter chevrons, `Ctrl+Shift+[` / `Ctrl+Shift+]`, Fold All / Unfold All in the command palette; jumping into a fold opens it
- Smooth mouse-wheel scrolling and a gliding caret (both switchable in Settings)
- Block indent / dedent
- Toggle line comment
- Find in file
- Find and replace
- Go to line
- Breadcrumb bar
- JSON tree view
- Markdown preview
- Markdown preview outline (table of contents) panel
- Markdown preview anchor-link and relative-file-link navigation
- Markdown preview inline local images
- Markdown preview zoom control
- Diff view (working tree) — unified or side-by-side, word-level highlighting, ignore-whitespace toggle
- Word wrap / density settings
- Adjustable text scale
- Split editor panes (side-by-side file comparison)
- Open in New Window (minimal per-file window: header + editor/preview, no sidebar/tabs/chat)

## Markdown Notes (standalone window)
- Separate "DevScribe Notes" window for Markdown only: no project, sidebar, git, chat or LSP
- Opened by any `.md` / `.markdown` / `.mdx` file on the command line or from the desktop, or by `devscribe --markdown` / `--notes`
- Single instance: later launches hand their files to the running window as tabs and bring it to the front; non-Markdown files go to the system default app
- Preview (default), Edit and Split (editor + live preview) layouts, with `Ctrl+E` to cycle and `Ctrl+\` to toggle Split; the layout is remembered
- New / Open / Save / Save As toolbar (`Ctrl+N`, `Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`)
- Outline, preview zoom, find, copy Markdown source
- "Code" button / tab menu entry that opens the note's folder in the code editor
- Status bar: path, cursor position, word count, reading time, saved state
- Restores the last open notes; saves changed notes that have a file when the window closes, and asks about untitled ones
- Reached from the code editor via "Open in Markdown Notes" (tab menu, command palette) or "Markdown notes" on the welcome screen

## Language Intelligence (LSP)
- rust-analyzer, jdtls, pyright, typescript-language-server, clangd support
- Inline diagnostics (errors/warnings)
- Problem lens (inline diagnostic messages)
- Hover popups
- Go to Definition
- Peek Definition (`Alt+F12` or right-click): the definition in an editable inline editor under the line; `Open` jumps there, `Esc` closes
- Find All References
- References/Locations panel
- Dot-completion popup
- Code outline
- Language server auto-install
- Language servers stay running per project and language while you switch tabs; one unused for 10 minutes is stopped
- Rename Symbol (editor right-click menu)
- Search Symbol in Project (editor right-click menu, or `#query` in the command palette)
- Format Document (`Shift+Alt+F`, right-click menu, command palette) and optional format on save
- Quick fixes and refactors (`Ctrl+.`, the gutter lightbulb on a line with a problem, or right-click → Quick Fix)
- Semantic highlighting from the language server (macros, traits, constants; mutable variables underlined), switchable in Settings

## AI Assist
- AI chat panel
- Claude agent integration
- GitHub Copilot agent integration
- Copilot-style inline code completion
- Chat sessions (new session, session history)
- File attachments in chat
- Actions menu
- Fix bug / explain selection from chat
- Diff preview of AI-proposed changes
- Permission modes for agent actions

## Project & File Management
- Sidebar file tree
- Open folder / New project / Close project
- Open file… (single file via native dialog, without replacing current project)
- Recent projects
- New file / New folder
- Reveal in tree
- Reopen closed tab
- Close tab / Close other tabs
- Copy path
- File system watcher (live external changes)
- Hidden files toggle

## Protecting Unsaved Work
- Asks to save, discard or cancel before a tab, project or window with unsaved changes closes
- Saving replaces a file in one step, so a crash or a full disk never leaves it empty or half-written
- If a file changed on disk while you have unsaved edits, saving asks which version to keep and can show the differences; autosave never overwrites such a file
- Crash recovery: unsaved and untitled buffers are backed up every few seconds to `~/.local/state/devscribe/recovery/` and offered the next time the project (or Notes) is opened
- A broken `settings.json` is kept as `settings.json.bak` and reported, instead of being silently replaced by the defaults
- Delete moves files and folders to the trash, as does discarding a file that was never committed

## Git Integration
- Git status (changes, ahead/behind)
- Working tree diff view

## Search
- Project-wide search (multi-threaded; skips what `.gitignore` excludes)
- Fuzzy file/command matching

## UI / UX
- Command palette (with keyboard-shortcut hints)
- "Open Log" and "Copy Diagnostics" in the palette, for reporting problems; logs are in `~/.local/state/devscribe/logs/`
- Settings panel (Explorer, Editor, Toolchains, Shortcuts, About)
- Keyboard shortcuts reference
- Context menus (sidebar file tree, editor code actions)
- Tab bar with overflow menu
- Status bar
- Toast notifications
- Flash/highlight feedback
- Light/dark theme
- Welcome screen
- Custom title bar
- Session persistence (restore last state on launch)
