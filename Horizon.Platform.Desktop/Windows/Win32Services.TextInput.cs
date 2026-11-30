using System.Runtime.Versioning;

using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal static partial class Win32Services
{
    private const string TextInputSelfTest = "Horizon.Windows.TextInputSelfTest";
    private const string FileDropSelfTest = "Horizon.Windows.FileDropSelfTest";

    internal static bool WindowsTextInputEnabled { get; } =
        !string.Equals(Environment.GetEnvironmentVariable("HORIZON_WIN_IME"), "off", StringComparison.OrdinalIgnoreCase);

    static partial void InstallTextInput(Win32Window window)
    {
        Win32Report.Set("ime.installed", false);
        Win32Report.Set("touch_keyboard.available", false);
        if (!OperatingSystem.IsWindows() || !WindowsTextInputEnabled)
            return;

        var ime = new Win32Ime(window.Handle);
        var subclass = Win32Subclass.Install(window.Handle, Win32Subclass.Ids.TextInput, "text input", ime.HandleMessage);
        Action<int, int, int, int> setCaret = (x, y, width, height) =>
            RunOnWindow(window, () => ime.SetCaret(x, y, width, height));
        if (subclass is not null)
        {
            window.Track(subclass);
            TextInputRect = setCaret;
            Win32Report.Set("ime.installed", true);
        }

        Win32TouchKeyboard? keyboard = null;
        try
        {
            keyboard = Win32TouchKeyboard.Install(window.Handle);
        }
        catch (Exception error)
        {
            Failed("touch keyboard", error);
        }

        Func<bool, bool>? tryKeyboard = null;
        if (keyboard is not null)
        {
            window.Track(keyboard);
            tryKeyboard = keyboard.TrySetActive;
            TextInputActive = active => RunOnWindow(window, () => keyboard.TrySetActive(active));
            Win32Report.Set("touch_keyboard.available", true);
        }

        InstallClipboard(window);

        // Hex.Dawn has no dependency on the desktop platform. The self-test exchanges only BCL types, in-process,
        // and drives the original window input queue on the platform thread.
        if (subclass is not null && Array.Exists(Environment.GetCommandLineArgs(), arg => arg == "--selftest"))
        {
            Func<uint, uint, string?, string?, int, byte[], bool> dispatch = ime.Dispatch;
            AppContext.SetData(TextInputSelfTest, (window.Handle, dispatch, setCaret, tryKeyboard));
            Action<string[]> fileDrop = paths => WindowsClipboard.WriteFilesForTesting(window.Handle, paths);
            AppContext.SetData(FileDropSelfTest, fileDrop);
            Win32Report.Set("ime.selftest_hook", true);
            window.Track(new TextInputCleanup(() =>
            {
                AppContext.SetData(TextInputSelfTest, null);
                AppContext.SetData(FileDropSelfTest, null);
            }));
        }
    }

    private static void InstallClipboard(Win32Window window)
    {
        var priorWriter = ClipboardPicture.Writer;
        var priorFiles = ClipboardPicture.Files;
        bool writeFailureLogged = false;
        Action<ReadOnlyMemory<byte>> writer = memory =>
        {
            var (png, dib) = WindowsClipboard.EncodePicture(memory);
            if (!window.Window.TryRunTextInput(() =>
            {
                if (!ReferenceEquals(Current, window))
                    throw new InvalidOperationException("The clipboard owner window is closed.");

                try
                {
                    WindowsClipboard.WritePicture(window.Handle, png, dib);
                }
                catch (InvalidOperationException error)
                {
                    if (!writeFailureLogged)
                    {
                        writeFailureLogged = true;
                        Log.Warning($"[Windows] Writing a clipboard picture failed. {error.Message}");
                    }
                    throw;
                }
            }))
                throw new TimeoutException("The window could not write the clipboard picture.");
        };

        Func<IReadOnlyList<string>> files = WindowsClipboard.Files;
        ClipboardPicture.Writer = writer;
        ClipboardPicture.Files = files;
        window.Track(new TextInputCleanup(() =>
        {
            if (ReferenceEquals(ClipboardPicture.Writer, writer))
                ClipboardPicture.Writer = priorWriter;
            if (ReferenceEquals(ClipboardPicture.Files, files))
                ClipboardPicture.Files = priorFiles;
        }));
    }

    private static void RunOnWindow(Win32Window window, Action action)
    {
        if (window.OnWindowThread)
            Run();
        else
            window.Window.PostTextInput(Run);

        void Run()
        {
            if (ReferenceEquals(Current, window))
                action();
        }
    }

    private sealed class TextInputCleanup(Action cleanup) : IDisposable
    {
        public void Dispose() => cleanup();
    }
}

public sealed partial class DesktopWindow
{
    internal void PostTextInput(Action work) => PostToWindow(work);

    internal bool TryRunTextInput(Action work) => host.TryInvoke(work, 250);
}
