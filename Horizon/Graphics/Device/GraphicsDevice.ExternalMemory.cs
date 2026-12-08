using System.Runtime.InteropServices;

using Horizon.Graphics.Vulkan;
using Horizon.Logging;

using Silk.NET.Vulkan;

using Image = Silk.NET.Vulkan.Image;

namespace Horizon.Graphics;

/// <summary>Cross-process GPU texture sharing backend supported by the active Vulkan device.</summary>
public enum ExternalMemoryTransportKind
{
    None = 0,
    Win32NtHandle = 1,
    OpaqueFd = 2,
    MetalIoSurface = 3
}

/// <summary>Portable handle metadata describing an exported GPU image allocation across processes.</summary>
public readonly record struct ExternalTextureHandle(
    ExternalMemoryTransportKind Kind,
    nint Handle,
    int SourceProcessId,
    ulong AllocationSize,
    uint Width,
    uint Height,
    PixelFormat Format,
    long Generation)
{
    public bool IsValid => Kind != ExternalMemoryTransportKind.None && Handle != 0 && Width > 0 && Height > 0;
}

public sealed unsafe partial class GraphicsDevice
{
    private const uint PROCESS_DUP_HANDLE = 0x0040;
    private const uint DUPLICATE_SAME_ACCESS = 0x0002;

    /// <summary>Cross-process external memory transport supported by the active Vulkan device.</summary>
    public ExternalMemoryTransportKind ExternalMemoryKind => Context.ExternalMemoryKind;

    /// <summary>Whether exporting GPU image allocations to another process is supported.</summary>
    public bool SupportsExternalMemoryExport => Context.SupportsExternalMemoryExport;

    /// <summary>Whether importing external GPU image allocations from another process is supported.</summary>
    public bool SupportsExternalMemoryImport => Context.SupportsExternalMemoryImport;

    /// <summary>
    /// Creates an offscreen color texture backed by a dedicated exportable GPU memory allocation and exports an
    /// OS handle (<c>VK_KHR_external_memory_win32</c> NT handle or <c>VK_KHR_external_memory_fd</c> opaque FD).
    /// </summary>
    public bool TryCreateExportedOffscreenTexture(
        uint width,
        uint height,
        PixelFormat format,
        out Texture? texture,
        out ExternalTextureHandle exported,
        out string? error)
    {
        return TryCreateExportedOffscreenTexture(width, height, format, generation: 1, out texture, out exported, out error);
    }

    internal bool TryCreateExportedOffscreenTexture(
        uint width,
        uint height,
        PixelFormat format,
        long generation,
        out Texture? texture,
        out ExternalTextureHandle exported,
        out string? error)
    {
        texture = null;
        exported = default;
        error = null;

        if (!SupportsExternalMemoryExport || width == 0 || height == 0)
        {
            error = "Vulkan external memory export is not supported on this device.";
            return false;
        }

        if (format is not (PixelFormat.Rgba8 or PixelFormat.Rgba8Srgb or PixelFormat.Rgba16F))
        {
            error = $"Unsupported external texture pixel format '{format}'.";
            return false;
        }

        ExternalMemoryHandleTypeFlags handleType = Context.ExternalMemoryKind switch
        {
            ExternalMemoryTransportKind.Win32NtHandle => ExternalMemoryHandleTypeFlags.OpaqueWin32Bit,
            ExternalMemoryTransportKind.OpaqueFd => ExternalMemoryHandleTypeFlags.OpaqueFDBit,
            _ => ExternalMemoryHandleTypeFlags.None
        };

        if (handleType == ExternalMemoryHandleTypeFlags.None)
        {
            error = $"External memory transport '{Context.ExternalMemoryKind}' does not support handle export.";
            return false;
        }

        Format vkFormat = FormatOf(format);
        var extImageInfo = new ExternalMemoryImageCreateInfo
        {
            SType = StructureType.ExternalMemoryImageCreateInfo,
            HandleTypes = handleType
        };

        var imageInfo = new ImageCreateInfo
        {
            SType = StructureType.ImageCreateInfo,
            PNext = &extImageInfo,
            ImageType = ImageType.Type2D,
            Format = vkFormat,
            Extent = new Extent3D(width, height, 1),
            MipLevels = 1,
            ArrayLayers = 1,
            Samples = SampleCountFlags.Count1Bit,
            Tiling = ImageTiling.Optimal,
            Usage = ImageUsageFlags.TransferSrcBit | ImageUsageFlags.TransferDstBit | ImageUsageFlags.SampledBit | ImageUsageFlags.ColorAttachmentBit,
            SharingMode = SharingMode.Exclusive,
            InitialLayout = ImageLayout.Undefined
        };

        Image image = default;
        ImageView view = default;
        DeviceMemory dedicatedMemory = default;
        nint nativeHandle = 0;

        try
        {
            Result res = Vk.CreateImage(Device, in imageInfo, null, out image);
            if (res != Result.Success)
            {
                error = $"vkCreateImage failed with {res}.";
                return false;
            }

            Vk.GetImageMemoryRequirements(Device, image, out MemoryRequirements requirements);
            uint memoryTypeIndex = FindMemoryTypeIndex(requirements.MemoryTypeBits, MemoryPropertyFlags.DeviceLocalBit);
            if (memoryTypeIndex == uint.MaxValue)
            {
                error = "No compatible DEVICE_LOCAL memory type for external image.";
                CleanupPartialExternal(image, view, dedicatedMemory, nativeHandle);
                return false;
            }

            var dedicatedAlloc = new MemoryDedicatedAllocateInfo
            {
                SType = StructureType.MemoryDedicatedAllocateInfo,
                Image = image
            };

            var exportAlloc = new ExportMemoryAllocateInfo
            {
                SType = StructureType.ExportMemoryAllocateInfo,
                PNext = &dedicatedAlloc,
                HandleTypes = handleType
            };

            var allocInfo = new MemoryAllocateInfo
            {
                SType = StructureType.MemoryAllocateInfo,
                PNext = &exportAlloc,
                AllocationSize = requirements.Size,
                MemoryTypeIndex = memoryTypeIndex
            };

            res = Vk.AllocateMemory(Device, in allocInfo, null, out dedicatedMemory);
            if (res != Result.Success)
            {
                error = $"vkAllocateMemory (export) failed with {res}.";
                CleanupPartialExternal(image, view, dedicatedMemory, nativeHandle);
                return false;
            }

            res = Vk.BindImageMemory(Device, image, dedicatedMemory, 0);
            if (res != Result.Success)
            {
                error = $"vkBindImageMemory failed with {res}.";
                CleanupPartialExternal(image, view, dedicatedMemory, nativeHandle);
                return false;
            }

            if (Context.ExternalMemoryKind == ExternalMemoryTransportKind.Win32NtHandle && Context.KhrExternalMemoryWin32 is { } win32)
            {
                var getInfo = new MemoryGetWin32HandleInfoKHR
                {
                    SType = StructureType.MemoryGetWin32HandleInfoKhr,
                    Memory = dedicatedMemory,
                    HandleType = ExternalMemoryHandleTypeFlags.OpaqueWin32Bit
                };

                res = win32.GetMemoryWin32Handle(Device, in getInfo, &nativeHandle);
                if (res != Result.Success || nativeHandle == 0)
                {
                    error = $"vkGetMemoryWin32HandleKHR failed with {res}.";
                    CleanupPartialExternal(image, view, dedicatedMemory, nativeHandle);
                    return false;
                }
            }
            else if (Context.ExternalMemoryKind == ExternalMemoryTransportKind.OpaqueFd && Context.KhrExternalMemoryFd is { } fdExt)
            {
                var getInfo = new MemoryGetFdInfoKHR
                {
                    SType = StructureType.MemoryGetFDInfoKhr,
                    Memory = dedicatedMemory,
                    HandleType = ExternalMemoryHandleTypeFlags.OpaqueFDBit
                };

                int fd = -1;
                res = fdExt.GetMemoryF(Device, in getInfo, &fd);
                if (res != Result.Success || fd < 0)
                {
                    error = $"vkGetMemoryFdKHR failed with {res}.";
                    CleanupPartialExternal(image, view, dedicatedMemory, 0);
                    return false;
                }

                nativeHandle = fd;
            }

            var viewInfo = new ImageViewCreateInfo
            {
                SType = StructureType.ImageViewCreateInfo,
                Image = image,
                ViewType = ImageViewType.Type2D,
                Format = vkFormat,
                SubresourceRange = new ImageSubresourceRange(ImageAspectFlags.ColorBit, 0, 1, 0, 1)
            };

            res = Vk.CreateImageView(Device, in viewInfo, null, out view);
            if (res != Result.Success)
            {
                error = $"vkCreateImageView failed with {res}.";
                CleanupPartialExternal(image, view, dedicatedMemory, nativeHandle);
                return false;
            }

            var def = new TextureDefinition(format, Smooth: false, Repeat: false, Border: false, Mipmaps: false, Usage: TextureUsage.Sampled | TextureUsage.RenderTarget);
            var tex = new Texture(this, width, height, def)
            {
                Name = $"exported offscreen ({width}x{height})",
                Image = image,
                View = view,
                DedicatedMemory = dedicatedMemory,
                ExternalHandle = nativeHandle,
                VkFormat = vkFormat,
                MipLevels = 1,
                Aspect = ImageAspectFlags.ColorBit,
                Layout = ImageLayout.Undefined,
                LastStage = PipelineStageFlags2.TopOfPipeBit,
                LastAccess = AccessFlags2.None,
                DefaultSampler = SamplerFor(def.Sampler),
            };
            tex.BindlessIndex = Bindless.Add(view, tex.DefaultSampler);
            int live = Interlocked.Increment(ref liveTextures);
            if (IsOnRenderThread) Statistics.Textures = live;
            LabelTexture(tex);

            texture = tex;
            exported = new ExternalTextureHandle(
                Context.ExternalMemoryKind,
                nativeHandle,
                Environment.ProcessId,
                requirements.Size,
                width,
                height,
                format,
                generation);
            return true;
        }
        catch (Exception ex)
        {
            error = ex.Message;
            CleanupPartialExternal(image, view, dedicatedMemory, nativeHandle);
            return false;
        }
    }

    /// <summary>
    /// Imports an exported cross-process GPU image handle into a bindless-ready <see cref="Texture"/> usable by
    /// <c>UIDrawList.Image(...)</c>. Disposing the returned texture releases all imported Vulkan and OS resources.
    /// </summary>
    public bool TryImportExternalTexture(in ExternalTextureHandle handle, out Texture? texture, out string? error)
    {
        texture = null;
        error = null;

        if (!SupportsExternalMemoryImport || !handle.IsValid || handle.Kind != Context.ExternalMemoryKind)
        {
            error = $"Cannot import external texture (device={Context.ExternalMemoryKind}, handle={handle.Kind}, valid={handle.IsValid}).";
            return false;
        }

        ExternalMemoryHandleTypeFlags handleType = handle.Kind switch
        {
            ExternalMemoryTransportKind.Win32NtHandle => ExternalMemoryHandleTypeFlags.OpaqueWin32Bit,
            ExternalMemoryTransportKind.OpaqueFd => ExternalMemoryHandleTypeFlags.OpaqueFDBit,
            _ => ExternalMemoryHandleTypeFlags.None
        };

        if (handleType == ExternalMemoryHandleTypeFlags.None)
        {
            error = $"External memory import for '{handle.Kind}' is not supported.";
            return false;
        }

        nint localHandle = 0;
        bool ownsLocalHandle = false;
        Image image = default;
        ImageView view = default;
        DeviceMemory dedicatedMemory = default;

        try
        {
            if (handle.Kind == ExternalMemoryTransportKind.Win32NtHandle)
            {
                if (!OperatingSystem.IsWindows())
                {
                    error = "Win32 NT handle import requires Windows.";
                    return false;
                }

                if (!TryDuplicateWin32Handle(handle.SourceProcessId, handle.Handle, out localHandle, out error))
                    return false;
                ownsLocalHandle = true;
            }
            else if (handle.Kind == ExternalMemoryTransportKind.OpaqueFd)
            {
                localHandle = handle.Handle;
                ownsLocalHandle = false;
            }

            Format vkFormat = FormatOf(handle.Format);
            var extImageInfo = new ExternalMemoryImageCreateInfo
            {
                SType = StructureType.ExternalMemoryImageCreateInfo,
                HandleTypes = handleType
            };

            var imageInfo = new ImageCreateInfo
            {
                SType = StructureType.ImageCreateInfo,
                PNext = &extImageInfo,
                ImageType = ImageType.Type2D,
                Format = vkFormat,
                Extent = new Extent3D(handle.Width, handle.Height, 1),
                MipLevels = 1,
                ArrayLayers = 1,
                Samples = SampleCountFlags.Count1Bit,
                Tiling = ImageTiling.Optimal,
                Usage = ImageUsageFlags.SampledBit | ImageUsageFlags.TransferSrcBit,
                SharingMode = SharingMode.Exclusive,
                InitialLayout = ImageLayout.Undefined
            };

            Result res = Vk.CreateImage(Device, in imageInfo, null, out image);
            if (res != Result.Success)
            {
                error = $"vkCreateImage (import) failed with {res}.";
                CleanupPartialExternal(image, view, dedicatedMemory, ownsLocalHandle ? localHandle : 0);
                return false;
            }

            Vk.GetImageMemoryRequirements(Device, image, out MemoryRequirements requirements);
            uint memoryTypeIndex = FindMemoryTypeIndex(requirements.MemoryTypeBits, MemoryPropertyFlags.DeviceLocalBit);
            if (memoryTypeIndex == uint.MaxValue)
            {
                error = "No compatible DEVICE_LOCAL memory type for imported image.";
                CleanupPartialExternal(image, view, dedicatedMemory, ownsLocalHandle ? localHandle : 0);
                return false;
            }

            var dedicatedAlloc = new MemoryDedicatedAllocateInfo
            {
                SType = StructureType.MemoryDedicatedAllocateInfo,
                Image = image
            };

            ulong allocSize = Math.Max(requirements.Size, handle.AllocationSize);

            if (handle.Kind == ExternalMemoryTransportKind.Win32NtHandle)
            {
                var importWin32 = new ImportMemoryWin32HandleInfoKHR
                {
                    SType = StructureType.ImportMemoryWin32HandleInfoKhr,
                    PNext = &dedicatedAlloc,
                    HandleType = ExternalMemoryHandleTypeFlags.OpaqueWin32Bit,
                    Handle = localHandle
                };

                var allocInfo = new MemoryAllocateInfo
                {
                    SType = StructureType.MemoryAllocateInfo,
                    PNext = &importWin32,
                    AllocationSize = allocSize,
                    MemoryTypeIndex = memoryTypeIndex
                };

                res = Vk.AllocateMemory(Device, in allocInfo, null, out dedicatedMemory);
            }
            else
            {
                var importFd = new ImportMemoryFdInfoKHR
                {
                    SType = StructureType.ImportMemoryFDInfoKhr,
                    PNext = &dedicatedAlloc,
                    HandleType = ExternalMemoryHandleTypeFlags.OpaqueFDBit,
                    Fd = (int)localHandle
                };

                var allocInfo = new MemoryAllocateInfo
                {
                    SType = StructureType.MemoryAllocateInfo,
                    PNext = &importFd,
                    AllocationSize = allocSize,
                    MemoryTypeIndex = memoryTypeIndex
                };

                res = Vk.AllocateMemory(Device, in allocInfo, null, out dedicatedMemory);
                if (res == Result.Success)
                    ownsLocalHandle = false; // Vulkan assumes ownership of the imported FD on success
            }

            if (res != Result.Success)
            {
                error = $"vkAllocateMemory (import) failed with {res}.";
                CleanupPartialExternal(image, view, dedicatedMemory, ownsLocalHandle ? localHandle : 0);
                return false;
            }

            res = Vk.BindImageMemory(Device, image, dedicatedMemory, 0);
            if (res != Result.Success)
            {
                error = $"vkBindImageMemory (import) failed with {res}.";
                CleanupPartialExternal(image, view, dedicatedMemory, ownsLocalHandle ? localHandle : 0);
                return false;
            }

            var viewInfo = new ImageViewCreateInfo
            {
                SType = StructureType.ImageViewCreateInfo,
                Image = image,
                ViewType = ImageViewType.Type2D,
                Format = vkFormat,
                SubresourceRange = new ImageSubresourceRange(ImageAspectFlags.ColorBit, 0, 1, 0, 1)
            };

            res = Vk.CreateImageView(Device, in viewInfo, null, out view);
            if (res != Result.Success)
            {
                error = $"vkCreateImageView (import) failed with {res}.";
                CleanupPartialExternal(image, view, dedicatedMemory, ownsLocalHandle ? localHandle : 0);
                return false;
            }

            var def = new TextureDefinition(handle.Format, Smooth: true, Repeat: false, Border: false, Mipmaps: false, Usage: TextureUsage.Sampled);
            var tex = new Texture(this, handle.Width, handle.Height, def)
            {
                Name = $"imported external ({handle.Width}x{handle.Height})",
                Image = image,
                View = view,
                DedicatedMemory = dedicatedMemory,
                ExternalHandle = ownsLocalHandle ? localHandle : 0,
                VkFormat = vkFormat,
                MipLevels = 1,
                Aspect = ImageAspectFlags.ColorBit,
                Layout = ImageLayout.Undefined,
                LastStage = PipelineStageFlags2.TopOfPipeBit,
                LastAccess = AccessFlags2.None,
                DefaultSampler = SamplerFor(def.Sampler),
            };
            tex.BindlessIndex = Bindless.Add(view, tex.DefaultSampler);
            int live = Interlocked.Increment(ref liveTextures);
            if (IsOnRenderThread)
            {
                Statistics.Textures = live;
                Transition(tex, ImageLayout.ShaderReadOnlyOptimal, PipelineStageFlags2.AllGraphicsBit | PipelineStageFlags2.ComputeShaderBit, AccessFlags2.ShaderSampledReadBit);
            }
            else
            {
                pendingTextureOps.Enqueue(new PendingTextureOp(
                    tex,
                    Pixels: null,
                    TexelFormat: default,
                    UploadPixels: false,
                    ClearZero: false,
                    GenerateMipmaps: false,
                    TransitionSampled: true));
                Interlocked.Increment(ref pendingTextureOpCount);
            }
            LabelTexture(tex);

            texture = tex;
            return true;
        }
        catch (Exception ex)
        {
            error = ex.Message;
            CleanupPartialExternal(image, view, dedicatedMemory, ownsLocalHandle ? localHandle : 0);
            return false;
        }
    }

    private void CleanupPartialExternal(Image image, ImageView view, DeviceMemory memory, nint ownedHandle)
    {
        if (view.Handle != 0) Vk.DestroyImageView(Device, view, null);
        if (image.Handle != 0) Vk.DestroyImage(Device, image, null);
        if (memory.Handle != 0) Vk.FreeMemory(Device, memory, null);
        if (ownedHandle != 0) CloseExternalHandle(ownedHandle);
    }

    private uint FindMemoryTypeIndex(uint allowedBits, MemoryPropertyFlags requiredFlags)
    {
        var props = Context.MemoryProperties;
        for (uint i = 0; i < props.MemoryTypeCount; i++)
        {
            if ((allowedBits & (1u << (int)i)) == 0)
                continue;
            if ((props.MemoryTypes[(int)i].PropertyFlags & requiredFlags) == requiredFlags)
                return i;
        }
        return uint.MaxValue;
    }

    private static bool TryDuplicateWin32Handle(int sourceProcessId, nint sourceHandle, out nint duplicated, out string? error)
    {
        duplicated = 0;
        error = null;

        nint currentProcess = GetCurrentProcess();
        nint srcProcess = sourceProcessId == Environment.ProcessId
            ? currentProcess
            : OpenProcess(PROCESS_DUP_HANDLE, false, (uint)sourceProcessId);

        if (srcProcess == 0)
        {
            error = $"OpenProcess({sourceProcessId}) failed (Win32 error {Marshal.GetLastPInvokeError()}).";
            return false;
        }

        try
        {
            if (!DuplicateHandle(srcProcess, sourceHandle, currentProcess, out duplicated, 0, false, DUPLICATE_SAME_ACCESS))
            {
                error = $"DuplicateHandle failed (Win32 error {Marshal.GetLastPInvokeError()}).";
                duplicated = 0;
                return false;
            }
            return true;
        }
        finally
        {
            if (sourceProcessId != Environment.ProcessId)
                CloseHandle(srcProcess);
        }
    }

    internal static void CloseExternalHandle(nint handle)
    {
        if (handle == 0)
            return;

        if (OperatingSystem.IsWindows())
            CloseHandle(handle);
        else if (OperatingSystem.IsLinux())
            _ = PosixClose((int)handle);
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern nint OpenProcess(uint desiredAccess, [MarshalAs(UnmanagedType.Bool)] bool inheritHandle, uint processId);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern nint GetCurrentProcess();

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DuplicateHandle(
        nint hSourceProcessHandle,
        nint hSourceHandle,
        nint hTargetProcessHandle,
        out nint lpTargetHandle,
        uint dwDesiredAccess,
        [MarshalAs(UnmanagedType.Bool)] bool bInheritHandle,
        uint dwOptions);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(nint hObject);

    [DllImport("libc", EntryPoint = "close")]
    private static extern int PosixClose(int fd);
}
