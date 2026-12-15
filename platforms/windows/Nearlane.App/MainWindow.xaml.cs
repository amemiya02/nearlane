using System.Diagnostics;
using System.Net.Http;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Text;
using System.Text.Json;
using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.ApplicationModel.DataTransfer;
using Windows.Graphics;
using Windows.Graphics.Imaging;
using Windows.Storage;
using Windows.Storage.Pickers;
using Windows.System;
using WinRT.Interop;

namespace Nearlane.App;

/// <summary>
/// Nearlane WinUI 3 main window (self-contained Windows 10/11 desktop app).
/// Automatically launches bundled `nearlaned.exe`, supports 4-category sending
/// (Files / Folder / Text / Clipboard), drag-and-drop, staged selection queue,
/// real-time send/receive progress and error cards, incoming 6-digit SAS Guest approval,
/// received text/clipboard inbox, and manual GitHub update checks.
/// </summary>
public sealed partial class MainWindow : Window
{
    private const string CurrentVersion = "0.1.4";
    private const string ReleasesUrl = "https://github.com/amemiya02/nearlane/releases/latest";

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

    private sealed record GuestOfferInfo(
        string OfferId,
        string PeerName,
        string SasCode,
        long TotalEntries,
        long TotalBytes,
        List<string> FileNames,
        bool IsPairingRequest = false);

    private sealed record ReceivedTextInfo(
        string TransferIdHex,
        string PeerName,
        string Kind,
        string Text);

    private sealed record TransferInfo(
        string TransferIdHex,
        string Direction,
        string PeerName,
        List<string> ItemNames,
        string Status,
        long BytesTransferred,
        long TotalBytes,
        long EntriesCompleted,
        long TotalEntries,
        long SpeedBytesPerSec,
        string? ErrorMessage);

    private readonly List<StagedSendItem> _staged = [];
    private readonly List<PeerInfo> _peers = [];
    private readonly Dictionary<string, string> _notifiedTransferStates = [];
    private readonly Microsoft.UI.Dispatching.DispatcherQueueTimer _pollTimer;
    private readonly Microsoft.UI.Dispatching.DispatcherQueueTimer _bannerDismissTimer;
    private Process? _managedDaemon;
    private string _primaryLanAddress = "";
    private bool _suppressVisibilityEvent;
    private bool _refreshInFlight;
    private bool _hasActiveTransfers;
    private bool _hasCompletedInitialTransfersPoll;

    public MainWindow()
    {
        InitializeComponent();

        AppWindow.Resize(new SizeInt32(940, 740));
        var iconPath = Path.Combine(AppContext.BaseDirectory, "Assets", "Nearlane.ico");
        if (File.Exists(iconPath))
        {
            AppWindow.SetIcon(iconPath);
        }
        if (MicaController.IsSupported())
        {
            SystemBackdrop = new MicaBackdrop();
        }

        Closed += OnWindowClosed;

        _pollTimer = DispatcherQueue.CreateTimer();
        _pollTimer.Interval = TimeSpan.FromSeconds(2.0);
        _pollTimer.Tick += async (_, _) => await RefreshAllAsync();

        _bannerDismissTimer = DispatcherQueue.CreateTimer();
        _bannerDismissTimer.IsRepeating = false;
        _bannerDismissTimer.Tick += (_, _) => FeedbackBar.IsOpen = false;

        _ = InitializeLifecycleAsync();
    }

    private async Task InitializeLifecycleAsync()
    {
        await EnsureDaemonRunningAsync();
        await RefreshAllAsync();
        _pollTimer.Start();
    }

    private void OnWindowClosed(object sender, WindowEventArgs args)
    {
        _pollTimer.Stop();
        try
        {
            if (_managedDaemon is not null && !_managedDaemon.HasExited)
            {
                _managedDaemon.Kill(entireProcessTree: true);
            }
        }
        catch
        {
            // Ignore shutdown races
        }
    }

    private async Task EnsureDaemonRunningAsync()
    {
        var alreadyOnline = await Task.Run(() =>
        {
            var raw = NearlaneIpcNative.CallJson("""{"method":"Status"}""");
            return raw.Contains("\"kind\":\"Status\"");
        });
        if (alreadyOnline) return;

        var daemonPath = LocateDaemonExe();
        if (daemonPath is null)
        {
            StatusText.Text = "Could not find nearlaned.exe beside Nearlane.exe.";
            ShowBanner("未找到内置 nearlaned.exe，请保留完整解压目录。", InfoBarSeverity.Error);
            return;
        }

        try
        {
            var psi = new ProcessStartInfo
            {
                FileName = daemonPath,
                Arguments = $"--device-name \"{Environment.MachineName}\"",
                WorkingDirectory = Path.GetDirectoryName(daemonPath) ?? AppContext.BaseDirectory,
                CreateNoWindow = true,
                UseShellExecute = false,
                RedirectStandardOutput = false,
                RedirectStandardError = false
            };
            _managedDaemon = Process.Start(psi);
        }
        catch (Exception ex)
        {
            StatusText.Text = $"Failed to launch nearlaned.exe: {ex.Message}";
            ShowBanner($"启动本地引擎失败：{ex.Message}", InfoBarSeverity.Error);
            return;
        }

        for (var i = 0; i < 25; i++)
        {
            await Task.Delay(180);
            var ok = await Task.Run(() =>
            {
                var raw = NearlaneIpcNative.CallJson("""{"method":"Status"}""");
                return raw.Contains("\"kind\":\"Status\"");
            });
            if (ok) return;
        }
    }

    private static string? LocateDaemonExe()
    {
        string[] candidates =
        [
            Path.Combine(AppContext.BaseDirectory, "nearlaned.exe"),
            Path.Combine(Directory.GetCurrentDirectory(), "nearlaned.exe")
        ];
        foreach (var c in candidates)
        {
            if (File.Exists(c)) return c;
        }
        return null;
    }

    private static string? ExtractPrimaryIpFromDoctor(string doctorRaw)
    {
        try
        {
            using var doc = JsonDocument.Parse(doctorRaw);
            if (doc.RootElement.TryGetProperty("kind", out var kind) && kind.GetString() == "Doctor" &&
                doc.RootElement.TryGetProperty("data", out var data) &&
                data.TryGetProperty("interfaces", out var ifaces) && ifaces.ValueKind == JsonValueKind.Array)
            {
                string? fallback = null;
                foreach (var iface in ifaces.EnumerateArray())
                {
                    var ip = iface.TryGetProperty("ip", out var ipEl) ? ipEl.GetString() : null;
                    if (string.IsNullOrEmpty(ip)) continue;
                    var isLinkLocal = iface.TryGetProperty("is_link_local_v6", out var ll) && ll.GetBoolean();
                    if (!isLinkLocal && !ip.Contains(':'))
                    {
                        return ip;
                    }
                    if (!isLinkLocal && fallback is null)
                    {
                        fallback = $"[{ip}]";
                    }
                }
                return fallback;
            }
        }
        catch
        {
            // Fall back to OS interface enumeration
        }
        return null;
    }

    private static bool IsVirtualOrVpnAdapter(NetworkInterface ni)
    {
        var combined = $"{ni.Name} {ni.Description}".ToLowerInvariant();
        string[] keywords =
        [
            "vmware", "vmnet", "virtualbox", "vbox", "hyper-v", "vethernet", "wsl",
            "virtual", "parallels", "wintun", "wireguard", "tailscale", "zerotier",
            "openvpn", "tap-windows", "clash", "mihomo", "sing-box", "vpn", "nordlynx"
        ];
        return keywords.Any(combined.Contains);
    }

    private static string DetectLanIpv4()
    {
        try
        {
            string? fallback = null;
            foreach (var ni in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (ni.OperationalStatus != OperationalStatus.Up) continue;
                if (ni.NetworkInterfaceType is NetworkInterfaceType.Loopback or NetworkInterfaceType.Tunnel) continue;
                if (IsVirtualOrVpnAdapter(ni)) continue;
                foreach (var ua in ni.GetIPProperties().UnicastAddresses)
                {
                    if (ua.Address.AddressFamily == AddressFamily.InterNetwork)
                    {
                        var ip = ua.Address.ToString();
                        if (!ip.StartsWith("127.") && !ip.StartsWith("169.254."))
                        {
                            if (ni.NetworkInterfaceType is NetworkInterfaceType.Ethernet or NetworkInterfaceType.Wireless80211)
                            {
                                return ip;
                            }
                            fallback ??= ip;
                        }
                    }
                }
            }
            if (fallback is not null) return fallback;
        }
        catch
        {
            // Ignore interface enumeration errors
        }
        return "127.0.0.1";
    }

    private static Brush? TryThemeBrush(string key)
    {
        return Application.Current.Resources.TryGetValue(key, out var v) ? v as Brush : null;
    }

    private static string FormatBytes(long bytes)
    {
        double d = Math.Max(0, bytes);
        if (d >= 1024 * 1024 * 1024) return $"{d / (1024 * 1024 * 1024):F2} GiB";
        if (d >= 1024 * 1024) return $"{d / (1024 * 1024):F2} MiB";
        if (d >= 1024) return $"{d / 1024:F1} KiB";
        return $"{bytes} B";
    }

    private static string ExtractIpcErrorMessage(string raw)
    {
        try
        {
            using var doc = JsonDocument.Parse(raw);
            if (doc.RootElement.TryGetProperty("kind", out var kind) && kind.GetString() == "Error" &&
                doc.RootElement.TryGetProperty("data", out var data) &&
                data.TryGetProperty("message", out var msg))
            {
                return msg.GetString() ?? raw;
            }
        }
        catch
        {
            // Return raw fallback
        }
        return raw;
    }

    private static bool IsActiveTransferStatus(string status) =>
        status is "connecting" or "waiting_approval" or "transferring" or "committing";

    private static string FormatTransferStatusLabel(string status) => status switch
    {
        "connecting" => "Connecting / 连接中",
        "waiting_approval" => "Waiting Approval / 等待对方确认",
        "transferring" => "Transferring / 传输中",
        "committing" => "Saving to Disk / 校验落盘中",
        "completed" => "Completed / 已完成",
        "failed" => "Failed / 传输失败",
        "cancelled" => "Cancelled / 已取消",
        _ => status
    };

    private void ShowBanner(string message, InfoBarSeverity severity = InfoBarSeverity.Informational)
    {
        _bannerDismissTimer.Stop();
        FeedbackBar.Message = message;
        FeedbackBar.Severity = severity;
        FeedbackBar.IsOpen = true;
        if (severity is InfoBarSeverity.Success or InfoBarSeverity.Informational)
        {
            _bannerDismissTimer.Interval = severity == InfoBarSeverity.Success
                ? TimeSpan.FromSeconds(4.0)
                : TimeSpan.FromSeconds(6.0);
            _bannerDismissTimer.Start();
        }
    }

    private void UpdatePollCadence(bool fast)
    {
        var desired = fast ? TimeSpan.FromMilliseconds(500) : TimeSpan.FromSeconds(2.0);
        if (_pollTimer.Interval != desired)
        {
            _pollTimer.Interval = desired;
        }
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

    private async Task RefreshAllAsync()
    {
        if (_refreshInFlight) return;
        _refreshInFlight = true;
        try
        {
            var (statusRaw, peersRaw, offersRaw, textsRaw, transfersRaw, doctorRaw) = await Task.Run(() =>
            {
                var s = NearlaneIpcNative.CallJson("""{"method":"Status"}""");
                var p = NearlaneIpcNative.CallJson("""{"method":"ListPeers"}""");
                var g = NearlaneIpcNative.CallJson("""{"method":"GuestList"}""");
                var t = NearlaneIpcNative.CallJson("""{"method":"RecentTexts"}""");
                var tr = NearlaneIpcNative.CallJson("""{"method":"Transfers"}""");
                var d = NearlaneIpcNative.CallJson("""{"method":"LinkDoctor"}""");
                return (s, p, g, t, tr, d);
            });

            ApplyStatus(statusRaw, doctorRaw);
            ApplyGuestOffers(offersRaw);
            ApplyTransfers(transfersRaw);
            ApplyReceivedTexts(textsRaw);
            ApplyPeers(peersRaw);
        }
        finally
        {
            _refreshInFlight = false;
        }
    }

    private void ApplyStatus(string statusRaw, string doctorRaw)
    {
        try
        {
            using var doc = JsonDocument.Parse(statusRaw);
            if (doc.RootElement.TryGetProperty("kind", out var kind) && kind.GetString() == "Status" &&
                doc.RootElement.TryGetProperty("data", out var data))
            {
                var name = data.TryGetProperty("device_name", out var dn) ? dn.GetString() ?? "Nearlane" : "Nearlane";
                var port = data.TryGetProperty("listen_port", out var lp) ? lp.GetInt32() : 53318;
                var fleet = data.TryGetProperty("fleet_count", out var fc) ? fc.GetInt32() : 0;
                var vis = data.TryGetProperty("visibility", out var v) ? v.GetString() ?? "Everyone" : "Everyone";
                var devId = data.TryGetProperty("device_id", out var id) ? id.GetString() ?? "" : "";
                var shortId = devId.Length >= 8 ? devId[..8] : devId;

                HeaderTitle.Text = name;
                StatusText.Text = $"UDP {port} · QUIC mTLS 1.3 · Fleet {fleet} · ID {shortId}";
                var lanIp = ExtractPrimaryIpFromDoctor(doctorRaw) ?? DetectLanIpv4();
                _primaryLanAddress = $"{lanIp}:{port}";
                LanAddrText.Text = $"{_primaryLanAddress} · Save to Downloads\\Nearlane";

                _suppressVisibilityEvent = true;
                VisibilityCombo.SelectedIndex = vis switch
                {
                    "FleetOnly" => 1,
                    "Stealth" => 2,
                    _ => 0
                };
                _suppressVisibilityEvent = false;
                return;
            }
        }
        catch
        {
            // Fall through to offline banner
        }

        StatusText.Text = "nearlaned offline — click Restart Engine to start local daemon";
        LanAddrText.Text = "";
    }

    private void ApplyTransfers(string raw)
    {
        TransfersList.Children.Clear();
        var items = new List<TransferInfo>();
        try
        {
            using var doc = JsonDocument.Parse(raw);
            if (doc.RootElement.TryGetProperty("kind", out var kind) && kind.GetString() == "Transfers" &&
                doc.RootElement.TryGetProperty("data", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var el in arr.EnumerateArray())
                {
                    var names = new List<string>();
                    if (el.TryGetProperty("item_names", out var nArr) && nArr.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var n in nArr.EnumerateArray())
                        {
                            var s = n.GetString();
                            if (!string.IsNullOrEmpty(s)) names.Add(s);
                        }
                    }
                    items.Add(new TransferInfo(
                        el.TryGetProperty("transfer_id_hex", out var tid) ? tid.GetString() ?? "" : "",
                        el.TryGetProperty("direction", out var dir) ? dir.GetString() ?? "receive" : "receive",
                        el.TryGetProperty("peer_name", out var pn) ? pn.GetString() ?? "Peer" : "Peer",
                        names,
                        el.TryGetProperty("status", out var st) ? st.GetString() ?? "transferring" : "transferring",
                        el.TryGetProperty("bytes_transferred", out var bt) ? bt.GetInt64() : 0,
                        el.TryGetProperty("total_bytes", out var tb) ? tb.GetInt64() : 0,
                        el.TryGetProperty("entries_completed", out var ec) ? ec.GetInt64() : 0,
                        el.TryGetProperty("total_entries", out var te) ? te.GetInt64() : 0,
                        el.TryGetProperty("speed_bytes_per_sec", out var sp) ? sp.GetInt64() : 0,
                        el.TryGetProperty("error_message", out var em) && em.ValueKind == JsonValueKind.String ? em.GetString() : null));
                }
            }
        }
        catch
        {
            // Ignore transient parse errors
        }

        var activeCount = items.Count(t => IsActiveTransferStatus(t.Status));
        var failedCount = items.Count(t => t.Status == "failed");
        _hasActiveTransfers = activeCount > 0;
        UpdatePollCadence(_hasActiveTransfers);

        // Surface automatic InfoBar notifications on newly failed transfers (both send & receive)
        // and newly completed incoming receives / pairings.
        var initialPoll = !_hasCompletedInitialTransfersPoll;
        _hasCompletedInitialTransfersPoll = true;
        foreach (var t in items)
        {
            if (string.IsNullOrEmpty(t.TransferIdHex)) continue;
            var prev = _notifiedTransferStates.TryGetValue(t.TransferIdHex, out var p) ? p : null;
            if (prev != t.Status)
            {
                _notifiedTransferStates[t.TransferIdHex] = t.Status;
                if (initialPoll && !IsActiveTransferStatus(t.Status)) continue;
                if (t.Status == "failed")
                {
                    var dirText = t.Direction == "pair"
                        ? "Pair with / 配对"
                        : (t.Direction == "send" ? "Send to / 发送至" : "Receive from / 接收自");
                    var errText = string.IsNullOrWhiteSpace(t.ErrorMessage) ? "Connection lost / 连接已断开" : t.ErrorMessage;
                    var isDeclined = errText.Contains("declined", StringComparison.OrdinalIgnoreCase)
                        || errText.Contains("拒绝", StringComparison.Ordinal)
                        || errText.Contains("cancel", StringComparison.OrdinalIgnoreCase)
                        || errText.Contains("取消", StringComparison.Ordinal);
                    ShowBanner(
                        $"{(isDeclined ? "Cancelled" : "Failed")} ({dirText} {t.PeerName}): {errText}",
                        isDeclined ? InfoBarSeverity.Warning : InfoBarSeverity.Error);
                }
                else if (t.Status == "completed" && t.Direction == "receive")
                {
                    var label = t.ItemNames.Count > 0 ? string.Join(", ", t.ItemNames) : $"{t.TotalEntries} item(s)";
                    ShowBanner($"Received {label} ({FormatBytes(t.TotalBytes)}) from {t.PeerName} — saved to Downloads\\Nearlane.", InfoBarSeverity.Success);
                }
                else if (t.Status == "completed" && t.Direction == "pair")
                {
                    ShowBanner($"Paired with {t.PeerName} as My Fleet! / 已将「{t.PeerName}」设为自有设备（互传免确认）。", InfoBarSeverity.Success);
                }
            }
        }
        if (activeCount == 0 && FeedbackBar.IsOpen && FeedbackBar.Severity == InfoBarSeverity.Informational
            && (FeedbackBar.Message.Contains("Receiving…", StringComparison.OrdinalIgnoreCase) || FeedbackBar.Message.Contains("正在接收", StringComparison.Ordinal)))
        {
            _bannerDismissTimer.Stop();
            FeedbackBar.IsOpen = false;
        }

        TransfersPanel.Visibility = items.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        if (items.Count == 0)
        {
            TransfersSummaryText.Text = "";
            return;
        }

        if (activeCount > 0 && failedCount > 0)
        {
            TransfersSummaryText.Text = $"{activeCount} active · {failedCount} failed";
        }
        else if (activeCount > 0)
        {
            TransfersSummaryText.Text = $"{activeCount} active / 进行中";
        }
        else if (failedCount > 0)
        {
            TransfersSummaryText.Text = $"{failedCount} failed / 失败";
        }
        else
        {
            TransfersSummaryText.Text = $"{items.Count} recent";
        }

        foreach (var t in items)
        {
            var isActive = IsActiveTransferStatus(t.Status);
            var isFailed = t.Status == "failed";
            var isCompleted = t.Status == "completed";
            var isPair = t.Direction == "pair";
            var isSend = t.Direction == "send";

            var cardStack = new StackPanel { Spacing = 8, Padding = new Thickness(14, 12, 14, 12) };

            // Top row: icon + title + status badge + actions
            var topGrid = new Grid { ColumnSpacing = 10 };
            topGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            topGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            topGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            topGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var iconColor = isFailed
                ? Windows.UI.Color.FromArgb(255, 196, 43, 28)
                : isCompleted
                    ? Windows.UI.Color.FromArgb(255, 16, 124, 16)
                    : Windows.UI.Color.FromArgb(255, 217, 59, 24);
            var icon = new FontIcon
            {
                Glyph = isPair ? "\uEA18" : (isSend ? "\uE898" : "\uE896"),
                FontSize = 18,
                Foreground = new SolidColorBrush(iconColor),
                VerticalAlignment = VerticalAlignment.Center
            };
            topGrid.Children.Add(icon);

            var dirHeading = isPair
                ? (isCompleted ? $"Paired ↔ {t.PeerName}" : $"Pairing ↔ {t.PeerName}")
                : (isSend, isActive, isCompleted) switch
                {
                    (true, true, _) => $"Sending → {t.PeerName}",
                    (false, true, _) => $"Receiving ← {t.PeerName}",
                    (true, false, true) => $"Sent → {t.PeerName}",
                    (false, false, true) => $"Received ← {t.PeerName}",
                    (true, false, false) => $"Send → {t.PeerName}",
                    (false, false, false) => $"Receive ← {t.PeerName}"
                };
            var titlePanel = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
            titlePanel.Children.Add(new TextBlock
            {
                Text = dirHeading,
                FontWeight = FontWeights.SemiBold
            });
            var namesText = t.ItemNames.Count > 0
                ? string.Join(", ", t.ItemNames)
                : $"{t.TotalEntries} item(s)";
            titlePanel.Children.Add(new TextBlock
            {
                Text = namesText,
                FontSize = 12,
                Opacity = 0.78,
                TextTrimming = TextTrimming.CharacterEllipsis
            });
            Grid.SetColumn(titlePanel, 1);
            topGrid.Children.Add(titlePanel);

            var statusColor = isFailed
                ? Windows.UI.Color.FromArgb(255, 196, 43, 28)
                : isCompleted
                    ? Windows.UI.Color.FromArgb(255, 16, 124, 16)
                    : Windows.UI.Color.FromArgb(255, 217, 59, 24);
            var statusPill = new Border
            {
                CornerRadius = new CornerRadius(10),
                Padding = new Thickness(9, 3, 9, 3),
                VerticalAlignment = VerticalAlignment.Center,
                Background = new SolidColorBrush(Windows.UI.Color.FromArgb(30, statusColor.R, statusColor.G, statusColor.B)),
                Child = new TextBlock
                {
                    Text = FormatTransferStatusLabel(t.Status),
                    FontSize = 12,
                    FontWeight = FontWeights.SemiBold,
                    Foreground = new SolidColorBrush(statusColor)
                }
            };
            Grid.SetColumn(statusPill, 2);
            topGrid.Children.Add(statusPill);

            if (!isActive)
            {
                var actionRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
                if (isCompleted && !isSend && !isPair)
                {
                    var openBtn = new Button { Content = "Open Folder / 打开" };
                    openBtn.Click += (_, _) => OpenReceiveFolder();
                    actionRow.Children.Add(openBtn);
                }
                var dismissBtn = new Button { Content = "Dismiss / 关闭" };
                dismissBtn.Click += async (_, _) =>
                {
                    var req = WriteJsonRequest("DismissTransfer", w => w.WriteString("transfer_id_hex", t.TransferIdHex));
                    await Task.Run(() => NearlaneIpcNative.CallJson(req));
                    await RefreshAllAsync();
                };
                actionRow.Children.Add(dismissBtn);
                Grid.SetColumn(actionRow, 3);
                topGrid.Children.Add(actionRow);
            }

            cardStack.Children.Add(topGrid);

            // Progress bar
            double pct = t.TotalBytes > 0
                ? Math.Clamp((double)t.BytesTransferred * 100.0 / t.TotalBytes, 0.0, 100.0)
                : (isCompleted ? 100.0 : 0.0);
            var isIndeterminate = t.Status is "connecting" or "waiting_approval" or "committing"
                || (t.Status == "transferring" && t.TotalBytes == 0);

            var progressBar = new ProgressBar
            {
                Minimum = 0,
                Maximum = 100,
                Value = pct,
                IsIndeterminate = isIndeterminate,
                ShowError = isFailed
            };
            cardStack.Children.Add(progressBar);

            // Metrics line
            var metrics = t.Status switch
            {
                "connecting" => $"Establishing QUIC mTLS 1.3 connection to {t.PeerName}… / 正在建立加密连接…",
                "waiting_approval" => $"Waiting for {t.PeerName} to accept… ({FormatBytes(t.TotalBytes)}) / 等待对方确认接收…",
                "committing" => $"100% · {FormatBytes(t.TotalBytes)} · Verifying & syncing to disk… / 正在校验并写入磁盘…",
                "completed" => t.SpeedBytesPerSec > 0
                    ? $"100% · {FormatBytes(t.TotalBytes)} · {FormatBytes(t.SpeedBytesPerSec)}/s"
                    : $"100% · {FormatBytes(t.TotalBytes)}",
                _ => t.SpeedBytesPerSec > 0
                    ? $"{pct:F1}% · {FormatBytes(t.BytesTransferred)} / {FormatBytes(t.TotalBytes)} · {FormatBytes(t.SpeedBytesPerSec)}/s"
                    : $"{pct:F1}% · {FormatBytes(t.BytesTransferred)} / {FormatBytes(t.TotalBytes)}"
            };
            cardStack.Children.Add(new TextBlock
            {
                Text = metrics,
                FontFamily = new FontFamily("Consolas"),
                FontSize = 12,
                Opacity = 0.82
            });

            // Explicit error details block if failed
            if (!string.IsNullOrWhiteSpace(t.ErrorMessage))
            {
                cardStack.Children.Add(new Border
                {
                    CornerRadius = new CornerRadius(6),
                    Padding = new Thickness(10, 6, 10, 6),
                    Background = new SolidColorBrush(Windows.UI.Color.FromArgb(24, 196, 43, 28)),
                    Child = new TextBlock
                    {
                        Text = t.ErrorMessage,
                        Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 196, 43, 28)),
                        FontSize = 12,
                        TextWrapping = TextWrapping.Wrap,
                        IsTextSelectionEnabled = true
                    }
                });
            }

            var borderBrush = isFailed
                ? new SolidColorBrush(Windows.UI.Color.FromArgb(190, 196, 43, 28))
                : isActive
                    ? new SolidColorBrush(Windows.UI.Color.FromArgb(170, 217, 59, 24))
                    : isCompleted
                        ? new SolidColorBrush(Windows.UI.Color.FromArgb(140, 16, 124, 16))
                        : TryThemeBrush("CardStrokeColorDefaultBrush");

            TransfersList.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(10),
                BorderThickness = new Thickness(isActive || isFailed ? 1.5 : 1),
                BorderBrush = borderBrush,
                Background = TryThemeBrush("CardBackgroundFillColorDefaultBrush"),
                Child = cardStack
            });
        }
    }

    private void ApplyGuestOffers(string raw)
    {
        GuestOffersList.Children.Clear();
        var offers = new List<GuestOfferInfo>();
        try
        {
            using var doc = JsonDocument.Parse(raw);
            if (doc.RootElement.TryGetProperty("data", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var el in arr.EnumerateArray())
                {
                    var names = new List<string>();
                    if (el.TryGetProperty("top_level_names", out var nArr) && nArr.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var n in nArr.EnumerateArray())
                        {
                            var s = n.GetString();
                            if (!string.IsNullOrEmpty(s)) names.Add(s);
                        }
                    }
                    offers.Add(new GuestOfferInfo(
                        el.TryGetProperty("offer_id", out var oid) ? oid.GetString() ?? "" : "",
                        el.TryGetProperty("peer_name", out var pn) ? pn.GetString() ?? "Guest" : "Guest",
                        el.TryGetProperty("sas_code", out var sas) ? sas.GetString() ?? "------" : "------",
                        el.TryGetProperty("total_entries", out var te) ? te.GetInt64() : 0,
                        el.TryGetProperty("total_bytes", out var tb) ? tb.GetInt64() : 0,
                        names,
                        el.TryGetProperty("is_pairing_request", out var ipr) && ipr.ValueKind == JsonValueKind.True));
                }
            }
        }
        catch
        {
            // Ignore transient parse errors
        }

        GuestOffersPanel.Visibility = offers.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        foreach (var offer in offers)
        {
            var stack = new StackPanel { Spacing = 8, Padding = new Thickness(12) };
            stack.Children.Add(new TextBlock
            {
                Text = offer.IsPairingRequest
                    ? $"[Pairing / 配对请求] {offer.PeerName}  ·  SAS {offer.SasCode}"
                    : $"{offer.PeerName}  ·  SAS {offer.SasCode}",
                FontWeight = FontWeights.SemiBold
            });
            stack.Children.Add(new TextBlock
            {
                Text = offer.IsPairingRequest
                    ? "Verify the 6-digit SAS matches on both devices to pair as My Fleet (auto-accept). / 核对 6 位验证码一致后确认配对为自有设备（互传免确认）。"
                    : $"{offer.TotalEntries} item(s) ({FormatBytes(offer.TotalBytes)}): {string.Join(", ", offer.FileNames)}",
                TextWrapping = TextWrapping.Wrap,
                Opacity = 0.8
            });
            var btns = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            var acceptBtn = new Button { Content = offer.IsPairingRequest ? "Confirm Pair / 确认配对" : "Accept / 接受" };
            acceptBtn.Click += async (_, _) =>
            {
                var req = WriteJsonRequest("GuestRespond", w =>
                {
                    w.WriteString("offer_id", offer.OfferId);
                    w.WriteBoolean("accept", true);
                    w.WriteBoolean("block_peer", false);
                });
                await Task.Run(() => NearlaneIpcNative.CallJson(req));
                UpdatePollCadence(fast: true);
                ShowBanner(
                    offer.IsPairingRequest
                        ? $"Paired with {offer.PeerName} as My Fleet! / 已确认与 {offer.PeerName} 配对为自有设备！"
                        : $"Accepted transfer from {offer.PeerName}. Receiving… / 已接受传输，正在接收…",
                    offer.IsPairingRequest ? InfoBarSeverity.Success : InfoBarSeverity.Informational);
                await RefreshAllAsync();
            };
            var declineBtn = new Button { Content = "Decline / 拒绝" };
            declineBtn.Click += async (_, _) =>
            {
                var req = WriteJsonRequest("GuestRespond", w =>
                {
                    w.WriteString("offer_id", offer.OfferId);
                    w.WriteBoolean("accept", false);
                    w.WriteBoolean("block_peer", false);
                });
                await Task.Run(() => NearlaneIpcNative.CallJson(req));
                ShowBanner(offer.IsPairingRequest
                    ? $"Declined pairing request from {offer.PeerName}. / 已拒绝配对请求。"
                    : $"Declined transfer from {offer.PeerName}. / 已拒绝传入传输。");
                await RefreshAllAsync();
            };
            btns.Children.Add(acceptBtn);
            btns.Children.Add(declineBtn);
            stack.Children.Add(btns);

            GuestOffersList.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(10),
                BorderThickness = new Thickness(1.5),
                BorderBrush = new SolidColorBrush(Windows.UI.Color.FromArgb(180, 217, 59, 24)),
                Background = TryThemeBrush("CardBackgroundFillColorDefaultBrush"),
                Child = stack
            });
        }
    }

    private void ApplyPeers(string raw)
    {
        _peers.Clear();
        PeersList.Children.Clear();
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
                            var cand = a.GetString();
                            if (!string.IsNullOrEmpty(cand) && !cand.StartsWith("[fe80:", StringComparison.OrdinalIgnoreCase))
                            {
                                addr = cand;
                                break;
                            }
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

        PeersCountText.Text = $"{_peers.Count} online";
        if (_peers.Count == 0)
        {
            PeersList.Children.Add(new TextBlock
            {
                Text = "No nearby Nearlane devices discovered yet. Ensure both devices are on the same LAN (allow UDP 53318 / mDNS in Windows Firewall), or enter IP:Port above.",
                TextWrapping = TextWrapping.Wrap,
                Opacity = 0.72
            });
            return;
        }

        foreach (var peer in _peers)
        {
            var grid = new Grid { ColumnSpacing = 8, Padding = new Thickness(12, 10, 12, 10) };
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var info = new StackPanel { Spacing = 2 };
            info.Children.Add(new TextBlock { Text = $"{peer.Name} ({(peer.IsFleet ? "My Fleet / 自有设备" : "Guest / 访客")})", FontWeight = FontWeights.SemiBold });
            info.Children.Add(new TextBlock { Text = peer.Address, FontFamily = new FontFamily("Consolas"), FontSize = 12, Opacity = 0.72 });
            grid.Children.Add(info);

            if (!peer.IsFleet)
            {
                var trustBtn = new Button { Content = "Trust / 设为自有" };
                trustBtn.Click += async (_, _) =>
                {
                    ShowBanner($"Pairing request sent to {peer.Name} — verify 6-digit SAS on peer. / 已向 {peer.Name} 发起配对，请在对方确认 6 位验证码。", InfoBarSeverity.Informational);
                    UpdatePollCadence(fast: true);
                    var req = WriteJsonRequest("PairRequest", w => w.WriteString("target_addr", peer.Address));
                    var resp = await Task.Run(() => NearlaneIpcNative.CallJson(req));
                    if (resp.Contains("\"kind\":\"Error\"", StringComparison.Ordinal))
                    {
                        var errText = ExtractIpcErrorMessage(resp);
                        var isMild = errText.Contains("拒绝", StringComparison.Ordinal)
                            || errText.Contains("取消", StringComparison.Ordinal)
                            || errText.Contains("超时", StringComparison.Ordinal)
                            || errText.Contains("declined", StringComparison.OrdinalIgnoreCase)
                            || errText.Contains("rejected", StringComparison.OrdinalIgnoreCase);
                        ShowBanner(
                            $"Pairing failed: {errText}",
                            isMild ? InfoBarSeverity.Warning : InfoBarSeverity.Error);
                    }
                    else
                    {
                        ShowBanner($"Paired {peer.Name} as My Fleet! / 已将 {peer.Name} 设为自有设备（互传免确认）。", InfoBarSeverity.Success);
                    }
                    await RefreshAllAsync();
                };
                Grid.SetColumn(trustBtn, 1);
                grid.Children.Add(trustBtn);
            }

            var selectBtn = new Button { Content = "Select / 选为目标" };
            selectBtn.Click += (_, _) => TargetAddrBox.Text = peer.Address;
            Grid.SetColumn(selectBtn, 2);
            grid.Children.Add(selectBtn);

            var sendBtn = new Button { Content = _staged.Count > 0 ? $"Send ({_staged.Count})" : "Send / 发送" };
            sendBtn.Click += async (_, _) =>
            {
                TargetAddrBox.Text = peer.Address;
                await SendStagedToAsync(peer.Address, peer.SpkiHex);
            };
            Grid.SetColumn(sendBtn, 3);
            grid.Children.Add(sendBtn);

            PeersList.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(10),
                BorderThickness = new Thickness(1),
                BorderBrush = TryThemeBrush("CardStrokeColorDefaultBrush"),
                Background = TryThemeBrush("CardBackgroundFillColorDefaultBrush"),
                Child = grid
            });
        }
    }

    private void ApplyReceivedTexts(string raw)
    {
        ReceivedTextsList.Children.Clear();
        var items = new List<ReceivedTextInfo>();
        try
        {
            using var doc = JsonDocument.Parse(raw);
            if (doc.RootElement.TryGetProperty("data", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var el in arr.EnumerateArray())
                {
                    items.Add(new ReceivedTextInfo(
                        el.TryGetProperty("transfer_id_hex", out var idEl) ? idEl.GetString() ?? "" : "",
                        el.TryGetProperty("peer_name", out var pEl) ? pEl.GetString() ?? "Peer" : "Peer",
                        el.TryGetProperty("kind", out var kEl) ? kEl.GetString() ?? "text" : "text",
                        el.TryGetProperty("text", out var tEl) ? tEl.GetString() ?? "" : ""));
                }
            }
        }
        catch
        {
            // Ignore transient parse errors
        }

        ReceivedTextsPanel.Visibility = items.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        foreach (var item in items)
        {
            var cardStack = new StackPanel { Spacing = 8, Padding = new Thickness(12) };
            var top = new Grid { ColumnSpacing = 8 };
            top.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            top.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            top.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            top.Children.Add(new TextBlock
            {
                Text = $"{item.PeerName} · [{(item.Kind == "clipboard" ? "Clipboard / 剪贴板" : "Text / 文本")}]",
                FontWeight = FontWeights.SemiBold,
                VerticalAlignment = VerticalAlignment.Center
            });

            var copyBtn = new Button { Content = "Copy / 复制" };
            copyBtn.Click += (_, _) =>
            {
                var pkg = new DataPackage();
                pkg.SetText(item.Text);
                Clipboard.SetContent(pkg);
                ShowBanner("Copied received text to clipboard.", InfoBarSeverity.Success);
            };
            Grid.SetColumn(copyBtn, 1);
            top.Children.Add(copyBtn);

            var dismissBtn = new Button { Content = "Dismiss / 关闭" };
            dismissBtn.Click += async (_, _) =>
            {
                var req = WriteJsonRequest("DismissText", w => w.WriteString("transfer_id_hex", item.TransferIdHex));
                await Task.Run(() => NearlaneIpcNative.CallJson(req));
                await RefreshAllAsync();
            };
            Grid.SetColumn(dismissBtn, 2);
            top.Children.Add(dismissBtn);

            cardStack.Children.Add(top);
            cardStack.Children.Add(new TextBlock
            {
                Text = item.Text,
                FontFamily = new FontFamily("Consolas"),
                TextWrapping = TextWrapping.Wrap,
                IsTextSelectionEnabled = true
            });

            ReceivedTextsList.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(10),
                BorderThickness = new Thickness(1),
                BorderBrush = TryThemeBrush("CardStrokeColorDefaultBrush"),
                Background = TryThemeBrush("CardBackgroundFillColorDefaultBrush"),
                Child = cardStack
            });
        }
    }

    private void RebuildStagedUi()
    {
        StagedList.Children.Clear();
        StagedPanel.Visibility = _staged.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        StagedHeader.Text = $"Selection / 待发送队列 ({_staged.Count})";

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
            };
            Grid.SetColumn(rmBtn, 1);
            row.Children.Add(rmBtn);

            StagedList.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(8),
                BorderThickness = new Thickness(1),
                BorderBrush = TryThemeBrush("CardStrokeColorDefaultBrush"),
                Child = row
            });
        }
        _ = RefreshAllAsync();
    }

    private void OnDragOver(object sender, DragEventArgs e)
    {
        if (e.DataView.Contains(StandardDataFormats.StorageItems))
        {
            e.AcceptedOperation = DataPackageOperation.Copy;
        }
    }

    private async void OnDrop(object sender, DragEventArgs e)
    {
        if (!e.DataView.Contains(StandardDataFormats.StorageItems)) return;
        var items = await e.DataView.GetStorageItemsAsync();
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
            ShowBanner($"Added {added} dropped item(s) to send queue.");
        }
    }

    private async void OnVisibilityChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_suppressVisibilityEvent) return;
        if (VisibilityCombo.SelectedItem is ComboBoxItem item && item.Tag is string mode)
        {
            var req = WriteJsonRequest("SetVisibility", w => w.WriteString("mode", mode));
            await Task.Run(() => NearlaneIpcNative.CallJson(req));
            ShowBanner($"Visibility updated: {mode}");
            await RefreshAllAsync();
        }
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
            PrimaryButtonText = "Add to Queue / 加入队列",
            CloseButtonText = "Cancel / 取消",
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
                var fileName = $"nearlane-clipboard-{DateTimeOffset.UtcNow.ToUnixTimeSeconds()}.png";
                var folder = await StorageFolder.GetFolderFromPathAsync(Path.GetTempPath());
                var file = await folder.CreateFileAsync(fileName, CreationCollisionOption.ReplaceExisting);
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

        UpdatePollCadence(fast: true);
        ShowBanner($"Sending {snapshot.Count} item(s) to {targetAddr}… / 正在发送…");

        var sendTask = Task.Run(() =>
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

        // Kick an early refresh so the live progress card appears promptly while SendFiles streams.
        _ = Task.Delay(250).ContinueWith(_ => DispatcherQueue.TryEnqueue(() => _ = RefreshAllAsync()));

        var result = await sendTask;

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
            await RefreshAllAsync();
        }
        else
        {
            var errMsg = ExtractIpcErrorMessage(result.Item2);
            ShowBanner($"Send failed / 发送失败: {errMsg}", InfoBarSeverity.Error);
            await RefreshAllAsync();
        }
    }

    private void OnCopyAddrClick(object sender, RoutedEventArgs e)
    {
        if (string.IsNullOrEmpty(_primaryLanAddress)) return;
        var pkg = new DataPackage();
        pkg.SetText(_primaryLanAddress);
        Clipboard.SetContent(pkg);
        ShowBanner($"Copied local address: {_primaryLanAddress}", InfoBarSeverity.Success);
    }

    private void OnOpenRecvClick(object sender, RoutedEventArgs e) => OpenReceiveFolder();

    private static void OpenReceiveFolder()
    {
        var recvDir = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            "Downloads",
            "Nearlane");
        Directory.CreateDirectory(recvDir);
        Process.Start(new ProcessStartInfo
        {
            FileName = "explorer.exe",
            Arguments = $"\"{recvDir}\"",
            UseShellExecute = true
        });
    }

    private async void OnRefreshClick(object sender, RoutedEventArgs e) => await RefreshAllAsync();

    private async void OnRestartDaemonClick(object sender, RoutedEventArgs e)
    {
        try
        {
            if (_managedDaemon is not null && !_managedDaemon.HasExited)
            {
                _managedDaemon.Kill(entireProcessTree: true);
            }
        }
        catch { }
        _managedDaemon = null;
        ShowBanner("Restarting local nearlaned engine...");
        await EnsureDaemonRunningAsync();
        await RefreshAllAsync();
    }

    private async void OnCheckUpdatesClick(object sender, RoutedEventArgs e) => await CheckUpdatesManualAsync();

    private async Task CheckUpdatesManualAsync()
    {
        ShowBanner("Checking GitHub Releases...");
        try
        {
            using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(10) };
            http.DefaultRequestHeaders.UserAgent.ParseAdd($"Nearlane-Windows/{CurrentVersion}");
            http.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
            var body = await http.GetStringAsync("https://api.github.com/repos/amemiya02/nearlane/releases/latest");
            using var doc = JsonDocument.Parse(body);
            var tag = doc.RootElement.TryGetProperty("tag_name", out var t) ? (t.GetString() ?? "").TrimStart('v') : CurrentVersion;
            var htmlUrl = doc.RootElement.TryGetProperty("html_url", out var h) ? h.GetString() ?? ReleasesUrl : ReleasesUrl;
            var newer = CompareSemver(tag, CurrentVersion) > 0;
            if (newer)
            {
                ShowBanner($"New version v{tag} available (current v{CurrentVersion}). Opening GitHub Releases...", InfoBarSeverity.Success);
                await Launcher.LaunchUriAsync(new Uri(htmlUrl));
            }
            else
            {
                ShowBanner($"You're up to date (v{CurrentVersion}).", InfoBarSeverity.Success);
            }
        }
        catch (Exception ex)
        {
            ShowBanner($"Update check failed: {ex.Message}", InfoBarSeverity.Warning);
        }
    }

    private static int CompareSemver(string a, string b)
    {
        static int[] Parse(string s) => s.TrimStart('v').Split('.')
            .Select(p => int.TryParse(new string(p.TakeWhile(char.IsDigit).ToArray()), out var n) ? n : 0)
            .ToArray();
        var pa = Parse(a);
        var pb = Parse(b);
        var len = Math.Max(pa.Length, pb.Length);
        for (var i = 0; i < len; i++)
        {
            var va = i < pa.Length ? pa[i] : 0;
            var vb = i < pb.Length ? pb[i] : 0;
            if (va != vb) return va.CompareTo(vb);
        }
        return 0;
    }

    private async void OnOpenPairingClick(object sender, RoutedEventArgs e)
    {
        var resp = await Task.Run(() => NearlaneIpcNative.CallJson("""{"method":"PairOpen"}"""));
        OutputBox.Text = resp;

        string? qrUri = null;
        int expires = 120;
        try
        {
            using var doc = JsonDocument.Parse(resp);
            if (doc.RootElement.TryGetProperty("kind", out var kind) && kind.GetString() == "PairingStarted" &&
                doc.RootElement.TryGetProperty("data", out var data))
            {
                qrUri = data.TryGetProperty("qr_uri", out var u) ? u.GetString() : null;
                if (data.TryGetProperty("expires_in_secs", out var ex)) expires = ex.GetInt32();
            }
        }
        catch { }

        if (string.IsNullOrEmpty(qrUri))
        {
            ShowBanner($"Pairing failed: {ExtractIpcErrorMessage(resp)}", InfoBarSeverity.Error);
            return;
        }

        ShowBanner($"Pairing window opened ({expires}s). / 配对窗口已开启（{expires}秒）");
        var uriBox = new TextBox
        {
            Text = qrUri,
            IsReadOnly = true,
            TextWrapping = TextWrapping.Wrap,
            FontFamily = new FontFamily("Consolas"),
            FontSize = 12
        };
        var joinBox = new TextBox
        {
            PlaceholderText = "Paste another device's nearlane://pair?... URI to join / 粘贴对方配对链接以加入",
            FontFamily = new FontFamily("Consolas"),
            FontSize = 12
        };

        var body = new StackPanel { Spacing = 10 };
        body.Children.Add(new TextBlock
        {
            Text = $"Share this URI with another Nearlane device within {expires}s:\n请在 {expires} 秒内将下方链接发给另一台设备：",
            TextWrapping = TextWrapping.Wrap
        });
        body.Children.Add(uriBox);
        body.Children.Add(new TextBlock
        {
            Text = "Or paste another device's pairing URI to join its Fleet:\n或粘贴对方的配对链接加入自有设备：",
            TextWrapping = TextWrapping.Wrap,
            Margin = new Thickness(0, 6, 0, 0)
        });
        body.Children.Add(joinBox);

        var dialog = new ContentDialog
        {
            Title = "Pair Device / 配对新设备",
            Content = body,
            PrimaryButtonText = "Copy URI / 复制链接",
            SecondaryButtonText = "Join / 加入配对",
            CloseButtonText = "Close / 关闭",
            XamlRoot = Content.XamlRoot
        };
        var res = await dialog.ShowAsync();
        if (res == ContentDialogResult.Primary)
        {
            var pkg = new DataPackage();
            pkg.SetText(qrUri);
            Clipboard.SetContent(pkg);
            ShowBanner("Copied pairing URI to clipboard. / 已复制配对链接。", InfoBarSeverity.Success);
        }
        else if (res == ContentDialogResult.Secondary)
        {
            var targetUri = joinBox.Text.Trim();
            if (string.IsNullOrEmpty(targetUri))
            {
                ShowBanner("Please paste a nearlane://pair?... URI first. / 请先粘贴配对链接。", InfoBarSeverity.Warning);
                return;
            }
            ShowBanner("Pairing with peer... / 正在配对…");
            var joinReq = WriteJsonRequest("PairJoinQr", w => w.WriteString("qr_uri", targetUri));
            var joinResp = await Task.Run(() => NearlaneIpcNative.CallJson(joinReq));
            OutputBox.Text = joinResp;
            if (joinResp.Contains("\"kind\":\"Error\""))
            {
                ShowBanner($"Pairing failed: {ExtractIpcErrorMessage(joinResp)}", InfoBarSeverity.Error);
            }
            else
            {
                ShowBanner("Device paired into My Fleet! / 已成功加入自有设备名册！", InfoBarSeverity.Success);
                await RefreshAllAsync();
            }
        }
    }

    private async void OnExportDiagClick(object sender, RoutedEventArgs e)
    {
        var outPath = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            "Downloads",
            "nearlane-diag.json");
        var req = WriteJsonRequest("DiagExport", w => w.WriteString("output_path", outPath));
        var resp = await Task.Run(() => NearlaneIpcNative.CallJson(req));
        OutputBox.Text = resp;
        if (resp.Contains("\"kind\":\"Error\""))
        {
            ShowBanner($"Diagnostics export failed: {ExtractIpcErrorMessage(resp)}", InfoBarSeverity.Error);
        }
        else
        {
            ShowBanner($"Diagnostics exported to {outPath}", InfoBarSeverity.Success);
        }
    }
}
