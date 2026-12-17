fn extinction_at(h: f32) -> vec3f {
    return RAYLEIGH*exp(-h/8.) + MIE*exp(-h/1.2)
        + OZONE*max(0.,1.-abs(h-25.)/15.);
}

fn sun_filter(h: f32, mu: f32) -> vec3f {
    let horizon = -sqrt(h*((2.*MEAN)+h))/(MEAN+h);
    let visible = smoothstep(-0.00465,0.00465,mu-horizon);
    if visible==0. {return vec3f(0.);}
    let elevation = max(horizon+0.000001,mu);
    // Verification only: integrate the sun path directly instead of using
    // the table. Camera integration and exposure are identical in both runs.
    if f.forward_mask.w<0. {
        let r = MEAN+h;
        let b = r*elevation;
        if b<0. && b*b>h*(r+MEAN) {return vec3f(0.);}
        let ds = (sqrt(max(0.,b*b+(TOP-h)*((MEAN+TOP)+r)))-b)/48.;
        var tau = vec3f(0.);
        for(var i=0;i<48;i++) {
            let t = (f32(i)+0.5)*ds;
            let alt = sqrt(r*r+t*(t+2.*b))-MEAN;
            tau += extinction_at(alt);
        }
        return visible*exp(-ds*tau);
    }
    let uv = sqrt(vec2f((elevation-horizon)/(1.-horizon),h/TOP));
    let size = vec2f(textureDimensions(sunlight));
    return visible*textureSampleLevel(sunlight,linear_sampler,(uv*(size-1.)+0.5)/size,0.).rgb;
}

// Single scattering. The atmosphere is a family of scaled ellipsoids. Keep
// the small residual of Q(p)-1 throughout, including for grazing rays.
fn air(ray: vec3f, qr: vec3f, a: f32, b: f32, end: f32, hit: bool, source: vec3f, cloud: vec4f) -> vec3f {
    let radius = f.sun.w*0.001;
    let top = TOP/radius;
    let disc = discriminant(ray,a,b)+a*top*(2.+top);
    if disc <= 0. { return source; }
    let entry = max(0.,(b-sqrt(disc))/a);
    let far = (b+sqrt(disc))/a;
    let exit = select(far,min(end,far),hit);
    if exit<=entry {return source;}
    let mu = dot(ray,f.sun.xyz);
    let phase_r = 0.05968*(1.+mu*mu);
    let phase_m = 0.0315*pow(max(0.01,1.6084-1.56*mu),-1.5);
    var light = vec3f(0.);
    var trans = vec3f(1.);
    let closest = clamp(b/a,entry,exit);
    let span = exit-entry;
    let cloud_t = cloud_origin(ray,a,b)+cloud.w/(max(cloud.z,1e-6)*radius);
    let cloud_n = normalize(f.g_c.xyz+cloud_t*qr);
    let day = dot(cloud_n,f.sun.xyz);
    let sunlit = sun_filter(CLOUD_MID,day);
    let ambient = vec3f(0.76,1.01,1.38)*smoothstep(-0.065,0.32,day);
    let lit = cloud.x*ambient+cloud.y*sunlit*(2.18+2.1*pow(max(mu,0.),12.));
    // Clip the half-resolution integral at full-resolution silhouettes.
    let amount = smoothstep(-0.16,0.16,(exit-cloud_t)*radius)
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
        var q = f.g_c.w+t*(a*t-2.*b);
        if f.g_c.w>=.5 {
            let g = f.g_c.xyz+t*qr;
            q = dot(g,g/vec3f(1.,1.,f.right_qz.w))-1.;
        }
        let h = max(0.,radius*q/(1.+sqrt(1.+q)));
        let cosine = dot(normalize(f.g_c.xyz+t*qr),f.sun.xyz);
        let solar = sun_filter(h,cosine);
        let rayleigh = RAYLEIGH*exp(-h/8.);
        let mie = MIE*exp(-h/1.2);
        let extinction = max(extinction_at(h),vec3f(1e-8));
        let attenuation = exp(-extinction*ds);
        let scattering = rayleigh*phase_r+mie*(0.9*phase_m);
        let diffuse = vec3f(0.035,0.06,0.105)*smoothstep(-0.08,0.32,cosine)*exp(-h/16.);
        light += trans*(1.-opacity*(1.-before))*(solar+diffuse)*scattering*((1.-attenuation)/extinction);
        front *= exp(-extinction*(ds*before));
        trans *= attenuation;
    }
    // Retain the blue limb, reduce veiling radiance on nearby terrain.
    let sky_weight = 1.-smoothstep(.035,.79,b);
    let haze = mix(.66,1.,smoothstep(12.,140.,span*radius));
    let slant = smoothstep(30.,230.,cloud_t*radius)*(1.-smoothstep(.2,.65,b));
    let cloud_light = lit*amount*front*mix(vec3f(1.),vec3f(.68,.83,1.),slant);
    let inscatter = mix(vec3f(2.55,3.65,5.4),vec3f(6.3,8.5,11.4),sky_weight)*light*haze;
    return source*trans*(1.-opacity) + cloud_light + inscatter;
}
