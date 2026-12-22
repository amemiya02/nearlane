using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace Nearlane.App;

/// One transfer or message, with everything that can be done about it.
public sealed partial class TransferView : UserControl
{
    public static readonly DependencyProperty RowProperty =
        DependencyProperty.Register(nameof(Row), typeof(TransferRow), typeof(TransferView), new PropertyMetadata(null));

    public TransferView() => InitializeComponent();

    public TransferRow Row
    {
        get => (TransferRow)GetValue(RowProperty);
        set => SetValue(RowProperty, value);
    }

    void OpenLink() => Shell.Open(Row.Link!);
    void ShowFiles() => Shell.Reveal(Row.Value.Saved[0]);
    void Retry() => _ = App.Model.Retry(Row);
    void Cancel() => _ = App.Model.Cancel(Row);

    /// Everything that can be done with a transfer, for a right click or the menu key.
    public static void ShowMenu(TransferRow row, FrameworkElement at, ContextRequestedEventArgs request)
    {
        var menu = new MenuFlyout();
        void Add(bool isPossible, string text, Action action)
        {
            if (!isPossible) return;
            var item = new MenuFlyoutItem { Text = text };
            item.Click += (_, _) => action();
            menu.Items.Add(item);
        }
        Add(row.HasLink, Words.ActionOpen, () => Shell.Open(row.Link!));
        Add(row.HasText, Words.ActionCopy, () => _ = Shell.Copy(row.Message));
        Add(row.Value.Saved.Count == 1, Words.ActionOpen, () => Shell.OpenFile(row.Value.Saved[0]));
        Add(row.HasFiles, Words.ActionShowInFolder, () => Shell.Reveal(row.Value.Saved[0]));
        Add(row.CanRetry, Words.ActionRetry, () => _ = App.Model.Retry(row));
        Add(row.CanCancel, Words.ActionCancel, () => _ = App.Model.Cancel(row));
        Add(row.CanDismiss, Words.ActionDismiss, () => _ = App.Model.Dismiss(row));
        if (request.TryGetPosition(at, out var point)) menu.ShowAt(at, point);
        else menu.ShowAt(at);
    }
}
