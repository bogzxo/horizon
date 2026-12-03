using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

/// <summary>
/// The Dock icon of a Mac: it bounces for what needs the person (<c>requestUserAttention:</c>), carries a badge
/// (<c>[[NSApp dockTile] setBadgeLabel:]</c>), and serves a dynamic right-click Dock context menu
/// (<c>applicationDockMenu:</c>). AppKit is the main thread's, so every call is handed to <see cref="MacMain"/>.
/// </summary>
[SupportedOSPlatform("macos")]
public sealed unsafe class MacDock : IPlatformAttention
{
    // NSRequestUserAttentionType
    internal const int CRITICAL = 0, INFORMATIONAL = 10;

    private static readonly Lock MenuGate = new();
    private static PlatformMenuItem[]? dockItems;

    // Main-thread state for the active Dock context menu and Objective-C delegate/target hooks.
    private static readonly List<PlatformMenuItem> activeItems = [];
    private static nint attachedDelegateClass;
    private static nint fallbackDelegate;
    private static nint menuTarget;

    /// <summary>Installs the Mac's Dock as the platform's, once this assembly loads.</summary>
    [ModuleInitializer]
    internal static void Install()
    {
        if (OperatingSystem.IsMacOS())
            PlatformAttention.Current ??= new MacDock();
    }

    /// <inheritdoc />
    public void RequestAttention(bool critical) => MacMain.Run(() =>
    {
        nint app = MacObjC.SharedApplication;
        if (app == 0 || MacObjC.SendBool(app, MacObjC.Sel("isActive")))
            return;

        MacObjC.Send(app, MacObjC.Sel("requestUserAttention:"), (nuint)(critical ? CRITICAL : INFORMATIONAL));
    });

    /// <inheritdoc />
    public void SetBadge(string? label) => MacMain.Run(() =>
    {
        nint app = MacObjC.SharedApplication;
        nint tile = app == 0 ? 0 : MacObjC.Send(app, MacObjC.Sel("dockTile"));
        if (tile != 0)
            MacObjC.SendVoid(tile, MacObjC.Sel("setBadgeLabel:"), string.IsNullOrEmpty(label) ? 0 : MacObjC.NSString(label));
    });

    /// <inheritdoc />
    public void SetDockMenu(IReadOnlyList<PlatformMenuItem>? items)
    {
        PlatformMenuItem[]? snapshot = items is { Count: > 0 } ? [.. items] : null;
        lock (MenuGate)
            dockItems = snapshot;

        MacMain.Run(EnsureDelegateAttached);
    }

    /// <summary>Ensures <c>applicationDockMenu:</c> is attached to the active <c>NSApplication</c> delegate class.</summary>
    internal void AttachDelegateIfNeeded() => MacMain.Run(EnsureDelegateAttached);

    private static void EnsureDelegateAttached()
    {
        try
        {
            nint app = MacObjC.SharedApplication;
            if (app == 0)
                return;

            nint sel = MacObjC.Sel("applicationDockMenu:");
            nint imp = (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, nint>)&ApplicationDockMenu;
            nint appDelegate = MacObjC.Send(app, MacObjC.Sel("delegate"));

            if (appDelegate != 0)
            {
                nint cls = MacObjC.ClassOf(appDelegate);
                if (cls != 0 && cls != attachedDelegateClass)
                {
                    if (MacObjC.RespondsTo(appDelegate, sel))
                    {
                        Log.Info("[Dock] The application delegate already handles applicationDockMenu:.");
                    }
                    else if (MacObjC.Runtime.AddMethod(cls, sel, imp, "@@:@"))
                    {
                        // AppKit saw the SDL delegate before it had this optional method. Reattach the
                        // same object so AppKit refreshes its delegate capabilities and keeps SDL's callbacks.
                        nint setDelegate = MacObjC.Sel("setDelegate:");
                        MacObjC.Retain(appDelegate);
                        try
                        {
                            MacObjC.SendVoid(app, setDelegate, (nint)0);
                            MacObjC.SendVoid(app, setDelegate, appDelegate);
                        }
                        finally
                        {
                            MacObjC.Release(appDelegate);
                        }
                        Log.Info("[Dock] Reattached the application delegate with applicationDockMenu:.");
                    }
                    else
                    {
                        Log.Warning("[Dock] Could not install applicationDockMenu: on the application delegate.");
                        return;
                    }

                    attachedDelegateClass = cls;
                }
                return;
            }

            if (fallbackDelegate == 0)
            {
                nint cls = MacClassBuilder.Find("HorizonDockDelegate");
                if (cls == 0)
                {
                    cls = new MacClassBuilder("HorizonDockDelegate")
                        .AddMethod("applicationDockMenu:", imp, "@@:@")
                        .Register();
                }

                fallbackDelegate = MacObjC.New(cls);
            }

            if (fallbackDelegate != 0)
            {
                MacObjC.SendVoid(app, MacObjC.Sel("setDelegate:"), fallbackDelegate);
                attachedDelegateClass = MacObjC.ClassOf(fallbackDelegate);
                Log.Info("[Dock] Installed a delegate with applicationDockMenu:.");
            }
        }
        catch (Exception e)
        {
            Log.Warning($"[Dock] Could not attach the Dock menu delegate: {e.Message}");
        }
    }

    private static void EnsureMenuTarget()
    {
        if (menuTarget != 0)
            return;

        nint cls = MacClassBuilder.Find("HorizonDockMenuTarget");
        if (cls == 0)
        {
            cls = new MacClassBuilder("HorizonDockMenuTarget")
                .AddMethod("pick:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&Pick, "v@:@")
                .AddMethod("validateMenuItem:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, byte>)&ValidateMenuItem, "c@:@")
                .AddProtocol("NSMenuItemValidation")
                .Register();
        }

        menuTarget = MacObjC.New(cls);
    }

    private static nint BuildMenu(string title, IReadOnlyList<PlatformMenuItem> items)
    {
        nint menu = MacObjC.Send(
            MacObjC.Send(MacObjC.Class("NSMenu"), MacObjC.Sel("alloc")),
            MacObjC.Sel("initWithTitle:"),
            MacObjC.NSString(title));

        if (menu == 0)
            return 0;

        for (int i = 0; i < items.Count; i++)
        {
            PlatformMenuItem source = items[i];
            if (source.IsSeparator)
            {
                nint separator = MacObjC.Send(MacObjC.Class("NSMenuItem"), MacObjC.Sel("separatorItem"));
                if (separator != 0)
                    MacObjC.SendVoid(menu, MacObjC.Sel("addItem:"), separator);
                continue;
            }

            if (!SafeVisible(source))
                continue;

            if (source.Submenu is { } submenu)
            {
                nint parent = NewMenuItem(source.Label, 0);
                if (parent == 0)
                    continue;

                IReadOnlyList<PlatformMenuItem> subItems = SafeSubmenuItems(submenu);
                nint childMenu = BuildMenu(submenu.Title, subItems);
                if (childMenu != 0)
                {
                    MacObjC.SendVoid(parent, MacObjC.Sel("setSubmenu:"), childMenu);
                    MacObjC.Release(childMenu);
                }

                MacObjC.SendVoid(menu, MacObjC.Sel("addItem:"), parent);
                MacObjC.Release(parent);
                continue;
            }

            nint item = NewMenuItem(source.Label, MacObjC.Sel("pick:"));
            if (item == 0)
                continue;

            int index = activeItems.Count;
            activeItems.Add(source);

            MacObjC.SendVoid(item, MacObjC.Sel("setTarget:"), menuTarget);
            MacObjC.SendVoid(item, MacObjC.Sel("setTag:"), (long)index);
            if (SafeChecked(source))
                MacObjC.SendVoid(item, MacObjC.Sel("setState:"), (long)1);

            MacObjC.SendVoid(menu, MacObjC.Sel("addItem:"), item);
            MacObjC.Release(item);
        }

        return menu;
    }

    private static nint NewMenuItem(string title, nint action) =>
        MacObjC.Send(
            MacObjC.Send(MacObjC.Class("NSMenuItem"), MacObjC.Sel("alloc")),
            MacObjC.Sel("initWithTitle:action:keyEquivalent:"),
            MacObjC.NSString(title),
            action,
            MacObjC.NSString(string.Empty));

    private static bool SafeVisible(PlatformMenuItem item)
    {
        try { return item.IsVisible(); }
        catch (Exception) { return true; }
    }

    private static bool SafeChecked(PlatformMenuItem item)
    {
        try { return item.IsChecked(); }
        catch (Exception) { return false; }
    }

    private static IReadOnlyList<PlatformMenuItem> SafeSubmenuItems(PlatformMenu submenu)
    {
        try { return submenu.Items; }
        catch (Exception) { return []; }
    }

    // Returns an autoreleased NSMenu in AppKit's active autorelease pool (do not wrap in a nested pool).
    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nint ApplicationDockMenu(nint self, nint selector, nint sender)
    {
        try
        {
            PlatformMenuItem[]? snapshot;
            lock (MenuGate)
                snapshot = dockItems;

            if (snapshot is null || snapshot.Length == 0)
                return 0;

            EnsureMenuTarget();
            if (menuTarget == 0)
                return 0;

            activeItems.Clear();
            nint menu = BuildMenu(string.Empty, snapshot);
            if (menu == 0)
                return 0;

            if (MacObjC.SendInt(menu, MacObjC.Sel("numberOfItems")) <= 0)
            {
                MacObjC.Release(menu);
                return 0;
            }

            return MacObjC.Send(menu, MacObjC.Sel("autorelease"));
        }
        catch (Exception)
        {
            return 0;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Pick(nint self, nint selector, nint sender)
    {
        try
        {
            using var pool = MacObjC.Pool();
            int index = (int)MacObjC.SendInt(sender, MacObjC.Sel("tag"));
            if ((uint)index < (uint)activeItems.Count && activeItems[index].Picked is { } picked)
                picked();
        }
        catch (Exception e)
        {
            Console.Error.WriteLine($"[Horizon] a dock menu pick failed, {e.Message}");
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static byte ValidateMenuItem(nint self, nint selector, nint item)
    {
        try
        {
            int index = (int)MacObjC.SendInt(item, MacObjC.Sel("tag"));
            if ((uint)index >= (uint)activeItems.Count)
                return 1;

            PlatformMenuItem source = activeItems[index];
            MacObjC.SendVoid(item, MacObjC.Sel("setState:"), (long)(SafeChecked(source) ? 1 : 0));
            return source.IsEnabled() ? (byte)1 : (byte)0;
        }
        catch (Exception)
        {
            return 1;
        }
    }
}
