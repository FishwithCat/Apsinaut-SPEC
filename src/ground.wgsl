// Linear fractions in the same order as LandCover::at. Interpolate weights,
// never class identifiers. The longitude seam wraps through the last cell.
@group(0) @binding(24) var<storage,read> vegetation: array<u32>;
@group(0) @binding(25) var grain_map: texture_2d<f32>;

fn fractions(start:u32, stride:u32, cell:vec2f) -> vec4f {
    let xy=vec2u(cell);
    let at=start+xy.y*stride;
    let a=at+xy.x;
    let b=at+(xy.x+1u)%stride;
    let t=fract(cell);
    return mix(mix(unpack4x8unorm(vegetation[a]),unpack4x8unorm(vegetation[b]),t.x),
               mix(unpack4x8unorm(vegetation[a+stride]),unpack4x8unorm(vegetation[b+stride]),t.x),t.y);
}

fn global_cover(deg:vec2f) -> vec4f {
    let xy=(vec2f(deg.x,-deg.y)+vec2f(180.,90.))*7.5-.5;
    return fractions(1u,2700u,vec2f((xy.x+2700.)%2700.,clamp(xy.y,0.,1348.999)));
}
fn land_cover(deg:vec2f) -> vec4f {
    let base=global_cover(deg);
    for(var i=0u;i<vegetation[0];i++) {
        let start=3645001u+i*1048578u;
        let center=vec2f(bitcast<f32>(vegetation[start]),bitcast<f32>(vegetation[start+1u]));
        var delta=deg-center;
        delta.x-=round(delta.x/360.)*360.;
        let local=delta*vec2f(12000.,-12000.);
        let margin=511.-max(abs(local.x),abs(local.y));
        if margin>0. {
            let sample_weights=fractions(start+2u,1024u,local+511.5);
            return base+(sample_weights-base*dot(sample_weights,vec4f(1.)))*smoothstep(0.,80.,margin);
        }
    }
    return base;
}

// Triplanar projections have no chart edge, including the poles. All
// wavelengths divide the 1024 m double-precision origin wrap exactly.
fn strata(p:vec3f, weights:vec3f, lod:f32) -> vec4f {
    return textureSampleLevel(grain_map,wrap,p.yz,lod)*weights.x
         + textureSampleLevel(grain_map,wrap,p.zx,lod)*weights.y
         + textureSampleLevel(grain_map,wrap,p.xy,lod)*weights.z;
}

fn ground_material(pos:vec3f, up:vec3f, face:vec3f, deg:vec2f, h:f32, base:vec3f, stone:f32) -> Lava {
    let p=f.wave_origin.xyz+pos;
    let dist=length(pos);
    let footprint=dist*f.offset.w/(800.*max(.08,abs(dot(face,pos/dist))));
    let lod=log2(max(.001,footprint)*256.);
    let w=up*up*up*up;
    let weights=w/dot(w,vec3f(1.));
    let broad_field=strata(p/256.,weights,lod-6.);
    let medium=strata(p/32.,weights,lod-3.);
    let patches=clamp(.5+(broad_field.a-.5)*1.8+(medium.a-.5)*1.4,0.,1.);
    let c=land_cover(deg);
    let steep=smoothstep(.015,.24,1.-dot(up,face));
    let line=5100.-4650.*abs(up.z)*abs(up.z);
    let snow=max(c.w,smoothstep(line-460.,line+300.,h+patches*270.))*(1.-.86*steep);
    let dry=smoothstep(.01,.19,base.r-base.b+.07)*(1.-smoothstep(1200.,2600.,h));
    let sand=c.z*dry*(1.-steep)*(1.-smoothstep(.46,.84,abs(up.z)));
    let grass=c.x*(1.-steep);
    let wood=c.y*(1.-steep);
    // Ocean proximity is a visual wet-sand envelope only. Keep signed
    // inland depressions and lakes separate from marine shorelines.
    var shore=0.;
    if abs(h)<20. {
        let delta=vec2f(.004/max(.1,cos(radians(deg.y))),.004);
        let cell=deg/delta;
        let origin=floor(cell)*delta;
        let sea=vec4f(vec4<bool>(cover_code(origin)==1u,cover_code(origin+vec2f(delta.x,0.))==1u,
                        cover_code(origin+vec2f(0.,delta.y))==1u,cover_code(origin+delta)==1u));
        let t=fract(cell);
        shore=smoothstep(0.,.42,mix(mix(sea.x,sea.y,t.x),mix(sea.z,sea.w,t.x),t.y))
            *(1.-smoothstep(2.,20.,abs(h)))*(1.-steep);
    }
    let ripples=max(sand,shore);
    var albedo=mix(vec3f(.082,.069,.061),vec3f(.25,.21,.17),patches);
    albedo=mix(albedo,vec3f(.49,.285,.122)*(.78+.42*patches),sand);
    albedo=mix(albedo,mix(vec3f(.056,.091,.018),vec3f(.26,.215,.062),patches),grass);
    albedo=mix(albedo,mix(vec3f(.022,.043,.009),vec3f(.085,.128,.024),patches),wood);
    albedo=mix(albedo,vec3f(.36,.268,.163)*(.4+.65*smoothstep(0.,7.,abs(h)+patches*2.)),shore);
    albedo=mix(albedo,vec3f(.71,.78,.83)*(.88+.18*patches),snow);
    albedo=mix(albedo,base,.12);
    if stone>=0. {
        albedo=mix(vec3f(.042,.036,.032),vec3f(.23,.186,.138),stone);
    }
    let organic=(grass+wood)*(1.-snow)*(1.-shore);
    let relief_mix=vec4f(organic, max(0.,1.-organic-ripples-snow),ripples+.12*snow,.28);
    let broad=dot(medium-.5,vec4f(relief_mix.xy,0.,.42));
    albedo*=1.+broad*.88+(broad_field.a-.5)*.42;
    var normal=face;
    if footprint<.25 {
        let warp=(medium.arg-.5)*.32;
        let fine=strata(p*.25+warp,weights,lod-.65);
        let grit=strata(p.yzx+warp,weights.yzx,lod+1.5);
        let grain=dot(fine-.5,relief_mix);
        let micro=dot(grit-.5,vec4f(organic,.72*(1.-organic),0.,.25));
        let fade=1.-smoothstep(.08,.25,footprint);
        albedo*=1.+fade*(grain*(1.35+organic*.8-ripples*.85)+micro*.76);
        let bump=(fine.xyw-.5)*(.55+organic*.6-ripples*.4)+.45*(grit.ywx-.5);
        normal=normalize(face+fade*(bump-dot(bump,face)*face));
    }
    return Lava(max(vec3f(.002),albedo),normal,.88-.45*shore-.15*snow);
}

// Inferred surface cover. The DSM contains no dated snow or glacier mask.
// Climate and aspect bias accumulation. Steep rock sheds snow, while
// shallow high valleys retain ice. No displacement enters the depth pass.
fn alpine(pos:vec3f, up:vec3f, face:vec3f, deg:vec2f, h:f32, base:vec3f) -> vec3f {
    let p = f.wave_origin.xyz+pos;
    let weight=up*up;
    let pixel=length(pos)*f.offset.w/800.;
    let lod=log2(max(.01,pixel));
    let field=strata(p/1024.,weight,lod-2.);
    let grain=strata(p/256.,weight,lod);
    let patches=(field.a-.5)*1.8+(grain.a-.5)*.9;
    let slope=clamp(dot(face,up),0.,1.);
    let north=normalize(vec3f(0.,0.,1.)-up*up.z);
    let poleward=dot(face,north)*sign(up.z);
    let ice_cover=global_cover(deg).w;
    let line=6150.-3800.*up.z*up.z-230.*ice_cover;
    let cold=smoothstep(line-350.,line+350.,h+350.*poleward+440.*patches);
    let ledges=smoothstep(.49,.81,slope+.22*patches+.06*poleward);
    let snow=cold*ledges;
    let ice=smoothstep(.88,.99,slope)*smoothstep(line-830.,line-250.,h+190.*patches);
    let scree=smoothstep(.62,.91,slope)*smoothstep(3900.,4650.,h);
    var rock=mix(vec3f(.079,.072,.069),vec3f(.22,.182,.15),scree);
    rock*=.8+.4*grain.x+.28*patches;
    let glacier=mix(vec3f(.27,.36,.42),vec3f(.58,.69,.74),field.y);
    let firn=vec3f(.69,.755,.82)*(.89+.18*grain.z);
    let cover=mix(mix(rock,glacier,ice),firn,snow);
    return mix(base,cover,smoothstep(3400.,4600.,h)*.94);
}
