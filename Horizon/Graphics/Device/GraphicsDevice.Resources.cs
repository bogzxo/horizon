using Horizon.Graphics.Vulkan;
using Horizon.Logging;

using Silk.NET.Vulkan;

using Buffer = Silk.NET.Vulkan.Buffer;

namespace Horizon.Graphics;

/// <summary>
/// Making and freeing what lives on the GPU, the memory of buffers and images, the views and the shader modules. The
/// resource classes call in here, nothing else has to.
/// </summary>
public sealed unsafe partial class GraphicsDevice
{
    /* Buffers */

    /// <summary>
    /// Helper method to give a buffer memory of a size. It gets new memory if it has none yet, is too small, or the GPU
    /// may still be reading what it has, which is what makes rewriting a buffer every frame safe.
    /// </summary>
    internal void AllocateBuffer(GpuBuffer buffer, nuint bytes)
    {
        bytes = Math.Max(bytes, 16);

        if (buffer.Buffer.Handle != 0)
        {
            bool inUse = buffer.LastUse != 0 && !IsDone(buffer.LastUse);
            if (!inUse && buffer.Capacity >= bytes)
            {
                buffer.Size = bytes;
                InvalidateStorageBinding(buffer, handleChanged: false);
                return;
            }

            RetireBuffer(buffer.Buffer, buffer.Memory);
            buffer.Buffer = default;
            buffer.Memory = default;
        }

        BufferUsageFlags usage = BufferUsageFlags.TransferDstBit | BufferUsageFlags.TransferSrcBit;
        if ((buffer.Usage & BufferUsage.Vertex) != 0) usage |= BufferUsageFlags.VertexBufferBit;
        if ((buffer.Usage & BufferUsage.Index) != 0) usage |= BufferUsageFlags.IndexBufferBit;
        if ((buffer.Usage & BufferUsage.Storage) != 0) usage |= BufferUsageFlags.StorageBufferBit;
        if ((buffer.Usage & BufferUsage.Uniform) != 0) usage |= BufferUsageFlags.UniformBufferBit;
        if ((buffer.Usage & BufferUsage.Indirect) != 0) usage |= BufferUsageFlags.IndirectBufferBit;

        var info = new BufferCreateInfo
        {
            SType = StructureType.BufferCreateInfo,
            Size = bytes,
            Usage = usage,
            SharingMode = SharingMode.Exclusive
        };

        VulkanContext.Check(Vk.CreateBuffer(Device, in info, null, out Buffer handle), "making a buffer");
        Vk.GetBufferMemoryRequirements(Device, handle, out MemoryRequirements requirements);

        // What the CPU writes to lives where it can see it (on the card if the card lets it), what only the GPU touches on the card
        VulkanMemory.Allocation memory = buffer.Access == BufferAccess.Dynamic
            ? Memory.Allocate(requirements, MemoryPropertyFlags.DeviceLocalBit, MemoryPropertyFlags.None, forImage: false)
            : Memory.Allocate(requirements, MemoryPropertyFlags.HostVisibleBit | MemoryPropertyFlags.HostCoherentBit, MemoryPropertyFlags.DeviceLocalBit, forImage: false);

        VulkanContext.Check(Vk.BindBufferMemory(Device, handle, memory.Memory, memory.Offset), "binding a buffer's memory");

        buffer.Buffer = handle;
        buffer.Memory = memory;
        buffer.Capacity = bytes;
        buffer.Size = bytes;
        buffer.LastUse = 0;
        InvalidateStorageBinding(buffer, handleChanged: true);
        int live = Interlocked.Increment(ref liveBuffers);
        if (IsOnRenderThread) Statistics.Buffers = live;
        LabelBuffer(buffer);
    }

    /// <summary>
    /// Helper method to let go of a buffer once the GPU is done with the frame being recorded. Onto a list of the
    /// frame's as what it is, a handle and its memory. It used to be a lambda that remembered the two, which is an
    /// object for the lambda to remember them in and a delegate on top, for every buffer anybody rewrote while it
    /// was still being read (see <see cref="AllocateBuffer"/>, which says that is fine to do every frame).
    /// </summary>
    private void RetireBuffer(Buffer handle, VulkanMemory.Allocation memory)
    {
        int live = Interlocked.Decrement(ref liveBuffers);
        if (IsOnRenderThread) Statistics.Buffers = live;
        Frame.RetiredBuffers.Add((handle, memory));
    }

    internal void DestroyBuffer(GpuBuffer buffer)
    {
        if (IsOnRenderThread)
        {
            Unbind(buffer);
            if (buffer.Buffer.Handle == 0) return;

            RetireBuffer(buffer.Buffer, buffer.Memory);
            buffer.Buffer = default;
            buffer.Memory = default;
            return;
        }

        pendingUnbinds.Enqueue(buffer);
        Interlocked.Increment(ref pendingUnbindCount);
        if (buffer.Buffer.Handle == 0) return;

        Buffer handle = buffer.Buffer;
        VulkanMemory.Allocation memory = buffer.Memory;
        buffer.Buffer = default;
        buffer.Memory = default;
        Interlocked.Decrement(ref liveBuffers);
        pendingRetireBuffers.Enqueue((handle, memory));
        Interlocked.Increment(ref pendingRetireCount);
    }

    /* Textures */

    /// <summary>Helper method to make the image, its memory and its view, and fill it in if there is anything to fill it with.</summary>
    internal void CreateTexture(Texture texture, ReadOnlySpan<byte> pixels)
    {
        TextureDefinition definition = texture.Definition;
        Format format = FormatOf(definition.Format);
        uint levels = definition.Mipmaps ? (uint)Math.Floor(Math.Log2(Math.Max(texture.Width, texture.Height))) + 1 : 1;

        ImageUsageFlags usage = ImageUsageFlags.TransferSrcBit | ImageUsageFlags.TransferDstBit;
        if ((definition.Usage & TextureUsage.Sampled) != 0) usage |= ImageUsageFlags.SampledBit;
        if ((definition.Usage & TextureUsage.Storage) != 0) usage |= ImageUsageFlags.StorageBit;
        if ((definition.Usage & TextureUsage.RenderTarget) != 0)
            usage |= definition.IsDepth ? ImageUsageFlags.DepthStencilAttachmentBit : ImageUsageFlags.ColorAttachmentBit;

        // A texture made with its pixels and only ever sampled after is written from the CPU straight into the image
        // where the card can (Vulkan 1.4's host image copy), no staging and no copy in the command buffer
        bool hostCopy = !pixels.IsEmpty && (definition.Usage & (TextureUsage.Storage | TextureUsage.RenderTarget)) == 0 && Context.HostCopyFits(format, usage);
        if (hostCopy) usage |= ImageUsageFlags.HostTransferBit;

        var imageInfo = new ImageCreateInfo
        {
            SType = StructureType.ImageCreateInfo,
            ImageType = ImageType.Type2D,
            Format = format,
            Extent = new Extent3D(texture.Width, texture.Height, 1),
            MipLevels = levels,
            ArrayLayers = 1,
            Samples = SampleCountFlags.Count1Bit,
            Tiling = ImageTiling.Optimal,
            Usage = usage,
            SharingMode = SharingMode.Exclusive,
            InitialLayout = ImageLayout.Undefined
        };

        VulkanContext.Check(Vk.CreateImage(Device, in imageInfo, null, out Image image), $"making a {texture.Width} by {texture.Height} image");
        Vk.GetImageMemoryRequirements(Device, image, out MemoryRequirements requirements);
        var memory = Memory.Allocate(requirements, MemoryPropertyFlags.DeviceLocalBit, MemoryPropertyFlags.None, forImage: true);
        VulkanContext.Check(Vk.BindImageMemory(Device, image, memory.Memory, memory.Offset), "binding an image's memory");

        ImageAspectFlags aspect = definition.IsDepth
            ? ImageAspectFlags.DepthBit | (definition.HasStencil ? ImageAspectFlags.StencilBit : 0)
            : ImageAspectFlags.ColorBit;

        var viewInfo = new ImageViewCreateInfo
        {
            SType = StructureType.ImageViewCreateInfo,
            Image = image,
            ViewType = ImageViewType.Type2D,
            Format = format,
            // A shader only ever reads the depth of a depth texture
            SubresourceRange = new ImageSubresourceRange(definition.IsDepth ? ImageAspectFlags.DepthBit : ImageAspectFlags.ColorBit, 0, levels, 0, 1)
        };

        VulkanContext.Check(Vk.CreateImageView(Device, in viewInfo, null, out ImageView view), "making an image view");

        texture.Image = image;
        texture.View = view;
        texture.Memory = memory;
        texture.VkFormat = format;
        texture.MipLevels = levels;
        texture.Aspect = aspect;
        texture.Layout = ImageLayout.Undefined;
        texture.LastStage = PipelineStageFlags2.TopOfPipeBit;
        texture.LastAccess = AccessFlags2.None;
        texture.DefaultSampler = SamplerFor(definition.Sampler);
        texture.BindlessIndex = (definition.Usage & TextureUsage.Sampled) != 0 ? Bindless.Add(view, texture.DefaultSampler) : BindlessTextures.NONE;
        int live = Interlocked.Increment(ref liveTextures);
        bool onRender = IsOnRenderThread;
        if (onRender) Statistics.Textures = live;
        LabelTexture(texture);

        bool needSampledTransition = (definition.Usage & TextureUsage.Sampled) != 0;
        bool needClear = !hostCopy && pixels.IsEmpty && !definition.IsDepth && (definition.Usage & TextureUsage.RenderTarget) == 0;

        if (!onRender)
        {
            if (hostCopy)
            {
                fixed (byte* pointer = pixels)
                    HostCopyTexels(texture, pointer, (ulong)pixels.Length);

                if (levels > 1 || (needSampledTransition && texture.Layout != ImageLayout.ShaderReadOnlyOptimal))
                {
                    pendingTextureOps.Enqueue(new PendingTextureOp(
                        texture,
                        Pixels: null,
                        TexelFormat: default,
                        UploadPixels: false,
                        ClearZero: false,
                        GenerateMipmaps: levels > 1,
                        TransitionSampled: needSampledTransition));
                    Interlocked.Increment(ref pendingTextureOpCount);
                }
                return;
            }

            // Never record VkCommandBuffer / Frame.Staging commands off the render thread (critical on MoltenVK without VK_EXT_host_image_copy).
            byte[]? copy = !pixels.IsEmpty ? pixels.ToArray() : null;
            if (copy is not null || needClear || needSampledTransition)
            {
                pendingTextureOps.Enqueue(new PendingTextureOp(
                    texture,
                    Pixels: copy,
                    TexelFormat: copy is not null ? TexelFormatOf(definition.Format) : default,
                    UploadPixels: copy is not null,
                    ClearZero: needClear,
                    GenerateMipmaps: levels > 1,
                    TransitionSampled: needSampledTransition));
                Interlocked.Increment(ref pendingTextureOpCount);
            }
            return;
        }

        if (hostCopy)
        {
            fixed (byte* pointer = pixels)
                HostCopyTexels(texture, pointer, (ulong)pixels.Length);

            if (levels > 1) GenerateMipmaps(texture);
        }
        else if (!pixels.IsEmpty)
        {
            fixed (byte* pointer = pixels)
                UploadTexels(texture, 0, 0, texture.Width, texture.Height, TexelFormatOf(definition.Format), pointer);

            if (levels > 1) GenerateMipmaps(texture);
        }
        else if (needClear)
        {
            // A texture that is read before anything was put in it shows nothing rather than whatever was in the memory
            ClearImageNow(texture, System.Numerics.Vector4.Zero);
        }

        // Set 2 bindless descriptors declare ShaderReadOnlyOptimal, so freshly created sampled textures (including
        // empty/cleared or staging-uploaded ones) must transition out of Undefined/Transfer layouts before use
        if (needSampledTransition && texture.Layout != ImageLayout.ShaderReadOnlyOptimal)
            Transition(texture, ImageLayout.ShaderReadOnlyOptimal, PipelineStageFlags2.AllGraphicsBit | PipelineStageFlags2.ComputeShaderBit, AccessFlags2.ShaderSampledReadBit);
    }

    /// <summary>Drains off-render-thread texture uploads, clears, mipmaps, and sampled layout transitions on the render thread.</summary>
    private void FlushPendingTextureOps()
    {
        if (Volatile.Read(ref pendingTextureOpCount) == 0) return;

        while (pendingTextureOps.TryDequeue(out PendingTextureOp op))
        {
            Interlocked.Decrement(ref pendingTextureOpCount);
            Texture texture = op.Texture;
            if (!texture.IsValid || texture.Image.Handle == 0) continue;

            if (op.UploadPixels && op.Pixels is { Length: > 0 } bytes)
                UploadTexels(texture, 0, 0, texture.Width, texture.Height, op.TexelFormat, bytes);
            else if (op.ClearZero)
                ClearImageNow(texture, System.Numerics.Vector4.Zero);

            if (op.GenerateMipmaps && texture.MipLevels > 1)
                GenerateMipmaps(texture);

            if (op.TransitionSampled && texture.Layout != ImageLayout.ShaderReadOnlyOptimal)
                Transition(texture, ImageLayout.ShaderReadOnlyOptimal, PipelineStageFlags2.AllGraphicsBit | PipelineStageFlags2.ComputeShaderBit, AccessFlags2.ShaderSampledReadBit);
        }
    }

    private void ClearPendingTextureOps()
    {
        while (pendingTextureOps.TryDequeue(out _))
            Interlocked.Decrement(ref pendingTextureOpCount);
    }

    /// <summary>Moves off-render-thread unbinds and resource retirements onto the active frame on the render thread.</summary>
    private void FlushPendingRetires()
    {
        if (Volatile.Read(ref pendingUnbindCount) != 0)
        {
            while (pendingUnbinds.TryDequeue(out GpuResource? resource))
            {
                Interlocked.Decrement(ref pendingUnbindCount);
                Unbind(resource);
            }
        }

        if (Volatile.Read(ref pendingRetireCount) == 0) return;

        while (pendingRetireBuffers.TryDequeue(out var buffer))
        {
            Interlocked.Decrement(ref pendingRetireCount);
            Frame.RetiredBuffers.Add(buffer);
        }

        while (pendingRetireTextures.TryDequeue(out var texture))
        {
            Interlocked.Decrement(ref pendingRetireCount);
            Frame.RetiredTextures.Add(texture);
        }

        while (pendingRetireShaders.TryDequeue(out var shader))
        {
            Interlocked.Decrement(ref pendingRetireCount);
            Frame.RetiredShaders.Add(shader);
        }

        while (pendingRetires.TryDequeue(out Action? retired))
        {
            Interlocked.Decrement(ref pendingRetireCount);
            Frame.Retired.Add(retired);
        }
    }

    /// <summary>
    /// Helper method to write a new texture's top level from the CPU (host image copy), the whole image first put in the
    /// layout the copy writes into, which it stays in and is read in. Any thread, the image isn't anybody else's yet.
    /// What was written is the GPU's from the next submission on, nothing in a command buffer waits for it.
    /// </summary>
    private void HostCopyTexels(Texture texture, byte* texels, ulong bytes)
    {
        var transition = new HostImageLayoutTransitionInfo
        {
            SType = StructureType.HostImageLayoutTransitionInfo,
            Image = texture.Image,
            OldLayout = ImageLayout.Undefined,
            NewLayout = Context.HostCopyLayout,
            SubresourceRange = new ImageSubresourceRange(texture.Aspect, 0, texture.MipLevels, 0, 1)
        };
        VulkanContext.Check(Vk.TransitionImageLayout(Device, 1, &transition), "putting a new image in the host copy layout");

        var region = new MemoryToImageCopy
        {
            SType = StructureType.MemoryToImageCopy,
            PHostPointer = texels,
            ImageSubresource = new ImageSubresourceLayers(texture.Aspect, 0, 0, 1),
            ImageExtent = new Extent3D(texture.Width, texture.Height, 1)
        };
        var copy = new CopyMemoryToImageInfo
        {
            SType = StructureType.CopyMemoryToImageInfo,
            DstImage = texture.Image,
            DstImageLayout = Context.HostCopyLayout,
            RegionCount = 1,
            PRegions = &region
        };
        VulkanContext.Check(Vk.CopyMemoryToImage(Device, &copy), "copying texels into an image from the CPU");

        texture.Layout = Context.HostCopyLayout;
        texture.LastStage = PipelineStageFlags2.None;
        texture.LastAccess = AccessFlags2.None;
        if (IsOnRenderThread)
        {
            Statistics.Counting.BytesUploaded += (long)bytes;
            Statistics.Counting.HostCopies++;
        }
        else
        {
            Interlocked.Add(ref offThreadHostBytes, (long)bytes);
            Interlocked.Increment(ref offThreadHostCopies);
        }
    }

    internal void ReloadTexture(Texture texture, uint newWidth, uint newHeight, ReadOnlySpan<byte> pixels)
    {
        WaitIdle();

        Image oldImage = texture.Image;
        ImageView oldView = texture.View;
        VulkanMemory.Allocation oldMemory = texture.Memory;

        TextureDefinition definition = texture.Definition;
        Format format = FormatOf(definition.Format);
        uint clampedW = Math.Max(1, newWidth);
        uint clampedH = Math.Max(1, newHeight);
        uint levels = definition.Mipmaps ? (uint)Math.Floor(Math.Log2(Math.Max(clampedW, clampedH))) + 1 : 1;

        ImageUsageFlags usage = ImageUsageFlags.TransferSrcBit | ImageUsageFlags.TransferDstBit;
        if ((definition.Usage & TextureUsage.Sampled) != 0) usage |= ImageUsageFlags.SampledBit;
        if ((definition.Usage & TextureUsage.Storage) != 0) usage |= ImageUsageFlags.StorageBit;
        if ((definition.Usage & TextureUsage.RenderTarget) != 0)
            usage |= definition.IsDepth ? ImageUsageFlags.DepthStencilAttachmentBit : ImageUsageFlags.ColorAttachmentBit;

        var imageInfo = new ImageCreateInfo
        {
            SType = StructureType.ImageCreateInfo,
            ImageType = ImageType.Type2D,
            Format = format,
            Extent = new Extent3D(clampedW, clampedH, 1),
            MipLevels = levels,
            ArrayLayers = 1,
            Samples = SampleCountFlags.Count1Bit,
            Tiling = ImageTiling.Optimal,
            Usage = usage,
            SharingMode = SharingMode.Exclusive,
            InitialLayout = ImageLayout.Undefined
        };

        VulkanContext.Check(Vk.CreateImage(Device, in imageInfo, null, out Image image), $"reloading a {clampedW} by {clampedH} image");
        Vk.GetImageMemoryRequirements(Device, image, out MemoryRequirements requirements);
        var memory = Memory.Allocate(requirements, MemoryPropertyFlags.DeviceLocalBit, MemoryPropertyFlags.None, forImage: true);
        VulkanContext.Check(Vk.BindImageMemory(Device, image, memory.Memory, memory.Offset), "binding a reloaded image's memory");

        var viewInfo = new ImageViewCreateInfo
        {
            SType = StructureType.ImageViewCreateInfo,
            Image = image,
            ViewType = ImageViewType.Type2D,
            Format = format,
            SubresourceRange = new ImageSubresourceRange(definition.IsDepth ? ImageAspectFlags.DepthBit : ImageAspectFlags.ColorBit, 0, levels, 0, 1)
        };
        VulkanContext.Check(Vk.CreateImageView(Device, in viewInfo, null, out ImageView view), "making a reloaded image view");

        texture.UpdateDimensions(clampedW, clampedH);
        texture.Image = image;
        texture.View = view;
        texture.Memory = memory;
        texture.VkFormat = format;
        texture.MipLevels = levels;
        texture.Layout = ImageLayout.Undefined;
        texture.LastStage = PipelineStageFlags2.TopOfPipeBit;
        texture.LastAccess = AccessFlags2.None;

        if (texture.BindlessIndex != BindlessTextures.NONE)
            Bindless.Update(texture.BindlessIndex, view, texture.DefaultSampler);
        if (texture.BindlessVariants is { Count: > 0 } variants)
        {
            foreach (var (samplerId, slot) in variants)
                Bindless.Update(slot, view, SamplerOf(samplerId, texture));
        }

        if (!pixels.IsEmpty)
        {
            fixed (byte* pointer = pixels)
                UploadTexels(texture, 0, 0, texture.Width, texture.Height, TexelFormatOf(definition.Format), pointer);
            if (levels > 1)
                GenerateMipmaps(texture);
        }

        if ((definition.Usage & TextureUsage.Sampled) != 0 && texture.Layout != ImageLayout.ShaderReadOnlyOptimal)
            Transition(texture, ImageLayout.ShaderReadOnlyOptimal, PipelineStageFlags2.AllGraphicsBit | PipelineStageFlags2.ComputeShaderBit, AccessFlags2.ShaderSampledReadBit);

        for (int i = 0; i < boundTextures.Length; i++)
        {
            if (ReferenceEquals(boundTextures[i], texture))
                imagesDirty = true;
        }
        for (int i = 0; i < boundImages.Length; i++)
        {
            if (ReferenceEquals(boundImages[i], texture))
                imagesDirty = true;
        }

        if (oldView.Handle != 0) Vk.DestroyImageView(Device, oldView, null);
        if (oldImage.Handle != 0) Vk.DestroyImage(Device, oldImage, null);
        Memory.Free(oldMemory);
        LabelTexture(texture);
    }

    internal void DestroyTexture(Texture texture)
    {
        if (texture.Image.Handle == 0)
        {
            if (IsOnRenderThread) Unbind(texture);
            else
            {
                pendingUnbinds.Enqueue(texture);
                Interlocked.Increment(ref pendingUnbindCount);
            }
            return;
        }

        Image image = texture.Image;
        ImageView view = texture.View;
        VulkanMemory.Allocation memory = texture.Memory;
        DeviceMemory dedicatedMemory = texture.DedicatedMemory;
        nint externalHandle = texture.ExternalHandle;
        uint slot = texture.BindlessIndex;
        uint[]? variants = texture.BindlessVariants is { Count: > 0 } made ? [.. made.Values] : null;
        texture.BindlessIndex = BindlessTextures.NONE;
        texture.BindlessVariants = null;
        texture.Image = default;
        texture.View = default;
        texture.Memory = default;
        texture.DedicatedMemory = default;
        texture.ExternalHandle = 0;
        int live = Interlocked.Decrement(ref liveTextures);

        var retired = new FrameResources.RetiredTexture(image, view, memory, slot, variants, dedicatedMemory, externalHandle);
        if (IsOnRenderThread)
        {
            Unbind(texture);
            Statistics.Textures = live;
            Frame.RetiredTextures.Add(retired);
            return;
        }

        pendingUnbinds.Enqueue(texture);
        Interlocked.Increment(ref pendingUnbindCount);
        pendingRetireTextures.Enqueue(retired);
        Interlocked.Increment(ref pendingRetireCount);
    }

    /// <summary>Helper method to map a texture's pixel format to the texel upload format used by staging uploads.</summary>
    internal static TexelFormat TexelFormatOf(PixelFormat format) => format switch
    {
        PixelFormat.R8 => TexelFormat.R8,
        PixelFormat.R16F => TexelFormat.R16F,
        PixelFormat.Rgba16F => TexelFormat.Rgba16F,
        PixelFormat.Rgba32F => TexelFormat.Rgba32F,
        _ => TexelFormat.Rgba8
    };

    internal static Format MapPixelFormat(PixelFormat format, Format depthStencilFormat) => format switch
    {
        PixelFormat.Rgba8 => Format.R8G8B8A8Unorm,
        PixelFormat.Rgba8Srgb => Format.R8G8B8A8Srgb,
        PixelFormat.R8 => Format.R8Unorm,
        PixelFormat.R16F => Format.R16Sfloat,
        PixelFormat.Rg16F => Format.R16G16Sfloat,
        PixelFormat.Rg32F => Format.R32G32Sfloat,
        PixelFormat.Rg32Uint => Format.R32G32Uint,
        PixelFormat.Rgba32Uint => Format.R32G32B32A32Uint,
        PixelFormat.Rgba16F => Format.R16G16B16A16Sfloat,
        PixelFormat.R11G11B10F => Format.B10G11R11UfloatPack32,
        PixelFormat.Rgb10A2 => Format.A2B10G10R10UnormPack32,
        PixelFormat.Rgba32F => Format.R32G32B32A32Sfloat,
        PixelFormat.Depth24Stencil8 => depthStencilFormat,
        PixelFormat.Depth32F => Format.D32Sfloat,
        _ => Format.R8G8B8A8Unorm
    };

    internal Format FormatOf(PixelFormat format) => MapPixelFormat(format, Context.DepthStencilFormat);

    /* Names for the debugger, see VulkanContext.Name. A resource nobody named is told by what it is */

    internal void LabelBuffer(GpuBuffer buffer)
    {
        if (!Context.LabelsEnabled) return;
        Context.Name(ObjectType.Buffer, buffer.Buffer.Handle, buffer.Name ?? $"{buffer.Usage} buffer of {buffer.Capacity} bytes");
    }

    internal void LabelTexture(Texture texture)
    {
        if (!Context.LabelsEnabled) return;
        string name = texture.Name ?? $"{texture.Width} by {texture.Height} {texture.Definition.Format}";
        Context.Name(ObjectType.Image, texture.Image.Handle, name);
        Context.Name(ObjectType.ImageView, texture.View.Handle, name + " view");
    }

    internal void LabelShader(Shader shader)
    {
        if (!Context.LabelsEnabled) return;
        foreach (var stage in shader.Modules)
            Context.Name(ObjectType.ShaderModule, stage.Module.Handle, shader.Name);
    }

    /* Shaders */

    /// <summary>Helper method to turn SPIR-V into a module.</summary>
    internal Silk.NET.Vulkan.ShaderModule CreateShaderModule(ReadOnlySpan<byte> spirv)
    {
        fixed (byte* pointer = spirv)
        {
            var info = new ShaderModuleCreateInfo
            {
                SType = StructureType.ShaderModuleCreateInfo,
                CodeSize = (nuint)spirv.Length,
                PCode = (uint*)pointer
            };

            VulkanContext.Check(Vk.CreateShaderModule(Device, in info, null, out Silk.NET.Vulkan.ShaderModule module), "making a shader module");
            return module;
        }
    }

    internal unsafe void SwapShaderModules(
        Shader shader,
        List<Shader.Stage> newStages,
        UniformBlockLayout paramsLayout,
        IReadOnlyList<string> dependencies,
        bool isCompute,
        uint[] workGroupSize,
        bool usesSeparateSamplers)
    {
        var pipelines = Pipelines.Forget(shader);
        var oldModules = shader.Modules.Select(stage => stage.Module).DistinctBy(module => module.Handle).ToArray();

        if (hasLastGraphicsPipeline && lastGraphicsKey.Shader == shader.Handle)
        {
            hasLastGraphicsPipeline = false;
            lastGraphicsPipeline = default;
        }

        shader.ApplyReloadedState(newStages, paramsLayout, dependencies, isCompute, workGroupSize, usesSeparateSamplers);
        LabelShader(shader);

        var retired = new FrameResources.RetiredShader(pipelines, oldModules);
        if (IsOnRenderThread)
        {
            Frame.RetiredShaders.Add(retired);
            return;
        }

        pendingRetireShaders.Enqueue(retired);
        Interlocked.Increment(ref pendingRetireCount);
    }

    internal void DestroyShader(Shader shader)
    {
        var pipelines = Pipelines.Forget(shader);
        var modules = shader.Modules.Select(stage => stage.Module).DistinctBy(module => module.Handle).ToArray();
        shader.Modules.Clear();
        shader.ComputePipeline = default;

        var retired = new FrameResources.RetiredShader(pipelines, modules);
        if (IsOnRenderThread)
        {
            Unbind(shader);
            if (hasLastGraphicsPipeline && lastGraphicsKey.Shader == shader.Handle)
            {
                hasLastGraphicsPipeline = false;
                lastGraphicsPipeline = default;
            }
            Frame.RetiredShaders.Add(retired);
            return;
        }

        pendingUnbinds.Enqueue(shader);
        Interlocked.Increment(ref pendingUnbindCount);
        pendingRetireShaders.Enqueue(retired);
        Interlocked.Increment(ref pendingRetireCount);
    }

    /* Render targets and vertex arrays own nothing of their own on the GPU */

    internal void DestroyRenderTarget(RenderTarget target) => Unbind(target);

    internal void DestroyVertexArray(VertexArray array) => Unbind(array);
}
