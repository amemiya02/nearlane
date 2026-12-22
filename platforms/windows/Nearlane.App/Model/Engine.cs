using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization.Metadata;

namespace Nearlane.App;

/// A way to reach the engine: the background service, or a recording of it.
public interface IEngine
{
    /// Makes sure that the engine runs. Called first, and again whenever it stops answering.
    Task Prepare(CancellationToken cancel);

    /// Passes on one request and returns the reply, both JSON.
    Task<ReadOnlyMemory<byte>> Exchange(byte[] request, CancellationToken cancel);
}

/// `output` is what the service said last, if it did not start.
public sealed class EngineException(EngineError error, string? output = null) : Exception(error.Detail)
{
    public EngineException(string code, string detail, string? output = null) : this(new EngineError(code, detail), output) { }

    public EngineError Error => error;
    public string? Output => output;
}

public static class EngineCalls
{
    /// Asks for something and reads what comes back, off the thread of the interface.
    public static Task<T> Call<T>(
        this IEngine engine, string method, JsonObject? parameters, JsonTypeInfo<T> type, CancellationToken cancel) =>
        engine.Request(method, parameters, reply => reply.Deserialize(type) ?? throw new JsonException($"{method} returned nothing"), cancel);

    /// Asks for something that returns nothing of interest.
    public static Task Send(this IEngine engine, string method, JsonObject? parameters, CancellationToken cancel) =>
        engine.Request(method, parameters, _ => true, cancel);

    /// Only this is sure to look the same in every version.
    public static Task<string?> Version(this IEngine engine, CancellationToken cancel) =>
        engine.Request("snapshot", null, reply => reply.GetProperty("version").GetString(), cancel);

    static async Task<T> Request<T>(
        this IEngine engine, string method, JsonObject? parameters, Func<JsonElement, T> read, CancellationToken cancel)
    {
        var request = new JsonObject { ["method"] = method };
        if (parameters is not null) request["params"] = parameters;
        var line = JsonSerializer.SerializeToUtf8Bytes(request, Json.Default.JsonObject);
        var bytes = await engine.Exchange(line, cancel).ConfigureAwait(false);
        try
        {
            using var reply = JsonDocument.Parse(bytes);
            if (reply.RootElement.TryGetProperty("error", out var error))
                throw new EngineException(error.Deserialize(Json.Default.EngineError)!);
            return read(reply.RootElement.GetProperty("ok"));
        }
        catch (Exception e) when (e is JsonException or KeyNotFoundException or InvalidOperationException)
        {
            throw new EngineException("internal", e.Message);
        }
    }

    /// Speaks with the service: one line of JSON there, one back.
    public static async Task<ReadOnlyMemory<byte>> ExchangeLine(this Stream stream, byte[] request, CancellationToken cancel)
    {
        await stream.WriteAsync((byte[])[.. request, (byte)'\n'], cancel).ConfigureAwait(false);
        await stream.FlushAsync(cancel).ConfigureAwait(false);
        var reply = new MemoryStream();
        var buffer = new byte[64 * 1024];
        while (true)
        {
            var count = await stream.ReadAsync(buffer, cancel).ConfigureAwait(false);
            // Versions up to 0.1.4 spoke another language and hang up.
            if (count == 0) throw new EngineException("version_mismatch", "the service hung up");
            reply.Write(buffer, 0, count);
            if (buffer[count - 1] == '\n') return reply.GetBuffer().AsMemory(0, (int)reply.Length);
        }
    }
}
