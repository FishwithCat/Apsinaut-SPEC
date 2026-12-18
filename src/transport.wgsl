@group(0) @binding(1) var sunlight: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(vec2f(f32(i&1u),f32(i>>1u))*4.-1.,0.,1.);
}

struct Transport {
    @location(0) tau: vec4f,
    @location(1) rayleigh: vec4f,
    @location(2) mie: vec4f,
}

// A chord of length s in scaled coordinates has squared radius
// Q(u)=(1-u)Q0+uQ1-u(1-u)s². Thus a fixed eye needs only endpoint
// height and length. Leave both angular phase functions for the pixel.
@fragment fn fs(@builtin(position) pixel:vec4f)->Transport {
    let uv=(pixel.xy-.5)/vec2f(191.,127.);
    let radius=f.sun.w*.001;
    let length_km=uv.x*uv.x*chord_limit();
    let span=length_km/radius;
    let end=(uv.y*uv.y*(TOP+1.)-1.)/radius;
    // From orbit every ray starts its optical path on the same shell.
    let top=TOP/radius;
    let q0=min(f.g_c.w,top*(2.+top));
    let q1=end*(2.+end);
    let bend=span*span;
    let closest=clamp(.5*(q0-q1+bend)/max(bend,1e-12),0.,1.);
    let first=-sqrt(closest);
    let last=sqrt(1.-closest);
    var tau=vec3f(0.);
    var r=vec3f(0.);
    var m=vec3f(0.);
    var multi=vec3f(0.);
    let cosine=dot(normalize(f.g_c.xyz),f.sun.xyz);
    var left=0.;
    var trans=vec3f(1.);
    for(var i=1; i<=12; i++){
        let v=mix(first,last,f32(i)/12.);
        let right=closest+v*abs(v);
        let ds=(right-left)*length_km;
        let u=(left+right)*.5;
        left=right;
        let q=mix(q0,q1,u)-u*(1.-u)*bend;
        let h=max(0.,radius*q/(1.+sqrt(max(0.,1.+q))));
        let rayleigh=RAYLEIGH*exp(-h/8.);
        let mie=MIE*exp(-h/1.2);
        let extinction=max(rayleigh+mie+OZONE*max(0.,1.-abs(h-25.)/15.),vec3f(1e-8));
        let attenuation=exp(-extinction*ds);
        let integral=trans*((1.-attenuation)/extinction);
        let weight=integral*sun_filter(h,cosine);
        multi+=integral*indirect(h,cosine)*(rayleigh+.9*mie);
        r+=weight*rayleigh;
        m+=weight*mie;
        tau+=extinction*ds;
        trans*=attenuation;
    }
    return Transport(vec4f(tau,multi.r),vec4f(r,multi.g),vec4f(m,multi.b));
}
