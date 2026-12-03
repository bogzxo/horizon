using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>
/// A window subclass (SetWindowSubclass): a handler that hears the window's messages before whatever procedure it has,
/// GLFW's or the custom frame's, and can answer one itself or let it go on. Every Windows integration that needs a
/// message installs its own, under its own id from <see cref="Ids"/>, so none of them edits another's procedure.
/// <para>
/// There's one static, <see cref="UnmanagedCallersOnlyAttribute"/> procedure for all of them, which finds its subclass
/// through the handle comctl32 passes back, so nothing depends on a delegate being kept alive. Everything is on the
/// window's thread: install, the messages, dispose. A subclass takes itself off when the window is destroyed.
/// </para>
/// </summary>
[SupportedOSPlatform("windows")]
internal sealed unsafe class Win32Subclass : IDisposable
{
    /// <summary>The ids subclasses are installed under, one per integration, all of them here so none is used twice.</summary>
    public static class Ids
    {
        /// <summary>WindowsTouch's, "HZTC", which it declares itself.</summary>
        public const nuint Touch = 0x48_5A_54_43;

        /// <summary>Win32Services' own, for the platform report.</summary>
        public const nuint Services = 0x48_5A_53_56; // "HZSV"

        /// <summary>Package W1's: the display's rate and the window's visibility.</summary>
        public const nuint DisplayTiming = 0x48_5A_44_54; // "HZDT"

        /// <summary>Package W1's: power settings and sleep.</summary>
        public const nuint Power = 0x48_5A_50_57; // "HZPW"

        /// <summary>Package W2's: the frame's appearance and the system's light and dark.</summary>
        public const nuint Chrome = 0x48_5A_43_48; // "HZCH"

        /// <summary>Package W3's: the taskbar button's messages.</summary>
        public const nuint Shell = 0x48_5A_53_48; // "HZSH"

        /// <summary>Package W4's: the IME.</summary>
        public const nuint TextInput = 0x48_5A_49_4D; // "HZIM"

        /// <summary>Package W5's: the wheel, the pen and the touchpad.</summary>
        public const nuint PointerInput = 0x48_5A_50_49; // "HZPI"

        /// <summary>Package W6's.</summary>
        public const nuint System = 0x48_5A_53_59; // "HZSY"

        /// <summary>The borderless fullscreen window's display-change observer.</summary>
        public const nuint Fullscreen = 0x48_5A_46_53; // "HZFS"
    }

    /// <summary>
    /// What a subclass does with a message. True when it answered the message itself with <paramref name="result"/>,
    /// which then goes no further; false lets it go on to the window's own procedure.
    /// </summary>
    public delegate bool Handler(nint window, uint message, nint wParam, nint lParam, out nint result);

    private static readonly delegate* unmanaged[Stdcall]<nint, uint, nint, nint, nuint, nuint, nint> Procedure = &Heard;

    private readonly Handler handler;
    private readonly string name;
    private GCHandle self;
    private bool installed, failed;

    private Win32Subclass(nint window, nuint id, string name, Handler handler)
    {
        Window = window;
        Id = id;
        this.name = name;
        this.handler = handler;
    }

    /// <summary>The window it hears.</summary>
    public nint Window { get; }

    /// <summary>The id it's installed under.</summary>
    public nuint Id { get; }

    /// <summary>Whether it's on the window now.</summary>
    public bool Installed => installed;

    /// <summary>
    /// Puts a subclass on the window, null when Windows wouldn't (it's logged). Thread of the window.
    /// <paramref name="name"/> is what the log calls it.
    /// </summary>
    public static Win32Subclass? Install(nint window, nuint id, string name, Handler handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        if (window == 0)
            return null;

        var subclass = new Win32Subclass(window, id, name, handler);
        subclass.self = GCHandle.Alloc(subclass);
        if (!Win32.SetWindowSubclass(window, Procedure, id, (nuint)GCHandle.ToIntPtr(subclass.self)))
        {
            subclass.self.Free();
            Log.Warning($"[Windows] The window wouldn't take the {name} subclass, it's left out.");
            return null;
        }

        subclass.installed = true;
        return subclass;
    }

    /// <summary>Takes the subclass off the window. Thread of the window.</summary>
    public void Dispose()
    {
        if (!installed)
            return;

        installed = false;
        if (Win32.IsWindow(Window))
            Win32.RemoveWindowSubclass(Window, Procedure, Id);
        if (self.IsAllocated)
            self.Free();
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static nint Heard(nint window, uint message, nint wParam, nint lParam, nuint id, nuint data)
    {
        var subclass = data == 0 ? null : GCHandle.FromIntPtr((nint)data).Target as Win32Subclass;
        if (subclass is null)
            return Win32.DefSubclassProc(window, message, wParam, lParam);

        // Going with the window, the subclass lets go of it before the procedure below it does
        if (message == Win32.WM_NCDESTROY)
        {
            nint passed = Win32.DefSubclassProc(window, message, wParam, lParam);
            subclass.Dispose();
            return passed;
        }

        if (!subclass.failed)
        {
            try
            {
                if (subclass.handler(window, message, wParam, lParam, out nint result))
                    return result;
            }
            catch (Exception e)
            {
                // A handler that threw once is left out for the rest of the session, the window goes on without it
                subclass.failed = true;
                Log.Warning($"[Windows] The {subclass.name} subclass failed on message 0x{message:X4} and is off from now on, {e.Message}");
            }
        }

        return Win32.DefSubclassProc(window, message, wParam, lParam);
    }
}
