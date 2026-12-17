@group(0) @binding(1) var weather: texture_2d<f32>;
@group(0) @binding(2) var wrap: sampler;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var coverage_map: texture_2d<f32>;
@group(0) @binding(5) var billows: texture_3d<f32>;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(f32(i & 1u), f32(i >> 1u))*4.-1.,0.,1.);
}

fn shape(p: vec3f, footprint: f32) -> f32 {
    if footprint>=.65 {return 0.;}
    // Fade unresolved octaves to their mean before they can alias.
    let coarse = textureSampleLevel(billows,wrap,p/8.,0.).r-.5;
    var fine = 0.;
    if footprint<.19 {fine = textureSampleLevel(billows,wrap,p.yzx/2.3,0.).r-.5;}
    return .38*coarse*(1.-smoothstep(.08,.65,footprint))
        + .17*fine*(1.-smoothstep(.02,.19,footprint));
}

fn cloud_height(t:f32,ray:vec3f,r:f32,a:f32,b:f32,c:f32)->f32 {
    if f.g_c.w<.5 {return (c+t*(a*t-2.*b))/(2.*r+CLOUD_MID);}
    let q = vec3f(1.,1.,f.right_qz.w);
    let pos = f.g_c.xyz/q+(t/r)*ray;
    return (dot(pos,pos*q)-1.)*(.5*r);
}

fn profile(y: f32) -> f32 {
    return smoothstep(0.,.13,y)*(1.-smoothstep(.23,1.,y));
}

// Diffuse, direct, opacity and first moment of distance. Integrate in km.
// Fixed midpoints remove any dependence of the sample phase on screen XY.
@fragment fn fs(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let reference = f.weather.w==2. || f.weather.w==8.;
    let coord = pixel.xy*select(2.,1.,reference);
    let xy = (coord-vec2f(800.,500.))/vec2f(800.,-800.);
    let ray = normalize(f.forward_mask.xyz+xy.x*f.right_qz.xyz+xy.y*f.up_grid.xyz);
    let r = f.sun.w*.001;
    let a = dot(ray,ray*vec3f(1.,1.,f.right_qz.w));
    let b = -dot(f.g_c.xyz,ray)*r;
    let c = f.g_c.w*r*r;
    var d = b*b-a*c;
    if f.g_c.w>=.5 {d = discriminant(ray,a,b/r)*r*r;}
    let outer = d+a*CLOUD_HIGH*(2.*r+CLOUD_HIGH);
    if outer<=0. || f.weather.x==0. {return vec4f(0.);}
    let inner = sqrt(max(0.,d+a*CLOUD_LOW*(2.*r+CLOUD_LOW)));
    let z = textureLoad(depth,vec2i(coord),0);
    let limit = NEAR*.001/(max(z,1e-12)*dot(ray,f.forward_mask.xyz));
    let eye = weather_pos(f.offset.xyz);
    let dir = weather_pos(ray*1000.);
    let sun = weather_pos(f.sun.xyz*1000.);
    let thickness = CLOUD_HIGH-CLOUD_LOW;
    let pixel_angle = f.offset.w/400.;
    let count = select(2,4,reference);
    // Optional controls for comparing the original correlated offset and
    // a low-correlation alternative. Both are off in the viewer.
    var jitter = 0.;
    if f.weather.w==4. {
        jitter = fract(52.982*fract(dot(pixel.xy,vec2f(.06711,.005837))))-.5;
    } else if f.weather.w==7. {
        var k = u32(pixel.x)+800u*u32(pixel.y);
        k = (k^(k>>16u))*0x7feb352du;
        k = (k^(k>>15u))*0x846ca68bu;
        jitter = f32(k)/4294967296.-.5;
    }
    var acc = vec4f(0.);
    for(var side=0;side<2;side++) {
        if side==1 && d>=0. && b>0. {break;}
        let start = max(0.,(b+select(-sqrt(outer),inner,side==1))/a);
        let end = min(limit,(b+select(-inner,sqrt(outer),side==1))/a);
        if end<=start {continue;}
        // Anchor intervals to the eye, independent of neighbouring rays'
        // shell entry points. Only the first and last cells are clipped.
        let altitude = .5*f.g_c.w*r;
        let gap = max(0.,abs(altitude-CLOUD_MID)-.5*thickness);
        let growth = .072/(1.+1.55*gap)+.00024
            + .0011*smoothstep(10.,26.,gap)*(1.-smoothstep(40.,130.,gap));
        let base_step = .035+.073*smoothstep(3.,70.,gap);
        let origin = base_step/growth;
        let ratio = log2(1.+growth);
        let index = floor(log2(1.+start/origin)/ratio);
        var edge = origin*(exp2((index+1.)*ratio)-1.);
        // Reserve enough cells for the far limb, but never spread that
        // distance uniformly over nearby fog. In the shell the first few
        // metres must still be integrated even on a 200 km tangent.
        let first = max(base_step+growth*start,
            (end-start)*growth/(exp2(74.*ratio)-1.));
        var left = start;
        for(var i=0;i<76;i++) {
            let right = min(end,edge);
            let width = right-left;
            if width<=0. {edge=left+first; continue;}
            // Hold the filter footprint fixed when subdividing for the
            // offline reference. Only quadrature and resolution change.
            let stride = max(width,base_step+growth*left);
            let footprint = max(pixel_angle*left,min(.88*stride,.16+.012*left));
            let ds = width/f32(count);
            // Two extinction samples share a single sun probe at the
            // opacity centroid. Skip the sun path for empty intervals.
            var mass = 0.;
            var depth_sum = 0.;
            var blocking = 0.;
            var scattering = 0.;
            for(var sub=0;sub<count;sub++) {
                let t = left+ds*(f32(sub)+.5+jitter*.64*smoothstep(.23,.75,ds));
                let h = cloud_height(t,ray,r,a,b,c);
                let y = (h-CLOUD_LOW)/thickness;
                let p = eye+t*dir;
                let base = cover(p,footprint);
                let column = profile(y);
                let bulk = base+.235*column;
                if bulk<.55 {continue;}
                let detail = shape(p,footprint);
                let density = smoothstep(.757,.947,bulk+detail)*column;
                if density<=0. {continue;}
                let weight = (1.-mass)*(1.-exp(-density*ds*6.2));
                mass += weight;
                depth_sum += weight*t;
                blocking += weight*density;
                scattering += weight*(.16+.33*y+.07*column+.17*detail);
            }
            if mass>0. {
                let distance = depth_sum/mass;
                let above = eye+distance*dir+sun*.29;
                let h = cloud_height(distance,ray,r,a,b,c);
                let sky = profile((h-CLOUD_LOW+sun.z*.29)/thickness);
                var next = cover(above,footprint+.10);
                if footprint<.65 {
                    let rim = textureSampleLevel(billows,wrap,above/8.,0.).r-.5;
                    next += .23*rim*(1.-smoothstep(.38,.65,footprint));
                }
                let block = smoothstep(.684,.875,next+.235*sky)*sqrt(sky);
                let direct = exp(-3.25*block-1.25*blocking/mass);
                acc += (1.-acc.z)*vec4f(scattering,direct*mass,mass,depth_sum);
            }
            if right>=end {break;}
            left=right;
            edge=right+first+growth*(right-start);
            if acc.z>.997 {break;}
        }
    }
    acc.w -= acc.z*cloud_origin(ray,a,b/r)*r;
    return acc;
}
