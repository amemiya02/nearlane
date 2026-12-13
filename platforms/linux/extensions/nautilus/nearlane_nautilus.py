"""Nautilus File Manager Extension for Nearlane Native Linux Packages (§4.1, §7.2)."""
import subprocess
from urllib.parse import unquote, urlparse
from gi.repository import GObject, Nautilus


class NearlaneMenuProvider(GObject.GObject, Nautilus.MenuProvider):
    def get_file_items(self, files):
        paths = []
        for f in files:
            uri = f.get_uri()
            if uri.startswith("file://"):
                paths.append(unquote(urlparse(uri).path))
        if not paths:
            return []

        item = Nautilus.MenuItem(
            name="Nearlane::Send",
            label="Send with Nearlane / 使用 Nearlane 发送",
            tip="Send selected files via Nearlane",
        )
        item.connect("activate", self._on_send, paths)
        return [item]

    def _on_send(self, _menu, paths):
        subprocess.Popen(["nearlane-linux", "--send", *paths])
