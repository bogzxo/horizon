@{
    # Scope data for scripts/coverage-2d.ps1. Plain data (Import-PowerShellDataFile): no code runs from here.
    # A rule says where a C# file is NOT part of the 2D parity claim and why. First matching rule wins.
    # Paths are repository relative with forward slashes, starting at the horizon repository root (the folder that
    # holds Horizon/, Horizon.UI/, Horizon.Tests/ and rust/).
    #
    # Scope values:
    #   2d             portable and in scope: a gap here is a gap in the port.
    #   3d             3D, ray tracing, voxels, foliage, weather, exploration or other 3D gameplay: out of scope by instruction.
    #   upscaler       upscaler and frame generation vendors (DLSS, FSR, XeSS, Streamline, MetalFX): out of scope by instruction.
    #   platform-os    behaviour of one operating system or one native API (Win32, Mac, Wayland, Vulkan loader, CLR hot reload,
    #                  native pseudo terminals): the Rust port runs on winit and wgpu, so there is nothing to port one for one.
    #                  What the behaviour is FOR can still be portable; see the notes in docs/coverage/crosswalk.md.
    #   hex            Hex, the separate editor product: out of scope by instruction.
    #   tooling        build or dev tooling of the C# solution with no runtime counterpart.
    Version = 1

    # Words in a test or production file that make it 3D. A file with one of these in its text is not claimed as 2D.
    Tokens3D = 'Mesh3D|Renderer3D|Camera3D|Scene3D|Entity3D|Transform3D|Voxel|RayTrac|PathTrac|Dlss|DLSS|Xess|Streamline|Bepu|Physics3D|Foliage|Weather|Gltf|Terrain3D|Skinned|Skyline|ExplorationActor|DeferredFancy|GBuffer'
    # Type names declared in the 3D production folders are added to the words above when they match this (they say 3D themselves).
    Names3D = '3D|^Exploration|^FirstPerson|^Mesh|^Voxel|^Terrain|^Foliage|^Weather|^Skyline|^Navmesh|^Gltf|^Skinned|^Photometric|^Reflection|^RayFrame|^RayQuery|^Geometry|^Building[A-Z]|^Sun[A-Z]|^Environment[A-Z]'

    # A file is taken as 3D by its words only when it uses this many of them: one mention in a settings menu or a comment
    # does not make a 2D test 3D. Words such as Vector3 and Matrix4x4 are not in the list because 2D code uses them too.
    Tokens3DMin = 3

    TestPathRules = @(
        @{ Path = '^Horizon\.Tests/(Foliage|Weather|Navigation)/'; Scope = '3d'; Reason = 'foliage, weather and 3D navigation folders' }
        @{ Path = '^Horizon\.Tests/Rendering/3D/'; Scope = '3d'; Reason = 'Rendering/3D' }
        @{ Path = '^Horizon\.Tests/Graphics/Temporal/'; Scope = 'upscaler'; Reason = 'temporal upscaling and frame generation' }
        @{ Path = '^Horizon\.Tests/Graphics/(AmdFsr|AppleMetalFx|Dlss|FrameGeneration|FsrExposure|FsrResolve|IntelXess|NvidiaFrame|NvidiaStream|Reflex|StreamlineJitter|XessResolve|DlssRay)'; Scope = 'upscaler'; Reason = 'vendor upscaler or frame generation' }
        @{ Path = '^Horizon\.Tests/Graphics/(RayQuery|VulkanLoader)'; Scope = '3d'; Reason = 'ray queries and the Vulkan loader' }
        @{ Path = '^Horizon\.Tests/Shaders/(ShaderPack(Mesh|Environment|RayReconstruction|SunShadow|Upscaler)|Sky|VolumePack|GradePack)'; Scope = '3d'; Reason = 'shader packs for meshes, sky, volumes and shadows' }
        @{ Path = '^Horizon\.Tests/Physics/(RaycastVehicle3D|Sphere|WorldStream)'; Scope = '3d'; Reason = '3D vehicle and sphere physics' }
        @{ Path = '^Horizon\.Tests/Gameplay/'; Scope = '3d'; Reason = 'exploration, first person, building and 3D scene environment gameplay' }
        @{ Path = '^Horizon\.Tests/Bridge/(Exploration|ExplorationWeather|Skyline|HexPreview|GpuFrameHistory)'; Scope = '3d'; Reason = 'exploration, skyline renderer and Hex preview bridge' }
        @{ Path = '^Horizon\.Tests/HotReload/'; Scope = 'platform-os'; Reason = 'CLR hot reload (Horizon.HotReload.*)' }
        @{ Path = '^Horizon\.Tests/Platform/(Mac|Win32|Wayland|WindowsBackdrop|ApplePlatform|Pass8Mac|VulkanDevice|PlatformPower|TitleBarHit)'; Scope = 'platform-os'; Reason = 'one operating system or native API' }
        @{ Path = '^Horizon\.Tests/Input/(LinuxTouchpad|Win32)'; Scope = 'platform-os'; Reason = 'one operating system input path' }
        @{ Path = '^Horizon\.Tests/Core/(Win32|Unix|Glfw|PseudoTerminal|UnixPseudoTerminal|RealProcesses|RealPrograms|ProcessEnvironment|PlatformPaths|PlatformInput|ShellIntegration|TerminalIntegrationAsset)'; Scope = 'platform-os'; Reason = 'native processes, pseudo terminals, GLFW and OS paths' }
    )

    # Production folders that are not part of the 2D port claim.
    ProductRules = @(
        @{ Path = '^Horizon/(Foliage|Weather)/'; Scope = '3d'; Reason = 'foliage and weather' }
        @{ Path = '^Horizon/Rendering/3D/'; Scope = '3d'; Reason = 'Rendering/3D' }
        @{ Path = '^Horizon/Physics/3D/'; Scope = '3d'; Reason = 'Physics/3D' }
        @{ Path = '^Horizon/Graphics/(RayQuery|Vendors|Temporal)/'; Scope = 'upscaler'; Reason = 'ray queries, vendor upscalers, temporal' }
        @{ Path = '^Horizon/Graphics/Vulkan/'; Scope = 'platform-os'; Reason = 'the Vulkan backend (the port uses wgpu)' }
        @{ Path = '^Horizon/Engine/(Gameplay|Navigation)/'; Scope = '3d'; Reason = 'exploration gameplay and 3D navigation' }
        # Portable platform/display/input contracts (no OS calls) kept in Horizon/Platform; OS hosts remain platform-os.
        @{ Path = '^Horizon/Platform/(DisplayColorInfo|DisplayTimingInfo|TextInputContext|IPlatformInput)\.cs$'; Scope = '2d'; Reason = 'portable platform/display/input contract (HDR display policy or text-input/input surface), not an OS host' }
        @{ Path = '^Horizon/Platform/'; Scope = 'platform-os'; Reason = 'operating system hosts (the port uses winit)' }
        @{ Path = '^Horizon\.(Platform\.[A-Za-z]+|Android\.Probe|Testing\.Android|Testing\.iOS|HotReload\.[A-Za-z]+|Shaders\.Build)/'; Scope = 'platform-os'; Reason = 'platform hosts and C# build or hot reload tooling' }
        @{ Path = '^(AutoVoxel|Horizon\.Physics\.Bepu)/'; Scope = '3d'; Reason = 'voxels and 3D physics' }
    )

    # Production roots read for the type inventory.
    ProductRoots = @('Horizon', 'Horizon.UI', 'Horizon.Terminal', 'Horizon.HIDL', 'Horizon.Tooling', 'Horizon.Platform.Desktop')

    # Names that are too common to say anything when a same-named Rust declaration is found.
    GenericNames = @('Button', 'Label', 'Panel', 'Item', 'Node', 'Entry', 'State', 'Options', 'Settings', 'Config', 'Result', 'Context', 'Kind', 'Mode', 'Style', 'Event', 'Args', 'Info', 'Data', 'Handle', 'Id', 'Key', 'Value', 'Point', 'Size', 'Rect', 'Color', 'Image', 'Text', 'Font', 'Timer', 'Clock', 'Window', 'Camera', 'Scene', 'World', 'Body', 'Shape')

    # Directories read for evidence, relative to rust/. Add a folder to include new logs; each file is read once and the
    # newest entry for a test wins.
    EvidenceRoots = @('target/astra-integration', 'target/verify', 'target/verify-gpu', 'target/web-evidence', 'target/transport-verification', 'target/native-verification', 'target/compare-2d/runs', 'target/ui-evidence', 'target/port-interface', 'target/scratch-ui')
}
