use super::*;
use crate::components3d::{Gi3D, Switch3D, Upscaling3D};

pub(super) const PRESETS: [(Quality3D, &str); 5] = [
    (Quality3D::Auto, "Auto"),
    (Quality3D::Performance, "Performance"),
    (Quality3D::Balanced, "Balanced"),
    (Quality3D::Quality, "Quality"),
    (Quality3D::Cinematic, "Cinematic"),
];

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum Row {
    Scale,
    Detail,
    Textures,
    Shadows,
    Foliage,
    Fog,
    Gi,
    Reflections,
    Contact,
    Ambient,
    Bloom,
    Aa,
    Sun,
    RayReflections,
    RayOcclusion,
    RayLocal,
    RtxGi,
    Reach,
    Geometry,
    Cache,
    History,
    Cells,
    Reconstruction,
    Latency,
    Limit,
    Generation,
    Warp,
    ViewWarp,
    WarpLimit,
    Denoise,
    Model,
    NisSharpness,
    Vibrance,
    Boost,
}

use Row::*;
pub(super) const SECTIONS: [(&str, &[Row]); 4] = [
    ("Quality", &[Scale, Detail, Textures, Shadows, Foliage, Fog, NisSharpness]),
    ("Lighting", &[Gi, Reflections, Contact, Ambient, Bloom, Aa, Vibrance, Boost]),
    ("Ray tracing", &[Sun, RtxGi, RayLocal, RayReflections, RayOcclusion, Reach, Geometry, Cache, History, Cells]),
    ("Display", &[Reconstruction, Latency, Limit, Generation, Warp, WarpLimit, Denoise, Model]),
];

pub(super) const VIEWPORT: [(&str, &[Row]); 4] = [
    ("Quality", &[Detail, Textures, Shadows, Foliage, Fog, NisSharpness]),
    ("Lighting", &[Gi, Reflections, Contact, Ambient, Bloom, Vibrance, Boost]),
    SECTIONS[2],
    ("Camera", &[Reconstruction, Scale, Aa, ViewWarp, WarpLimit, Denoise, Model]),
];

pub(super) const METAL_DISPLAY: [(&str, &[Row]); 4] = [
    ("Quality", &[Scale, Detail, Textures, Shadows, Foliage, Fog]),
    ("Lighting", &[Gi, Reflections, Contact, Ambient, Bloom, Aa]),
    ("Ray tracing", &[Sun, RayLocal, RayReflections, RayOcclusion, Reach, Geometry]),
    ("Display", &[Reconstruction, Generation, Warp, WarpLimit]),
];

pub(super) const METAL_VIEWPORT: [(&str, &[Row]); 4] = [
    ("Quality", &[Detail, Textures, Shadows, Foliage, Fog]),
    ("Lighting", &[Gi, Reflections, Contact, Ambient, Bloom]),
    METAL_DISPLAY[2],
    ("Camera", &[Reconstruction, Scale, Aa, ViewWarp, WarpLimit]),
];

fn supported(value: Upscaling3D, caps: &Support) -> bool {
    use Upscaling3D::*;
    match value {
        Auto | Native => true,
        NisSharpen | NisQuality | NisPerformance => caps.nis.is_none(),
        MetalFxSpatial | MetalFxSpatialPerformance => caps.metal_fx_spatial,
        MetalFxQuality | MetalFxPerformance => caps.metal_fx_temporal,
        MetalFxDenoised | MetalFxDenoisedPerformance => caps.metal_fx_denoised,
        _ => caps.dlss.is_none(),
    }
}

pub(super) fn step<T: Copy + PartialEq>(value: &mut T, choices: &[(T, &'static str)], delta: i32) -> &'static str {
    let at = choices.iter().position(|&(v, _)| v == *value);
    if delta == 0 {
        return at.map_or("Custom", |i| choices[i].1);
    }
    let next = (at.map_or(if delta > 0 { -1 } else { 0 }, |i| i as i32) + delta).rem_euclid(choices.len() as i32);
    let (v, s) = choices[next as usize];
    *value = v;
    s
}

impl Row {
    pub(super) fn name(self) -> &'static str {
        match self {
            Scale => "Render scale",
            Detail => "Geometry",
            Textures => "Textures",
            Shadows => "Shadow maps",
            Foliage => "Foliage",
            Fog => "Volumetric fog",
            Gi => "Indirect lighting",
            Reflections => "Reflections",
            Contact => "Contact shadows",
            Ambient => "Ambient occlusion",
            Bloom => "Bloom",
            Aa => "Temporal AA",
            Sun => "Ray-traced sun",
            RayReflections => "Ray-traced reflections",
            RayOcclusion => "Ray-traced occlusion",
            RayLocal => "Ray-traced local shadows",
            RtxGi => "NVIDIA RTXGI",
            Reach => "Ray distance",
            Geometry => "Geometry budget",
            Cache => "Radiance cache",
            History => "Light history",
            Cells => "Cache detail",
            Reconstruction => "Upscaling",
            Latency => "NVIDIA Reflex",
            Limit => "Reflex frame cap",
            Generation => "Frame generation",
            Warp | ViewWarp => "Camera warp",
            WarpLimit => "Maximum turn",
            Denoise => "Ray Reconstruction",
            Model => "DLSS model",
            NisSharpness => "NIS sharpness",
            Vibrance => "RTX Dynamic Vibrance",
            Boost => "Saturation boost",
        }
    }

    pub(super) fn help(self) -> &'static str {
        match self {
            Scale => "Sets the resolution of the 3D scene. Menus stay at full resolution.",
            Detail => "Higher levels keep more small triangles visible at a distance.",
            Textures => {
                "Raises the memory available for sharp materials. Reduce this if moving through the scene causes stalls."
            }
            Shadows => "Controls the resolution and update budget for shadow maps.",
            Foliage => "Changes the density of grass, leaves and other vegetation.",
            Fog => "Sets the resolution of fog, light shafts and local mist.",
            Gi => "Sky uses ambient light. Probes also capture nearby surfaces. RTXGI can add traced bounce light.",
            Reflections => "Adds reflected light to glossy surfaces, water and wet pavement.",
            Contact => {
                "Darkens small gaps under objects from visible depth. Works alongside shadow maps and ray tracing."
            }
            Ambient => "Shades recessed areas using nearby depth and surface normals.",
            Bloom => "Spreads highlights around bright lights and emissive surfaces.",
            Aa => "Combines earlier samples to reduce shimmer on fine edges.",
            Sun => "Traces direct sunlight against opaque meshes, including casters outside the camera view.",
            RayLocal => {
                "Use soft rays for nearby point and spot lights with shadows enabled. The atlas covers moving foliage and distant lights."
            }
            RayOcclusion => {
                "Shade corners from nearby opaque surfaces even outside the camera view. Uses the ambient occlusion filter."
            }
            RayReflections => {
                "Reflects off-screen objects in mirrors and glossy surfaces. Requires Reflections in Lighting."
            }
            RtxGi => {
                "Traces diffuse bounce light and keeps radiance in a spatial cache. Uses additional GPU time and memory."
            }
            Reach => "Limits how far from the camera meshes can enter the ray scene.",
            Geometry => {
                "Limits the GPU memory used by ray-tracing geometry. Small budgets may leave out distant objects."
            }
            Cache => "Memory per view for indirect light. More space can reduce flicker in large scenes.",
            History => "More frames smooth the light. Fewer frames respond faster when lights move.",
            Cells => "Higher detail uses smaller cells to separate light on nearby surfaces.",
            Reconstruction => {
                "DLSS uses motion and depth. DLAA keeps full resolution. NIS scales or sharpens after temporal AA."
            }
            NisSharpness => "Controls the strength of edge sharpening with NVIDIA Image Scaling.",
            Vibrance => "Enhances scene colors after tone mapping. Interface colors stay unchanged.",
            Boost => "Raises saturation in the scene when RTX Dynamic Vibrance is enabled.",
            Latency => {
                "Reduces queued work before display. Boost also requests higher GPU clocks and may use more power."
            }
            Limit => "Caps real frames through Reflex. Generated frames are counted separately.",
            Denoise => "Reconstruct noisy light and reflections using surface data. Requires DLSS or DLAA.",
            Model => {
                "Auto lets the driver choose a model. Ray Reconstruction and Super Resolution use different models."
            }
            ViewWarp => {
                "Use the latest mouse position while looking around with the right button. Picking stays exact."
            }
            Warp => "Update the view just before display. Horizon uses late mouse input or predicts a small turn.",
            WarpLimit => "Limits the change per frame. Smaller angles stretch fewer pixels at the edges.",
            Generation => {
                "Adds frames between real updates in a full-window game. Requires DLSS or DLAA and enables Reflex."
            }
        }
    }

    pub(super) fn disabled(self, caps: &Support, current: &Preset3D) -> Option<&'static str> {
        use Upscaling3D::*;
        let mode = current.graphics.upscaling;
        let has_dlss = caps.dlss.is_none() && mode.uses_dlss();
        match self {
            NisSharpness if caps.nis.is_some() => caps.nis,
            NisSharpness if !mode.uses_nis() => Some("Choose NIS under Upscaling first."),
            Vibrance | Boost if caps.dynamic_vibrance.is_some() => caps.dynamic_vibrance,
            Boost if current.graphics.dynamic_vibrance == Some(0.) => {
                Some("Enable RTX Dynamic Vibrance to adjust saturation.")
            }
            Scale | Aa if mode.uses_nis() && caps.nis.is_none() => {
                Some("NIS uses temporal anti-aliasing at its own scale. Select Native to adjust them.")
            }
            Scale | Aa if has_dlss => {
                Some("DLSS controls render scale and anti-aliasing. Choose Native under Upscaling to adjust them.")
            }
            Scale | Aa if !matches!(mode, Auto | Native) && supported(mode, caps) => {
                Some("MetalFX controls render scale and anti-aliasing. Select Native to adjust them.")
            }
            RayReflections if current.graphics.reflections == Switch3D::Off => {
                Some("Enable Reflections in Lighting first.")
            }
            RayOcclusion if current.graphics.ambient_occlusion == Switch3D::Off => {
                Some("Enable Ambient occlusion in Lighting first.")
            }
            Sun | RayLocal | RayReflections | RayOcclusion | Reach | Geometry => caps.rays,
            RtxGi | Cache | History | Cells => caps.gi,
            Denoise if caps.ray_reconstruction.is_some() => caps.ray_reconstruction,
            Denoise | Model if !has_dlss => Some("Select DLSS or DLAA under Upscaling first."),
            Latency | Limit => caps.reflex,
            ViewWarp if !cfg!(any(target_os = "windows", target_os = "macos")) => {
                Some("Late viewport input requires Windows or macOS.")
            }
            Warp if cfg!(target_arch = "wasm32") => Some("Camera warp requires a native player."),
            Generation if caps.generation.is_some() => caps.generation,
            Generation if caps.backend == "Metal" => (!mode.uses_temporal_metal_fx() || !supported(mode, caps))
                .then_some("Select a temporal or denoised MetalFX mode under Upscaling first."),
            Generation
                if !has_dlss && current.extra_frames.unwrap_or(0) == 0 && current.dynamic_target_hz.is_none() =>
            {
                Some("Select DLSS or DLAA first. Frame generation also turns on Reflex.")
            }
            _ => None,
        }
    }

    pub(super) fn change(self, preset: &mut Preset3D, caps: &Support, delta: i32) -> &'static str {
        let v = &mut preset.graphics;
        let amounts = &[
            (None, "Auto"),
            (Some(0.00), "0%"),
            (Some(0.10), "10%"),
            (Some(0.20), "20%"),
            (Some(0.25), "25%"),
            (Some(0.30), "30%"),
            (Some(0.40), "40%"),
            (Some(0.50), "50%"),
            (Some(0.60), "60%"),
            (Some(0.70), "70%"),
            (Some(0.75), "75%"),
            (Some(0.80), "80%"),
            (Some(0.90), "90%"),
            (Some(1.00), "100%"),
        ];
        let modes = &[(Switch3D::Auto, "Auto"), (Switch3D::On, "On"), (Switch3D::Off, "Off")];
        match self {
            Scale => step(
                &mut v.render_scale,
                &[
                    (None, "Auto"),
                    (Some(0.25), "25%"),
                    (Some(0.33), "33%"),
                    (Some(0.5), "50%"),
                    (Some(0.58), "58%"),
                    (Some(2. / 3.), "67%"),
                    (Some(0.75), "75%"),
                    (Some(0.85), "85%"),
                    (Some(0.9), "90%"),
                    (Some(1.), "100%"),
                ],
                delta,
            ),
            Detail => step(&mut v.detail, &PRESETS, delta),
            Textures => step(&mut v.textures, &PRESETS, delta),
            Shadows => step(&mut v.shadows, &PRESETS, delta),
            Foliage => step(&mut v.foliage, &PRESETS, delta),
            Fog => step(&mut v.fog, &PRESETS, delta),
            Gi => step(
                &mut v.gi,
                &[(Gi3D::Auto, "Auto"), (Gi3D::Off, "Off"), (Gi3D::Sky, "Sky"), (Gi3D::Probes, "Probes")],
                delta,
            ),
            Reflections => step(&mut v.reflections, modes, delta),
            Contact => step(&mut v.contact_shadows, modes, delta),
            Ambient => step(&mut v.ambient_occlusion, modes, delta),
            Bloom => step(&mut v.bloom, modes, delta),
            Aa => step(&mut v.antialiasing, modes, delta),
            Sun => step(&mut v.ray_shadows, modes, delta),
            RayLocal => step(&mut v.ray_local_shadows, modes, delta),
            RayOcclusion => step(&mut v.ray_occlusion, modes, delta),
            RayReflections => step(&mut v.ray_reflections, modes, delta),
            RtxGi => step(&mut v.rtxgi, modes, delta),
            Reach => step(
                &mut v.ray_distance,
                &[
                    (None, "Auto"),
                    (Some(32.), "32 m"),
                    (Some(64.), "64 m"),
                    (Some(96.), "96 m"),
                    (Some(128.), "128 m"),
                    (Some(192.), "192 m"),
                    (Some(256.), "256 m"),
                    (Some(512.), "512 m"),
                ],
                delta,
            ),
            Geometry => step(
                &mut v.ray_geometry_mib,
                &[
                    (None, "Auto"),
                    (Some(48), "48 MiB"),
                    (Some(96), "96 MiB"),
                    (Some(128), "128 MiB"),
                    (Some(192), "192 MiB"),
                    (Some(256), "256 MiB"),
                    (Some(384), "384 MiB"),
                    (Some(512), "512 MiB"),
                    (Some(1024), "1024 MiB"),
                ],
                delta,
            ),
            Cache => step(
                &mut v.ray_cache_mib,
                &[
                    (None, "Auto"),
                    (Some(10), "10 MiB"),
                    (Some(20), "20 MiB"),
                    (Some(40), "40 MiB"),
                    (Some(80), "80 MiB"),
                    (Some(160), "160 MiB"),
                ],
                delta,
            ),
            History => step(
                &mut v.ray_history,
                &[
                    (None, "Auto"),
                    (Some(4), "4 frames"),
                    (Some(8), "8 frames"),
                    (Some(12), "12 frames"),
                    (Some(16), "16 frames"),
                    (Some(24), "24 frames"),
                    (Some(32), "32 frames"),
                ],
                delta,
            ),
            Cells => step(
                &mut v.ray_scene_scale,
                &[(None, "Auto"), (Some(8.), "Low"), (Some(16.), "Medium"), (Some(32.), "High"), (Some(64.), "Ultra")],
                delta,
            ),
            NisSharpness => step(&mut v.nis_sharpness, amounts, delta),
            Vibrance => step(&mut v.dynamic_vibrance, amounts, delta),
            Boost => step(&mut v.saturation_boost, amounts, delta),
            Reconstruction => {
                use Upscaling3D::*;
                let choices = [
                    (Auto, "Auto"),
                    (Native, "Native"),
                    (Dlaa, "DLAA"),
                    (DlssQuality, "DLSS Quality"),
                    (DlssBalanced, "DLSS Balanced"),
                    (DlssPerformance, "DLSS Performance"),
                    (DlssUltraPerformance, "DLSS Ultra Perf."),
                    (NisSharpen, "NIS Sharpen"),
                    (NisQuality, "NIS Quality"),
                    (NisPerformance, "NIS Performance"),
                    (MetalFxQuality, "MetalFX Quality"),
                    (MetalFxPerformance, "MetalFX Perf."),
                    (MetalFxDenoised, "Denoise Quality"),
                    (MetalFxDenoisedPerformance, "Denoise Perf."),
                    (MetalFxSpatial, "Spatial Quality"),
                    (MetalFxSpatialPerformance, "Spatial Perf."),
                ];
                // A project can carry a choice made on a different system.
                // Show its name, but only step through available choices.
                let mut available = choices;
                let mut len = 0;
                for entry in choices {
                    if delta == 0 || supported(entry.0, caps) {
                        available[len] = entry;
                        len += 1;
                    }
                }
                let label = step(&mut v.upscaling, &available[..len], delta);
                if delta != 0
                    && !v.upscaling.uses_dlss()
                    && !v.upscaling.uses_temporal_metal_fx()
                    && (preset.extra_frames.is_some_and(|f| f != 0) || preset.dynamic_target_hz.is_some())
                {
                    preset.extra_frames = Some(0);
                    preset.dynamic_target_hz = None;
                }
                label
            }
            Latency => step(
                &mut preset.latency,
                &[
                    (None, "Auto"),
                    (Some(super::Latency::Off), "Off"),
                    (Some(super::Latency::On), "On"),
                    (Some(super::Latency::Boost), "On + Boost"),
                ],
                delta,
            ),
            Limit => step(
                &mut preset.interval_us,
                &[
                    (None, "Auto"),
                    (Some(0), "Uncapped"),
                    (Some(33333), "30 FPS"),
                    (Some(22222), "45 FPS"),
                    (Some(16667), "60 FPS"),
                    (Some(11111), "90 FPS"),
                    (Some(8333), "120 FPS"),
                    (Some(6944), "144 FPS"),
                    (Some(6061), "165 FPS"),
                    (Some(4167), "240 FPS"),
                ],
                delta,
            ),
            Generation => {
                let choices = [
                    ((None, None), "Auto"),
                    ((Some(0), None), "Off"),
                    ((Some(1), None), "2x"),
                    ((Some(2), None), "3x"),
                    ((Some(3), None), "4x"),
                    ((Some(4), None), "5x"),
                    ((Some(5), None), "6x"),
                    ((Some(0), Some(0)), "Dynamic"),
                    ((Some(0), Some(90)), "Dynamic 90"),
                    ((Some(0), Some(120)), "Dynamic 120"),
                    ((Some(0), Some(144)), "Dynamic 144"),
                    ((Some(0), Some(165)), "Dynamic 165"),
                    ((Some(0), Some(240)), "Dynamic 240"),
                ];
                let mut available = choices;
                let mut len = 0;
                for entry in choices {
                    let (n, hz) = entry.0;
                    if delta == 0 || n.unwrap_or(0) <= caps.extra && (hz.is_none() || caps.dynamic_generation) {
                        available[len] = entry;
                        len += 1;
                    }
                }
                let mut selection = (preset.extra_frames, preset.dynamic_target_hz);
                let label = step(&mut selection, &available[..len], delta);
                if delta != 0 {
                    (preset.extra_frames, preset.dynamic_target_hz) = selection;
                    if preset.extra_frames.unwrap_or(0) > 0 || preset.dynamic_target_hz.is_some() {
                        preset.warp = Some(WarpMode::Off);
                    }
                }
                label
            }
            Denoise => step(&mut v.ray_reconstruction, modes, delta),
            Model if v.ray_reconstruction == Switch3D::On && caps.ray_reconstruction.is_none() => {
                use crate::render3d::RayModel as M;
                step(&mut v.ray_model, &[(M::Automatic, "Auto"), (M::D, "RR D"), (M::E, "RR E"), (M::F, "RR F")], delta)
            }
            Model => {
                use crate::render3d::DlssModel as M;
                step(
                    &mut v.dlss_model,
                    &[(M::Automatic, "Auto"), (M::J, "J"), (M::K, "K"), (M::L, "L"), (M::M, "M")],
                    delta,
                )
            }
            Warp | ViewWarp => {
                let choices = [
                    (None, "Auto"),
                    (Some(WarpMode::Off), "Off"),
                    (Some(WarpMode::Horizon), "Horizon"),
                    (Some(WarpMode::ReflexPrediction), "Reflex prediction"),
                    (Some(WarpMode::Reflex2), "Reflex 2"),
                ];
                let end = if delta == 0 {
                    choices.len()
                } else if self == ViewWarp || caps.reflex.is_some() || caps.camera.is_some() {
                    3
                } else if caps.frame_warp.is_some() {
                    4
                } else {
                    5
                };
                let first = usize::from(self == ViewWarp);
                if self == ViewWarp && preset.warp.is_none() && delta != 0 {
                    preset.warp = Some(WarpMode::Off);
                }
                let label = step(&mut preset.warp, &choices[first..end], delta);
                if delta != 0 && self == Warp && preset.warp.unwrap_or_default() != WarpMode::Off {
                    preset.extra_frames = Some(0);
                    preset.dynamic_target_hz = None;
                }
                if self == ViewWarp && matches!(preset.warp, None | Some(WarpMode::Off)) {
                    preset.warp = None;
                    return "Off";
                }
                label
            }
            WarpLimit => step(
                &mut preset.warp_limit_mdeg,
                &[
                    (None, "Default"),
                    (Some(500), "0.5°"),
                    (Some(750), "0.75°"),
                    (Some(1000), "1°"),
                    (Some(1250), "1.25°"),
                    (Some(1500), "1.5°"),
                    (Some(2000), "2°"),
                ],
                delta,
            ),
        }
    }
}

impl Row {
    pub(super) fn effective(self, view: &crate::render3d::Settings3D) -> Option<String> {
        use crate::render3d::{DlssQuality, Reconstruction3D};
        let on = |enabled| if enabled { "On".to_owned() } else { "Off".to_owned() };
        let rays = view.rays;
        let value = match self {
            Scale => format!("{:.0}%", view.render_scale * 100.),
            Detail => format!("{:.1} px", view.threshold_px),
            Textures => format!("{} MiB", view.texture_budget_bytes >> 20),
            Shadows => format!("{} x {}", view.shadow_pool[0], view.shadow_pool[1]),
            Foliage => format!("{:.0}%", 100. * view.foliage),
            Fog => format!("{} x {} x {}", view.fog_size[0], view.fog_size[1], view.fog_size[2]),
            Gi => format!("{:?}", view.gi),
            Reflections => on(view.reflections),
            Contact => on(view.contact_shadows),
            Ambient => on(view.gtao),
            Bloom => on(view.bloom),
            Aa => on(view.taa),
            Sun => on(rays.sun_shadows),
            RayLocal => on(rays.local_shadows),
            RayOcclusion => on(rays.occlusion && view.gtao),
            RayReflections => on(rays.reflections),
            RtxGi => on(rays.rtxgi),
            Reach => format!("{:.0} m", rays.reach()),
            Geometry => format!("{} MiB", rays.geometry_mib),
            Cache => format!("{} MiB", rays.cache_mib),
            History => format!("{} frames", rays.history),
            Cells => format!("{:.0}", rays.scene_scale),
            Reconstruction => match view.reconstruction {
                Reconstruction3D::Native => "Native".into(),
                Reconstruction3D::Nis(mode) => format!("NIS {mode:?}"),
                Reconstruction3D::Dlss(DlssQuality::Dlaa) => "DLAA".into(),
                Reconstruction3D::Dlss(_) => "DLSS".into(),
                Reconstruction3D::MetalFx(mode, _) => format!("MetalFX {mode:?}"),
            },
            Denoise => on(view.dlss.ray_reconstruction && matches!(view.reconstruction, Reconstruction3D::Dlss(_))),
            NisSharpness => format!("{:.0}%", 100. * view.enhancements.sharpness),
            Vibrance => format!("{:.0}%", 100. * view.enhancements.vibrance),
            Boost => format!("{:.0}%", 100. * view.enhancements.saturation_boost),
            Model | Latency | Limit | Generation | ViewWarp | Warp | WarpLimit => return None,
        };
        Some(format!("Auto  /  {value}"))
    }
}
