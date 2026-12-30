use std::sync::Arc;

use crate::assets3d::{Keep, MadeMesh, MeshSource};
use crate::components3d::sections::MadeSection3D;
use crate::scene::ComponentId;

use super::{CALM, Extractor3D, Shape, Slot};

#[derive(Clone, PartialEq)]
pub(super) struct Made {
    pub recipe: Arc<MadeMesh>,
    calm: u32,
}

impl Extractor3D {
    pub(super) fn made_slot(&mut self, id: ComponentId, section: &MadeSection3D) -> usize {
        let at = self.slot(
            id,
            |shape| matches!(shape, Shape::Made(_)),
            || {
                Shape::Made(Made {
                    recipe: section.recipe.clone(),
                    calm: 0,
                })
            },
        );
        let Some(Slot {
            shape: Shape::Made(made),
            mesh: Some(mesh),
            ..
        }) = self.slots[at].as_deref_mut()
        else {
            return at;
        };
        let mut waiting = false;
        let source = || MeshSource::Made(section.recipe.clone());
        if !Arc::ptr_eq(&made.recipe, &section.recipe) {
            if self.meshes.recut(*mesh, source(), Keep::Passing) {
                *made = Made {
                    recipe: section.recipe.clone(),
                    calm: CALM,
                };
            } else {
                waiting = true;
            }
        } else if made.calm > 1
            || (made.calm == 1 && self.meshes.recut(*mesh, source(), Keep::Final))
        {
            made.calm -= 1;
        }
        if waiting || made.calm > 0 {
            self.visits.next_time(id.owner);
        }
        at
    }
}
