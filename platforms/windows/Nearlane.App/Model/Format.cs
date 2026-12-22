using System.Globalization;
using System.Text;

namespace Nearlane.App;

/// Turns what the engine tells into words.
public static class Format
{
    static readonly string[] Units = ["B", "KB", "MB", "GB", "TB", "PB"];

    /// Like Explorer: three digits, and units of 1024 bytes.
    public static string Size(long bytes)
    {
        var value = (double)bytes;
        var unit = 0;
        // Below, 999.5 would round up to four digits.
        while (value >= 999.5 && unit < 5)
        {
            value /= 1024;
            unit++;
        }
        var digits = unit == 0 || value >= 99.95 ? 0 : value >= 9.995 ? 1 : 2;
        return $"{value.ToString($"F{digits}", CultureInfo.CurrentCulture)} {Units[unit]}";
    }

    /// The time, with the day unless it is today.
    public static string Time(long milliseconds)
    {
        var time = DateTimeOffset.FromUnixTimeMilliseconds(milliseconds).LocalDateTime;
        return time.ToString(time.Date == DateTime.Today ? "t" : "g", CultureInfo.CurrentCulture);
    }

    /// Minutes and seconds until then.
    public static string TimeLeft(long milliseconds)
    {
        var seconds = Math.Max(0, (milliseconds - DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() + 999) / 1000);
        return $"{seconds / 60}:{seconds % 60:00}";
    }

    /// Spaced so that it is easy to read aloud.
    public static string Code(string? code) => code is { Length: > 3 } ? $"{code[..3]} {code[3..]}" : code ?? "";

    /// Every digit on its own, for screen readers.
    public static string Digits(string? code) => string.Join(' ', (code ?? "").AsEnumerable());

    /// For notifications: Windows throws if they are long or contain what XML forbids, and others write these texts.
    public static string Brief(string text)
    {
        var brief = string.Concat(text.EnumerateRunes().Take(200)
            .Select(rune => Rune.IsControl(rune) || rune.Value is 0xFFFE or 0xFFFF ? " " : rune.ToString()));
        return brief.Length < text.Length ? brief + "…" : brief;
    }

    public static string Items(IReadOnlyList<string> items, long total) => items switch
    {
        [] => Words.Items(total),
        [var name] => name,
        [var name, ..] => Words.ItemsMore(items.Count - 1, name),
    };

    public static string Title(this Approval approval) => approval.Kind switch
    {
        ApprovalKind.Files => Words.ApprovalFiles(approval.EntriesTotal, approval.PeerName),
        ApprovalKind.Text => Words.ApprovalText(approval.PeerName),
        _ => Words.ApprovalPairing(approval.PeerName),
    };

    public static bool IsOver(this Transfer transfer) => transfer.Status is Status.Completed or Status.Failed or Status.Cancelled;

    /// Not counting transfers that wait for an absent device.
    public static bool IsRunning(this Transfer transfer) => !transfer.IsOver() && transfer.Status != Status.Queued;

    /// Between 0 and 1, or null while nobody knows.
    public static double? Progress(this Transfer transfer)
    {
        if (transfer.Status is not (Status.Transferring or Status.Finishing)) return null;
        if (transfer.BytesTotal > 0) return Math.Min(1, (double)transfer.BytesDone / transfer.BytesTotal);
        return transfer.EntriesTotal > 0 ? Math.Min(1, (double)transfer.EntriesDone / transfer.EntriesTotal) : null;
    }

    public static string Content(this Transfer transfer) =>
        transfer.Kind == TransferKind.Text ? Words.TransferMessage : Items(transfer.Items, transfer.EntriesTotal);

    public static string StatusWords(this Transfer transfer) => transfer.Status switch
    {
        Status.Queued => Words.StatusQueued,
        Status.Connecting => Words.StatusConnecting,
        Status.Waiting => Words.StatusWaiting,
        Status.Transferring => transfer.Direction == Direction.Send ? Words.StatusSending : Words.StatusReceiving,
        Status.Finishing => Words.StatusFinishing,
        Status.Completed => transfer.Direction == Direction.Send ? Words.StatusSent : Words.StatusReceived,
        Status.Failed => Words.StatusFailed,
        _ => Words.StatusCancelled,
    };

    /// Like “To iPhone · Sent · 12 MB · 09:41”.
    public static string Summary(this Transfer transfer)
    {
        var name = transfer.PeerName;
        List<string> parts = [transfer.Direction == Direction.Send ? Words.TransferTo(name) : Words.TransferFrom(name), transfer.StatusWords()];
        if (transfer.Kind == TransferKind.Files && transfer.BytesTotal > 0) parts.AddRange(ProgressWords(transfer));
        if (transfer.IsOver()) parts.Add(Time(transfer.CreatedAtMs));
        return string.Join(" · ", parts);
    }

    /// Like “12 MB of 80 MB · 9 MB/s · 7 seconds left”.
    static IEnumerable<string> ProgressWords(Transfer transfer)
    {
        if (transfer.Status != Status.Transferring)
        {
            yield return Size(transfer.BytesTotal);
            yield break;
        }
        yield return Words.TransferProgress(Size(transfer.BytesDone), Size(transfer.BytesTotal));
        if (transfer.BytesPerSec <= 0) yield break;
        yield return Words.TransferRate(Size(transfer.BytesPerSec));
        var seconds = Math.Max(1, (transfer.BytesTotal - transfer.BytesDone) / transfer.BytesPerSec);
        yield return seconds < 60 ? Words.TransferSecondsLeft(seconds)
            : seconds < 3600 ? Words.TransferMinutesLeft(seconds / 60)
            : Words.TransferHoursLeft(seconds / 3600);
    }

    /// What went wrong, wholly or in part, or could be wrong.
    public static string Remarks(this Transfer transfer)
    {
        List<string> remarks = [];
        if (transfer is { Direction: Direction.Send, Status: Status.Waiting, Trusted: false, Code: null or "" }) remarks.Add(Words.ApprovalNoCode);
        if (transfer.Error is { } error) remarks.Add(error.Explanation);
        if (transfer.Skipped > 0) remarks.Add(Words.TransferSkipped(transfer.Skipped));
        if (transfer.Rejected > 0) remarks.Add(Words.TransferRejected(transfer.Rejected));
        return string.Join('\n', remarks);
    }

    /// Set if the message is nothing but a link that is safe to open.
    public static Uri? Link(string? text) =>
        text?.Trim() is { } link && !link.Any(char.IsWhiteSpace)
        && Uri.TryCreate(link, UriKind.Absolute, out var uri) && uri.Scheme is "http" or "https" && uri.Host != "" ? uri : null;
}
