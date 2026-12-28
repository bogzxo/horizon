//! What a layout shown over the game can read of it: the entities of the scene, their components and behaviours.

use std::cell::RefCell;

use hidl_runtime::{Handle, Heap, Map, Object, Value};
use horizon_ui::layout_script::{LayoutScope, Reading};

use super::GameplayHost;
use crate::layouts::SceneLayouts;

/// The heap of the scripts, to look at.
struct Game<'a> {
    heap: &'a Heap,
    scene: Option<Value>,
    by_tag: Option<Handle<Map>>,
    /// The objects a layout holds while it is worked out.
    held: RefCell<Vec<Value>>,
}

impl Game<'_> {
    fn reading(&self, value: &Value) -> Reading {
        match value {
            Value::Null => Reading::Null,
            Value::Bool(value) => Reading::Bool(*value),
            Value::Int(value) | Value::Frames(value) => Reading::Int(*value),
            Value::F32(value) => Reading::F32(*value),
            Value::F64(value)
            | Value::Px(value)
            | Value::Pt(value)
            | Value::Em(value)
            | Value::Percent(value)
            | Value::Degrees(value)
            | Value::Milliseconds(value)
            | Value::Seconds(value) => Reading::F64(*value),
            Value::Text(text) | Value::Motion(text) => Reading::Text(text.as_str().to_owned()),
            Value::Vec2(lanes) => Reading::Vector(lanes.to_vec()),
            Value::Vec3(lanes) => Reading::Vector(lanes.to_vec()),
            Value::Vec4(lanes) | Value::Quat(lanes) => Reading::Vector(lanes.to_vec()),
            Value::List(list) | Value::Tuple(list) => match self.heap.list(*list) {
                Ok(items) => Reading::List(items.iter().map(|item| self.reading(item)).collect()),
                Err(_) => Reading::Null,
            },
            Value::Object(object) => match self.heap.object(*object) {
                // A case of an enum that has no fields is its name.
                Ok(fields) if fields.variant_tag().is_some() && fields.slots().is_empty() => {
                    let name = fields.shape().unwrap_or_default();
                    Reading::Word(name.rsplit('.').next().unwrap_or_default().to_owned())
                }
                Ok(_) => self.hold(value),
                Err(_) => Reading::Null,
            },
            Value::Map(_) => self.hold(value),
            _ => Reading::Null,
        }
    }

    fn hold(&self, value: &Value) -> Reading {
        let mut held = self.held.borrow_mut();
        held.push(value.clone());
        Reading::Handle(held.len() - 1)
    }
}

impl LayoutScope for Game<'_> {
    fn root(&self, name: &str) -> Option<Reading> {
        (name == "scene").then(|| self.scene.as_ref().map(|scene| self.reading(scene)))?
    }

    fn member(&self, of: usize, name: &str) -> Result<Reading, String> {
        let of = self.held.borrow().get(of).cloned();
        let found = match &of {
            Some(Value::Object(object)) => self.heap.object(*object).ok().map(|fields| fields.get(name)),
            Some(Value::Map(map)) => self.heap.map(*map).ok().map(|fields| fields.get(name)),
            _ => None,
        };
        match found {
            Some(Some(value)) => Ok(self.reading(value)),
            Some(None) => Err(format!("'{name}' not found")),
            None => Err(format!("The target of '{name}' no longer exists")),
        }
    }

    fn query(&self, tag: &str) -> Option<Reading> {
        let tagged = self.heap.map(self.by_tag?).ok()?.get(tag);
        Some(tagged.map_or_else(|| Reading::List(vec![]), |list| self.reading(list)))
    }
}

impl GameplayHost {
    /// Works out the layouts over the scene with what the scripts left behind.
    pub(super) fn show_layouts(&mut self, world: &mut horizon_scene::World) {
        if std::mem::take(&mut self.other_entities) {
            SceneLayouts::look_again(world);
        }
        let heap = self.vm.heap();
        let field = |object: Handle<Object>, name: &str| heap.object(object).ok()?.get(name).cloned();
        let by_tag = match field(self.globals.world_view, "by_tag") {
            Some(Value::Map(map)) => Some(map),
            _ => None,
        };
        let game = Game { heap, scene: field(self.globals.anchor, "scene"), by_tag, held: RefCell::default() };
        for problem in SceneLayouts::tell(world, &game) {
            self.say(problem);
        }
    }
}
