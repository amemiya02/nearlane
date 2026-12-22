using System.Collections.ObjectModel;
using System.ComponentModel;

namespace Nearlane.App;

/// One line of a list. It stays the same object while its value changes, so that lists neither
/// flicker nor lose the focus.
public abstract class Row<T>(T value) : INotifyPropertyChanged where T : class
{
    public event PropertyChangedEventHandler? PropertyChanged;

    public T Value { get; private set; } = value;

    protected void Changed() => PropertyChanged?.Invoke(this, new(string.Empty));

    public void Update(T value)
    {
        if (Value.Equals(value)) return;
        Value = value;
        Changed();
    }
}

public sealed class DeviceRow(Device device) : Row<Device>(device)
{
    Transfer? transfer;

    /// Nobody knows it any more. It is only here because the draft is for it.
    public bool IsGone { get; private set; }

    public void Lose()
    {
        if (IsGone) return;
        IsGone = true;
        transfer = null;
        Changed();
    }

    /// The transfer to show next to the device.
    public Transfer? Transfer
    {
        get => transfer;
        set
        {
            if (Equals(transfer, value)) return;
            transfer = value;
            Changed();
        }
    }

    public string Id => Value.Id;
    public string Name => Value.Name;
    public bool IsOwn => Value.Trusted;
    public bool IsOnline => Value.Online && !IsGone;
    public string OfflineHint => IsGone ? Words.ErrorNotFound : Value.Online ? "" : Words.DeviceOfflineHint(Name);
    public string To => Words.ComposeTo(Name);
    public double Opacity => IsOnline ? 1 : 0.45;
    public bool IsBusy => transfer is not null;
    public bool IsIdleOffline => !IsBusy && !Value.Online;
    public bool IsUncertain => transfer is not null && transfer.Progress() is null;
    public double Progress => transfer?.Progress() ?? 0;

    /// For screen readers.
    public string Spoken =>
        string.Join(", ", Name, transfer?.StatusWords() ?? (Value.Online ? Words.DeviceOnline : Words.DeviceOffline));

    /// Devices do not say what they are, but their names often do. A symbol of Segoe Fluent Icons.
    public string Symbol => Kinds.FirstOrDefault(kind => Name.Contains(kind.Name, StringComparison.OrdinalIgnoreCase)).Symbol ?? "\uE975";

    static readonly (string Name, string Symbol)[] Kinds =
    [
        ("iphone", Phone), ("ipad", Tablet), ("macbook", Laptop), ("laptop", Laptop), ("thinkpad", Laptop), ("surface", Laptop),
        ("tablet", Tablet), ("pixel", Phone), ("galaxy", Phone), ("phone", Phone), ("mac", Desktop), ("desktop", Desktop), ("pc", Desktop),
    ];

    const string Phone = "\uE8EA", Tablet = "\uE70A", Laptop = "\uE7F8", Desktop = "\uE977";
}

public sealed class ApprovalRow(Approval approval) : Row<Approval>(approval)
{
    public string Id => Value.Id;
    public string Title => Value.Title();
    public string Code => Format.Code(Value.Code);
    public string SpokenCode => Format.Digits(Value.Code);
    /// Without one, the other device is old, or somebody in between pretends so.
    public bool HasCode => Value.Code != "";

    /// What to consider before accepting, for a notification.
    public string Advice =>
        (HasExecutable ? $"{Words.ApprovalPrograms}\n" : "") + (HasCode ? $"{Words.ApprovalCode} {Code}" : Words.ApprovalNoCode);

    public bool HasExecutable => Value.HasExecutable;
    public string TimeLeft => Format.TimeLeft(Value.ExpiresAtMs);

    public string Details => Value.Kind switch
    {
        ApprovalKind.Files => Format.Items(Value.Items, Value.EntriesTotal),
        ApprovalKind.Text => Value.Text ?? "",
        _ => Words.ApprovalPairingBody,
    };

    /// Apart from the names, so that long ones do not push it out of sight.
    public string Size => Value.Kind == ApprovalKind.Files ? Format.Size(Value.BytesTotal) : "";
    public bool IsText => Value.Kind == ApprovalKind.Text;

    public string Symbol => Value.Kind switch
    {
        ApprovalKind.Files => "\uE896",
        ApprovalKind.Text => "\uE8BD",
        _ => "\uE71B",
    };

    /// The time left passes without news from the engine.
    public void Tick() => Changed();
}

public sealed class TransferRow(Transfer transfer) : Row<Transfer>(transfer)
{
    ReceivedText? text;

    public ReceivedText? Text
    {
        get => text;
        set
        {
            if (Equals(text, value)) return;
            text = value;
            Changed();
        }
    }

    public string Id => Value.Id;
    public bool HasText => text is not null;
    public string Message => text?.Text ?? "";
    /// To show and to read out. A message may have megabytes.
    public string Preview => Message.Length > 2000 ? Message[..2000] + "…" : Message;
    public string Title => Value.Content();
    public string Summary => Value.Summary();
    public string Spoken => string.Join(", ", HasText ? Preview : Title, Summary, Remarks);
    public string StatusWords => Value.StatusWords();
    public string Remarks => Value.Remarks();
    public bool HasRemarks => Remarks != "";
    public string Compare => Value is { Status: Status.Waiting, Code: { Length: > 0 } code } ? Words.TransferCompare(Format.Code(code)) : "";
    public bool HasCompare => Compare != "";

    public bool IsRunning => Value.IsRunning();
    public bool IsUncertain => IsRunning && Value.Progress() is null;
    public double Progress => Value.Progress() ?? 0;
    public bool IsFailed => Value.Status == Status.Failed;
    public bool IsDone => Value.Status == Status.Completed;
    public bool IsIdle => Value.Status is Status.Queued or Status.Cancelled;

    public Uri? Link => Format.Link(text?.Text);
    public bool HasLink => Link is not null;
    public bool HasFiles => Value.Saved.Count > 0;
    public bool CanRetry => Value.IsOver() && Value.CanRetry;
    public bool CanCancel => !Value.IsOver();
    public bool CanDismiss => Value.IsOver();

    public string Symbol => Value.Status switch
    {
        Status.Failed => "\uE783",
        Status.Cancelled => "\uE733",
        Status.Queued => "\uE823",
        _ => Value.Direction == Direction.Send ? "\uE898" : "\uE896",
    };
}

/// Text or an action between the devices.
public sealed record PaneText(string Text);
public sealed record PaneHint(string Text);
public sealed record PairItem;
public sealed record SettingsItem(AppModel Model);

public static class Lists
{
    /// Makes a list show these rows with as few changes as possible.
    public static void Arrange<T>(this ObservableCollection<T> list, IReadOnlyList<T> wanted) where T : class
    {
        var stays = wanted.ToHashSet<T>(ReferenceEqualityComparer.Instance);
        for (var i = list.Count - 1; i >= 0; i--)
        {
            if (!stays.Contains(list[i])) list.RemoveAt(i);
        }
        for (var i = 0; i < wanted.Count; i++)
        {
            var at = i;
            while (at < list.Count && !ReferenceEquals(list[at], wanted[i])) at++;
            if (at == list.Count) list.Insert(i, wanted[i]);
            else if (at != i) list.Move(at, i);
        }
    }

    /// The rows for these values, reusing those that are there already.
    public static List<TRow> Update<T, TRow>(this Dictionary<string, TRow> rows, IReadOnlyList<T> values, Func<T, TRow> create)
        where T : class, IIdentified where TRow : Row<T>
    {
        var result = new List<TRow>(values.Count);
        foreach (var value in values)
        {
            if (rows.TryGetValue(value.Id, out var row)) row.Update(value);
            else rows[value.Id] = row = create(value);
            result.Add(row);
        }
        foreach (var id in rows.Keys.Except(values.Select(value => value.Id)).ToList()) rows.Remove(id);
        return result;
    }
}
