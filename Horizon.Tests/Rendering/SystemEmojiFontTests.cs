using System.Buffers.Binary;
using System.Runtime.InteropServices;
using System.Text;

using Horizon.Rendering.Text;

namespace Horizon.Tests.Rendering;

public class SystemEmojiFontTests
{
    private const int Smile = 0x1f642;
    private static readonly byte[] Png = Convert.FromBase64String(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP438DwHwAGgAJ/EEwb4QAAAABJRU5ErkJggg==");

    [Theory]
    [InlineData("🙂")]
    [InlineData("👍🏽")]
    [InlineData("🇬🇧")]
    [InlineData("👨‍👩‍👧")]
    public void CoreText_rasterizes_supported_sequences_as_one_color_glyph(string cluster)
    {
        var image = MacEmojiRasterizer.Read(cluster, 64);
        if (OperatingSystem.IsMacOS())
        {
            Assert.NotNull(image);
            Assert.InRange(image.Value.Width, 1, 127);
            Assert.InRange(image.Value.Height, 1, 127);
        }
        else
            Assert.Null(image);
    }

    [Fact]
    public void CoreText_pixels_crop_and_unpremultiply_for_the_atlas()
    {
        byte[] pixels = new byte[4 * 4 * 4];
        new byte[] { 64, 32, 0, 128 }.CopyTo(pixels, (4 + 2) * 4);
        var image = MacEmojiRasterizer.Crop(pixels, 4);
        Assert.NotNull(image);
        Assert.Equal(1, image.Value.Width);
        Assert.Equal(1, image.Value.Height);
        Assert.Equal(new byte[] { 128, 64, 0, 128 }, image.Value.Pixels);
    }

    [Theory]
    [InlineData("OSX", "/System/Library/Fonts/Apple Color Emoji.ttc")]
    [InlineData("LINUX", "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf")]
    [InlineData("WINDOWS", "Fonts/seguiemj.ttf")]
    public void Selects_the_installed_emoji_face_for_the_requested_os(string os, string expected)
    {
        string? selected = SystemEmojiFont.Find(OSPlatform.Create(os), path => path.Replace('\\', '/') == expected, "Fonts", "UserData");
        Assert.Equal(expected, selected?.Replace('\\', '/'));
        Assert.Null(SystemEmojiFont.Find(OSPlatform.Create(os), _ => false, "Fonts", "UserData"));
    }

    [Fact]
    public void Reads_a_supplementary_emoji_from_an_sbix_collection()
    {
        byte[] sbix = new byte[12 + 4 + 4 * 4 + 10 + 8 + Png.Length];
        Put16(sbix, 0, 1);
        Put32(sbix, 4, 1);
        Put32(sbix, 8, 12);
        Put16(sbix, 12, 64);
        Put32(sbix, 16, 20);
        Put32(sbix, 20, 20);
        Put32(sbix, 24, 30);
        Put32(sbix, 28, 38 + Png.Length);
        "dupe"u8.CopyTo(sbix.AsSpan(36));
        Put16(sbix, 40, 2);
        "png "u8.CopyTo(sbix.AsSpan(46));
        Png.CopyTo(sbix, 50);

        var font = new SystemEmojiFont(Font(collection: true, ("sbix", sbix)));
        AssertColoredSmile(font);
        Assert.Null(font.Read(Smile + 1));
    }

    [Fact]
    public void Reads_a_supplementary_emoji_from_a_cbdt_font()
    {
        byte[] cblc = new byte[80];
        Put32(cblc, 0, 0x00030000);
        Put32(cblc, 4, 1);
        Put32(cblc, 8, 56);
        Put32(cblc, 16, 1);
        Put16(cblc, 48, 1);
        Put16(cblc, 50, 1);
        cblc[53] = 109;
        Put16(cblc, 56, 1);
        Put16(cblc, 58, 1);
        Put32(cblc, 60, 8);
        Put16(cblc, 64, 1);
        Put16(cblc, 66, 17);
        Put32(cblc, 68, 4);
        Put32(cblc, 76, 9 + Png.Length);

        byte[] cbdt = new byte[13 + Png.Length];
        Put32(cbdt, 0, 0x00030000);
        Put32(cbdt, 9, Png.Length);
        Png.CopyTo(cbdt, 13);

        var font = new SystemEmojiFont(Font(collection: false, ("CBLC", cblc), ("CBDT", cbdt)));
        AssertColoredSmile(font);
        Assert.Null(new SystemEmojiFont(Font(collection: false, ("CBLC", cblc), ("CBDT", cbdt[..^1]))).Read(Smile));
    }

    private static void AssertColoredSmile(SystemEmojiFont font)
    {
        SystemEmojiFont.Bitmap? bitmap = font.Read(Smile);
        Assert.NotNull(bitmap);
        Assert.True(bitmap.Value.Colored);
        Assert.Equal(1, bitmap.Value.Image.Width);
        Assert.Equal(1, bitmap.Value.Image.Height);
        Assert.Equal(new byte[] { 255, 128, 0, 255 }, bitmap.Value.Image.Pixels);
    }

    private static byte[] Font(bool collection, params (string Tag, byte[] Data)[] bitmaps)
    {
        byte[] cmap = new byte[40];
        Put16(cmap, 2, 1);
        Put16(cmap, 4, 3);
        Put16(cmap, 6, 10);
        Put32(cmap, 8, 12);
        Put16(cmap, 12, 12);
        Put32(cmap, 16, 28);
        Put32(cmap, 24, 1);
        Put32(cmap, 28, Smile);
        Put32(cmap, 32, Smile);
        Put32(cmap, 36, 1);

        byte[] maxp = new byte[6];
        Put16(maxp, 4, 3);
        (string Tag, byte[] Data)[] tables = [("cmap", cmap), ("maxp", maxp), .. bitmaps];

        int face = collection ? 16 : 0;
        int tableOffset = face + 12 + 16 * tables.Length;
        byte[] bytes = new byte[tableOffset + tables.Sum(table => table.Data.Length)];
        if (collection)
        {
            "ttcf"u8.CopyTo(bytes);
            Put32(bytes, 4, 0x00010000);
            Put32(bytes, 8, 1);
            Put32(bytes, 12, face);
        }
        Put32(bytes, face, 0x00010000);
        Put16(bytes, face + 4, tables.Length);
        for (int i = 0; i < tables.Length; i++)
        {
            var (tag, data) = tables[i];
            int record = face + 12 + i * 16;
            Encoding.ASCII.GetBytes(tag, bytes.AsSpan(record, 4));
            Put32(bytes, record + 8, tableOffset);
            Put32(bytes, record + 12, data.Length);
            data.CopyTo(bytes, tableOffset);
            tableOffset += data.Length;
        }
        return bytes;
    }

    private static void Put16(byte[] bytes, int at, int value) =>
        BinaryPrimitives.WriteUInt16BigEndian(bytes.AsSpan(at), (ushort)value);

    private static void Put32(byte[] bytes, int at, int value) =>
        BinaryPrimitives.WriteInt32BigEndian(bytes.AsSpan(at), value);
}
