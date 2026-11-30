using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// The Win32 constants, structures and functions the Windows integrations share, in one place so no two of them declare
/// their own copy. Every import is blittable (<see cref="LibraryImportAttribute"/> with pointers, handles as
/// <see cref="nint"/>), which NativeAOT and trimming take as they are. Values are from the Windows SDK's headers
/// (10.0.26100); something added here is checked against them first.
/// </summary>
[SupportedOSPlatform("windows")]
internal static unsafe partial class Win32
{
    // HRESULTs
    public const int S_OK = 0, S_FALSE = 1;
    public const int E_NOTIMPL = unchecked((int)0x80004001), E_NOINTERFACE = unchecked((int)0x80004002);
    public const int E_POINTER = unchecked((int)0x80004003), E_FAIL = unchecked((int)0x80004005);
    public const int E_INVALIDARG = unchecked((int)0x80070057), E_OUTOFMEMORY = unchecked((int)0x8007000E);
    public const int RPC_E_CHANGED_MODE = unchecked((int)0x80010106);

    // Window messages
    public const uint WM_DESTROY = 0x0002, WM_SIZE = 0x0005, WM_ACTIVATE = 0x0006, WM_KILLFOCUS = 0x0008;
    public const uint WM_SETTINGCHANGE = 0x001A, WM_ACTIVATEAPP = 0x001C, WM_CANCELMODE = 0x001F;
    public const uint WM_WINDOWPOSCHANGED = 0x0047, WM_NCDESTROY = 0x0082, WM_NCHITTEST = 0x0084;
    public const uint WM_KEYDOWN = 0x0100, WM_CHAR = 0x0102, WM_SYSCOMMAND = 0x0112, WM_UNICHAR = 0x0109;
    public const uint WM_MOUSEWHEEL = 0x020A, WM_MOUSEHWHEEL = 0x020E;
    public const uint WM_POINTERUPDATE = 0x0245, WM_POINTERDOWN = 0x0246, WM_POINTERUP = 0x0247;
    public const uint WM_IME_STARTCOMPOSITION = 0x010D, WM_IME_ENDCOMPOSITION = 0x010E, WM_IME_COMPOSITION = 0x010F;
    public const uint WM_IME_SETCONTEXT = 0x0281, WM_IME_NOTIFY = 0x0282;
    public const uint WM_POWERBROADCAST = 0x0218, WM_DPICHANGED = 0x02E0, WM_DISPLAYCHANGE = 0x007E;
    public const uint WM_DWMCOMPOSITIONCHANGED = 0x031E, WM_WTSSESSION_CHANGE = 0x02B1;
    public const uint WM_USER = 0x0400, WM_APP = 0x8000;

    // Windows of no size, for messages only (CreateWindowExW's parent)
    public static readonly nint HWND_MESSAGE = -3;

    // GetWindowLongPtrW
    public const int GWL_STYLE = -16, GWL_EXSTYLE = -20;

    // DPI awareness contexts, the pseudo handles SetThreadDpiAwarenessContext and the like take
    public static readonly nint DPI_AWARENESS_CONTEXT_UNAWARE = -1;
    public static readonly nint DPI_AWARENESS_CONTEXT_SYSTEM_AWARE = -2;
    public static readonly nint DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE = -3;
    public static readonly nint DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4;
    public static readonly nint DPI_AWARENESS_CONTEXT_UNAWARE_GDISCALED = -5;

    // DwmSetWindowAttribute
    public const int DWMWA_USE_IMMERSIVE_DARK_MODE = 20, DWMWA_WINDOW_CORNER_PREFERENCE = 33;
    public const int DWMWA_BORDER_COLOR = 34, DWMWA_CAPTION_COLOR = 35, DWMWA_TEXT_COLOR = 36;
    public const int DWMWA_SYSTEMBACKDROP_TYPE = 38, DWMWA_CLOAKED = 14, DWMWA_EXTENDED_FRAME_BOUNDS = 9;

    // CoInitializeEx and RoInitialize
    public const uint COINIT_APARTMENTTHREADED = 0x2, COINIT_MULTITHREADED = 0x0;
    public const int RO_INIT_SINGLETHREADED = 0, RO_INIT_MULTITHREADED = 1;
    public const uint CLSCTX_INPROC_SERVER = 0x1, CLSCTX_LOCAL_SERVER = 0x4;

    // IME
    public const uint GCS_COMPSTR = 0x0008, GCS_RESULTSTR = 0x0800, GCS_CURSORPOS = 0x0080;
    public const uint CFS_POINT = 0x0002, CFS_EXCLUDE = 0x0080;

    /// <summary>Whether an HRESULT says it worked, S_FALSE included.</summary>
    public static bool Succeeded(int hr) => hr >= 0;

    /// <summary>An HRESULT as the SDK writes it, 0x80004005, for logs and the platform report.</summary>
    public static string Hr(int hr) => $"0x{unchecked((uint)hr):X}";

    /// <summary>The low and high words of a message's parameter.</summary>
    public static int LoWord(nint value) => (int)(value & 0xFFFF);

    /// <inheritdoc cref="LoWord"/>
    public static int HiWord(nint value) => (int)((value >> 16) & 0xFFFF);

    /// <summary>The signed x and y of a message's point, which may be negative on a screen left of or above the main one.</summary>
    public static (int X, int Y) PointOf(nint lParam) => ((short)(lParam & 0xFFFF), (short)((lParam >> 16) & 0xFFFF));

    [StructLayout(LayoutKind.Sequential)]
    public struct POINT
    {
        public int X, Y;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT
    {
        public int Left, Top, Right, Bottom;
        public readonly int Width => Right - Left;
        public readonly int Height => Bottom - Top;
    }

    /// <summary>RtlGetVersion's answer, the real version whatever the manifest says.</summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct OSVERSIONINFOW
    {
        public uint dwOSVersionInfoSize, dwMajorVersion, dwMinorVersion, dwBuildNumber, dwPlatformId;
        public fixed char szCSDVersion[128];
    }

    // ntdll

    [LibraryImport("ntdll.dll")]
    public static partial int RtlGetVersion(OSVERSIONINFOW* info);

    // kernel32

    [LibraryImport("kernel32.dll")]
    public static partial uint GetCurrentThreadId();

    // user32

    [LibraryImport("user32.dll", EntryPoint = "CreateWindowExW", StringMarshalling = StringMarshalling.Utf16)]
    public static partial nint CreateWindowExW(uint exStyle, string className, string? windowName, uint style, int x, int y, int width, int height, nint parent, nint menu, nint instance, nint param);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool DestroyWindow(nint window);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool IsWindow(nint window);

    [LibraryImport("user32.dll")]
    public static partial nint SendMessageW(nint window, uint message, nint wParam, nint lParam);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool PostMessageW(nint window, uint message, nint wParam, nint lParam);

    [LibraryImport("user32.dll")]
    public static partial nint GetWindowLongPtrW(nint window, int index);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool GetWindowRect(nint window, RECT* rect);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool GetClientRect(nint window, RECT* rect);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool ScreenToClient(nint window, POINT* point);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool ClientToScreen(nint window, POINT* point);

    [LibraryImport("user32.dll")]
    public static partial uint GetDpiForWindow(nint window);

    [LibraryImport("user32.dll")]
    public static partial nint GetWindowDpiAwarenessContext(nint window);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool AreDpiAwarenessContextsEqual(nint a, nint b);

    [LibraryImport("user32.dll")]
    public static partial uint GetWindowThreadProcessId(nint window, uint* process);

    // dwmapi

    [LibraryImport("dwmapi.dll")]
    public static partial int DwmSetWindowAttribute(nint window, int attribute, void* value, int size);

    [LibraryImport("dwmapi.dll")]
    public static partial int DwmGetWindowAttribute(nint window, int attribute, void* value, int size);

    // shell32

    [LibraryImport("shell32.dll", StringMarshalling = StringMarshalling.Utf16)]
    public static partial int GetCurrentProcessExplicitAppUserModelID(char** appId);

    // powrprof

    [LibraryImport("powrprof.dll")]
    public static partial uint PowerRegisterSuspendResumeNotification(uint flags, nint recipient, nint* registration);

    [LibraryImport("powrprof.dll")]
    public static partial uint PowerUnregisterSuspendResumeNotification(nint registration);

    // combase (COM and the Windows Runtime)

    [LibraryImport("combase.dll")]
    public static partial int CoInitializeEx(nint reserved, uint model);

    [LibraryImport("combase.dll")]
    public static partial void CoUninitialize();

    [LibraryImport("combase.dll")]
    public static partial int CoCreateInstance(Guid* clsid, nint outer, uint context, Guid* iid, nint* instance);

    [LibraryImport("combase.dll")]
    public static partial void* CoTaskMemAlloc(nuint size);

    [LibraryImport("combase.dll")]
    public static partial void CoTaskMemFree(void* memory);

    [LibraryImport("combase.dll")]
    public static partial int RoInitialize(int type);

    [LibraryImport("combase.dll")]
    public static partial int WindowsCreateString(char* text, uint length, nint* hstring);

    [LibraryImport("combase.dll")]
    public static partial int WindowsDeleteString(nint hstring);

    [LibraryImport("combase.dll")]
    public static partial char* WindowsGetStringRawBuffer(nint hstring, uint* length);

    [LibraryImport("combase.dll")]
    public static partial int RoGetActivationFactory(nint classId, Guid* iid, nint* factory);

    [LibraryImport("combase.dll")]
    public static partial int RoActivateInstance(nint classId, nint* instance);

    // imm32

    [LibraryImport("imm32.dll")]
    public static partial nint ImmGetContext(nint window);

    [LibraryImport("imm32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool ImmReleaseContext(nint window, nint context);

    [LibraryImport("imm32.dll")]
    public static partial int ImmGetCompositionStringW(nint context, uint index, void* buffer, uint length);

    // comctl32 (subclassing, see Win32Subclass)

    [LibraryImport("comctl32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool SetWindowSubclass(nint window, delegate* unmanaged[Stdcall]<nint, uint, nint, nint, nuint, nuint, nint> procedure, nuint id, nuint data);

    [LibraryImport("comctl32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static partial bool RemoveWindowSubclass(nint window, delegate* unmanaged[Stdcall]<nint, uint, nint, nint, nuint, nuint, nint> procedure, nuint id);

    [LibraryImport("comctl32.dll")]
    public static partial nint DefSubclassProc(nint window, uint message, nint wParam, nint lParam);
}

/// <summary>The version of Windows this runs on, read once from RtlGetVersion so no manifest or shim can lie about it.</summary>
internal static class Win32Version
{
    private static readonly Lazy<(int Major, int Minor, int Build)> version = new(Read);

    /// <summary>The build number, 26100 for Windows 11 24H2, 19045 for Windows 10 22H2. 0 anywhere but Windows.</summary>
    public static int Build => version.Value.Build;

    /// <summary>The major version, 10 for both Windows 10 and 11. 0 anywhere but Windows.</summary>
    public static int Major => version.Value.Major;

    /// <summary>Whether this is Windows at <paramref name="build"/> or later, false anywhere else.</summary>
    public static bool IsAtLeast(int build) => Build >= build;

    /// <summary>Windows 11 (build 22000) or later, which has rounded corners, the border colour and Mica.</summary>
    public static bool IsWindows11 => IsAtLeast(22000);

    private static unsafe (int, int, int) Read()
    {
        if (!OperatingSystem.IsWindows())
            return (0, 0, 0);

        Win32.OSVERSIONINFOW info = default;
        info.dwOSVersionInfoSize = (uint)sizeof(Win32.OSVERSIONINFOW);
        if (Win32.RtlGetVersion(&info) == 0)
            return ((int)info.dwMajorVersion, (int)info.dwMinorVersion, (int)info.dwBuildNumber);

        Version fallback = Environment.OSVersion.Version;
        return (fallback.Major, fallback.Minor, fallback.Build);
    }
}
