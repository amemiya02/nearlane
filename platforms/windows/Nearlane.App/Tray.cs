using System.Runtime.InteropServices;
using Windows.Win32;
using Windows.Win32.Foundation;
using Windows.Win32.UI.Shell;
using Windows.Win32.UI.WindowsAndMessaging;

namespace Nearlane.App;

/// The symbol next to the clock. It stays while the window is closed.
public sealed unsafe class Tray : IDisposable
{
    const uint Callback = PInvoke.WM_APP + 1;
    const uint KeySelect = PInvoke.NIN_SELECT | PInvoke.NINF_KEY;

    // Kept here, or the garbage collector would take it from Windows.
    readonly WNDPROC procedure;
    readonly uint taskbarCreated = PInvoke.RegisterWindowMessage("TaskbarCreated");
    readonly HWND window;
    readonly HICON icon;
    readonly Action quit;

    public Tray(Action quit)
    {
        this.quit = quit;
        procedure = Receive;
        fixed (char* name = "NearlaneTray", file = Path.Combine(AppContext.BaseDirectory, "Assets", "Nearlane.ico"))
        {
            PInvoke.RegisterClassEx(new WNDCLASSEXW { cbSize = (uint)Marshal.SizeOf<WNDCLASSEXW>(), lpfnWndProc = procedure, lpszClassName = name });
            window = PInvoke.CreateWindowEx(0, name, name, 0, 0, 0, 0, 0, HWND.Null, HMENU.Null, HINSTANCE.Null, null);
            var (width, height) = (PInvoke.GetSystemMetrics(SYSTEM_METRICS_INDEX.SM_CXSMICON), PInvoke.GetSystemMetrics(SYSTEM_METRICS_INDEX.SM_CYSMICON));
            icon = (HICON)PInvoke.LoadImage(HINSTANCE.Null, file, GDI_IMAGE_TYPE.IMAGE_ICON, width, height, IMAGE_FLAGS.LR_LOADFROMFILE).Value;
        }
        Add();
    }

    public void Dispose()
    {
        PInvoke.Shell_NotifyIcon(NOTIFY_ICON_MESSAGE.NIM_DELETE, Data());
        PInvoke.DestroyWindow(window);
    }

    NOTIFYICONDATAW Data() => new() { cbSize = (uint)sizeof(NOTIFYICONDATAW), hWnd = window, uID = 1 };

    void Add()
    {
        var data = Data();
        data.uFlags = NOTIFY_ICON_DATA_FLAGS.NIF_ICON | NOTIFY_ICON_DATA_FLAGS.NIF_MESSAGE | NOTIFY_ICON_DATA_FLAGS.NIF_TIP | NOTIFY_ICON_DATA_FLAGS.NIF_SHOWTIP;
        data.uCallbackMessage = Callback;
        data.hIcon = icon;
        data.szTip = Words.AppName;
        PInvoke.Shell_NotifyIcon(NOTIFY_ICON_MESSAGE.NIM_ADD, data);
        data.Anonymous.uVersion = PInvoke.NOTIFYICON_VERSION_4;
        PInvoke.Shell_NotifyIcon(NOTIFY_ICON_MESSAGE.NIM_SETVERSION, data);
    }

    LRESULT Receive(HWND receiver, uint message, WPARAM first, LPARAM second)
    {
        // Explorer has started again, and knows nothing.
        if (message == taskbarCreated) Add();
        if (message != Callback) return PInvoke.DefWindowProc(receiver, message, first, second);
        switch ((uint)(second.Value & 0xFFFF))
        {
            case PInvoke.NIN_SELECT or KeySelect:
                App.Window.BringToFront();
                break;
            case PInvoke.WM_CONTEXTMENU:
                ShowMenu((short)(first.Value & 0xFFFF), (short)(first.Value >> 16 & 0xFFFF));
                break;
        }
        return default;
    }

    void ShowMenu(int x, int y)
    {
        var model = App.Model;
        List<(string Text, Action? Action)?> items =
        [
            (model.Problem?.Text ?? (model.IsRunning ? Words.NotifyReady : Words.AppName), null),
            .. model.Approvals.Select(row => ((string, Action?)?)(row.Title, App.Window.BringToFront)),
            null,
            (Words.ActionOpen, App.Window.BringToFront),
            (Words.ActionShowReceived, App.Window.ShowReceived),
            (Words.Settings, () =>
            {
                App.Window.BringToFront();
                App.Window.ShowSettings();
            }),
            null,
            (Words.ActionQuit, quit),
        ];
        var menu = PInvoke.CreatePopupMenu();
        for (var index = 0; index < items.Count; index++)
        {
            var flags = items[index] switch
            {
                null => MENU_ITEM_FLAGS.MF_SEPARATOR,
                { Action: null } => MENU_ITEM_FLAGS.MF_GRAYED,
                _ => MENU_ITEM_FLAGS.MF_STRING,
            };
            // Names of devices may contain what marks a shortcut.
            fixed (char* text = items[index]?.Text.Replace("&", "&&")) PInvoke.AppendMenu(menu, flags, (nuint)index + 1, text);
        }
        // Without this, the menu stays open when the user clicks elsewhere.
        PInvoke.SetForegroundWindow(window);
        var chosen = PInvoke.TrackPopupMenuEx(menu, (uint)(TRACK_POPUP_MENU_FLAGS.TPM_RETURNCMD | TRACK_POPUP_MENU_FLAGS.TPM_NONOTIFY), x, y, window, null);
        PInvoke.DestroyMenu(menu);
        if (chosen != 0) items[chosen.Value - 1]?.Action?.Invoke();
    }
}
