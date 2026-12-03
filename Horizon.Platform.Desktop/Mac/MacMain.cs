using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// The one rule of AppKit, that it is only called from the main thread of the process. On a Mac that's the thread SDL
/// hears the system on and the desktop host's platform thread, so a call that has to be made from another one is handed to
/// the host to make there (<see cref="Poster"/>, set once by <see cref="DesktopHost"/> when it starts).
/// </summary>
[SupportedOSPlatform("macos")]
public static class MacMain
{
    private static Action<Action>? poster;
    private static Action? wake;
    private static nint mainWindow;

    /// <summary>What has something done on the main thread when it next gets round to it. Set by the desktop host.</summary>
    public static Action<Action>? Poster
    {
        get => poster;
        set => poster = value;
    }

    /// <summary>Wakes the desktop window/event loop when an asynchronous macOS callback completes. Set by the desktop host.</summary>
    public static Action? Wake
    {
        get => wake;
        set => wake = value;
    }

    /// <summary>The primary Cocoa <c>NSWindow</c> handle when active, 0 when headless or disposed. Set by the desktop host.</summary>
    public static nint MainWindow
    {
        get => Volatile.Read(ref mainWindow);
        set => Volatile.Write(ref mainWindow, value);
    }

    /// <summary>Wakes the host window loop safely from any thread.</summary>
    public static void WakeHost()
    {
        try { wake?.Invoke(); }
        catch (Exception) { }
    }

    /// <summary>Whether the calling thread is the process's main thread, <c>[NSThread isMainThread]</c>.</summary>
    public static bool IsMainThread
    {
        get
        {
            if (!OperatingSystem.IsMacOS())
                return false;

            return MacObjC.SendBool(MacObjC.Class("NSThread"), MacObjC.Sel("isMainThread"));
        }
    }

    /// <summary>
    /// Does something on the main thread: right now when this is it, otherwise when the host gets to it. With no host to hand it to
    /// (it isn't started, or it's gone) the work is not done, which is the right thing for what is AppKit's.
    /// Never waits for it.
    /// </summary>
    public static void Run(Action work)
    {
        ArgumentNullException.ThrowIfNull(work);
        if (!OperatingSystem.IsMacOS())
            return;

        if (IsMainThread)
        {
            using var pool = MacObjC.Pool();
            work();
            return;
        }

        poster?.Invoke(() =>
        {
            using var pool = MacObjC.Pool();
            work();
        });
    }

    /// <summary>
    /// Starts a named background thread running its own <c>NSRunLoop</c> / <c>CFRunLoop</c> so Cocoa run-loop
    /// sources such as <c>CADisplayLink</c> can fire independently of the main thread.
    /// </summary>
    public static MacRunLoopThread StartRunLoopThread(string name, ThreadPriority priority = ThreadPriority.Normal) =>
        new(name, priority);
}


/// <summary>
/// A named background thread running a run loop of its own, for run-loop sources that must not wait on a busy main
/// thread or a modal panel (a <c>CADisplayLink</c>). Work handed to <see cref="Post"/> runs on that thread, in order.
/// Disposing it stops the loop and waits briefly for the thread to end.
/// </summary>
[SupportedOSPlatform("macos")]
public sealed unsafe class MacRunLoopThread : IDisposable
{
    private const string CoreFoundationPath = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";

    /// <summary>How long one turn of the loop waits before it looks again whether it was stopped, in seconds.</summary>
    private const double TURN_SECONDS = 30.0;

    private static int cfLoaded;
    private static delegate* unmanaged[Cdecl]<nint> cfRunLoopGetCurrent;
    private static delegate* unmanaged[Cdecl]<nint, nint> cfRetain;
    private static delegate* unmanaged[Cdecl]<nint, void> cfRelease;
    private static delegate* unmanaged[Cdecl]<nint, void> cfRunLoopStop;
    private static delegate* unmanaged[Cdecl]<nint, void> cfRunLoopWakeUp;
    private static delegate* unmanaged[Cdecl]<nint, double, byte, int> cfRunLoopRunInMode;
    private static delegate* unmanaged[Cdecl]<nint, nint, SourceContext*, nint> cfRunLoopSourceCreate;
    private static delegate* unmanaged[Cdecl]<nint, nint, nint, void> cfRunLoopAddSource;
    private static delegate* unmanaged[Cdecl]<nint, void> cfRunLoopSourceSignal;
    private static delegate* unmanaged[Cdecl]<nint, void> cfRunLoopSourceInvalidate;
    private static nint defaultMode;
    private static nint commonModes;

    private readonly ConcurrentQueue<Action> pending = new();
    private readonly ManualResetEventSlim ready = new(false);
    private readonly Thread thread;
    private nint nsRunLoop;
    private nint cfRunLoop;
    private nint source;
    private int disposed;

    /// <summary>The thread the run loop runs on.</summary>
    public Thread Thread => thread;

    /// <summary>The thread's <c>NSRunLoop</c>, to add a source to (<c>-[CADisplayLink addToRunLoop:forMode:]</c>), 0 when it isn't running.</summary>
    public nint RunLoop => Volatile.Read(ref nsRunLoop);

    /// <summary>Whether the loop is running and taking work.</summary>
    public bool IsRunning => Volatile.Read(ref source) != 0 && Volatile.Read(ref disposed) == 0;

    /// <summary><c>NSRunLoopCommonModes</c> (the same object as <c>kCFRunLoopCommonModes</c>), the mode to add a source in.</summary>
    public static nint CommonModes
    {
        get
        {
            EnsureLoaded();
            return commonModes != 0 ? commonModes : MacObjC.NSString("kCFRunLoopCommonModes");
        }
    }

    internal MacRunLoopThread(string name, ThreadPriority priority)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(name);
        thread = new Thread(ThreadMain) { Name = name, IsBackground = true, Priority = priority };
        if (!OperatingSystem.IsMacOS())
            return;

        thread.Start();
        ready.Wait(millisecondsTimeout: 2000);
    }

    /// <summary>Runs <paramref name="work"/> on the run loop's thread when it next turns. Never waits. From any thread.</summary>
    public void Post(Action work)
    {
        ArgumentNullException.ThrowIfNull(work);
        if (Volatile.Read(ref disposed) != 0)
            return;

        pending.Enqueue(work);
        Signal();
    }

    private void Signal()
    {
        nint src = Volatile.Read(ref source);
        nint loop = Volatile.Read(ref cfRunLoop);
        if (src == 0 || loop == 0)
            return;

        // A signalled source stays signalled until the loop performs it, so a signal that comes while the thread is
        // between turns is not lost
        cfRunLoopSourceSignal(src);
        cfRunLoopWakeUp(loop);
    }

    private void ThreadMain()
    {
        GCHandle self = GCHandle.Alloc(this);
        nint loop = 0, src = 0;
        try
        {
            EnsureLoaded();
            if (cfRunLoopGetCurrent == null || cfRunLoopSourceCreate == null || cfRunLoopRunInMode == null || defaultMode == 0)
                return;

            using (MacObjC.Pool())
            {
                nint ns = MacObjC.Send(MacObjC.Class("NSRunLoop"), MacObjC.Sel("currentRunLoop"));
                loop = cfRetain(cfRunLoopGetCurrent());

                var context = new SourceContext
                {
                    Info = GCHandle.ToIntPtr(self),
                    Perform = (nint)(delegate* unmanaged[Cdecl]<nint, void>)&Perform
                };
                src = cfRunLoopSourceCreate(0, 0, &context);
                if (src == 0)
                    return;

                cfRunLoopAddSource(loop, src, commonModes != 0 ? commonModes : defaultMode);
                Volatile.Write(ref nsRunLoop, ns);
                Volatile.Write(ref cfRunLoop, loop);
                Volatile.Write(ref source, src);
            }

            ready.Set();
            while (Volatile.Read(ref disposed) == 0)
            {
                using var pool = MacObjC.Pool();
                cfRunLoopRunInMode(defaultMode, TURN_SECONDS, 0);
            }
        }
        catch (Exception)
        {
            // Nothing may escape a thread of the platform's
        }
        finally
        {
            Volatile.Write(ref source, 0);
            Volatile.Write(ref nsRunLoop, 0);
            Volatile.Write(ref cfRunLoop, 0);
            ready.Set();
            try
            {
                if (src != 0)
                {
                    cfRunLoopSourceInvalidate(src);
                    cfRelease(src);
                }

                if (loop != 0)
                    cfRelease(loop);
            }
            catch (Exception)
            {
            }

            self.Free();
        }
    }

    private void Drain()
    {
        while (pending.TryDequeue(out Action? work))
        {
            try
            {
                using var pool = MacObjC.Pool();
                work();
            }
            catch (Exception)
            {
                // One piece of work failing doesn't stop the loop
            }
        }

        if (Volatile.Read(ref disposed) != 0)
            cfRunLoopStop(cfRunLoopGetCurrent());
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Perform(nint info)
    {
        try
        {
            if (GCHandle.FromIntPtr(info).Target is MacRunLoopThread owner)
                owner.Drain();
        }
        catch (Exception)
        {
            // Never across the native boundary
        }
    }

    /// <summary>Stops the loop and waits up to two seconds for its thread to end. Work posted and not yet run is dropped.</summary>
    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        Signal();
        if (thread.IsAlive && !ReferenceEquals(Thread.CurrentThread, thread))
            thread.Join(millisecondsTimeout: 2000);
    }

    private static void EnsureLoaded()
    {
        if (Interlocked.Exchange(ref cfLoaded, 1) != 0 || !OperatingSystem.IsMacOS())
            return;

        if (!NativeLibrary.TryLoad(CoreFoundationPath, out nint cf))
            return;

        cfRunLoopGetCurrent = (delegate* unmanaged[Cdecl]<nint>)Export(cf, "CFRunLoopGetCurrent");
        cfRetain = (delegate* unmanaged[Cdecl]<nint, nint>)Export(cf, "CFRetain");
        cfRelease = (delegate* unmanaged[Cdecl]<nint, void>)Export(cf, "CFRelease");
        cfRunLoopStop = (delegate* unmanaged[Cdecl]<nint, void>)Export(cf, "CFRunLoopStop");
        cfRunLoopWakeUp = (delegate* unmanaged[Cdecl]<nint, void>)Export(cf, "CFRunLoopWakeUp");
        cfRunLoopRunInMode = (delegate* unmanaged[Cdecl]<nint, double, byte, int>)Export(cf, "CFRunLoopRunInMode");
        cfRunLoopSourceCreate = (delegate* unmanaged[Cdecl]<nint, nint, SourceContext*, nint>)Export(cf, "CFRunLoopSourceCreate");
        cfRunLoopAddSource = (delegate* unmanaged[Cdecl]<nint, nint, nint, void>)Export(cf, "CFRunLoopAddSource");
        cfRunLoopSourceSignal = (delegate* unmanaged[Cdecl]<nint, void>)Export(cf, "CFRunLoopSourceSignal");
        cfRunLoopSourceInvalidate = (delegate* unmanaged[Cdecl]<nint, void>)Export(cf, "CFRunLoopSourceInvalidate");

        // The modes are global CFStringRef variables, so the export is the address of the pointer
        nint defaultSymbol = Export(cf, "kCFRunLoopDefaultMode");
        nint commonSymbol = Export(cf, "kCFRunLoopCommonModes");
        defaultMode = defaultSymbol != 0 ? *(nint*)defaultSymbol : 0;
        commonModes = commonSymbol != 0 ? *(nint*)commonSymbol : 0;
    }

    private static nint Export(nint library, string name) => NativeLibrary.TryGetExport(library, name, out nint address) ? address : 0;

    /// <summary>CoreFoundation's <c>CFRunLoopSourceContext</c>, version 0: a source signalled by hand.</summary>
    [StructLayout(LayoutKind.Sequential)]
    private struct SourceContext
    {
        public nint Version;
        public nint Info;
        public nint Retain;
        public nint Release;
        public nint CopyDescription;
        public nint Equal;
        public nint Hash;
        public nint Schedule;
        public nint Cancel;
        public nint Perform;
    }
}
