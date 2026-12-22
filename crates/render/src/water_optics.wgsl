// Resolve the nearest real liquid boundary against immutable opaque depth.
// Scene HDR already includes contact AO of the *bed*. Only transmission
// carries that occlusion. Sky, glint and foam are added independently.
fn liquid_light(uv:vec2<f32>,px:vec2<i32>,size:vec2<i32>,pw:vec3<f32>,bed:vec3<f32>,
                rd:vec3<f32>,sun:vec3<f32>,under:vec3<f32>)->vec3<f32> {
    let time=p.world_quality.y;
    let dims=vec2<f32>(size);
    let a=noise2_grad(pw.xz*0.19+vec2(time*0.53,time*0.19));
    let b=noise2_grad(pw.xz*0.48-vec2(time*0.22,time*0.74));
    var swell=vec2(0.0);
    var crest=0.0;
    for(var i=0u;i<8u;i++) {
        let pulse=p.ripples[i];
        if pulse.w<=0.0 {break;}
        let life_fade=1.0-smoothstep(2.35,3.20,pulse.z);
        if life_fade<=0.001 {continue;}
        let delta=pw.xz-pulse.xy;
        let r=length(delta);
        let r_warp=r+(a.x-0.5)*0.65+(b.x-0.5)*0.28;
        let x=r_warp-24.0*pulse.z;
        if abs(x)>11.0 {continue;}
        let env=pulse.w*life_fade*exp(-pulse.z/1.3-x*x/18.0);
        let phase=x*1.208305;
        swell+=delta/max(r,0.001)*env*(x*cos(phase)/9.0+1.208305*sin(phase));
        crest+=env*smoothstep(0.25,1.0,cos(phase));
    }
    let wn1=textureSampleLevel(water_normal_tex,vfx_sampler,pw.xz*0.075+vec2(time*0.032,time*0.017),0.0).xy*2.0-vec2(1.0);
    let wn2=textureSampleLevel(water_normal_tex,vfx_sampler,pw.xz*0.135-vec2(time*0.021,time*0.039),0.0).xy*2.0-vec2(1.0);
    let cap_wave=(wn1*0.62+wn2*0.48)*0.115;
    let wave=clamp(swell,vec2(-0.45),vec2(0.45))+a.yz*0.042+b.yz*0.022+cap_wave+vec2(0.022,0.012)*sin(dot(pw.xz,vec2(0.48,0.22))+time*2.7);
    var base_n=vec3(0.0,select(-1.0,1.0,rd.y<=0.0),0.0);
    let px_r=min(px+vec2(1,0),size-vec2(1));
    let px_d=min(px+vec2(0,1),size-vec2(1));
    let wf_r=water_front(px_r);
    let wf_d=water_front(px_d);
    if wf_r>0.0 && wf_d>0.0 && px_r.x!=px.x && px_d.y!=px.y {
        let ndc_r=vec2(((f32(px_r.x)+0.5)/dims.x)*2.0-1.0,1.0-((f32(px_r.y)+0.5)/dims.y)*2.0);
        let ndc_d=vec2(((f32(px_d.x)+0.5)/dims.x)*2.0-1.0,1.0-((f32(px_d.y)+0.5)/dims.y)*2.0);
        let wr=p.world_from_clip*vec4(ndc_r,wf_r,1.0);
        let wd=p.world_from_clip*vec4(ndc_d,wf_d,1.0);
        let dx=wr.xyz/max(abs(wr.w),1e-6)-pw;
        let dy=wd.xyz/max(abs(wd.w),1e-6)-pw;
        if dot(dx,dx)<4.0 && dot(dy,dy)<4.0 && dot(cross(dy,dx),cross(dy,dx))>1e-8 {
            let gn=safe_direction(cross(dy,dx));
            let oriented=select(-gn,gn,dot(gn,-rd)>=0.0);
            if abs(oriented.y)<0.5 {base_n=oriented;}
        }
    }
    let above=base_n.y>=-0.05;
    var n=safe_direction(vec3(wave.x,1.0,wave.y))*select(-1.0,1.0,base_n.y>=0.0);
    if abs(base_n.y)<0.5 {
        let vwave=noise2_grad(vec2(dot(pw.xz,vec2(0.7,0.7)),pw.y*0.55+time*3.4)).yz*0.08;
        n=safe_direction(base_n+vec3(vwave.x,vwave.y*0.35,vwave.x));
    }
    let outgoing=reflect(rd,n);
    let transmitted=refract(rd,n,select(1.333,1.0/1.333,above));
    let has_refract=dot(transmitted,transmitted)>0.001;
    let cos_i=clamp(dot(n,-rd),0.0,1.0);
    let f=select(1.0,0.02037+0.97963*pow(1.0-cos_i,5.0),has_refract);
    let thickness=min(90.0,min(length(bed-pw),abs(bed.y-pw.y)/max(0.15,abs(transmitted.y))));
    let absorption=exp(-vec3(0.96,0.39,0.19)*(thickness*0.1));
    let clip=p.clip_from_world*vec4(pw+transmitted*thickness,1.0);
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
    var surface_rgb=mix(body,sky,f);
    if !above {
        let sky_snell=mix(horizon,p.sky.rgb*1.35,smoothstep(0.0,0.72,transmitted.y))*vec3(0.72,0.88,0.94);
        let tir_under=mix(deep,floor_rgb,0.28);
        surface_rgb=mix(sky_snell,tir_under,f);
    }
    let align=saturate(dot(outgoing,sun));
    var glitter=vec3(0.0);
    if above && align>0.55 && p.sun.w>0.0 && sun.y>0.0 {
        let sun_vis=select(0.0,mesh_sun_visibility(pw,vec3(0.0,1.0,0.0)),trace_shadow_voxel(pw+base_n*0.22,sun,240.0,true));
        glitter=p.key_rgb.rgb*(p.sun.w*sun_vis*cloud_light(pw))*(pow(align,380.0)*2.4+pow(align,42.0)*0.08);
    }
    var edge=0.0;
    if above {
        let radius=max(1,i32(round(dims.y/460.0)));
        for(var i=0u;i<4u;i++) {
            let side=array<vec2<i32>,4>(vec2(1,0),vec2(-1,0),vec2(0,1),vec2(0,-1));
            let nb=clamp(px+side[i]*radius,vec2(0),size-vec2(1));
            let nb_d=textureLoad(depth,nb,0);
            if nb_d>0.0 && nb_d>=water_front(nb) {
                let nb_uv=(vec2<f32>(nb)+vec2(0.5))/dims;
                let nb_ndc=vec2(nb_uv.x*2.0-1.0,1.0-nb_uv.y*2.0);
                let nb_w=p.world_from_clip*vec4(nb_ndc,nb_d,1.0);
                let nb_pos=nb_w.xyz/max(abs(nb_w.w),1e-6);
                let dy=abs(nb_pos.y-pw.y);
                let dxz=length(nb_pos.xz-pw.xz);
                let near_contact=(1.0-smoothstep(0.65,1.45,dy))*(1.0-smoothstep(1.8,3.4,dxz));
                edge=max(edge,near_contact);
            }
        }
    }
    let vfx_smooth=p.world_quality.x>0.5;
    let lap_a=0.5+0.5*sin(2.2*thickness+5.0*a.x-time*2.65);
    let lap_b=0.5+0.5*sin(3.7*thickness+4.2*b.x-time*1.75+1.9);
    let lap=0.62*lap_a+0.38*lap_b;
    let shore_reach=1.05+0.62*lap+(a.x-0.5)*0.32;
    let beach=select(0.0,1.0-smoothstep(0.08,shore_reach,thickness),above);
    let foam_base=textureSampleLevel(water_foam_tex,vfx_sampler,pw.xz*0.09+vec2(time*0.012,-time*0.009),0.0).r;
    let foam_fine=textureSampleLevel(water_foam_tex,vfx_sampler,pw.xz*0.21-vec2(time*0.016,time*0.011)+a.yz*0.18,0.0).r;
    let foam_tex=select(foam_base,clamp(foam_base*0.64+foam_fine*0.52,0.0,1.0),vfx_smooth);
    let foam_lace=smoothstep(0.30,0.74,foam_tex*0.80+(0.55*b.x+0.45*a.x)*0.30);
    let shore_mask=max(beach,edge*(0.28+0.48*lap));
    let meniscus=select(0.0,(1.0-smoothstep(0.04,0.44,thickness))*smoothstep(0.26,0.72,foam_fine*0.76+b.x*0.34),above && vfx_smooth);
    let foam_body=shore_mask*mix(0.18,1.18,foam_lace)*smoothstep(0.18,0.64,foam_tex+shore_mask*0.36);
    let foam=select(shore_mask*0.45*foam_lace,saturate(foam_body+meniscus*0.42),vfx_smooth);
    let crest_foam=crest*(0.52+0.68*foam_tex+0.24*b.x);
    return mix(surface_rgb+glitter,vec3(0.74,0.86,0.91),saturate(0.84*foam+crest_foam));
}
