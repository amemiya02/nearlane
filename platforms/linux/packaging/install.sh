#!/usr/bin/env bash
# Installs Nearlane for the current user. Needs no root. Run it again to update.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
bin="${XDG_BIN_HOME:-$HOME/.local/bin}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
packaging="$here/share/packaging"
extensions="$here/share/extensions"

# Puts a desktop file in place that finds the program without $PATH.
install_desktop_file() { # <mode> <from> <to>
  install -Dm"$1" "$2" "$3"
  sed -i "s|^Exec=nearlane-linux|Exec=\"$bin/nearlane-linux\"|" "$3"
}

for program in "$here"/bin/*; do
  install -Dm755 "$program" "$bin/$(basename "$program")"
done
# Left behind by versions up to 0.1.4.
rm -f "$bin/nearlane-thumb" "$HOME/.local/lib/libnearlane_ipc.so"

install -Dm644 "$packaging/systemd/nearlaned.service" "$units/nearlaned.service"
sed -i "s|^ExecStart=.*|ExecStart=\"$bin/nearlaned\"|" "$units/nearlaned.service"
if ! { systemctl --user daemon-reload && systemctl --user enable nearlaned.service && systemctl --user restart nearlaned.service; }; then
  echo "systemd could not start the service. Open the app, or start $bin/nearlaned yourself."
fi

# Not every download has the app.
if [ -f "$here/bin/nearlane-linux" ]; then
  id=app.nearlane.Nearlane
  install -Dm644 "$packaging/$id.svg" "$data/icons/hicolor/scalable/apps/$id.svg"
  install -Dm644 "$packaging/$id.png" "$data/icons/hicolor/256x256/apps/$id.png"
  install_desktop_file 644 "$packaging/$id.desktop" "$data/applications/$id.desktop"
  # Dolphin only trusts executable files here.
  install_desktop_file 755 "$extensions/dolphin/nearlane-send.desktop" "$data/kio/servicemenus/nearlane-send.desktop"
  install -Dm644 "$extensions/nautilus/nearlane_nautilus.py" "$data/nautilus-python/extensions/nearlane_nautilus.py"
  # Makes links that start with nearlane: open the app.
  if command -v update-desktop-database >/dev/null; then
    update-desktop-database "$data/applications"
  fi
  echo "Nearlane is installed. Open it from your applications."
else
  echo "Nearlane is installed. Run $bin/nearlane to use it."
fi
