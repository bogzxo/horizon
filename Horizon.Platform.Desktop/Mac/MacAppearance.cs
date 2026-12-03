using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

/// <summary>
/// A Mac's appearance: dark or light (<c>[NSApp effectiveAppearance]</c>), the accent colour (<c>[NSColor
/// controlAccentColor]</c> in sRGB with Graphite monochrome handling), and accessibility display preferences
/// (<c>NSWorkspace</c> reduce motion, reduce transparency, increase contrast, differentiate without color).
/// Observes <c>AppleInterfaceThemeChangedNotification</c>, <c>NSSystemColorsDidChangeNotification</c>, and
/// <c>NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification</c> on the main thread and caches values for any thread.
/// </summary>
[SupportedOSPlatform("macos")]
public sealed unsafe class MacAppearance : IPlatformAppearance
{
    // macOS Graphite monochrome sRGB neutral gray when AppleAquaColorVariant == 6.
    internal static readonly (float R, float G, float B) GraphiteAccent = (0.557f, 0.557f, 0.576f);

    private static MacAppearance? current;
    private static nint observerClass;

    private volatile bool isDark;
    private volatile bool reduceMotion;
    private volatile bool reduceTransparency;
    private volatile bool increaseContrast;
    private volatile bool differentiateWithoutColor;
    private (float R, float G, float B)? accent;
    private readonly object gate = new();
    private nint observer;
    private Timer? lag;

    private MacAppearance()
    {
    }

    /// <summary>Makes it and starts listening, null where there is no Mac or AppKit isn't up. The main thread.</summary>
    public static MacAppearance? Create()
    {
        if (!OperatingSystem.IsMacOS())
            return null;

        try
        {
            var made = new MacAppearance();
            using (MacObjC.Pool())
            {
                made.Read(raise: false);
                made.Observe();
            }

            current = made;
            return made;
        }
        catch (Exception e) when (e is DllNotFoundException or EntryPointNotFoundException or InvalidOperationException)
        {
            return null;
        }
    }

    /// <inheritdoc />
    public bool IsDark => isDark;

    /// <inheritdoc />
    public (float R, float G, float B)? Accent { get { lock (gate) return accent; } }

    /// <inheritdoc />
    public bool ReduceMotion => reduceMotion;

    /// <inheritdoc />
    public bool ReduceTransparency => reduceTransparency;

    /// <inheritdoc />
    public bool IncreaseContrast => increaseContrast;

    /// <inheritdoc />
    public bool DifferentiateWithoutColor => differentiateWithoutColor;

    /// <inheritdoc />
    public event Action? Changed;

    /// <summary>Reads what the system says now, and tells the listeners when it isn't what was kept. The main thread.</summary>
    internal void Read(bool raise)
    {
        bool dark = ReadIsDark();
        var color = ReadAccent();
        ReadAccessibilityDisplayOptions(out bool motion, out bool transparency, out bool contrast, out bool diffNoColor);

        bool changed;
        lock (gate)
        {
            changed = dark != isDark
                || color != accent
                || motion != reduceMotion
                || transparency != reduceTransparency
                || contrast != increaseContrast
                || diffNoColor != differentiateWithoutColor;

            isDark = dark;
            accent = color;
            reduceMotion = motion;
            reduceTransparency = transparency;
            increaseContrast = contrast;
            differentiateWithoutColor = diffNoColor;
        }

        if (raise && changed)
        {
            Changed?.Invoke();
            MacMain.WakeHost();
        }
    }

    /// <summary>Whether the app's effective appearance is Dark Aqua. The main thread.</summary>
    public static bool ReadIsDark()
    {
        using var pool = MacObjC.Pool();
        nint app = MacObjC.SharedApplication;
        if (app == 0)
            return false;

        nint appearance = MacObjC.Send(app, MacObjC.Sel("effectiveAppearance"));
        if (appearance == 0)
            return false;

        nint names = MacObjC.Send(MacObjC.Class("NSArray"), MacObjC.Sel("arrayWithObject:"), MacObjC.NSString("NSAppearanceNameAqua"));
        names = MacObjC.Send(names, MacObjC.Sel("arrayByAddingObject:"), MacObjC.NSString("NSAppearanceNameDarkAqua"));
        nint best = MacObjC.Send(appearance, MacObjC.Sel("bestMatchFromAppearancesWithNames:"), names);
        return best != 0 && MacObjC.ToManaged(best) == "NSAppearanceNameDarkAqua";
    }

    /// <summary>The accent colour as sRGB, handling Graphite (<c>AppleAquaColorVariant == 6</c>), or null when unavailable. The main thread.</summary>
    public static (float R, float G, float B)? ReadAccent()
    {
        using var pool = MacObjC.Pool();

        if (IsGraphiteAquaVariant())
            return GraphiteAccent;

        nint color = MacObjC.Send(MacObjC.Class("NSColor"), MacObjC.Sel("controlAccentColor"));
        if (color == 0)
            return null;

        nint srgb = MacObjC.Send(color, MacObjC.Sel("colorUsingColorSpace:"),
            MacObjC.Send(MacObjC.Class("NSColorSpace"), MacObjC.Sel("sRGBColorSpace")));
        if (srgb == 0)
            return null;

        return ((float)MacObjC.SendDouble(srgb, MacObjC.Sel("redComponent")),
            (float)MacObjC.SendDouble(srgb, MacObjC.Sel("greenComponent")),
            (float)MacObjC.SendDouble(srgb, MacObjC.Sel("blueComponent")));
    }

    /// <summary>Reads <c>NSWorkspace.sharedWorkspace</c> accessibility display flags safely. The main thread.</summary>
    public static void ReadAccessibilityDisplayOptions(
        out bool shouldReduceMotion,
        out bool shouldReduceTransparency,
        out bool shouldIncreaseContrast,
        out bool shouldDifferentiateWithoutColor)
    {
        shouldReduceMotion = false;
        shouldReduceTransparency = false;
        shouldIncreaseContrast = false;
        shouldDifferentiateWithoutColor = false;

        using var pool = MacObjC.Pool();
        nint wsClass = MacObjC.Class("NSWorkspace");
        if (wsClass == 0)
            return;

        nint workspace = MacObjC.Send(wsClass, MacObjC.Sel("sharedWorkspace"));
        if (workspace == 0)
            return;

        shouldReduceMotion = QueryWorkspaceBool(workspace, "accessibilityDisplayShouldReduceMotion");
        shouldReduceTransparency = QueryWorkspaceBool(workspace, "accessibilityDisplayShouldReduceTransparency");
        shouldIncreaseContrast = QueryWorkspaceBool(workspace, "accessibilityDisplayShouldIncreaseContrast");
        shouldDifferentiateWithoutColor = QueryWorkspaceBool(workspace, "accessibilityDisplayShouldDifferentiateWithoutColor");
    }

    private static bool QueryWorkspaceBool(nint workspace, string selectorName)
    {
        nint sel = MacObjC.Sel(selectorName);
        return MacObjC.RespondsTo(workspace, sel) && MacObjC.SendBool(workspace, sel);
    }

    private static bool IsGraphiteAquaVariant()
    {
        nint defaults = MacObjC.Send(MacObjC.Class("NSUserDefaults"), MacObjC.Sel("standardUserDefaults"));
        if (defaults == 0)
            return false;

        nint aquaObj = MacObjC.Send(defaults, MacObjC.Sel("objectForKey:"), MacObjC.NSString("AppleAquaColorVariant"));
        long? aquaVariant = aquaObj != 0 ? (long)MacObjC.SendInt(aquaObj, MacObjC.Sel("integerValue")) : null;

        nint accentObj = MacObjC.Send(defaults, MacObjC.Sel("objectForKey:"), MacObjC.NSString("AppleAccentColor"));
        long? accentCode = accentObj != 0 ? (long)MacObjC.SendInt(accentObj, MacObjC.Sel("integerValue")) : null;

        return MacAppearanceRules.IsGraphite(aquaVariant, accentCode);
    }

    private void Observe()
    {
        if (observerClass == 0)
        {
            observerClass = MacClassBuilder.Find("HorizonAppearanceObserver");
            if (observerClass == 0)
            {
                observerClass = new MacClassBuilder("HorizonAppearanceObserver")
                    .AddMethod("appearanceChanged:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&AppearanceChanged, "v@:@")
                    .Register();
            }
        }

        observer = MacObjC.New(observerClass);
        nint action = MacObjC.Sel("appearanceChanged:");
        nint addObserver = MacObjC.Sel("addObserver:selector:name:object:");

        nint distributed = MacObjC.Send(MacObjC.Class("NSDistributedNotificationCenter"), MacObjC.Sel("defaultCenter"));
        if (distributed != 0)
            MacObjC.SendVoid(distributed, addObserver, observer, action, MacObjC.NSString("AppleInterfaceThemeChangedNotification"), 0);

        nint center = MacObjC.Send(MacObjC.Class("NSNotificationCenter"), MacObjC.Sel("defaultCenter"));
        if (center != 0)
            MacObjC.SendVoid(center, addObserver, observer, action, MacObjC.NSString("NSSystemColorsDidChangeNotification"), 0);

        nint wsClass = MacObjC.Class("NSWorkspace");
        if (wsClass != 0)
        {
            nint workspace = MacObjC.Send(wsClass, MacObjC.Sel("sharedWorkspace"));
            nint wsCenter = workspace != 0 ? MacObjC.Send(workspace, MacObjC.Sel("notificationCenter")) : 0;
            if (wsCenter != 0)
                MacObjC.SendVoid(wsCenter, addObserver, observer, action, MacObjC.NSString("NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification"), 0);
        }
    }

    /// <summary>Whether the observer is registered, for a test of a Mac's.</summary>
    internal bool IsObserving => observer != 0;

    /// <summary>What the observer does, as the notification arrives (the main thread): looks now, and once more soon after, as AppKit's appearance can lag the notice.</summary>
    internal void Notified()
    {
        Read(raise: true);
        if (lag is null)
            lag = new Timer(static _ => MacMain.Run(static () => current?.Read(raise: true)), null, 300, Timeout.Infinite);
        else
            lag.Change(300, Timeout.Infinite);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void AppearanceChanged(nint self, nint selector, nint notification)
    {
        try
        {
            using var pool = MacObjC.Pool();
            current?.Notified();
        }
        catch (Exception)
        {
            // a notice that couldn't be read is a change not seen, not a crash of AppKit's
        }
    }
}

/// <summary>Pure decision rules for <see cref="MacAppearance"/>, testable independently of AppKit.</summary>
internal static class MacAppearanceRules
{
    /// <summary>
    /// Returns true when macOS user defaults indicate the Graphite monochrome accent (<c>AppleAquaColorVariant == 6</c>
    /// without a non-graphite explicit <c>AppleAccentColor</c>, or <c>AppleAccentColor == -1</c>).
    /// </summary>
    internal static bool IsGraphite(long? aquaColorVariant, long? accentColor)
    {
        if (accentColor == -1)
            return true;
        if (accentColor is not null)
            return false;
        return aquaColorVariant == 6;
    }
}
