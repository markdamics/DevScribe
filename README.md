<div align="center">

# DevScribe

**A lightweight, keyboard-friendly code editor written entirely in Rust.**

[![Version](https://img.shields.io/badge/version-1.11.4-7c9ce0?style=flat-square)](https://github.com/markdamics/DevScribe/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-3fb950?style=flat-square)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square)](https://www.rust-lang.org)
[![Rust 1.96+](https://img.shields.io/badge/rustc-1.96%2B-orange?style=flat-square)](https://www.rust-lang.org/tools/install)
[![Edition 2024](https://img.shields.io/badge/edition-2024-informational?style=flat-square)](https://doc.rust-lang.org/edition-guide/)
<br>
[![GUI: iced](https://img.shields.io/badge/GUI-iced%200.14-3645ff?style=flat-square)](https://github.com/iced-rs/iced)
[![Syntax: tree-sitter](https://img.shields.io/badge/syntax-tree--sitter-1f6feb?style=flat-square)](https://tree-sitter.github.io/)
[![LSP](https://img.shields.io/badge/LSP-enabled-8957e5?style=flat-square)](https://microsoft.github.io/language-server-protocol/)
[![AI: Claude & Copilot](https://img.shields.io/badge/AI-Claude%20%7C%20Copilot-d97757?style=flat-square)](#ai-assist)
[![Platform: Linux](https://img.shields.io/badge/platform-Linux-lightgrey?style=flat-square)](#getting-started)

[Features](#features) ·
[Markdown Notes](#markdown-notes) ·
[Screenshots](#screenshots) ·
[Install](#install) ·
[Building from source](#building-from-source) ·
[Architecture](#architecture) ·
[Contributing](#contributing)

</div>

---

DevScribe is a native desktop editor built on [iced](https://github.com/iced-rs/iced). The text area is drawn directly on a canvas, syntax highlighting comes from tree-sitter, and real language servers provide code intelligence over LSP. The aim is to stay small and fast while still covering daily work: completion, diagnostics, git, project search and an AI assistant inside the editor.

<p align="center">
  <img src="docs/code_editor/main_screen.png" alt="DevScribe main editor view" width="100%">
</p>

## Features

<table>
<tr>
<td width="50%" valign="top">

### Editor
- Custom canvas-drawn text surface
- Multiple tabs and split panes
- Find & replace, go to line
- Block indent, comment toggling, paired HTML/JSX tags
- Word wrap, density and text scaling
- Breadcrumbs and a code outline

</td>
<td width="50%" valign="top">

### Language intelligence
- Diagnostics with inline problem lens
- Hover, dot-completion, inline type hints
- Go to definition, find references
- Rename symbol, project symbol search
- ESLint, Tailwind CSS, Emmet, Prettier and Biome
- Quickshell, DMS and Hyprland projects
- Language servers installed automatically

</td>
</tr>
<tr>
<td valign="top">

### AI assist
- Chat with **Claude** or **GitHub Copilot** agents
- `@file`, `#symbol` and `/command` references
- Diff preview of proposed changes
- Permission modes: Manual · Auto-Edit · Plan · Auto
- One-click undo of an AI turn, and per-hunk Accept / Reject review
- Inline edit (`Ctrl+Shift+K`) and **Fix with AI** on problems
- Copilot-style inline completion

</td>
<td valign="top">

### Git & search
- Branch status with ahead/behind counts
- Changed-files list
- Diff view: unified or side-by-side, word-level
- Commit, file history and merge-conflict buttons
- Project-wide search and replace, with regex
- Run tasks and tests, with clickable errors and dev server links
- Fuzzy file and command matching

</td>
</tr>
<tr>
<td valign="top">

### Projects
- File explorer with reveal-in-tree
- Several projects open at once
- Recent projects and session restore
- Watches for changes made outside the editor
- Unsaved work is protected: asks before closing, recovers after a crash

</td>
<td valign="top">

### Look & feel
- Dark and light themes
- Accent presets or a custom accent color
- High-contrast mode
- Keyboard shortcuts you can change
- Colors that follow your wallpaper (DankMaterialShell / matugen)
- Markdown preview (with Mermaid diagrams) and JSON tree view

</td>
</tr>
</table>

### Markdown Notes

**DevScribe Notes** is a separate, distraction-free app just for Markdown. It has no project, git, chat or language servers, only your notes. You can [install](#install) it with the code editor or on its own.

<p align="center">
  <img src="docs/markdown_notes/preview.png" alt="DevScribe Notes in Preview layout" width="100%">
</p>

**Opening it**

- Open any `.md`, `.markdown` or `.mdx` file: `devscribe-notes notes.md`, or double-click one once DevScribe Notes is installed
- `devscribe-notes` opens the window by itself and reopens your last notes. (`devscribe --markdown`, the command before 1.9, still opens it too)
- From the code editor, if you have both: "Open in Markdown Notes" in a Markdown tab's menu or the command palette, or "Markdown notes" on the welcome screen
- Only one Notes window runs at a time. Every Markdown file you open after that becomes a tab in it, and the window comes to the front. Non-Markdown files open in your default app instead.

**Layouts**

| Layout | What you see |
|---|---|
| **Preview** (default) | The rendered note only |
| **Edit** | The Markdown source, styled as you type |
| **Split** | The editor with a live preview beside it, divider draggable |

`Ctrl+E` cycles Preview → Edit → Split, and `Ctrl+\` toggles Split. You can also use the toolbar switch or the "Notes: … layout" palette commands. Your choice is remembered between sessions.

In Split, the editor and the preview scroll together, lined up heading by heading. Scroll either side and the other follows. **Sync** in the toolbar turns this off.

**Live styling**

The Markdown source looks formatted while you edit it: `#` headings are bigger, bold, italic and strikethrough text is drawn that way, inline code sits in a pill, and wrapped list items line up under their text. The syntax stays visible but muted. This works for Markdown files in the code editor too (files over 1 MB show as plain text).

**Formatting**

While the editor is showing (Edit or Split), a formatting bar sits under the tabs:

| Button | Does | Key |
|---|---|---|
| **B** / *I* / S | Bold, italic, strikethrough | `Ctrl+B`, `Ctrl+I`, `Ctrl+Shift+X` |
| `` `code` `` | Inline code | |
| Link | `[text](url)`, with the next part to type already selected | `Ctrl+Shift+K` |
| H1 · H2 · H3 | Heading level | |
| List · 1. List · Task · Quote | Bullets, numbering, `- [ ]` tasks, `>` quotes | |
| ` ``` ` · ― · Table | Code block, horizontal rule, table template | |

Inline styles act on the selection, or on the word under the caret if nothing is selected. Line styles act on every selected line. Each button toggles, so pressing it again removes the formatting, and each action is a single undo step. They're also in the palette as "Format: …".

**Notes folder**

**Files** in the toolbar (`Ctrl+Shift+E`) opens a sidebar for a folder of notes. Choose a folder once and the sidebar shows every Markdown file in it, subfolders included, as a tree you can fold. `+` creates a new note in the folder, and right-clicking a note (or `F2` for the open one) renames it. The list updates by itself when files change on disk. Open and Save As also start in this folder for notes that haven't been saved yet.

**Search, links and tags**

- **Search** (`Ctrl+Shift+F`, or the sidebar's search box) matches note titles and, from two characters on, every line of every note. Click a match to jump to it
- **`[[Wikilinks]]`** link notes by name: `[[Note]]`, `[[folder/Note]]`, `[[Note#Heading]]` or `[[Note|shown text]]`. Typing `[[` suggests your notes. In the preview, a link opens the note, or creates it next to the current one if it doesn't exist yet
- **Backlinks**: **Links** in the toolbar shows every note that links to this one (with the line that does), its outgoing links and its tags
- **Renaming** a note updates `[[links]]` and relative Markdown links to it in every other note
- **`#tags`** anywhere in the text (or `tags:` in YAML front matter) are listed in the sidebar's TAGS section. Click a tag, here or in the preview, to list its notes. `#project` also finds `#project/alpha`

**Daily notes and templates**

- **Today** (`Ctrl+Shift+D`) opens `Daily/YYYY-MM-DD.md` in the notes folder, creating it the first time
- **Template ▾** makes a new note from any Markdown file in the notes folder's `Templates/` folder. `Templates/Daily.md`, if you have one, is used for daily notes
- Templates can use `{{title}}`, `{{date}}`, `{{time}}`, `{{datetime}}`, `{{weekday}}`, `{{date:%d %B}}` (any strftime format) and `{{cursor}}` (where the caret lands)

**Images and attachments**

Paste an image (`Ctrl+V`) or drop any file onto the window, and it's saved in an `assets/` folder next to the note and linked at the caret. Images show in the preview. Copying image files in a file manager and pasting them works too. Pasting images needs `wl-paste` (Wayland) or `xclip` (X11).

**Tasks, export and focus**

- Task checkboxes (`- [ ]`) in the preview are clickable and update the source
- **Export ▾** saves the note as a standalone HTML page (images embedded, light and dark styles) or a PDF. PDF export uses Chromium/Chrome, `wkhtmltopdf` or WeasyPrint, whichever is installed
- **Focus** (`F11`) hides everything but the note and goes full screen. `F11` or `Esc` leaves it

**Spell check**

Misspelled words are underlined as you write, using the system's Hunspell dictionary for your language (`/usr/share/hunspell`). Right-click a word for suggestions or to add it to your dictionary (`~/.config/devscribe/dictionary.txt`). Code, links, tags and wikilinks aren't checked. You can turn it off in Settings › Notes.

**AI (optional)**

Off by default. Turn on **AI helpers** in Settings › Notes to get an **AI ▾** menu: summarize the note, rewrite the selected text, or ask a question about your notes (the open note and the notes that best match the question are sent along). It uses the Claude Code CLI (`claude`), so the note text goes to Anthropic when you use it.

**Settings**

In the Notes window, Settings only shows what applies to notes: a Notes page (default layout, scroll sync, notes folder, spell check, AI), Appearance, the editor settings that matter for writing, and the Notes shortcuts. The search box finds a setting on any page.

**In the window**

- New, Open, Save and Save As (`Ctrl+N`, `Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`). New notes start as `Untitled-N.md`, and Open/Save As start in the current note's folder, then the notes folder, then `~/Documents`
- The preview has an outline (table of contents), heading-anchor and relative-file links, local images and zoom
- Find in the note (`Ctrl+F`), plus Export › Copy Markdown to copy the source
- **Code** opens the note's folder as a project in the DevScribe code editor, if that is installed too. The tab menu has the same option, along with Copy Path
- A status bar with the file path, cursor position, word count, reading time, spelling and backlink counts, and saved state
- Your open notes come back next time. When you close the window, every changed note that already has a file is saved, and you're asked about untitled ones

### Supported languages

All of these have syntax highlighting.

| Language | Language server |
|---|---|
| Rust | rust-analyzer |
| Python | pyright |
| Java | jdtls |
| Kotlin | kotlin-language-server |
| Swift | sourcekit-lsp |
| JavaScript · TypeScript · JSX · TSX | typescript-language-server, ESLint |
| HTML | vscode-html-language-server |
| CSS · SCSS · Less | vscode-css-language-server |
| JSON | vscode-json-language-server (web projects) |
| C++ | clangd |
| QML | qmlls (part of Qt) |
| Lua | lua-language-server |
| Shell | bash-language-server (sh and bash) |
| TOML · YAML · XML · INI · Markdown · CMake · Hyprlang | — |

HTML, CSS, JSX and TSX files also get Emmet, and Tailwind CSS in projects that use it.

systemd units, `.desktop` files and other `.conf` files are read as INI.

**Linux desktop projects.** DevScribe recognises Quickshell configs, DMS plugins and Hyprland configs. It tells the language servers where Quickshell's and DMS's QML modules and Hyprland's Lua API are, and the task panel offers the commands to run, check and reload them. "New Quickshell Config" and "New DMS Plugin" in the command palette create a starter project.

> The complete list of features is in [docs/features.md](docs/features.md).
> How the code is put together is in [docs/architecture.md](docs/architecture.md).

## Screenshots

### Code editor

<table>
<tr>
<td width="50%" align="center">
<img src="docs/code_editor/ai_assist.png" alt="AI assist chat panel"><br>
<b>AI assist</b><br>
<sub>Chat about your project, with permission modes for agent edits</sub>
</td>
<td width="50%" align="center">
<img src="docs/code_editor/search.png" alt="Project-wide search"><br>
<b>Project search</b><br>
<sub>Matches across the whole project, grouped by file</sub>
</td>
</tr>
<tr>
<td colspan="2" align="center">
<img src="docs/code_editor/settings.png" alt="Settings panel" width="70%"><br>
<b>Settings</b><br>
<sub>Themes, accents, wallpaper colors, accessibility, toolchains and shortcuts</sub>
</td>
</tr>
</table>

### Markdown Notes

<table>
<tr>
<td width="50%" align="center">
<img src="docs/markdown_notes/edit.png" alt="DevScribe Notes in Edit layout"><br>
<b>Edit</b><br>
<sub>The Markdown source, styled as you type</sub>
</td>
<td width="50%" align="center">
<img src="docs/markdown_notes/split.png" alt="DevScribe Notes in Split layout"><br>
<b>Split</b><br>
<sub>The editor with a live preview beside it</sub>
</td>
</tr>
<tr>
<td colspan="2" align="center">
<img src="docs/markdown_notes/empty.png" alt="DevScribe Notes with no note open" width="70%"><br>
<b>Empty window</b><br>
<sub>Start a new note or open a Markdown file</sub>
</td>
</tr>
</table>

## Install

DevScribe currently ships for Linux (x86_64 and ARM64) as two separate apps. Install either one, or both:

- **DevScribe**: the code editor (`devscribe`)
- **DevScribe Notes**: the Markdown notes app (`devscribe-notes`)

### openSUSE

On openSUSE, install from the [Open Build Service](https://build.opensuse.org/project/show/home:mdamics12) repository, and `zypper` keeps the apps up to date.

Tumbleweed (x86_64):

```sh
sudo zypper addrepo https://download.opensuse.org/repositories/home:/mdamics12/openSUSE_Tumbleweed/home:mdamics12.repo
```

Leap 16.1 (x86_64 and ARM64):

```sh
sudo zypper addrepo https://download.opensuse.org/repositories/home:/mdamics12/16.1/home:mdamics12.repo
```

Then install either app, or both. `zypper` asks you to trust the repository's signing key the first time:

```sh
sudo zypper refresh
sudo zypper install devscribe devscribe-notes
```

### Other distros

Download the file for your distro from the [latest release](https://github.com/markdamics/DevScribe/releases/latest):

| Distro | DevScribe | DevScribe Notes | Install |
| --- | --- | --- | --- |
| Debian, Ubuntu, Mint, Pop!_OS | `devscribe_<version>-1_amd64.deb` | `devscribe-notes_<version>-1_amd64.deb` | `sudo apt install ./<file>` |
| Fedora, RHEL 10, openSUSE | `devscribe-<version>-1.x86_64.rpm` | `devscribe-notes-<version>-1.x86_64.rpm` | `sudo dnf install ./<file>` or `sudo zypper install ./<file>` |
| Arch, Manjaro, EndeavourOS | `devscribe-<version>-1-x86_64.pkg.tar.zst` | `devscribe-notes-<version>-1-x86_64.pkg.tar.zst` | `sudo pacman -U ./<file>` |
| Any distro | `DevScribe-<version>-x86_64.AppImage` | `DevScribe-Notes-<version>-x86_64.AppImage` | `chmod +x <file>` and run it |
| Any distro | `devscribe-<version>-x86_64-unknown-linux-gnu.tar.gz` | `devscribe-notes-<version>-x86_64-unknown-linux-gnu.tar.gz` | unpack it and run `./install.sh` |

On ARM64, pick the `.deb` ending in `arm64`, or the other files with `aarch64` in place of `x86_64`. There, install clangd (C++) from your distro; DevScribe can't fetch it for you.

The packages install to `/usr/bin` with a menu entry for each app. The tarball's `install.sh` uses `~/.local/bin` instead, no root needed. `./install.sh --uninstall` removes the code editor; for Notes it lists the files to delete. The binaries need glibc 2.35 or newer.

With both installed, each app gets buttons that open the other. They share their settings (`~/.config/devscribe`). An AppImage only finds the other app if that is on your `PATH` as `devscribe` or `devscribe-notes`.

DevScribe tells you when a newer release is out. It asks GitHub at startup, at most once a day, and installs nothing by itself. Turn it off in Settings › About.

**Updating from 1.8 or older:** Notes used to be part of the `devscribe` package. Install DevScribe Notes as well to keep it; your notes and settings stay as they are.

Each release lists SHA-256 checksums in `SHA256SUMS.txt`.

## Building from source

**Requirements:** Rust **1.96** or newer.

```sh
git clone https://github.com/markdamics/DevScribe.git
cd DevScribe
cargo run --release                      # the code editor
cargo run --release -p devscribe-notes   # DevScribe Notes
```

Fonts and icons are embedded in the binaries, so there is nothing else to install. More detail is in [docs/building-and-running.md](docs/building-and-running.md).

## Architecture

```
DevScribe/
├── devscribe-core/    # library: text buffer, syntax, LSP client, git, search
├── devscribe/         # the code editor, and the UI and state both apps share
└── devscribe-notes/   # the DevScribe Notes app
```

| Component | Built with |
|---|---|
| GUI framework | [iced](https://github.com/iced-rs/iced) 0.14 (canvas-rendered editor) |
| Text buffer | [ropey](https://github.com/cessen/ropey) |
| Syntax highlighting | [tree-sitter](https://tree-sitter.github.io/) |
| Language servers | [async-lsp](https://github.com/oxalica/async-lsp) |
| Async runtime | [tokio](https://tokio.rs) |

## Contributing

Contributions are very welcome, whether that's bug reports, feature ideas or pull requests. Pull requests need to pass the checks described in [docs/building-and-running.md](docs/building-and-running.md#checks). When reporting a bug, run "Copy Diagnostics" from the command palette and paste the result into the report.

## License

DevScribe is released under the [MIT License](LICENSE).

<div align="center">
<sub>Made by <a href="https://github.com/markdamics">markdamics</a></sub>
</div>
