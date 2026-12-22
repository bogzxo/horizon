# Graphics menu and 2D presentation reference review

20 December 2026. Line numbers refer to methods in Horizon.Tests. Each row describes the current Rust contract or the reason a direct assertion does not apply. No backend-specific exception, hardware HDR, fault injection or all-platform equivalence is inferred.

## Evidence and boundaries

All evidence paths below are relative to the isolated C target HorizonNativePhase1.

- manual-next/graphics-20261220-182504/native.log records six passes for cargo test --locked -p horizon --test graphics_2d_reference. This uses in-memory project storage and headless engine ticks. The Wasm check was held during the memory pause.
- native-frozen-20261220-180647/logs/all.stdout.log contains the earlier project_launch, device conversion, float-image, backdrop and hdr_plan_tests results. It predates the new tests. Individual passes apply here even though the overall run had other failures.
- The frozen static/opt-in-inventory.csv and scripts/verify.ps1 agree on both names below. Both were ignored in the ordinary all-feature run. No new GPU opt-in was added.
  - horizon-graphics --lib, device-readback, `device::tests::gpu::gpu_device_formats_and_readback`. Includes texture regions, typed errors, unaligned reads and COPY_SRC checks. No fresh device execution claimed here.
  - horizon --lib --features effects, pipeline, `pipeline2d::material_pixels::nested_mask_restore_multiply_and_composite_pixels`. host-lifecycle/hdr-gpu.out and .err record one separate Vulkan RTX 3060 pass. The same chain switched SDR, encoded float, linear float and SDR again at widths 32 and 48 with retained blur/fade and half-alpha extended red. This is offscreen evidence.
- host-lifecycle/matrix-20261220-181730-731/results.txt records all nine children exiting zero. Vulkan and DX12 identified a discrete RTX 3060. GL reported Other and remains unverified for hardware. The strict matrix failed that identity requirement. Controlled replacement and first-frame screenshots do not exercise an actual driver or surface loss. See native-host.md.

## Implementation sites

Project and Launch live in src/graphics_menu/launch.rs. The existing project_launch tests are in tests/graphics_menu.rs. New test names below refer to tests/graphics_2d_reference.rs. Display policy lives in src/desktop/display.rs and src/presentation/display_color.rs. GameEngine::tick in src/engine.rs scopes UiHdr. The window presenter and its hdr_plan_tests are in src/platform.rs. Conversion, copy planning and device tests live under crates/horizon-graphics/src/device. Readback returns owned bytes after staging and successful mapping. Native waits are bounded and browsers depend on callback delivery.

## Horizon.Tests/Graphics/GameGraphicsTests.cs

| Line | Reference method | Rust evidence or difference |
| ---: | --- | --- |
| 13 | `ProjectRoundTripsSparsePresetsAndInvalidSavePreservesExistingFile` | project_roundtrips_and_invalid_save_preserves_old_file covers sparse numeric presets and byte preservation on rejected saves. |
| 45 | `InvalidProjectValuesAreRejectedWithContext` | Partial. Unknown IDs and invalid normalized values fail validation or install. Project::load parses shape first and errors lack the project path. |
| 57 | `InvalidHidlIsNotOverwrittenBySave` | Existing roundtrip and new malformed_fields_and_expressions_cannot_be_replaced check preservation before replacement. |
| 69 | `PresetNameLimitCountsUtf8BytesAndVersionDefaultsToOne` | versionless_preset_name_uses_utf8_byte_limit accepts 48 two-byte characters and rejects an additional ASCII byte. Version one is implicit and the diagnostic names the preset without the byte range. |
| 87 | `AuthoredHidlPreservesExactPresetNamesAndUsesCaseInsensitiveChoices` | literal_choices_are_case_insensitive_and_presets_are_exact covers the 2D choice catalog. Numeric values are saved canonically on change. |
| 133 | `ShippedPresetsResolveAndRoundTrip` | No shipped sample corpus roundtrip in the new suite. Synthetic 2D presets only. |
| 161 | `InvalidHidlFieldsAreRejected` | Partial. Wrong field case, duplicate quoted keys, duplicate presets and boolean scale are rejected. Path-rich diagnostics and unrelated options excluded. |
| 173 | `ProjectGraphicsDoesNotExecuteHidl` | malformed_fields_and_expressions_cannot_be_replaced rejects extra declarations, wrong binding and arithmetic through the literal reader. |
| 180 | `NamedCliBeatsHexAndSavedAndExplicitValuesAreLast` | Partial. explicit_preset_beats_environment_and_values_are_last and named_launch_skips_saved_values_and_pins_survive_player_edits cover local precedence. |
| 227 | `NamedPathPresetCanTemporarilySwitchToHybridAndRaysOffWithoutLosingBudgets` | Outside 2D scope. |
| 290 | `CliRayOffDeactivatesLowerPriorityHexPathRequest` | Outside 2D scope. |
| 304 | `CrateStackShipsResolvablePresets` | No matching shipped preset catalog in this 2D suite. |
| 314 | `MalformedHexValuesAndUnknownRequestsStayVisible` | Partial. Invalid settings or unknown presets can reject the launch. No external editor transport tested. |
| 326 | `PathTracingRequiresExplicitNativeRaysAndValidDedicatedBudgets` | Outside 2D scope. |
| 350 | `CatalogDefaultsAndLargeDecimalGridPointsValidate` | Settings normalization checks 2D rows. No corresponding large decimal threshold grid assertion. |
| 359 | `DiscoveryAndLaunchReportDistinguishRequestedAndEffectiveValues` | Menu requested state and application feedback exist. Missing the equivalent full discovery and single-line JSON report contract in Launch. |

## Horizon.Tests/Graphics/HdrPipelineTests.cs

| Line | Reference method | Rust evidence or difference |
| ---: | --- | --- |
| 28 | `DisplayColorInfo_SdrDefaultsAndEffectiveHeadroom` | sdr_defaults_and_effective_headroom checks every SDR field, inactive high, active high, sub-unity, NaN and infinity. |
| 54 | `WindowManager_ResolveHdrEnabled_RespectsEnvOverrides` | hdr_override_tokens_and_fallback passes strings directly without mutating the environment. Includes empty, unknown and absent values. |
| 73 | `WindowManager_PublishDisplayColor_NotifiesOnlyOnChange` | Resource snapshot on tick. No equivalent change-only notification count test. |
| 98 | `WindowsColorInfo_ComputesSdrWhiteClampingAndHdrHeadroom` | No Windows display configuration or white-level conversion test. Synthetic headroom only. |
| 150 | `Swapchain_ChooseSurfaceFormat_PrefersHdrWhenEnabledAndSupported` | Partial. explicit_pair_then_sdr_replacement_and_backdrop_fallback tests format and color-space negotiation. Unsupported output falls back to SDR. |
| 193 | `PixelFormatRgb10A2_And_WindowFormatKey_AreDistinct` | TargetFormat and byte-size tests distinguish packed and float formats. No native window format-key ABI. |
| 210 | `ConvertRgba16FToSrgb8_HandlesLinearMidtonesEdrAndEdgeCases` | rgba16f_to_srgb8_matches_reference_edges plus complete pixel bounds tests cover transfer and clipping. |
| 246 | `ConvertRgba16FToFloat32_PreservesUnclampedEdrAndNegativeValues` | half_decoding_and_rgba16f_to_float32_preserve_unclamped_and_specials covers extended and negative data. |
| 268 | `ConvertRgb10A2ToRgba8_UnpacksChannelsAccurately` | rgb10a2_unpacks_reference_channels checks packed RGB rounding and two-bit alpha. |
| 298 | `ImageFile_IsHdrPath_MatchesHdrAndExrExtensions` | is_hdr_path_matches_hdr_and_exr_extensions covers case-insensitive extensions. Rust requires a string reference. |
| 312 | `ImageFile_LoadFloat_ReadsSyntheticRadianceHdr_AndFallbackLoadToneMaps` | radiance_hdr_float_round_trips_flat_and_rle_scanlines and radiance_hdr_fallback_tone_maps_without_losing_ordinary_pixels passed. |
| 363 | `ImageFile_LoadFloat_ReadsSyntheticOpenExr_AllModes` | openexr_float_round_trips_all_supported_modes, dispatch and tone-map tests passed. Limited to supported encodings. |
| 406 | `PostTarget_PreferHdrTargets_PromotesSmoothWithoutAffectingSdrDefault` | Partial. Negotiated float attachments propagate through post and cached targets. No independent C# Smooth target flag equivalence. |
| 435 | `MacColorInfo_HandlesSdrDefaultActiveXdrHeadroomAndNonFiniteValues` | No macOS XDR probe in this run. Generic finite headroom is covered. |
| 457 | `SpriteItem_Remains64Bytes_AndPacksSdrBitIdenticalAndHdrGainRoundTrip` | No matching 64-byte packed SpriteItem gain ABI. Float output pixels cannot establish packed layout. |
| 508 | `PostLayer_And_UIGlassPass_PromoteHdrTargetsAndLinearizeOnlyExtendedSrgbLinearSwapchain` | Partial. Pipeline GPU case checks final linearization and float post switches. No native color-space enum or glass parameter ABI assertion. |
| 530 | `UIHdr_GatesOpticalEmissiveBoostByPreferHdrDisplayHeadroomAndPowerSaver` | engine_scopes_emissive_gain_to_each_frame checks preference, output absence, inactive panel, battery, low power, RGB gain, unchanged alpha and outer scope restoration. |

## Horizon.Tests/Graphics/GraphicsDeviceReadBufferTests.cs

| Line | Reference method | Rust evidence or difference |
| ---: | --- | --- |
| 55 | `Read_from_wrong_thread_throws_before_touching_device_or_destination` | No claimed render thread. Safe borrowed buffer and owned return replace destination mutation. |
| 82 | `Read_from_wrong_thread_with_empty_span_still_throws` | No wrong-thread precedence rule for empty requests. |
| 107 | `Read_when_render_thread_is_unclaimed_throws_before_touching_device` | No process-wide render-thread claim is required. |
| 118 | `Read_when_device_is_disposed_throws_ObjectDisposedException` | Ownership governs resource lifetime. No disposed-object exception contract. |
| 128 | `Read_inside_vendor_compute_section_throws_before_touching_device` | No vendor compute section on this API. |
| 139 | `Read_without_active_command_buffer_throws_before_touching_device` | The call records and submits its own copy encoder. |
| 150 | `Read_on_render_thread_with_empty_span_or_unallocated_buffer_is_noop` | Partial. Zero count can succeed without COPY_SRC. No null allocation sentinel. |
| 164 | `Read_on_render_thread_rejects_negative_offset_and_out_of_bounds_range` | Partial. Offset is unsigned. buffer_copy_plan_validates_range_alignment_and_readability checks ranges, overflow and alignment. Device case checks BufferRange. |
| 177 | `ReadBuffer_on_render_thread_rejects_null_buffer_and_null_destination` | Safe references and owned output exclude both null arguments. |
| 187 | `PublishShaderWritesToHost_from_wrong_thread_throws_before_touching_device` | No explicit publish call or thread guard. |
| 212 | `PublishShaderWritesToHost_enforces_disposed_vendor_compute_and_command_buffer_guards` | No explicit publish, disposed vendor state or active command requirement. |
| 227 | `ShaderWritesToHost_barrier_masks_cover_compute_and_transfer_writes_to_host_read` | Submit then map provides visibility. No portable assertion of native compute or transfer stage masks. |
| 241 | `ReadBuffer_mapped_barrier_masks_publish_all_device_writes_to_host_read` | Staging and map completion replace direct mapped reads. No native all-writes mask assertion. |

## Horizon.Tests/Platform/SurfaceTests.cs

| Line | Reference method | Rust evidence or difference |
| ---: | --- | --- |
| 27 | `Swapchain_results_are_told_apart` | Success and suboptimal allow presentation. Timeout and occlusion skip. Outdated reconfigures and Lost recreates. No hand-sized Vulkan result table. |
| 34 | `Results_that_are_not_about_the_surface_are_left_to_throw` | Validation propagates as RunError. Device loss is handled independently. |
| 45 | `Live_resize_reuses_an_image_as_long_as_it_fits` | No oversized live swapchain capacity contract. Detached output reallocates on size or format change. |
| 51 | `Live_resize_capacity_requires_one_to_one_top_left_presentation` | No public scaling gravity or one-to-one extent negotiation. |
| 75 | `Identity_is_only_asked_for_where_the_surface_can_do_it` | Surface transform is backend owned. |
| 86 | `Composition_uses_a_supported_mode_after_surface_recreation` | Partial. Backdrop tests check supported alpha modes and opaque fallback. No forced recreation changing capabilities in this suite. |
| 98 | `Missing_extensions_are_the_wanted_ones_the_instance_has_not_got` | Instance extension selection is backend owned. |
| 109 | `The_surface_only_changes_between_frames` | surface_commands_wait_for_host_acknowledgement checks ordered nonzero IDs in draw over two ticks without immediate mutation. The host drains after draw. No reentrant frame entry API. |
| 124 | `No_picture_is_taken_without_a_surface_and_a_swapchain` | Missing or suspended attached surfaces skip acquisition. Detached sessions may render offscreen without acquiring. Live surface child exercises detach and reattach. |
| 139 | `A_lost_surface_is_tried_again_every_so_often` | Lost attempts recreation immediately. Failure propagates without the C# periodic retry countdown. |
| 160 | `A_surface_taken_away_is_not_lost_as_well` | Detached presentation has no surface to acquire. No equivalent repeated-loss counter assertion. |
| 178 | `Surface_size_is_empty_when_either_side_is_nothing` | Either zero configured dimension suppresses presentation. A separate detached target can be allocated when drawable. |
| 186 | `The_desktop_surface_hands_over_the_window_extensions_and_its_surface` | Window and instance create the surface. No vendor extension list handoff exposed. |
| 202 | `The_desktop_surface_can_be_made_on_the_thread_of_the_window` | Live host exercises window creation. No raw surface delegate thread assertion. |
| 215 | `Ahead_of_the_window_is_only_desktop_windows_and_not_sdl` | No SDL-specific ahead-of-window selection matrix. |
