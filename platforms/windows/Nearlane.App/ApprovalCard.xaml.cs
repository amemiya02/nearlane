using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Nearlane.App;

/// A question that only the user can answer.
public sealed partial class ApprovalCard : UserControl
{
    public static readonly DependencyProperty RowProperty =
        DependencyProperty.Register(nameof(Row), typeof(ApprovalRow), typeof(ApprovalCard), new PropertyMetadata(null));

    readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromSeconds(1) };

    public ApprovalCard()
    {
        InitializeComponent();
        timer.Tick += (_, _) => Row?.Tick();
    }

    public ApprovalRow Row
    {
        get => (ApprovalRow)GetValue(RowProperty);
        set => SetValue(RowProperty, value);
    }

    void Start() => timer.Start();
    void Stop() => timer.Stop();

    void Accept() => _ = App.Model.Answer(Row.Id, accept: true);
    void Decline(SplitButton sender, SplitButtonClickEventArgs e) => _ = App.Model.Answer(Row.Id, accept: false);
    void Block() => _ = App.Model.Answer(Row.Id, accept: false, block: true);
}
