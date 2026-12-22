using System.Globalization;
using System.Reflection;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.Windows.AppLifecycle;

namespace Nearlane.App;

/// Owns everything that outlives the window.
public partial class App : Application
{
    readonly string[] arguments;
    readonly DispatcherQueue queue = DispatcherQueue.GetForCurrentThread();
    readonly CancellationTokenSource quitting = new();
    readonly Service service = new(Assembly.GetExecutingAssembly().GetName().Version!.ToString(3));
    readonly Queue<Exception> latest = new();
    Notifier? notifier;
    Tray? tray;

    public static AppModel Model { get; private set; } = null!;
    public static MainWindow Window { get; private set; } = null!;

    public App(string[] arguments)
    {
        this.arguments = arguments;
        // XAML passes errors on without where they come from, and sometimes with the text of another one.
        var thread = Environment.CurrentManagedThreadId;
        AppDomain.CurrentDomain.FirstChanceException += (_, e) =>
        {
            if (Environment.CurrentManagedThreadId != thread) return;
            latest.Enqueue(e.Exception);
            if (latest.Count > 5) latest.Dequeue();
        };
        UnhandledException += (_, e) => Note($"{e.Message}\n{e.Exception}\n\nThe latest errors, handled ones too:\n{string.Join("\n\n", latest.ToArray())}");
        IEngine engine = service;
#if DEBUG
        if (Recording.Requested is { } recording) engine = recording;
        if (Environment.GetEnvironmentVariable("NEARLANE_LANG") is { Length: > 0 } language) CultureInfo.CurrentUICulture = new(language);
        if (Environment.GetEnvironmentVariable("NEARLANE_DARK") is not null) RequestedTheme = ApplicationTheme.Dark;
#endif
        Model = new(engine);
        InitializeComponent();
    }

    /// Keeps what went wrong, next to the data of the service. When the app ends, Windows itself only tells that it did.
    public static void Note(string reason)
    {
        var folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "nearlane");
        var file = new FileInfo(Path.Combine(folder, "app-error.txt"));
        try
        {
            Directory.CreateDirectory(folder);
            // Added to what is there, because an error at the next start would hide why the app ended before.
            using var text = file is { Exists: true, Length: < 100_000 } ? file.AppendText() : file.CreateText();
            text.WriteLine($"{DateTimeOffset.Now:O}\n{reason}\n");
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
    }

    /// The opposite of what bindings make of a truth value.
    public static Visibility Unless(bool value) => value ? Visibility.Collapsed : Visibility.Visible;

    /// Functions in bindings must not return a truth value for this: the XAML compiler then makes code that does not compile.
    public static Visibility IfSet(object? value) => Unless(value is null);

    protected override void OnLaunched(LaunchActivatedEventArgs e)
    {
        // Closing the window only hides it.
        DispatcherShutdownMode = DispatcherShutdownMode.OnExplicitShutdown;
        Window = new();
        tray = new(Quit);
        notifier = new(queue);
        Model.HasNews += notifier.Tell;
        Model.HasNews += CleanOnce;
        Model.PairingBegan += Window.FollowPairing;
        _ = Model.Follow(quitting.Token);
        OpenNow(arguments);
    }

    /// Takes files, folders and links from another instance, on any thread.
    public void Open(string[] arguments) => queue.TryEnqueue(() => OpenNow(arguments));

    static void OpenNow(string[] arguments)
    {
        if (arguments.Contains(Shell.InBackground)) return;
        Window.BringToFront();
        if (Model.Open([.. arguments.Where(argument => !argument.StartsWith("--"))]) is { } link) Window.OfferPairing(link);
    }

    void CleanOnce(News news)
    {
        Model.HasNews -= CleanOnce;
        Pasted.Clean(Model.Transfers.Select(row => row.Value), Model.Draft);
    }

    async void Quit()
    {
        Window.AppWindow.Hide();
        tray!.Dispose();
        quitting.Cancel();
        // The service may take a while to end. Whoever starts the app again gets a new one.
        AppInstance.GetCurrent().UnregisterKey();
        try { await Task.WhenAll(Task.Run(service.Stop), notifier!.Stop()); }
        finally { Exit(); }
    }
}
