//! `pipeline3d`: how scripts change the way a 3D scene is rendered.
//!
//! Most of it is the scene's [`WorldEnvironment3D`], whose view this is. The debug view and the preset are the
//! renderer's own, and [`GameplayHost::pipeline3d`] tells it.

use hidl_runtime::Value;
use horizon_scene::{EntityId, World};

use super::host::GameplayHost;
use crate::{
    components3d::WorldEnvironment3D,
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

    /// `cinematic` is for pictures that may take their time: `quality` at the finest detail there is.
    pub fn settings(self) -> Settings3D {
        match self {
            Self::Performance => Settings3D::low(),
            Self::Balanced => Settings3D::balanced(),
            Self::Quality => Settings3D::high(),
            Self::Cinematic => {
                Settings3D { threshold_px: 0.5, triangle_budget: 0, detail_distance: 0.0, ..Settings3D::high() }
            }
        }
    }
}

/// What the scripts want of the renderer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pipeline3D {
    pub debug_view: DebugView,
    /// `None` until a script sets one.
    pub preset: Option<Preset3D>,
}

impl GameplayHost {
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
        out
    }
}

/// The entity with the scene's environment, which is made if there is none.
pub(super) fn environment(world: &mut World) -> EntityId {
    let found = world.iter().map(|(id, _)| id).find(|id| is_environment(world, *id));
    found.unwrap_or_else(|| {
        let id = world.spawn("WorldEnvironment3D");
        world.add(id, WorldEnvironment3D::default());
        id
    })
}

pub(super) fn is_environment(world: &World, id: EntityId) -> bool {
    world.get::<WorldEnvironment3D>(id).is_some()
}
