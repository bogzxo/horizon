# Horizon 3D: the Nanite master plan

**Status:** design, ready to launch. **Written:** 22 December 2026, second edition after the owner's review. **Scope:** `D:\Dev\rust\horizon\rust`, `D:\Dev\rust\hex`, `D:\Dev\rust\hidl\rust`.

Horizon gets one 3D mesh renderer. Every mesh, from a 12-triangle box to a 20-million-triangle cathedral, is cooked into the same cluster DAG, culled on the GPU, rasterised to a visibility buffer and shaded once per pixel. There is no second path with static vertex buffers and hand-made LODs, and nothing in this plan leaves room for one.

The design is new. It was made from the Rust code of Horizon, Hex and HIDL and from three public references, and no C# source was opened for it.

The second edition adds four things the owner approved: task and mesh shaders as the first raster path, a 64-bit atomic visibility buffer for small clusters, `quat`, `mat4` and the 3D world in HIDL itself, and Opus 5.6 for every slot. The shaders of the first two have since run on the owner's RTX 3060 ([section 5.5](#55-hardware-and-software-raster)).

| Read this | For |
|---|---|
| [0. Decisions](#0-decisions) | What was chosen, and where the plan departs from the brief |
| [Part I](#part-i-the-nanite-only-rendering-pipeline) | Geometry format, culling, raster, materials, lighting, buffer layouts, WGSL |
| [Part II](#part-ii-supporting-tooling) | Scenes, scripting, physics, prototype blocks, the character controller, Hex |
| [Part III](#part-iii-implementation-waves) | Waves, slots, file ownership, contracts, tests |
| [Appendix A](#appendix-a-what-was-checked) | What has been checked, and what has not |

---

## 0. Decisions

### 0.1 The short list

| # | Decision | Why |
|---|---|---|
| D1 | One geometry path. Boxes, imports, CSG results, the mannequin and glass are all `Mesh3D` clusters | The owner's mandate. It also means one culler, one shadow path and one debugger |
| D2 | Clusters hold at most 64 vertices and 124 triangles. A group is 4 to 8 clusters | 6-bit local indices, and a triangle id that fits 7 bits |
| D3 | One LOD predicate, `refine(group)`, is evaluated with bit-identical inputs by a group's parents and children | Crack-freedom then does not depend on floating-point luck |
| D4 | Vertex positions sit on one grid per mesh, 21 bits an axis | Shared vertices decode to identical bits in every cluster and every LOD |
| D5 | Two tiers, chosen by what the device offers. Tier 1: task and mesh shaders plus 64-bit atomics. Tier 2: core WebGPU limits (8 storage buffers a stage, 4 bind groups, 128 MiB bindings) | Tier 1 is the target on DX12 and Vulkan. Tier 2 keeps older cards and browsers correct, and draws the same image |
| D6 | The cluster culler splits by size on screen: small clusters go to a compute rasteriser, larger ones to the hardware | Each does what it is fastest at. On the RTX 3060 the 64-bit compute path was 2.9 times faster at 12 px and slower from about 32 px |
| D7 | The compute rasteriser writes `depth << 32 \| cluster and triangle` with one `atomicMax`. Where 64-bit atomics are missing, a two-dispatch 32-bit version can stand in, or the hardware draws everything | One pass, no race, and depth and identity can never disagree |
| D8 | Task and mesh shaders are the first hardware path. `unsafe` is allowed where it saves measured time, documented and in modules of its own (section 5.6) | The owner's decision of 23 December 2026. Before it, `unsafe { ExperimentalFeatures::enabled() }` in `horizon-graphics/src/experimental.rs` was the only one allowed |
| D9 | The 3D image reaches the screen as a GPU layer on the existing `Canvas` | HUD, `CanvasLayer`, upscaling and the Hex viewport work with no change to `Pipeline2D` |
| D10 | Physics is `rapier3d` with `enhanced-determinism`, behind `horizon-physics3d`. The character sweep is Horizon's own | A mature solver for bodies, and full control over how the player feels |
| D11 | 3D state joins the existing `HZWSNAP1` snapshots, time travel and replay. GPU state and cooked geometry never do | A 2D world must still encode to the same bytes as today |
| D12 | Cooking and streaming run on the existing `WorkScheduler`. No new thread is added | Horizon's three owners stay as they are (section 1.2) |
| D13 | HIDL gets `quat` and `mat4` as real types, SIMD in native code, and knows the 3D world, so `hidl check` passes every 3D script with no list of exceptions | The owner's decision, sections 9.7 and 9.8 |
| D14 | Nothing traces the scene in a shader, and nothing uses a vendor's extension, until WebGPU offers it. Task and mesh shaders and 64-bit atomics are the two approved exceptions. Screen-space reflections stay | The user's decision of 22 December 2026, [section 7.9](#79-waiting-for-webgpu) |

### 0.2 Where the plan departs from the brief

These are deliberate. Each one is a fact about the code or the platform, not a preference.

| The brief said | The plan does | Reason |
|---|---|---|
| Inspector properties by `@enum` / `@bool` | A real HIDL `enum CameraMode { third_person, first_person }` and plain `bool` parameters. `@color` and `@asset` are added (section 9.8) | HIDL has enums, and the type already says what the Inspector needs. A colour and an asset path are the two cases a type doesn't show |
| Separate `GlobalVertexPool` and `GlobalMeshletIndices` buffers | Both are sub-ranges of one paged `geometry_heap` | They stream together, and a second binding would break the 8-buffer limit in the resolve pass |
| Cone apex stored per meshlet | Axis and cutoff in 4 bytes, tested against the cluster's sphere | The sphere test is conservative without an apex and saves 12 bytes a cluster |
| Zero per-frame CPU allocations | Zero in Horizon's own code. wgpu's own recording cost is measured apart and must not grow with the scene | wgpu allocates inside command encoding, which Horizon cannot change |
| SW raster for `<2×2 px` triangles | The choice is made per cluster by its projected size, 24 px by default | A per-triangle choice needs a second index path. A cluster of 124 triangles that is 24 px wide has triangles of about 2 × 2 px |
| "100% crack-free" | True inside one mesh, for any camera and any streaming state | Two separate meshes that merely touch can still show a seam, as in any engine |
| Skinned characters | Version 1 animates rigid parts, which is what the mannequin uses. Skinning is a later wave with its own bounds rule (section 4.9) | A skinned cluster's bounds change every frame, and wrong bounds make holes |

### 0.3 What the references taught

| Reference | Taken | Left behind |
|---|---|---|
| [Scthe/nanite-webgpu](https://github.com/Scthe/nanite-webgpu) | The two sphere roles (group sphere for error, own sphere for culling), a finite sentinel as root error, projected-error form | Its raster packs depth into 16 bits and shows depth artefacts, which a full 32-bit depth in a 64-bit word avoids. It has no second occlusion pass, no visibility buffer, no shadow views, no hierarchy traversal and no eviction, and its README says so |
| [three.js `webgpu_meshlets`](https://threejs.org/examples/webgpu_meshlets.html) | Greedy Morton-seeded grouping instead of METIS, enclosing-sphere merge, 1/256 px snapping with integer edges, storage-buffer raster with no 64-bit atomics | Its depth and payload phases run in one dispatch, so a slower cluster can overwrite a nearer cluster's payload. Section 5.5 closes that |
| [three.js `webgpu_meshlets_materials`](https://threejs.org/examples/webgpu_meshlets_materials.html) | Barycentrics from edge functions, analytic gradients, material variety over one visibility buffer | One resolve pass per object. Horizon classifies tiles instead |
| Bevy's meshlet renderer | An 8-wide BVH with error in the nodes, a fixed number of indirect levels, 64-bit atomics for the visibility buffer | It has no path for a device without `SHADER_INT64` and `TEXTURE_INT64_ATOMIC`. Horizon keeps tier 2 |

---

## 1. How it fits Horizon

### 1.1 What exists today

Everything the plan builds on, and everything missing, as found in the source:

| Area | Today | Needed |
|---|---|---|
| Device | [`horizon-graphics/src/device.rs`](file:///D:/Dev/rust/horizon/rust/crates/horizon-graphics/src/device.rs) asks for WebGPU default limits and only `TIMESTAMP_QUERY`. On DX12 it compiles with FXC, which stops at Shader Model 5.1 | `Caps3D`, the experimental token, and `dxcompiler.dll` beside the program |
| Presentation | `Presenter` and `Pipeline2D` draw a `Frame` with a world canvas and a UI canvas | `Frame::world3d`, and a canvas command that draws a GPU texture |
| Transforms | `horizon-scene` has `Spatial { None, D2(Transform2D) }` | `Spatial::D3(Transform3D)` |
| Snapshots | `HZWSNAP1`, `FORMAT_VERSION = 1`, occupied byte 1 (2D) or 2 (none) | Occupied byte 3 with a 3D pose |
| Documents | `scene 3d` is refused on purpose: "scene 3d is reserved" | Accept it, and add `prefab 3d` |
| Registry | `float int bool text vec2 vec4 color choice` properties | `vec3`, `euler`, `asset` |
| Scripts | `me.pose.position` and friends are `vec2`-shaped. HIDL has typed `vec2` to `vec4`, no quaternion or matrix, and its world table is 2D | `quat`, `mat4`, a 3D world schema, a 3D entity view |
| Tone map | `tone_map()` takes display-referred colour | `tone_map_linear()` for HDR |
| Packs | `Pack::open` reads the whole `.hpak` into memory and hashes it | A `PackReader` that reads ranges |
| Hex viewport | Paints 2D documents on a `Canvas`. It does not run the engine's renderer | A 3D viewport fed by `horizon-render3d` |

### 1.2 The three owners

`src/platform/stock_player.rs` runs a game on three threads, with one frame in flight. The plan keeps that shape and adds no thread.

```mermaid
flowchart LR
    subgraph EL["Event loop thread"]
        W[Window, input, clipboard]
    end
    subgraph SIM["horizon-simulation"]
        G["GameEngine, World, HIDL VM"]
        P3["horizon-physics3d"]
        X["extract RenderWorld3D"]
        G --> P3 --> X
    end
    subgraph REN["horizon-render"]
        R3["Render3D"]
        P2["Pipeline2D and UI"]
        R3 -->|GPU layer| P2
    end
    subgraph WS["WorkScheduler workers"]
        C["cook .glb to .hmesh"]
        IO["read and hash pages"]
    end
    W -->|"Tick (1 slot)"| G
    X -->|"Recorded frame (1 slot)"| R3
    R3 -->|Presented| W
    R3 -.->|page requests| IO
    IO -.->|filled pages| R3
    G -.->|import jobs| C
```

| Owner | May touch | Must never touch |
|---|---|---|
| Event loop | Window, raw input, mouse capture | `World`, the device |
| Simulation | `World`, scripts, physics, `RenderWorld3D` while it is being written | The device, page slots |
| Render | Device, `Render3D`, page table, streaming | `World`, scripts |
| Workers | Bytes they were handed | Any of the above |

`RenderWorld3D` crosses from simulation to render in an `Arc`. The simulation keeps a ring of three. It takes the first whose `Arc::get_mut` succeeds, clears its vectors without freeing them and fills it. With one frame in flight two are always enough, and the third covers a held frame. This is how the hand-over costs no allocation and no copy.

In Hex and other desktop apps the presenter runs on the event-loop owner. The same types work there, because nothing in `Render3D` assumes a thread.

### 1.3 Crates

```mermaid
flowchart TD
    core[horizon-core] --> mesh3d[horizon-mesh3d]
    mesh3d --> nanite[horizon-nanite]
    mesh3d --> blockout[horizon-blockout3d]
    nanite --> render3d[horizon-render3d]
    graphics[horizon-graphics] --> render3d
    scene[horizon-scene] --> physics3d[horizon-physics3d]
    mesh3d --> physics3d
    render3d --> root["horizon (feature nanite)"]
    physics3d --> root
    blockout --> root
    scene --> root
    root --> hex[Hex]
    root --> player[horizon-player]
```

| Crate | Owns | Does not depend on |
|---|---|---|
| `horizon-mesh3d` (new) | `TriMesh`, welding, tangent-free attributes, `.glb` `.gltf` `.obj` import, primitive shapes | wgpu |
| `horizon-nanite` (new) | Clustering, simplification, DAG, BVH, `.hmesh`, the shared GPU layouts, a CPU reference cut and rasteriser for tests | wgpu |
| `horizon-render3d` (new) | Every WGSL module and pass, page streaming, materials, lighting, post | `horizon-scene`, HIDL |
| `horizon-physics3d` (new) | Bodies, colliders, queries, the character sweep, snapshots | wgpu |
| `horizon-blockout3d` (new) | Block shapes, analytic distance functions, CSG | wgpu |
| `horizon` (exists) | Components, extraction, engine seams, `GameplayHost` views | |

They carry `unsafe_code = "forbid"` from the workspace. A crate with `unsafe` has `deny` instead, and so far that is only `horizon-graphics`, see section 5.6. All must compile for `wasm32-unknown-unknown`. They sit behind one new feature, `nanite`, which is off until wave 2 is green and then joins `default`.

### 1.4 Conventions

Right-handed, **Y up**, **-Z forward**, metres, seconds, counter-clockwise front faces. This is glTF's own frame, so imports need no conversion, and Y already points up in Horizon 2D. Angles in documents and scripts are degrees. Euler angles are `(pitch, yaw, roll)` applied in Y, X, Z order. Rotations are stored as unit quaternions, `(x, y, z, w)`. Matrices are column-major and multiply column vectors.

# Part I: the Nanite-only rendering pipeline

## 2. One frame

```mermaid
flowchart TD
    A["Upload dirty instances and lights<br/>clear counters, copy argument templates"] --> B
    subgraph P1["Pass 1: what was visible last frame"]
        B["Instance cull<br/>frustum + last HZB"] --> C["BVH levels 0..n<br/>error, frustum, last HZB"]
        C --> D["Cluster cull<br/>DAG cut, cone, frustum, sub-pixel, last HZB"]
        D -->|"over 24 px"| E["Task + mesh raster<br/>opaque, masked"]
        D -->|"24 px or less"| F["64-bit compute raster, then merge"]
    end
    E --> H1["Build HZB from pass 1 depth"]
    F --> H1
    subgraph P2["Pass 2: only what pass 1 called occluded"]
        H1 --> I["Occluded instances"] --> J["Occluded BVH nodes"] --> K["Occluded clusters"]
        K --> L["HW + SW raster"]
    end
    L --> H2["Build HZB again<br/>next frame's last HZB"]
    H2 --> S["Shadow pages: mark, allocate, cull, raster"]
    H2 --> M["Classify 8x8 tiles by shader class"]
    M --> N["Shade each class to the G-buffer"]
    N --> O["Motion, GTAO, light masks"]
    S --> Q
    O --> LP["Light probes"]
    LP --> Q["Deferred lighting"]
    Q --> T["Sky, fog, glass layers"]
    T --> U["TAA, bloom, exposure, tone map"]
    U --> V["GPU layer on the Canvas"]
    V --> X["Pipeline2D: 2D world, CanvasLayer, UI"]
```

The CPU records the same commands every frame: the same passes and dispatches, all of them indirect. Its work depends on how many instances *moved*, and never on how many meshes, clusters or triangles exist.

### 2.1 Pass table

"Storage" counts storage-buffer bindings in the pass's own bind group layouts. Both tiers stay within 8 a stage, so they share every layout.

| # | Entry point | Kind | Storage | Reads | Writes |
|---|---|---|---:|---|---|
| 1 | `cs_instance_cull` (pass 0) | direct | 5 | instances, meshes, HZB | work queue, counters, level args |
| 2 | `cs_node_cull` × levels | indirect | 7 | + BVH nodes | work queue, cluster queue |
| 3 | `cs_make_args` step 0 | 1 group | 3 | counters | frame args |
| 4 | `cs_cluster_cull` (pass 0) | indirect | 8 | instances, headers, page table, cluster queue, HZB | visible list, raster list, counters, requests |
| 5 | `cs_make_args` step 1 | 1 group | 3 | counters | draw args |
| 6 | `ts_visibility`, `ms_visibility`, `fs_visibility_mesh` (tier 2: `vs_visibility`, `fs_visibility`) | mesh tasks indirect × 2 (draw indirect × 2) | 7 | headers, heap, visible list | `Rg32Uint`, `Depth32Float` |
| 7 | `cs_software` once (S32: twice), `fs_merge` | indirect + draw | 8 | the same | 64-bit pixel buffer, then the same targets |
| 8 | `cs_hzb_first`, `cs_hzb_next` × mips | direct | 0 | depth | `R32Float` mips |
| 9 | Passes 1 to 7 again with `pass_index = 1` | indirect | ≤ 8 | the new HZB | appended lists |
| 10 | HZB again | direct | 0 | depth | HZB |
| 11 | Shadow mark, allocate, cull, raster | mixed | ≤ 8 | depth, headers | shadow atlas |
| 12 | `cs_light_masks` | direct | 2 | lights | froxel masks |
| 13 | `cs_classify` | direct | 8 | visibility, headers, materials | tile lists |
| 14 | `cs_shade_*`, one a class in use | indirect | 8 | the same + textures | G-buffer |
| 15 | `cs_motion` | direct | 5 | visibility | motion |
| 16 | `cs_gtao`, `cs_light_probes` | direct | ≤ 6 | depth, normals, light probes | AO, indirect light |
| 17 | `cs_lighting` | direct | ≤ 6 | G-buffer, masks, shadows, AO, indirect light, sky | HDR colour |
| 18 | Sky, fog, glass, TAA, bloom, exposure | mixed | ≤ 4 | HDR | HDR |
| 19 | `fs_tone_map` | draw | 1 | HDR, exposure | `Rgb10a2Unorm` layer |

### 2.2 Frame budget

Targets at 2560 × 1440 for 120 FPS on the owner's machine. They are gates to measure against, and nothing here has been measured yet.

| Stage | Budget (ms) | | Stage | Budget (ms) |
|---|---:|---|---|---:|
| Culling, both passes | 0.6 | | GTAO, light masks | 0.5 |
| Raster, both passes | 1.3 | | Light probes, lookup | 0.5 |
| HZB × 2 | 0.2 | | Deferred lighting | 0.9 |
| Shadow pages | 1.2 | | Sky, fog, glass | 0.5 |
| Classify + G-buffer | 1.0 | | TAA, bloom, tone map | 0.6 |
| | | | **Total** (1.03 ms left for 2D and UI) | **7.3** |

---

## 3. Shared layouts

`horizon-nanite/src/gpu.rs` and `horizon-render3d/src/wgsl/common.wgsl` are the contract between every slot. Slot 0A writes them in wave 0 exactly as printed, and a later change needs the integrator's agreement.

### 3.1 Rust

```rust
//! horizon-nanite/src/gpu.rs: the CPU half of `nanite_common.wgsl`. Every type also derives
//! `bytemuck::Pod, bytemuck::Zeroable` (left out here for width).

#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuView {
    pub view_proj: [[f32; 4]; 4], pub inv_view_proj: [[f32; 4]; 4], pub prev_view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 3], pub near: f32,
    pub prev_camera_pos: [f32; 3], pub lod_scale: f32,
    pub planes: [[f32; 4]; 5],
    pub viewport: [f32; 4], pub jitter: [f32; 4],
    pub hzb_size: [u32; 2], pub hzb_mips: u32, pub flags: u32,
    pub frame: u32, pub instance_count: u32, pub page_capacity: u32, pub sw_max_px: f32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuInstance {
    /// Rows of the affine matrix, so `p' = (dot(row0, p1), dot(row1, p1), dot(row2, p1))`.
    pub world: [[f32; 4]; 3], pub prev_world: [[f32; 4]; 3],
    pub mesh: u32, pub material_base: u32, pub flags: u32, pub entity: u32,
    pub max_scale: f32, pub prev_max_scale: f32, pub tint: u32, pub user: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuMesh {
    pub bounds_center: [f32; 3], pub bounds_radius: f32,
    pub half_extent: [f32; 3], pub grid_step: f32,
    pub grid_origin: [f32; 3], pub bvh_base: u32,
    pub cluster_base: u32, pub cluster_count: u32, pub material_slots: u32, pub flags: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuClusterHeader {
    pub lod_sphere: [f32; 4], pub parent_sphere: [f32; 4],
    pub cull_center: [f32; 3], pub self_error: f32,
    pub half_extent: [f32; 3], pub parent_error: f32,
    pub cull_radius: f32,
    /// `i8x4` snorm: axis xyz, cutoff w. A cutoff of 127 turns the test off.
    pub cone: [i8; 4],
    /// Global page ids. `child_page` is `NONE` for a leaf (LOD 0) cluster.
    pub page: u32, pub child_page: u32,
    /// In words, inside the page.
    pub data_offset: u32,
    /// Vertices, triangles, LOD level, reserved.
    pub counts: [u8; 4],
    pub group: u32,
    /// Bits 0..8 attribute words a vertex, bit 8 raster class (0 opaque, 1 masked or two-sided).
    pub layout_bits: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuBvhChild {
    pub center: [f32; 3], pub max_parent_error: f32,
    pub half_extent: [f32; 3],
    /// `NONE` empty; bit 31 clear: node index; bit 31 set: bits 0..26 first cluster, 26..31 count - 1.
    pub child: u32,
    pub lod_sphere: [f32; 4],
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuBvhNode { pub children: [GpuBvhChild; 8] }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuWorkItem { pub instance: u32, pub index: u32 }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuVisibleCluster { pub instance: u32, pub cluster: u32 }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuCullParams { pub pass_index: u32, pub src_region: u32, pub src_count: u32, pub dst_count: u32 }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuRasterParams { pub bin: u32, pub second_pass: u32, pub phase: u32, pub pad: u32 }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuFrameArgs {
    pub clusters: [[u32; 4]; 2], pub occluded_instances: [u32; 4], pub software: [u32; 4], pub draws: [[u32; 4]; 4],
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuMaterial {
    pub base_color: [f32; 4],
    pub emissive: [f32; 3], pub alpha_cutoff: f32,
    pub metallic: f32, pub roughness: f32, pub normal_scale: f32, pub occlusion: f32,
    pub clearcoat: f32, pub clearcoat_roughness: f32, pub uv_scale: [f32; 2],
    /// Texture handles: bits 0..12 layer, bits 12..15 size class, bit 15 present.
    pub base_color_map: u32, pub normal_map: u32, pub orm_map: u32, pub emissive_map: u32,
    pub shader_class: u32, pub flags: u32, pub opacity: f32, pub ior: f32,
    pub grid_major: u32, pub grid_minor: u32, pub grid_major_m: f32, pub grid_minor_m: f32,
    pub reserved: [f32; 4],
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuLight {
    pub position: [f32; 3], pub range: f32,
    pub color: [f32; 3], pub kind: u32,
    pub direction: [f32; 3], pub cos_outer: f32,
    pub cos_inner: f32, pub source_radius: f32, pub shadow: u32, pub flags: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuFroxelView {
    pub view: [[f32; 4]; 4], pub tan_half: [f32; 2], pub z_near: f32, pub z_far: f32,
    pub dims: [u32; 3], pub light_count: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuShadowView {
    pub view_proj: [[f32; 4]; 4],
    pub origin: [f32; 3], pub texel_m: f32,
    pub page_table_base: u32, pub pages_x: u32, pub kind: u32, pub light: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuEnvironment {
    pub sun_direction: [f32; 3], pub sun_cos_radius: f32,
    pub sun_color: [f32; 3], pub sky_intensity: f32,
    pub ambient: [f32; 3], pub gi_intensity: f32,
    pub fog_color: [f32; 3], pub fog_density: f32,
    pub fog_height: f32, pub fog_falloff: f32, pub fog_anisotropy: f32, pub exposure_bias: f32,
    pub gi_mode: u32, pub tone_map: u32, pub flags: u32, pub probe_count: u32,
}

/// The first 144 bytes of a `.hmesh`. Little-endian.
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct HMeshHeader {
    pub magic: [u8; 8], pub version: u32, pub flags: u32,
    pub grid_origin: [f32; 3], pub grid_step: f32,
    pub bounds_min: [f32; 3], pub cluster_count: u32,
    pub bounds_max: [f32; 3], pub bvh_node_count: u32,
    pub page_count: u32, pub material_slot_count: u32, pub source_triangles: u64,
    pub clusters_offset: u64, pub bvh_offset: u64, pub page_index_offset: u64, pub pages_offset: u64,
    pub collision_offset: u64, pub sdf_offset: u64, pub strings_offset: u64, pub file_bytes: u64,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq)]
pub struct HMeshPage {
    pub offset: u64, pub bytes: u32, pub first_cluster: u32, pub cluster_count: u32,
    /// Range in the page-dependency list: pages that hold this page's parent clusters.
    pub first_parent: u32, pub parent_count: u32, pub lod_level: u32,
    pub digest: [u8; 32],
}

macro_rules! layout { ($($t:ty = $size:literal),* $(,)?) => { $(const _: () = assert!(size_of::<$t>() == $size);)* } }
layout! {
    GpuView = 368, GpuInstance = 128, GpuMesh = 64, GpuClusterHeader = 96, GpuBvhChild = 48, GpuBvhNode = 384,
    GpuWorkItem = 8, GpuVisibleCluster = 8, GpuCullParams = 16, GpuRasterParams = 16, GpuFrameArgs = 128,
    GpuMaterial = 128, GpuLight = 64, GpuFroxelView = 96, GpuShadowView = 96, GpuEnvironment = 96,
    HMeshHeader = 144, HMeshPage = 64,
}
```

### 3.2 WGSL

```wgsl
// nanite_common.wgsl: prepended to every module below. Mirrors horizon-nanite/src/gpu.rs field for field.
struct GpuView {                      // 368 bytes, uniform
    view_proj: mat4x4<f32>,           // camera-relative world -> clip, jittered, infinite reverse-Z
    inv_view_proj: mat4x4<f32>,
    prev_view_proj: mat4x4<f32>,      // last frame's, relative to last frame's camera, with its jitter
    camera_pos: vec3<f32>, near: f32,
    prev_camera_pos: vec3<f32>,
    lod_scale: f32,                   // 0.5 * height * cot(fov_y / 2) / error_threshold_px
    planes: array<vec4<f32>, 5>,      // left, right, bottom, top, near; inward, camera-relative
    viewport: vec4<f32>,              // width, height, 1/width, 1/height
    jitter: vec4<f32>,                // this frame's xy, last frame's xy, in NDC
    hzb_size: vec2<u32>, hzb_mips: u32, flags: u32,
    frame: u32, instance_count: u32, page_capacity: u32, sw_max_px: f32,
}
struct GpuInstance {                  // 128 bytes
    world: mat3x4<f32>,               // three ROWS of the affine matrix; p' = vec4(p, 1) * world
    prev_world: mat3x4<f32>,
    mesh: u32, material_base: u32, flags: u32, entity: u32,
    max_scale: f32, prev_max_scale: f32, tint: u32, user: u32,
}
struct GpuMesh {                      // 64 bytes
    bounds_center: vec3<f32>, bounds_radius: f32,
    half_extent: vec3<f32>, grid_step: f32,
    grid_origin: vec3<f32>, bvh_base: u32,
    cluster_base: u32, cluster_count: u32, material_slots: u32, flags: u32,
}
struct GpuClusterHeader {             // 96 bytes
    lod_sphere: vec4<f32>,            // of the group this cluster was simplified from
    parent_sphere: vec4<f32>,         // of the group this cluster was simplified into
    cull_center: vec3<f32>, self_error: f32,
    half_extent: vec3<f32>, parent_error: f32,
    cull_radius: f32, cone: u32, page: u32, child_page: u32,
    data_offset: u32, counts: u32, group: u32, layout_bits: u32,
}
struct GpuBvhChild {                  // 48 bytes
    center: vec3<f32>, max_parent_error: f32,
    half_extent: vec3<f32>, child: u32,
    lod_sphere: vec4<f32>,
}
struct GpuBvhNode { children: array<GpuBvhChild, 8> }          // 384 bytes
struct GpuWorkItem { instance: u32, index: u32 }               // 8 bytes: of a BVH node, or a cluster
struct GpuVisibleCluster { instance: u32, cluster: u32 }       // 8 bytes

const NONE = 0xffffffffu;
const VIEW_ORTHO = 1u; const VIEW_HZB_VALID = 2u; const VIEW_NO_OCCLUSION = 4u;
const INSTANCE_VISIBLE = 1u; const INSTANCE_MIRRORED = 2u;
const INSTANCE_NO_CONE = 4u; const INSTANCE_FORCE_MASKED = 8u;
const PAGE_WORDS = 32768u;            // 128 KiB
const MAX_TRIANGLES = 124u;
const QUEUE_CAP = 262144u; const CLUSTER_CAP = 1048576u;
const VISIBLE_CAP = 524288u; const REQUEST_CAP = 1024u;

// Slots of the `counters` buffer (64 words, 256 bytes).
const C_NODES_P1 = 0u; const C_NODES_P2 = 16u;                 // + BVH level
const C_OCCLUDED_INSTANCES = 32u; const C_CLUSTERS = 33u;      // + pass
const C_VISIBLE = 35u; const C_RASTER = 36u;                   // + bin (opaque, masked, software)
const C_RASTER_P1 = 39u;                                       // + bin, latched after pass 1
const C_OVERFLOW = 42u; const C_REQUESTS = 43u; const C_TRIANGLES = 44u;
const BIN_OPAQUE = 0u; const BIN_MASKED = 1u; const BIN_SOFTWARE = 2u;

fn to_world(m: mat3x4<f32>, p: vec3<f32>) -> vec3<f32> { return vec4<f32>(p, 1.0) * m; }
fn to_world_extent(m: mat3x4<f32>, e: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(abs(m[0].xyz), e), dot(abs(m[1].xyz), e), dot(abs(m[2].xyz), e));
}
```

### 3.3 Size and offset table

Both sides were computed separately and agree: the Rust sizes by compiling the block above with `rustc` and its own assertions, the WGSL sizes by applying the WGSL alignment rules to the shader text.

| Type | Bytes | Per | WGSL field offsets |
|---|---:|---|---|
| `GpuView` | 368 | view | matrices 0, 64, 128; camera 192; previous 208; planes 224; viewport 304; jitter 320; rest 336 to 364 |
| `GpuInstance` | 128 | entity | world 0; previous 48; ids 96 to 108; scales 112, 116; tint 120; user 124 |
| `GpuMesh` | 64 | mesh | centre 0; radius 12; extent 16; step 28; origin 32; BVH 44; clusters 48 |
| `GpuClusterHeader` | 96 | cluster | LOD sphere 0; parent sphere 16; centre 32; self error 44; extent 48; parent error 60; rest 64 to 92 |
| `GpuBvhNode` | 384 | node | 8 children of 48: centre 0; error 12; extent 16; child 28; sphere 32 |
| `GpuWorkItem`, `GpuVisibleCluster` | 8 | entry | 0, 4 |
| `GpuFrameArgs` | 128 | frame | dispatches 0, 16, 32, 48; draws 64, 80, 96, 112. In tier 1 the first three words of a draw are the task grid |
| `GpuMaterial` | 128 | material | colour 0; emissive 16; PBR 32; coat 48; maps 64; class 80; grid 96; reserved 112 |
| `GpuLight` | 64 | light | position 0; colour 16; direction 32; cosines and shadow 44 to 60 |
| `GpuFroxelView`, `GpuShadowView`, `GpuEnvironment` | 96 | view, page view, scene | |

### 3.4 Buffers and their capacity

| Buffer | Element | Baseline capacity | Bytes |
|---|---|---:|---:|
| `InstanceTransforms` (`instances`) | `GpuInstance` | 131,072 | 16 MiB |
| `GlobalMeshletHeaders` (`headers`) | `GpuClusterHeader` | 1,398,101 | 128 MiB, grows by doubling from 4 MiB |
| `GlobalBvhNodes` (`bvh_nodes`) | `GpuBvhNode` | 349,525 | 128 MiB, grows from 2 MiB |
| `geometry_heap` = `GlobalVertexPool` + `GlobalMeshletIndices` | 128 KiB page | 1,024 pages | 128 MiB (enhanced tier: up to 2 GiB) |
| `page_table` | 2 × `u32` a virtual page | 65,536 pages | 512 KiB |
| `work_queue` | `GpuWorkItem` | 4 regions × 262,144 | 8 MiB |
| `cluster_queue` | `GpuWorkItem` | 2 regions × 1,048,576 | 16 MiB |
| `visible_clusters` | `GpuVisibleCluster` | 524,288 | 4 MiB |
| `raster_list` | `u32` | 3 bins × 524,288 | 6 MiB |
| `sw_pixels` | `u64` a pixel | 3,686,400 at 1440p | 28 MiB |
| `counters` | `u32` | 64 | 256 B |
| `requests` | `vec2<u32>` | 1,024 | 8 KiB |

**Overflow never writes out of bounds and never goes unnoticed.** Every append checks its capacity and sets a bit in `C_OVERFLOW`. The counters are read back two or three frames later without waiting. When one passes 80% of its capacity, `Render3D` raises the error threshold by up to 2× until the next buffer size is ready, and that growth is the only allocation the renderer makes after loading.

---

## 4. The cluster DAG

### 4.1 From triangles to clusters

```mermaid
flowchart LR
    A["TriMesh"] --> B["Snap to the mesh grid<br/>drop zero-area triangles"]
    B --> C["Weld by position<br/>build triangle adjacency"]
    C --> D["Split by raster class"]
    D --> E["Grow clusters<br/>64 vertices, 124 triangles"]
    E --> F["Group 4 to 8 clusters"]
    F --> G["Lock group border, simplify to half"]
    G --> H["Split into 2 to 4 parents"]
    H -->|more than one cluster left| F
    H -->|one left, or stuck| I["Roots"]
    I --> J["BVH, pages, collision"]
```

**Grid.** `grid_step` is the smallest power of two for which the longest side of the mesh fits in 2²¹ - 1 steps, and never below 2⁻¹⁴ m (61 µm). A 100 m cathedral therefore has steps of 61 µm and a 1 km terrain tile steps of 0.49 mm. Snapping happens **before** clustering, and simplification only ever collapses onto existing vertices, so no vertex of any LOD is off the grid.

**Welding.** Adjacency uses positions alone. Normals and UVs still split vertices inside a cluster, but a UV seam no longer looks like a border. Without this, hard-edged models refuse to simplify, which nanite-webgpu names as its main limit.

**Growing clusters.** Triangles are sorted by the Morton code of their centroid. Starting from the first unused one, the cluster repeatedly takes the neighbour with the best score:

```text
score = 4 · (vertices already in the cluster)
      + 2 · (its three neighbours already in the cluster)
      - distance(centroid, cluster centroid) / expected radius
      - 1.5 · (1 - dot(normal, average normal))
```

It closes at 64 vertices or 124 triangles. If the frontier runs dry early, the nearest unused triangle in Morton order joins only while the cluster has fewer than 32 triangles, so islands don't make clusters that span the mesh. The average fill must reach 85% on closed meshes, because tier 2 pays for all 124 triangles of each cluster it draws, and tier 1 for a whole mesh workgroup.

**Grouping.** Clusters are nodes of a graph whose edges weigh the number of shared welded edges. Groups start from the Morton-first free cluster and take the free neighbour with the greatest shared weight, up to 8. A leftover group of fewer than 4 merges into the neighbour it shares most edges with, as long as the total stays at or below 8, and otherwise stays small. Each level hides last level's borders because two clusters that came from the same group get their shared weight halved. Otherwise the same border would stay locked all the way to the root.

**Simplifying.** A half-edge collapse with quadric error metrics:

- Position quadrics plus attribute quadrics for normal (weight 0.5) and UV (weight 1.0), each scaled by the group's radius. The weights halve every two levels.
- A vertex is **locked** when its welded position is used by any cluster outside the group. Locked vertices never move and are never removed.
- An open border (one triangle on the edge) gets a perpendicular plane quadric of weight 10. It may be simplified along itself.
- A collapse is refused if it flips a triangle by more than 75° or makes one with an area under one grid cell.
- Aim for half the triangles. The group counts as **stuck** if fewer than 15% went away.
- A stuck group's clusters return to the next level's pool. After two failures they become roots.

### 4.2 Error and spheres

For group *g* with children *C(g)*:

```text
simplify_error(g) = max over collapses of sqrt(position quadric error)          (metres)
error(g)  = max(children's self_error) · 1.0001 + simplify_error(g) + grid_step
sphere(g) = smallest enclosing sphere of the children's lod_spheres, radius · 1.00001

every child  c of g:   c.parent_error = error(g),   c.parent_sphere = sphere(g)
every parent p of g:   p.self_error   = error(g),   p.lod_sphere    = sphere(g)

leaf cluster:          self_error = 0,      lod_sphere = its own bounding sphere
root cluster:          parent_error = 1e30, parent_sphere = its own lod_sphere
```

The root sentinel is finite on purpose. `1e30 · scale · lod_scale` stays inside `f32`, and infinity multiplied by zero would be NaN. Error is geometric. Attribute error guides which collapse is chosen, and is not mixed into metres.

### 4.3 The cut, and why it has no cracks

```text
refine(g) = projected_error(sphere(g), error(g)) > threshold  and  resident(page of C(g))

draw cluster c  ⟺  refine(group c was simplified into)  and  not refine(group c came from)
```

Three facts make this watertight:

1. **One decision per group.** All children and all parents of *g* hold the same 20 bytes, the sphere and the error, copied and never recomputed. The GPU evaluates the same expression on the same bits, so either all children of *g* are drawn or all its parents are. They never mix.
2. **The decision is monotone.** `projected_error = error · scale · k / max(distance - radius, near)`. If the child's sphere lies inside the parent's, then `|c - cam| - r` can only shrink on the way up, and the error only grows. So `refine(child group)` implies `refine(parent group)`, and every path from a root to a leaf crosses the cut exactly once.
3. **Group borders don't move.** Vertices on a group's border are locked during that group's simplification, and all LODs share one grid. The two sides of any border decode to the same bits.

Streaming keeps the proof valid because `resident` is part of the predicate, shared by both sides, and pages load from the root down: a page may be resident only if every page holding its parent clusters is.

### 4.4 Cluster payload

Inside its page a cluster is one run of 32-bit words:

| Words | Content |
|---|---|
| 0..4 | `grid_origin.xyz`, `grid_step` (copied from the mesh, so raster and resolve need no mesh binding) |
| 4..8 | `uv_min.xy`, `uv_extent.xy` |
| 8..8 + 2V | Positions: 21 + 21 + 21 bits in two words. This is `GlobalVertexPool`, position stream |
| next A·V | Word 0 octahedral normal, `snorm16x2`. Word 1 UV, `unorm16x2` over the cluster's range. Word 2, optional, colour `rgba8` |
| next T | One word a triangle: three 6-bit vertex indices, 8 bits of material slot, 6 spare. This is `GlobalMeshletIndices` |

`A` is 2 without vertex colour and 3 with it. The largest cluster takes 32 + 64·16 + 124·4 = **1,552 bytes**, or 1,808 with colour. A whole group is at most 14,464 bytes, so a 128 KiB page always holds at least nine.

At 100 triangles a cluster and two levels' worth of geometry in total, a mesh costs about 31 bytes a source triangle on disk, and 20 million triangles come to roughly 620 MB. The headers that must stay in memory cost about 2 bytes a source triangle, or 38 MB for the same mesh. Tighter packing is possible later behind the version number. Version 1 prefers a format that is easy to get right.

Tangents are not stored. The resolve pass derives them from the triangle's UV gradient. Normal maps baked against MikkTSpace can differ slightly at mirrored seams, and the importer warns when a model ships its own tangents.

**Material slots are per triangle.** The builder splits clusters only by *raster class* (opaque, or masked and two-sided), so one cluster can carry many materials.

### 4.5 The hierarchy

An 8-wide BVH is built over groups, top-down by the surface-area heuristic on Morton order. Each leaf holds the children of one group, stored next to each other, and each node keeps the enclosing sphere and the largest `parent_error` below it. If a node's largest parent error is already under the threshold, nothing below it can be in the cut, so the traversal stops. That single test replaces a separate DAG walk.

Depth is limited to 10 levels and the builder must rebalance to stay within it. 20 million triangles are about 50,000 groups, which is 6 levels. `Render3D` records as many levels as the deepest loaded mesh needs.

### 4.6 `.hmesh`

`HMeshHeader` (144 bytes) and `HMeshPage` (64 bytes) are in section 3.1. All integers are little-endian and every section starts on 16 bytes.

```text
0        HMeshHeader               magic "HZMESH01", version 1
144      GpuClusterHeader[]        page ids are local, and rebased when the mesh is registered
         GpuBvhNode[]              node indices are local
         HMeshPage[]               one SHA-256 a page
         u32[]                     page dependencies: which pages hold a page's parent clusters
         collision                 welded triangles at a fixed error (default 2 cm), positions and indices
         sdf                       reserved for a distance field. Empty, and nothing reads it (section 7.9)
         strings                   material slot names, source file name, cook options
4096-aligned   pages               128 KiB each, coarsest LOD first
```

Page 0 holds the roots and is always loaded. Because pages go from coarse to fine, the first few hundred kilobytes of any mesh already draw a complete, watertight version of it.

**Cache.** The cooker writes `.hex/cache/nanite/<blake3>.hmesh`, keyed by source bytes, options and `BUILDER_VERSION`. The same input always gives the same bytes, whatever the worker count: jobs may run in any order, but results are joined by index.

### 4.7 Streaming

```mermaid
sequenceDiagram
    participant GPU
    participant R as horizon-render
    participant W as Workers
    GPU->>GPU: cluster wants finer, child page absent: draw it coarse, append a request
    GPU-->>R: requests and stamps, mapped 2 to 3 frames later
    R->>R: sort by error, add missing ancestors, pick slots
    R->>W: read page n into a pooled 128 KiB block
    W->>W: read the range, check its SHA-256
    W-->>R: filled block
    R->>GPU: write_buffer(heap), then page_table[n] = first word of the slot
    Note over GPU: next frame the group refines
```

- **The coarsest level of a mesh is always in the heap, and most meshes share a page for it.** It takes 0.8 KB in half of the Bistro's meshes and 11 KB at most, so a page for each of the 780 would be 97.5 MB of which 0.7 are used. The level is cut out of its page, which `MeshAsset::coarsest` does, and gets a virtual page of its own behind those of the mesh. The page it was cut out of is loaded only when something finer is wanted. If the level is spread over several pages, those stay in the heap as they are.
- The page table says at which word of the heap a page starts, because a coarsest level may start anywhere in a slot.
- At most 32 pages (4 MiB) are uploaded a frame.
- The page table is written after the page in the same queue order, so a shader never sees a slot before its data.
- Eviction takes the page with the oldest stamp that has no resident dependants. Before a slot is reused, the table entry is cleared and one frame passes.
- Reads go through `trait PageSource`, with implementations over a file, a `PackReader` range and HTTP ranges on the web.
- A page whose hash is wrong is dropped and logged once. The mesh stays at the coarser level and the game keeps running.

### 4.8 Cooker API

```rust
/// horizon-mesh3d: what every importer and shape makes, and all the cooker takes.
pub struct TriMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub colors: Option<Vec<[u8; 4]>>,
    pub indices: Vec<[u32; 3]>,
    /// One slot a triangle, an index into `slots`.
    pub triangle_slots: Vec<u8>,
    pub slots: Vec<MaterialSlot>,
}

/// horizon-nanite
pub struct CookOptions { pub collision_error: f32, pub sdf_resolution: u8, pub min_grid_step: f32 }   // sdf_resolution: unused, section 7.9

/// Runs `count` independent jobs. `WorkScheduler` implements it, and so does a plain loop for wasm and tests.
pub trait Jobs: Sync { fn run(&self, count: usize, job: &(dyn Fn(usize) + Sync)); }

pub fn cook(mesh: &TriMesh, options: &CookOptions, jobs: &dyn Jobs) -> Result<NaniteMesh, CookError>;

impl NaniteMesh {
    pub fn write(&self, out: &mut impl Write) -> io::Result<()>;
    pub fn read(bytes: &[u8]) -> Result<Self, HMeshError>;
    /// The reference cut the GPU's answer is tested against.
    pub fn cut(&self, camera: Vec3, lod_scale: f32, resident: &dyn Fn(u32) -> bool) -> Vec<u32>;
}

pub trait PageSource: Send + Sync {
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()>;
}
```

### 4.9 Things that move

| Kind | Version 1 | Later |
|---|---|---|
| Rigid entity | Instance transforms, current and previous | |
| Articulated (mannequin, doors, machines) | One instance a part | |
| Skinned | No. The importer imports the bind pose and says so | Bone palette in `geometry`, spheres grown by the largest bone motion of the clip, cone test off |
| Vertex sway (foliage) | No | The same hook with a fixed maximum offset |

Neither later step needs a second mesh path. Both change how `position()` ends and how far bounds are grown.

---

## 5. Culling and raster

### 5.1 Projection and LOD scale

Infinite reverse-Z, so depth is `near / distance`: 1.0 at the near plane and 0.0 at infinity. Depth clears to 0.0 and compares `Greater`.

```text
        | f/aspect  0   0    0   |
P  =    |    0      f   0    0   |        f = cot(fov_y / 2)
        |    0      0   0   near |        glam: Mat4::perspective_infinite_reverse_rh
        |    0      0  -1    0   |

lod_scale = 0.5 · height · f / threshold_px          threshold_px = 1.0 by default
refine    ⟺  error · scale · lod_scale > max(|centre - camera| - radius · scale, near)
```

All shader positions are camera-relative. The camera's position is subtracted right after the instance transform, so precision follows the camera and not the world origin.

### 5.2 Culling

```wgsl
struct CullParams {                   // 16 bytes, dynamic offset, written once when the pipeline is made
    pass_index: u32, src_region: u32, src_count: u32, dst_count: u32,
}
struct GpuDispatchArgs { x: atomic<u32>, y: u32, z: u32, pad: u32 }

@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var hzb: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: CullParams;
@group(1) @binding(0) var<storage, read> instances: array<GpuInstance>;
@group(1) @binding(1) var<storage, read> meshes: array<GpuMesh>;
@group(1) @binding(2) var<storage, read> bvh_nodes: array<GpuBvhNode>;
@group(1) @binding(3) var<storage, read> headers: array<GpuClusterHeader>;
@group(1) @binding(4) var<storage, read_write> page_table: array<atomic<u32>>;  // slots, then stamps
@group(2) @binding(0) var<storage, read_write> work_queue: array<GpuWorkItem>;  // four regions
@group(2) @binding(1) var<storage, read_write> cluster_queue: array<GpuWorkItem>;  // one region a pass
@group(2) @binding(2) var<storage, read_write> counters: array<atomic<u32>, 64>;
@group(2) @binding(3) var<storage, read_write> next_args: array<GpuDispatchArgs, 32>;
@group(2) @binding(4) var<storage, read_write> visible_clusters: array<GpuVisibleCluster>;
@group(2) @binding(5) var<storage, read_write> raster_list: array<u32>;         // one region a bin
@group(2) @binding(6) var<storage, read_write> requests: array<vec2<u32>>;

const REGION_SEEDS = 2u; const REGION_OCCLUDED = 3u;

/// The one LOD predicate. Parents and children of a group call it with bit-identical inputs.
fn refine(sphere: vec4<f32>, error: f32, instance: u32) -> bool {
    let scale = instances[instance].max_scale;
    if (view.flags & VIEW_ORTHO) != 0u { return error * scale * view.lod_scale > 1.0; }
    let center = to_world(instances[instance].world, sphere.xyz) - view.camera_pos;
    let nearest = max(length(center) - sphere.w * scale, view.near);
    return error * scale * view.lod_scale > nearest;
}

fn in_frustum(center: vec3<f32>, extent: vec3<f32>) -> bool {
    for (var i = 0u; i < 5u; i++) {
        let plane = view.planes[i];
        if dot(plane.xyz, center) + plane.w < -dot(abs(plane.xyz), extent) { return false; }
    }
    return true;
}

struct ScreenBox { lo: vec2<f32>, hi: vec2<f32>, nearest: f32, crosses_near: bool }

fn project_box(center: vec3<f32>, extent: vec3<f32>, view_proj: mat4x4<f32>) -> ScreenBox {
    var out = ScreenBox(vec2<f32>(1e9), vec2<f32>(-1e9), 0.0, false);
    for (var i = 0u; i < 8u; i++) {
        let corner = vec3<f32>(vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u)) * 2.0 - 1.0;
        let clip = view_proj * vec4<f32>(center + extent * corner, 1.0);
        if clip.w <= view.near { out.crosses_near = true; return out; }
        let ndc = clip.xyz / clip.w;
        let px = (ndc.xy * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        out.lo = min(out.lo, px);
        out.hi = max(out.hi, px);
        out.nearest = max(out.nearest, ndc.z);
    }
    return out;
}

/// Reverse-Z: the HZB keeps the FARTHEST (smallest) depth of each footprint.
fn occluded(box: ScreenBox) -> bool {
    if box.crosses_near || (view.flags & VIEW_NO_OCCLUSION) != 0u { return false; }
    let last = view.viewport.xy - 1.0;
    if any(box.hi < vec2<f32>(0.0)) || any(box.lo > last) { return false; }
    let lo = vec2<u32>(clamp(floor(box.lo) - 1.0, vec2<f32>(0.0), last));
    let hi = vec2<u32>(clamp(floor(box.hi) + 1.0, vec2<f32>(0.0), last));
    let span = max(max(hi.x - lo.x, hi.y - lo.y), 1u);
    let mip = min(firstLeadingBit(span), view.hzb_mips - 1u);
    let a = lo >> vec2<u32>(mip + 1u);
    let b = hi >> vec2<u32>(mip + 1u);
    if any(b - a > vec2<u32>(1u)) { return false; }
    let level = i32(mip);
    let far = min(
        min(textureLoad(hzb, a, level).x, textureLoad(hzb, vec2<u32>(b.x, a.y), level).x),
        min(textureLoad(hzb, vec2<u32>(a.x, b.y), level).x, textureLoad(hzb, b, level).x));
    return box.nearest < far;
}

/// Pass 0 asks where the box WAS against last frame's HZB, pass 1 where it IS against this frame's.
fn occlusion_box(instance: u32, center: vec3<f32>, extent: vec3<f32>) -> ScreenBox {
    if params.pass_index == 0u {
        let m = instances[instance].prev_world;
        return project_box(to_world(m, center) - view.prev_camera_pos, to_world_extent(m, extent), view.prev_view_proj);
    }
    let m = instances[instance].world;
    return project_box(to_world(m, center) - view.camera_pos, to_world_extent(m, extent), view.view_proj);
}
fn is_occluded(instance: u32, center: vec3<f32>, extent: vec3<f32>) -> bool {
    if params.pass_index == 0u && (view.flags & VIEW_HZB_VALID) == 0u { return false; }
    return occluded(occlusion_box(instance, center, extent));
}

fn push_node(region: u32, counter: u32, item: GpuWorkItem) -> u32 {
    let at = atomicAdd(&counters[counter], 1u);
    if at < QUEUE_CAP { work_queue[region * QUEUE_CAP + at] = item; } else { atomicOr(&counters[C_OVERFLOW], 1u); }
    return at;
}

@compute @workgroup_size(64)
fn cs_instance_cull(@builtin(global_invocation_id) id: vec3<u32>) {
    var instance = id.x;
    if params.pass_index == 0u {
        if instance >= view.instance_count { return; }
    } else {
        if id.x >= min(atomicLoad(&counters[C_OCCLUDED_INSTANCES]), QUEUE_CAP) { return; }
        instance = work_queue[REGION_OCCLUDED * QUEUE_CAP + id.x].instance;
    }
    if (instances[instance].flags & INSTANCE_VISIBLE) == 0u { return; }
    let mesh = meshes[instances[instance].mesh];
    let center = to_world(instances[instance].world, mesh.bounds_center) - view.camera_pos;
    if !in_frustum(center, to_world_extent(instances[instance].world, mesh.half_extent)) { return; }
    if is_occluded(instance, mesh.bounds_center, mesh.half_extent) {
        if params.pass_index == 0u { push_node(REGION_OCCLUDED, C_OCCLUDED_INSTANCES, GpuWorkItem(instance, 0u)); }
        return;
    }
    // Pass 0 seeds level 0 in region 0. Pass 1 adds to the nodes pass 0 left in the seed region.
    let at = push_node(params.src_region, params.src_count, GpuWorkItem(instance, 0u));
    if params.pass_index == 0u && at < QUEUE_CAP { atomicMax(&next_args[0].x, at / 8u + 1u); }
}

@compute @workgroup_size(64)          // 8 nodes a workgroup, one invocation a child
fn cs_node_cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = id.x >> 3u;
    if slot >= min(atomicLoad(&counters[params.src_count]), QUEUE_CAP) { return; }
    let item = work_queue[params.src_region * QUEUE_CAP + slot];
    let mesh = instances[item.instance].mesh;
    let node = bvh_nodes[meshes[mesh].bvh_base + item.index].children[id.x & 7u];
    if node.child == NONE || !refine(node.lod_sphere, node.max_parent_error, item.instance) { return; }
    let world = instances[item.instance].world;
    if !in_frustum(to_world(world, node.center) - view.camera_pos, to_world_extent(world, node.half_extent)) { return; }
    let hidden = is_occluded(item.instance, node.center, node.half_extent);
    if hidden && params.pass_index == 1u { return; }

    if (node.child >> 31u) == 0u {    // inner node
        let next = GpuWorkItem(item.instance, node.child);
        if hidden { push_node(REGION_SEEDS, C_NODES_P2, next); return; }
        let level = params.dst_count & 15u;
        let at = push_node(level & 1u, params.dst_count, next);
        if at < QUEUE_CAP { atomicMax(&next_args[params.dst_count].x, at / 8u + 1u); }
        return;
    }
    // Leaf: bits 0..26 first cluster of the group, bits 26..31 cluster count - 1.
    let target_pass = select(params.pass_index, 1u, hidden);
    let first = meshes[mesh].cluster_base + (node.child & 0x3ffffffu);
    let count = ((node.child >> 26u) & 31u) + 1u;
    let base = atomicAdd(&counters[C_CLUSTERS + target_pass], count);
    if base + count > CLUSTER_CAP { atomicOr(&counters[C_OVERFLOW], 2u); return; }
    for (var i = 0u; i < count; i++) {
        cluster_queue[target_pass * CLUSTER_CAP + base + i] = GpuWorkItem(item.instance, first + i);
    }
}

fn resident(page: u32) -> bool { return atomicLoad(&page_table[page]) != NONE; }
fn stamp(page: u32) -> bool { return atomicMax(&page_table[view.page_capacity + page], view.frame) < view.frame; }

@compute @workgroup_size(64)
fn cs_cluster_cull(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= min(atomicLoad(&counters[C_CLUSTERS + params.pass_index]), CLUSTER_CAP) { return; }
    let item = cluster_queue[params.pass_index * CLUSTER_CAP + id.x];
    let c = headers[item.index];

    // The cut: my parent group is refined, and the group I came from is not.
    if !refine(c.parent_sphere, c.parent_error, item.instance) || !resident(c.page) { return; }
    if c.child_page != NONE && refine(c.lod_sphere, c.self_error, item.instance) {
        let first_ask = stamp(c.child_page);
        if resident(c.child_page) { return; }
        if first_ask {
            let at = atomicAdd(&counters[C_REQUESTS], 1u);
            if at < REQUEST_CAP { requests[at] = vec2<u32>(c.child_page, bitcast<u32>(c.self_error)); }
        }
    }
    stamp(c.page);

    let flags = instances[item.instance].flags;
    let world = instances[item.instance].world;
    let center = to_world(world, c.cull_center) - view.camera_pos;
    if !in_frustum(center, to_world_extent(world, c.half_extent)) { return; }
    let masked = ((c.layout_bits >> 8u) & 1u) != 0u || (flags & INSTANCE_FORCE_MASKED) != 0u;
    if !masked && (flags & INSTANCE_NO_CONE) == 0u && (view.flags & VIEW_ORTHO) == 0u {
        let cone = unpack4x8snorm(c.cone);
        let axis = normalize(vec4<f32>(cone.xyz, 0.0) * world);
        let radius = c.cull_radius * instances[item.instance].max_scale;
        if cone.w < 1.0 && dot(center, axis) >= cone.w * length(center) + radius { return; }
    }
    if is_occluded(item.instance, c.cull_center, c.half_extent) {
        if params.pass_index == 0u {
            let at = atomicAdd(&counters[C_CLUSTERS + 1u], 1u);
            if at < CLUSTER_CAP { cluster_queue[CLUSTER_CAP + at] = item; } else { atomicOr(&counters[C_OVERFLOW], 2u); }
        }
        return;
    }
    let box = project_box(center, to_world_extent(world, c.half_extent), view.view_proj);
    var bin = select(BIN_OPAQUE, BIN_MASKED, masked);
    if !box.crosses_near {
        // No pixel centre inside the rectangle: nothing this cluster has can be sampled.
        if any(floor(box.lo - 0.5) == floor(box.hi - 0.5)) { return; }
        let size = box.hi - box.lo;
        if !masked && max(size.x, size.y) <= view.sw_max_px { bin = BIN_SOFTWARE; }
    }
    let visible = atomicAdd(&counters[C_VISIBLE], 1u);
    if visible >= VISIBLE_CAP { atomicOr(&counters[C_OVERFLOW], 4u); return; }
    visible_clusters[visible] = GpuVisibleCluster(item.instance, item.index);
    atomicAdd(&counters[C_TRIANGLES], (c.counts >> 8u) & 255u);
    let at = atomicAdd(&counters[C_RASTER + bin], 1u);
    raster_list[bin * VISIBLE_CAP + at] = visible;
}
```

**Traversal is a fixed number of indirect dispatches.** WGSL gives no forward-progress guarantee between workgroups, so a persistent queue that spins until it is empty may hang. Each level reads one region of `work_queue` and appends to the other. Two argument buffers alternate, because WebGPU does not allow one buffer to be both an indirect argument and writable storage in the same dispatch.

| Level *n* | Reads | Writes | Dispatch arguments from |
|---|---|---|---|
| Pass 1 | region `n & 1` | region `(n + 1) & 1` | `node_args[n & 1][n]` |
| Pass 2, level 0 | region 2, the seeds | region 1 | `node_args[0][16]` |
| Pass 2, level *n* | region `n & 1` | region `(n + 1) & 1` | `node_args[n & 1][16 + n]` |

Counters are cleared with `clear_buffer`. Argument buffers are restored by copying a 512-byte template of `(0, 1, 1, 0)`.

```wgsl
struct DispatchArgs { x: u32, y: u32, z: u32, pad: u32 }                                    // 16 bytes
struct DrawArgs { vertex_count: u32, instance_count: u32, first_vertex: u32, first_instance: u32 }  // 16 bytes
struct FrameArgs {                    // 128 bytes, INDIRECT | STORAGE
    clusters: array<DispatchArgs, 2>, // by pass
    occluded_instances: DispatchArgs,
    software: DispatchArgs,           // of the pass being recorded
    draws: array<DrawArgs, 4>,        // pass 1 opaque, pass 1 masked, pass 2 opaque, pass 2 masked
}
struct ArgsParams { step: u32, mesh_shaders: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<uniform> args_params: ArgsParams;
@group(0) @binding(1) var<storage, read_write> counters: array<u32, 64>;
@group(0) @binding(2) var<storage, read_write> frame_args: FrameArgs;
@group(0) @binding(3) var<storage, read_write> node_args_even: array<DispatchArgs, 32>;

fn groups(count: u32, cap: u32, size: u32) -> DispatchArgs {
    return DispatchArgs((min(count, cap) + size - 1u) / size, 1u, 1u, 0u);
}
/// Tier 1 reads the first three words as the task grid of `draw_mesh_tasks_indirect`, 32 clusters a group.
fn draw(bin: u32, first: u32) -> DrawArgs {
    let count = counters[C_RASTER + bin] - first;
    if args_params.mesh_shaders == 1u { return DrawArgs((count + 31u) / 32u, 1u, 1u, 0u); }
    return DrawArgs(MAX_TRIANGLES * 3u, count, 0u, 0u);
}
/// One group a cluster, in rows of 128: a single row could pass the limit of 65,535 groups.
fn rows(count: u32) -> DispatchArgs { return DispatchArgs(min(count, 128u), (count + 127u) / 128u, 1u, 0u); }

/// Steps: 0 after pass 1 nodes, 1 after pass 1 clusters, 2 after pass 2 instances, 3 after pass 2 nodes,
/// 4 after pass 2 clusters.
@compute @workgroup_size(1)
fn cs_make_args() {
    switch args_params.step {
        case 0u: { frame_args.clusters[0] = groups(counters[C_CLUSTERS], CLUSTER_CAP, 64u); }
        case 1u: {
            frame_args.draws[0] = draw(BIN_OPAQUE, 0u);
            frame_args.draws[1] = draw(BIN_MASKED, 0u);
            frame_args.software = rows(counters[C_RASTER + BIN_SOFTWARE]);
            for (var bin = 0u; bin < 3u; bin++) { counters[C_RASTER_P1 + bin] = counters[C_RASTER + bin]; }
            frame_args.occluded_instances = groups(counters[C_OCCLUDED_INSTANCES], QUEUE_CAP, 64u);
        }
        case 2u: { node_args_even[C_NODES_P2] = groups(counters[C_NODES_P2], QUEUE_CAP, 8u); }
        case 3u: { frame_args.clusters[1] = groups(counters[C_CLUSTERS + 1u], CLUSTER_CAP, 64u); }
        default: {
            frame_args.draws[2] = draw(BIN_OPAQUE, counters[C_RASTER_P1 + BIN_OPAQUE]);
            frame_args.draws[3] = draw(BIN_MASKED, counters[C_RASTER_P1 + BIN_MASKED]);
            frame_args.software = rows(counters[C_RASTER + BIN_SOFTWARE] - counters[C_RASTER_P1 + BIN_SOFTWARE]);
        }
    }
}
```

### 5.3 Two passes without popping

| | Pass 1 | Pass 2 |
|---|---|---|
| Question | Would this have been visible *last* frame? | Is it visible *now*? |
| Bounds use | Last transform, last camera | Current transform, current camera |
| HZB | Built at the end of last frame | Built from pass 1's depth |
| A "no" means | Ask again in pass 2 | Not drawn |

Pass 1 can be wrong in both directions, and neither shows. Something it draws needlessly costs time. Something it rejects goes to pass 2, where the test uses only depth that is already on screen. Occlusion is conservative there, so whatever pass 2 rejects is hidden in this very frame. Walking round a doorway corner, the newly visible room arrives through pass 2 in the same frame it is uncovered.

`GpuView::flags` drops `VIEW_HZB_VALID` on the first frame, after a resize and on a camera cut. Pass 1 then treats everything as visible.

### 5.4 HZB

```wgsl
@group(0) @binding(0) var scene_depth: texture_depth_2d;
@group(0) @binding(1) var previous_mip: texture_2d<f32>;
@group(0) @binding(2) var next_mip: texture_storage_2d<r32float, write>;

fn depth_or_neutral(at: vec2<u32>) -> f32 {      // 1.0 is nearest: it never lowers a min()
    if any(at >= textureDimensions(scene_depth)) { return 1.0; }
    return textureLoad(scene_depth, at, 0);
}
@compute @workgroup_size(8, 8)
fn cs_hzb_first(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = id.xy * 2u;
    let far = min(min(depth_or_neutral(p), depth_or_neutral(p + vec2<u32>(1u, 0u))),
                  min(depth_or_neutral(p + vec2<u32>(0u, 1u)), depth_or_neutral(p + vec2<u32>(1u, 1u))));
    textureStore(next_mip, id.xy, vec4<f32>(far, 0.0, 0.0, 0.0));
}
@compute @workgroup_size(8, 8)
fn cs_hzb_next(@builtin(global_invocation_id) id: vec3<u32>) {
    let last = textureDimensions(previous_mip) - 1u;
    let p = id.xy * 2u;
    let far = min(
        min(textureLoad(previous_mip, min(p, last), 0).x, textureLoad(previous_mip, min(p + vec2<u32>(1u, 0u), last), 0).x),
        min(textureLoad(previous_mip, min(p + vec2<u32>(0u, 1u), last), 0).x, textureLoad(previous_mip, min(p + vec2<u32>(1u, 1u), last), 0).x));
    textureStore(next_mip, id.xy, vec4<f32>(far, 0.0, 0.0, 0.0));
}
```

The base mip is half the screen, **rounded up to a power of two on each axis**, and what lies outside the screen holds 1.0, the nearest depth, which a `min` ignores. Pixel `p` then lands in texel `p >> (mip + 1)` at every level. Pyramids that halve odd sizes need extra rows and corner cases, and that is where most HZB bugs come from.

For a rectangle `span` pixels wide, `mip = firstLeadingBit(span)` always covers it with at most 2 × 2 texels, so four loads decide.

### 5.5 Hardware and software raster

`cs_cluster_cull` puts each visible cluster into one of three bins:

| Bin | Rule | Drawn by, tier 1 | Drawn by, tier 2 |
|---|---|---|---|
| Software | Opaque, in front of the near plane, and at most `sw_max_px` wide and high on screen | S64: one dispatch, one 64-bit `atomicMax` a pixel | S32, or nothing: `sw_max_px = 0` sends all to the hardware |
| Opaque | Everything else that is opaque | Task + mesh shaders | Vertex pulling, `draw_indirect` |
| Masked | Alpha-tested or two-sided | The same with no face culling | The same |

Both tiers read the same lists, decode the same words and write the same ids, so everything after raster doesn't know which one ran.

```wgsl
// nanite_geometry.wgsl: cluster decoding, shared by raster, software raster, shadow and resolve modules.
// `geometry_heap` holds both GlobalVertexPool and GlobalMeshletIndices as sub-ranges of 128 KiB page slots.
@group(1) @binding(0) var<storage, read> instances: array<GpuInstance>;
@group(1) @binding(1) var<storage, read> headers: array<GpuClusterHeader>;
@group(1) @binding(2) var<storage, read> page_slots: array<u32>;
@group(1) @binding(3) var<storage, read> geometry_heap: array<u32>;
@group(1) @binding(4) var<storage, read> visible_clusters: array<GpuVisibleCluster>;

const PREFIX_WORDS = 8u;   // grid_origin.xyz, grid_step, uv_min.xy, uv_extent.xy
struct Triangle { vertices: vec3<u32>, material_slot: u32 }

fn cluster_data(cluster: u32) -> u32 {
    return page_slots[headers[cluster].page] + headers[cluster].data_offset;
}
fn vertex_count(cluster: u32) -> u32 { return headers[cluster].counts & 255u; }
fn triangle_count(cluster: u32) -> u32 { return (headers[cluster].counts >> 8u) & 255u; }
fn attribute_words(cluster: u32) -> u32 { return headers[cluster].layout_bits & 255u; }
fn heap_vec4(at: u32) -> vec4<f32> {
    return bitcast<vec4<f32>>(vec4<u32>(geometry_heap[at], geometry_heap[at + 1u], geometry_heap[at + 2u], geometry_heap[at + 3u]));
}
/// 21 bits an axis on the mesh's own grid: a vertex decodes to the same bits in every cluster and LOD.
fn position(data: u32, vertex: u32) -> vec3<f32> {
    let grid = heap_vec4(data);
    let a = geometry_heap[data + PREFIX_WORDS + vertex * 2u];
    let b = geometry_heap[data + PREFIX_WORDS + vertex * 2u + 1u];
    let q = vec3<u32>(a & 0x1fffffu, (a >> 21u) | ((b & 0x3ffu) << 11u), (b >> 10u) & 0x1fffffu);
    return grid.xyz + vec3<f32>(q) * grid.w;
}
fn triangle(cluster: u32, data: u32, index: u32) -> Triangle {
    let words = vertex_count(cluster) * (2u + attribute_words(cluster));
    let t = geometry_heap[data + PREFIX_WORDS + words + index];
    return Triangle(vec3<u32>(t & 63u, (t >> 6u) & 63u, (t >> 12u) & 63u), (t >> 18u) & 255u);
}
fn normal_of(cluster: u32, data: u32, vertex: u32) -> vec3<f32> {
    let at = data + PREFIX_WORDS + vertex_count(cluster) * 2u + vertex * attribute_words(cluster);
    let e = unpack2x16snorm(geometry_heap[at]);
    var n = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
    let fold = max(-n.z, 0.0);
    n.x += select(fold, -fold, n.x >= 0.0);
    n.y += select(fold, -fold, n.y >= 0.0);
    return normalize(n);
}
fn uv_of(cluster: u32, data: u32, vertex: u32) -> vec2<f32> {
    let at = data + PREFIX_WORDS + vertex_count(cluster) * 2u + vertex * attribute_words(cluster) + 1u;
    let range = heap_vec4(data + 4u);
    return range.xy + unpack2x16unorm(geometry_heap[at]) * range.zw;
}
```

#### Tier 1: task and mesh shaders

A task workgroup takes 32 entries of the raster list and hands them to as many mesh workgroups. Each mesh workgroup draws one cluster: up to 64 vertices and 124 triangles, with a `flat` id a triangle and `cull_primitive`.

```wgsl
// Tier 1: a task workgroup takes 32 entries of the raster list, a mesh workgroup draws one cluster.
// 32 invocations was the fastest of 32, 64 and 128 on the RTX 3060.
// Bindings are those of nanite_raster.wgsl; `enable wgpu_mesh_shader;` goes in front of the common module.
const TASK_CLUSTERS = 32u;            // max(count, cap) / 32 = 16,384 task groups at most, under the 65,535 limit
struct TaskPayload { visible: array<u32, 32> }                       // 128 bytes
struct MeshVertex { @builtin(position) clip: vec4<f32> }
struct MeshTriangle {
    @builtin(triangle_indices) indices: vec3<u32>,
    @builtin(cull_primitive) cull: bool,
    @per_primitive @location(0) @interpolate(flat) ids: vec2<u32>,   // visible cluster + 1, triangle
}
struct MeshOutput {
    @builtin(vertices) vertices: array<MeshVertex, 64>,
    @builtin(primitives) triangles: array<MeshTriangle, 124>,
    @builtin(vertex_count) vertex_count: u32,
    @builtin(primitive_count) triangle_count: u32,
}
var<task_payload> payload: TaskPayload;
var<workgroup> mesh_output: MeshOutput;
var<workgroup> snapped: array<vec3<i32>, 64>;                        // 1/256 px, y down; z = 1 behind the near plane

@task @payload(payload) @workgroup_size(32)
fn ts_visibility(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>)
    -> @builtin(mesh_task_size) vec3<u32> {
    let local = id.x;                 // naga 31 declares SV_GroupIndex twice if the index builtin is used here
    let latched = counters[C_RASTER_P1 + raster.bin];
    let first = select(0u, latched, raster.second_pass == 1u) + group.x * TASK_CLUSTERS;
    let end = select(latched, counters[C_RASTER + raster.bin], raster.second_pass == 1u);
    if first + local < end { payload.visible[local] = raster_list[raster.bin * VISIBLE_CAP + first + local]; }
    return vec3<u32>(min(end - min(first, end), TASK_CLUSTERS), 1u, 1u);
}

fn edge(a: vec2<i32>, b: vec2<i32>, p: vec2<i32>) -> i32 { return (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x); }
/// Culls only what neither rasteriser would draw: the same snapped integers as `cs_software`.
/// Triangles over 64 px, or behind the near plane, are left to the hardware.
fn invisible(v: vec3<u32>) -> bool {
    let a = snapped[v.x]; let b = snapped[v.y]; let c = snapped[v.z];
    if (a.z | b.z | c.z) != 0 { return false; }
    let lo = min(a.xy, min(b.xy, c.xy)); let hi = max(a.xy, max(b.xy, c.xy));
    if any(hi - lo > vec2<i32>(16384)) { return false; }
    if any(((lo + 127) >> vec2<u32>(8u)) > ((hi - 128) >> vec2<u32>(8u))) { return true; }   // no pixel centre
    let area = edge(a.xy, c.xy, b.xy);                               // y points down, so two corners trade places
    return area == 0 || (area < 0 && raster.bin == BIN_OPAQUE);      // the masked bin is two-sided
}

@mesh(mesh_output) @payload(payload) @workgroup_size(32)
fn ms_visibility(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>) {
    let local = id.x;
    let visible = payload.visible[group.x];
    let item = visible_clusters[visible];
    let data = cluster_data(item.cluster);
    let vertices = vertex_count(item.cluster);
    let triangles = triangle_count(item.cluster);
    if local == 0u { mesh_output.vertex_count = vertices; mesh_output.triangle_count = triangles; }
    for (var index = local; index < vertices; index += 32u) {
        let world = to_world(instances[item.instance].world, position(data, index)) - view.camera_pos;
        let clip = view.view_proj * vec4<f32>(world, 1.0);
        mesh_output.vertices[index].clip = clip;
        let px = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        let near = clip.w < view.near || any(abs(px) > vec2<f32>(4000000.0));
        snapped[index] = select(vec3<i32>(vec2<i32>(round(px * 256.0)), 0), vec3<i32>(0, 0, 1), near);
    }
    workgroupBarrier();
    let mirrored = (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u;
    for (var index = local; index < triangles; index += 32u) {
        var v = triangle(item.cluster, data, index).vertices;
        if mirrored { v = v.xzy; }
        mesh_output.triangles[index].indices = v;
        mesh_output.triangles[index].cull = invisible(v);
        mesh_output.triangles[index].ids = vec2<u32>(visible + 1u, index);
    }
}

struct MeshFragment { @per_primitive @location(0) @interpolate(flat) ids: vec2<u32> }
@fragment
fn fs_visibility_mesh(in: MeshFragment) -> @location(0) vec2<u32> { return in.ids; }
```

- **Why the task stage is this thin.** Culling needs the HZB, both passes and the streaming requests, and it has already happened in compute. The task stage only turns a list into groups. It also keeps the draw legal: 524,288 clusters are 16,384 task groups, where one mesh group a cluster would break the limit of 65,535 groups a dimension.
- **Culling a triangle** uses the snapped integers of the compute rasteriser. A triangle is dropped only if it faces away or contains no pixel centre on the 1/256 px grid, so culling can never open a hole.
- The masked bin adds a UV to `MeshVertex` and interpolates it, as slot 2B's vertex version does.
- Limits used, against what wgpu reports on the RTX 3060: 32 invocations of 128, 64 vertices and 124 triangles of 256, a 128-byte payload of 16,384.

#### Tier 2: vertex pulling

```wgsl
@group(0) @binding(0) var<uniform> view: GpuView;
struct RasterParams { bin: u32, second_pass: u32, pad0: u32, pad1: u32 }
@group(0) @binding(1) var<uniform> raster: RasterParams;
@group(1) @binding(5) var<storage, read> raster_list: array<u32>;
@group(1) @binding(6) var<storage, read> counters: array<u32, 64>;

struct RasterOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat, first) cluster: u32,
    @location(1) @interpolate(flat, first) triangle: u32,
}

@vertex
fn vs_visibility(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> RasterOut {
    let first = select(0u, counters[C_RASTER_P1 + raster.bin], raster.second_pass == 1u);
    let visible = raster_list[raster.bin * VISIBLE_CAP + first + instance];
    let item = visible_clusters[visible];
    let index = vertex / 3u;
    // Past the cluster's last triangle: three identical vertices outside the clip volume.
    if index >= triangle_count(item.cluster) { return RasterOut(vec4<f32>(2.0, 2.0, 0.0, 1.0), 0u, 0u); }
    var corner = vertex % 3u;
    if (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u { corner = (3u - corner) % 3u; }
    let data = cluster_data(item.cluster);
    let local = position(data, triangle(item.cluster, data, index).vertices[corner]);
    let world = to_world(instances[item.instance].world, local) - view.camera_pos;
    return RasterOut(view.view_proj * vec4<f32>(world, 1.0), visible + 1u, index);
}

@fragment
fn fs_visibility(in: RasterOut) -> @location(0) vec2<u32> { return vec2<u32>(in.cluster, in.triangle); }
```

One `draw_indirect` a bin: 372 vertices, one instance for each visible cluster. `first_instance` stays 0, because anything else needs the optional `INDIRECT_FIRST_INSTANCE`. The masked bin's fragment shader (slot 2B) also interpolates UV, samples `base_color.a` and discards. It culls no faces and handles opaque clusters just as well, which is what `INSTANCE_FORCE_MASKED` relies on when an override swaps an opaque material for a masked one.

**Target formats:** `Rg32Uint` with `(visible cluster + 1, triangle)`, where 0 means sky, and `Depth32Float`. The compute path packs its payload as `(visible + 1) << 7 | triangle`: 20 bits of cluster and 7 of triangle, so 32 bits hold it with room to spare.

#### The 64-bit compute rasteriser

```wgsl
// The compute rasteriser. `plot` comes from one of the three modules below it.
struct RasterParams { bin: u32, second_pass: u32, phase: u32, pad: u32 }
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> raster: RasterParams;
@group(1) @binding(5) var<storage, read> raster_list: array<u32>;
@group(1) @binding(6) var<storage, read> counters: array<u32, 64>;

var<workgroup> corners: array<vec4<f32>, 64>;     // snapped x, y in 1/256 px; depth; unused
fn edge(a: vec2<i32>, b: vec2<i32>, p: vec2<i32>) -> i32 { return (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x); }
fn bias(a: vec2<i32>, b: vec2<i32>) -> i32 {      // top-left rule: clockwise on a y-down screen, area positive
    let d = b - a;
    return select(-1, 0, d.y < 0 || (d.y == 0 && d.x > 0));
}

@compute @workgroup_size(128)
fn cs_software(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let latched = counters[C_RASTER_P1 + BIN_SOFTWARE];
    let entry = select(0u, latched, raster.second_pass == 1u) + group.y * 128u + group.x;
    if entry >= select(latched, counters[C_RASTER + BIN_SOFTWARE], raster.second_pass == 1u) { return; }
    let visible = raster_list[BIN_SOFTWARE * VISIBLE_CAP + entry];
    let item = visible_clusters[visible];
    let data = cluster_data(item.cluster);
    if local < vertex_count(item.cluster) {
        let world = to_world(instances[item.instance].world, position(data, local)) - view.camera_pos;
        let clip = view.view_proj * vec4<f32>(world, 1.0);
        let px = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        corners[local] = vec4<f32>(round(px * 256.0), clip.z / clip.w, 0.0);
    }
    workgroupBarrier();
    if local >= triangle_count(item.cluster) { return; }
    var v = triangle(item.cluster, data, local).vertices;
    // Counter-clockwise faces have a negative `edge` area once y points down, so two corners trade places.
    if (instances[item.instance].flags & INSTANCE_MIRRORED) == 0u { v = v.xzy; }
    let pa = corners[v.x]; let pb = corners[v.y]; let pc = corners[v.z];
    let a = vec2<i32>(pa.xy); let b = vec2<i32>(pb.xy); let c = vec2<i32>(pc.xy);
    let area = edge(a, b, c);
    if area <= 0 { return; }
    let size = vec2<i32>(view.viewport.xy);
    let lo = max((min(a, min(b, c)) + 127) >> vec2<u32>(8u), vec2<i32>(0));      // first pixel centre inside
    let hi = min((max(a, max(b, c)) - 128) >> vec2<u32>(8u), size - 1);          // last one
    let bias_a = bias(b, c); let bias_b = bias(c, a); let bias_c = bias(a, b);
    let inverse_area = 1.0 / f32(area);
    for (var y = lo.y; y <= hi.y; y++) {
        for (var x = lo.x; x <= hi.x; x++) {
            let p = vec2<i32>(x, y) * 256 + 128;
            let wa = edge(b, c, p); let wb = edge(c, a, p); let wc = edge(a, b, p);
            if min(wa + bias_a, min(wb + bias_b, wc + bias_c)) < 0 { continue; }
            // NDC depth is linear in screen space, so it needs no perspective correction.
            let depth = (f32(wa) * pa.z + f32(wb) * pb.z + f32(wc) * pc.z) * inverse_area;
            plot(vec2<u32>(vec2<i32>(x, y)), depth, ((visible + 1u) << 7u) | local);
        }
    }
}
```

The primary `plot`, S64:

```wgsl
// S64: one dispatch and one 64-bit atomic a pixel. Depth is in the high half, so the nearest payload wins.
@group(2) @binding(0) var<storage, read_write> sw_pixels: array<atomic<u64>>;
fn plot(pixel: vec2<u32>, depth: f32, payload: u32) {
    let at = pixel.y * u32(view.viewport.x) + pixel.x;
    atomicMax(&sw_pixels[at], (u64(bitcast<u32>(depth)) << 32u) | u64(payload));
}
```

Reverse-Z depth is a positive float, and positive floats sort like their bits. The larger word is therefore the nearer surface, and its low half says which triangle that is. Depth and identity are written together, so no second pass and no race exist. S64 needs no clearing between the two occlusion passes either: what pass 1 wrote stays valid and pass 2 can only bring nearer values.

Clusters are dispatched in rows of 128. A single row would exceed 65,535 groups in a busy view, and wgpu then draws nothing.

The merge draws one full-screen triangle into the same targets, with the depth test on:

```wgsl
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<storage, read> sw_pixels: array<vec2<u32>>;   // the 64-bit words: payload, depth
struct MergeOut { @location(0) visibility: vec2<u32>, @builtin(frag_depth) depth: f32 }

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}
@fragment                                                          // depth compare Greater, depth write on
fn fs_merge(@builtin(position) at: vec4<f32>) -> MergeOut {
    let word = sw_pixels[u32(at.y) * u32(view.viewport.x) + u32(at.x)];
    if word.x == 0u { discard; }
    return MergeOut(vec2<u32>(word.x >> 7u, word.x & 127u), bitcast<f32>(word.y));
}
```

Two variants of `plot` cover other adapters:

```wgsl
// S64T: the same on an R64Uint texture, for adapters with 64-bit image atomics but no 64-bit buffer atomics.
@group(2) @binding(0) var sw_image: texture_storage_2d<r64uint, atomic>;
fn plot(pixel: vec2<u32>, depth: f32, payload: u32) {
    textureAtomicMax(sw_image, pixel, (u64(bitcast<u32>(depth)) << 32u) | u64(payload));
}
```

```wgsl
// S32: two dispatches over the same clusters. Phase 0 settles depth, phase 1 writes the payload where it won.
// The phase is a uniform, not an override: one compiled shader gives bit-equal depth in both phases.
@group(2) @binding(0) var<storage, read_write> sw_pixels: array<atomic<u32>>;   // depths, then payloads
fn plot(pixel: vec2<u32>, depth: f32, payload: u32) {
    let at = pixel.y * u32(view.viewport.x) + pixel.x;
    if raster.phase == 0u { atomicMax(&sw_pixels[at], bitcast<u32>(depth)); return; }
    let pixels = u32(view.viewport.x) * u32(view.viewport.y);
    if atomicLoad(&sw_pixels[at]) == bitcast<u32>(depth) { atomicMax(&sw_pixels[pixels + at], payload); }
}
```

S32 needs its buffer cleared **again before pass 2**. Without that, a payload left from pass 1 beats a nearer cluster with a smaller id. A trial run showed exactly this, in 16% of the pixels.

#### What each adapter gets

| Backend | Task + mesh | 64-bit atomics | Result |
|---|---|---|---|
| Vulkan 1.2+, desktop | `VK_EXT_mesh_shader` | `VK_KHR_shader_atomic_int64` for buffers, `VK_EXT_shader_image_atomic_int64` for textures | Tier 1 |
| DX12 with DXC, NVIDIA and AMD | Shader Model 6.5 | Shader Model 6.6, with 64-bit atomics on descriptor-heap **and** groupshared memory | Tier 1 |
| DX12 with DXC, Intel and Qualcomm | Shader Model 6.5 | wgpu refuses the buffer kind, because groupshared 64-bit atomics are missing. The texture kind needs only typed resources and may be there | Mesh shaders with S64T, else with `sw_max_px = 0` |
| DX12 without `dxcompiler.dll` | No | No | Tier 2 |
| Metal | In wgpu's list, but naga marks it unfinished | Partly | Tier 2 until someone proves it |
| WebGPU in a browser | No | No | Tier 2, hardware raster only |

The two columns are independent. `Caps3D` holds a flag for each, and any combination works.

#### Trial on the RTX 3060

The shaders above were run in a throwaway program against the workspace's prebuilt wgpu 31.0.1: 2560 × 1440, one 98-triangle cluster drawn many times at random, both occlusion passes, indirect arguments from `cs_make_args`. Medians of 24 runs in milliseconds, with naga's runtime checks on except in the 40 px row:

| Scene | Vertex pulling | Task + mesh | S64 | S32 |
|---|---:|---:|---:|---:|
| 3,000 large clusters, Vulkan | 1.49 | 1.49 | | |
| 100,000 clusters up to 24 px, Vulkan | 3.37 | 4.33 | **2.46** | 4.07 |
| 100,000 clusters up to 24 px, DX12 + DXC | 3.70 | 3.70 | **2.49** | 5.38 |
| 300,000 clusters up to 12 px, Vulkan | 9.69 | 11.45 | **3.36** | 6.53 |
| 60,000 clusters up to 40 px, Vulkan | **2.36** | 2.82 | 4.17 | |

- **Correct:** task + mesh gave the same id and the same depth bits as vertex pulling in every pixel, on both backends. S64 and S32 differed in 0.007% to 0.015% of the pixels, where two surfaces nearly touch.
- **S64 earns its place** below about 32 px. `sw_max_px` starts at 24 with S64 and at 0 with S32. Slot 2G measures both again on real meshes.
- **Mesh shaders are not faster here.** On this card they equal vertex pulling for large triangles and on DX12, and were 18% to 28% slower for small ones on Vulkan, where S64 takes over anyway. They stay the first path as decided, because they carry the triangle culling and need no fixed 372 vertices a cluster. Slot 5C compares both on the Citadel, and `Settings3D::hardware_raster` can force either.
- This was one card, one mesh and a synthetic scene. AMD, Intel and the masked bin have not been tried.

Edges use the top-left rule in integers on a 1/256 px grid. A test of random shared-edge meshes covered every pixel exactly once, including vertices placed exactly on pixel centres. Seams between the hardware and software bins depend on the driver using the same 8-bit snapping, which is what slot 2G's seam test is for.

### 5.6 The mesh-shader device: `unsafe`, and DXC

**Turning on mesh shaders.** `wgpu::ExperimentalFeatures::enabled()` is an `unsafe fn`. Its caller acknowledges that mesh shaders may still have bugs that lead to undefined behaviour. The workspace sets `unsafe_code = "forbid"`, and `forbid` cannot be lifted by an `#[allow]` further down. So slot 0C gives `horizon-graphics` its own lint table with `deny`, and one module may differ:

```toml
# crates/horizon-graphics/Cargo.toml, in place of `[lints] workspace = true`
[lints.rust]
unsafe_code = "deny"      # `forbid` everywhere else. experimental.rs and trusted.rs are the exceptions.
```

```rust
//! horizon-graphics/src/experimental.rs
#![allow(unsafe_code)]

/// Turns on wgpu's experimental features for a device. Only `request_3d` calls this, and only when the
/// adapter reports `EXPERIMENTAL_MESH_SHADER`.
pub(crate) fn token() -> wgpu::ExperimentalFeatures {
    // SAFETY: wgpu asks us to accept that this API may still have bugs. Our shaders go through naga's
    // validation, the checks for mesh shaders stay on, the backend validation layers run in the GPU tests, and
    // tier 2 needs none of it.
    unsafe { wgpu::ExperimentalFeatures::enabled() }
}
```

**Our own shaders without the counter in their loops.** wgpu puts a test in front of every access to a buffer or an array, and a counter into every loop, because it can't know whether the loop ends. `horizon_graphics::own_shader` in `src/trusted.rs` makes a module without the counters and keeps everything else.

Time of the raster in the forest, preset high, on the RTX 3060 at 2560x1440, in milliseconds:

| | Both | Without the counters | Without the tests | Without either |
|---|---|---|---|---|
| DX12 | 6.21 | 4.45 | 6.29 | 4.31 |
| Vulkan | 6.49 | 5.50 | 6.68 | 5.42 |

So the counters go, and the tests stay: without them there is little to win, and they keep a damaged mesh from reading what isn't its own. On the street, where the hardware draws most triangles, there is nothing to measure.

The shaders of lighting, of the shadow bits and of the light probes come here too. In the restaurant with its 122 lamps, in the evening on DX12 at 2560x1440, lighting took 14.65 ms with the counters and 12.96 and 12.90 ms without, and the other passes stayed as they were. Another program was on the card in these runs.

- Only shaders of the engine whose loops are known to end come here. Shaders written by users are made with `create_shader_module`. The test `every_loop_of_our_own_shaders_is_known_to_end` names the files that may call `own_shader` and every loop in their shaders, and fails for any other.
- A loop is known to end when it counts up by a fixed step to a number that has a limit of its own, whatever is in the buffers. There are five kinds: over the pixels between two corners that are cut to the view, over a number of things that is a constant, over the vertices or triangles of a cluster or the clusters of a leaf, whose counts have at most 8 bits, over the lights or volumes, whose number the renderer has cut to the room there is, and over the bits of a word. The last one takes a bit away in each round, and the test looks for that line.
- `HORIZON_SHADER_CHECKS=all` turns the counters on again. Debug builds always have them. The GPU tests run once with it and once without: with it an endless loop shows as a wrong picture instead of a lost device.

Meshes are checked besides, so that the tests in the shaders never have anything to do. `horizon_nanite::format::check_tables` looks at the tables of every mesh the renderer takes, from a file or not, and `page_is_sound` at every page that is read: its hash, and that its triangles name only vertices and materials that are there.

**Limits.** Every mesh limit is 0 in `Limits::default()`. `request_3d` copies `max_task_*` and `max_mesh_*` from the adapter, or no draw is allowed.

**naga.** wgpu's feature text says naga writes mesh shaders for Vulkan only. The HLSL writer of 31.0.1 does work on DX12, with one bug: a task shader that uses `local_invocation_index` declares `SV_GroupIndex` twice and doesn't compile. The module above uses `local_invocation_id.x` instead. The fallback for a later naga bug is tier 2. Handing over ready-made HLSL would need a second unsafe feature, `PASSTHROUGH_SHADERS`, and is not planned.

**DXC.** Mesh shaders and 64-bit atomics need Shader Model 6.5 and 6.6, and wgpu falls back to FXC when it finds no `dxcompiler.dll`.

- `horizon-graphics/vendor/dxc/x64/` holds `dxcompiler.dll` and its licence, from an official DirectXShaderCompiler release, 1.8.2502 or newer, with its SHA-256 beside it. It is about 14 MB.
- `dxc.rs` looks next to the program, then at `HORIZON_DXC`, then in `vendor/` for development builds. If the file is there, the instance is made with `Dx12Compiler::DynamicDxc { dxc_path }`. If not, `Auto` stays and the game runs in tier 2, with one line in the log.
- The path must be checked before the instance is made, because a wrong path costs the whole DX12 backend.
- `Publish Game…` copies the file beside the Windows player (slot 4E). The `static-dxc` cargo feature would avoid the file, but fetches a prebuilt library at build time and stops at Shader Model 6.7.
- Windows keeps its present choice of backend. Tier 1 works on both.

---

## 6. Materials

### 6.1 From a pixel back to a surface

```wgsl
struct GpuMaterial {                  // 128 bytes
    base_color: vec4<f32>,
    emissive: vec3<f32>, alpha_cutoff: f32,
    metallic: f32, roughness: f32, normal_scale: f32, occlusion: f32,
    clearcoat: f32, clearcoat_roughness: f32, uv_scale: vec2<f32>,
    base_color_map: u32, normal_map: u32, orm_map: u32, emissive_map: u32,
    shader_class: u32, flags: u32, opacity: f32, ior: f32,
    grid_major: u32, grid_minor: u32, grid_major_m: f32, grid_minor_m: f32,
    reserved: vec4<f32>,
}
struct Lambda { value: vec3<f32>, ddx: vec3<f32>, ddy: vec3<f32> }

/// Perspective-correct barycentrics and their analytic screen derivatives (a pixel right, a pixel down).
/// Works on homogeneous coordinates: no division by w, so a triangle through the near plane is fine.
fn barycentrics(c0: vec4<f32>, c1: vec4<f32>, c2: vec4<f32>, ndc: vec2<f32>, pixel: vec2<f32>) -> Lambda {
    let e0 = cross(c1.xyw, c2.xyw);
    let e1 = cross(c2.xyw, c0.xyw);
    let e2 = cross(c0.xyw, c1.xyw);
    let p = vec3<f32>(ndc, 1.0);
    let w = vec3<f32>(dot(e0, p), dot(e1, p), dot(e2, p));
    let inverse = 1.0 / (w.x + w.y + w.z);
    let lambda = w * inverse;
    let dx = vec3<f32>(e0.x, e1.x, e2.x) * (2.0 * pixel.x);
    let dy = vec3<f32>(e0.y, e1.y, e2.y) * (-2.0 * pixel.y);
    return Lambda(lambda, (dx - lambda * (dx.x + dx.y + dx.z)) * inverse, (dy - lambda * (dy.x + dy.y + dy.z)) * inverse);
}

struct Surface {
    position: vec3<f32>, normal: vec3<f32>, face: vec3<f32>, tangent: vec3<f32>, bitangent: vec3<f32>,
    uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>, position_dx: vec3<f32>, position_dy: vec3<f32>,
    motion: vec2<f32>, material_slot: u32, instance: u32, cluster: u32,
}

/// `position` is camera-relative.
fn surface_at(visibility: vec2<u32>, pixel: vec2<u32>) -> Surface {
    let item = visible_clusters[visibility.x - 1u];
    let instance = instances[item.instance];
    let data = cluster_data(item.cluster);
    let t = triangle(item.cluster, data, visibility.y);
    let v = t.vertices;
    let l0 = position(data, v.x); let l1 = position(data, v.y); let l2 = position(data, v.z);
    let p0 = to_world(instance.world, l0) - view.camera_pos;
    let p1 = to_world(instance.world, l1) - view.camera_pos;
    let p2 = to_world(instance.world, l2) - view.camera_pos;
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let l = barycentrics(view.view_proj * vec4<f32>(p0, 1.0), view.view_proj * vec4<f32>(p1, 1.0),
        view.view_proj * vec4<f32>(p2, 1.0), ndc, view.viewport.zw);

    var s: Surface;
    let positions = mat3x3<f32>(p0, p1, p2);
    s.position = positions * l.value;
    s.position_dx = positions * l.ddx;
    s.position_dy = positions * l.ddy;
    let uvs = mat3x2<f32>(uv_of(item.cluster, data, v.x), uv_of(item.cluster, data, v.y), uv_of(item.cluster, data, v.z));
    s.uv = uvs * l.value;
    s.uv_dx = uvs * l.ddx;
    s.uv_dy = uvs * l.ddy;

    let mirrored = select(1.0, -1.0, (instance.flags & INSTANCE_MIRRORED) != 0u);
    s.face = normalize(cross(p1 - p0, p2 - p0)) * mirrored;
    let n = mat3x3<f32>(normal_of(item.cluster, data, v.x), normal_of(item.cluster, data, v.y),
        normal_of(item.cluster, data, v.z)) * l.value;
    // Cofactors give the inverse transpose: right for any non-uniform scale, with no second matrix stored.
    let r = instance.world;
    let cofactors = mat3x3<f32>(cross(r[1].xyz, r[2].xyz), cross(r[2].xyz, r[0].xyz), cross(r[0].xyz, r[1].xyz));
    s.normal = normalize((n * cofactors) * mirrored);
    // Tangent frame from the triangle's own UV gradient, made square with the shading normal.
    let e1 = p1 - p0; let e2 = p2 - p0;
    let d1 = uvs[1] - uvs[0]; let d2 = uvs[2] - uvs[0];
    let handed = select(-1.0, 1.0, d1.x * d2.y - d2.x * d1.y >= 0.0);
    let along_u = (e1 * d2.y - e2 * d1.y) * handed;
    let flat_u = along_u - s.normal * dot(s.normal, along_u);
    s.tangent = flat_u / max(length(flat_u), 1e-20);
    s.bitangent = cross(s.normal, s.tangent) * handed;

    let before = to_world(instance.prev_world, mat3x3<f32>(l0, l1, l2) * l.value) - view.prev_camera_pos;
    let clip = view.prev_view_proj * vec4<f32>(before, 1.0);
    // Jitter comes off both ends, so a still camera over a still world has no motion.
    s.motion = ((ndc - view.jitter.xy) - (clip.xy / clip.w - view.jitter.zw)) * vec2<f32>(0.5, -0.5);
    s.material_slot = t.material_slot;
    s.instance = item.instance;
    s.cluster = item.cluster;
    return s;
}
```

The derivatives come from algebra on the triangle and involve no neighbouring pixels, so `textureSampleGrad` gets the right mip even at a silhouette. Compared with central differences on 20,000 random triangles, 2,881 of them passing through the camera plane, the largest relative difference was 4·10⁻⁶.

### 6.2 Classify, then shade by class

```wgsl
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(2) @binding(0) var<storage, read> materials: array<GpuMaterial>;
@group(2) @binding(1) var<storage, read> instance_materials: array<u32>;
@group(2) @binding(2) var<storage, read_write> class_tiles: array<atomic<u32>>;   // 16 dispatch args, then tiles
const CLASSES = 16u;
const TILE_CAP = 129600u;             // 3840 x 2160 in 8 x 8 tiles; the pass is split beyond that
var<workgroup> tile_classes: atomic<u32>;

@compute @workgroup_size(8, 8)
fn cs_classify(@builtin(workgroup_id) tile: vec3<u32>, @builtin(global_invocation_id) id: vec3<u32>,
               @builtin(local_invocation_index) local: u32) {
    if all(id.xy < textureDimensions(visibility)) {
        let v = textureLoad(visibility, id.xy, 0).xy;
        if v.x != 0u {
            let item = visible_clusters[v.x - 1u];
            let slot = triangle(item.cluster, cluster_data(item.cluster), v.y).material_slot;
            let material = instance_materials[instances[item.instance].material_base + slot];
            atomicOr(&tile_classes, 1u << (materials[material].shader_class & 15u));
        }
    }
    workgroupBarrier();
    if local < CLASSES && ((atomicLoad(&tile_classes) >> local) & 1u) != 0u {
        let at = atomicAdd(&class_tiles[local * 4u], 1u);
        atomicStore(&class_tiles[64u + local * TILE_CAP + at], tile.x | (tile.y << 16u));
    }
}
```

`class_tiles` starts with 16 dispatch arguments, reset to `(0, 1, 1, 0)` by a copy each frame. Tile lists follow, one a class. Each `cs_shade_<class>` runs over its own list and skips pixels of other classes.

| Class | Name | Shades |
|---:|---|---|
| 0 | `Standard` | Textured metallic-roughness PBR with normal, ORM and emissive maps |
| 1 | `Prototype` | The world-aligned grid of section 6.4 |
| 2 | `Clearcoat` | Standard and a second specular lobe |
| 3 | `Unlit` | Base colour and emissive |
| 4 | `Glass` | Written by the glass pass (section 7.8) |
| 5..8 | `Foliage`, `Ground`, hair, plain tiles | Plants, terrain layers, strands of hair, standard surfaces without anything special |
| 9..14 | Kernels | One shader in six forms: any of relief, detail or weave, and a layer on top |
| 15 | Reserved | |

What a kernel shades has its response in the G-buffer beside its list: standard, clearcoat, unlit, or one of fabric (9), skin (10) and brushed metal (11), which are lit in a draw of their own. Kernels are compiled when a material first needs them.

A tile with one material costs one dispatch of 64 invocations. Adding a hundredth `Standard` material costs nothing, because materials are data and classes are pipelines.

### 6.3 Textures without bindless

Bindless arrays (`TEXTURE_BINDING_ARRAY` with non-uniform indexing) exist on DX12, Vulkan and Metal, but not in core WebGPU, so nothing uses them (section 7.9). There are **eight texture arrays**: four size classes (512, 1024, 2048, 4096), each once in sRGB and once linear. A handle is `present << 15 | class << 12 | layer`. The importer scales each map to the nearest class and makes mips.

- Storage is BC7 with `TEXTURE_COMPRESSION_BC`, ASTC with its own feature, and `Rgba8Unorm` otherwise.
- Arrays start at 16 layers and double. The copy happens at load time only.
- ORM follows glTF: occlusion in red, roughness in green, metallic in blue.
- Only `sample_map()` knows how a handle becomes a texture, so another way to find it would change nothing else.

A map may be given on its own or packed. `Material3D` accepts `orm` or separate `occlusion`, `roughness` and `metallic` maps, which the cooker packs.

### 6.4 The prototype material

```wgsl
/// A world-aligned metric grid. `p` is in metres, so no scale of the block can stretch it.
fn grid_line(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, spacing: f32, width_m: f32) -> f32 {
    let q = p / spacing;
    let footprint = max((abs(dx) + abs(dy)) / spacing, vec2<f32>(1e-6));
    let half_width = 0.5 * width_m / spacing;
    // The share of the pixel's footprint a line covers, fading to the line's average before the grid aliases.
    let from_line = abs(fract(q - 0.5) - 0.5);
    let cover = clamp((half_width + 0.5 * footprint - from_line) / footprint, vec2<f32>(0.0), vec2<f32>(1.0))
        * min(2.0 * half_width / footprint, vec2<f32>(1.0));
    let line = mix(cover, vec2<f32>(2.0 * half_width), smoothstep(vec2<f32>(0.5), vec2<f32>(1.0), footprint));
    return line.x + line.y - line.x * line.y;
}
struct Prototype { color: vec3<f32>, roughness: f32 }

fn prototype_surface(material: GpuMaterial, world: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, normal: vec3<f32>) -> Prototype {
    var w = pow(abs(normal), vec3<f32>(8.0));
    w /= w.x + w.y + w.z;
    let major = w.x * grid_line(world.zy, dx.zy, dy.zy, material.grid_major_m, 0.03)
        + w.y * grid_line(world.xz, dx.xz, dy.xz, material.grid_major_m, 0.03)
        + w.z * grid_line(world.xy, dx.xy, dy.xy, material.grid_major_m, 0.03);
    let minor = w.x * grid_line(world.zy, dx.zy, dy.zy, material.grid_minor_m, 0.01)
        + w.y * grid_line(world.xz, dx.xz, dy.xz, material.grid_minor_m, 0.01)
        + w.z * grid_line(world.xy, dx.xy, dy.xy, material.grid_minor_m, 0.01);
    let fine = unpack4x8unorm(material.grid_minor);
    let coarse = unpack4x8unorm(material.grid_major);
    var color = mix(material.base_color.rgb, fine.rgb, minor * fine.a);
    color = mix(color, coarse.rgb, major * coarse.a);
    // Slope accent: slopes of 20 to 45 degrees warm up, steeper ones go red.
    if (material.flags & 1u) != 0u && normal.y > 0.05 {
        let walkable = (1.0 - smoothstep(0.90, 0.94, normal.y)) * smoothstep(0.70, 0.72, normal.y);
        let steep = 1.0 - smoothstep(0.70, 0.72, normal.y);
        color = mix(color, vec3<f32>(0.95, 0.55, 0.10), 0.35 * walkable);
        color = mix(color, vec3<f32>(0.85, 0.08, 0.06), 0.35 * steep);
    }
    return Prototype(color, material.roughness);
}
```

The grid is a function of world position in metres. A wall scaled from 1 m to 25 m therefore gains squares and never stretches one. Lines fade to their average brightness before they become thinner than a pixel, so a corridor floor doesn't shimmer. Coordinate ticks (the metre number at every fifth major line) come from a 12-glyph strip in the linear texture array and are added by the same class.

| Preset | Base (linear RGB) | Major | Minor | Rough | Use |
|---|---|---|---|---:|---|
| `slate` | 0.10, 0.11, 0.13 | white, 55% | white, 14% | 0.85 | Floors |
| `putty` | 0.52, 0.49, 0.44 | black, 45% | black, 12% | 0.90 | Walls |
| `orange` | 0.85, 0.30, 0.04 | white, 60% | white, 18% | 0.70 | Traversable |
| `red` | 0.62, 0.03, 0.03 | white, 60% | white, 18% | 0.70 | Hazard |
| `blue` | 0.05, 0.20, 0.70 | white, 60% | white, 18% | 0.70 | Accent, objective |
| `glass` | 0.75, 0.88, 0.92 | white, 40% | none | 0.05 | Class 4, opacity 0.18 |

### 6.5 G-buffer

Baseline allows four storage textures a stage, so exactly four are written:

| Target | Format | Content |
|---|---|---|
| `gb_color` | `rgba8unorm` | Base colour, metallic. Stored as square roots, since the format is linear |
| `gb_normal` | `r32uint` | Shading normal, octahedral 16 + 16 |
| `gb_params` | `rgba8unorm` | Roughness, occlusion, clearcoat, class id |
| `hdr` | `rgba16float` | Emissive now, lighting later |

Motion is `r32uint` with two packed half floats, written by its own pass. Pixels with no geometry get the camera's motion.

### 6.6 Material component

```hidl
material Pavement: materials.stone {
    roughness: 0.8,
    tile_size: 2,                       // meters a repeat, from three sides; uv_scale tiles the UVs instead
    maps: { base_color: "…", normal: "…", occlusion: "…", roughness: "…", height: "…" },
    displacement: { depth: 0.03 },
    layer: { material: "materials/moss.material.hor", from: above, amount: 0.4 },
}
```

The groups are `maps`, `displacement`, `emission`, `coat`, `glass`, `detail`, `layer`, `fabric`, `sheer`, `skin`, `brushed` and `weather`. A material has one of the responses `fabric`, `skin` and `brushed` at most. `Material3D.material` names a file of kind `material`, and the fields written in the component go on top.

A mesh's slots have names from its source file. A `Material3D` on the entity replaces slot 0, and `slot: "Trim"` makes it replace that slot.

---

## 7. Lighting

### 7.1 Direct light

`GpuLight` holds up to 1,024 omni and spot lights. The froxel grid is 16 × 9 × 24, spaced logarithmically in depth from the near plane to 500 m, with a 1,024-bit mask a froxel (442 KB in all). Masks need no atomics, no allocator and no per-froxel light limit.

```wgsl
struct GpuLight {                     // 64 bytes
    position: vec3<f32>, range: f32,  // camera-relative
    color: vec3<f32>, kind: u32,      // linear, candela; 0 omni, 1 spot
    direction: vec3<f32>, cos_outer: f32,
    cos_inner: f32, source_radius: f32, shadow: u32, flags: u32,
}
struct GpuFroxelView {                // 96 bytes
    view: mat4x4<f32>,                // camera-relative world -> view, looking down -Z
    tan_half: vec2<f32>, z_near: f32, z_far: f32,
    dims: vec3<u32>, light_count: u32,
}
@group(0) @binding(0) var<uniform> froxel: GpuFroxelView;
@group(0) @binding(1) var<storage, read> lights: array<GpuLight>;
@group(0) @binding(2) var<storage, read_write> light_masks: array<u32>;   // 32 words (1024 lights) a froxel

fn slice_z(slice: f32) -> f32 { return froxel.z_near * pow(froxel.z_far / froxel.z_near, slice / f32(froxel.dims.z)); }

@compute @workgroup_size(32)          // a workgroup is a froxel, an invocation one word of 32 lights
fn cs_light_masks(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) word: u32) {
    let index = group.x;
    let cell = vec3<u32>(index % froxel.dims.x, (index / froxel.dims.x) % froxel.dims.y, index / (froxel.dims.x * froxel.dims.y));
    if cell.z >= froxel.dims.z { return; }
    let near = select(slice_z(f32(cell.z)), 0.0, cell.z == 0u);
    let far = slice_z(f32(cell.z + 1u));
    let lo = (vec2<f32>(cell.xy) / vec2<f32>(froxel.dims.xy) * 2.0 - 1.0) * froxel.tan_half;
    let hi = (vec2<f32>(cell.xy + 1u) / vec2<f32>(froxel.dims.xy) * 2.0 - 1.0) * froxel.tan_half;
    let box_lo = vec3<f32>(min(lo * near, lo * far), near);
    let box_hi = vec3<f32>(max(hi * near, hi * far), far);
    var mask = 0u;
    for (var bit = 0u; bit < 32u; bit++) {
        let i = word * 32u + bit;
        if i >= froxel.light_count { break; }
        let p = (froxel.view * vec4<f32>(lights[i].position, 1.0)).xyz * vec3<f32>(1.0, 1.0, -1.0);
        let d = p - clamp(p, box_lo, box_hi);
        if dot(d, d) <= lights[i].range * lights[i].range { mask |= 1u << bit; }
    }
    light_masks[index * 32u + word] = mask;
}
```

Shading is Cook-Torrance: GGX, height-correlated Smith visibility, Schlick Fresnel, Lambert diffuse, and multi-scatter energy compensation from a 32 × 32 table. Point lights use `1 / max(d², source_radius²)` with a smooth window that reaches zero at `range`. Intensities are candela for omni and spot, and lux for the sun.

### 7.2 Virtual shadow pages

```mermaid
flowchart LR
    A[Depth buffer] --> B["Mark pages<br/>one invocation a pixel"]
    B --> C{Resident and clean?}
    C -->|yes| G[Keep]
    C -->|no| D[Take a page from the pool]
    D --> E["Cull the DAG per shadow view<br/>same shaders, ortho or cube view"]
    E --> F["Expand to (cluster, page) pairs<br/>one indirect draw for all pages"]
    F --> G
    G --> H["Sample: page table, then atlas"]
```

| | Sun | Omni and spot |
|---|---|---|
| Shape | 10 clipmap levels, 4096² virtual texels each, 32 × 32 pages | Cube faces or one view, up to 1024², 8 × 8 pages |
| Level 0 | 8 m wide, 2 mm a texel. Each level doubles | Face size follows the light's size on screen |
| Error | `texel_m` as the ortho error scale, threshold 2 texels | Projected as for a camera |

- A **page** is 128 × 128 texels. The pool is one 4096 × 4096 `Depth32Float` atlas: 1,024 pages, 64 MiB.
- The page table has 10 × 1,024 entries for the sun and 16,384 for local lights.
- **Caching:** pages stay valid until something moves in them. The extraction lists last and current bounds of moved instances, and a compute pass marks the pages they cover as dirty. A still scene draws no shadow pages at all.
- **Drawing without per-page viewports:** the mesh shader (tier 2: the vertex shader) maps the cluster into its page's rectangle in the atlas, and the fragment shader discards what falls outside that rectangle. This needs neither clip distances nor multi-viewport.
- **Shadow views use no occlusion culling** in version 1. Frustum, error and page overlap do the work.
- **Filtering:** 16-tap rotated Poisson PCF with a penumbra from a blocker search, softened by `source_radius`. TAA settles the noise. Normal offset bias is 1.5 texels.
- When the pool is full, the farthest clipmap pages are drawn at the next coarser level. Shadows lose sharpness and are never missing.

### 7.3 Global illumination

Bounced light comes from **light probes**: points in a room that know how much light arrives there from every direction. Each one is drawn through the normal pipeline into six small cube faces. No ray is traced in a shader, and there are no distance fields. Slot 4G builds this, and nothing of it has been built or measured yet.

| `gi` setting | What runs | For |
|---|---|---|
| `off` | Constant ambient, the `ambient` colour of `Environment3D` | Editors, very old GPUs |
| `sky` | Sky irradiance in SH, with GTAO | Open exteriors, web |
| `light_probes` | Light probes inside their volumes, and `sky` everywhere else | Default |

**Volumes.** A designer places a `LightProbeVolume3D` over a room or a building. It holds a regular grid of probes, 1 m apart unless `spacing` says otherwise. Where volumes overlap, the higher `priority` wins, and at its edge a volume fades into what is outside it over `blend` metres. Without a volume, `light_probes` looks exactly like `sky`, with the same known weakness: the sky's light does not know about walls, so a closed room gets it too, dimmed only by GTAO, and needs lamps placed by hand.

**First step: prepared in advance.**

- `Bake light` in Hex, or `horizon-bake <scene>`, draws every probe of a volume and saves one asset beside the scene, `.hlight`. A game loads it and draws no probe itself.
- A face has 64 × 64 pixels, with sun, lamps, shadows and glowing surfaces, and without GTAO, reflections, fog, glass, TAA, bloom and exposure. Where nothing was drawn, the sky is seen.
- The first round has direct light only. Each further round draws the probes again with the result of the last one as their indirect light, which adds one bounce. Three rounds are the default.
- Only things that don't move are in the bake. Things that move receive light from the probes and give none back.
- The asset has a hash of everything that went into it. Hex says when the scene has changed since, and never bakes unasked.

**Second step, only after the first is proven:** a few faces a frame are drawn again while the game runs, so that moving lamps and doors change the light. Probes that see the change go first. The work has a fixed time budget, 1 ms a frame as a goal, and what does not fit waits.

**What a probe holds**

| Part | Format | Bytes a probe |
|---|---|---:|
| Irradiance by direction, 8 × 8 texels, octahedral with a border | `rgba16float` | 512 |
| Which of the 8 probes around it each eighth of a metre sees, 8 × 8 × 8 places in its cell at 1 m spacing | 8 bits a place | 512 |
| Its place, moved out of walls, and whether it is on | 16 bytes | 16 |

**Against leaks.** A wall of 10 cm lies between two probes that are 1 m apart, so the light of one must not reach the other's side:

1. A probe that sees the back of surfaces in more than a quarter of its directions stands inside something. The bake moves it by up to 0.45 of the spacing to a place in the open, or switches it off.
2. The faces keep their depth until the bake has asked, for each place in the grid's cells, which of the 8 probes around it see it. It compares distances, as a shadow map does. The answers are the visibility bits of the table above.
3. A pixel looks its bits up a little in front of its surface, along the normal, so that it asks on its own side of the wall. Probes whose bit is 0 don't count, whatever their distance.
4. If the bits prove too coarse, halve their spacing before anything else. A test on mean and variance of the distance alone is not enough here: with walls this thin, both sides of the wall lie within the spread of a texel's distances.

**In a frame.** `cs_light_probes` writes the indirect light of every pixel into the image that the lighting pass already reads. A pixel inside a volume takes it from the probes and **not** from the sky, so closed rooms go dark. GTAO still dims it. The sky's mirror image on smooth surfaces is dimmed by the same share, probe light over sky light, until a reflection probe covers the place, or a dark room would still mirror a bright sky. Volumetric fog asks the same probes.

**Goals, not measurements** (RTX 3060, 2560 × 1440):

| | Goal | Where the number comes from |
|---|---|---|
| Lookup | ≤ 0.5 ms a frame | Up to 8 filtered reads a pixel, and one for the bits |
| Memory | ≤ 32 MiB | About 1 KiB a probe, so 32,000 probes. The Bistro room takes about 1,100 at 1 m, a little over 1 MiB |
| Bake of the Bistro room | ≤ 60 s, three rounds | About 1,100 probes × 6 faces × 3 rounds = 20,000 faces, at an assumed 0.5 to 1 ms each, 10 to 20 s, with room for error |

### 7.4 Reflections

- **`ReflectionProbe3D`** captures six 256² faces with the cube capture that slot 4G builds (section 7.3), into a cube array of 16 probes (`rgba16float`, prefiltered by GGX over 6 mips). Lookup is parallax-corrected against the probe's box: intersect the reflected ray with the box, then aim from the probe's centre at the hit.
- Probes blend by distance to their box edge, and at most two touch a pixel. The remainder comes from the sky.
- A probe is re-captured when it is moved, when `refresh: always` is set, or by hand. One face is drawn a frame.
- Screen-space reflections come first for roughness under 0.4: 32 HZB steps, falling back to the probe, and where there is none to the sky.

### 7.5 Sky, atmosphere, fog

| Part | Data | Update |
|---|---|---|
| Transmittance | 256 × 64 `rgba16float` | When the atmosphere's parameters change |
| Multiple scattering | 32 × 32 | The same |
| Sky view | 192 × 108 | Every frame |
| Aerial perspective | 32 × 32 × 32 | Every frame |
| Volumetric fog | 160 × 90 × 64 froxels, two `rgba16float` volumes | Every frame, jittered, with history |

Fog takes height falloff and Henyey-Greenstein anisotropy, and samples the same light masks and shadow pages as surfaces do. Light shafts through a window need nothing extra. Inside a light probe volume its ambient light comes from the probes, so fog in a closed room is dark. Outside of volumes it comes from the sky.

### 7.6 Post chain

| Step | Notes |
|---|---|
| GTAO | Half resolution, 2 slices × 6 steps, bent normal, joint bilateral upsample. Applied to indirect light only |
| TAA | 8-sample Halton jitter, motion dilated to the nearest depth in 3 × 3, history clipped to the neighbourhood's variance in YCoCg |
| Bloom | 6 mips, 13-tap down, tent up, each size with 0.6 of the weight of the one below it. Threshold as in 2D, and at most 16 whites over it |
| Exposure | 64-bin luminance histogram in one storage buffer, 5% to 95% average, separate speeds for brighter and darker |
| Tone map | ACES or AgX through `tone_map_linear`, sharing its constants with the 2D version. Triangular dither to 10 bits |

`tone_map.rs` maps *display-referred* colour today: it applies a power of 2.2 on the way in. HDR radiance is already linear, so slot 0C adds `tone_map_linear` beside it. The existing function calls the new one after its power curve, and 2D images stay identical.

Upscaling uses the existing `FrameScaler`. 3D renders at `render_scale` and the layer goes through it like the 2D world does.

### 7.7 Joining the canvas

`Canvas::gpu_layer(layer: GpuLayer, rect: Rect)` is the single addition to 2D drawing. It draws a texture the renderer owns, in canvas order, with no blending.

```rust
/// horizon-graphics/src/gpu_layer.rs. A name for a texture that only the render thread holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GpuLayer(pub u32);

/// Filled by whoever renders the layers, read by the canvas renderer. A missing layer draws nothing.
#[derive(Default)]
pub struct GpuLayers { views: Vec<Option<wgpu::TextureView>> }
```

- **Game:** the 3D scene's `draw` puts a full-screen layer first on the world canvas. Sprites, `CanvasLayer` and UI follow as they always do.
- **Hex:** each 3D viewport is one layer in the pane's rectangle.
- **Order in `Presenter`:** `Render3D` encodes every view of `Frame::world3d`, then `Pipeline2D::render_frame` runs with the filled `GpuLayers`.
- The layer already holds display values. A 3D scene leaves the 2D pipeline's own tone map and bloom off, and Hex warns if both are on.

### 7.8 Glass

Glass goes through the same clusters. After opaque lighting, clusters of class `Glass` are rasterised into a second visibility buffer, tested against opaque depth. Each layer is resolved by the same `surface_at`, lit, and laid over the refracted HDR image. Baseline draws the two nearest layers. More layers would repeat the pass, and sorting is never needed.

### 7.9 Waiting for WebGPU

The user decided on 22 December 2026 that nothing traces the scene in a shader, and that what modern cards offer only through native extensions stays out of the plan until WebGPU supports it. Task and mesh shaders and 64-bit atomics stay, because the user approved them. Screen-space reflections stay too. The branch `wip/4a` holds the parked work on distance fields and traced probes (slot 4A), and it must not be continued without a new decision.

| Waits | Would replace |
|---|---|
| Ray traced bounced light | The light probes of section 7.3, at least where things move. Slots 4A and 5B, which traced distance fields in shaders, are out of the plan. `wip/4a` has the test rooms and the path tracer to check it against |
| Ray traced shadows | The filtering of the shadow pages, and perhaps the pages themselves (section 7.2). `wip/4a` has nothing for it |
| Ray traced reflections | Screen-space reflections, and probes on smooth surfaces (section 7.4). `wip/4a` has nothing for it |
| Upscalers and frame generation that need a vendor's extension or driver library: DLSS, MetalFX, and such versions of FSR and XeSS. A version that runs as an ordinary shader is not meant here. A study on the Mac compares those first, and the user decides | Nothing today. The existing `FrameScaler`, whose upscalers are ordinary shaders, and our own TAA need no extension and stay |
| Bindless texture arrays | The eight texture arrays of section 6.3, which stay. `Caps3D::bindless` only reports whether the card could |
| Variable rate shading | Nothing today. Shading runs in compute, one class at a time (section 6.2) |

---

## 8. Memory and settings

Memory at 2560 × 1440 in the default settings:

| Part | MiB |
|---|---:|
| Visibility and depth (8 + 4 B a pixel) | 42 |
| G-buffer, HDR, motion (12 + 8 + 4 B) | 84 |
| TAA history, two frames (16 B) | 56 |
| Software raster pixels (8 B) | 28 |
| HZB, 2048 × 1024 with mips | 11 |
| Bloom, AO, glass visibility (about 16 B) | 56 |
| Geometry heap | 128 |
| Instances, headers, BVH for 300,000 clusters | 46 |
| Queues and lists | 34 |
| Shadow atlas | 64 |
| Light probes, at most | 32 |
| Sky and fog volumes | 15 |
| Reflection probes, 16 × 6 × 256² with mips | 64 |
| **Total, without material textures** | **660** |

| Setting | Low | Default | High |
|---|---|---|---|
| `threshold_px` | 2.0 | 1.0 | 0.7 |
| Shadow pool | 2048² | 4096² | 8192 × 4096 |
| `gi` | `sky` | `light_probes` | `light_probes` |
| Render scale | 0.67 | 1.0 | 1.0 |
| Glass layers | 1 | 2 | 4 |
| `sw_max_px` | 24 with S64, else 0 | 24 with S64, else 0 | 24 with S64, else 0 |
| Geometry heap | 64 MiB | 128 MiB | Up to 2 GiB, enhanced tier |

### 8.1 Capability tiers

```rust
/// horizon-graphics/src/caps3d.rs: what a device can add. None of it is needed for a correct image.
#[derive(Clone, Copy, Debug, Default)]
pub struct Caps3D {
    pub timestamps: bool,           // TIMESTAMP_QUERY
    pub mesh_shaders: bool,         // EXPERIMENTAL_MESH_SHADER, with the limits section 5.5 uses
    pub int64_buffer: bool,         // SHADER_INT64 + SHADER_INT64_ATOMIC_MIN_MAX: S64
    pub int64_texture: bool,        // SHADER_INT64 + TEXTURE_INT64_ATOMIC: S64T
    pub subgroups: bool,            // SUBGROUP: faster classify and HZB
    pub bindless: bool,             // TEXTURE_BINDING_ARRAY + non-uniform indexing. Unused, see section 7.9
    pub bc: bool, pub astc: bool,
    pub max_binding: u64,           // clamped to 2 GiB
}

pub enum HardwareRaster { MeshShaders, VertexPulling }
pub enum SoftwareRaster { S64, S64Texture, S32, Off }

impl Caps3D {
    /// Tier 1 is `(MeshShaders, S64)`. Each half falls back on its own.
    pub fn raster(&self) -> (HardwareRaster, SoftwareRaster);
}
```

`GraphicsDevice::request` keeps today's behaviour and tests, and 2D programs never touch the experimental token. `request_3d` asks for the same limits, plus the features above *if the adapter has them*, plus larger `max_storage_buffer_binding_size` and `max_buffer_size`. If the richer request fails, `request_3d` tries once more with `Caps3D::default()`. GPU tests run every scene twice, with the caps found and with the default, and compare the two images.

`VALIDATION_INDIRECT_CALL` is on by default in wgpu and stays on. Its cost is measured in wave 5.

### 8.2 Public renderer API

```rust
/// Written by the simulation, read by the renderer. `Send + Sync`, no `Rc`, no references into the world.
#[derive(Default)]
pub struct RenderWorld3D {
    pub epoch: u64,
    pub views: Vec<View3D>,                  // usually one. Hex has one a pane
    pub instances: Vec<GpuInstance>,         // dense, stable index while an entity lives
    pub moved: Vec<Range<u32>>,              // merged ranges, the only part that is uploaded
    pub instance_materials: Vec<u32>,
    pub materials: Vec<GpuMaterial>,
    pub lights: Vec<GpuLight>,
    pub probes: Vec<ReflectionProbe>,
    pub environment: GpuEnvironment,
    pub meshes: Vec<(MeshHandle, Arc<dyn MeshAsset>)>,   // new since the last epoch
}

pub struct View3D {
    pub layer: GpuLayer, pub extent: [u32; 2],
    pub camera: Camera, pub previous: Camera, pub cut: bool,
    pub settings: Settings3D, pub debug: DebugView, pub freeze_culling: bool,
}

impl Render3D {
    pub fn new(device: &GraphicsDevice, caps: Caps3D, jobs: Arc<dyn PageJobs>) -> Self;
    pub fn prepare(&mut self, world: &RenderWorld3D);
    pub fn encode(&mut self, encoder: &mut wgpu::CommandEncoder, world: &RenderWorld3D, layers: &mut GpuLayers);
    /// Two or three frames old. Never waits for the GPU.
    pub fn stats(&self) -> &Stats3D;
    /// The entity under a pixel, from the visibility buffer. Answers a few frames later.
    pub fn pick(&mut self, view: usize, pixel: [u32; 2]) -> PickTicket;
}
```

**Interpolation.** The simulation ticks at 60 Hz. The extraction blends each entity's last and current pose with `Frame::interpolation`, as 2D does. `prev_world` is the pose of the last *rendered* frame, not the last tick, or motion vectors would be wrong at 120 FPS.

# Part II: supporting tooling

## 9. Scenes, components and scripts in 3D

### 9.1 Documents

`scene 3d` is already reserved in `DocumentV2::parse`. The plan accepts it and adds `prefab 3d`. The rest of the grammar is unchanged: entities, components as `Type name { field: value }`, `entity Name : prefabs.x`, dotted overrides and `remove`.

- `at`, `rotation` and `scale` take three numbers. `rotation` is `(pitch, yaw, roll)` in degrees.
- `Transform3D` is the entity's own pose, written as these three fields. It is not a component to add, just as `Transform2D` isn't today.
- `size` is not an entity field in 3D. Size belongs to a block or a collider.
- A 2D prefab in a 3D scene (or the reverse) is an error that names both files. `CanvasLayer` works in both.

A complete scene, using every component of this plan except the arm, which is in the prefab of section 12:

```text
scene 3d
settings {
  gravity: (0, -9.81, 0)
  tick_rate: 60
}

entity World {
  WorldEnvironment3D environment {
    sky: atmosphere
    sky_intensity: 1
    gi: light_probes
    gi_intensity: 1
    ambient: 0x202632
    fog_density: 0.012
    fog_height: 2
    fog_falloff: 0.25
    fog_anisotropy: 0.6
    exposure: auto
    tonemap: agx
    bloom: true
    bloom_intensity: 0.3
  }
}

entity Sun {
  rotation: (-38, 32, 0)
  DirectionalLight3D light {
    color: 0xfff1dc
    illuminance: 90000
    angular_size: 0.53deg
    cast_shadows: true
  }
}

entity Hall {
  entity Floor {
    at: (0, -0.1, 0)
    PrototypeBlock3D block { shape: box size: (24, 0.2, 16) material: "slate" }
  }
  entity SouthWall {
    at: (0, 2, 8)
    PrototypeBlock3D block {
      shape: doorway_wall
      size: (24, 4, 0.3)
      opening: (0, 0, 2.2, 3)
      material: "putty"
    }
  }
  entity Stairs {
    at: (-8, 0, -4)
    PrototypeBlock3D block { shape: linear_stairs size: (3, 2.4, 4.2) steps: 14 material: "orange" }
  }
  entity Lantern {
    at: (4, 3.2, 1)
    OmniLight3D light { color: 0xffb46b intensity: 900 range: 9 source_radius: 0.08 cast_shadows: true }
  }
  entity Spot {
    at: (-4, 3.6, 0)
    rotation: (-90, 0, 0)
    SpotLight3D light { color: 0xdfe9ff intensity: 2400 range: 12 inner_angle: 18deg outer_angle: 32deg }
  }
  entity Reflections {
    at: (0, 2, 0)
    ReflectionProbe3D probe { size: (24, 4, 16) blend: 1 refresh: once }
  }
  entity BouncedLight {
    at: (0, 2, 0)
    LightProbeVolume3D volume { size: (24, 4, 16) spacing: 1 blend: 0.5 baked: "scenes/citadel.hlight" }
  }
}

entity Statue {
  at: (0, 0, 14)
  rotation: (0, 180, 0)
  scale: (1.2, 1.2, 1.2)
  NaniteMesh3D mesh {
    asset: "assets/models/guardian.glb"
    cast_shadows: true
    lod_bias: 0
  }
  Material3D bronze {
    slot: "Armour"
    base_color: 0xb08050
    metallic: 1
    roughness: 0.35
    maps: { normal: "assets/textures/bronze_n.png" }
  }
  Collider3D hull { shape: mesh }
}

entity Crate {
  at: (3, 1, 2)
  PrototypeBlock3D block { shape: box size: (0.8, 0.8, 0.8) material: "blue" collide: false }
  RigidBody3D body { mass: 25 friction: 0.6 restitution: 0.1 }
  Collider3D hull { shape: box size: (0.8, 0.8, 0.8) }
}

entity Fountain {
  at: (0, 0.4, 26)
  AudioSource3D water {
    audio: "assets/audio/fountain.ogg"
    loop: true
    volume: 0.8
    min_distance: 2
    max_distance: 24
  }
}

entity Overview {
  at: (0, 14, 30)
  rotation: (-28, 0, 0)
  Camera3D camera { fov: 55deg near: 0.05 active: false }
}

entity Hero : prefabs.character_controller_3d {
  at: (0, 0.1, 4)
  controller.sprint_speed: 8
}

entity Hud {
  CanvasLayer layer { layout_path: "layouts/hud.layout.hor" order: 10 }
}
```

### 9.2 Components

Types are what the registry stores. "Choice" is a bare word from a fixed list. Registry names follow today's pattern, `Horizon.Rendering.Mesh3D`, with the short name as alias.

| Component | Fields (default) |
|---|---|
| `Mesh3D` | `asset: asset`, `cast_shadows: bool (true)`, `visible: bool (true)`, `lod_bias: float (0)` in powers of two, `tint: color` |
| `PrototypeBlock3D` | `shape: choice (box)`, `size: vec3 (1,1,1)`, `material: text ("putty")`, `collide: bool (true)`, `steps: int`, `sides: int (32)`, `thickness: float (0.3)`, `opening: vec4` (x, y, width, height), `angle: float`, `radius: float`, `csg: choice (none, subtract, union)` |
| `Material3D` | Section 6.6, plus `slot: text` |
| `DirectionalLight3D` | `color`, `illuminance: float (90000)` lux, `angular_size: float (0.53)` degrees, `cast_shadows: bool (true)` |
| `OmniLight3D` | `color`, `intensity: float (800)` candela, `range: float (10)`, `source_radius: float (0.05)`, `cast_shadows: bool (false)` |
| `SpotLight3D` | The same, plus `inner_angle: float (20)`, `outer_angle: float (35)` |
| `Environment3D` | `sky: choice (atmosphere, color, none)`, `sky_color`, `sky_intensity`, `ambient: color`, `gi: choice (off, sky, light_probes)`, `gi_intensity`, `fog_density`, `fog_height`, `fog_falloff`, `fog_anisotropy`, `fog_color`, `exposure: choice (auto, manual)`, `exposure_bias`, `tonemap: choice (none, aces, agx)`, `bloom: bool`, `bloom_intensity`, `bloom_threshold` |
| `ReflectionProbe3D` | `size: vec3`, `blend: float (1)`, `refresh: choice (once, always)`, `priority: int` |
| `LightProbeVolume3D` | `size: vec3 (10,4,10)`, `spacing: float (1)` metres, `blend: float (0.5)` metres, `priority: int`, `baked: asset` |
| `Camera3D` | `fov: float (70)` vertical degrees, `near: float (0.05)`, `active: bool`, `projection: choice (perspective, orthographic)`, `height: float (10)` for orthographic |
| `SpringArm3D` | `length: float (4)`, `radius: float (0.2)`, `layer: text`, `return_speed: float (8)` |
| `RigidBody3D` | `kind: choice (dynamic, kinematic)`, `mass: float (1)`, `velocity: vec3`, `angular_velocity: vec3`, `friction (0.5)`, `restitution (0)`, `linear_damping`, `angular_damping`, `gravity_scale (1)`, `lock_rotation: bool`, `continuous: bool (false)` |
| `CharacterBody3D` | `slope_limit: float (46)`, `step_height: float (0.35)`, `snap_distance: float (0.25)`, `skin: float (0.02)`, `push_force: float (40)`, `inherit_platform: bool (true)`, `velocity: vec3` |
| `Collider3D` | `shape: choice (box, sphere, capsule, cylinder, convex, mesh)`, `size: vec3`, `radius`, `height`, `offset: vec3`, `sensor: bool`, `enabled: bool`, `mask: list` of layers |
| `AudioSource3D` | As `AudioSource2D`, with 3D distance and a `cone_angle` |
| `AudioListener3D` | `active: bool (true)` |
| `CanvasLayer` | Unchanged |

A `Collider3D` with no `RigidBody3D` or `CharacterBody3D` beside it is static. `shape: mesh` uses the collision section of the sibling's `.hmesh` and is allowed on static and kinematic bodies only.

### 9.3 The 3D pose in the ECS

```rust
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform3D { pub position: Vec3, pub rotation: Quat, pub scale: Vec3 }     // 40 bytes

pub enum Spatial { None, D2(Transform2D), D3(Transform3D) }

/// World-space result. A parent's non-uniform scale can shear a rotated child, which only a matrix can hold.
pub enum Resolved { D2(Transform2D), D3(Affine3) }                                       // 48-byte matrix in 3D
```

- Interpolation blends the two last poses: linear for position and scale, shortest-arc `nlerp` for rotation.
- `Entity::transform()` keeps returning `Transform2D`, with the identity for a 3D entity as it does today for `None`. New methods: `transform3d()`, `transform3d_mut()`, `world_matrix()`.
- `Context.transform` stays 2D. A 3D component uses `Context::transform3d`. The dispatch rule that turns `None` into `D2` after a callback moved the pose must not touch `D3`.
- `match` sites that need a third arm: `horizon-scene/src/lib.rs` near lines 477, 484, 902, 1239, 1263 and 1462, `snapshot.rs` 342 and 658, `src/assets2d/serialize.rs` 144, `src/assets2d/authoring.rs` 78, `src/assets2d/documents.rs` 541, `src/engine/local_bridge/authoring.rs` 62, 136, 253 and 316, and `src/scene2d/pick.rs` 42. Line numbers are from 22 December and will drift.

### 9.4 Snapshots, time travel, replay

- Occupied byte **3** means a 3D pose: 40 bytes, little-endian, position, rotation xyzw, scale.
- The writer emits `FORMAT_VERSION` 2 only if the world has a 3D entity. A 2D world stays byte-identical to today's, and a test pins it to a recorded file.
- `Physics3D` is a resource with its own codec tag. Its state is the `rapier3d` sets through `serde`, plus the character states.
- Static collision meshes are **not** serialised. The codec stores their asset hash and gets the shape back from the shape registry. Without this, 128 time-travel entries would each hold every collision triangle.
- Renderer state, page residency, TAA history and `RenderWorld3D` are never part of a snapshot. After a jump in time the extraction sets `View3D::cut`, so TAA and the last HZB start afresh.
- Everything a script can read must be deterministic. Host maths keeps using `libm = "=0.2.16"`, and `rapier3d` is built with `enhanced-determinism`.

### 9.5 Script API

`me`, `nodes`, `scene`, `world`, `input`, `prefabs`, `spawn` and `destroy` stay as they are. In a 3D document, positions and velocities are `vec3`.

| Call | Gives | State |
|---|---|---|
| `me.transform.position`, `.scale` | `vec3` | New view. `me.position` and `me.pose.position` remain as short forms |
| `me.transform.rotation` | `vec3` of degrees, read and write | New |
| `me.transform.orientation` | `quat`, read and write | New |
| `me.transform.forward`, `.right`, `.up` | Unit `vec3`, read only | New |
| `me.body.velocity`, `.on_floor()`, `.on_wall()`, `.on_ceiling()` | Body state after the last step | 3D form of `BodyView` |
| `me.body.floor_normal`, `.platform_velocity`, `.leave_floor()` | Character extras | New |
| `me.body.apply_impulse(impulse, at?)` | Impulse on a dynamic body | New |
| `physics3d.raycast(from, direction, distance, layer?)` | `Hit3D { point, normal, distance, entity }` or `null` | New |
| `physics3d.sweep_capsule(from, direction, distance, radius, height, layer?)`, `.sweep_sphere(…)` | The same | New |
| `physics3d.overlap(at, radius, layer?)` | A list of entities | New |
| `length`, `distance`, `dot`, `cross`, `normalize` | Vector maths | HIDL intrinsics (section 9.7) |
| `quat.from_euler`, `quat.axis_angle`, `quat.look_at`, `quat.rotate_toward`, `slerp`, `rotate_vec3`, `q * q`, `q * v` | Rotations | HIDL intrinsics |
| `mat4.trs`, `transform_point`, `transform_vector`, `inverse`, `me.transform.matrix` | Matrices | HIDL intrinsics |
| `input.capture_mouse(on)` | Locks and hides the pointer | New. The window code already has it (`CursorGrabMode::Locked`) |
| `pipeline3d.*` | Below | New, made like `pipeline` |

Names follow HIDL's own style. The old 2D calls stay as they are.

Queries during `on fixed_tick` see the world as the last physics step left it, for every script alike. The order in which scripts run therefore can't change an answer.

```text
pipeline3d.gi = "light_probes";
pipeline3d.exposure_bias = 0.5;
pipeline3d.set_fog(0.02, 2.0, 0.25);
pipeline3d.set_bloom(true, 0.3, 1.0);
pipeline3d.set_preset("cinematic");          // performance, balanced, quality, cinematic
pipeline3d.debug_view = "clusters";           // the names of section 13.4
```

**Relative mouse input.** `TickInput` holds actions and must stay the only thing replay needs. The `InputBinder` therefore adds up `relative_motion` between ticks and hands it over as the axes `look_x` and `look_y`, in pixels. A gamepad stick feeds the same axes, scaled by time.

**Tooling.** All of these names live in the 3D world schema of section 9.8. `hidl check`, the editor and the game read the same table, so a script that checks clean finds every name at run time.

### 9.6 Order of a tick

```mermaid
sequenceDiagram
    participant H as GameplayHost
    participant S as Scripts
    participant P as Physics3D
    participant X as Extraction
    H->>S: input, timers, hits, on fixed_tick
    S-->>H: velocities, poses
    H->>P: write back changed poses and velocities
    P->>P: 1. kinematic platforms take their new pose
    P->>P: 2. rapier step (bodies, joints, contacts)
    P->>P: 3. character sweeps, by entity id
    P->>P: 4. spring arms
    P-->>H: poses, floor state, hits for next tick
    H->>X: per rendered frame: interpolate, fill RenderWorld3D
```

### 9.7 `quat` and `mat4` in HIDL

HIDL already keeps `vec2`, `vec3` and `vec4` typed in its MIR and unboxed in native code. `quat` and `mat4` join them as types of their own. Reusing `vec4` for rotations would let a script add two of them, or normalise a colour as if it were one.

| | `quat` | `mat4` |
|---|---|---|
| Lanes | `x, y, z, w`, `f32` | 16 `f32`, four columns |
| Made by | `quat(x, y, z, w)`, `quat.identity`, `quat.from_euler(degrees)`, `quat.axis_angle(axis, degrees)`, `quat.look_at(from, to, up?)` | `mat4(c0, c1, c2, c3)`, `mat4.identity`, `mat4.trs(at, orientation, scale)`, `mat4.perspective(fov, aspect, near)` |
| Operators | `q * q`, `q * v` (rotates a `vec3`), `==` | `m * m`, `m * vec4`, `==` |
| Functions | `slerp(a, b, t)`, `nlerp`, `rotate_vec3(q, v)`, `quat.rotate_toward(a, b, max_degrees)`, `inverse`, `normalize`, `dot`, `q.euler` | `transform_point(m, v)`, `transform_vector(m, v)`, `inverse`, `transpose` |
| Refused | `q + q`, `q * 2.0`, `vec4` where a `quat` is wanted | `m + m` |

`dot`, `cross`, `length`, `distance` and `normalize` also work on vectors of every width that makes sense.

**Exact meaning.** Scripts must replay to the last bit, so the arithmetic is part of the language:

- Lanes are `f32`. Sums run left to right, and nothing is ever fused into a multiply-add.
- `q * q` is `((a.w·b + a.x·b.wzyx·(+,-,+,-)) + a.y·b.zwxy·(+,+,-,-)) + a.z·b.yxwz·(-,+,+,-)`, lane by lane.
- `rotate_vec3(q, v)` is `t = 2·cross(q.xyz, v)`, then `(v + q.w·t) + cross(q.xyz, t)`.
- `slerp` takes the shorter way round and becomes `nlerp` when the dot product passes 0.9995.
- Sines and cosines come from the pinned `libm = "=0.2.16"` with soft floats, on every platform.
- `normalize` of a zero vector is zero, and of a zero `quat` is the identity. `quat.look_at` with equal points is the identity.
- A stored NaN is the canonical one, as for vectors today.

**From source to machine code:**

```mermaid
flowchart LR
    A["Source<br/>q * v"] --> B["Typed MIR<br/>Type::Quat, Op::Spatial(QuatRotate)"]
    B --> C["VM<br/>hidl-std spatial.rs, the reference"]
    B --> D["hidl-native<br/>F32X4 registers"]
    D --> E["JIT"]
    D --> F["AOT image"]
    C -.->|"same bits, tested"| D
```

| Layer | Change |
|---|---|
| MIR | `Type::{Quat, Mat4}`, `Element::{Quat, Mat4}`, `Op::Quat`, `Op::Mat4`, and one `Op::Spatial(SpatialOp)` for the functions. All are `PURE`, so the optimiser may fold, share and drop them |
| VM | `Value::Quat(Rc<[f32; 4]>)` and `Value::Mat4(Rc<[f32; 16]>)`. A `Value` stays 16 bytes, as it is with `Vec4` today |
| Native plan | `Ty::Quat` is one `F32X4` register, `Ty::Mat4` four. A `vec3` or `vec4` that meets one is packed at that point |
| Lowering | `shuffle`, `splat`, `fmul`, `fadd`, sign flips by `bxor`. Sums across lanes take the lanes out and add them in order. Trigonometry calls the same helpers `sin` uses |
| Calls | Compiled functions pass these values in vector registers (`CallConv::Tail`). At the border to the runtime and to the host they are lanes in memory: 2 words for a `quat`, 8 for a `mat4` |
| Codecs | New tags at the end of the portable, frozen, snapshot, checkpoint and recorder formats. Old data reads as before. The recorder writes version 2 |
| AOT | `ABI_VERSION` goes from 1 to 2, so images made earlier are refused and built again |
| WebAssembly | The VM runs, with the same results |

The riskiest line is the lowering, so it was tried with the workspace's prebuilt Cranelift 0.138: `q * q` through a `Tail` call with `F32X4` arguments came to 30 instructions and gave the same bits as the scalar reference for 2,000,000 random pairs.

In typed native code no operation of this section allocates. In the VM each result allocates one small `Rc`, as `vec4` does today.

### 9.8 The 3D world in the compiler and the editor

Today the names a script may use live in three places: a prelude list in `hidl-compiler/src/walk.rs`, the `BUILTINS` table of `hidl-services/src/analysis/world.rs`, and the host. They drift. Slot 1I replaces the first two with one table in `hidl-compiler/src/gameplay/schema/`, and a test in slot 2E holds the host to it.

```rust
/// hidl-compiler/src/gameplay/schema.rs: everything the engine puts into a script's scope.
pub struct EngineSchema {
    pub components: &'static [Component],     // NaniteMesh3D, CharacterBody3D, … fields, methods, events
    pub roots: &'static [Root],               // me, nodes, scene, world, input, physics3d, pipeline3d, …
    pub shapes: &'static [Shape],             // Hit3D, Transform3D
}
pub struct Member {
    pub name: &'static str, pub ty: &'static str, pub kind: MemberKind,
    pub writable: bool, pub doc: &'static str,
}
pub static D2: EngineSchema = …;              // today's table, unchanged in meaning
pub static D3: EngineSchema = …;              // section 9.2 and 9.5
```

**What a name means depends on the file it is about.** `for prefabs.character_controller_3d` leads to a document that begins with `prefab 3d`. The checker takes `D3` and the document's own tree:

| Expression | Type comes from |
|---|---|
| `me.transform.position`, `.rotation`, `.orientation`, `.forward` | `Transform3D` in the schema: `vec3`, `vec3`, `quat`, `vec3` |
| `me.body`, `me.hull`, `me.mesh` | The component instance of that name on the prefab's root, checked against `expects` |
| `nodes.Pivot.arm.length` | The entity `Pivot` in the prefab, its `SpringArm3D arm`, the field's type |
| `physics3d.raycast(…)`, `physics3d.sweep_capsule(…)` | The schema: `Hit3D?`, so using it without a `null` check is reported as it is for any optional |
| `pipeline3d.gi`, `pipeline3d.set_fog(…)` | The schema |

- A script with no `for` target, or with one that can't be found, gets the names of both tables and `dynamic` for its nodes, as today.
- An unknown member is an error with the nearest name as a suggestion. A write to a read-only member such as `.forward` is an error.
- In a 3D document `me.position` is a `vec3`. A 2D helper given a `vec3` is a type error rather than a surprise.
- `scene 3d`, `prefab 3d` and the components of section 9.2 are checked in `.hor` documents too: unknown fields, wrong types, unknown layers and tags.

**Two annotations:**

| Annotation | On | Checked | In the Inspector |
|---|---|---|---|
| `@color` | `vec3` or `vec4` parameters and component fields | The type | A colour picker, with alpha for `vec4` |
| `@asset("model")` | `text` parameters. Also `"texture"`, `"sound"`, `"prefab"`, `"material"` | The type, the kind, and that the default names a file in the project | An asset slot that accepts a drop |

The formatter and the grammar already accept any annotation, so `hidl-syntax` needs no change.

**Gate.** `hidl check` exits with 0 on the default controller, on `MannequinMotion.hor` and on the whole Citadel sample, in `typing: checked`, with nothing stubbed and no list of names to ignore.

---

## 10. Physics

### 10.1 The crate

```rust
// horizon-physics3d
pub struct Physics3D { /* rapier sets, shape registry, characters, scratch buffers */ }

impl Physics3D {
    pub fn sync(&mut self, world: &World);                       // adds, removes and moves what changed
    pub fn step(&mut self, dt: f32, gravity: Vec3);
    pub fn write_back(&self, world: &mut World);
    pub fn raycast(&self, from: Vec3, direction: Vec3, distance: f32, filter: Filter) -> Option<Hit3D>;
    pub fn spherecast(&self, from: Vec3, direction: Vec3, distance: f32, radius: f32, filter: Filter) -> Option<Hit3D>;
    pub fn overlap(&self, at: Vec3, radius: f32, filter: Filter, into: &mut Vec<EntityId>);
    pub fn encode(&self, out: &mut Vec<u8>);
    pub fn decode(&mut self, bytes: &[u8], shapes: &ShapeRegistry) -> Result<(), SnapshotError>;
}
```

- `rapier3d = "=0.36.1"` with `enhanced-determinism` and `serde-serialize`, without `simd8` (they exclude each other) and without `parallel`.
- rapier 0.36 uses `glam` 0.33 through `glamx`, and Horizon uses 0.34. Vectors cross the crate's border as arrays, and no rapier type appears in its public API.
- Broad-phase state used to be lost in snapshots ([rapier #910](https://github.com/dimforge/rapier/issues/910)). It was fixed in parry 0.26.1 and has been in rapier since 0.33. Slot 1F still proves it: save at tick 300, restore, run 600 ticks, and compare every byte with a run that never stopped.
- Bodies and colliders are inserted in entity-id order. Rapier's handles, and with them its results, depend on insertion order.

### 10.2 The character sweep

> Replaced: this runs on rapier's `KinematicCharacterController`. The steps below describe the behaviour to reach, not code to write.

A kinematic capsule. The script chooses a velocity and the sweep decides where that leads.

```text
step_character(c, dt):
  0. free the capsule from overlaps: up to 4 rounds along the deepest contact
  1. platform: if standing on a moving body and inherit_platform
         move by the platform's motion at the contact point, turn by its yaw, both through the sweep
  2. motion = velocity · dt. On a floor and not leaving it: lay the horizontal part along the floor plane
  3. up to 5 times, while motion is left:
         cast the capsule (shrunk by skin) along motion, move to the hit
         floor   (normal.y >= cos(slope_limit))  keep going along the plane
         ceiling (normal.y < -0.1)               drop upward velocity
         otherwise                               try a step, or slide along the wall
     step: cast up by step_height, then forward by max(radius/2, motion), then down
           accept if it lands on a floor more than 1 cm higher
     two walls at once: move along their crease. Three: stop
  4. snap: was on a floor and not leaving it: cast down snap_distance, take a floor if there is one
  5. steep ground under the feet: not on_floor, slide down it with gravity
  6. push dynamic bodies that were hit, with at most push_force · dt
  7. leaving the floor: add the platform's velocity to the character's, once
```

The step test is what lets a capsule climb the 17 cm risers of `linear_stairs` without the bounce of an invisible ramp. The camera pivot follows a smoothed height (a critically damped spring that settles in about 0.15 s), so steps don't shake the view.

### 10.3 Spring arm

After the characters, each `SpringArm3D` casts a sphere of `radius` from its pivot backwards. A hit pulls the camera in at once, and it moves back out at `return_speed`. A camera never waits inside a wall.

---

## 11. Prototype blocks and CSG

### 11.1 Shapes

```rust
// horizon-blockout3d
pub enum BlockShape {
    Box, Sphere { sides: u16 }, Cylinder { sides: u16 }, Capsule { sides: u16 }, Wedge,
    LinearStairs { steps: u16 }, CurvedStairs { steps: u16, angle: f32, inner_radius: f32 },
    Archway { thickness: f32, sides: u16 }, DoorwayWall { opening: Vec4 }, WindowWall { opening: Vec4 },
    HollowRoom { thickness: f32, openings: Vec<RoomOpening> }, Corridor { thickness: f32 },
    Pillar { sides: u16, base: f32, capital: f32 },
}
pub struct BlockSpec { pub shape: BlockShape, pub size: Vec3 }

impl BlockSpec {
    /// The mesh to cook and the instance scale that makes it this size.
    pub fn canonical(&self) -> (BlockKey, Vec3);
    pub fn mesh(&self) -> TriMesh;                  // closed, two-manifold, outward normals
    pub fn collider(&self) -> BlockCollider;        // primitives where one fits, else convex pieces
    pub fn distance(&self) -> BlockDistance;        // exact or bounded. Nothing reads it (section 7.9)
}
```

| Shape | Origin | Mesh depends on size? | Collider |
|---|---|---|---|
| Box, Wedge | Centre | No: one unit mesh, scaled by the instance | Box, convex |
| Sphere, Cylinder | Centre | No | Ball or convex, cylinder |
| Capsule | Centre | Yes, the caps must stay round | Capsule |
| LinearStairs, CurvedStairs | Bottom of the first step | Yes | One box or convex a step |
| DoorwayWall, WindowWall, Archway | Centre | Yes, thickness and opening are in metres | 3 to 4 boxes, convex pieces |
| HollowRoom, Corridor | Centre | Yes | One box a wall |
| Pillar | Bottom centre | Yes | Cylinder and boxes |

- A thousand boxes of different sizes share **one** mesh of one cluster. The grid material reads world position, so scaling never shows.
- Size-dependent shapes are cached by `BlockKey`, the parameters rounded to 1 mm. While a handle is dragged the block draws as its old mesh with a temporary scale, and the new mesh swaps in when its cook finishes. Cooking a block under 1,000 triangles has a budget of 2 ms.
- `HollowRoom` is one closed solid with inner and outer faces, so shadows see real wall thickness.
- `PrototypeBlock3D` with `collide: true` adds its own static collider. No second component is needed to stand on a floor.

### 11.2 Push and pull

A block shows one handle on each of its six faces. Dragging face `n` by `d`, snapped to 0.25, 0.5 or 1 m:

```text
size'     = size + |n| · d              (never below 0.05 m)
position' = position + rotation · (n · d / 2)
```

The opposite face stays exactly where it was. `Shift` moves both faces (symmetric) and `Alt` leaves a copy behind. Openings of doorway and window walls have four handles of their own. Drags write the scene document once, at release, so undo takes one step.

### 11.3 CSG

> Replaced: the boolean operation comes from a crate (rule 9 of section 15.2). The checks on its result, the preview and the bake stay.

Blocks with `csg: subtract` or `csg: union` act on their **parent** block, in document order.

- The operation runs on polygons in a BSP, on coordinates snapped to the 2⁻¹⁴ m grid, with exact 128-bit integer predicates for the side of a plane. Nothing depends on an epsilon.
- After it: weld, close T-junctions by inserting the vertices they lack, merge coplanar triangles, check that each edge has exactly two triangles.
- The result is one `TriMesh` and one crack-free DAG. A result that isn't closed is refused with a message that names the operand, and the last good mesh stays.
- While dragging, the operands are drawn as they are, with subtractive blocks as red glass. The bake runs in a worker on release.
- `Bake to mesh` writes a `.glb` and replaces the group with one `Mesh3D`, for handing over to an artist.

### 11.4 Seeds

`+ Add > Blockout` offers four starting points: `Room`, `Corridor with corner`, `Two floors with stairs`, `Courtyard`. They are plain prefabs of blocks.

---

## 12. The default character controller

### 12.1 The prefab

`prefabs/character_controller_3d.prefab.hor` ships inside Horizon's built-in assets, so it exists in every project without being copied.

```text
prefab 3d
entity Character {
  at: (0, 0, 0)
  tag: player
  layer: actors
  CharacterBody3D body {
    slope_limit: 46deg
    step_height: 0.35
    snap_distance: 0.25
    push_force: 40
    inherit_platform: true
  }
  Collider3D hull {
    shape: capsule
    radius: 0.35
    height: 1.8
    offset: (0, 0.9, 0)
  }
  CharacterController3D controller {
    camera_mode: third_person
    walk_speed: 4.5
    sprint_speed: 7.5
    jump_height: 1.2
  }
  entity Mannequin {
    entity Torso {
      at: (0, 1.1, 0)
      PrototypeBlock3D mesh { shape: capsule size: (0.44, 0.7, 0.28) material: "putty" }
    }
    entity Head {
      at: (0, 1.62, 0)
      PrototypeBlock3D mesh { shape: sphere size: (0.26, 0.3, 0.26) material: "putty" }
    }
    entity Visor {
      at: (0, 1.64, -0.11)
      PrototypeBlock3D mesh { shape: box size: (0.2, 0.07, 0.08) material: "blue" }
    }
    entity ArmLeft {
      at: (-0.3, 1.12, 0)
      PrototypeBlock3D mesh { shape: capsule size: (0.13, 0.66, 0.13) material: "orange" }
    }
    entity ArmRight {
      at: (0.3, 1.12, 0)
      PrototypeBlock3D mesh { shape: capsule size: (0.13, 0.66, 0.13) material: "orange" }
    }
    entity LegLeft {
      at: (-0.12, 0.42, 0)
      PrototypeBlock3D mesh { shape: capsule size: (0.17, 0.84, 0.17) material: "slate" }
    }
    entity LegRight {
      at: (0.12, 0.42, 0)
      PrototypeBlock3D mesh { shape: capsule size: (0.17, 0.84, 0.17) material: "slate" }
    }
  }
  entity Pivot {
    at: (0, 1.65, 0)
    SpringArm3D arm {
      length: 4
      radius: 0.2
      layer: "camera_blockers"
      return_speed: 8
    }
    entity Eye {
      Camera3D camera {
        fov: 70deg
        near: 0.05
        active: true
      }
      AudioListener3D ears { }
    }
  }
}
```

The mannequin is seven prototype blocks. Each is a Nanite instance, and a small `MannequinMotion` behaviour (slot 3E) swings the limbs from the body's speed. No clip, no skeleton and no import are involved.

### 12.2 The script

`scripts/CharacterController3D.hor`, `typing: checked`:

```text
namespace SolsticeCitadel;

/// Where the camera sits. A choice in the Inspector, because it is an enum.
enum CameraMode {
    third_person,
    first_person,
}

/// Horizon's default character controller.
/// Walk, sprint, crouch and jump, seen from behind or through the character's own eyes.
/// The body does the hard part (slopes, stairs, platforms). This script decides what it wants.
behaviour CharacterController3D(
    camera_mode: CameraMode = third_person,
    walk_speed: f32 in 1 to 12 = 4.5,
    sprint_speed: f32 in 1 to 20 = 7.5,
    crouch_speed: f32 in 1 to 8 = 2.2,
    acceleration: f32 in 1 to 200 = 48.0,
    friction: f32 in 1 to 200 = 60.0,
    air_control: f32 in 0 to 100 = 14.0,
    jump_height: f32 in 0 to 4 = 1.2,
    gravity: f32 in 1 to 60 = 22.0,
    coyote_ticks: int = 6,
    buffer_ticks: int = 7,
    stand_height: f32 in 1 to 2 = 1.8,
    crouch_height: f32 in 1 to 2 = 1.1,
    look_speed: f32 = 0.12,
    invert_y: bool = false,
    turn_speed: f32 = 720.0,
) for prefabs.character_controller_3d {
    expects {
        body: CharacterBody3D,
        hull: Collider3D,
    }

    var yaw: f32 = 0.0;
    var pitch: f32 = -12.0;
    var since_floor: int = 99;
    var since_press: int = 99;
    var crouching: bool = false;
    var first_person: bool = false;

    on ready {
        this.first_person = this.camera_mode == CameraMode.first_person;
        this.yaw = me.transform.rotation.y;
        input.capture_mouse(true);
        this.show_view();
    }

    on fixed_tick(dt) {
        this.look();
        this.crouch(dt);

        // What the player asks for, turned to face where the camera looks.
        var wish = vec3(input.axis("move_x"), 0.0, -input.axis("move_y"));
        let asked = length(wish);
        if (asked > 1.0) wish = wish / asked;
        wish = quat.from_euler(vec3(0.0, this.yaw, 0.0)) * wish;

        var speed = this.walk_speed;
        if (input.held("sprint") && !this.crouching) speed = this.sprint_speed;
        if (this.crouching) speed = this.crouch_speed;

        // Speed changes over time: quickly on the ground, gently in the air.
        let grounded = me.body.on_floor();
        var rate = this.air_control;
        if (grounded) rate = asked > 0.05 ? this.acceleration : this.friction;
        let velocity = me.body.velocity;
        let vx = move_toward(velocity.x, wish.x * speed, rate * dt);
        let vz = move_toward(velocity.z, wish.z * speed, rate * dt);
        var vy = velocity.y;

        // Coyote time: a jump still counts just after walking off an edge.
        // Jump buffer: a press just before landing still jumps on landing.
        this.since_floor = grounded ? 0 : this.since_floor + 1;
        this.since_press = input.pressed("jump") ? 0 : this.since_press + 1;
        if (this.since_press <= this.buffer_ticks && this.since_floor <= this.coyote_ticks) {
            vy = sqrt(2.0 * this.gravity * this.jump_height);
            this.since_press = 99;
            this.since_floor = 99;
            me.body.leave_floor();
        } else if (grounded) {
            vy = 0.0;
        } else {
            vy -= this.gravity * dt;
            // Letting go early makes a shorter jump.
            if (vy > 0.0 && !input.held("jump")) vy -= this.gravity * dt;
        }
        me.body.velocity = vec3(vx, vy, vz);

        this.turn(wish, asked, dt);
    }

    func look() {
        if (input.pressed("toggle_view")) {
            this.first_person = !this.first_person;
            this.show_view();
        }
        let up = this.invert_y ? 1.0 : -1.0;
        this.yaw -= input.axis("look_x") * this.look_speed;
        this.pitch = clamp(this.pitch + input.axis("look_y") * this.look_speed * up, -85.0, 85.0);
        nodes.Pivot.transform.rotation = vec3(this.pitch, this.yaw, 0.0);
    }

    // First person is the same arm with no length, and the character's own meshes out of the way.
    func show_view() {
        nodes.Pivot.arm.length = this.first_person ? 0.0 : 4.0;
        nodes.Mannequin.enabled = !this.first_person;
    }

    func crouch(dt: f32) {
        var wanted = input.held("crouch");
        if (this.crouching && !wanted) {
            // Stay down while something is overhead.
            let head = me.transform.at + vec3(0.0, this.crouch_height, 0.0);
            let hit = physics3d.raycast(head, vec3(0.0, 1.0, 0.0), this.stand_height - this.crouch_height, "world");
            if (hit != null) wanted = true;
        }
        this.crouching = wanted;
        let height = move_toward(me.hull.height, wanted ? this.crouch_height : this.stand_height, 6.0 * dt);
        me.hull.height = height;
        me.hull.offset = vec3(0.0, height * 0.5, 0.0);
        nodes.Pivot.transform.at = vec3(0.0, height - 0.15, 0.0);
    }

    func turn(wish: vec3, asked: f32, dt: f32) {
        if (this.first_person || asked <= 0.05) return;
        let facing = quat.look_at(vec3(0.0, 0.0, 0.0), wish);
        let now = nodes.Mannequin.transform.orientation;
        nodes.Mannequin.transform.orientation = quat.rotate_toward(now, facing, this.turn_speed * dt);
    }
}
```

This text was run through `hidl check` as it is today. Its only complaints are the names this plan adds: `length`, `quat` and `physics3d`. With stand-ins for those it exits with 0. Slot 1I's gate is the same command with no stand-ins.

| Feature | Where |
|---|---|
| Acceleration, friction, air control | Script, `move_toward`, `quat` for the direction |
| Sprint, crouch, ceiling check before standing up | Script and `physics3d.raycast` |
| Coyote time, jump buffer, variable jump height | Script, counted in ticks so replays agree |
| Slopes, stairs, sliding, snapping, platforms | `CharacterBody3D`, section 10.2 |
| Camera collision, shoulder distance | `SpringArm3D`, section 10.3 |
| First and third person | `camera_mode` in the Inspector, `toggle_view` in play |

In first person the mannequin is switched off, so the player casts no shadow there. A `shadow_only` flag on meshes comes in slot 6E.

**Types in the Inspector.** `camera_mode: CameraMode` shows as a drop-down because `CameraMode` is an enum, and `invert_y: bool` as a checkbox. Slot 2E teaches document values to accept a bare case name for an enum parameter, and slot 2F shows it.

### 12.3 Duplicate and customise

One command, `engine.duplicate_character`, reachable from the Engine menu, `SceneTree > + Add > Character`, and the context menu of the prefab in the assets dock.

```mermaid
flowchart LR
    A[Command] --> B["Copy the prefab to prefabs/player.prefab.hor<br/>root renamed Player"]
    B --> C["Copy the script to scripts/PlayerController.hor<br/>behaviour renamed, 'for prefabs.player'"]
    C --> D["Add missing actions, tag and layers to project.hor"]
    D --> E["Put a Player in the open 3D scene<br/>at the surface under the view centre"]
    E --> F["Open the script beside the viewport"]
    F --> G["F5 plays it"]
```

- If `player.prefab.hor` exists, the copies become `player_2` and `PlayerController2`. Nothing is overwritten.
- All of it is one undo step, project file included.
- With no 3D scene open, it makes one from the `Courtyard` seed first, so the command always ends in something playable.
- The target is 3 seconds from the command to a moving character, measured by a scripted test in slot 4D.

---

## 13. Hex

### 13.1 Assets

- A `.glb`, `.gltf` or `.obj` dropped into the project, or copied there by anything else, is found by the existing watcher and cooked in the background into `.hex/cache/nanite/`. There is nothing to configure.
- The card shows progress, then a turning thumbnail: 24 frames of 192 × 192, drawn through the real pipeline and kept beside the cooked file.
- Its text line reads `source 1.24 M tris, 12.1 K clusters, 38 MB`. When the mesh is in the open view, a second line says what is drawn now, for example `drawing 412 clusters, 48 K tris`, read from the renderer's statistics.
- `Category::Models` joins the dock's filter.
- An import that fails says what and where: `guardian.glb: mesh "Cape" has 214 non-manifold edges, cooked as an open surface`. Only unreadable files are errors.
- Dragging an asset into the viewport follows the surface under the pointer through `Render3D::pick` and the depth buffer. It sits on that surface by its bounds, `Shift` aligns it to the normal, and `Ctrl` turns off grid snapping.

### 13.2 The viewport

| Input | Does |
|---|---|
| Right button + `W A S D`, `Q` down, `E` up | Fly. `Shift` is 4× faster. The wheel changes speed while flying |
| `Alt` + left drag | Orbit the selection |
| Middle drag | Pan |
| Wheel | Move toward the pointer |
| `F` | Frame the selection. A second press fits its whole subtree |
| `W E R` | Move, rotate, scale, as in 2D. The fly keys act only while the right button is held |
| `T` | Face push-pull on blocks, in place of the 2D rectangle tool |
| `X` | World or local axes |
| `G` | Grid: 1, 0.5, 0.25 m, off |
| Numpad `1 3 7`, `5` | Front, right, top, perspective or orthographic |

- The gizmo keeps a constant size on screen, draws over the scene and shows the value while dragging (`+1.25 m`, `45°`).
- One selection outline, taken from the entity ids behind the visibility buffer, so it is exact at any LOD.
- The viewport uses the *document*, not a running game. A `DocumentWorld3D` turns the document into a `RenderWorld3D` and updates only entities an edit touched. No script runs and no physics steps.
- **Play** keeps today's model, a separate player process over the bridge.
- A viewport nobody is touching draws no frames, apart from up to 32 that let TAA settle.

### 13.3 Files

New files in `src/engine/`, so today's 2D editor is hardly touched: `viewport3d.rs` (pane, layer, input), `camera3d.rs`, `gizmos3d.rs`, `blockout.rs` (handles, CSG preview), `world3d.rs` (`DocumentWorld3D`), `views3d.rs` (visualiser menu, statistics), `models.rs` (cooking, cards), `character.rs` (section 12.3).

### 13.4 Visualisers

`cs_debug` colours the visibility buffer. Everything it needs is already on the GPU.

| Menu entry | `debug_view` | How |
|---|---|---|
| Lit (PBR + GI) | `lit` | The normal image |
| Nanite Clusters (Meshlets) | `clusters` | Hash of the cluster index, shaded by the normal |
| Nanite Triangles | `triangles` | Hash of cluster and triangle |
| Nanite DAG LOD Cut | `lod` | Level from `counts`, blue (finest) to red |
| Nanite Overdraw & HZB Occlusion | `overdraw` | Fragments a pixel through an extra counting pass, with boxes of what pass 2 brought back |
| Freeze Culling Camera | `freeze_culling` | Culling stops and the last visible list is drawn from the moving camera. The frozen frustum is shown as lines |
| Normals | `normals` | G-buffer |
| Roughness / Metallic | `roughness_metallic` | Red and green |
| GI / Lighting Only | `lighting` | White base colour, no textures |

A corner of the viewport can show: instances, clusters tested, clusters drawn (mesh or vertex, and software), the active tier, triangles, pages resident and missing, and GPU time a pass.

### 13.5 Publish

`Publish Game…` finds 3D assets through `reach.rs`: prefabs and scenes name `.glb` files, and the pack gets the cooked `.hmesh` in their place, under the same path plus `.hmesh`. Sources stay out of the pack.

- `write_pack` streams entries from files instead of holding every one in memory.
- `PackReader` opens the index only and implements `PageSource` by offset. `Pack::open` stays as it is for small packs and existing tools.
- A Windows build gets `dxcompiler.dll` and its licence beside the player, so a published game starts in tier 1.
- The whole-entry SHA-256 in the pack index is checked in the background after start. Each page's own hash protects streaming from the first frame.

---

## 14. The flagship sample: `samples/solstice_citadel_3d`

| Place | Shows |
|---|---|
| **Entry hall** | A dark interior lit by one doorway: light probes, doorway disocclusion, warm lanterns |
| **Gallery** | 1,200 instances of four statues, about 1 million triangles each: 1.2 billion virtual triangles in one view |
| **Stair tower** | Curved stairs, a moving lift, slopes on both sides of the limit |
| **Library** | 160 small lights, polished floor, box-projected reflections |
| **Courtyard** | Sun, sky, long shadow distances, fog, a fountain with 3D sound |
| **Blockout wing** | The same rooms in prototype blocks with a CSG doorway to edit |

Hero meshes are made by a generator in `horizon-mesh3d` (displaced columns, carved arches, eroded statues), so the repository stays small and carries no foreign licences. They are cooked on first open. The player is the unmodified default controller, and `F1` to `F9` switch the visualisers. The HUD is an ordinary `CanvasLayer`.

# Part III: implementation waves

## 15. How the waves work

Every slot is one `claude-opus-5-6` agent. **Opus 5.6 High** (`effort: "high"`) takes the hard graphics and the HIDL compiler work, and **Opus 5.6 Medium** (`effort: "medium"`) the rest. The label stands beside each slot. Paths are relative to `D:\Dev\rust\horizon\rust`, `hex:` to `D:\Dev\rust\hex`, and `hidl:` to `D:\Dev\rust\hidl`. "New" marks files that don't exist yet. A list of files is the whole permission: `/**` appears only for folders that are new or were made by an earlier slot.

A slot may start as soon as everything under *Needs* has been merged. The waves group slots, and the order inside them comes from *Needs*. The same data is in [`slots.json`](file:///D:/agents-scratch/bogdan/hex-scratch/horizon_3d_nanite_plan/slots.json), one entry a slot, for whoever launches them.

```mermaid
flowchart LR
    W0["Wave 0<br/>contracts"] --> W1["Wave 1<br/>foundations"]
    W1 --> W2["Wave 2<br/>it runs"]
    W2 --> W3["Wave 3<br/>it looks right"]
    W3 --> W4["Wave 4<br/>flagship features"]
    W4 --> W5["Wave 5<br/>proof"]
    W5 --> W6["Wave 6<br/>hardening"]
```

| Wave | Theme | Slots | Models |
|---|---|---|---|
| 0 | Contracts | 0A Crate skeletons and shared contracts, 0B 3D poses in the ECS, 0C Mesh-shader device, DXC, GPU layer, linear tone map, 0D `scene 3d` and `prefab 3d`, 0E HIDL: `quat` and `mat4` in the language, MIR and VM | 2 High, 3 Medium |
| 1 | Foundations | 1A Meshes and import, 1B The DAG builder, 1C `.hmesh` and streaming, 1D GPU culling and HZB, 1E Visibility raster: task + mesh, and the vertex fallback, 1F Physics, 1G Block shapes, 1H HIDL: SIMD `quat` and `mat4` in Cranelift, JIT and AOT, 1I HIDL: the 3D world schema and language server | 4 High, 5 Medium |
| 2 | It runs | 2A Engine seam and extraction, 2B Materials, 2C Cook service and cache, 2D Components, 2E Scripting, 2F Hex 3D viewport, 2G 64-bit software raster and merge | 2 High, 5 Medium |
| 3 | It looks right | 3A Lights, sky, deferred, 3B Shadow pages, 3C Post chain, 3D Gizmos and blockout tools, 3E The default character, 3F CSG | 3 High, 3 Medium |
| 4 | Flagship features | 4B Reflections and glass, 4C Volumetric fog and aerial perspective, 4D Hex assets, visualisers, character command, 4E Packs and Publish, 4F 3D audio and live editing, 4G Light probes | 3 High, 3 Medium |
| 5 | Proof | 5A Solstice Citadel, 5C Performance, 5D Guides | 1 High, 2 Medium |
| 6 | Hardening | 6A Adversarial review of the renderer, 6B Device loss, resize, monitors, 6C Browser build, 6D Skinned meshes, foliage sway, 6E Shadow occlusion, `shadow_only`, 6F Bit-packed vertices, 6G `nanite` joins `default` | 4 High, 3 Medium |

### 15.1 What can start now

The 2D and UX agents are still at work in `hex/`, `horizon-ui` and `src/gameplay`. **No slot of waves 0 and 1 touches any file there.** They fall into two kinds:

| Kind | Slots | Before starting |
|---|---|---|
| **New files only** | 1A, 1B, 1C, 1D, 1E, 1F, 1G | Nothing beyond their *Needs* |
| **Changes existing files elsewhere** | 0A, 0B, 0C, 0D, 0E, 1H, 1I | The quiet check: none of the slot's existing files changed in the last 60 minutes, and the orchestrator knows of no agent that owns them |

The quiet check matters. At 11:35 on 22 December, files of three slots had been edited within the hour: `horizon-graphics/src/canvas.rs` (0C), `mir/lower.rs`, `mir/lower/expr.rs`, `vm/mod.rs` and `vm/ops.rs` (0E), and `hidl-services/src/analysis/world.rs` (1I). Launch order from today:

1. **0A** at once. Its only existing file is `src/lib.rs`.
2. **0E** when HIDL is quiet. It needs nothing from Horizon.
3. **0B, 0C, 0D** after 0A, and **1A, 1B, 1C, 1D, 1F, 1G** beside them. These six need only 0A.
4. **1E** after 0C. **1H** and **1I** after 0E.

In wave 2, **2B, 2C and 2G** touch only files this plan made, so they may start as soon as their *Needs* are merged. **2A, 2D, 2E and 2F** wait until the 2D agents are done: they change `engine.rs`, `assets2d/builtins.rs`, `src/gameplay` and `hex/`.

### 15.2 Rules for every slot

1. **Write only the files you own.** If something outside them must change, say what and why in the hand-over, and the integrator does it.
2. **Contracts are frozen after wave 0:** `gpu.rs`, `common.wgsl`, `frame.rs`, the public types in each `lib.rs`, and after 1I the schema. A change goes through the integrator and lands before dependent slots start.
3. **No C#.** Nobody opens the C# trees or the junctions that lead to them, including `D:\Dev\rust\horizon\samples`.
4. `unsafe_code = "forbid"` stands in every Horizon crate that has no `unsafe`. Where measured time asks for it, a crate changes to `deny`, and only a module made for it allows it, with a `SAFETY` comment and a safe function around it (section 5.6 and `rust/CONTRIBUTING.md`). HIDL's native crates keep the rules they have today. Use established crates for solved problems, see rule 9.
5. Every Horizon crate still compiles for `wasm32-unknown-unknown`, with DXC and mesh-shader code left out there by `cfg`. No `std::thread::spawn`. Use `WorkScheduler` or the `Jobs` trait.
6. Shaders stay within 8 storage buffers a stage and 4 bind groups in both tiers. Code for an optional feature sits behind `Caps3D`, and the same test runs without it.
7. GPU tests are `#[ignore]` and run with `HORIZON_GPU_TEST=1 cargo test -p <crate> -- --ignored`, as elsewhere in the workspace. One slot at a time uses the GPU, or timings mean nothing.
8. Test the crate you changed and not the whole workspace. The integrator runs everything between waves.
9. **Established crates come first** (decided by the user on 22 December 2026, and it overrides any section that describes an own implementation). Physics, character movement and queries: `rapier3d` and `parry3d`, including rapier's `KinematicCharacterController`. Meshlets, simplification and partitioning: `meshopt`, with `metis` as the second choice. glTF: `gltf`. OBJ: `tobj`. Tangents: `bevy_mikktspace`. CSG: `manifold3d` or `boolmesh`, whichever passes 3F's tests. Own code is for what no crate offers: the DAG and its error bounds, `.hmesh`, the GPU passes, the shapes, and the glue. A slot that needs another crate names it, with its licence, last release and wasm support, and asks the orchestrator. Crates that build C or C++ are used only where assets are cooked, never in the browser build.

### 15.3 One owner for shared files

**The integrator, which is the orchestrator itself, is the only one who writes these, in every wave:**

| File | Why |
|---|---|
| `horizon/rust/Cargo.toml`, `hidl/rust/Cargo.toml`, `hex/Cargo.toml` | Features, workspace dependencies. A slot hands over the lines it needs |
| `horizon/rust/Cargo.lock`, `hidl/rust/Cargo.lock`, `hex/Cargo.lock` | Any build may rewrite them. After 0A lands, Hex's lock file changes too, because it depends on `horizon` by path. That change is expected |
| `.cargo/config.toml` in the three trees | The shared build folder |

`members = ["crates/*"]` picks up 0A's new crates by itself. The root manifest needs three additions, made once: the five crates and `gltf` and `rapier3d` under `[workspace.dependencies]`, the optional dependencies of `horizon`, and `nanite = ["assets", "gameplay", "dep:horizon-render3d", "dep:horizon-physics3d", "dep:horizon-blockout3d"]`.

### 15.4 Working without Git

`D:\Dev\rust` is not a repository, so there are no branches to work on. The three trees without build output are about 76 MB, and a full copy for each slot is the simplest safe answer.

```text
D:\agents-scratch\bogdan\hex-scratch\horizon3d\
  base\<slot>\{horizon\rust, hidl, hex}     what the slot started from. Never changed
  work\<slot>\{horizon\rust, hidl, hex}     where the slot works. Relative path dependencies keep working
  backup\<slot>\                           live files as they were just before the slot was merged
```

```powershell
# start a slot. /XJ leaves out junctions, and with them the C# samples.
foreach ($k in 'base', 'work') { foreach ($t in 'horizon\rust', 'hidl', 'hex') {
    robocopy "D:\Dev\rust\$t" "$Root\$k\$Slot\$t" /E /XJ /XD target .git /NFL /NDL /NJH /NJS
} }
```

To merge, the integrator looks at each file on the slot's list, and at nothing else:

1. A changed file that is *not* on the list stops the merge.
2. Copy the live file to `backup\<slot>`.
3. If the live file still equals `base`, copy the slot's version over it.
4. If the live file changed as well, run `git merge-file -p live base work`. It needs no repository. A conflict goes back to the slot.
5. Run the slot's command from *Runs* in the live tree, and `cargo check` in `hex`. If it fails, restore from `backup`.

A base copy older than a day is taken again before the slot starts.

### 15.5 Disk and build folders

Measured on 22 December: `D:` has 33 GB free, `C:` 72 GB, and the shared build folder `C:\Users\bogdan\AppData\Local\HorizonNativePhase1` holds 12.5 GB.

| Folder | Count |
|---|---|
| The shared one, for the live trees and the integrator | 1 |
| `C:\Users\bogdan\AppData\Local\Horizon3D\build-1`, `-2`, `-3`, for slots | **At most 3** |
| Build folders on `D:` | **None** |

- **At most four build folders exist at once.** Three more of today's size take about 38 GB of `C:` and leave 34 GB. On `D:` a single one would take a third of what is free, and the sources, the copies and the Citadel's meshes need that room.
- A slot sets `CARGO_TARGET_DIR` to a free build folder and `CARGO_BUILD_JOBS=4`, because the machine has 12 threads. More slots than folders is fine: they write while others build.
- Slots never build into the shared folder. A slot's `hex` or `horizon-player` would replace the program the owner is running.
- The folders are kept and passed on, since the outside crates in them are already compiled.
- Stop building and tell the integrator when `C:` has less than 20 GB free or `D:` less than 15 GB.

### 15.6 The brief a slot gets

```text
You are slot {id} of HORIZON_3D_NANITE_MASTER_PLAN.md. Read sections 0, 1, 3, 15 and {sections}.
Model: claude-opus-5-6, effort {effort}.
Work in {work copy}. You own exactly: {files}. Change nothing else. Never open C# code.
Deliver: {work}. It is accepted when these pass: {tests}. Run: {command}.
Build with CARGO_TARGET_DIR={build folder} and CARGO_BUILD_JOBS=4.
Use the types in crates/horizon-nanite/src/gpu.rs and the modules in wgsl/common.wgsl as they are.
The WGSL printed in the plan validates. The modules of section 5.5 have run on an RTX 3060, the others
have never run on a GPU. Treat them as a starting point, and say so if you change their behaviour.
Hand over: files changed, tests run with their output, what is unfinished, manifest lines you need,
and any contract problem.
```

If a slot misses its gate twice for the same reason, stop and look at the design. 0E, 1B, 1D, 1H, 2A and 4G carry the most risk and should be reviewed by a second agent who hasn't seen the author's reasoning.

### Wave 0: contracts

0A goes first: the Horizon slots need its crates. 0E is in the HIDL workspace and starts beside it.

| Slot | Delivers | Model | Size | Needs | Safe while `hex/` is integrated |
|---|---|---|:-:|---|---|
| **0A** | Crate skeletons and shared contracts | **Opus 5.6 Medium** | M | nothing | yes, after the quiet check |
| **0B** | 3D poses in the ECS | **Opus 5.6 Medium** | M | 0A | yes, after the quiet check |
| **0C** | Mesh-shader device, DXC, GPU layer, linear tone map | **Opus 5.6 High** | L | 0A | yes, after the quiet check |
| **0D** | `scene 3d` and `prefab 3d` | **Opus 5.6 Medium** | S | 0A | yes, after the quiet check |
| **0E** | HIDL: `quat` and `mat4` in the language, MIR and VM | **Opus 5.6 High** | L | nothing | yes, after the quiet check |

**0A. Crate skeletons and shared contracts.** The five crates, each with its own `Cargo.toml`, with every public type of this plan, `todo`-free stubs that return errors or do nothing, and the `nanite` feature. `gpu.rs` and `common.wgsl` as in section 3. `frame.rs` records **all** passes of section 2.1 in order, each calling a module that is empty for now, so later slots fill modules and never touch the order. Every external dependency of the whole plan is named here once (`gltf`, `rapier3d`), and the root entries go to the integrator as a patch. `horizon-nanite::fixtures`: a hand-made mesh of 3 LOD levels, 14 clusters.

- *Model:* Opus 5.6 Medium. *Needs:* nothing.
- *Owns:* `src/lib.rs`, `src/components3d.rs` (new), `src/scene3d.rs` (new), `src/assets3d.rs` (new), `crates/horizon-mesh3d/**` (new), `crates/horizon-nanite/**` (new), `crates/horizon-render3d/**` (new), `crates/horizon-physics3d/**` (new), `crates/horizon-blockout3d/**` (new)
- *Accepted when:* `gpu_layouts_match_wgsl`: parses `common.wgsl` with naga and compares every size and offset with `offset_of!`; `every_pass_fits_baseline_limits`: at most 8 storage buffers a stage and 4 groups in each layout; `crates_build_for_wasm32`
- *Runs:* `cargo check -p horizon-mesh3d -p horizon-nanite -p horizon-render3d -p horizon-physics3d -p horizon-blockout3d --target wasm32-unknown-unknown`

**0B. 3D poses in the ECS.** Section 9.3 and the pose part of 9.4.

- *Model:* Opus 5.6 Medium. *Needs:* 0A.
- *Owns:* `crates/horizon-scene/src/lib.rs`, `crates/horizon-scene/src/snapshot.rs`, `crates/horizon-scene/src/transform.rs`, `crates/horizon-scene/src/held.rs`, `crates/horizon-scene/src/tests.rs`, `crates/horizon-scene/src/transform3d.rs` (new), `crates/horizon-scene/tests/fixtures/world2d_v1.bin` (new), `src/assets2d/serialize.rs`, `src/assets2d/authoring.rs`, `src/assets2d/documents.rs`, `src/engine/local_bridge/authoring.rs`, `src/scene2d/pick.rs`
- *Accepted when:* `world_2d_snapshot_is_byte_identical` against a file recorded before the change; `parent_shear_survives_in_world_matrix`; `d3_pose_round_trips` and `v1_snapshot_still_reads`
- *Runs:* `cargo test -p horizon-scene; cargo test -p horizon --lib assets2d`

**0C. Mesh-shader device, DXC, GPU layer, linear tone map.** Sections 5.6, 7.6, 7.7 and 8.1: `Caps3D`, the `unsafe` for mesh shaders, finding and loading `dxcompiler.dll`, `GpuLayer`, `tone_map_linear`.

- *Model:* Opus 5.6 High. *Needs:* 0A.
- *Owns:* `crates/horizon-graphics/Cargo.toml`, `crates/horizon-graphics/src/lib.rs`, `crates/horizon-graphics/src/device.rs`, `crates/horizon-graphics/src/device/tests.rs`, `crates/horizon-graphics/src/canvas.rs`, `crates/horizon-graphics/src/draw_list.rs`, `crates/horizon-graphics/src/renderer.rs`, `crates/horizon-graphics/src/tone_map.rs`, `crates/horizon-graphics/src/caps3d.rs` (new), `crates/horizon-graphics/src/experimental.rs` (new), `crates/horizon-graphics/src/dxc.rs` (new), `crates/horizon-graphics/src/gpu_layer.rs` (new), `crates/horizon-graphics/vendor/dxc/**` (new)
- *Accepted when:* `mesh_and_int64_are_on` on DX12 with DXC and on Vulkan, on the RTX 3060; `missing_dxc_falls_back_to_tier_2` with a working device; `unsafe_is_only_where_it_is_allowed`: a source test that names the modules with `unsafe`; The existing device limit tests pass unchanged; `tone_map_2d_is_bit_identical`; `gpu_layer_draws_in_canvas_order`; `request_3d_works_with_no_optional_feature`
- *Runs:* `cargo test -p horizon-graphics; the GPU tests`

**0D. `scene 3d` and `prefab 3d`.** Section 9.1. `vec3`, `euler` and `asset` properties. The reserved-error test becomes an acceptance test.

- *Model:* Opus 5.6 Medium. *Needs:* 0A.
- *Owns:* `src/assets2d/documents_v2.rs`, `src/assets2d/registry.rs`, `src/assets2d/props.rs`
- *Accepted when:* `citadel_scene_parses`: the document in section 9.1; `prefab_dimension_mismatch_names_both_files`; All existing 2D documents parse as before
- *Runs:* `cargo test -p horizon --lib assets2d`

**0E. HIDL: `quat` and `mat4` in the language, MIR and VM.** Section 9.7 without the native tiers. `hidl-std/src/spatial.rs` is the reference: the VM calls it, and 1H is tested against it. Every codec gets the two values, and old snapshots and recordings still read.

- *Model:* Opus 5.6 High. *Needs:* nothing.
- *Owns:* `hidl: rust/crates/hidl-compiler/src/walk.rs`, `hidl: rust/crates/hidl-compiler/src/types.rs`, `hidl: rust/crates/hidl-compiler/src/bytecode.rs`, `hidl: rust/crates/hidl-compiler/src/mir/mod.rs`, `hidl: rust/crates/hidl-compiler/src/mir/text.rs`, `hidl: rust/crates/hidl-compiler/src/mir/verify.rs`, `hidl: rust/crates/hidl-compiler/src/mir/opt.rs`, `hidl: rust/crates/hidl-compiler/src/mir/lower.rs`, `hidl: rust/crates/hidl-compiler/src/mir/lower/expr.rs`, `hidl: rust/crates/hidl-compiler/src/mir/lower/lists.rs`, `hidl: rust/crates/hidl-compiler/src/mir/lower/spatial.rs` (new), `hidl: rust/crates/hidl-runtime/src/value.rs`, `hidl: rust/crates/hidl-runtime/src/portable.rs`, `hidl: rust/crates/hidl-runtime/src/snapshot.rs`, `hidl: rust/crates/hidl-runtime/src/frozen.rs`, `hidl: rust/crates/hidl-runtime/src/vm/math.rs`, `hidl: rust/crates/hidl-runtime/src/vm/mod.rs`, `hidl: rust/crates/hidl-runtime/src/vm/ops.rs`, `hidl: rust/crates/hidl-runtime/src/vm/typed.rs`, `hidl: rust/crates/hidl-runtime/src/vm/checkpoint.rs`, `hidl: rust/crates/hidl-runtime/src/vm/spatial.rs` (new), `hidl: rust/crates/hidl-debug/src/dap/eval.rs`, `hidl: rust/crates/hidl-debug/src/recorder/value.rs`, `hidl: rust/crates/hidl-debug/src/recorder/wire.rs`, `hidl: rust/crates/hidl-std/src/lib.rs`, `hidl: rust/crates/hidl-std/src/json.rs`, `hidl: rust/crates/hidl-std/src/spatial.rs` (new), `hidl: rust/crates/hidl-compiler/tests/spatial.rs` (new), `hidl: rust/crates/hidl-std/tests/spatial_values.rs` (new)
- *Accepted when:* `spatial_reference_matches_glam` within 2 ulp a lane where glam does the same arithmetic, on 100,000 inputs; `every_spatial_op_round_trips_mir_text`; `quat_and_mat4_survive_every_codec`: portable, frozen, snapshot, checkpoint, recorder; `recording_v1_still_replays`; `normalize_of_zero_is_not_nan`; All existing HIDL tests unchanged
- *Runs:* `cargo test -p hidl-compiler -p hidl-runtime -p hidl-debug -p hidl-std`

### Wave 1: foundations

Nine slots that share nothing but wave 0's contracts. The render slots work on `fixtures`, not on the cooker.

| Slot | Delivers | Model | Size | Needs | Safe while `hex/` is integrated |
|---|---|---|:-:|---|---|
| **1A** | Meshes and import | **Opus 5.6 Medium** | M | 0A | yes, new files only |
| **1B** | The DAG builder | **Opus 5.6 High** | L | 0A | yes, new files only |
| **1C** | `.hmesh` and streaming | **Opus 5.6 Medium** | M | 0A | yes, new files only |
| **1D** | GPU culling and HZB | **Opus 5.6 High** | L | 0A | yes, new files only |
| **1E** | Visibility raster: task + mesh, and the vertex fallback | **Opus 5.6 High** | L | 0A, 0C | yes, new files only |
| **1F** | Physics | **Opus 5.6 Medium** | L | 0A | yes, new files only |
| **1G** | Block shapes | **Opus 5.6 Medium** | M | 0A | yes, new files only |
| **1H** | HIDL: SIMD `quat` and `mat4` in Cranelift, JIT and AOT | **Opus 5.6 High** | L | 0E | yes, after the quiet check |
| **1I** | HIDL: the 3D world schema and language server | **Opus 5.6 Medium** | L | 0E | yes, after the quiet check |

**1A. Meshes and import.** glTF 2.0 through the `gltf` crate (nodes, materials, all vertex formats, `KHR_materials_clearcoat`, `KHR_texture_transform`), an OBJ reader, welding, normals where missing.

- *Model:* Opus 5.6 Medium. *Needs:* 0A.
- *Owns:* `crates/horizon-mesh3d/src/import/**` (new), `crates/horizon-mesh3d/src/primitives.rs` (new), `crates/horizon-mesh3d/src/weld.rs` (new)
- *Accepted when:* `gltf_nodes_keep_their_hierarchy`; `obj_polygons_triangulate`; `broken_files_give_errors_not_panics` on 200 truncated inputs
- *Runs:* `cargo test -p horizon-mesh3d`

**1B. The DAG builder.** Sections 4.1 to 4.5 and the reference `cut`.

- *Model:* Opus 5.6 High. *Needs:* 0A.
- *Owns:* `crates/horizon-nanite/src/cluster.rs` (new), `crates/horizon-nanite/src/group.rs` (new), `crates/horizon-nanite/src/simplify.rs` (new), `crates/horizon-nanite/src/dag.rs` (new), `crates/horizon-nanite/src/bvh.rs` (new), `crates/horizon-nanite/src/cook.rs` (new), `crates/horizon-nanite/src/reference.rs` (new)
- *Accepted when:* `errors_are_strictly_monotone` over 12 meshes; `every_cut_is_watertight`: 500 random cameras and thresholds on closed meshes, each welded edge used exactly twice; `cut_covers_each_leaf_once`; `cook_is_byte_identical` with 1, 2 and 8 jobs; `fill_is_at_least_85_percent`; Cook time printed for 1 M triangles. Target 6 s on 8 workers
- *Runs:* `cargo test -p horizon-nanite`

**1C. `.hmesh` and streaming.** Sections 4.6 and 4.7, with a file-backed `PageSource`.

- *Model:* Opus 5.6 Medium. *Needs:* 0A.
- *Owns:* `crates/horizon-nanite/src/format.rs` (new), `crates/horizon-nanite/src/page.rs` (new), `crates/horizon-render3d/src/stream/**` (new)
- *Accepted when:* `residency_is_closed_upwards` over 10,000 random request orders; `slot_reuse_waits_a_frame`; `corrupt_page_keeps_the_coarse_level`; `hmesh_fuzz_never_panics`
- *Runs:* `cargo test -p horizon-nanite -p horizon-render3d; the GPU tests`

**1D. GPU culling and HZB.** Sections 5.2 to 5.4.

- *Model:* Opus 5.6 High. *Needs:* 0A.
- *Owns:* `crates/horizon-render3d/src/cull/**` (new), `crates/horizon-render3d/src/wgsl/cull.wgsl` (new), `crates/horizon-render3d/src/wgsl/args.wgsl` (new), `crates/horizon-render3d/src/wgsl/hzb.wgsl` (new)
- *Accepted when:* `gpu_cut_equals_reference_cut` for 200 cameras; `doorway_disocclusion_has_no_missing_frame`: the camera rounds a corner, and each frame equals one drawn without occlusion; `hzb_matches_cpu_pyramid` at 9 odd sizes; `overflow_is_reported_and_bounded`
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**1E. Visibility raster: task + mesh, and the vertex fallback.** Sections 5.5 and 5.6: tier 1 through `create_mesh_pipeline`, tier 2 through `draw_indirect`, both from the same lists.

- *Model:* Opus 5.6 High. *Needs:* 0A, 0C.
- *Owns:* `crates/horizon-render3d/src/raster/hardware.rs` (new), `crates/horizon-render3d/src/raster/mesh.rs` (new), `crates/horizon-render3d/src/raster/vertex.rs` (new), `crates/horizon-render3d/src/wgsl/geometry.wgsl` (new), `crates/horizon-render3d/src/wgsl/mesh.wgsl` (new), `crates/horizon-render3d/src/wgsl/raster.wgsl` (new)
- *Accepted when:* `mesh_equals_vertex_pulling`: every pixel and every depth bit, on Vulkan and on DX12 with DXC; `primitive_culling_changes_no_pixel`; `second_pass_starts_where_the_first_ended`; `no_dispatch_passes_65535_groups` with 524,288 clusters; `visibility_ids_match_cpu_raster`; `mirrored_instances_face_outward`; `empty_scene_draws_nothing`
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**1F. Physics.** Section 10.

- *Model:* Opus 5.6 Medium. *Needs:* 0A.
- *Owns:* `crates/horizon-physics3d/src/**` (new)
- *Accepted when:* `stairs_17cm_climb_and_descend_without_leaving_floor`; `slope_46_walks_and_47_slides`; `platform_velocity_is_inherited_once`; `restore_at_300_then_600_ticks_is_bit_identical`; `two_runs_have_equal_digests`
- *Runs:* `cargo test -p horizon-physics3d`

**1G. Block shapes.** Section 11.1.

- *Model:* Opus 5.6 Medium. *Needs:* 0A.
- *Owns:* `crates/horizon-blockout3d/src/shape.rs` (new), `crates/horizon-blockout3d/src/distance.rs` (new), `crates/horizon-blockout3d/src/collider.rs` (new)
- *Accepted when:* `all_shapes_are_closed_manifolds` over 400 parameter sets; `distance_agrees_with_mesh` within 1 cm at 10,000 points; `boxes_share_one_key`
- *Runs:* `cargo test -p horizon-blockout3d`

**1H. HIDL: SIMD `quat` and `mat4` in Cranelift, JIT and AOT.** The native half of section 9.7: `F32X4` registers, shuffles, the boundary marshalling, `ABI_VERSION` 2.

- *Model:* Opus 5.6 High. *Needs:* 0E.
- *Owns:* `hidl: rust/crates/hidl-native/src/plan.rs`, `hidl: rust/crates/hidl-native/src/backend.rs`, `hidl: rust/crates/hidl-native/src/backend/floats.rs`, `hidl: rust/crates/hidl-native/src/backend/spatial.rs` (new), `hidl: rust/crates/hidl-native/src/rt.rs`, `hidl: rust/crates/hidl-native/src/clif.rs`, `hidl: rust/crates/hidl-native/src/aot.rs`, `hidl: rust/crates/hidl-native/src/jit.rs`, `hidl: rust/crates/hidl-aot/src/lib.rs`, `hidl: rust/crates/hidl-aot/tests/tiers.rs`, `hidl: rust/crates/hidl-aot/tests/tiers/spatial.rs` (new), `hidl: rust/crates/hidl-runtime/benches/spatial.rs` (new)
- *Accepted when:* `tiers_agree_on_every_spatial_op`: VM, JIT and AOT give the same bits on 1,000,000 random inputs an operation, NaN, infinities and signed zeros included; `typed_spatial_code_allocates_nothing`; `old_images_are_refused_and_rebuilt`; `quat_mul_is_at_most_40_instructions` on x86-64; A bench of 1 M `quat * vec3`: VM, JIT and AOT, reported
- *Runs:* `cargo test -p hidl-native -p hidl-aot; cargo bench -p hidl-runtime --bench spatial`

**1I. HIDL: the 3D world schema and language server.** Section 9.8: one table for compiler, `hidl check` and editor, typed `me` and `nodes`, `physics3d.*`, `pipeline3d.*`, `@color`, `@asset`.

- *Model:* Opus 5.6 Medium. *Needs:* 0E.
- *Owns:* `hidl: rust/crates/hidl-compiler/src/gameplay.rs`, `hidl: rust/crates/hidl-compiler/src/gameplay/schema.rs` (new), `hidl: rust/crates/hidl-compiler/src/gameplay/schema/d2.rs` (new), `hidl: rust/crates/hidl-compiler/src/gameplay/schema/d3.rs` (new), `hidl: rust/crates/hidl-compiler/src/world.rs`, `hidl: rust/crates/hidl-compiler/src/names.rs`, `hidl: rust/crates/hidl-compiler/src/shapes.rs`, `hidl: rust/crates/hidl-compiler/src/isolation.rs`, `hidl: rust/crates/hidl-services/src/analysis/world.rs`, `hidl: rust/crates/hidl-services/src/analysis/knowledge.rs`, `hidl: rust/crates/hidl-services/src/analysis/catalogue.rs`, `hidl: rust/crates/hidl-services/src/analysis/completion.rs`, `hidl: rust/crates/hidl-services/src/analysis/semantic.rs`, `hidl: rust/crates/hidl-services/src/analysis/features.rs`, `hidl: rust/crates/hidl-cli/src/project.rs`, `hidl: docs/spec/v1/diagnostics.md`, `hidl: docs/spec/v1/types.md`, `hidl: rust/crates/hidl-cli/tests/world3d.rs` (new), `hidl: rust/crates/hidl-cli/tests/fixtures/world3d/**` (new)
- *Accepted when:* `default_controller_checks_clean`: the script of section 12.2 as printed, exit code 0, no stand-ins and no list of ignored names; `misspelled_3d_member_is_an_error` with a suggestion, for a component field, a sibling and a `physics3d` function; `completes_and_hovers_3d_members`; `asset_annotation_finds_a_missing_file`; `every_2d_sample_checks_as_before`
- *Runs:* `cargo test -p hidl-compiler -p hidl-services -p hidl-cli`

### Wave 2: it runs

After this wave a 3D scene with materials draws in a window and in Hex, and scripts move things. Merge order 2A, 2D, then the rest.

| Slot | Delivers | Model | Size | Needs |
|---|---|---|:-:|---|
| **2A** | Engine seam and extraction | **Opus 5.6 Medium** | L | 1D, 1E, 0B, 0C |
| **2B** | Materials | **Opus 5.6 High** | L | 1E |
| **2C** | Cook service and cache | **Opus 5.6 Medium** | M | 1A, 1B, 1C |
| **2D** | Components | **Opus 5.6 Medium** | M | 0B, 0D, 1F, 1G |
| **2E** | Scripting | **Opus 5.6 Medium** | L | 0B, 1F, 1H, 1I |
| **2F** | Hex 3D viewport | **Opus 5.6 Medium** | L | 2A |
| **2G** | 64-bit software raster and merge | **Opus 5.6 High** | L | 0C, 1D, 1E |

**2A. Engine seam and extraction.** Sections 1.2, 7.7 and 8.2: `Frame::world3d` (also in `Frame::hold`), the ring of three, interpolation, stable instance slots, moved ranges.

- *Model:* Opus 5.6 Medium. *Needs:* 1D, 1E, 0B, 0C.
- *Owns:* `src/engine.rs`, `src/platform.rs`, `src/platform/stock_player.rs`, `src/pipeline2d.rs`, `src/scene3d.rs`, `src/scene3d/**` (new), `crates/horizon-render3d/src/renderer.rs`
- *Accepted when:* `extraction_allocates_nothing_when_warm`: 10,000 entities, 100 frames; `uploads_only_moved_instances`; `device_loss_restores_the_scene`; `previous_transform_is_last_rendered`
- *Runs:* `cargo test -p horizon --features nanite --lib engine; the GPU tests`

**2B. Materials.** Section 6, with one fixed sun until wave 3, and the masked bin's fragment shader.

- *Model:* Opus 5.6 High. *Needs:* 1E.
- *Owns:* `crates/horizon-render3d/src/material/**` (new), `crates/horizon-render3d/src/wgsl/resolve.wgsl` (new), `crates/horizon-render3d/src/wgsl/classify.wgsl` (new), `crates/horizon-render3d/src/wgsl/prototype.wgsl` (new), `crates/horizon-render3d/src/wgsl/shade.wgsl` (new)
- *Accepted when:* `barycentrics_and_gradients_match_reference`: relative error under 1e-3 on 4,000 triangles, some through the near plane; `mip_choice_matches_hardware_quads` inside a large triangle; `grid_is_one_metre_at_any_scale`; `every_material_slot_resolves`
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**2C. Cook service and cache.** Background import on `WorkScheduler`, `.hex/cache/nanite/`, progress and cancel, texture arrays' CPU side.

- *Model:* Opus 5.6 Medium. *Needs:* 1A, 1B, 1C.
- *Owns:* `src/assets3d.rs`, `src/assets3d/**` (new)
- *Accepted when:* `same_input_hits_the_cache`; `edited_source_recooks_and_swaps`; `cancel_leaves_no_partial_file`
- *Runs:* `cargo test -p horizon --features nanite --lib assets3d`

**2D. Components.** Every component of section 9.2, with registry entries, snapshot codecs and physics sync.

- *Model:* Opus 5.6 Medium. *Needs:* 0B, 0D, 1F, 1G.
- *Owns:* `src/components3d.rs`, `src/components3d/**` (new), `src/assets2d/builtins.rs`
- *Accepted when:* `every_3d_component_round_trips_through_a_document`; `snapshot_restores_components`; `static_shapes_are_not_in_the_snapshot`
- *Runs:* `cargo test -p horizon --features nanite --lib components3d`

**2E. Scripting.** Sections 9.4 to 9.6 and the host half of 9.8: views, `physics3d`, `look_x` and `look_y`, `pipeline3d`, enum parameters from documents.

- *Model:* Opus 5.6 Medium. *Needs:* 0B, 1F, 1H, 1I.
- *Owns:* `src/gameplay/mod.rs`, `src/gameplay/host.rs`, `src/gameplay/convert.rs`, `src/gameplay/digest.rs`, `src/gameplay/input.rs`, `src/gameplay/ring.rs`, `src/gameplay/replay.rs`, `src/gameplay/native.rs`, `src/gameplay/prelude.hor`, `src/gameplay/view3d.rs` (new), `src/gameplay/physics3d.rs` (new), `src/gameplay/pipeline3d.rs` (new), `tests/gameplay3d_runtime.rs` (new)
- *Accepted when:* `host_binds_every_schema_entry`: nothing in 1I's table is missing at run time, and nothing at run time is missing from the table; `time_travel_3d_replays_to_the_same_digest`; `enum_parameter_accepts_a_bare_case`; `script_order_does_not_change_queries`; All 2D gameplay tests unchanged
- *Runs:* `cargo test -p horizon --features nanite --lib gameplay; cargo test -p horizon --test gameplay_runtime --test gameplay_u2; cargo test -p horizon --features nanite --test gameplay3d_runtime`

**2F. Hex 3D viewport.** Section 13.2 without gizmos: layer, navigation, picking, outline, Inspector rows for 3D fields.

- *Model:* Opus 5.6 Medium. *Needs:* 2A.
- *Owns:* `hex: Cargo.toml`, `hex: src/engine.rs`, `hex: src/engine/document.rs`, `hex: src/engine/inspector.rs`, `hex: src/engine/viewport3d.rs` (new), `hex: src/engine/camera3d.rs` (new), `hex: src/engine/world3d.rs` (new)
- *Accepted when:* `document_edit_updates_one_instance`; `fly_keys_do_not_switch_tools`; `frame_selection_fits_bounds`; `idle_viewport_requests_no_frames`
- *Runs:* `(hex) cargo test --lib engine`

**2G. 64-bit software raster and merge.** Section 5.5: S64 on a buffer, S64T on a texture, S32 as the fallback, the merge, and the size split. A written measurement of `sw_max_px` for each on Vulkan and DX12.

- *Model:* Opus 5.6 High. *Needs:* 0C, 1D, 1E.
- *Owns:* `crates/horizon-render3d/src/raster/software.rs` (new), `crates/horizon-render3d/src/raster/merge.rs` (new), `crates/horizon-render3d/src/wgsl/software.wgsl` (new), `crates/horizon-render3d/src/wgsl/software64.wgsl` (new), `crates/horizon-render3d/src/wgsl/software64_texture.wgsl` (new), `crates/horizon-render3d/src/wgsl/software32.wgsl` (new), `crates/horizon-render3d/src/wgsl/merge.wgsl` (new)
- *Accepted when:* `software_equals_hardware_except_at_edges`: under 0.1% of pixels; `no_holes_between_bins` on a shared-edge grid; `s32_forgets_pass_1`: a nearer cluster with a smaller id wins in pass 2; `two_runs_give_one_image`: 50 runs of each tier; `split_changes_no_coverage`: `sw_max_px` 0, 12, 24 and 48
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

### Wave 3: it looks right

The first wave where the image is the product. Each slot delivers reference images with its tests.

| Slot | Delivers | Model | Size | Needs |
|---|---|---|:-:|---|
| **3A** | Lights, sky, deferred | **Opus 5.6 High** | L | 2B |
| **3B** | Shadow pages | **Opus 5.6 High** | L | 1D, 1E |
| **3C** | Post chain | **Opus 5.6 High** | M | 2B |
| **3D** | Gizmos and blockout tools | **Opus 5.6 Medium** | L | 2F, 1G |
| **3E** | The default character | **Opus 5.6 Medium** | M | 2E, 2D |
| **3F** | CSG | **Opus 5.6 Medium** | L | 1G, 1B |

**3A. Lights, sky, deferred.** Sections 7.1 and 7.5 without fog, environment SH for `gi: sky`.

- *Model:* Opus 5.6 High. *Needs:* 2B.
- *Owns:* `crates/horizon-render3d/src/light/**` (new), `crates/horizon-render3d/src/sky/**` (new), `crates/horizon-render3d/src/wgsl/lights.wgsl` (new), `crates/horizon-render3d/src/wgsl/lighting.wgsl` (new), `crates/horizon-render3d/src/wgsl/sky.wgsl` (new)
- *Accepted when:* `light_masks_never_miss_a_light` against brute force; `white_furnace_loses_under_2_percent`; `brdf_matches_cpu_reference`
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**3B. Shadow pages.** Section 7.2.

- *Model:* Opus 5.6 High. *Needs:* 1D, 1E.
- *Owns:* `crates/horizon-render3d/src/shadow/**` (new), `crates/horizon-render3d/src/wgsl/shadow.wgsl` (new)
- *Accepted when:* `still_scene_draws_no_shadow_pages`; `moved_box_dirties_only_its_pages`; `shadow_matches_ray_cast` on 5,000 receivers outside the penumbra; `full_pool_degrades_without_holes`
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**3C. Post chain.** Section 7.6.

- *Model:* Opus 5.6 High. *Needs:* 2B.
- *Owns:* `crates/horizon-render3d/src/post/**` (new), `crates/horizon-render3d/src/wgsl/gtao.wgsl` (new), `crates/horizon-render3d/src/wgsl/taa.wgsl` (new), `crates/horizon-render3d/src/wgsl/bloom.wgsl` (new), `crates/horizon-render3d/src/wgsl/exposure.wgsl` (new), `crates/horizon-render3d/src/wgsl/tone_map.wgsl` (new)
- *Accepted when:* `still_camera_has_zero_motion`; `taa_converges_to_supersampled_reference`; `camera_cut_leaves_no_ghost`; `exposure_is_frame_rate_independent`
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**3D. Gizmos and blockout tools.** Section 11.2, gizmos of 13.2, the seeds of 11.4, surface snapping.

- *Model:* Opus 5.6 Medium. *Needs:* 2F, 1G.
- *Owns:* `hex: src/engine/gizmos3d.rs` (new), `hex: src/engine/blockout.rs` (new), `hex: src/engine/viewport3d.rs`, `hex: src/engine/scene_tree.rs`
- *Accepted when:* `pushing_a_face_keeps_the_opposite_face`; `one_drag_is_one_undo_step`; `snapping_lands_on_the_grid`
- *Runs:* `(hex) cargo test --lib engine`

**3E. The default character.** Section 12.1 and 12.2 as printed, `MannequinMotion.hor`, formatting with `hidl fmt`.

- *Model:* Opus 5.6 Medium. *Needs:* 2E, 2D.
- *Owns:* `src/assets3d/builtin/**` (new), `tests/character_controller_3d.rs` (new)
- *Accepted when:* `jump_reaches_its_height` within 2%; `coyote_and_buffer_windows_are_exact` to the tick; `crouch_stays_down_under_a_ceiling`; `replay_of_3600_ticks_is_bit_identical`; `view_toggle_keeps_yaw_and_pitch`
- *Runs:* `cargo test -p horizon --features nanite --test character_controller_3d; hidl check src/assets3d/builtin`

**3F. CSG.** Section 11.3.

- *Model:* Opus 5.6 Medium. *Needs:* 1G, 1B.
- *Owns:* `crates/horizon-blockout3d/src/csg/**` (new)
- *Accepted when:* `random_csg_stays_manifold`: 2,000 pairs, coplanar faces included; `volume_adds_up`: |A∪B| + |A∩B| = |A| + |B| within 1e-4; `doorway_cut_cooks_to_a_watertight_dag`
- *Runs:* `cargo test -p horizon-blockout3d`

### Wave 4: flagship features

| Slot | Delivers | Model | Size | Needs |
|---|---|---|:-:|---|
| **4B** | Reflections and glass | **Opus 5.6 High** | L | 3A, 3B, 4G |
| **4C** | Volumetric fog and aerial perspective | **Opus 5.6 High** | M | 3A, 3B, 4G |
| **4D** | Hex assets, visualisers, character command | **Opus 5.6 Medium** | L | 2C, 2F, 3E |
| **4E** | Packs and Publish | **Opus 5.6 Medium** | M | 1C, 2C |
| **4F** | 3D audio and live editing | **Opus 5.6 Medium** | M | 2D, 2E |
| **4G** | Light probes | **Opus 5.6 High** | L | 1I, 2A, 2C, 2D, 3A, 3B, 3C |

**Order:** 4G comes first, right after 3C and before what is left of 4B, because the indoor scene is the user's top wish. 4G builds the cube capture (`capture/`): six faces from a point, with their lower settings, and the scheduling of faces over frames. 4B's reflection probes use it and don't write their own. The glass of 4B needs none of this and may go on beside 4G.

**4B. Reflections and glass.** Sections 7.4 and 7.8. The cube capture comes from 4G.

- *Model:* Opus 5.6 High. *Needs:* 3A, 3B, 4G.
- *Owns:* `crates/horizon-render3d/src/probe/**` (new), `crates/horizon-render3d/src/glass/**` (new), `crates/horizon-render3d/src/wgsl/probe.wgsl` (new), `crates/horizon-render3d/src/wgsl/reflect.wgsl` (new), `crates/horizon-render3d/src/wgsl/glass.wgsl` (new)
- *Accepted when:* `box_projection_hits_the_wall`; `screen_trace_never_crosses_the_depth_buffer`; `two_glass_layers_composite_in_order`
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**4C. Volumetric fog and aerial perspective.** The fog and aerial rows of section 7.5.

- *Model:* Opus 5.6 High. *Needs:* 3A, 3B, 4G.
- *Owns:* `crates/horizon-render3d/src/fog/**` (new), `crates/horizon-render3d/src/wgsl/fog.wgsl` (new)
- *Accepted when:* `fog_transmittance_matches_the_integral`; `light_shaft_stops_at_a_shadow`; `still_fog_does_not_flicker` over 120 frames; `fog_in_a_closed_room_is_dark` inside a light probe volume
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**4D. Hex assets, visualisers, character command.** Sections 12.3, 13.1 and 13.4.

- *Model:* Opus 5.6 Medium. *Needs:* 2C, 2F, 3E.
- *Owns:* `hex: src/engine/models.rs` (new), `hex: src/engine/views3d.rs` (new), `hex: src/engine/character.rs` (new), `hex: src/engine/assets_dock.rs`, `hex: src/engine/thumbs.rs`, `hex: src/app/engine_mode.rs`, `crates/horizon-render3d/src/debug/**` (new), `crates/horizon-render3d/src/wgsl/debug.wgsl` (new)
- *Accepted when:* `duplicate_character_is_playable`: command to first moving tick, target 3 s; `second_copy_gets_new_names`; `dropped_glb_appears_without_setup`; `every_view_mode_draws`
- *Runs:* `cargo test -p horizon-render3d; (hex) cargo test --lib engine; the GPU tests`

**4E. Packs and Publish.** Section 13.5, and `dxcompiler.dll` with its licence beside a published Windows player.

- *Model:* Opus 5.6 Medium. *Needs:* 1C, 2C.
- *Owns:* `src/gameplay/project.rs`, `crates/horizon-content/src/pack_reader.rs` (new), `crates/horizon-content/src/lib.rs`, `hex: src/engine/publish.rs`, `hex: src/engine/publish/package.rs`, `hex: src/engine/publish/reach.rs`, `src/bin/horizon_player.rs`
- *Accepted when:* `published_game_starts_in_tier_1` on a machine whose `PATH` has no DXC; `published_game_streams_from_the_pack`; `opening_a_2_gib_pack_reads_only_its_index`; `existing_2d_packs_open_unchanged`
- *Runs:* `cargo test -p horizon-content; cargo test -p horizon --lib gameplay::project; (hex) cargo test --lib engine::publish`

**4F. 3D audio and live editing.** `AudioSource3D`, `AudioListener3D`, live edits of 3D fields and `pipeline3d` in a running game.

- *Model:* Opus 5.6 Medium. *Needs:* 2D, 2E.
- *Owns:* `crates/horizon-audio/src/spatial.rs`, `crates/horizon-audio/src/scene.rs`, `src/engine/local_bridge/authoring.rs`, `hex: src/engine/runtime.rs`, `hex: src/engine/pipeline.rs`
- *Accepted when:* `panning_follows_listener_rotation`; `live_edit_moves_one_entity`; 2D audio output unchanged
- *Runs:* `cargo test -p horizon-audio; (hex) cargo test --lib engine`

**4G. Light probes.** Section 7.3: the cube capture, the bake, the visibility bits, the asset, the component, the lookup and the command line. The second step (faces drawn while the game runs) starts only when the first is accepted, and its three goals are looked at again then. The Hex button comes last and waits for 2F.

- *Model:* Opus 5.6 High. *Needs:* 1I, 2A, 2C, 2D, 3A, 3B, 3C.
- *Owns:* `crates/horizon-render3d/src/capture/**` (new), `crates/horizon-render3d/src/gi/**`, `crates/horizon-render3d/src/wgsl/gi.wgsl`, `crates/horizon-render3d/src/wgsl/lighting.wgsl`, `crates/horizon-render3d/src/api.rs`, `src/components3d.rs`, `src/components3d/**`, `src/scene3d/extract.rs`, `src/assets3d/light_probes.rs` (new), `src/bin/horizon_bake.rs` (new), `hidl: rust/crates/hidl-compiler/src/gameplay/schema/d3.rs`, `hex: src/engine/light_probes.rs` (new)
- *Accepted when:* `closed_room_stays_dark`: under 0.5% of outside light at every pixel, through walls of 25, 20 and 10 cm, at round places and at odd ones, mirrored sky included; `thin_walls_of_a_large_mesh_stop_light`: the same limit in a house of 30 m that is one mesh with walls of 10 cm; `opened_door_lights_the_room`: baked with the door open, within 20% mean error of the path tracer. Baked with it shut, under 1% of that light; `cornell_box_matches_path_tracer`: within 15% mean error and 5% of the total light, with probes 0.5 m apart and 4 rounds; `probes_in_walls_move_or_switch_off`; `volume_edge_fades_without_a_step`; `same_scene_same_card_same_file`; `outside_every_volume_the_sky_is_used`; `light_probe_times`: the goals of section 7.3, measured and reported; Second step: `moved_door_changes_the_light` within 10% of a new bake after 120 frames, and never over its time budget
- *Runs:* `cargo test -p horizon-render3d; cargo test -p horizon --features nanite --lib; the GPU tests; horizon-bake on the Bistro room`
- *Reference:* the path tracer on the processor and the test rooms of `wip/4a` (`gi/tests.rs`). The limit for the Cornell box is wider than 4A's 10%, because probes stand in a grid and light between them is interpolated.

### Wave 5: proof

| Slot | Delivers | Model | Size | Needs |
|---|---|---|:-:|---|
| **5A** | Solstice Citadel | **Opus 5.6 Medium** | L | all of wave 4 |
| **5C** | Performance | **Opus 5.6 High** | L | 2G, 3B, 4E |
| **5D** | Guides | **Opus 5.6 Medium** | S | 2E, 3E |

**5A. Solstice Citadel.** Section 14.

- *Model:* Opus 5.6 Medium. *Needs:* all of wave 4.
- *Owns:* `hex: samples/solstice_citadel_3d/**` (new), `crates/horizon-mesh3d/src/generate/**` (new), `hex: src/hidl_project/model/samples.rs`
- *Accepted when:* `citadel_checks_clean`; `citadel_headless_3600_ticks`; `citadel_replay_verifies`; A scripted fly-through that saves 12 reference images
- *Runs:* `hidl check samples/solstice_citadel_3d; horizon-player --headless 3600`

**5C. Performance.** The gates of section 16, with the reports that explain them. Changes stay inside the four listed modules.

- *Model:* Opus 5.6 High. *Needs:* 2G, 3B, 4E.
- *Owns:* `tests/nanite_budget.rs` (new), `examples/citadel_bench/**` (new), `crates/horizon-render3d/src/cull/**`, `crates/horizon-render3d/src/raster/hardware.rs`, `crates/horizon-render3d/src/raster/mesh.rs`, `crates/horizon-render3d/src/raster/vertex.rs`, `crates/horizon-render3d/src/raster/software.rs`, `crates/horizon-render3d/src/raster/merge.rs`, `crates/horizon-render3d/src/shadow/**`, `crates/horizon-render3d/src/stream/**`
- *Accepted when:* All gates of section 16
- *Runs:* `cargo run --release --example citadel_bench; cargo test -p horizon --features nanite --test nanite_budget`

**5D. Guides.** Guides for artists and scripters.

- *Model:* Opus 5.6 Medium. *Needs:* 2E, 3E.
- *Owns:* `docs/nanite/**` (new)
- *Accepted when:* Every code block in the guides runs in a test
- *Runs:* `the test that runs the guides`

### Wave 6: hardening

One slot at a time, in this order unless wave 5's measurements say otherwise.

| Slot | Delivers | Model | Size | Needs |
|---|---|---|:-:|---|
| **6A** | Adversarial review of the renderer | **Opus 5.6 High** | M | all of wave 5 |
| **6B** | Device loss, resize, monitors | **Opus 5.6 Medium** | M | 6A |
| **6C** | Browser build | **Opus 5.6 Medium** | M | 6A |
| **6D** | Skinned meshes, foliage sway | **Opus 5.6 High** | L | 6A |
| **6E** | Shadow occlusion, `shadow_only` | **Opus 5.6 High** | M | 6D |
| **6F** | Bit-packed vertices | **Opus 5.6 High** | L | 6D |
| **6G** | `nanite` joins `default` | **Opus 5.6 Medium** | S | 6B, 6C, 6E |

**6A. Adversarial review of the renderer.** By an agent that wrote none of it: pass order, resource states, every overflow path, every capacity. It writes findings and changes no code. The integrator sends each finding to the owner of the file.

- *Model:* Opus 5.6 High. *Needs:* all of wave 5.
- *Owns:* `docs/nanite/review.md` (new)
- *Accepted when:* Each finding names a file, a line and a way to make it happen
- *Runs:* `none, it writes a report`

**6B. Device loss, resize, monitors.** Device loss, minimise, resize and a move between monitors with different scale, all in a 3D scene.

- *Model:* Opus 5.6 Medium. *Needs:* 6A.
- *Owns:* `src/engine.rs`, `src/platform.rs`, `src/platform/stock_player.rs`, `crates/horizon-render3d/src/renderer.rs`, `hex: src/engine/viewport3d.rs`
- *Accepted when:* `lost_device_returns_to_the_same_image`; `minimise_and_resize_100_times` with no growth in memory
- *Runs:* `the GPU tests, on Vulkan and DX12`

**6C. Browser build.** Tier 2 in WebGPU: pages by HTTP range, `gi: sky`, hardware raster.

- *Model:* Opus 5.6 Medium. *Needs:* 6A.
- *Owns:* `crates/horizon-render3d/src/stream/**`, `web/build.ps1`, `web/build.sh`, `web/index.html`, `web/verify-browser.cjs`
- *Accepted when:* `citadel_opens_in_a_browser`; No request for an optional feature
- *Runs:* `web/verify-browser.cjs`

**6D. Skinned meshes, foliage sway.** Section 4.9.

- *Model:* Opus 5.6 High. *Needs:* 6A.
- *Owns:* `crates/horizon-mesh3d/src/import/**`, `crates/horizon-nanite/src/skin.rs` (new), `crates/horizon-nanite/src/format.rs`, `crates/horizon-render3d/src/wgsl/geometry.wgsl`, `crates/horizon-render3d/src/wgsl/mesh.wgsl`, `crates/horizon-render3d/src/wgsl/raster.wgsl`, `crates/horizon-render3d/src/wgsl/software.wgsl`, `crates/horizon-render3d/src/wgsl/resolve.wgsl`
- *Accepted when:* `grown_bounds_hold_every_pose` over 500 clips and times; `skinned_mesh_equals_cpu_reference`; `motion_vectors_follow_the_bones`
- *Runs:* `cargo test -p horizon-mesh3d -p horizon-nanite -p horizon-render3d; the GPU tests`

**6E. Shadow occlusion, `shadow_only`.** HZB culling for shadow views, and a mesh that only casts, so the first-person player has a shadow.

- *Model:* Opus 5.6 High. *Needs:* 6D.
- *Owns:* `crates/horizon-render3d/src/shadow/**`, `crates/horizon-render3d/src/wgsl/shadow.wgsl`, `src/components3d/**`, `src/assets2d/builtins.rs`, `hidl: rust/crates/hidl-compiler/src/gameplay/schema/d3.rs`, `src/assets3d/builtin/**`
- *Accepted when:* `shadow_occlusion_changes_no_texel`; `first_person_player_casts_a_shadow`
- *Runs:* `cargo test -p horizon-render3d; the GPU tests`

**6F. Bit-packed vertices.** Only if 5C finds the geometry heap to be the limit. A new `.hmesh` version, so caches rebuild themselves.

- *Model:* Opus 5.6 High. *Needs:* 6D.
- *Owns:* `crates/horizon-nanite/src/format.rs`, `crates/horizon-nanite/src/cook.rs`, `crates/horizon-nanite/src/page.rs`, `crates/horizon-render3d/src/wgsl/geometry.wgsl`
- *Accepted when:* `packed_vertices_decode_to_the_same_bits`; `bytes_a_triangle` falls by at least 30%
- *Runs:* `cargo test -p horizon-nanite -p horizon-render3d; the GPU tests`

**6G. `nanite` joins `default`.** The feature switch itself is one line in the root manifest, made by the integrator with this slot's evidence.

- *Model:* Opus 5.6 Medium. *Needs:* 6B, 6C, 6E.
- *Owns:* `docs/nanite/**`, `README.md`
- *Accepted when:* All gates of section 16 on the default build; The 2D suites and golden images unchanged
- *Runs:* `the whole workspace, by the integrator`

---

## 16. Gates

Measured by slot 5C with `examples/citadel_bench` on the owner's machine: a fixed 60-second camera path, release build, 2560 × 1440, after a 10-second warm-up. Every report states adapter, driver, backend, `Caps3D` and which raster paths ran. The run is made three times: tier 1 on DX12, tier 1 on Vulkan, and tier 2.

| Gate | Pass |
|---|---|
| Frame time, default settings, tier 1 | 95th percentile ≤ 8.33 ms |
| The same view in both tiers | Under 0.1% of pixels differ |
| Culling, GPU | ≤ 0.6 ms with 100,000 instances |
| Virtual scene size | ≥ 1 billion instanced triangles in the gallery view |
| CPU, render thread, 3D recording | ≤ 0.5 ms, and within 10% between 100 and 100,000 still instances |
| CPU, extraction | ≤ 0.3 ms with 2,000 moving entities |
| Horizon's own allocations a frame, warm | 0 in extraction, upload and pass set-up |
| Allocations of the whole frame, wgpu included | The same count with 100 and with 100,000 instances |
| Missing pixels in the fly-through | 0 against the no-occlusion reference |
| Streaming | No page over budget for more than 500 ms after a teleport |
| Citadel, open to first image | ≤ 2 s from a warm cache |
| Simulation tick, sample level | ≤ 2 ms |
| Replay | 3,600 ticks verify bit for bit, and give the same digest in the VM, JIT and AOT |
| HIDL | `hidl check` exits with 0 on every 3D script, with nothing stubbed |
| 2D regression | Existing suites and golden images unchanged |

The allocation gates use what the workspace already has, `measure_thread_allocations` behind `allocation-counts`.

---

## 17. Risks

| # | Risk | Sign | Answer |
|---|---|---|---|
| R1 | `meshopt` is C++ and does not run in the browser build | A cook is requested on wasm32 | Cooking is native only. Browser games load cooked `.hmesh` files |
| R2 | wgpu's mesh shaders are experimental: naga or driver bugs on cards nobody tried | A pipeline fails to compile, or the image differs between tiers | `request_3d` falls back to vertex pulling and logs why. The tiers are compared in every GPU test. wgpu stays pinned to 31.0.1 until the tests pass on a newer one |
| R3 | Mesh shaders are slower than vertex pulling, as in the small-cluster trial | 5C: hardware raster over budget | Choose per adapter through `Settings3D::hardware_raster`. Raise `sw_max_px`, then `threshold_px` |
| R4 | Light leaks through thin walls between light probes | `closed_room_stays_dark` fails | Visibility bits, probes moved out of walls, then half the spacing of the bits (section 7.3) |
| R5 | Rapier results differ after a restore | 1F's bit-exact test | Rebuild both worlds from the same canonical state at every snapshot |
| R6 | Snapshots with physics are too large for 128 history entries | Memory of the time-travel ring | Static shapes by hash (section 9.4), then a full copy every 8 ticks with replay between |
| R7 | wgpu validation cost of many small indirect dispatches | Render thread over 0.5 ms | Fewer BVH levels by a wider root. Compare with `WGPU_VALIDATION_INDIRECT_CALL=0` before deciding |
| R8 | Files move while 2D polish goes on | Merge conflicts in `engine.rs`, `host.rs` | Waves 0 and 2 start from a commit at which the 2D agents have finished |
| R10 | `dxcompiler.dll` is missing or blocked on a player's machine | The log says tier 2 on a modern card | The game still runs. 4E's test starts a published build on a clean `PATH` |
| R11 | HIDL's VM, JIT and AOT disagree in a last bit | `tiers_agree_on_every_spatial_op` | The reference in `hidl-std` decides. No fused operations, ordered sums, soft-float trigonometry |
| R12 | Work is lost with no version control | A merged file misses someone's edit | Section 15.4: base copies, a three-way merge and a backup of each file before it is replaced |
| R9 | Unlucky views overflow the visible list | `C_OVERFLOW` set | Coarser threshold within 3 frames, then a larger buffer. Those frames can miss clusters, and the counter says so |

---

## Appendix A: what was checked

| Check | Result |
|---|---|
| WGSL modules in this document, with the common module in front, through the workspace's `wgsl-check` (naga 31.0.1) | Eleven modules validate. `mesh` needs mesh shaders, `software64` and `software64_texture` 64-bit atomics, and the other eight pass with no optional capability |
| Task + mesh, vertex pulling, S64, S32, `cs_make_args` and the merge, run on an RTX 3060 (driver 32.0.16.2114) with Vulkan and with DX12 + DXC 1.9.2602 | They run and agree as reported in section 5.5 |
| The same program on DX12 with FXC | No mesh shaders and no 64-bit atomics are offered. Vertex pulling and S32 run |
| DXC with only `dxcompiler.dll` at the given path | Works |
| `q * q` as `F32X4` through Cranelift 0.138 on x86-64 | 30 instructions, 2,000,000 products equal to the last bit |
| `gpu.rs` compiled by `rustc` in a scratch folder with its size assertions | Passes |
| WGSL struct sizes from the alignment rules, against the Rust sizes | Equal for every shared struct that appears in both |
| Barycentric derivatives against central differences, 20,000 triangles | Largest relative difference 4·10⁻⁶ |
| Projected error on 20,000 random nested spheres | Never smaller for the parent |
| HZB level rule on 200,000 spans | Never more than 2 texels an axis |
| Integer edge rules on 120 random grids | Every pixel covered exactly once |
| `CharacterController3D.hor` through today's `hidl check` | Clean, apart from `length`, `quat` and `physics3d`, which this plan adds. Exit code 0 with stand-ins |
| 3D scene and prefab against a copy of `DocumentV2`'s grammar | Both parse, with `3d` accepted in the header |
| File ownership of the slots, 44 at the time and 43 now, with 4G not checked yet | No two slots share a file unless one waits for the other. Every file marked as existing was found on 22 December, and no list covers a folder of existing files with `/**` |

The GPU and Cranelift trials were small programs in a scratch folder, compiled with plain `rustc` against libraries already in the shared build folder. `cargo` was never run, and nothing in the Horizon, Hex or HIDL trees was changed.

**Still unproven:**

- Culling, HZB, resolve, classification, lights and every later pass have never run on a GPU. Only the raster half of section 5 has.
- AMD, Intel and Qualcomm cards, Metal, and S64 on a texture (S64T).
- The masked bin in a mesh shader, and mesh shaders drawing shadow pages.
- Raster speed on real meshes. The trial drew one cluster many times. Later runs, while other agents used the machine, were noisy and are not in the table.
- `mat4`, `slerp` and the calls into `libm` in Cranelift, and SIMD on ARM.
- All frame budgets, cook times and memory sizes, which are targets or arithmetic.
- The Rust and PowerShell snippets outside section 3.1. They are sketches and have not been compiled or run.

## Appendix B: sources

- [Scthe/nanite-webgpu](https://github.com/Scthe/nanite-webgpu)
- three.js [WebGPU meshlets](https://threejs.org/examples/webgpu_meshlets.html) and [meshlet materials](https://threejs.org/examples/webgpu_meshlets_materials.html)
- Bevy: [virtual geometry in 0.16](https://jms55.github.io/posts/2025-03-27-virtual-geometry-bevy-0-16) and its [meshlet module](https://docs.rs/bevy_pbr/latest/src/bevy_pbr/meshlet/mod.rs.html)
- Rapier: [determinism](https://rapier.rs/docs/user_guides/rust/determinism/), [serialization](https://rapier.rs/docs/user_guides/rust/serialization), [issue 910](https://github.com/dimforge/rapier/issues/910)
- wgpu and naga 31.0.1, read from the local cargo registry: `ExperimentalFeatures`, `EXPERIMENTAL_MESH_SHADER`, the DX12 and Vulkan feature detection, naga's mesh writers. Upstream: [mesh shading, wgpu #7197](https://github.com/gfx-rs/wgpu/issues/7197), [64-bit atomics on Intel, #8666](https://github.com/gfx-rs/wgpu/issues/8666)
- HIDL's compiler, runtime, native and language-server crates in `D:\Dev\rust\hidl\rust`
