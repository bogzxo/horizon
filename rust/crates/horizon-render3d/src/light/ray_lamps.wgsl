// One soft visibility bit per light, using the existing 4 x 4 disk
// sequence. Tile readers share results between compatible surfaces.
// Lighting reuses its normal- and depth-aware reconstruction of these bits.
@group(2) @binding(0) var lamp_scene: acceleration_structure;

fn comes_through(i: u32, from_here: Asking) -> bool {
    let p = from_here.position;
    let light = lights[i];
    let d = light.position - p;
    let d2 = dot(d,d);
    if d2 >= light.range * light.range { return false; }
    let reach = bitcast<f32>(lighting_inputs[1].y);
    let normal = lit_side(from_here, -d);
    if dot(normal,d) <= 0. || d2 < 1e-8 ||
        max(dot(p,p),dot(light.position,light.position)) > reach*reach {
        return lamp_map_visibility(i, from_here);
    }
    let distance = sqrt(d2);
    let axis = d / distance;
    if light.kind == 1u && dot(-axis, light.direction) <= light.cos_outer { return false; }
    let bias = clamp(0.38*from_here.across, 0.0008, 0.04);
    // A ray stops at the surface facing the receiver. A luminaire's
    // own housing, and objects beyond the light, cannot eclipse it.
    let radius = clamp(light.source_radius,0.0,distance);
    let disc = from_here.taps.edge;
    let stop = distance - max(bias, radius * sqrt(max(0.,1. - dot(disc,disc))));
    if stop <= bias { return true; }
    let up = select(vec3<f32>(0,1,0),vec3<f32>(1,0,0),abs(axis.y) > 0.95);
    let side = normalize(cross(up,axis));
    let offset = radius * (disc.x * side + disc.y * cross(axis,side));
    let start = view.camera_pos + (p + bias*normal);
    let sample = stop*axis + offset - bias*normal;
    let ray_length = length(sample);
    if ray_length <= 2.*bias {return true;}
    var query: ray_query;
    rayQueryInitialize(&query,lamp_scene,RayDesc(5u,1u,bias,ray_length-bias,start,sample/ray_length));
    let pending = rayQueryProceed(&query);
    if !pending && rayQueryGetCommittedIntersection(&query).kind != 0u { return false; }
    // Skinned, masked and wind-driven geometry remains in the atlas.
    // Rigid-only scenes can dispatch without this second test.
    if lighting_inputs[1].z != 0u || pending { return lamp_map_visibility(i,from_here); }
    return true;
}
