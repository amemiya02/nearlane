using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Nearlane.App;

/// Copies text and says that it worked, for a moment.
public sealed partial class CopyButton : Button
{
    public static readonly DependencyProperty TextProperty =
        DependencyProperty.Register(nameof(Text), typeof(string), typeof(CopyButton), new PropertyMetadata(""));

    readonly FontIcon icon = new() { FontSize = 16 };
    readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromSeconds(2) };

    public CopyButton()
    {
        Content = icon;
        Say(Words.ActionCopy, "\uE8C8");
        Click += (_, _) =>
        {
            if (!Shell.Copy(Text)) return;
            Say(Words.ActionCopied, "\uE73E");
            timer.Start();
        };
        timer.Tick += (_, _) =>
        {
            timer.Stop();
            Say(Words.ActionCopy, "\uE8C8");
        };
    }

    public string Text
    {
        get => (string)GetValue(TextProperty);
        set => SetValue(TextProperty, value);
    }

    void Say(string label, string symbol)
    {
        icon.Glyph = symbol;
        ToolTipService.SetToolTip(this, label);
        AutomationProperties.SetName(this, label);
    }
}
