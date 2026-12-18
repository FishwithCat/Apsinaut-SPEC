@group(0) @binding(6) var fronts_map: texture_2d<f32>;
@group(0) @binding(1) var weather: texture_2d<f32>;
@group(0) @binding(2) var wrap: sampler;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var coverage_map: texture_2d<f32>;
@group(0) @binding(5) var billows: texture_3d<f32>;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(f32(i & 1u), f32(i >> 1u))*4.-1.,0.,1.);
}

fn shape(p: vec3f, footprint: f32) -> f32 {
    if footprint>=.65 {return 0.;}
    // Fade unresolved octaves to their mean before they can alias.
    let coarse = textureSampleLevel(billows,wrap,p/8.,0.).r-.5;
    var fine = 0.;
    if footprint<.19 {fine = textureSampleLevel(billows,wrap,p.yzx/2.3,0.).r-.5;}
    var detail = .38*coarse*(1.-smoothstep(.08,.65,footprint))
        + .17*fine*(1.-smoothstep(.02,.19,footprint));
    if DENSITY_DETAIL && footprint<.09 {
        let small = textureSampleLevel(billows,wrap,p.zxy/.93,0.).r-.5;
        detail += .08*small*(1.-smoothstep(.025,.09,footprint));
    }
    return detail;
}

fn cloud_height(t:f32,ray:vec3f,r:f32,a:f32,b:f32,c:f32)->f32 {
    if f.g_c.w<.5 {return (c+t*(a*t-2.*b))/(2.*r+CLOUD_MID);}
    let q = vec3f(1.,1.,f.right_qz.w);
    let pos = f.g_c.xyz/q+(t/r)*ray;
    return (dot(pos,pos*q)-1.)*(.5*r);
}

// Optional extra optical depth beyond the first sun probe. The vertical
// increment uses the ellipsoid gradient at the sample, including far rays.
fn sun_visibility(p:vec3f, h:f32, sun:vec3f, ray:vec3f, t:f32, footprint:f32)->f32 {
    let q=vec3f(1.,1.,f.right_qz.w);
    let gradient=f.g_c.xyz+ray*q*(t*1000./f.sun.w);
    let slope=dot(gradient,f.sun.xyz);
    var tau=0.;
    for(var j=0;j<2;j++) {
        let s=.65+.6*f32(j);
        let y=(h+s*slope-CLOUD_LOW)/(CLOUD_HIGH-CLOUD_LOW);
        if y<=0. || y>=1. {continue;}
        let stationary=p+s*sun;
        let pos=advect(stationary,y);
        let width=footprint+.12*s;
        let column=profile(y);
        let bulk=cover(pos,stationary,width)+.235*column;
        tau+=extinction(column,bulk+shape(pos,width))*(6.2*.6);
    }
    return exp(-tau);
}

// A bounded second bounce from intercepted sunlight into the diffuse term.
// The compositor applies the same day/night envelope as for all ambient light.
fn bounce(direct:f32, density:f32)->f32 {
    return .16*(1.-direct)*(1.-exp(-2.*density));
}

// Diffuse, direct, opacity and first moment of distance. Integrate in km.
// Fixed midpoints remove any dependence of the sample phase on screen XY.
@fragment fn fs(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let reference = f.weather.w==2. || f.weather.w==8.;
    let coord = pixel.xy*select(2.,1.,reference);
    let xy = (coord-vec2f(800.,500.))/vec2f(800.,-800.);
    let ray = normalize(f.forward_mask.xyz+xy.x*f.right_qz.xyz+xy.y*f.up_grid.xyz);
    let r = f.sun.w*.001;
    let a = dot(ray,ray*vec3f(1.,1.,f.right_qz.w));
    let b = -dot(f.g_c.xyz,ray)*r;
    let c = f.g_c.w*r*r;
    var d = b*b-a*c;
    if f.g_c.w>=.5 {d = discriminant(ray,a,b/r)*r*r;}
    let outer = d+a*CLOUD_HIGH*(2.*r+CLOUD_HIGH);
    if outer<=0. || f.weather.x==0. {return vec4f(0.);}
    let inner = sqrt(max(0.,d+a*CLOUD_LOW*(2.*r+CLOUD_LOW)));
    let z = textureLoad(depth,vec2i(coord),0);
    let limit = NEAR*.001/(max(z,1e-12)*dot(ray,f.forward_mask.xyz));
    let eye = weather_pos(f.offset.xyz);
    let dir = weather_pos(ray*1000.);
    let sun = weather_pos(f.sun.xyz*1000.);
    let thickness = CLOUD_HIGH-CLOUD_LOW;
    let pixel_angle = f.offset.w/400.;

    var samples = 0;
    // Optional controls for comparing the original correlated offset and
    // a low-correlation alternative. Both are off in the viewer.
    var jitter = 0.;
    if f.weather.w==4. {
        jitter = fract(52.982*fract(dot(pixel.xy,vec2f(.06711,.005837))))-.5;
    } else if f.weather.w==7. {
        var k = u32(pixel.x)+800u*u32(pixel.y);
        k = (k^(k>>16u))*0x7feb352du;
        k = (k^(k>>15u))*0x846ca68bu;
        jitter = f32(k)/4294967296.-.5;
    }
    var acc = vec4f(0.);
    for(var side=0;side<2;side++) {
        if side==1 && d>=0. && b>0. {break;}
        let start = max(0.,(b+select(-sqrt(outer),inner,side==1))/a);
        let end = min(limit,(b+select(-inner,sqrt(outer),side==1))/a);
        if end<=start {continue;}
        // Keep the weather filter independent of the quadrature. In
        // particular do not widen a cloud feature to hide undersampling.
        let altitude = .5*f.g_c.w*r;
        let gap = max(0.,abs(altitude-CLOUD_MID)-.5*thickness);
        let growth = .072/(1.+1.55*gap)+.00024
            + .0011*smoothstep(10.,26.,gap)*(1.-smoothstep(40.,130.,gap));
        let base_step = .035+.073*smoothstep(3.,70.,gap);

        var anchor = 0.;
        var initial = base_step;
        var rate = growth;
        if STABLE {
            // Project the displacement to the nearest cloud boundary onto
            // the ray. A vertical move dh changes the range to a stationary
            // feature by -dh * dot(up,ray). Inside, integrate from the eye.
            let radius = r*sqrt(1.+f.g_c.w);
            let height = c/(r+radius);
            let offset = height-clamp(height,CLOUD_LOW,CLOUD_HIGH);
            let projected = clamp(offset*b/radius,0.,start);
            // Use a fixed progression through the crossing. Varying its
            // ratio with altitude sweeps distant samples through the field.
            // From farther out, converge to a grid local to shell entry.
            let remote = smoothstep(4.,24.,abs(offset));
            anchor = mix(projected,start,remote);
            initial = mix(.056,base_step+growth*start,remote);
            rate = mix(.016,growth,remote);
        }
        let origin = initial/rate;
        let ratio = log2(1.+rate);
        let index = floor(log2(1.+(start-anchor)/origin)/ratio);
        var edge = anchor+origin*(exp2((index+1.)*ratio)-1.);
        // Reserve a final cell for clipping at the limb. Limit stretched
        // steps to rays that cannot fit in the bounded march.
        let cells = select(76,342,STABLE);
        let first = max(initial+rate*(start-anchor),
            (end-start)*rate/(exp2(f32(cells-2)*ratio)-1.));
        // Experimental body-fixed planes normal to the dominant axis.
        // The phase comes from the fixed weather frame, never the mesh origin.
        var plane_step=0.;
        if PLANES && gap<2. {
            let v=abs(dir);
            let axis=select(select(2u,1u,v.y>v.z),0u,v.x>max(v.y,v.z));
            plane_step=base_step/v[axis];
            let phase=(eye[axis]+start*dir[axis])*sign(dir[axis])/base_step;
            edge=start+(1.-fract(phase))*plane_step;
        }
        var left = start;
        // For short cells the half pixel, step filter and sun probe all
        // fit the local coverage atlas. Avoid evaluating the global weather
        // branches and a variable-length loop for one midpoint.
        if BALANCED && length(eye)<170. && !LEGACY_WEATHER && !reference {
            let near_limit = select(10.,16.,STABLE);
            for(var j=0;j<select(32,128,STABLE);j++){
                let right=min(end,edge);
                let step=right-left;
                if step<=0. || (!STABLE && step>.135) || right>near_limit || edge>=end {break;}
                let filter_step=base_step+growth*left;
                let filter_width=select(.88*max(step,filter_step),min(.88*filter_step,.16+.012*left),STABLE);
                let footprint=max(pixel_angle*left,filter_width);
                let t=left+.5*step;
                let h=cloud_height(t,ray,r,a,b,c);
                let y=(h-CLOUD_LOW)/thickness;
                let stationary=eye+t*dir;
                let p=advect(stationary,y);
                let column=profile(y);
                let bulk=local_cover(p,stationary,footprint)+.235*column;
                samples+=1;
                if bulk>=.55 {
                    let detail=shape(p,footprint);
                    let density=extinction(column,bulk+detail);
                    if density>0. {
                        let mass=(1.-acc.z)*(1.-exp(-density*step*6.2));
                        let probe=stationary+sun*.29;
                        let slope=dot(f.g_c.xyz+ray*vec3f(1.,1.,f.right_qz.w)*(t/r), f.sun.xyz);
                        let level=y+slope*.29/thickness;
                        let above=advect(probe,level);
                        let sky=profile(level);
                        let rim=textureSampleLevel(billows,wrap,above/8.,0.).r-.5;
                        let next=local_cover(above,probe,footprint+.10)+.23*rim;
                        let block=smoothstep(.684,.875,next+.235*sky)*sqrt(sky);
                        var direct=exp(-3.25*block-1.25*density);
                        var diffuse=.16+.33*y+.07*column+.17*detail;
                        if SELF_SHADOW {direct*=sun_visibility(stationary,h,sun,ray,t,footprint);}
                        if MULTI_SCATTER {diffuse+=bounce(direct,density);}
                        acc+=mass*vec4f(diffuse,direct,1.,t);
                    }
                }
                left=right;
                edge=right+first+rate*(right-start);
                if acc.z>.997 {break;}
            }
            if acc.z>.997 {break;}
        }
        for(var i=0;i<cells;i++) {
            let right = min(end,edge);
            let width = right-left;
            if width<=0. {edge=left+first; continue;}
            // Hold the filter footprint fixed when subdividing for the
            // offline reference. Only quadrature and resolution change.
            let stride = select(max(width,base_step+growth*left),base_step+growth*left,STABLE);
            let footprint = max(pixel_angle*left,min(.88*stride,.16+.012*left));
            let span=select(width,edge-left,CLIP);
            // Small cells already resolve the field. Spend four samples
            // where the geometric spacing outgrows the extinction scale.
            var count=select(SAMPLES,select(2,4,width>.24),ADAPT);
            if BALANCED {
                count=select(select(1,2,width>.135),4,width>max(.38,1.2*footprint));
                if STABLE {
                    // Match the short loop at its boundary. Resolve longer
                    // cells and distant orbital columns with extra taps.
                    count=select(1,2,width>max(.45,footprint));
                    if width>max(.90,1.2*footprint) {count=4;}
                }
            }
            let ds=span/f32(count);
            // Extinction samples share a single sun probe at the
            // opacity centroid. Skip the sun path for empty intervals.
            var mass = 0.;
            var depth_sum = 0.;
            var blocking = 0.;
            var scattering = 0.;
            for(var sub=0;sub<count;sub++) {
                var step=ds;
                if CLIP {
                    step=min(ds,right-left-ds*f32(sub));
                    if step<=0. {break;}
                }
                samples+=1;
                let t = left+ds*(f32(sub)+.5+jitter*.64*smoothstep(.23,.75,ds))+.5*(step-ds);
                let h = cloud_height(t,ray,r,a,b,c);
                let y = (h-CLOUD_LOW)/thickness;
                let stationary = eye+t*dir;
                let p = advect(stationary,y);
                let base = cover(p,stationary,footprint);
                let column = profile(y);
                let bulk = base+.235*column;
                if bulk<.55 {continue;}
                let detail = shape(p,select(footprint,max(pixel_angle*t, min(.88*stride,.16+.012*t)),FILTER_DETAIL));
                let density = extinction(column,bulk+detail);
                if density<=0. {continue;}
                let weight = (1.-mass)*(1.-exp(-density*step*6.2));
                mass += weight;
                depth_sum += weight*t;
                blocking += weight*density;
                scattering += weight*(.16+.33*y+.07*column+.17*detail);
            }
            if mass>0. {
                let distance = depth_sum/mass;
                let probe = eye+distance*dir+sun*.29;
                let h = cloud_height(distance,ray,r,a,b,c);
                let slope = dot(f.g_c.xyz+ray*vec3f(1.,1.,f.right_qz.w)*(distance/r), f.sun.xyz);
                let level = (h-CLOUD_LOW+select(slope,sun.z,LEGACY_WEATHER)*.29)/thickness;
                let sky = profile(level);
                let above = advect(probe,level);
                var next = cover(above,probe,footprint+.10);
                if footprint<.65 {
                    let rim = textureSampleLevel(billows,wrap,above/8.,0.).r-.5;
                    next += .23*rim*(1.-smoothstep(.38,.65,footprint));
                }
                let block = smoothstep(.684,.875,next+.235*sky)*sqrt(sky);
                var direct = exp(-3.25*block-1.25*blocking/mass);
                if SELF_SHADOW {
                    direct*=sun_visibility(eye+distance*dir,h,sun,ray,distance,footprint);
                }
                if MULTI_SCATTER {scattering+=mass*bounce(direct,blocking/mass);}
                acc += (1.-acc.z)*vec4f(scattering,direct*mass,mass,depth_sum);
            }
            if right>=end {break;}
            left=right;
            edge=right+first+rate*(right-start);
            if plane_step>0. && right-start<.9 {edge=right+plane_step;}
            if acc.z>.997 {break;}
        }
    }
    acc.w -= acc.z*cloud_origin(ray,a,b/r)*r;
    if f.weather.w==9. {acc.x=f32(samples);}
    return acc;
}
