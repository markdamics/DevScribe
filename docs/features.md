# Features

## Editor
- Canvas-based text editor (custom-drawn, not a native textarea)
- Multi-tab editing
- Large files stay responsive while typing: syntax highlighting runs in the background and the syntax tree is re-parsed incrementally
- Multi-language syntax highlighting (Rust, JSON, TOML, Java, Python, JavaScript, TypeScript, C++, HTML, CSS, SCSS, shell scripts and more)
- Line numbers
- Code folding: gutter chevrons, `Ctrl+Shift+[` / `Ctrl+Shift+]`, Fold All / Unfold All in the command palette; jumping into a fold opens it
- Smooth mouse-wheel scrolling and a gliding caret (both switchable in Settings)
- Block indent / dedent
- Toggle comment, with the kind the place needs: `<!-- -->` in HTML, `/* */` in CSS, `{/* */}` between JSX tags
- HTML, XML and JSX tags: typing `>` adds the closing tag, and renaming a tag renames its other half
- `.editorconfig`: indentation, line endings, encoding, trailing spaces and final newline are followed per file
- Opens and saves files that aren't UTF-8 (UTF-16, Windows and other older encodings); click the encoding in the status bar to reopen or save with another one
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
- Markdown preview Mermaid diagrams (```` ```mermaid ```` fences, rendered offline in theme colors; also in HTML/PDF export)
- Diff view (working tree) — unified or side-by-side, word-level highlighting, ignore-whitespace toggle
- Word wrap / density settings
- Adjustable text scale
- Split editor panes (side-by-side file comparison)
- Open in New Window (minimal per-file window: header + editor/preview, no sidebar/tabs/chat)

## Markdown Notes (separate app)
- DevScribe Notes (`devscribe-notes`) is installed separately from the code editor and works without it
- For Markdown only: no project, sidebar, git, chat or LSP
- Opened by any `.md` / `.markdown` / `.mdx` file on the command line or from the desktop, or by running `devscribe-notes`
- Single instance: later launches hand their files to the running window as tabs and bring it to the front; non-Markdown files go to the system default app
- Preview (default), Edit and Split (editor + live preview) layouts, with `Ctrl+E` to cycle and `Ctrl+\` to toggle Split; the layout is remembered
- New / Open / Save / Save As toolbar (`Ctrl+N`, `Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`)
- Outline, preview zoom, find, copy Markdown source
- "Code" button / tab menu entry that opens the note's folder in the code editor, when it is installed
- Status bar: path, cursor position, word count, reading time, saved state
- Restores the last open notes; saves changed notes that have a file when the window closes, and asks about untitled ones
- Reached from the code editor via "Open in Markdown Notes" (tab menu, command palette) or "Markdown notes" on the welcome screen, when Notes is installed

## Language Intelligence (LSP)
- rust-analyzer, jdtls, pyright, typescript-language-server, clangd support
- HTML, CSS, SCSS, Less and JSON support (in web projects), with suggestions while you type
- ESLint problems and fixes, Tailwind CSS classes and Emmet abbreviations, next to the file's own language server; ESLint and Tailwind start by themselves in projects that use them
- QML support through Qt's own qmlls, which has to be installed; it finds Quickshell's modules, and those of the running DMS shell for its plugins
- Lua support, with Hyprland's `hl` API in projects that have a `hyprland.lua`
- Shell script support for sh and bash, with ShellCheck's problems and shfmt's formatting when those are installed
- Offers to create the `.qmlls.ini` a Quickshell config needs before its own `qs.*` modules can be found (once per config, and in the command palette)
- Problems in systemd units and `.desktop` files from `systemd-analyze` and `desktop-file-validate`, when you open or save one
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
- Format Document (`Shift+Alt+F`, right-click menu, command palette) and optional format on save; uses the project's own Prettier or Biome when it has one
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
- Undo an AI turn in one click: every file the agent edited goes back to how it was before that turn (and any later ones). If a file changed since, it asks first
- Review AI changes hunk by hunk across all edited files: Accept or Reject each hunk, each file, or everything (Review changes, above the chat input)
- Inline edit: select code, `Ctrl+Shift+K` (or right-click → Edit with AI…), describe the change, and the proposed diff shows right under the code; Enter accepts it as one undo step
- Fix with AI on problems: `Alt+.`, right-click → Fix with AI, or the button on each row of the Problems panel

## Project & File Management
- Sidebar file tree
- Open folder / New project / Close project
- "New Quickshell Config" and "New DMS Plugin" in the command palette write a starter project into a folder you pick, never over existing files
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
- Commit box in the Changes panel (`Ctrl+Shift+G`): commits the staged files, or everything when nothing is staged; each file has its own stage button
- File history in its own tab (right-click a file, or the command palette): what each commit changed, and restoring an older version into the editor
- Merge conflicts: Accept ours / theirs / both buttons on each conflict

## Tasks & Tests
- Task panel (`Ctrl+J`): runs the project's usual commands (Cargo, npm scripts, Make, CMake, Gradle and more) or any you type
- Quickshell configs (run, log, lint), DMS plugins (reload, enable, status, lint) and Hyprland configs (verify, reload, errors), for the tools that are installed
- DMS can reload a plugin whenever you save one of its files (off by default, in Settings); a plugin that isn't loaded is left alone
- Finds the commands of every app and package in a monorepo and runs each in its own folder
- `Open in browser` for a dev server's local address, which is also clickable in the output
- Errors in the output are clickable and open the file at that line
- Run button in the gutter next to each test; `Ctrl+Shift+B` runs the last task again

## Search
- Project-wide search (multi-threaded; skips what `.gitignore` excludes)
- Match case, whole word and regular expression options, plus files to include or exclude
- Replace across the project (`Ctrl+Shift+H`) with a preview of every change; replace one match, one file or all, and undo it
- Fuzzy file/command matching

## UI / UX
- Command palette (with keyboard-shortcut hints)
- "Open Log" and "Copy Diagnostics" in the palette, for reporting problems; logs are in `~/.local/state/devscribe/logs/`
- Update notice: checks GitHub for a newer release at startup, at most once a day (on by default; turn it off in Settings › About), and "Check for Updates" in the palette and About. It only reads the version number; nothing is downloaded or installed
- Settings panel (Appearance, Editor, Files & Saving, Explorer & Git, Languages, AI, Shortcuts, About) with a search box that finds settings and shortcuts on every page
- Keyboard shortcuts you can change (Settings → Shortcuts): click one and press the new keys
- Context menus (sidebar file tree, editor code actions)
- Tab bar with overflow menu
- Status bar
- Toast notifications
- Flash/highlight feedback
- Light/dark theme
- Welcome screen
- Custom title bar
- Session persistence (restore last state on launch)
