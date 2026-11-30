using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("macos")]
internal sealed class MacActivity : IPlatformActivity
{
    // NSActivityUserInitiated includes idle system sleep prevention. The display may still sleep.
    private const ulong UserInitiated = 0x00FFFFFF;

    public IDisposable Hold(string reason)
    {
        using var pool = MacObjC.Pool();
        nint info = MacObjC.Send(MacObjC.Class("NSProcessInfo"), MacObjC.Sel("processInfo"));
        nint begin = MacObjC.Sel("beginActivityWithOptions:reason:");
        nint token = MacObjC.RespondsTo(info, begin)
            ? MacObjC.Retain(MacObjC.Send(info, begin, UserInitiated,
                MacObjC.NSString(string.IsNullOrWhiteSpace(reason) ? "Horizon background work" : reason)))
            : 0;
        return new Lease(token);
    }

    // The shared end helper ends the assertion and releases the retained token.
    private sealed class Lease(nint token) : IDisposable
    {
        private nint token = token;

        public void Dispose() => MacPower.EndBackgroundActivity(Interlocked.Exchange(ref token, 0));
    }
}
