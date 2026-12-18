// ENU kilometres relative to the body-fixed material origin.
fn weather_pos(p: vec3f) -> vec3f {
    return (p*weather_axes())*.001;
}

// Geocentric vector to the origin, including the ellipsoid flattening.
fn weather_origin()->vec3f {
    let sin_lat=f.summit.z;
    let e2=1.-1./f.right_qz.w;
    let k=sqrt(1.-e2*sin_lat*sin_lat);
    return vec3f(0.,-e2*sin_lat*sqrt(max(0.,1.-sin_lat*sin_lat))/k,k)*(f.sun.w*.001);
}

// Backtrace the complete field, including the small 3-D erosion and sun taps.
fn advect(p:vec3f, y:f32)->vec3f {
    if LEGACY_WEATHER {return p;}
    return p-.001*layer_flow(normalize(p+weather_origin()),y,f.drift);
}

fn slope_lift(pos:vec2f, lod:f32)->f32 {
    if max(abs(pos.x),abs(pos.y))>=128. {return 0.;}
    let slope=textureSampleLevel(weather,wrap,pos/256.+.5,min(lod,3.)).ba-128./255.;
    return dot(slope,f.wind.xy);
}

fn local_cover(p:vec3f, stationary:vec3f, footprint:f32)->f32 {
    let xy=p.xy+vec2f(.14,.055)*p.z;
    let lod=log2(max(footprint,.01))+2.678;
    let field=textureSampleLevel(coverage_map,wrap,xy/640.+.5,lod);
    // The terrain gradients never move with the air. Upwind condensation
    // and lee drying are computed with today's surface flow.
    let lift=clamp(slope_lift(stationary.xy,lod-.678)*.065,-.17,.17);
    return field.r+lift+.32*f.wind.z*(field.g-.5);
}

// Project the footprint in km onto each octave. Incommensurate periods and
// rotations avoid repeating the same 256 km tile in orbital views.
fn legacy_cover(p: vec3f, footprint: f32) -> f32 {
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

// One continuous spherical chart at every altitude. The tilted chart's
// poles are not geographical poles. Collapse longitude at the last texel.
fn cover(p:vec3f, stationary:vec3f, footprint:f32)->f32 {
    if LEGACY_WEATHER {return legacy_cover(p,footprint);}
    let range2=dot(stationary,stationary);
    if range2<=190.*190. {return local_cover(p,stationary,footprint);}
    let n=normalize(p+weather_origin());
    let polar=length(n.xy);
    let u=atan2(n.y,select(n.x,1.,polar<1e-7))*.15915494+.5;
    let v=.5-asin(clamp(n.z,-1.,1.))*.31830989;
    let lod=log2(max(.01,footprint));
    let chart_lod=clamp(lod-3.28,0.,10.);
    let edge=.00025*exp2(chart_lod);
    let system=textureSampleLevel(fronts_map,wrap,vec2f(u,clamp(v,edge,1.-edge)),chart_lod).r;
    let moisture=mix(.48,system,smoothstep(0.,.004,polar));

    // A long, gently meandering bank and a much smaller broken cellular
    // layer. Bend the sampling coordinates before combining planes. Keep
    // contrast through the triplanar transitions by normalizing variance.
    let basis=mat2x2f(.93,-.37,.37,.93);
    let normal=vec3f(basis*n.xy,n.z);
    let w=normalize(normal*normal*normal*normal);
    let bend=textureSampleLevel(weather,wrap,(p.xy+.63*p.z)/980.,max(4.,lod+.1)).rg-.5;
    let bank=vec3f(basis*p.xy,p.z);
    let q=bank+vec3f(8.*bend,5.*(bend.x-bend.y))
        +12.*sin(.024*bank.yzx+.013*bank.zxy);
    let banks=textureSampleLevel(weather,wrap,q.yz/vec2f(314.,241.),lod+1.9).rg*w.x
        +textureSampleLevel(weather,wrap,q.xz/vec2f(361.,236.),lod+2.1).rg*w.y
        +textureSampleLevel(weather,wrap,q.xy/vec2f(298.,202.),lod+2.3).rg*w.z;
    let detail=banks-.5*dot(w,vec3f(1.));
    let cells=vec3f(
        textureSampleLevel(weather,wrap,p.yz/97.,lod+3.4).g,
        textureSampleLevel(weather,wrap,p.zx/76.,lod+3.75).g,
        textureSampleLevel(weather,wrap,p.xy/86.,lod+3.57).g)-.5;
    let sheet=smoothstep(.43,.71,moisture+.28*bend.x);
    var field=moisture+dot(detail,vec2f(.33,.245+.14*f.wind.z))
        +.35*bend.x+mix(.39,.22,sheet)*dot(cells,normalize(n*n))+.09*f.wind.w*bend.y;
    if range2<295.*295. {
        field=mix(local_cover(p,stationary,footprint),field,smoothstep(190.,295.,sqrt(range2)));
    }
    return field;
}

fn weather_at(p:vec3f, y:f32, footprint:f32)->f32 {
    return cover(advect(p,y),p,footprint);
}

fn profile(y: f32) -> f32 {
    return smoothstep(0.,.13,y)*(1.-smoothstep(.23,1.,y));
}

fn extinction(column:f32, bulk:f32)->f32 {
    return column*smoothstep(.757,.947,bulk);
}

fn cloud_shadow(p: vec3f, h: f32, day: f32, dist: f32) -> f32 {
    if f.weather.x==0. || h>=CLOUD_HIGH || day<=0. {return 1.;}
    // A filtered column along the sun ray. Reuse the volume's wind,
    // vertical profile and extinction, omitting sub-footprint billows.
    let base=max(h,CLOUD_LOW);
    let height=mix(base,CLOUD_HIGH,.34);
    let y=(height-CLOUD_LOW)/(CLOUD_HIGH-CLOUD_LOW);
    let shift=(height-h)/max(day,.035);
    let pos=weather_pos(p+f.sun.xyz*(shift*1000.));
    let footprint=max(.12,dist*f.offset.w/800000.+.045*shift);
    let field=weather_at(pos,y,footprint);
    let column=profile(y);
    let density=extinction(column,field+.235*column);
    let shadow=1.-exp(-density*(CLOUD_HIGH-base)*2.15);
    return 1.-.86*shadow*smoothstep(0.,.09,day);
}

// Shallow moist air on windward slopes. Approximate extinction over the
// last few hundred metres of the visible path, fading into ordinary haze.
fn surface_fog(pos:vec3f, h:f32, dist:f32)->f32 {
    if dot(pos.xy,pos.xy)>125.*125. {return 0.;}
    let lift=smoothstep(.35,2.1,slope_lift(pos.xy,2.));
    let air=advect(pos,0.);
    let wet=smoothstep(.41,.71,local_cover(air,pos,.55));
    let path=min(1.,dist/930.)*(1.-smoothstep(17000.,50000.,dist));
    return .48*lift*wet*path*(1.-smoothstep(1400.,2000.,h));
}
