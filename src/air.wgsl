// Linear, premultiplied cloud radiance at the opacity centroid. Use the
// same source and silhouette test for tabulated and marched paths.
struct CloudLight {
    t: f32,
    opacity: f32,
    light: vec3f,
}

fn cloud_light(ray:vec3f, qr:vec3f, a:f32, b:f32, exit:f32, cloud:vec4f)->CloudLight {
    let radius=f.sun.w*.001;
    if cloud.z<=0. {return CloudLight(exit,0.,vec3f(0.));}
    let t=cloud_origin(ray,a,b)+cloud.w/(cloud.z*radius);
    let normal=normalize(f.g_c.xyz+t*qr);
    let day=dot(normal,f.sun.xyz);
    let mu=max(0.,dot(ray,f.sun.xyz));
    let sunlit=sun_filter(CLOUD_MID,day);
    let ambient=skylight(CLOUD_MID,day)*3.6;
    // Broad forward scattering and a narrower silver lining. The latter
    // depends on the amount of unoccluded sunlight in the cloud integral.
    let direct=2.18+1.7*pow(mu,12.)+3.2*pow(mu,96.);
    let lit=cloud.x*ambient+cloud.y*sunlit*direct;
    let amount=smoothstep(-.16,.16,(exit-t)*radius)
        *(1.-.85*smoothstep(80.,350.,t*radius)*smoothstep(.045,.13,.13-abs(dot(normal,ray))));
    return CloudLight(t,cloud.z*amount,lit*amount);
}

// Use the inward slope of the scaled ellipsoid at the start of the
// optical path. At the eye it includes the entire vacuum approach, so
// even a tangent ray would receive the nadir gain from distant orbit.
fn air_radiance(light:vec3f,inward:f32,km:f32)->vec3f {
    let sky=1.-smoothstep(.035,.79,inward);
    let scale=mix(vec3f(2.55,3.65,5.4),vec3f(6.3,8.5,11.4),sky);
    return scale*light*mix(.78,1.,smoothstep(10.,120.,km));
}

// The atmosphere is a family of scaled ellipsoids. Keep the small
// residual of Q(p)-1 throughout, including for grazing rays.
fn air(ray: vec3f, qr: vec3f, a: f32, b: f32, end: f32, hit: bool, source: vec3f, cloud: vec4f) -> vec3f {
    let radius=f.sun.w*.001;
    let path=air_interval(ray,a,b,end,hit);
    let entry=path.x;
    let exit=path.y;
    if exit<=entry {return source;}
    let mu=dot(ray,f.sun.xyz);
    let phase_r=.05968*(1.+mu*mu);
    let phase_m=.02835*pow(max(.01,1.6084-1.56*mu),-1.5);
    var light=vec3f(0.);
    var trans=vec3f(1.);
    let closest=clamp(b/a,entry,exit);
    let span=exit-entry;
    let layer=cloud_light(ray,qr,a,b,exit,cloud);
    var front_tau=vec3f(0.);
    var count=select(12,3,span*radius<2.);
    if f.shadow_origin.w>0. && span*radius>=2. {
        let dusk=1.-smoothstep(.15,.35,dot(f.g_c.xyz,f.sun.xyz));
        let range_weight=smoothstep(15.,85.,span*radius);
        let high=smoothstep(.002,.005,f.g_c.w);
        count=3+i32(round(9.*max(max(dusk,high),range_weight)));
    }
    // Measure from atmospheric entry, including for a distant observer.
    // Never subtract two orbital distances to obtain a short step.
    let near=closest-entry;
    let first=-sqrt(max(0.,near));
    let last=sqrt(max(0.,exit-closest));
    let top=TOP/radius;
    let q0=min(f.g_c.w,top*(2.+top));
    let slope=a*entry-b;
    let gradient=f.g_c.xyz+entry*qr;
    var left=0.;
    for(var i=0; i<count; i++) {
        let u=mix(first,last,f32(i+1)/f32(count));
        let right=near+u*abs(u);
        let t=(left+right)*.5;
        let ds=(right-left)*radius;
        let before=clamp((layer.t-entry-left)/max(1e-10,right-left),0.,1.);
        left=right;
        let q=q0+t*(a*t+2.*slope);
        let h=max(0.,radius*q/(1.+sqrt(max(0.,1.+q))));
        let cosine=dot(normalize(gradient+t*qr),f.sun.xyz);
        let solar=sun_filter(h,cosine);
        let rayleigh=RAYLEIGH*exp(-h/8.);
        let mie=MIE*exp(-h/1.2);
        let extinction=max(rayleigh+mie+OZONE*max(0.,1.-abs(h-25.)/15.),vec3f(1e-8));
        let attenuation=exp(-extinction*ds);
        let single=solar*(rayleigh*phase_r+mie*phase_m);
        let multi=indirect(h,cosine)*(rayleigh+.9*mie);
        light+=trans*(1.-layer.opacity*(1.-before))*(single+multi)*((1.-attenuation)/extinction);
        front_tau+=extinction*(ds*before);
        trans*=attenuation;
    }
    return source*trans*(1.-layer.opacity)+layer.light*exp(-front_tau)+air_radiance(light,-slope,span*radius);
}
