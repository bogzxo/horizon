# HDR / Bridge crosswalk (evidence only)

Scope (new, owned): `docs/coverage/crosswalk-hdr-bridge.md`, `docs/coverage/crosswalk/hdr-bridge.csv` only. No existing generated files or judgments changed. No Cargo/runtime execution performed in this pass; evidence is source/test-source inspection only ("translated"/present in source != executed).

## Sources read
- C#: `Horizon.Tests/Graphics/HdrPipelineTests.cs` (17 methods), `Horizon.Tests/Bridge/GameAgentProtocolTests.cs` (23 methods).
- Rust (targeted): `crates/horizon-bridge/src/game_agent.rs`, `crates/horizon-bridge/tests/game_agent.rs`, `crates/horizon-bridge/src/session.rs`, `src/desktop/display.rs`, `src/presentation/display_color.rs`, `crates/horizon-graphics/src/device/{formats,readback,tests}.rs`, `crates/horizon-graphics/tests/float_image_reference.rs`, `crates/horizon-ui/src/display.rs`.

## HdrPipelineTests (17) — genuine 2D / HDR-display policy / graphics-device readback

| Method | Evidence | Behavior / assertions | Missing | Device? |
|---|---|---|---|---|
| DisplayColorInfo_SdrDefaultsAndEffectiveHeadroom | `src/desktop/display.rs` (`DisplayColorInfo` SDR + `effective_headroom()`) | Rust type has same fields/logic (SDR defaults, headroom clamp when HDR active). | No Rust test asserting C# values/cases (inactive-high, NaN, low headroom). | no |
| WindowManager_ResolveHdrEnabled_RespectsEnvOverrides | none found | n/a | Env override/default/empty/auto parsing missing. | no |
| WindowManager_PublishDisplayColor_NotifiesOnlyOnChange | none found | n/a | Publish + change-only notification missing. | no |
| WindowsColorInfo_ComputesSdrWhiteClampingAndHdrHeadroom | none found | n/a | Windows SDR-white clamp/headroom/gamut computation missing. | no |
| Swapchain_ChooseSurfaceFormat_PrefersHdrWhenEnabledAndSupported | `src/desktop/backdrop.rs` comment only | text reference mentions C# Swapchain.ChooseSurfaceFormat tests. | No test/source evidence for HDR format selection/env override/no-colorspace-extension fallback. | no |
| PixelFormatRgb10A2_And_WindowFormatKey_AreDistinct | `crates/horizon-graphics/src/device/formats.rs`, `device/tests.rs::target_formats_map_to_core_webgpu_formats_and_sizes` | Rust maps/tests `Rgb10A2` format/bytes/name. | WindowFormatKey distinctness missing. | no |
| ConvertRgba16FToSrgb8_HandlesLinearMidtonesEdrAndEdgeCases | `device/readback.rs`, `device/tests.rs::rgba16f_to_srgb8_matches_reference_edges` (+fit test) | Rust has conversion + reference-edge test (name cites C# case). | Full C# pixel matrix/edge values not identically asserted. | no |
| ConvertRgba16FToFloat32_PreservesUnclampedEdrAndNegativeValues | `device/readback.rs`, `device/tests.rs::half_decoding_and_rgba16f_to_float32_preserve_unclamped_and_specials` | Unclamped/negative/specials preserved. | Exact C# 8-value vector not identical. | no |
| ConvertRgb10A2ToRgba8_UnpacksChannelsAccurately | `device/readback.rs`, `device/tests.rs::rgb10a2_unpacks_reference_channels` | Unpacks reference channels/float32. | Exact C# 3-pixel RGBA8 vector not identical. | no |
| ImageFile_IsHdrPath_MatchesHdrAndExrExtensions | `crates/horizon-graphics/tests/float_image_reference.rs::is_hdr_path_matches_hdr_and_exr_extensions` | HDR/EXR extension matching covered in test source. | Not executed; C# null/empty cases may differ. | no |
| ImageFile_LoadFloat_ReadsSyntheticRadianceHdr_AndFallbackLoadToneMaps | `float_image_reference.rs::radiance_hdr_float_round_trips_flat_and_rle_scanlines`, `radiance_hdr_fallback_tone_maps_without_losing_ordinary_pixels` | Float HDR decode + tone-mapped fallback covered. | Fixture/value layout differs from C# synthetic builder. | no |
| ImageFile_LoadFloat_ReadsSyntheticOpenExr_AllModes | `float_image_reference.rs::openexr_float_round_trips_all_supported_modes`, `openexr_fallback_tone_maps`, `openexr_dispatch_uses_extension_or_magic` | EXR modes/fallback/dispatch covered. | Not identical theory matrix signature; not executed. | no |
| PostTarget_PreferHdrTargets_PromotesSmoothWithoutAffectingSdrDefault | none found | n/a | PreferHdrTargets promotion semantics missing. | no |
| MacColorInfo_HandlesSdrDefaultActiveXdrHeadroomAndNonFiniteValues | none found | n/a | Mac EDR color/headroom/non-finite handling missing. | no |
| SpriteItem_Remains64Bytes_AndPacksSdrBitIdenticalAndHdrGainRoundTrip | none found | n/a | 64-byte layout, HDR gain pack/unpack/blend missing. | no |
| PostLayer_And_UIGlassPass_PromoteHdrTargetsAndLinearizeOnlyExtendedSrgbLinearSwapchain | none found | n/a | HDR target promotion + linearization gate + GlassParams size missing. | no |
| UIHdr_GatesOpticalEmissiveBoostByPreferHdrDisplayHeadroomAndPowerSaver | `crates/horizon-ui/src/display.rs` deviation note ("SDR only; no UIHdr boost") | Explicit deviation (no UIHdr emissive headroom boost). | All UIHdr boost/headroom/power-saver gating missing. | no |

## GameAgentProtocolTests (23) — genuine 2D portable bridge

| Method | Evidence | Behavior / assertions | Missing | Device? |
|---|---|---|---|---|
| Describe_exposes_catalog_status_only_when_the_scene_supplies_it | `game_agent.rs` dispatch describe+scene_status; tests `describe_lists_the_commands_and_the_scene_status`, `describe_takes_no_input_and_no_agent_lists_nothing` | Describe omits status when no agent; returns status fields when present. | Dynamic changing/lastError transition across repeated describe calls not identically scripted. | no |
| Describe_returns_commands_and_envelope_even_when_paused | `every_answer_names_the_request_the_generation_and_the_scene`, describe test | Envelope/command listing present. | No explicit paused-describe case. | no |
| Describe_returns_empty_commands_when_target_has_no_agent | `describe_takes_no_input_and_no_agent_lists_nothing` | No-agent describe returns empty commands/no status. | C# also asserts full envelope scene/generation; Rust partially implicit. | no |
| ReadOnly_command_succeeds_without_generation_and_while_paused | `a_read_only_command_runs_without_a_generation_and_while_paused` | Read-only runs paused/no generation. | Payload differs only. | no |
| Mutating_command_succeeds_with_matching_generation_and_clones_parented_result | `a_command_that_changes_the_scene_needs_the_generation_and_a_running_game` | Matching generation mutating command succeeds. | C# parented JsonNode clone-independence not explicitly asserted. | no |
| Mutating_command_is_rejected_when_paused_without_invoking_handler | same combined Rust test | Paused mutating rejected; handler not run. | Separate named case only. | no |
| Mutating_command_is_rejected_when_generation_is_missing_or_scene_has_no_generation | combined + unknown-generation test | Missing generation / no scene generation rejected. | — | no |
| Stale_generation_is_rejected_for_mutating_readonly_and_describe_without_invoking_handler | stale/unknown-generation tests | Stale generation rejected for mutating/read-only unknown-scene. | Explicit stale-describe case not named. | no |
| Unknown_command_and_missing_agent_are_rejected | `an_unknown_command_names_describe`, no-agent describe/unknown | Unknown command and missing agent rejected. | — | no |
| Throwing_handler_returns_failure_without_throwing_out_of_dispatch | `a_handler_that_fails_gives_its_text_and_nothing_else_changes` | Handler error returned with message/code; no result. | C# "does not throw out of dispatch" is structural in Rust Result path. | no |
| Expired_request_is_rejected_before_handler_runs | `an_expired_request_is_refused_before_anything_else_is_looked_at`, `expires_must_be_a_whole_number` | Expiry checked before handler; strict expires. | Missing explicit expired describe/read-only/zero-expires variants. | no |
| Fractional_and_non_integer_generation_values_are_rejected_in_memory_and_parsed_json | `the_type_command_input_and_generation_are_checked_strictly`, `strict_i64` | Strict integer generation. | Missing parsed decimal/float/string/bool/array/object/huge-int matrix. | no |
| Malformed_expires_values_are_rejected | `expires_must_be_a_whole_number` | Non-whole expires rejected. | Missing missing/null/string/bool/object expires cases. | no |
| Malformed_command_names_are_rejected_and_max_length_is_allowed | `the_type_command_input_and_generation_are_checked_strictly`, `a_command_name_counts_utf16_units` | Invalid names rejected; UTF-16 length/max accepted. | — | no |
| Malformed_input_and_wrong_request_type_are_rejected | strict type/input tests + describe extra input | Wrong type/missing/non-object/describe-input rejected. | NaN/Infinity input numbers and null-request-object cases not explicit. | no |
| Oversized_deeply_nested_and_high_node_count_requests_are_rejected | `nested_input_over_the_limits_is_too_large`, `the_size_limit_counts_what_the_editor_writes_not_what_it_sent`, `validate_request_limits` | Depth/size/node-count limits enforced (escaping-aware size). | 200-depth/null-heavy wide-array exact cases not explicit. | no |
| All_failure_paths_include_stable_errorCode_alongside_error_and_preserve_envelope | `fail/failure_reply` + multiple `fails_with` tests | Stable errorCode+error+envelope in covered paths. | No single exhaustive all-failure-paths parity test. | no |
| Describe_exposes_cloned_inputSchema_when_present_and_omits_when_null | dispatch describe inserts schema clone; describe test | inputSchema exposed/omitted. | Clone-independence across mutated replies not asserted. | no |
| Dispatch_validates_input_against_command_inputSchema_before_execute | `validate_schema` + schema tests + command-schema test | Schema validated before execute; types/bounds/enum/objects/nesting covered. | Integrated C# invalid-matrix not 1:1. | no |
| Request_helper_preserves_wire_contract_and_deep_clones_input | `request`, `a_request_has_the_shape_the_editor_writes` | Wire shape/expiry/generation-null covered. | Deep-clone and null-input-arg semantics not explicit. | no |
| Legacy_GameAgentCommand_constructors_and_named_arguments_remain_compatible | `GameAgentCommand` builder API | Rust builder exists. | C# constructor overload/named-arg compatibility not applicable to Rust API. | no |
| Parsed_json_wire_roundtrip_matches_in_memory_dispatch_and_stays_aot_safe | `session.rs` + session game_agent test | Session dispatch path exists. | No explicit parsed-JSON wire roundtrip + fractional-from-wire case; AOT note N/A for Rust. | no |
| Handler_returning_null_or_throwing_empty_message_produces_non_empty_handler_error | `fail` empty-message fallback; session handler error mapping | Empty-message fallback exists. | Explicit null-return/blank-message cases missing. | no |

## Priority missing behaviors (owner paths)

1. **HDR display policy/WindowManager contract (2D, high):** env override parsing, publish/display-color change notification, Windows/macOS color-info computation, swapchain HDR format selection/WindowFormatKey. Owner: `src/desktop/display.rs`, `src/desktop/backdrop.rs`, `src/presentation/display_color.rs`, `src/platform.rs` (or desktop window/presentation owner).
2. **UI HDR/sprite/post promotion (2D, high):** `UIHdr` headroom/emissive boost + power-saver gate; `SpriteItem` HDR gain 64-byte pack/blend; `PostTarget/PostLayer/UIGlassPass` HDR target promotion/linearization. Owner: `crates/horizon-ui/src/display.rs`, `crates/horizon-graphics/src/*` (sprite/post target owners), render/post stack.
3. **Graphics readback/format parity gaps (2D, medium):** Rgb10A2 window-format key and exact C# pixel-vector assertions for Rgba16F/Rgb10A2 conversion. Owner: `crates/horizon-graphics/src/device/{formats,readback,tests}.rs`.
4. **Image HDR/EXR parity (2D, medium):** keep float decode coverage aligned to C# null/empty-path and exact mode matrix where relevant. Owner: `crates/horizon-graphics/src/image/*`, `crates/horizon-graphics/tests/float_image_reference.rs`.
5. **GameAgent protocol parity (2D, medium):** explicit stale-describe, parsed-wire roundtrip, null/blank handler result, NaN/Infinity/null-request-object input rejection, request deep-clone/null-arg semantics. Owner: `crates/horizon-bridge/src/game_agent.rs`, `crates/horizon-bridge/tests/game_agent.rs`, `crates/horizon-bridge/src/session.rs`.

No 3D/ray-tracing cases included. All rows above are 2D/portable bridge or 2D display/readback/image contracts.