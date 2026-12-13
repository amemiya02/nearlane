using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;

namespace Nearlane.App;

/// <summary>
/// Nearlane WinUI 3 main window (C# 15 / .NET 11 Native AOT, §3.3, §4.1, §7.2).
/// Enables Mica backdrop on Windows 11 23H2+ and gracefully degrades on Windows 10 22H2 (D4).
/// </summary>
public sealed partial class MainWindow : Window
{
    public MainWindow()
    {
        InitializeComponent();
        if (MicaController.IsSupported())
        {
            SystemBackdrop = new MicaBackdrop();
        }
        RefreshStatus();
    }

    private void RefreshStatus()
    {
        var resp = NearlaneIpcNative.CallJson("""{"method":"Status"}""");
        StatusText.Text = "Connected to nearlaned (Named Pipe IPC, current-user DACL)";
        OutputBox.Text = resp;
    }

    private void OnRefreshClick(object sender, RoutedEventArgs e) => RefreshStatus();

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
        var escaped = outPath.Replace("\\", "\\\\");
        OutputBox.Text = NearlaneIpcNative.CallJson(
            $$"""{"method":"DiagExport","params":{"output_path":"{{escaped}}"}}""");
    }
}
