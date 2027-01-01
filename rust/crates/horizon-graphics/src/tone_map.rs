//! The curves that bring a picture brighter than the display down to it, shared by everything that
//! has one: the lit pass of `horizon-lighting` and the exposure effect of the 2D pipeline.
//!
//! The 2D pipeline works on display referred colours, so a curve takes the colour to linear light,
//! maps it and takes it back. [`ToneMap::None`] is no curve at all: whoever draws keeps the
//! shoulder it always had.
//!
//! The 3D pipeline already has linear light, so it starts at the second step with `tone_map_linear`.

use glam::{Mat3, Vec3};

/// Which curve maps bright colours into what the display can show.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[repr(u8)]
pub enum ToneMap {
    /// Colours stay as they are up to the shoulder of the pass that draws them.
    #[default]
    None = 0,
    /// Extended Reinhard with a white point of 4: soft, never quite reaches white.
    Reinhard = 1,
    /// The fitted ACES film curve: contrast in the middle, highlights that go to white.
    Aces = 2,
    /// AgX: gentle highlights that lose colour as film does, with some contrast around middle grey. Its base curve
    /// alone is meant to be graded afterwards, and looks flat and chalky without that.
    Agx = 3,
}

impl ToneMap {
    pub const ALL: [Self; 4] = [Self::None, Self::Reinhard, Self::Aces, Self::Agx];

    /// The name scenes and scripts write.
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Reinhard => "reinhard",
            Self::Aces => "aces",
            Self::Agx => "agx",
        }
    }

    /// The curve of a name, in any case. `None` for a name there is no curve of.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.name().eq_ignore_ascii_case(name.trim()))
    }

    /// The same maths as `tone_map` of [`TONE_MAP_WGSL`], for tests and for tools without a GPU.
    pub fn apply(self, color: Vec3) -> Vec3 {
        if self == Self::None {
            return color;
        }
        self.apply_linear(color.max(Vec3::ZERO).powf(2.2))
    }

    /// A scene can contain many stops above display white. Roll off the
    /// brightest channel and preserve the colour ratios before the fitted
    /// ACES curve, which otherwise clips all channels above 7.24 to white.
    pub fn apply_scene_linear(self, mut light: Vec3) -> Vec3 {
        let peak = light.max_element();
        if self == Self::Aces && peak > 1.5 {
            let excess = peak - 1.5;
            light *= (1.5 + 4.5 * excess / (4.5 + excess)) / peak;
        }
        self.apply_linear(light)
    }

    /// Linear light to display values, the same maths as `tone_map_linear` of [`TONE_MAP_WGSL`].
    /// [`ToneMap::None`] cuts the light off at white. `light` is not negative.
    pub fn apply_linear(self, light: Vec3) -> Vec3 {
        let mapped = match self {
            Self::None => light,
            Self::Reinhard => light * (Vec3::ONE + light / 16.0) / (Vec3::ONE + light),
            Self::Aces => {
                (light * (light * 2.51 + 0.03)) / (light * (light * 2.43 + 0.59) + 0.14)
            }
            Self::Agx => {
                let logs = (AGX_IN * light)
                    .max(Vec3::splat(1e-10))
                    .to_array()
                    .map(|v| (v.log2() + 12.47393) / 16.5)
                    .map(|v| (AGX_GREY + (v - AGX_GREY) * AGX_CONTRAST).clamp(0.0, 1.0));
                let x = Vec3::from_array(logs);
                let (x2, x4) = (x * x, x * x * x * x);
                let curve = x4 * x2 * 15.5 - x4 * x * 40.14 + x4 * 31.96 - x2 * x * 6.868
                    + x2 * 0.4298
                    + x * 0.1191
                    - 0.00232;
                // The curve already ends in display values.
                return (AGX_OUT * curve).clamp(Vec3::ZERO, Vec3::ONE);
            }
        };
        mapped.clamp(Vec3::ZERO, Vec3::ONE).powf(1.0 / 2.2)
    }
}

/// Where a grey of 0.18 lies between the darkest and the brightest light that AgX knows.
const AGX_GREY: f32 = 0.60606;
/// How much further from it everything else gets. 1 is the base curve. `TONE_MAP_WGSL` has both numbers too.
const AGX_CONTRAST: f32 = 1.2;

const AGX_IN: Mat3 = Mat3::from_cols_array(&[
    0.842479, 0.0423283, 0.0423757, 0.0784336, 0.878469, 0.0784336, 0.0792237, 0.0791661, 0.879143,
]);
const AGX_OUT: Mat3 = Mat3::from_cols_array(&[
    1.19688, -0.0528969, -0.0529716, -0.0980209, 1.1519, -0.0980435, -0.0990298, -0.0989612,
    1.15107,
]);

/// `fn tone_map(color: vec3<f32>, kind: u32) -> vec3<f32>`, with `kind` the number of a
/// [`ToneMap`]. Prepend it to a shader that maps colours.
///
/// `fn tone_map_linear(light: vec3<f32>, kind: u32) -> vec3<f32>` takes linear light instead, for HDR
/// pictures, and gives display values as well. Its kind 0 cuts the light off at white. `light` is not
/// negative.
pub const TONE_MAP_WGSL: &str = r#"
fn tone_map(color: vec3<f32>, kind: u32) -> vec3<f32> {
    if (kind == 0u) { return color; }
    return tone_map_linear(pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2)), kind);
}
fn tone_map_scene_linear(input_light: vec3<f32>, kind: u32) -> vec3<f32> {
    var light = input_light;
    if kind == 2u {
        let peak = max(light.r,max(light.g,light.b));
        if peak > 1.5 {
            let excess = peak - 1.5;
            light *= (1.5 + 4.5 * excess / (4.5 + excess)) / peak;
        }
    }
    return tone_map_linear(light,kind);
}

fn tone_map_linear(light: vec3<f32>, kind: u32) -> vec3<f32> {
    var mapped = light;
    if (kind == 1u) {
        mapped = light * (1.0 + light / 16.0) / (1.0 + light);
    } else if (kind == 2u) {
        mapped = (light * (light * 2.51 + 0.03)) / (light * (light * 2.43 + 0.59) + 0.14);
    } else if (kind != 0u) {
        let to_agx = mat3x3<f32>(
            vec3<f32>(0.842479, 0.0423283, 0.0423757),
            vec3<f32>(0.0784336, 0.878469, 0.0784336),
            vec3<f32>(0.0792237, 0.0791661, 0.879143),
        );
        let from_agx = mat3x3<f32>(
            vec3<f32>(1.19688, -0.0528969, -0.0529716),
            vec3<f32>(-0.0980209, 1.1519, -0.0980435),
            vec3<f32>(-0.0990298, -0.0989612, 1.15107),
        );
        let logs = log2(max(to_agx * light, vec3<f32>(1e-10)));
        // Contrast around middle grey, which stays where it is.
        let x = clamp(0.60606 + ((logs + 12.47393) / 16.5 - 0.60606) * 1.2, vec3<f32>(0.0), vec3<f32>(1.0));
        let x2 = x * x;
        let x4 = x2 * x2;
        let curve = 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x
            + 0.4298 * x2 + 0.1191 * x - 0.00232;
        // The curve already ends in display values.
        return clamp(from_agx * curve, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return pow(clamp(mapped, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_rise_stay_in_range_and_keep_black() {
        for kind in [ToneMap::Reinhard, ToneMap::Aces, ToneMap::Agx] {
            assert!(kind.apply(Vec3::ZERO).max_element() < 0.02, "{kind:?}");
            let mut last = -1.0;
            for step in 0..=80 {
                let mapped = kind.apply(Vec3::splat(step as f32 * 0.05)).x;
                assert!((0.0..=1.0).contains(&mapped), "{kind:?} {mapped}");
                assert!(mapped >= last - 2e-3, "{kind:?} falls at {step}");
                last = mapped;
            }
            assert!(last > 0.85, "{kind:?} is dark at the top: {last}");
        }
        assert_eq!(ToneMap::None.apply(Vec3::splat(3.0)), Vec3::splat(3.0));
    }

    /// Without it a street at noon looked as if through a dusty window.
    #[test]
    fn agx_has_contrast_and_leaves_middle_grey_where_it_is() {
        let shown = |light: f32| ToneMap::Agx.apply_linear(Vec3::splat(light)).y;
        assert!((shown(0.18) - 0.497).abs() < 0.003, "{}", shown(0.18));
        // Two stops down and two up. The base curve has 0.266 and 0.738 there.
        let (dark, bright) = (shown(0.045), shown(0.72));
        assert!((0.21..0.24).contains(&dark) && (0.77..0.80).contains(&bright), "{dark} {bright}");
    }

    #[test]
    fn hdr_lights_keep_their_chroma_above_display_white() {
        let warm = Vec3::new(1000., 460., 120.);
        assert_eq!(ToneMap::Aces.apply_linear(warm), Vec3::ONE);
        let output = ToneMap::Aces.apply_scene_linear(warm);
        assert!(output.x > 0.98 && output.x > output.y && output.y > output.z + 0.1, "{output}");
        let mid = Vec3::new(1.5, 0.58, 0.18);
        assert_eq!(ToneMap::Aces.apply_scene_linear(mid), ToneMap::Aces.apply_linear(mid));
        for curve in [ToneMap::None, ToneMap::Reinhard, ToneMap::Agx] {
            assert_eq!(curve.apply_scene_linear(warm), curve.apply_linear(warm));
        }
    }

    #[test]
    fn names_round_trip() {
        for kind in ToneMap::ALL {
            assert_eq!(ToneMap::parse(&kind.name().to_uppercase()), Some(kind));
        }
        assert_eq!(ToneMap::parse("filmic"), None);
    }

    /// `ToneMap::apply` as it was before linear light had a function of its own.
    fn apply_before(kind: ToneMap, color: Vec3) -> Vec3 {
        let light = color.max(Vec3::ZERO).powf(2.2);
        let mapped = match kind {
            ToneMap::None => return color,
            ToneMap::Reinhard => light * (Vec3::ONE + light / 16.0) / (Vec3::ONE + light),
            ToneMap::Aces => {
                (light * (light * 2.51 + 0.03)) / (light * (light * 2.43 + 0.59) + 0.14)
            }
            ToneMap::Agx => unreachable!("it has got its contrast since"),
        };
        mapped.clamp(Vec3::ZERO, Vec3::ONE).powf(1.0 / 2.2)
    }

    /// Colours below, inside and far above the display range, 24 steps a channel.
    fn samples() -> Vec<Vec3> {
        let step = |i: usize| match i {
            0 => -0.25,
            1 => 0.0,
            2 => 1.0,
            23 => 60.0,
            i => (i as f32 * 0.137).powi(2),
        };
        (0..24 * 24 * 24)
            .map(|i| Vec3::new(step(i % 24), step(i / 24 % 24), step(i / 576)))
            .collect()
    }

    fn bits(v: Vec3) -> [u32; 3] {
        v.to_array().map(f32::to_bits)
    }

    #[test]
    fn tone_map_2d_is_bit_identical() {
        for kind in [ToneMap::None, ToneMap::Reinhard, ToneMap::Aces] {
            for color in samples() {
                assert_eq!(bits(kind.apply(color)), bits(apply_before(kind, color)), "{kind:?} {color}");
            }
        }
    }

    #[test]
    fn linear_light_skips_only_the_first_step() {
        for kind in [ToneMap::Reinhard, ToneMap::Aces, ToneMap::Agx] {
            let light = Vec3::new(0.18, 1.0, 7.5);
            let display = light.powf(1.0 / 2.2);
            assert!(kind.apply(display).abs_diff_eq(kind.apply_linear(light), 1e-5), "{kind:?}");
        }
        // No curve is still a picture for the display: white stays white and brighter light is cut.
        let mapped = ToneMap::None.apply_linear(Vec3::new(0.0, 0.5, 9.0));
        assert!(mapped.abs_diff_eq(Vec3::new(0.0, 0.5f32.powf(1.0 / 2.2), 1.0), 1e-6));
    }

    /// `TONE_MAP_WGSL` as it was before.
    #[cfg(not(target_arch = "wasm32"))]
    const BEFORE_WGSL: &str = r#"
fn tone_map(color: vec3<f32>, kind: u32) -> vec3<f32> {
    if (kind == 0u) { return color; }
    let light = pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2));
    var mapped = light;
    if (kind == 1u) {
        mapped = light * (1.0 + light / 16.0) / (1.0 + light);
    } else {
        mapped = (light * (light * 2.51 + 0.03)) / (light * (light * 2.43 + 0.59) + 0.14);
    }
    return pow(clamp(mapped, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
}
"#;

    /// Runs `function` over the samples with every kind and returns the bits it gives.
    #[cfg(not(target_arch = "wasm32"))]
    async fn on_the_gpu(gpu: &crate::GraphicsDevice, library: &str, function: &str) -> Vec<u32> {
        let source = format!(
            "{library}
             @group(0) @binding(0) var<storage, read> colors: array<vec4<f32>>;
             @group(0) @binding(1) var<storage, read_write> mapped: array<vec4<u32>>;
             @compute @workgroup_size(64)
             fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
                 if id.x >= arrayLength(&colors) {{ return; }}
                 let color = {function}(colors[id.x].rgb, id.y);
                 mapped[id.y * arrayLength(&colors) + id.x] = vec4<u32>(bitcast<vec3<u32>>(color), 0u);
             }}"
        );
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("tone map test"),
            source: horizon_gpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: None,
            compilation_options: Default::default(),
            cache: crate::pipeline_store::of(&gpu.device).cache(),
        });
        let colors: Vec<[f32; 4]> = samples().iter().map(|c| c.extend(0.0).to_array()).collect();
        let bytes: &[u8] = bytemuck::cast_slice(&colors);
        let buffer = |size: usize, usage| {
            gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: None,
                size: size as u64,
                usage: horizon_gpu::BufferUsages::STORAGE | usage,
                mapped_at_creation: false,
            })
        };
        let input = buffer(bytes.len(), horizon_gpu::BufferUsages::COPY_DST);
        let output = buffer(bytes.len() * 4, horizon_gpu::BufferUsages::COPY_SRC);
        gpu.queue.write_buffer(&input, 0, bytes);
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                horizon_gpu::BindGroupEntry { binding: 0, resource: input.as_entire_binding() },
                horizon_gpu::BindGroupEntry { binding: 1, resource: output.as_entire_binding() },
            ],
        });
        let mut encoder = gpu.encoder("tone map test");
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups((colors.len() as u32).div_ceil(64), 4, 1);
        }
        gpu.submit(encoder);
        let bytes = gpu.read_buffer(&output, 0, output.size()).await.unwrap();
        bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
    }

    /// With the compiler 2D programs have, with DXC where it is found, and with Vulkan.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "requires a WebGPU adapter"]
    fn tone_map_2d_is_bit_identical_on_the_gpu() {
        assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
        let vulkan = || {
            let mut desc = horizon_gpu::InstanceDescriptor::new_without_display_handle();
            // On macOS Metal is the only API there is.
            desc.backends =
                if cfg!(target_os = "macos") { horizon_gpu::Backends::METAL } else { horizon_gpu::Backends::VULKAN };
            horizon_gpu::Instance::new(desc)
        };
        let instances: [fn() -> horizon_gpu::Instance; 3] =
            [crate::GraphicsDevice::instance, crate::GraphicsDevice::instance_3d, vulkan];
        for instance in instances {
            pollster::block_on(async {
                let gpu = crate::GraphicsDevice::request(&instance(), None).await.unwrap();
                let before = on_the_gpu(&gpu, BEFORE_WGSL, "tone_map").await;
                let after = on_the_gpu(&gpu, TONE_MAP_WGSL, "tone_map").await;
                assert_eq!(before.len(), samples().len() * 16);
                // AgX is the last one and has got its contrast since.
                let same = samples().len() * 4 * 3;
                let differ = before[..same].iter().zip(&after).filter(|(a, b)| a != b).count();
                assert_eq!(differ, 0, "{:?}", gpu.adapter.get_info().backend);

                // The shader and the CPU agree on linear light too.
                let linear = on_the_gpu(&gpu, TONE_MAP_WGSL, "tone_map_linear").await;
                let samples = samples();
                for (at, got) in linear.chunks_exact(4).enumerate() {
                    let light = samples[at % samples.len()];
                    if light.min_element() < 0.0 {
                        continue;
                    }
                    let kind = ToneMap::ALL[at / samples.len()];
                    let got = Vec3::from_array([got[0], got[1], got[2]].map(f32::from_bits));
                    assert!(got.abs_diff_eq(kind.apply_linear(light), 2e-3), "{kind:?} {light} {got}");
                }
            });
        }
    }
}
