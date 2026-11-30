using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Text;
using System.Xml.Linq;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal sealed unsafe class Win32Toast : IPlatformNotifications, IDisposable
{
    private const int SenderNotFound = unchecked((int)0x80070490);
    private const string ManagerClass = "Windows.UI.Notifications.ToastNotificationManager";
    private static readonly Guid Manager = new("50AC103F-D235-4598-BBEF-98FE4D1A3AD4");
    private static readonly Guid Manager2 = new("7AB93C52-0E48-4750-BA9D-1A4113981847");
    private static readonly Guid Manager5 = new("D6F5F569-D40D-407C-8989-88CAB42CFD14");
    private static readonly Guid ManagerForUser3 = new("3EFCB176-6CC1-56DC-973B-251F7AACB1C5");
    private static readonly Guid Factory = new("04124B20-82C6-4229-B109-FD9ED4662B53");
    private static readonly Guid Notification2 = new("9DFB9FD1-143A-490E-90BF-B9FBA7132DE7");
    private static readonly Guid XmlDocument = new("F7F3A506-1E87-42D6-BCFB-B8C809FA5494");
    private static readonly Guid XmlDocumentIo = new("6CD0E74E-EE65-4489-9EBF-CA43E87BA637");
    private static readonly Guid ActivatedHandler = new("AB54DE2D-97D9-5528-B6AD-105AFE156530");
    private static readonly Guid FailedHandler = new("95E3E803-C969-5E3A-9753-EA2AD22A9A33");
    private static readonly Guid ActivatedArgs = new("E3BF92F3-C197-436F-8265-0625824F8DAC");
    private static readonly Guid FailedArgs = new("35176862-CFD4-44F8-AD64-F500FD896C3B");

    private readonly string appId;
    private readonly Action<Action> dispatch;
    private readonly IPlatformNotifications previous = PlatformNotifications.Current;
    private readonly Dictionary<string, string> groups = new(StringComparer.Ordinal);
    private nint notifier;
    private int permission;
    private int disabled;

    private Win32Toast(string appId, Action<Action> dispatch)
    {
        this.appId = appId;
        this.dispatch = dispatch;
    }

    public bool IsSupported => Volatile.Read(ref disabled) == 0;

    public NotificationPermission Permission
    {
        get
        {
            if (!IsSupported)
                return NotificationPermission.Unavailable;
            dispatch(RefreshPermission);
            return (NotificationPermission)Volatile.Read(ref permission);
        }
    }

    public event Action<PlatformNotificationAction>? ActionInvoked;

    internal static Win32Toast? TryCreate(string appId, Action<Action> dispatch)
    {
        if (Environment.GetEnvironmentVariable("HORIZON_WIN_TOAST") == "off")
            return null;

        var provider = new Win32Toast(appId, dispatch);
        provider.Run(provider.Initialize);
        if (provider.IsSupported)
            return provider;

        provider.Dispose();
        return null;
    }

    private void Initialize()
    {
        using var manager = GetFactory(ManagerClass, Manager);
        using var id = String(appId);
        nint result;
        var create = (delegate* unmanaged[Stdcall]<nint, nint, nint*, int>)Win32Com.Method(manager.Pointer, 7);
        Win32Shell.Check(create(manager.Pointer, id.Handle, &result), "Create toast notifier");
        notifier = result;
        ReadPermission();
    }

    private void RefreshPermission() => Run(ReadPermission);

    private void ReadPermission()
    {
        int setting;
        int hr = Win32Com.Call(notifier, 8, (nint)(&setting));
        if (hr == SenderNotFound)
        {
            // An unpackaged sender may not have a preference entry until its first toast.
            Volatile.Write(ref permission, (int)NotificationPermission.NotAsked);
            Win32Report.Set("shell.toast.setting", "not_registered");
            return;
        }
        Win32Shell.Check(hr, "Read toast setting");
        Volatile.Write(ref permission, (int)(setting == 0 ? NotificationPermission.Granted : NotificationPermission.Denied));
        Win32Report.Set("shell.toast.setting", setting switch
        {
            0 => "enabled",
            1 => "disabled_for_application",
            2 => "disabled_for_user",
            3 => "disabled_by_group_policy",
            4 => "disabled_by_manifest",
            _ => setting.ToString(System.Globalization.CultureInfo.InvariantCulture),
        });
    }

    public void Post(PlatformNotificationRequest req) => dispatch(() => Run(() => Show(req)));

    private void Show(PlatformNotificationRequest request)
    {
        ReadPermission();
        if ((NotificationPermission)permission == NotificationPermission.Denied)
            return;

        bool quiet = !Win32Attention.MayInterrupt();
        bool passive = quiet || request.EffectiveUrgency == NotificationUrgency.Passive;
        bool urgent = OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621) && !quiet;
        using var xmlText = String(BuildXml(request, urgent, passive));
        Win32Shell.Check(Win32WinRT.ActivateInstance("Windows.Data.Xml.Dom.XmlDocument", out nint xml), "Activate toast XML document");
        using var activated = new Win32ComRef(xml);
        using var xmlIo = Query(xml, XmlDocumentIo, "Get toast XML reader");
        Win32Shell.Check(Win32Com.Call(xmlIo.Pointer, 6, xmlText.Handle), "Load toast XML");
        using var document = Query(xml, XmlDocument, "Get toast XML document");
        using var factory = GetFactory("Windows.UI.Notifications.ToastNotification", Factory);
        nint value;
        var create = (delegate* unmanaged[Stdcall]<nint, nint, nint*, int>)Win32Com.Method(factory.Pointer, 6);
        Win32Shell.Check(create(factory.Pointer, document.Pointer, &value), "Create toast");
        using var toast = new Win32ComRef(value);
        using var details = Query(value, Notification2, "Get toast details");

        string tag = ShellKey(request.Id), group = ShellKey(request.Group);
        if (groups.TryGetValue(request.Id, out string? previousGroup) && previousGroup != group)
            Remove(tag, previousGroup);

        using var tagString = String(tag);
        using var groupString = String(group);
        Win32Shell.Check(Win32Com.Call(details.Pointer, 6, tagString.Handle), "Set toast tag");
        Win32Shell.Check(Win32Com.Call(details.Pointer, 8, groupString.Handle), "Set toast group");
        var suppress = (delegate* unmanaged[Stdcall]<nint, byte, int>)Win32Com.Method(details.Pointer, 10);
        Win32Shell.Check(suppress(details.Pointer, passive ? (byte)1 : (byte)0), "Set toast popup policy");

        // WinRT delegates have IUnknown plus Invoke and are allowed to run on a different thread.
        using var activatedEvent = new ToastEvent(ActivatedHandler, Activated);
        using var failedEvent = new ToastEvent(FailedHandler, Failed);
        AddHandler(value, 11, activatedEvent, "Listen for toast activation");
        AddHandler(value, 13, failedEvent, "Listen for toast errors");

        Win32Shell.Check(Win32Com.Call(notifier, 6, value), "Show toast");
        ReadPermission();
        groups[request.Id] = group;
        Win32Report.Set("shell.toast.hr", "0x0");
        Win32Report.Set("shell.toast.tag", tag);
    }

    private static void AddHandler(nint toast, int slot, ToastEvent handler, string operation)
    {
        long token;
        var add = (delegate* unmanaged[Stdcall]<nint, nint, long*, int>)Win32Com.Method(toast, slot);
        Win32Shell.Check(add(toast, handler.Pointer, &token), operation);
    }

    public void Clear(string id) => dispatch(() => Run(() =>
    {
        Remove(ShellKey(id), groups.GetValueOrDefault(id, string.Empty));
        groups.Remove(id);
    }));

    private void Remove(string tag, string group)
    {
        using var manager = GetFactory(ManagerClass, Manager2);
        nint instance;
        Win32Shell.Check(Win32Com.Call(manager.Pointer, 6, (nint)(&instance)), "Get toast history");
        using var history = new Win32ComRef(instance);
        using var app = String(appId);
        using var tagString = String(tag);
        using var groupString = String(group);
        Win32Shell.Check(Win32Com.Call(instance, 8, tagString.Handle, groupString.Handle, app.Handle), "Remove toast from history");
    }

    private int Activated(nint args)
    {
        using var arguments = Query(args, ActivatedArgs, "Get toast activation arguments");
        nint text;
        Win32Shell.Check(Win32Com.Call(arguments.Pointer, 6, (nint)(&text)), "Read toast activation arguments");
        try
        {
            if (DecodeAction(Win32WinRT.ReadString(text)) is { } action)
                dispatch(() =>
                {
                    if (IsSupported)
                        ActionInvoked?.Invoke(action);
                });
            return 0;
        }
        finally
        {
            Win32WinRT.DeleteString(text);
        }
    }

    private int Failed(nint args)
    {
        using var error = Query(args, FailedArgs, "Get toast failure");
        int hr;
        Win32Shell.Check(Win32Com.Call(error.Pointer, 6, (nint)(&hr)), "Read toast failure");
        int failure = hr;
        dispatch(() => Disable(failure, $"Windows rejected a toast (0x{failure:X8})."));
        return 0;
    }

    private void Run(Action action)
    {
        if (!IsSupported)
            return;

        try
        {
            action();
        }
        catch (COMException ex)
        {
            Disable(ex.HResult, ex.Message);
        }
    }

    private void Disable(int hr, string reason)
    {
        if (Interlocked.Exchange(ref disabled, 1) != 0)
            return;

        Win32Report.Set("shell.toast.hr", $"0x{hr:X}");
        Log.Warning($"[Windows] Toast notifications disabled. {reason}");
    }

    public void Dispose()
    {
        Volatile.Write(ref disabled, 1);
        if (ReferenceEquals(PlatformNotifications.Current, this))
            PlatformNotifications.Register(previous);
        Win32Com.Release(ref notifier);
    }

    internal static bool DoNotDisturb()
    {
        if (!OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621))
            return false;

        try
        {
            using var statics = GetFactory(ManagerClass, Manager5);
            nint user;
            Win32Shell.Check(Win32Com.Call(statics.Pointer, 6, (nint)(&user)), "Get current toast manager");
            using var manager = new Win32ComRef(user);
            using var settings = Query(user, ManagerForUser3, "Get notification mode interface");
            int mode;
            Win32Shell.Check(Win32Com.Call(settings.Pointer, 6, (nint)(&mode)), "Read Windows notification mode");
            return mode != 0;
        }
        catch (COMException)
        {
            // Older Windows releases or systems without a notification broker still have the shell's quiet-state check.
            return false;
        }
    }

    internal static string BuildXml(PlatformNotificationRequest request, bool supportsUrgent, bool forceSilent)
    {
        var binding = new XElement("binding", new XAttribute("template", "ToastGeneric"),
            new XElement("text", XmlText(request.Title)));
        if (request.Subtitle.Length > 0)
            binding.Add(new XElement("text", XmlText(request.Subtitle)));
        if (request.Body.Length > 0)
            binding.Add(new XElement("text", XmlText(request.Body)));

        var toast = new XElement("toast", new XAttribute("launch", EncodeAction(request.Id, "default")),
            new XElement("visual", binding));
        if (supportsUrgent && request.EffectiveUrgency == NotificationUrgency.TimeSensitive)
            toast.SetAttributeValue("scenario", "urgent");

        var actions = new XElement("actions");
        AddAction(request.PrimaryActionTitle, "primary");
        AddAction(request.SecondaryActionTitle, "secondary");
        if (actions.HasElements)
            toast.Add(actions);
        if (!request.Sound || forceSilent)
            toast.Add(new XElement("audio", new XAttribute("silent", "true")));

        return toast.ToString(SaveOptions.DisableFormatting);

        void AddAction(string title, string actionId)
        {
            if (title.Length != 0)
                actions.Add(new XElement("action", new XAttribute("content", XmlText(title)),
                    new XAttribute("arguments", EncodeAction(request.Id, actionId))));
        }
    }

    private static string XmlText(string text)
    {
        var result = new StringBuilder(text.Length);
        Span<char> chars = stackalloc char[2];
        foreach (Rune rune in text.EnumerateRunes())
        {
            if (rune.Value is 9 or 10 or 13 || (rune.Value >= 32 && rune.Value is not (0xFFFE or 0xFFFF)))
                result.Append(chars[..rune.EncodeToUtf16(chars)]);
        }
        return result.ToString();
    }

    internal static string EncodeAction(string id, string action) =>
        action + ":" + Uri.EscapeDataString(id);

    internal static PlatformNotificationAction? DecodeAction(string value)
    {
        int separator = value.IndexOf(':');
        if (separator < 0 || separator == value.Length - 1)
            return null;
        string action = value[..separator];
        return action is "default" or "primary" or "secondary"
            ? new PlatformNotificationAction(Uri.UnescapeDataString(value[(separator + 1)..]), action)
            : null;
    }

    internal static string ShellKey(string value) =>
        value.Length <= 16 && value.IndexOf('\0') < 0
            ? value
            : Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(value)).AsSpan(0, 8));

    private static ToastString String(string value)
    {
        Win32Shell.Check(Win32WinRT.CreateString(value, out nint text), "Create toast string");
        return new ToastString(text);
    }

    private readonly struct ToastString(nint handle) : IDisposable
    {
        internal nint Handle => handle;
        public void Dispose() => Win32WinRT.DeleteString(handle);
    }

    private static Win32ComRef GetFactory(string name, in Guid iid)
    {
        Win32Shell.Check(Win32WinRT.GetActivationFactory(name, iid, out nint pointer), "Get toast activation factory");
        return new Win32ComRef(pointer);
    }

    private static Win32ComRef Query(nint instance, in Guid iid, string operation)
    {
        Win32Shell.Check(Win32Com.QueryInterface(instance, iid, out nint pointer), operation);
        return new Win32ComRef(pointer);
    }

    private sealed class ToastEvent(Guid iid, Func<nint, int> invoke) : Win32ComObject(Vtable)
    {
        private static readonly nint* Vtable = MakeVtable();
        protected override bool Supports(in Guid asked) => asked == iid;

        private static nint* MakeVtable()
        {
            nint* table = CreateVtable(4, inspectable: false);
            table[3] = (nint)(delegate* unmanaged[Stdcall]<nint, nint, nint, int>)&Invoke;
            return table;
        }

        private int OnInvoke(nint args) => invoke(args);

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int Invoke(nint self, nint sender, nint args)
        {
            try
            {
                return From<ToastEvent>(self)?.OnInvoke(args) ?? Win32.E_FAIL;
            }
            catch (Exception ex)
            {
                return ex.HResult;
            }
        }
    }
}
