//! The saved document is independent of the game scene. A game can keep it
//! in its own save system, or use the same transactional storage as display.hor.
use super::*;
use crate::components3d::Upscaling3D;
use crate::desktop::{PlatformStorage, StorageBackend};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

/// Only explicitly chosen values override the application's live pipeline.
/// The automatic preset has its own overrides too.
#[derive(Debug, Default, Copy, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Preset3D {
    pub graphics: ByHand3D,
    pub latency: Option<Latency>,
    pub warp: Option<WarpMode>,
    pub warp_limit_mdeg: Option<u32>,
    pub extra_frames: Option<u32>,
    pub dynamic_target_hz: Option<u32>,
    pub interval_us: Option<u32>,
}

impl Preset3D {
    pub fn video(&self, base: VideoSettings) -> VideoSettings {
        // An explicit provider or warp choice also overrides generation
        // inherited from the game. Auto can still follow a DLSS scene.
        let scale = self.graphics.upscaling;
        let bypass = (scale != Upscaling3D::Auto && !scale.uses_dlss() && !scale.uses_temporal_metal_fx())
            || self.warp.is_some_and(|warp| warp != WarpMode::Off);
        VideoSettings {
            latency: self.latency.unwrap_or(base.latency),
            warp: self.warp.unwrap_or(base.warp),
            warp_limit_mdeg: self.warp_limit_mdeg.unwrap_or(base.warp_limit_mdeg),
            extra_frames: if bypass || self.dynamic_target_hz.is_some() {
                0
            } else {
                self.extra_frames.unwrap_or(base.extra_frames)
            },
            dynamic_target_hz: if bypass || scale.uses_temporal_metal_fx() {
                None
            } else if self.extra_frames.is_some() || self.dynamic_target_hz.is_some() {
                self.dynamic_target_hz
            } else {
                base.dynamic_target_hz
            },
            interval_us: self.interval_us.unwrap_or(base.interval_us),
        }
    }

    fn validate(self) -> Result<(), String> {
        let v = self.graphics;
        for (name, value, low, high) in [
            ("Render scale", v.render_scale, 0.25, 1.),
            ("Image sharpening", v.nis_sharpness, 0., 1.),
            ("Dynamic vibrance", v.dynamic_vibrance, 0., 1.),
            ("Saturation boost", v.saturation_boost, 0., 1.),
            ("Ray distance", v.ray_distance, 1., 16384.),
            ("Cache detail", v.ray_scene_scale, 1., 1024.),
        ] {
            if value.is_some_and(|value| !(low..=high).contains(&value)) {
                return Err(format!("{name} must be between {low} and {high}"));
            }
        }
        for (name, value, low, high) in [
            ("Geometry budget", v.ray_geometry_mib, 1, 4096),
            ("Light cache", v.ray_cache_mib, 3, 160),
            ("History", v.ray_history, 1, 128),
            ("Additional frames", self.extra_frames, 0, 7),
            ("Dynamic frame target", self.dynamic_target_hz, 0, 2000),
            ("Warp limit", self.warp_limit_mdeg, 1, 2000),
            ("Frame interval", self.interval_us, 0, 1_000_000),
        ] {
            if value.is_some_and(|value| !(low..=high).contains(&value)) {
                return Err(format!("{name} must be between {low} and {high}"));
            }
        }
        Ok(())
    }
}

/// The active preset and the customizations remembered for each quality level.
/// Missing entries use the renderer's current defaults, including after upgrades.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphicsProfiles3D {
    pub selected: Quality3D,
    pub presets: BTreeMap<Quality3D, Preset3D>,
}

impl GraphicsProfiles3D {
    pub fn current(&self) -> Preset3D {
        self.presets.get(&self.selected).copied().unwrap_or_default()
    }

    /// Combine an author's choices and the player's overrides without
    /// changing the author's pipeline or the scene document.
    pub fn resolve(&self, quality: Quality3D, base: ByHand3D) -> (Quality3D, ByHand3D) {
        let selected = if self.selected == Quality3D::Auto { quality } else { self.selected };
        let Some(preset) = self.presets.get(&self.selected) else { return (selected, base) };
        let mut output = base;
        let own = preset.graphics;
        macro_rules! override_values {
            ($($name:ident),*) => {
                $(if own.$name != Default::default() { output.$name = own.$name; })*
            }
        }
        override_values!(
            detail,
            shadows,
            textures,
            foliage,
            fog,
            render_scale,
            gi,
            reflections,
            ambient_occlusion,
            contact_shadows,
            ray_shadows,
            ray_local_shadows,
            ray_occlusion,
            ray_reflections,
            rtxgi,
            upscaling,
            ray_reconstruction,
            dlss_model,
            ray_model,
            nis_sharpness,
            dynamic_vibrance,
            saturation_boost,
            ray_distance,
            ray_geometry_mib,
            ray_cache_mib,
            ray_history,
            ray_scene_scale,
            antialiasing,
            bloom
        );
        (selected, output)
    }

    pub fn set_current(&mut self, new: Preset3D) {
        if new == Preset3D::default() {
            self.reset_current();
        } else {
            self.presets.insert(self.selected, new);
        }
    }

    pub fn reset_current(&mut self) {
        self.presets.remove(&self.selected);
    }

    pub fn validate(&self) -> Result<(), String> {
        for preset in self.presets.values() {
            preset.validate()?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    profiles: GraphicsProfiles3D,
}

pub(super) struct File {
    storage: Arc<dyn StorageBackend>,
    path: PathBuf,
    original: Option<String>,
}

impl File {
    pub(super) fn new(name: &str) -> Result<(Self, GraphicsProfiles3D), String> {
        let storage = PlatformStorage::current();
        let path = storage.config(name).map_err(|e| e.to_string())?.join("graphics3d.json");
        Self::load(storage, path)
    }

    pub(super) fn load(storage: Arc<dyn StorageBackend>, path: PathBuf) -> Result<(Self, GraphicsProfiles3D), String> {
        let original = super::super::prefs::read_text(storage.as_ref(), &path)?;
        let profiles = match original.as_deref() {
            None => GraphicsProfiles3D::default(),
            Some(source) => {
                let saved: Saved =
                    serde_json::from_str(source).map_err(|e| format!("Cannot read graphics settings. {e}"))?;
                if saved.version != 1 {
                    return Err("Unrecognized graphics settings version".to_string());
                }
                saved.profiles.validate()?;
                saved.profiles
            }
        };
        Ok((Self { storage, path, original }, profiles))
    }

    pub(super) fn save(&mut self, profiles: &GraphicsProfiles3D) -> Result<(), String> {
        profiles.validate()?;
        let current = super::super::prefs::read_text(self.storage.as_ref(), &self.path)?;
        if current != self.original {
            return Err("Settings changed outside this window. Reopen the game to reload them.".into());
        }
        let source = serde_json::to_string_pretty(&Saved { version: 1, profiles: profiles.clone() })
            .map_err(|e| e.to_string())?;
        super::super::prefs::write_text(self.storage.as_ref(), &self.path, &source)?;
        self.original = Some(source);
        Ok(())
    }
}
