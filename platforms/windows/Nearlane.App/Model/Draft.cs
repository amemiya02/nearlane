using System.Collections.ObjectModel;
using System.ComponentModel;

namespace Nearlane.App;

/// What the user is about to send.
public sealed class Draft : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;

    public ObservableCollection<DraftFile> Files { get; } = [];
    public string Message { get; set { if (field != value) { field = value; Changed(); } } } = "";
    public bool HasFiles => Files.Count > 0;
    public bool CanSend => HasFiles || Message.Trim() != "";

    public Draft() => Files.CollectionChanged += (_, _) => Changed();

    void Changed() => PropertyChanged?.Invoke(this, new(string.Empty));

    public void Add(IEnumerable<string> paths)
    {
        foreach (var path in paths)
        {
            var file = new DraftFile(Path.TrimEndingDirectorySeparator(path));
            if (!Files.Contains(file)) Files.Add(file);
        }
    }

    /// Adds text on a line of its own.
    public void Add(string text)
    {
        if (text != "") Message = Message == "" ? text : $"{Message}\n{text}";
    }

    public void Clear()
    {
        Files.Clear();
        Message = "";
    }
}

public sealed record DraftFile(string Path)
{
    public string Name => System.IO.Path.GetFileName(Path) is { Length: > 0 } name ? name : Path;
    public string RemoveLabel => Words.ComposeRemove(Name);
    public string Symbol => Directory.Exists(Path) ? "\uE8B7" : "\uE8A5";
}
