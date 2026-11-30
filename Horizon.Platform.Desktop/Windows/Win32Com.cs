using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// COM without the runtime's built-in interop, which NativeAOT and trimming don't have: an interface pointer is an
/// <see cref="nint"/> whose first word points at a table of functions, called by their slot through a function pointer.
/// Slots 0 to 2 are IUnknown's, 3 to 5 IInspectable's on a Windows Runtime object, then the interface's own in the
/// order of its header. <c>WindowsSpelling</c> and <c>WindowsDropTarget</c> are the precedent.
/// </summary>
[SupportedOSPlatform("windows")]
internal static unsafe class Win32Com
{
    public static readonly Guid IID_IUnknown = new("00000000-0000-0000-C000-000000000046");
    public static readonly Guid IID_IInspectable = new("AF86E2E0-B12D-4C6A-9C5A-D7AA65101E90");
    public static readonly Guid IID_IAgileObject = new("94EA2B94-E9CC-49E0-C0FF-EE64CA8F5B90");

    /// <summary>The function in <paramref name="slot"/> of the object's table, 0 when there's no object.</summary>
    public static nint Method(nint instance, int slot)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(slot);
        return instance == 0 ? 0 : (*(nint**)instance)[slot];
    }

    /// <summary>Asks the object for another of its interfaces. The answer holds a reference of its own, to be released.</summary>
    public static int QueryInterface(nint instance, in Guid iid, out nint result)
    {
        result = 0;
        if (instance == 0)
            return Win32.E_POINTER;

        nint found = 0;
        fixed (Guid* id = &iid)
        {
            int hr = ((delegate* unmanaged[Stdcall]<nint, Guid*, nint*, int>)Method(instance, 0))(instance, id, &found);
            result = Win32.Succeeded(hr) ? found : 0;
            return hr;
        }
    }

    /// <summary>Adds a reference to the object. 0 when there's no object.</summary>
    public static uint AddRef(nint instance) =>
        instance == 0 ? 0 : ((delegate* unmanaged[Stdcall]<nint, uint>)Method(instance, 1))(instance);

    /// <summary>Lets go of a reference to the object, which may free it. Nothing when there's no object.</summary>
    public static uint Release(nint instance) =>
        instance == 0 ? 0 : ((delegate* unmanaged[Stdcall]<nint, uint>)Method(instance, 2))(instance);

    /// <summary>Lets go of the reference held in <paramref name="instance"/> and clears it, so it can't be let go twice.</summary>
    public static void Release(ref nint instance)
    {
        nint held = Interlocked.Exchange(ref instance, 0);
        Release(held);
    }

    /// <summary>Calls a method that takes nothing and returns an HRESULT. E_POINTER when there's no object.</summary>
    public static int Call(nint instance, int slot) =>
        instance == 0 ? Win32.E_POINTER : ((delegate* unmanaged[Stdcall]<nint, int>)Method(instance, slot))(instance);

    /// <summary>Calls a method that takes one pointer-sized argument and returns an HRESULT.</summary>
    public static int Call(nint instance, int slot, nint a) =>
        instance == 0 ? Win32.E_POINTER : ((delegate* unmanaged[Stdcall]<nint, nint, int>)Method(instance, slot))(instance, a);

    /// <summary>Calls a method that takes two pointer-sized arguments and returns an HRESULT.</summary>
    public static int Call(nint instance, int slot, nint a, nint b) =>
        instance == 0 ? Win32.E_POINTER : ((delegate* unmanaged[Stdcall]<nint, nint, nint, int>)Method(instance, slot))(instance, a, b);

    /// <summary>Calls a method that takes three pointer-sized arguments and returns an HRESULT.</summary>
    public static int Call(nint instance, int slot, nint a, nint b, nint c) =>
        instance == 0 ? Win32.E_POINTER : ((delegate* unmanaged[Stdcall]<nint, nint, nint, nint, int>)Method(instance, slot))(instance, a, b, c);

    /// <summary>Makes a COM class's object and asks it for <paramref name="iid"/>. The thread has to be in an apartment.</summary>
    public static int CreateInstance(in Guid clsid, in Guid iid, out nint instance, uint context = Win32.CLSCTX_INPROC_SERVER)
    {
        nint made = 0;
        int hr;
        fixed (Guid* type = &clsid)
        fixed (Guid* id = &iid)
            hr = Win32.CoCreateInstance(type, 0, context, id, &made);

        instance = Win32.Succeeded(hr) ? made : 0;
        return hr;
    }
}

/// <summary>A reference to a COM object, let go of on dispose, so a <c>using</c> keeps every path from leaking it.</summary>
[SupportedOSPlatform("windows")]
internal struct Win32ComRef(nint pointer) : IDisposable
{
    private nint pointer = pointer;

    /// <summary>The interface pointer, 0 when empty or let go of.</summary>
    public readonly nint Pointer => pointer;

    /// <summary>Whether it holds an object.</summary>
    public readonly bool IsEmpty => pointer == 0;

    /// <summary>Hands the reference over to whoever takes it, which then lets go of it, and empties this one.</summary>
    public nint Detach() => Interlocked.Exchange(ref pointer, 0);

    public void Dispose() => Win32Com.Release(ref pointer);
}

/// <summary>
/// The base of a COM object written here, handed to the system: an event handler, a drop target, a toast activator.
/// The native object is a block of three words, the table of functions, a handle to this managed object, and the count
/// of references, made with one reference that belongs to whoever made it and is given up by <see cref="Dispose"/>.
/// While the count is above 0 the managed object is held alive by its handle, so the system can call it whatever the
/// collector does, and when it reaches 0 the block and the handle are freed and <see cref="OnReleased"/> is called.
/// <para>
/// A subclass makes its table once, statically, with <see cref="CreateVtable"/>, which fills IUnknown's slots (and
/// IInspectable's), and puts its own <see cref="UnmanagedCallersOnlyAttribute"/> functions in the slots after them,
/// finding itself in each with <see cref="From{T}"/>. No exception may leave one of those, the system can't take it.
/// </para>
/// </summary>
[SupportedOSPlatform("windows")]
internal abstract unsafe class Win32ComObject : IDisposable
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Block
    {
        public nint* Vtable;
        public nint Self;
        public int References;
    }

    private Block* block;
    private int disposed;

    /// <param name="vtable">The class's table from <see cref="CreateVtable"/>, which outlives every object.</param>
    protected Win32ComObject(nint* vtable)
    {
        ArgumentNullException.ThrowIfNull(vtable);
        block = (Block*)NativeMemory.AllocZeroed((nuint)sizeof(Block));
        block->Vtable = vtable;
        block->Self = GCHandle.ToIntPtr(GCHandle.Alloc(this));
        block->References = 1;
    }

    /// <summary>The object as the system sees it, its IUnknown and every interface it has. 0 once it's freed.</summary>
    public nint Pointer => (nint)block;

    /// <summary>How many references the object has, the maker's included until <see cref="Dispose"/>. 0 once it's freed.</summary>
    public int References => block == null ? 0 : Volatile.Read(ref block->References);

    /// <summary>Whether the last reference was let go of and the native object freed.</summary>
    public bool IsReleased => block == null;

    /// <summary>Whether the object has the interface <paramref name="iid"/>, beyond IUnknown (and IInspectable, IAgileObject).</summary>
    protected virtual bool Supports(in Guid iid) => false;

    /// <summary>Whether the object is a Windows Runtime one, its table carrying IInspectable's three slots.</summary>
    protected virtual bool Inspectable => false;

    /// <summary>Whether the object may be called from any thread, which it says by answering IAgileObject.</summary>
    protected virtual bool Agile => true;

    /// <summary>The Windows Runtime class name it gives, null for none.</summary>
    protected virtual string? RuntimeClassName => null;

    /// <summary>Called once the last reference is let go of, on whatever thread let go of it.</summary>
    protected virtual void OnReleased()
    {
    }

    /// <summary>Gives up the maker's reference. The object lives on while the system holds references of its own.</summary>
    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        nint self = Pointer;
        if (self != 0)
            ReleaseEntry(self);
        GC.SuppressFinalize(this);
    }

    /// <summary>
    /// Makes a table of <paramref name="slots"/> functions with IUnknown's in 0 to 2 and, for a Windows Runtime
    /// interface, IInspectable's in 3 to 5. The rest are for the subclass to fill. Made once per class and never freed.
    /// </summary>
    protected static nint* CreateVtable(int slots, bool inspectable)
    {
        int least = inspectable ? 6 : 3;
        ArgumentOutOfRangeException.ThrowIfLessThan(slots, least);

        var table = (nint*)NativeMemory.AllocZeroed((nuint)(slots * sizeof(nint)));
        table[0] = (nint)(delegate* unmanaged[Stdcall]<nint, Guid*, nint*, int>)&QueryInterfaceEntry;
        table[1] = (nint)(delegate* unmanaged[Stdcall]<nint, uint>)&AddRefEntry;
        table[2] = (nint)(delegate* unmanaged[Stdcall]<nint, uint>)&ReleaseEntryExported;
        if (inspectable)
        {
            table[3] = (nint)(delegate* unmanaged[Stdcall]<nint, uint*, Guid**, int>)&GetIidsEntry;
            table[4] = (nint)(delegate* unmanaged[Stdcall]<nint, nint*, int>)&GetRuntimeClassNameEntry;
            table[5] = (nint)(delegate* unmanaged[Stdcall]<nint, int*, int>)&GetTrustLevelEntry;
        }

        return table;
    }

    /// <summary>The managed object behind a native one this class made, null for anything else or once it's freed.</summary>
    protected static T? From<T>(nint self) where T : Win32ComObject =>
        self == 0 || ((Block*)self)->Self == 0 ? null : GCHandle.FromIntPtr(((Block*)self)->Self).Target as T;

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static int QueryInterfaceEntry(nint self, Guid* iid, nint* into)
    {
        if (into == null)
            return Win32.E_POINTER;

        *into = 0;
        if (iid == null)
            return Win32.E_INVALIDARG;

        try
        {
            Win32ComObject? target = From<Win32ComObject>(self);
            if (target is null)
                return Win32.E_NOINTERFACE;

            Guid asked = *iid;
            bool has = asked == Win32Com.IID_IUnknown
                || (target.Inspectable && asked == Win32Com.IID_IInspectable)
                || (target.Agile && asked == Win32Com.IID_IAgileObject)
                || target.Supports(asked);
            if (!has)
                return Win32.E_NOINTERFACE;

            Interlocked.Increment(ref ((Block*)self)->References);
            *into = self;
            return Win32.S_OK;
        }
        catch (Exception)
        {
            return Win32.E_NOINTERFACE;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static uint AddRefEntry(nint self) => (uint)Interlocked.Increment(ref ((Block*)self)->References);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static uint ReleaseEntryExported(nint self) => ReleaseEntry(self);

    private static uint ReleaseEntry(nint self)
    {
        var native = (Block*)self;
        int left = Interlocked.Decrement(ref native->References);
        if (left > 0)
            return (uint)left;
        if (left < 0)
        {
            // Released once too often by somebody, which mustn't free the block twice
            Interlocked.Exchange(ref native->References, 0);
            return 0;
        }

        // The last reference: the managed side forgets the block before it's freed
        GCHandle handle = GCHandle.FromIntPtr(native->Self);
        Win32ComObject? target = handle.Target as Win32ComObject;
        native->Self = 0;
        handle.Free();
        if (target is not null)
            target.block = null;
        NativeMemory.Free(native);

        try
        {
            target?.OnReleased();
        }
        catch (Exception)
        {
            // Nothing may go back into the system that let go of it
        }

        return 0;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static int GetIidsEntry(nint self, uint* count, Guid** iids)
    {
        if (count == null || iids == null)
            return Win32.E_POINTER;

        // An empty list is a valid answer, nothing asks a handler for its interfaces this way
        *count = 0;
        *iids = null;
        return Win32.S_OK;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static int GetRuntimeClassNameEntry(nint self, nint* name)
    {
        if (name == null)
            return Win32.E_POINTER;

        *name = 0;
        try
        {
            string? className = From<Win32ComObject>(self)?.RuntimeClassName;
            if (string.IsNullOrEmpty(className))
                return Win32.S_OK;

            int hr = Win32WinRT.CreateString(className, out nint made);
            *name = made;
            return hr;
        }
        catch (Exception)
        {
            return Win32.E_FAIL;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static int GetTrustLevelEntry(nint self, int* level)
    {
        if (level == null)
            return Win32.E_POINTER;

        // BaseTrust
        *level = 0;
        return Win32.S_OK;
    }
}
