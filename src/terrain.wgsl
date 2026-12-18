@group(0) @binding(1) var<storage,read> vertices: array<vec4f>;
@group(0) @binding(2) var<storage,read> triangles: array<vec4u>;

struct Vertex {
    @builtin(position) clip: vec4f,
    @location(0) local: vec4f,
    @location(1) grid_uv: vec2f,
    @location(2) @interpolate(flat) stitch: u32,
    @location(3) @interpolate(flat) base: u32,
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
@vertex fn vs(@location(0) point: vec4f, @builtin(vertex_index) index: u32, @builtin(instance_index) stitch: u32) -> Vertex {
    var v = project(vec4f(point.xyz-f.mesh_eye.xyz,0.5+point.w*0.5));
    v.stitch = stitch;
    let i = index%1089u;
    v.base = index-i;
    v.grid_uv = vec2f(f32(i%33u),f32(i/33u));
    return v;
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
    let up = normalize(f.g_c.xyz+v.center.xyz*vec3f(1.,1.,f.right_qz.w)/f.sun.w);
    let east = normalize(cross(select(vec3f(0.,0.,1.),vec3f(1.,0.,0.),abs(up.z)>.99),up));
    let x = east*v.shape.y + cross(up,east)*v.shape.x;
    let y = cross(up,x);
    let seed = v.shape.w;
    let k = fract((v.point.w+3.3)*(seed*23.4+2.71));
    let span=select(15.,48.,v.shape.z<0.);
    if v.center.w<0. {
        let height=-v.center.w*(1.-smoothstep(.45*span,span,length(v.center.xyz)));
        let leaf=v.point.xyz;
        let p=x*(leaf.x+leaf.z*.25)+y*leaf.y+up*leaf.z*(.65+k*.56);
        // Reserve [0.51,0.59] below the terrain visibility range for foliage.
        return vec4f(v.center.xyz+height*p,.51+.04*leaf.z+.035*k);
    }
    let q = v.point.xyz*(0.72+0.5*k);
    let end = min(span,.4*span+110.*v.center.w);
    let extent = v.center.w*(1.-smoothstep(end*.65,end,length(v.center.xyz)));
    let p = x*(q.x+q.z*(seed-0.5)*0.6) + y*(q.y*abs(v.shape.z))
          + up*(q.z*(0.36+0.74*fract(seed*17.))+0.25*(k-0.5));
    return vec4f(v.center.xyz+extent*p,0.04+seed*0.42);
}
@vertex fn stone(v: Stone) -> Vertex {
    var out = project(rock(v));
    out.base=0xffffffffu;
    return out;
}
@vertex fn stone_shadow(v: Stone) -> @builtin(position) vec4f {
    return light_clip(rock(v).xyz,false);
}
@fragment fn fs(v: Vertex, @builtin(primitive_index) primitive: u32) -> @location(0) vec4f {
    // Use the exact stitched triangle. Screen derivatives of interpolated
    // positions can vary on skinny faces even with a stationary camera.
    var normal = cross(dpdy(v.local.xyz),dpdx(v.local.xyz));
    if v.base!=0xffffffffu {
        let ids = triangles[v.stitch*2048u+primitive].xyz+vec3u(v.base);
        let a = vertices[ids.x].xyz;
        normal = cross(vertices[ids.y].xyz-a, vertices[ids.z].xyz-a);
    }
    let n = normalize(normal);
    let facing = select(n,-n,dot(n,v.local.xyz)>0.);
    if f.forward_mask.w==5. {
        // Each 2x2 cell is a fan with both diagonals through its centre.
        let p = v.grid_uv;
        let lines = vec4f(p,(p.x+p.y)*.5,(p.x-p.y)*.5);
        var d = abs(lines-round(lines))/max(fwidth(lines),vec4f(.00001));
        // A collapsed edge skips the midpoint of its outer fan triangle.
        let odd = vec2u(round(p))%2u;
        if odd.y==1u && ((p.x<1. && (v.stitch&1u)!=0u) || (p.x>31. && (v.stitch&2u)!=0u)) {d.y=2.;}
        if odd.x==1u && ((p.y<1. && (v.stitch&4u)!=0u) || (p.y>31. && (v.stitch&8u)!=0u)) {d.x=2.;}
        let fill = smoothstep(.35,1.35,min(min(d.x,d.y),min(d.z,d.w)));
        return vec4f(mix(vec3f(.07,.8,.91),vec3f(.035,.06,.09),fill),1.);
    }
    return vec4f(facing*0.5+0.5,v.local.w);
}
