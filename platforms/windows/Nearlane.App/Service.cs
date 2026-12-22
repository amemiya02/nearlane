using System.Collections.Concurrent;
using System.ComponentModel;
using System.Diagnostics;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;
using Windows.Win32;
using Windows.Win32.Foundation;
using Windows.Win32.System.Console;

namespace Nearlane.App;

/// The background service `nearlaned`, which keeps receiving while the window is closed.
/// Starts the one that comes with the app, and replaces one from another version.
public sealed class Service(string version) : IEngine
{
    const string Prefix = @"\\.\pipe\";

    /// The same place as in crates/nearlane-ipc/src/endpoint.rs.
    static readonly string Pipe = Environment.GetEnvironmentVariable("NEARLANE_IPC_SOCK") is { Length: > 0 } path
        ? path
        : $"{Prefix}nearlane-{Environment.GetEnvironmentVariable("USERNAME") ?? "default"}";

    /// How long the engine may take to end, because files that have arrived still move to their place.
    /// See `shutdown` in crates/nearlane-core/src/engine.rs.
    static readonly TimeSpan Patience = TimeSpan.FromSeconds(70);

    static readonly Lock ending = new();
    Process? started;
    readonly ConcurrentQueue<string> said = [];
    string? LastWords => said.IsEmpty ? null : string.Join('\n', said);

    public async Task<ReadOnlyMemory<byte>> Exchange(byte[] request, CancellationToken cancel)
    {
        try
        {
            await using var pipe = await Connect(cancel).ConfigureAwait(false);
            return await pipe.ExchangeLine(request, cancel).ConfigureAwait(false);
        }
        catch (IOException e)
        {
            throw new EngineException("not_running", e.Message);
        }
    }

    public async Task Prepare(CancellationToken cancel)
    {
        using var patience = CancellationTokenSource.CreateLinkedTokenSource(cancel);
        patience.CancelAfter(TimeSpan.FromSeconds(5));
        try
        {
            if (await this.Version(patience.Token) == version) return;
        }
        catch (EngineException e) when (e.Error.Code == "not_running")
        {
            await Start(cancel);
            return;
        }
        catch (EngineException e) when (e.Error.Code != "already_running") { }
        catch (OperationCanceledException) when (!cancel.IsCancellationRequested) { }
        // It speaks another language or belongs to another version.
        if (await Owner(cancel) is { } other) await Task.Run(() => End(other), cancel);
        await Start(cancel);
    }

    /// Ends the service if this app started it.
    public void Stop()
    {
        if (started is not null) End(started);
    }

    static bool Listens => PInvoke.WaitNamedPipe(Pipe, 1) || Marshal.GetLastPInvokeError() != (int)WIN32_ERROR.ERROR_FILE_NOT_FOUND;

    static async Task<NamedPipeClientStream> Connect(CancellationToken cancel)
    {
        // .NET would go on looking for a pipe that nobody has opened.
        if (!Listens) throw new EngineException("not_running", "nobody listens");
        // Any user of this computer could open a pipe with this name first.
        var pipe = new NamedPipeClientStream(
            ".", Pipe.Replace(Prefix, ""), PipeDirection.InOut, PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
        try
        {
            await pipe.ConnectAsync(2000, cancel).ConfigureAwait(false);
            return pipe;
        }
        catch (Exception e)
        {
            await pipe.DisposeAsync().ConfigureAwait(false);
            throw e switch
            {
                UnauthorizedAccessException => new EngineException("already_running", e.Message),
                TimeoutException => new EngineException("not_running", e.Message),
                _ => e,
            };
        }
    }

    /// The process that listens, if any.
    static async Task<Process?> Owner(CancellationToken cancel)
    {
        try
        {
            await using var pipe = await Connect(cancel);
            return PInvoke.GetNamedPipeServerProcessId(pipe.SafePipeHandle, out var id) ? Process.GetProcessById((int)id) : null;
        }
        catch (Exception e) when (e is EngineException or IOException or ArgumentException)
        {
            return null;
        }
    }

    async Task Start(CancellationToken cancel)
    {
        cancel.ThrowIfCancellationRequested();
        said.Clear();
        var process = new Process
        {
            StartInfo = new(Path.Combine(AppContext.BaseDirectory, "nearlaned.exe"))
            {
                CreateNoWindow = true,
                RedirectStandardError = true,
                StandardErrorEncoding = Encoding.UTF8,
                Environment = { ["NO_COLOR"] = "1" },
            },
        };
        process.ErrorDataReceived += (sender, e) =>
        {
            if (!string.IsNullOrWhiteSpace(e.Data)) said.Enqueue(e.Data);
            if (said.Count > 5) said.TryDequeue(out _);
        };
        try
        {
            process.Start();
        }
        catch (Win32Exception e)
        {
            throw new EngineException("not_running", e.Message, e.Message);
        }
        // Read as long as it runs, or it would wait for somebody to read.
        process.BeginErrorReadLine();
        started = process;
        var ended = process.WaitForExitAsync(cancel);
        for (var tries = 0; tries < 100 && !Listens && !ended.IsCompleted; tries++) await Task.Delay(50, cancel);
        try
        {
            // It answers once it is ready, for which the one before it has to end.
            await this.Version(cancel);
        }
        catch (EngineException e)
        {
            // Its last words say why it ends.
            await Task.WhenAny(ended, Task.Delay(TimeSpan.FromSeconds(1), cancel));
            throw new EngineException("not_running", e.Message, LastWords);
        }
    }

    /// Asks a service to stop like Ctrl+C does, so that it can say goodbye to other devices.
    static void End(Process process)
    {
        // The app can only belong to one console at a time.
        using var turn = ending.EnterScope();
        try
        {
            if (PInvoke.AttachConsole((uint)process.Id))
            {
                // This app belongs to the console now and would stop too.
                PInvoke.SetConsoleCtrlHandler(null, true);
                PInvoke.GenerateConsoleCtrlEvent(PInvoke.CTRL_C_EVENT, 0);
                process.WaitForExit(Patience);
                PInvoke.FreeConsole();
                PInvoke.SetConsoleCtrlHandler(null, false);
            }
            if (!process.HasExited) process.Kill();
            process.WaitForExit(TimeSpan.FromSeconds(1));
        }
        catch (Exception e) when (e is Win32Exception or InvalidOperationException)
        {
            // It is gone already, or belongs to somebody else.
        }
    }
}
