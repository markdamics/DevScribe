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
Version:        1.10.1
Release:        0
Summary:        A fast, native code editor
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
DevScribe is a GPU-rendered code editor with tree-sitter highlighting,
LSP support and AI assist.

%package notes
Summary:        A standalone Markdown notes app
Group:          Productivity/Text/Editors
Requires:       libxkbcommon.so.0()(64bit)
Recommends:     libEGL.so.1()(64bit)
Recommends:     libvulkan.so.1()(64bit)
Recommends:     libwayland-client.so.0()(64bit)
Recommends:     libxkbcommon-x11.so.0()(64bit)
# Up to 1.8 the devscribe package held the Notes menu entry and icon too.
Conflicts:      devscribe < 1.9.0

%description notes
DevScribe Notes edits and previews Markdown files, with wikilinks, tags,
daily notes, templates and spell check. It doesn't need the DevScribe
code editor.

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
