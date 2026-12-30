//! The worker reads edited polygons and builds plans, for rendering or as closed solids.

use horizon_build::PolygonMesh;

use super::{AssetPath, CookFailure, MadeMesh};
use crate::render3d::nanite::mesh3d::TriMesh;

pub(super) fn mesh(
    recipe: &MadeMesh,
    solid: bool,
    read: impl FnOnce(&AssetPath) -> Result<Vec<u8>, CookFailure>,
) -> Result<(TriMesh, Vec<String>), CookFailure> {
    let failure = |reason| CookFailure::Made {
        what: recipe.title(),
        reason,
    };
    match recipe {
        MadeMesh::Building(plan) if solid => Ok((
            plan.solid().map_err(|why| failure(why.to_string()))?,
            vec![],
        )),
        MadeMesh::Building(plan) => {
            let built = plan.build().map_err(|why| failure(why.to_string()))?;
            let mut warnings = built
                .roof_fault
                .into_iter()
                .map(|why| format!("Floor plan: {why}. Using a flat roof."))
                .collect::<Vec<_>>();
            for (index, opening) in built.openings.iter().enumerate() {
                if let Err(fault) = opening {
                    warnings.push(format!("Floor plan opening {}: {fault}.", index + 1));
                }
            }
            Ok((built.mesh, warnings))
        }
        MadeMesh::BlockDraft(mesh) => Ok((
            polygon(mesh).map_err(|why| failure(why.to_string()))?,
            vec![],
        )),
        MadeMesh::Polygon { file, parts } => {
            let bytes = read(file)?;
            let source: PolygonMesh = serde_json::from_slice(&bytes)
                .map_err(|why| failure(format!("{}: {why}", file.as_str())))?;
            let mesh =
                polygon(&source).map_err(|why| failure(format!("{}: {why}", file.as_str())))?;
            let parts = parts
                .iter()
                .map(|part| {
                    Ok(crate::blockout3d::csg::CsgOperand {
                        name: part.name.clone(),
                        operation: part.operation,
                        mesh: part.block.mesh()?,
                        transform: part.transform,
                    })
                })
                .collect::<Result<Vec<_>, CookFailure>>()?;
            let mesh = crate::blockout3d::csg::combine(&mesh, &parts)?;
            Ok((mesh, vec![]))
        }
        _ => Err(failure("the source is not a building or block".into())),
    }
}

fn polygon(source: &PolygonMesh) -> Result<TriMesh, horizon_build::EditError> {
    let mut mesh = source.triangulate()?;
    for (index, slot) in mesh.slots.iter_mut().enumerate() {
        slot.name = format!("Slot {index}");
    }
    Ok(mesh)
}
