using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// NativeAOT-safe Clang Objective-C Block ABI helpers for macOS asynchronous callbacks (sheets, alerts,
/// LocalAuthentication, UserNotifications) and for invoking blocks passed by AppKit (such as Help menu search).
/// Uses <c>_NSConcreteStackBlock</c> with copy/dispose helpers and <c>[UnmanagedCallersOnly]</c> function pointers:
/// zero reflection, zero <c>DynamicMethod</c>, and guaranteed completion/cleanup even when Apple drops a block.
/// </summary>
[SupportedOSPlatform("macos")]
internal static unsafe class MacBlocks
{
    private const string LibSystem = "/usr/lib/libSystem.B.dylib";
    private const int BLOCK_HAS_COPY_DISPOSE = 1 << 25;

    [StructLayout(LayoutKind.Sequential)]
    private struct BlockDescriptor
    {
        public nuint Reserved;
        public nuint Size;
        public nint CopyHelper;
        public nint DisposeHelper;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BlockLiteral
    {
        public nint Isa;
        public int Flags;
        public int Reserved;
        public nint Invoke;
        public BlockDescriptor* Descriptor;
        public long Token;
    }

    private sealed class CallbackEntry
    {
        public Action<nint>? OnInt;
        public Action<bool, nint>? OnBoolError;
        public Action<nint>? OnError;
        public Action? OnDropped;
        public volatile bool Copied;
    }

    private static readonly ConcurrentDictionary<long, CallbackEntry> Pending = new();
    private static long nextToken;
    private static int initialized;
    private static nint stackBlockIsa;
    private static BlockDescriptor* descriptor;

    /// <summary>Whether the macOS block runtime symbols were resolved on this host.</summary>
    public static bool IsAvailable
    {
        get
        {
            EnsureInitialized();
            return stackBlockIsa != 0 && descriptor != null;
        }
    }

    private static void EnsureInitialized()
    {
        if (Interlocked.Exchange(ref initialized, 1) != 0)
            return;

        if (!OperatingSystem.IsMacOS())
            return;

        try
        {
            if (!NativeLibrary.TryLoad(LibSystem, out nint lib))
                return;

            if (!NativeLibrary.TryGetExport(lib, "_NSConcreteStackBlock", out nint isa) || isa == 0)
                return;

            var desc = (BlockDescriptor*)NativeMemory.AllocZeroed((nuint)sizeof(BlockDescriptor));
            desc->Reserved = 0;
            desc->Size = (nuint)sizeof(BlockLiteral);
            desc->CopyHelper = (nint)(delegate* unmanaged[Cdecl]<BlockLiteral*, BlockLiteral*, void>)&CopyHelper;
            desc->DisposeHelper = (nint)(delegate* unmanaged[Cdecl]<BlockLiteral*, void>)&DisposeHelper;

            descriptor = desc;
            stackBlockIsa = isa;
        }
        catch (Exception)
        {
            stackBlockIsa = 0;
        }
    }

    /// <summary>Invokes <paramref name="callWithBlock"/> with a stack Objective-C block of signature <c>void (^)(NSInteger)</c>.</summary>
    public static bool InvokeWithIntCallback(Action<nint> onResult, Action? onDropped, Action<nint> callWithBlock)
    {
        if (!IsAvailable)
            return false;

        var entry = new CallbackEntry { OnInt = onResult, OnDropped = onDropped };
        RunWithBlock(entry, (nint)(delegate* unmanaged[Cdecl]<BlockLiteral*, nint, void>)&InvokeInt, callWithBlock);
        return true;
    }

    /// <summary>Invokes <paramref name="callWithBlock"/> with a stack Objective-C block of signature <c>void (^)(BOOL, NSError*)</c>.</summary>
    public static bool InvokeWithBoolErrorCallback(Action<bool, nint> onResult, Action? onDropped, Action<nint> callWithBlock)
    {
        if (!IsAvailable)
            return false;

        var entry = new CallbackEntry { OnBoolError = onResult, OnDropped = onDropped };
        RunWithBlock(entry, (nint)(delegate* unmanaged[Cdecl]<BlockLiteral*, byte, nint, void>)&InvokeBoolError, callWithBlock);
        return true;
    }

    /// <summary>Invokes <paramref name="callWithBlock"/> with a stack Objective-C block of signature <c>void (^)(NSError*)</c>.</summary>
    public static bool InvokeWithErrorCallback(Action<nint> onResult, Action? onDropped, Action<nint> callWithBlock)
    {
        if (!IsAvailable)
            return false;

        var entry = new CallbackEntry { OnError = onResult, OnDropped = onDropped };
        RunWithBlock(entry, (nint)(delegate* unmanaged[Cdecl]<BlockLiteral*, nint, void>)&InvokeError, callWithBlock);
        return true;
    }

    /// <summary>Invokes <paramref name="callWithBlock"/> with a stack Objective-C block of signature <c>void (^)(id)</c>.</summary>
    public static bool InvokeWithObjectCallback(Action<nint> onResult, Action? onDropped, Action<nint> callWithBlock) =>
        InvokeWithErrorCallback(onResult, onDropped, callWithBlock);

    /// <summary>Invokes a zero-argument Objective-C block supplied by AppKit/UserNotifications (<c>void (^)(void)</c>).</summary>
    public static void InvokeExternalBlock(nint block)
    {
        if (block == 0)
            return;

        nint invoke = ((BlockLiteral*)block)->Invoke;
        if (invoke != 0)
            ((delegate* unmanaged[Cdecl]<nint, void>)invoke)(block);
    }

    /// <summary>Invokes a single-pointer-argument Objective-C block supplied by AppKit (<c>void (^)(id)</c>).</summary>
    public static void InvokeExternalBlock(nint block, nint arg)
    {
        if (block == 0)
            return;

        nint invoke = ((BlockLiteral*)block)->Invoke;
        if (invoke != 0)
            ((delegate* unmanaged[Cdecl]<nint, nint, void>)invoke)(block, arg);
    }

    /// <summary>Invokes a single-unsigned-integer-argument Objective-C block supplied by UserNotifications (<c>void (^)(NSUInteger)</c>).</summary>
    public static void InvokeExternalBlock(nint block, nuint arg)
    {
        if (block == 0)
            return;

        nint invoke = ((BlockLiteral*)block)->Invoke;
        if (invoke != 0)
            ((delegate* unmanaged[Cdecl]<nint, nuint, void>)invoke)(block, arg);
    }

    private static void RunWithBlock(CallbackEntry entry, nint invokePtr, Action<nint> callWithBlock)
    {
        long token = Interlocked.Increment(ref nextToken);
        Pending[token] = entry;

        BlockLiteral literal = new()
        {
            Isa = stackBlockIsa,
            Flags = BLOCK_HAS_COPY_DISPOSE,
            Reserved = 0,
            Invoke = invokePtr,
            Descriptor = descriptor,
            Token = token
        };

        try
        {
            callWithBlock((nint)(&literal));
        }
        catch (Exception)
        {
            if (Pending.TryRemove(token, out CallbackEntry? removed))
                removed.OnDropped?.Invoke();
            throw;
        }

        // If Objective-C neither invoked synchronously nor copied the stack block for async execution,
        // clean up immediately so callers never hang waiting on a dropped block.
        if (!entry.Copied && Pending.TryRemove(token, out CallbackEntry? stale))
            stale.OnDropped?.Invoke();
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void CopyHelper(BlockLiteral* dst, BlockLiteral* src)
    {
        try
        {
            if (src != null && Pending.TryGetValue(src->Token, out CallbackEntry? entry))
                entry.Copied = true;
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void DisposeHelper(BlockLiteral* block)
    {
        try
        {
            if (block != null && Pending.TryRemove(block->Token, out CallbackEntry? entry))
                entry.OnDropped?.Invoke();
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void InvokeInt(BlockLiteral* block, nint value)
    {
        try
        {
            if (block == null || !Pending.TryRemove(block->Token, out CallbackEntry? entry))
                return;

            using var pool = MacObjC.Pool();
            entry.OnInt?.Invoke(value);
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void InvokeBoolError(BlockLiteral* block, byte success, nint error)
    {
        try
        {
            if (block == null || !Pending.TryRemove(block->Token, out CallbackEntry? entry))
                return;

            using var pool = MacObjC.Pool();
            entry.OnBoolError?.Invoke(success != 0, error);
        }
        catch (Exception)
        {
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void InvokeError(BlockLiteral* block, nint error)
    {
        try
        {
            if (block == null || !Pending.TryRemove(block->Token, out CallbackEntry? entry))
                return;

            using var pool = MacObjC.Pool();
            entry.OnError?.Invoke(error);
        }
        catch (Exception)
        {
        }
    }
}
