// VIIRS composite is a display intensity, not calibrated radiance.
// Apply terrestrial emission before common atmospheric and cloud extinction.
@group(0) @binding(28) var lights: texture_2d<f32>;
fn emission(uv:vec2f, footprint:vec2f, day:f32, local:vec2f) -> vec3f {
    let darkness=1.-smoothstep(-.20,.025,day);
    if darkness<=0. {return vec3f(0.);}
    let lod=clamp(log2(max(1.,max(footprint.x,footprint.y)*8192./2700.)),0.,12.);
    let city=textureSampleLevel(lights,wrap,uv,lod).r*(1.-local.y)+local.x;
    let halo=textureSampleLevel(lights,wrap,uv,lod+1.65).r;
    return darkness*(vec3f(.72,.40,.17)*city*city+vec3f(.028,.012,.004)*halo);
}
