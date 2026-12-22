#if DEBUG
using System.Text;

namespace Nearlane.App;

/// Shows a snapshot from tests/ui-states instead of a running engine, to look at every state of the
/// interface. `NEARLANE_FIXTURE` names the file, `NEARLANE_OPEN` opens "pairing" or "settings",
/// `NEARLANE_LANG` and `NEARLANE_DARK` change the language and the appearance.
public sealed class Recording(string file) : IEngine
{
    public static readonly string? Opens = Environment.GetEnvironmentVariable("NEARLANE_OPEN");

    public static Recording? Requested => Environment.GetEnvironmentVariable("NEARLANE_FIXTURE") is { Length: > 0 } file ? new(file) : null;

    public Task Prepare(CancellationToken cancel) => Task.CompletedTask;

    public async Task<ReadOnlyMemory<byte>> Exchange(byte[] request, CancellationToken cancel)
    {
        var method = Encoding.UTF8.GetString(request);
        if (method.Contains("\"wait\"")) await Task.Delay(Timeout.Infinite, cancel);
        return Encoding.UTF8.GetBytes($"{{\"ok\":{(method.Contains("\"snapshot\"") ? await File.ReadAllTextAsync(file, cancel) : "null")}}}");
    }
}
#endif
