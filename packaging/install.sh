#!/usr/bin/env sh
# Install a packaged voxpad into ~/.local (or $PREFIX).
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
prefix="${PREFIX:-$HOME/.local}"

install -Dm755 "$here/voxpad" "$prefix/bin/voxpad"
install -Dm644 "$here/voxpad.desktop" "$prefix/share/applications/voxpad.desktop"
install -Dm644 "$here/voxpad.svg" "$prefix/share/icons/hicolor/scalable/apps/voxpad.svg"

printf 'Installed voxpad to %s\n' "$prefix"
printf 'Run "voxpad" or launch it from your application menu.\n'
