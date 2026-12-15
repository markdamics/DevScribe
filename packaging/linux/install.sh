#!/bin/sh
# Installs DevScribe for the current user from an unpacked release archive:
# the binary into ~/.local/bin, plus menu entries (DevScribe, DevScribe Notes) and icons. Run it from the
# archive's folder. `./install.sh --uninstall` removes them again.
set -eu

bin_dir="${XDG_BIN_HOME:-$HOME/.local/bin}"
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
app_file="$data_dir/applications/devscribe.desktop"
notes_file="$data_dir/applications/devscribe-notes.desktop"
icon_file="$data_dir/icons/hicolor/256x256/apps/devscribe.png"
notes_icon_file="$data_dir/icons/hicolor/256x256/apps/devscribe-notes.png"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin_dir/devscribe" "$app_file" "$notes_file" "$icon_file" "$notes_icon_file"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$data_dir/applications" || true
    echo "DevScribe uninstalled."
    exit 0
fi

here=$(cd "$(dirname "$0")" && pwd)
install -Dm755 "$here/devscribe" "$bin_dir/devscribe"
install -Dm644 "$here/devscribe.png" "$icon_file"
install -Dm644 "$here/devscribe-notes.png" "$notes_icon_file"
# Point the menu entry at the installed binary, so it works even when
# ~/.local/bin isn't on the desktop session's PATH.
mkdir -p "$(dirname "$app_file")"
sed "s|^Exec=devscribe|Exec=$bin_dir/devscribe|" "$here/devscribe.desktop" > "$app_file"
# DevScribe Notes: the standalone Markdown window, made the default app for
# Markdown files so a double-click opens it.
sed "s|^Exec=devscribe|Exec=$bin_dir/devscribe|" "$here/devscribe-notes.desktop" > "$notes_file"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$data_dir/applications" || true
command -v xdg-mime >/dev/null 2>&1 && xdg-mime default devscribe-notes.desktop text/markdown text/x-markdown || true

echo "DevScribe installed to $bin_dir/devscribe"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) echo "Note: $bin_dir is not on your PATH; add it to run 'devscribe' from a terminal." ;;
esac
