using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

internal static unsafe class MacClipboard
{
    internal const string PngType = "public.png";
    internal const string TiffType = "public.tiff";
    private const string LegacyFilesType = "NSFilenamesPboardType";
    private const nuint BitmapPng = 4;

    internal static string? PictureType(IEnumerable<string> types)
    {
        bool tiff = false;
        foreach (string type in types)
        {
            if (type == PngType)
                return PngType;
            tiff |= type == TiffType;
        }
        return tiff ? TiffType : null;
    }

    [SupportedOSPlatform("macos")]
    private static nint Pasteboard => MacObjC.Send(MacObjC.Class("NSPasteboard"), MacObjC.Sel("generalPasteboard"));

    [SupportedOSPlatform("macos")]
    internal static long? ChangeCount()
    {
        using var pool = MacObjC.Pool();
        nint board = Pasteboard;
        return board == 0 ? null : (long)MacObjC.SendInt(board, MacObjC.Sel("changeCount"));
    }

    [SupportedOSPlatform("macos")]
    internal static byte[]? ReadPicture()
    {
        using var pool = MacObjC.Pool();
        nint board = Pasteboard;
        string? type = PictureType(ReadStrings(MacObjC.Send(board, MacObjC.Sel("types"))));
        if (type is null)
            return null;

        nint data = MacObjC.Send(board, MacObjC.Sel("dataForType:"), MacObjC.NSString(type));
        if (type == TiffType && data != 0)
        {
            nint bitmap = MacObjC.Send(MacObjC.Class("NSBitmapImageRep"), MacObjC.Sel("imageRepWithData:"), data);
            nint properties = MacObjC.Send(MacObjC.Class("NSDictionary"), MacObjC.Sel("dictionary"));
            data = MacObjC.Send(bitmap, MacObjC.Sel("representationUsingType:properties:"), (nint)BitmapPng, properties);
        }

        nuint length = MacObjC.SendUInt(data, MacObjC.Sel("length"));
        nint bytes = MacObjC.Send(data, MacObjC.Sel("bytes"));
        if (length is 0 or > int.MaxValue || bytes == 0)
            return null;
        var png = new byte[(int)length];
        Marshal.Copy(bytes, png, 0, png.Length);
        return png;
    }

    [SupportedOSPlatform("macos")]
    internal static void WritePicture(ReadOnlyMemory<byte> png)
    {
        using var pool = MacObjC.Pool();
        nint board = Pasteboard;
        fixed (byte* bytes = png.Span)
        {
            nint data = MacObjC.Send(MacObjC.Class("NSData"), MacObjC.Sel("dataWithBytes:length:"), (nint)bytes, png.Length);
            nint type = MacObjC.NSString(PngType);
            if (board == 0 || data == 0)
                throw new InvalidOperationException("Could not prepare the pasteboard PNG.");
            MacObjC.SendInt(board, MacObjC.Sel("clearContents"));
            if (SendBool(board, MacObjC.Sel("setData:forType:"), data, type) == 0)
                throw new InvalidOperationException("The pasteboard rejected the PNG.");
        }
    }

    [SupportedOSPlatform("macos")]
    internal static IReadOnlyList<string> ReadFiles()
    {
        using var pool = MacObjC.Pool();
        nint board = Pasteboard;
        nint classes = MacObjC.Send(MacObjC.Class("NSArray"), MacObjC.Sel("arrayWithObject:"), MacObjC.Class("NSURL"));
        nint urls = MacObjC.Send(board, MacObjC.Sel("readObjectsForClasses:options:"), classes, 0);
        var paths = new List<string>();
        nuint count = MacObjC.SendUInt(urls, MacObjC.Sel("count"));
        for (nuint i = 0; i < count; i++)
        {
            nint url = MacObjC.Send(urls, MacObjC.Sel("objectAtIndex:"), i);
            if (MacObjC.SendBool(url, MacObjC.Sel("isFileURL")) &&
                MacObjC.ToManaged(MacObjC.Send(url, MacObjC.Sel("path"))) is { Length: > 0 } path)
                paths.Add(path);
        }

        // Older pasteboard writers can still supply the legacy list of paths.
        return paths.Count > 0 ? paths
            : ReadStrings(MacObjC.Send(board, MacObjC.Sel("propertyListForType:"), MacObjC.NSString(LegacyFilesType)));
    }

    [SupportedOSPlatform("macos")]
    private static List<string> ReadStrings(nint values)
    {
        if (values == 0 || !MacObjC.SendBool(values, MacObjC.Sel("isKindOfClass:"), MacObjC.Class("NSArray")))
            return [];

        var result = new List<string>();
        nint stringClass = MacObjC.Class("NSString");
        nuint count = MacObjC.SendUInt(values, MacObjC.Sel("count"));
        for (nuint i = 0; i < count; i++)
        {
            nint value = MacObjC.Send(values, MacObjC.Sel("objectAtIndex:"), i);
            if (MacObjC.SendBool(value, MacObjC.Sel("isKindOfClass:"), stringClass) &&
                MacObjC.ToManaged(value) is { Length: > 0 } text)
                result.Add(text);
        }
        return result;
    }

    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    private static extern byte SendBool(nint receiver, nint selector, nint first, nint second);
}
