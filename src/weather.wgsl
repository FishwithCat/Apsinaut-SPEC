// ENU kilometres in a body-fixed frame. Neither the observer nor the local
// mesh rebase changes this origin.
fn weather_pos(p: vec3f) -> vec3f {
    let up = f.summit.xyz;
    let e = normalize(vec3f(-up.y,up.x,0.));
    return vec3f(dot(p,e),dot(p,cross(up,e)),dot(p,up))*0.001;
}

fn local_cover(p:vec3f, footprint:f32)->f32 {
    let xy=p.xy+vec2f(.14,.055)*p.z;
    let lod=log2(max(footprint,.01));
    var field=textureSampleLevel(coverage_map,wrap,xy/640.+.5,lod+2.678).r;
    if dot(p.xy,p.xy)<4. {
        let r=p.xy+vec2f(.18,.06)*(p.z-3.);
        field=mix(field,.87,1.-smoothstep(.26,.98,length(r)));
    }
    return field;
}

// Project the footprint in km onto each octave. Incommensurate periods and
// rotations avoid repeating the same 256 km tile in orbital views.
fn cover(p: vec3f, footprint: f32) -> f32 {
    let xy = p.xy+vec2f(0.14,0.055)*p.z;
    let lod = log2(max(footprint,0.01));
    let extent = max(abs(xy.x),abs(xy.y));
    var field = textureSampleLevel(coverage_map,wrap,xy/640.+.5,lod+2.678).r;
    if extent>256. {
        let wind = mat2x2f(0.93,-0.37,0.37,0.93)*xy;
        let system = textureSampleLevel(weather,wrap,wind/vec2f(750.,465.)+vec2f(.21,.74),lod+1.).r;
        let bank = textureSampleLevel(weather,wrap,(xy+p.yx*vec2f(-.35,.35))/181.+vec2f(.23,.72),lod+2.5).r;
        let cells = textureSampleLevel(weather,wrap,wind/57.+vec2f(.54,.11),lod+4.17).g;
        field = mix(field,.50*system+.38*bank+.36*cells-.156,smoothstep(256.,316.,extent));
    }
    if dot(p.xy,p.xy)<4. {
        let r = p.xy+vec2f(.18,.06)*(p.z-3.);
        field = mix(field,.87,1.-smoothstep(.26,.98,length(r)));
    }
    // At planetary scale a single small periodic tile collapses to its
    // mean, leaving a grid of isolated peaks. Resolve larger weather systems
    // in two oblique body-fixed planes, independent of the view direction.
    if footprint>3. {
        let uv = (p.xy+vec2f(.46,-.61)*p.z)/vec2f(12700.,8600.);
        let warp = textureSampleLevel(weather,wrap,p.zy/9000.,lod-3.).rg-.5;
        let fronts = textureSampleLevel(weather,wrap,uv+.09*warp,lod-3.).r;
        let bands = textureSampleLevel(weather,wrap,(p.zx+.32*p.xy)/4500.-.07*warp,lod-2.).g;
        let global = .83*fronts+.46*bands-.129;
        field = mix(field,global,smoothstep(3.,22.,footprint));
    }
    return field;
}

fn cloud_shadow(p: vec3f, h: f32, day: f32, dist: f32) -> f32 {
    if f.weather.x==0. || h>=CLOUD_HIGH || day<=0. {return 1.;}
    let shift = max(0.,mix(CLOUD_LOW,CLOUD_HIGH,.39)-h)/max(day,.035);
    let pos = weather_pos(p+f.sun.xyz*(shift*1000.));
    let footprint = max(.12,dist*f.offset.w/800000.+.045*shift);
    let shadow = smoothstep(.524,.709,cover(pos,footprint));
    return 1.-.86*shadow*(1.-smoothstep(CLOUD_LOW+.35,CLOUD_HIGH,h))*smoothstep(0.,.09,day);
}
