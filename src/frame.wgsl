// Earth-centred axes, lengths in equatorial radii. g = Q * eye,
// c = eye.Q.eye - 1 evaluated in f64 before upload.
struct Frame {
    g_c: vec4f,
    right_qz: vec4f,
    up_grid: vec4f,
    forward_mask: vec4f,
    sun: vec4f, // w: equatorial radius in metres
    offset: vec4f, // camera relative to terrain origin, metres; w: projection scale
    light_x: vec4f,
    light_y: vec4f,
    summit: vec4f,
    wave_origin: vec4f,
    mesh_eye: vec4f, // eye relative to shared vertex buffer origin, metres
    weather: vec4f, // enabled, exposure multiplier
}
@group(0) @binding(0) var<uniform> f: Frame;
const NEAR = 0.1;

// Sun-space coordinates in metres. The small cascade follows the observer
// on a whole-texel grid. The far one stays centred on the summit.
fn light_clip(p: vec3f, far: bool) -> vec4f {
    let q = select(p,p+f.offset.xyz,far);
    let xy = vec2f(dot(q,f.light_x.xyz),dot(q,f.light_y.xyz));
    let snap = vec2f(f.light_x.w,f.light_y.w);
    let uv = select((xy+snap)/8.,xy/2200.,far);
    let z = dot(q,f.sun.xyz)/select(128.,8192.,far);
    return vec4f(uv,0.5+z,1.);
}
