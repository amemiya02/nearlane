using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Nearlane.App;

/// The name of a device, and what goes on with it.
public sealed partial class DeviceLabel : UserControl
{
    public static readonly DependencyProperty RowProperty =
        DependencyProperty.Register(nameof(Row), typeof(DeviceRow), typeof(DeviceLabel), new PropertyMetadata(null));

    public DeviceLabel() => InitializeComponent();

    public DeviceRow Row
    {
        get => (DeviceRow)GetValue(RowProperty);
        set => SetValue(RowProperty, value);
    }
}
