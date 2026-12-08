using Horizon.Engine.Bridge;

namespace Horizon.Tests.Bridge;

public class PreviewFrameRingTests
{
    [Fact]
    public void Write_and_read_single_frame_preserves_metadata_and_pixels()
    {
        using var writer = new PreviewFrameRingWriter("hztest");
        Assert.Equal(0, writer.Generation);
        Assert.Equal(string.Empty, writer.MappingName);

        const int w = 4, h = 3;
        byte[] src = new byte[w * h * 4];
        for (int i = 0; i < src.Length; i++)
            src[i] = (byte)((i * 17 + 5) & 0xFF);

        PreviewFrameMetadata written = writer.WriteFrame(w, h, src);
        Assert.Equal(1, written.Generation);
        Assert.Equal(1, written.Sequence);
        Assert.Equal(0, written.Slot);
        Assert.Equal(w, written.Width);
        Assert.Equal(h, written.Height);
        Assert.Equal(w * 4, written.Stride);
        Assert.False(string.IsNullOrWhiteSpace(writer.MappingName));

        using var reader = PreviewFrameRingReader.Open(writer.MappingName);
        Assert.Equal(1, reader.Generation);
        Assert.Equal(w, reader.Width);
        Assert.Equal(h, reader.Height);
        Assert.Equal(w * 4, reader.Stride);
        Assert.Equal(PreviewPixelFormat.Rgba8, reader.Format);
        Assert.Equal(PreviewFrameRingLayout.DEFAULT_SLOT_COUNT, reader.SlotCount);
        Assert.Equal(1, reader.CurrentSequence);

        byte[] dst = new byte[src.Length];
        Assert.True(reader.TryReadLatest(dst, out PreviewFrameMetadata readMeta));
        Assert.Equal(written.Generation, readMeta.Generation);
        Assert.Equal(written.Sequence, readMeta.Sequence);
        Assert.Equal(written.Slot, readMeta.Slot);
        Assert.Equal(src, dst);
    }

    [Fact]
    public void Triple_buffer_wraps_across_slots_and_preserves_latest_frames()
    {
        using var writer = new PreviewFrameRingWriter("hzwrap");
        const int w = 8, h = 4;
        int bytes = w * h * 4;
        byte[] frame = new byte[bytes];

        writer.EnsureCapacity(w, h);
        using var reader = PreviewFrameRingReader.Open(writer.MappingName);

        byte[] emptyDst = new byte[bytes];
        Assert.False(reader.TryReadLatest(emptyDst, out _));

        for (int seq = 1; seq <= 7; seq++)
        {
            Array.Fill(frame, (byte)(seq * 31));
            PreviewFrameMetadata meta = writer.WriteFrame(w, h, frame);
            Assert.Equal(seq, meta.Sequence);
            Assert.Equal((seq - 1) % 3, meta.Slot);

            byte[] dst = new byte[bytes];
            Assert.True(reader.TryReadSlot(meta.Slot, meta.Sequence, dst, out PreviewFrameMetadata readMeta));
            Assert.Equal(seq, readMeta.Sequence);
            Assert.All(dst, b => Assert.Equal((byte)(seq * 31), b));
        }

        // Asking for a future sequence returns false without tearing.
        Assert.False(reader.TryReadLatest(emptyDst, out _, minSequence: 8));
    }

    [Fact]
    public void Resize_bumps_generation_and_allocates_new_mapping()
    {
        using var writer = new PreviewFrameRingWriter("hzresize");
        byte[] small = new byte[4 * 4 * 4];
        Array.Fill(small, (byte)0x2A);

        PreviewFrameMetadata m1 = writer.WriteFrame(4, 4, small);
        string map1 = writer.MappingName;
        Assert.Equal(1, m1.Generation);

        using (var r1 = PreviewFrameRingReader.Open(map1))
        {
            byte[] buf1 = new byte[small.Length];
            Assert.True(r1.TryReadLatest(buf1, out _));
            Assert.All(buf1, b => Assert.Equal((byte)0x2A, b));
        }

        byte[] large = new byte[12 * 8 * 4];
        Array.Fill(large, (byte)0x7F);
        PreviewFrameMetadata m2 = writer.WriteFrame(12, 8, large);
        string map2 = writer.MappingName;

        Assert.Equal(2, m2.Generation);
        Assert.Equal(1, m2.Sequence);
        Assert.NotEqual(map1, map2);

        using var r2 = PreviewFrameRingReader.Open(map2);
        Assert.Equal(2, r2.Generation);
        Assert.Equal(12, r2.Width);
        Assert.Equal(8, r2.Height);
        byte[] buf2 = new byte[large.Length];
        Assert.True(r2.TryReadLatest(buf2, out PreviewFrameMetadata r2Meta));
        Assert.Equal(2, r2Meta.Generation);
        Assert.All(buf2, b => Assert.Equal((byte)0x7F, b));
    }
}
