using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Nearlane.App;

/// How the entries of the pane look, by what they are.
public sealed partial class PaneTemplates : DataTemplateSelector
{
    public DataTemplate? Text { get; set; }
    public DataTemplate? Hint { get; set; }
    public DataTemplate? Pair { get; set; }
    public DataTemplate? Own { get; set; }
    public DataTemplate? Nearby { get; set; }
    public DataTemplate? Settings { get; set; }

    protected override DataTemplate? SelectTemplateCore(object item) => item switch
    {
        PaneText => Text,
        PaneHint => Hint,
        PairItem => Pair,
        DeviceRow { IsOwn: true } => Own,
        SettingsItem => Settings,
        _ => Nearby,
    };

    protected override DataTemplate? SelectTemplateCore(object item, DependencyObject container) => SelectTemplateCore(item);
}
