#
# spec file for package devscribe
#
# Builds the two apps, `devscribe` and `devscribe-notes`, for the openSUSE
# repository on the Open Build Service. They install the same files as the
# GitHub release's .rpm packages (packaging/linux/nfpm.yaml, nfpm-notes.yaml).
#
# Uses plain cargo instead of cargo-packaging's macros, so the binaries are
# built with the same settings as the GitHub release.
#

# The release profile strips the binaries, so there are no debug symbols.
%global debug_package %{nil}

Name:           devscribe
Version:        1.10.4
Release:        0
Summary:        Fast, native code editor with LSP, Git and AI assist
License:        MIT AND OFL-1.1
Group:          Productivity/Text/Editors
URL:            https://github.com/markdamics/DevScribe
Source0:        %{url}/archive/refs/tags/v%{version}.tar.gz#/%{name}-%{version}.tar.gz
Source1:        vendor.tar.zst
BuildRequires:  cargo >= 1.96
BuildRequires:  desktop-file-utils
BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  hicolor-icon-theme
BuildRequires:  rust >= 1.96
BuildRequires:  zstd
# winit loads these at runtime, so rpm can't find them by itself.
Requires:       libxkbcommon.so.0()(64bit)
Recommends:     libEGL.so.1()(64bit)
Recommends:     libvulkan.so.1()(64bit)
Recommends:     libwayland-client.so.0()(64bit)
Recommends:     libxkbcommon-x11.so.0()(64bit)
ExclusiveArch:  x86_64 aarch64

%description
DevScribe is a lightweight, keyboard-friendly code editor written
entirely in Rust. It draws its interface on the GPU and stays small and
fast while covering daily work.

Language servers, installed automatically, provide completion,
diagnostics, go to definition and rename. Tree-sitter provides the syntax
highlighting.

Git diffs, commits and file history, project-wide search and replace,
tasks and tests are built in, along with split panes, themes and
shortcuts you can change.

The optional AI assist lets you chat with Claude or GitHub Copilot, and
review each proposed change before you accept it.

For a separate Markdown notes app, install devscribe-notes.

%package notes
Summary:        Markdown notes app with wikilinks, tags and live preview
Group:          Productivity/Text/Editors
Requires:       libxkbcommon.so.0()(64bit)
Recommends:     libEGL.so.1()(64bit)
Recommends:     libvulkan.so.1()(64bit)
Recommends:     libwayland-client.so.0()(64bit)
Recommends:     libxkbcommon-x11.so.0()(64bit)
# Up to 1.8 the devscribe package held the Notes menu entry and icon too.
Conflicts:      devscribe < 1.9.0

%description notes
DevScribe Notes is a distraction-free app for Markdown notes, kept as
plain files in a folder you choose. Read a note, edit it, or do both side
by side with a live preview.

Connect notes with wikilinks, backlinks and tags, and search all of them
at once. Daily notes, templates and spell check are included.

It works on its own and doesn't need the DevScribe code editor.

%prep
# -a1 adds vendor/ and the .cargo/config that points cargo at it.
%autosetup -a1 -n DevScribe-%{version}

%build
# Makes the update notice point to the package manager.
export DEVSCRIBE_REPO_INSTALL=1
# One app at a time: linking both at once (fat LTO) takes too much memory.
for app in devscribe devscribe-notes; do
    cargo build %{?_smp_mflags} --release --locked --offline -p "$app"
done

%install
for app in devscribe devscribe-notes; do
    install -Dm755 "target/release/$app" "%{buildroot}%{_bindir}/$app"
    install -Dm644 "packaging/linux/$app.desktop" "%{buildroot}%{_datadir}/applications/$app.desktop"
    install -Dm644 "devscribe/assets/icons/$app-icon-256.png" \
        "%{buildroot}%{_datadir}/icons/hicolor/256x256/apps/$app.png"
done

%check
# The test suite runs in GitHub's CI before a version is released.
for app in devscribe devscribe-notes; do
    desktop-file-validate "%{buildroot}%{_datadir}/applications/$app.desktop"
    "%{buildroot}%{_bindir}/$app" --version | grep -F "%{version}"
done

%files
%license LICENSE devscribe/assets/fonts/LICENSE-OFL.txt
%doc README.md
%{_bindir}/devscribe
%{_datadir}/applications/devscribe.desktop
%{_datadir}/icons/hicolor/256x256/apps/devscribe.png

%files notes
%license LICENSE devscribe/assets/fonts/LICENSE-OFL.txt
%doc README.md
%{_bindir}/devscribe-notes
%{_datadir}/applications/devscribe-notes.desktop
%{_datadir}/icons/hicolor/256x256/apps/devscribe-notes.png

%changelog
