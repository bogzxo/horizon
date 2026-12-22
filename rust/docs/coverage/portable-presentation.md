# Portable 2D Presentation Coverage (source review)

The original device-level source review is supplemented by the root 2D launch and window policy below. Device and image implementation notes are historical snapshots pending separate verification.

## Per-class method coverage

### `GameGraphicsTests` (`Horizon.Tests/Graphics/GameGraphicsTests.cs`)
| Method | 2D/portable? | Rust status | Notes |
|---|---|---|---|
| `ProjectRoundTripsSparsePresetsAndInvalidSavePreservesExistingFile` (L28) | Portable config/policy (not 2D render) | 2D | Project, launch::FILE_NAME and StorageBackend atomic writes. |
| `InvalidProjectValuesAreRejectedWithContext` (L52) | Portable config validation | 2D | Project::validate checks all presets against menu rows before saving. |
| `InvalidHidlIsNotOverwrittenBySave` (L64) | Portable config safety | 2D | Existing source must parse and validate before replacement. |
| `PresetNameLimitCountsUtf8BytesAndVersionDefaultsToOne` (L77) | Portable config validation | 2D | Exact names, 1 to 96 UTF-8 bytes, no controls or outer whitespace. Version 1 by default. |
| `AuthoredHidlPreservesExactPresetNamesAndUsesCaseInsensitiveChoices` (L97) | Portable config semantics | Partial | Case-insensitive menu choice names and exact preset names. Unchanged files retain comments. Changed files are canonicalized. |
| `ShippedPresetsResolveAndRoundTrip` (L141) | Portable config/content contract | Missing | No shipped sample preset resolution path in Rust graphics. |
| `InvalidHidlFieldsAreRejected` (L170) | Portable config validation | 2D | Rejects unknown project fields and malformed objects. Row validation occurs on install or save. |
| `ProjectGraphicsDoesNotExecuteHidl` (L183) | Portable security/parse contract | 2D | horizon_hidl::read_data reads a literal graphics assignment. |
| `NamedCliBeatsHexAndSavedAndExplicitValuesAreLast` (L193) | Portable precedence policy | 2D | Launch::load_with and install apply project, saved, environment and explicit layers. |
| `NamedPathPresetCanTemporarilySwitchToHybridAndRaysOffWithoutLosingBudgets` (L235) | Mixed: config precedence is portable, ray/path terms are 3D-specific | Partial | Inactive 2D rows and temporary pins are tracked separately. 3D payload excluded. |
| `CliRayOffDeactivatesLowerPriorityHexPathRequest` (L298) | Mixed (3D ray/path semantics) | Missing/N/A | Precedence portable, payload 3D-only. |
| `CrateStackShipsResolvablePresets` (L310) | Portable config | Missing | No Rust equivalent. |
| `MalformedHexValuesAndUnknownRequestsStayVisible` (L322) | Portable diagnostics | 2D | Duplicate or malformed values and unknown rows return errors. |
| `PathTracingRequiresExplicitNativeRaysAndValidDedicatedBudgets` (L335) | Backend/3D-specific | N/A | Path tracing/ray query support checks are 3D/backend-specific; exclude from 2D coverage target. |
| `CatalogDefaultsAndLargeDecimalGridPointsValidate` (L359) | Portable option-catalog validation | Partial | Uses actual menu normalization and choice ranges. No general 3D catalog. |
| `DiscoveryAndLaunchReportDistinguishRequestedAndEffectiveValues` (L368) | Portable capability/reporting contract | Partial | Resolution separates requested and inactive keys. GraphicsMenu::report accepts actual host state and failures. |

### `HdrPipelineTests` (`Horizon.Tests/Graphics/HdrPipelineTests.cs`)
| Method | 2D/portable? | Rust status | Notes |
|---|---|---|---|
| `DisplayColorInfo_SdrDefaultsAndEffectiveHeadroom` (L28) | Portable display-color policy | 2D | desktop::DisplayColorInfo::SDR and effective_headroom. |
| `WindowManager_ResolveHdrEnabled_RespectsEnvOverrides` (L54) | Portable env/policy (platform-neutral logic) | 2D | presentation::HdrPreference::resolve handles HORIZON_HDR. |
| `WindowManager_PublishDisplayColor_NotifiesOnlyOnChange` (L73) | Portable state/event contract | Partial | Presenter publishes changed DisplayColorStatus resources for primary and secondary engines. No separate event subscription. |
| `WindowsColorInfo_ComputesSdrWhiteClampingAndHdrHeadroom` (L98) | Backend/platform-specific (Windows DXGI/display config) | N/A | Backend-specific; portable math could be extracted later but current C# test is Windows-specific. |
| `Swapchain_ChooseSurfaceFormat_PrefersHdrWhenEnabledAndSupported` (L150) | Backend-specific (Vulkan swapchain colorspace/format) | N/A | Rust uses explicit wgpu color-space capabilities. See extended output below. |
| `PixelFormatRgb10A2_And_WindowFormatKey_AreDistinct` (L193) | Mixed: format mapping/backend key specific | Partial | TargetFormat distinguishes offscreen RGB10A2, RGBA8 and RGBA16F. No platform window key. |
| `ConvertRgba16FToSrgb8_HandlesLinearMidtonesEdrAndEdgeCases` (L210) | Portable CPU pixel conversion (useful for readback/HDR) | Portable | Device conversion tests cover half floats, linear RGB, alpha and special values. |
| `ConvertRgba16FToFloat32_PreservesUnclampedEdrAndNegativeValues` (L246) | Portable CPU pixel conversion | Portable | Device conversion tests cover half floats, linear RGB, alpha and special values. |
| `ConvertRgb10A2ToRgba8_UnpacksChannelsAccurately` (L268) | Portable CPU pixel conversion | Portable | Packed RGB10A2 converts to byte and float RGBA. |
| `ImageFile_IsHdrPath_MatchesHdrAndExrExtensions` (L298) | Portable asset/path utility | Portable | See float-image.md for Radiance, EXR, fallback and limits. |
| `ImageFile_LoadFloat_ReadsSyntheticRadianceHdr_AndFallbackLoadToneMaps` (L312) | Portable HDR source decode policy | Portable | See float-image.md for Radiance, EXR, fallback and limits. |
| `ImageFile_LoadFloat_ReadsSyntheticOpenExr_AllModes` (L363) | Portable HDR source decode policy | Portable | See float-image.md for Radiance, EXR, fallback and limits. |
| `PostTarget_PreferHdrTargets_PromotesSmoothWithoutAffectingSdrDefault` (L406) | Portable 2D post-target policy | Missing | Offscreen targets support explicit formats and ordered fallback. Automatic post-chain promotion is still absent. |
| `MacColorInfo_HandlesSdrDefaultActiveXdrHeadroomAndNonFiniteValues` (L435) | Backend/platform-specific (macOS EDR) | N/A | Platform-specific. |
| `SpriteItem_Remains64Bytes_AndPacksSdrBitIdenticalAndHdrGainRoundTrip` (L457) | 2D portable data layout/packing | Missing | Rust has no `SpriteItem` packed HDR-gain color path; `Canvas`/`MeshVertex` carry `Color`/f32 arrays (`canvas.rs:56-61`, `1204-1295`). |
| `PostLayer_And_UIGlassPass_PromoteHdrTargetsAndLinearizeOnlyExtendedSrgbLinearSwapchain` (L508) | Mixed: 2D post policy portable, swapchain linearization/backend choices backend-specific | Missing/partial | Window glass headroom follows the reported output. The host negotiates extended presentation and promotes post targets. The GPU evidence below covers offscreen composition. |
| `UIHdr_GatesOpticalEmissiveBoostByPreferHdrDisplayHeadroomAndPowerSaver` (L530) | Portable 2D/UI policy + power-saver gate | 2D policy | DisplayColorStatus gates boost by preference, negotiated output, active headroom and battery or low power. |

### `GraphicsDeviceReadBufferTests` (`Horizon.Tests/Graphics/GraphicsDeviceReadBufferTests.cs`)
| Method | 2D/portable? | Rust status | Notes |
|---|---|---|---|
| `Read_from_wrong_thread_throws_before_touching_device_or_destination` (L58) | Backend/runtime policy (render-thread ownership) | Missing/N/A as Vulkan-thread contract | Rust wgpu device is not render-thread-affine in this API; no equivalent guard. |
| `Read_from_wrong_thread_with_empty_span_still_throws` (L83) | Backend/runtime policy | Missing/N/A | No thread-ownership guard. |
| `Read_when_render_thread_is_unclaimed_throws_before_touching_device` (L107) | Backend/runtime policy | Missing/N/A | No unclaimed-render-thread state. |
| `Read_when_device_is_disposed_throws_ObjectDisposedException` (L118) | Backend/runtime lifecycle | Missing/N/A | Rust uses ownership/drop; no disposed-object readback API. |
| `Read_inside_vendor_compute_section_throws_before_touching_device` (L128) | Backend-specific (vendor compute/Vulkan phase) | N/A | Vulkan/vendor-compute specific. |
| `Read_without_active_command_buffer_throws_before_touching_device` (L139) | Backend-specific (explicit command buffer phase) | N/A | wgpu encodes/submits differently; no active-command-buffer concept. |
| `Read_on_render_thread_with_empty_span_or_unallocated_buffer_is_noop` (L150) | Portable buffer-readback behavior (partly) | Partial | An empty length returns an empty Vec. A source buffer is required. |
| `Read_on_render_thread_rejects_negative_offset_and_out_of_bounds_range` (L165) | Portable bounds validation | Portable | Unsigned offsets, overflow, COPY_SRC, bounds, alignment and staging limits are checked. |
| `ReadBuffer_on_render_thread_rejects_null_buffer_and_null_destination` (L177) | API-shape specific | Portable | A borrowed buffer and owned Vec result exclude null references. |
| `PublishShaderWritesToHost_from_wrong_thread_throws_before_touching_device` (L187) | Backend/runtime policy | Missing/N/A | No explicit publish-shader-writes-to-host API. |
| `PublishShaderWritesToHost_enforces_disposed_vendor_compute_and_command_buffer_guards` (L209) | Backend/runtime policy | Missing/N/A | No equivalent. |
| `ShaderWritesToHost_barrier_masks_cover_compute_and_transfer_writes_to_host_read` (L224) | Backend-specific (Vulkan barrier masks) | N/A | Vulkan barrier-mask contract. |
| `ReadBuffer_mapped_barrier_masks_publish_all_device_writes_to_host_read` (L239) | Backend-specific (Vulkan barrier masks) | N/A | Vulkan barrier-mask contract. |

## Rust 2D status (requested areas)

- FramePolicy, Pacer and HdrPreference distinguish power, thermal and color policy from adapter capability.
- Offscreen float data and format support alone cannot establish active HDR output. Window presenters report OutputUnavailable when no extended pair can be negotiated.
- GraphicsDevice::choose_target_format takes candidates in caller order. GraphicsDevice::target_with_format opts into an offscreen format. The default target stays RGBA8.
## Opt-in portable launch

Under the assets feature, graphics_menu::launch::Launch loads a literal game.graphics.hor from the working directory or HORIZON_GAME_GRAPHICS_ROOT. Gallery2D accepts --graphics-preset and --graphics-values on interactive launches. Check scenes bypass launch. An example project follows.

```hidl
let graphics = {
    version: 1,
    defaults: { policy: "Manual" },
    defaultPreset: "Balanced",
    presets: { Balanced: { scale: 65, scaler: "FSR 1", sharpness: 0.5 } }
};
```

Keys are 2D menu row IDs. Scale uses percent and choices accept menu labels or zero-based indices. Project defaults and the selected preset precede sparse graphics.hor player edits. A named environment or CLI preset skips saved edits. HORIZON_GAME_GRAPHICS_VALUES overrides saved values unless a CLI preset is named. Explicit CLI values win last. Pins protect player settings from temporary overrides. Apply emits requests and the host reports actual state. A startup fallback does not become a saved edit. The gallery retains render_scale.hor for conventional launches and seeds the new sparse file from it when opting in. Bad input leaves files alone.

HdrPreference defaults off. HORIZON_HDR overrides it at presenter creation. DisplayColorStatus gates glass optics on active output, effective headroom above 1.01 and the frame energy budget. A floating-point texture does not establish display color space. No window HDR pixels or native color transitions are claimed. Standalone pipelines retain caller-authored glass headroom.

## Device readback evidence

GraphicsDevice::read_buffer validates byte ranges and widens unaligned copies to WebGPU copy alignment. The widened tail must fit in the source. RenderTarget::read_rgba_region and read_rgba_float_region validate coordinates, honor 256-byte staging rows and convert only the requested pixels. Native mapping waits on submission with a timeout. Browser mapping awaits a callback and needs a running browser executor.

The focused CPU suite passed 22 device and image unit cases. The ignored device::tests::gpu::gpu_device_formats_and_readback ran with HORIZON_GPU_TEST=1 under the shared desktop mutex. Separate Vulkan, DX12 and GL runs passed on the NVIDIA GeForce RTX 3060. Logs are in %LOCALAPPDATA%/HorizonNativePhase1/host-lifecycle/device-image-final-{vulkan,dx12,gl}.log and .err. These tests use offscreen targets. They do not establish an extended color space on a window or browser.

The native graphics_menu integration suite passed 50 tests including launch precedence, exact names, invalid file preservation, sparse saves, a rejected startup followed by a player edit, and headroom. Both gallery_graphics_sheet tests passed with disposable or in-memory settings.

## Extended output, 20 December 2026

The presenter checks explicit Rgba16Float color spaces on the current surface. ExtendedSrgbLinear takes precedence over ExtendedSrgb. An unsupported pair, unavailable float targets or an SDR or alpha backdrop keeps the surface on its ordinary format. A requested visible window probes display information at one-second intervals and after display changes. Potential headroom alone grants no boost. The engine scopes UiHdr around the full tick and restores prior state across nested windows and unwinding. These helpers follow Horizon.UI/Drawing/UIHdr.cs. They do not amplify scene lighting.

Float post-processing uses the selected format for pooled attachments, shader pipelines and caches. On ExtendedSrgbLinear the last composite unassociates alpha, decodes the transfer and reassociates coverage after the UI overlay. Encoded output does not apply this extra transfer. The public GraphicsDevice literal and its default RGBA8 target remain unchanged.

The existing ignored nested_mask_restore_multiply_and_composite_pixels test passed on an NVIDIA GeForce RTX 3060 through Vulkan with HORIZON_GPU_TEST=1 under the desktop mutex. It kept one device and post chain, used blur and fade, switched SDR to encoded float to linear float and back to SDR, alternated widths 32 and 48, sampled RGB above one at half alpha and compared overlay readbacks. See hdr-gpu.out and hdr-gpu.err under the C target's host-lifecycle directory. No physical monitor, live swapchain, driver recovery, alternate backend or browser HDR observation is claimed.
