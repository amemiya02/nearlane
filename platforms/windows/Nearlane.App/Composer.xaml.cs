using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace Nearlane.App;

/// Collects files and a message for one device.
public sealed partial class Composer : UserControl
{
    public Composer() => InitializeComponent();

    AppModel Model => App.Model;

    public async void AddFiles() => Model.Add(await Shell.PickFiles());

    public async void AddFolder()
    {
        if (await Shell.PickFolder() is { } folder) Model.Add([folder]);
    }

    public async void Paste() => await Shell.Paste(Model);

    /// Text goes to the cursor as usual. Files and pictures become part of the draft.
    async void PasteIntoMessage(object sender, TextControlPasteEventArgs e)
    {
        if (Shell.ClipboardHasText) return;
        e.Handled = true;
        await Shell.Paste(Model);
    }

    void SendByKey(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs e)
    {
        e.Handled = true;
        Send();
    }

    void Send() => _ = Model.SendDraft();

    void Remove(object sender, RoutedEventArgs e) => Model.Draft.Files.Remove((DraftFile)((Button)sender).Tag);
}
