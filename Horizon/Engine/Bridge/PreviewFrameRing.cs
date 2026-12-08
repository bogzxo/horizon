using System.Diagnostics;
using System.IO.MemoryMappedFiles;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Horizon.Engine.Bridge;

/// <summary>
/// Metadata describing a frame slot stored inside <see cref="PreviewFrameRingWriter"/> / <see cref="PreviewFrameRingReader"/>.
/// </summary>
public readonly record struct PreviewFrameMetadata(
    long Generation,
    long Sequence,
    int Slot,
    int Width,
    int Height,
    int Stride,
    PreviewPixelFormat Format,
    long TimestampTicks);

/// <summary>Pixel format of frames stored in the shared-memory preview ring.</summary>
public enum PreviewPixelFormat
{
    Rgba8 = 1
}

/// <summary>
/// Cross-platform shared-memory layout constants and helpers for the triple-buffered preview frame ring.
/// <para>
/// Header (64 bytes, little-endian):
/// <code>
///  0.. 3  uint  Magic            (0x485A5052 = "HZPR")
///  4.. 7  uint  ProtocolVersion  (1)
///  8..15  long  WriteSeq         (monotonically incremented after slot copy + barrier)
/// 16..19  int   Width            (pixels)
/// 20..23  int   Height           (pixels)
/// 24..27  int   Stride           (bytes per row = Width * 4)
/// 28..31  int   Format           (1 = RGBA8 top-row-first)
/// 32..35  int   SlotCount        (3)
/// 36..39  int   ActiveSlot       (0..SlotCount-1)
/// 40..47  long  Generation       (monotonically incremented on resize/recreate)
/// 48..55  long  SlotSize         (padded byte size of each pixel slot)
/// 56..63  long  TimestampTicks   (Stopwatch.GetTimestamp() of active frame)
/// </code>
/// Followed by <see cref="DEFAULT_SLOT_COUNT"/> contiguous pixel slots of <c>SlotSize</c> bytes each.
/// </summary>
public static class PreviewFrameRingLayout
{
    public const uint MAGIC = 0x485A5052u; // "HZPR"
    public const uint PROTOCOL_VERSION = 1u;
    public const int HEADER_SIZE = 64;
    public const int DEFAULT_SLOT_COUNT = 3;
    public const int SLOT_ALIGNMENT = 64;

    internal const int OFFSET_MAGIC = 0;
    internal const int OFFSET_VERSION = 4;
    internal const int OFFSET_WRITE_SEQ = 8;
    internal const int OFFSET_WIDTH = 16;
    internal const int OFFSET_HEIGHT = 20;
    internal const int OFFSET_STRIDE = 24;
    internal const int OFFSET_FORMAT = 28;
    internal const int OFFSET_SLOT_COUNT = 32;
    internal const int OFFSET_ACTIVE_SLOT = 36;
    internal const int OFFSET_GENERATION = 40;
    internal const int OFFSET_SLOT_SIZE = 48;
    internal const int OFFSET_TIMESTAMP = 56;

    /// <summary>Computes the 64-byte aligned byte size of a single pixel slot.</summary>
    public static long AlignSlotSize(int width, int height, PreviewPixelFormat format = PreviewPixelFormat.Rgba8)
    {
        if (width <= 0 || height <= 0)
            throw new ArgumentOutOfRangeException(nameof(width), "Frame dimensions must be positive.");

        int bpp = format == PreviewPixelFormat.Rgba8 ? 4 : throw new ArgumentOutOfRangeException(nameof(format));
        long raw = (long)width * bpp * height;
        return (raw + SLOT_ALIGNMENT - 1) & ~(long)(SLOT_ALIGNMENT - 1);
    }

    /// <summary>Computes the total shared-memory mapping size in bytes for the header and all slots.</summary>
    public static long TotalMappingBytes(int width, int height, int slotCount = DEFAULT_SLOT_COUNT, PreviewPixelFormat format = PreviewPixelFormat.Rgba8)
    {
        if (slotCount < 2)
            throw new ArgumentOutOfRangeException(nameof(slotCount), "At least 2 slots are required.");

        return HEADER_SIZE + AlignSlotSize(width, height, format) * slotCount;
    }

    internal static string CreateMappingName(int pid, long generation, string? prefix = null)
    {
        string tag = string.IsNullOrWhiteSpace(prefix) ? "horizon_preview" : prefix;
        string token = $"{tag}_{pid}_{generation}_{Guid.NewGuid():N}";
        if (OperatingSystem.IsWindows())
            return token;

        string dir = OperatingSystem.IsLinux() && Directory.Exists("/dev/shm")
            ? "/dev/shm"
            : Path.GetTempPath();
        return Path.Combine(dir, token + ".shm");
    }
}

/// <summary>
/// Producer (game-side) triple-buffered shared-memory ring writer. Thread-safe for render-thread writes and dynamic
/// resizing; allocates a new named/file-backed mapping with a bumped <see cref="Generation"/> whenever dimensions change.
/// </summary>
public sealed unsafe class PreviewFrameRingWriter : IDisposable
{
    private readonly Lock gate = new();
    private readonly int pid;
    private readonly string? namePrefix;

    private MemoryMappedFile? mmf;
    private MemoryMappedViewAccessor? accessor;
    private byte* basePtr;
    private string? backingFilePath;
    private bool disposed;

    private long generation;
    private long writeSeq;
    private int activeSlot;
    private int width;
    private int height;
    private int stride;
    private long slotSize;
    private int slotCount = PreviewFrameRingLayout.DEFAULT_SLOT_COUNT;

    public PreviewFrameRingWriter(string? namePrefix = null)
    {
        pid = Environment.ProcessId;
        this.namePrefix = namePrefix;
    }

    /// <summary>Current mapping name (Windows kernel object name or Unix file path), empty until the first frame is allocated.</summary>
    public string MappingName { get; private set; } = string.Empty;

    /// <summary>Current generation ID, incremented each time a new mapping is created or resized.</summary>
    public long Generation => Volatile.Read(ref generation);

    public int Width => width;
    public int Height => height;
    public int Stride => stride;
    public int SlotCount => slotCount;

    /// <summary>
    /// Ensures a shared-memory ring exists for <paramref name="frameWidth"/> x <paramref name="frameHeight"/>.
    /// Returns true if a new mapping was allocated (generation bumped).
    /// </summary>
    public bool EnsureCapacity(int frameWidth, int frameHeight, int slots = PreviewFrameRingLayout.DEFAULT_SLOT_COUNT)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (frameWidth <= 0 || frameHeight <= 0)
            throw new ArgumentOutOfRangeException(nameof(frameWidth), "Frame dimensions must be positive.");
        if (slots < 2)
            throw new ArgumentOutOfRangeException(nameof(slots), "At least 2 slots are required.");

        lock (gate)
        {
            if (mmf is not null && width == frameWidth && height == frameHeight && slotCount == slots)
                return false;

            ReleaseMappingLocked();

            long nextGen = generation + 1;
            int nextStride = frameWidth * 4;
            long nextSlotSize = PreviewFrameRingLayout.AlignSlotSize(frameWidth, frameHeight);
            long totalBytes = PreviewFrameRingLayout.HEADER_SIZE + nextSlotSize * slots;
            string mapName = PreviewFrameRingLayout.CreateMappingName(pid, nextGen, namePrefix);

            MemoryMappedFile newMmf;
            string? filePath = null;
            if (OperatingSystem.IsWindows())
            {
                newMmf = MemoryMappedFile.CreateNew(mapName, totalBytes, MemoryMappedFileAccess.ReadWrite);
            }
            else
            {
                filePath = mapName;
                var stream = new FileStream(filePath, FileMode.Create, FileAccess.ReadWrite, FileShare.ReadWrite | FileShare.Delete, 4096, FileOptions.None);
                stream.SetLength(totalBytes);
                newMmf = MemoryMappedFile.CreateFromFile(stream, null, totalBytes, MemoryMappedFileAccess.ReadWrite, HandleInheritability.None, leaveOpen: false);
            }

            MemoryMappedViewAccessor newAccessor = newMmf.CreateViewAccessor(0, totalBytes, MemoryMappedFileAccess.ReadWrite);
            byte* ptr = null;
            newAccessor.SafeMemoryMappedViewHandle.AcquirePointer(ref ptr);
            if (ptr == null)
            {
                newAccessor.Dispose();
                newMmf.Dispose();
                throw new InvalidOperationException("Failed to acquire pointer to preview frame ring mapping.");
            }

            new Span<byte>(ptr, PreviewFrameRingLayout.HEADER_SIZE).Clear();
            WriteHeaderInt32(ptr, PreviewFrameRingLayout.OFFSET_MAGIC, unchecked((int)PreviewFrameRingLayout.MAGIC));
            WriteHeaderInt32(ptr, PreviewFrameRingLayout.OFFSET_VERSION, unchecked((int)PreviewFrameRingLayout.PROTOCOL_VERSION));
            WriteHeaderInt64(ptr, PreviewFrameRingLayout.OFFSET_WRITE_SEQ, 0);
            WriteHeaderInt32(ptr, PreviewFrameRingLayout.OFFSET_WIDTH, frameWidth);
            WriteHeaderInt32(ptr, PreviewFrameRingLayout.OFFSET_HEIGHT, frameHeight);
            WriteHeaderInt32(ptr, PreviewFrameRingLayout.OFFSET_STRIDE, nextStride);
            WriteHeaderInt32(ptr, PreviewFrameRingLayout.OFFSET_FORMAT, (int)PreviewPixelFormat.Rgba8);
            WriteHeaderInt32(ptr, PreviewFrameRingLayout.OFFSET_SLOT_COUNT, slots);
            WriteHeaderInt32(ptr, PreviewFrameRingLayout.OFFSET_ACTIVE_SLOT, 0);
            WriteHeaderInt64(ptr, PreviewFrameRingLayout.OFFSET_GENERATION, nextGen);
            WriteHeaderInt64(ptr, PreviewFrameRingLayout.OFFSET_SLOT_SIZE, nextSlotSize);
            WriteHeaderInt64(ptr, PreviewFrameRingLayout.OFFSET_TIMESTAMP, 0);
            Thread.MemoryBarrier();

            mmf = newMmf;
            accessor = newAccessor;
            basePtr = ptr;
            backingFilePath = filePath;
            MappingName = mapName;
            generation = nextGen;
            writeSeq = 0;
            activeSlot = 0;
            width = frameWidth;
            height = frameHeight;
            stride = nextStride;
            slotSize = nextSlotSize;
            slotCount = slots;
            return true;
        }
    }

    /// <summary>
    /// Writes a top-row-first RGBA8 frame into the next slot of the ring, reallocating on dimension change if needed.
    /// </summary>
    public PreviewFrameMetadata WriteFrame(int frameWidth, int frameHeight, ReadOnlySpan<byte> rgbaTopDown)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        int expectedBytes = checked(frameWidth * frameHeight * 4);
        if (rgbaTopDown.Length < expectedBytes)
            throw new ArgumentException($"Expected at least {expectedBytes} pixel bytes, got {rgbaTopDown.Length}.", nameof(rgbaTopDown));

        lock (gate)
        {
            if (mmf is null || width != frameWidth || height != frameHeight)
                EnsureCapacity(frameWidth, frameHeight, slotCount);

            int nextSlot = writeSeq == 0 ? 0 : (activeSlot + 1) % slotCount;
            long nextSeq = writeSeq + 1;
            long stamp = Stopwatch.GetTimestamp();

            byte* dst = basePtr + PreviewFrameRingLayout.HEADER_SIZE + (long)nextSlot * slotSize;
            fixed (byte* src = rgbaTopDown)
                Buffer.MemoryCopy(src, dst, slotSize, expectedBytes);

            Thread.MemoryBarrier();
            WriteHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_ACTIVE_SLOT, nextSlot);
            WriteHeaderInt64(basePtr, PreviewFrameRingLayout.OFFSET_TIMESTAMP, stamp);
            Thread.MemoryBarrier();
            Volatile.Write(ref Unsafe.AsRef<long>(basePtr + PreviewFrameRingLayout.OFFSET_WRITE_SEQ), nextSeq);

            activeSlot = nextSlot;
            writeSeq = nextSeq;

            return new PreviewFrameMetadata(
                generation,
                nextSeq,
                nextSlot,
                frameWidth,
                frameHeight,
                stride,
                PreviewPixelFormat.Rgba8,
                stamp);
        }
    }

    private void ReleaseMappingLocked()
    {
        if (accessor is not null)
        {
            if (basePtr != null)
            {
                accessor.SafeMemoryMappedViewHandle.ReleasePointer();
                basePtr = null;
            }
            accessor.Dispose();
            accessor = null;
        }

        mmf?.Dispose();
        mmf = null;

        if (backingFilePath is { Length: > 0 } path)
        {
            backingFilePath = null;
            try
            {
                if (File.Exists(path))
                    File.Delete(path);
            }
            catch
            {
                // Best-effort cleanup on Unix; reader may still hold an open descriptor.
            }
        }
    }

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    private static void WriteHeaderInt32(byte* ptr, int offset, int value) =>
        Volatile.Write(ref Unsafe.AsRef<int>(ptr + offset), value);

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    private static void WriteHeaderInt64(byte* ptr, int offset, long value) =>
        Volatile.Write(ref Unsafe.AsRef<long>(ptr + offset), value);

    public void Dispose()
    {
        lock (gate)
        {
            if (disposed)
                return;
            disposed = true;
            ReleaseMappingLocked();
        }
        GC.SuppressFinalize(this);
    }
}

/// <summary>
/// Consumer-side reader for a <see cref="PreviewFrameRingWriter"/> shared-memory mapping. Reusable by Hex and tests.
/// </summary>
public sealed unsafe class PreviewFrameRingReader : IDisposable
{
    private readonly MemoryMappedFile mmf;
    private readonly MemoryMappedViewAccessor accessor;
    private byte* basePtr;
    private bool disposed;

    public string MappingName { get; }
    public long Generation { get; }
    public int Width { get; }
    public int Height { get; }
    public int Stride { get; }
    public PreviewPixelFormat Format { get; }
    public int SlotCount { get; }
    public long SlotSize { get; }

    private PreviewFrameRingReader(string mappingName, MemoryMappedFile mmf, MemoryMappedViewAccessor accessor, byte* basePtr)
    {
        MappingName = mappingName;
        this.mmf = mmf;
        this.accessor = accessor;
        this.basePtr = basePtr;

        uint magic = unchecked((uint)ReadHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_MAGIC));
        uint version = unchecked((uint)ReadHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_VERSION));
        if (magic != PreviewFrameRingLayout.MAGIC)
            throw new InvalidDataException($"Invalid preview ring magic 0x{magic:X8}.");
        if (version != PreviewFrameRingLayout.PROTOCOL_VERSION)
            throw new InvalidDataException($"Unsupported preview ring protocol version {version}.");

        Width = ReadHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_WIDTH);
        Height = ReadHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_HEIGHT);
        Stride = ReadHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_STRIDE);
        Format = (PreviewPixelFormat)ReadHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_FORMAT);
        SlotCount = ReadHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_SLOT_COUNT);
        Generation = ReadHeaderInt64(basePtr, PreviewFrameRingLayout.OFFSET_GENERATION);
        SlotSize = ReadHeaderInt64(basePtr, PreviewFrameRingLayout.OFFSET_SLOT_SIZE);

        if (Width <= 0 || Height <= 0 || Stride < Width * 4 || SlotCount < 2 || SlotSize < (long)Stride * Height)
            throw new InvalidDataException("Corrupt preview ring header.");
    }

    /// <summary>Opens an existing preview frame ring by Windows mapping name or Unix file path.</summary>
    public static PreviewFrameRingReader Open(string mappingName)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(mappingName);

        MemoryMappedFile mmf;
        long capacity = 0;
        if (OperatingSystem.IsWindows() && !Path.IsPathRooted(mappingName))
        {
            mmf = MemoryMappedFile.OpenExisting(mappingName, MemoryMappedFileRights.Read);
        }
        else
        {
            var stream = new FileStream(mappingName, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            capacity = stream.Length;
            mmf = MemoryMappedFile.CreateFromFile(stream, null, capacity, MemoryMappedFileAccess.Read, HandleInheritability.None, leaveOpen: false);
        }

        MemoryMappedViewAccessor accessor = mmf.CreateViewAccessor(0, capacity, MemoryMappedFileAccess.Read);
        byte* ptr = null;
        accessor.SafeMemoryMappedViewHandle.AcquirePointer(ref ptr);
        if (ptr == null)
        {
            accessor.Dispose();
            mmf.Dispose();
            throw new InvalidOperationException("Failed to acquire pointer to preview frame ring.");
        }

        try
        {
            return new PreviewFrameRingReader(mappingName, mmf, accessor, ptr);
        }
        catch
        {
            accessor.SafeMemoryMappedViewHandle.ReleasePointer();
            accessor.Dispose();
            mmf.Dispose();
            throw;
        }
    }

    /// <summary>Returns the latest published sequence number without copying pixels.</summary>
    public long CurrentSequence
    {
        get
        {
            ObjectDisposedException.ThrowIf(disposed, this);
            return Volatile.Read(ref Unsafe.AsRef<long>(basePtr + PreviewFrameRingLayout.OFFSET_WRITE_SEQ));
        }
    }

    /// <summary>
    /// Attempts a tear-free read of the latest frame (or a specific slot if still intact) into <paramref name="destination"/>.
    /// Returns false if no frame has been written yet or the slot was overwritten concurrently during copy.
    /// </summary>
    public bool TryReadLatest(Span<byte> destination, out PreviewFrameMetadata metadata, long minSequence = 1)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        int byteCount = checked(Stride * Height);
        if (destination.Length < byteCount)
            throw new ArgumentException($"Destination buffer needs at least {byteCount} bytes.", nameof(destination));

        for (int attempt = 0; attempt < 3; attempt++)
        {
            long seqBefore = Volatile.Read(ref Unsafe.AsRef<long>(basePtr + PreviewFrameRingLayout.OFFSET_WRITE_SEQ));
            if (seqBefore < minSequence)
            {
                metadata = default;
                return false;
            }

            Thread.MemoryBarrier();
            int slot = ReadHeaderInt32(basePtr, PreviewFrameRingLayout.OFFSET_ACTIVE_SLOT);
            long stamp = ReadHeaderInt64(basePtr, PreviewFrameRingLayout.OFFSET_TIMESTAMP);
            if ((uint)slot >= (uint)SlotCount)
            {
                metadata = default;
                return false;
            }

            byte* src = basePtr + PreviewFrameRingLayout.HEADER_SIZE + (long)slot * SlotSize;
            new ReadOnlySpan<byte>(src, byteCount).CopyTo(destination);

            Thread.MemoryBarrier();
            long seqAfter = Volatile.Read(ref Unsafe.AsRef<long>(basePtr + PreviewFrameRingLayout.OFFSET_WRITE_SEQ));
            if (seqAfter - seqBefore < SlotCount - 1)
            {
                metadata = new PreviewFrameMetadata(Generation, seqBefore, slot, Width, Height, Stride, Format, stamp);
                return true;
            }
        }

        metadata = default;
        return false;
    }

    /// <summary>
    /// Attempts a tear-free read of a specific slot advertised by a <c>frame_ready</c> message, falling back to the
    /// active slot if the requested sequence has already advanced by one frame while still preserving slot contents.
    /// </summary>
    public bool TryReadSlot(int expectedSlot, long expectedSeq, Span<byte> destination, out PreviewFrameMetadata metadata)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        int byteCount = checked(Stride * Height);
        if (destination.Length < byteCount)
            throw new ArgumentException($"Destination buffer needs at least {byteCount} bytes.", nameof(destination));

        if ((uint)expectedSlot >= (uint)SlotCount)
        {
            metadata = default;
            return false;
        }

        long seqBefore = Volatile.Read(ref Unsafe.AsRef<long>(basePtr + PreviewFrameRingLayout.OFFSET_WRITE_SEQ));
        if (seqBefore < expectedSeq || seqBefore - expectedSeq >= SlotCount - 1)
            return TryReadLatest(destination, out metadata);

        Thread.MemoryBarrier();
        long stamp = ReadHeaderInt64(basePtr, PreviewFrameRingLayout.OFFSET_TIMESTAMP);
        byte* src = basePtr + PreviewFrameRingLayout.HEADER_SIZE + (long)expectedSlot * SlotSize;
        new ReadOnlySpan<byte>(src, byteCount).CopyTo(destination);
        Thread.MemoryBarrier();

        long seqAfter = Volatile.Read(ref Unsafe.AsRef<long>(basePtr + PreviewFrameRingLayout.OFFSET_WRITE_SEQ));
        if (seqAfter - expectedSeq >= SlotCount - 1)
            return TryReadLatest(destination, out metadata);

        metadata = new PreviewFrameMetadata(Generation, expectedSeq, expectedSlot, Width, Height, Stride, Format, stamp);
        return true;
    }

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    private static int ReadHeaderInt32(byte* ptr, int offset) =>
        Volatile.Read(ref Unsafe.AsRef<int>(ptr + offset));

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    private static long ReadHeaderInt64(byte* ptr, int offset) =>
        Volatile.Read(ref Unsafe.AsRef<long>(ptr + offset));

    public void Dispose()
    {
        if (disposed)
            return;
        disposed = true;

        if (basePtr != null)
        {
            accessor.SafeMemoryMappedViewHandle.ReleasePointer();
            basePtr = null;
        }
        accessor.Dispose();
        mmf.Dispose();
        GC.SuppressFinalize(this);
    }
}
