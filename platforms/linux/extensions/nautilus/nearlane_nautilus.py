"""Adds "Send with Nearlane" to the menu of files and folders."""

from gi.repository import GLib, GObject, Nautilus

try:
    from gi.repository.GioUnix import DesktopAppInfo
except ImportError:  # Before GLib 2.80
    from gi.repository.Gio import DesktopAppInfo

# As `share-title` in i18n/shared.
CHINESE = any(name.startswith("zh") for name in GLib.get_language_names())
LABEL = "用 Nearlane 发送" if CHINESE else "Send with Nearlane"


class NearlaneMenuProvider(GObject.GObject, Nautilus.MenuProvider):
    def get_file_items(self, files):
        uris = [file.get_uri() for file in files if file.get_uri_scheme() == "file"]
        app = DesktopAppInfo.new("app.nearlane.Nearlane.desktop")
        if not uris or app is None:
            return []
        item = Nautilus.MenuItem(name="Nearlane::Send", label=LABEL)
        item.connect("activate", lambda _: app.launch_uris(uris, None))
        return [item]
