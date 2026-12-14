#!/bin/sh
# Installs DevScribe for the current user from an unpacked release archive:
# the binary into ~/.local/bin, plus a menu entry and icon. Run it from the
# archive's folder. `./install.sh --uninstall` removes all three again.
set -eu

bin_dir="${XDG_BIN_HOME:-$HOME/.local/bin}"
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
app_file="$data_dir/applications/devscribe.desktop"
icon_file="$data_dir/icons/hicolor/256x256/apps/devscribe.png"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin_dir/devscribe" "$app_file" "$icon_file"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$data_dir/applications" || true
    echo "DevScribe uninstalled."
    exit 0
fi

here=$(cd "$(dirname "$0")" && pwd)
install -Dm755 "$here/devscribe" "$bin_dir/devscribe"
install -Dm644 "$here/devscribe.png" "$icon_file"
# Point the menu entry at the installed binary, so it works even when
# ~/.local/bin isn't on the desktop session's PATH.
mkdir -p "$(dirname "$app_file")"
sed "s|^Exec=devscribe|Exec=$bin_dir/devscribe|" "$here/devscribe.desktop" > "$app_file"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$data_dir/applications" || true

echo "DevScribe installed to $bin_dir/devscribe"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) echo "Note: $bin_dir is not on your PATH; add it to run 'devscribe' from a terminal." ;;
esac
