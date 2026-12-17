struct Vertex {
    @builtin(position) clip: vec4f,
    @location(0) local: vec4f,
}

fn project(point: vec4f) -> Vertex {
    let p = point.xyz;
    let scale2 = f.offset.w * f.offset.w;
    var v: Vertex;
    v.clip = vec4f(dot(p,f.right_qz.xyz)/scale2, 1.6*dot(p,f.up_grid.xyz)/scale2,
                   NEAR, dot(p,f.forward_mask.xyz));
    v.local = point;
    return v;
}
@vertex fn vs(@location(0) point: vec4f) -> Vertex {
    return project(vec4f(point.xyz-f.mesh_eye.xyz,0.5+point.w*0.5));
}
@vertex fn shadow(@location(0) point: vec4f, @builtin(instance_index) layer: u32) -> @builtin(position) vec4f {
    return light_clip(point.xyz-f.mesh_eye.xyz,layer==1u);
}
struct Stone {
    @location(0) point: vec4f,
    @location(1) center: vec4f,
    @location(2) shape: vec4f,
}
fn rock(v: Stone) -> vec4f {
    let up = f.summit.xyz;
    let east = normalize(vec3f(-up.y,up.x,0.));
    let x = east*v.shape.y + cross(up,east)*v.shape.x;
    let y = cross(up,x);
    let seed = v.shape.w;
    let k = fract((v.point.w+3.3)*(seed*23.4+2.71));
    let q = v.point.xyz*(0.72+0.5*k);
    let extent = v.center.w*(1.-smoothstep(9.,15.,length(v.center.xyz)));
    let p = x*(q.x+q.z*(seed-0.5)*0.6) + y*(q.y*v.shape.z)
          + up*(q.z*(0.36+0.74*fract(seed*17.))+0.25*(k-0.5));
    return vec4f(v.center.xyz+extent*p,0.04+seed*0.42);
}
@vertex fn stone(v: Stone) -> Vertex {
    return project(rock(v));
}
@vertex fn stone_shadow(v: Stone) -> @builtin(position) vec4f {
    return light_clip(rock(v).xyz,false);
}
@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    let n = normalize(cross(dpdy(v.local.xyz),dpdx(v.local.xyz)));
    let facing = select(n,-n,dot(n,v.local.xyz)>0.);
    return vec4f(facing*0.5+0.5,v.local.w);
}
