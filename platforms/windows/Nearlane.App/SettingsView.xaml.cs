using System.ComponentModel;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace Nearlane.App;

public sealed partial class SettingsView : UserControl
{
    string name = "";

    public SettingsView()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            Model.PropertyChanged += Follow;
            LoginSwitch.IsOn = Shell.OpensAtLogin;
            ReportButton.Content = Words.SettingsReport;
            Refresh();
        };
        Unloaded += (_, _) =>
        {
            Model.PropertyChanged -= Follow;
            SaveName();
        };
    }

    AppModel Model => App.Model;

    /// In the order of the enumeration.
    /// An array, because WinUI cannot read every kind of list.
    string[] Visibilities { get; } = [Words.VisibilityEveryone, Words.VisibilityFleetOnly, Words.VisibilityStealth];

    void Follow(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(AppModel.ThisDevice)) Refresh();
    }

    void Refresh()
    {
        if (Model.ThisDevice is not { } device) return;
        // Other news must not undo what is being typed.
        if (device.Name != name) NameField.Text = name = device.Name;
        VisibilityChoice.SelectedIndex = (int)device.Visibility;
        HiddenHint.Visibility = App.Unless(device.Visibility != Discoverability.Stealth);
        Addresses.Text = string.Join('\n', device.Addresses.Select(address =>
            address.Ip.Contains(':') ? $"[{address.Ip}]:{device.Port}" : $"{address.Ip}:{device.Port}"));
    }

    async void SaveName()
    {
        var edited = NameField.Text.Trim();
        if (edited == name) return;
        if (edited == "" || !await Model.SetName(edited)) NameField.Text = name;
    }

    void SaveNameByKey(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key == Windows.System.VirtualKey.Enter) SaveName();
    }

    async void ChangeFolder()
    {
        if (await Shell.PickFolder() is { } folder) await Model.SetReceiveDir(folder);
    }

    void ChangeLogin()
    {
        if (LoginSwitch.IsOn != Shell.OpensAtLogin) Shell.OpensAtLogin = LoginSwitch.IsOn;
    }

    async void ChangeVisibility(object sender, SelectionChangedEventArgs e)
    {
        // Also raised while the choice is being replaced, with nothing selected.
        if (Model.ThisDevice is not { } device || VisibilityChoice.SelectedIndex < 0) return;
        var chosen = (Discoverability)VisibilityChoice.SelectedIndex;
        if (chosen != device.Visibility && !await Model.SetVisibility(chosen)) VisibilityChoice.SelectedIndex = (int)device.Visibility;
    }

    async void ExportReport()
    {
        if (await Shell.PickReport() is { } path && await Model.ExportReport(path)) ReportButton.Content = Words.SettingsReportSaved;
    }
}
