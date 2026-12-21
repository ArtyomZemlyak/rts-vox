// Resolve the nearest real liquid boundary against immutable opaque depth.
// Scene HDR already includes contact AO of the *bed*. Only transmission
// carries that occlusion. Sky, glint and foam are added independently.
fn liquid_light(uv:vec2<f32>,px:vec2<i32>,size:vec2<i32>,pw:vec3<f32>,bed:vec3<f32>,
                rd:vec3<f32>,sun:vec3<f32>,under:vec3<f32>)->vec3<f32> {
    let time=p.world_quality.y;
    let a=noise2_grad(pw.xz*0.19+vec2(time*0.53,time*0.19));
    let b=noise2_grad(pw.xz*0.48-vec2(time*0.22,time*0.74));
    var swell=vec2(0.0);
    var crest=0.0;
    for(var i=0u;i<8u;i++) {
        let pulse=p.ripples[i];
        if pulse.w<=0.0 {break;}
        let delta=pw.xz-pulse.xy;
        let r=length(delta);
        let x=r-24.0*pulse.z;
        if abs(x)>11.0 {continue;}
        let env=pulse.w*exp(-pulse.z/1.3-x*x/18.0);
        let phase=x*1.208305;
        swell+=delta/max(r,0.001)*env*(x*cos(phase)/9.0+1.208305*sin(phase));
        crest+=env*smoothstep(0.25,1.0,cos(phase));
    }
    let wave=clamp(swell,vec2(-0.45),vec2(0.45))+a.yz*0.064+b.yz*0.037+vec2(0.028,0.015)*sin(dot(pw.xz,vec2(0.48,0.22))+time*2.7);
    let above=rd.y<=0.0;
    let n=safe_direction(vec3(wave.x,1.0,wave.y))*select(-1.0,1.0,above);
    let outgoing=reflect(rd,n);
    let transmitted=refract(rd,n,select(1.333,1.0/1.333,above));
    let cos_i=clamp(dot(n,-rd),0.0,1.0);
    let f=select(1.0,0.02037+0.97963*pow(1.0-cos_i,5.0),dot(transmitted,transmitted)>0.001);
    let thickness=min(90.0,min(length(bed-pw),abs(bed.y-pw.y)/max(0.15,abs(transmitted.y))));
    let absorption=exp(-vec3(0.96,0.39,0.19)*(thickness*0.1));
    let clip=p.clip_from_world*vec4(pw+transmitted*thickness,1.0);
    let dims=vec2<f32>(size);
    let projected=(clip.xy/max(clip.w,0.001))*vec2(0.5,-0.5)+vec2(0.5);
    let shift=(projected-uv)*dims;
    let offset=shift*min(1.0,(dims.y/180.0)/max(0.0001,length(shift)));
    let tap=px+vec2<i32>(round(offset));
    var floor_rgb=under;
    if all(tap>=vec2(0)) && all(tap<size) {
        let d=textureLoad(depth,tap,0);
        if d>0.0 && water_front(tap)>d {
            floor_rgb=textureLoad(scene,tap,0).rgb;
        }
    }
    let deep=vec3(0.009,0.112,0.164)*(0.48+p.sun.w*max(0.0,sun.y));
    let body=mix(deep,floor_rgb,absorption);
    let horizon=p.sky.rgb*vec3(2.55,2.52,2.20)+p.key_rgb.rgb*0.072;
    let sky=mix(horizon,p.sky.rgb*1.35,smoothstep(0.0,0.72,outgoing.y));
    let align=saturate(dot(outgoing,sun));
    let glitter=p.key_rgb.rgb*p.sun.w*cloud_light(pw)*(pow(align,260.0)*1.6+pow(align,32.0)*0.07);
    var edge=0.0;
    let radius=max(1,i32(round(dims.y/460.0)));
    for(var i=0u;i<4u;i++) {
        let side=array<vec2<i32>,4>(vec2(1,0),vec2(-1,0),vec2(0,1),vec2(0,-1));
        let nb=clamp(px+side[i]*radius,vec2(0),size-vec2(1));
        if textureLoad(depth,nb,0)>=water_front(nb) {edge=1.0;}
    }
    let lap=0.5+0.5*sin(2.2*thickness+5.0*a.x-time*2.8);
    let beach=1.0-smoothstep(0.12,1.15+0.55*lap,thickness);
    let foam=max(beach,edge*(0.30+0.45*lap))*smoothstep(0.22,0.74,0.6*b.x+0.4*a.x);
    return mix(mix(body,sky,f)+glitter,vec3(0.69,0.83,0.88),saturate(0.78*foam+crest*(0.78+0.44*b.x)));
}
