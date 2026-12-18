@group(0) @binding(21) var pages: texture_2d_array<f32>;
@group(0) @binding(22) var<storage,read> directory: array<u32>;
@group(0) @binding(23) var<storage,read> hydro: array<u32>;

fn coordinates_at(g: vec3f) -> vec2f {
    let n = normalize(g);
    return vec2f(atan2(n.y,n.x),asin(clamp(n.z,-1.,1.))) * 57.29578;
}

// Same nearest-cell lookup as Mask::at. Longitude wraps, latitude clamps.
fn cover_code(deg: vec2f) -> u32 {
    let p = vec2f((deg.x+180.)%360.,clamp(90.-deg.y,0.,179.99998));
    var page = hydro[u32(p.y)*360u+u32(p.x)];
    if (page&0x40000000u)!=0u {
        let at = page&0x3fffffffu;
        let xy = vec2u(p*12000.)-vec2u(hydro[at+2u],hydro[at+3u]);
        if all(xy<vec2u(2048u)) {
            let k = xy.y*2048u+xy.x;
            return (hydro[hydro[at+1u]+k/8u]>>((k%8u)*4u))&15u;
        }
        page = hydro[at];
    }
    if page<16u {return page;}
    let side = select(128u,2048u,(page>>31u)!=0u);
    let cell = vec2u(fract(p)*f32(side));
    let i = cell.y*side+cell.x;
    return (hydro[(page&0x7fffffffu)+i/8u]>>((i%8u)*4u))&15u;
}

// At a shared boundary use the smaller publication weight on both
// sides. This also handles a neighbour with a missing or corrupt child.
fn page_fade(at:u32,n:u32,xy:vec2f,entry:u32)->f32 {
    let age=f32(entry>>16u)*.125;
    let edge=min(fract(xy),1.-fract(xy));
    if n==1u || min(edge.x,edge.y)>=.0625 {return age;}
    let cell=vec2i(xy);
    let step=select(vec2i(-1),vec2i(1),fract(xy)>vec2f(.5));
    let adjacent=clamp(cell+step,vec2i(0),vec2i(i32(n)-1));
    let x=f32(directory[at+u32(cell.y)*n+u32(adjacent.x)]>>16u)*.125;
    let y=f32(directory[at+u32(adjacent.y)*n+u32(cell.x)]>>16u)*.125;
    let corner=f32(directory[at+u32(adjacent.y)*n+u32(adjacent.x)]>>16u)*.125;
    let t=smoothstep(vec2f(0.),vec2f(.0625),edge);
    return mix(mix(min(min(age,x),min(y,corner)),min(y,age),t.x),mix(min(x,age),age,t.x),t.y);
}

// A page contains a 16-texel apron and two additional mip levels, all
// extracted after filtering the continuous source. The parent is always
// valid while a child fades in. S2 RGB is linear and confidence-premultiplied.
struct Imagery {
    albedo: vec3f,
    night: vec2f, // premultiplied intensity and coverage of the orbital layer
}
fn imagery(base: vec3f, deg: vec2f, dx: vec2f, dy: vec2f) -> Imagery {
    var result=Imagery(base,vec2f(0.));
    for(var i=0u;i<directory[0];i++) {
        let start = 1u+i*89u;
        let origin = vec2f(bitcast<f32>(directory[start]),bitcast<f32>(directory[start+1u]));
        let span = bitcast<f32>(directory[start+2u]);
        var delta = deg-origin;
        delta.x -= round(delta.x/360.)*360.;
        let uv = delta*vec2f(1.,-1.)/span;
        let edge = min(uv,1.-uv);
        let margin = min(edge.x,edge.y);
        if margin<=0. {continue;}
        let scale = vec2f(2048.,-2048.)/span;
        let du = dx*scale;
        let dv = dy*scale;
        let major = max(length(du),length(dv));
        let minor = abs(du.x*dv.y-du.y*dv.x)/max(major,.0001);
        let lod = log2(max(1.,max(major*.125,minor)));
        var color = vec4f(0.);
        // Ancestors are published first. Walk back from the requested
        // resolution so a fully resident interior needs just one fetch.
        var remaining=1.;
        for(var l=3i;l>=0;l--) {
            let weight=1.-smoothstep(3.5-f32(l),4.5-f32(l),lod);
            if weight<=0. {continue;}
            let n=1u<<u32(l);
            let at=start+4u+(n*n-1u)/3u;
            let xy=uv*f32(n);
            let entry=directory[at+u32(xy.y)*n+u32(xy.x)];
            if entry==0u {continue;}
            let local=(fract(xy)*256.+16.)/288.;
            let grad=f32(n)/(8.*288.);
            let page=textureSampleGrad(pages,oblique,local,i32(entry&65535u)-1,du*grad,dv*grad);
            let alpha=remaining*weight*page_fade(at,n,xy,entry);
            color+=alpha*page;
            remaining-=alpha;
            if remaining<=0. {break;}
        }
        let feather=smoothstep(0.,.085,margin);
        if bitcast<f32>(directory[start+3u])>0. {
            // Decode the opaque sRGB base independently of the VIIRS band.
            let coverage=1.-remaining;
            let rgb=color.rgb/max(coverage,.0001);
            let linear=select(rgb/12.92,pow((rgb+.055)/1.055,vec3f(2.4)),rgb>vec3f(.04045));
            result.albedo=mix(result.albedo,linear*1.55,feather*coverage);
            result.night=vec2f(color.a,coverage)*feather;
        }else{
            result.albedo=result.albedo*(1.-color.a*feather)+color.rgb*(.25*feather);
        }
    }
    return result;
}
