@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var world: texture_2d<f32>;
@group(0) @binding(3) var islands: texture_2d<f32>;
@group(0) @binding(4) var sunlight: texture_2d<f32>;
@group(0) @binding(5) var relief: texture_2d<f32>;
@group(0) @binding(6) var depth: texture_depth_2d;

@group(0) @binding(7) var contacts: texture_depth_2d;
@group(0) @binding(8) var cliffs: texture_depth_2d;
@group(0) @binding(9) var shadow_sampler: sampler_comparison;
@group(0) @binding(10) var gravel: texture_2d<f32>;
@group(0) @binding(11) var coast: texture_2d<f32>;
@group(0) @binding(12) var wrap: sampler;

@group(0) @binding(13) var slopes: texture_2d<f32>;
@group(0) @binding(14) var waves: texture_2d<f32>;

@group(0) @binding(15) var weather: texture_2d<f32>;
@group(0) @binding(16) var clouds: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(f32(i & 1u), f32(i >> 1u)) * 4. - 1., 0., 1.);
}

fn extinction_at(h: f32) -> vec3f {
    return vec3f(0.0058,0.0135,0.0331)*exp(-h/8.) + 0.0044*exp(-h/1.2)
        + vec3f(0.00065,0.00188,0.000085)*max(0.,1.-abs(h-25.)/15.);
}

fn sun_filter(h: f32, mu: f32) -> vec3f {
    let horizon = -sqrt(h*(12742.+h))/(6371.+h);
    let visible = smoothstep(-0.00465,0.00465,mu-horizon);
    if visible==0. {return vec3f(0.);}
    let elevation = max(horizon+0.000001,mu);
    // Verification only: integrate the sun path directly instead of using
    // the table. Camera integration and exposure are identical in both runs.
    if f.forward_mask.w<0. {
        let r = 6371.+h;
        let b = r*elevation;
        if b<0. && b*b>h*(r+6371.) {return vec3f(0.);}
        let ds = (sqrt(max(0.,b*b+(100.-h)*(6471.+r)))-b)/48.;
        var tau = vec3f(0.);
        for(var i=0;i<48;i++) {
            let t = (f32(i)+0.5)*ds;
            let alt = sqrt(r*r+t*(t+2.*b))-6371.;
            tau += extinction_at(alt);
        }
        return visible*exp(-ds*tau);
    }
    let uv = sqrt(vec2f((elevation-horizon)/(1.-horizon),h*0.01));
    let size = vec2f(textureDimensions(sunlight));
    return visible*textureSampleLevel(sunlight,linear_sampler,(uv*(size-1.)+0.5)/size,0.).rgb;
}

// Single scattering. The atmosphere is a family of scaled ellipsoids. Keep
// the small residual of Q(p)-1 throughout, including for grazing rays.
fn air(ray: vec3f, qr: vec3f, a: f32, b: f32, end: f32, source: vec3f, cloud: vec4f) -> vec3f {
    let radius = f.sun.w*0.001;
    let top = 100./radius;
    let disc = b*b-a*(f.g_c.w-top*(2.+top));
    if disc <= 0. { return source; }
    let entry = max(0.,(b-sqrt(disc))/a);
    let exit = min(end,(b+sqrt(disc))/a);
    if exit<=entry {return source;}
    let mu = dot(ray,f.sun.xyz);
    let phase_r = 0.05968*(1.+mu*mu);
    let phase_m = 0.0315*pow(max(0.01,1.6084-1.56*mu),-1.5);
    var light = vec3f(0.);
    var trans = vec3f(1.);
    let closest = clamp(b/a,entry,exit);
    let span = exit-entry;
    let cloud_t = cloud.w/(max(cloud.z,1e-6)*radius);
    let cloud_n = normalize(f.g_c.xyz+cloud_t*qr);
    let day = dot(cloud_n,f.sun.xyz);
    let sunlit = sun_filter(3.,day);
    let ambient = vec3f(0.84,1.02,1.26)*smoothstep(-0.065,0.32,day);
    let lit = cloud.x*ambient+cloud.y*sunlit*(1.92+2.1*pow(max(mu,0.),12.));
    // Clip the half-resolution integral at full-resolution silhouettes.
    let amount = smoothstep(-0.16,0.16,(end-cloud_t)*radius)
        * (1.-0.85*smoothstep(80.,350.,cloud_t*radius)*smoothstep(0.045,0.13,0.13-abs(dot(cloud_n,ray))));
    let opacity = cloud.z*amount;
    var front = vec3f(1.);
    // Preserve integration density through the twilight terminator.
    let count = select(12,3,span*radius<2.);
    // Quadratic distribution on either side of closest approach.
    let first = -sqrt(max(0.,closest-entry));
    let last = sqrt(max(0.,exit-closest));
    var left = entry;
    for(var i=0; i<count; i++) {
        let u = mix(first,last,f32(i+1)/f32(count));
        let right = closest+u*abs(u);
        let t = (left+right)*0.5;
        let ds = (right-left)*radius;
        let before = clamp((cloud_t-left)/max(1e-10,right-left),0.,1.);
        left = right;
        let q = f.g_c.w+t*(a*t-2.*b);
        let h = max(0.,radius*q/(1.+sqrt(1.+q)));
        let cosine = dot(normalize(f.g_c.xyz+t*qr),f.sun.xyz);
        let solar = sun_filter(h,cosine);
        let rayleigh = vec3f(0.0058,0.0135,0.0331)*exp(-h/8.);
        let mie = 0.0044*exp(-h/1.2);
        let extinction = max(extinction_at(h),vec3f(1e-8));
        let attenuation = exp(-extinction*ds);
        let scattering = rayleigh*phase_r+mie*(0.9*phase_m);
        let diffuse = vec3f(0.035,0.06,0.105)*smoothstep(-0.08,0.32,cosine)*exp(-h/16.);
        light += trans*(1.-opacity*(1.-before))*(solar+diffuse)*scattering*((1.-attenuation)/extinction);
        front *= mix(vec3f(1.),attenuation,before);
        trans *= attenuation;
    }
    let sky_weight = 1.-smoothstep(0.,0.86,b);
    return source*trans*(1.-opacity) + lit*amount*front + mix(vec3f(3.5,4.,5.),vec3f(7.,8.4,10.2),sky_weight)*light;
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
    let far = light_clip(p+normal*1.3,true);
    let uv = far.xy*vec2f(0.5,-0.5)+0.5;
    let wide = textureSampleCompareLevel(cliffs,shadow_sampler,uv,far.z+0.4/8192.);
    let weight = 1.-smoothstep(0.85,0.99,max(abs(far.x),abs(far.y)));
    var shade = mix(1.,wide,weight);
    if dot(p,p)<225. {
        let small = light_clip(p+normal*0.007,false);
        let st = small.xy*vec2f(0.5,-0.5)+0.5;
        let direct = textureSampleCompareLevel(contacts,shadow_sampler,st,small.z+0.002/128.);
        let inside = 1.-smoothstep(0.82,0.99,max(abs(small.x),abs(small.y)));
        shade = min(shade,mix(1.,direct,inside));
    }
    return mix(shade,1.,smoothstep(3800.,5500.,length(f.offset.xyz)));
}

// Short horizon samples for diffuse occlusion at the foot of stones.
// Reconstruct neighbours in metres, ignoring the sky and distant edges.
fn contact_ao(pixel: vec2f, p: vec3f, normal: vec3f) -> f32 {
    let span = clamp(220./length(p),3.,100.);
    var occ = 0.;
    for (var i=0; i<10; i++) {
        let angle = f32(i)*2.4;
        let uv = floor(pixel+vec2f(cos(angle),sin(angle))*span*(0.09+0.095*f32(i)))+0.5;
        let z = textureLoad(depth,vec2i(uv),0);
        let xy = (uv-vec2f(800.,500.))/vec2f(800.,-800.);
        let diff = (f.forward_mask.xyz + xy.x*f.right_qz.xyz + xy.y*f.up_grid.xyz)*(NEAR/max(1e-8,z))-p;
        let d = max(0.001,length(diff));
        occ += max(0.,dot(diff,normal)/d-0.06)*(1.-smoothstep(0.08,0.38,d));
    }
    return max(0.26,1.-occ*0.19);
}

struct Lava {
    color: vec3f,
    normal: vec3f,
    rough: f32,
}
fn basalt(p: vec3f, dist: f32, h: f32, face: vec3f, stone: f32) -> Lava {
    let up = f.summit.xyz;
    let east = normalize(vec3f(-up.y,up.x,0.));
    let north = cross(up,east);
    let xy = vec2f(dot(p,east),dot(p,north));
    var n = face;
    var relief_tone = 1.;
    if f.summit.w>0. && dist>25. {
        // Local linearisation of UTM 5N about the survey origin. The
        // 2 m slopes add shading only, never displace the stitched mesh.
        let uv = (vec2f(1258.,2945.)+vec2f(xy.x+0.0133*xy.y,0.0133*xy.x-xy.y))/4000.;
        let margin = min(uv,1.-uv);
        let weight = smoothstep(0.,0.0625,min(margin.x,margin.y))*smoothstep(25.,110.,dist)
                   *(1.-smoothstep(3800.,5500.,length(f.offset.xyz)));
        let dem = textureSampleLevel(slopes,linear_sampler,uv,clamp(log2(dist/2700.),0.,4.));
        let local = vec3f(dem.xy*2.-1.,dem.z);
        n = normalize(mix(face,east*local.x+north*local.y+up*local.z,weight*0.92));
        relief_tone += weight*(dem.a-0.5)*1.15;
    }
    let slope = smoothstep(0.11,0.40,1.-dot(n,up));
    let outcrop = noise(p*0.011);
    let grain = noise(p*0.56);
    let band = h*0.21 + outcrop*1.2 + 0.18*grain;
    let layer = noise(vec3f(xy*0.008,band));
    let veins = noise(vec3f(xy*0.023,band*2.8));
    let fractures = noise(vec3f(xy*0.23,h*0.025));
    let oxidation = smoothstep(0.51,0.86,0.47*outcrop+0.33*layer+0.20*fractures)*(0.24+0.76*slope);
    let tone = mix(vec3f(0.086,0.075,0.070),vec3f(0.166,0.078,0.044),oxidation);
    let strata = 0.57+0.52*layer+0.24*veins+0.42*smoothstep(0.7,0.89,veins);
    var albedo = tone * mix(0.74+0.42*outcrop,strata*(0.55+0.83*fractures),slope);
    albedo *= relief_tone*(0.67+0.66*grain);
    var rough = 0.86;
    if dist<180. {
        // The 4 m texture has a second, rotated octave. Use the projected
        // footprint in texels to filter grazing surfaces and distant grains.
        let coord = xy + vec2f(0.27,0.39)*dot(p,up);
        let lod = log2(max(1.,dist*0.13/max(0.19,abs(dot(face,normalize(p-f.offset.xyz))))));
        let main = textureSampleLevel(gravel,wrap,coord*0.25,lod);
        let fine = textureSampleLevel(gravel,wrap,vec2f(-coord.y,coord.x)*0.91,lod+1.85);
        let blend = 1.-smoothstep(60.,180.,dist);
        var gravel_color = mix(vec3f(0.043,0.039,0.037),vec3f(0.091,0.074,0.061),main.w);
        if stone>=0. {
            gravel_color = mix(vec3f(0.027,0.025,0.026),vec3f(0.107,0.079,0.061),stone);
        }
        let bump = (main.xy-0.5)*4.0 + vec2f(fine.y-0.5,0.5-fine.x)*1.8;
        let detail = east*bump.x+north*bump.y;
        n = normalize(n-blend*(detail-dot(detail,n)*n));
        rough = mix(0.48,0.94,main.w);
        albedo = mix(albedo,gravel_color*(main.z*2.35)*(0.54+fine.z)*mix(0.6,1.35,noise(p*0.61)),blend);
    }
    return Lava(albedo,n,rough);
}

// A distribution of reflecting wave slopes. Resolve metre-scale waves only
// when the ray footprint is small. The wide lobe survives at orbital scale.
fn water(n: vec3f, ray: vec3f, dist: f32, day: f32, ambient: vec3f, solar: vec3f, shelf: f32) -> vec3f {
    let facing = clamp(dot(n,-ray),0.,1.);
    let fresnel = 0.021+0.979*pow(1.-facing,5.);
    let slick = noise(n*495.)*0.46 + noise(n*2490.)*0.34 + noise(n*9700.)*0.2;
    var wave = n;
    let footprint = dist/(1386.*max(0.08,facing));
    if footprint<55. {
        let p = f.wave_origin.xyz+ray*dist;
        let uv = vec2f(p.x-p.z,p.y+0.5*p.z);
        let a = textureSampleLevel(waves,wrap,uv/64.,max(0.,log2(footprint*8.)));
        let b = textureSampleLevel(waves,wrap,uv.yx/512.,max(0.,log2(footprint)));
        let slope = (a.xy-0.5)*0.29+(b.yx-0.5)*0.19;
        wave = normalize(n+vec3f(slope,slope.y*0.5-slope.x)*(1.-smoothstep(12.,55.,footprint)));
    }
    let half_vec = normalize(f.sun.xyz-ray);
    let nh = clamp(dot(half_vec,wave),0.,1.);
    let sigma = 0.004 + slick*0.016;
    let reflection = exp((nh*nh-1.)/sigma)/sigma;
    let glint = reflection*0.32 + 1.2*pow(nh,32.);
    let sky = mix(vec3f(0.52,0.93,1.45),vec3f(1.4,1.65,1.85),pow(1.-facing,3.));
    let body = mix(vec3f(0.0012,0.014,0.039)*(0.59+0.8*slick),vec3f(0.006,0.12,0.135),shelf);
    return body*(ambient+solar*max(0.,day))*(1.-fresnel)
        + fresnel*(sky*ambient + solar*glint*smoothstep(0.,0.12,day));
}

@fragment fn fs(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let xy = (pixel.xy - vec2f(800.,500.)) / vec2f(800.,-800.);
    let ray = normalize(f.forward_mask.xyz + xy.x*f.right_qz.xyz + xy.y*f.up_grid.xyz);
    let qr = ray * vec3f(1., 1., f.right_qz.w);
    let a = dot(ray,qr);
    let b = -dot(ray,f.g_c.xyz);
    let d = b*b - a*f.g_c.w;
    let hit = b>0. && d>=0.;
    if f.forward_mask.w>1.5 && f.forward_mask.w<2.5 {
        // Read mesh coverage before analytic sea compositing.
        return vec4f(vec3f(select(0.,1.,textureLoad(depth,vec2i(pixel.xy),0)>0.)),1.);
    }
    if f.forward_mask.w==1. {
        return vec4f(vec3f(select(0.,1.,hit)),1.);
    }
    let sun = f.sun.xyz;
    let separation = length(ray-sun);
    let disc = 1.-smoothstep(0.0043,0.005,separation);
    var source = vec3f(1.,0.92,0.78)*(disc*36.+0.42*exp(-separation*56.));
    let z = textureLoad(depth,vec2i(pixel.xy),0);
    let mesh_t = NEAR/(max(z,1e-12)*dot(ray,f.forward_mask.xyz)*f.sun.w);
    let sea_t = select(4., f.g_c.w/max(b+sqrt(max(0.,d)),1e-8),hit);
    let ground = z>0. && mesh_t<sea_t;
    if f.forward_mask.w==3. {
        // Stone ID, direct shadow and reciprocal forward distance (sRGB).
        if !ground {return vec4f(0.,0.,0.,1.);}
        let data = textureLoad(relief,vec2i(pixel.xy),0);
        let shade = visibility(ray*(mesh_t*f.sun.w),normalize(data.rgb*2.-1.));
        return vec4f(select(0.,1.,data.a<0.5),1.-shade,z/NEAR,1.);
    }
    let t = select(sea_t,mesh_t,ground);
    let normal = f.g_c.xyz+t*qr;
    let n = normalize(normal);
    let deg = vec2f(atan2(n.y,n.x),asin(clamp(n.z,-1.,1.))) * 57.29578;
    let width = max(fwidth(deg),vec2f(1e-6));
    if hit || ground {
        let q = f.g_c.w+t*(a*t-2.*b);
        let h = max(0.,q*0.5*f.sun.w);
        let day = dot(n,sun);
        let solar = sun_filter(h*0.001,day)*cloud_shadow(f.offset.xyz+ray*(t*f.sun.w),h*0.001,day,t*f.sun.w);
        let ambient = vec3f(0.21,0.29,0.43)*smoothstep(-0.075,0.24,day);
        let uv = deg/vec2f(360.,-180.)+0.5;
        var map = textureSampleLevel(world,linear_sampler,uv,0.);
        let seam = min(uv.x,1.-uv.x)*f32(textureDimensions(world).x);
        if seam<0.5 {
            let other = textureSampleLevel(world,linear_sampler,vec2f(1.-uv.x,uv.y),0.);
            map = mix(other,map,0.5+seam);
        }
        let local = (deg-vec2f(-158.,22.))/vec2f(6.,-5.);
        if all(local>vec2f(0.)) && all(local<vec2f(1.)) {
            map = textureSampleLevel(islands,linear_sampler,local,0.);
        }
        let dist = t*f.sun.w;
        let shore_uv = ((deg-vec2f(-156.25,20.5))*vec2f(3600.,-3600.)+0.5)/6144.;
        var shelf = 0.;
        if all(shore_uv>vec2f(0.)) && all(shore_uv<vec2f(1.)) {
            let lod = clamp(log2(max(1.,dist/42000.)),0.,4.);
            let coast_dist = textureSampleLevel(coast,wrap,shore_uv,lod).r-0.5;
            let feather = 0.021*exp2(lod);
            map.a = smoothstep(-feather,feather,coast_dist);
            shelf = 0.67*smoothstep(-0.49,-0.01,coast_dist);
            // Replace offshore blue mixed into land by the coarser colour map.
            let blue = smoothstep(0.,0.025,map.b-map.r);
            map = vec4f(mix(map.rgb,vec3f(0.037,0.049,0.021),blue),map.a);
        }
        var albedo = map.rgb*1.55;
        var surface = n;
        var ao = 1.;
        var shade = 1.;
        var specular = 0.;
        if ground && map.a>0. {
            let terrain = textureLoad(relief,vec2i(pixel.xy),0);
            surface = normalize(terrain.rgb*2.-1.);
            let pos = ray*dist;
            let p = f.offset.xyz+pos;
            let distance = length(p);
            if distance<3500. {
                let stone = select((terrain.a-0.04)/0.42,-1.,terrain.a>=0.5);
                ao = select(0.9,terrain.a*2.-1.,terrain.a>=0.5);
                let lava = basalt(p,dist,h,surface,stone);
                shade = visibility(pos,surface);
                if dist<25. {
                    ao *= mix(contact_ao(pixel.xy,pos,surface),1.,smoothstep(12.,25.,dist));
                }
                let ndh = max(0.,dot(lava.normal,normalize(sun-ray)));
                specular = (1.-lava.rough)*0.052*pow(ndh,24.);
                surface = lava.normal;
                albedo = mix(lava.color,albedo,smoothstep(2150.,3500.,distance));
            }
        }
        let light = max(0.,dot(surface,sun))*shade*smoothstep(0.,0.012,day);
        let land = albedo*ambient*ao*(1.+0.42*(1.-smoothstep(0.08,0.35,day))) + (2.35*albedo+specular)*solar*light*sqrt(ao);
        source = land;
        if map.a<1. {
            source = mix(water(n,ray,dist,day,ambient,solar,shelf),land,map.a);
        }
        if f.up_grid.w>0. {
            let dist = abs(fract(deg+0.5)-0.5)/width;
            let lines = (1.-smoothstep(vec2f(0.2),vec2f(1.1),dist))*(1.-smoothstep(vec2f(0.05),vec2f(0.3),width));
            source += vec3f(0.12,0.3,0.34)*max(lines.x,lines.y)*sqrt(max(0.,day));
        }
    }
    let uv = pixel.xy/vec2f(1600.,1000.);
    let delta = vec2f(1.3/1600.,1.3/1000.);
    let cloud = 0.25*(textureSampleLevel(clouds,linear_sampler,uv+delta,0.)
        +textureSampleLevel(clouds,linear_sampler,uv-delta,0.)
        +textureSampleLevel(clouds,linear_sampler,uv+vec2f(delta.x,-delta.y),0.)
        +textureSampleLevel(clouds,linear_sampler,uv+vec2f(-delta.x,delta.y),0.));
    let radiance = air(ray,qr,a,b,t,source,cloud)*f.weather.y;
    // Static sub-code-value dither, attenuated towards black. No history
    // buffer to drag the limb or clouds behind rapid camera turns.
    let dither = fract(52.982*fract(dot(pixel.xy,vec2f(0.06711,0.005837))))-0.5;
    let mapped = 1.-exp(-radiance);
    return vec4f(mapped+dither*sqrt(mapped)*0.007,1.);
}
