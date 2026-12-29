// brick_shape.wgsl: shared by the depth test and the cell rasterizer.
const BRICK_TRIANGLES = 6u;                       // X, Y and Z, each facing up its axis and then down
const CELL_GROWTH = 1.15;
@group(0) @binding(3) var brick_hzb: texture_2d<f32>;
@group(0) @binding(4) var plant_depth: texture_depth_2d;
