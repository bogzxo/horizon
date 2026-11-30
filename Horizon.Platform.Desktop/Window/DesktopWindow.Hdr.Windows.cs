using System.Runtime.InteropServices;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

// Discovers the active display's HDR state, luminance headroom, SDR reference white level, and color gamut on Windows
// via Win32 DisplayConfig (DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO / GET_SDR_WHITE_LEVEL) and DXGI 1.6
// (IDXGIOutput6::GetDesc1). Exposes partial extension hooks so macOS EDR (DesktopWindow.Mac.cs) can plug in cleanly.
public sealed partial class DesktopWindow
{
    private readonly Lock colorInfoLock = new();
    private DisplayColorInfo colorInfo = DisplayColorInfo.Sdr;
    private nint lastColorMonitor;

    /// <summary>The HDR/EDR state, luminance headroom, SDR white level, and color gamut of the display holding this window. From any thread.</summary>
    public DisplayColorInfo ColorInfo
    {
        get
        {
            lock (colorInfoLock)
                return colorInfo;
        }
    }

    /// <summary>Enables or disables extended dynamic range (HDR/EDR) content presentation for this window. From any thread.</summary>
    public void SetHdrContentEnabled(bool enabled)
    {
        SetPlatformHdrContentEnabled(enabled);
    }

    /// <summary>Extension hook for non-Windows platforms (e.g. macOS EDR) to refresh <see cref="ColorInfo"/>.</summary>
    partial void RefreshPlatformColorInfo();

    /// <summary>Extension hook for non-Windows platforms (e.g. macOS CAMetalLayer.wantsExtendedDynamicRangeContent).</summary>
    partial void SetPlatformHdrContentEnabled(bool enabled);

    /// <summary>Publishes updated display color information and notifies <see cref="IPlatformEvents.DisplayColorChanged"/> if changed.</summary>
    internal void ApplyColorInfo(DisplayColorInfo info)
    {
        lock (colorInfoLock)
        {
            if (colorInfo == info)
                return;
            colorInfo = info;
        }

        if (host.HasEvents)
            Events.DisplayColorChanged(info);
    }

    /// <summary>Refreshes <see cref="ColorInfo"/> for the monitor currently holding the window. Thread of the window.</summary>
    private void RefreshDisplayColor()
    {
        if (OperatingSystem.IsWindows())
        {
            nint hwnd = frameHandle != 0 ? frameHandle : Win32Handle;
            if (hwnd == 0)
                return;

            nint monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            lastColorMonitor = monitor;
            DisplayColorInfo queried = QueryWindowsDisplayColor(monitor);
            ApplyColorInfo(queried);
            return;
        }

        RefreshPlatformColorInfo();
    }

    /// <summary>Checks whether the window moved onto a different Win32 monitor and refreshes HDR info only when it changed.</summary>
    private void CheckWindowsMonitorColorChange(nint hwnd)
    {
        if (!OperatingSystem.IsWindows() || hwnd == 0)
            return;

        nint monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if (monitor == 0 || monitor == lastColorMonitor)
            return;

        lastColorMonitor = monitor;
        ApplyColorInfo(QueryWindowsDisplayColor(monitor));
    }

    /// <summary>
    /// Pure helper combining DisplayConfig and DXGI 1.6 readings into a <see cref="DisplayColorInfo"/>.
    /// </summary>
    internal static DisplayColorInfo ComputeWindowsColorInfo(
        bool hasDisplayConfig,
        bool advancedColorEnabled,
        uint rawSdrWhiteLevel,
        bool hasDxgi,
        uint dxgiColorSpace,
        float maxLuminance,
        float maxFullFrameLuminance)
    {
        float sdrWhiteNits = rawSdrWhiteLevel > 0
            ? Math.Clamp((rawSdrWhiteLevel / 1000.0f) * 80.0f, 80.0f, 480.0f)
            : 80.0f;

        bool dxgiHdr = dxgiColorSpace is DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 or DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709;
        bool isHdr = hasDisplayConfig ? advancedColorEnabled : (hasDxgi && dxgiHdr);

        if (!isHdr)
            return new DisplayColorInfo(false, 1.0f, 1.0f, sdrWhiteNits, DisplayColorGamut.Srgb);

        float peakNits = float.IsFinite(maxLuminance) && maxLuminance > 0.0f
            ? maxLuminance
            : (float.IsFinite(maxFullFrameLuminance) && maxFullFrameLuminance > 0.0f ? maxFullFrameLuminance : sdrWhiteNits);

        float currentHeadroom = MathF.Max(1.0f, peakNits / sdrWhiteNits);
        float maxPotential = MathF.Max(currentHeadroom, float.IsFinite(maxFullFrameLuminance) && maxFullFrameLuminance > 0.0f ? maxFullFrameLuminance / sdrWhiteNits : currentHeadroom);

        DisplayColorGamut gamut = dxgiColorSpace switch
        {
            DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709 => DisplayColorGamut.ExtendedLinearSrgb,
            DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 => DisplayColorGamut.Rec2020,
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P2020 => DisplayColorGamut.Rec2020,
            _ => DisplayColorGamut.ExtendedLinearSrgb
        };

        return new DisplayColorInfo(true, currentHeadroom, maxPotential, sdrWhiteNits, gamut);
    }

    private static unsafe DisplayColorInfo QueryWindowsDisplayColor(nint monitor)
    {
        if (monitor == 0)
            return DisplayColorInfo.Sdr;

        try
        {
            string? gdiDeviceName = TryGetMonitorDeviceName(monitor);
            bool advancedColorEnabled = false;
            uint rawSdrWhiteLevel = 0;
            bool hasDisplayConfig = !string.IsNullOrEmpty(gdiDeviceName) &&
                TryQueryDisplayConfigColor(gdiDeviceName, out advancedColorEnabled, out rawSdrWhiteLevel);

            bool hasDxgi = TryQueryDxgiOutput6(monitor, out uint dxgiColorSpace, out float maxLuminance, out float maxFullFrameLuminance);

            return ComputeWindowsColorInfo(
                hasDisplayConfig,
                advancedColorEnabled,
                rawSdrWhiteLevel,
                hasDxgi,
                dxgiColorSpace,
                maxLuminance,
                maxFullFrameLuminance);
        }
        catch (Exception ex)
        {
            Log.Warning($"[DisplayColor] Windows HDR discovery failed, falling back to SDR: {ex.Message}");
            return DisplayColorInfo.Sdr;
        }
    }

    private static unsafe string? TryGetMonitorDeviceName(nint monitor)
    {
        MonitorInfoEx info = default;
        info.Size = sizeof(MonitorInfoEx);
        if (GetMonitorInfoExW(monitor, &info) == 0)
            return null;

        return ReadFixedNullTerminated(info.DeviceName, 32);
    }

    private static unsafe bool TryQueryDisplayConfigColor(string gdiDeviceName, out bool advancedColorEnabled, out uint rawSdrWhiteLevel)
    {
        advancedColorEnabled = false;
        rawSdrWhiteLevel = 0;

        uint pathCount = 0, modeCount = 0;
        if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, out pathCount, out modeCount) != 0 || pathCount == 0)
            return false;

        var paths = new DisplayConfigPathInfo[pathCount];
        var modes = new DisplayConfigModeInfo[Math.Max(1u, modeCount)];

        fixed (DisplayConfigPathInfo* pPaths = paths)
        fixed (DisplayConfigModeInfo* pModes = modes)
        {
            if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, ref pathCount, pPaths, ref modeCount, pModes, 0) != 0)
                return false;

            for (int i = 0; i < (int)pathCount; i++)
            {
                DisplayConfigSourceDeviceName sourceName = default;
                sourceName.Header = new DisplayConfigDeviceInfoHeader
                {
                    Type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    Size = (uint)sizeof(DisplayConfigSourceDeviceName),
                    AdapterId = pPaths[i].SourceInfo.AdapterId,
                    Id = pPaths[i].SourceInfo.Id
                };

                if (DisplayConfigGetDeviceInfo(&sourceName) != 0)
                    continue;

                string pathDevice = ReadFixedNullTerminated(sourceName.ViewGdiDeviceName, 32);
                if (!string.Equals(pathDevice, gdiDeviceName, StringComparison.OrdinalIgnoreCase))
                    continue;

                bool gotAny = false;

                DisplayConfigGetAdvancedColorInfo colorInfo = default;
                colorInfo.Header = new DisplayConfigDeviceInfoHeader
                {
                    Type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                    Size = (uint)sizeof(DisplayConfigGetAdvancedColorInfo),
                    AdapterId = pPaths[i].TargetInfo.AdapterId,
                    Id = pPaths[i].TargetInfo.Id
                };

                if (DisplayConfigGetDeviceInfo(&colorInfo) == 0)
                {
                    advancedColorEnabled = (colorInfo.Value & 0x2u) != 0;
                    gotAny = true;
                }

                DisplayConfigSdrWhiteLevel whiteLevel = default;
                whiteLevel.Header = new DisplayConfigDeviceInfoHeader
                {
                    Type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    Size = (uint)sizeof(DisplayConfigSdrWhiteLevel),
                    AdapterId = pPaths[i].TargetInfo.AdapterId,
                    Id = pPaths[i].TargetInfo.Id
                };

                if (DisplayConfigGetDeviceInfo(&whiteLevel) == 0)
                {
                    rawSdrWhiteLevel = whiteLevel.SdrWhiteLevel;
                    gotAny = true;
                }

                return gotAny;
            }
        }

        return false;
    }

    private static unsafe bool TryQueryDxgiOutput6(nint targetMonitor, out uint colorSpace, out float maxLuminance, out float maxFullFrameLuminance)
    {
        colorSpace = 0;
        maxLuminance = 0.0f;
        maxFullFrameLuminance = 0.0f;

        Guid factoryIid = IID_IDXGIFactory1;
        nint factory = 0;
        try
        {
            if (CreateDXGIFactory1(in factoryIid, out factory) < 0 || factory == 0)
                return false;

            // IDXGIFactory1::EnumAdapters1 is vtable slot 12
            var enumAdapters1 = (delegate* unmanaged[Stdcall]<nint, uint, out nint, int>)(*(nint**)factory)[12];

            for (uint adapterIndex = 0; ; adapterIndex++)
            {
                nint adapter = 0;
                int hrAdapter = enumAdapters1(factory, adapterIndex, out adapter);
                if (hrAdapter == DXGI_ERROR_NOT_FOUND || hrAdapter < 0 || adapter == 0)
                    break;

                try
                {
                    // IDXGIAdapter::EnumOutputs is vtable slot 7
                    var enumOutputs = (delegate* unmanaged[Stdcall]<nint, uint, out nint, int>)(*(nint**)adapter)[7];

                    for (uint outputIndex = 0; ; outputIndex++)
                    {
                        nint output = 0;
                        int hrOutput = enumOutputs(adapter, outputIndex, out output);
                        if (hrOutput == DXGI_ERROR_NOT_FOUND || hrOutput < 0 || output == 0)
                            break;

                        nint output6 = 0;
                        try
                        {
                            // IUnknown::QueryInterface is vtable slot 0
                            var queryInterface = (delegate* unmanaged[Stdcall]<nint, in Guid, out nint, int>)(*(nint**)output)[0];
                            Guid output6Iid = IID_IDXGIOutput6;
                            if (queryInterface(output, in output6Iid, out output6) < 0 || output6 == 0)
                                continue;

                            // IDXGIOutput6::GetDesc1 is vtable slot 27
                            var getDesc1 = (delegate* unmanaged[Stdcall]<nint, out DxgiOutputDesc1, int>)(*(nint**)output6)[27];
                            if (getDesc1(output6, out DxgiOutputDesc1 desc) < 0)
                                continue;

                            if (desc.Monitor != targetMonitor)
                                continue;

                            colorSpace = desc.ColorSpace;
                            maxLuminance = desc.MaxLuminance;
                            maxFullFrameLuminance = desc.MaxFullFrameLuminance;
                            return true;
                        }
                        finally
                        {
                            if (output6 != 0) Marshal.Release(output6);
                            Marshal.Release(output);
                        }
                    }
                }
                finally
                {
                    Marshal.Release(adapter);
                }
            }
        }
        finally
        {
            if (factory != 0)
                Marshal.Release(factory);
        }

        return false;
    }

    private static unsafe string ReadFixedNullTerminated(char* buffer, int maxChars)
    {
        int len = 0;
        while (len < maxChars && buffer[len] != '\0')
            len++;
        return new string(buffer, 0, len);
    }

    private const uint QDC_ONLY_ACTIVE_PATHS = 0x00000002;
    private const int DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME = 1;
    private const int DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO = 9;
    private const int DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL = 11;

    private const uint DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709 = 1;
    private const uint DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 = 12;
    private const uint DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P2020 = 17;
    private const int DXGI_ERROR_NOT_FOUND = unchecked((int)0x887A0002);

    private static readonly Guid IID_IDXGIFactory1 = new("770aae78-f26f-4dba-a829-253c83d1b387");
    private static readonly Guid IID_IDXGIOutput6 = new("068346e8-aaec-4b84-add7-137f513f77a1");

    [StructLayout(LayoutKind.Sequential)]
    private struct Luid
    {
        public uint LowPart;
        public int HighPart;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DisplayConfigRational
    {
        public uint Numerator;
        public uint Denominator;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DisplayConfigPathSourceInfo
    {
        public Luid AdapterId;
        public uint Id;
        public uint ModeInfoIdx;
        public uint StatusFlags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DisplayConfigPathTargetInfo
    {
        public Luid AdapterId;
        public uint Id;
        public uint ModeInfoIdx;
        public uint OutputTechnology;
        public uint Rotation;
        public uint Scaling;
        public DisplayConfigRational RefreshRate;
        public uint ScanLineOrdering;
        public int TargetAvailable;
        public uint StatusFlags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DisplayConfigPathInfo
    {
        public DisplayConfigPathSourceInfo SourceInfo;
        public DisplayConfigPathTargetInfo TargetInfo;
        public uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct DisplayConfigModeInfo
    {
        public uint InfoType;
        public uint Id;
        public Luid AdapterId;
        public fixed byte ModeData[48];
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DisplayConfigDeviceInfoHeader
    {
        public int Type;
        public uint Size;
        public Luid AdapterId;
        public uint Id;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct DisplayConfigSourceDeviceName
    {
        public DisplayConfigDeviceInfoHeader Header;
        public fixed char ViewGdiDeviceName[32];
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DisplayConfigGetAdvancedColorInfo
    {
        public DisplayConfigDeviceInfoHeader Header;
        public uint Value;
        public uint ColorEncoding;
        public uint BitsPerColorChannel;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DisplayConfigSdrWhiteLevel
    {
        public DisplayConfigDeviceInfoHeader Header;
        public uint SdrWhiteLevel;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct MonitorInfoEx
    {
        public int Size;
        public NativeRect Monitor;
        public NativeRect Work;
        public uint Flags;
        public fixed char DeviceName[32];
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct DxgiOutputDesc1
    {
        public fixed char DeviceName[32];
        public NativeRect DesktopCoordinates;
        public int AttachedToDesktop;
        public uint Rotation;
        public nint Monitor;
        public uint BitsPerColor;
        public uint ColorSpace;
        public fixed float RedPrimary[2];
        public fixed float GreenPrimary[2];
        public fixed float BluePrimary[2];
        public fixed float WhitePoint[2];
        public float MinLuminance;
        public float MaxLuminance;
        public float MaxFullFrameLuminance;
    }

    [DllImport("user32.dll")]
    private static extern nint MonitorFromWindow(nint hwnd, uint flags);

    [DllImport("user32.dll", EntryPoint = "GetMonitorInfoW")]
    // Pass the fixed UTF-16 device buffer directly to Win32.
    private static extern unsafe int GetMonitorInfoExW(nint monitor, MonitorInfoEx* info);

    [DllImport("user32.dll")]
    private static extern int GetDisplayConfigBufferSizes(uint flags, out uint numPathArrayElements, out uint numModeInfoArrayElements);

    [DllImport("user32.dll")]
    private static extern unsafe int QueryDisplayConfig(
        uint flags,
        ref uint numPathArrayElements,
        DisplayConfigPathInfo* pathArray,
        ref uint numModeInfoArrayElements,
        DisplayConfigModeInfo* modeInfoArray,
        nint currentTopologyId);

    [DllImport("user32.dll")]
    private static extern unsafe int DisplayConfigGetDeviceInfo(void* requestPacket);

    [DllImport("dxgi.dll")]
    private static extern int CreateDXGIFactory1(in Guid riid, out nint ppFactory);
}
