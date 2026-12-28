//! The component that ties an entity to a HIDL `behaviour` or `component` declaration.

use std::{any::Any, cell::{Cell, RefCell}};

use horizon_hidl::{Unit, Value};
use horizon_scene::{Component, Context, SnapshotCodecs, SnapshotError, World};

use crate::assets2d::{RawFields, RawUpdate, Registry};
use crate::components2d::Hit2DEvent;

/// A script declaration attached to an entity by a `.scene.hor` / `.prefab.hor` document, with
/// the values the document authored. The host turns it into a live script instance on the next
/// gameplay tick; `instance` is that instance's id, zero until then.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptBinding {
    pub type_name: String,
    pub authored: Vec<(String, Value)>,
    pub instance: Cell<u32>,
    /// Hits the entity took since the host last ran. They are no part of a snapshot, the history of
    /// the host keeps them.
    pub(crate) inbox: RefCell<Vec<Hit2DEvent>>,
    /// Fields that an editor has given another value since the host last ran.
    pub(crate) given: RefCell<Vec<(String, Value)>>,
}

impl ScriptBinding {
    pub fn new(type_name: impl Into<String>, authored: Vec<(String, Value)>) -> Self {
        Self {
            type_name: type_name.into(),
            authored,
            instance: Cell::new(0),
            inbox: RefCell::new(Vec::new()),
            given: RefCell::default(),
        }
    }

    /// Gives fields other values. A script that runs already takes them with its next tick, and keeps everything else.
    pub fn give(&mut self, fields: &[(String, Value)]) {
        for (name, value) in fields {
            match self.authored.iter_mut().find(|(known, _)| known == name) {
                Some((_, old)) => old.clone_from(value),
                None => self.authored.push((name.clone(), value.clone())),
            }
        }
        if self.instance.get() != 0 {
            self.given.get_mut().extend_from_slice(fields);
        }
    }
}

impl Component for ScriptBinding {
    fn message(&mut self, _ctx: &mut Context<'_>, message: &dyn Any) {
        if let Some(hit) = message.downcast_ref::<Hit2DEvent>() {
            self.inbox.borrow_mut().push(*hit);
        }
    }

    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// Makes `names` (the script's `behaviour` and `component` declarations) valid component types
/// in `registry`, so documents can write `PlayerController pc { speed: 300 }`. With each name comes
/// what the script says of its fields.
pub fn register_script_types<'a>(
    registry: &mut Registry,
    names: impl IntoIterator<Item = (&'a str, RawFields)>,
) {
    for (name, fields) in names {
        let type_name = name.to_owned();
        let add = move |world: &mut World, id, props: &[(String, Value)]| {
            world.add(id, ScriptBinding::new(type_name.clone(), props.to_vec()));
            Ok(())
        };
        let type_name = name.to_owned();
        let is = move |world: &World, id| {
            world.component::<ScriptBinding>(id).is_some_and(|binding| binding.type_name == type_name)
        };
        let set = |world: &mut World, id, props: &[(String, Value)]| {
            world.component_mut::<ScriptBinding>(id).ok_or("the script no longer exists")?.give(props);
            Ok(())
        };
        registry.component_with_update(name, fields, add, RawUpdate { is: Box::new(is), set: Box::new(set) });
    }
}

pub(crate) fn register_snapshot_codecs(codecs: &mut SnapshotCodecs) -> Result<(), SnapshotError> {
    codecs.component(
        "horizon.script-binding/1",
        |value: &ScriptBinding| {
            let mut out = Vec::new();
            put_text(&mut out, &value.type_name);
            put_text(
                &mut out,
                &horizon_hidl::write_value(&packed(&Value::Object(value.authored.clone()))),
            );
            out.extend(value.instance.get().to_le_bytes());
            Ok(out)
        },
        |bytes| {
            let mut cursor = bytes;
            let type_name = take_text(&mut cursor)?;
            let authored = match horizon_hidl::parse_value(&take_text(&mut cursor)?) {
                Ok(Value::Object(fields)) => fields.into_iter().map(|(key, value)| (key, unpacked(value))).collect(),
                _ => return Err("script binding values are malformed".into()),
            };
            let instance = u32::from_le_bytes(
                cursor
                    .get(..4)
                    .ok_or("truncated script binding")?
                    .try_into()
                    .unwrap(),
            );
            if cursor.len() != 4 {
                return Err("trailing script binding state".into());
            }
            Ok(ScriptBinding {
                type_name,
                authored,
                instance: Cell::new(instance),
                inbox: RefCell::new(Vec::new()),
                given: RefCell::default(),
            })
        },
    )?;
    Ok(())
}

/// The unit of a number packed in an object, and the number. No name in a document starts like this.
const UNIT: &str = "\0unit";
const NUMBER: &str = "\0number";

/// `value` without units, because what reads the text of a snapshot has none.
fn packed(value: &Value) -> Value {
    match value {
        Value::Measure(n, unit) => Value::Object(vec![
            (UNIT.into(), Value::String(unit.ending().into())),
            (NUMBER.into(), Value::Number(*n)),
        ]),
        Value::Array(items) => Value::Array(items.iter().map(packed).collect()),
        Value::Object(fields) => {
            Value::Object(fields.iter().map(|(key, value)| (key.clone(), packed(value))).collect())
        }
        other => other.clone(),
    }
}

fn unpacked(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(unpacked).collect()),
        Value::Object(fields) => match &fields[..] {
            [(key, Value::String(unit)), (_, Value::Number(n))] if key == UNIT => match Unit::of(unit) {
                Some(unit) => Value::Measure(*n, unit),
                None => Value::Null,
            },
            _ => Value::Object(fields.into_iter().map(|(key, value)| (key, unpacked(value))).collect()),
        },
        other => other,
    }
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(text.as_bytes());
}

fn take_text(cursor: &mut &[u8]) -> Result<String, String> {
    let length = u32::from_le_bytes(
        cursor
            .get(..4)
            .ok_or("truncated script binding")?
            .try_into()
            .unwrap(),
    ) as usize;
    let rest = &cursor[4..];
    let text = rest.get(..length).ok_or("truncated script binding")?;
    *cursor = &rest[length..];
    String::from_utf8(text.to_vec()).map_err(|error| error.to_string())
}
