using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS implementation of <see cref="IPlatformPower"/>. Queries <c>NSProcessInfo.isLowPowerModeEnabled</c> and
/// <c>NSProcessInfo.thermalState</c>, observes <c>NSProcessInfoPowerStateDidChangeNotification</c> and
/// <c>NSProcessInfoThermalStateDidChangeNotification</c> via a single Objective-C observer registered with
/// <see cref="MacClassBuilder"/>, and reads battery status safely through IOKit's <c>IOPSCopyPowerSourcesInfo</c>.
/// </summary>
[SupportedOSPlatform("macos")]
public sealed unsafe class MacPower : IPlatformPower, IDisposable
{
    private const string ObjC = "/usr/lib/libobjc.A.dylib";
    private const string IOKitPath = "/System/Library/Frameworks/IOKit.framework/IOKit";
    private const string CoreFoundationPath = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";
    private const uint CF_STRING_ENCODING_UTF8 = 0x08000100;
    private const long BATTERY_CACHE_MS = 30_000;

    // NSActivityUserInitiatedAllowingIdleSystemSleep (prevents App Nap without blocking display/system sleep)
    private const ulong NSActivityUserInitiatedAllowingIdleSystemSleep = 0x00FFFFFFUL;

    private static MacPower? active;
    private static int ioKitLoaded;
    private static delegate* unmanaged[Cdecl]<nint> iopsCopyPowerSourcesInfo;
    private static delegate* unmanaged[Cdecl]<nint, nint> iopsGetProvidingPowerSourceType;
    private static delegate* unmanaged[Cdecl]<nint, void> cfRelease;
    private static delegate* unmanaged[Cdecl]<nint, byte*, nint, uint, byte> cfStringGetCString;

    private volatile bool lowPower;
    private volatile bool onBattery;
    private volatile int thermal;
    private long nextBatteryCheckMs;
    private nint observer;
    private int disposed;

    /// <inheritdoc />
    public event Action? Changed;

    /// <summary>Creates the macOS power monitor, reads the current state, and subscribes to power and thermal notifications.</summary>
    public MacPower()
    {
        active = this;
        lowPower = QueryLowPowerMode();
        onBattery = QueryOnBattery();
        thermal = (int)QueryThermalLevel();
        Volatile.Write(ref nextBatteryCheckMs, Environment.TickCount64 + BATTERY_CACHE_MS);
        EnsureSubscribed();
    }

    /// <inheritdoc />
    public bool IsOnBattery
    {
        get
        {
            RefreshBatteryIfStale();
            return onBattery;
        }
    }

    /// <inheritdoc />
    public bool IsLowPowerMode => lowPower;

    /// <inheritdoc />
    public ThermalLevel Thermal => (ThermalLevel)thermal;

    /// <summary>Maps macOS <c>NSProcessInfoThermalState</c> (<c>NSInteger</c>) to <see cref="ThermalLevel"/>.</summary>
    internal static ThermalLevel MapThermalState(nint raw) => raw switch
    {
        <= 0 => ThermalLevel.Nominal,
        1 => ThermalLevel.Fair,
        2 => ThermalLevel.Serious,
        _ => ThermalLevel.Critical
    };

    /// <summary>Ensures the Foundation notification observer is registered once the main-thread poster is available.</summary>
    internal void EnsureSubscribed()
    {
        if (Volatile.Read(ref disposed) != 0 || Volatile.Read(ref observer) != 0)
            return;

        MacMain.Run(SubscribeOnMainThread);
    }

    /// <summary>
    /// Begins a macOS <c>NSProcessInfo</c> background activity assertion preventing App Nap for critical work.
    /// Returns a retained Objective-C token (or 0 if unavailable) that must be passed to <see cref="EndBackgroundActivity"/>.
    /// Safe to call from any thread.
    /// </summary>
    public static nint BeginBackgroundActivity(string reason)
    {
        if (!OperatingSystem.IsMacOS())
            return 0;

        try
        {
            using var pool = MacObjC.Pool();
            nint info = MacObjC.Send(MacObjC.Class("NSProcessInfo"), MacObjC.Sel("processInfo"));
            if (info == 0)
                return 0;

            nint sel = MacObjC.Sel("beginActivityWithOptions:reason:");
            if (!MacObjC.RespondsTo(info, sel))
                return 0;

            nint token = MacObjC.Send(info, sel, NSActivityUserInitiatedAllowingIdleSystemSleep, MacObjC.NSString(string.IsNullOrWhiteSpace(reason) ? "Horizon background work" : reason));
            return token != 0 ? MacObjC.Retain(token) : 0;
        }
        catch (Exception)
        {
            return 0;
        }
    }

    /// <summary>Ends and releases an activity token returned by <see cref="BeginBackgroundActivity"/>. Safe from any thread.</summary>
    public static void EndBackgroundActivity(nint token)
    {
        if (!OperatingSystem.IsMacOS() || token == 0)
            return;

        try
        {
            using var pool = MacObjC.Pool();
            nint info = MacObjC.Send(MacObjC.Class("NSProcessInfo"), MacObjC.Sel("processInfo"));
            if (info != 0)
            {
                nint sel = MacObjC.Sel("endActivity:");
                if (MacObjC.RespondsTo(info, sel))
                    MacObjC.SendVoid(info, sel, token);
            }

            MacObjC.Release(token);
        }
        catch (Exception)
        {
        }
    }

    /// <summary>Begins an App Nap prevention scope that automatically ends when disposed. Safe from any thread.</summary>
    public static IDisposable? BeginBackgroundActivityScope(string reason)
    {
        nint token = BeginBackgroundActivity(reason);
        return token != 0 ? new BackgroundActivityHandle(token) : null;
    }

    private sealed class BackgroundActivityHandle(nint token) : IDisposable
    {
        private nint activeToken = token;

        public void Dispose()
        {
            nint current = Interlocked.Exchange(ref activeToken, 0);
            if (current != 0)
                EndBackgroundActivity(current);
        }
    }

    private void SubscribeOnMainThread()
    {
        if (Volatile.Read(ref disposed) != 0 || Volatile.Read(ref observer) != 0)
            return;

        try
        {
            nint cls = MacClassBuilder.Find("HorizonMacPowerObserver");
            if (cls == 0)
            {
                cls = new MacClassBuilder("HorizonMacPowerObserver")
                    .AddMethod(
                        "powerStateChanged:",
                        (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&OnPowerStateChanged,
                        "v@:@")
                    .Register();
            }

            nint obs = MacObjC.New(cls);
            if (obs == 0)
                return;

            nint center = MacObjC.Send(MacObjC.Class("NSNotificationCenter"), MacObjC.Sel("defaultCenter"));
            if (center == 0)
            {
                MacObjC.Release(obs);
                return;
            }

            nint addSel = MacObjC.Sel("addObserver:selector:name:object:");
            nint actionSel = MacObjC.Sel("powerStateChanged:");
            AddObserver(center, addSel, obs, actionSel, MacObjC.NSString("NSProcessInfoPowerStateDidChangeNotification"), 0);
            AddObserver(center, addSel, obs, actionSel, MacObjC.NSString("NSProcessInfoThermalStateDidChangeNotification"), 0);

            if (Volatile.Read(ref disposed) != 0)
            {
                MacObjC.SendVoid(center, MacObjC.Sel("removeObserver:"), obs);
                MacObjC.Release(obs);
                return;
            }

            Volatile.Write(ref observer, obs);
            Refresh(raiseIfChanged: true);
        }
        catch (Exception)
        {
            // Keep cached values if Foundation notifications are unavailable.
        }
    }

    private void Refresh(bool raiseIfChanged)
    {
        bool nextLowPower = QueryLowPowerMode();
        bool nextOnBattery = QueryOnBattery();
        ThermalLevel nextThermal = QueryThermalLevel();
        Volatile.Write(ref nextBatteryCheckMs, Environment.TickCount64 + BATTERY_CACHE_MS);

        bool flipped = nextLowPower != lowPower || nextOnBattery != onBattery || (int)nextThermal != thermal;
        lowPower = nextLowPower;
        onBattery = nextOnBattery;
        thermal = (int)nextThermal;

        if (raiseIfChanged && flipped)
        {
            Log.Info($"[MacPower] power changed: lowPower={lowPower}, onBattery={onBattery}, thermal={Thermal}");
            Changed?.Invoke();
        }
    }

    private void RefreshBatteryIfStale()
    {
        long now = Environment.TickCount64;
        if (now < Volatile.Read(ref nextBatteryCheckMs))
            return;

        Volatile.Write(ref nextBatteryCheckMs, now + BATTERY_CACHE_MS);
        bool nextOnBattery = QueryOnBattery();
        if (nextOnBattery != onBattery)
        {
            onBattery = nextOnBattery;
            Log.Info($"[MacPower] power changed: lowPower={lowPower}, onBattery={onBattery}, thermal={Thermal}");
            Changed?.Invoke();
        }
    }

    private static bool QueryLowPowerMode()
    {
        try
        {
            using var pool = MacObjC.Pool();
            nint processInfoClass = MacObjC.Class("NSProcessInfo");
            if (processInfoClass == 0)
                return false;

            nint info = MacObjC.Send(processInfoClass, MacObjC.Sel("processInfo"));
            nint sel = MacObjC.Sel("isLowPowerModeEnabled");
            return info != 0 && MacObjC.RespondsTo(info, sel) && MacObjC.SendBool(info, sel);
        }
        catch (Exception)
        {
            return false;
        }
    }

    private static ThermalLevel QueryThermalLevel()
    {
        try
        {
            using var pool = MacObjC.Pool();
            nint processInfoClass = MacObjC.Class("NSProcessInfo");
            if (processInfoClass == 0)
                return ThermalLevel.Nominal;

            nint info = MacObjC.Send(processInfoClass, MacObjC.Sel("processInfo"));
            nint sel = MacObjC.Sel("thermalState");
            return info != 0 && MacObjC.RespondsTo(info, sel)
                ? MapThermalState(MacObjC.SendInt(info, sel))
                : ThermalLevel.Nominal;
        }
        catch (Exception)
        {
            return ThermalLevel.Nominal;
        }
    }

    private static bool QueryOnBattery()
    {
        try
        {
            EnsureIOKitLoaded();
            if (iopsCopyPowerSourcesInfo == null
                || iopsGetProvidingPowerSourceType == null
                || cfRelease == null
                || cfStringGetCString == null)
            {
                return false;
            }

            nint snapshot = iopsCopyPowerSourcesInfo();
            if (snapshot == 0)
                return false;

            try
            {
                nint sourceType = iopsGetProvidingPowerSourceType(snapshot);
                if (sourceType == 0)
                    return false;

                byte* buffer = stackalloc byte[64];
                if (cfStringGetCString(sourceType, buffer, 64, CF_STRING_ENCODING_UTF8) == 0)
                    return false;

                ReadOnlySpan<byte> expected = "Battery Power"u8;
                return buffer[expected.Length] == 0
                    && new ReadOnlySpan<byte>(buffer, expected.Length).SequenceEqual(expected);
            }
            finally
            {
                cfRelease(snapshot);
            }
        }
        catch (Exception)
        {
            return false;
        }
    }

    private static void EnsureIOKitLoaded()
    {
        if (Interlocked.Exchange(ref ioKitLoaded, 1) != 0)
            return;

        if (!NativeLibrary.TryLoad(IOKitPath, out nint ioKit)
            || !NativeLibrary.TryLoad(CoreFoundationPath, out nint cf))
        {
            return;
        }

        if (NativeLibrary.TryGetExport(ioKit, "IOPSCopyPowerSourcesInfo", out nint copyInfo)
            && NativeLibrary.TryGetExport(ioKit, "IOPSGetProvidingPowerSourceType", out nint getType)
            && NativeLibrary.TryGetExport(cf, "CFRelease", out nint release)
            && NativeLibrary.TryGetExport(cf, "CFStringGetCString", out nint getCString))
        {
            iopsCopyPowerSourcesInfo = (delegate* unmanaged[Cdecl]<nint>)copyInfo;
            iopsGetProvidingPowerSourceType = (delegate* unmanaged[Cdecl]<nint, nint>)getType;
            cfRelease = (delegate* unmanaged[Cdecl]<nint, void>)release;
            cfStringGetCString = (delegate* unmanaged[Cdecl]<nint, byte*, nint, uint, byte>)getCString;
        }
    }

    /// <summary>Detaches the notification observer and releases its Objective-C instance.</summary>
    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        if (ReferenceEquals(active, this))
            active = null;

        nint obs = Interlocked.Exchange(ref observer, 0);
        if (obs == 0)
            return;

        MacMain.Run(() =>
        {
            try
            {
                nint center = MacObjC.Send(MacObjC.Class("NSNotificationCenter"), MacObjC.Sel("defaultCenter"));
                if (center != 0)
                    MacObjC.SendVoid(center, MacObjC.Sel("removeObserver:"), obs);
                MacObjC.Release(obs);
            }
            catch (Exception)
            {
                // Best-effort cleanup during shutdown.
            }
        });
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void OnPowerStateChanged(nint self, nint selector, nint notification)
    {
        try
        {
            using var pool = MacObjC.Pool();
            active?.Refresh(raiseIfChanged: true);
        }
        catch (Exception)
        {
            // Never allow managed exceptions to cross an UnmanagedCallersOnly boundary.
        }
    }

    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern void AddObserver(nint center, nint selector, nint observer, nint action, nint name, nint source);
}
