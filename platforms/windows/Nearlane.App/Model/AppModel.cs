using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;

namespace Nearlane.App;

/// Everything the interface shows and does. The engine owns the truth, this follows it.
/// Belongs to one thread, the one of the interface.
public sealed class AppModel : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;

    /// Something that people should hear about while they look elsewhere.
    public event Action<News>? HasNews;

    /// Pairing goes on after the user has agreed to it, which nobody would see otherwise.
    public event Action? PairingBegan;

    readonly IEngine engine;
    readonly Dictionary<string, DeviceRow> devices = [];
    readonly Dictionary<string, ApprovalRow> approvals = [];
    readonly Dictionary<string, TransferRow> transfers = [];
    readonly PaneText mine = new(Words.DevicesMine), nearby = new(Words.DevicesNearby);
    readonly PaneHint mineNone = new(Words.DevicesMineNone), nearbyNone = new(Words.DevicesNearbyNone), nearbyHint = new(Words.DevicesNearbyHint);
    readonly PairItem pair = new();
    bool hasAgreedToPair;
    int failures;
    long answeredSince;
    TaskCompletionSource? restart;

    public AppModel(IEngine engine)
    {
        this.engine = engine;
        Footer = [new SettingsItem(this)];
        Draft.PropertyChanged += (_, _) => Announce();
    }

    /// Devices, with headings, hints and the way to add one.
    public ObservableCollection<object> Pane { get; } = [];
    /// An array, because WinUI cannot read every kind of list.
    public object[] Footer { get; }
    public ObservableCollection<ApprovalRow> Approvals { get; } = [];
    public ObservableCollection<TransferRow> Transfers { get; } = [];
    public Draft Draft { get; } = new();

    public string Version { get; private set => Set(ref field, value); } = "";
    public ThisDevice? ThisDevice { get; private set => Set(ref field, value); }
    public Pairing? Pairing { get; private set => Set(ref field, value); }
    public bool IsRunning { get; private set => Set(ref field, value); }

    /// The device that the draft goes to.
    public DeviceRow? Recipient { get; set => Set(ref field, value); }

    /// Something the user asked for that did not work.
    public string? Failure { get; set => Set(ref field, value); }

    /// What keeps devices apart, and how bad that is.
    public Problem? Problem { get; private set => Set(ref field, value); }

    public bool HasRecipient => Recipient is not null;
    public bool CanSend => Recipient is { IsGone: false } && Draft.CanSend;

    /// Without this, nearby devices would never appear, however long one waits.
    public bool CanSearch => ThisDevice is { Addresses.Count: > 0, DiscoveryError: null };
    public bool IsWelcome => IsRunning && Recipient is null;
    public bool HasNoTransfers => HasRecipient && Transfers.Count == 0;
    public bool HasTransfers => Transfers.Count > 0;
    public bool HasApprovals => Approvals.Count > 0;
    public bool HasFinished => Transfers.Any(row => row.CanDismiss);

    // MARK: Following the engine

    /// Follows the engine until cancelled.
    public async Task Follow(CancellationToken cancel)
    {
        ulong? revision = null;
        while (true)
        {
            try
            {
                if (revision is null) await engine.Prepare(cancel);
                var snapshot = revision is null
                    ? await engine.Call("snapshot", null, Json.Default.Snapshot, cancel)
                    : await engine.Call("wait", new() { ["revision"] = revision }, Json.Default.Snapshot, cancel);
                if (revision is null) answeredSince = Stopwatch.GetTimestamp();
                Show(snapshot, isFirst: revision is null && Version == "");
                revision = snapshot.Revision;
            }
            catch (OperationCanceledException) when (cancel.IsCancellationRequested)
            {
                return;
            }
            catch (Exception e)
            {
                if (IsRunning && Stopwatch.GetElapsedTime(answeredSince) > TimeSpan.FromMinutes(1)) failures = 0;
                revision = null;
                IsRunning = false;
                // What fails again and again does not get better by itself.
                var hasGivenUp = ++failures >= 3;
                Problem = new(DescribeFailure(e), IsSerious: true, hasGivenUp ? Fix.Restart : Fix.None);
                Announce();
                restart = new();
                try { await (hasGivenUp ? restart.Task.WaitAsync(cancel) : Task.Delay(TimeSpan.FromSeconds(2), cancel)); }
                catch (OperationCanceledException) { return; }
            }
        }
    }

    /// Tries again after the engine has failed too often.
    public void Restart()
    {
        failures = 0;
        restart?.TrySetResult();
    }

    /// The service speaks to developers, but its last words are all there is to go by.
    static string DescribeFailure(Exception e)
    {
        var error = Explain(e);
        var words = error.Code == "not_running" ? Words.ProblemEngine : error.Explanation;
        return e is EngineException { Output: { } output } ? $"{words}\n{output}" : words;
    }

    /// `isFirst` means that what is over has been for a while.
    public void Show(Snapshot snapshot, bool isFirst = false)
    {
        var known = Transfers.ToDictionary(row => row.Id, row => row.Value.IsOver());
        var asked = Approvals.Select(row => row.Id).ToHashSet();
        var texts = snapshot.Texts.DistinctBy(text => text.Id).ToDictionary(text => text.Id);

        IsRunning = true;
        Version = snapshot.Version;
        ThisDevice = snapshot.ThisDevice;
        Pairing = snapshot.Pairing;
        Approvals.Arrange(approvals.Update(snapshot.Approvals, value => new(value)));
        Transfers.Arrange(transfers.Update(snapshot.Transfers, value => new(value)));
        foreach (var row in Transfers) row.Text = texts.GetValueOrDefault(row.Id);
        ShowDevices(snapshot);
        Problem = FindProblem(snapshot);
        Announce();

        HasNews?.Invoke(new(
            [.. Approvals.Where(row => !asked.Contains(row.Id))],
            [.. asked.Except(snapshot.Approvals.Select(approval => approval.Id))],
            isFirst ? [] : [.. Transfers.Where(row => row.CanDismiss && !known.GetValueOrDefault(row.Id) && IsWorthTelling(row.Value))]));
        if (!hasAgreedToPair || Pairing.Attempt is null) return;
        hasAgreedToPair = false;
        PairingBegan?.Invoke();
    }

    static bool IsWorthTelling(Transfer transfer) =>
        transfer.Status == Status.Failed || transfer is { Status: Status.Completed, Direction: Direction.Receive };

    void ShowDevices(Snapshot snapshot)
    {
        // Own devices have another template, and a list chooses it only once for every row.
        foreach (var device in snapshot.Devices)
        {
            if (devices.TryGetValue(device.Id, out var known) && known.IsOwn != device.Trusted) devices.Remove(device.Id);
        }
        var rows = devices.Update(snapshot.Devices, value => new(value));
        foreach (var row in rows)
            row.Transfer = snapshot.Transfers.FirstOrDefault(transfer => transfer.PeerId == row.Id && transfer.IsRunning());
        var (own, others) = (rows.FindAll(row => row.IsOwn), rows.FindAll(row => !row.IsOwn));
        List<object> entries = [mine, .. own];
        if (own.Count == 0) entries.Add(mineNone);
        entries.Add(pair);
        if (others.Count > 0 || CanSearch) entries.Add(nearby);
        entries.AddRange(others);
        if (others.Count == 0 && CanSearch) entries.Add(own.Count == 0 ? nearbyHint : nearbyNone);
        Pane.Arrange(entries);

        // What is meant for one device must never end up on another. Only the user picks another one.
        var chosen = rows.Find(row => row.Id == Recipient?.Id) ?? rows.Find(row => row.IsOwn && IsLabelOf(Recipient?.Id, row.Id));
        if (chosen is not null) Recipient = chosen;
        else if (Recipient is { } lost && (rows.Count > 0 || Draft.CanSend)) lost.Lose();
        else
        {
            // The one that got something last.
            var recent = snapshot.Transfers.Where(transfer => transfer.Direction == Direction.Send).Select(transfer => transfer.PeerId);
            Recipient = recent.Select(devices.GetValueOrDefault).FirstOrDefault(row => row is not null) ?? rows.FirstOrDefault();
        }
    }

    /// Until it is paired, a device goes by a label with the first digits of its id, like “nl-0123ABCD (2)”.
    static bool IsLabelOf(string? label, string id) =>
        label is not null && label.StartsWith("nl-") && label[3..].Split(' ')[0] is { Length: 8 } digits
        && digits.All(char.IsAsciiHexDigit) && id.StartsWith(digits, StringComparison.OrdinalIgnoreCase);

    static Problem? FindProblem(Snapshot snapshot)
    {
        var device = snapshot.ThisDevice;
        if (device.Addresses.Count == 0) return new(Words.ProblemNetwork, IsSerious: false, Fix.Network);
        if (device.DiscoveryError is { } error) return new(error.Explanation, IsSerious: false, error.Code == "not_permitted" ? Fix.Network : Fix.None);
        // A VPN does no harm as long as devices are found.
        return device.VpnActive && !snapshot.Devices.Any(other => other.Online) ? new(Words.ProblemVpn, IsSerious: false, Fix.None) : null;
    }

    static EngineError Explain(Exception e) => e is EngineException { Error: var error } ? error : new("internal", e.Message);

    // MARK: Actions

    /// Takes what other programs hand over: files, folders, and invitations. Returns the invitation. Joining
    /// it takes a click, because any page can have links.
    public string? Open(IReadOnlyList<string> arguments)
    {
        if (arguments.FirstOrDefault(IsInvitation) is { } link) return link;
        Add(arguments);
        return null;
    }

    public void Add(IReadOnlyList<string> paths) => Draft.Add(Readable(paths));

    /// Leaves out what cannot be sent, and says so. Some programs offer files that are nowhere on the disk.
    public IReadOnlyList<string> Readable(IReadOnlyList<string> paths)
    {
        List<string> readable = [.. paths.Where(path => Path.IsPathFullyQualified(path) && Path.Exists(path))];
        if (readable.Count < paths.Count) Failure = Words.ErrorSourceUnreadable;
        return readable;
    }

    public static bool IsInvitation(string text) => text.StartsWith("nearlane:", StringComparison.OrdinalIgnoreCase);

    /// Asks the engine for something and shows the reason if it does not work. Never throws.
    public async Task<bool> Ask(string method, JsonObject? parameters = null)
    {
        try
        {
            await engine.Send(method, parameters, CancellationToken.None);
            return true;
        }
        catch (Exception e)
        {
            Failure = Explain(e).Explanation;
            return false;
        }
    }

    /// Sends the draft. What could not even be started goes back into the draft.
    public Task SendDraft()
    {
        if (Recipient is not { } device || !CanSend) return Task.CompletedTask;
        var files = Draft.Files.Select(file => file.Path).ToList();
        // Text boxes end lines with a lone \r, which other systems do not take for an end.
        var message = Draft.Message.Trim().Replace("\r\n", "\n").Replace('\r', '\n');
        Draft.Clear();
        return Send(device, files, message);
    }

    public async Task Send(DeviceRow device, IReadOnlyList<string> files, string message = "")
    {
        if (files.Count > 0)
        {
            var paths = new JsonArray([.. files.Select(file => (JsonNode)file)]);
            if (!await Ask("send", new() { ["to"] = device.Id, ["paths"] = paths })) Draft.Add(files);
        }
        if (message != "" && !await Ask("send_text", new() { ["to"] = device.Id, ["text"] = message }))
        {
            var newer = Draft.Message;
            Draft.Message = message;
            Draft.Add(newer);
        }
    }

    public async Task Answer(string approval, bool accept, bool block = false)
    {
        if (accept && approvals.GetValueOrDefault(approval)?.Value.Kind == ApprovalKind.Pairing)
        {
            await EndFinishedPairing();
            hasAgreedToPair = true;
        }
        if (!await Ask("answer", new() { ["id"] = approval, ["accept"] = accept, ["block"] = block })) hasAgreedToPair = false;
    }

    public Task Cancel(TransferRow row) => Ask("cancel_transfer", new() { ["id"] = row.Id });
    public Task Retry(TransferRow row) => Ask("retry_transfer", new() { ["id"] = row.Id });
    public Task Dismiss(TransferRow row) => Ask("dismiss_transfer", new() { ["id"] = row.Id });
    public Task ClearFinished() => Ask("clear_transfers");
    public Task RemoveDevice(DeviceRow row) => Ask("remove_device", new() { ["id"] = row.Id });

    public Task<bool> ShowInvitation() => Ask("pair_open");
    public Task ConfirmPairing() => Ask("pair_confirm");

    public async Task EndPairing()
    {
        // The engine tells only a moment later.
        if (await Ask("pair_cancel")) Pairing = null;
    }

    /// The engine keeps the outcome until then, and it would look like that of what comes next.
    public Task EndFinishedPairing() =>
        Pairing?.Attempt?.Status is PairingStatus.Paired or PairingStatus.Failed ? EndPairing() : Task.CompletedTask;

    /// `to` is a link from another device, its address, or the id of one nearby.
    public Task<bool> Pair(string to) =>
        IsInvitation(to) ? Ask("pair_join", new() { ["uri"] = to }) : Ask("pair_request", new() { ["to"] = to });

    public Task<bool> SetName(string name) => Ask("set_name", new() { ["name"] = name });
    public Task SetReceiveDir(string path) => Ask("set_receive_dir", new() { ["path"] = path });
    public Task<bool> ExportReport(string path) => Ask("export_diagnostics", new() { ["path"] = path });

    public Task<bool> SetVisibility(Discoverability visibility) =>
        Ask("set_visibility", new() { ["visibility"] = visibility == Discoverability.FleetOnly ? "fleet_only" : visibility.ToString().ToLowerInvariant() });

    // MARK: Telling the interface

    void Set<T>(ref T field, T value, [CallerMemberName] string name = "")
    {
        if (EqualityComparer<T>.Default.Equals(field, value)) return;
        field = value;
        PropertyChanged?.Invoke(this, new(name));
        if (name == nameof(Recipient)) Announce();
    }

    /// Tells about properties that follow from others.
    void Announce()
    {
        foreach (var name in (string[])[nameof(HasRecipient), nameof(CanSend), nameof(CanSearch), nameof(IsWelcome), nameof(HasNoTransfers), nameof(HasTransfers), nameof(HasApprovals), nameof(HasFinished)])
            PropertyChanged?.Invoke(this, new(name));
    }
}

public sealed record Problem(string Text, bool IsSerious, Fix Fix);

/// What the user can do about a problem: look at the network settings, or start the service again.
public enum Fix { None, Network, Restart }

/// Questions, the ids of questions that are settled, and transfers that ended.
public sealed record News(IReadOnlyList<ApprovalRow> Questions, IReadOnlyList<string> Settled, IReadOnlyList<TransferRow> Ended);
