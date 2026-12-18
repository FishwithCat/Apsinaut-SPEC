@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(f32(i & 1u), f32(i >> 1u)) * 4. - 1., 0., 1.);
}

fn hash(p: vec3f) -> f32 {
    var q = fract(p*vec3f(0.1031,0.1030,0.0973));
    q += dot(q,q.yzx+33.33);
    return fract((q.x+q.y)*q.z);
}
fn noise(p: vec3f) -> f32 {
    let i = floor(p);
    let d = fract(p);
    let u = d*d*(3.-2.*d);
    let x = vec3f(1.,0.,0.);
    let y = x.zxy;
    let z = x.yzx;
    return mix(mix(mix(hash(i),hash(i+x),u.x),mix(hash(i+y),hash(i+x+y),u.x),u.y),
               mix(mix(hash(i+z),hash(i+x+z),u.x),mix(hash(i+y+z),hash(i+x+y+z),u.x),u.y),u.z);
}

// Visibility is evaluated against the geometric normal, before bump mapping.
fn visibility(p: vec3f, normal: vec3f) -> f32 {
    if f.summit.w==0. {return 1.;}
    let far = light_clip(p+normal*(1.3*f.mountain.y/2200.),true);
    let uv = far.xy*vec2f(0.5,-0.5)+0.5;
    let z = far.z+.4/8192.;
    let weight = 1.-smoothstep(0.85,0.99,max(max(abs(far.x),abs(far.y)),abs(2.*far.z-1.)));
    var filtered = 1.;
    if f.mountain.y>2200. && weight>0. {
        // A wider footprint softens long, low-angle cast shadows without
        // washing out the independent contact cascade.
        let d = vec2f(.75)/vec2f(textureDimensions(cliffs));
        filtered = .25*(textureSampleCompareLevel(cliffs,shadow_sampler,uv+d,z)
            +textureSampleCompareLevel(cliffs,shadow_sampler,uv-d,z)
            +textureSampleCompareLevel(cliffs,shadow_sampler,uv+vec2f(-d.x,d.y),z)
            +textureSampleCompareLevel(cliffs,shadow_sampler,uv+vec2f(d.x,-d.y),z));
    } else {
        filtered = textureSampleCompareLevel(cliffs,shadow_sampler,uv,z);
    }
    var shade = mix(1.,filtered,weight);
    if dot(p,p)<225. {
        let small = light_clip(p+normal*0.007,false);
        let st = small.xy*vec2f(0.5,-0.5)+0.5;
        let direct = textureSampleCompareLevel(contacts,shadow_sampler,st,small.z+0.002/128.);
        let inside = 1.-smoothstep(0.82,0.99,max(abs(small.x),abs(small.y)));
        shade = min(shade,mix(1.,direct,inside));
    }
    if f.mountain.y>2200. {
        return mix(shade,1.,smoothstep(16000.,24000.,f.mountain.w));
    }
    return mix(shade,1.,smoothstep(3800.,5500.,length(f.shadow_origin.xyz)));
}

fn grid(deg: vec2f, width: vec2f, day: f32) -> vec3f {
    if f.up_grid.w>0. {
        let dist = abs(fract(deg+0.5)-0.5)/width;
        let lines = (1.-smoothstep(vec2f(0.2),vec2f(1.1),dist))*(1.-smoothstep(vec2f(0.05),vec2f(0.3),width));
        return vec3f(0.12,0.3,0.34)*max(lines.x,lines.y)*sqrt(max(0.,day));
    }
    return vec3f(0.);
}
fn expose(radiance: vec3f, pixel: vec4f) -> vec4f {
    // Static sub-code-value dither, attenuated towards black. No history
    // buffer to drag the limb or clouds behind rapid camera turns.
    var k = u32(pixel.x)+1600u*u32(pixel.y);
    k = (k^(k>>16u))*0x7feb352du;
    k = (k^(k>>15u))*0x846ca68bu;
    let dither = f32(k)/4294967296.-.5;
    let mapped = 1.-exp(-max(vec3f(0.),radiance)*f.weather.y);
    return vec4f(mapped+select(dither,0.,f.weather.w==6.)*sqrt(mapped)*0.005,1.);
}
