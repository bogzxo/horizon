//! Models, block meshes and textures of a 3D scene: found by path, cooked in the background and cached.
//!
//! Slot 2C fills this module. The types are the contract the components (2D) and Hex build on. For now
//! every cook fails with [`CookFailure::NotBuilt`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::blockout3d::BlockSpec;
use crate::core::threading::WorkScheduler;
use crate::render3d::nanite::mesh3d::import::ImportError;
use crate::render3d::nanite::{CollisionMesh, CookError, CookOptions, MeshAsset, SdfVolume};

/// Where a project keeps its cooked meshes, relative to its root.
pub const CACHE_DIRECTORY: &str = ".hex/cache/nanite";

/// A path as a document writes it: relative to the project, with `/` between its parts. Empty for none.
/// Cheap to clone.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct AssetPath(Arc<str>);

impl AssetPath {
    pub fn new(path: &str) -> Self {
        Self(path.replace('\\', "/").into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Default for AssetPath {
    fn default() -> Self {
        Self("".into())
    }
}

impl From<String> for AssetPath {
    fn from(path: String) -> Self {
        Self::new(&path)
    }
}

impl From<AssetPath> for String {
    fn from(path: AssetPath) -> Self {
        path.as_str().into()
    }
}

/// What to cook.
#[derive(Clone, Debug, PartialEq)]
pub enum MeshSource {
    /// A `.glb`, `.gltf`, `.obj` or an already cooked `.hmesh`.
    File(AssetPath),
    Block(BlockSpec),
}

/// A mesh that is ready to draw and to collide with.
#[derive(Clone)]
pub struct CookedMesh {
    pub mesh: Arc<dyn MeshAsset>,
    pub collision: Arc<CollisionMesh>,
    pub sdf: Arc<SdfVolume>,
    /// Names of the material slots, in the order of an instance's materials.
    pub slots: Arc<[String]>,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum CookFailure {
    #[error("{0}")]
    Import(Arc<ImportError>),
    #[error(transparent)]
    Cook(#[from] CookError),
    #[error("{path}: {source}")]
    File { path: PathBuf, source: Arc<std::io::Error> },
    #[error("cooking was cancelled")]
    Cancelled,
    #[error("the cook service is not built yet")]
    NotBuilt,
}

#[derive(Clone)]
pub enum CookState {
    Waiting,
    /// From 0 to 1.
    Cooking { progress: f32 },
    Ready(CookedMesh),
    Failed(CookFailure),
}

/// Names one request of a [`CookService`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CookTicket(pub u64);

/// Cooks on the workers and never makes the caller wait.
pub struct CookService {
    root: PathBuf,
    work: Arc<WorkScheduler>,
    tickets: u64,
}

impl CookService {
    /// `root` is the project's folder.
    pub fn new(root: impl Into<PathBuf>, work: Arc<WorkScheduler>) -> Self {
        Self { root: root.into(), work, tickets: 0 }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn work(&self) -> &Arc<WorkScheduler> {
        &self.work
    }

    /// Takes the mesh from the cache, or starts to cook it. Ask [`state`](Self::state) how it is going.
    pub fn request(&mut self, _source: MeshSource, _options: CookOptions) -> CookTicket {
        self.tickets += 1;
        CookTicket(self.tickets)
    }

    /// `None` for a ticket this service never gave out.
    pub fn state(&self, ticket: CookTicket) -> Option<CookState> {
        (1..=self.tickets).contains(&ticket.0).then_some(CookState::Failed(CookFailure::NotBuilt))
    }

    /// Leaves no half-written file behind.
    pub fn cancel(&mut self, _ticket: CookTicket) {}

    /// The project's watcher saw this file change, so meshes that came from it are cooked again.
    pub fn changed(&mut self, _path: &AssetPath) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_has_one_spelling() {
        assert_eq!(AssetPath::new("models\\arch.glb"), AssetPath::new("models/arch.glb"));
        assert!(AssetPath::default().is_empty());
        let written = serde_json::to_string(&AssetPath::new("a/b.glb")).unwrap();
        assert_eq!(written, "\"a/b.glb\"");
        assert_eq!(serde_json::from_str::<AssetPath>(&written).unwrap(), AssetPath::new("a/b.glb"));
    }

    #[test]
    fn an_unbuilt_service_says_so() {
        let mut service = CookService::new("project", WorkScheduler::new(1));
        let ticket = service.request(MeshSource::Block(BlockSpec::default()), CookOptions::default());
        assert!(matches!(service.state(ticket), Some(CookState::Failed(CookFailure::NotBuilt))));
        assert!(service.state(CookTicket(9)).is_none());
    }
}
