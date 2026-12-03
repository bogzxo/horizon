using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS desktop services bridge implementing <see cref="IPlatformMacServices"/>:
/// <list type="bullet">
/// <item><c>NSSharingServicePicker</c> for sharing files or text anchored to window coordinates</item>
/// <item><c>NSServices</c> provider registered on <c>NSApp</c> (<c>askHexAgent:userData:error:</c> and <c>openInHex:userData:error:</c>)</item>
/// <item>Services requests for the editor's plain text selection and Continuity Camera imports</item>
/// <item>Coordination with <see cref="MacDragDrop"/>, <see cref="MacStatusItem"/>, <see cref="MacColorPanel"/>, and <see cref="MacPower"/> App Nap tokens</item>
/// </list>
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacServicesAndShare : IPlatformMacServices, IDisposable
{
    private const nuint NSRectEdgeMinY = 1;
    private const string PasteboardTypeString = MacSelectionService.PlainText;
    private const string PasteboardTypeFileUrl = "public.file-url";
    private const string PasteboardTypePng = "public.png";
    private const string PasteboardTypeTiff = "public.tiff";
    private const string PasteboardTypePdf = "com.adobe.pdf";

    private static MacServicesAndShare? active;
    private static nint servicesProviderClass;
    private static readonly HashSet<nint> requestorClasses = [];

    private readonly Func<nint> getWindow;
    private readonly Func<Vector2> getPixelScale;
    private readonly MacStatusItem statusItem;
    private readonly MacColorPanel colorPanel;
    private readonly MacSelectionService selectionService = new();

    private nint servicesProvider;
    private nint activeSharePicker;
    private int disposed;

    /// <inheritdoc />
    public bool IsSupported => OperatingSystem.IsMacOS() && Volatile.Read(ref disposed) == 0;

    /// <inheritdoc />
    public event Action<string>? StatusItemAction;

    /// <inheritdoc />
    public event Action<Vector4>? ColorPanelChanged;

    /// <inheritdoc />
    public event Action<string, string>? ServiceInvoked;

    /// <inheritdoc />
    public event Action<string>? ContinuityImageReceived;

    public MacServicesAndShare(Func<nint> getWindow, Func<Vector2> getPixelScale)
    {
        this.getWindow = getWindow;
        this.getPixelScale = getPixelScale;
        statusItem = new MacStatusItem();
        colorPanel = new MacColorPanel();
        statusItem.ActionInvoked += id => StatusItemAction?.Invoke(id);
        colorPanel.ColorChanged += rgba => ColorPanelChanged?.Invoke(rgba);
        active = this;

        if (OperatingSystem.IsMacOS())
            MacMain.Run(InstallServicesAndContinuityOnMainThread);
    }

    /// <inheritdoc />
    public void NoteRecentDocument(string path) => MacDragDrop.NoteRecentDocument(path);

    /// <inheritdoc />
    public bool BeginFileDrag(string path) => MacDragDrop.BeginFileDrag(getWindow(), path);

    /// <inheritdoc />
    public void UpdateStatusItem(string badge, bool busy, string statusLine, IReadOnlyList<(string Id, string Title)> menuActions) =>
        statusItem.Update(badge, busy, statusLine, menuActions);

    /// <inheritdoc />
    public void ShowSharePicker(string? filePath, string? text, float windowX, float windowY)
    {
        if (!IsSupported)
            return;

        if (string.IsNullOrWhiteSpace(filePath) && string.IsNullOrEmpty(text))
            return;

        MacMain.Run(() => ShowSharePickerOnMainThread(getWindow(), filePath, text, windowX, windowY));
    }

    /// <inheritdoc />
    public void OpenColorPanel(Vector4 initialRgba) => colorPanel.Open(initialRgba);

    /// <inheritdoc />
    public IDisposable? BeginBackgroundActivity(string reason) => MacPower.BeginBackgroundActivityScope(reason);

    public bool RevealInFinder(IReadOnlyList<string> paths) => InvokeOnMain(() => MacWorkspace.Reveal(paths));

    public bool ToggleQuickLook(string path) => InvokeOnMain(() => MacQuickLook.Toggle(MacMain.MainWindow, path));

    public long? PasteboardChangeCount => InvokeOnMain(MacClipboard.ChangeCount);

    public T? InvokeOnMain<T>(Func<T> work) => MacServices.InvokeOnMain(work);

    /// <summary>Installs the Services requestor once the window's content view exists. Main thread.</summary>
    internal void InstallServicesAndContinuityOnMainThread()
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        try
        {
            RegisterServicesProvider();
            InstallServicesRequestor(getWindow());
        }
        catch (Exception)
        {
        }
    }

    private void RegisterServicesProvider()
    {
        if (servicesProvider != 0)
            return;

        nint app = MacObjC.SharedApplication;
        if (app == 0)
            return;

        servicesProviderClass = MacClassBuilder.Find("HorizonServicesProvider");
        if (servicesProviderClass == 0)
        {
            servicesProviderClass = new MacClassBuilder("HorizonServicesProvider")
                .AddMethod(
                    "askHexAgent:userData:error:",
                    (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, nint*, void>)&AskHexAgent,
                    "v@:@@^@")
                .AddMethod(
                    "openInHex:userData:error:",
                    (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, nint*, void>)&OpenInHex,
                    "v@:@@^@")
                .Register();
        }

        servicesProvider = MacObjC.New(servicesProviderClass);
        if (servicesProvider != 0)
            MacObjC.SendVoid(app, MacObjC.Sel("setServicesProvider:"), servicesProvider);
    }

    private static void InstallServicesRequestor(nint nsWindow)
    {
        if (nsWindow == 0)
            return;

        nint contentView = MacObjC.Send(nsWindow, MacObjC.Sel("contentView"));
        if (contentView == 0)
            return;

        // SDL can switch first responder between the content view and its field editor.
        AttachRequestor(MacObjC.ClassOf(contentView));
        AttachRequestor(MacObjC.Class("SDLTranslatorResponder"));

        using var pool = MacObjC.Pool();
        nint arrayClass = MacObjC.Class("NSMutableArray");
        nint sendTypes = MacObjC.Send(arrayClass, MacObjC.Sel("array"));
        nint returnTypes = MacObjC.Send(arrayClass, MacObjC.Sel("array"));
        nint add = MacObjC.Sel("addObject:");
        foreach (string type in (ReadOnlySpan<string>)[PasteboardTypeString, MacSelectionService.LegacyPlainText])
        {
            nint nativeType = MacObjC.NSString(type);
            MacObjC.SendVoid(sendTypes, add, nativeType);
            MacObjC.SendVoid(returnTypes, add, nativeType);
        }
        foreach (string type in (ReadOnlySpan<string>)[PasteboardTypePng, PasteboardTypeTiff, PasteboardTypePdf])
            MacObjC.SendVoid(returnTypes, add, MacObjC.NSString(type));
        MacObjC.SendVoid(MacObjC.SharedApplication, MacObjC.Sel("registerServicesMenuSendTypes:returnTypes:"), sendTypes, returnTypes);
    }

    private static void AttachRequestor(nint viewClass)
    {
        if (viewClass == 0 || !requestorClasses.Add(viewClass))
            return;

        nint protocol = MacObjC.Runtime.GetProtocol("NSServicesMenuRequestor");
        if (protocol != 0)
            MacObjC.Runtime.AddProtocol(viewClass, protocol);

        MacObjC.Runtime.ReplaceMethod(
            viewClass,
            MacObjC.Sel("validRequestorForSendType:returnType:"),
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, nint>)&ValidRequestor,
            "@@:@@");
        MacObjC.Runtime.ReplaceMethod(
            viewClass,
            MacObjC.Sel("writeSelectionToPasteboard:types:"),
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, byte>)&WriteSelectionToPasteboard,
            "B@:@@");
        MacObjC.Runtime.ReplaceMethod(
            viewClass,
            MacObjC.Sel("readSelectionFromPasteboard:"),
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, byte>)&ReadSelectionFromPasteboard,
            "B@:@");
    }

    private void ShowSharePickerOnMainThread(nint nsWindow, string? filePath, string? text, float windowX, float windowY)
    {
        if (Volatile.Read(ref disposed) != 0 || nsWindow == 0)
            return;

        try
        {
            nint contentView = MacObjC.Send(nsWindow, MacObjC.Sel("contentView"));
            if (contentView == 0)
                return;

            nint pickerClass = MacObjC.Class("NSSharingServicePicker");
            if (pickerClass == 0)
                return;

            nint items = MacObjC.Send(MacObjC.Class("NSMutableArray"), MacObjC.Sel("array"));
            nint addObject = MacObjC.Sel("addObject:");

            if (!string.IsNullOrWhiteSpace(filePath))
            {
                nint url = MacObjC.Send(MacObjC.Class("NSURL"), MacObjC.Sel("fileURLWithPath:"), MacObjC.NSString(filePath));
                if (url != 0)
                    MacObjC.SendVoid(items, addObject, url);
            }

            if (!string.IsNullOrEmpty(text))
                MacObjC.SendVoid(items, addObject, MacObjC.NSString(text));

            if (MacObjC.SendUInt(items, MacObjC.Sel("count")) == 0)
                return;

            nint picker = MacObjC.Send(MacObjC.Send(pickerClass, MacObjC.Sel("alloc")), MacObjC.Sel("initWithItems:"), items);
            if (picker == 0)
                return;

            nint previous = Interlocked.Exchange(ref activeSharePicker, picker);
            if (previous != 0)
                MacObjC.Release(previous);

            Vector2 scale = getPixelScale();
            float scaleX = MathF.Max(0.01f, scale.X);
            float scaleY = MathF.Max(0.01f, scale.Y);
            double ptX = windowX / scaleX;
            double ptYFromTop = windowY / scaleY;

            MacRect bounds = MacObjC.SendRect(contentView, MacObjC.Sel("bounds"));
            bool flipped = MacObjC.SendBool(contentView, MacObjC.Sel("isFlipped"));
            double ptY = flipped ? ptYFromTop : Math.Max(0.0, bounds.Height - ptYFromTop);

            var rect = new MacRect(Math.Clamp(ptX, 0.0, Math.Max(1.0, bounds.Width)), Math.Clamp(ptY, 0.0, Math.Max(1.0, bounds.Height)), 1.0, 1.0);
            MacObjC.SendVoid(picker, MacObjC.Sel("showRelativeToRect:ofView:preferredEdge:"), rect, contentView, NSRectEdgeMinY);
        }
        catch (Exception)
        {
        }
    }

    /// <summary>Returns the file extension for supported Continuity Camera pasteboard UTIs, or null if unsupported.</summary>
    internal static string? ExtensionForContinuityType(string? uti) => uti switch
    {
        PasteboardTypePng => ".png",
        PasteboardTypePdf => ".pdf",
        PasteboardTypeTiff => ".tiff",
        _ => null
    };

    private static string ReadServicePayload(nint pasteboard, bool preferFileUrl)
    {
        if (pasteboard == 0)
            return string.Empty;

        nint stringForType = MacObjC.Sel("stringForType:");
        if (preferFileUrl)
        {
            nint urlStr = MacObjC.Send(pasteboard, stringForType, MacObjC.NSString(PasteboardTypeFileUrl));
            if (urlStr != 0)
            {
                nint url = MacObjC.Send(MacObjC.Class("NSURL"), MacObjC.Sel("URLWithString:"), urlStr);
                string? path = url != 0 ? MacObjC.ToManaged(MacObjC.Send(url, MacObjC.Sel("path"))) : null;
                if (!string.IsNullOrEmpty(path))
                    return path;
            }
        }

        nint text = MacObjC.Send(pasteboard, stringForType, MacObjC.NSString(PasteboardTypeString));
        return MacObjC.ToManaged(text) ?? string.Empty;
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        if (ReferenceEquals(active, this))
            active = null;

        statusItem.Dispose();
        colorPanel.Dispose();

        nint picker = Interlocked.Exchange(ref activeSharePicker, 0);
        nint provider = Interlocked.Exchange(ref servicesProvider, 0);
        if (picker == 0 && provider == 0)
            return;

        MacMain.Run(() =>
        {
            try
            {
                if (provider != 0)
                {
                    nint app = MacObjC.SharedApplication;
                    if (app != 0)
                        MacObjC.SendVoid(app, MacObjC.Sel("setServicesProvider:"), (nint)0);
                    MacObjC.Release(provider);
                }

                if (picker != 0)
                    MacObjC.Release(picker);
            }
            catch (Exception)
            {
            }
        });
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void AskHexAgent(nint self, nint selector, nint pasteboard, nint userData, nint* error)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is not { } current || Volatile.Read(ref current.disposed) != 0)
                return;

            string payload = ReadServicePayload(pasteboard, preferFileUrl: false);
            if (!string.IsNullOrEmpty(payload))
            {
                current.ServiceInvoked?.Invoke("askHexAgent", payload);
                MacMain.WakeHost();
            }
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void OpenInHex(nint self, nint selector, nint pasteboard, nint userData, nint* error)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is not { } current || Volatile.Read(ref current.disposed) != 0)
                return;

            string payload = ReadServicePayload(pasteboard, preferFileUrl: true);
            if (!string.IsNullOrEmpty(payload))
            {
                current.ServiceInvoked?.Invoke("openInHex", payload);
                MacMain.WakeHost();
            }
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nint ValidRequestor(nint self, nint selector, nint sendType, nint returnType)
    {
        try
        {
            if (ForRequestor(self, out nint window) is not null)
            {
                string? send = MacObjC.ToManaged(sendType);
                string? receive = MacObjC.ToManaged(returnType);
                if ((string.IsNullOrEmpty(send) && ExtensionForContinuityType(receive) is not null) ||
                    MacSelectionService.CanRequest(MacTextInputClient.FocusedContext(window), send, receive))
                    return self;
            }

            nint next = MacObjC.Send(self, MacObjC.Sel("nextResponder"));
            return MacObjC.Send(next, selector, sendType, returnType);
        }
        catch (Exception)
        {
            return 0;
        }
    }

    private static MacServicesAndShare? ForRequestor(nint view, out nint window)
    {
        window = MacObjC.Send(view, MacObjC.Sel("window"));
        return window != 0 && active is { } current &&
            Volatile.Read(ref current.disposed) == 0 && window == current.getWindow() ? current : null;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static byte WriteSelectionToPasteboard(nint self, nint selector, nint pasteboard, nint types)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (ForRequestor(self, out nint window) is not { } current || pasteboard == 0 ||
                MacObjC.ToManaged(MacObjC.Send(pasteboard, MacObjC.Sel("name"))) is not { } name)
                return 0;

            return current.selectionService.Write(MacTextInputClient.FocusedContext(window), name,
                text => WriteServiceText(pasteboard, types, text)) ? (byte)1 : (byte)0;
        }
        catch (Exception)
        {
            return 0;
        }
    }

    private static bool WriteServiceText(nint pasteboard, nint requestedTypes, string text)
    {
        nint declared = MacObjC.Send(MacObjC.Class("NSMutableArray"), MacObjC.Sel("array"));
        nint contains = MacObjC.Sel("containsObject:");
        nint add = MacObjC.Sel("addObject:");
        foreach (string type in (ReadOnlySpan<string>)[PasteboardTypeString, MacSelectionService.LegacyPlainText])
        {
            nint nativeType = MacObjC.NSString(type);
            if (MacObjC.SendBool(requestedTypes, contains, nativeType))
                MacObjC.SendVoid(declared, add, nativeType);
        }

        nuint count = MacObjC.SendUInt(declared, MacObjC.Sel("count"));
        if (count == 0)
            return false;

        MacObjC.Send(pasteboard, MacObjC.Sel("declareTypes:owner:"), declared, 0);
        nint value = MacObjC.NSString(text);
        nint at = MacObjC.Sel("objectAtIndex:");
        nint set = MacObjC.Sel("setString:forType:");
        bool wrote = false;
        for (nuint i = 0; i < count; i++)
            wrote |= (byte)MacObjC.Send(pasteboard, set, value, MacObjC.Send(declared, at, i)) != 0;
        return wrote;
    }

    private static string? ReadServiceText(nint pasteboard)
    {
        nint get = MacObjC.Sel("stringForType:");
        nint value = MacObjC.Send(pasteboard, get, MacObjC.NSString(PasteboardTypeString));
        if (value == 0)
            value = MacObjC.Send(pasteboard, get, MacObjC.NSString(MacSelectionService.LegacyPlainText));
        return MacObjC.ToManaged(value);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static byte ReadSelectionFromPasteboard(nint self, nint selector, nint pasteboard)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (ForRequestor(self, out _) is not { } current || pasteboard == 0)
                return 0;

            if (MacObjC.ToManaged(MacObjC.Send(pasteboard, MacObjC.Sel("name"))) is { } name &&
                current.selectionService.IsAwaiting(name))
                return current.selectionService.Read(name, () => ReadServiceText(pasteboard)) ? (byte)1 : (byte)0;

            nint dataForType = MacObjC.Sel("dataForType:");
            foreach (string uti in (ReadOnlySpan<string>)[PasteboardTypePng, PasteboardTypePdf, PasteboardTypeTiff])
            {
                nint data = MacObjC.Send(pasteboard, dataForType, MacObjC.NSString(uti));
                if (data == 0)
                    continue;

                nuint length = MacObjC.SendUInt(data, MacObjC.Sel("length"));
                nint bytesPtr = MacObjC.Send(data, MacObjC.Sel("bytes"));
                if (length == 0 || bytesPtr == 0 || length > 64 * 1024 * 1024)
                    continue;

                string ext = ExtensionForContinuityType(uti) ?? ".png";
                string tempPath = Path.Combine(Path.GetTempPath(), $"horizon-continuity-{Guid.NewGuid():N}{ext}");
                using (var fs = new FileStream(tempPath, FileMode.Create, FileAccess.Write, FileShare.Read))
                    fs.Write(new ReadOnlySpan<byte>((void*)bytesPtr, (int)length));

                current.ContinuityImageReceived?.Invoke(tempPath);
                MacMain.WakeHost();
                return 1;
            }

            return 0;
        }
        catch (Exception)
        {
            return 0;
        }
    }
}
