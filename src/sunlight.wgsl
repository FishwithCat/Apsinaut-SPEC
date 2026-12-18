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
// Maximum chord through the atmosphere without entering solid terrain.
fn chord_limit() -> f32 {
    let radius = f.sun.w*.001;
    return 2.*sqrt((TOP+1.)*(2.*radius+TOP-1.));
}
