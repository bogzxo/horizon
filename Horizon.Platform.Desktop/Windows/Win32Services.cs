using System.Runtime.Versioning;

using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>
/// Where the Windows integrations start and stop with the window: installed once from <c>DesktopWindow.Initialize</c>
/// on Windows, on the window's thread, and undone from <c>DesktopWindow.Dispose</c>. Each package supplies the body of
/// its own hook below in a file of its own, <c>Win32Services.DisplayTiming.cs</c> and so on, so none of them edits this
/// file or another's. A partial method nobody gives a body compiles to nothing, so the hooks land in any order.
/// <para>
/// What a hook makes that has to be let go of with the window (a subclass, a registration, a COM object) it hands to
/// <see cref="Win32Window.Track"/>, and it's disposed, in the reverse order, as the window goes. A hook that throws is
/// logged and left out; no integration may stop the program from starting.
/// </para>
/// </summary>
[SupportedOSPlatform("windows")]
internal static partial class Win32Services
{
    private static Win32Window? current;

    /// <summary>The window the integrations are installed on, null before it's made and after it's gone.</summary>
    public static Win32Window? Current => current;

    /// <summary>
    /// Where the focused text control's caret is, in the window's pixels (x, y, width, height), for the IME's
    /// candidate list. Null until package W4 sets it; <c>DesktopInput.SetTextInputRect</c> calls it on Windows.
    /// </summary>
    public static Action<int, int, int, int>? TextInputRect { get; set; }

    /// <summary>
    /// Whether a text control has the keyboard, which shows or hides the touch keyboard. Null until package W4 sets it;
    /// <c>DesktopInput</c> calls it on Windows.
    /// </summary>
    public static Action<bool>? TextInputActive { get; set; }

    // The packages' hooks, each with its body in Win32Services.<Name>.cs. Thread of the window
    static partial void InstallDisplayTiming(Win32Window window);
    static partial void InstallChrome(Win32Window window);
    static partial void InstallShell(Win32Window window);
    static partial void InstallTextInput(Win32Window window);
    static partial void InstallPointerInput(Win32Window window);
    static partial void InstallSystem(Win32Window window);

    /// <summary>Installs the integrations on the window, once it's made. Thread of the window.</summary>
    /// <param name="window">The desktop window, made and with its frame.</param>
    /// <param name="noteInput">Tells the engine input was heard, which wakes a program gone quiet.</param>
    internal static void Install(DesktopWindow window, Action noteInput)
    {
        ArgumentNullException.ThrowIfNull(window);
        if (current is not null || window.Win32Handle == 0)
            return;

        var installed = new Win32Window(window, window.Win32Handle, noteInput);
        current = installed;
        Report(installed);

        // A partial method with no body can't be made a delegate, so each is called and caught on its own
        try { InstallDisplayTiming(installed); } catch (Exception e) { Failed("display timing", e); }
        try { InstallChrome(installed); } catch (Exception e) { Failed("chrome", e); }
        try { InstallShell(installed); } catch (Exception e) { Failed("shell", e); }
        try { InstallTextInput(installed); } catch (Exception e) { Failed("text input", e); }
        try { InstallPointerInput(installed); } catch (Exception e) { Failed("pointer input", e); }
        try { InstallSystem(installed); } catch (Exception e) { Failed("system", e); }
    }

    /// <summary>Undoes everything installed on the window, before it's destroyed. Thread of the window.</summary>
    internal static void Uninstall(DesktopWindow window)
    {
        Win32Window? installed = current;
        if (installed is null || !ReferenceEquals(installed.Window, window))
            return;

        current = null;
        installed.Release();
        TextInputRect = null;
        TextInputActive = null;
    }

    /// <summary>
    /// Hands an input event made from a window message to the engine: through WindowsTouch, the source DesktopInput
    /// already listens to, and then as input heard, which wakes it. Thread of the window. False when there's no window or
    /// nothing listening yet.
    /// </summary>
    public static bool RaiseInput(InputEvent input) => current?.RaiseInput(input) ?? false;

    private static void Failed(string name, Exception e) =>
        Log.Warning($"[Windows] The {name} integration didn't install and is off for this session, {e.Message}");

    // What every package's checks start from. The window's DPI is followed by a subclass of its own, installed only for
    // the report, so with no report there's nothing more on the window than before
    private static void Report(Win32Window window)
    {
        if (!Win32Report.Enabled)
            return;

        Win32Report.Set("os.build", Win32Version.Build);
        Win32Report.Set("window.hwnd", $"0x{window.Handle:X}");
        Win32Report.Set("window.custom_frame", window.Window.CustomFrame);
        Win32Report.Set("window.dpi", Win32.GetDpiForWindow(window.Handle));
        Win32Report.Set("window.dpi_awareness", AwarenessName(Win32.GetWindowDpiAwarenessContext(window.Handle)));

        if (Win32Subclass.Install(window.Handle, Win32Subclass.Ids.Services, "platform report", OnReportMessage) is { } subclass)
            window.Track(subclass);
    }

    private static bool OnReportMessage(nint hwnd, uint message, nint wParam, nint lParam, out nint result)
    {
        result = 0;
        if (message == Win32.WM_DPICHANGED)
            Win32Report.Set("window.dpi", Win32.LoWord(wParam));
        return false;
    }

    /// <summary>The report's name for a DPI awareness context.</summary>
    internal static string AwarenessName(nint context)
    {
        if (context == 0)
            return "unknown";
        if (Win32.AreDpiAwarenessContextsEqual(context, Win32.DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2))
            return "per_monitor_v2";
        if (Win32.AreDpiAwarenessContextsEqual(context, Win32.DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE))
            return "per_monitor";
        if (Win32.AreDpiAwarenessContextsEqual(context, Win32.DPI_AWARENESS_CONTEXT_SYSTEM_AWARE))
            return "system";
        if (Win32.AreDpiAwarenessContextsEqual(context, Win32.DPI_AWARENESS_CONTEXT_UNAWARE_GDISCALED))
            return "unaware_gdi_scaled";
        if (Win32.AreDpiAwarenessContextsEqual(context, Win32.DPI_AWARENESS_CONTEXT_UNAWARE))
            return "unaware";
        return "unknown";
    }
}

/// <summary>
/// The window as the Windows integrations see it: its handle, the desktop window, a way to raise input, and what each
/// of them holds that goes with it. Thread of the window unless it says otherwise.
/// </summary>
[SupportedOSPlatform("windows")]
internal sealed class Win32Window
{
    private readonly Action noteInput;
    private readonly List<IDisposable> held = [];

    internal Win32Window(DesktopWindow window, nint handle, Action noteInput)
    {
        Window = window;
        Handle = handle;
        this.noteInput = noteInput;
        ThreadId = Win32.GetCurrentThreadId();
    }

    /// <summary>The desktop window.</summary>
    public DesktopWindow Window { get; }

    /// <summary>The window's HWND.</summary>
    public nint Handle { get; }

    /// <summary>The id of the window's thread, the only one its messages come on.</summary>
    public uint ThreadId { get; }

    /// <summary>Whether the calling thread is the window's.</summary>
    public bool OnWindowThread => Win32.GetCurrentThreadId() == ThreadId;

    /// <summary>Keeps something to be disposed as the window goes, after everything tracked after it.</summary>
    public T Track<T>(T disposable) where T : IDisposable
    {
        ArgumentNullException.ThrowIfNull(disposable);
        held.Add(disposable);
        return disposable;
    }

    /// <summary>Raises an input event through WindowsTouch and notes input was heard. False when nothing listens yet.</summary>
    public bool RaiseInput(InputEvent input)
    {
        if (!WindowsTouch.TryRaise(Handle, input))
            return false;

        noteInput();
        return true;
    }

    // Everything tracked let go of, the last made first
    internal void Release()
    {
        for (int i = held.Count - 1; i >= 0; i--)
        {
            try
            {
                held[i].Dispose();
            }
            catch (Exception e)
            {
                Log.Warning($"[Windows] Letting go of {held[i].GetType().Name} failed, {e.Message}");
            }
        }

        held.Clear();
    }
}
