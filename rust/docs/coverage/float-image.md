# Portable HDR/float image decoding (source + test coverage)

Scope: C# `Horizon.Tests/Graphics/HdrPipelineTests.cs` L298-L404 (`ImageFile_IsHdrPath_MatchesHdrAndExrExtensions`,
`ImageFile_LoadFloat_ReadsSyntheticRadianceHdr_AndFallbackLoadToneMaps`,
`ImageFile_LoadFloat_ReadsSyntheticOpenExr_AllModes`) and the tone-map contract of
`Horizon.Tests/Graphics/ImageFileToneMapTests.cs`, implemented in Rust
`crates/horizon-graphics` without native code, a 3D path, or vendor code.

## C# behaviour confirmed before porting

`Horizon/Graphics/Resources/ImageFile.cs`:

- `IsHdrPath` is a case-insensitive extension check for `.hdr` and `.exr`; empty or
  whitespace paths are false.
- `LoadFloat(stream, ext)` dispatches `.exr` (or empty extension plus the OpenEXR
  magic) to `OpenExrReader.Read`, everything else to stb's float decoder. Radiance
  magic (`#?RADIANCE` / `#?RGBE`) is therefore decoded whenever the bytes carry it.
- `Load(stream)` sniffs OpenEXR magic and Radiance magic first and tone-maps those
  to RGBA8; all other formats keep their existing stb RGBA8 path.
- `ToneMapToRgba8` multiplies linear RGB by a finite nonnegative exposure, applies
  Reinhard `linear / (1 + linear)`, then `GraphicsDevice.LinearToSrgbByte`
  (IEC 61966-2-1 with `MathF.Round`, i.e. ties to even). Alpha is quantized
  separately: non-finite or `<= 0` is 0, `>= 1` is 255, otherwise
  `Round(alpha * 255)`.
- `OpenExrReader` is a managed single-part scanline reader: `NONE (0)`, `RLE (1)`,
  `ZIPS (2)`, `ZIP (3)`; `UINT (0)`, `HALF (1)`, `FLOAT (2)`; `R`/`G`/`B`/`A` and
  luminance `Y`; dataWindow limited to 65536 per edge; tiled, deep and multi-part
  files rejected.

The Rust port follows those semantics directly. `HdrPipelineTests` L298-L404 and
`ImageFileToneMapTests` were read in full; the synthetic Radiance and OpenEXR
builders in the C# tests are mirrored by the Rust test builders.

## Rust API (`crates/horizon-graphics/src/image.rs`)

| Item | Purpose |
|---|---|
| `Image::is_hdr_path(&str) -> bool` | `.hdr`/`.exr` extension detection, case-insensitive. |
| `Image::decode(&[u8], Filter)` | Existing entry point; now detects OpenEXR/Radiance magic and returns the tone-mapped RGBA8 fallback. Ordinary PNG/JPEG bytes keep the old path and semantics. |
| `Image::decode_float(&[u8], extension)` | Linear `RGBA32F`; `.exr` (or empty extension + magic) selects the EXR reader, Radiance magic selects the HDR reader, anything else decodes as an ordinary picture with channels scaled to `0..=1` and no transfer function. |
| `Image::decode_reader(impl Read, Filter)` / `decode_float_reader` | Stream equivalents; refuse streams above `MAX_ENCODED_BYTES` (256 MiB) before decoding. |
| `Image::load(path, Filter)` / `load_float(path)` | Path equivalents, `#[cfg(not(target_arch = "wasm32"))]`. |
| `FloatImage` | Public `RGBA32F` picture: `from_rgba`, `width`, `height`, `size`, `rgba`, `into_rgba`, `decode`, `decode_hdr`, `decode_exr`, `tone_map(exposure, filter)`. Values above 1 and below 0 survive decoding. |
| `ImageError` | Adds `DimensionsOutOfRange`, `Unsupported`, `Corrupt`, `Exposure`, `StreamTooLarge`, `DecodedTooLarge`, `Io` beside the existing `Dimensions`, `Bounds`, `Decode`. |
| `MAX_IMAGE_EDGE` (65536) | Edge limit for HDR/EXR/float pictures, matching the C# reader. |
| `MAX_ENCODED_BYTES` (256 MiB) | Input cap for byte slices, streams and paths. |

Tone mapping lives on `FloatImage::tone_map(exposure, filter)` and is shared by
`Image::decode` (exposure 1). The exact C# reference bytes are asserted in
`src/image.rs` unit tests.

## EXR implementation

`src/image/exr.rs` is a safe, dependency-free reader mirroring `OpenExrReader`:

- little-endian magic/version, version 2 only; tiled/deep/multi-part flags rejected;
- header attributes `channels` (`chlist`), `compression`, `dataWindow`, `lineOrder`,
  with bounds-checked skipping of unknown attributes;
- one-part scanline offset table and chunks; `ZIP` blocks of 16 lines, other modes
  one line;
- `NONE`, `RLE`, `ZIPS`, `ZIP`; chunks whose packed size equals the raw size are
  accepted as stored, matching the C# reader;
- the OpenEXR predictor and even/odd byte-plane interleave are undone before
  channel extraction;
- `HALF` (with subnormals/infinities), `FLOAT`, `UINT`; `R`/`G`/`B`/`A` in file
  order, luminance `Y` used only when no RGB channel exists; alpha defaults to 1;
- 65536 edge limit and `try_reserve` allocations, so oversized windows and
  truncated/corrupt chunks return `ImageError` instead of aborting.

`src/image/inflate.rs` is a small zlib/deflate decoder (stored, fixed and dynamic
Huffman blocks, Adler-32 verification) so `ZIPS`/`ZIP` work without a new crate or
lockfile entry. It is not a general-purpose compression API; it only fills an
exact-size chunk buffer.

## Radiance HDR implementation

Radiance HDR uses the `image` crate's in-crate `hdr` decoder (`hdr = []`, no new
dependency and no lockfile change). The short #?RGBE header is normalized for strict decoding without copying the rest of the stream. Flat RGBE and new-style RLE scanlines are both
covered by the tests. The crate's `image` feature list gains `"hdr"` only.

## Limits and intentional differences

- EXR support is single-part scanline only. PIZ, PXR24, B44, DWAA/DWAB, tiled, deep
  and multi-part files return `ImageError::Unsupported` (the C# reader rejects the
  same set).
- `ZIP`/`ZIPS` streams using a preset dictionary are rejected.
- Ordinary encoded pictures decoded through `decode_float` are scaled `0..=1` from
  their stored channels, exactly like stb's float path; they are not linearized
  from sRGB.
- `Image::decode` tone-maps HDR/EXR with exposure 1, matching `ImageFile.Load`.
- Path helpers are compiled out on `wasm32`; byte and reader APIs work everywhere.
- Encoded streams, paths and slices are limited to 256 MiB per image. The decoded output and ordinary codec allocation limit are also 256 MiB. Decoder scratch and intermediate copies count separately, so this is not a peak process bound. EXR limits channels to 64 and each scanline workspace to 32 MiB. Duplicate or misaligned chunks and chunks overlapping the offset table are rejected.

## Tests

`crates/horizon-graphics/tests/float_image_reference.rs`:

- `is_hdr_path_matches_hdr_and_exr_extensions` — L298 parity, including empty,
  whitespace, dotted-directory and `.hdr.png` negatives.
- `radiance_hdr_float_round_trips_flat_and_rle_scanlines` — generated 8x2 RGBE
  flat and RLE fixtures, RGB/A values and row order.
- `radiance_hdr_fallback_tone_maps_without_losing_ordinary_pixels` — fallback
  brightness, black stays black, alpha 255, reader path.
- `openexr_float_round_trips_all_supported_modes` — the six C# `[Theory]` cases
  (`NONE/HALF`, `NONE/FLOAT`, `RLE/HALF`, `ZIPS/FLOAT`, `ZIP/HALF`, `ZIP/FLOAT`)
  with RGB ramps, EDR red > 1, explicit and default alpha.
- `openexr_fallback_tone_maps` — magic-detected tone-mapped fallback.
- `openexr_dispatch_uses_extension_or_magic` — extension case-insensitivity, magic
  dispatch, wrong-hint rejection.
- `corrupt_and_oversized_inputs_are_rejected` — truncated HDR/EXR, bad version,
  tiled flag, unsupported compression, 65537-wide and nonpositive dataWindow.
- `ordinary_png_round_trips_through_rgba_and_float_decoding` — ordinary image
  path unchanged, float path scales by 1/255.
- `path_decoding_uses_the_file_extension_and_magic` — `.exr`/`.hdr` files from a
  temporary folder.

Unit tests in `src/image.rs`: C# tone-map reference bytes, exposure 0/4, NaN,
infinities, negative and `f32::MAX` channels, high luminance `1e6`, alpha ties to
even, invalid exposure, dimension/edge limits.

Unit tests in `src/image/exr.rs`: half conversion (subnormal, infinity, NaN),
predictor/interleave round trip, corrupt RLE runs.

Unit tests in `src/image/inflate.rs` cover Adler-32, invalid headers, missing checksums, stored blocks and a dynamic-Huffman stream generated by Python zlib.

## Consumption and verification

The graphics crate exposes FloatImage, MAX_IMAGE_EDGE, MAX_ENCODED_BYTES and MAX_DECODED_BYTES. Assets2D::float_image and SceneAssets::float_image retain shared float data separately from the tone-mapped Image cache. Path invalidation and scene release cover both entries. Existing callers of Image::decode, including UI layout images, panel art and atlas pages, receive the tone-mapped fallback. There is no automatic floating-point texture upload or display HDR enablement.

The graphics crate enables the existing image dependency's hdr feature. EXR and zlib decoding are in-crate. No native codec or extra package is required. The focused Windows float_image_reference integration tests passed 11 cases, including short RGBE magic, duplicate scanline and large output rejection. The graphics test sources checked for wasm32-unknown-unknown. No browser execution is implied.

The native root float_assets test loaded a Radiance image through MemorySource and SceneAssets. It verified shared float handles, an independent tone-mapped entry, invalidation of both entries, reload with a new handle and release of the scene scope.

## Presentation and readback

The CPU float_capture_distinguishes_display_transfer_and_row_padding case covers two padded half-float rows. Red 0.5 becomes 188 in the linear path and 128 in the encoded path. Screenshot alpha stays opaque. The [offscreen check](portable-presentation.md) uses read_rgba_float_region for unclamped values and read_rgba_region for converted bytes. It leaves the file decoder and its tone-mapping policy unchanged.
