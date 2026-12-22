// brdf_table.wgsl: cs_brdf_table, the table that brdf.wgsl describes. It never changes, so it is made once. Put it
// after brdf.wgsl.
@group(0) @binding(0) var table_out: texture_storage_2d<rgba16float, write>;
const SAMPLES = 2048u;

@compute @workgroup_size(8, 8)
fn cs_brdf_table(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = vec2<f32>(id.xy) / 31.0;
    let n_v = clamp(at.x * at.x, 1.0e-3, 1.0);
    let alpha = alpha_of(at.y);
    let v = vec3<f32>(sqrt(1.0 - n_v * n_v), 0.0, n_v);
    var sum = vec2<f32>(0.0);
    for (var i = 0u; i < SAMPLES; i++) {
        let u = (f32(i) + 0.5) / f32(SAMPLES);
        let turn = 2.0 * PI * f32(reverseBits(i)) * 2.3283064e-10;
        // A visible normal: a point of a spherical cap in the space where the surface is a sphere (Dupuy and
        // Benyoub 2023).
        let vs = normalize(vec3<f32>(alpha * v.xy, v.z));
        let z = (1.0 - u) * (1.0 + vs.z) - vs.z;
        let side = sqrt(clamp(1.0 - z * z, 0.0, 1.0));
        let hs = vec3<f32>(side * cos(turn), side * sin(turn), z) + vs;
        let h = normalize(vec3<f32>(alpha * hs.xy, max(hs.z, 1.0e-6)));
        let l = reflect(-v, h);
        if l.z <= 0.0 { continue; }
        // What is left of the lobe over its density: G2 / G1.
        let a2 = alpha * alpha;
        let gv = sqrt(a2 + (1.0 - a2) * n_v * n_v);
        let gl = sqrt(a2 + (1.0 - a2) * l.z * l.z);
        let weight = l.z * (n_v + gv) / (n_v * gl + l.z * gv);
        let grazing = pow(1.0 - clamp(dot(v, h), 0.0, 1.0), 5.0);
        sum += weight * vec2<f32>(1.0 - grazing, grazing);
    }
    textureStore(table_out, id.xy, vec4<f32>(sum / f32(SAMPLES), 0.0, 1.0));
}
