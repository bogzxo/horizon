using Horizon.Content;
namespace Horizon.Graphics;

/// <summary>A picture as its pixels, four bytes a pixel (red, green, blue, alpha), the top row first.</summary>
public readonly record struct ImagePixels(int Width, int Height, byte[] Pixels);

/// <summary>A picture as linear-light floating-point pixels, four floats a pixel (red, green, blue, alpha), the top row first.</summary>
public sealed record ImagePixelsFloat(int Width, int Height, float[] Rgba);

/// <summary>
/// Pictures read off the disk and written back, PNG, JPEG, BMP, TGA, GIF (its first frame), PSD, HDR and EXR in, PNG out.
/// It's stb_image and stb_image_write in C# (StbImageSharp and StbImageWriteSharp, public domain, no unmanaged memory
/// pooled behind our back and nothing a native exe can't have) plus a managed scanline OpenEXR reader.
/// </summary>
public static class ImageFile
{
    /// <summary>Returns true when <paramref name="path"/> has a high-dynamic-range image extension (<c>.hdr</c> or <c>.exr</c>).</summary>
    public static bool IsHdrPath(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
            return false;

        string ext = Path.GetExtension(path);
        return ext.Equals(".hdr", StringComparison.OrdinalIgnoreCase) ||
               ext.Equals(".exr", StringComparison.OrdinalIgnoreCase);
    }

    /// <summary>A picture's pixels, whatever it was saved as. Tone-maps <c>.hdr</c>/<c>.exr</c> assets to 8-bit sRGB RGBA.</summary>
    public static ImagePixels Load(string path)
    {
        using Stream stream = ContentFiles.OpenRead(path);
        return Load(stream);
    }

    /// <summary>A picture's pixels out of a file of whichever content source found it.</summary>
    public static ImagePixels Load(in FoundContent file)
    {
        using Stream stream = file.OpenRead();
        return Load(stream);
    }

    /// <summary>A picture's pixels out of a stream. One that can't seek (a packed file) is read whole first, stb skips about.</summary>
    public static ImagePixels Load(Stream stream)
    {
        if (!stream.CanSeek)
        {
            using var copy = new MemoryStream();
            stream.CopyTo(copy);
            copy.Position = 0;
            return Load(copy);
        }

        long start = stream.Position;
        Span<byte> header = stackalloc byte[10];
        int headerRead = stream.Read(header);
        stream.Position = start;

        if (headerRead >= 4 && OpenExrReader.HasMagic(header[..headerRead]))
            return ToneMapToRgba8(OpenExrReader.Read(stream));

        if (HasRadianceHdrMagic(header[..headerRead]))
            return ToneMapToRgba8(LoadFloat(stream, ".hdr"));

        var read = StbImageSharp.ImageResult.FromStream(stream, StbImageSharp.ColorComponents.RedGreenBlueAlpha);
        return new ImagePixels(read.Width, read.Height, read.Data);
    }

    /// <summary>Loads an HDR (<c>.hdr</c>, <c>.exr</c>) or standard image as linear-light <c>RGBA32F</c> pixels.</summary>
    public static ImagePixelsFloat LoadFloat(string path)
    {
        using Stream stream = ContentFiles.OpenRead(path);
        return LoadFloat(stream, Path.GetExtension(path));
    }

    /// <summary>Loads an HDR (<c>.hdr</c>, <c>.exr</c>) or standard image from a content entry as linear-light <c>RGBA32F</c> pixels.</summary>
    public static ImagePixelsFloat LoadFloat(in FoundContent file)
    {
        using Stream stream = file.OpenRead();
        return LoadFloat(stream, Path.GetExtension(file.Key));
    }

    /// <summary>
    /// Loads a picture from <paramref name="stream"/> as linear-light <c>RGBA32F</c> pixels, dispatching <c>.exr</c>
    /// to <see cref="OpenExrReader"/> and <c>.hdr</c> (and other formats) to <see cref="StbImageSharp.ImageResultFloat"/>.
    /// </summary>
    public static ImagePixelsFloat LoadFloat(Stream stream, string ext)
    {
        ArgumentNullException.ThrowIfNull(stream);

        if (!stream.CanSeek)
        {
            using var copy = new MemoryStream();
            stream.CopyTo(copy);
            copy.Position = 0;
            return LoadFloat(copy, ext);
        }

        string normalized = (ext ?? string.Empty).Trim().ToLowerInvariant();
        if (normalized.Length > 0 && normalized[0] != '.')
            normalized = "." + normalized;

        long start = stream.Position;
        Span<byte> header = stackalloc byte[4];
        int headerRead = stream.Read(header);
        stream.Position = start;

        if (normalized == ".exr" || (normalized.Length == 0 && OpenExrReader.HasMagic(header[..headerRead])))
            return OpenExrReader.Read(stream);

        var read = StbImageSharp.ImageResultFloat.FromStream(stream, StbImageSharp.ColorComponents.RedGreenBlueAlpha);
        return new ImagePixelsFloat(read.Width, read.Height, read.Data);
    }

    /// <summary>Reinhard tone-maps linear-light <c>RGBA32F</c> pixels into sRGB <c>RGBA8</c> pixels.</summary>
    internal static ImagePixels ToneMapToRgba8(ImagePixelsFloat hdr)
    {
        float[] src = hdr.Rgba;
        var dst = new byte[hdr.Width * hdr.Height * 4];
        int pixels = hdr.Width * hdr.Height;
        for (int i = 0; i < pixels; i++)
        {
            int o = i * 4;
            dst[o] = ToneMapChannel(src[o]);
            dst[o + 1] = ToneMapChannel(src[o + 1]);
            dst[o + 2] = ToneMapChannel(src[o + 2]);
            float a = src[o + 3];
            dst[o + 3] = !float.IsFinite(a) || a <= 0.0f ? (byte)0 : a >= 1.0f ? (byte)255 : (byte)Math.Clamp((int)MathF.Round(a * 255.0f), 0, 255);
        }

        return new ImagePixels(hdr.Width, hdr.Height, dst);
    }

    private static byte ToneMapChannel(float linear)
    {
        if (!float.IsFinite(linear) || linear <= 0.0f) return 0;
        float mapped = linear / (1.0f + linear);
        return GraphicsDevice.LinearToSrgbByte(mapped);
    }

    private static bool HasRadianceHdrMagic(ReadOnlySpan<byte> header) =>
        (header.Length >= 10 &&
         header[0] == (byte)'#' && header[1] == (byte)'?' &&
         header[2] == (byte)'R' && header[3] == (byte)'A' && header[4] == (byte)'D' &&
         header[5] == (byte)'I' && header[6] == (byte)'A' && header[7] == (byte)'N' &&
         header[8] == (byte)'C' && header[9] == (byte)'E') ||
        (header.Length >= 6 &&
         header[0] == (byte)'#' && header[1] == (byte)'?' &&
         header[2] == (byte)'R' && header[3] == (byte)'G' && header[4] == (byte)'B' && header[5] == (byte)'E');

    /// <summary>
    /// Writes pixels as a PNG.
    /// </summary>
    /// <param name="bottomUp">Whether the pixels are the bottom row first (what comes back off the GPU), turned the right way up on the way.</param>
    public static void SavePng(string path, byte[] pixels, int width, int height, bool bottomUp = false)
    {
        byte[] written = pixels;
        if (bottomUp)
        {
            int row = width * 4;
            written = new byte[pixels.Length];
            for (int y = 0; y < height; y++)
                Buffer.BlockCopy(pixels, y * row, written, (height - 1 - y) * row, row);
        }

        using FileStream stream = File.Create(path);
        new StbImageWriteSharp.ImageWriter().WritePng(written, width, height, StbImageWriteSharp.ColorComponents.RedGreenBlueAlpha, stream);
    }

    /// <summary>Pixels (top row first) as the bytes of a PNG, for a picture that goes somewhere other than a file.</summary>
    public static byte[] EncodePng(byte[] pixels, int width, int height)
    {
        using var stream = new MemoryStream();
        new StbImageWriteSharp.ImageWriter().WritePng(pixels, width, height, StbImageWriteSharp.ColorComponents.RedGreenBlueAlpha, stream);
        return stream.ToArray();
    }
}
