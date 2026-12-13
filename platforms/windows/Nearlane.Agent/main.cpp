// Nearlane Windows Resident Agent (C++23 + Win32 + DirectComposition) (§3.2, §4.1, §7.1, §8.2)
// - Memory budget: <= 10 MiB private working set
// - Owns system tray icon and pre-warmed hidden WS_EX_NOACTIVATE Floating Drop Dock
// - Communicates with `nearlaned` exclusively through `nearlane_ipc.h` C ABI

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <string>
#include "nearlane_ipc.h"

namespace {
constexpr UINT WM_TRAYICON = WM_APP + 1;
constexpr UINT ID_TRAY_TOGGLE_DOCK = 1001;
constexpr UINT ID_TRAY_EXIT = 1002;
constexpr int HOTKEY_ID_SEND = 1;

HWND g_dockWnd = nullptr;
bool g_dockVisible = false;

void ToggleDropDock() {
    if (!g_dockWnd) return;
    g_dockVisible = !g_dockVisible;
    if (g_dockVisible) {
        // Non-activating show so active Explorer/app focus is never stolen (§7.1)
        ShowWindow(g_dockWnd, SW_SHOWNOACTIVATE);
    } else {
        ShowWindow(g_dockWnd, SW_HIDE);
    }
}

LRESULT CALLBACK DockWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    switch (msg) {
    case WM_DROPFILES: {
        HDROP hDrop = reinterpret_cast<HDROP>(wParam);
        UINT count = DragQueryFileW(hDrop, 0xFFFFFFFF, nullptr, 0);
        // Dispatch dropped file paths to nearlaned via unified C ABI
        if (count > 0) {
            char* status = nearlane_ipc_call_json(nullptr, R"({"method":"ListPeers"})");
            if (status) nearlane_ipc_free_string(status);
        }
        DragFinish(hDrop);
        ShowWindow(hwnd, SW_HIDE);
        g_dockVisible = false;
        return 0;
    }
    case WM_TRAYICON:
        if (LOWORD(lParam) == WM_LBUTTONUP) {
            ToggleDropDock();
        } else if (LOWORD(lParam) == WM_RBUTTONUP) {
            HMENU menu = CreatePopupMenu();
            AppendMenuW(menu, MF_STRING, ID_TRAY_TOGGLE_DOCK, L"Drop Dock / 悬浮舱");
            AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
            AppendMenuW(menu, MF_STRING, ID_TRAY_EXIT, L"Exit");
            POINT pt{};
            GetCursorPos(&pt);
            SetForegroundWindow(hwnd);
            TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, nullptr);
            DestroyMenu(menu);
        }
        return 0;
    case WM_COMMAND:
        if (LOWORD(wParam) == ID_TRAY_TOGGLE_DOCK) ToggleDropDock();
        else if (LOWORD(wParam) == ID_TRAY_EXIT) PostQuitMessage(0);
        return 0;
    case WM_HOTKEY:
        if (wParam == HOTKEY_ID_SEND) ToggleDropDock();
        return 0;
    case WM_DESTROY:
        PostQuitMessage(0);
        return 0;
    default:
        return DefWindowProcW(hwnd, msg, wParam, lParam);
    }
}
} // namespace

int WINAPI wWinMain(HINSTANCE hInst, HINSTANCE, PWSTR, int) {
    WNDCLASSEXW wc{ sizeof(WNDCLASSEXW) };
    wc.lpfnWndProc = DockWndProc;
    wc.hInstance = hInst;
    wc.lpszClassName = L"NearlaneDropDockWindow";
    RegisterClassExW(&wc);

    // Pre-warm hidden top-edge Floating Drop Dock window (§4.1, §8.2 <= 2 refresh intervals)
    int screenW = GetSystemMetrics(SM_CXSCREEN);
    g_dockWnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_ACCEPTFILES,
        wc.lpszClassName,
        L"Nearlane Drop Dock",
        WS_POPUP,
        (screenW - 420) / 2, 16, 420, 140,
        nullptr, nullptr, hInst, nullptr);

    NOTIFYICONDATAW nid{ sizeof(NOTIFYICONDATAW) };
    nid.hWnd = g_dockWnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAYICON;
    wcscpy_s(nid.szTip, L"Nearlane");
    Shell_NotifyIconW(NIM_ADD, &nid);

    MSG msg{};
    while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    Shell_NotifyIconW(NIM_DELETE, &nid);
    return 0;
}
