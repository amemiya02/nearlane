using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.Windows.AppLifecycle;
using Windows.ApplicationModel.Activation;
using Windows.Win32;
using Windows.Win32.Foundation;

namespace Nearlane.App;

/// Only one instance runs. Others pass on what they were started with.
public static class Program
{
    [STAThread]
    static void Main(string[] arguments)
    {
        WinRT.ComWrappersSupport.InitializeComWrappers();
        // Not the folder of the file that was sent, which could not be removed while the app runs.
        Environment.CurrentDirectory = AppContext.BaseDirectory;
        var first = AppInstance.FindOrRegisterForKey("main");
        if (!first.IsCurrent)
        {
            PInvoke.AllowSetForegroundWindow(first.ProcessId);
            // On another thread, because COM needs this one while it waits.
            var activation = AppInstance.GetCurrent().GetActivatedEventArgs();
            Task.Run(() => first.RedirectActivationToAsync(activation).AsTask()).Wait();
            return;
        }
        // Others can call as soon as this instance is the first.
        var started = new TaskCompletionSource<App>(TaskCreationOptions.RunContinuationsAsynchronously);
        first.Activated += async (_, activation) =>
        {
            var passedOn = ArgumentsOf(activation);
            (await started.Task).Open(passedOn);
        };
        Application.Start(_ =>
        {
            SynchronizationContext.SetSynchronizationContext(new DispatcherQueueSynchronizationContext(DispatcherQueue.GetForCurrentThread()));
            try { started.SetResult(new App(arguments)); }
            catch (Exception error)
            {
                App.Note(error.ToString());
                throw;
            }
        });
    }

    /// The command line of another instance, without the path of the app.
    static unsafe string[] ArgumentsOf(AppActivationArguments activation)
    {
        if (activation.Data is not ILaunchActivatedEventArgs { Arguments: { Length: > 0 } line }) return [];
        var arguments = PInvoke.CommandLineToArgv(line, out var count);
        if (arguments is null) return [];
        var result = new string[Math.Max(0, count - 1)];
        for (var index = 0; index < result.Length; index++) result[index] = arguments[index + 1].ToString();
        PInvoke.LocalFree((HLOCAL)(nint)arguments);
        return result;
    }
}
