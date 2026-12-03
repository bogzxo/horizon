using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32DisplayTiming(Win32Window window) : IDisposable
{
    private static readonly bool UseVsync = string.Equals(
        Environment.GetEnvironmentVariable("HORIZON_WIN_VSYNC"), "on", StringComparison.OrdinalIgnoreCase);

    private readonly Lock gate = new();
    private DisplayTimingInfo current = DisplayTimingInfo.Unknown;
    private nint monitor;
    private SafeDxgiOutput? output;
    private Task<ClockSample>? inFlight;
    private int generation;
    private bool occluded, disposed, boosted, boostFailed, queryFailed;
    private bool dxgiFailed, compositorFailed, dwmFailed, predictionFailed;

    internal DisplayTimingInfo Current
    {
        get { lock (gate) return current; }
    }

    internal bool HasVsyncSignal
    {
        get { lock (gate) return CanWait; }
    }

    private bool CanWait => UseVsync && !disposed && !occluded && current.RefreshHz > 0 &&
        (output is not null && !dxgiFailed || Win32Version.Build >= 22000 && !compositorFailed || !dwmFailed);

    internal void Install()
    {
        if (Win32Subclass.Install(window.Handle, Win32Subclass.Ids.DisplayTiming, "display timing", OnWindowMessage) is { } subclass)
            window.Track(subclass);
        Refresh(force: true);
    }

    private bool OnWindowMessage(nint hwnd, uint message, nint wParam, nint lParam, out nint result)
    {
        result = 0;
        if (message is Win32.WM_DISPLAYCHANGE or Win32.WM_DWMCOMPOSITIONCHANGED)
            Refresh(force: true);
        else if (message is Win32.WM_WINDOWPOSCHANGED or Win32.WM_DPICHANGED)
            Refresh(force: false);
        return false;
    }

    private void Refresh(bool force)
    {
        nint nextMonitor = DesktopWindow.WindowsTimingMonitor(window.Handle);
        if (!force && monitor == nextMonitor)
            return;

        DisplayTimingInfo next = DesktopWindow.QueryWindowsTiming(nextMonitor);
        bool changed;
        lock (gate)
        {
            changed = next != current;
            if (UseVsync)
            {
                if (!next.VariableRefresh || monitor != nextMonitor)
                    SetBoost(false);
                output?.Dispose();
                output = next.RefreshHz > 0 && !dxgiFailed ? DesktopWindow.FindWindowsTimingOutput(nextMonitor) : null;
            }
            monitor = nextMonitor;
            current = next;
            generation++;
            Report();
        }

        if (next.RefreshHz == 0 && !queryFailed)
        {
            queryFailed = true;
            Log.Warning("[Windows] Could not read the monitor refresh rate. The frame limiter will use its configured rate.");
        }
        if (changed)
            window.Window.ReportWindowsDisplayTiming(next);
    }

    internal void SetOccluded(bool hidden)
    {
        lock (gate)
        {
            if (occluded == hidden)
                return;
            occluded = hidden;
            generation++;
            if (hidden)
                SetBoost(false);
            Report();
        }
    }

    internal bool WaitForVsync(int timeoutMs, out long targetTicks)
    {
        targetTicks = 0;
        if (timeoutMs <= 0)
            return false;

        long start = Stopwatch.GetTimestamp();
        Task<ClockSample>? sample = null;
        lock (gate)
        {
            if (CanWait)
            {
                // DXGI and DWM have no timeout parameter. Let at most one wait run off the render thread.
                if (inFlight is null || inFlight.IsCompleted)
                {
                    var clock = new ClockRequest(generation, output, start, timeoutMs);
                    inFlight = Task.Run(() => ReadClock(clock));
                }
                sample = inFlight;
            }
        }

        if (sample is not null && sample.Wait(RemainingMilliseconds(start, timeoutMs)))
        {
            ClockSample value = sample.Result;
            lock (gate)
            {
                if (value.Observed && value.Generation == generation && !occluded && !disposed)
                {
                    targetTicks = value.TargetTicks;
                    return true;
                }
            }
        }

        int left;
        while ((left = RemainingMilliseconds(start, timeoutMs)) > 0)
            Thread.Sleep(left);
        return false;
    }

    private ClockSample ReadClock(ClockRequest clock)
    {
        try
        {
            if (Volatile.Read(ref disposed))
                return default;
            bool observed = clock.Output is { } output && !dxgiFailed && WaitForBlank(output);
            int left = RemainingMilliseconds(clock.Start, clock.TimeoutMs);
            if (!observed && left > 0 && Win32Version.Build >= 22000 && !compositorFailed)
            {
                uint result = DCompositionWaitForCompositorClock(0, 0, (uint)left);
                if (result is 0x102 or 0xC01E0006) // WAIT_TIMEOUT, STATUS_GRAPHICS_PRESENT_OCCLUDED
                    return default;
                observed = result == 0;
                if (!observed)
                    FailClock(ref compositorFailed, "compositor clock", unchecked((int)result));
            }
            if (!observed && RemainingMilliseconds(clock.Start, clock.TimeoutMs) > 0 && !dwmFailed)
            {
                long previousTarget = ReadTargetTicks();
                int result = DwmFlush();
                observed = result == 0 && previousTarget != 0 && ReadTargetTicks() > previousTarget;
                if (result < 0)
                    FailClock(ref dwmFailed, "DwmFlush", result);
            }
            return observed ? new ClockSample(true, clock.Generation, ReadTargetTicks()) : default;
        }
        catch (Exception e)
        {
            lock (gate)
            {
                if (!dwmFailed)
                    Log.Warning($"[Windows] The display clock is unavailable: {e.Message}");
                dxgiFailed = compositorFailed = dwmFailed = true;
                Report();
            }
            return default;
        }
    }

    private bool WaitForBlank(SafeDxgiOutput output)
    {
        bool held = false;
        try
        {
            output.DangerousAddRef(ref held);
            nint value = output.DangerousGetHandle();
            // IDXGIOutput::WaitForVBlank is slot 10 (dxgi.h).
            var wait = (delegate* unmanaged[Stdcall]<nint, int>)(*(nint**)value)[10];
            int result = wait(value);
            if (result == 0)
                return true;
            if (result != 0x087A0001) // DXGI_STATUS_OCCLUDED
                FailClock(ref dxgiFailed, "DXGI vertical blank", result);
            return false;
        }
        catch (ObjectDisposedException)
        {
            return false; // The window moved or its display configuration changed.
        }
        finally
        {
            if (held)
                output.DangerousRelease();
        }
    }

    private long ReadTargetTicks()
    {
        if (predictionFailed)
            return 0;
        DwmTimingInfo info = default;
        info.Size = (uint)sizeof(DwmTimingInfo);
        int result = DwmGetCompositionTimingInfo(0, &info);
        if (result >= 0)
            return info.BlankTicks + info.RefreshPeriodTicks;
        predictionFailed = true;
        Log.Warning($"[Windows] Could not read DWM refresh timing (0x{result:X8}).");
        return 0;
    }

    private void FailClock(ref bool failed, string name, int error)
    {
        lock (gate)
        {
            failed = true;
            Log.Warning($"[Windows] The {name} failed (0x{error:X8}).");
            Report();
        }
    }

    internal void SetPreferredFrameRate(double framesPerSecond)
    {
        lock (gate)
        {
            if (UseVsync && !disposed && current.VariableRefresh && !occluded)
                SetBoost(framesPerSecond > current.MinRefreshHz);
        }
    }

    private void SetBoost(bool on)
    {
        if (boosted == on || Win32Version.Build < 22000 || (on && boostFailed))
            return;
        int result = DCompositionBoostCompositorClock(on ? 1 : 0);
        if (result >= 0)
            boosted = on;
        else if (!boostFailed)
        {
            boostFailed = true;
            Log.Warning($"[Windows] The compositor clock boost failed (0x{result:X8}).");
        }
    }

    private void Report()
    {
        Win32Report.Set("display.refresh_hz", current.RefreshHz);
        Win32Report.Set("display.min_refresh_hz", current.MinRefreshHz);
        Win32Report.Set("display.variable_refresh", current.VariableRefresh);
        Win32Report.Set("display.vsync_signal", CanWait);
    }

    public void Dispose()
    {
        lock (gate)
        {
            disposed = true;
            SetBoost(false);
            output?.Dispose();
            output = null;
            window.Window.SetWindowsDisplayTiming(null);
        }
    }

    private static int RemainingMilliseconds(long start, int timeoutMs) =>
        Math.Max(0, (int)Math.Ceiling(timeoutMs - Stopwatch.GetElapsedTime(start).TotalMilliseconds));

    private readonly record struct ClockRequest(int Generation, SafeDxgiOutput? Output, long Start, int TimeoutMs);
    private readonly record struct ClockSample(bool Observed, int Generation, long TargetTicks);

    // dwmapi.h packs the structure to 1 byte. The rest of the 292-byte structure is output we don't read.
    [StructLayout(LayoutKind.Sequential, Pack = 1, Size = 292)]
    private struct DwmTimingInfo
    {
        public uint Size, RefreshNumerator, RefreshDenominator;
        public long RefreshPeriodTicks;
        public uint ComposeNumerator, ComposeDenominator;
        public long BlankTicks;
    }

    [LibraryImport("dcomp.dll")]
    private static partial int DCompositionBoostCompositorClock(int enable);

    [LibraryImport("dcomp.dll")]
    private static partial uint DCompositionWaitForCompositorClock(uint count, nint handles, uint timeoutMs);

    [LibraryImport("dwmapi.dll")]
    private static partial int DwmFlush();

    [LibraryImport("dwmapi.dll")]
    private static partial int DwmGetCompositionTimingInfo(nint window, DwmTimingInfo* timing);
}

internal static class Win32DisplayRates
{
    internal static double Hertz(uint numerator, uint denominator) => denominator == 0 ? 0 : (double)numerator / denominator;

    internal static DisplayTimingInfo Timing(double pathHz, double physicalHz, bool boost) =>
        boost && pathHz > 0 && physicalHz > pathHz
            ? new DisplayTimingInfo(physicalHz, pathHz, true)
            : new DisplayTimingInfo(pathHz, pathHz, false);
}

[SupportedOSPlatform("windows")]
internal sealed class SafeDxgiOutput : SafeHandle
{
    internal SafeDxgiOutput(nint output) : base(0, ownsHandle: true) => SetHandle(output);

    public override bool IsInvalid => handle == 0;
    protected override bool ReleaseHandle()
    {
        Win32Com.Release(handle);
        return true;
    }
}

public sealed partial class DesktopWindow
{
    private const uint VirtualModeAware = 0x10, VirtualRefreshRateAware = 0x40;
    private const uint SupportsVirtualMode = 0x8, BoostRefreshRate = 0x10;
    private const int InsufficientBuffer = 122;

    [SupportedOSPlatform("windows")]
    internal static nint WindowsTimingMonitor(nint hwnd) => MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);

    [SupportedOSPlatform("windows")]
    internal static unsafe DisplayTimingInfo QueryWindowsTiming(nint monitor)
    {
        if (monitor == 0 || TryGetMonitorDeviceName(monitor) is not { } device)
            return DisplayTimingInfo.Unknown;

        uint flags = QDC_ONLY_ACTIVE_PATHS;
        if (Win32Version.Build >= 22000)
            flags |= VirtualModeAware | VirtualRefreshRateAware;
        DisplayTimingInfo timing = QueryConfigTiming(device, flags);
        if (timing.RefreshHz > 0)
            return timing;

        var mode = new DisplayDeviceMode { Size = (ushort)sizeof(DisplayDeviceMode) };
        if (EnumDisplaySettingsExW(device, -1, &mode, 0) != 0 && mode.Frequency > 1)
            return Win32DisplayRates.Timing(mode.Frequency, 0, false);
        return DisplayTimingInfo.Unknown;
    }

    [SupportedOSPlatform("windows")]
    private static unsafe DisplayTimingInfo QueryConfigTiming(string device, uint flags)
    {
        // The topology can change between sizing and reading. Read the new sizes once more if it did.
        for (int attempt = 0; attempt < 2; attempt++)
        {
            if (GetDisplayConfigBufferSizes(flags, out uint pathCount, out uint modeCount) != 0 || pathCount == 0)
                break;
            var paths = new DisplayConfigPathInfo[pathCount];
            var modes = new DisplayConfigModeInfo[Math.Max(1u, modeCount)];
            fixed (DisplayConfigPathInfo* pPaths = paths)
            fixed (DisplayConfigModeInfo* pModes = modes)
            {
                int error = QueryDisplayConfig(flags, ref pathCount, pPaths, ref modeCount, pModes, 0);
                if (error == InsufficientBuffer)
                    continue;
                if (error != 0)
                    break;
                for (int i = 0; i < pathCount; i++)
                {
                    ref DisplayConfigPathInfo path = ref pPaths[i];
                    var source = new DisplayConfigSourceDeviceName
                    {
                        Header = new DisplayConfigDeviceInfoHeader
                        {
                            Type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                            Size = (uint)sizeof(DisplayConfigSourceDeviceName),
                            AdapterId = path.SourceInfo.AdapterId,
                            Id = path.SourceInfo.Id
                        }
                    };
                    if (DisplayConfigGetDeviceInfo(&source) != 0 ||
                        !device.Equals(ReadFixedNullTerminated(source.ViewGdiDeviceName, 32), StringComparison.OrdinalIgnoreCase))
                        continue;

                    DisplayConfigRational rate = path.TargetInfo.RefreshRate;
                    double pathHz = Win32DisplayRates.Hertz(rate.Numerator, rate.Denominator);
                    if (pathHz <= 0)
                        continue;
                    bool boost = (flags & VirtualRefreshRateAware) != 0 && (path.Flags & BoostRefreshRate) != 0;
                    uint index = path.TargetInfo.ModeInfoIdx;
                    if ((flags & VirtualModeAware) != 0 && (path.Flags & SupportsVirtualMode) != 0)
                        index >>= 16; // targetModeInfoIdx occupies the high half of the index union.
                    double physicalHz = 0;
                    if (boost && index < modeCount && pModes[index].InfoType == 2)
                    {
                        // DISPLAYCONFIG_TARGET_MODE begins with VIDEO_SIGNAL_INFO. vSyncFreq follows pixelRate and hSyncFreq.
                        DisplayConfigRational physical = *(DisplayConfigRational*)(pModes[index].ModeData + 16);
                        physicalHz = Win32DisplayRates.Hertz(physical.Numerator, physical.Denominator);
                    }
                    return Win32DisplayRates.Timing(pathHz, physicalHz, boost);
                }
                break;
            }
        }
        return DisplayTimingInfo.Unknown;
    }

    [SupportedOSPlatform("windows")]
    internal static unsafe SafeDxgiOutput? FindWindowsTimingOutput(nint monitor)
    {
        Guid iid = IID_IDXGIFactory1;
        if (CreateDXGIFactory1(in iid, out nint factory) < 0 || factory == 0)
            return null;
        try
        {
            // IDXGIFactory1::EnumAdapters1, IDXGIAdapter::EnumOutputs, and IDXGIOutput::GetDesc (dxgi.h).
            var adapters = (delegate* unmanaged[Stdcall]<nint, uint, out nint, int>)(*(nint**)factory)[12];
            for (uint a = 0; adapters(factory, a, out nint adapter) >= 0 && adapter != 0; a++)
            {
                try
                {
                    var outputs = (delegate* unmanaged[Stdcall]<nint, uint, out nint, int>)(*(nint**)adapter)[7];
                    for (uint o = 0; outputs(adapter, o, out nint output) >= 0 && output != 0; o++)
                    {
                        var describe = (delegate* unmanaged[Stdcall]<nint, out DxgiOutputDesc, int>)(*(nint**)output)[7];
                        if (describe(output, out DxgiOutputDesc desc) >= 0 && desc.Monitor == monitor)
                            return new SafeDxgiOutput(output);
                        Win32Com.Release(output);
                    }
                }
                finally
                {
                    Win32Com.Release(adapter);
                }
            }
        }
        finally
        {
            Win32Com.Release(factory);
        }
        return null;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct DxgiOutputDesc
    {
        public fixed char DeviceName[32];
        public NativeRect DesktopCoordinates;
        public int AttachedToDesktop;
        public uint Rotation;
        public nint Monitor;
    }

    [StructLayout(LayoutKind.Explicit, Size = 220)]
    private struct DisplayDeviceMode
    {
        [FieldOffset(68)] public ushort Size;
        [FieldOffset(184)] public uint Frequency;
    }

    [LibraryImport("user32.dll", StringMarshalling = StringMarshalling.Utf16)]
    private static unsafe partial int EnumDisplaySettingsExW(string device, int mode, DisplayDeviceMode* data, uint flags);
}
