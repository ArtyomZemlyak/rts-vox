// Dedicated optical water surface pass (`GasSystems::Water`), scheduled in
// `Core3d` strictly after `main_opaque_pass_3d` (and `Contact` AO) and before
// `render_sky` and `main_transparent_pass_3d`. Writes `@builtin(frag_depth) water_d`
// to `ViewDepthTexture` so `render_sky` fogs the water surface (not the riverbed)
// and air-space Transparent3d meshes occlude cleanly against the water surface.
// `terrain_common.wgsl`, `terrain_surface.wgsl`, `mesh_shadows.wgsl`,
// `voxel_gi_common.wgsl`, `world_irradiance.wgsl`, and `water_optics.wgsl`
// are composed by `gas.rs`.

struct WaterSsrUniform {
    prev_clip_from_world:mat4x4<f32>,
    ssr_params:vec4<f32>,
};

@group(0) @binding(0) var scene:texture_2d<f32>;
@group(0) @binding(2) var depth:texture_depth_2d;
@group(0) @binding(6) var normals:texture_2d<f32>;
@group(0) @binding(12) var<uniform> water_ssr:WaterSsrUniform;
@group(0) @binding(15) var gi_sky_tex:texture_2d<f32>;
@group(0) @binding(16) var gi_bounce_tex:texture_2d<f32>;
@group(0) @binding(17) var hiz_depth:texture_2d<f32>;
@group(0) @binding(18) var<storage,read> tile_lights:array<vec4<u32>>;
@group(0) @binding(20) var<storage,read> ground_detail:array<u32>;
@group(0) @binding(29) var water_norm_foam_tex:texture_2d<f32>;
@group(0) @binding(30) var prev_hdr_color:texture_2d<f32>;
@group(0) @binding(32) var vfx_sampler:sampler;
@group(0) @binding(33) var range_sky_tex:texture_2d<f32>;
@group(0) @binding(34) var range_ground_tex:texture_2d_array<f32>;
@group(0) @binding(38) var<uniform> scene_sky:WorldSky;

const LIGHT_EPSILON:f32=0.00001;
const IMPACT_LIGHT_EPSILON:f32=0.00025;
const WAVE_BASE:u32=311301u;
const WAVE_SIDE:u32=160u;
const WAVE_COUNT:u32=3u;
const WAVE_AREA:u32=WAVE_SIDE*WAVE_SIDE;
const WAVE_STRIDE:u32=4u+2u*WAVE_AREA;

fn eval_sky_sh(n:vec3<f32>)->vec3<f32> {
    let v=vec4<f32>(n,1.0);
    let q=vec4<f32>(n.x*n.y,n.y*n.z,n.z*n.z,n.z*n.x);
    let c1=n.x*n.x-n.y*n.y;
    let r=dot(p.sky_sh[0],v)+dot(p.sky_sh[3],q)+p.sky_sh[6].x*c1;
    let g=dot(p.sky_sh[1],v)+dot(p.sky_sh[4],q)+p.sky_sh[6].y*c1;
    let b=dot(p.sky_sh[2],v)+dot(p.sky_sh[5],q)+p.sky_sh[6].z*c1;
    return max(vec3<f32>(r,g,b),vec3<f32>(0.0));
}

fn hash2_u(q:vec2<i32>)->f32 {
    var h=u32(q.x)*374761393u+u32(q.y)*668265263u;
    h=(h^(h>>13u))*1274126177u;
    return f32((h^(h>>16u))&65535u)*(1.0/65535.0);
}

fn noise2_grad(uv:vec2<f32>)->vec3<f32> {
    let i=vec2<i32>(floor(uv));
    let f=fract(uv);
    let u=f*f*f*(f*(f*6.0-15.0)+10.0);
    let du=30.0*f*f*(f*(f-2.0)+1.0);
    let a=hash2_u(i);
    let b=hash2_u(i+vec2(1,0));
    let c=hash2_u(i+vec2(0,1));
    let d=hash2_u(i+vec2(1,1));
    let k1=b-a;
    let k2=c-a;
    let k3=a-b-c+d;
    let val=a+k1*u.x+k2*u.y+k3*u.x*u.y;
    let grad=du*vec2(k1+k3*u.y,k2+k3*u.x);
    return vec3(val,grad.x,grad.y);
}

fn rot_anti_tile(v:vec2<f32>)->vec2<f32> {
    return vec2(v.x*0.7986355-v.y*0.6018150,v.x*0.6018150+v.y*0.7986355);
}

fn octave_fade(freq:f32,px_fp:f32)->f32 {
    return 1.0-smoothstep(0.16,0.50,px_fp*freq);
}

fn wave_count()->u32 {
    if p.ripples[0].w<=0.0 || arrayLength(&ground_detail)<WAVE_BASE+1u+WAVE_COUNT*WAVE_STRIDE {return 0u;}
    return min(ground_detail[WAVE_BASE],WAVE_COUNT);
}

fn decode_wave(word:u32)->vec4<f32> {
    let v=vec4<f32>(unpack4xU8(word));
    return vec4((v.xy-vec2(128.0))/254.0,v.zw/255.0);
}

fn wave_texel(start:u32,t:f32)->vec4<f32> {
    return mix(decode_wave(ground_detail[start]),decode_wave(ground_detail[start+WAVE_AREA]),t);
}

fn wave_sample(i:u32,at:vec3<f32>,bank:bool)->vec4<f32> {
    let h=WAVE_BASE+1u+WAVE_STRIDE*i;
    let level=bitcast<f32>(ground_detail[h+2u]);
    if abs(at.y-level)>select(0.7,2.4,bank) {return vec4(0.0);}
    let origin=vec2<f32>(f32(ground_detail[h]),f32(ground_detail[h+1u]));
    let q=at.xz-origin-vec2(0.5);
    if any(q<vec2(0.0)) || any(q>=vec2(f32(WAVE_SIDE-1u))) {return vec4(0.0);}
    let t=saturate((p.ripples[i].z-bitcast<f32>(ground_detail[h+3u]))*20.0);
    let cell=vec2<u32>(q);
    let k=h+4u+cell.x+cell.y*WAVE_SIDE;
    let f=fract(q);
    let a=mix(wave_texel(k,t),wave_texel(k+1u,t),f.x);
    let b=mix(wave_texel(k+WAVE_SIDE,t),wave_texel(k+WAVE_SIDE+1u,t),f.x);
    let sample=mix(a,b,f.y);
    let border=min(q,vec2(f32(WAVE_SIDE-1u))-q);
    let weight=smoothstep(0.0,9.0,min(border.x,border.y));
    return sample*weight;
}

struct WorldDerivs {
    dpos_dx:vec3<f32>,
    dpos_dy:vec3<f32>,
};

fn world_plane_derivs(
    near_h:vec4<f32>,
    op_h:vec4<f32>,
    pos:vec3<f32>,
    normal:vec3<f32>,
    full_dims:vec2<i32>,
    gi_fp:f32,
)->WorldDerivs {
    let step_x=2.0/max(f32(full_dims.x),1.0);
    let step_y=2.0/max(f32(full_dims.y),1.0);
    let cap=max(gi_fp*16.0,0.05);

    let near_xh=near_h+p.world_from_clip[0]*step_x;
    let op_xh=op_h+p.world_from_clip[0]*step_x;
    let ro_x=near_xh.xyz/near_xh.w;
    let p1_x=op_xh.xyz/op_xh.w;
    let rd_x=p1_x-ro_x;
    let denom_x=dot(rd_x,normal);
    var dpos_dx=p1_x-pos;
    if abs(denom_x)>1e-4 {
        dpos_dx=(ro_x+rd_x*(dot(pos-ro_x,normal)/denom_x))-pos;
    }
    let lx=length(dpos_dx);
    if lx>cap {dpos_dx*=cap/lx;}

    let near_yh=near_h-p.world_from_clip[1]*step_y;
    let op_yh=op_h-p.world_from_clip[1]*step_y;
    let ro_y=near_yh.xyz/near_yh.w;
    let p1_y=op_yh.xyz/op_yh.w;
    let rd_y=p1_y-ro_y;
    let denom_y=dot(rd_y,normal);
    var dpos_dy=p1_y-pos;
    if abs(denom_y)>1e-4 {
        dpos_dy=(ro_y+rd_y*(dot(pos-ro_y,normal)/denom_y))-pos;
    }
    let ly=length(dpos_dy);
    if ly>cap {dpos_dy*=cap/ly;}

    return WorldDerivs(dpos_dx,dpos_dy);
}

fn cloud_light(pos:vec3<f32>)->f32 {
    if p.key_rgb.w<=0.0 || p.look.y!=0.0 {return 1.0;}
    if projected_light() {return projected_sun(scene_sky,pos);}
    if p.world_quality.z>1.5 {
        let track=pos.xz+vec2(14.0,6.0)*p.world_quality.y;
        let banks=noise2_grad(rot_anti_tile(track)*0.0016+vec2(11.9,3.8)).x;
        let wisps=noise2_grad(track*0.0043+vec2(6.7,1.9)).x;
        return 1.0-p.key_rgb.w*smoothstep(0.39,0.72,banks*0.74+wisps*0.26);
    }
    let uv=pos.xz+p.sun.xz*((2200.0-pos.y)/max(0.16,p.sun.y))+vec2(11.0,4.0)*p.world_quality.y;
    let uv_rot=rot_anti_tile(uv)*(1.0/2900.0);
    let cover=mix(noise2_grad(uv*(1.0/1180.0)).x,noise2_grad(uv_rot).x,0.40);
    return 1.0-p.key_rgb.w*smoothstep(0.36,0.70,cover);
}

struct AerialHaze { inscatter:vec3<f32>, transmittance:f32 };

fn horizon_sky_radiance(rd:vec3<f32>,sun_dir:vec3<f32>,sun_strength:f32)->vec3<f32> {
    let h_dir=safe_direction(vec3(rd.x,0.14,rd.z));
    let sh_h=select(p.sky.rgb*1.25,eval_sky_sh(h_dir),p.sky_sh[6].w>0.5);
    let dusk_t=1.0-smoothstep(0.16,0.36,sun_dir.y);
    let overcast_t=smoothstep(0.02,0.08,p.key_rgb.b-p.key_rgb.r);
    let sh_gain=mix(2.12,2.52,smoothstep(0.14,0.45,sun_dir.y));
    let cos_sun=dot(h_dir,sun_dir);
    let mie_broad=pow(clamp(cos_sun*0.5+0.5,0.0,1.0),3.0);
    let mie_tight=pow(max(0.0,cos_sun),8.0);
    let sun_scale=clamp(sun_strength*(1.0/3.0),0.35,1.35)*mix(1.0,0.42,overcast_t);
    let horizon_lift=mix(vec3(0.075,0.082,0.095),vec3(0.135,0.088,0.062),dusk_t)*(1.0-0.55*overcast_t);
    let mie_gain=mix(0.22,0.28,dusk_t)*mie_broad+mix(0.38,0.48,dusk_t)*mie_tight;
    return sh_h*sh_gain+horizon_lift+p.key_rgb.rgb*(mie_gain*sun_scale);
}

fn range_sky(rd:vec3<f32>,sun:vec3<f32>,atmosphere:vec3<f32>)->vec3<f32> {
    let azimuth=atan2(rd.x*sun.z-rd.z*sun.x,dot(rd.xz,sun.xz));
    let elevation=asin(clamp(rd.y,0.0,1.0));
    let key=asin(clamp(sun.y,0.01,0.99));
    let latitude=select(0.660*elevation/key,0.660+0.9107963*(elevation-key)/(1.5707963-key),elevation>key);
    let uv=vec2(fract(0.59949+azimuth*0.15915494),clamp(1.0-latitude*0.63661977,0.0005,0.9995));
    let hdr=textureSampleLevel(range_sky_tex,vfx_sampler,uv,0.0).rg;
    let light=exp2(hdr.r*6.0-4.0);
    let blue=clamp((0.505-hdr.g)*4.5,-0.23,1.0);
    let sky=vec3(1.0-blue*0.69,1.0-blue*0.12,1.0+blue*1.33)*light;
    let dusk=1.0-smoothstep(0.16,0.37,sun.y);
    let tint=mix(vec3(1.08,1.04,1.0),vec3(1.42,0.76,0.57),dusk*(1.0-saturate(blue)));
    let haze=pow(saturate(dot(rd,sun)),16.0);
    let air=sky*tint*mix(1.92,1.13,dusk)+vec3(1.6,0.58,0.17)*dusk*haze;
    let disc=smoothstep(0.9988,0.99997,dot(rd,sun));
    let tangent=horizon_sky_radiance(rd,sun,p.sun.w);
    return mix(tangent,mix(air,max(atmosphere,air),disc),smoothstep(0.0,0.094,rd.y));
}

fn aerial_haze_factors(
    world_pos:vec3<f32>,
    ray_origin:vec3<f32>,
    sun_dir:vec3<f32>,
    sun_strength:f32,
    sky_param:vec4<f32>,
    vertical_scale:f32,
    is_ortho:bool,
)->AerialHaze {
    let delta=world_pos-ray_origin;
    let dist=length(delta);
    if p.world_quality.z>1.5 && is_ortho {
        // Only parallel rays share a forward axis. Use signed axial travel
        // from the real camera, independent of the arbitrary near clip and
        // of the ray's horizontal position. Sky and dust occupy separate
        // height bands. The same integration is used on meshes and water.
        let span=2.0/max(vertical_scale,.0001);
        let view=delta/max(.001,dist);
        let path=max(0.,dot(world_pos-p.camera.xyz,view));
        let floor_y=max(0.,p.terrain_wrap.w-1.);
        let top=max(0.,world_pos.y-floor_y);
        let scale_height=350.;
        let fall=abs(view.y)*path/scale_height;
        let column=exp(-top/scale_height)*(1.-exp(-fall))/max(.0001,fall);
        let low=mix(exp(-top/scale_height),column,smoothstep(.001,.012,fall));
        // A 1 km field on a clear afternoon retains deep local shadows.
        // Leave the dense, low-lying layer to the shadowed volume pass.
        let dusk=1.-smoothstep(.15,.37,sun_dir.y);
        let optical=max(0.,path-185.)*(.0000067+.0000118*low)*(1.+.42*dusk);
        let dust=1.-exp(-min(.34,optical)*smoothstep(80.,660.,span));
        let solar=pow(saturate(.5+.5*dot(view,sun_dir)),5.);
        let air=mix(vec3(.187,.248,.356),vec3(.303,.241,.314),dusk)
            +p.key_rgb.rgb*solar*(.189+.13*dusk);
        return AerialHaze(air*dust,1.-dust);
    }
    if p.world_quality.z>1.5 && !is_ortho {
        if sky_param.w<=0.0 {
            return AerialHaze(vec3(0.0),1.0);
        }
        let view=delta/max(0.001,dist);
        let sunward=pow(saturate(0.5+0.5*dot(view,sun_dir)),6.0);
        let twilight=1.0-smoothstep(0.16,0.36,sun_dir.y);
        let ground=max(0.0,p.terrain_wrap.w-1.0);
        let d_air=max(dist-535.,0.);
        let h0=clamp((ray_origin.y+min(535.,dist)*view.y-ground)/217.,0.,16.);
        let h1=clamp((world_pos.y-ground)/217.,0.,16.);
        let dh=abs(h1-h0);
        let average=exp(-min(h0,h1))*select(1.-dh*.5,(1.-exp(-dh))/max(1e-4,dh),dh>.002);
        let tau=d_air*(.000019+.000031*average+.000048*smoothstep(1640.,7450.,d_air))
            +max(d_air-8500.,0.)*.000019;
        let trans=exp(-tau);
        let horizon=mix(vec3(.21,.272,.397),vec3(.317,.245,.321),twilight);
        let glow=vec3(.34,.211,.152)*sunward*(1.+twilight);
        return AerialHaze((horizon+glow)*(1.0-trans),trans);
    }
    if sky_param.w<=0.0 {
        if is_ortho || p.world_quality.z<=0.5 || dist<=1400.0 {
            return AerialHaze(vec3(0.0),1.0);
        }
        let rd_far=delta/max(dist,1e-4);
        let valley_y=select(32.0,max(p.terrain_wrap.w-1.0,0.0),p.terrain_wrap.w>0.5);
        let y_start=ray_origin.y+rd_far.y*1400.0;
        let h0=clamp(max(y_start-valley_y,0.0)*(1.0/115.0),0.0,6.0);
        let h1=clamp(max(world_pos.y-valley_y,0.0)*(1.0/115.0),0.0,6.0);
        let dh=h1-h0;
        var valley_int=exp(-0.5*(h0+h1));
        if abs(dh)>1e-3 {
            valley_int=(exp(-h0)-exp(-h1))/dh;
        }
        let ridge_fade=exp(-h1*0.72);
        let mist_tau=max(dist-1400.0,0.0)*0.00019*valley_int*(0.40+0.60*ridge_fade);
        let far_tau=max(dist-1800.0,0.0)*0.00022;
        let total_fog=clamp(1.0-exp(-(far_tau+mist_tau)),0.0,0.78);
        let h_rad=horizon_sky_radiance(rd_far,sun_dir,sun_strength);
        let mist_share=mist_tau/max(far_tau+mist_tau,1e-5);
        let sun_glow=pow(clamp(dot(rd_far,sun_dir)*0.5+0.5,0.0,1.0),2.0);
        let mist_rad=mix(h_rad,h_rad*vec3(1.04,1.02,0.98)+p.key_rgb.rgb*(0.045*sun_glow),mist_share*0.65);
        return AerialHaze(mist_rad*total_fog,1.0-total_fog);
    }
    let clear_offset=select(45.0,290.0,is_ortho);
    let eff_dist=max(0.0,dist-clear_offset);
    if eff_dist<=1e-3 {
        return AerialHaze(vec3(0.0),1.0);
    }
    let rd=delta/max(dist,1e-4);
    let valley=select(16.0,p.terrain_wrap.w-1.0,p.world_quality.z>0.5);
    let h0=clamp((ray_origin.y-valley)*(1.0/185.0),0.0,8.0);
    let h1=clamp((world_pos.y-valley)*(1.0/185.0),0.0,8.0);
    let dh=h1-h0;
    var valley_integral=exp(-0.5*(h0+h1));
    if abs(dh)>1e-3 {
        valley_integral=(exp(-h0)-exp(-h1))/dh;
    }
    let zoom_scale=select(1.0,clamp(220.0*vertical_scale,0.16,1.0),is_ortho);
    let optical_depth=eff_dist*sky_param.w*zoom_scale*(0.40+0.85*valley_integral);
    let fog=clamp(1.0-exp(-optical_depth),0.0,0.92);

    let cos_sun=dot(rd,sun_dir);
    let zenith_t=clamp(rd.y*1.6+0.18,0.0,1.0);
    let rayleigh_horizon=vec3(0.31,0.41,0.53);
    let rayleigh_zenith=vec3(0.15,0.27,0.47);
    var inscatter=mix(rayleigh_horizon,rayleigh_zenith,zenith_t);
    let mie_broad=pow(clamp(cos_sun*0.5+0.5,0.0,1.0),3.0);
    let mie_tight=pow(max(0.0,cos_sun),6.0);
    let horizon_band=1.0-clamp(abs(rd.y)*2.4,0.0,1.0);
    inscatter+=vec3(0.34,0.24,0.12)*mie_broad*(0.45+0.55*horizon_band);
    inscatter+=vec3(0.30,0.19,0.08)*mie_tight;
    inscatter=mix(inscatter,vec3(0.33,0.31,0.27),0.18*valley_integral*horizon_band);
    let sun_scale=clamp(sun_strength*(1.0/1.8),0.25,1.8);
    if p.world_quality.z>0.5 {
        inscatter=mix(p.sky.rgb*1.65,p.sky.rgb,zenith_t)
            +p.key_rgb.rgb*(0.24*mie_broad+0.32*mie_tight);
    }
    return AerialHaze(inscatter*sun_scale*fog,1.0-fog);
}

fn physical_aerial_haze(
    lit:vec3<f32>,
    world_pos:vec3<f32>,
    ray_origin:vec3<f32>,
    sun_dir:vec3<f32>,
    sun_strength:f32,
    sky_param:vec4<f32>,
    vertical_scale:f32,
    is_ortho:bool,
)->vec3<f32> {
    let h=aerial_haze_factors(world_pos,ray_origin,sun_dir,sun_strength,sky_param,vertical_scale,is_ortho);
    return lit*h.transmittance+h.inscatter;
}

struct VoxelGiSun {
    sky_filter:vec3<f32>,
    bounce:vec3<f32>,
    sun_vis:f32,
};

fn sample_voxel_gi(
    px:vec2<i32>,
    full_dims:vec2<i32>,
    pos:vec3<f32>,
    normal:vec3<f32>,
    sun:vec3<f32>,
    m:u32,
    footprint:f32,
)->VoxelGiSun {
    let gi_dims=vec2<i32>(textureDimensions(gi_sky_tex));
    let pitch=gi_pitch(full_dims,gi_dims);
    let hp_base=px/pitch;
    let odd=vec2<f32>(px-hp_base*pitch)/f32(pitch);
    let sun_phase=odd*2.;
    let plane_tol=max(1.5,1.5*footprint);
    let dist_sq_tol=max(12.0,16.0*footprint*footprint);
    var sky_acc=vec3(0.0);
    var bounce_acc=vec3(0.0);
    var w_sum=0.0;
    var fb_sky=vec3(0.0);
    var fb_bounce=vec3(0.0);
    var fb_w=0.0;
    var sun_acc=0.0;
    var sun_w_sum=0.0;
    for(var oy=0;oy<2;oy++) {
        let wy=select(1.0-odd.y,odd.y,oy==1);
        let sy=mix(select(0.70,0.30,oy==1),0.50,sun_phase.y);
        for(var ox=0;ox<2;ox++) {
            let wx=select(1.0-odd.x,odd.x,ox==1);
            let sx=mix(select(0.70,0.30,ox==1),0.50,sun_phase.x);
            let bw=wx*wy;
            let sw=sx*sy;
            let hp_k=clamp(hp_base+vec2(ox,oy),vec2(0),gi_dims-vec2(1));
            let s_sky=textureLoad(gi_sky_tex,hp_k,0);
            if s_sky.w<0.5 {continue;}
            let s_bounce=textureLoad(gi_bounce_tex,hp_k,0);
            if u32(round(s_bounce.w))!=m {continue;}
            let has_sun=s_sky.w>=0.95;
            let s_sun=clamp(s_sky.w-1.0,0.0,1.0);
            let fp_k=min(hp_k*pitch,full_dims-vec2(1));
            if all(fp_k==px) {
                sky_acc+=s_sky.xyz*bw;
                bounce_acc+=s_bounce.xyz*bw;
                w_sum+=bw;
                fb_sky+=s_sky.xyz;
                fb_bounce+=s_bounce.xyz;
                fb_w+=1.0;
                if has_sun {
                    sun_acc+=s_sun*sw;
                    sun_w_sum+=sw;
                }
                continue;
            }
            let n_k=textureLoad(normals,fp_k,0).xyz*2.0-vec3(1.0);
            let ndot=dot(n_k,normal);
            if ndot<=0.90 {continue;}
            let d_k=textureLoad(depth,fp_k,0);
            if d_k<=0.0 {continue;}
            let uv_k=(vec2<f32>(fp_k)+vec2(0.5))/vec2<f32>(full_dims);
            let ndc_k=vec2(uv_k.x*2.0-1.0,1.0-uv_k.y*2.0);
            let op_k=p.world_from_clip*vec4(ndc_k,d_k,1.0);
            let delta_p=op_k.xyz/op_k.w-pos;
            let plane_err=abs(dot(delta_p,normal));
            let dsq=dot(delta_p,delta_p);
            if plane_err>plane_tol || dsq>dist_sq_tol {continue;}
            let qual=(ndot*ndot)*(1.0-0.5*plane_err/plane_tol);
            let w=bw*qual;
            sky_acc+=s_sky.xyz*w;
            bounce_acc+=s_bounce.xyz*w;
            w_sum+=w;
            fb_sky+=s_sky.xyz*qual;
            fb_bounce+=s_bounce.xyz*qual;
            fb_w+=qual;
            if has_sun {
                let sun_w=sw*qual;
                sun_acc+=s_sun*sun_w;
                sun_w_sum+=sun_w;
            }
        }
    }
    let out_sun=select(-1.0,sun_acc/max(sun_w_sum,1e-4),sun_w_sum>1e-4 && p.world_quality.x>0.5);
    if w_sum>1e-4 {
        let inv_w=1.0/w_sum;
        return VoxelGiSun(sky_acc*inv_w,bounce_acc*inv_w,out_sun);
    }
    if fb_w>1e-4 {
        let inv_fb=1.0/fb_w;
        return VoxelGiSun(fb_sky*inv_fb,fb_bounce*inv_fb,out_sun);
    }
    if m==0u {return VoxelGiSun(vec3(1.0),vec3(0.0),-1.0);}
    let gi=voxel_sky_and_bounce(pos,normal,sun,m);
    return VoxelGiSun(gi.sky_filter,gi.bounce,-1.0);
}

fn mesh_edge_sun(origin:vec3<f32>,sun:vec3<f32>)->f32 {
    for(var k=1u;k<=36u;k++) {
        let u=f32(k)*(1.0/36.0);
        let q=vec3<i32>(floor(origin+sun*(u*(46.0+194.0*u))));
        let m=sample_coarse_voxel(q);
        if m==0u || m==15u {continue;}
        if local_contains(vec3<f32>(q)) {
            if visible_material(q,m)==0u {continue;}
        }
        return 0.0;
    }
    return 1.0;
}

fn impact_light_weight(contribution:vec3<f32>)->f32 {
    let peak=max(contribution.x,max(contribution.y,contribution.z));
    return smoothstep(IMPACT_LIGHT_EPSILON,2.0*IMPACT_LIGHT_EPSILON,peak);
}

fn flash_mask(base:vec3<f32>)->f32 {
    return 1.0-smoothstep(1.12,2.25,max(base.r,max(base.g,base.b)));
}

fn armor_albedo(base:vec3<f32>,n:vec3<f32>)->vec3<f32> {
    let light=0.20+0.75*max(0.0,dot(n,safe_direction(p.sun.xyz)));
    return clamp(base/light,vec3(0.045),vec3(0.82));
}

fn armor_flash_response(base:vec3<f32>,n:vec3<f32>,v:vec3<f32>,l:vec3<f32>,radiance:vec3<f32>)->vec3<f32> {
    let nl=saturate(dot(n,l));
    let mask=flash_mask(base);
    if nl<=0.0 || mask<=0.001 {return vec3(0.0);}
    let h=safe_direction(l+v);
    let nh=saturate(dot(n,h));
    let nv=max(0.05,saturate(dot(n,v)));
    let vh=saturate(dot(v,h));
    let a2=0.02085136;
    let denom=1.0+nh*nh*(a2-1.0);
    let distribution=a2/(3.14159265*denom*denom);
    let fresnel=0.06+0.94*pow(1.0-vh,5.0);
    let visibility=0.5/(nl*sqrt(nv*nv*(1.0-a2)+a2)+nv*sqrt(nl*nl*(1.0-a2)+a2));
    let spec=min(3.2,distribution*visibility*fresnel);
    let diff=0.75*armor_albedo(base,n)*diffuse_scatter(n,v,l,0.38);
    return (diff+vec3(spec))*radiance*nl*mask;
}

fn battle_energy_light(mask_in:u32,pos:vec3<f32>,normal:vec3<f32>,base:vec3<f32>,view_dir:vec3<f32>,offset:f32)->vec3<f32> {
    let count=min(u32(p.energy_count.x),24u);
    var mask=mask_in&((1u<<count)-1u);
    var light=vec3(0.0);
    while mask!=0u {
        let i=firstTrailingBit(mask);
        mask&=mask-1u;
        let e=p.energy_sources[i];
        if e.energy.w<=0.0 && e.beam.w<=0.0 || e.weapon.x>4.5 {continue;}
        let centre=select(e.beam.xyz,e.energy.xyz,e.energy.w>0.0);
        let delta=centre-pos;let dist=max(length(delta),0.001);let direction=delta/dist;
        var strength=select(e.beam.w*e.beam.w,1.0,e.energy.w>0.0);
        if e.weapon.x>2.5 {strength=e.energy.w;}
        if e.weapon.x>3.5 {
            if dist>=30.0 {continue;}
            strength*=1.0-smoothstep(22.0,30.0,dist);
        }
        var tint=select(vec3(0.65,1.0,1.9),vec3(1.1,0.45,2.0),e.weapon.x>1.5);
        if e.weapon.x>2.5 {tint=select(vec3(1.8,0.95,0.32),e.control.xyz*1.8,e.control.w>0.5);}
        let flux=tint*strength/(60.0+dist*dist);
        let direct=armor_flash_response(base,normal,view_dir,direction,flux*220.0);
        let weight=impact_light_weight(direct);
        if weight>0.0 {
            let origin=pos+normal*select(offset,min(offset,0.12),e.weapon.x>3.5);
            let ray=centre-origin;
            let visible=trace_shadow_voxel(origin,safe_direction(ray),max(0.0,length(ray)-0.02),false);
            if visible {light+=direct*weight;}
        }
    }
    return light;
}

fn mesh_in_sun_cascade(pos:vec3<f32>,normal:vec3<f32>,sun:vec3<f32>)->bool {
    let a=p.world_from_clip*vec4(0.0,0.0,1.0,1.0);
    let b=p.world_from_clip*vec4(0.0,0.0,0.5,1.0);
    let forward=shadow_direction(b.xyz/b.w-a.xyz/a.w);
    let view_depth=dot(pos-p.camera.xyz,forward);
    for(var l=0u;l<min(mesh_lights.n_directional_lights,10u);l++) {
        let light=&mesh_lights.directional_lights[l];
        if ((*light).flags&1u)==0u || dot((*light).direction_to_light,sun)<0.999 {continue;}
        let count=min((*light).num_cascades,4u);
        for(var i=0u;i<count;i++) {
            if view_depth<(*light).cascades[i].far_bound {
                let cas=&(*light).cascades[i];
                let biased=pos+normal*((*light).shadow_normal_bias*(*cas).texel_size)
                    +(*light).direction_to_light*(*light).shadow_depth_bias;
                let clip=(*cas).clip_from_world*vec4(biased,1.0);
                if clip.w<=0.0 {return false;}
                let ndc=clip.xyz/clip.w;
                return all(ndc.xy>=vec2(-1.0)) && all(ndc.xy<=vec2(1.0)) && ndc.z>=0.0 && ndc.z<=1.0;
            }
        }
        return false;
    }
    return false;
}

fn shade_bed_mesh(
    tp:vec2<i32>,
    tp_depth:f32,
    tp_base:vec3<f32>,
    full_dims:vec2<i32>,
    rd:vec3<f32>,
    sun:vec3<f32>,
)->vec3<f32> {
    let dims_f=max(vec2<f32>(full_dims),vec2(1.0));
    let tp_uv=(vec2<f32>(tp)+vec2(0.5))/dims_f;
    let tp_ndc=vec2(tp_uv.x*2.0-1.0,1.0-tp_uv.y*2.0);
    let tp_op=p.world_from_clip*vec4(tp_ndc,max(tp_depth,0.00001),1.0);
    let tp_pos=tp_op.xyz/tp_op.w;
    let tp_normal=textureLoad(normals,tp,0).xyz*2.0-vec3(1.0);
    let dy=p.world_from_clip*vec4(tp_ndc+vec2(0.0,2.0/dims_f.y),max(tp_depth,0.00001),1.0);
    let gi=sample_voxel_gi(tp,full_dims,tp_pos,tp_normal,sun,0u,length(dy.xyz/dy.w-tp_pos));
    let mask=flash_mask(tp_base);
    let sky=dot(gi.sky_filter,vec3(1.0/3.0));
    var ambient=mix(1.0,mix(0.56,1.0,sky),0.85*mask);
    let facing=dot(tp_normal,sun);
    let terrain_cast_active=p.world_quality.z>0.5 && p.survey_grid.x>0.0 && p.distant.w>0.5 && sun.y>=0.08
        && mesh_in_sun_cascade(tp_pos,tp_normal,sun);
    if facing>0.05 && !terrain_cast_active {
        var sun_vis=gi.sun_vis;
        if sun_vis<0.0 || p.world_quality.x<0.5 {
            if p.survey_grid.x>0.0 && p.world_quality.x>0.5 {
                sun_vis=mesh_edge_sun(tp_pos+tp_normal*0.25,sun);
            } else {
                sun_vis=select(0.0,1.0,trace_ground_sun(tp_pos+tp_normal*0.25,sun,240.0).material==0u);
            }
        }
        if sun_vis<0.999 {
            let full_shadow=mix(1.0,0.48,mask*smoothstep(0.05,0.32,facing));
            ambient*=mix(full_shadow,1.0,sun_vis);
        }
    }
    let bounce=armor_albedo(tp_base,tp_normal)*gi.bounce*(1.15*mask);
    if !projected_light() {
        ambient*=mix(1.0,cloud_light(tp_pos),mask*saturate(facing*1.65));
    }
    var out_under=tp_base*ambient+bounce;
    if p.weapon.z>0.5 {
        let centre=select(p.beam.xyz,p.energy.xyz,p.energy.w>0.0);
        let delta=centre-tp_pos;let dist=length(delta);
        let pulse=select(p.beam.w*p.beam.w,1.0,p.energy.w>0.0);
        var tint=select(vec3(1.9,0.8,0.25),vec3(0.65,1.0,1.9),p.weapon.x>0.5);
        if p.weapon.x>1.5 {tint=vec3(1.1,0.45,2.0);}
        let direct=armor_flash_response(tp_base,tp_normal,-rd,safe_direction(delta),tint*pulse*220.0/(60.0+dist*dist));
        let weight=impact_light_weight(direct);
        if weight>0.0 && any(direct>vec3(LIGHT_EPSILON)) {
            let visible=dist<=0.25 || trace_shadow_voxel(tp_pos+tp_normal*0.15,safe_direction(delta),max(0.0,dist-0.25),false);
            if visible {out_under+=direct*weight;}
        }
    }
    if p.energy_count.x>0.0 {
        let tiles_x=(u32(full_dims.x)+15u)>>4u;
        let tile_idx=(u32(tp.x)>>4u)+tiles_x*(u32(tp.y)>>4u);
        var mesh_light_mask=0x00ffffffu;
        if tile_idx<arrayLength(&tile_lights) {
            mesh_light_mask=tile_lights[tile_idx].y;
        }
        if mesh_light_mask!=0u {
            out_under+=battle_energy_light(mesh_light_mask,tp_pos,tp_normal,tp_base,-rd,0.15);
        }
    }
    return out_under;
}

// View of the joint R8Uint attachment after both layers have been
// published. Terrain could read only layer zero while writing layer one.
@group(0) @binding(46) var bed_layers:texture_2d_array<u32>;

fn bed_material(px:vec2<i32>)->u32 {
    return textureLoad(bed_layers,px,0,0).x&15u;
}

struct WaterOut {
    @location(0) color:vec4<f32>,
    @builtin(frag_depth) depth:f32,
};

@fragment fn water_fragment(input:In)->WaterOut {
    if u32(p.look.y)!=0u {discard;}
    let px=vec2<i32>(input.position.xy);
    let water_d=water_front(px);
    var film=0u;
    if textureNumLayers(bed_layers)>1u {
        film=textureLoad(bed_layers,px,1,0).x;
    }
    if water_d<=0.0 && film==0u {discard;}
    let bed_depth=textureLoad(depth,px,0);
    let wet_pixel=water_d>bed_depth || (film!=0u && bed_depth>0.);
    if !wet_pixel {discard;}

    let full_dims=vec2<i32>(textureDimensions(depth));
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let far=p.world_from_clip*vec4(ndc,0.00001,1.0);
    let ro=near.xyz/near.w;
    let rd=safe_direction(far.xyz/far.w-ro);
    if water_d<=bed_depth {
        let surface=p.world_from_clip*vec4(ndc,bed_depth,1.);
        let at=surface.xyz/surface.w;
        let base=textureLoad(scene,px,0).rgb;
        // Thin films change only the weighted sky reflection. No refraction,
        // new water column, depth bias or second direct sun contribution.
        let result=film_reflection(base,at,rd,full_dims,film);
        return WaterOut(vec4(result,1.),bed_depth);
    }
    let water_op=p.world_from_clip*vec4(ndc,water_d,1.0);
    let world_pos=water_op.xyz/water_op.w;
    let world_normal=safe_direction(textureLoad(normals,px,0).xyz*2.0-vec3(1.0));
    let section_face=bed_depth>0. && dot(p.section.xyz,p.section.xyz)>0.5 &&
        abs(dot(world_pos,p.section.xyz)+p.section.w)<0.04 && dot(world_normal,-p.section.xyz)>0.98;
    if section_face {discard;}

    let sun=safe_direction(p.sun.xyz);
    let base=textureLoad(scene,px,0).rgb;
    var under=base;
    let m=bed_material(px);
    let bed_mesh=bed_depth>0.0 && (m==0u || m==15u);
    let bed_op=p.world_from_clip*vec4(ndc,max(bed_depth,0.00001),1.0);
    let bed_pos=bed_op.xyz/bed_op.w;
    if bed_mesh {
        under=shade_bed_mesh(px,bed_depth,base,full_dims,rd,sun);
    }

    let proj_w=vec3(p.clip_from_world[0].w,p.clip_from_world[1].w,p.clip_from_world[2].w);
    let is_ortho=dot(proj_w,proj_w)<0.25;
    let vertical_scale=length(vec3(p.clip_from_world[0].y,p.clip_from_world[1].y,p.clip_from_world[2].y));
    let water=liquid_light(input.uv,px,full_dims,world_pos,bed_pos,rd,sun,under,bed_mesh);
    let out_rgb=physical_aerial_haze(water,world_pos,ro,sun,p.sun.w,p.sky,vertical_scale,is_ortho);
    return WaterOut(vec4(out_rgb,1.0),water_d);
}
