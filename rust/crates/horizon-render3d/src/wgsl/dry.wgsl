// dry.wgsl: what weather does to a surface where there is none, which is nothing. The second version of the materials has
// wet.wgsl in its place. Goes after shade.wgsl.

fn soaks(material: GpuMaterial, roughness: f32) -> f32 { return 0.0; }
fn dry_inside(material: GpuMaterial) -> f32 { return 0.0; }
fn weathered(kind: u32, g: GBuffer, s: Surface, soaked: f32, bumps: f32, inside: f32) -> GBuffer { return g; }
