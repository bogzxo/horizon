using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal sealed unsafe class Win32JumpList(string appId)
{
    private static readonly Guid DestinationClass = new("77F10CF0-3DB5-4966-B520-B7C54FD35ED6");
    private static readonly Guid DestinationInterface = new("6332DEBF-87B5-4670-90C0-5E57B408A49E");
    private static readonly Guid CollectionClass = new("2D3468C1-36A7-43B6-AC24-D3F02FD9607A");
    private static readonly Guid CollectionInterface = new("5632B1A4-E38A-400A-928A-D4CD63230295");
    private static readonly Guid ArrayInterface = new("92CA9DCD-5622-4BBA-A805-5E9F541BD8C9");
    private static readonly Guid LinkClass = new("00021401-0000-0000-C000-000000000046");
    private static readonly Guid LinkInterface = new("000214F9-0000-0000-C000-000000000046");
    private static readonly Guid PropertyStoreInterface = new("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99");
    private static readonly PropertyKey Title = new(new Guid("F29F85E0-4FF9-1068-AB91-08002B27B3D9"), 2);
    private static readonly PropertyKey AppId = new(new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), 5);
    private const int AccessDenied = unchecked((int)0x80070005);
    private readonly HashSet<string> removedArguments = new(StringComparer.OrdinalIgnoreCase);
    private bool disabled;

    internal void Update(IReadOnlyList<PlatformLaunchItem> items)
    {
        if (disabled || Environment.ProcessPath is not { } exe)
            return;

        try
        {
            int count = Write(exe, items);
            Win32Report.Set("shell.jumplist.items", count);
            Win32Report.Set("shell.jumplist.hr", "0x0");
        }
        catch (COMException ex)
        {
            disabled = true;
            Win32Report.Set("shell.jumplist.hr", $"0x{ex.HResult:X}");
            Log.Warning($"[Windows] Jump list disabled. {ex.Message}");
        }
    }

    private int Write(string exe, IReadOnlyList<PlatformLaunchItem> items)
    {
        using var destination = Create(DestinationClass, DestinationInterface, "Create destination list");
        nint list = destination.Pointer;
        fixed (char* id = appId)
            Win32Shell.Check(Win32Com.Call(list, 3, (nint)id), "Set jump list app ID");

        Guid iid = ArrayInterface;
        uint minSlots;
        nint removed;
        var begin = (delegate* unmanaged[Stdcall]<nint, uint*, Guid*, nint*, int>)Win32Com.Method(list, 4);
        Win32Shell.Check(begin(list, &minSlots, &iid, &removed), "Begin jump list");
        using var removedItems = new Win32ComRef(removed);
        bool committed = false;
        try
        {
            ReadRemoved(removed);
            int count = 0;
            foreach (var group in items.GroupBy(item => item.Group))
            {
                PlatformLaunchItem[] displayed = group.Key.Length == 0
                    ? group.ToArray()
                    : group.Where(item => !removedArguments.Contains(item.Arguments)).Take((int)Math.Min(minSlots, int.MaxValue)).ToArray();
                if (displayed.Length == 0)
                    continue;

                using var collection = Create(CollectionClass, CollectionInterface, "Create jump list item collection");
                foreach (PlatformLaunchItem item in displayed)
                {
                    using var link = CreateLink(exe, item);
                    Win32Shell.Check(Win32Com.Call(collection.Pointer, 5, link.Pointer), "Add jump list link");
                }

                Win32Shell.Check(Win32Com.QueryInterface(collection.Pointer, ArrayInterface, out nint array), "Read jump list item array");
                using var itemArray = new Win32ComRef(array);
                int hr;
                if (group.Key.Length == 0)
                    hr = Win32Com.Call(list, 7, array);
                else
                {
                    fixed (char* label = group.Key)
                        hr = Win32Com.Call(list, 5, (nint)label, array);
                    // Explorer leaves Tasks available when its privacy setting disables recent items.
                    if (hr == AccessDenied)
                        continue;
                }

                Win32Shell.Check(hr, "Publish jump list items");
                count += displayed.Length;
            }

            Win32Shell.Check(Win32Com.Call(list, 8), "Commit jump list");
            committed = true;
            return count;
        }
        finally
        {
            if (!committed)
                Win32Com.Call(list, 11); // AbortList
        }
    }

    private void ReadRemoved(nint array)
    {
        uint count;
        Win32Shell.Check(Win32Com.Call(array, 3, (nint)(&count)), "Count removed jump list items");
        Guid iid = LinkInterface;
        var getAt = (delegate* unmanaged[Stdcall]<nint, uint, Guid*, nint*, int>)Win32Com.Method(array, 4);
        Span<char> arguments = stackalloc char[32_768];
        fixed (char* buffer = arguments)
        {
            for (uint i = 0; i < count; i++)
            {
                nint item;
                int hr = getAt(array, i, &iid, &item);
                if (hr == Win32.E_NOINTERFACE)
                    continue; // Older lists can contain IShellItem destinations.
                Win32Shell.Check(hr, "Get removed jump list link");

                using var link = new Win32ComRef(item);
                var getArguments = (delegate* unmanaged[Stdcall]<nint, char*, int, int>)Win32Com.Method(item, 10);
                Win32Shell.Check(getArguments(item, buffer, arguments.Length), "Get removed jump list arguments");
                removedArguments.Add(new string(buffer));
            }
        }
    }

    private Win32ComRef CreateLink(string exe, PlatformLaunchItem item)
    {
        Win32ComRef link = Create(LinkClass, LinkInterface, "Create jump list link");
        try
        {
            nint pointer = link.Pointer;
            string icon = item.IconPath ?? exe;
            fixed (char* path = exe, arguments = item.Arguments, iconPath = icon)
            {
                Win32Shell.Check(Win32Com.Call(pointer, 20, (nint)path), "Set jump list link target");
                Win32Shell.Check(Win32Com.Call(pointer, 11, (nint)arguments), "Set jump list link arguments");
                Win32Shell.Check(Win32Com.Call(pointer, 17, (nint)iconPath, 0), "Set jump list link icon");
            }

            Win32Shell.Check(Win32Com.QueryInterface(pointer, PropertyStoreInterface, out nint store), "Get jump list link properties");
            using var properties = new Win32ComRef(store);
            SetString(store, Title, item.Title);
            SetString(store, AppId, appId);
            Win32Shell.Check(Win32Com.Call(store, 7), "Commit jump list link properties");
            return link;
        }
        catch
        {
            link.Dispose();
            throw;
        }
    }

    private static Win32ComRef Create(in Guid clsid, in Guid iid, string operation)
    {
        Win32Shell.Check(Win32Com.CreateInstance(clsid, iid, out nint pointer), operation);
        return new Win32ComRef(pointer);
    }

    private static void SetString(nint store, PropertyKey key, string value)
    {
        fixed (char* text = value)
        {
            // VT_LPWSTR. SetValue reads the string synchronously. The second union field reserves the
            // same space as CAUB, the largest PROPVARIANT case, on both 32-bit and 64-bit Windows.
            var variant = new PropVariant { Type = 31, Value = (nint)text };
            Win32Shell.Check(Win32Com.Call(store, 6, (nint)(&key), (nint)(&variant)), "Set jump list link property");
        }
    }

    [StructLayout(LayoutKind.Sequential, Pack = 4)]
    private readonly struct PropertyKey(Guid format, uint id)
    {
        public readonly Guid Format = format;
        public readonly uint Id = id;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PropVariant
    {
        public ushort Type, Reserved1, Reserved2, Reserved3;
        public nint Value, Padding;
    }
}
