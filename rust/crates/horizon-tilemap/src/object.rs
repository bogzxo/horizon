use glam::Vec2;

use crate::map::{TileFlip, TileMapTile};
use crate::properties::TileMapProperties;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum TileMapShape {
    Rectangle,
    Ellipse,
    Point,
    Polygon,
    Polyline,
    Tile,
    Text,
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileMapObject {
    pub id: i32,
    pub name: String,
    pub class: String,
    pub shape: TileMapShape,
    pub layer_index: usize,
    pub layer_name: String,
    pub position: Vec2,
    pub size: Vec2,
    pub rotation_degrees_ccw: f32,
    pub visible: bool,
    pub points: Vec<Vec2>,
    pub text: String,
    pub tile_gid: Option<u32>,
    pub tile: Option<TileMapTile>,
    pub flip: TileFlip,
    pub properties: TileMapProperties,
}

impl TileMapObject {
    pub fn min(&self) -> Vec2 {
        self.position - self.size * 0.5
    }
}

pub struct TileMapObjectDispatcher<'a> {
    objects: &'a [TileMapObject],
    handlers: Vec<(
        Box<dyn Fn(&TileMapObject) -> bool + 'a>,
        Box<dyn FnMut(&TileMapObject) + 'a>,
    )>,
    otherwise: Option<Box<dyn FnMut(&TileMapObject) + 'a>>,
}

impl<'a> TileMapObjectDispatcher<'a> {
    pub fn new(objects: &'a [TileMapObject]) -> Self {
        Self {
            objects,
            handlers: Vec::new(),
            otherwise: None,
        }
    }

    pub fn of_class(mut self, name: &str, handle: impl FnMut(&TileMapObject) + 'a) -> Self {
        let name = name.to_owned();
        self.handlers.push((
            Box::new(move |o| o.class.eq_ignore_ascii_case(&name)),
            Box::new(handle),
        ));
        self
    }
    pub fn named(mut self, name: &str, handle: impl FnMut(&TileMapObject) + 'a) -> Self {
        let name = name.to_owned();
        self.handlers.push((
            Box::new(move |o| o.name.eq_ignore_ascii_case(&name)),
            Box::new(handle),
        ));
        self
    }
    pub fn with_property(
        mut self,
        property: &str,
        handle: impl FnMut(&TileMapObject) + 'a,
    ) -> Self {
        let property = property.to_owned();
        self.handlers.push((
            Box::new(move |o| o.properties.has(&property)),
            Box::new(handle),
        ));
        self
    }
    pub fn in_layer(mut self, layer: &str, handle: impl FnMut(&TileMapObject) + 'a) -> Self {
        let layer = layer.to_owned();
        self.handlers.push((
            Box::new(move |o| o.layer_name.eq_ignore_ascii_case(&layer)),
            Box::new(handle),
        ));
        self
    }
    pub fn of_shape(
        mut self,
        shape: TileMapShape,
        handle: impl FnMut(&TileMapObject) + 'a,
    ) -> Self {
        self.handlers
            .push((Box::new(move |o| o.shape == shape), Box::new(handle)));
        self
    }
    pub fn where_match(
        mut self,
        matches: impl Fn(&TileMapObject) -> bool + 'a,
        handle: impl FnMut(&TileMapObject) + 'a,
    ) -> Self {
        self.handlers.push((Box::new(matches), Box::new(handle)));
        self
    }
    pub fn all(self, handle: impl FnMut(&TileMapObject) + 'a) -> Self {
        self.where_match(|_| true, handle)
    }
    pub fn otherwise(mut self, handle: impl FnMut(&TileMapObject) + 'a) -> Self {
        self.otherwise = Some(Box::new(handle));
        self
    }

    pub fn dispatch(mut self) {
        for obj in self.objects {
            let mut wanted = false;
            for (matches, handle) in &mut self.handlers {
                if matches(obj) {
                    wanted = true;
                    handle(obj);
                }
            }
            if !wanted {
                if let Some(other) = &mut self.otherwise {
                    other(obj);
                }
            }
        }
    }
}
