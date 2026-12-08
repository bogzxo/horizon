using System.Diagnostics;

using Horizon.Graphics.Vulkan;
using Horizon.Logging;

using Silk.NET.Vulkan;

using Buffer = Silk.NET.Vulkan.Buffer;

namespace Horizon.Graphics;

/// <summary>Callback invoked on the render thread when an offscreen frame's RGBA8 pixels (top-row-first) are ready.</summary>
public delegate void OffscreenReadbackHandler(uint width, uint height, ReadOnlySpan<byte> rgbaTopDown);

/// <summary>Callback invoked on the render thread when a zero-copy exported external GPU image is ready.</summary>
public delegate void OffscreenExternalReadyHandler(in ExternalTextureHandle handle);

public sealed unsafe partial class GraphicsDevice
{
    private bool offscreenEnabled;
    private volatile bool desiredOffscreenExternal;
    private volatile int desiredOffscreenFormat = (int)PixelFormat.Rgba8;
    private long offscreenGeneration;
    private PixelFormat offscreenFormat = PixelFormat.Rgba8;
    private ExternalTextureHandle? offscreenExternalHandle;
    private Texture? offscreenColor;
    private RenderTarget? offscreenTarget;
    private Texture? sharedOffscreenColor;
    private RenderTarget? sharedOffscreenTarget;
    private OffscreenReadbackHandler? offscreenReadback;
    private OffscreenExternalReadyHandler? offscreenExternalReady;

    private struct OffscreenReadbackSlot
    {
        public Buffer Buffer;
        public VulkanMemory.Allocation Memory;
        public ulong Capacity;
        public uint Width;
        public uint Height;
        public bool Pending;
    }

    private struct ExternalOffscreenSlot
    {
        public Texture? Color;
        public RenderTarget? Target;
        public ExternalTextureHandle Handle;
        public uint Width;
        public uint Height;
        public PixelFormat Format;
        public bool PendingPublish;
        public long LastPublishedTicks;
    }

    private const int EXTERNAL_SLOT_COUNT = 4;
    private const double EXTERNAL_SLOT_REUSE_MIN_MS = 20.0;
    private const int EXTERNAL_RETIRE_FRAMES = 24;
    private const double EXTERNAL_RETIRE_MIN_MS = 250.0;

    private readonly OffscreenReadbackSlot[] offscreenSlots = new OffscreenReadbackSlot[FRAMES_IN_FLIGHT];
    private readonly ExternalOffscreenSlot[] externalOffscreenSlots = new ExternalOffscreenSlot[EXTERNAL_SLOT_COUNT];
    private readonly List<(RenderTarget? Target, Texture? Color, int FramesLeft, long RetiredAtTicks)> deferredExternalSlots = [];
    private int externalSlotCursor;
    private uint lastPublishedWidth;
    private uint lastPublishedHeight;
    private PixelFormat lastPublishedFormat;
    private volatile bool offscreenPublishDeferred;

    /// <summary>
    /// Returns and clears whether the last offscreen external publish was skipped because all ring slots were still
    /// within the reuse guard window, so <see cref="Horizon.Core.WindowManager"/> can schedule a follow-up frame in
    /// <see cref="Horizon.Core.ApplicationBehaviour.DrawOnChange"/> mode instead of leaving the final change unpublished.
    /// </summary>
    internal bool ConsumeOffscreenPublishDeferred()
    {
        if (!offscreenPublishDeferred)
            return false;

        offscreenPublishDeferred = false;
        return true;
    }

    /// <summary>Whether the device renders to a managed offscreen primary target instead of a window swapchain.</summary>
    public bool IsOffscreen => offscreenEnabled;

    /// <summary>Whether a valid offscreen primary target exists for the current frame.</summary>
    public bool HasOffscreenTarget => offscreenEnabled && offscreenTarget is { IsValid: true };

    /// <summary>Whether the device should attempt zero-copy external memory export for offscreen primary targets. Thread-safe.</summary>
    public bool UseExternalMemoryOffscreen
    {
        get => desiredOffscreenExternal;
        set => desiredOffscreenExternal = value;
    }

    /// <summary>Desired pixel format for offscreen primary targets. Applied safely on the Render thread in <see cref="BeginFrame(uint, uint)"/>.</summary>
    public PixelFormat DesiredOffscreenFormat
    {
        get => (PixelFormat)desiredOffscreenFormat;
        set => desiredOffscreenFormat = (int)value;
    }

    /// <summary>Current external memory handle for the active offscreen primary target, if exported.</summary>
    public ExternalTextureHandle? CurrentExternalOffscreenHandle => offscreenExternalHandle;

    /// <summary>Thread-safe request to switch offscreen transport or format cleanly on the next Render-thread frame.</summary>
    public void RequestOffscreenTransport(bool useExternalMemory, PixelFormat format = PixelFormat.Rgba8)
    {
        desiredOffscreenExternal = useExternalMemory;
        desiredOffscreenFormat = (int)format;
    }

    /// <summary>
    /// Enables offscreen primary target mode and ensures the managed color render target matches
    /// <paramref name="width"/> by <paramref name="height"/> pixels. Render thread, between frames or draws.
    /// </summary>
    public void SetOffscreenTarget(uint width, uint height, PixelFormat format = PixelFormat.Rgba8)
    {
        offscreenEnabled = true;
        desiredOffscreenFormat = (int)format;
        EnsureOffscreenTarget(Math.Max(1, width), Math.Max(1, height), format);
        if (boundIsWindow && sceneTarget is null)
            BindRenderTarget(null);
    }

    /// <summary>Registers or clears the non-stalling async readback callback invoked when an in-flight offscreen frame finishes.</summary>
    public void SetOffscreenReadback(OffscreenReadbackHandler? handler) =>
        Volatile.Write(ref offscreenReadback, handler);

    /// <summary>Registers or clears the callback invoked when a zero-copy external offscreen GPU texture is ready.</summary>
    public void SetOffscreenExternalHandler(OffscreenExternalReadyHandler? handler) =>
        Volatile.Write(ref offscreenExternalReady, handler);

    private void EnsureOffscreenTarget(uint width, uint height, PixelFormat requestedFormat)
    {
        bool useExternal = desiredOffscreenExternal && SupportsExternalMemoryExport;
        // Internal primary offscreen render target: uses requestedFormat (e.g. Rgba16F for HDR external export,
        // Rgba8 for shared-memory CPU readback). Keeping rendering on a private internal target and copying the
        // completed image into a 4-slot exported ring on EndFrame prevents the host compositor from ever sampling
        // a cleared/mid-render frame (eliminating black/pink flicker).
        PixelFormat targetFormat = useExternal ? requestedFormat : PixelFormat.Rgba8;
        if (!useExternal)
        {
            RetireAllExternalOffscreenSlots();
            offscreenExternalHandle = null;
        }

        if (sharedOffscreenTarget is { IsValid: true } currentInternal
            && currentInternal.Width == width
            && currentInternal.Height == height
            && offscreenFormat == targetFormat
            && sharedOffscreenColor is { IsValid: true })
        {
            offscreenColor = sharedOffscreenColor;
            offscreenTarget = sharedOffscreenTarget;
            if (useExternal)
                EnsureExternalExportSlot(externalSlotCursor, width, height, targetFormat);
            return;
        }

        RetireSharedOffscreenTarget();

        var colorDef = new TextureDefinition(
            targetFormat,
            Smooth: false,
            Repeat: false,
            Border: false,
            Mipmaps: false,
            Usage: TextureUsage.Sampled | TextureUsage.RenderTarget);

        sharedOffscreenColor = new Texture(this, width, height, colorDef, default) { Name = "offscreen primary colour" };
        sharedOffscreenTarget = new RenderTarget(this, width, height, new Dictionary<AttachmentPoint, Texture>
        {
            { AttachmentPoint.Color0, sharedOffscreenColor }
        })
        { Name = "offscreen primary" };

        offscreenColor = sharedOffscreenColor;
        offscreenTarget = sharedOffscreenTarget;
        offscreenFormat = targetFormat;

        if (useExternal)
        {
            EnsureExternalExportSlot(externalSlotCursor, width, height, targetFormat);
            Log.Info($"[Graphics] Offscreen primary target resized to {width}x{height} ({targetFormat}, vulkan_shared).");
        }
        else
        {
            offscreenExternalHandle = null;
            Log.Info($"[Graphics] Offscreen primary target resized to {width}x{height} ({targetFormat}, shared_memory).");
        }
    }

    private bool EnsureExternalExportSlot(int slotIndex, uint width, uint height, PixelFormat format)
    {
        ref ExternalOffscreenSlot slot = ref externalOffscreenSlots[slotIndex];
        if (slot.Color is { IsValid: true }
            && slot.Width == width
            && slot.Height == height
            && slot.Format == format
            && slot.Handle.IsValid)
        {
            offscreenExternalHandle = slot.Handle;
            return true;
        }

        RetireExternalSlot(slot.Target, slot.Color);
        slot = default;

        long gen = Interlocked.Increment(ref offscreenGeneration);
        if (!TryCreateExportedOffscreenTexture(width, height, format, gen, out Texture? extColor, out ExternalTextureHandle exported, out _))
            return false;

        slot.Color = extColor;
        slot.Target = null;
        slot.Handle = exported;
        slot.Width = width;
        slot.Height = height;
        slot.Format = format;
        offscreenExternalHandle = exported;
        Log.Info($"[Graphics] Offscreen external publish slot {slotIndex} ready ({width}x{height}, {format}, gen={gen}).");
        return true;
    }

    private void UnbindAndClearOffscreen(RenderTarget? target, Texture? color)
    {
        if (target is not null)
        {
            if (ReferenceEquals(boundTarget, target))
            {
                if (renderingActive && ReferenceEquals(renderingTarget, target))
                    EndRendering();
                boundTarget = null;
                targetIsWindow = true;
            }
            if (ReferenceEquals(offscreenTarget, target))
                offscreenTarget = null;
        }

        if (color is not null && ReferenceEquals(offscreenColor, color))
            offscreenColor = null;
    }

    private void RetireOffscreenBinding(RenderTarget? target, Texture? color)
    {
        UnbindAndClearOffscreen(target, color);
        if (target is not null)
            DestroyRenderTarget(target);
        if (color is not null)
            DestroyTexture(color);
    }

    private void RetireExternalSlot(RenderTarget? target, Texture? color)
    {
        UnbindAndClearOffscreen(target, color);
        if (target is not null || color is not null)
            deferredExternalSlots.Add((target, color, EXTERNAL_RETIRE_FRAMES, Stopwatch.GetTimestamp()));
    }

    internal void FlushDeferredExternalRetirements()
    {
        long now = Stopwatch.GetTimestamp();
        for (int i = deferredExternalSlots.Count - 1; i >= 0; i--)
        {
            var entry = deferredExternalSlots[i];
            int remaining = Math.Max(0, entry.FramesLeft - 1);
            double elapsedMs = (now - entry.RetiredAtTicks) * 1000.0 / Stopwatch.Frequency;
            if (remaining <= 0 && elapsedMs >= EXTERNAL_RETIRE_MIN_MS)
            {
                if (entry.Target is not null)
                    DestroyRenderTarget(entry.Target);
                if (entry.Color is not null)
                    DestroyTexture(entry.Color);
                deferredExternalSlots.RemoveAt(i);
            }
            else
            {
                deferredExternalSlots[i] = (entry.Target, entry.Color, remaining, entry.RetiredAtTicks);
            }
        }
    }

    private void RetireSharedOffscreenTarget()
    {
        if (sharedOffscreenTarget is null && sharedOffscreenColor is null)
            return;

        RetireOffscreenBinding(sharedOffscreenTarget, sharedOffscreenColor);
        sharedOffscreenTarget = null;
        sharedOffscreenColor = null;
    }

    private void RetireAllExternalOffscreenSlots()
    {
        for (int i = 0; i < externalOffscreenSlots.Length; i++)
        {
            ref ExternalOffscreenSlot slot = ref externalOffscreenSlots[i];
            if (slot.Target is not null || slot.Color is not null)
                RetireExternalSlot(slot.Target, slot.Color);
            slot = default;
        }
    }

    private bool RecordExternalOffscreenPublish(RenderTarget target, out int publishedSlot)
    {
        publishedSlot = -1;
        if (!desiredOffscreenExternal || !SupportsExternalMemoryExport
            || target.ColorTextures.Length == 0
            || target.ColorTextures[0] is not { IsValid: true } srcColor)
        {
            return false;
        }

        uint width = srcColor.Width;
        uint height = srcColor.Height;
        PixelFormat format = offscreenFormat;
        long now = Stopwatch.GetTimestamp();
        bool sizeOrFormatChanged = lastPublishedWidth != width
            || lastPublishedHeight != height
            || lastPublishedFormat != format;

        int slotIndex = SelectExternalOffscreenSlot(now, sizeOrFormatChanged);
        if (slotIndex < 0)
        {
            offscreenPublishDeferred = true;
            return false;
        }

        offscreenPublishDeferred = false;

        if (!EnsureExternalExportSlot(slotIndex, width, height, format))
            return false;

        ref ExternalOffscreenSlot slot = ref externalOffscreenSlots[slotIndex];
        if (slot.Color is not { IsValid: true } dstColor || !slot.Handle.IsValid)
            return false;

        target.FlushPendingClears(this, null);
        Transition(srcColor, ImageLayout.TransferSrcOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferReadBit);
        Transition(dstColor, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        var copyRegion = new ImageCopy
        {
            SrcSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, 0, 0, 1),
            SrcOffset = new Offset3D(0, 0, 0),
            DstSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, 0, 0, 1),
            DstOffset = new Offset3D(0, 0, 0),
            Extent = new Extent3D(width, height, 1)
        };
        Vk.CmdCopyImage(cmd, srcColor.Image, ImageLayout.TransferSrcOptimal, dstColor.Image, ImageLayout.TransferDstOptimal, 1, in copyRegion);

        Transition(dstColor, ImageLayout.ShaderReadOnlyOptimal, PipelineStageFlags2.AllGraphicsBit | PipelineStageFlags2.ComputeShaderBit, AccessFlags2.ShaderSampledReadBit);
        Transition(srcColor, ImageLayout.ShaderReadOnlyOptimal, PipelineStageFlags2.AllGraphicsBit | PipelineStageFlags2.ComputeShaderBit, AccessFlags2.ShaderSampledReadBit);

        slot.PendingPublish = true;
        slot.LastPublishedTicks = now;
        externalSlotCursor = (slotIndex + 1) % EXTERNAL_SLOT_COUNT;
        lastPublishedWidth = width;
        lastPublishedHeight = height;
        lastPublishedFormat = format;
        publishedSlot = slotIndex;
        return true;
    }

    private int SelectExternalOffscreenSlot(long now, bool sizeOrFormatChanged)
    {
        if (sizeOrFormatChanged)
            return externalSlotCursor;

        for (int offset = 0; offset < EXTERNAL_SLOT_COUNT; offset++)
        {
            int candidate = (externalSlotCursor + offset) % EXTERNAL_SLOT_COUNT;
            long publishedTicks = externalOffscreenSlots[candidate].LastPublishedTicks;
            if (publishedTicks == 0)
                return candidate;

            double slotAgeMs = (now - publishedTicks) * 1000.0 / Stopwatch.Frequency;
            if (slotAgeMs >= EXTERNAL_SLOT_REUSE_MIN_MS)
                return candidate;
        }

        return -1;
    }

    internal static int SelectExternalSlotIndex(
        ReadOnlySpan<long> slotPublishedTicks,
        int cursor,
        long nowTicks,
        long ticksPerSecond,
        bool sizeOrFormatChanged)
    {
        int count = slotPublishedTicks.Length;
        if (count == 0)
            return -1;

        int start = ((cursor % count) + count) % count;
        if (sizeOrFormatChanged)
            return start;

        for (int offset = 0; offset < count; offset++)
        {
            int candidate = (start + offset) % count;
            long publishedTicks = slotPublishedTicks[candidate];
            if (publishedTicks == 0)
                return candidate;

            double slotAgeMs = (nowTicks - publishedTicks) * 1000.0 / ticksPerSecond;
            if (slotAgeMs >= EXTERNAL_SLOT_REUSE_MIN_MS)
                return candidate;
        }

        return -1;
    }

    private void CompleteExternalOffscreenPublish(int slotIndex)
    {
        ref ExternalOffscreenSlot slot = ref externalOffscreenSlots[slotIndex];
        if (!slot.PendingPublish)
            return;

        slot.PendingPublish = false;
        if (!slot.Handle.IsValid)
            return;

        Volatile.Read(ref offscreenExternalReady)?.Invoke(in slot.Handle);
    }

    private bool RecordOffscreenReadback(RenderTarget target)
    {
        if (target.ColorTextures.Length == 0 || target.ColorTextures[0] is not { IsValid: true } color)
            return false;

        target.FlushPendingClears(this, null);

        uint width = color.Width;
        uint height = color.Height;
        ulong bytes = (ulong)width * height * 4;
        if (bytes == 0)
            return false;

        ref OffscreenReadbackSlot slot = ref offscreenSlots[frameIndex];
        if (slot.Buffer.Handle == 0 || slot.Capacity < bytes)
        {
            if (slot.Buffer.Handle != 0)
                Frame.RetiredBuffers.Add((slot.Buffer, slot.Memory));

            (slot.Buffer, slot.Memory) = MakeHostBuffer(bytes, BufferUsageFlags.TransferDstBit);
            slot.Capacity = bytes;
        }

        Transition(color, ImageLayout.TransferSrcOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferReadBit);

        var region = new BufferImageCopy
        {
            ImageSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, 0, 0, 1),
            ImageOffset = new Offset3D(0, 0, 0),
            ImageExtent = new Extent3D(width, height, 1)
        };
        Vk.CmdCopyImageToBuffer(cmd, color.Image, ImageLayout.TransferSrcOptimal, slot.Buffer, 1, in region);
        BufferBarrier(slot.Buffer, 0, bytes, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit, PipelineStageFlags2.HostBit, AccessFlags2.HostReadBit);

        slot.Width = width;
        slot.Height = height;
        slot.Pending = true;
        return true;
    }

    private void CompleteOffscreenReadback(int index)
    {
        ref OffscreenReadbackSlot slot = ref offscreenSlots[index];
        if (!slot.Pending)
            return;

        slot.Pending = false;
        if (Volatile.Read(ref offscreenReadback) is not { } handler)
            return;

        long totalBytes = (long)slot.Width * slot.Height * 4;
        if (totalBytes <= 0 || totalBytes > int.MaxValue || slot.Memory.Mapped == null)
            return;

        handler(slot.Width, slot.Height, new ReadOnlySpan<byte>(slot.Memory.Mapped, (int)totalBytes));
    }

    private void DisposeOffscreen()
    {
        for (int i = 0; i < offscreenSlots.Length; i++)
        {
            ref OffscreenReadbackSlot slot = ref offscreenSlots[i];
            slot.Pending = false;
            if (slot.Buffer.Handle != 0)
            {
                Vk.DestroyBuffer(Device, slot.Buffer, null);
                Memory.Free(slot.Memory);
                slot.Buffer = default;
                slot.Memory = default;
                slot.Capacity = 0;
            }
        }

        RetireSharedOffscreenTarget();
        RetireAllExternalOffscreenSlots();
        for (int i = 0; i < deferredExternalSlots.Count; i++)
        {
            var entry = deferredExternalSlots[i];
            if (entry.Target is not null)
                DestroyRenderTarget(entry.Target);
            if (entry.Color is not null)
                DestroyTexture(entry.Color);
        }
        deferredExternalSlots.Clear();
        offscreenTarget = null;
        offscreenColor = null;
        offscreenExternalHandle = null;
    }
}
