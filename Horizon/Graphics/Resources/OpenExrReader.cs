using System.Buffers.Binary;
using System.IO.Compression;
using System.Text;

namespace Horizon.Graphics;

/// <summary>
/// Managed OpenEXR scanline image reader supporting single-part scanline files with <c>NONE (0)</c>, <c>RLE (1)</c>,
/// <c>ZIPS (2)</c>, and <c>ZIP (3)</c> compression, <c>HALF (1)</c>, <c>FLOAT (2)</c>, and <c>UINT (0)</c> pixel types,
/// and <c>R</c>/<c>G</c>/<c>B</c>/<c>A</c> (plus luminance <c>Y</c>) channels.
/// </summary>
public static class OpenExrReader
{
    internal const uint MAGIC = 0x01312F76u;

    private const uint FLAG_TILED = 0x200u;
    private const uint FLAG_NON_IMAGE = 0x800u;
    private const uint FLAG_MULTIPART = 0x1000u;

    private const int PIXEL_TYPE_UINT = 0;
    private const int PIXEL_TYPE_HALF = 1;
    private const int PIXEL_TYPE_FLOAT = 2;

    private const byte COMPRESSION_NONE = 0;
    private const byte COMPRESSION_RLE = 1;
    private const byte COMPRESSION_ZIPS = 2;
    private const byte COMPRESSION_ZIP = 3;

    private readonly record struct ChannelInfo(string Name, int PixelType, int BytesPerSample, int TargetSlot);

    /// <summary>Returns true when <paramref name="header"/> starts with the OpenEXR 4-byte magic (<c>0x01312F76</c>).</summary>
    public static bool HasMagic(ReadOnlySpan<byte> header) =>
        header.Length >= 4 && BinaryPrimitives.ReadUInt32LittleEndian(header) == MAGIC;

    /// <summary>Reads a single-part scanline OpenEXR image from <paramref name="stream"/> into linear-light <c>RGBA32F</c>.</summary>
    public static ImagePixelsFloat Read(Stream stream)
    {
        ArgumentNullException.ThrowIfNull(stream);

        if (!stream.CanSeek)
        {
            using var copy = new MemoryStream();
            stream.CopyTo(copy);
            copy.Position = 0;
            return Read(copy);
        }

        long baseOffset = stream.Position;
        using var reader = new BinaryReader(stream, Encoding.UTF8, leaveOpen: true);

        uint magic = reader.ReadUInt32();
        if (magic != MAGIC)
            throw new InvalidDataException($"Not an OpenEXR stream (expected magic 0x{MAGIC:X8}, found 0x{magic:X8}).");

        uint versionField = reader.ReadUInt32();
        uint version = versionField & 0xFFu;
        if (version != 2)
            throw new NotSupportedException($"Unsupported OpenEXR version {version}.");
        if ((versionField & FLAG_TILED) != 0)
            throw new NotSupportedException("Tiled OpenEXR images are not supported; only scanline EXR files are supported.");
        if ((versionField & FLAG_NON_IMAGE) != 0)
            throw new NotSupportedException("Deep OpenEXR images are not supported.");
        if ((versionField & FLAG_MULTIPART) != 0)
            throw new NotSupportedException("Multi-part OpenEXR images are not supported.");

        List<ChannelInfo>? channels = null;
        byte compression = COMPRESSION_NONE;
        bool hasCompression = false;
        bool hasDataWindow = false;
        int xMin = 0, yMin = 0, xMax = -1, yMax = -1;

        while (true)
        {
            string attrName = ReadNullTerminatedString(reader);
            if (attrName.Length == 0)
                break;

            string attrType = ReadNullTerminatedString(reader);
            int attrSize = reader.ReadInt32();
            if (attrSize < 0)
                throw new InvalidDataException($"Negative OpenEXR attribute size ({attrSize}) for '{attrName}'.");

            long attrEnd = stream.Position + attrSize;

            if (attrName == "channels" && attrType == "chlist")
            {
                channels = ReadChannels(reader, attrEnd);
            }
            else if (attrName == "compression" && attrType == "compression" && attrSize >= 1)
            {
                compression = reader.ReadByte();
                hasCompression = true;
            }
            else if (attrName == "dataWindow" && attrType == "box2i" && attrSize >= 16)
            {
                xMin = reader.ReadInt32();
                yMin = reader.ReadInt32();
                xMax = reader.ReadInt32();
                yMax = reader.ReadInt32();
                hasDataWindow = true;
            }
            else if (attrName == "lineOrder" && attrType == "lineOrder" && attrSize >= 1)
            {
                _ = reader.ReadByte();
            }

            stream.Position = attrEnd;
        }

        if (channels is null || channels.Count == 0)
            throw new InvalidDataException("OpenEXR header is missing the 'channels' attribute.");
        if (!hasDataWindow)
            throw new InvalidDataException("OpenEXR header is missing the 'dataWindow' attribute.");
        if (!hasCompression)
            compression = COMPRESSION_NONE;

        if (compression is not (COMPRESSION_NONE or COMPRESSION_RLE or COMPRESSION_ZIPS or COMPRESSION_ZIP))
            throw new NotSupportedException($"Unsupported OpenEXR compression mode {compression}.");

        long widthLong = (long)xMax - xMin + 1;
        long heightLong = (long)yMax - yMin + 1;
        if (widthLong <= 0 || heightLong <= 0 || widthLong > 65536 || heightLong > 65536)
            throw new InvalidDataException($"Invalid OpenEXR dataWindow dimensions ({widthLong}x{heightLong}).");

        int width = (int)widthLong;
        int height = (int)heightLong;

        int bytesPerPixelAllChannels = 0;
        bool hasRgb = false;
        foreach (ChannelInfo ch in channels)
        {
            bytesPerPixelAllChannels += ch.BytesPerSample;
            if (ch.TargetSlot is 0 or 1 or 2)
                hasRgb = true;
        }

        int linesPerBlock = compression == COMPRESSION_ZIP ? 16 : 1;
        int chunkCount = (height + linesPerBlock - 1) / linesPerBlock;
        var offsets = new ulong[chunkCount];
        for (int i = 0; i < chunkCount; i++)
            offsets[i] = reader.ReadUInt64();

        var rgba = new float[width * height * 4];
        for (int i = 3; i < rgba.Length; i += 4)
            rgba[i] = 1.0f;

        int bytesPerLine = checked(width * bytesPerPixelAllChannels);
        byte[] rawScratch = new byte[checked(linesPerBlock * bytesPerLine)];
        byte[] orderedScratch = new byte[rawScratch.Length];

        for (int c = 0; c < chunkCount; c++)
        {
            long targetPos = checked(baseOffset + (long)offsets[c]);
            stream.Position = targetPos;

            int blockY = reader.ReadInt32();
            int packedSize = reader.ReadInt32();
            if (packedSize < 0)
                throw new InvalidDataException($"Invalid OpenEXR chunk packed size ({packedSize}).");

            int startRow = blockY - yMin;
            if (startRow < 0 || startRow >= height)
                throw new InvalidDataException($"OpenEXR scanline y={blockY} is outside dataWindow [{yMin}..{yMax}].");

            int linesInBlock = Math.Min(linesPerBlock, height - startRow);
            int uncompressedSize = checked(linesInBlock * bytesPerLine);

            byte[] packed = reader.ReadBytes(packedSize);
            if (packed.Length != packedSize)
                throw new EndOfStreamException("Unexpected end of stream reading OpenEXR scanline chunk.");

            ReadOnlySpan<byte> scanlineData;
            if (compression == COMPRESSION_NONE || packedSize == uncompressedSize)
            {
                if (packedSize != uncompressedSize)
                    throw new InvalidDataException($"Uncompressed OpenEXR chunk size mismatch: got {packedSize}, expected {uncompressedSize}.");
                scanlineData = packed;
            }
            else if (compression == COMPRESSION_RLE)
            {
                Span<byte> raw = rawScratch.AsSpan(0, uncompressedSize);
                DecompressRle(packed, raw);
                Span<byte> ordered = orderedScratch.AsSpan(0, uncompressedSize);
                UndoPredictorAndDeinterleave(raw, ordered);
                scanlineData = ordered;
            }
            else
            {
                Span<byte> raw = rawScratch.AsSpan(0, uncompressedSize);
                DecompressZlib(packed, raw);
                Span<byte> ordered = orderedScratch.AsSpan(0, uncompressedSize);
                UndoPredictorAndDeinterleave(raw, ordered);
                scanlineData = ordered;
            }

            int cursor = 0;
            for (int ly = 0; ly < linesInBlock; ly++)
            {
                int row = startRow + ly;
                int rowPixelBase = row * width * 4;

                foreach (ChannelInfo ch in channels)
                {
                    int channelBytes = width * ch.BytesPerSample;
                    ReadOnlySpan<byte> chSpan = scanlineData.Slice(cursor, channelBytes);
                    cursor += channelBytes;

                    bool writeGrayscale = ch.TargetSlot == -2 && !hasRgb;
                    if (ch.TargetSlot < 0 && !writeGrayscale)
                        continue;

                    for (int x = 0; x < width; x++)
                    {
                        float sample = ReadSample(chSpan, x, ch.PixelType);
                        int dst = rowPixelBase + x * 4;
                        if (writeGrayscale)
                        {
                            rgba[dst] = sample;
                            rgba[dst + 1] = sample;
                            rgba[dst + 2] = sample;
                        }
                        else
                        {
                            rgba[dst + ch.TargetSlot] = sample;
                        }
                    }
                }
            }
        }

        return new ImagePixelsFloat(width, height, rgba);
    }

    private static List<ChannelInfo> ReadChannels(BinaryReader reader, long attrEnd)
    {
        var list = new List<ChannelInfo>();
        while (reader.BaseStream.Position < attrEnd)
        {
            string name = ReadNullTerminatedString(reader);
            if (name.Length == 0)
                break;

            int pixelType = reader.ReadInt32();
            _ = reader.ReadBytes(4); // pLinear + 3 reserved bytes
            int xSampling = reader.ReadInt32();
            int ySampling = reader.ReadInt32();

            if (xSampling != 1 || ySampling != 1)
                throw new NotSupportedException($"Subsampled OpenEXR channel '{name}' ({xSampling}x{ySampling}) is not supported.");

            int bytesPerSample = pixelType switch
            {
                PIXEL_TYPE_UINT => 4,
                PIXEL_TYPE_HALF => 2,
                PIXEL_TYPE_FLOAT => 4,
                _ => throw new NotSupportedException($"Unsupported OpenEXR pixel type {pixelType} on channel '{name}'.")
            };

            int slot = name switch
            {
                "R" or "r" => 0,
                "G" or "g" => 1,
                "B" or "b" => 2,
                "A" or "a" => 3,
                "Y" or "y" => -2,
                _ => -1
            };

            list.Add(new ChannelInfo(name, pixelType, bytesPerSample, slot));
        }

        return list;
    }

    private static float ReadSample(ReadOnlySpan<byte> channelSpan, int x, int pixelType) => pixelType switch
    {
        PIXEL_TYPE_HALF => (float)BitConverter.UInt16BitsToHalf(BinaryPrimitives.ReadUInt16LittleEndian(channelSpan.Slice(x * 2, 2))),
        PIXEL_TYPE_FLOAT => BinaryPrimitives.ReadSingleLittleEndian(channelSpan.Slice(x * 4, 4)),
        PIXEL_TYPE_UINT => BinaryPrimitives.ReadUInt32LittleEndian(channelSpan.Slice(x * 4, 4)),
        _ => 0.0f
    };

    private static string ReadNullTerminatedString(BinaryReader reader)
    {
        var bytes = new List<byte>(32);
        while (true)
        {
            byte b = reader.ReadByte();
            if (b == 0)
                break;
            bytes.Add(b);
            if (bytes.Count > 512)
                throw new InvalidDataException("Unterminated string in OpenEXR header.");
        }

        return bytes.Count == 0 ? string.Empty : Encoding.UTF8.GetString(bytes.ToArray());
    }

    private static void DecompressZlib(byte[] compressed, Span<byte> destination)
    {
        using var input = new MemoryStream(compressed, writable: false);
        using var zlib = new ZLibStream(input, CompressionMode.Decompress);
        int total = 0;
        while (total < destination.Length)
        {
            int read = zlib.Read(destination[total..]);
            if (read == 0)
                break;
            total += read;
        }

        if (total != destination.Length)
            throw new InvalidDataException($"OpenEXR ZIP chunk decompressed to {total} bytes, expected {destination.Length}.");
    }

    private static void DecompressRle(ReadOnlySpan<byte> src, Span<byte> dst)
    {
        int s = 0;
        int d = 0;
        while (s < src.Length)
        {
            int count = (sbyte)src[s++];
            if (count < 0)
            {
                int literal = -count;
                if (s + literal > src.Length || d + literal > dst.Length)
                    throw new InvalidDataException("Corrupt OpenEXR RLE literal run.");
                src.Slice(s, literal).CopyTo(dst.Slice(d, literal));
                s += literal;
                d += literal;
            }
            else
            {
                int repeat = count + 1;
                if (s >= src.Length || d + repeat > dst.Length)
                    throw new InvalidDataException("Corrupt OpenEXR RLE repeat run.");
                byte value = src[s++];
                dst.Slice(d, repeat).Fill(value);
                d += repeat;
            }
        }

        if (d != dst.Length)
            throw new InvalidDataException($"OpenEXR RLE chunk decompressed to {d} bytes, expected {dst.Length}.");
    }

    /// <summary>Undoes OpenEXR horizontal difference prediction and re-interleaves even/odd byte planes.</summary>
    internal static void UndoPredictorAndDeinterleave(Span<byte> predicted, Span<byte> output)
    {
        int len = predicted.Length;
        for (int i = 1; i < len; i++)
        {
            int d = predicted[i - 1] + predicted[i] - 128;
            predicted[i] = (byte)d;
        }

        int t1 = 0;
        int t2 = (len + 1) / 2;
        int s = 0;
        while (s < len)
        {
            output[s++] = predicted[t1++];
            if (s < len)
                output[s++] = predicted[t2++];
        }
    }
}
