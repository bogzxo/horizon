using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

internal readonly record struct Win32HapticWaveforms(ushort Click, ushort Press, ushort Align)
{
    internal int Play(HapticPattern pattern, Func<ushort, ushort, double, int> send) => pattern switch
    {
        HapticPattern.Alignment => Align != 0 ? send(Align, Click, 1.0) : send(Click, 0, 0.55),
        HapticPattern.LevelChange => send(Press, Click, 1.0),
        _ => send(Click, 0, 1.0)
    };
}

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Haptics : IPlatformHaptics, IDisposable
{
    internal const uint PulseMessage = Win32.WM_APP + 0x485;
    private const string ManagerClass = "Windows.Devices.Haptics.InputHapticsManager";
    private const string WaveformsClass = "Windows.Devices.Haptics.KnownSimpleHapticsControllerWaveforms";
    private static readonly Guid ManagerStatics = new("7BB40F77-E187-5322-844E-AA58223C281A");
    private static readonly Guid WaveformStatics = new("3D577EF7-4CEE-11E6-B535-001BDC06AB3B");
    private static readonly Guid WaveformStatics3 = new("AE480CE4-4AB6-5B2F-AD0B-CB52F37D45FB");

    private readonly Win32Window window;
    private readonly Win32HapticWaveforms waveforms;
    private readonly Func<ushort, ushort, double, int> send;
    private nint manager;
    private volatile bool enabled = true;
    private bool uninitialize;

    private Win32Haptics(Win32Window window, nint manager, Win32HapticWaveforms waveforms, bool uninitialize)
    {
        this.window = window;
        this.manager = manager;
        this.waveforms = waveforms;
        this.uninitialize = uninitialize;
        send = Send;
    }

    internal static Win32Haptics? Install(Win32Window window)
    {
        Win32Report.Set("haptics.supported", false);
        Win32Report.Set("haptics.device", false);
        Win32Report.Set("haptics.provider", "none");
        if (Win32Version.Build < 26100 ||
            string.Equals(Environment.GetEnvironmentVariable("HORIZON_WIN_HAPTICS"), "off", StringComparison.OrdinalIgnoreCase))
            return null;

        int hr = Win32.RoInitialize(Win32.RO_INIT_SINGLETHREADED);
        bool uninitialize = hr >= 0;
        if (hr < 0 && hr != Win32.RPC_E_CHANGED_MODE)
        {
            LogFailure("RoInitialize", hr);
            return null;
        }

        nint factory = 0, manager = 0;
        try
        {
            hr = Win32WinRT.GetActivationFactory(ManagerClass, in ManagerStatics, out factory);
            if (hr < 0)
            {
                // The OS build is a lower bound. Servicing and feature availability vary.
                LogFailure("InputHapticsManager activation", hr);
                return null;
            }

            byte supported = 0, device = 0;
            hr = ReadFlag(factory, 6, &supported); // IsSupported
            if (hr < 0)
            {
                LogFailure("IsSupported", hr);
                return null;
            }
            Win32Report.Set("haptics.supported", supported != 0);
            if (supported == 0)
                return null;

            hr = ReadFlag(factory, 7, &device); // IsHapticDevicePresent
            if (hr < 0)
            {
                LogFailure("IsHapticDevicePresent", hr);
                return null;
            }
            Win32Report.Set("haptics.device", device != 0);
            if (device == 0)
                return null;

            hr = Win32Com.Call(factory, 8, (nint)(&manager)); // GetForCurrentThread
            if (hr < 0 || manager == 0)
            {
                LogFailure("GetForCurrentThread", hr);
                return null;
            }

            var provider = new Win32Haptics(window, manager, ReadWaveforms(), uninitialize);
            manager = 0;
            uninitialize = false;
            PlatformHaptics.Current = provider;
            Win32Report.Set("haptics.provider", "win32");
            return provider;
        }
        finally
        {
            Win32Com.Release(manager);
            Win32Com.Release(factory);
            if (uninitialize)
                RoUninitialize();
        }
    }

    public void Perform(HapticPattern pattern)
    {
        if (!enabled)
            return;

        if (window.OnWindowThread)
            Play(pattern);
        else if (!Win32.PostMessageW(window.Handle, PulseMessage, (nint)pattern, 0) &&
            Interlocked.Exchange(ref postFailure, 1) == 0 && enabled)
        {
            enabled = false;
            Win32Report.Set("haptics.provider", "none");
            Log.Warning("[Windows] Haptic feedback is off after PostMessageW failed.");
        }
    }

    private int postFailure;

    internal void Play(HapticPattern pattern)
    {
        if (!enabled)
            return;

        int hr = waveforms.Play(pattern, send);
        if (hr < 0)
        {
            LogFailure("TrySendHapticWaveform", hr);
            Dispose();
        }
    }

    private int Send(ushort waveform, ushort fallback, double intensity)
    {
        byte sent = 0;
        // A successful call returning false means the last input device cannot play either waveform.
        if (intensity == 1.0)
            return ((delegate* unmanaged[Stdcall]<nint, ushort, ushort, byte*, int>)Win32Com.Method(manager, 9))
                (manager, waveform, fallback, &sent);

        return ((delegate* unmanaged[Stdcall]<nint, ushort, ushort, double, byte*, int>)Win32Com.Method(manager, 10))
            (manager, waveform, fallback, intensity, &sent);
    }

    public void Dispose()
    {
        enabled = false;
        if (ReferenceEquals(PlatformHaptics.Current, this))
            PlatformHaptics.Current = null;
        Win32Report.Set("haptics.provider", "none");
        Win32Com.Release(ref manager);
        if (uninitialize)
        {
            uninitialize = false;
            RoUninitialize();
        }
    }

    private static int ReadFlag(nint factory, int slot, byte* value) =>
        ((delegate* unmanaged[Stdcall]<nint, byte*, int>)Win32Com.Method(factory, slot))(factory, value);

    private static Win32HapticWaveforms ReadWaveforms()
    {
        ushort click = 0, press = 0, align = 0;
        if (Win32WinRT.GetActivationFactory(WaveformsClass, in WaveformStatics, out nint known) >= 0 && known != 0)
        {
            using var reference = new Win32ComRef(known);
            click = ReadWaveform(known, 6);
            press = ReadWaveform(known, 9);
        }
        if (Win32WinRT.GetActivationFactory(WaveformsClass, in WaveformStatics3, out nint modern) >= 0 && modern != 0)
        {
            using var reference = new Win32ComRef(modern);
            align = ReadWaveform(modern, 7);
        }
        return new(click, press != 0 ? press : click, align);
    }

    private static ushort ReadWaveform(nint factory, int slot)
    {
        ushort value = 0;
        return ((delegate* unmanaged[Stdcall]<nint, ushort*, int>)Win32Com.Method(factory, slot))(factory, &value) >= 0
            ? value : (ushort)0;
    }

    private static void LogFailure(string call, int hr) =>
        Log.Warning($"[Windows] Haptic feedback is unavailable after {call} returned 0x{hr:X8}.");

    [LibraryImport("combase.dll")]
    private static partial void RoUninitialize();
}
