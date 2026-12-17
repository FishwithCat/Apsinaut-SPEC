@group(0) @binding(1) var relief: texture_2d<f32>;
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(3) var contacts: texture_depth_2d;
@group(0) @binding(4) var cliffs: texture_depth_2d;
@group(0) @binding(5) var shadow_sampler: sampler_comparison;

// Body-fixed mineral bands and filtered grains. Use scaled coordinates at
// orbital distances and camera-relative metres for the fine detail.
fn regolith(up: vec3f, h: f32, normal: vec3f, p: vec3f) -> vec3f {
    let region = noise(up*23.)*0.62 + noise(up*84.)*0.38;
    let coarse = noise(up*430.);
    let veins = mix(0.52*coarse+0.31*noise(up*1830.)+0.17*noise(up*6420.),
                    coarse,smoothstep(35000.,140000.,length(p)));
    let slope = 1.-max(0.,dot(normal,up));
    let dust = mix(vec3f(0.128,0.048,0.025),vec3f(0.49,0.26,0.127),region);
    let stone = mix(vec3f(0.105,0.074,0.065),vec3f(0.32,0.245,0.205),veins);
    let band = smoothstep(0.52,0.88,sin(h*0.024+veins*11.));
    var color = mix(dust,stone,smoothstep(0.015,0.16,slope));
    color = mix(color,vec3f(0.53,0.414,0.299),smoothstep(1100.,3000.,h)*0.8);
    let dist = length(p);
    color *= 0.65 + 0.64*veins + 0.055*band*(1.-smoothstep(20000.,70000.,dist));
    // Follow eroded strata with two scales of body-fixed rock texture.
    if dist<42000. {
        let q = (f.offset.xyz+p)*vec3f(1.7,1.,1.);
        let strata = 0.55*noise(q*0.009) + 0.28*noise(q*0.024) + 0.17*noise(q*0.072);
        let mineral = smoothstep(0.19,0.78,strata);
        let weight = (1.-smoothstep(16000.,42000.,dist)) * (0.45+0.55*smoothstep(0.,0.08,slope));
        color *= mix(1.,0.48+0.95*mineral,weight);
    }
    if dist<2400. {
        let q = f.offset.xyz+p;
        let patches = noise(q*0.29)*0.70 + noise(q*1.4)*0.30;
        color *= mix(0.55+patches*0.9,1.,smoothstep(240.,2400.,dist));
        if dist<120. {
            let gravel = noise(q*8.);
            let grain = noise(q*45.);
            let fleck = smoothstep(0.63,0.86,gravel);
            color *= mix(0.52+gravel*0.89-0.55*fleck,1.,smoothstep(30.,120.,dist));
            color *= mix(0.56+0.92*grain,1.,smoothstep(5.,26.,dist));
        }
    }
    return color;
}

@fragment fn fs(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let xy = (pixel.xy-vec2f(800.,500.))/vec2f(800.,-800.);
    let ray = normalize(f.forward_mask.xyz+xy.x*f.right_qz.xyz+xy.y*f.up_grid.xyz);
    let qr = ray*vec3f(1.,1.,f.right_qz.w);
    let a = dot(qr,ray);
    let b = -dot(ray,f.g_c.xyz);
    let d = discriminant(ray,a,b);
    let z = textureLoad(depth,vec2i(pixel.xy),0);
    let analytic = f.weather.z>0.;
    var hit = z>0.;
    var t = NEAR/(max(z,1e-12)*dot(ray,f.forward_mask.xyz)*f.sun.w);
    if analytic || f.forward_mask.w==1. {
        hit = b>0. && d>=0.;
        t = f.g_c.w/max(b+sqrt(max(0.,d)),1e-8);
    }
    if f.forward_mask.w==1. || f.forward_mask.w==2. {
        return vec4f(vec3f(select(0.,1.,hit)),1.);
    }
    let up = normalize(f.g_c.xyz+t*qr);
    let deg = vec2f(atan2(up.y,up.x),asin(clamp(up.z,-1.,1.)))*57.29578;
    let width = max(fwidth(deg),vec2f(1e-6));
    var source = vec3f(1.,0.95,0.86)*36.*(1.-smoothstep(0.0043,0.005,length(ray-f.sun.xyz)));
    if hit {
        let data = textureLoad(relief,vec2i(pixel.xy),0);
        let n = select(normalize(data.rgb*2.-1.),up,analytic);
        let p = ray*(t*f.sun.w);
        let q = f.g_c.w+t*(a*t-2.*b);
        let h = q*f.sun.w/(1.+sqrt(max(0.,1.+q)));
        let day = dot(up,f.sun.xyz);
        let direct = max(0.,dot(n,f.sun.xyz))*visibility(p,n)*smoothstep(-0.04,0.03,day);
        let stone = data.a<0.5 && !analytic;
        let ao = select(max(0.1,data.a*2.-1.),1.,analytic || stone);
        let ambient = 0.075*ao*smoothstep(-0.14,0.12,day);
        let albedo = select(regolith(up,h,n,p),vec3f(0.32),analytic);
        source = albedo*select(1.,0.32+data.a,stone)*(ambient+1.75*direct*sun_filter(max(0.,h*0.001),day))+grid(deg,width,day);
    }
    return expose(f.weather.y*air(ray,qr,a,b,t,hit,source,vec4f(0.)),pixel);
}
