// Body-centred axes, lengths in equatorial radii. g = Q * eye,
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
    wave_origin: vec4f, // w: daylight optical table blend
    mesh_eye: vec4f, // eye relative to shared vertex buffer origin, metres; w: base image only
    weather: vec4f, // clouds enabled, exposure multiplier, material (-1 dry shading, 1 calibration), offline probe
    shadow_origin: vec4f, // w: adaptive daylight integration
    bounds: vec4f, // regional terrain west, south, east, north
    mountain: vec4f, // material fade in degrees, far half-span, depth, AGL
    drift: vec4f, // integrated wind and shear (m)
    wind: vec4f, // surface velocity (m/s) and lifecycle phases
}
@group(0) @binding(0) var<uniform> f: Frame;
const NEAR = 0.1;

// Sun-space coordinates in metres. The small cascade follows the observer
// on a whole-texel grid. The far one uses a stable local anchor.
fn light_clip(p: vec3f, far: bool) -> vec4f {
    let q = select(p,p+f.shadow_origin.xyz,far);
    let xy = vec2f(dot(q,f.light_x.xyz),dot(q,f.light_y.xyz));
    let snap = vec2f(f.light_x.w,f.light_y.w);
    let uv = select((xy+snap)/8.,xy/f.mountain.y,far);
    let z = dot(q,f.sun.xyz)/select(128.,f.mountain.z,far);
    return vec4f(uv,0.5+z,1.);
}

// In the far field b² and ac nearly cancel at the limb. In unit-sphere
// coordinates the discriminant is |v|² - |eye × v|².
fn discriminant(ray: vec3f, a: f32, b: f32) -> f32 {
    if f.g_c.w<.5 {return b*b-a*f.g_c.w;}
    let scale = sqrt(f.right_qz.w);
    let v = ray*vec3f(1.,1.,scale);
    let eye = f.g_c.xyz/vec3f(1.,1.,scale);
    let offset = cross(eye,v);
    return a-dot(offset,offset);
}

// Above the atmosphere the half-float cloud buffer stores distance
// relative to the front of the reference ellipsoid (or closest approach).
fn cloud_origin(ray: vec3f, a: f32, b: f32) -> f32 {
    if f.g_c.w<.5 {return 0.;}
    return (b-sqrt(max(0.,discriminant(ray,a,b))))/a;
}

// Weather-frame vectors are ENU at the fixed material origin. A rotation
// generator gives a tangent velocity without longitude or a polar singularity.
fn weather_axes() -> mat3x3f {
    let up=f.summit.xyz;
    let east=normalize(vec3f(-up.y,up.x,0.));
    return mat3x3f(east,cross(up,east),up);
}
fn tangent_flow(n:vec3f, motion:vec2f) -> vec3f {
    return vec3f(motion*n.z,-dot(n.xy,motion));
}
fn layer_flow(n:vec3f, y:f32, drift:vec4f) -> vec3f {
    return tangent_flow(n,drift.xy+clamp(y,0.,1.)*drift.zw);
}
