//! `pipeline3d`: how scripts change the way a 3D scene is rendered.
//!
//! The debug view and the preset are the renderer's own, and [`GameplayHost::pipeline3d`] tells it. What the scene
//! has around it is `environment`, the view of its [`Environment3D`].

use hidl_runtime::Value;
use horizon_scene::{EntityId, World};

use super::host::GameplayHost;
use crate::{
    components3d::{Quality3D, Environment3D},
    render3d::{DebugView, Settings3D},
};

/// The names `pipeline3d.set_preset` takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset3D {
    Performance,
    Balanced,
    Quality,
    Cinematic,
}

impl Preset3D {
    pub const ALL: [Self; 4] = [Self::Performance, Self::Balanced, Self::Quality, Self::Cinematic];

    pub fn name(self) -> &'static str {
        match self {
            Self::Performance => "performance",
            Self::Balanced => "balanced",
            Self::Quality => "quality",
            Self::Cinematic => "cinematic",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    pub fn settings(self) -> Settings3D {
        Quality3D::from(self).settings().unwrap_or_default()
    }
}

impl From<Preset3D> for Quality3D {
    fn from(preset: Preset3D) -> Self {
        match preset {
            Preset3D::Performance => Self::Performance,
            Preset3D::Balanced => Self::Balanced,
            Preset3D::Quality => Self::Quality,
            Preset3D::Cinematic => Self::Cinematic,
        }
    }
}

/// What the scripts want of the renderer. An engine looks for it among the resources of the world it draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pipeline3D {
    pub debug_view: DebugView,
    /// `None` until a script sets one.
    pub preset: Option<Preset3D>,
    /// See [`Pipeline3D::soft_flashes`](crate::scene3d::Pipeline3D::soft_flashes).
    pub soft_flashes: bool,
}

impl GameplayHost {
    pub(super) fn apply_soft_body_motion(&self, world: &mut World) {
        let Some(view) = self.pipeline3d_view() else { return };
        let Ok(fields) = self.vm().heap().object(view) else { return };
        if let Some(Value::Bool(enabled)) = fields.get("soft_body_motion") {
            crate::components3d::SoftBodyMotion3D::set_enabled(world, *enabled);
        }
    }

    /// What `pipeline3d.debug_view` and `pipeline3d.set_preset` ask for right now. It goes back with the
    /// scripts when the game is rewound.
    pub fn pipeline3d(&self) -> Pipeline3D {
        let mut out = Pipeline3D::default();
        let Some(view) = self.pipeline3d_view() else { return out };
        let Ok(fields) = self.vm().heap().object(view) else { return out };
        if let Some(Value::Text(name)) = fields.get("debug_view") {
            out.debug_view = DebugView::from_name(name.as_str()).unwrap_or_default();
        }
        if let Some(Value::Text(name)) = fields.get("_preset") {
            out.preset = Preset3D::from_name(name.as_str());
        }
        out.soft_flashes = matches!(fields.get("soft_flashes"), Some(Value::Bool(true)));
        out
    }
}

/// The entity with the scene's environment, which is made if there is none.
pub(super) fn environment(world: &mut World) -> EntityId {
    let found = world.iter().map(|(id, _)| id).find(|id| is_environment(world, *id));
    found.unwrap_or_else(|| {
        let id = world.spawn("Environment3D");
        world.add(id, Environment3D::default());
        id
    })
}

pub(super) fn is_environment(world: &World, id: EntityId) -> bool {
    world.get::<Environment3D>(id).is_some()
}
