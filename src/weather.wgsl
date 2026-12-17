// Weather coordinates in kilometres relative to the survey origin. Use
// two oblique projections so the field is continuous across faces and poles.
fn weather_pos(p: vec3f) -> vec3f {
    let up = f.summit.xyz;
    let e = normalize(vec3f(-up.y,up.x,0.));
    return vec3f(dot(p,e),dot(p,cross(up,e)),dot(p,up))*0.001;
}

fn cover(p: vec3f, lod: f32) -> f32 {
    let uv = (p.xy + p.z*vec2f(0.09,0.04))/256.;
    let large = textureSampleLevel(weather,wrap,uv+vec2f(0.23,0.72),lod).r;
    let small = textureSampleLevel(weather,wrap,(p.xy+vec2f(-0.24,0.11)*p.z)/43.,lod+2.5).g;
    // A compact trade-wind cumulus on the flight path. Leave a sun
    // corridor west of the rim so the ground shadow study stays readable.
    let r = length(p.xy-vec2f(0.18,0.05));
    let plume = p.xy-vec2f(1.6,2.4);
    let cell = 0.44*exp(-r*r*1.9)+0.27*exp(-dot(plume,plume)*0.21);
    let clearing = 0.16*exp(-dot(p.xy,p.xy)/4000.);
    let bank = (p.xy-vec2f(14.,17.))/vec2f(14.,12.);
    return 0.69*large+0.31*small+cell-clearing-0.04+0.19*exp(-dot(bank,bank));
}

fn cloud_shadow(p: vec3f, h: f32, day: f32, dist: f32) -> f32 {
    if f.weather.x==0. || h>=4. || day<=0. {return 1.;}
    let mu = max(day,0.035);
    let shift = max(0.,3.-h)/mu;
    let pos = weather_pos(p+f.sun.xyz*(shift*1000.));
    let lod = log2(max(0.25,dist/340000.+0.15*shift));
    let shadow = smoothstep(0.535,0.74,cover(pos,lod));
    return 1.-0.82*shadow*(1.-smoothstep(2.6,4.,h))*smoothstep(0.,0.07,day);
}
