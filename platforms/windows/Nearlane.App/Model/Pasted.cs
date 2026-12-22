namespace Nearlane.App;

/// Pictures from the clipboard, which have to become files to be sent. They stay until their transfer is
/// done, even across restarts, so that it can wait for a device or be repeated.
public static class Pasted
{
    public static string Folder { get; set; } =
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Nearlane", "Outgoing");

    /// MAX_TOP_LEVEL_NAMES in crates/nearlane-proto/src/lib.rs.
    const int MaxNames = 16;

    /// Where to put a new picture.
    public static string Place()
    {
        Directory.CreateDirectory(Folder);
        return Path.Combine(Folder, $"{DateTime.Now:yyyy-MM-dd HHmmss.fff}.png");
    }

    /// Removes what neither the draft nor a transfer needs any more.
    public static void Clean(IEnumerable<Transfer> transfers, Draft draft)
    {
        var open = transfers.Where(transfer => transfer.Direction == Direction.Send && (!transfer.IsOver() || transfer.CanRetry)).ToList();
        // Long lists of names are cut, so nobody knows what else such a transfer needs.
        if (!Directory.Exists(Folder) || open.Any(transfer => transfer.Items.Count >= MaxNames)) return;
        var needed = open.SelectMany(transfer => transfer.Items).Concat(draft.Files.Select(file => file.Name)).ToHashSet();
        foreach (var file in Directory.EnumerateFiles(Folder))
        {
            try
            {
                if (!needed.Contains(Path.GetFileName(file))) File.Delete(file);
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
        }
    }
}
