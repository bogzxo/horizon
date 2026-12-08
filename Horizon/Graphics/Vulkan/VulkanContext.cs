using System.Runtime.InteropServices;

using Horizon.Logging;
using Horizon.Platform;

using Silk.NET.Core;
using Silk.NET.Core.Native;
using Silk.NET.Vulkan;
using Silk.NET.Vulkan.Extensions.EXT;
using Silk.NET.Vulkan.Extensions.KHR;

namespace Horizon.Graphics.Vulkan;

/// <summary>
/// The instance, the physical device that was picked, the logical device and its queues. Made once by
/// <see cref="GraphicsDevice"/> and torn down with it. The card has to do Vulkan 1.3 with dynamic rendering,
/// synchronization2 and timeline semaphores, which every driver of the last few years does.
/// </summary>
internal sealed unsafe class VulkanContext : IDisposable
{
    private const string VALIDATION_LAYER = "VK_LAYER_KHRONOS_validation";
    private const string VALIDATION_VARIABLE = "HORIZON_VULKAN_VALIDATION";
    private const string LABELS_VARIABLE = "HORIZON_VULKAN_LABELS";
    private const string PORTABILITY_ENUMERATION = "VK_KHR_portability_enumeration";
    private const string PORTABILITY_SUBSET = "VK_KHR_portability_subset";
    private const string PUSH_DESCRIPTOR = "VK_KHR_push_descriptor";
    private const string SWAPCHAIN_COLORSPACE = "VK_EXT_swapchain_colorspace";
    private const string HDR_METADATA = "VK_EXT_hdr_metadata";
    private const string SURFACE_MAINTENANCE = "VK_EXT_surface_maintenance1";
    private const string SWAPCHAIN_MAINTENANCE = "VK_EXT_swapchain_maintenance1";
    private const string EXTERNAL_MEMORY = "VK_KHR_external_memory";
    private const string EXTERNAL_MEMORY_WIN32 = "VK_KHR_external_memory_win32";
    private const string EXTERNAL_MEMORY_FD = "VK_KHR_external_memory_fd";
    private const string DEDICATED_ALLOCATION = "VK_KHR_dedicated_allocation";
    private const string EXTERNAL_MEMORY_METAL = "VK_EXT_external_memory_metal";

    /// <summary>The Vulkan the instance asks for. A 1.3 card is still made, the device's own version is what it gets.</summary>
    public static readonly uint Version14 = Vk.MakeVersion(1, 4);

    public Vk Vk { get; }
    public Instance Instance { get; private set; }
    public PhysicalDevice PhysicalDevice { get; private set; }
    public Device Device { get; private set; }
    public SurfaceKHR Surface { get; private set; }

    public KhrSurface KhrSurface { get; private set; } = null!;
    public KhrSwapchain KhrSwapchain { get; private set; } = null!;

    public Queue GraphicsQueue { get; private set; }
    public Queue ComputeQueue { get; private set; }
    public Queue TransferQueue { get; private set; }

    public uint GraphicsFamily { get; private set; }
    public uint ComputeFamily { get; private set; }
    public uint TransferFamily { get; private set; }

    /// <summary>Whether the card has a compute queue that isn't the graphics one, for work that runs alongside the drawing.</summary>
    public bool HasAsyncCompute { get; private set; }

    /// <summary>Whether the card has a transfer queue of its own, for uploads off the render thread.</summary>
    public bool HasTransferQueue { get; private set; }

    public PhysicalDeviceProperties Properties { get; private set; }
    public PhysicalDeviceMemoryProperties MemoryProperties { get; private set; }
    public PhysicalDeviceLimits Limits => Properties.Limits;

    public string DeviceName { get; private set; } = string.Empty;
    public string DriverVersion { get; private set; } = string.Empty;
    public bool ValidationEnabled { get; private set; }

    /// <summary>
    /// Whether every object gets its name told to the driver and the GPU scopes are labelled, for RenderDoc and
    /// friends. On in a Debug build (HORIZON_VULKAN_LABELS=off turns it off), off in Release unless that says on.
    /// </summary>
    public bool LabelsEnabled { get; private set; }
    public bool TimestampsSupported { get; private set; }
    public float TimestampPeriod { get; private set; }

    /// <summary>The depth and stencil format the card has, the 24 plus 8 one when it does, 32 plus 8 otherwise.</summary>
    public Format DepthStencilFormat { get; private set; }

    /// <summary>Whether the bindless table may be written to while a frame that doesn't read the slot is in flight.</summary>
    public bool UpdateUnusedWhilePending { get; private set; }

    /// <summary>How many sampled images and samplers a set written after bind may hold, which sizes the bindless table.</summary>
    public uint MaxUpdateAfterBindSampledImages { get; private set; } = uint.MaxValue;
    public uint MaxUpdateAfterBindSamplers { get; private set; } = uint.MaxValue;

    /// <summary>
    /// Whether the card is a portability one (MoltenVK on a Mac), which does most of Vulkan and says so through
    /// VK_KHR_portability_subset. The device is made with that on, as the spec wants.
    /// </summary>
    public bool IsPortability { get; private set; }

    /// <summary>
    /// Whether the card takes how many indirect draws there are out of a buffer (vkCmdDrawIndirectCount), and whether
    /// it takes more than one indirect draw in a call at all. MoltenVK has the second and not the first.
    /// </summary>
    public bool HasDrawIndirectCount { get; private set; }

    public bool HasMultiDrawIndirect { get; private set; }

    /// <summary>Whether the card is Vulkan 1.4, rather than 1.3 with some of it as extensions.</summary>
    public bool Is14 { get; private set; }

    /// <summary>
    /// Whether descriptors can be pushed straight into the command buffer (1.4 core, VK_KHR_push_descriptor before it),
    /// which the textures and images of set 1 are then, rather than a set allocated and written every time they change.
    /// </summary>
    public bool HasPushDescriptors { get; private set; }

    /// <summary>How many descriptors one push may hold, 32 at the least where there's pushing at all.</summary>
    public uint MaxPushDescriptors { get; private set; }

    /// <summary>
    /// Whether images can be written from the CPU without a staging buffer or a command buffer (1.4's hostImageCopy),
    /// for the uploads of textures that are made on the loading thread.
    /// </summary>
    public bool HasHostImageCopy { get; private set; }

    /// <summary>The layout a host copy writes into and leaves an image in, one the card lists for host copies, sampled where it can be.</summary>
    public ImageLayout HostCopyLayout { get; private set; } = ImageLayout.General;

    // Whether a host copy into an image of a format and usage costs nothing when the GPU reads it, asked once each
    private readonly Dictionary<(Format, ImageUsageFlags), bool> hostCopyFits = [];

    /// <summary>Whether index buffers may be 8 bit (1.4's indexTypeUint8).</summary>
    public bool HasIndexUint8 { get; private set; }

    /// <summary>Whether 1.4's maintenance5 and maintenance6 are on, buffer ranges by size and the *2 binding calls.</summary>
    public bool HasMaintenance56 { get; private set; }

    /// <summary>Whether the card supports dual-source colour blending (Src1Color / OneMinusSrc1Color).</summary>
    public bool SupportsDualSourceBlend { get; private set; }

    /// <summary>Whether the instance enabled VK_EXT_swapchain_colorspace for HDR/EDR and wide-gamut swapchains.</summary>
    public bool HasSwapchainColorspace { get; private set; }
    internal KhrGetSurfaceCapabilities2? ResizeSurfaceCapabilities { get; private set; }

    internal delegate* unmanaged[Cdecl]<Device, SwapchainKHR, uint*, PastPresentationTimingGOOGLE*, Result> ReadPresentTimings { get; private set; }

    /// <summary>Whether the logical device enabled VK_EXT_hdr_metadata for SMPTE ST 2086 HDR metadata.</summary>
    public bool HasHdrMetadata { get; private set; }

    /// <summary>Zero-copy cross-process external memory transport negotiated for this Vulkan device.</summary>
    public ExternalMemoryTransportKind ExternalMemoryKind { get; private set; }

    /// <summary>Whether exporting GPU image allocations across processes is supported.</summary>
    public bool SupportsExternalMemoryExport { get; private set; }

    /// <summary>Whether importing external GPU image allocations from another process is supported.</summary>
    public bool SupportsExternalMemoryImport { get; private set; }

    internal KhrExternalMemoryWin32? KhrExternalMemoryWin32 { get; private set; }
    internal KhrExternalMemoryFd? KhrExternalMemoryFd { get; private set; }

    // The push descriptor extension's own functions, for a 1.3 card that has it
    private KhrPushDescriptor? khrPushDescriptor;

    // Every queue is submitted to under this, the render thread and whoever uploads on a transfer queue included
    public readonly Lock QueueLock = new();

    private ExtDebugUtils? debugUtils;
    private DebugUtilsMessengerEXT messenger;

    // The names and labels are handed over as C strings, one buffer reused for all of them
    private readonly byte[] labelBytes = new byte[256];
    private PfnDebugUtilsMessengerCallbackEXT? debugCallback;
    private readonly bool headless;

    /// <summary>What the validation layer (or the driver) had to say, for the engine's log.</summary>
    public Action<string, DebugLevel, int>? DebugMessage { get; set; }

    /// <summary>
    /// A context for a platform's surface, which is made along with the instance so the card picked is one that can
    /// show pictures in it.
    /// </summary>
    public VulkanContext(IPlatformSurface surfaceSource)
    {
        VulkanLoader.Configure();
        Vk = Vk.GetApi();
        headless = surfaceSource is IPlatformOffscreenSurface;

        StartVulkan([.. surfaceSource.VulkanInstanceExtensions], headless ? static () => { } : () => CreateSurface(surfaceSource));
        CreateDevice();
    }

    /// <summary>
    /// A context made before there is a window to draw into, the instance, the card and the device, with the surface
    /// to come later (<see cref="AttachSurface"/>). Making the device is a good part of what starting takes and the
    /// system making the window is another, so they're done side by side. Only where the platform knows what any of
    /// its windows will want of the instance and can say whether a queue shows pictures without a surface, see
    /// <see cref="IPlatformSurfaceAhead"/>.
    /// </summary>
    private VulkanContext(IPlatformSurfaceAhead ahead)
    {
        VulkanLoader.Configure();
        Vk = Vk.GetApi();

        presentsAhead = ahead;
        Horizon.Core.Diagnostics.StartupTrace.Mark("vulkan: loader configured");
        StartVulkan([.. ahead.VulkanInstanceExtensions], () => Horizon.Core.Diagnostics.StartupTrace.Mark("vulkan: instance made"));
        Horizon.Core.Diagnostics.StartupTrace.Mark("vulkan: card picked");
        CreateDevice();
    }

    /// <summary>
    /// Helper method to make the instance, whatever the window needs of it (its surface), and pick the card. If the loader
    /// was told to load only the driver of the card picked last time (VulkanLoader) and that came to nothing, all of it
    /// is done once more with every driver. The vendor of the card picked is kept for the next start.
    /// </summary>
    private void StartVulkan(string[] windowExtensions, Action withInstance)
    {
        try
        {
            CreateInstance(windowExtensions);
            withInstance();
            PickPhysicalDevice();
        }
        catch (Exception) when (VulkanLoader.ForgetDriver())
        {
            DropInstance();
            CreateInstance(windowExtensions);
            withInstance();
            PickPhysicalDevice();
        }

        VulkanLoader.Remember(Properties.VendorID);
    }

    /// <summary>Helper method to let go of an instance (and its surface and messenger) that came to nothing, to make it again.</summary>
    private void DropInstance()
    {
        if (Surface.Handle != 0 && KhrSurface is not null) KhrSurface.DestroySurface(Instance, Surface, null);
        if (messenger.Handle != 0) debugUtils?.DestroyDebugUtilsMessenger(Instance, messenger, null);
        if (Instance.Handle != 0) Vk.DestroyInstance(Instance, null);
        Surface = default;
        messenger = default;
        Instance = default;
        debugUtils = null;
        HasSwapchainColorspace = false;
        ResizeSurfaceCapabilities = null;
    }

    // How a queue's showing of pictures is asked of the card before there is a surface, for a context made ahead
    private readonly IPlatformSurfaceAhead? presentsAhead;

    // The instance extensions the instance was made with for the window, to check a surface attached later has them all
    private string[] instanceExtensions = [];

    /// <summary>How the swapchain's pictures are turned, as the surface attached last asked.</summary>
    public SurfaceTransformPolicy TransformPolicy { get; private set; }

    /// <summary>
    /// Makes a context ahead of the window, see the constructor above. Null where the platform has no way to (anything
    /// but desktop Windows now) or if it went wrong, the context is made the usual way once the window is there then.
    /// Any thread.
    /// </summary>
    public static VulkanContext? Prepare(IPlatformSurfaceAhead? ahead)
    {
        if (ahead is null)
            return null;

        try
        {
            return new VulkanContext(ahead);
        }
        catch (Exception e)
        {
            Log.Warning($"[Vulkan] Couldn't get the device going ahead of the window, it's made once the window is up instead. {e.Message}");
            return null;
        }
    }

    /// <summary>
    /// Gives the context a surface to draw into, the window's first one for a context made ahead (<see cref="Prepare"/>),
    /// or a new one after <see cref="DetachSurface"/>. Anything but <see cref="SurfaceAttachResult.Attached"/> leaves
    /// the context without a surface and the device as it was. A context made ahead that can't take its window's
    /// surface is no good, whoever asked disposes of it and makes one the usual way. The thread that draws.
    /// </summary>
    public SurfaceAttachResult AttachSurface(IPlatformSurface surfaceSource)
    {
        if (Surface.Handle != 0)
            return SurfaceAttachResult.AlreadyAttached;
        if (!surfaceSource.IsAvailable)
            return SurfaceAttachResult.Unavailable;
        if (SurfaceLifecycle.MissingExtensions(surfaceSource.VulkanInstanceExtensions, instanceExtensions).Count > 0)
            return SurfaceAttachResult.MissingExtensions;

        CreateSurface(surfaceSource);
        KhrSurface.GetPhysicalDeviceSurfaceSupport(PhysicalDevice, GraphicsFamily, Surface, out Bool32 presents);
        if (presents)
            return SurfaceAttachResult.Attached;

        DetachSurface();
        return SurfaceAttachResult.CannotPresent;
    }

    /// <summary>
    /// Destroys the surface, after which the host's native window may go. Whoever calls it has the swapchain gone and
    /// the GPU done with it first, see GraphicsDevice.DetachSurface.
    /// </summary>
    public void DetachSurface()
    {
        if (Surface.Handle != 0) KhrSurface.DestroySurface(Instance, Surface, null);
        Surface = default;
    }

    /// <summary>Whether there is a surface right now.</summary>
    public bool HasSurface => Surface.Handle != 0;

    /// <summary>Helper method to find an instance function by name, for a platform that calls Vulkan on its own.</summary>
    private nint InstanceFunction(string name) => (nint)Vk.GetInstanceProcAddr(Instance, name).Handle;

    private void CreateInstance(string[] windowExtensions)
    {
        string? setting = Environment.GetEnvironmentVariable(VALIDATION_VARIABLE);
        bool wantValidation = !string.Equals(setting, "off", StringComparison.OrdinalIgnoreCase) && setting != "0";
#if !DEBUG
        wantValidation = string.Equals(setting, "on", StringComparison.OrdinalIgnoreCase) || setting == "1";
#endif
        ValidationEnabled = wantValidation && HasLayer(VALIDATION_LAYER);

        string? labels = Environment.GetEnvironmentVariable(LABELS_VARIABLE);
        bool wantLabels = !string.Equals(labels, "off", StringComparison.OrdinalIgnoreCase) && labels != "0";
#if !DEBUG
        wantLabels = string.Equals(labels, "on", StringComparison.OrdinalIgnoreCase) || labels == "1";
#endif
        HashSet<string> available = InstanceExtensions();
        bool wantDebugUtils = (ValidationEnabled || wantLabels) && available.Contains(ExtDebugUtils.ExtensionName);

        var extensions = new List<string>(windowExtensions);
        instanceExtensions = windowExtensions;
        if (wantDebugUtils) extensions.Add(ExtDebugUtils.ExtensionName);

        HasSwapchainColorspace = !headless && available.Contains(SWAPCHAIN_COLORSPACE);
        if (HasSwapchainColorspace && !extensions.Contains(SWAPCHAIN_COLORSPACE, StringComparer.Ordinal))
            extensions.Add(SWAPCHAIN_COLORSPACE);
        bool surfaceMaintenance = !headless && OperatingSystem.IsWindows() && available.Contains(SURFACE_MAINTENANCE)
            && available.Contains(KhrGetSurfaceCapabilities2.ExtensionName);
        if (surfaceMaintenance)
        {
            if (!extensions.Contains(KhrGetSurfaceCapabilities2.ExtensionName))
                extensions.Add(KhrGetSurfaceCapabilities2.ExtensionName);
            if (!extensions.Contains(SURFACE_MAINTENANCE))
                extensions.Add(SURFACE_MAINTENANCE);
        }

        // A Mac's Vulkan is MoltenVK, which the loader keeps out of sight as a "portability" driver unless it is
        // asked for by name. Without this a Mac says it has no GPU at all
        var flags = InstanceCreateFlags.None;
        if (available.Contains(PORTABILITY_ENUMERATION))
        {
            extensions.Add(PORTABILITY_ENUMERATION);
            flags |= InstanceCreateFlags.EnumeratePortabilityBitKhr;
        }

        var layers = ValidationEnabled ? new[] { VALIDATION_LAYER } : [];

        var appInfo = new ApplicationInfo
        {
            SType = StructureType.ApplicationInfo,
            PApplicationName = (byte*)SilkMarshal.StringToPtr("Horizon"),
            ApplicationVersion = Vk.MakeVersion(1, 0, 0),
            PEngineName = (byte*)SilkMarshal.StringToPtr("Horizon"),
            EngineVersion = Vk.MakeVersion(1, 0, 0),
            ApiVersion = Version14
        };

        var createInfo = new InstanceCreateInfo
        {
            SType = StructureType.InstanceCreateInfo,
            Flags = flags,
            PApplicationInfo = &appInfo,
            EnabledExtensionCount = (uint)extensions.Count,
            PpEnabledExtensionNames = (byte**)SilkMarshal.StringArrayToPtr(extensions),
            EnabledLayerCount = (uint)layers.Length,
            PpEnabledLayerNames = layers.Length > 0 ? (byte**)SilkMarshal.StringArrayToPtr(layers) : null
        };

        Check(Vk.CreateInstance(in createInfo, null, out Instance instance), "creating the instance");
        Instance = instance;
        SilkMarshal.Free((nint)appInfo.PApplicationName);
        SilkMarshal.Free((nint)appInfo.PEngineName);
        SilkMarshal.Free((nint)createInfo.PpEnabledExtensionNames);
        if (createInfo.PpEnabledLayerNames != null) SilkMarshal.Free((nint)createInfo.PpEnabledLayerNames);

        if (Vk.TryGetInstanceExtension(Instance, out KhrSurface khrSurface))
            KhrSurface = khrSurface;
        else if (!headless)
            throw new InvalidOperationException("The Vulkan instance has no surface extension, there is nothing to draw into.");
        if (surfaceMaintenance && Vk.TryGetInstanceExtension(Instance, out KhrGetSurfaceCapabilities2 surfaceCaps))
            ResizeSurfaceCapabilities = surfaceCaps;

        if (wantDebugUtils && Vk.TryGetInstanceExtension(Instance, out ExtDebugUtils utils))
        {
            debugUtils = utils;
            LabelsEnabled = wantLabels;
            if (LabelsEnabled) Log.Info("[Vulkan] Every object is being named for the debugger.");
        }

        if (ValidationEnabled && debugUtils is not null)
        {
            debugCallback = new PfnDebugUtilsMessengerCallbackEXT(OnDebugMessage);

            var messengerInfo = new DebugUtilsMessengerCreateInfoEXT
            {
                SType = StructureType.DebugUtilsMessengerCreateInfoExt,
                MessageSeverity = DebugUtilsMessageSeverityFlagsEXT.WarningBitExt | DebugUtilsMessageSeverityFlagsEXT.ErrorBitExt,
                MessageType = DebugUtilsMessageTypeFlagsEXT.ValidationBitExt | DebugUtilsMessageTypeFlagsEXT.PerformanceBitExt | DebugUtilsMessageTypeFlagsEXT.GeneralBitExt,
                PfnUserCallback = debugCallback.Value
            };

            debugUtils.CreateDebugUtilsMessenger(Instance, in messengerInfo, null, out messenger);
            Log.Info("[Vulkan] The validation layer is on, every mistake is going in the log.");
        }
    }

    /// <summary>
    /// Tells the driver what an object is called, so a debugger (RenderDoc) shows "sprites.slang" rather than
    /// Pipeline 0x3f. Nothing happens unless <see cref="LabelsEnabled"/>. The name is cut off at 255 bytes.
    /// </summary>
    public void Name(ObjectType type, ulong handle, string? name)
    {
        if (!LabelsEnabled || handle == 0 || string.IsNullOrEmpty(name)) return;

        fixed (byte* pointer = labelBytes)
        {
            ToCString(name);
            var info = new DebugUtilsObjectNameInfoEXT
            {
                SType = StructureType.DebugUtilsObjectNameInfoExt,
                ObjectType = type,
                ObjectHandle = handle,
                PObjectName = pointer
            };
            debugUtils!.SetDebugUtilsObjectName(Device, in info);
        }
    }

    /// <summary>Opens a named stretch of a command buffer the debugger folds up as one, closed by <see cref="EndLabel"/>.</summary>
    public void BeginLabel(CommandBuffer cmd, string name)
    {
        if (!LabelsEnabled) return;

        fixed (byte* pointer = labelBytes)
        {
            ToCString(name);
            var label = new DebugUtilsLabelEXT { SType = StructureType.DebugUtilsLabelExt, PLabelName = pointer };
            debugUtils!.CmdBeginDebugUtilsLabel(cmd, in label);
        }
    }

    public void EndLabel(CommandBuffer cmd)
    {
        if (!LabelsEnabled) return;
        debugUtils!.CmdEndDebugUtilsLabel(cmd);
    }

    // Writes the name into labelBytes, UTF-8 and zero terminated, however long it is
    private void ToCString(string name)
    {
        var utf8 = System.Text.Encoding.UTF8;
        int chars = name.Length;

        // Nearly every name is a few words, which fits however it's encoded, and has nothing to count
        if (utf8.GetMaxByteCount(chars) < labelBytes.Length)
        {
            labelBytes[utf8.GetBytes(name.AsSpan(), labelBytes)] = 0;
            return;
        }

        while (chars > 0 && utf8.GetByteCount(name.AsSpan(0, chars)) >= labelBytes.Length) chars--;
        int written = utf8.GetBytes(name.AsSpan(0, chars), labelBytes);
        labelBytes[written] = 0;
    }

    private uint OnDebugMessage(DebugUtilsMessageSeverityFlagsEXT severity, DebugUtilsMessageTypeFlagsEXT type, DebugUtilsMessengerCallbackDataEXT* data, void* user)
    {
        var level = severity switch
        {
            DebugUtilsMessageSeverityFlagsEXT.ErrorBitExt => DebugLevel.High,
            DebugUtilsMessageSeverityFlagsEXT.WarningBitExt => DebugLevel.Medium,
            DebugUtilsMessageSeverityFlagsEXT.InfoBitExt => DebugLevel.Low,
            _ => DebugLevel.Note
        };

        string message = Marshal.PtrToStringAnsi((nint)data->PMessage) ?? string.Empty;
        DebugMessage?.Invoke(message, level, data->MessageIdNumber);
        return Vk.False;
    }

    // The names of the extensions an instance can be made with
    private HashSet<string> InstanceExtensions()
    {
        uint count = 0;
        Vk.EnumerateInstanceExtensionProperties((byte*)null, &count, null);
        var names = new HashSet<string>((int)count, StringComparer.Ordinal);
        if (count == 0) return names;

        var properties = new ExtensionProperties[count];
        fixed (ExtensionProperties* pointer = properties)
            Vk.EnumerateInstanceExtensionProperties((byte*)null, &count, pointer);

        for (int i = 0; i < count; i++)
        {
            fixed (byte* name = properties[i].ExtensionName)
            {
                if (Marshal.PtrToStringAnsi((nint)name) is { } text) names.Add(text);
            }
        }

        return names;
    }

    private HashSet<string> DeviceExtensionsOf(PhysicalDevice device)
    {
        uint count = 0;
        Vk.EnumerateDeviceExtensionProperties(device, (byte*)null, &count, null);
        var properties = new ExtensionProperties[count];
        if (count > 0)
        {
            fixed (ExtensionProperties* pointer = properties)
                Vk.EnumerateDeviceExtensionProperties(device, (byte*)null, &count, pointer);
        }

        var names = new HashSet<string>(StringComparer.Ordinal);
        foreach (var property in properties)
        {
            if (Marshal.PtrToStringAnsi((nint)property.ExtensionName) is { } name) names.Add(name);
        }

        return names;
    }

    /// <summary>
    /// Whether a card will do. Vulkan 1.3 at the least, and a queue that can draw and present. The 1.2 cards with 1.3's
    /// parts as extensions went with the Adreno 6xx tablets, SPIR-V 1.6 had stopped running on them anyway.
    /// </summary>
    private bool IsUsable(PhysicalDevice candidate, in PhysicalDeviceProperties properties) =>
        properties.ApiVersion >= Vk.Version13 && FindQueues(candidate, out _, out _, out _);

    private bool HasLayer(string name)
    {
        uint count = 0;
        Vk.EnumerateInstanceLayerProperties(&count, null);
        if (count == 0) return false;

        var layers = new LayerProperties[count];
        fixed (LayerProperties* pointer = layers)
            Vk.EnumerateInstanceLayerProperties(&count, pointer);

        foreach (var layer in layers)
        {
            if (Marshal.PtrToStringAnsi((nint)layer.LayerName) == name) return true;
        }

        return false;
    }

    private void CreateSurface(IPlatformSurface surfaceSource)
    {
        ulong made = surfaceSource.CreateVulkanSurface(Instance.Handle, InstanceFunction);
        if (made == 0)
            throw new InvalidOperationException("The platform made no Vulkan surface for its window.");
        Surface = new SurfaceKHR(made);
        TransformPolicy = surfaceSource.TransformPolicy;
    }

    private void PickPhysicalDevice()
    {
        uint count = 0;
        Vk.EnumeratePhysicalDevices(Instance, &count, null);
        if (count == 0) throw new InvalidOperationException("There is no GPU that does Vulkan on this machine.");

        var devices = new PhysicalDevice[count];
        fixed (PhysicalDevice* pointer = devices)
            Vk.EnumeratePhysicalDevices(Instance, &count, pointer);

        // A discrete card over an integrated one over whatever is left, as long as it can present and do 1.3
        PhysicalDevice? best = null;
        int bestScore = -1;
        foreach (var candidate in devices)
        {
            Vk.GetPhysicalDeviceProperties(candidate, out var properties);
            if (!IsUsable(candidate, in properties)) continue;

            int score = properties.DeviceType switch
            {
                PhysicalDeviceType.DiscreteGpu => 3,
                PhysicalDeviceType.IntegratedGpu => 2,
                PhysicalDeviceType.VirtualGpu => 1,
                _ => 0
            };

            if (score > bestScore)
            {
                best = candidate;
                bestScore = score;
            }
        }

        PhysicalDevice = best ?? throw new InvalidOperationException(
            "No GPU on this machine does Vulkan 1.3 (or 1.2 with dynamic rendering and synchronization2) with a queue that can draw and present. " +
            (OperatingSystem.IsMacOS() ? "On a Mac that is MoltenVK, 1.2.6 or later, which the game brings with it or the Vulkan SDK installs." : "Is the driver up to date?"));

        Vk.GetPhysicalDeviceProperties(PhysicalDevice, out var chosen);
        Vk.GetPhysicalDeviceMemoryProperties(PhysicalDevice, out var memory);
        Properties = chosen;
        MemoryProperties = memory;
        DeviceName = Marshal.PtrToStringAnsi((nint)chosen.DeviceName) ?? "a GPU";
        DriverVersion = $"{chosen.DriverVersion >> 22}.{(chosen.DriverVersion >> 14) & 0xFF}";
        TimestampPeriod = chosen.Limits.TimestampPeriod;
        TimestampsSupported = chosen.Limits.TimestampComputeAndGraphics && TimestampPeriod > 0.0f;

        DepthStencilFormat = SupportsDepthStencil(Format.D24UnormS8Uint) ? Format.D24UnormS8Uint : Format.D32SfloatS8Uint;
    }

    private bool SupportsDepthStencil(Format format)
    {
        Vk.GetPhysicalDeviceFormatProperties(PhysicalDevice, format, out var properties);
        return (properties.OptimalTilingFeatures & FormatFeatureFlags.DepthStencilAttachmentBit) != 0;
    }

    /// <summary>Whether a format can be written by compute shaders as a storage image, which the path tracer needs of its.</summary>
    public bool SupportsStorageImage(Format format)
    {
        Vk.GetPhysicalDeviceFormatProperties(PhysicalDevice, format, out var properties);
        return (properties.OptimalTilingFeatures & FormatFeatureFlags.StorageImageBit) != 0;
    }

    private bool FindQueues(PhysicalDevice device, out uint graphics, out int compute, out int transfer)
    {
        uint count = 0;
        Vk.GetPhysicalDeviceQueueFamilyProperties(device, &count, null);
        var families = new QueueFamilyProperties[count];
        fixed (QueueFamilyProperties* pointer = families)
            Vk.GetPhysicalDeviceQueueFamilyProperties(device, &count, pointer);

        graphics = uint.MaxValue;
        compute = -1;
        transfer = -1;

        for (uint i = 0; i < count; i++)
        {
            var flags = families[i].QueueFlags;
            bool presents = Presents(device, i);

            if (graphics == uint.MaxValue && (flags & QueueFlags.GraphicsBit) != 0 && presents)
                graphics = i;
            else if (compute < 0 && (flags & QueueFlags.ComputeBit) != 0 && (flags & QueueFlags.GraphicsBit) == 0)
                compute = (int)i;
            else if (transfer < 0 && (flags & QueueFlags.TransferBit) != 0 && (flags & (QueueFlags.GraphicsBit | QueueFlags.ComputeBit)) == 0)
                transfer = (int)i;
        }

        return graphics != uint.MaxValue;
    }

    /// <summary>
    /// Whether a queue family of a card can show pictures, in the window's surface, or before there is one (a context
    /// made ahead) as the platform answers for any of its windows, which <see cref="AttachSurface"/> checks again.
    /// </summary>
    private bool Presents(PhysicalDevice device, uint family)
    {
        if (headless)
            return true;

        if (Surface.Handle != 0)
        {
            KhrSurface.GetPhysicalDeviceSurfaceSupport(device, family, Surface, out Bool32 presents);
            return presents;
        }

        return presentsAhead is not null && presentsAhead.PresentsWithoutSurface(Instance.Handle, device.Handle, family, InstanceFunction);
    }

    private void CreateDevice()
    {
        FindQueues(PhysicalDevice, out uint graphics, out int compute, out int transfer);
        GraphicsFamily = graphics;
        HasAsyncCompute = compute >= 0;
        HasTransferQueue = transfer >= 0;
        ComputeFamily = HasAsyncCompute ? (uint)compute : graphics;
        TransferFamily = HasTransferQueue ? (uint)transfer : graphics;

        var families = new List<uint> { graphics };
        if (HasAsyncCompute) families.Add((uint)compute);
        if (HasTransferQueue) families.Add((uint)transfer);

        float priority = 1.0f;
        var queueInfos = new DeviceQueueCreateInfo[families.Count];
        for (int i = 0; i < families.Count; i++)
        {
            queueInfos[i] = new DeviceQueueCreateInfo
            {
                SType = StructureType.DeviceQueueCreateInfo,
                QueueFamilyIndex = families[i],
                QueueCount = 1,
                PQueuePriorities = &priority
            };
        }

        // What there is, so that only what is there is asked for. Every card is 1.3 (IsUsable), a 1.4 one says what of
        // 1.4 it has in a struct of its own, a 1.3 one may still push descriptors through the extension
        Is14 = Properties.ApiVersion >= Version14;
        var deviceExtensions = DeviceExtensionsOf(PhysicalDevice);

        var available14 = new PhysicalDeviceVulkan14Features { SType = StructureType.PhysicalDeviceVulkan14Features };
        var available13 = new PhysicalDeviceVulkan13Features { SType = StructureType.PhysicalDeviceVulkan13Features, PNext = Is14 ? &available14 : null };
        var available12 = new PhysicalDeviceVulkan12Features { SType = StructureType.PhysicalDeviceVulkan12Features, PNext = &available13 };
        var available11 = new PhysicalDeviceVulkan11Features { SType = StructureType.PhysicalDeviceVulkan11Features, PNext = &available12 };
        var available = new PhysicalDeviceFeatures2 { SType = StructureType.PhysicalDeviceFeatures2, PNext = &available11 };
        Vk.GetPhysicalDeviceFeatures2(PhysicalDevice, &available);

        if (!available13.DynamicRendering || !available13.Synchronization2 || !available12.TimelineSemaphore || !available12.DescriptorBindingPartiallyBound)
            throw new InvalidOperationException($"{DeviceName} hasn't got dynamic rendering, synchronization2, timeline semaphores and partially bound descriptors, which the engine can't do without.");

        // What a set written after bind may hold, for the bindless table, and how much one push of descriptors may
        var pushProperties = new PhysicalDevicePushDescriptorProperties { SType = StructureType.PhysicalDevicePushDescriptorProperties };
        var indexingProperties = new PhysicalDeviceDescriptorIndexingProperties { SType = StructureType.PhysicalDeviceDescriptorIndexingProperties, PNext = &pushProperties };
        var properties2 = new PhysicalDeviceProperties2 { SType = StructureType.PhysicalDeviceProperties2, PNext = &indexingProperties };
        Vk.GetPhysicalDeviceProperties2(PhysicalDevice, &properties2);
        MaxUpdateAfterBindSampledImages = indexingProperties.MaxDescriptorSetUpdateAfterBindSampledImages;
        MaxUpdateAfterBindSamplers = indexingProperties.MaxDescriptorSetUpdateAfterBindSamplers;
        UpdateUnusedWhilePending = available12.DescriptorBindingUpdateUnusedWhilePending;
        IsPortability = deviceExtensions.Contains(PORTABILITY_SUBSET);
        HasDrawIndirectCount = available12.DrawIndirectCount;
        HasMultiDrawIndirect = available.Features.MultiDrawIndirect;
        SupportsDualSourceBlend = available.Features.DualSrcBlend && Limits.MaxFragmentDualSrcAttachments >= 1;

        if (!available12.DescriptorIndexing || !available12.DescriptorBindingSampledImageUpdateAfterBind || !available12.ShaderSampledImageArrayNonUniformIndexing || !available12.RuntimeDescriptorArray)
            throw new InvalidOperationException($"{DeviceName} hasn't got descriptor indexing with update after bind, which the bindless textures can't do without.");

        // Slang writes a discard as OpDemoteToHelperInvocation for SPIR-V 1.6, and nearly every fragment shader of
        // the engine discards, so a module with it is only valid where the feature is turned on. 1.3 has it in core
        if (!available13.ShaderDemoteToHelperInvocation)
            throw new InvalidOperationException($"{DeviceName} hasn't got shader demote to helper invocation, which every shader that discards is compiled to.");

        if (!available11.ShaderDrawParameters)
            throw new InvalidOperationException($"{DeviceName} hasn't got shader draw parameters, which the instanced quads can't do without.");

        // What of 1.4 is turned on where the card has it, every one with the old way beside it. Pushing descriptors
        // needs room for set 1's twenty in one push. HORIZON_VULKAN14=off leaves all of it off, for a run to compare
        bool allow14 = !string.Equals(Environment.GetEnvironmentVariable("HORIZON_VULKAN14"), "off", StringComparison.OrdinalIgnoreCase);
        uint setOne = (uint)(ShaderPreprocessor.TEXTURE_BINDINGS * 2 + ShaderPreprocessor.IMAGE_BINDINGS);
        bool pushExtension = !Is14 && deviceExtensions.Contains(PUSH_DESCRIPTOR);
        HasPushDescriptors = allow14 && (Is14 ? (bool)available14.PushDescriptor : pushExtension) && pushProperties.MaxPushDescriptors >= setOne;
        MaxPushDescriptors = pushProperties.MaxPushDescriptors;
        HasHostImageCopy = allow14 && Is14 && available14.HostImageCopy;
        HasIndexUint8 = allow14 && Is14 && available14.IndexTypeUint8;
        HasMaintenance56 = allow14 && Is14 && available14.Maintenance5 && available14.Maintenance6;

        // The layouts a host copy may write into, sampled reading best of them, General where that isn't one
        if (HasHostImageCopy)
        {
            HostCopyLayout = PickHostCopyLayout();
            HasHostImageCopy = HostCopyLayout != ImageLayout.Undefined;
        }

        var features14 = new PhysicalDeviceVulkan14Features
        {
            SType = StructureType.PhysicalDeviceVulkan14Features,
            PushDescriptor = HasPushDescriptors,
            HostImageCopy = HasHostImageCopy,
            IndexTypeUint8 = HasIndexUint8,
            Maintenance5 = HasMaintenance56,
            Maintenance6 = HasMaintenance56
        };

        var features13 = new PhysicalDeviceVulkan13Features
        {
            SType = StructureType.PhysicalDeviceVulkan13Features,
            PNext = Is14 ? &features14 : null,
            DynamicRendering = true,
            Synchronization2 = true,
            ShaderDemoteToHelperInvocation = true,
            Maintenance4 = available13.Maintenance4
        };

        var features12 = new PhysicalDeviceVulkan12Features
        {
            SType = StructureType.PhysicalDeviceVulkan12Features,
            PNext = &features13,
            TimelineSemaphore = true,
            DescriptorIndexing = true,
            DescriptorBindingPartiallyBound = true,
            DescriptorBindingSampledImageUpdateAfterBind = true,
            DescriptorBindingUpdateUnusedWhilePending = available12.DescriptorBindingUpdateUnusedWhilePending,
            ShaderSampledImageArrayNonUniformIndexing = true,
            RuntimeDescriptorArray = true,
            HostQueryReset = available12.HostQueryReset,
            DrawIndirectCount = available12.DrawIndirectCount
        };

        var features11 = new PhysicalDeviceVulkan11Features
        {
            SType = StructureType.PhysicalDeviceVulkan11Features,
            PNext = &features12,
            ShaderDrawParameters = true
        };

        var features = new PhysicalDeviceFeatures2
        {
            SType = StructureType.PhysicalDeviceFeatures2,
            PNext = &features11,
            Features = new PhysicalDeviceFeatures
            {
                MultiDrawIndirect = available.Features.MultiDrawIndirect,
                FragmentStoresAndAtomics = available.Features.FragmentStoresAndAtomics,
                VertexPipelineStoresAndAtomics = available.Features.VertexPipelineStoresAndAtomics,
                ShaderStorageImageWriteWithoutFormat = available.Features.ShaderStorageImageWriteWithoutFormat,
                ShaderStorageImageReadWithoutFormat = available.Features.ShaderStorageImageReadWithoutFormat,
                IndependentBlend = available.Features.IndependentBlend,
                DualSrcBlend = available.Features.DualSrcBlend,
                ShaderInt64 = available.Features.ShaderInt64,
                FillModeNonSolid = available.Features.FillModeNonSolid,
                WideLines = available.Features.WideLines
            }
        };

        var extensions = new List<string>();
        if (!headless)
            extensions.Add(KhrSwapchain.ExtensionName);
        var resize = new PhysicalDeviceSwapchainMaintenance1FeaturesEXT
        {
            SType = StructureType.PhysicalDeviceSwapchainMaintenance1FeaturesExt
        };
        if (!headless && ResizeSurfaceCapabilities is not null && deviceExtensions.Contains(SWAPCHAIN_MAINTENANCE))
        {
            var resizeFeatures = new PhysicalDeviceFeatures2 { SType = StructureType.PhysicalDeviceFeatures2, PNext = &resize };
            Vk.GetPhysicalDeviceFeatures2(PhysicalDevice, &resizeFeatures);
        }
        if (resize.SwapchainMaintenance1)
        {
            extensions.Add(SWAPCHAIN_MAINTENANCE);
            resize.PNext = features.PNext;
            features.PNext = &resize;
        }
        else
        {
            ResizeSurfaceCapabilities = null;
        }
        if (HasPushDescriptors && !Is14) extensions.Add(PUSH_DESCRIPTOR);

        HasHdrMetadata = !headless && deviceExtensions.Contains(HDR_METADATA);
        if (HasHdrMetadata) extensions.Add(HDR_METADATA);

        // The spec says a portability card has to be made with this on, and MoltenVK is one
        if (IsPortability) extensions.Add(PORTABILITY_SUBSET);

        const string displayTiming = "VK_GOOGLE_display_timing";
        bool moltenVk = OperatingSystem.IsMacOS() && IsPortability;
        bool displayTimingOff = moltenVk && string.Equals(Environment.GetEnvironmentVariable("HORIZON_DISPLAY_TIMING"), "off", StringComparison.OrdinalIgnoreCase);
        bool enableDisplayTiming = !headless && moltenVk && !displayTimingOff && deviceExtensions.Contains(displayTiming);
        if (enableDisplayTiming) extensions.Add(displayTiming);

        bool hasExtMemCore = Properties.ApiVersion >= Vk.Version11 || deviceExtensions.Contains(EXTERNAL_MEMORY);
        bool hasDedicatedAlloc = Properties.ApiVersion >= Vk.Version11 || deviceExtensions.Contains(DEDICATED_ALLOCATION);
        if (deviceExtensions.Contains(EXTERNAL_MEMORY)) extensions.Add(EXTERNAL_MEMORY);
        if (Properties.ApiVersion < Vk.Version11 && deviceExtensions.Contains(DEDICATED_ALLOCATION))
            extensions.Add(DEDICATED_ALLOCATION);

        bool enableWin32ExtMem = OperatingSystem.IsWindows() && hasExtMemCore && deviceExtensions.Contains(EXTERNAL_MEMORY_WIN32);
        bool enableFdExtMem = OperatingSystem.IsLinux() && hasExtMemCore && deviceExtensions.Contains(EXTERNAL_MEMORY_FD);
        bool enableMetalExtMem = OperatingSystem.IsMacOS() && hasExtMemCore && deviceExtensions.Contains(EXTERNAL_MEMORY_METAL);
        if (enableWin32ExtMem) extensions.Add(EXTERNAL_MEMORY_WIN32);
        if (enableFdExtMem) extensions.Add(EXTERNAL_MEMORY_FD);
        if (enableMetalExtMem) extensions.Add(EXTERNAL_MEMORY_METAL);

        fixed (DeviceQueueCreateInfo* queues = queueInfos)
        {
            var createInfo = new DeviceCreateInfo
            {
                SType = StructureType.DeviceCreateInfo,
                PNext = &features,
                QueueCreateInfoCount = (uint)queueInfos.Length,
                PQueueCreateInfos = queues,
                EnabledExtensionCount = (uint)extensions.Count,
                PpEnabledExtensionNames = (byte**)SilkMarshal.StringArrayToPtr(extensions)
            };

            Check(Vk.CreateDevice(PhysicalDevice, in createInfo, null, out Device device), "creating the device");
            Device = device;
            SilkMarshal.Free((nint)createInfo.PpEnabledExtensionNames);
        }

        if (Vk.TryGetDeviceExtension(Instance, Device, out KhrSwapchain khrSwapchain))
            KhrSwapchain = khrSwapchain;
        else if (!headless)
            throw new InvalidOperationException("The device has no swapchain extension.");

        if (enableDisplayTiming)
        {
            var function = Vk.GetDeviceProcAddr(Device, "vkGetPastPresentationTimingGOOGLE");
            ReadPresentTimings = (delegate* unmanaged[Cdecl]<Device, SwapchainKHR, uint*, PastPresentationTimingGOOGLE*, Result>)function.Handle;
        }
        if (moltenVk)
            Log.Info($"[Vulkan] Display timing: {(displayTimingOff ? "off" : ReadPresentTimings != null ? "enabled" : "unavailable")}.");

        if (HasPushDescriptors && !Is14)
        {
            if (Vk.TryGetDeviceExtension(Instance, Device, out KhrPushDescriptor push)) khrPushDescriptor = push;
            else HasPushDescriptors = false;
        }

        if (enableWin32ExtMem && Vk.TryGetDeviceExtension(Instance, Device, out KhrExternalMemoryWin32 win32ExtMem))
        {
            KhrExternalMemoryWin32 = win32ExtMem;
            ExternalMemoryKind = ExternalMemoryTransportKind.Win32NtHandle;
            SupportsExternalMemoryExport = true;
            SupportsExternalMemoryImport = true;
        }
        else if (enableFdExtMem && Vk.TryGetDeviceExtension(Instance, Device, out KhrExternalMemoryFd fdExtMem))
        {
            KhrExternalMemoryFd = fdExtMem;
            ExternalMemoryKind = ExternalMemoryTransportKind.OpaqueFd;
            SupportsExternalMemoryExport = true;
            SupportsExternalMemoryImport = true;
        }
        else if (enableMetalExtMem && hasDedicatedAlloc)
        {
            ExternalMemoryKind = ExternalMemoryTransportKind.MetalIoSurface;
            SupportsExternalMemoryExport = false;
            SupportsExternalMemoryImport = false;
        }

        Vk.GetDeviceQueue(Device, graphics, 0, out Queue graphicsQueue);
        GraphicsQueue = graphicsQueue;

        if (HasAsyncCompute)
        {
            Vk.GetDeviceQueue(Device, (uint)compute, 0, out Queue computeQueue);
            ComputeQueue = computeQueue;
        }
        else ComputeQueue = GraphicsQueue;

        if (HasTransferQueue)
        {
            Vk.GetDeviceQueue(Device, (uint)transfer, 0, out Queue transferQueue);
            TransferQueue = transferQueue;
        }
        else TransferQueue = GraphicsQueue;

        Log.Info($"[Vulkan] {DeviceName}, driver {DriverVersion}, Vulkan {Properties.ApiVersion >> 22}.{(Properties.ApiVersion >> 12) & 0x3FF}{(IsPortability ? " (portability)" : "")}. " +
                 $"Async compute {(HasAsyncCompute ? "yes" : "no")}, transfer queue {(HasTransferQueue ? "yes" : "no")}, timestamps {(TimestampsSupported ? "yes" : "no")}.");
        Log.Info($"[Vulkan] Push descriptors {(HasPushDescriptors ? $"yes, {MaxPushDescriptors} a push" : "no")}, host image copy {(HasHostImageCopy ? "yes" : "no")}, " +
                 $"8 bit indices {(HasIndexUint8 ? "yes" : "no")}, maintenance5 and 6 {(HasMaintenance56 ? "yes" : "no")}{(allow14 ? "" : " (HORIZON_VULKAN14=off)")}.");
    }

    // The best of the layouts a host copy may write into, Undefined for none the engine can use
    private ImageLayout PickHostCopyLayout()
    {
        var hostProperties = new PhysicalDeviceHostImageCopyProperties { SType = StructureType.PhysicalDeviceHostImageCopyProperties };
        var properties = new PhysicalDeviceProperties2 { SType = StructureType.PhysicalDeviceProperties2, PNext = &hostProperties };
        Vk.GetPhysicalDeviceProperties2(PhysicalDevice, &properties);
        if (hostProperties.CopyDstLayoutCount == 0) return ImageLayout.Undefined;

        var layouts = new ImageLayout[hostProperties.CopyDstLayoutCount];
        fixed (ImageLayout* pointer = layouts)
        {
            hostProperties.PCopyDstLayouts = pointer;
            hostProperties.CopySrcLayoutCount = 0;
            hostProperties.PCopySrcLayouts = null;
            Vk.GetPhysicalDeviceProperties2(PhysicalDevice, &properties);
        }

        if (Array.IndexOf(layouts, ImageLayout.ShaderReadOnlyOptimal) >= 0) return ImageLayout.ShaderReadOnlyOptimal;
        if (Array.IndexOf(layouts, ImageLayout.General) >= 0) return ImageLayout.General;
        return ImageLayout.Undefined;
    }

    /// <summary>
    /// Whether an image of a format and usage can be written by a host copy and loses nothing on the GPU for it
    /// (optimalDeviceAccess, some cards lay a host copyable image out differently). Asked once a format and usage.
    /// </summary>
    public bool HostCopyFits(Format format, ImageUsageFlags usage)
    {
        if (!HasHostImageCopy) return false;
        lock (hostCopyFits)
        {
            if (hostCopyFits.TryGetValue((format, usage), out bool known)) return known;

            var performance = new HostImageCopyDevicePerformanceQuery { SType = StructureType.HostImageCopyDevicePerformanceQuery };
            var result = new ImageFormatProperties2 { SType = StructureType.ImageFormatProperties2, PNext = &performance };
            var info = new PhysicalDeviceImageFormatInfo2
            {
                SType = StructureType.PhysicalDeviceImageFormatInfo2,
                Format = format,
                Type = ImageType.Type2D,
                Tiling = ImageTiling.Optimal,
                Usage = usage | ImageUsageFlags.HostTransferBit
            };

            bool fits = Vk.GetPhysicalDeviceImageFormatProperties2(PhysicalDevice, &info, &result) == Result.Success && performance.OptimalDeviceAccess;
            hostCopyFits[(format, usage)] = fits;
            return fits;
        }
    }

    /// <summary>
    /// Pushes descriptors into a command buffer for a set of the layout, through 1.4's core call or the extension's.
    /// Only where <see cref="HasPushDescriptors"/> says so.
    /// </summary>
    public void PushDescriptors(CommandBuffer commands, PipelineBindPoint bindPoint, PipelineLayout layout, uint set, uint count, WriteDescriptorSet* writes)
    {
        if (khrPushDescriptor is { } extension) extension.CmdPushDescriptorSet(commands, bindPoint, layout, set, count, writes);
        else Vk.CmdPushDescriptorSet(commands, bindPoint, layout, set, count, writes);
    }

    /// <summary>Throws with what went wrong, for the calls that have no business failing.</summary>
    public static void Check(Result result, string doing)
    {
        if (result != Result.Success)
            throw new InvalidOperationException($"Vulkan said {result} while {doing}.");
    }

    public void WaitIdle()
    {
        lock (QueueLock)
            Vk.DeviceWaitIdle(Device);
    }

    public void Dispose()
    {
        if (Device.Handle != 0)
        {
            Vk.DeviceWaitIdle(Device);
            Vk.DestroyDevice(Device, null);
            Device = default;
        }

        if (Surface.Handle != 0)
        {
            KhrSurface.DestroySurface(Instance, Surface, null);
            Surface = default;
        }
        if (messenger.Handle != 0)
        {
            debugUtils?.DestroyDebugUtilsMessenger(Instance, messenger, null);
            messenger = default;
        }
        if (Instance.Handle != 0)
        {
            Vk.DestroyInstance(Instance, null);
            Instance = default;
        }
    }
}
