using System.Runtime.InteropServices;

using Horizon.Graphics;

namespace Horizon.Rendering.Text;

internal static unsafe partial class MacEmojiRasterizer
{
    private const string CoreFoundation = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";
    private const string CoreGraphics = "/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics";
    private const string CoreText = "/System/Library/Frameworks/CoreText.framework/CoreText";
    private const uint ColorGlyphs = 1u << 13;
    private const uint PremultipliedLast = 1;

    private static readonly Lazy<nint> fontAttribute = new(() =>
        NativeLibrary.TryLoad(CoreText, out nint library) && NativeLibrary.TryGetExport(library, "kCTFontAttributeName", out nint address)
            ? Marshal.ReadIntPtr(address) : 0);

    internal static ImagePixels? Read(string cluster, int size)
    {
        if (!OperatingSystem.IsMacOS() || fontAttribute.Value == 0)
            return null;

        nint text = 0, name = 0, font = 0, attributed = 0, line = 0, colors = 0;
        try
        {
            text = CfString(cluster);
            name = CfString("Apple Color Emoji");
            if (text == 0 || name == 0 || (font = CTFontCreateWithName(name, size, 0)) == 0
                || (attributed = CFAttributedStringCreateMutable(0, 0)) == 0)
                return null;

            CFAttributedStringReplaceString(attributed, default, text);
            CFAttributedStringSetAttribute(attributed, new Range(0, cluster.Length), fontAttribute.Value, font);
            line = CTLineCreateWithAttributedString(attributed);
            if (line == 0 || CTLineGetGlyphCount(line) != 1)
                return null;

            nint runs = CTLineGetGlyphRuns(line);
            if (runs == 0 || CFArrayGetCount(runs) != 1)
                return null;

            nint run = CFArrayGetValueAtIndex(runs, 0);
            nint runFont = CFDictionaryGetValue(CTRunGetAttributes(run), fontAttribute.Value);
            if (runFont == 0 || (CTFontGetSymbolicTraits(runFont) & ColorGlyphs) == 0)
                return null;
            CTRunGetGlyphs(run, new Range(0, 1), out ushort glyph);
            if (glyph == 0)
                return null;

            int side = size * 2;
            byte[] premultiplied = new byte[side * side * 4];
            colors = CGColorSpaceCreateDeviceRGB();
            if (colors == 0)
                return null;
            fixed (byte* pixels = premultiplied)
            {
                nint context = CGBitmapContextCreate(pixels, (nuint)side, (nuint)side, 8, (nuint)(side * 4), colors, PremultipliedLast);
                if (context == 0)
                    return null;

                try
                {
                    double advance = CTLineGetTypographicBounds(line, 0, 0, 0);
                    CGContextSetTextPosition(context, (side - advance) * 0.5, size * 0.6);
                    CTLineDraw(line, context);
                }
                finally
                {
                    CGContextRelease(context);
                }
            }

            return Crop(premultiplied, side);
        }
        catch (Exception error) when (error is EntryPointNotFoundException or DllNotFoundException)
        {
            return null;
        }
        finally
        {
            if (colors != 0) CGColorSpaceRelease(colors);
            if (line != 0) CFRelease(line);
            if (attributed != 0) CFRelease(attributed);
            if (font != 0) CFRelease(font);
            if (name != 0) CFRelease(name);
            if (text != 0) CFRelease(text);
        }
    }

    private static nint CfString(string text)
    {
        fixed (char* characters = text)
            return CFStringCreateWithCharacters(0, characters, text.Length);
    }

    // Quartz stores premultiplied RGBA. The sprite atlas takes straight RGBA, tightly cropped to the ink.
    internal static ImagePixels? Crop(ReadOnlySpan<byte> pixels, int side)
    {
        int left = side, top = side, right = 0, bottom = 0;
        for (int y = 0; y < side; y++)
        for (int x = 0; x < side; x++)
        {
            if (pixels[(y * side + x) * 4 + 3] == 0)
                continue;
            left = Math.Min(left, x);
            top = Math.Min(top, y);
            right = Math.Max(right, x + 1);
            bottom = Math.Max(bottom, y + 1);
        }

        if (left >= right || top >= bottom)
            return null;

        int width = right - left, height = bottom - top;
        byte[] rgba = new byte[width * height * 4];
        for (int y = 0; y < height; y++)
        for (int x = 0; x < width; x++)
        {
            int from = ((top + y) * side + left + x) * 4, to = (y * width + x) * 4;
            int alpha = pixels[from + 3];
            if (alpha == 0)
                continue;
            for (int channel = 0; channel < 3; channel++)
                rgba[to + channel] = (byte)Math.Min(255, (pixels[from + channel] * 255 + alpha / 2) / alpha);
            rgba[to + 3] = (byte)alpha;
        }
        return new ImagePixels(width, height, rgba);
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct Range(nint Location, nint Length);

    [LibraryImport(CoreFoundation)] private static partial nint CFStringCreateWithCharacters(nint allocator, char* units, nint count);
    [LibraryImport(CoreFoundation)] private static partial nint CFAttributedStringCreateMutable(nint allocator, nint maxLength);
    [LibraryImport(CoreFoundation)] private static partial void CFAttributedStringReplaceString(nint text, Range range, nint replacement);
    [LibraryImport(CoreFoundation)] private static partial void CFAttributedStringSetAttribute(nint text, Range range, nint name, nint value);
    [LibraryImport(CoreFoundation)] private static partial nint CFArrayGetCount(nint array);
    [LibraryImport(CoreFoundation)] private static partial nint CFArrayGetValueAtIndex(nint array, nint index);
    [LibraryImport(CoreFoundation)] private static partial nint CFDictionaryGetValue(nint dictionary, nint key);
    [LibraryImport(CoreFoundation)] private static partial void CFRelease(nint value);
    [LibraryImport(CoreText)] private static partial nint CTFontCreateWithName(nint name, double size, nint matrix);
    [LibraryImport(CoreText)] private static partial uint CTFontGetSymbolicTraits(nint font);
    [LibraryImport(CoreText)] private static partial nint CTLineCreateWithAttributedString(nint text);
    [LibraryImport(CoreText)] private static partial nint CTLineGetGlyphCount(nint line);
    [LibraryImport(CoreText)] private static partial nint CTLineGetGlyphRuns(nint line);
    [LibraryImport(CoreText)] private static partial double CTLineGetTypographicBounds(nint line, nint ascent, nint descent, nint leading);
    [LibraryImport(CoreText)] private static partial nint CTRunGetAttributes(nint run);
    [LibraryImport(CoreText)] private static partial void CTRunGetGlyphs(nint run, Range range, out ushort glyph);
    [LibraryImport(CoreText)] private static partial void CTLineDraw(nint line, nint context);
    [LibraryImport(CoreGraphics)] private static partial nint CGColorSpaceCreateDeviceRGB();
    [LibraryImport(CoreGraphics)] private static partial void CGColorSpaceRelease(nint colors);
    [LibraryImport(CoreGraphics)] private static partial nint CGBitmapContextCreate(byte* data, nuint width, nuint height, nuint bits, nuint rowBytes, nint colors, uint bitmapInfo);
    [LibraryImport(CoreGraphics)] private static partial void CGContextSetTextPosition(nint context, double x, double y);
    [LibraryImport(CoreGraphics)] private static partial void CGContextRelease(nint context);
}
