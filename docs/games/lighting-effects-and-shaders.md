# Lighting, Effects & Custom Shaders

Horizon's 2D lighting pipeline supports both fast direct deferred lighting and real-time 2D path-traced radiance cascades, plus a ping-pong post-processing stack, spatial upscaling, and custom `.slang` / `.hlsl` shaders.

---

## 2D Lighting (`DeferredRenderer2D`)

`DeferredRenderer2D` renders its children into a 3-attachment G-buffer (albedo, normals + emissive, specular + occlusion + glow) and evaluates up to **64 lights** (`Light2D`) with screen-space tile culling.

```csharp
using System.Numerics;
using Horizon.Rendering.Lighting;

public override void Initialize()
{
    base.Initialize();

    Lighting!.Ambient = new Vector3(0.12f, 0.14f, 0.20f);
    Lighting.Mode = LightingMode.Direct; // or LightingMode.PathTraced
    Lighting.Shadows = true;
    Lighting.SpriteShadows = true;

    var torch = Lighting.AddLight(new Light2D
    {
        Type = LightType.Point, // Point, Spot, or Directional
        Position = new Vector2(120, 40),
        Radius = 380.0f,
        Intensity = 1.6f,
        Size = 12.0f,
        Color = new Vector3(1.0f, 0.72f, 0.35f)
    });

    // One-shot transient flash (e.g., lightning or explosion)
    Lighting.AddFlash(new Light2D
    {
        Position = new Vector2(0, 200),
        Radius = 900.0f,
        Intensity = 2.5f,
        Color = new Vector3(0.8f, 0.9f, 1.0f)
    }, duration: 0.15f);
}
```

### Automatic Material Maps

Place companion textures next to any sprite or tileset texture using these suffixes, and Horizon binds them automatically into the G-buffer:

- `hero.png` — Albedo (base color)
- `hero_normal.png` — Tangent-space normal map
- `hero_specular.png` — Specular / roughness map
- `hero_ao.png` — Ambient occlusion map

### Shadows, Occlusion & Path-Traced Lighting

- **Static geometry shadows:** Assign `Lighting.Occlusion = map.CreateOcclusion()` (or build an `OcclusionMap2D` manually).
- **Dynamic sprite shadows:** Set `Lighting.SpriteShadows = true` and `sprite.CastsShadows = true`.
- **Path-traced global illumination:** Set `Lighting.Mode = LightingMode.PathTraced` (or pass `fancy: true` to `Scene2D`). Emissive tiles, sprites, and lights bounce softly off occluders using `PathTracedLighting2D` (`MaxCascades`, `Accumulation`, `Fog`, `GlowSpread`).

---

## Post-Processing & Render Scaling

Every `Renderer2D` (and `DeferredRenderer2D`) has a `PostProcessing` stack (`PostProcessor`) that runs ping-pong full-screen effects before resolving to the window:

- `BloomEffect` — HDR glow extraction and blur
- `BlurEffect` — Smooth Gaussian blur (ideal for tweening behind pause menus)
- `ExposureEffect` — Tone mapping and auto/manual exposure
- `CrtEffect` — Scanline and phosphor emulation (**always add last**)

```csharp
renderer.PostProcessing.Add(new BloomEffect());
renderer.PostProcessing.Add(new CrtEffect());
```

> **Tip:** Keep `UICompositor` on the `Scene` (outside `Renderer2D`) so menus and HUDs remain sharp. If you intentionally want a retro HUD distorted by `CrtEffect`, add `UICompositor` inside `Renderer2D` instead (see `PostProcessExample.cs`).

### Render Scaling & Spatial Upscalers

Configure `Engine.WindowManager.Scaling.Settings` (`RenderScaleSettings`) to render the 2D/3D world at a lower internal resolution (e.g., `0.75f` or `0.5f`) and upscale while keeping UI at native resolution (`RenderComposition.NativeOverlay`):

- Supported upscalers: `CAS` (Contrast Adaptive Sharpening), `FSR1`, `GSR1`, `Bilinear`, `Nearest`, or custom `ISpatialUpscaler`.
- On mobile, Horizon can engage automatic 720p render scaling to maintain frame pacing.

---

## Custom Shaders (`.slang` / `.hlsl`)

Horizon compiles **Slang** (`.slang`, recommended) and **HLSL** (`.hlsl`) shaders to SPIR-V 1.6 via `Slangc.NET`, using `-matrix-layout-row-major` to match `System.Numerics.Matrix4x4`.

### Descriptor Binding Macros

`ShaderPreprocessor` injects standard binding macros so your shader matches Horizon's Vulkan pipeline layout automatically:

| Macro | Descriptor Set | Purpose |
|---|---|---|
| `BIND_UNIFORM(0)` | Set 0, binding 0 | Built-in `CameraBlock` (view/projection with Vulkan `ClipCorrection`). |
| `BIND_UNIFORM(1)` | Set 0, binding 1 | Your `ConstantBuffer<Params>` custom uniform block. |
| `BIND_BUFFER(2..9)` | Set 0, bindings 2–9 | Up to 8 storage buffers. |
| `BIND_TEXTURE(0..7)` | Set 1, bindings 0–7 | Combined image/samplers (or sampled textures). |
| `BIND_IMAGE(0..3)` | Set 1, bindings 8–11 | Storage images for compute shaders. |
| `BIND_SAMPLER(0..7)` | Set 1, bindings 12–19 | Separate samplers (legacy HLSL). |
| `BINDLESS_TEXTURES(name)` | Set 2, binding 0 | Global bindless texture array. |

### Minimal Custom Slang Shader (`shaders/mygame/pulse.slang`)

```hlsl
struct Params {
    float4 tint;
    float time;
};

BIND_UNIFORM(1) ConstantBuffer<Params> params;

struct VsIn {
    float2 pos : POSITION;
    float2 uv  : TEXCOORD0;
};

struct VsOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

[shader("vertex")]
VsOut vsMain(VsIn input) {
    VsOut o;
    o.pos = float4(input.pos, 0.0, 1.0);
    o.uv = input.uv;
    return o;
}

[shader("fragment")]
float4 fsMain(VsOut input) : SV_Target {
    float pulse = 0.5 + 0.5 * sin(params.time * 4.0);
    return float4(params.tint.rgb * pulse, params.tint.a);
}
```

### Binding Parameters with `Technique`

`Technique` wraps a compiled `Shader` and reflects `Params`. For hot paths, pass a blittable struct via `SetParamsBlock<T>` to avoid per-uniform dictionary lookups:

```csharp
[StructLayout(LayoutKind.Sequential)]
private struct PulseParams
{
    public Vector4 Tint;
    public float Time;
}

// In Initialize() (render thread):
technique = new Technique(Shader.Load("shaders/mygame/pulse.slang"));

// In Render(dt):
var p = new PulseParams { Tint = new Vector4(0.3f, 0.8f, 1.0f, 1.0f), Time = elapsed };
technique.SetParamsBlock(in p);
```

*(For `.hlsl` files, name entry points `vsMain`, `fsMain`/`psMain`, `csMain`, or `gsMain`.)*

---

## Precompiling Shader Packs (`horizon-shaders`)

Phones (Android/iOS) and trimmed NativeAOT deployments without Slang natives cannot compile `.slang` at runtime. Use the `horizon-shaders` dotnet tool (`bogzxo.Horizon.Shaders.Build`) to precompile deterministic `.hzshaders` packs:

1. **Record a shader manifest** by running your game on desktop with `HORIZON_SHADER_MANIFEST`:
   ```powershell
   $env:HORIZON_SHADER_MANIFEST = "shaders/manifest.txt"
   dotnet run
   ```
2. **Build the `.hzshaders` pack**:
   ```powershell
   horizon-shaders build shaders/manifest.txt -o shaders/packed/mygame.hzshaders
   ```
3. **Verify packed mode on desktop** without Slang:
   ```powershell
   $env:HORIZON_SHADERS = "packed"
   dotnet run
   ```

At runtime, Horizon resolves shaders in order: disk cache → `.hzshaders` pack → `Slangc.NET` → pack fallback.

---

## Related Examples

- `dotnet run -- lighting` (`LightingExample.cs`) — `DeferredRenderer2D`, `Light2D`, `_normal`/`_specular`/`_ao`, `OcclusionMap2D`
- `dotnet run -- pathtraced` (`LightingExample.cs`) — `LightingMode.PathTraced` radiance cascades
- `dotnet run -- post` (`PostProcessExample.cs`) — Nested `Renderer2D`, `BlurEffect`, `CrtEffect`
- `dotnet run -- dungeon` (`DungeonExample.cs`) — Path-traced top-down dungeon showcase
