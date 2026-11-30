using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>The Quick Look controller and data source installed in the window's responder chain.</summary>
[SupportedOSPlatform("macos")]
internal static unsafe class MacQuickLook
{
    private const string Framework = "/System/Library/Frameworks/QuickLookUI.framework/QuickLookUI";
    private static nint window, responder, panel, itemUrl;
    private static string? path;

    internal static bool Toggle(nint hostWindow, string filePath)
    {
        using var pool = MacObjC.Pool();
        if (hostWindow == 0 || !EnsureController(hostWindow))
            return false;

        if (path == filePath && MacObjC.SendBool(panel, MacObjC.Sel("isVisible")))
        {
            MacObjC.SendVoid(panel, MacObjC.Sel("orderOut:"), 0);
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
        if (MacObjC.Send(panel, MacObjC.Sel("currentController")) == responder)
            MacObjC.SendVoid(panel, MacObjC.Sel("reloadData"));
        return true;
    }

    private static bool EnsureController(nint hostWindow)
    {
        if (responder != 0)
            return window == hostWindow;

        if (MacObjC.Class("QLPreviewPanel") == 0 && !NativeLibrary.TryLoad(Framework, out _))
            return false;
        panel = MacObjC.Send(MacObjC.Class("QLPreviewPanel"), MacObjC.Sel("sharedPreviewPanel"));
        if (panel == 0)
            return false;

        const string name = "HorizonQuickLookController";
        nint type = MacClassBuilder.Find(name);
        if (type == 0)
        {
            type = new MacClassBuilder(name, "NSResponder")
                .AddProtocol("QLPreviewPanelDataSource")
                .AddMethod("acceptsPreviewPanelControl:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, byte>)&Accepts, "c@:@")
                .AddMethod("beginPreviewPanelControl:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&Begin, "v@:@")
                .AddMethod("endPreviewPanelControl:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&End, "v@:@")
                .AddMethod("numberOfPreviewItemsInPreviewPanel:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint>)&Count, "q@:@")
                .AddMethod("previewPanel:previewItemAtIndex:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, nint>)&Item, "@@:@q")
                .Register();
        }

        responder = MacObjC.New(type);
        if (responder == 0)
            return false;

        window = hostWindow;
        nint next = MacObjC.Send(window, MacObjC.Sel("nextResponder"));
        MacObjC.SendVoid(responder, MacObjC.Sel("setNextResponder:"), next);
        MacObjC.SendVoid(window, MacObjC.Sel("setNextResponder:"), responder);
        return true;
    }

    internal static void Dispose()
    {
        if (responder == 0)
            return;

        using var pool = MacObjC.Pool();
        if (MacObjC.Send(panel, MacObjC.Sel("currentController")) == responder)
        {
            MacObjC.SendVoid(panel, MacObjC.Sel("orderOut:"), 0);
            MacObjC.SendVoid(panel, MacObjC.Sel("setDataSource:"), 0);
        }
        if (MacObjC.Send(window, MacObjC.Sel("nextResponder")) == responder)
            MacObjC.SendVoid(window, MacObjC.Sel("setNextResponder:"), MacObjC.Send(responder, MacObjC.Sel("nextResponder")));
        MacObjC.SendVoid(panel, MacObjC.Sel("updateController"));
        MacObjC.Release(responder);
        MacObjC.Release(itemUrl);
        window = responder = panel = itemUrl = 0;
        path = null;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static byte Accepts(nint self, nint command, nint preview) => itemUrl != 0 ? (byte)1 : (byte)0;

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Begin(nint self, nint command, nint preview) =>
        MacObjC.SendVoid(preview, MacObjC.Sel("setDataSource:"), self);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void End(nint self, nint command, nint preview) =>
        MacObjC.SendVoid(preview, MacObjC.Sel("setDataSource:"), 0);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nint Count(nint self, nint command, nint preview) => itemUrl == 0 ? 0 : 1;

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nint Item(nint self, nint command, nint preview, nint index) => index == 0 ? itemUrl : 0;
}
