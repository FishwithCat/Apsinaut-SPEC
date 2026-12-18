@group(0) @binding(27) var fronts_map: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var world: texture_2d<f32>;
@group(0) @binding(3) var islands: texture_2d<f32>;
@group(0) @binding(4) var sunlight: texture_2d<f32>;
@group(0) @binding(5) var relief: texture_2d<f32>;
@group(0) @binding(6) var depth: texture_depth_2d;

@group(0) @binding(7) var contacts: texture_depth_2d;
@group(0) @binding(8) var cliffs: texture_depth_2d;
@group(0) @binding(9) var shadow_sampler: sampler_comparison;
@group(0) @binding(10) var gravel: texture_2d<f32>;
@group(0) @binding(11) var coast: texture_2d<f32>;
@group(0) @binding(12) var wrap: sampler;

@group(0) @binding(13) var slopes: texture_2d<f32>;
@group(0) @binding(14) var waves: texture_2d<f32>;

@group(0) @binding(15) var weather: texture_2d<f32>;
@group(0) @binding(16) var clouds: texture_2d<f32>;
@group(0) @binding(17) var coverage_map: texture_2d<f32>;
@group(0) @binding(18) var ortho: texture_2d<f32>;
@group(0) @binding(19) var aspect: texture_2d<f32>;
@group(0) @binding(20) var oblique: sampler;

// Joint bilateral upsampling at ridges. Away from the silhouette a single
// bilinear fetch suffices. Depth is reciprocal forward distance in metres.
fn reconstruct(pixel: vec2f, z: f32, dz: f32) -> vec4f {
    if f.weather.x==0. || f.weather.w==3. {return vec4f(0.);}
    let uv = pixel/vec2f(1600.,1000.);
    let linear = textureSampleLevel(clouds,linear_sampler,uv,0.);
    if LINEAR_ONLY || f.weather.w==2. || f.weather.w==8. || f.weather.w==5. || dz<max(1e-10,z*.01) {return linear;}
    let pos = pixel*.5-.5;
    let fxy = fract(pos);
    var sum = vec4f(0.);
    var total = 0.;
    for (var i=0;i<4;i++) {
        let offset = vec2i(i&1,i>>1);
        let q = clamp(vec2i(floor(pos))+offset,vec2i(0),vec2i(799,499));
        let other = textureLoad(depth,2*q+1,0);
        let bilinear = 1.-abs(vec2f(offset)-fxy);
        let w = bilinear.x*bilinear.y*(1.-smoothstep(.015,.08,abs(other-z)/max(z,1e-10)));
        sum += textureLoad(clouds,q,0)*w;
        total += w;
    }
    var value=select(linear,sum/max(total,1e-6),total>.01);
    if f.weather.w==9. {value.y=total;}
    return value;
}

// Short horizon samples for diffuse occlusion at the foot of stones.
// Reconstruct neighbours in metres, ignoring the sky and distant edges.
fn contact_ao(pixel: vec2f, p: vec3f, normal: vec3f) -> f32 {
    let span = clamp(220./length(p),3.,100.);
    var occ = 0.;
    for (var i=0; i<10; i++) {
        let angle = f32(i)*2.4;
        let uv = floor(pixel+vec2f(cos(angle),sin(angle))*span*(0.09+0.095*f32(i)))+0.5;
        let z = textureLoad(depth,vec2i(uv),0);
        let xy = (uv-vec2f(800.,500.))/vec2f(800.,-800.);
        let diff = (f.forward_mask.xyz + xy.x*f.right_qz.xyz + xy.y*f.up_grid.xyz)*(NEAR/max(1e-8,z))-p;
        let d = max(0.001,length(diff));
        occ += max(0.,dot(diff,normal)/d-0.06)*(1.-smoothstep(0.08,0.38,d));
    }
    return max(0.26,1.-occ*0.19);
}

struct Lava {
    color: vec3f,
    normal: vec3f,
    rough: f32,
}
fn basalt(p: vec3f, dist: f32, h: f32, face: vec3f, stone: f32) -> Lava {
    let up = f.summit.xyz;
    let east = normalize(vec3f(-up.y,up.x,0.));
    let north = cross(up,east);
    let xy = vec2f(dot(p,east),dot(p,north));
    var n = face;
    var relief_tone = 1.;
    if f.summit.w>0. && dist>25. {
        // Local linearisation of UTM 5N about the survey origin. The
        // 2 m slopes add shading only, never displace the stitched mesh.
        let uv = (vec2f(1258.,2945.)+vec2f(xy.x+0.0133*xy.y,0.0133*xy.x-xy.y))/4000.;
        let margin = min(uv,1.-uv);
        let weight = smoothstep(0.,0.0625,min(margin.x,margin.y))*smoothstep(25.,110.,dist)
                   *(1.-smoothstep(3800.,5500.,length(f.offset.xyz)));
        let dem = textureSampleLevel(slopes,linear_sampler,uv,clamp(log2(dist/2700.),0.,4.));
        let local = vec3f(dem.xy*2.-1.,dem.z);
        n = normalize(mix(face,east*local.x+north*local.y+up*local.z,weight*0.92));
        relief_tone += weight*(dem.a-0.5)*1.15;
    }
    let slope = smoothstep(0.11,0.40,1.-dot(n,up));
    let outcrop = noise(p*0.011);
    let grain = noise(p*0.56);
    let band = h*0.21 + outcrop*1.2 + 0.18*grain;
    let layer = noise(vec3f(xy*0.008,band));
    let veins = noise(vec3f(xy*0.023,band*2.8));
    let fractures = noise(vec3f(xy*0.23,h*0.025));
    let oxidation = smoothstep(0.51,0.86,0.47*outcrop+0.33*layer+0.20*fractures)*(0.24+0.76*slope);
    let tone = mix(vec3f(0.086,0.075,0.070),vec3f(0.166,0.078,0.044),oxidation);
    let strata = 0.57+0.52*layer+0.24*veins+0.42*smoothstep(0.7,0.89,veins);
    var albedo = tone * mix(0.74+0.42*outcrop,strata*(0.55+0.83*fractures),slope);
    albedo *= relief_tone*(0.67+0.66*grain);
    var rough = 0.86;
    if dist<180. {
        // The 4 m texture has a second, rotated octave. Use the projected
        // footprint in texels to filter grazing surfaces and distant grains.
        let coord = xy + vec2f(0.27,0.39)*dot(p,up);
        let lod = log2(max(1.,dist*0.13/max(0.19,abs(dot(face,normalize(p-f.offset.xyz))))));
        let main = textureSampleLevel(gravel,wrap,coord*0.25,lod);
        let fine = textureSampleLevel(gravel,wrap,vec2f(-coord.y,coord.x)*0.91,lod+1.85);
        let blend = 1.-smoothstep(60.,180.,dist);
        var gravel_color = mix(vec3f(0.043,0.039,0.037),vec3f(0.091,0.074,0.061),main.w);
        if stone>=0. {
            gravel_color = mix(vec3f(0.027,0.025,0.026),vec3f(0.107,0.079,0.061),stone);
        }
        let bump = (main.xy-0.5)*4.0 + vec2f(fine.y-0.5,0.5-fine.x)*1.8;
        let detail = east*bump.x+north*bump.y;
        n = normalize(n-blend*(detail-dot(detail,n)*n));
        rough = mix(0.48,0.94,main.w);
        albedo = mix(albedo,gravel_color*(main.z*2.35)*(0.54+fine.z)*mix(0.6,1.35,noise(p*0.61)),blend);
    }
    return Lava(albedo,n,rough);
}

// Blend slopes in the three body planes. A single oblique projection
// degenerates into parallel scratches along an entire great circle.
fn wave_slope(p:vec3f, w:vec3f, lod:f32)->vec3f {
    let a=(textureSampleLevel(waves,wrap,p.yz,lod).xy-.5)*w.x;
    let b=(textureSampleLevel(waves,wrap,p.zx,lod).xy-.5)*w.y;
    let c=(textureSampleLevel(waves,wrap,p.xy,lod).xy-.5)*w.z;
    return vec3f(b.y+c.x,c.y+a.x,a.y+b.x);
}

// A distribution of reflecting wave slopes. Resolve metre-scale waves only
// when the ray footprint is small. The wide lobe survives at orbital scale.
fn water(n: vec3f, ray: vec3f, dist: f32, day: f32, ambient: vec3f, solar: vec3f, shelf: f32) -> vec3f {
    let facing = clamp(dot(n,-ray),0.,1.);
    let footprint = dist*f.offset.w/(800.*max(0.08,facing));
    // Periodic scalar noise in three body-fixed planes. Filter unresolved
    // roughness rather than evaluating multiple hash octaves per pixel.
    let w=n*n;
    let lod=log2(max(1.,footprint/74.));
    let slick=dot(w,vec3f(
        textureSampleLevel(grain_map,wrap,n.yz*79.,lod).a,
        textureSampleLevel(grain_map,wrap,n.zx*91.,lod).a,
        textureSampleLevel(grain_map,wrap,n.xy*84.,lod).a));
    let axes=weather_axes();
    let local=n*axes;
    let wind=axes*tangent_flow(local,f.wind.xy);
    var wave = n;

    if footprint<55. {
        let p = f.wave_origin.xyz+ray*dist;
        // Preserve the 1024 m origin wrap for both wavelengths.
        let shift=axes*tangent_flow(local,f.drift.xy);
        let weights=normalize(w*w);
        let ripple=wave_slope((p-.18*shift)/64.,weights,log2(footprint*8.));
        let swell=wave_slope((p-.73*shift)/512.,weights,log2(footprint));
        let slope=.32*ripple+.21*swell;
        let downwind=wind*dot(slope,wind)/(.32+dot(wind,wind));
        let tangent=slope-n*dot(n,slope);
        wave=normalize(n+(.86*tangent+.48*downwind)*(1.-smoothstep(12.,55.,footprint)));
    }
    let half_vec = normalize(f.sun.xyz-ray+1e-7*n);
    let fresnel = 0.021+0.979*pow(1.-clamp(dot(wave,-ray),0.,1.),5.);
    let nh = clamp(dot(half_vec,wave),0.,1.);
    // Anisotropic Gaussian wave slopes with unresolved roughness.
    // Tangent wind loses direction smoothly at its two poles.
    let crosswind=dot(half_vec,cross(n,wind))*inverseSqrt(.32+dot(wind,wind));
    let variance=.005+.003*length(wind)*slick*slick+.006*smoothstep(20.,450.,footprint);
    let cos2=max(.01,nh*nh);
    let slopes=(1.-cos2+.65*crosswind*crosswind)/cos2;
    let distribution=exp(-slopes/variance)/(variance*cos2*cos2);
    let masking=1./max(.18,facing+sqrt(variance));
    let glint=distribution*.38*masking+.55*pow(nh,18.);
    let sky = mix(vec3f(0.52,0.93,1.45),vec3f(1.4,1.65,1.85),pow(1.-facing,3.));
    let deep=vec3f(.001,.014,.042)*(.32+1.15*slick);
    let body=mix(deep,vec3f(.008,.15,.135),shelf*vec3f(.7,1.,.65));
    return body*(ambient+solar*max(0.,day))*(1.-fresnel)
        + fresnel*(sky*ambient*(.73+.43*slick) + solar*glint*smoothstep(0.,0.12,day));
}

@fragment fn fs(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let xy = (pixel.xy - vec2f(800.,500.)) / vec2f(800.,-800.);
    let ray = normalize(f.forward_mask.xyz + xy.x*f.right_qz.xyz + xy.y*f.up_grid.xyz);
    let qr = ray * vec3f(1., 1., f.right_qz.w);
    let a = dot(ray,qr);
    let b = -dot(ray,f.g_c.xyz);
    let d = discriminant(ray,a,b);
    let reference = b>0. && d>=0. && f.g_c.w>=0.;
    if f.forward_mask.w>1.5 && f.forward_mask.w<2.5 {
        // Read mesh coverage before analytic sea compositing.
        return vec4f(vec3f(select(0.,1.,textureLoad(depth,vec2i(pixel.xy),0)>0.)),1.);
    }
    if f.forward_mask.w==1. {
        return vec4f(vec3f(select(0.,1.,reference)),1.);
    }
    let sun = f.sun.xyz;
    let separation = length(ray-sun);
    let disc = 1.-smoothstep(0.0043,0.005,separation);
    var source = vec3f(1.,0.92,0.78)*(disc*36.+0.42*exp(-separation*56.));
    let z = textureLoad(depth,vec2i(pixel.xy),0);
    let mesh_t = NEAR/(max(z,1e-12)*dot(ray,f.forward_mask.xyz)*f.sun.w);
    let sea_t = select(0., f.g_c.w/max(b+sqrt(max(0.,d)),1e-8),reference);
    var hit = false;
    if reference && (z==0. || mesh_t>=sea_t) {
        hit = cover_code(coordinates_at(f.g_c.xyz+sea_t*qr))==1u;
    }
    // A coarse chord can stop just inside the limb. Fill only uncovered
    // reference pixels with the base surface, never clip a signed mesh.
    hit = hit || (reference && z==0.);
    let ground = z>0. && !hit;
    if f.forward_mask.w==5. {
        return vec4f(textureLoad(relief,vec2i(pixel.xy),0).rgb,1.);
    }
    if f.forward_mask.w==3. {
        // Stone ID, direct shadow and reciprocal forward distance (sRGB).
        if !ground {return vec4f(0.,0.,0.,1.);}
        let data = textureLoad(relief,vec2i(pixel.xy),0);
        let shade = visibility(ray*(mesh_t*f.sun.w),normalize(data.rgb*2.-1.));
        return vec4f(select(0.,1.,data.a<0.5),1.-shade,z/NEAR,1.);
    }
    let t = select(sea_t,mesh_t,ground);
    if f.forward_mask.w==4. {
        // Verification only: final coverage, atmosphere and the visible
        // fragment nearest the supplied camera-relative anchor.
        let top = TOP*1000./f.sun.w;
        let shell = b>0. && d+a*top*(2.+top)>=0.;
        let delta = ray*(t*f.sun.w)-f.wave_origin.xyz;
        let match_radius = t*f.sun.w*f.offset.w/800.;
        let anchor = (hit || ground) && length(delta)<match_radius;
        return vec4f(select(0.,1.,hit || ground),select(0.,1.,shell),
                     select(0.,1.,anchor),1.);
    }
    let normal = f.g_c.xyz+t*qr;
    let n = normalize(normal);
    let deg = coordinates_at(normal);
    let width = max(fwidth(deg),vec2f(1e-6));
    let dz = fwidth(z);
    let ortho_uv = (deg-vec2f(-155.512,19.872))/vec2f(.512,-.512);
    var dx = dpdx(deg);
    var dy = dpdy(deg);
    dx.x -= round(dx.x/360.)*360.;
    dy.x -= round(dy.x/360.)*360.;
    let du = dx/vec2f(.512,-.512);
    let dv = dy/vec2f(.512,-.512);
    if hit || ground {
        // Avoid cancellation at orbital range and spurious elevation on
        // analytic water. Near the eye, retain the f64-uploaded residual.
        var q = f.g_c.w+t*(a*t-2.*b);
        if !ground {q=0.;}
        else if f.g_c.w>=.5 {q=dot(normal,normal/vec3f(1.,1.,f.right_qz.w))-1.;}
        let h = max(0.,q*f.sun.w/(1.+sqrt(max(0.,1.+q))));
        let day = dot(n,sun);
        let solar = sun_filter(h*0.001,day)*cloud_shadow(f.offset.xyz+ray*(t*f.sun.w),h*0.001,day,t*f.sun.w);
        let ambient = skylight(h*.001,day);
        let uv = deg/vec2f(360.,-180.)+0.5;
        let footprint = (abs(dx)+abs(dy))*7.5;
        let world_lod = clamp(log2(max(1.,max(footprint.x,footprint.y))),0.,f32(textureNumLevels(world)-1u));
        var map = textureSampleLevel(world,linear_sampler,uv,world_lod);
        let seam = min(uv.x,1.-uv.x)*f32(textureDimensions(world).x)*exp2(-world_lod);
        if seam<0.5 {
            let other = textureSampleLevel(world,linear_sampler,vec2f(1.-uv.x,uv.y),world_lod);
            map = mix(other,map,0.5+seam);
        }
        let shallow=smoothstep(.035,.75,map.a);
        let local = (deg-vec2f(-158.,22.))/vec2f(6.,-5.);
        let regional=textureDimensions(islands).x>1u;
        if regional && all(local>vec2f(0.)) && all(local<vec2f(1.)) {
            let border=min(local,1.-local);
            map = mix(map,textureSampleLevel(islands,linear_sampler,local,0.),smoothstep(0.,.05,min(border.x,border.y)));
        }
        let dist = t*f.sun.w;
        let shore_uv = ((deg-vec2f(-156.25,20.5))*vec2f(3600.,-3600.)+0.5)/6144.;
        var shelf = 0.;
        if regional && all(shore_uv>vec2f(0.)) && all(shore_uv<vec2f(1.)) {
            let lod = clamp(log2(max(1.,dist/42000.)),0.,4.);
            let coast_dist = textureSampleLevel(coast,wrap,shore_uv,lod).r-0.5;

            let margin=min(shore_uv,1.-shore_uv);
            let island_weight=smoothstep(0.,.04,min(margin.x,margin.y));
            shelf = island_weight*0.67*smoothstep(-0.49,-0.01,coast_dist);
            // Replace offshore blue mixed into land by the coarser colour map.
            let blue = smoothstep(0.,0.025,map.b-map.r);
            map = vec4f(mix(map.rgb,vec3f(0.037,0.049,0.021),blue*island_weight),map.a);
        }
        // BMNG alpha and radiometric confidence never select water.
        let kind = cover_code(deg);
        // Fractional coastal colour is only an optical proxy on known
        // ocean. Preserve the stronger island distance signal at the shore.
        if kind==1u {
            shelf=max(shelf,.32*shallow*(1.-smoothstep(1500.,9000.,dist*f.offset.w/800.)));
        }
        map.a = select(1.,0.,kind==1u || kind==3u || kind==4u);
        var albedo = map.rgb*1.55;
        var night=vec2f(0.);
        if f.mesh_eye.w==0. && map.a>0. && directory[0]>0u {
            let image=imagery(albedo,deg,dx,dy);
            albedo=image.albedo;
            night=image.night;
        }
        let edge = min(ortho_uv,1.-ortho_uv);
        let feather = smoothstep(.0,.085,min(edge.x,edge.y));
        let hd = f.mesh_eye.w==0. && textureDimensions(ortho).x>1u && feather>0. && map.a>0.;
        var slope = vec2f(0.);
        if hd {
            let sample = textureSampleGrad(ortho,oblique,ortho_uv,du,dv);
            albedo = albedo*(1.-feather*sample.a)+feather*.25*sample.rgb;
            slope = textureSampleGrad(aspect,oblique,ortho_uv,du,dv).rg*2.-1.;
        }
        if f.mesh_eye.w==2. {albedo=vec3f(.32);}
        var surface = n;
        var ao = 1.;
        var shade = 1.;
        var specular = 0.;
        if ground && map.a>0. {
            let terrain = textureLoad(relief,vec2i(pixel.xy),0);
            surface = normalize(terrain.rgb*2.-1.);
            let pos = ray*dist;
            let p = f.offset.xyz+pos;
            let distance = length(p);
            shade = visibility(pos,surface);
            if hd {
                let east = normalize(vec3f(-n.y,n.x,0.));
                let measured = east*slope.x+cross(n,east)*slope.y+n*sqrt(max(.001,1.-dot(slope,slope)));
                surface = normalize(mix(surface,measured,feather*smoothstep(2400.,4200.,distance)));
            }
            if f.mountain.x>0. && dist<140000. {
                let margin=min(deg-f.bounds.xy,f.bounds.zw-deg);
                let weight=smoothstep(0.,f.mountain.x,min(margin.x,margin.y))
                    *(1.-smoothstep(48000.,140000.,dist));
                if weight>0. {
                    albedo=mix(albedo,alpine(pos,n,surface,deg,h,albedo),weight);
                }
            }
            let basalt_weight=select(0.,1.-smoothstep(2150.,3500.,distance),regional);
            let near=1.-smoothstep(330.,1450.,dist);
            if basalt_weight>0. || near>0. {
                let stone = select((terrain.a-0.04)/0.42,-1.,terrain.a>=0.5);
                ao = select(0.9,terrain.a*2.-1.,terrain.a>=0.5);
                var lava=Lava(albedo,surface,1.);
                if near>0. && basalt_weight<1. {
                    let local_mat=ground_material(pos,n,surface,deg,q*.5*f.sun.w,albedo,stone);
                    lava=Lava(mix(albedo,local_mat.color,near),normalize(mix(surface,local_mat.normal,near)),mix(1.,local_mat.rough,near));
                }
                if basalt_weight>0. {
                    let rock=basalt(p,dist,h,surface,stone);
                    lava=Lava(mix(lava.color,rock.color,basalt_weight),normalize(mix(lava.normal,rock.normal,basalt_weight)),mix(lava.rough,rock.rough,basalt_weight));
                }
                if terrain.a>.5 && terrain.a<.6 {
                    let leaf=clamp((terrain.a-.51)*13.,0.,1.);
                    let wood=land_cover(deg).y;
                    let tint=mix(vec3f(.165,.153,.036),vec3f(.048,.108,.013),wood);
                    lava=Lava(tint*(.38+1.28*leaf),normalize(surface+n*.82),.88);
                    ao=.62+.38*leaf;
                }
                if dist<25. {
                    ao *= mix(contact_ao(pixel.xy,pos,surface),1.,smoothstep(12.,25.,dist));
                }
                let ndh = max(0.,dot(lava.normal,normalize(sun-ray)));
                specular = (1.-lava.rough)*0.052*pow(ndh,24.);
                surface = lava.normal;
                albedo = lava.color;
            }
        }
        // Elevated slopes can see the sun below the local horizontal.
        // sun_filter already accounts for planetary occultation.
        let light = max(0.,dot(surface,sun))*shade;
        let land = albedo*ambient*ao*(.65+.35*max(0.,dot(surface,n))) + (2.45*albedo+specular)*solar*light*sqrt(ao);
        source = land;
        if kind==2u && f.mesh_eye.w==0. && day<.025 {
            source+=emission(uv,footprint,day,night);
        }
        if map.a<1. && f.weather.z>=0. {
            source = mix(water(n,ray,dist,day,ambient,solar,shelf),land,map.a);
        }
        if !LEGACY_WEATHER && f.weather.x>0. && h<2000. && dist<50000. {
            let pos=weather_pos(f.offset.xyz+ray*dist);
            let fog=surface_fog(pos,h,dist);
            source=mix(source,ambient*1.55+solar*(.66*max(day,0.)),fog);
        }
        source += grid(deg,width,day);
    }
    var cloud = reconstruct(pixel.xy,z,dz);
    if f.weather.w==10. {return textureLoad(clouds,vec2i(pixel.xy*.5),0);}
    if f.weather.w==9. {
        let distance=cloud.w/max(cloud.z,1e-6)+cloud_origin(ray,a,b)*f.sun.w*.001;
        let weight=select(cloud.y,1.,LINEAR_ONLY || dz<max(1e-10,z*.01));
        return vec4f(cloud.x/608.,1.-cloud.z,log2(1.+max(0.,distance))/16.,weight);
    }
    // When one pixel spans many cloud thicknesses, resolve the filtered
    // column at full resolution. Preserve the same body-fixed weather and
    // premultiplied distance convention as the volumetric pass.
    if f.g_c.w>=.5 && f.weather.x>0. && f.weather.w!=3. && b>0. {
        let radius = f.sun.w*.001;
        let mid = CLOUD_MID/radius;
        let shell = d+a*mid*(2.+mid);
        if shell>0. {
            let range = (b-sqrt(shell))/a;
            let footprint = range*radius*f.offset.w/800.;
            if footprint>3. {
                let pos = weather_pos(f.offset.xyz+ray*(range*f.sun.w));
                let field = weather_at(pos,.5,footprint);
                let opacity = .94*smoothstep(.43,.89,field);
                let light = .19+.34*smoothstep(.48,.97,field);
                let distance = (range-cloud_origin(ray,a,b))*radius;
                let column = vec4f(.35,light,1.,distance)*opacity;
                cloud = mix(cloud,column,smoothstep(3.,11.,footprint));
            }
        } else {
            cloud = vec4f(0.);
        }
    }
    let radiance = mapped_air(ray,qr,a,b,t,hit || ground,source,cloud);
    let color=expose(radiance,pixel);
    return vec4f(color.rgb,select(color.a,cloud.z,f.weather.w==1. || f.weather.w==2.));
}
