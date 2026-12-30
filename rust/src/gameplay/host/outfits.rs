//! `wear` and `take_off` of an `Outfit3D`: what scripts have a figure put on.

use super::*;
use crate::assets3d::AssetPath;
use crate::components3d::{GarmentSlot, take_off, wear};
use crate::core::Color;

/// Does what scripts asked of one figure, in the order they asked. What can't be done is told in `wrong`.
pub(super) fn change(heap: &mut Heap, view: Handle<Object>, world: &mut World, id: EntityId, wrong: &mut Vec<String>) -> Result<(), Trap> {
    let mut asked = Vec::new();
    let mut next = heap.object(view)?.get("_changes").cloned();
    while let Some(Value::Object(change)) = next {
        let fields = heap.object(change)?;
        next = fields.get("before").cloned();
        let text = |name: &str| match fields.get(name) {
            Some(Value::Text(text)) => Some(text.as_str().to_owned()),
            _ => None,
        };
        let given = |name: &str| fields.get(name).filter(|value| !matches!(value, Value::Null));
        let tint = given("tint").and_then(|tint| crate::assets2d::props::read_color(&from_vm(heap, tint)).ok());
        asked.push((text("wear"), text("take_off"), tint, given("denier").and_then(read_f32)));
    }
    if asked.is_empty() {
        return Ok(());
    }
    heap.set_field(view, "_changes", Value::Null)?;
    for (garment, slot, tint, denier) in asked.into_iter().rev() {
        if let Some(slot) = slot {
            match GarmentSlot::of_name(&slot) {
                Some(slot) => take_off(world, id, slot),
                None => wrong.push(format!("`take_off` has no effect: unknown slot `{slot}`. Available: {}", GarmentSlot::NAMES.join(", "))),
            }
            continue;
        }
        let tint: Option<Color> = tint;
        if let Err(why) = wear(world, id, &AssetPath::new(&garment.unwrap_or_default()), tint, denier) {
            wrong.push(format!("`wear` has no effect: {why}"));
        }
    }
    Ok(())
}
