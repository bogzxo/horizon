using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>The Quick Look controller and data source installed in the window's responder chain.</summary>
[SupportedOSPlatform("macos")]
internal static unsafe class MacQuickLook
{
    private const string Framework = "/System/Library/Frameworks/QuickLookUI.framework/QuickLookUI";
    private const nuint KeyDown = 10, Escape = 53;
    private static readonly HashSet<nint> controllerClasses = [];
    private static nint window, windowDelegate, source, panel, itemUrl;
    private static string? path;

    internal static bool Toggle(nint hostWindow, string filePath)
    {
        using var pool = MacObjC.Pool();
        if (hostWindow == 0 || !EnsureController(hostWindow))
            return false;

        if (path == filePath && MacObjC.SendBool(panel, MacObjC.Sel("isVisible")))
        {
            Close();
            return true;
        }

        nint url = MacWorkspace.FileUrl(filePath);
        if (url == 0)
            return false;

        MacObjC.Release(itemUrl);
        itemUrl = MacObjC.Retain(url);
        path = filePath;
        MacObjC.SendVoid(panel, MacObjC.Sel("updateController"));
        MacObjC.SendVoid(panel, MacObjC.Sel("makeKeyAndOrderFront:"), 0);
        if (!ControlsPanel())
            MacObjC.SendVoid(panel, MacObjC.Sel("updateController"));
        if (!ControlsPanel())
        {
            Log.Warning("[Quick Look] The preview panel could not find the window's controller.");
            Close();
            return false;
        }

        if (MacObjC.Send(panel, MacObjC.Sel("dataSource")) != source ||
            MacObjC.Send(panel, MacObjC.Sel("delegate")) != source)
            SetPanelSource(panel);
        MacObjC.SendVoid(panel, MacObjC.Sel("reloadData"));
        MacObjC.SendVoid(panel, MacObjC.Sel("setCurrentPreviewItemIndex:"), 0);
        return true;
    }

    private static bool EnsureController(nint hostWindow)
    {
        if (source != 0 && window != hostWindow)
            return false;

        if (source == 0 && !CreateDataSource())
            return false;

        window = hostWindow;
        windowDelegate = MacObjC.Send(window, MacObjC.Sel("delegate"));
        // SDL makes its window listener the content view's next responder. Put the Quick Look
        // controller callbacks on that listener and the window without changing their responder chain.
        InstallController(MacObjC.ClassOf(window));
        InstallController(MacObjC.ClassOf(windowDelegate));
        return true;
    }

    private static bool CreateDataSource()
    {
        if (MacObjC.Class("QLPreviewPanel") == 0 && !NativeLibrary.TryLoad(Framework, out _))
            return false;
        panel = MacObjC.Send(MacObjC.Class("QLPreviewPanel"), MacObjC.Sel("sharedPreviewPanel"));
        if (panel == 0)
            return false;

        const string name = "HorizonQuickLookDataSource";
        nint type = MacClassBuilder.Find(name);
        if (type == 0)
        {
            type = new MacClassBuilder(name)
                .AddProtocol("QLPreviewPanelDataSource")
                .AddProtocol("QLPreviewPanelDelegate")
                .AddMethod("previewPanel:handleEvent:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, byte>)&HandleEvent, "c@:@@")
                .AddMethod("windowWillClose:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&WindowWillClose, "v@:@")
                .AddMethod("numberOfPreviewItemsInPreviewPanel:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint>)&Count, "q@:@")
                .AddMethod("previewPanel:previewItemAtIndex:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, nint>)&Item, "@@:@q")
                .Register();
        }

        source = MacObjC.New(type);
        return source != 0;
    }

    private static void InstallController(nint type)
    {
        if (type == 0 || !controllerClasses.Add(type))
            return;

        MacClassBuilder.ReplaceMethod(type, "acceptsPreviewPanelControl:",
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, byte>)&Accepts, "c@:@");
        MacClassBuilder.ReplaceMethod(type, "beginPreviewPanelControl:",
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&Begin, "v@:@");
        MacClassBuilder.ReplaceMethod(type, "endPreviewPanelControl:",
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&End, "v@:@");
    }

    private static bool IsController(nint value) => value != 0 && (value == window || value == windowDelegate);

    private static bool ControlsPanel() => IsController(MacObjC.Send(panel, MacObjC.Sel("currentController")));

    private static void Close()
    {
        MacObjC.SendVoid(panel, MacObjC.Sel("orderOut:"), 0);
        ClearItem();
    }

    private static void ClearItem()
    {
        nint url = itemUrl;
        itemUrl = 0;
        path = null;
        MacObjC.SendVoid(panel, MacObjC.Sel("updateController"));
        MacObjC.Release(url);
    }

    private static void ClearPanelSource(nint preview)
    {
        if (MacObjC.Send(preview, MacObjC.Sel("dataSource")) == source)
            MacObjC.SendVoid(preview, MacObjC.Sel("setDataSource:"), 0);
        if (MacObjC.Send(preview, MacObjC.Sel("delegate")) == source)
            MacObjC.SendVoid(preview, MacObjC.Sel("setDelegate:"), 0);
    }

    internal static void Dispose()
    {
        if (source == 0)
            return;

        using var pool = MacObjC.Pool();
        Close();
        ClearPanelSource(panel);
        MacObjC.Release(source);
        window = windowDelegate = source = panel = 0;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static byte Accepts(nint self, nint command, nint preview) =>
        itemUrl != 0 && preview == panel && IsController(self) ? (byte)1 : (byte)0;

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Begin(nint self, nint command, nint preview)
    {
        if (IsController(self) && preview == panel)
            SetPanelSource(preview);
    }

    private static void SetPanelSource(nint preview)
    {
        MacObjC.SendVoid(preview, MacObjC.Sel("setDataSource:"), source);
        MacObjC.SendVoid(preview, MacObjC.Sel("setDelegate:"), source);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void End(nint self, nint command, nint preview)
    {
        if (IsController(self) && preview == panel)
            ClearPanelSource(preview);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static byte HandleEvent(nint self, nint command, nint preview, nint evt)
    {
        if (preview != panel || MacObjC.SendUInt(evt, MacObjC.Sel("type")) != KeyDown ||
            (ushort)MacObjC.SendUInt(evt, MacObjC.Sel("keyCode")) != Escape)
            return 0;

        Close();
        return 1;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void WindowWillClose(nint self, nint command, nint notification)
    {
        if (MacObjC.Send(notification, MacObjC.Sel("object")) == panel)
            ClearItem();
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nint Count(nint self, nint command, nint preview) => itemUrl == 0 ? 0 : 1;

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nint Item(nint self, nint command, nint preview, nint index) => index == 0 ? itemUrl : 0;
}
