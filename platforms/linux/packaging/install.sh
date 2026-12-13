#!/usr/bin/env bash
# Nearlane Per-User Linux Installer (no root required)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
LIB_DIR="$HOME/.local/lib"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
SYSTEMD_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"

mkdir -p "$BIN_DIR" "$LIB_DIR" "$DATA_DIR/applications" \
  "$DATA_DIR/icons/hicolor/scalable/apps" \
  "$DATA_DIR/icons/hicolor/256x256/apps" \
  "$SYSTEMD_DIR"

echo "Installing Nearlane binaries to $BIN_DIR ..."
cp -f "$SCRIPT_DIR/bin/"* "$BIN_DIR/"
chmod +x "$BIN_DIR/nearlaned" "$BIN_DIR/nearlane" "$BIN_DIR/nearlane-thumb"
if [ -f "$BIN_DIR/nearlane-linux" ]; then
  chmod +x "$BIN_DIR/nearlane-linux"
fi

if [ -f "$SCRIPT_DIR/lib/libnearlane_ipc.so" ]; then
  cp -f "$SCRIPT_DIR/lib/libnearlane_ipc.so" "$LIB_DIR/"
fi

if [ -f "$SCRIPT_DIR/share/packaging/app.nearlane.Nearlane.svg" ]; then
  cp -f "$SCRIPT_DIR/share/packaging/app.nearlane.Nearlane.svg" \
    "$DATA_DIR/icons/hicolor/scalable/apps/app.nearlane.Nearlane.svg"
fi
if [ -f "$SCRIPT_DIR/share/packaging/app.nearlane.Nearlane.png" ]; then
  cp -f "$SCRIPT_DIR/share/packaging/app.nearlane.Nearlane.png" \
    "$DATA_DIR/icons/hicolor/256x256/apps/app.nearlane.Nearlane.png"
fi

if [ -f "$SCRIPT_DIR/share/packaging/app.nearlane.Nearlane.desktop" ] && [ -f "$BIN_DIR/nearlane-linux" ]; then
  sed "s|^Exec=.*|Exec=$BIN_DIR/nearlane-linux|" \
    "$SCRIPT_DIR/share/packaging/app.nearlane.Nearlane.desktop" \
    > "$DATA_DIR/applications/app.nearlane.Nearlane.desktop"
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DATA_DIR/applications" || true
fi

if [ -f "$SCRIPT_DIR/share/packaging/systemd/nearlaned.service" ]; then
  sed "s|^ExecStart=.*|ExecStart=$BIN_DIR/nearlaned|" \
    "$SCRIPT_DIR/share/packaging/systemd/nearlaned.service" \
    > "$SYSTEMD_DIR/nearlaned.service"
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload >/dev/null 2>&1 || true
    systemctl --user enable --now nearlaned.service >/dev/null 2>&1 || true
  fi
fi

echo "Done! Ensure $BIN_DIR is in your PATH, then launch 'nearlane-linux' or open Nearlane from your app launcher."
