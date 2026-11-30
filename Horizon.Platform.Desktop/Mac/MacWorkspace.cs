using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("macos")]
internal static class MacWorkspace
{
    internal static bool Reveal(IReadOnlyList<string> paths)
    {
        using var pool = MacObjC.Pool();
        nint workspace = MacObjC.Send(MacObjC.Class("NSWorkspace"), MacObjC.Sel("sharedWorkspace"));
        nint reveal = MacObjC.Sel("activateFileViewerSelectingURLs:");
        if (paths.Count == 0 || !MacObjC.RespondsTo(workspace, reveal))
            return false;

        nint urls = MacObjC.Send(MacObjC.Class("NSMutableArray"), MacObjC.Sel("arrayWithCapacity:"), (nuint)paths.Count);
        foreach (string path in paths)
        {
            nint url = FileUrl(path);
            if (url != 0)
                MacObjC.SendVoid(urls, MacObjC.Sel("addObject:"), url);
        }

        if (MacObjC.SendUInt(urls, MacObjC.Sel("count")) == 0)
            return false;

        MacObjC.SendVoid(workspace, reveal, urls);
        return true;
    }

    internal static nint FileUrl(string path) =>
        MacObjC.Send(MacObjC.Class("NSURL"), MacObjC.Sel("fileURLWithPath:"), MacObjC.NSString(path));
}
