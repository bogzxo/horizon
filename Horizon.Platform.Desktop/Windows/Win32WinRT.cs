using System.Diagnostics;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// The Windows Runtime through combase alone, without the projections NativeAOT can't take: strings as HSTRINGs,
/// classes activated by name, and asynchronous operations polled through IAsyncInfo rather than awaited with a
/// completion handler. Interface pointers are called through <see cref="Win32Com"/>; a Windows Runtime interface's own
/// methods start at slot 6, after IUnknown's and IInspectable's.
/// </summary>
[SupportedOSPlatform("windows")]
internal static unsafe class Win32WinRT
{
    public static readonly Guid IID_IActivationFactory = new("00000035-0000-0000-C000-000000000046");
    public static readonly Guid IID_IAsyncInfo = new("00000036-0000-0000-C000-000000000046");

    /// <summary>Where an asynchronous operation is, IAsyncInfo's AsyncStatus.</summary>
    public enum AsyncStatus
    {
        Started = 0,
        Completed = 1,
        Canceled = 2,
        Error = 3,
    }

    /// <summary>
    /// Puts the calling thread in the multithreaded apartment unless it's in one already. A thread OLE has made
    /// single-threaded (the window's, for the drop target) stays as it is, which is just as good for calling out.
    /// Whether the thread can call the Windows Runtime now.
    /// </summary>
    public static bool EnsureInitialized()
    {
        int hr = Win32.RoInitialize(Win32.RO_INIT_MULTITHREADED);
        return Win32.Succeeded(hr) || hr == Win32.RPC_E_CHANGED_MODE;
    }

    /// <summary>Makes an HSTRING of <paramref name="text"/>, 0 for an empty one (which is how the runtime writes it). Delete it after.</summary>
    public static int CreateString(string? text, out nint hstring)
    {
        hstring = 0;
        if (string.IsNullOrEmpty(text))
            return Win32.S_OK;

        nint made = 0;
        int hr;
        fixed (char* chars = text)
            hr = Win32.WindowsCreateString(chars, (uint)text.Length, &made);

        hstring = Win32.Succeeded(hr) ? made : 0;
        return hr;
    }

    /// <summary>Lets go of an HSTRING. Nothing for 0.</summary>
    public static void DeleteString(nint hstring)
    {
        if (hstring != 0)
            Win32.WindowsDeleteString(hstring);
    }

    /// <summary>What an HSTRING says, empty for 0. The string isn't let go of.</summary>
    public static string ReadString(nint hstring)
    {
        if (hstring == 0)
            return string.Empty;

        uint length = 0;
        char* chars = Win32.WindowsGetStringRawBuffer(hstring, &length);
        return chars == null || length == 0 ? string.Empty : new string(chars, 0, (int)length);
    }

    /// <summary>Asks for a class's factory (its statics, or the interface that makes it with arguments).</summary>
    public static int GetActivationFactory(string classId, in Guid iid, out nint factory)
    {
        factory = 0;
        using var name = Win32HString.Create(classId);
        if (name.Handle == 0)
            return Win32.E_INVALIDARG;

        nint made = 0;
        int hr;
        fixed (Guid* id = &iid)
            hr = Win32.RoGetActivationFactory(name.Handle, id, &made);

        factory = Win32.Succeeded(hr) ? made : 0;
        return hr;
    }

    /// <summary>Makes an object of a class with its default constructor, as its IInspectable.</summary>
    public static int ActivateInstance(string classId, out nint instance)
    {
        instance = 0;
        using var name = Win32HString.Create(classId);
        if (name.Handle == 0)
            return Win32.E_INVALIDARG;

        nint made = 0;
        int hr = Win32.RoActivateInstance(name.Handle, &made);
        instance = Win32.Succeeded(hr) ? made : 0;
        return hr;
    }

    /// <summary>The class an object says it is (IInspectable::GetRuntimeClassName), null when it won't say.</summary>
    public static string? GetRuntimeClassName(nint inspectable)
    {
        if (inspectable == 0)
            return null;

        nint name = 0;
        int hr = Win32Com.Call(inspectable, 4, (nint)(&name));
        if (!Win32.Succeeded(hr))
            return null;

        try
        {
            return ReadString(name);
        }
        finally
        {
            DeleteString(name);
        }
    }

    /// <summary>
    /// Where an asynchronous operation is, without waiting. Any IAsyncAction or IAsyncOperation is asked for its
    /// IAsyncInfo. <paramref name="errorCode"/> is the operation's HRESULT once it failed, or why it couldn't be asked.
    /// </summary>
    public static AsyncStatus Poll(nint operation, out int errorCode)
    {
        errorCode = 0;
        int hr = Win32Com.QueryInterface(operation, IID_IAsyncInfo, out nint info);
        if (!Win32.Succeeded(hr))
        {
            errorCode = hr;
            return AsyncStatus.Error;
        }

        using var held = new Win32ComRef(info);
        int status = 0;
        hr = Win32Com.Call(info, 7, (nint)(&status));
        if (!Win32.Succeeded(hr))
        {
            errorCode = hr;
            return AsyncStatus.Error;
        }

        if ((AsyncStatus)status == AsyncStatus.Error)
        {
            int failure = 0;
            hr = Win32Com.Call(info, 8, (nint)(&failure));
            errorCode = Win32.Succeeded(hr) ? failure : hr;
        }

        return (AsyncStatus)status;
    }

    /// <summary>
    /// Polls an asynchronous operation until it's no longer started, <paramref name="timeout"/> passes or the token is
    /// cancelled, sleeping a little longer between looks up to 16 ms. Started when it ran out of time. Not for the
    /// window's thread, which must keep answering its messages.
    /// </summary>
    public static AsyncStatus Wait(nint operation, TimeSpan timeout, out int errorCode, CancellationToken cancel = default)
    {
        long deadline = Stopwatch.GetTimestamp() + (long)(timeout.TotalSeconds * Stopwatch.Frequency);
        int sleep = 1;
        while (true)
        {
            AsyncStatus status = Poll(operation, out errorCode);
            if (status != AsyncStatus.Started || cancel.IsCancellationRequested || Stopwatch.GetTimestamp() >= deadline)
                return status;

            Thread.Sleep(sleep);
            sleep = Math.Min(16, sleep * 2);
        }
    }

    /// <summary>Asks an asynchronous operation to stop (IAsyncInfo::Cancel). It still ends, as Canceled, to be polled.</summary>
    public static int Cancel(nint operation)
    {
        int hr = Win32Com.QueryInterface(operation, IID_IAsyncInfo, out nint info);
        if (!Win32.Succeeded(hr))
            return hr;

        using var held = new Win32ComRef(info);
        return Win32Com.Call(info, 9);
    }
}

/// <summary>An HSTRING made from a .NET string, deleted on dispose.</summary>
[SupportedOSPlatform("windows")]
internal struct Win32HString : IDisposable
{
    private nint handle;

    /// <summary>The HSTRING, 0 for an empty string or when it couldn't be made.</summary>
    public readonly nint Handle => handle;

    /// <summary>Makes the HSTRING of <paramref name="text"/>.</summary>
    public static Win32HString Create(string? text)
    {
        Win32WinRT.CreateString(text, out nint made);
        return new Win32HString { handle = made };
    }

    public void Dispose()
    {
        nint held = handle;
        handle = 0;
        Win32WinRT.DeleteString(held);
    }
}
