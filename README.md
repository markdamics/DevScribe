<div align="center">

# DevScribe

**A lightweight, keyboard-friendly code editor written entirely in Rust.**

[![Version](https://img.shields.io/badge/version-1.3.0-7c9ce0?style=flat-square)](https://github.com/markdamics/DevScribe/releases)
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
[Screenshots](#screenshots) ·
[Install](#install) ·
[Building from source](#building-from-source) ·
[Architecture](#architecture) ·
[Contributing](#contributing)

</div>

---

DevScribe is a native desktop editor built on [iced](https://github.com/iced-rs/iced). The text area is drawn directly on a canvas, syntax highlighting comes from tree-sitter, and real language servers provide code intelligence over LSP. The aim is to stay small and fast while still covering daily work: completion, diagnostics, git, project search and an AI assistant inside the editor.

<p align="center">
  <img src="docs/main_screen_1.10.png" alt="DevScribe main editor view" width="100%">
</p>

## Features

<table>
<tr>
<td width="50%" valign="top">

### Editor
- Custom canvas-drawn text surface
- Multiple tabs and split panes
- Find & replace, go to line
- Block indent, comment toggling
- Word wrap, density and text scaling
- Breadcrumbs and a code outline

</td>
<td width="50%" valign="top">

### Language intelligence
- Diagnostics with inline problem lens
- Hover, dot-completion, inline type hints
- Go to definition, find references
- Rename symbol, project symbol search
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
- Copilot-style inline completion

</td>
<td valign="top">

### Git & search
- Branch status with ahead/behind counts
- Changed-files list
- Diff view: unified or side-by-side, word-level
- Project-wide search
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

</td>
<td valign="top">

### Look & feel
- Dark and light themes
- Accent presets or a custom accent color
- High-contrast mode
- Colors that follow your wallpaper (DankMaterialShell / matugen)
- Markdown preview and JSON tree view

</td>
</tr>
</table>

### Markdown Notes

A separate, distraction-free window just for Markdown: no project, sidebar, git or chat.

- Opens when you open a `.md` file (`devscribe notes.md`, or a double-click once installed), or with `devscribe --markdown`
- One window collects every Markdown file you open as a tab, and non-Markdown files go to your default app
- **Preview** (the default), **Edit**, or **Split** with a live preview next to the editor (`Ctrl+E` cycles, `Ctrl+\` toggles Split)
- New, Open, Save and Save As (`Ctrl+N`, `Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`), an outline, zoom, and find
- Status bar with cursor position, word count and reading time
- Reopens your last notes, and saves notes that have a file when you close the window
- Get there from the code editor with "Open in Markdown Notes" (tab menu or palette), or with "Markdown notes" on the welcome screen

### Supported languages

All of these have syntax highlighting.

| Language | Language server |
|---|---|
| Rust | rust-analyzer |
| Python | pyright |
| Java | jdtls |
| Kotlin | kotlin-language-server |
| Swift | sourcekit-lsp |
| JavaScript · TypeScript · TSX | typescript-language-server |
| C++ | clangd |
| JSON · TOML · YAML · XML · INI · Markdown | — |

> The complete list is in [docs/features.md](docs/features.md), and what's still planned is in [docs/missing-features.md](docs/missing-features.md).

## Screenshots

<table>
<tr>
<td width="50%" align="center">
<img src="docs/ai_assist_1.1.0.png" alt="AI assist chat panel"><br>
<b>AI assist</b><br>
<sub>Chat about your project, with permission modes for agent edits</sub>
</td>
<td width="50%" align="center">
<img src="docs/search_1.10.png" alt="Project-wide search"><br>
<b>Project search</b><br>
<sub>Matches across the whole project, grouped by file</sub>
</td>
</tr>
<tr>
<td colspan="2" align="center">
<img src="docs/settings_1.1.0.png" alt="Settings panel" width="70%"><br>
<b>Settings</b><br>
<sub>Themes, accents, wallpaper colors, accessibility, toolchains and shortcuts</sub>
</td>
</tr>
</table>

## Install

Download the archive for your platform from the [latest release](https://github.com/markdamics/DevScribe/releases/latest):

| Platform | File |
| --- | --- |
| Linux (x86_64) | `devscribe-<version>-x86_64-unknown-linux-gnu.tar.gz` |
| macOS (Apple silicon) | `devscribe-<version>-aarch64-apple-darwin.tar.gz` |
| macOS (Intel) | `devscribe-<version>-x86_64-apple-darwin.tar.gz` |
| Windows (x64) | `devscribe-<version>-x86_64-pc-windows-msvc.zip` |

- **Linux:** unpack it and run `./install.sh`. That puts `devscribe` in `~/.local/bin` and adds it to your app menu; `./install.sh --uninstall` removes it.
- **macOS:** unpack it and run `devscribe`. The binary isn't signed, so the first time run `xattr -d com.apple.quarantine devscribe`, or allow it under System Settings → Privacy & Security.
- **Windows:** unzip it and run `devscribe.exe`. SmartScreen may warn because the binary isn't signed: choose "More info" → "Run anyway".

Each release lists SHA-256 checksums in `SHA256SUMS.txt`.

## Building from source

**Requirements:** Rust **1.96** or newer.

```sh
git clone https://github.com/markdamics/DevScribe.git
cd DevScribe
cargo run --release
```

Fonts and icons are embedded in the binary, so there is nothing else to install. More detail is in [docs/building-and-running.md](docs/building-and-running.md).

## Architecture

```
DevScribe/
├── devscribe-core/   # library: text buffer, syntax, LSP client, git, search
└── devscribe/        # binary: iced desktop app (UI, state, input)
```

| Component | Built with |
|---|---|
| GUI framework | [iced](https://github.com/iced-rs/iced) 0.14 (canvas-rendered editor) |
| Text buffer | [ropey](https://github.com/cessen/ropey) |
| Syntax highlighting | [tree-sitter](https://tree-sitter.github.io/) |
| Language servers | [async-lsp](https://github.com/oxalica/async-lsp) |
| Async runtime | [tokio](https://tokio.rs) |

## Contributing

Contributions are very welcome, whether that's bug reports, feature ideas or pull requests. [docs/missing-features.md](docs/missing-features.md) is a good place to find something to work on.

## License

DevScribe is released under the [MIT License](LICENSE).

<div align="center">
<sub>Made by <a href="https://github.com/markdamics">markdamics</a></sub>
</div>
