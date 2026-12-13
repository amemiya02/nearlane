// Nearlane Windows 11 Top-Level IExplorerCommand COM Shell Extension (C++23) (§4.1, §7.2, §8.2)
// Hard constraint (§4.1 & §8.2): ZERO blocking I/O inside Explorer process;
// menu display overhead MUST stay <= 10 ms; Invoke hands selected paths off asynchronously and returns immediately.

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shobjidl_core.h>
#include <shlwapi.h>
#include <atomic>
#include <string>
#include <vector>

class NearlaneExplorerCommand final : public IExplorerCommand {
    std::atomic<ULONG> m_ref{ 1 };

public:
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override {
        static const QITAB qit[] = {
            QITABENT(NearlaneExplorerCommand, IExplorerCommand),
            { nullptr, 0 },
        };
        return QISearch(this, qit, riid, ppv);
    }

    ULONG STDMETHODCALLTYPE AddRef() override { return ++m_ref; }
    ULONG STDMETHODCALLTYPE Release() override {
        ULONG r = --m_ref;
        if (r == 0) delete this;
        return r;
    }

    HRESULT STDMETHODCALLTYPE GetTitle(IShellItemArray*, PWSTR* ppszName) override {
        return SHStrDupW(L"Send with Nearlane", ppszName);
    }

    HRESULT STDMETHODCALLTYPE GetIcon(IShellItemArray*, PWSTR* ppszIcon) override {
        return SHStrDupW(L"Nearlane.App.exe,-101", ppszIcon);
    }

    HRESULT STDMETHODCALLTYPE GetToolTip(IShellItemArray*, PWSTR* ppszInfotip) override {
        return SHStrDupW(L"Send selected files directly via Nearlane", ppszInfotip);
    }

    HRESULT STDMETHODCALLTYPE GetCanonicalName(GUID* pguidCommandName) override {
        // Deterministic UUID for Nearlane Explorer Command
        *pguidCommandName = { 0x6f43d41a, 0x8a91, 0x4b12, { 0x9c, 0x31, 0x7e, 0x20, 0x45, 0xa8, 0x11, 0x01 } };
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetState(IShellItemArray* psiItemArray, BOOL, EXPCMDSTATE* pCmdState) override {
        DWORD count = 0;
        if (psiItemArray && SUCCEEDED(psiItemArray->GetCount(&count)) && count > 0) {
            *pCmdState = ECS_ENABLED;
        } else {
            *pCmdState = ECS_HIDDEN;
        }
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE Invoke(IShellItemArray* psiItemArray, IBindCtx*) override {
        if (!psiItemArray) return S_OK;
        DWORD count = 0;
        if (FAILED(psiItemArray->GetCount(&count)) || count == 0) return S_OK;

        std::wstring cmdLine = L"nearlane.exe send";
        for (DWORD i = 0; i < count; ++i) {
            IShellItem* item = nullptr;
            if (SUCCEEDED(psiItemArray->GetItemAt(i, &item))) {
                PWSTR path = nullptr;
                if (SUCCEEDED(item->GetDisplayName(SIGDN_FILESYSPATH, &path))) {
                    cmdLine += L" \"";
                    cmdLine += path;
                    cmdLine += L"\"";
                    CoTaskMemFree(path);
                }
                item->Release();
            }
        }

        // Non-blocking process handoff — never wait for IPC or transfer inside explorer.exe (§4.1)
        STARTUPINFOW si{ sizeof(STARTUPINFOW) };
        PROCESS_INFORMATION pi{};
        if (CreateProcessW(nullptr, cmdLine.data(), nullptr, nullptr, FALSE,
                           DETACHED_PROCESS | CREATE_NO_WINDOW, nullptr, nullptr, &si, &pi)) {
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
        }
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetFlags(EXPCMDFLAGS* pFlags) override {
        *pFlags = ECF_DEFAULT;
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE EnumSubCommands(IEnumExplorerCommand** ppEnum) override {
        *ppEnum = nullptr;
        return E_NOTIMPL;
    }
};
