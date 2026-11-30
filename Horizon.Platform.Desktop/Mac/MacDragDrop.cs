using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Core;

namespace Horizon.Platform.Desktop;

/// <summary>
/// Native macOS drag-and-drop bridge: registers <c>NSDraggingDestination</c> on SDL's <c>contentView</c> for live
/// Finder drag enter/over/leave/drop feedback, starts outgoing drags via <c>beginDraggingSessionWithItems:event:source:</c>,
/// and records recent documents in <c>NSDocumentController</c>. NativeAOT-safe via <see cref="MacObjC"/> and
/// <c>[UnmanagedCallersOnly]</c> function pointers.
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacDragDrop : IDisposable
{
    private const nuint NSDragOperationNone = 0;
    private const nuint NSDragOperationCopy = 1;
    private const string PasteboardTypeFileUrl = "public.file-url";

    private static MacDragDrop? active;
    private static nint dragSourceClass;
    private static nint dragSourceInstance;

    private readonly nint window;
    private readonly Func<Vector2, Vector2> toPixels;
    private readonly Action<FileDrop> onDrop;
    private readonly Action? wake;
    private bool holding;
    private Vector2 lastPosition = new(float.NaN);
    private int disposed;

    private MacDragDrop(nint window, Func<Vector2, Vector2> toPixels, Action<FileDrop> onDrop, Action? wake)
    {
        this.window = window;
        this.toPixels = toPixels;
        this.onDrop = onDrop;
        this.wake = wake;
    }

    /// <summary>Installs <c>NSDraggingDestination</c> handlers on <paramref name="nsWindow"/>'s <c>contentView</c>. Main thread.</summary>
    public static MacDragDrop? Install(nint nsWindow, Func<Vector2, Vector2> toPixels, Action<FileDrop> onDrop, Action? wake = null)
    {
        if (!OperatingSystem.IsMacOS() || nsWindow == 0)
            return null;

        try
        {
            using var pool = MacObjC.Pool();
            nint contentView = MacObjC.Send(nsWindow, MacObjC.Sel("contentView"));
            if (contentView == 0)
                return null;

            nint viewClass = MacObjC.ClassOf(contentView);
            if (viewClass == 0)
                return null;

            nint protocol = MacObjC.Runtime.GetProtocol("NSDraggingDestination");
            if (protocol != 0)
                MacObjC.Runtime.AddProtocol(viewClass, protocol);

            MacObjC.Runtime.ReplaceMethod(
                viewClass,
                MacObjC.Sel("draggingEntered:"),
                (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nuint>)&DraggingEntered,
                "Q@:@");
            MacObjC.Runtime.ReplaceMethod(
                viewClass,
                MacObjC.Sel("draggingUpdated:"),
                (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nuint>)&DraggingUpdated,
                "Q@:@");
            MacObjC.Runtime.ReplaceMethod(
                viewClass,
                MacObjC.Sel("draggingExited:"),
                (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&DraggingExited,
                "v@:@");
            MacObjC.Runtime.ReplaceMethod(
                viewClass,
                MacObjC.Sel("performDragOperation:"),
                (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, byte>)&PerformDragOperation,
                "c@:@");

            nint types = MacObjC.Send(MacObjC.Class("NSArray"), MacObjC.Sel("arrayWithObject:"), MacObjC.NSString(PasteboardTypeFileUrl));
            if (types != 0)
                MacObjC.SendVoid(contentView, MacObjC.Sel("registerForDraggedTypes:"), types);

            var installed = new MacDragDrop(nsWindow, toPixels, onDrop, wake);
            active = installed;
            return installed;
        }
        catch (Exception)
        {
            return null;
        }
    }

    /// <summary>Starts a native macOS outgoing file drag session for <paramref name="path"/>. Safe to call from any thread.</summary>
    public static bool BeginFileDrag(nint nsWindow, string path)
    {
        if (!OperatingSystem.IsMacOS() || nsWindow == 0 || string.IsNullOrWhiteSpace(path))
            return false;

        if (!File.Exists(path) && !Directory.Exists(path))
            return false;

        if (MacMain.IsMainThread)
        {
            using var pool = MacObjC.Pool();
            return BeginFileDragOnMainThread(nsWindow, path);
        }

        if (MacMain.Poster is null || MacMouseDownWatch.Last == 0)
            return false;

        MacMain.Run(() => BeginFileDragOnMainThread(nsWindow, path));
        return true;
    }

    /// <summary>Records <paramref name="path"/> in macOS Recent Documents via <c>NSDocumentController</c>. Safe from any thread.</summary>
    public static void NoteRecentDocument(string path)
    {
        if (!OperatingSystem.IsMacOS() || string.IsNullOrWhiteSpace(path))
            return;

        MacMain.Run(() =>
        {
            try
            {
                nint url = MacObjC.Send(MacObjC.Class("NSURL"), MacObjC.Sel("fileURLWithPath:"), MacObjC.NSString(path));
                if (url == 0)
                    return;

                nint controllerClass = MacObjC.Class("NSDocumentController");
                if (controllerClass == 0)
                    return;

                nint controller = MacObjC.Send(controllerClass, MacObjC.Sel("sharedDocumentController"));
                if (controller != 0)
                    MacObjC.SendVoid(controller, MacObjC.Sel("noteNewRecentDocumentURL:"), url);
            }
            catch (Exception)
            {
            }
        });
    }

    private static bool BeginFileDragOnMainThread(nint nsWindow, string path)
    {
        try
        {
            nint view = MacObjC.Send(nsWindow, MacObjC.Sel("contentView"));
            if (view == 0)
                return false;

            nint dragEvent = MacMouseDownWatch.Last;
            if (dragEvent == 0)
                dragEvent = MacObjC.Send(MacObjC.SharedApplication, MacObjC.Sel("currentEvent"));
            if (dragEvent == 0)
                return false;

            nint url = MacObjC.Send(MacObjC.Class("NSURL"), MacObjC.Sel("fileURLWithPath:"), MacObjC.NSString(path));
            if (url == 0)
                return false;

            nint dragItemClass = MacObjC.Class("NSDraggingItem");
            if (dragItemClass == 0)
                return false;

            nint dragItem = MacObjC.Send(MacObjC.Send(dragItemClass, MacObjC.Sel("alloc")), MacObjC.Sel("initWithPasteboardWriter:"), url);
            if (dragItem == 0)
                return false;

            try
            {
                MacPoint locInWindow = MacObjC.SendPoint(dragEvent, MacObjC.Sel("locationInWindow"));
                nint icon = 0;
                nint workspace = MacObjC.Send(MacObjC.Class("NSWorkspace"), MacObjC.Sel("sharedWorkspace"));
                if (workspace != 0)
                    icon = MacObjC.Send(workspace, MacObjC.Sel("iconForFile:"), MacObjC.NSString(path));

                var frame = new MacRect(locInWindow.X - 16.0, locInWindow.Y - 16.0, 32.0, 32.0);
                MacObjC.SendVoid(dragItem, MacObjC.Sel("setDraggingFrame:contents:"), frame, icon);

                nint items = MacObjC.Send(MacObjC.Class("NSArray"), MacObjC.Sel("arrayWithObject:"), dragItem);
                nint source = EnsureDragSource();
                if (items == 0 || source == 0)
                    return false;

                nint session = MacObjC.Send(view, MacObjC.Sel("beginDraggingSessionWithItems:event:source:"), items, dragEvent, source);
                return session != 0;
            }
            finally
            {
                MacObjC.Release(dragItem);
            }
        }
        catch (Exception)
        {
            return false;
        }
    }

    private static nint EnsureDragSource()
    {
        if (dragSourceInstance != 0)
            return dragSourceInstance;

        dragSourceClass = MacClassBuilder.Find("HorizonMacDraggingSource");
        if (dragSourceClass == 0)
        {
            dragSourceClass = new MacClassBuilder("HorizonMacDraggingSource")
                .AddMethod(
                    "draggingSession:sourceOperationMaskForDraggingContext:",
                    (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, nuint>)&SourceOperationMask,
                    "Q@:@q")
                .AddProtocol("NSDraggingSource")
                .Register();
        }

        dragSourceInstance = MacObjC.New(dragSourceClass);
        return dragSourceInstance;
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        if (ReferenceEquals(active, this))
            active = null;
    }

    private Vector2 LocationInPixels(nint view, nint draggingInfo)
    {
        MacPoint loc = MacObjC.SendPoint(draggingInfo, MacObjC.Sel("draggingLocation"));
        MacRect bounds = MacObjC.SendRect(view, MacObjC.Sel("bounds"));
        bool flipped = MacObjC.SendBool(view, MacObjC.Sel("isFlipped"));
        float x = (float)loc.X;
        float y = flipped ? (float)loc.Y : (float)(bounds.Height - loc.Y);
        return toPixels(new Vector2(x, y));
    }

    private static string[] ExtractFilePaths(nint draggingInfo)
    {
        nint pasteboard = MacObjC.Send(draggingInfo, MacObjC.Sel("draggingPasteboard"));
        if (pasteboard == 0)
            return [];

        nint items = MacObjC.Send(pasteboard, MacObjC.Sel("pasteboardItems"));
        if (items == 0)
            return [];

        nuint count = MacObjC.SendUInt(items, MacObjC.Sel("count"));
        if (count == 0)
            return [];

        var paths = new List<string>((int)Math.Min(count, 4096));
        nint objectAtIndex = MacObjC.Sel("objectAtIndex:");
        nint stringForType = MacObjC.Sel("stringForType:");
        nint fileUrlType = MacObjC.NSString(PasteboardTypeFileUrl);
        nint nsUrlClass = MacObjC.Class("NSURL");
        nint urlWithString = MacObjC.Sel("URLWithString:");
        nint pathSel = MacObjC.Sel("path");
        nint isFileUrlSel = MacObjC.Sel("isFileURL");

        for (nuint i = 0; i < count; i++)
        {
            nint item = MacObjC.Send(items, objectAtIndex, i);
            if (item == 0)
                continue;

            nint urlStr = MacObjC.Send(item, stringForType, fileUrlType);
            if (urlStr == 0)
                continue;

            nint url = MacObjC.Send(nsUrlClass, urlWithString, urlStr);
            if (url == 0 || !MacObjC.SendBool(url, isFileUrlSel))
                continue;

            string? path = MacObjC.ToManaged(MacObjC.Send(url, pathSel));
            if (!string.IsNullOrEmpty(path))
                paths.Add(path);
        }

        return paths.Count == 0 ? [] : [.. paths];
    }

    private void Notify(FileDrop drop)
    {
        try
        {
            onDrop(drop);
            wake?.Invoke();
            MacMain.WakeHost();
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nuint SourceOperationMask(nint self, nint selector, nint session, nint context) => NSDragOperationCopy;

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nuint DraggingEntered(nint self, nint selector, nint sender)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is not { } target || Volatile.Read(ref target.disposed) != 0)
                return NSDragOperationNone;

            string[] paths = ExtractFilePaths(sender);
            target.holding = paths.Length > 0;
            if (!target.holding)
                return NSDragOperationNone;

            Vector2 pos = target.LocationInPixels(self, sender);
            target.lastPosition = pos;
            long sequence = MacObjC.SendInt(sender, MacObjC.Sel("draggingSequenceNumber"));
            target.Notify(new FileDrop(FileDropKind.Enter, paths, pos) { SessionId = sequence });
            return NSDragOperationCopy;
        }
        catch (Exception)
        {
            return NSDragOperationNone;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nuint DraggingUpdated(nint self, nint selector, nint sender)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is not { } target || Volatile.Read(ref target.disposed) != 0 || !target.holding)
                return NSDragOperationNone;

            Vector2 pos = target.LocationInPixels(self, sender);
            if (pos != target.lastPosition)
            {
                target.lastPosition = pos;
                target.Notify(new FileDrop(FileDropKind.Over, [], pos));
            }
            return NSDragOperationCopy;
        }
        catch (Exception)
        {
            return NSDragOperationNone;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void DraggingExited(nint self, nint selector, nint sender)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is not { } target || Volatile.Read(ref target.disposed) != 0 || !target.holding)
                return;

            target.holding = false;
            target.Notify(FileDrop.Left);
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static byte PerformDragOperation(nint self, nint selector, nint sender)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is not { } target || Volatile.Read(ref target.disposed) != 0)
                return 0;

            target.holding = false;
            string[] paths = ExtractFilePaths(sender);
            if (paths.Length == 0)
            {
                target.Notify(FileDrop.Left);
                return 0;
            }

            Vector2 pos = target.LocationInPixels(self, sender);
            target.Notify(new FileDrop(FileDropKind.Drop, paths, pos));
            return 1;
        }
        catch (Exception)
        {
            return 0;
        }
    }
}
