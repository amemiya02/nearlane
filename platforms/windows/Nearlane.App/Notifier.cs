using System.Runtime.InteropServices;
using Microsoft.Windows.AppNotifications;
using Microsoft.Windows.AppNotifications.Builder;

namespace Nearlane.App;

/// Tells about questions, arrivals and failures while the user looks elsewhere.
public sealed class Notifier
{
    readonly AppNotificationManager manager = AppNotificationManager.Default;
    readonly bool works;

    public Notifier(Microsoft.UI.Dispatching.DispatcherQueue queue)
    {
        // Windows shows none for apps that run as administrator.
        if (!AppNotificationManager.IsSupported()) return;
        // Has to come before registering, or Windows starts the app again for every click.
        manager.NotificationInvoked += (_, e) =>
        {
            var arguments = new Dictionary<string, string>(e.Arguments);
            queue.TryEnqueue(() => Handle(arguments));
        };
        try
        {
            manager.Register();
            works = true;
        }
        catch (Exception error)
        {
            // Whatever the reason, the app is of use without them.
            App.Note($"There are no notifications: {error}");
        }
    }

    /// Removes the notifications, which nobody could answer any more.
    public async Task Stop()
    {
        if (!works) return;
        await manager.RemoveAllAsync();
        manager.Unregister();
    }

    public void Tell(News news)
    {
        if (!works) return;
        try
        {
            // Those that are gone already do not matter.
            foreach (var id in news.Settled) _ = manager.RemoveByTagAsync(Tag(id));
            if (App.Window.IsInFront) return;
            foreach (var question in news.Questions) Show(question);
            foreach (var transfer in news.Ended) Show(transfer);
        }
        catch (COMException)
        {
            // The window tells the same.
        }
    }

    void Show(ApprovalRow question)
    {
        AppNotificationButton Button(string text, string answer) =>
            new AppNotificationButton(text).AddArgument("answer", answer).AddArgument("id", question.Id);
        var builder = new AppNotificationBuilder().SetScenario(AppNotificationScenario.Urgent)
            .AddText(Format.Brief(question.Title)).AddText(Format.Brief(question.Details)).AddText(question.Advice);
        // Programs deserve a second look, which the window offers after a click.
        if (!question.HasExecutable) builder.AddButton(Button(Words.ActionAccept, "accept"));
        builder.AddButton(Button(Words.ActionDecline, "decline"));
        Show(builder.BuildNotification(), question.Id, DateTimeOffset.FromUnixTimeMilliseconds(question.Value.ExpiresAtMs));
    }

    void Show(TransferRow transfer)
    {
        var value = transfer.Value;
        var (title, text) = value.Status == Status.Failed ? (transfer.Title, transfer.Remarks)
            : transfer.HasText ? (Words.NotifyMessage(value.PeerName), transfer.Message)
            : (Words.NotifyReceived(Math.Max(1, value.Items.Count), value.PeerName), transfer.Title);
        var builder = new AppNotificationBuilder().AddText(Format.Brief(title)).AddText(Format.Brief(text));
        if (value.Saved is [var file, ..]) builder.AddArgument("file", file);
        Show(builder.BuildNotification(), transfer.Id, DateTimeOffset.Now.AddDays(1));
    }

    void Show(AppNotification notification, string id, DateTimeOffset expires)
    {
        notification.Tag = Tag(id);
        notification.Expiration = expires;
        manager.Show(notification);
    }

    /// Tags must not be longer than this.
    static string Tag(string id) => id.Length > 64 ? id[..64] : id;

    static void Handle(Dictionary<string, string> arguments)
    {
        if (arguments.TryGetValue("answer", out var answer)) _ = App.Model.Answer(arguments["id"], accept: answer == "accept");
        else if (arguments.TryGetValue("file", out var file)) Shell.Reveal(file);
        else App.Window.BringToFront();
    }
}
