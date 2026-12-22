using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32;
using Microsoft.Windows.Storage.Pickers;
using Windows.ApplicationModel.DataTransfer;
using Windows.Graphics.Imaging;
using Windows.Storage.Streams;
using Windows.System;
using Windows.Win32;

namespace Nearlane.App;

/// What the interface needs from Windows.
public static class Shell
{
    // MARK: Opening things

    public static async void Open(Uri link) => await Launcher.LaunchUriAsync(link);

    public static async void OpenNetworkSettings() => await Launcher.LaunchUriAsync(new("ms-settings:network"));

    public static void OpenFolder(string path)
    {
        try
        {
            Directory.CreateDirectory(path);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // It may be on a drive that is gone.
            App.Model.Failure = Words.ErrorStorageFailed;
            return;
        }
        Start(path);
    }

    /// Opens a received file with its usual program. Windows warns first if it is a program itself.
    public static void OpenFile(string path) => Start(path);

    static void Start(string path)
    {
        try
        {
            Process.Start(new ProcessStartInfo(path) { UseShellExecute = true })?.Dispose();
        }
        catch (Exception e) when (e is System.ComponentModel.Win32Exception or FileNotFoundException)
        {
            // Nothing opens it, it is gone, or the user thought better of it. Explorer says so itself.
        }
    }

    /// Selects a file in Explorer.
    public static unsafe void Reveal(string path)
    {
        var item = PInvoke.ILCreateFromPath(path);
        if (item is null)
        {
            // It was moved or deleted.
            if (Path.GetDirectoryName(path) is { } folder && Directory.Exists(folder)) Start(folder);
            return;
        }
        PInvoke.SHOpenFolderAndSelectItems(item, 0, null, 0);
        PInvoke.ILFree(item);
    }

    // MARK: Choosing files

    public static async Task<IReadOnlyList<string>> PickFiles() =>
        [.. (await new FileOpenPicker(App.Window.AppWindow.Id).PickMultipleFilesAsync()).Select(file => file.Path)];

    public static async Task<string?> PickFolder() =>
        (await new FolderPicker(App.Window.AppWindow.Id).PickSingleFolderAsync())?.Path;

    /// Where to save the report for developers.
    public static async Task<string?> PickReport()
    {
        var picker = new FileSavePicker(App.Window.AppWindow.Id) { SuggestedFileName = "nearlane-report" };
        picker.FileTypeChoices.Add("JSON", [".json"]);
        return (await picker.PickSaveFileAsync())?.Path;
    }

    // MARK: The clipboard

    public static bool Copy(string text)
    {
        var package = new DataPackage();
        package.SetText(text);
        try
        {
            Clipboard.SetContent(package);
            // Keeps it after the app has quit.
            Clipboard.Flush();
            return true;
        }
        catch (COMException)
        {
            // Another program is using the clipboard.
            return false;
        }
    }

    /// Whether pasting is up to the text box. Files come with their names as text.
    public static bool ClipboardHasText
    {
        get
        {
            try
            {
                var content = Clipboard.GetContent();
                return content.Contains(StandardDataFormats.Text) && !content.Contains(StandardDataFormats.StorageItems);
            }
            catch (COMException)
            {
                // Another program is using it. `Paste` says so.
                return false;
            }
        }
    }

    /// Adds files, text or a picture.
    public static async Task Paste(AppModel model)
    {
        try
        {
            var content = Clipboard.GetContent();
            if (content.Contains(StandardDataFormats.StorageItems)) model.Add(await Files(content));
            else if (content.Contains(StandardDataFormats.Text)) model.Draft.Add(await content.GetTextAsync());
            else if (content.Contains(StandardDataFormats.Bitmap)) model.Add([await Save(await content.GetBitmapAsync())]);
        }
        catch (Exception e) when (e is COMException or IOException or UnauthorizedAccessException)
        {
            // Another program is using the clipboard, or closed before it delivered.
            model.Failure = Words.ErrorSourceUnreadable;
        }
    }

    /// Files and folders. An empty path stands for something that is not on the disk or cannot be read.
    public static async Task<IReadOnlyList<string>> Files(DataPackageView data)
    {
        try
        {
            return [.. (await data.GetStorageItemsAsync()).Select(item => item.Path)];
        }
        catch (Exception e) when (e is COMException or IOException or UnauthorizedAccessException)
        {
            return [""];
        }
    }

    static async Task<string> Save(RandomAccessStreamReference picture)
    {
        using var source = await picture.OpenReadAsync();
        using var bitmap = await (await BitmapDecoder.CreateAsync(source)).GetSoftwareBitmapAsync();
        var path = Pasted.Place();
        using var file = File.Create(path).AsRandomAccessStream();
        var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.PngEncoderId, file);
        encoder.SetSoftwareBitmap(bitmap);
        await encoder.FlushAsync();
        return path;
    }

    // MARK: Starting with the session

    const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Opens no window.
    public const string InBackground = "--background";
    static string RunCommand => $"\"{Environment.ProcessPath}\" {InBackground}";

    /// The uninstaller removes this too.
    public static bool OpensAtLogin
    {
        get
        {
            using var key = Registry.CurrentUser.OpenSubKey(RunKey);
            return key?.GetValue("Nearlane") as string == RunCommand;
        }
        set
        {
            using var key = Registry.CurrentUser.CreateSubKey(RunKey);
            if (value) key.SetValue("Nearlane", RunCommand);
            else key.DeleteValue("Nearlane", throwOnMissingValue: false);
        }
    }
}
