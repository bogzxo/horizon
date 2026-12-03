using System.Buffers.Binary;
using System.Runtime.InteropServices;

using Horizon.Graphics;
using Horizon.Logging;

namespace Horizon.Rendering.Text;

/// <summary>The desktop emoji face, read only when a UI font is missing a symbol.</summary>
internal sealed class SystemEmojiFont
{
    private const int RasterSize = 64;
    private readonly byte[]? bytes;
    private readonly GlyphOutlines? outlines;

    internal readonly record struct Bitmap(ImagePixels Image, bool Colored);

    internal static SystemEmojiFont? LoadDefault()
    {
        OSPlatform platform = OperatingSystem.IsMacOS() ? OSPlatform.OSX
            : OperatingSystem.IsWindows() ? OSPlatform.Windows
            : OperatingSystem.IsLinux() ? OSPlatform.Linux
            : default;
        string? path = Find(platform, File.Exists,
            Environment.GetFolderPath(Environment.SpecialFolder.Fonts),
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData));
        if (path is null)
            return null;

        try
        {
            byte[] font = File.ReadAllBytes(path);
            return platform == OSPlatform.Windows
                ? new SystemEmojiFont(GlyphOutlines.FromBytes(font))
                : new SystemEmojiFont(font);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or InvalidDataException)
        {
            Log.Warning($"[SystemEmojiFont] Could not read '{path}': {e.Message}");
            return null;
        }
    }

    internal static string? Find(OSPlatform platform, Func<string, bool> exists, string windowsFonts, string userData)
    {
        if (platform == OSPlatform.OSX)
        {
            const string apple = "/System/Library/Fonts/Apple Color Emoji.ttc";
            return exists(apple) ? apple : null;
        }

        if (platform == OSPlatform.Windows && windowsFonts.Length > 0)
        {
            string segoe = Path.Combine(windowsFonts, "seguiemj.ttf");
            return exists(segoe) ? segoe : null;
        }

        if (platform != OSPlatform.Linux)
            return null;

        const string noto = "NotoColorEmoji.ttf";
        if (userData.Length > 0)
        {
            string userFont = Path.Combine(userData, "fonts", noto);
            if (exists(userFont))
                return userFont;
        }

        string[] directories = [
            "/usr/local/share/fonts",
            "/usr/share/fonts/truetype/noto",
            "/usr/share/fonts/google-noto-emoji",
            "/usr/share/fonts/noto",
            "/usr/share/fonts/noto-emoji",
            "/usr/share/fonts/noto-color-emoji"
        ];
        foreach (string directory in directories)
        {
            string path = Path.Combine(directory, noto);
            if (exists(path))
                return path;
        }

        return null;
    }

    internal SystemEmojiFont(byte[] bytes) => this.bytes = bytes;

    private SystemEmojiFont(GlyphOutlines? outlines) => this.outlines = outlines;

    internal Bitmap? Read(int codepoint)
    {
        try
        {
            if (bytes is not null)
            {
                int glyph = GlyphOf(Table(bytes, "cmap"u8).Span, codepoint);
                if (glyph == 0 || glyph >= U16(Table(bytes, "maxp"u8).Span, 4))
                    return null;

                ReadOnlyMemory<byte> bitmap = ReadSbix(Table(bytes, "sbix"u8), glyph);
                if (bitmap.IsEmpty)
                    bitmap = ReadCbdt(Table(bytes, "CBLC"u8).Span, Table(bytes, "CBDT"u8), glyph);
                if (bitmap.IsEmpty)
                    return null;

                // Embedded PNGs are decoded by the same RGBA path as other UI images.
                if (!MemoryMarshal.TryGetArray(bitmap, out ArraySegment<byte> segment))
                    return null;
                using var stream = new MemoryStream(segment.Array!, segment.Offset, segment.Count, writable: false);
                return new Bitmap(ImageFile.Load(stream), Colored: true);
            }

            if (outlines is null)
                return null;

            byte[] coverage = [];
            lock (outlines)
            {
                if (!outlines.Rasterize(codepoint, RasterSize, 0, 0, 0, false, ref coverage, out GlyphBox box) || box.IsEmpty)
                    return null;

                byte[] rgba = new byte[box.Width * box.Height * 4];
                for (int pixel = 0; pixel < rgba.Length; pixel += 4)
                {
                    rgba[pixel] = rgba[pixel + 1] = rgba[pixel + 2] = 255;
                    rgba[pixel + 3] = coverage[pixel / 4];
                }
                return new Bitmap(new ImagePixels(box.Width, box.Height, rgba), Colored: false);
            }
        }
        catch (Exception e) when (e is ArgumentOutOfRangeException or IndexOutOfRangeException
            or OverflowException or InvalidDataException or InvalidOperationException)
        {
            return null;
        }
    }

    private static ReadOnlyMemory<byte> Table(byte[] font, ReadOnlySpan<byte> tag)
    {
        if (!GlyphOutlines.TryGetFontOffset(font, 0, out int face))
            return default;

        int count = U16(font, face + 4);
        for (int record = face + 12, i = 0; i < count; i++, record += 16)
        {
            if (font.AsSpan(record, 4).SequenceEqual(tag))
                return font.AsMemory(Offset(font, record + 8), Offset(font, record + 12));
        }

        return default;
    }

    // Both bitmap fonts use a full Unicode cmap (format 12), with groups sorted by their first codepoint.
    private static int GlyphOf(ReadOnlySpan<byte> cmap, int codepoint)
    {
        int count = U16(cmap, 2);
        for (int i = 0; i < count; i++)
        {
            int start = Offset(cmap, 8 + i * 8);
            if (U16(cmap, start) != 12)
                continue;

            ReadOnlySpan<byte> subtable = cmap.Slice(start, Offset(cmap, start + 4));
            int low = 0, high = Offset(subtable, 12) - 1;
            while (low <= high)
            {
                int middle = low + (high - low) / 2;
                int at = checked(16 + middle * 12);
                int first = Offset(subtable, at);
                if (codepoint < first)
                    high = middle - 1;
                else if (codepoint > Offset(subtable, at + 4))
                    low = middle + 1;
                else
                    return checked(Offset(subtable, at + 8) + codepoint - first);
            }
        }

        return 0;
    }

    // An Apple bitmap strike has a table of glyph offsets. A 'dupe' points to another glyph in that strike.
    private static ReadOnlyMemory<byte> ReadSbix(ReadOnlyMemory<byte> sbix, int glyph)
    {
        if (sbix.IsEmpty)
            return default;

        ReadOnlyMemory<byte> best = default;
        int distance = int.MaxValue;
        int count = Offset(sbix.Span, 4);
        for (int i = 0; i < count; i++)
        {
            int start = Offset(sbix.Span, checked(8 + i * 4));
            int end = i + 1 < count ? Offset(sbix.Span, 12 + i * 4) : sbix.Length;
            ReadOnlyMemory<byte> strike = sbix.Slice(start, end - start);
            int away = Math.Abs(U16(strike.Span, 0) - RasterSize);
            if (away >= distance)
                continue;

            int id = glyph;
            for (int depth = 0; depth < 8; depth++)
            {
                int at = 4 + id * 4;
                int from = Offset(strike.Span, at), to = Offset(strike.Span, at + 4);
                if (to - from < 8)
                    break;

                ReadOnlyMemory<byte> item = strike.Slice(from, to - from);
                ReadOnlySpan<byte> type = item.Span.Slice(4, 4);
                if (type.SequenceEqual("png "u8) || type.SequenceEqual("jpg "u8))
                {
                    best = item[8..];
                    distance = away;
                    break;
                }
                if (!type.SequenceEqual("dupe"u8))
                    break;

                id = U16(item.Span, 8);
            }
        }

        return best;
    }

    // Noto Color Emoji uses CBLC's consecutive offsets (index format 1) and CBDT's PNGs with small metrics (format 17).
    private static ReadOnlyMemory<byte> ReadCbdt(ReadOnlySpan<byte> cblc, ReadOnlyMemory<byte> cbdt, int glyph)
    {
        if (cblc.IsEmpty || cbdt.IsEmpty)
            return default;

        ReadOnlyMemory<byte> best = default;
        int distance = int.MaxValue;
        int count = Offset(cblc, 4);
        for (int strike = 0; strike < count; strike++)
        {
            int at = checked(8 + strike * 48);
            int away = Math.Abs(cblc[at + 45] - RasterSize);
            if (away >= distance || glyph < U16(cblc, at + 40) || glyph > U16(cblc, at + 42))
                continue;

            int index = Offset(cblc, at), ranges = Offset(cblc, at + 8);
            for (int range = 0; range < ranges; range++)
            {
                int entry = checked(index + range * 8);
                int first = U16(cblc, entry), last = U16(cblc, entry + 2);
                if (glyph < first || glyph > last)
                    continue;

                int table = checked(index + Offset(cblc, entry + 4));
                int offsets = U16(cblc, table);
                int metrics = U16(cblc, table + 2) switch { 17 => 5, 18 => 8, _ => 0 };
                if (offsets is not (1 or 3) || metrics == 0)
                    break;

                int data = Offset(cblc, table + 4);
                int entrySize = offsets == 1 ? 4 : 2;
                int from = checked(table + 8 + (glyph - first) * entrySize);
                int start = offsets == 1 ? Offset(cblc, from) : U16(cblc, from);
                int end = offsets == 1 ? Offset(cblc, from + 4) : U16(cblc, from + 2);
                if (end - start < metrics + 4)
                    break;

                ReadOnlyMemory<byte> item = cbdt.Slice(checked(data + start), end - start);
                best = item.Slice(metrics + 4, Offset(item.Span, metrics));
                distance = away;
                break;
            }
        }

        return best;
    }

    private static int U16(ReadOnlySpan<byte> data, int at) => BinaryPrimitives.ReadUInt16BigEndian(data[at..]);

    private static int Offset(ReadOnlySpan<byte> data, int at) => checked((int)BinaryPrimitives.ReadUInt32BigEndian(data[at..]));
}
