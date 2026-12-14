# Features

## Editor
- Canvas-based text editor (custom-drawn, not a native textarea)
- Multi-tab editing
- Multi-language syntax highlighting (Rust, JSON, TOML, Java, Python, JavaScript, TypeScript, C++)
- Line numbers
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

## Language Intelligence (LSP)
- rust-analyzer, jdtls, pyright, typescript-language-server, clangd support
- Inline diagnostics (errors/warnings)
- Problem lens (inline diagnostic messages)
- Hover popups
- Go to Definition
- Find All References
- References/Locations panel
- Dot-completion popup
- Code outline
- Language server auto-install
- Language servers stay running per project and language while you switch tabs; one unused for 10 minutes is stopped
- Rename Symbol (editor right-click menu)
- Search Symbol in Project (editor right-click menu, or `#query` in the command palette)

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

## Git Integration
- Git status (changes, ahead/behind)
- Working tree diff view

## Search
- Project-wide search
- Fuzzy file/command matching

## UI / UX
- Command palette (with keyboard-shortcut hints)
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
