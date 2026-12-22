using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;
using Windows.Win32;
using Windows.Win32.Foundation;

namespace Nearlane.App;

/// Devices on the left, sending and activity on the right.
public sealed partial class MainWindow : Window
{
    ContentDialog? dialog;
    Task dialogClosed = Task.CompletedTask;
    readonly TaskCompletionSource loaded = new();

    public MainWindow()
    {
        InitializeComponent();
        SettingsKey.Key = (VirtualKey)188;
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(Bar);
        AppWindow.SetIcon("Assets/Nearlane.ico");
        var scale = PInvoke.GetDpiForWindow((HWND)Handle) / 96.0;
        AppWindow.Resize(new() { Width = (int)(900 * scale), Height = (int)(680 * scale) });
        if (AppWindow.Presenter is OverlappedPresenter presenter)
        {
            presenter.PreferredMinimumWidth = (int)(420 * scale);
            presenter.PreferredMinimumHeight = (int)(420 * scale);
        }
        AppWindow.Closing += (_, e) =>
        {
            // The app keeps receiving. The symbol next to the clock ends it.
            e.Cancel = true;
            AppWindow.Hide();
        };
        Activated += (_, e) => IsInFront = e.WindowActivationState != WindowActivationState.Deactivated;
        Model.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(AppModel.Recipient) && !ShowsSettings) Navigation.SelectedItem = Model.Recipient;
        };
        Navigation.Loaded += (_, _) => Navigation.SelectedItem = Model.Recipient;
        Root.Loaded += (_, _) => loaded.TrySetResult();
#if DEBUG
        Root.Loaded += (_, _) =>
        {
            if (Recording.Opens == "settings") ShowSettings();
            if (Recording.Opens == "pairing") ShowPairing();
        };
#endif
    }

    AppModel Model => App.Model;
    nint Handle => WinRT.Interop.WindowNative.GetWindowHandle(this);

    /// Whether the user is looking.
    public bool IsInFront { get; private set; }

    public void BringToFront()
    {
        if (AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized } presenter) presenter.Restore();
        AppWindow.Show();
        Activate();
        PInvoke.SetForegroundWindow((HWND)Handle);
    }

    public static bool IsSet(Problem? problem) => problem is not null;
    public static InfoBarSeverity SeverityOf(Problem? problem) => problem?.IsSerious == true ? InfoBarSeverity.Error : InfoBarSeverity.Warning;

    public static Visibility CanFix(Problem? problem) => App.Unless(problem is not { Fix: not Fix.None });
    public static string FixOf(Problem? problem) => problem?.Fix == Fix.Restart ? Words.ProblemEngineRestart : Words.ActionSettings;

    void FixProblem()
    {
        if (Model.Problem?.Fix == Fix.Restart) Model.Restart();
        else Shell.OpenNetworkSettings();
    }

    public static string VisibilityOf(ThisDevice? device) => device?.Visibility switch
    {
        Discoverability.Everyone => Words.VisibilityEveryone,
        Discoverability.FleetOnly => Words.VisibilityFleetOnly,
        Discoverability.Stealth => Words.VisibilityStealth,
        _ => "",
    };

    // MARK: Devices

    void Choose(NavigationView sender, NavigationViewItemInvokedEventArgs e)
    {
        if (e.InvokedItemContainer?.Tag is SettingsItem) ShowSettings();
        else if (e.InvokedItemContainer?.Tag is PairItem) Pair();
        else if (e.InvokedItemContainer?.Tag is DeviceRow device)
        {
            HideSettings();
            Model.Recipient = device;
        }
    }

    void TogglePane(TitleBar sender, object e) => Navigation.IsPaneOpen = !Navigation.IsPaneOpen;

    void PairDevice(object sender, RoutedEventArgs e)
    {
        var device = (DeviceRow)((MenuFlyoutItem)sender).Tag;
        StartPairing(pairing => pairing.Begin(device.Id));
    }

    /// Asks before a device loses its trust, on all of the user's devices.
    async void RemoveDevice(object sender, RoutedEventArgs e)
    {
        var device = (DeviceRow)((MenuFlyoutItem)sender).Tag;
        var question = new ContentDialog
        {
            Title = Words.DeviceRemoveTitle(device.Name),
            Content = new TextBlock { Text = Words.DeviceRemoveBody, TextWrapping = TextWrapping.Wrap },
            PrimaryButtonText = Words.ActionRemove,
            CloseButtonText = Words.ActionCancel,
            DefaultButton = ContentDialogButton.Close,
        };
        if (await Show(question) == ContentDialogResult.Primary) await Model.RemoveDevice(device);
    }

    // MARK: Pairing

    PairingDialog ShowPairing()
    {
        if (dialog is PairingDialog open) return open;
        var pairing = new PairingDialog();
        Open();
        return pairing;
        // Not a discarded task, which would hide errors.
        async void Open() => await Show(pairing);
    }

    async void StartPairing(Action<PairingDialog> begin)
    {
        await Model.EndFinishedPairing();
        begin(ShowPairing());
    }

    void Pair() => StartPairing(_ => { });

    public void OfferPairing(string link) => StartPairing(pairing => pairing.Enter(link));

    /// Shows what becomes of a question that the user has just answered, maybe in a notification.
    public void FollowPairing()
    {
        BringToFront();
        ShowPairing();
    }

    /// Only one dialog can be open, and the one before takes a moment to close. So does the window to load.
    async Task<ContentDialogResult> Show(ContentDialog next)
    {
        var (before, closed) = (dialogClosed, new TaskCompletionSource());
        dialogClosed = closed.Task;
        dialog?.Hide();
        dialog = next;
        await before;
        await loaded.Task;
        next.XamlRoot = Root.XamlRoot;
        next.Style = (Style)Application.Current.Resources["DefaultContentDialogStyle"];
        try
        {
            return await next.ShowAsync();
        }
        finally
        {
            if (dialog == next) dialog = null;
            closed.SetResult();
        }
    }

    // MARK: Settings

    bool ShowsSettings => SettingsPlace.Content is not null;

    public void ShowSettings()
    {
        SettingsPlace.Content ??= new SettingsView();
        Activity.Visibility = Visibility.Collapsed;
        Bar.IsBackButtonVisible = true;
        Navigation.SelectedItem = Model.Footer[0];
    }

    void HideSettings()
    {
        SettingsPlace.Content = null;
        Activity.Visibility = Visibility.Visible;
        Bar.IsBackButtonVisible = false;
        Navigation.SelectedItem = Model.Recipient;
    }

    void GoBack(TitleBar sender, object e) => HideSettings();

    // MARK: Activity

    void ShowMenu(UIElement sender, ContextRequestedEventArgs e)
    {
        // The keyboard asks at the row, the mouse at what is in it.
        var source = e.OriginalSource as FrameworkElement;
        if ((source as ListViewItem)?.Content is not TransferRow && source?.DataContext is not TransferRow) return;
        TransferView.ShowMenu((source as ListViewItem)?.Content as TransferRow ?? (TransferRow)source!.DataContext, source!, e);
        e.Handled = true;
    }

    void ClearFinished() => _ = Model.ClearFinished();

    void ForgetFailure(InfoBar sender, object e) => Model.Failure = null;

    // MARK: Dropping

    void WelcomeDrop(object sender, DragEventArgs e) => Welcome(e, Model.Recipient?.To);

    void WelcomeDropOnDevice(object sender, DragEventArgs e)
    {
        Welcome(e, Words.ComposeDropOn(((DeviceRow)((FrameworkElement)sender).Tag).Name));
        e.Handled = true;
    }

    static void Welcome(DragEventArgs e, string? caption)
    {
        if (caption is null || !e.DataView.Contains(StandardDataFormats.StorageItems)) return;
        e.AcceptedOperation = DataPackageOperation.Copy;
        e.DragUIOverride.Caption = caption;
    }

    async void AddDropped(object sender, DragEventArgs e)
    {
        if (!e.DataView.Contains(StandardDataFormats.StorageItems)) return;
        HideSettings();
        Model.Add(await Shell.Files(e.DataView));
    }

    /// Files dropped on a device are sent at once.
    async void SendDropped(object sender, DragEventArgs e)
    {
        if (!e.DataView.Contains(StandardDataFormats.StorageItems)) return;
        e.Handled = true;
        var device = (DeviceRow)((FrameworkElement)sender).Tag;
        await Model.Send(device, Model.Readable(await Shell.Files(e.DataView)));
    }

    // MARK: Keys

    void AddFilesByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e) => Do(e, HideSettings, Compose.AddFiles);
    void AddFolderByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e) => Do(e, HideSettings, Compose.AddFolder);
    void PasteByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e) => Do(e, HideSettings, Compose.Paste);
    void PairByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e) => Do(e, Pair);
    void ShowReceivedByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e) => Do(e, ShowReceived);
    void ClearByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e) => Do(e, ClearFinished);
    void ShowSettingsByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e) => Do(e, ShowSettings);
    void GoBackByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e) => Do(e, HideSettings);

    static void Do(KeyboardAcceleratorInvokedEventArgs e, params Action[] actions)
    {
        e.Handled = true;
        foreach (var action in actions) action();
    }

    public void ShowReceived()
    {
        if (Model.ThisDevice is { } device) Shell.OpenFolder(device.ReceiveDir);
    }
}
