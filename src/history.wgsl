struct Previous {
    right_focal:vec4f,
    up:vec4f,
    forward:vec4f,
    offset_valid:vec4f,
    drift:vec4f,
}
@group(0) @binding(1) var<uniform> prev:Previous;
@group(0) @binding(2) var current:texture_2d<f32>;
@group(0) @binding(3) var history:texture_2d<f32>;
@group(0) @binding(4) var old_depth:texture_depth_2d;
@group(0) @binding(5) var linear_sampler:sampler;

@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(vec2f(f32(i&1u),f32(i>>1u))*4.-1.,0.,1.);
}

fn result(value:vec4f,reason:f32,weight:f32)->vec4f {
    if f.weather.w==10. {return vec4f(reason/6.,weight,value.z,1.);}
    return value;
}

@fragment fn fs(@builtin(position) pixel:vec4f)->@location(0) vec4f {
    let q=vec2i(pixel.xy);
    let now=textureLoad(current,q,0);
    if f.weather.w==9. {return now;}
    if prev.offset_valid.w==0. {return result(now,1.,0.);}
    if now.z<.015 {return result(now,2.,0.);}
    let xy=(pixel.xy-vec2f(400.,250.))/vec2f(400.,-400.);
    let ray=normalize(f.forward_mask.xyz+f.right_qz.xyz*xy.x+f.up_grid.xyz*xy.y);
    let distance=1000.*now.w/now.z;
    let metric=vec3f(1.,1.,f.right_qz.w);
    let t=distance/f.sun.w;
    let n=normalize(f.g_c.xyz/metric+t*ray);
    let h=(f.g_c.w+t*(2.*dot(f.g_c.xyz,ray)+t*dot(ray,ray*metric)))*(.0005*f.sun.w);
    let axes=weather_axes();
    let displacement=axes*layer_flow(n*axes,(h-CLOUD_LOW)/(CLOUD_HIGH-CLOUD_LOW),prev.drift);
    let point=ray*distance+prev.offset_valid.xyz-displacement;
    let z=dot(prev.forward.xyz,point);
    if z<=0. {return result(now,3.,0.);}
    let pixel_old=vec2f(800.,500.)+prev.right_focal.w/z*vec2f(dot(point,prev.right_focal.xyz),-dot(point,prev.up.xyz));
    if any(pixel_old<vec2f(1.)) || any(pixel_old>vec2f(1599.,999.)) {return result(now,3.,0.);}
    if textureLoad(old_depth,vec2i(pixel_old),0)*z>NEAR*1.002 {return result(now,4.,0.);}
    let old=textureSampleLevel(history,linear_sampler,pixel_old/vec2f(1600.,1000.),0.);
    let d=length(point)*.001;
    let depth_error=abs(old.w/max(.001,old.z)-d)/max(.1,d);
    if depth_error>.12 {return result(now,5.,0.);}
    let delta=abs(old.z-now.z);
    if delta>.09 {return result(now,6.,0.);}
    var low=now;
    var high=now;
    for(var i=0;i<4;i++){
        let step=select(-1,1,i%2==0);
        let pixel_n=q+select(vec2i(0,step),vec2i(step,0),i<2);
        let n=textureLoad(current,clamp(pixel_n,vec2i(0),vec2i(799,499)),0);
        low=min(low,n);
        high=max(high,n);
    }
    let weight=.42*(1.-smoothstep(.01,.09,delta))*(1.-smoothstep(.01,.12,depth_error));
    // Store the current ray's distance, not the previous camera's range.
    let limited=clamp(old.xyz,low.xyz,high.xyz);
    let value=mix(now.xyz,limited,weight);
    return result(vec4f(value,now.w*value.z/now.z),0.,weight);
}
