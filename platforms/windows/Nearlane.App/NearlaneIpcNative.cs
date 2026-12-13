using System.Runtime.InteropServices;

namespace Nearlane.App;

/// <summary>
/// Native AOT-safe P/Invoke bridge into the unified Rust `nearlane_ipc` C ABI (§4.4).
/// Protocol framing and postcard encoding exist in one place (Rust) only.
/// </summary>
internal static partial class NearlaneIpcNative
{
    private const string DllName = "nearlane_ipc";

    [LibraryImport(DllName, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial nint nearlane_ipc_default_endpoint();

    [LibraryImport(DllName, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial nint nearlane_ipc_call_json(string? endpointPath, string requestJson);

    [LibraryImport(DllName)]
    internal static partial void nearlane_ipc_free_string(nint ptr);

    public static string CallJson(string requestJson, string? endpointOverride = null)
    {
        nint ptr = nearlane_ipc_call_json(endpointOverride, requestJson);
        if (ptr == nint.Zero)
        {
            return """{"kind":"Error","data":{"code":500,"message":"null IPC response"}}""";
        }
        try
        {
            return Marshal.PtrToStringUTF8(ptr) ?? string.Empty;
        }
        finally
        {
            nearlane_ipc_free_string(ptr);
        }
    }
}
