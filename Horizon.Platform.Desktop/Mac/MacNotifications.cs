using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS native notification bridge backed by <c>UNUserNotificationCenter</c>.
/// Strictly guarded by <see cref="MacObjC.HasMainBundleIdentifier"/> so unbundled <c>dotnet run</c> / unit test
/// processes NEVER touch <c>UNUserNotificationCenter.currentNotificationCenter</c> (which throws an uncatchable
/// Objective-C <c>NSInternalInconsistencyException</c> without a <c>CFBundleIdentifier</c>).
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacNotifications : IPlatformNotifications, IDisposable
{
    private const string ObjC = "/usr/lib/libobjc.A.dylib";
    private const string UserNotificationsFramework = "/System/Library/Frameworks/UserNotifications.framework/UserNotifications";

    // UNAuthorizationOptions: Badge (1<<0) | Sound (1<<1) | Alert (1<<2)
    private const nuint AuthOptions = 1 | 2 | 4;
    // UNNotificationPresentationOptions: Sound, Alert and Banner.
    private const nuint PresentationOptions = (1 << 1) | (1 << 2) | (1 << 4);
    private const nuint ActionOptionAuthenticationRequired = 1;
    private const nuint ActionOptionForeground = 1 << 2;

    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern nint SendActionInit(nint receiver, nint selector, nint identifier, nint title, nuint options);

    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern nint SendCategoryInit(nint receiver, nint selector, nint identifier, nint actions, nint intentIds, nuint options);

    private static volatile MacNotifications? active;
    private static readonly Lazy<bool> FrameworkLoaded =
        new(() => NativeLibrary.TryLoad(UserNotificationsFramework, out _));

    private readonly bool bundled;
    private readonly Dictionary<string, nint> registeredCategories = new(StringComparer.Ordinal);
    private readonly Dictionary<string, PlatformNotificationRequest> awaitingPermission = new(StringComparer.Ordinal);
    private nint centerDelegate;
    private nint attachedCenter;
    private bool checkingPermission;
    private bool authorizationInFlight;
    private bool shouldRequestAuthorization;
    private long nextPermissionRead;
    private volatile NotificationPermission permission;
    private int disposed;

    /// <inheritdoc />
    public bool IsSupported => bundled && Volatile.Read(ref disposed) == 0;

    /// <inheritdoc />
    public NotificationPermission Permission
    {
        get
        {
            if (!IsSupported)
                return NotificationPermission.Unavailable;

            long now = Environment.TickCount64;
            long previous = Volatile.Read(ref nextPermissionRead);
            if (now >= previous && Interlocked.CompareExchange(ref nextPermissionRead, now + 2_000, previous) == previous)
                MacMain.Run(() => CheckPermission(request: false));
            return permission;
        }
    }

    /// <inheritdoc />
    public void RequestPermission()
    {
        if (IsSupported)
            MacMain.Run(() => CheckPermission(request: true));
    }

    /// <inheritdoc />
    public Task<IReadOnlyList<PlatformDeliveredNotification>> GetDeliveredAsync()
    {
        if (!IsSupported)
            return Task.FromResult<IReadOnlyList<PlatformDeliveredNotification>>([]);

        var done = new TaskCompletionSource<IReadOnlyList<PlatformDeliveredNotification>>(TaskCreationOptions.RunContinuationsAsynchronously);
        MacMain.Run(() =>
        {
            nint center = GetCenter();
            if (center == 0 || !MacBlocks.InvokeWithObjectCallback(
                notifications => done.TrySetResult(ReadDelivered(notifications)),
                onDropped: () => done.TrySetException(new InvalidOperationException("macOS dropped the delivered notifications request.")),
                block => MacObjC.SendVoid(center, MacObjC.Sel("getDeliveredNotificationsWithCompletionHandler:"), block)))
            {
                done.TrySetException(new InvalidOperationException("The macOS notification center is unavailable."));
            }
        });
        return done.Task;
    }

    private static IReadOnlyList<PlatformDeliveredNotification> ReadDelivered(nint notifications)
    {
        var delivered = new List<PlatformDeliveredNotification>();
        nuint count = MacObjC.SendUInt(notifications, MacObjC.Sel("count"));
        for (nuint i = 0; i < count; i++)
        {
            nint notification = MacObjC.Send(notifications, MacObjC.Sel("objectAtIndex:"), i);
            nint request = MacObjC.Send(notification, MacObjC.Sel("request"));
            nint content = MacObjC.Send(request, MacObjC.Sel("content"));
            delivered.Add(new PlatformDeliveredNotification(ReadString(request, "identifier"),
                ReadString(content, "title"), ReadString(content, "threadIdentifier")));
        }
        return delivered;
    }

    private static string ReadString(nint obj, string selector) =>
        MacObjC.ToManaged(MacObjC.Send(obj, MacObjC.Sel(selector))) ?? string.Empty;

    /// <inheritdoc />
    public event Action<PlatformNotificationAction>? ActionInvoked;

    public MacNotifications()
    {
        bundled = OperatingSystem.IsMacOS() && MacObjC.HasMainBundleIdentifier();
        if (bundled)
            active = this;
    }

    /// <inheritdoc />
    public void Post(PlatformNotificationRequest req)
    {
        ArgumentNullException.ThrowIfNull(req);
        if (!IsSupported)
            return;

        MacMain.Run(() => PostOnMainThread(req));
    }

    /// <inheritdoc />
    public void Clear(string id)
    {
        if (!IsSupported || string.IsNullOrEmpty(id))
            return;

        MacMain.Run(() => ClearOnMainThread(id));
    }

    private nint GetCenter()
    {
        if (!IsSupported || !FrameworkLoaded.Value)
            return 0;

        nint centerClass = MacObjC.Class("UNUserNotificationCenter");
        if (centerClass == 0)
            return 0;

        nint center = MacObjC.Send(centerClass, MacObjC.Sel("currentNotificationCenter"));
        if (center == 0)
            return 0;

        EnsureDelegateAttached(center);
        return center;
    }

    private void EnsureDelegateAttached(nint center)
    {
        if (centerDelegate != 0)
            return;

        nint delegateClass = MacClassBuilder.Find("HorizonNotificationDelegate");
        if (delegateClass == 0)
        {
            delegateClass = new MacClassBuilder("HorizonNotificationDelegate")
                .AddMethod(
                    "userNotificationCenter:willPresentNotification:withCompletionHandler:",
                    (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, nint, void>)&WillPresentNotification,
                    "v@:@@@")
                .AddMethod(
                    "userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:",
                    (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint, nint, void>)&DidReceiveNotificationResponse,
                    "v@:@@@")
                .AddProtocol("UNUserNotificationCenterDelegate")
                .Register();
        }

        centerDelegate = MacObjC.New(delegateClass);
        if (centerDelegate != 0)
        {
            attachedCenter = MacObjC.Retain(center);
            MacObjC.SendVoid(center, MacObjC.Sel("setDelegate:"), centerDelegate);
        }
    }

    private void PostOnMainThread(PlatformNotificationRequest req)
    {
        nint center = GetCenter();
        if (center == 0)
            return;

        if (permission == NotificationPermission.Granted)
        {
            Deliver(center, req);
            return;
        }

        if (permission != NotificationPermission.Denied)
        {
            string id = string.IsNullOrWhiteSpace(req.Id) ? Guid.NewGuid().ToString("N") : req.Id;
            awaitingPermission[id] = req with { Id = id };
        }

        // Keep the first-post authorization path for hosts that do not request permission on startup.
        CheckPermission(request: true);
    }

    private void CheckPermission(bool request)
    {
        if (!IsSupported)
            return;

        shouldRequestAuthorization |= request;
        if (checkingPermission || authorizationInFlight)
            return;

        nint center = GetCenter();
        checkingPermission = true;
        if (center == 0 || !MacBlocks.InvokeWithObjectCallback(
            ReportSettings,
            onDropped: () => MacMain.Run(() => CompletePermissionCheck(NotificationPermission.Unavailable)),
            block => MacObjC.SendVoid(center, MacObjC.Sel("getNotificationSettingsWithCompletionHandler:"), block)))
        {
            CompletePermissionCheck(NotificationPermission.Unavailable);
        }

        // Read the callback-owned settings before returning to UserNotifications.
        void ReportSettings(nint settings)
        {
            NotificationPermission result = settings == 0
                ? NotificationPermission.Unavailable
                : MacObjC.SendInt(settings, MacObjC.Sel("authorizationStatus")) switch
                {
                    0 => NotificationPermission.NotAsked,
                    1 => NotificationPermission.Denied,
                    2 or 3 or 4 => NotificationPermission.Granted,
                    _ => NotificationPermission.Unavailable
                };
            MacMain.Run(() => CompletePermissionCheck(result));
        }
    }

    private void CompletePermissionCheck(NotificationPermission result)
    {
        checkingPermission = false;
        if (!IsSupported)
            return;

        permission = result;
        bool request = shouldRequestAuthorization;
        shouldRequestAuthorization = false;
        if (result == NotificationPermission.NotAsked && request)
        {
            RequestAuthorization();
            return;
        }

        if (result == NotificationPermission.Granted && awaitingPermission.Count > 0)
        {
            nint center = GetCenter();
            foreach (PlatformNotificationRequest pending in awaitingPermission.Values)
                Deliver(center, pending);
        }
        awaitingPermission.Clear();
        MacMain.WakeHost();
    }

    private void RequestAuthorization()
    {
        nint center = GetCenter();
        authorizationInFlight = true;
        if (center == 0 || !MacBlocks.InvokeWithBoolErrorCallback(
            (granted, error) =>
            {
                if (error != 0)
                    Log.Warning("[Notifications] macOS authorization: " + MacObjC.Describe(error));
                NotificationPermission result = error != 0 ? NotificationPermission.Unavailable
                    : granted ? NotificationPermission.Granted : NotificationPermission.Denied;
                MacMain.Run(() => AuthorizationFinished(result));
            },
            onDropped: () => MacMain.Run(() => AuthorizationFinished(NotificationPermission.Unavailable)),
            block => MacObjC.SendVoid(center, MacObjC.Sel("requestAuthorizationWithOptions:completionHandler:"), AuthOptions, block)))
        {
            AuthorizationFinished(NotificationPermission.Unavailable);
        }
    }

    private void AuthorizationFinished(NotificationPermission result)
    {
        authorizationInFlight = false;
        shouldRequestAuthorization = false;
        CompletePermissionCheck(result);
    }

    private void Deliver(nint center, PlatformNotificationRequest req)
    {
        if (Volatile.Read(ref disposed) != 0 || center == 0)
            return;

        try
        {
            string categoryId = req.Category;
            if ((!string.IsNullOrWhiteSpace(req.PrimaryActionTitle) || !string.IsNullOrWhiteSpace(req.SecondaryActionTitle))
                && string.IsNullOrWhiteSpace(categoryId))
            {
                categoryId = $"horizon.actions.{req.Id}";
            }

            if (!string.IsNullOrWhiteSpace(categoryId)
                && (!string.IsNullOrWhiteSpace(req.PrimaryActionTitle) || !string.IsNullOrWhiteSpace(req.SecondaryActionTitle)))
            {
                RegisterCategory(center, categoryId, req.PrimaryActionTitle, req.SecondaryActionTitle);
            }

            nint content = MacObjC.New("UNMutableNotificationContent");
            if (content == 0)
                return;

            try
            {
                if (!string.IsNullOrEmpty(req.Title))
                    MacObjC.SendVoid(content, MacObjC.Sel("setTitle:"), MacObjC.NSString(req.Title));
                if (!string.IsNullOrEmpty(req.Subtitle))
                    MacObjC.SendVoid(content, MacObjC.Sel("setSubtitle:"), MacObjC.NSString(req.Subtitle));
                if (!string.IsNullOrEmpty(req.Body))
                    MacObjC.SendVoid(content, MacObjC.Sel("setBody:"), MacObjC.NSString(req.Body));
                if (!string.IsNullOrWhiteSpace(categoryId))
                    MacObjC.SendVoid(content, MacObjC.Sel("setCategoryIdentifier:"), MacObjC.NSString(categoryId));

                if (!string.IsNullOrEmpty(req.Group))
                    MacObjC.SendVoid(content, MacObjC.Sel("setThreadIdentifier:"), MacObjC.NSString(req.Group));

                nint setLevel = MacObjC.Sel("setInterruptionLevel:");
                if (MacObjC.RespondsTo(content, setLevel))
                {
                    // Time Sensitive delivery requires an entitlement that local builds do not have.
                    nuint level = req.EffectiveUrgency == NotificationUrgency.Passive ? 0u : 1u;
                    MacObjC.SendVoid(content, setLevel, level);
                }

                if (req.Sound)
                {
                    nint defaultSound = MacObjC.Send(MacObjC.Class("UNNotificationSound"), MacObjC.Sel("defaultSound"));
                    if (defaultSound != 0)
                        MacObjC.SendVoid(content, MacObjC.Sel("setSound:"), defaultSound);
                }

                nint requestClass = MacObjC.Class("UNNotificationRequest");
                if (requestClass == 0)
                    return;

                string id = string.IsNullOrWhiteSpace(req.Id) ? Guid.NewGuid().ToString("N") : req.Id;
                nint request = MacObjC.Send(
                    requestClass,
                    MacObjC.Sel("requestWithIdentifier:content:trigger:"),
                    MacObjC.NSString(id),
                    content,
                    0);

                if (request != 0)
                {
                    nint add = MacObjC.Sel("addNotificationRequest:withCompletionHandler:");
                    if (!MacBlocks.InvokeWithErrorCallback(
                        error =>
                        {
                            if (error != 0)
                                Log.Warning("[Notifications] macOS delivery: " + MacObjC.Describe(error));
                        },
                        onDropped: null, block => MacObjC.SendVoid(center, add, request, block)))
                    {
                        MacObjC.SendVoid(center, add, request, 0);
                    }
                }
            }
            finally
            {
                MacObjC.Release(content);
            }
        }
        catch (Exception)
        {
        }
    }

    private void RegisterCategory(nint center, string categoryId, string primaryTitle, string secondaryTitle)
    {
        if (registeredCategories.ContainsKey(categoryId))
            return;

        nint actionClass = MacObjC.Class("UNNotificationAction");
        nint categoryClass = MacObjC.Class("UNNotificationCategory");
        if (actionClass == 0 || categoryClass == 0)
            return;

        nint actions = MacObjC.Send(MacObjC.Class("NSMutableArray"), MacObjC.Sel("array"));
        nint actionSel = MacObjC.Sel("actionWithIdentifier:title:options:");
        nint addObject = MacObjC.Sel("addObject:");

        if (!string.IsNullOrWhiteSpace(primaryTitle))
        {
            nint primary = SendActionInit(actionClass, actionSel, MacObjC.NSString("primary"), MacObjC.NSString(primaryTitle), ActionOptionAuthenticationRequired | ActionOptionForeground);
            if (primary != 0)
                MacObjC.SendVoid(actions, addObject, primary);
        }

        if (!string.IsNullOrWhiteSpace(secondaryTitle))
        {
            nint secondary = SendActionInit(actionClass, actionSel, MacObjC.NSString("secondary"), MacObjC.NSString(secondaryTitle), ActionOptionAuthenticationRequired | ActionOptionForeground);
            if (secondary != 0)
                MacObjC.SendVoid(actions, addObject, secondary);
        }

        nint emptyIntents = MacObjC.Send(MacObjC.Class("NSArray"), MacObjC.Sel("array"));
        nint category = SendCategoryInit(
            categoryClass,
            MacObjC.Sel("categoryWithIdentifier:actions:intentIdentifiers:options:"),
            MacObjC.NSString(categoryId),
            actions,
            emptyIntents,
            0);

        if (category == 0)
            return;

        registeredCategories.Add(categoryId, MacObjC.Retain(category));
        nint categoriesSet = MacObjC.Send(MacObjC.Class("NSMutableSet"), MacObjC.Sel("set"));
        foreach (nint existing in registeredCategories.Values)
            MacObjC.SendVoid(categoriesSet, addObject, existing);
        MacObjC.SendVoid(center, MacObjC.Sel("setNotificationCategories:"), categoriesSet);
    }

    private void ClearOnMainThread(string id)
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        awaitingPermission.Remove(id);
        try
        {
            nint center = GetCenter();
            if (center == 0)
                return;

            nint ids = MacObjC.Send(MacObjC.Class("NSArray"), MacObjC.Sel("arrayWithObject:"), MacObjC.NSString(id));
            if (ids == 0)
                return;

            MacObjC.SendVoid(center, MacObjC.Sel("removeDeliveredNotificationsWithIdentifiers:"), ids);
            MacObjC.SendVoid(center, MacObjC.Sel("removePendingNotificationRequestsWithIdentifiers:"), ids);
        }
        catch (Exception)
        {
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        if (ReferenceEquals(active, this))
            active = null;

        MacMain.Run(() =>
        {
            foreach (nint category in registeredCategories.Values)
                MacObjC.Release(category);
            registeredCategories.Clear();
            awaitingPermission.Clear();
            nint getDelegate = MacObjC.Sel("delegate");
            if (attachedCenter != 0 && MacObjC.Send(attachedCenter, getDelegate) == centerDelegate)
                MacObjC.SendVoid(attachedCenter, MacObjC.Sel("setDelegate:"), (nint)0);
            MacObjC.Release(centerDelegate);
            MacObjC.Release(attachedCenter);
            centerDelegate = attachedCenter = 0;
        });
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void WillPresentNotification(nint self, nint selector, nint center, nint notification, nint completionHandler)
    {
        try
        {
            MacBlocks.InvokeExternalBlock(completionHandler, PresentationOptions);
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void DidReceiveNotificationResponse(nint self, nint selector, nint center, nint response, nint completionHandler)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is { } current && Volatile.Read(ref current.disposed) == 0 && response != 0)
            {
                nint notification = MacObjC.Send(response, MacObjC.Sel("notification"));
                nint request = notification != 0 ? MacObjC.Send(notification, MacObjC.Sel("request")) : 0;
                string notificationId = request != 0
                    ? MacObjC.ToManaged(MacObjC.Send(request, MacObjC.Sel("identifier"))) ?? string.Empty
                    : string.Empty;
                string actionId = MacObjC.ToManaged(MacObjC.Send(response, MacObjC.Sel("actionIdentifier"))) ?? string.Empty;

                current.ActionInvoked?.Invoke(new PlatformNotificationAction(notificationId, actionId));
                MacMain.WakeHost();
            }
        }
        catch (Exception)
        {
        }
        finally
        {
            try { MacBlocks.InvokeExternalBlock(completionHandler); }
            catch (Exception) { }
        }
    }
}
