using System.Text.Json.Serialization;

namespace Nearlane.App;

// What the engine tells. Mirrors crates/nearlane-core/src/api.rs, where everything is explained.

public interface IIdentified
{
    string Id { get; }
}

public sealed record Snapshot(
    ulong Revision,
    string Version,
    ThisDevice ThisDevice,
    IReadOnlyList<Device> Devices,
    IReadOnlyList<Approval> Approvals,
    IReadOnlyList<Transfer> Transfers,
    IReadOnlyList<ReceivedText> Texts,
    Pairing Pairing);

public sealed record ThisDevice(
    string Id,
    string Name,
    Discoverability Visibility,
    string ReceiveDir,
    int Port,
    Sequence<LocalAddress> Addresses,
    bool VpnActive,
    EngineError? DiscoveryError);

public sealed record LocalAddress(string Interface, string Ip);

/// Not called visibility like in the engine, which means something else in XAML.
public enum Discoverability
{
    Everyone,
    [JsonStringEnumMemberName("fleet_only")] FleetOnly,
    Stealth,
}

public sealed record Device(string Id, string Name, bool Trusted, bool Online, string? Address) : IIdentified;

public enum ApprovalKind { Files, Text, Pairing }

public sealed record Approval(
    string Id,
    ApprovalKind Kind,
    string PeerName,
    string Code,
    Sequence<string> Items,
    long EntriesTotal,
    long BytesTotal,
    bool HasExecutable,
    string? Text,
    long ExpiresAtMs) : IIdentified;

public enum Direction { Send, Receive }

public enum TransferKind { Files, Text }

public enum Status { Queued, Connecting, Waiting, Transferring, Finishing, Completed, Failed, Cancelled }

public sealed record Transfer(
    string Id,
    Direction Direction,
    TransferKind Kind,
    string PeerId,
    string PeerName,
    bool Trusted,
    Status Status,
    EngineError? Error,
    Sequence<string> Items,
    long EntriesDone,
    long EntriesTotal,
    long BytesDone,
    long BytesTotal,
    long BytesPerSec,
    long Rejected,
    long Skipped,
    Sequence<string> Saved,
    string? Code,
    bool CanRetry,
    long CreatedAtMs) : IIdentified;

public sealed record ReceivedText(string Id, string PeerName, string Text);

public sealed record Pairing(Invitation? Invitation, PairingAttempt? Attempt);

public sealed record Invitation(string Uri, long ExpiresAtMs);

public enum PairingStatus { Connecting, Comparing, Waiting, Paired, Failed }

public sealed record PairingAttempt(string PeerName, string? Code, PairingStatus Status, EngineError? Error);

public sealed record EngineError(string Code, string Detail)
{
    public string Explanation => Words.Error(Code);
}

/// A list that equals another one with the same content, so that records around it do too.
public sealed class Sequence<T> : List<T>
{
    public override bool Equals(object? other) => other is Sequence<T> list && this.SequenceEqual(list);
    public override int GetHashCode() => Count;
}

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.SnakeCaseLower, UseStringEnumConverter = true)]
[JsonSerializable(typeof(Snapshot))]
[JsonSerializable(typeof(EngineError))]
[JsonSerializable(typeof(System.Text.Json.Nodes.JsonObject))]
public sealed partial class Json : JsonSerializerContext;
