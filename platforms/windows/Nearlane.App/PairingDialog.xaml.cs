using System.ComponentModel;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media.Imaging;
using QRCoder;

namespace Nearlane.App;

/// Makes another device one of the user's own.
public sealed partial class PairingDialog : ContentDialog
{
    readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromSeconds(1) };
    Invitation? shown;
    bool hasAsked, isAsking, isStarting;

    public PairingDialog()
    {
        InitializeComponent();
        Ways.SelectedItem = ShowWay;
        timer.Tick += (_, _) => Refresh();
        Opened += (_, _) =>
        {
            Model.PropertyChanged += Follow;
            timer.Start();
            Refresh();
        };
        Closed += (_, _) =>
        {
            Model.PropertyChanged -= Follow;
            timer.Stop();
            Model.Failure = null;
            _ = Model.EndPairing();
        };
    }

    AppModel Model => App.Model;

    public static bool IsSet(string? text) => text is not null;

    /// Begins with an invitation that was opened as a link. It only fills in the field.
    public void Enter(string link)
    {
        Link.Text = link;
        Ways.SelectedItem = EnterWay;
    }

    /// Pairs with a device nearby, its address or its invitation.
    public async void Begin(string to)
    {
        Model.Failure = null;
        isStarting = true;
        Refresh();
        if (await Model.Pair(to)) return;
        isStarting = false;
        Refresh();
    }

    void Follow(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(AppModel.Pairing)) Refresh();
    }

    void Refresh()
    {
        var attempt = Model.Pairing?.Attempt;
        if (attempt is not null) isStarting = false;
        var status = isStarting ? PairingStatus.Connecting : attempt?.Status;
        // Without a code there is nothing to compare here, only on the other device.
        if (status is PairingStatus.Comparing && string.IsNullOrEmpty(attempt!.Code)) status = PairingStatus.Waiting;
        Show(Choice, status is null);
        Show(Attempt, status is not null);
        if (status is { } current) ShowAttempt(current, attempt);
        else ShowChoice();
    }

    void ShowAttempt(PairingStatus status, PairingAttempt? attempt)
    {
        var name = attempt?.PeerName ?? "";
        var code = status is PairingStatus.Comparing or PairingStatus.Waiting ? attempt?.Code : null;
        // What follows an attempt starts from the beginning.
        hasAsked = isAsking = false;
        shown = null;
        Show(Busy, status is PairingStatus.Connecting or PairingStatus.Waiting);
        Show(Paired, status is PairingStatus.Paired);
        Show(Failed, status is PairingStatus.Failed);
        Show(Compare, status is PairingStatus.Comparing);
        Show(Retry, status is PairingStatus.Failed);
        Show(Code, !string.IsNullOrEmpty(code));
        Code.Text = Format.Code(code);
        AutomationProperties.SetName(Code, Format.Digits(code));
        Status.Text = status switch
        {
            PairingStatus.Connecting => Words.PairConnecting,
            PairingStatus.Comparing => Words.PairCompare(name),
            PairingStatus.Waiting => Words.PairWaiting(name),
            PairingStatus.Paired => Words.PairDone(name),
            _ => attempt?.Error?.Explanation ?? Words.ErrorInternal,
        };
    }

    void ShowChoice()
    {
        var shows = Ways.SelectedItem == ShowWay;
        var invitation = Model.Pairing?.Invitation;
        // The engine forgets an invitation once it has expired.
        var isValid = invitation is not null && invitation.ExpiresAtMs > DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        if (isValid) isAsking = false;
        if (shows && !isValid && !hasAsked) ShowNewInvitation();
        Show(ShowPanel, shows);
        Show(EnterPanel, !shows);
        Show(Picture, isValid);
        Show(PictureRing, !isValid && isAsking);
        Show(Expired, !isValid && !isAsking && shown is not null);
        Show(Renew, !isValid && !isAsking);
        Show(CopyLink, isValid);
        Start.IsEnabled = Link.Text.Trim() != "";
        if (isValid && invitation != shown)
        {
            shown = invitation;
            Draw(invitation!.Uri);
        }
    }

    async void Draw(string text)
    {
        using var data = QRCodeGenerator.GenerateQrCode(text, QRCodeGenerator.ECCLevel.M);
        // Large enough to stay sharp on every screen.
        var picture = new PngByteQRCode(data).GetGraphic(16, drawQuietZones: false);
        var image = new BitmapImage();
        await image.SetSourceAsync(new MemoryStream(picture).AsRandomAccessStream());
        Picture.Source = image;
    }

    static void Show(UIElement element, bool isVisible) =>
        element.Visibility = isVisible ? Visibility.Visible : Visibility.Collapsed;

    async void ShowNewInvitation()
    {
        hasAsked = isAsking = true;
        Model.Failure = null;
        if (await Model.ShowInvitation()) return;
        isAsking = false;
        Refresh();
    }

    void Renewed()
    {
        ShowNewInvitation();
        Refresh();
    }

    void ChangeWay(SelectorBar sender, SelectorBarSelectionChangedEventArgs e) => Refresh();

    async void Copy()
    {
        if (!Shell.Copy(shown!.Uri)) return;
        CopyLink.Content = Words.ActionCopied;
        await Task.Delay(TimeSpan.FromSeconds(2));
        CopyLink.Content = Words.PairCopyLink;
    }

    void StartWithLink()
    {
        if (Link.Text.Trim() is { Length: > 0 } link) Begin(link);
    }

    void StartByKey(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key != Windows.System.VirtualKey.Enter) return;
        e.Handled = true;
        StartWithLink();
    }

    void Match() => _ = Model.ConfirmPairing();

    /// Ends this attempt, which leads back to the beginning.
    void Differ() => _ = Model.EndPairing();
}
