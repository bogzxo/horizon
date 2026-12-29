//! The recipe of a group of things that somebody has scattered. What was placed by it stands below the entity as ordinary entities,
//! so a game knows nothing of the recipe and an editor can place all of them anew.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::place;
use crate::scatter::{Recipe, Side};
use crate::scene::{Component, Context};

/// Where the things of a [`Scatter3D`] go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScatterShape3D {
    /// Where a brush has drawn, see [`Scatter3D::area`].
    #[default]
    Area,
    /// Beside the path or river of another entity.
    Along,
    /// Around another entity, or around its own when none is named.
    Around,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScatterSide3D {
    #[default]
    Both,
    Left,
    Right,
}

/// Which of the models get a collider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScatterCollision3D {
    /// Those that are higher than a knee.
    #[default]
    Auto,
    None,
    All,
}

/// Metres above which something gets a collider by itself.
pub const KNEE: f32 = 0.5;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scatter3D {
    /// Models and prefabs.
    pub models: Vec<String>,
    /// How often each of them comes beside the others. 1 counts where nothing stands.
    pub weights: Vec<f32>,
    /// Where they go.
    pub shape: ScatterShape3D,
    /// The entity that they go along or around, by its path in the scene.
    pub target: String,
    /// Discs as x, z and radius, seen from the entity. One with a negative radius takes away what is below it.
    pub area: Vec<Vec3>,
    /// The sides of the path, as somebody sees them who goes along it.
    pub side: ScatterSide3D,
    /// Whether the distances count from the edge of the path and not from its middle.
    pub from_edge: bool,
    /// The nearest that one of them is, in metres. Below 0 it stands in the river or on the road.
    pub min_distance: f32,
    /// The farthest that one of them is, in metres.
    pub max_distance: f32,
    /// How many there are, less those that find no place.
    pub count: u32,
    /// Metres that are free between two of them, and between them and what stands there.
    pub spacing: f32,
    /// How many of them stand in clumps, from 0 to 1.
    pub clumping: f32,
    /// A multiple of the size of the models.
    pub scale: f32,
    /// How much smaller or larger than that some of them are, from 0 to 1.
    pub scale_spread: f32,
    /// How far each is turned around at random, in degrees. 360 for any way.
    pub random_rotation: f32,
    /// How far they lean at most, in degrees, each to a side of its own.
    pub random_tilt: f32,
    /// How far they lean with the ground, from 0 to 1. 0 for trees and posts.
    pub follow_slope: f32,
    /// None stand on ground that is steeper, in degrees.
    pub slope_limit: f32,
    /// Metres that they stand above the ground. Below 0 they are in it.
    pub ground_offset: f32,
    /// The deepest water that they stand in, in metres.
    pub max_water_depth: f32,
    /// Entities that they keep clear of beside everything that stands there anyway.
    pub avoid: Vec<String>,
    /// Which of the models get a collider. A prefab has its own.
    pub collision: ScatterCollision3D,
    /// Another number gives other places.
    pub seed: u32,
    /// What an editor has placed, to know what somebody has changed since. It is not meant to be written by hand.
    pub placed: String,
}

impl Default for Scatter3D {
    fn default() -> Self {
        let recipe = Recipe::default();
        Self {
            models: vec![],
            weights: vec![],
            shape: ScatterShape3D::Area,
            target: String::new(),
            area: vec![],
            side: ScatterSide3D::Both,
            from_edge: true,
            min_distance: 0.3,
            max_distance: 5.0,
            count: recipe.count as u32,
            spacing: recipe.spacing,
            clumping: recipe.clumping,
            scale: recipe.scale,
            scale_spread: recipe.scale_spread,
            random_rotation: recipe.random_rotation,
            random_tilt: recipe.random_tilt,
            follow_slope: recipe.follow_slope,
            slope_limit: recipe.slope_limit,
            ground_offset: recipe.ground_offset,
            max_water_depth: recipe.water_limit,
            avoid: vec![],
            collision: ScatterCollision3D::Auto,
            seed: recipe.seed,
            placed: String::new(),
        }
    }
}

impl Component for Scatter3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl Scatter3D {
    pub fn recipe(&self) -> Recipe {
        Recipe {
            count: self.count as usize,
            spacing: self.spacing,
            scale: self.scale,
            scale_spread: self.scale_spread,
            random_rotation: self.random_rotation,
            random_tilt: self.random_tilt,
            follow_slope: self.follow_slope,
            slope_limit: self.slope_limit,
            ground_offset: self.ground_offset,
            clumping: self.clumping,
            water_limit: self.max_water_depth,
            seed: self.seed,
        }
    }

    pub fn weight(&self, model: usize) -> f32 {
        self.weights.get(model).copied().unwrap_or(1.0)
    }

    /// The nearest and the farthest distance, whichever was written first.
    pub fn distance(&self) -> [f32; 2] {
        [self.min_distance.min(self.max_distance), self.min_distance.max(self.max_distance)]
    }

    /// Whether something so high gets a collider.
    pub fn collides(&self, height: f32) -> bool {
        match self.collision {
            ScatterCollision3D::Auto => height > KNEE,
            ScatterCollision3D::None => false,
            ScatterCollision3D::All => true,
        }
    }
}

impl From<ScatterSide3D> for Side {
    fn from(side: ScatterSide3D) -> Self {
        match side {
            ScatterSide3D::Both => Self::Both,
            ScatterSide3D::Left => Self::Left,
            ScatterSide3D::Right => Self::Right,
        }
    }
}
