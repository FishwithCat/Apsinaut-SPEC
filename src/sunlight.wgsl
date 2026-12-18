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
    let uv = sqrt(min(vec2f(1.),vec2f((elevation-horizon)/(1.-horizon),h/TOP)));
    let size = vec2f(textureDimensions(sunlight));
    return visible*textureSampleLevel(sunlight,linear_sampler,(uv*(vec2f(size.x,SUN_ROWS)-1.)+0.5)/size,0.).rgb;
}
// Maximum chord through the atmosphere without entering solid terrain.
fn chord_limit() -> f32 {
    let radius = f.sun.w*.001;
    return 2.*sqrt((TOP+1.)*(2.*radius+TOP-1.));
}

// Incident diffuse energy and horizontal sky irradiance occupy distinct
// subrectangles below the direct table. Keep filtering inside each one.
fn diffuse_sample(h:f32, mu:f32, column:f32)->vec3f {
    let x=(sign(mu)*sqrt(abs(mu))+.5)/1.5;
    let uv=clamp(vec2f(x,sqrt(max(0.,h/TOP))),vec2f(0.),vec2f(1.));
    let pixel=vec2f(column*SKY_SIZE.x,SUN_ROWS)+.5+uv*(SKY_SIZE-1.);
    return textureSampleLevel(sunlight,linear_sampler,pixel/vec2f(textureDimensions(sunlight)),0.).rgb;
}

fn indirect(h:f32, mu:f32)->vec3f {
    if !MULTIPLE {return vec3f(0.);}
    return diffuse_sample(h,mu,0.)*.07957747;
}

fn skylight(h:f32, mu:f32)->vec3f {
    return diffuse_sample(h,mu,select(2.,1.,MULTIPLE))*vec3f(5.6,5.1,4.8);
}

// Shell intersections in radii. The product of the roots is much better
// conditioned at the top boundary than the difference of similar numbers.
fn air_interval(ray:vec3f,a:f32,b:f32,end:f32,hit:bool)->vec2f {
    let top=TOP/(f.sun.w*.001);
    let shell=top*(2.+top);
    let d=discriminant(ray,a,b)+a*shell;
    if d<=0. {return vec2f(0.);}
    let root=sqrt(d);
    let q=f.g_c.w-shell;
    let entry=max(0.,q/max(1e-12,b+root));
    let far=select((b+root)/a,-q/max(1e-12,root-b),b<0.);
    return vec2f(entry,select(far,min(end,far),hit));
}
