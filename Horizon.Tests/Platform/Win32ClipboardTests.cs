using System.Buffers.Binary;

using Horizon.Graphics;
using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

public sealed class Win32ClipboardTests
{
    [Fact]
    public void Picture_formats_prefer_png_then_the_two_bitmap_formats()
    {
        Assert.Equal(new uint[] { 0xC021, 17, 8 }, WindowsClipboard.PictureFormats(0xC021));
        Assert.Equal(new uint[] { 0, 17, 8 }, WindowsClipboard.PictureFormats(0));
    }

    [Fact]
    public void Writing_a_png_also_makes_a_top_down_dibv5_with_straight_alpha()
    {
        byte[] rgba = [1, 2, 3, 0, 4, 5, 6, 127];
        byte[] png = ImageFile.EncodePng(rgba, 1, 2);
        var encoded = WindowsClipboard.EncodePicture(png);
        Assert.Equal(png, encoded.Png);
        var dib = encoded.Dib.AsSpan();
        Assert.Equal(124, BinaryPrimitives.ReadInt32LittleEndian(dib));
        Assert.Equal(1, BinaryPrimitives.ReadInt32LittleEndian(dib[4..]));
        Assert.Equal(-2, BinaryPrimitives.ReadInt32LittleEndian(dib[8..]));
        Assert.Equal(32, BinaryPrimitives.ReadUInt16LittleEndian(dib[14..]));
        Assert.Equal(3u, BinaryPrimitives.ReadUInt32LittleEndian(dib[16..]));
        Assert.Equal(0xFF000000u, BinaryPrimitives.ReadUInt32LittleEndian(dib[52..]));
        Assert.Equal(new byte[] { 3, 2, 1, 0, 6, 5, 4, 127 }, dib[124..].ToArray());

        using var stream = new MemoryStream(Assert.IsType<byte[]>(WindowsClipboard.PngOfBitmap(encoded.Dib)));
        Assert.Equal(rgba, ImageFile.Load(stream).Pixels);
    }

    [Fact]
    public void A_dibv5_with_explicit_alpha_can_be_entirely_transparent()
    {
        byte[] rgba = [12, 34, 56, 0];
        byte[] dib = WindowsClipboard.DibV5(new ImagePixels(1, 1, rgba));
        using var stream = new MemoryStream(Assert.IsType<byte[]>(WindowsClipboard.PngOfBitmap(dib)));
        Assert.Equal(rgba, ImageFile.Load(stream).Pixels);
    }

    [Fact]
    public void Invalid_image_data_is_rejected_before_touching_the_clipboard()
    {
        Assert.Throws<ArgumentException>(() => WindowsClipboard.EncodePicture(new byte[] { 1, 2, 3 }));
        byte[] dib = WindowsClipboard.DibV5(new ImagePixels(1, 1, [0, 0, 0, 255]));
        BinaryPrimitives.WriteInt32LittleEndian(dib.AsSpan(8), int.MinValue);
        Assert.Null(WindowsClipboard.PngOfBitmap(dib));
    }
}
