using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS menu-bar status item (<c>NSStatusBar.systemStatusBar.statusItemWithLength:</c>) with a monogram + badge/busy
/// indicator and a dynamic <c>NSMenu</c> rebuilt lazily in <c>menuNeedsUpdate:</c>. Safe to update from any thread;
/// AppKit mutations marshal onto <see cref="MacMain"/> and disposal removes the status item cleanly.
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacStatusItem : IDisposable
{
    private const double NSVariableStatusItemLength = -1.0;

    private static MacStatusItem? active;
    private static nint targetClass;

    private readonly Lock stateGate = new();
    private string badge = string.Empty;
    private bool busy;
    private string statusLine = string.Empty;
    private (string Id, string Title)[] menuActions = [];

    private nint statusItem;
    private nint menu;
    private nint target;
    private readonly List<string> activeActionIds = [];
    private int disposed;

    /// <summary>Raised when the user clicks an action item in the status item's menu.</summary>
    public event Action<string>? ActionInvoked;

    public MacStatusItem()
    {
        active = this;
    }

    /// <summary>Updates badge text, busy spinner indicator, status header line, and dynamic action items. Any thread.</summary>
    public void Update(string badge, bool busy, string statusLine, IReadOnlyList<(string Id, string Title)> menuActions)
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        (string Id, string Title)[] snapshot = menuActions is { Count: > 0 } ? [.. menuActions] : [];
        lock (stateGate)
        {
            this.badge = badge ?? string.Empty;
            this.busy = busy;
            this.statusLine = statusLine ?? string.Empty;
            this.menuActions = snapshot;
        }

        if (OperatingSystem.IsMacOS())
            MacMain.Run(ApplyOnMainThread);
    }

    /// <summary>Formats the status bar monogram label for the given badge and busy state.</summary>
    internal static string FormatTitle(string badge, bool busy)
    {
        if (!string.IsNullOrWhiteSpace(badge))
            return $"H ● {badge.Trim()}";
        return busy ? "H ◌" : "H";
    }

    private void ApplyOnMainThread()
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        try
        {
            EnsureCreated();
            if (statusItem == 0)
                return;

            string currentBadge;
            bool currentBusy;
            lock (stateGate)
            {
                currentBadge = badge;
                currentBusy = busy;
            }

            nint button = MacObjC.Send(statusItem, MacObjC.Sel("button"));
            if (button != 0)
                MacObjC.SendVoid(button, MacObjC.Sel("setTitle:"), MacObjC.NSString(FormatTitle(currentBadge, currentBusy)));
        }
        catch (Exception)
        {
        }
    }

    private void EnsureCreated()
    {
        if (statusItem != 0)
            return;

        nint statusBarClass = MacObjC.Class("NSStatusBar");
        if (statusBarClass == 0)
            return;

        nint systemBar = MacObjC.Send(statusBarClass, MacObjC.Sel("systemStatusBar"));
        if (systemBar == 0)
            return;

        if (targetClass == 0)
        {
            targetClass = MacClassBuilder.Find("HorizonStatusItemTarget");
            if (targetClass == 0)
            {
                targetClass = new MacClassBuilder("HorizonStatusItemTarget")
                    .AddMethod("menuNeedsUpdate:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&MenuNeedsUpdate, "v@:@")
                    .AddMethod("pick:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&Pick, "v@:@")
                    .AddProtocol("NSMenuDelegate")
                    .Register();
            }
        }

        target = MacObjC.New(targetClass);
        nint item = MacObjC.Send(systemBar, MacObjC.Sel("statusItemWithLength:"), NSVariableStatusItemLength);
        if (item == 0)
        {
            MacObjC.Release(target);
            target = 0;
            return;
        }

        statusItem = MacObjC.Retain(item);
        menu = MacObjC.Send(MacObjC.Send(MacObjC.Class("NSMenu"), MacObjC.Sel("alloc")), MacObjC.Sel("initWithTitle:"), MacObjC.NSString("Horizon"));
        if (menu != 0)
        {
            MacObjC.SendVoid(menu, MacObjC.Sel("setDelegate:"), target);
            MacObjC.SendVoid(statusItem, MacObjC.Sel("setMenu:"), menu);
        }
    }

    private void RebuildMenu(nint nsMenu)
    {
        string header;
        (string Id, string Title)[] actions;
        lock (stateGate)
        {
            header = statusLine;
            actions = menuActions;
        }

        MacObjC.SendVoid(nsMenu, MacObjC.Sel("removeAllItems"));
        activeActionIds.Clear();

        nint menuItemClass = MacObjC.Class("NSMenuItem");
        nint allocSel = MacObjC.Sel("alloc");
        nint initSel = MacObjC.Sel("initWithTitle:action:keyEquivalent:");
        nint addItemSel = MacObjC.Sel("addItem:");
        nint empty = MacObjC.NSString(string.Empty);

        if (!string.IsNullOrWhiteSpace(header))
        {
            nint headerItem = MacObjC.Send(MacObjC.Send(menuItemClass, allocSel), initSel, MacObjC.NSString(header), 0, empty);
            if (headerItem != 0)
            {
                MacObjC.SendVoid(headerItem, MacObjC.Sel("setEnabled:"), false);
                MacObjC.SendVoid(nsMenu, addItemSel, headerItem);
                MacObjC.Release(headerItem);
            }

            if (actions.Length > 0)
            {
                nint sep = MacObjC.Send(menuItemClass, MacObjC.Sel("separatorItem"));
                if (sep != 0)
                    MacObjC.SendVoid(nsMenu, addItemSel, sep);
            }
        }

        nint pickSel = MacObjC.Sel("pick:");
        nint setTargetSel = MacObjC.Sel("setTarget:");
        nint setTagSel = MacObjC.Sel("setTag:");

        for (int i = 0; i < actions.Length; i++)
        {
            (string id, string title) = actions[i];
            if (string.IsNullOrEmpty(title))
                continue;

            nint mi = MacObjC.Send(MacObjC.Send(menuItemClass, allocSel), initSel, MacObjC.NSString(title), pickSel, empty);
            if (mi == 0)
                continue;

            int index = activeActionIds.Count;
            activeActionIds.Add(id);
            MacObjC.SendVoid(mi, setTargetSel, target);
            MacObjC.SendVoid(mi, setTagSel, (long)index);
            MacObjC.SendVoid(nsMenu, addItemSel, mi);
            MacObjC.Release(mi);
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        if (ReferenceEquals(active, this))
            active = null;

        nint item = Interlocked.Exchange(ref statusItem, 0);
        nint m = Interlocked.Exchange(ref menu, 0);
        nint tgt = Interlocked.Exchange(ref target, 0);
        if (item == 0 && m == 0 && tgt == 0)
            return;

        MacMain.Run(() =>
        {
            try
            {
                if (item != 0)
                {
                    nint systemBar = MacObjC.Send(MacObjC.Class("NSStatusBar"), MacObjC.Sel("systemStatusBar"));
                    if (systemBar != 0)
                        MacObjC.SendVoid(systemBar, MacObjC.Sel("removeStatusItem:"), item);
                    MacObjC.Release(item);
                }

                if (m != 0)
                    MacObjC.Release(m);

                if (tgt != 0)
                    MacObjC.Release(tgt);
            }
            catch (Exception)
            {
            }
        });
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void MenuNeedsUpdate(nint self, nint selector, nint nsMenu)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is { } current && Volatile.Read(ref current.disposed) == 0 && nsMenu != 0)
                current.RebuildMenu(nsMenu);
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Pick(nint self, nint selector, nint sender)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is not { } current || Volatile.Read(ref current.disposed) != 0)
                return;

            int index = (int)MacObjC.SendInt(sender, MacObjC.Sel("tag"));
            if ((uint)index < (uint)current.activeActionIds.Count)
            {
                string id = current.activeActionIds[index];
                current.ActionInvoked?.Invoke(id);
                MacMain.WakeHost();
            }
        }
        catch (Exception)
        {
        }
    }
}
