using System.Numerics;

using Horizon.Graphics.Vulkan;

using Silk.NET.Vulkan;

using Buffer = Silk.NET.Vulkan.Buffer;

namespace Horizon.Graphics;

/// <summary>
/// What goes into the command buffer, which is draws, dispatches, barriers, clears, copies, uploads and read backs, and the
/// rendering instances and image layouts those have to be wrapped in, which is the one thing Vulkan makes you do
/// that OpenGL did for you.
/// </summary>
public sealed unsafe partial class GraphicsDevice
{
    // What the bound target is to be cleared to the moment it is next drawn into, see Clear
    private Vector4? windowPendingClear;

    /* Drawing */

    /// <summary>Draws vertices out of the bound vertex array in order, without indices (or out of nothing, for a shader that makes them up).</summary>
    public void Draw(Topology topology, uint vertexCount, uint firstVertex = 0)
    {
        if (!PrepareDraw(topology)) return;

        Vk.CmdDraw(cmd, vertexCount, 1, firstVertex, 0);
        Statistics.Counting.DrawCalls++;
        Statistics.Counting.Instances++;
    }

    /// <summary>Draws vertices out of the bound vertex array, by their indices.</summary>
    public void DrawIndexed(Topology topology, uint indexCount, uint firstIndex = 0)
    {
        if (!PrepareDraw(topology)) return;

        Vk.CmdDrawIndexed(cmd, indexCount, 1, firstIndex, 0, 0);
        Statistics.Counting.DrawCalls++;
        Statistics.Counting.Instances++;
    }

    /// <summary>Draws the bound vertex array's indices so many times, each with its instance number, starting at a first instance.</summary>
    public void DrawIndexedInstanced(Topology topology, uint indexCount, uint instanceCount, uint firstInstance = 0)
    {
        if (instanceCount == 0 || !PrepareDraw(topology)) return;

        Vk.CmdDrawIndexed(cmd, indexCount, instanceCount, 0, 0, firstInstance);
        Statistics.Counting.DrawCalls++;
        Statistics.Counting.Instances += (int)instanceCount;
    }

    /// <summary>Draws so many vertices (made up by the shader, or out of the bound array) so many times, starting at a first instance.</summary>
    public void DrawInstanced(Topology topology, uint vertexCount, uint instanceCount, uint firstInstance = 0)
    {
        if (instanceCount == 0 || !PrepareDraw(topology)) return;

        Vk.CmdDraw(cmd, vertexCount, instanceCount, 0, firstInstance);
        Statistics.Counting.DrawCalls++;
        Statistics.Counting.Instances += (int)instanceCount;
    }

    /// <summary>Draws <paramref name="instanceCount"/> instanced quads using the shared 12-byte quad index buffer (0,1,2,0,2,3).</summary>
    public void DrawQuadInstanced(uint instanceCount, uint firstInstance = 0)
    {
        if (instanceCount == 0 || !PrepareDraw(Topology.Triangles)) return;

        BindIndexBufferCached(quadIndexBuffer, 0, IndexType.Uint16);
        Vk.CmdDrawIndexed(cmd, 6, instanceCount, 0, 0, firstInstance);
        Statistics.Counting.DrawCalls++;
        Statistics.Counting.Instances += (int)instanceCount;
    }

    /// <summary>Draws one <c>VkDrawIndexedIndirectCommand</c> (20 bytes) of instanced quads using the shared quad index buffer.</summary>
    public void DrawQuadIndirect(GpuBuffer command, nint offset = 0)
    {
        if (!command.IsValid || command.Buffer.Handle == 0) return;
        if (!PrepareDraw(Topology.Triangles)) return;

        BindIndexBufferCached(quadIndexBuffer, 0, IndexType.Uint16);
        Vk.CmdDrawIndexedIndirect(cmd, command.Buffer, (ulong)offset, 1, 20);
        command.LastUse = NextSubmission;
        Statistics.Counting.DrawCalls++;
    }

    /// <summary>Draws <c>VkDrawIndexedIndirectCommand</c> entries (20 bytes each) of instanced quads using the shared quad index buffer.</summary>
    public void DrawQuadIndirectCount(GpuBuffer commands, nint commandsOffset, GpuBuffer count, nint countOffset, uint maxDraws)
    {
        if (maxDraws == 0 || !commands.IsValid || !count.IsValid || commands.Buffer.Handle == 0 || count.Buffer.Handle == 0) return;
        if (!PrepareDraw(Topology.Triangles)) return;

        BindIndexBufferCached(quadIndexBuffer, 0, IndexType.Uint16);
        if (Context.HasDrawIndirectCount)
        {
            Vk.CmdDrawIndexedIndirectCount(cmd, commands.Buffer, (ulong)commandsOffset, count.Buffer, (ulong)countOffset, maxDraws, 20);
        }
        else if (Context.HasMultiDrawIndirect || maxDraws == 1)
        {
            Vk.CmdDrawIndexedIndirect(cmd, commands.Buffer, (ulong)commandsOffset, maxDraws, 20);
        }
        else
        {
            for (uint draw = 0; draw < maxDraws; draw++)
                Vk.CmdDrawIndexedIndirect(cmd, commands.Buffer, (ulong)commandsOffset + draw * 20, 1, 20);
        }

        commands.LastUse = count.LastUse = NextSubmission;
        Statistics.Counting.DrawCalls++;
    }

    /// <summary>
    /// Draws whatever the commands in a buffer say (VkDrawIndirectCommand, 16 bytes each), as many of them as another
    /// buffer says there are. For draws a compute pass worked out, see tilemap_cull.slang.
    /// <para>
    /// A card that can't take the count out of a buffer (MoltenVK, so every Mac) draws all of <paramref name="maxDraws"/>
    /// instead, so whoever fills the commands in has to fill every one of them in, with no instances for a draw that
    /// isn't wanted. The tile map does. Without this the call did nothing at all there and a map had no tiles.
    /// </para>
    /// </summary>
    public void DrawIndirectCount(Topology topology, GpuBuffer commands, nint commandsOffset, GpuBuffer count, nint countOffset, uint maxDraws)
    {
        if (maxDraws == 0 || !commands.IsValid || !count.IsValid || commands.Buffer.Handle == 0 || count.Buffer.Handle == 0) return;
        if (!PrepareDraw(topology)) return;

        if (Context.HasDrawIndirectCount)
        {
            Vk.CmdDrawIndirectCount(cmd, commands.Buffer, (ulong)commandsOffset, count.Buffer, (ulong)countOffset, maxDraws, 16);
        }
        else if (Context.HasMultiDrawIndirect || maxDraws == 1)
        {
            Vk.CmdDrawIndirect(cmd, commands.Buffer, (ulong)commandsOffset, maxDraws, 16);
        }
        else
        {
            // Not even several at once, so one after the other
            for (uint draw = 0; draw < maxDraws; draw++)
                Vk.CmdDrawIndirect(cmd, commands.Buffer, (ulong)commandsOffset + draw * 16, 1, 16);
        }

        commands.LastUse = count.LastUse = NextSubmission;
        Statistics.Counting.DrawCalls++;
    }

    /// <summary>Draws what one VkDrawIndirectCommand in a buffer says, for a draw whose instance count a shader filled in.</summary>
    public void DrawIndirect(Topology topology, GpuBuffer command, nint offset = 0)
    {
        if (!command.IsValid || command.Buffer.Handle == 0) return;
        if (!PrepareDraw(topology)) return;

        Vk.CmdDrawIndirect(cmd, command.Buffer, (ulong)offset, 1, 16);
        command.LastUse = NextSubmission;
        Statistics.Counting.DrawCalls++;
    }

    /// <summary>Fills a stretch of a buffer with a value, in order with the draws. For zeroing the counters a compute pass adds to.</summary>
    public void FillBuffer(GpuBuffer buffer, uint value, nint offset = 0, nuint bytes = 0)
    {
        if (!buffer.IsValid || buffer.Buffer.Handle == 0) return;

        EndRendering();
        GlobalBarrier(PipelineStageFlags2.AllCommandsBit, AccessFlags2.MemoryReadBit | AccessFlags2.MemoryWriteBit, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);
        Vk.CmdFillBuffer(cmd, buffer.Buffer, (ulong)offset, bytes == 0 ? Vk.WholeSize : bytes, value);
        GlobalBarrier(PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit, PipelineStageFlags2.AllCommandsBit, AccessFlags2.MemoryReadBit | AccessFlags2.MemoryWriteBit);
        buffer.LastUse = NextSubmission;
    }

    /// <summary>
    /// Copies a stretch of one buffer into another on the GPU, in order with the draws. For a buffer that has to grow
    /// without everything in it being sent up again (the voxel world, made bigger while it's being played in).
    /// </summary>
    public void CopyBuffer(GpuBuffer from, GpuBuffer to, nuint bytes, nint fromOffset = 0, nint toOffset = 0)
    {
        if (bytes == 0 || !from.IsValid || !to.IsValid || from.Buffer.Handle == 0 || to.Buffer.Handle == 0) return;
        if ((ulong)fromOffset + bytes > from.Size || (ulong)toOffset + bytes > to.Size)
            throw new ArgumentOutOfRangeException(nameof(bytes), $"{bytes} bytes don't fit, from {fromOffset} of {from.Size} to {toOffset} of {to.Size}.");

        EndRendering();
        GlobalBarrier(PipelineStageFlags2.AllCommandsBit, AccessFlags2.MemoryReadBit | AccessFlags2.MemoryWriteBit, PipelineStageFlags2.TransferBit, AccessFlags2.TransferReadBit | AccessFlags2.TransferWriteBit);
        var region = new BufferCopy((ulong)fromOffset, (ulong)toOffset, bytes);
        Vk.CmdCopyBuffer(cmd, from.Buffer, to.Buffer, 1, in region);
        GlobalBarrier(PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit, PipelineStageFlags2.AllCommandsBit, AccessFlags2.MemoryReadBit | AccessFlags2.MemoryWriteBit);
        from.LastUse = NextSubmission;
        to.LastUse = NextSubmission;
    }

    /// <summary>Fills a texture with a colour, whatever is bound. For the pictures that are blended into themselves and have to start empty.</summary>
    public void ClearTexture(Texture texture, Vector4 color)
    {
        if (!texture.IsValid) return;
        ClearImageNow(texture, color);
    }

    /* Compute */

    /// <summary>Runs the bound compute shader over so many work groups.</summary>
    public void Dispatch(uint groupsX, uint groupsY = 1, uint groupsZ = 1)
    {
        if (!PrepareDispatch()) return;

        Vk.CmdDispatch(cmd, groupsX, groupsY, groupsZ);
        Statistics.Counting.Dispatches++;
    }

    /// <summary>Maps engine <see cref="BarrierTargets"/> to narrow Vulkan Synchronization2 stage and access masks.</summary>
    internal static (PipelineStageFlags2 SrcStage, AccessFlags2 SrcAccess, PipelineStageFlags2 DstStage, AccessFlags2 DstAccess) BarrierMasks(BarrierTargets targets)
    {
        PipelineStageFlags2 srcStage = PipelineStageFlags2.None;
        AccessFlags2 srcAccess = AccessFlags2.None;
        PipelineStageFlags2 dstStage = PipelineStageFlags2.None;
        AccessFlags2 dstAccess = AccessFlags2.None;

        if ((targets & (BarrierTargets.ShaderImages | BarrierTargets.ShaderStorage)) != 0)
        {
            srcStage |= PipelineStageFlags2.ComputeShaderBit;
            srcAccess |= AccessFlags2.ShaderWriteBit | AccessFlags2.ShaderStorageWriteBit;
            dstStage |= PipelineStageFlags2.ComputeShaderBit | PipelineStageFlags2.FragmentShaderBit | PipelineStageFlags2.VertexShaderBit;
            dstAccess |= AccessFlags2.ShaderReadBit | AccessFlags2.ShaderSampledReadBit | AccessFlags2.ShaderStorageReadBit | AccessFlags2.ShaderStorageWriteBit;
        }

        if ((targets & BarrierTargets.BufferUpdate) != 0)
        {
            srcStage |= PipelineStageFlags2.TransferBit;
            srcAccess |= AccessFlags2.TransferWriteBit;
            dstStage |= PipelineStageFlags2.ComputeShaderBit | PipelineStageFlags2.FragmentShaderBit | PipelineStageFlags2.VertexShaderBit;
            dstAccess |= AccessFlags2.ShaderReadBit | AccessFlags2.ShaderStorageReadBit | AccessFlags2.UniformReadBit;
        }

        if ((targets & BarrierTargets.VertexAttributes) != 0)
        {
            if (srcStage == PipelineStageFlags2.None)
            {
                srcStage = PipelineStageFlags2.ComputeShaderBit;
                srcAccess = AccessFlags2.ShaderWriteBit | AccessFlags2.ShaderStorageWriteBit;
            }

            dstStage |= PipelineStageFlags2.DrawIndirectBit | PipelineStageFlags2.VertexInputBit;
            dstAccess |= AccessFlags2.VertexAttributeReadBit | AccessFlags2.IndexReadBit | AccessFlags2.IndirectCommandReadBit;
        }

        if ((targets & BarrierTargets.Indirect) != 0)
        {
            srcStage |= PipelineStageFlags2.DrawIndirectBit;
            dstStage |= PipelineStageFlags2.ComputeShaderBit;
            dstAccess |= AccessFlags2.ShaderStorageWriteBit;
        }

        if (srcStage == PipelineStageFlags2.None)
        {
            srcStage = PipelineStageFlags2.AllCommandsBit;
            srcAccess = AccessFlags2.MemoryWriteBit;
            dstStage = PipelineStageFlags2.AllCommandsBit;
            dstAccess = AccessFlags2.MemoryReadBit | AccessFlags2.MemoryWriteBit;
        }

        return (srcStage, srcAccess, dstStage, dstAccess);
    }

    /// <summary>Has what shaders wrote be there for whoever reads it next.</summary>
    public void Barrier(BarrierTargets targets)
    {
        EndRendering();

        var (srcStage, srcAccess, dstStage, dstAccess) = BarrierMasks(targets);
        GlobalBarrier(srcStage, srcAccess, dstStage, dstAccess);

        // The barrier above already made compute image writes visible; clear LastAccess so a subsequent
        // compute dispatch in General layout skips a redundant image barrier, while sampling as a texture still
        // transitions General -> ShaderReadOnlyOptimal.
        foreach (Texture? image in boundImages)
        {
            if (image is { IsValid: true })
            {
                image.LastStage = PipelineStageFlags2.ComputeShaderBit;
                image.LastAccess = AccessFlags2.None;
            }
        }
    }

    private void BufferBarrier(Buffer buffer, ulong offset, ulong size, PipelineStageFlags2 srcStage, AccessFlags2 srcAccess, PipelineStageFlags2 dstStage, AccessFlags2 dstAccess)
    {
        var barrier = new BufferMemoryBarrier2
        {
            SType = StructureType.BufferMemoryBarrier2,
            SrcStageMask = srcStage,
            SrcAccessMask = srcAccess,
            DstStageMask = dstStage,
            DstAccessMask = dstAccess,
            SrcQueueFamilyIndex = Vk.QueueFamilyIgnored,
            DstQueueFamilyIndex = Vk.QueueFamilyIgnored,
            Buffer = buffer,
            Offset = offset,
            Size = size
        };

        var dependency = new DependencyInfo
        {
            SType = StructureType.DependencyInfo,
            BufferMemoryBarrierCount = 1,
            PBufferMemoryBarriers = &barrier
        };

        Vk.CmdPipelineBarrier2(cmd, in dependency);
        Statistics.Counting.Barriers++;
    }

    private static (PipelineStageFlags2 Stages, AccessFlags2 ReadWriteAccess, AccessFlags2 WriteAccessOnly) BufferStageAndAccess(BufferUsage usage)
    {
        PipelineStageFlags2 stages = PipelineStageFlags2.TransferBit;
        AccessFlags2 access = AccessFlags2.TransferReadBit | AccessFlags2.TransferWriteBit;
        AccessFlags2 writeOnly = AccessFlags2.TransferWriteBit;

        if ((usage & BufferUsage.Vertex) != 0)
        {
            stages |= PipelineStageFlags2.VertexInputBit;
            access |= AccessFlags2.VertexAttributeReadBit;
        }
        if ((usage & BufferUsage.Index) != 0)
        {
            stages |= PipelineStageFlags2.VertexInputBit;
            access |= AccessFlags2.IndexReadBit;
        }
        if ((usage & BufferUsage.Indirect) != 0)
        {
            stages |= PipelineStageFlags2.DrawIndirectBit;
            access |= AccessFlags2.IndirectCommandReadBit;
        }
        if ((usage & BufferUsage.Uniform) != 0)
        {
            stages |= PipelineStageFlags2.AllGraphicsBit | PipelineStageFlags2.ComputeShaderBit;
            access |= AccessFlags2.UniformReadBit;
        }
        if ((usage & BufferUsage.Storage) != 0)
        {
            stages |= PipelineStageFlags2.AllGraphicsBit | PipelineStageFlags2.ComputeShaderBit;
            access |= AccessFlags2.ShaderStorageReadBit | AccessFlags2.ShaderStorageWriteBit;
            writeOnly |= AccessFlags2.ShaderStorageWriteBit;
        }

        return (stages, access, writeOnly);
    }

    private void GlobalBarrier(PipelineStageFlags2 srcStage, AccessFlags2 srcAccess, PipelineStageFlags2 dstStage, AccessFlags2 dstAccess)
    {
        var barrier = new MemoryBarrier2
        {
            SType = StructureType.MemoryBarrier2,
            SrcStageMask = srcStage,
            SrcAccessMask = srcAccess,
            DstStageMask = dstStage,
            DstAccessMask = dstAccess
        };

        var dependency = new DependencyInfo
        {
            SType = StructureType.DependencyInfo,
            MemoryBarrierCount = 1,
            PMemoryBarriers = &barrier
        };

        Vk.CmdPipelineBarrier2(cmd, in dependency);
        Statistics.Counting.Barriers++;
    }

    /* Layouts and rendering instances */

    private static ImageMemoryBarrier2 BuildImageBarrier(Texture texture, ImageLayout layout, PipelineStageFlags2 stage, AccessFlags2 access) => new()
    {
        SType = StructureType.ImageMemoryBarrier2,
        SrcStageMask = texture.LastStage,
        SrcAccessMask = texture.LastAccess,
        DstStageMask = stage,
        DstAccessMask = access,
        OldLayout = texture.Layout,
        NewLayout = layout,
        SrcQueueFamilyIndex = Vk.QueueFamilyIgnored,
        DstQueueFamilyIndex = Vk.QueueFamilyIgnored,
        Image = texture.Image,
        SubresourceRange = new ImageSubresourceRange(texture.Aspect, 0, texture.MipLevels, 0, 1)
    };

    private void EmitImageBarriers(ImageMemoryBarrier2* barriers, uint count)
    {
        var dependency = new DependencyInfo
        {
            SType = StructureType.DependencyInfo,
            ImageMemoryBarrierCount = count,
            PImageMemoryBarriers = barriers
        };

        Vk.CmdPipelineBarrier2(cmd, in dependency);
        Statistics.Counting.Barriers++;
    }

    /// <summary>
    /// Moves an image to a layout, with a barrier from whatever last touched it. Ends the rendering instance if one
    /// is on, barriers can't go inside one. For whoever records their own commands.
    /// </summary>
    public void Transition(Texture texture, ImageLayout layout, PipelineStageFlags2 stage, AccessFlags2 access)
    {
        if (!texture.IsValid || texture.Image.Handle == 0) return;

        bool sameLayout = texture.Layout == layout;
        bool readAfterRead = (texture.LastAccess & WriteAccess) == 0 && (access & WriteAccess) == 0;
        if (sameLayout && readAfterRead && texture.Layout != ImageLayout.Undefined)
        {
            texture.LastStage |= stage;
            texture.LastAccess |= access;
            return;
        }

        EndRendering();
        texture.Owner?.FlushPendingClears(this, texture);

        ImageMemoryBarrier2 barrier = BuildImageBarrier(texture, layout, stage, access);
        EmitImageBarriers(&barrier, 1);

        texture.Layout = layout;
        texture.LastStage = stage;
        texture.LastAccess = access;
    }

    private void TransitionSwapchainImage(int index, ImageLayout layout, PipelineStageFlags2 stage, AccessFlags2 access)
    {
        ImageLayout old = swapchain.Layouts[index];
        if (old == layout) return;

        EndRendering();

        // ImageAvailable is waited on at ColorAttachmentOutputBit | TransferBit; the first transition after acquire
        // must use that same stage mask as SrcStageMask (never TopOfPipeBit) so the layout transition waits on acquire
        bool fromAcquire = old is ImageLayout.Undefined or ImageLayout.PresentSrcKhr;
        var barrier = new ImageMemoryBarrier2
        {
            SType = StructureType.ImageMemoryBarrier2,
            SrcStageMask = fromAcquire ? PipelineStageFlags2.ColorAttachmentOutputBit | PipelineStageFlags2.TransferBit : PipelineStageFlags2.AllCommandsBit,
            SrcAccessMask = fromAcquire ? AccessFlags2.None : AccessFlags2.MemoryWriteBit | AccessFlags2.MemoryReadBit,
            DstStageMask = stage,
            DstAccessMask = access,
            OldLayout = old,
            NewLayout = layout,
            SrcQueueFamilyIndex = Vk.QueueFamilyIgnored,
            DstQueueFamilyIndex = Vk.QueueFamilyIgnored,
            Image = swapchain.Images[index],
            SubresourceRange = new ImageSubresourceRange(ImageAspectFlags.ColorBit, 0, 1, 0, 1)
        };

        var dependency = new DependencyInfo
        {
            SType = StructureType.DependencyInfo,
            ImageMemoryBarrierCount = 1,
            PImageMemoryBarriers = &barrier
        };

        Vk.CmdPipelineBarrier2(cmd, in dependency);
        swapchain.Layouts[index] = layout;
    }

    /// <summary>Helper method to begin rendering into the bound target if it hasn't been begun, with whatever clears are pending.</summary>
    private void EnsureRendering()
    {
        if (renderingActive) return;

        var colors = stackalloc RenderingAttachmentInfo[ShaderPreprocessor.TEXTURE_BINDINGS];
        uint colorCount;
        RenderingAttachmentInfo depth = default, stencil = default;
        bool hasDepth = false, hasStencil = false;
        Extent2D extent;

        if (targetIsWindow)
        {
            int index = swapchain.Current;
            // The swapchain picture is a fresh one every frame, whatever it was cleared to is the load op
            TransitionSwapchainImage(index, ImageLayout.ColorAttachmentOptimal, PipelineStageFlags2.ColorAttachmentOutputBit, AccessFlags2.ColorAttachmentWriteBit | AccessFlags2.ColorAttachmentReadBit);

            colors[0] = Attachment(swapchain.Views[index], windowPendingClear);
            windowPendingClear = null;
            colorCount = 1;
            extent = swapchain.Extent;
        }
        else
        {
            RenderTarget target = boundTarget!;
            colorCount = (uint)target.ColorFormats.Length;

            // Batch all attachment transitions into one barrier without flushing pending clears, so vkCmdBeginRendering
            // executes deferred clears natively via AttachmentLoadOp.Clear instead of extra transfer clears + Load
            var barriers = stackalloc ImageMemoryBarrier2[ShaderPreprocessor.TEXTURE_BINDINGS + 1];
            uint barrierCount = 0;

            const PipelineStageFlags2 colorStage = PipelineStageFlags2.ColorAttachmentOutputBit;
            const AccessFlags2 colorAccess = AccessFlags2.ColorAttachmentWriteBit | AccessFlags2.ColorAttachmentReadBit;
            for (int i = 0; i < colorCount; i++)
            {
                Texture? texture = target.ColorTextures[i];
                if (texture is null)
                {
                    colors[i] = new RenderingAttachmentInfo { SType = StructureType.RenderingAttachmentInfo, LoadOp = AttachmentLoadOp.DontCare, StoreOp = AttachmentStoreOp.DontCare };
                    continue;
                }

                if (texture.IsValid && texture.Image.Handle != 0)
                {
                    barriers[barrierCount++] = BuildImageBarrier(texture, ImageLayout.ColorAttachmentOptimal, colorStage, colorAccess);
                    texture.Layout = ImageLayout.ColorAttachmentOptimal;
                    texture.LastStage = colorStage;
                    texture.LastAccess = colorAccess;
                }

                colors[i] = Attachment(texture.View, target.PendingColor[i], target.PendingDiscard[i]);
                target.PendingColor[i] = null;
                target.PendingDiscard[i] = false;
            }

            if (target.DepthTexture is { } depthTexture)
            {
                const PipelineStageFlags2 depthStage = PipelineStageFlags2.EarlyFragmentTestsBit | PipelineStageFlags2.LateFragmentTestsBit;
                const AccessFlags2 depthAccess = AccessFlags2.DepthStencilAttachmentWriteBit | AccessFlags2.DepthStencilAttachmentReadBit;
                if (depthTexture.IsValid && depthTexture.Image.Handle != 0)
                {
                    barriers[barrierCount++] = BuildImageBarrier(depthTexture, ImageLayout.DepthStencilAttachmentOptimal, depthStage, depthAccess);
                    depthTexture.Layout = ImageLayout.DepthStencilAttachmentOptimal;
                    depthTexture.LastStage = depthStage;
                    depthTexture.LastAccess = depthAccess;
                }

                depth = new RenderingAttachmentInfo
                {
                    SType = StructureType.RenderingAttachmentInfo,
                    ImageView = depthTexture.View,
                    ImageLayout = ImageLayout.DepthStencilAttachmentOptimal,
                    LoadOp = target.PendingDepth ? AttachmentLoadOp.Clear : AttachmentLoadOp.Load,
                    StoreOp = AttachmentStoreOp.Store,
                    ClearValue = new ClearValue { DepthStencil = new ClearDepthStencilValue(target.PendingDepthValue, (uint)target.PendingStencilValue) }
                };
                hasDepth = true;

                if (target.HasStencil)
                {
                    stencil = depth;
                    hasStencil = true;
                }

                target.PendingDepth = false;
            }

            if (barrierCount > 0)
                EmitImageBarriers(barriers, barrierCount);

            extent = new Extent2D(target.Width, target.Height);
        }

        var info = new RenderingInfo
        {
            SType = StructureType.RenderingInfo,
            RenderArea = new Rect2D(new Offset2D(0, 0), extent),
            LayerCount = 1,
            ColorAttachmentCount = colorCount,
            PColorAttachments = colors,
            PDepthAttachment = hasDepth ? &depth : null,
            PStencilAttachment = hasStencil ? &stencil : null
        };

        Vk.CmdBeginRendering(cmd, in info);
        renderingActive = true;
        renderingTarget = boundTarget;
        renderingWindow = targetIsWindow;
        // Vulkan 1.3 dynamic state persists across dynamic rendering instances; only re-clamp scissor if target extent changed.
        if (!customScissor && (extent.Width != lastScissorTargetW || extent.Height != lastScissorTargetH))
            scissorDirty = true;
    }

    private static RenderingAttachmentInfo Attachment(ImageView view, Vector4? clear, bool discard = false) => new()
    {
        SType = StructureType.RenderingAttachmentInfo,
        ImageView = view,
        ImageLayout = ImageLayout.ColorAttachmentOptimal,
        LoadOp = clear.HasValue ? AttachmentLoadOp.Clear : discard ? AttachmentLoadOp.DontCare : AttachmentLoadOp.Load,
        StoreOp = AttachmentStoreOp.Store,
        ClearValue = clear.HasValue ? new ClearValue { Color = new ClearColorValue(clear.Value.X, clear.Value.Y, clear.Value.Z, clear.Value.W) } : default
    };

    /// <summary>
    /// Marks the bound offscreen render target's colour attachments as <see cref="AttachmentLoadOp.DontCare"/> for the
    /// next rendering instance, avoiding an unnecessary attachment load before an opaque full-screen overwrite.
    /// </summary>
    public void DiscardBoundTarget()
    {
        if (renderingActive || targetIsWindow || boundTarget is not { } target) return;

        for (int i = 0; i < target.ColorTextures.Length; i++)
        {
            if (target.ColorTextures[i] is null) continue;
            target.PendingColor[i] = null;
            target.PendingDiscard[i] = true;
        }
    }

    /// <summary>
    /// Ends the rendering instance, if one is on. Everything that isn't a draw does this itself, it is here for
    /// whoever records commands of their own. The next draw begins one again.
    /// </summary>
    public void EndRendering()
    {
        if (!renderingActive) return;

        Vk.CmdEndRendering(cmd);
        renderingActive = false;
        renderingTarget = null;
    }

    /* Clears */

    /// <summary>Wipes the bound target (the window, or a render target bound by somebody else).</summary>
    public void Clear(ClearTargets targets)
    {
        if (targetIsWindow)
        {
            if (!Frame.HasImage || (targets & ClearTargets.Color) == 0) return;

            if (renderingActive && renderingWindow) ClearAttachmentsNow([0], clearColor, false, false, 1.0f, 0);
            else windowPendingClear = clearColor;
            return;
        }

        RenderTarget target = boundTarget!;
        bool color = (targets & ClearTargets.Color) != 0;
        bool depth = (targets & ClearTargets.Depth) != 0 && target.DepthTexture is not null;
        bool stencil = (targets & ClearTargets.Stencil) != 0 && target.HasStencil;

        if (renderingActive && ReferenceEquals(renderingTarget, target))
        {
            // On the stack, a clear in the middle of a pass used to make a list on the heap to count to four with
            Span<int> attachments = stackalloc int[ShaderPreprocessor.TEXTURE_BINDINGS];
            int count = 0;
            if (color)
            {
                for (int i = 0; i < target.ColorTextures.Length; i++)
                {
                    if (target.ColorTextures[i] is not null) attachments[count++] = i;
                }
            }

            ClearAttachmentsNow(attachments[..count], clearColor, depth, stencil, 1.0f, 0);
            return;
        }

        if (color)
        {
            for (int i = 0; i < target.ColorTextures.Length; i++)
            {
                if (target.ColorTextures[i] is not null)
                {
                    target.PendingColor[i] = clearColor;
                    target.PendingDiscard[i] = false;
                }
            }
        }
        if (depth || stencil)
        {
            target.PendingDepth = true;
            target.PendingDepthValue = 1.0f;
            target.PendingStencilValue = 0;
        }
    }

    /// <summary>Fills one colour attachment of a render target, whatever is bound.</summary>
    public void ClearColorAttachment(RenderTarget target, int attachment, Vector4 color)
    {
        if (!target.IsValid || attachment < 0 || attachment >= target.ColorTextures.Length || target.ColorTextures[attachment] is not { } texture) return;

        if (!targetIsWindow && ReferenceEquals(boundTarget, target))
        {
            if (renderingActive && ReferenceEquals(renderingTarget, target)) ClearAttachmentsNow([attachment], color, false, false, 1.0f, 0);
            else
            {
                target.PendingColor[attachment] = color;
                target.PendingDiscard[attachment] = false;
            }
            return;
        }

        ClearImageNow(texture, color);
    }

    /// <summary>Wipes the depth and the stencil of a render target, whatever is bound.</summary>
    public void ClearDepthStencil(RenderTarget target, float depth = 1.0f, int stencil = 0)
    {
        if (!target.IsValid || target.DepthTexture is not { } texture) return;

        if (!targetIsWindow && ReferenceEquals(boundTarget, target))
        {
            if (renderingActive && ReferenceEquals(renderingTarget, target)) ClearAttachmentsNow([], Vector4.Zero, true, target.HasStencil, depth, stencil);
            else
            {
                target.PendingDepth = true;
                target.PendingDepthValue = depth;
                target.PendingStencilValue = stencil;
            }
            return;
        }

        ClearDepthImageNow(texture, depth, stencil);
    }

    private void ClearAttachmentsNow(ReadOnlySpan<int> colorAttachments, Vector4 color, bool depth, bool stencil, float depthValue, int stencilValue)
    {
        var clears = stackalloc ClearAttachment[ShaderPreprocessor.TEXTURE_BINDINGS + 1];
        uint count = 0;

        foreach (int attachment in colorAttachments)
        {
            clears[count++] = new ClearAttachment
            {
                AspectMask = ImageAspectFlags.ColorBit,
                ColorAttachment = (uint)attachment,
                ClearValue = new ClearValue { Color = new ClearColorValue(color.X, color.Y, color.Z, color.W) }
            };
        }

        if (depth || stencil)
        {
            clears[count++] = new ClearAttachment
            {
                AspectMask = (depth ? ImageAspectFlags.DepthBit : 0) | (stencil ? ImageAspectFlags.StencilBit : 0),
                ClearValue = new ClearValue { DepthStencil = new ClearDepthStencilValue(depthValue, (uint)stencilValue) }
            };
        }

        if (count == 0) return;

        var rect = new ClearRect
        {
            Rect = new Rect2D(new Offset2D(0, 0), new Extent2D(viewportWidth, viewportHeight)),
            BaseArrayLayer = 0,
            LayerCount = 1
        };

        Vk.CmdClearAttachments(cmd, count, clears, 1, in rect);
    }

    internal void ClearImageNow(Texture texture, Vector4 color)
    {
        Transition(texture, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        var value = new ClearColorValue(color.X, color.Y, color.Z, color.W);
        var range = new ImageSubresourceRange(ImageAspectFlags.ColorBit, 0, texture.MipLevels, 0, 1);
        Vk.CmdClearColorImage(cmd, texture.Image, ImageLayout.TransferDstOptimal, in value, 1, in range);
    }

    internal void ClearDepthImageNow(Texture texture, float depth, int stencil)
    {
        Transition(texture, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        var value = new ClearDepthStencilValue(depth, (uint)stencil);
        var range = new ImageSubresourceRange(texture.Aspect, 0, 1, 0, 1);
        Vk.CmdClearDepthStencilImage(cmd, texture.Image, ImageLayout.TransferDstOptimal, in value, 1, in range);
    }

    /// <summary>Helper method to do the clears a target was asked for and never got round to, because nothing was drawn into it after.</summary>
    private void FlushPendingClears(RenderTarget target) => target.FlushPendingClears(this, null);

    /* Copies */

    /// <summary>
    /// Copies the colours of the window as they are right now into the first attachment of a render target, stretched
    /// to fit if the two aren't the same size. Whatever is bound stays bound.
    /// </summary>
    public void CopyWindow(RenderTarget into, uint windowWidth, uint windowHeight, uint width, uint height)
    {
        // The scene drawn small (or the offscreen primary target) is what the window is so far
        if ((sceneTarget ?? (offscreenEnabled ? offscreenTarget : null)) is { } scene)
        {
            if (into.ColorTextures.Length > 0)
                CopySceneTarget(scene, into, width, height);
            return;
        }

        if (!Frame.HasImage || swapchain.Current < 0 || into.ColorTextures.Length == 0 || into.ColorTextures[0] is not { } destination) return;

        EndRendering();
        int index = swapchain.Current;

        // Whatever the window was cleared to but hadn't been drawn into yet is what there is to copy
        if (windowPendingClear is { } pending)
        {
            TransitionSwapchainImage(index, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);
            var value = new ClearColorValue(pending.X, pending.Y, pending.Z, pending.W);
            var range = new ImageSubresourceRange(ImageAspectFlags.ColorBit, 0, 1, 0, 1);
            Vk.CmdClearColorImage(cmd, swapchain.Images[index], ImageLayout.TransferDstOptimal, in value, 1, in range);
            windowPendingClear = null;
        }

        TransitionSwapchainImage(index, ImageLayout.TransferSrcOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferReadBit);
        Transition(destination, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        var blit = new ImageBlit
        {
            SrcSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, 0, 0, 1),
            DstSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, 0, 0, 1)
        };
        blit.SrcOffsets[0] = new Offset3D(0, 0, 0);
        blit.SrcOffsets[1] = new Offset3D((int)Math.Min(windowWidth, WindowImageWidth), (int)Math.Min(windowHeight, WindowImageHeight), 1);
        blit.DstOffsets[0] = new Offset3D(0, 0, 0);
        blit.DstOffsets[1] = new Offset3D((int)Math.Min(width, destination.Width), (int)Math.Min(height, destination.Height), 1);

        Vk.CmdBlitImage(cmd, swapchain.Images[index], ImageLayout.TransferSrcOptimal, destination.Image, ImageLayout.TransferDstOptimal, 1, in blit, Filter.Linear);

        TransitionSwapchainImage(index, ImageLayout.ColorAttachmentOptimal, PipelineStageFlags2.ColorAttachmentOutputBit, AccessFlags2.ColorAttachmentWriteBit | AccessFlags2.ColorAttachmentReadBit);
    }

    /// <summary>
    /// Copies a box of texels from one texture into another on the GPU, nothing coming back to the CPU for it. Both
    /// have to be the same format and the box has to fit in both. It happens in order with the draws, what was drawn
    /// with the destination before reads the old texels, and both are left as transfer images for whoever reads
    /// them next to move on from. A texture atlas that has outgrown its texture copies itself into the bigger one
    /// this way instead of sending the whole thing up again.
    /// </summary>
    public void CopyTexels(Texture source, int sourceX, int sourceY, Texture destination, int destinationX, int destinationY, uint width, uint height)
    {
        if (!source.IsValid || !destination.IsValid || width == 0 || height == 0) return;
        if (sourceX < 0 || sourceY < 0 || destinationX < 0 || destinationY < 0
            || sourceX + width > source.Width || sourceY + height > source.Height
            || destinationX + width > destination.Width || destinationY + height > destination.Height)
            throw new ArgumentOutOfRangeException(nameof(width), $"A {width} by {height} copy from {sourceX},{sourceY} of a {source.Width} by {source.Height} texture to {destinationX},{destinationY} of a {destination.Width} by {destination.Height} one doesn't fit.");

        EndRendering();

        Transition(source, ImageLayout.TransferSrcOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferReadBit);
        Transition(destination, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        var region = new ImageCopy
        {
            SrcSubresource = new ImageSubresourceLayers(source.Aspect, 0, 0, 1),
            SrcOffset = new Offset3D(sourceX, sourceY, 0),
            DstSubresource = new ImageSubresourceLayers(destination.Aspect, 0, 0, 1),
            DstOffset = new Offset3D(destinationX, destinationY, 0),
            Extent = new Extent3D(width, height, 1)
        };

        Vk.CmdCopyImage(cmd, source.Image, ImageLayout.TransferSrcOptimal, destination.Image, ImageLayout.TransferDstOptimal, 1, in region);
    }

    /// <summary>Copies as much of one texture as fits into another, from the top left of both, see <see cref="CopyTexels(Texture, int, int, Texture, int, int, uint, uint)"/>.</summary>
    public void CopyTexels(Texture source, Texture destination) =>
        CopyTexels(source, 0, 0, destination, 0, 0, Math.Min(source.Width, destination.Width), Math.Min(source.Height, destination.Height));

    /* Uploads */

    /// <summary>
    /// Writes texels into part of a texture. The rows follow each other with nothing in between (<paramref name="format"/>
    /// says how wide a texel is). It happens in order with the draws, what was drawn with the texture before reads the old texels.
    /// </summary>
    public void UploadTexels(Texture texture, int x, int y, uint width, uint height, TexelFormat format, void* texels)
    {
        if (!texture.IsValid || width == 0 || height == 0) return;

        int bytesPerTexel = BytesPerTexel(format);
        ulong bytes = (ulong)width * height * (ulong)bytesPerTexel;

        EndRendering();

        LinearArena staging = Frame.Staging;
        ulong offset = staging.Take(bytes, 16);
        System.Buffer.MemoryCopy(texels, staging.Mapped + offset, bytes, bytes);
        Statistics.Counting.BytesUploaded += (long)bytes;

        Transition(texture, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        var region = new BufferImageCopy
        {
            BufferOffset = offset,
            ImageSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, 0, 0, 1),
            ImageOffset = new Offset3D(x, y, 0),
            ImageExtent = new Extent3D(width, height, 1)
        };

        Vk.CmdCopyBufferToImage(cmd, staging.Buffer, texture.Image, ImageLayout.TransferDstOptimal, 1, in region);
    }

    /// <inheritdoc cref="UploadTexels(Texture, int, int, uint, uint, TexelFormat, void*)"/>
    public void UploadTexels(Texture texture, int x, int y, uint width, uint height, TexelFormat format, ReadOnlySpan<byte> texels)
    {
        int needed = (int)(width * height * BytesPerTexel(format));
        if (texels.Length < needed)
            throw new ArgumentException($"{texels.Length} bytes of texels for a {width} by {height} upload that wants {needed}.", nameof(texels));

        fixed (byte* pointer = texels)
            UploadTexels(texture, x, y, width, height, format, pointer);
    }

    /// <summary>Uploads multiple sub-rectangles of texels from one contiguous byte buffer in a single staging copy, transition, and transfer command.</summary>
    public void UploadTexelRegions(Texture texture, TexelFormat format, ReadOnlySpan<byte> data, ReadOnlySpan<TexelRegion> regions)
    {
        if (!texture.IsValid || regions.IsEmpty || data.IsEmpty)
            return;

        int bytesPerTexel = BytesPerTexel(format);
        EndRendering();

        LinearArena staging = Frame.Staging;
        ulong baseOffset = staging.Take((ulong)data.Length, 16);
        fixed (byte* src = data)
            System.Buffer.MemoryCopy(src, staging.Mapped + baseOffset, (ulong)data.Length, (ulong)data.Length);
        Statistics.Counting.BytesUploaded += data.Length;

        Transition(texture, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        int count = regions.Length;
        BufferImageCopy[]? pooled = null;
        Span<BufferImageCopy> copies = count <= 64
            ? stackalloc BufferImageCopy[64]
            : (pooled = System.Buffers.ArrayPool<BufferImageCopy>.Shared.Rent(count));
        try
        {
            for (int i = 0; i < count; i++)
            {
                ref readonly TexelRegion region = ref regions[i];
                ulong expected = (ulong)region.Width * region.Height * (ulong)bytesPerTexel;
                if (region.DataOffset < 0 || (ulong)region.DataOffset + expected > (ulong)data.Length)
                    throw new ArgumentOutOfRangeException(nameof(regions), $"TexelRegion[{i}] exceeds uploaded data bounds.");

                copies[i] = new BufferImageCopy
                {
                    BufferOffset = baseOffset + (ulong)region.DataOffset,
                    ImageSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, 0, 0, 1),
                    ImageOffset = new Offset3D(region.X, region.Y, 0),
                    ImageExtent = new Extent3D(region.Width, region.Height, 1)
                };
            }

            fixed (BufferImageCopy* copyPtr = copies)
                Vk.CmdCopyBufferToImage(cmd, staging.Buffer, texture.Image, ImageLayout.TransferDstOptimal, (uint)count, copyPtr);
        }
        finally
        {
            if (pooled is not null)
                System.Buffers.ArrayPool<BufferImageCopy>.Shared.Return(pooled);
        }
    }

    internal static int BytesPerTexel(TexelFormat format) => format switch
    {
        TexelFormat.R8 => 1,
        TexelFormat.R16F => 2,
        TexelFormat.Rgba16F => 8,
        TexelFormat.Rgba32F => 16,
        _ => 4
    };

    /// <summary>Fills every mip level of a texture from the top one. The texture has to have been made with mip levels (<see cref="TextureDefinition.Mipmaps"/>).</summary>
    public void GenerateMipmaps(Texture texture)
    {
        if (!texture.IsValid || texture.MipLevels < 2) return;

        EndRendering();
        Transition(texture, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        int width = (int)texture.Width, height = (int)texture.Height;
        for (uint level = 1; level < texture.MipLevels; level++)
        {
            // The level above is read, the one being made written
            MipBarrier(texture, level - 1, ImageLayout.TransferDstOptimal, ImageLayout.TransferSrcOptimal, AccessFlags2.TransferWriteBit, AccessFlags2.TransferReadBit);

            int nextWidth = Math.Max(1, width / 2), nextHeight = Math.Max(1, height / 2);
            var blit = new ImageBlit
            {
                SrcSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, level - 1, 0, 1),
                DstSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, level, 0, 1)
            };
            blit.SrcOffsets[1] = new Offset3D(width, height, 1);
            blit.DstOffsets[1] = new Offset3D(nextWidth, nextHeight, 1);

            Vk.CmdBlitImage(cmd, texture.Image, ImageLayout.TransferSrcOptimal, texture.Image, ImageLayout.TransferDstOptimal, 1, in blit, Filter.Linear);
            width = nextWidth;
            height = nextHeight;
        }

        // The last level never got read, so it is still a destination, everything above is a source. All of it read by shaders from here on
        MipBarrier(texture, texture.MipLevels - 1, ImageLayout.TransferDstOptimal, ImageLayout.TransferSrcOptimal, AccessFlags2.TransferWriteBit, AccessFlags2.TransferReadBit);
        texture.Layout = ImageLayout.TransferSrcOptimal;
        texture.LastStage = PipelineStageFlags2.TransferBit;
        texture.LastAccess = AccessFlags2.TransferReadBit;
    }

    private void MipBarrier(Texture texture, uint level, ImageLayout from, ImageLayout to, AccessFlags2 srcAccess, AccessFlags2 dstAccess)
    {
        var barrier = new ImageMemoryBarrier2
        {
            SType = StructureType.ImageMemoryBarrier2,
            SrcStageMask = PipelineStageFlags2.TransferBit,
            SrcAccessMask = srcAccess,
            DstStageMask = PipelineStageFlags2.TransferBit,
            DstAccessMask = dstAccess,
            OldLayout = from,
            NewLayout = to,
            SrcQueueFamilyIndex = Vk.QueueFamilyIgnored,
            DstQueueFamilyIndex = Vk.QueueFamilyIgnored,
            Image = texture.Image,
            SubresourceRange = new ImageSubresourceRange(ImageAspectFlags.ColorBit, level, 1, 0, 1)
        };

        var dependency = new DependencyInfo
        {
            SType = StructureType.DependencyInfo,
            ImageMemoryBarrierCount = 1,
            PImageMemoryBarriers = &barrier
        };

        Vk.CmdPipelineBarrier2(cmd, in dependency);
    }

    /// <summary>Helper method to write data over part of a buffer, in order with the draws (see <see cref="GpuBuffer.Update{T}(ReadOnlySpan{T}, nint)"/>).</summary>
    internal void UpdateBuffer(GpuBuffer buffer, void* data, nuint bytes, nint byteOffset)
    {
        if (bytes == 0 || !buffer.IsValid || buffer.Buffer.Handle == 0) return;
        if ((ulong)byteOffset + bytes > buffer.Size)
            throw new ArgumentOutOfRangeException(nameof(bytes), $"{bytes} bytes at {byteOffset} don't fit in a buffer of {buffer.Size}.");

        // Never handed to the GPU and the CPU can see it, so it goes straight in
        if (buffer.LastUse == 0 && buffer.Memory.Mapped != null)
        {
            System.Buffer.MemoryCopy(data, buffer.Memory.Mapped + byteOffset, bytes, bytes);
            return;
        }

        EndRendering();

        var (stages, rwAccess, writeAccess) = BufferStageAndAccess(buffer.Usage);

        // Whoever read or wrote this range before has to finish before the transfer writes over it
        BufferBarrier(buffer.Buffer, (ulong)byteOffset, bytes, stages, writeAccess, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);

        if (bytes <= 65536 && bytes % 4 == 0 && byteOffset % 4 == 0)
        {
            Vk.CmdUpdateBuffer(cmd, buffer.Buffer, (ulong)byteOffset, bytes, data);
        }
        else
        {
            LinearArena staging = Frame.Staging;
            ulong offset = staging.Take(bytes, 16);
            System.Buffer.MemoryCopy(data, staging.Mapped + offset, bytes, bytes);

            var region = new BufferCopy(offset, (ulong)byteOffset, bytes);
            Vk.CmdCopyBuffer(cmd, staging.Buffer, buffer.Buffer, 1, in region);
        }

        BufferBarrier(buffer.Buffer, (ulong)byteOffset, bytes, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit, stages, rwAccess);
        Statistics.Counting.BytesUploaded += (long)bytes;
        buffer.LastUse = NextSubmission;
    }

    /// <summary>Helper method to fill a whole buffer that lives on the card, through the staging arena.</summary>
    internal void FillBuffer(GpuBuffer buffer, void* data, nuint bytes)
    {
        if (buffer.Memory.Mapped != null)
        {
            System.Buffer.MemoryCopy(data, buffer.Memory.Mapped, bytes, bytes);
            Statistics.Counting.BytesUploaded += (long)bytes;
            return;
        }

        EndRendering();
        LinearArena staging = Frame.Staging;
        ulong offset = staging.Take(bytes, 16);
        System.Buffer.MemoryCopy(data, staging.Mapped + offset, bytes, bytes);

        var region = new BufferCopy(offset, 0, bytes);
        Vk.CmdCopyBuffer(cmd, staging.Buffer, buffer.Buffer, 1, in region);
        var (stages, rwAccess, _) = BufferStageAndAccess(buffer.Usage);
        BufferBarrier(buffer.Buffer, 0, bytes, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit, stages, rwAccess);
        Statistics.Counting.BytesUploaded += (long)bytes;
        buffer.LastUse = NextSubmission;
    }

    /* Read backs */

    /// <summary>
    /// Helper method to clamp a bottom-up ReadPixels rectangle into top-down image bounds so Vulkan never copies
    /// outside the image or with negative offsets.
    /// </summary>
    internal static (int X, int Top, uint Width, uint Height) ClampReadPixels(int x, int y, uint width, uint height, uint imageWidth, uint imageHeight)
    {
        long maxW = imageWidth;
        long maxH = imageHeight;
        long x0 = Math.Clamp((long)x, 0L, maxW);
        long x1 = Math.Clamp((long)x + width, x0, maxW);
        long top = Math.Clamp(maxH - y - height, 0L, maxH);
        long bottom = Math.Clamp(maxH - y, top, maxH);
        return ((int)x0, (int)top, (uint)(x1 - x0), (uint)(bottom - top));
    }

    /// <summary>
    /// Reads the colours of the window as it is right now (or the bound render target's first attachment), four bytes a
    /// pixel red first, bottom row first. Handles 8-bit RGBA/BGRA, 10-bit RGB10A2, and 16-bit/32-bit float formats.
    /// Slow, the GPU is caught up with first. For screenshots and tests.
    /// </summary>
    public void ReadPixels(int x, int y, uint width, uint height, Span<byte> rgba)
    {
        if (rgba.Length < width * height * 4)
            throw new ArgumentException("Not enough room for the pixels.", nameof(rgba));
        if (width == 0 || height == 0) return;

        if (!TryCaptureReadback(x, y, width, height, out Format format, out uint readW, out uint readH, out Buffer staging, out VulkanMemory.Allocation memory))
            return;

        try
        {
            int srcBytesPerTexel = FormatBytesPerTexel(format);
            int srcRowBytes = (int)readW * srcBytesPerTexel;
            int dstRowBytes = (int)readW * 4;
            bool bgra = format is Format.B8G8R8A8Unorm or Format.B8G8R8A8Srgb;

            for (int row = 0; row < readH; row++)
            {
                var source = new ReadOnlySpan<byte>(memory.Mapped + (long)row * srcRowBytes, srcRowBytes);
                var destination = rgba.Slice((int)(readH - 1 - row) * dstRowBytes, dstRowBytes);

                if (format == Format.R16G16B16A16Sfloat)
                {
                    ConvertRgba16FToSrgb8(source, destination);
                }
                else if (format == Format.R32G32B32A32Sfloat)
                {
                    ConvertRgba32FToSrgb8(source, destination);
                }
                else if (format == Format.A2B10G10R10UnormPack32)
                {
                    ConvertRgb10A2ToRgba8(source, destination);
                }
                else
                {
                    source.CopyTo(destination);
                    if (bgra)
                    {
                        for (int i = 0; i < dstRowBytes; i += 4)
                            (destination[i], destination[i + 2]) = (destination[i + 2], destination[i]);
                    }
                }
            }
        }
        finally
        {
            Vk.DestroyBuffer(Device, staging, null);
            Memory.Free(memory);
        }
    }

    /// <summary>
    /// Reads the entire active window swapchain (or bound render target's first colour attachment) as unclamped
    /// linear-light <c>RGBA32F</c> pixels (top row first), preserving extended dynamic range (&gt; 1.0) values for
    /// HDR verification and tests. Returns null when no image is available.
    /// </summary>
    public ImagePixelsFloat? ReadPixelsFloat()
    {
        uint w, h;
        if (targetIsWindow)
        {
            if (!Frame.HasImage || swapchain.Current < 0) return null;
            w = WindowImageWidth;
            h = WindowImageHeight;
        }
        else
        {
            if (boundTarget is null || boundTarget.ColorTextures.Length == 0 || boundTarget.ColorTextures[0] is not { } first)
                return null;
            w = first.Width;
            h = first.Height;
        }

        return ReadPixelsFloat(0, 0, w, h);
    }

    /// <summary>
    /// Reads a region of the active window swapchain (or bound render target's first colour attachment) as unclamped
    /// linear-light <c>RGBA32F</c> pixels (top row first). Returns null when no image is available or the region is empty.
    /// </summary>
    public ImagePixelsFloat? ReadPixelsFloat(int x, int y, uint width, uint height)
    {
        if (width == 0 || height == 0) return null;

        if (!TryCaptureReadback(x, y, width, height, out Format format, out uint readW, out uint readH, out Buffer staging, out VulkanMemory.Allocation memory))
            return null;

        try
        {
            int srcBytesPerTexel = FormatBytesPerTexel(format);
            int srcRowBytes = (int)readW * srcBytesPerTexel;
            int dstRowFloats = (int)readW * 4;
            var pixels = new float[(int)readW * (int)readH * 4];
            bool bgra = format is Format.B8G8R8A8Unorm or Format.B8G8R8A8Srgb;
            bool isSrgb = format is Format.B8G8R8A8Srgb or Format.R8G8B8A8Srgb;

            for (int row = 0; row < readH; row++)
            {
                var source = new ReadOnlySpan<byte>(memory.Mapped + (long)row * srcRowBytes, srcRowBytes);
                var destination = pixels.AsSpan(row * dstRowFloats, dstRowFloats);

                if (format == Format.R16G16B16A16Sfloat)
                {
                    ConvertRgba16FToFloat32(source, destination);
                }
                else if (format == Format.R32G32B32A32Sfloat)
                {
                    System.Runtime.InteropServices.MemoryMarshal.Cast<byte, float>(source).CopyTo(destination);
                }
                else if (format == Format.A2B10G10R10UnormPack32)
                {
                    ConvertRgb10A2ToFloat32(source, destination);
                }
                else
                {
                    ConvertRgba8ToFloat32(source, bgra, isSrgb, destination);
                }
            }

            return new ImagePixelsFloat((int)readW, (int)readH, pixels);
        }
        finally
        {
            Vk.DestroyBuffer(Device, staging, null);
            Memory.Free(memory);
        }
    }

    private bool TryCaptureReadback(
        int x, int y, uint width, uint height,
        out Format format, out uint readWidth, out uint readHeight,
        out Buffer staging, out VulkanMemory.Allocation memory)
    {
        format = default;
        readWidth = readHeight = 0;
        staging = default;
        memory = default;

        EndRendering();

        Image image;
        ImageLayout restore;
        uint imageWidth, imageHeight;

        if (targetIsWindow)
        {
            if (!Frame.HasImage || swapchain.Current < 0) return false;

            imageWidth = WindowImageWidth;
            imageHeight = WindowImageHeight;
            var (previewX, previewTop, previewW, previewH) = ClampReadPixels(x, y, width, height, imageWidth, imageHeight);
            if (previewW == 0 || previewH == 0) return false;

            if (windowPendingClear is { } pending)
            {
                TransitionSwapchainImage(swapchain.Current, ImageLayout.TransferDstOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferWriteBit);
                var clear = new ClearColorValue(pending.X, pending.Y, pending.Z, pending.W);
                var range = new ImageSubresourceRange(ImageAspectFlags.ColorBit, 0, 1, 0, 1);
                Vk.CmdClearColorImage(cmd, swapchain.Images[swapchain.Current], ImageLayout.TransferDstOptimal, in clear, 1, in range);
                windowPendingClear = null;
            }

            TransitionSwapchainImage(swapchain.Current, ImageLayout.TransferSrcOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferReadBit);
            image = swapchain.Images[swapchain.Current];
            format = swapchain.Format;
            restore = ImageLayout.ColorAttachmentOptimal;
            (x, y, readWidth, readHeight) = (previewX, previewTop, previewW, previewH);
        }
        else
        {
            if (boundTarget is null || boundTarget.ColorTextures.Length == 0 || boundTarget.ColorTextures[0] is not { } first)
                return false;

            imageWidth = first.Width;
            imageHeight = first.Height;
            var (previewX, previewTop, previewW, previewH) = ClampReadPixels(x, y, width, height, imageWidth, imageHeight);
            if (previewW == 0 || previewH == 0) return false;

            Transition(first, ImageLayout.TransferSrcOptimal, PipelineStageFlags2.TransferBit, AccessFlags2.TransferReadBit);
            image = first.Image;
            format = first.VkFormat;
            restore = ImageLayout.TransferSrcOptimal;
            (x, y, readWidth, readHeight) = (previewX, previewTop, previewW, previewH);
        }

        ulong bytes = (ulong)readWidth * readHeight * (ulong)FormatBytesPerTexel(format);
        (staging, memory) = MakeHostBuffer(bytes, BufferUsageFlags.TransferDstBit);

        var region = new BufferImageCopy
        {
            ImageSubresource = new ImageSubresourceLayers(ImageAspectFlags.ColorBit, 0, 0, 1),
            ImageOffset = new Offset3D(x, y, 0),
            ImageExtent = new Extent3D(readWidth, readHeight, 1)
        };
        Vk.CmdCopyImageToBuffer(cmd, image, ImageLayout.TransferSrcOptimal, staging, 1, in region);

        if (targetIsWindow)
            TransitionSwapchainImage(swapchain.Current, restore, PipelineStageFlags2.ColorAttachmentOutputBit, AccessFlags2.ColorAttachmentWriteBit | AccessFlags2.ColorAttachmentReadBit);

        ulong value = Flush();
        WaitTimeline(value, ulong.MaxValue);
        return true;
    }

    internal static int FormatBytesPerTexel(Format format) => format switch
    {
        Format.R16G16B16A16Sfloat => 8,
        Format.R32G32B32A32Sfloat => 16,
        Format.A2B10G10R10UnormPack32 or Format.A2R10G10B10UnormPack32 => 4,
        _ => 4
    };

    /// <summary>Converts a linear-light channel value to a tone-clipped sRGB 8-bit byte (IEC 61966-2-1).</summary>
    public static byte LinearToSrgbByte(float linear)
    {
        if (float.IsNaN(linear) || linear <= 0.0f) return 0;
        if (linear >= 1.0f) return 255;

        float srgb = linear <= 0.0031308f
            ? linear * 12.92f
            : 1.055f * MathF.Pow(linear, 1.0f / 2.4f) - 0.055f;
        return (byte)Math.Clamp((int)MathF.Round(srgb * 255.0f), 0, 255);
    }

    /// <summary>Converts an sRGB 8-bit channel byte to linear light (IEC 61966-2-1).</summary>
    public static float SrgbByteToLinear(byte value)
    {
        float s = value / 255.0f;
        return s <= 0.04045f ? s / 12.92f : MathF.Pow((s + 0.055f) / 1.055f, 2.4f);
    }

    /// <summary>
    /// Converts packed linear-light <c>RGBA16F</c> bytes (8 bytes/pixel) into tone-clipped sRGB <c>RGBA8</c> bytes (4 bytes/pixel).
    /// </summary>
    public static void ConvertRgba16FToSrgb8(ReadOnlySpan<byte> srcRgba16F, Span<byte> dstRgba8)
    {
        int pixels = Math.Min(srcRgba16F.Length / 8, dstRgba8.Length / 4);
        ReadOnlySpan<Half> halves = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, Half>(srcRgba16F);
        for (int i = 0; i < pixels; i++)
        {
            int si = i * 4;
            int di = i * 4;
            dstRgba8[di] = LinearToSrgbByte((float)halves[si]);
            dstRgba8[di + 1] = LinearToSrgbByte((float)halves[si + 1]);
            dstRgba8[di + 2] = LinearToSrgbByte((float)halves[si + 2]);
            float a = (float)halves[si + 3];
            dstRgba8[di + 3] = !float.IsFinite(a) || a <= 0.0f ? (byte)0 : a >= 1.0f ? (byte)255 : (byte)Math.Clamp((int)MathF.Round(a * 255.0f), 0, 255);
        }
    }

    /// <summary>
    /// Converts packed linear-light <c>RGBA32F</c> bytes (16 bytes/pixel) into tone-clipped sRGB <c>RGBA8</c> bytes (4 bytes/pixel).
    /// </summary>
    public static void ConvertRgba32FToSrgb8(ReadOnlySpan<byte> srcRgba32F, Span<byte> dstRgba8)
    {
        int pixels = Math.Min(srcRgba32F.Length / 16, dstRgba8.Length / 4);
        ReadOnlySpan<float> floats = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, float>(srcRgba32F);
        for (int i = 0; i < pixels; i++)
        {
            int si = i * 4;
            int di = i * 4;
            dstRgba8[di] = LinearToSrgbByte(floats[si]);
            dstRgba8[di + 1] = LinearToSrgbByte(floats[si + 1]);
            dstRgba8[di + 2] = LinearToSrgbByte(floats[si + 2]);
            float a = floats[si + 3];
            dstRgba8[di + 3] = !float.IsFinite(a) || a <= 0.0f ? (byte)0 : a >= 1.0f ? (byte)255 : (byte)Math.Clamp((int)MathF.Round(a * 255.0f), 0, 255);
        }
    }

    /// <summary>
    /// Converts packed <c>RGBA16F</c> bytes (8 bytes/pixel) into unclamped <c>RGBA32F</c> floats (4 floats/pixel),
    /// preserving HDR/EDR values above 1.0 and extended scRGB values below 0.0.
    /// </summary>
    public static void ConvertRgba16FToFloat32(ReadOnlySpan<byte> srcRgba16F, Span<float> dstRgba32F)
    {
        int channels = Math.Min(srcRgba16F.Length / 2, dstRgba32F.Length);
        ReadOnlySpan<Half> halves = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, Half>(srcRgba16F);
        for (int i = 0; i < channels; i++)
            dstRgba32F[i] = (float)halves[i];
    }

    /// <summary>
    /// Converts packed <c>VK_FORMAT_A2B10G10R10_UNORM_PACK32</c> bytes (4 bytes/pixel; R in bits 0..9, G in 10..19,
    /// B in 20..29, A in 30..31) into <c>RGBA8</c> bytes (4 bytes/pixel).
    /// </summary>
    public static void ConvertRgb10A2ToRgba8(ReadOnlySpan<byte> srcRgb10A2, Span<byte> dstRgba8)
    {
        int pixels = Math.Min(srcRgb10A2.Length / 4, dstRgba8.Length / 4);
        ReadOnlySpan<uint> packed = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, uint>(srcRgb10A2);
        for (int i = 0; i < pixels; i++)
        {
            uint p = packed[i];
            int di = i * 4;
            dstRgba8[di] = (byte)(((p & 0x3FFu) * 255u + 511u) / 1023u);
            dstRgba8[di + 1] = (byte)((((p >> 10) & 0x3FFu) * 255u + 511u) / 1023u);
            dstRgba8[di + 2] = (byte)((((p >> 20) & 0x3FFu) * 255u + 511u) / 1023u);
            dstRgba8[di + 3] = (byte)(((p >> 30) & 0x3u) * 85u);
        }
    }

    /// <summary>Converts packed <c>VK_FORMAT_A2B10G10R10_UNORM_PACK32</c> bytes into normalized <c>RGBA32F</c> floats.</summary>
    public static void ConvertRgb10A2ToFloat32(ReadOnlySpan<byte> srcRgb10A2, Span<float> dstRgba32F)
    {
        int pixels = Math.Min(srcRgb10A2.Length / 4, dstRgba32F.Length / 4);
        ReadOnlySpan<uint> packed = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, uint>(srcRgb10A2);
        for (int i = 0; i < pixels; i++)
        {
            uint p = packed[i];
            int di = i * 4;
            dstRgba32F[di] = (p & 0x3FFu) / 1023.0f;
            dstRgba32F[di + 1] = ((p >> 10) & 0x3FFu) / 1023.0f;
            dstRgba32F[di + 2] = ((p >> 20) & 0x3FFu) / 1023.0f;
            dstRgba32F[di + 3] = ((p >> 30) & 0x3u) / 3.0f;
        }
    }

    private static void ConvertRgba8ToFloat32(ReadOnlySpan<byte> src, bool bgra, bool isSrgb, Span<float> dstRgba32F)
    {
        int pixels = Math.Min(src.Length / 4, dstRgba32F.Length / 4);
        for (int i = 0; i < pixels; i++)
        {
            int si = i * 4;
            int di = i * 4;
            byte r = bgra ? src[si + 2] : src[si];
            byte g = src[si + 1];
            byte b = bgra ? src[si] : src[si + 2];
            byte a = src[si + 3];
            dstRgba32F[di] = isSrgb ? SrgbByteToLinear(r) : r / 255.0f;
            dstRgba32F[di + 1] = isSrgb ? SrgbByteToLinear(g) : g / 255.0f;
            dstRgba32F[di + 2] = isSrgb ? SrgbByteToLinear(b) : b / 255.0f;
            dstRgba32F[di + 3] = a / 255.0f;
        }
    }

    /// <summary>Helper method to read a stretch of a buffer back, which waits for the GPU. For tools and tests.</summary>
    internal void ReadBuffer(GpuBuffer buffer, void* into, nuint bytes, nint byteOffset)
    {
        if (!buffer.IsValid || buffer.Buffer.Handle == 0 || bytes == 0) return;

        EndRendering();
        GlobalBarrier(PipelineStageFlags2.AllCommandsBit, AccessFlags2.MemoryWriteBit, PipelineStageFlags2.TransferBit, AccessFlags2.TransferReadBit);

        if (buffer.Memory.Mapped != null)
        {
            ulong done = Flush();
            WaitTimeline(done, ulong.MaxValue);
            System.Buffer.MemoryCopy(buffer.Memory.Mapped + byteOffset, into, bytes, bytes);
            return;
        }

        var (staging, memory) = MakeHostBuffer(bytes, BufferUsageFlags.TransferDstBit);
        var region = new BufferCopy((ulong)byteOffset, 0, bytes);
        Vk.CmdCopyBuffer(cmd, buffer.Buffer, staging, 1, in region);

        ulong value = Flush();
        WaitTimeline(value, ulong.MaxValue);
        System.Buffer.MemoryCopy(memory.Mapped, into, bytes, bytes);

        Vk.DestroyBuffer(Device, staging, null);
        Memory.Free(memory);
    }

    private (Buffer, VulkanMemory.Allocation) MakeHostBuffer(ulong bytes, BufferUsageFlags usage)
    {
        var info = new BufferCreateInfo
        {
            SType = StructureType.BufferCreateInfo,
            Size = bytes,
            Usage = usage,
            SharingMode = SharingMode.Exclusive
        };

        VulkanContext.Check(Vk.CreateBuffer(Device, in info, null, out Buffer buffer), "making a read back buffer");
        Context.Name(ObjectType.Buffer, buffer.Handle, $"read back of {bytes} bytes");
        Vk.GetBufferMemoryRequirements(Device, buffer, out MemoryRequirements requirements);
        var memory = Memory.Allocate(requirements, MemoryPropertyFlags.HostVisibleBit | MemoryPropertyFlags.HostCoherentBit, MemoryPropertyFlags.HostCachedBit, forImage: false);
        VulkanContext.Check(Vk.BindBufferMemory(Device, buffer, memory.Memory, memory.Offset), "binding a read back buffer");
        return (buffer, memory);
    }
}
