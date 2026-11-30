using System.Runtime.InteropServices;

using Silk.NET.Core.Loader;
using Silk.NET.SDL;

using Horizon.Core;

namespace Horizon.Platform.Desktop;

// Which of the two the window is made with, and what SDL needs that GLFW didn't. GLFW on Windows, where the frame is
// Windows' own to drag and snap (DesktopWindow.Frame.Windows). SDL on a Mac, where GLFW has no Vulkan, and on Linux,
// where GLFW's window has no way to be dragged on Wayland (a Wayland client can't say where its window is, the compositor
// moves it, which SDL asks for through its hit test, see DesktopWindow.Frame) and closed itself under XWayland as it was
// made. HORIZON_WINDOWING=glfw or sdl says otherwise, for finding out which of them something is down to.
public sealed partial class DesktopWindow
{
    private static int linuxSdlResolverInstalled;
    private static int macMomentumConfigured;

    /// <summary>Overrides AppKit scrolling momentum for the process, before the first SDL window is created.</summary>
    public static bool? MacSystemMomentum { get; set; }

    /// <summary>Whether the window is SDL's, rather than GLFW's.</summary>
    public static bool UsesSdl { get; } = Environment.GetEnvironmentVariable("HORIZON_WINDOWING")?.ToLowerInvariant() switch
    {
        "glfw" => false,
        "sdl" => true,
        _ => !OperatingSystem.IsWindows()
    };

    /// <summary>
    /// Helper method to get the windowing and the input of whichever of the two the window is made with going, before
    /// the first window is made. GLFW has no Vulkan to offer on a Mac (cheers, Apple), SDL has (through a Metal surface)
    /// and can be told where MoltenVK is.
    /// </summary>
    internal static void RegisterPlatform(string? appId, bool startHidden)
    {
        if (UsesSdl)
        {
            if (OperatingSystem.IsMacOS() && MacSystemMomentum is { } enabled &&
                Interlocked.Exchange(ref macMomentumConfigured, 1) == 0)
                MacScrollWatch.ConfigureMomentum(enabled);
            LoadMoltenVK();
            ConfigureSdl(appId);
            ConfigureLinuxSdlLoader();
            ApplySdlVideoHints(OperatingSystem.IsMacOS() && startHidden);
            Silk.NET.Windowing.Sdl.SdlWindowing.RegisterPlatform();
            Silk.NET.Input.Sdl.SdlInput.RegisterPlatform();
        }
        else
        {
            Silk.NET.Windowing.Glfw.GlfwWindowing.RegisterPlatform();
            Silk.NET.Input.Glfw.GlfwInput.RegisterPlatform();
        }
    }

    /// <summary>
    /// Ensures SDL2 loads reliably on Linux in both Debug and Release builds, and prefers the system's Wayland-capable
    /// <c>libSDL2-2.0.so.0</c> under Wayland sessions because Silk.NET's bundled <c>libSDL2-2.0.so</c> is built without
    /// the Wayland video driver. Falls back cleanly to the bundled native binary when no system SDL2 is installed.
    /// </summary>
    private static void ConfigureLinuxSdlLoader()
    {
        if (!OperatingSystem.IsLinux() || Interlocked.Exchange(ref linuxSdlResolverInstalled, 1) != 0)
            return;

        if (PathResolver.Default is not DefaultPathResolver resolver)
            return;

        string rid = RuntimeInformation.ProcessArchitecture switch
        {
            Architecture.Arm64 => "linux-arm64",
            Architecture.Arm => "linux-arm",
            _ => "linux-x64"
        };

        resolver.Resolvers.Insert(0, name => ResolveLinuxSdl(name, rid));
    }

    private static IEnumerable<string> ResolveLinuxSdl(string name, string rid)
    {
        if (!name.Contains("SDL2", StringComparison.OrdinalIgnoreCase))
            yield break;

        string? videoDriver = Environment.GetEnvironmentVariable("SDL_VIDEODRIVER");
        bool wantWayland = !string.IsNullOrEmpty(Environment.GetEnvironmentVariable("WAYLAND_DISPLAY"))
            && !string.Equals(videoDriver, "x11", StringComparison.OrdinalIgnoreCase);

        string beside = Path.Combine(AppContext.BaseDirectory, "libSDL2-2.0.so");
        string inRuntimes = Path.Combine(AppContext.BaseDirectory, "runtimes", rid, "native", "libSDL2-2.0.so");

        // On Wayland, prefer the distro's libSDL2-2.0.so.0 which includes the Wayland driver (Silk's bundled copy only has X11).
        if (wantWayland)
            yield return "libSDL2-2.0.so.0";

        if (File.Exists(beside))
            yield return beside;
        if (File.Exists(inRuntimes))
            yield return inRuntimes;

        if (!wantWayland)
            yield return "libSDL2-2.0.so.0";
    }

    /// <summary>
    /// Helper method to point SDL at MoltenVK, which the engine brings with it (Silk.NET.MoltenVK.Native, next to
    /// the exe), on a Mac. SDL loads its Vulkan by the SDL_VULKAN_LIBRARY hint when there is one, which is set here
    /// to the full path so it needn't be anywhere dyld looks on its own, and the Vulkan API loader of Silk.NET
    /// finds the same dylib by name once it is loaded. With the Vulkan SDK installed and no dylib next to the exe
    /// SDL finds the SDK's loader by itself and MoltenVK comes through that instead.
    /// </summary>
    private static void LoadMoltenVK()
    {
        if (!OperatingSystem.IsMacOS()) return;
        if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable("SDL_VULKAN_LIBRARY"))) return;

        foreach (string candidate in new[] { Path.Combine(AppContext.BaseDirectory, "libMoltenVK.dylib"), Path.Combine(AppContext.BaseDirectory, "runtimes", "osx", "native", "libMoltenVK.dylib") })
        {
            if (!File.Exists(candidate)) continue;
            try
            {
                System.Runtime.InteropServices.NativeLibrary.Load(candidate);
                Environment.SetEnvironmentVariable("SDL_VULKAN_LIBRARY", candidate);
                Logging.Log.Info($"[Window Manager] MoltenVK is {candidate}.");
                return;
            }
            catch (Exception e)
            {
                Logging.Log.Warning($"[Window Manager] MoltenVK at {candidate} would not load, {e.Message}");
            }
        }
    }

    // What an event pushed only to wake the window's thread is, one of SDL's own for a program to use
    private const uint SDL_USEREVENT = 0x8000;

    // Whether the window's thread waits on SDL's events while nothing is happening, see DesktopWindow.Waiting
    private bool sdlWaiting;

    /// <summary>
    /// Helper method to tell SDL what it reads from the environment as it starts, before it does. Wayland first and X11
    /// when there's no Wayland (an X session, or a desktop that has no Wayland), the window's name to the desktop, and
    /// no frame of libdecor's round a window that draws its own.
    /// </summary>
    private static void ConfigureSdl(string? appId)
    {
        if (!OperatingSystem.IsLinux() && !OperatingSystem.IsFreeBSD())
            return;

        Default("SDL_VIDEODRIVER", "wayland,x11");

        // The .desktop file the window belongs to, which is where a Wayland desktop gets its icon and name from
        string id = appId ?? Path.GetFileNameWithoutExtension(Environment.ProcessPath) ?? "horizon";
        Default("SDL_VIDEO_WAYLAND_WMCLASS", id);
        Default("SDL_VIDEO_X11_WMCLASS", id);
        Default("SDL_APP_NAME", id);

        // A window with the system's frame gets libdecor's on a desktop with no frames of its own (GNOME)
        Default("SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR", "1");

        // Every pixel the screen has, scaled by Horizon's UI rather than stretched by the compositor
        Default("SDL_VIDEO_WAYLAND_SCALE_TO_DISPLAY", "1");

        static void Default(string name, string value)
        {
            if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(name)))
                Environment.SetEnvironmentVariable(name, value);
        }
    }

    internal static void ApplySdlVideoHints(bool backgroundOnMac)
    {
        // The usual Silk.NET accessor initializes video as soon as it is read.
        var sdl = SdlProvider.UninitializedSDL.Value;
        // SDL disables display sleep by default. Allow it even if a host has already initialized video.
        sdl.SetHintWithPriority("SDL_VIDEO_ALLOW_SCREENSAVER", "1", HintPriority.Override);
        if (sdl.WasInit(Sdl.InitVideo) != 0)
            sdl.EnableScreenSaver();
        if (backgroundOnMac)
            sdl.SetHintWithPriority("SDL_MAC_BACKGROUND_APP", "1", HintPriority.Override);
    }

    /// <summary>
    /// Helper method to wait for SDL to have something to say, so long at the most. Leaves what came for the window to
    /// hear the usual way. Thread of the window.
    /// </summary>
    private static unsafe void WaitForSdl(int milliseconds) => SdlProvider.SDL.Value.WaitEventTimeout((Event*)null, milliseconds);

    /// <summary>Helper method to wake the window's thread out of <see cref="WaitForSdl"/>, from any thread.</summary>
    private static unsafe void WakeSdl()
    {
        Event wake = default;
        wake.Type = SDL_USEREVENT;
        SdlProvider.SDL.Value.PushEvent(&wake);
    }

    /// <summary>
    /// Whether the window can be put somewhere by the program, which a Wayland window can't (the compositor places it,
    /// and moves it when the title bar is dragged, see DesktopWindow.HitTest). Asked of SDL, which knows which it's on.
    /// </summary>
    public static unsafe bool CanPlaceWindow
    {
        get
        {
            if (!UsesSdl)
                return true;

            byte* driver = SdlProvider.SDL.Value.GetCurrentVideoDriver();
            return driver == null || System.Runtime.InteropServices.Marshal.PtrToStringUTF8((nint)driver) != "wayland";
        }
    }

    /// <summary>The SDL window underneath, null when the window isn't SDL's (or isn't made yet).</summary>
    private unsafe Silk.NET.SDL.Window* SdlWindow =>
        UsesSdl && _window.Native?.Sdl is { } handle && handle != 0 ? (Silk.NET.SDL.Window*)handle : null;

    /// <summary>The native SDL_Window pointer, or 0 when the window isn't SDL's.</summary>
    internal unsafe nint SdlWindowHandle => (nint)SdlWindow;
}
