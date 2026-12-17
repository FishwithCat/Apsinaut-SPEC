@group(0) @binding(1) var weather: texture_2d<f32>;
@group(0) @binding(2) var wrap: sampler;
@group(0) @binding(3) var depth: texture_depth_2d;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(f32(i & 1u), f32(i >> 1u))*4.-1.,0.,1.);
}

// Weighted diffuse, direct, opacity and first moment of distance. Integrate
// in kilometres, splitting at the tangent even when both limbs are visible.
@fragment fn fs(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let xy = (pixel.xy-vec2f(400.,250.))/vec2f(400.,-400.);
    let ray = normalize(f.forward_mask.xyz+xy.x*f.right_qz.xyz+xy.y*f.up_grid.xyz);
    let r = f.sun.w*0.001;
    let a = dot(ray,ray*vec3f(1.,1.,f.right_qz.w));
    let b = -dot(f.g_c.xyz,ray)*r;
    let c = f.g_c.w*r*r;
    let d = b*b-a*c;
    let outer = d+a*4.*(2.*r+4.);
    if outer<=0. || f.weather.x==0. {return vec4f(0.);}
    let inner = sqrt(max(0.,d+a*2.*(2.*r+2.)));
    let z = textureLoad(depth,vec2i(pixel.xy*2.),0);
    let limit = NEAR*0.001/(max(z,1e-12)*dot(ray,f.forward_mask.xyz));
    let eye = weather_pos(f.offset.xyz);
    let dir = weather_pos(ray*1000.);
    let sun = weather_pos(f.sun.xyz*1000.);
    // Stable screen-space stratification for undersampled grazing views.
    let jitter = fract(52.982*fract(dot(pixel.xy,vec2f(0.06711,0.005837))))-0.5;
    var acc = vec4f(0.);
    for(var side=0;side<2;side++) {
        if side==1 && d>=0. && b>0. {break;}
        let start = max(0.,(b+select(-sqrt(outer),inner,side==1))/a);
        let end = min(limit,(b+select(-inner,sqrt(outer),side==1))/a);
        if end<=start {continue;}
        let span = end-start;
        // Short fixed intervals around an observer inside the cloud. The
        // clipped final interval shrinks continuously at the shell boundary.
        let near = 1.-smoothstep(0.,3.,start);
        let step = mix(max(span/28.,0.16),0.038,near);
        let growth = near*0.17;
        var left = start;
        for(var i=0;i<48;i++) {
            let right = min(end,left+step+growth*(left-start));
            let ds = right-left;
            let t = mix(left,right,0.5+jitter*0.64*smoothstep(0.23,0.75,ds));
            left = right;
            if ds<=0. {break;}
            let q = c+t*(a*t-2.*b);
            let h = q/(2.*r+3.);
            let p = eye+t*dir;
            let lod = log2(max(0.018,t*0.0056+ds*3.3));
            let base = cover(p,lod);
            let profile = smoothstep(2.,2.35,h)*(1.-smoothstep(2.45,4.,h));
            if base+profile*0.17<0.595 {continue;}
            let detail = textureSampleLevel(weather,wrap,(p.xy+p.z*vec2f(0.37,-0.69))/5.,lod+5.6).g;
            let density = smoothstep(0.695,0.88,base+profile*0.17+0.20*(detail-0.5))*profile;
            let weight = (1.-acc.z)*(1.-exp(-density*ds*6.));
            let above = cover(p+sun*0.48,lod+0.6);
            let block = smoothstep(0.52,0.78,above)*(1.-smoothstep(2.3,4.,h));
            let direct = exp(-2.4*block-0.56*density);
            acc += weight*vec4f(0.20+0.17*(h-2.)+0.10*(detail-0.5),direct,1.,t);
            if acc.z>0.996 {break;}
        }
    }
    return acc;
}
