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
    let tau=textureSampleLevel(transport,linear_sampler,coord,0,0.);
    let r=textureSampleLevel(transport,linear_sampler,coord,1,0.);
    let m=textureSampleLevel(transport,linear_sampler,coord,2,0.);
    return Path(exp(-tau.rgb),r.rgb*phase_r+m.rgb*phase_m+vec3f(tau.a,r.a,m.a));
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
    let path=air_interval(ray,a,b,end,hit);
    let entry=path.x;
    let exit=path.y;
    if exit<=entry {return source;}
    let mu=dot(ray,f.sun.xyz);
    let phase_r=.05968*(1.+mu*mu);
    let phase_m=.02835*pow(max(.01,1.6084-1.56*mu),-1.5);
    let full=optical_path(entry,exit,a,b,phase_r,phase_m);
    var light=full.light;
    var result=source*full.trans;
    if cloud.z>0. {
        let layer=cloud_light(ray,qr,a,b,exit,cloud);
        let front=optical_path(entry,clamp(layer.t,entry,exit),a,b,phase_r,phase_m);
        result=result*(1.-layer.opacity)+layer.light*front.trans;
        light=mix(light,front.light,layer.opacity);
    }
    result+=air_radiance(light,b-a*entry,(exit-entry)*radius);
    if weight>=1. {return result;}
    return mix(air(ray,qr,a,b,end,hit,source,cloud),result,weight);
}
