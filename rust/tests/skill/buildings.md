## Floor plans and openings

A floor plan uses the `Path3D` of the same entity with `closed: true` and `corners: sharp`. Draw the outline in its local XZ plane. `inner_walls` is a list of `(x1, z1, x2, z2)` wall segments. `height` is the distance between floors and `thickness` is the wall thickness in meters.

Add `Opening3D` to a child of the plan. `wall` counts from zero and follows the outline before the inner walls. `along` is the distance from the start of that wall to the middle of the opening. `size` is width and height, `sill` is the height above the floor, and `floor: 0` means the ground floor. The optional `model` is fitted to the opening as fixed trim. The opening entity is placed in the wall whenever the plan updates. For a moving door, leave `model` empty and attach the door as your own child of the opening. An opening with a missing wall stays in the scene and shows a warning.

`roof` can be `none`, `flat`, `gable` or `hip`. `roof_overhang` sets how far it extends beyond the walls. `roof_thickness` sets the height of its edge, 0.18 m by default. Gable and hip roofs also use `roof_pitch`. An outline that lacks right angles uses a flat roof. A stair block on a child opens the slab above when the stairs reach it.

`outer_material`, `inner_material`, `floor_material` and `roof_material` name material files. The gable walls use the exterior wall material. `roof_trim_material` can give the underside and fascia a different material. On the roof surface, a material's `tile_size` gives the repeat in meters along the eaves and up the slope.

## Edited blocks and kit pieces

`BlockMesh3D.mesh` points to a `.block.json` file of vertices, polygon faces and material slots. Hex writes the file when you edit a shape. `materials` applies material files in slot order. Collision follows the cooked triangles. An edited block or a plan can be used with `Breakable3D`.

`KitPiece3D` goes on the root of a 3D prefab. `size` is the extent of the piece in meters. Its `sides` name connections for +X, -X, +Y, -Y, +Z and -Z. Matching names on facing sides snap together. Put the prefab origin at the base, centred along X and Z.

> Use **Building Kit** in the 3D Create menu to choose a kit prefab. R turns it by a quarter turn. Drag in **Row** or **Area** mode to place several pieces at once. **Replace with Art** keeps a disabled block under its art so **Restore Blocks** can bring it back.
