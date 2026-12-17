@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var filtering: sampler;

struct Vertex {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
}
@vertex fn vs(@builtin(vertex_index) i:u32) -> Vertex {
    let p = vec2f(f32(i & 1u), f32(i >> 1u)) * 2.;
    return Vertex(vec4f(p*2.-1.,0.,1.), vec2f(p.x,1.-p.y));
}
@fragment fn fs(v:Vertex) -> @location(0) vec4f {
    return textureSample(scene, filtering, v.uv);
}
