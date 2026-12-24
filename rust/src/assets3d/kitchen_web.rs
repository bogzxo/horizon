//! Stands in for the cook where there is no disk to cache on.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::service::{CookStats, Lanes, Live};
use super::{AssetPath, CookFailure, CookedMesh, Keep, MeshSource, TextureFile, TextureKind, TextureSource};
use crate::components3d::GroundPaint;
use crate::render3d::nanite::CookOptions;
use crate::render3d::nanite::mesh3d::import::ModelOutline;

pub(super) struct Kitchen {
    root: PathBuf,
}

/// Holds nothing, because no model is opened here.
pub(super) struct Shelf;
pub(super) struct ShelfUse;

impl ShelfUse {
    pub fn new(_: &Arc<Shelf>) -> Self {
        Self
    }
}

impl Kitchen {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn changed(&self) {}

    pub fn shelf(&self, _: &str) -> Arc<Shelf> {
        Arc::new(Shelf)
    }

    pub fn clean(&self) -> usize {
        0
    }

    pub fn stats(&self) -> CookStats {
        CookStats::default()
    }

    pub fn mesh(
        &self,
        _: &MeshSource,
        _: &CookOptions,
        _: Keep,
        _: &Arc<Live>,
        _: &Lanes,
    ) -> Result<CookedMesh, CookFailure> {
        Err(CookFailure::NotBuilt)
    }

    pub fn outline(&self, _: &AssetPath) -> Result<ModelOutline, CookFailure> {
        Err(CookFailure::NotBuilt)
    }

    pub fn mask(&self, _: &AssetPath, _: &Live) -> Result<GroundPaint, CookFailure> {
        Err(CookFailure::NotBuilt)
    }

    pub fn texture(&self, _: &TextureSource, _: TextureKind, _: &Arc<Live>) -> Result<TextureFile, CookFailure> {
        Err(CookFailure::NotBuilt)
    }
}
