// Native background/decor only. No screen, scene, icon or glyph texture is read.
struct UiVertexOutput {
    @location(0) uv:vec2<f32>, @location(1) border_widths:vec4<f32>,
    @location(2) border_radius:vec4<f32>, @location(3) @interpolate(flat) size:vec2<f32>,
    @builtin(position) position:vec4<f32>,
};
struct OpticalUniforms {
    tint:vec4<f32>, phase:vec4<f32>, source:vec4<f32>,
    signal:vec4<f32>, detail:vec4<f32>, motion:vec4<f32>,
};
@group(1) @binding(0) var<uniform> material:OpticalUniforms;
fn hash(p:vec2<f32>)->f32 {
    let q=vec2<u32>(max(floor(p),vec2<f32>(0.)));
    var n=q.x*1973u+q.y*9277u+89173u;
    n=(n^(n>>13u))*1274126177u;n=n^(n>>16u);
    return f32(n&65535u)/65535.;
}
fn line(x:f32,width:f32)->f32 {return 1.-smoothstep(width,width+1.,abs(x));}
@fragment fn fragment(in:UiVertexOutput)->@location(0) vec4<f32> {
    let tint=material.tint;let phase=material.phase;let source=material.source;
    let signal=material.signal;let detail=material.detail;let motion=material.motion;
    if detail.z<0.5 {return vec4<f32>(0.);}
    // Zero effects uses only the flat optical foundation. Pixel/data/CRT
    // MaterialNodes are removed entirely by the native lifecycle.
    if motion.x<=0. {return vec4<f32>(tint.rgb,tint.a*phase.y);}
    let p=in.uv*in.size;let edge=min(p,in.size-p);let d=min(edge.x,edge.y);
    let rim=1.-smoothstep(0.5,1.5,d);let rim_zone=1.-smoothstep(3.,9.,d);
    let corners=(1.-smoothstep(5.,7.,edge.x))*(1.-smoothstep(5.,7.,edge.y));
    let flash=signal.z;let selected=signal.x;let hover=signal.y;
    let amber=vec3<f32>(1.,0.70,0.40);let cyan=vec3<f32>(0.48,0.83,0.90);let lavender=vec3<f32>(0.70,0.75,0.84);
    // A sync fault shifts only a narrow decorative rim band. Text never enters here.
    let sync_band=1.-smoothstep(2.,5.,abs(p.y-(0.15+0.70*fract(detail.w*0.618))*in.size.y));
    let sync_mask=sync_band*select(rim_zone,1.,phase.z>2.5);
    let q=p+vec2<f32>(detail.x*sync_mask,0.);
    let noise=(hash(q+vec2<f32>(detail.w))-0.5);
    let event_noise=(hash(q+floor(phase.x*30.)*vec2<f32>(11.,7.))-0.5)*detail.y;
    var rgb=select(cyan,amber,phase.z>2.5);var alpha=0.;var reveal=1.;var foundation=0.;
    if phase.z<1.5 {
        // Frameless optical surface: zero full-box perimeter when idle; crisp corner ticks & active glow bar.
        var motif=0.;
        if in.size.x*in.size.y>60000.0 {
            let cell=floor(q/4.);let dot=select(0.,1.,fract(q.x/4.)<0.24 && fract(q.y/4.)<0.24);
            let stipple=select(0.,1.,hash(cell+vec2<f32>(detail.w))>0.84);
            motif=dot*stipple*0.018;
        }
        let is_filter=select(0.,1.,phase.w>=8.);
        let is_card=select(0.,1.,phase.w>1.5 && phase.w<2.5);
        let corner_span=select(0.,1.,edge.x<6.0 && edge.y<6.0);
        let l_tick=rim*corner_span*(1.-is_filter);
        let underline=line(in.size.y-p.y-1.0,1.2)*max(selected,hover*0.55);
        let inner_glow=exp(-d*0.20)*(selected*0.05+hover*0.035)*(1.-is_filter);
        let idle_tick=0.0;
        alpha=motif+noise*0.003+l_tick*(idle_tick*(1.-max(selected,hover))+selected*0.86+hover*0.56)
            +underline*0.85+inner_glow+flash*(rim_zone*0.16+l_tick*0.32);
        // A static, bounded light behind an active recipe silhouette. No icon/text sampling.
        let focus_uv=(in.uv-vec2<f32>(0.5,0.38))*vec2<f32>(2.2,2.8);
        let focus_light=exp(-dot(focus_uv,focus_uv)*2.4)*is_card;
        alpha+=focus_light*(selected*0.10+hover*0.045);
        let work_accent=select(0.,1.,phase.w>3.5 && phase.w<4.5);
        let tier_accent=select(0.,1.,phase.w>=8.5);
        let cool_active=mix(cyan,vec3<f32>(0.78,0.96,1.0),selected*0.36);
        rgb=mix(mix(cool_active,lavender,tier_accent*selected*0.48),amber,work_accent*selected);
    } else if phase.z<2.5 {
        // Optical: fine interference, lens ticks and a source-relative aperture.
        let scan=select(0.,1.,fract(q.y/4.)<0.16);
        let moire=select(0.,1.,fract(q.x/23.+q.y/31.)<0.028);
        let ticks=select(0.,1.,fract(q.x/14.)<0.08)*select(0.,1.,edge.y<3.5);
        let lens=exp(-abs(length((p-in.size*0.5)/max(in.size,vec2<f32>(1.)))-0.49)*100.);
        // Context recipe chips share the projection's source but keep only
        // corner contours. No extra pass, moving text or opaque card wall.
        let chip=phase.w>0.5;
        let contour=select(rim,rim*corners,chip);
        let glass=tint.a*(0.95-scan*0.08);foundation=glass;
        alpha=glass+contour*(0.16+corners*0.26)+exp(-d*0.30)*0.024+scan*0.005+moire*0.009
            +ticks*select(0.08,0.035,chip)+lens*select(0.012,0.,chip)+noise*0.006+flash*rim_zone*0.14;
        rgb=mix(tint.rgb,cyan,clamp((alpha-glass)*2.6,0.,0.84));
        if source.w>0.5 {
            let origin=source.xy*in.size;
            let near=length(origin-clamp(origin,vec2<f32>(0.),in.size));
            let far=max(max(length(origin),length(origin-in.size)),max(length(origin-vec2<f32>(in.size.x,0.)),length(origin-vec2<f32>(0.,in.size.y))));
            let radius=mix(near-12.,far+24.,phase.y);let distance=length(p-origin);
            reveal=1.-smoothstep(radius-12.,radius,distance);
            alpha+=exp(-abs(distance-radius+6.)*0.2)*(1.-phase.y)*0.16;
        } else {reveal=phase.y;}
    } else {
        // A short local CRT insert. Exactly transparent after its triggering event.
        let raster=select(0.,1.,fract(q.y/3.)<0.30);
        let sweep=line(q.y-in.size.y*(1.-flash),1.2);
        let blocks=select(0.,1.,hash(floor(q/vec2<f32>(12.,3.))+vec2<f32>(detail.w))>0.78);
        alpha=flash*(raster*0.08+sweep*0.40+blocks*0.055+rim*0.2)+event_noise*0.06;
    }
    // At most 1.25px split, only on procedural edge glints and only during an event.
    let split=signal.w;
    let red_edge=line(d-split,0.7)*rim_zone;
    let blue_edge=line(d+split-2.,0.7)*rim_zone;
    let chroma=clamp(split*0.35,0.,0.4);
    rgb=mix(rgb,mix(amber,cyan,blue_edge),chroma*max(red_edge,blue_edge));
    alpha+=event_noise*rim_zone*0.012+split*rim_zone*0.025;
    alpha=foundation+(alpha-foundation)*motion.x;
    return vec4<f32>(rgb,clamp(alpha,0.,0.88)*reveal);
}
