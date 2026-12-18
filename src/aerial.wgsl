@group(0) @binding(26) var transport: texture_2d_array<f32>;

struct Path {
    trans: vec3f,
    light: vec3f,
}

fn optical_path(entry:f32, t:f32, a:f32, b:f32, phase_r:f32, phase_m:f32)->Path {
    let radius=f.sun.w*.001;
    let q=f.g_c.w+t*(a*t-2.*b);
    let h=radius*q/(1.+sqrt(1.+q));
    let length_km=(t-entry)*sqrt(a)*radius;
    let uv=sqrt(max(vec2f(0.),vec2f(length_km/chord_limit(),(h+1.)/(TOP+1.))));
    let size=vec2f(textureDimensions(transport));
    let coord=(uv*(size-1.)+.5)/size;
    let tau=textureSampleLevel(transport,linear_sampler,coord,0,0.).rgb;
    let r=textureSampleLevel(transport,linear_sampler,coord,1,0.).rgb;
    let m=textureSampleLevel(transport,linear_sampler,coord,2,0.).rgb;
    return Path(exp(-tau), r*phase_r+m*phase_m);
}

// Full-resolution endpoints remain specific to each pixel. A cloud with
// opacity p contributes p times the near path and (1-p) times the full path.
fn mapped_air(ray:vec3f, qr:vec3f, a:f32, b:f32, end:f32, hit:bool, source:vec3f, cloud:vec4f)->vec3f {
    let radius=f.sun.w*.001;
    let top=TOP/radius;
    let shell=top*(2.+top);
    // Outside the atmosphere, grazing paths can move too far from the
    // observer's solar zenith. Keep the full integrator across the limb.
    let oblique=1.-smoothstep(.4,.72,b);
    let weight=f.wave_origin.w*(1.-oblique*smoothstep(shell*.65,shell,f.g_c.w));
    if weight<=0. { return air(ray,qr,a,b,end,hit,source,cloud); }
    let disc=b*b+a*(shell-f.g_c.w);
    if disc<=0. {return source;}
    let entry=max(0.,(b-sqrt(disc))/a);
    let far=(b+sqrt(disc))/a;
    let exit=select(far,min(far,end),hit);
    if exit<=entry {return source;}
    let mu=dot(ray,f.sun.xyz);
    let phase_r=.05968*(1.+mu*mu);
    let phase_m=.02835*pow(max(.01,1.6084-1.56*mu),-1.5);
    let full=optical_path(entry,exit,a,b,phase_r,phase_m);
    var light=full.light;
    var result=source*full.trans;
    if cloud.z>0. {
        let t=cloud.w/(cloud.z*radius);
        let front=optical_path(entry,clamp(t,entry,exit),a,b,phase_r,phase_m);
        let normal=normalize(f.g_c.xyz+t*qr);
        let day=dot(normal,f.sun.xyz);
        let sunlit=sun_filter(CLOUD_MID,day);
        let ambient=vec3f(.76,1.01,1.38)*smoothstep(-.065,.32,day);
        let lit=cloud.x*ambient+cloud.y*sunlit*(2.18+2.1*pow(max(mu,0.),12.));
        let amount=smoothstep(-.16,.16,(exit-t)*radius)
            *(1.-.85*smoothstep(80.,350.,t*radius)*smoothstep(.045,.13,.13-abs(dot(normal,ray))));
        let opacity=cloud.z*amount;
        let slant=smoothstep(30.,230.,t*radius)*(1.-smoothstep(.2,.65,b));
        let cloud_light=lit*amount*front.trans*mix(vec3f(1.),vec3f(.68,.83,1.),slant);
        result=result*(1.-opacity)+cloud_light;
        light=mix(light,front.light,opacity);
    }
    let sky_weight=1.-smoothstep(.035,.79,b);
    let haze=mix(.66,1.,smoothstep(12.,140.,(exit-entry)*radius));
    result+=mix(vec3f(2.55,3.65,5.4),vec3f(6.3,8.5,11.4),sky_weight)*light*haze;
    if weight>=1. {return result;}
    return mix(air(ray,qr,a,b,end,hit,source,cloud),result,weight);
}
