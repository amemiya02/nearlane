using System.Text;
using System.Text.Json;
using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.ApplicationModel.DataTransfer;
using Windows.Graphics.Imaging;
using Windows.Storage;
using Windows.Storage.Pickers;
using Windows.Storage.Streams;
using Windows.System;
using WinRT.Interop;

namespace Nearlane.App;

/// <summary>
/// Nearlane WinUI 3 main window (C# 15 / .NET 11 Native AOT, §3.3, §4.1, §7.2).
/// Supports 4-category sending (Files / Folder / Text / Clipboard), staged selection queue,
/// smart clipboard detection (files, screenshots, text), received text inbox with one-click copy,
/// and Mica backdrop with graceful Windows 10 degradation (D4).
/// </summary>
public sealed partial class MainWindow : Window
{
    private enum StagedItemKind { File, Folder, Text }

    private sealed record StagedSendItem(
        string Id,
        string Label,
        string Badge,
        StagedItemKind Kind,
        string Value,
        bool IsClipboard = false,
        bool IsTemporaryFile = false);

    private sealed record PeerInfo(string Name, string Address, string? SpkiHex, bool IsFleet);

    private readonly List<StagedSendItem> _staged = [];
    private readonly List<PeerInfo> _peers = [];

    public MainWindow()
    {
        InitializeComponent();
        if (MicaController.IsSupported())
        {
            SystemBackdrop = new MicaBackdrop();
        }
        RefreshAll();
    }

    private void ShowBanner(string message, InfoBarSeverity severity = InfoBarSeverity.Informational)
    {
        FeedbackBar.Message = message;
        FeedbackBar.Severity = severity;
        FeedbackBar.IsOpen = true;
    }

    private static string WriteJsonRequest(string method, Action<Utf8JsonWriter>? writeParams = null)
    {
        using var ms = new MemoryStream();
        using (var w = new Utf8JsonWriter(ms))
        {
            w.WriteStartObject();
            w.WriteString("method", method);
            if (writeParams is not null)
            {
                w.WritePropertyName("params");
                w.WriteStartObject();
                writeParams(w);
                w.WriteEndObject();
            }
            w.WriteEndObject();
        }
        return Encoding.UTF8.GetString(ms.ToArray());
    }

    private void RefreshAll()
    {
        var statusRaw = NearlaneIpcNative.CallJson("""{"method":"Status"}""");
        OutputBox.Text = statusRaw;
        try
        {
            using var doc = JsonDocument.Parse(statusRaw);
            if (doc.RootElement.TryGetProperty("kind", out var kind) && kind.GetString() == "Status" &&
                doc.RootElement.TryGetProperty("data", out var data))
            {
                var name = data.TryGetProperty("device_name", out var dn) ? dn.GetString() : "Nearlane";
                var port = data.TryGetProperty("listen_port", out var lp) ? lp.GetInt32() : 53318;
                var fleet = data.TryGetProperty("fleet_count", out var fc) ? fc.GetInt32() : 0;
                StatusText.Text = $"{name} · UDP {port} · QUIC mTLS 1.3 · Fleet {fleet}";
            }
            else
            {
                StatusText.Text = "nearlaned offline (Named Pipe IPC)";
            }
        }
        catch
        {
            StatusText.Text = "Connected to nearlaned (Named Pipe IPC)";
        }

        RefreshPeers();
        RefreshReceivedTexts();
    }

    private void RefreshPeers()
    {
        _peers.Clear();
        PeersList.Children.Clear();
        var raw = NearlaneIpcNative.CallJson("""{"method":"ListPeers"}""");
        try
        {
            using var doc = JsonDocument.Parse(raw);
            if (doc.RootElement.TryGetProperty("data", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var el in arr.EnumerateArray())
                {
                    var name = el.TryGetProperty("device_name", out var dn) && dn.ValueKind == JsonValueKind.String
                        ? dn.GetString() ?? "Nearlane"
                        : (el.TryGetProperty("instance_id", out var iid) ? iid.GetString() ?? "Nearlane" : "Nearlane");
                    var isFleet = el.TryGetProperty("is_fleet_hint", out var fh) && fh.GetBoolean();
                    var spki = el.TryGetProperty("known_spki_hash", out var sk) && sk.ValueKind == JsonValueKind.String
                        ? sk.GetString()
                        : null;
                    string? addr = null;
                    if (el.TryGetProperty("addresses", out var addrs) && addrs.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var a in addrs.EnumerateArray())
                        {
                            addr = a.GetString();
                            if (!string.IsNullOrEmpty(addr)) break;
                        }
                    }
                    if (!string.IsNullOrEmpty(addr))
                    {
                        _peers.Add(new PeerInfo(name, addr, spki, isFleet));
                    }
                }
            }
        }
        catch
        {
            // Ignore malformed peer snapshots while daemon starts
        }

        if (_peers.Count == 0)
        {
            PeersList.Children.Add(new TextBlock
            {
                Text = "No nearby Nearlane devices discovered yet. Ensure both devices are on the same LAN, or enter IP:Port above.",
                TextWrapping = TextWrapping.Wrap,
                Opacity = 0.72
            });
            return;
        }

        foreach (var peer in _peers)
        {
            var grid = new Grid { ColumnSpacing = 10, Padding = new Thickness(12, 10, 12, 10) };
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var info = new StackPanel { Spacing = 2 };
            info.Children.Add(new TextBlock { Text = $"{peer.Name} ({(peer.IsFleet ? "My Fleet" : "Guest")})", FontWeight = Microsoft.UI.Text.FontWeights.SemiBold });
            info.Children.Add(new TextBlock { Text = peer.Address, Opacity = 0.72 });
            grid.Children.Add(info);

            var selectBtn = new Button { Content = "Select" };
            selectBtn.Click += (_, _) => TargetAddrBox.Text = peer.Address;
            Grid.SetColumn(selectBtn, 1);
            grid.Children.Add(selectBtn);

            var sendBtn = new Button { Content = _staged.Count > 0 ? $"Send ({_staged.Count})" : "Send" };
            sendBtn.Click += async (_, _) =>
            {
                TargetAddrBox.Text = peer.Address;
                await SendStagedToAsync(peer.Address, peer.SpkiHex);
            };
            Grid.SetColumn(sendBtn, 2);
            grid.Children.Add(sendBtn);

            PeersList.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(10),
                BorderThickness = new Thickness(1),
                BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
                Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
                Child = grid
            });
        }
    }

    private void RefreshReceivedTexts()
    {
        ReceivedTextsList.Children.Clear();
        var raw = NearlaneIpcNative.CallJson("""{"method":"RecentTexts"}""");
        var count = 0;
        try
        {
            using var doc = JsonDocument.Parse(raw);
            if (doc.RootElement.TryGetProperty("data", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var el in arr.EnumerateArray())
                {
                    var tid = el.TryGetProperty("transfer_id_hex", out var idEl) ? idEl.GetString() ?? "" : "";
                    var peer = el.TryGetProperty("peer_name", out var pEl) ? pEl.GetString() ?? "Peer" : "Peer";
                    var kind = el.TryGetProperty("kind", out var kEl) ? kEl.GetString() ?? "text" : "text";
                    var text = el.TryGetProperty("text", out var tEl) ? tEl.GetString() ?? "" : "";

                    var cardStack = new StackPanel { Spacing = 8, Padding = new Thickness(12) };
                    var top = new Grid { ColumnSpacing = 8 };
                    top.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                    top.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                    top.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

                    top.Children.Add(new TextBlock
                    {
                        Text = $"{peer} · [{(kind == "clipboard" ? "Clipboard" : "Text")}]",
                        FontWeight = Microsoft.UI.Text.FontWeights.SemiBold,
                        VerticalAlignment = VerticalAlignment.Center
                    });

                    var copyBtn = new Button { Content = "Copy" };
                    copyBtn.Click += (_, _) =>
                    {
                        var pkg = new DataPackage();
                        pkg.SetText(text);
                        Clipboard.SetContent(pkg);
                        ShowBanner("Copied received text to clipboard.", InfoBarSeverity.Success);
                    };
                    Grid.SetColumn(copyBtn, 1);
                    top.Children.Add(copyBtn);

                    var dismissBtn = new Button { Content = "Dismiss" };
                    dismissBtn.Click += (_, _) =>
                    {
                        var req = WriteJsonRequest("DismissText", w => w.WriteString("transfer_id_hex", tid));
                        _ = NearlaneIpcNative.CallJson(req);
                        RefreshReceivedTexts();
                    };
                    Grid.SetColumn(dismissBtn, 2);
                    top.Children.Add(dismissBtn);

                    cardStack.Children.Add(top);
                    cardStack.Children.Add(new TextBlock
                    {
                        Text = text,
                        TextWrapping = TextWrapping.Wrap,
                        IsTextSelectionEnabled = true
                    });

                    ReceivedTextsList.Children.Add(new Border
                    {
                        CornerRadius = new CornerRadius(10),
                        BorderThickness = new Thickness(1),
                        BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
                        Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
                        Child = cardStack
                    });
                    count++;
                }
            }
        }
        catch
        {
            // Ignore transient parse errors
        }

        ReceivedTextsPanel.Visibility = count > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void RebuildStagedUi()
    {
        StagedList.Children.Clear();
        StagedPanel.Visibility = _staged.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        StagedHeader.Text = $"Selection ({_staged.Count})";

        foreach (var item in _staged)
        {
            var row = new Grid { ColumnSpacing = 8, Padding = new Thickness(10, 6, 10, 6) };
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            row.Children.Add(new TextBlock
            {
                Text = $"[{item.Badge}] {item.Label}",
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis
            });

            var rmBtn = new Button { Content = "Remove" };
            rmBtn.Click += (_, _) =>
            {
                if (item.IsTemporaryFile)
                {
                    try { File.Delete(item.Value); } catch { }
                }
                _staged.RemoveAll(x => x.Id == item.Id);
                RebuildStagedUi();
                RefreshPeers();
            };
            Grid.SetColumn(rmBtn, 1);
            row.Children.Add(rmBtn);

            StagedList.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(8),
                BorderThickness = new Thickness(1),
                BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
                Child = row
            });
        }
        RefreshPeers();
    }

    private async void OnPickFilesClick(object sender, RoutedEventArgs e)
    {
        var picker = new FileOpenPicker { SuggestedStartLocation = PickerLocationId.DocumentsLibrary };
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));

        var files = await picker.PickMultipleFilesAsync();
        if (files is null || files.Count == 0) return;

        foreach (var file in files)
        {
            _staged.Add(new StagedSendItem(Guid.NewGuid().ToString(), file.Name, "File", StagedItemKind.File, file.Path));
        }
        RebuildStagedUi();
        ShowBanner($"Added {files.Count} file(s) to send queue.");
    }

    private async void OnPickFolderClick(object sender, RoutedEventArgs e)
    {
        var picker = new FolderPicker { SuggestedStartLocation = PickerLocationId.DocumentsLibrary };
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));

        var folder = await picker.PickSingleFolderAsync();
        if (folder is null) return;

        _staged.Add(new StagedSendItem(Guid.NewGuid().ToString(), folder.Name, "Folder", StagedItemKind.Folder, folder.Path));
        RebuildStagedUi();
        ShowBanner($"Added folder \"{folder.Name}\" to send queue.");
    }

    private async void OnComposeTextClick(object sender, RoutedEventArgs e)
    {
        var editor = new TextBox
        {
            AcceptsReturn = true,
            TextWrapping = TextWrapping.Wrap,
            MinHeight = 140,
            PlaceholderText = "Enter text, code snippet, or URL..."
        };
        var dialog = new ContentDialog
        {
            Title = "Send Text / 发送文本",
            Content = editor,
            PrimaryButtonText = "Add to Queue",
            CloseButtonText = "Cancel",
            XamlRoot = Content.XamlRoot
        };

        var result = await dialog.ShowAsync();
        if (result == ContentDialogResult.Primary)
        {
            var trimmed = editor.Text.Trim();
            if (!string.IsNullOrEmpty(trimmed))
            {
                var singleLine = trimmed.Replace("\r", " ").Replace("\n", " ");
                var preview = singleLine.Length > 44 ? singleLine[..44] + "…" : singleLine;
                _staged.Add(new StagedSendItem(Guid.NewGuid().ToString(), preview, "Text", StagedItemKind.Text, trimmed, IsClipboard: false));
                RebuildStagedUi();
                ShowBanner("Text added to send queue.");
            }
        }
    }

    private async void OnStageClipboardClick(object sender, RoutedEventArgs e)
    {
        try
        {
            var data = Clipboard.GetContent();
            if (data.Contains(StandardDataFormats.StorageItems))
            {
                var items = await data.GetStorageItemsAsync();
                var added = 0;
                foreach (var item in items)
                {
                    var isFolder = item is StorageFolder;
                    _staged.Add(new StagedSendItem(
                        Guid.NewGuid().ToString(),
                        item.Name,
                        isFolder ? "Folder" : "File",
                        isFolder ? StagedItemKind.Folder : StagedItemKind.File,
                        item.Path));
                    added++;
                }
                if (added > 0)
                {
                    RebuildStagedUi();
                    ShowBanner($"Staged {added} file/folder item(s) from clipboard.");
                    return;
                }
            }

            if (data.Contains(StandardDataFormats.Bitmap))
            {
                var bmpRef = await data.GetBitmapAsync();
                using var stream = await bmpRef.OpenReadAsync();
                var decoder = await BitmapDecoder.CreateAsync(stream);
                using var softBmp = await decoder.GetSoftwareBitmapAsync();
                var tmpPath = Path.Combine(Path.GetTempPath(), $"nearlane-clipboard-{DateTimeOffset.UtcNow.ToUnixTimeSeconds()}.png");
                var folder = await StorageFolder.GetFolderFromPathAsync(Path.GetTempPath());
                var file = await folder.CreateFileAsync(Path.GetFileName(tmpPath), CreationCollisionOption.ReplaceExisting);
                using (var outStream = await file.OpenAsync(FileAccessMode.ReadWrite))
                {
                    var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.PngEncoderId, outStream);
                    encoder.SetSoftwareBitmap(softBmp);
                    await encoder.FlushAsync();
                }
                _staged.Add(new StagedSendItem(
                    Guid.NewGuid().ToString(),
                    file.Name,
                    "Clip Image",
                    StagedItemKind.File,
                    file.Path,
                    IsClipboard: true,
                    IsTemporaryFile: true));
                RebuildStagedUi();
                ShowBanner("Staged clipboard screenshot as PNG.");
                return;
            }

            if (data.Contains(StandardDataFormats.Text))
            {
                var text = (await data.GetTextAsync()).Trim();
                if (!string.IsNullOrEmpty(text))
                {
                    var singleLine = text.Replace("\r", " ").Replace("\n", " ");
                    var preview = singleLine.Length > 44 ? singleLine[..44] + "…" : singleLine;
                    _staged.Add(new StagedSendItem(Guid.NewGuid().ToString(), preview, "Clipboard", StagedItemKind.Text, text, IsClipboard: true));
                    RebuildStagedUi();
                    ShowBanner("Staged clipboard text.");
                    return;
                }
            }

            ShowBanner("Clipboard is empty (supports text, screenshots, or copied files).");
        }
        catch (Exception ex)
        {
            ShowBanner($"Clipboard read failed: {ex.Message}", InfoBarSeverity.Error);
        }
    }

    private void OnClearStagedClick(object sender, RoutedEventArgs e)
    {
        foreach (var item in _staged)
        {
            if (item.IsTemporaryFile)
            {
                try { File.Delete(item.Value); } catch { }
            }
        }
        _staged.Clear();
        RebuildStagedUi();
    }

    private async void OnSendQueueClick(object sender, RoutedEventArgs e)
    {
        var target = TargetAddrBox.Text.Trim();
        var spki = _peers.FirstOrDefault(p => p.Address == target)?.SpkiHex;
        await SendStagedToAsync(target, spki);
    }

    private async Task SendStagedToAsync(string targetAddr, string? fleetSpkiHex)
    {
        if (string.IsNullOrWhiteSpace(targetAddr) || _staged.Count == 0)
        {
            ShowBanner("Stage content above and enter or select a target device first.", InfoBarSeverity.Warning);
            return;
        }

        var snapshot = _staged.ToList();
        var filePaths = snapshot.Where(s => s.Kind is StagedItemKind.File or StagedItemKind.Folder).Select(s => s.Value).ToList();
        var textItems = snapshot.Where(s => s.Kind == StagedItemKind.Text).ToList();

        ShowBanner($"Sending {snapshot.Count} item(s) to {targetAddr}...");

        var result = await Task.Run(() =>
        {
            string lastRaw = "";
            if (filePaths.Count > 0)
            {
                var req = WriteJsonRequest("SendFiles", w =>
                {
                    w.WriteString("target_addr", targetAddr);
                    if (!string.IsNullOrEmpty(fleetSpkiHex))
                        w.WriteString("fleet_spki_hex", fleetSpkiHex);
                    w.WritePropertyName("paths");
                    w.WriteStartArray();
                    foreach (var p in filePaths) w.WriteStringValue(p);
                    w.WriteEndArray();
                    w.WriteBoolean("follow_symlinks", false);
                });
                lastRaw = NearlaneIpcNative.CallJson(req);
                if (lastRaw.Contains("\"kind\":\"Error\"")) return (false, lastRaw);
            }

            foreach (var txt in textItems)
            {
                var req = WriteJsonRequest("SendText", w =>
                {
                    w.WriteString("target_addr", targetAddr);
                    if (!string.IsNullOrEmpty(fleetSpkiHex))
                        w.WriteString("fleet_spki_hex", fleetSpkiHex);
                    w.WriteString("text", txt.Value);
                    w.WriteBoolean("is_clipboard", txt.IsClipboard);
                });
                lastRaw = NearlaneIpcNative.CallJson(req);
                if (lastRaw.Contains("\"kind\":\"Error\"")) return (false, lastRaw);
            }

            return (true, lastRaw);
        });

        OutputBox.Text = result.Item2;
        if (result.Item1)
        {
            foreach (var item in snapshot)
            {
                if (item.IsTemporaryFile)
                {
                    try { File.Delete(item.Value); } catch { }
                }
            }
            var sentIds = snapshot.Select(s => s.Id).ToHashSet();
            _staged.RemoveAll(s => sentIds.Contains(s.Id));
            RebuildStagedUi();
            ShowBanner($"Sent {snapshot.Count} item(s) to {targetAddr}.", InfoBarSeverity.Success);
            RefreshAll();
        }
        else
        {
            ShowBanner($"Send failed: {result.Item2}", InfoBarSeverity.Error);
        }
    }

    private void OnRefreshClick(object sender, RoutedEventArgs e) => RefreshAll();

    private async void OnCheckUpdatesClick(object sender, RoutedEventArgs e)
    {
        await Launcher.LaunchUriAsync(new Uri("https://github.com/amemiya02/nearlane/releases/latest"));
    }

    private void OnOpenPairingClick(object sender, RoutedEventArgs e)
    {
        OutputBox.Text = NearlaneIpcNative.CallJson("""{"method":"PairOpen"}""");
    }

    private void OnExportDiagClick(object sender, RoutedEventArgs e)
    {
        var outPath = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            "Downloads",
            "nearlane-diag.json");
        var req = WriteJsonRequest("DiagExport", w => w.WriteString("output_path", outPath));
        OutputBox.Text = NearlaneIpcNative.CallJson(req);
        ShowBanner($"Diagnostics exported to {outPath}", InfoBarSeverity.Success);
    }
}
