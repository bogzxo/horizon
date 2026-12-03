using Horizon.Input;

namespace Horizon.Platform.Desktop;

internal static partial class MacServices
{
    static partial void InstallClipboard(DesktopWindow window)
    {
        ClipboardPicture.Reader = () => window.TryInvokeMacService(MacClipboard.ReadPicture, out byte[]? png) ? png : null;
        ClipboardPicture.Writer = png =>
        {
            if (!window.TryInvokeMacService(() => { MacClipboard.WritePicture(png); return true; }, out _))
                throw new TimeoutException("The main thread did not write the pasteboard.");
        };
        ClipboardPicture.Files = () => window.TryInvokeMacService(MacClipboard.ReadFiles, out IReadOnlyList<string>? paths)
            ? paths ?? [] : [];
    }

    static partial void DisposeClipboard()
    {
        ClipboardPicture.Reader = null;
        ClipboardPicture.Writer = null;
        ClipboardPicture.Files = null;
    }
}

public sealed partial class DesktopWindow
{
    internal bool TryInvokeMacService<T>(Func<T> work, out T? result) => host.TryInvoke(work, 500, out result);
}
