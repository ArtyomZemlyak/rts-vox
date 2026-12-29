// Resolve the nearest real liquid boundary against immutable opaque depth.
// Scene HDR already includes contact AO of the *bed*. Only transmission
// carries that occlusion. Beer-Lambert volume absorption, bounded reverse-Z
// SSR with sky/cloud fallback, filtered solar glitter, and wet shoreline foam are
// composed here strictly on `wet_pixel` fragments (0.00 ms on dry pixels).

struct WaterSsrHit {
    rgb:vec3<f32>,
    weight:f32,
};

fn water_sky_reflection(refl:vec3<f32>,pw:vec3<f32>,sun:vec3<f32>,
        normal:vec3<f32>,roughness:f32)->vec3<f32> {
    // The filtered HDR dome contains the cloud bank. Leave the solar disk
    // to the finite GGX glitter below. The old sky is the cold-start path.
    let probe=reflected_probe(scene_sky,normal,refl,roughness);
    if probe.w>0. {return probe.rgb;}
    let time=p.world_quality.y;
    let modern=p.world_quality.z>0.5 && p.sky_sh[6].w>0.5;
    let up_t=saturate(refl.y);
    let hor_band=pow(1.0-up_t,3.0);
    let solar=surface_sun(scene_sky,pw,sun);
    var sh_dir=p.sky.rgb;
    var base_sky:vec3<f32>;
    if modern {
        sh_dir=surface_irradiance(scene_sky,refl,eval_sky_sh(refl));
        let h_rad=horizon_sky_radiance(refl,sun,p.sun.w);
        base_sky=mix(sh_dir*1.42,h_rad*0.92,hor_band);
    } else {
        let hor_col=p.sky.rgb*vec3(1.85,1.82,1.65)+p.key_rgb.rgb*0.06;
        base_sky=mix(p.sky.rgb*1.25,hor_col,pow(1.0-up_t,2.5));
    }
    let cos_sun=dot(refl,sun);
    let mie_broad=pow(saturate(cos_sun*0.5+0.5),4.0);
    let mie_halo=pow(max(0.0,cos_sun),16.0);
    let sun_vis_h=smoothstep(-0.04,0.14,sun.y);
    let mie_sun=clamp(solar*(1.0/3.0),vec3(0.08),vec3(1.25))*sun_vis_h;
    var sky_col=base_sky+mie_sun*(0.14*mie_broad+0.34*mie_halo);
    // Synchronized sunlit cloud-glow reflection on the y=1600 cloud deck
    // matching `cloud_light(pos)` in `gas_draw.wgsl`.
    if p.key_rgb.w>0.01 && refl.y>0.03 {
        let cloud_t=clamp((1600.0-pw.y)/max(refl.y,0.08),0.0,14000.0);
        let cloud_uv=pw.xz+refl.xz*cloud_t+vec2(11.0,4.0)*time;
        let c_lo=noise2_grad(cloud_uv*(1.0/900.0)).x;
        let c_hi=noise2_grad(cloud_uv*(1.0/2300.0)).x;
        let c_cov=mix(c_lo,c_hi,0.38);
        let c_mask=smoothstep(0.42,0.74,c_cov)*smoothstep(0.03,0.22,refl.y)*clamp(p.key_rgb.w*2.4,0.0,0.85);
        let cloud_lit=mix(sh_dir*1.12,mie_sun*1.35+sh_dir*0.72,0.35+0.65*mie_broad);
        sky_col=mix(sky_col,cloud_lit,c_mask*0.65);
    }
    if p.world_quality.z>1.5 && p.key_rgb.r>p.key_rgb.b {
        // Match the visible HDR cloudbank wherever a ray leaves the
        // screen. Retain the low-frequency sky for ripple roughness.
        let dome=range_sky(refl,sun,sky_col);
        // The art sky is graded for the visible background. Set the
        // reflected clouds on the irradiance scale and keep the direct
        // solar lobe exclusively in the GGX term below.
        let up_dir=vec3(0.,1.,0.);
        let up=surface_irradiance(scene_sky,up_dir,eval_sky_sh(up_dir));
        let diffuse=mix(up,sh_dir,.47);
        let reflected_dome=dome*diffuse;
        let exposure=1.+dot(reflected_dome,vec3(.27,.57,.16))*.88;
        let soft=mix(diffuse*.79,reflected_dome/exposure,.54);
        let angle_w=smoothstep(.04,.31,refl.y);
        sky_col=mix(sky_col,soft,angle_w);
    }
    return max(sky_col,vec3(0.0));
}

// For screen-space misses, test the reflected ray against the same
// columns as the far terrain. A ridge can hide the sky while the face
// of that ridge is outside the viewport or occluded in the depth buffer.
fn water_relief(pw:vec3<f32>,refl:vec3<f32>,dims:vec2<f32>,irrad:vec3<f32>)->WaterSsrHit {
    if p.distant.w<0.5 || refl.y>0.88 {
        return WaterSsrHit(vec3(0.),0.);
    }
    var solid=0.;
    var tint=vec3(0.);
    var blocker=pw;
    var travel=0.;
    let cell=max(1.,p.distant.z);
    for(var i=1u;i<=22u;i++) {
        let u=f32(i);
        let t=u*(5.+2.35*u);
        let pos=pw+refl*t;
        if any(pos<vec3(0.)) || any(pos>=p.distant_bounds.xyz) {break;}
        let q=min(vec2<u32>(pos.xz/cell),vec2<u32>(p.distant.xy)-vec2(1u));
        let span=distant_surface(q);
        let h=f32(span.x>>16u);
        if h<=pw.y+.6 || pos.y<f32(span.x&65535u) {continue;}
        // Integrate an angular cone rather than alternating sky / terrain
        // every time the surface normal crosses a single column edge.
        let blur=cell*.58+.027*t;
        let cover=smoothstep(-blur,blur,h-pos.y);
        if cover>solid {
            blocker=pos;
            travel=t;
            tint=ground_bounce_tint(span_material(span,h-.5));
            solid=cover;
        }
        if solid>.99 {break;}
    }
    if solid<=0. {return WaterSsrHit(vec3(0.),0.);}
    // The fallback colour is a diffuse estimate of the actual blocker.
    // Reuse a lit pixel only after comparing depths in world space.
    var reflected=tint*irrad*.36;
    let clip=p.clip_from_world*vec4(blocker,1.);
    if clip.w>0.001 {
        let ndc=clip.xyz/clip.w;
        let uv=ndc.xy*vec2(.5,-.5)+vec2(.5);
        if all(uv>vec2(0.)) && all(uv<vec2(1.)) {
            let pixel=vec2<i32>(uv*dims);
            let d=textureLoad(depth,pixel,0);
            if d>water_front(pixel) {
                let world=p.world_from_clip*vec4(ndc.xy,d,1.);
                let delta=length(world.xyz/max(abs(world.w),1e-6)-blocker);
                let width=2.*cell+travel*.13;
                let confidence=1.-smoothstep(width*.18,width,delta);
                let radiance=clamp(textureLoad(scene,pixel,0).rgb,vec3(0.),vec3(2.5));
                reflected=mix(reflected,radiance,confidence);
            }
        }
    }
    return WaterSsrHit(reflected,solid);
}

fn trace_water_ssr(
    pw:vec3<f32>,
    refl:vec3<f32>,
    rd:vec3<f32>,
    size:vec2<i32>,
    dims:vec2<f32>,
    roughness:f32,
)->WaterSsrHit {
    let cam_align=dot(refl,-rd);
    if cam_align>0.94 {
        return WaterSsrHit(vec3(0.0),0.0);
    }
    let max_px=max(size-vec2(1),vec2(0));
    // 28-step reverse-Z Hi-Z DDA spanning 0.15..150 m (1.5..1500 decimetres),
    // identical for orthographic and perspective cameras via projective screen UVZ.
    let start_dist=1.5;
    let max_dist=1500.0;
    let p0=pw+refl*start_dist;
    var end_dist=max_dist;
    let clip0=p.clip_from_world*vec4(p0,1.0);
    if clip0.w<=0.001 {
        return WaterSsrHit(vec3(0.0),0.0);
    }
    var clip1=p.clip_from_world*vec4(pw+refl*end_dist,1.0);
    let min_w=max(0.05,clip0.w*0.05);
    if clip1.w<min_w {
        let denom_w=clip0.w-clip1.w;
        if denom_w<=1e-6 {
            return WaterSsrHit(vec3(0.0),0.0);
        }
        let s_near=clamp((clip0.w-min_w)/denom_w,0.0,1.0);
        end_dist=mix(start_dist,max_dist,s_near);
        clip1=mix(clip0,clip1,s_near);
    }
    let ndc0=clip0.xyz/clip0.w;
    let ndc1=clip1.xyz/clip1.w;
    let uv0=ndc0.xy*vec2(0.5,-0.5)+vec2(0.5);
    let uv1=ndc1.xy*vec2(0.5,-0.5)+vec2(0.5);
    if any(uv0<vec2(0.0)) || any(uv0>vec2(1.0)) || ndc0.z<=0.0 || ndc0.z>=1.0 {
        return WaterSsrHit(vec3(0.0),0.0);
    }
    let duv=uv1-uv0;
    let dz=ndc1.z-ndc0.z;
    var s_end=1.0;
    if duv.x>1e-7 {s_end=min(s_end,(1.0-uv0.x)/duv.x);}
    else if duv.x<-1e-7 {s_end=min(s_end,-uv0.x/duv.x);}
    if duv.y>1e-7 {s_end=min(s_end,(1.0-uv0.y)/duv.y);}
    else if duv.y<-1e-7 {s_end=min(s_end,-uv0.y/duv.y);}
    if dz>1e-7 {s_end=min(s_end,(0.99999-ndc0.z)/dz);}
    else if dz<-1e-7 {s_end=min(s_end,(0.00001-ndc0.z)/dz);}
    let px_span=max(abs(duv.x)*dims.x,abs(duv.y)*dims.y);
    if s_end<=1e-5 || px_span<1.0 {
        return WaterSsrHit(vec3(0.0),0.0);
    }
    let inv_w0=1.0/clip0.w;
    let inv_w1=1.0/clip1.w;
    let s_per_px=1.0/max(px_span,1.0);
    let s_eps=max(1e-5,0.25*s_per_px);
    var s=min(1.35*s_per_px,s_end*0.5);
    let hiz_ok=textureDimensions(hiz_depth,0).x>1u;
    let max_hiz_mip=select(-1,clamp(i32(round(water_ssr.ssr_params.y)),0,5),hiz_ok);
    var mip=select(-1,0,max_hiz_mip>=0);

    var hit=false;
    var hit_dist=max_dist;
    var hit_world=p0;
    var best_px=vec2(0,0);
    var best_uv=uv0;

    for(var step=0u;step<28u;step++) {
        if s>=s_end {break;}
        let cur_uv=uv0+duv*s;
        let cur_z=ndc0.z+dz*s;
        var grid_i=size;
        var grid_f=dims;
        if mip>=0 {
            grid_i=vec2<i32>(textureDimensions(hiz_depth,mip));
            grid_f=max(vec2<f32>(grid_i),vec2(1.0));
        }
        let cell=clamp(vec2<i32>(floor(cur_uv*grid_f)),vec2(0),grid_i-vec2(1));
        let edge_x=(f32(cell.x)+select(0.0,1.0,duv.x>=0.0))/grid_f.x;
        let edge_y=(f32(cell.y)+select(0.0,1.0,duv.y>=0.0))/grid_f.y;
        let sx=select(1e9,(edge_x-uv0.x)/duv.x,abs(duv.x)>1e-7);
        let sy=select(1e9,(edge_y-uv0.y)/duv.y,abs(duv.y)>1e-7);
        let seg_end=min(max(min(sx,sy),s),s_end);
        let s_advance=seg_end+s_eps;
        let next_z=ndc0.z+dz*seg_end;
        let ray_z_far=min(cur_z,next_z);
        let ray_z_near=max(cur_z,next_z);

        if mip>=0 {
            let hiz_z=textureLoad(hiz_depth,cell,mip).r;
            if hiz_z<=0.0 || ray_z_far>hiz_z {
                s=s_advance;
                mip=min(mip+1,max_hiz_mip);
            } else {
                mip-=1;
            }
        } else {
            let scene_z=textureLoad(depth,cell,0);
            if scene_z>0.0 && ray_z_far<=scene_z && scene_z>=water_front(cell) {
                let cross_s=select(0.5*(s+seg_end),clamp((scene_z-ndc0.z)/dz,s,seg_end),abs(dz)>1e-7);
                let hit_uv=clamp(uv0+duv*cross_s,vec2(0.0),vec2(1.0));
                let inv_w=mix(inv_w0,inv_w1,cross_s);
                let u_world=clamp((cross_s*inv_w1)/max(inv_w,1e-7),0.0,1.0);
                let ray_dist=mix(start_dist,end_dist,u_world);
                let ray_pos=pw+refl*ray_dist;
                let hit_ndc=vec2(hit_uv.x*2.0-1.0,1.0-hit_uv.y*2.0);
                let hw=p.world_from_clip*vec4(hit_ndc,scene_z,1.0);
                let hpos=hw.xyz/max(abs(hw.w),1e-6);
                let thick=clamp(5.5+ray_dist*0.11,5.5,165.0);
                if length(ray_pos-hpos)<=thick && hpos.y>=pw.y-1.5 {
                    hit=true;
                    hit_dist=ray_dist;
                    hit_world=hpos;
                    best_px=cell;
                    best_uv=hit_uv;
                    break;
                }
                if scene_z>ray_z_near {
                    // Foreground occluder strictly closer than the ray segment: skip past cleanly.
                    s=max(s_advance,s+3.5*s_per_px);
                    mip=select(-1,0,max_hiz_mip>=0);
                    continue;
                }
            }
            s=s_advance;
            mip=select(-1,0,max_hiz_mip>=0);
        }
    }
    if !hit {
        return WaterSsrHit(vec3(0.0),0.0);
    }

    // Current-frame depth-aware 2x2 bilinear sample from `scene` (`ViewTarget::main_texture_other_view`),
    // serving as the disocclusion fallback whenever `prev_hdr_color` is invalid or off-screen.
    let fpos=clamp(best_uv,vec2(0.0),vec2(1.0))*dims-vec2(0.5);
    let p0_i=clamp(vec2<i32>(floor(fpos)),vec2(0),max_px);
    let p1_i=min(p0_i+vec2(1,1),max_px);
    let frac=clamp(fpos-vec2<f32>(p0_i),vec2(0.0),vec2(1.0));
    let tap_pts=array<vec2<i32>,4>(p0_i,vec2(p1_i.x,p0_i.y),vec2(p0_i.x,p1_i.y),p1_i);
    let tap_w=array<f32,4>(
        (1.0-frac.x)*(1.0-frac.y),
        frac.x*(1.0-frac.y),
        (1.0-frac.x)*frac.y,
        frac.x*frac.y,
    );
    let ref_z=textureLoad(depth,best_px,0);
    let z_tol=max(ref_z*0.18,0.002);
    var col_acc=vec3(0.0);
    var w_acc=0.0;
    for(var k=0u;k<4u;k++) {
        let tp=tap_pts[k];
        let tz=textureLoad(depth,tp,0);
        if tz>0.0 && tz>=water_front(tp) && abs(tz-ref_z)<=z_tol {
            let c=clamp(textureLoad(scene,tp,0).rgb,vec3(0.0),vec3(8.0));
            col_acc+=c*tap_w[k];
            w_acc+=tap_w[k];
        }
    }
    let fallback_c=clamp(textureLoad(scene,best_px,0).rgb,vec3(0.0),vec3(8.0));
    let curr_rgb=select(fallback_c,col_acc/max(w_acc,1e-4),w_acc>1e-4);

    // Reproject hit into previous-frame post-composite HDR (`prev_hdr_color` mips 0..3)
    // so explosions, smoke plumes, tracers, hills, and trees reflect up to 150 m with
    // roughness-matched cone pre-filtering, falling back to `curr_rgb` on disocclusion.
    var refl_rgb=curr_rgb;
    if water_ssr.ssr_params.x>0.5 && textureDimensions(prev_hdr_color,0).x>1u {
        let prev_clip=water_ssr.prev_clip_from_world*vec4(hit_world,1.0);
        if prev_clip.w>0.001 {
            let prev_ndc=prev_clip.xyz/prev_clip.w;
            let prev_uv=prev_ndc.xy*vec2(0.5,-0.5)+vec2(0.5);
            if all(prev_uv>=vec2(0.004)) && all(prev_uv<=vec2(0.996))
                && prev_ndc.z>0.0 && prev_ndc.z<1.0 {
                let prev_border=min(min(prev_uv.x,1.0-prev_uv.x),min(prev_uv.y,1.0-prev_uv.y));
                let prev_in_screen=smoothstep(0.0,0.04,prev_border);
                let motion_uv=length(prev_uv-best_uv);
                let pan_trust=1.0-smoothstep(0.12,0.28,motion_uv);
                let max_hdr_mip=clamp(water_ssr.ssr_params.z,0.0,3.0);
                let cone_mip=clamp(roughness*4.5+smoothstep(180.0,1400.0,hit_dist)*1.15,0.0,max_hdr_mip);
                let prev_rgb=clamp(textureSampleLevel(prev_hdr_color,sky_filter,prev_uv,cone_mip).rgb,vec3(0.0),vec3(12.0));
                let prev_luma=dot(prev_rgb,vec3(0.2126,0.7152,0.0722));
                let curr_luma=dot(curr_rgb,vec3(0.2126,0.7152,0.0722));
                let luma_hi=max(curr_luma,0.08);
                let luma_ratio=prev_luma/luma_hi;
                // Validate history on disocclusion: reject dark stale ghosts and mismatched
                // non-HDR colors while preserving bright post-composite HDR explosions/plumes.
                let color_diff=length(prev_rgb-curr_rgb)/(luma_hi+0.25);
                let is_hdr_vfx=smoothstep(0.95,2.2,prev_luma);
                let consistency=mix(1.0-smoothstep(0.65,1.85,color_diff),1.0,is_hdr_vfx*0.65);
                let dark_ghost=smoothstep(0.25,0.65,luma_ratio);
                let clamped_prev=clamp(prev_rgb,curr_rgb*0.35,max(curr_rgb*3.0+vec3(0.35),prev_rgb*is_hdr_vfx));
                let valid_history=select(consistency*dark_ghost,0.0,prev_luma<1e-4 && curr_luma>0.05);
                let prev_w=clamp(prev_in_screen*pan_trust*valid_history,0.0,1.0);
                refl_rgb=mix(curr_rgb,clamped_prev,prev_w);
            }
        }
    }

    let border=min(min(best_uv.x,1.0-best_uv.x),min(best_uv.y*0.85,1.0-best_uv.y));
    let edge_fade=smoothstep(0.0,0.085,border);
    let dist_fade=1.0-smoothstep(1050.0,1500.0,hit_dist);
    let cam_fade=1.0-smoothstep(0.55,0.92,cam_align);
    return WaterSsrHit(refl_rgb,clamp(edge_fade*dist_fade*cam_fade,0.0,1.0));
}

// Sediment stays anchored as ripples move across the shore.
fn bank_deposit(xz:vec2<f32>)->f32 {
    return smoothstep(0.24,0.76,noise2_grad(xz*0.063+vec2(4.3,1.7)).x);
}

// RGB extinction in inverse metres, A is the mineral scattering mix.
// Older six-layer packs and maps without authoring use clear water.
fn water_medium(xz:vec2<f32>)->vec4<f32> {
    if p.survey_grid.x<=0. || textureNumLayers(range_ground_tex)<7u {
        return vec4(1.40,.55,.42,0.);
    }
    let inset=.5/vec2<f32>(textureDimensions(range_ground_tex,0));
    let uv=clamp(xz*p.survey_grid.xy,inset,vec2(1.)-inset);
    return textureSampleLevel(range_ground_tex,vfx_sampler,uv,6,0.)*vec4(8.,8.,8.,1.);
}

// Waves have finite extent. Two independent quadrature amplitudes are
// advected at group velocity (half the deep-water phase velocity).
// Differentiate the envelope too, so no regular cross-hatch survives
// where the wave trains overlap. All coordinates are in world dm.
struct LakeFacets {
    slope:vec2<f32>,
    // Covariance of the unresolved slopes, in world x,z order (xx,zz,xz).
    cov:vec3<f32>,
};

fn wind_packet(pos:vec2<f32>,dx:vec2<f32>,dy:vec2<f32>,k:vec2<f32>,
               rms:f32,phase:f32,seed:vec2<f32>)->LakeFacets {
    let ax=dot(dx,k);
    let ay=dot(dy,k);
    let span2=ax*ax+ay*ay;
    let keep=(1.-smoothstep(1.7,9.87,span2))/(1.+span2/24.);
    let heading=k*inverseSqrt(dot(k,k));
    let side=vec2(-heading.y,heading.x);
    // Keep the variance along the actual packet. The moving envelope
    // contributes a small transverse component. Trace is independent of yaw.
    let spread=rms*rms*(1.-keep*keep);
    let cov=spread*(vec3(.08,.08,0.)+.84*heading.xyx*heading.xyy);
    if keep<=.001 {return LakeFacets(vec2(0.),cov);}
    let u=dot(pos,k);
    let v=dot(pos,vec2(-k.y,k.x));
    let uv=vec2((u-.5*phase)*.137,v*.238)+seed;
    let a=noise2_grad(uv);
    let b=noise2_grad(uv+vec2(57.16,86.51));
    let s=sin(u-phase);
    let c=cos(u-phase);
    let amp=(a.x-.5)*c-(b.x-.5)*s;
    let du=.137*(s*a.y+c*b.y);
    let dv=.238*(s*a.z+c*b.z);
    let slope=(heading*(amp+du)+side*dv)*(rms*keep*4.);
    return LakeFacets(slope,cov);
}

fn lake_facets(pos:vec2<f32>,dx:vec2<f32>,dy:vec2<f32>,time:f32)->LakeFacets {
    // Rad/dm, omega = sqrt(98.1 |k|). Transfer unresolved slope energy
    // to the specular distribution using the two projected pixel axes.
    let a=wind_packet(pos,dx,dy,vec2(.49,.314),.061,7.56*time,vec2(2.4,11.9));
    let b=wind_packet(pos,dx,dy,vec2(.286,.864),.044,9.45*time,vec2(16.1,42.57));
    let c=wind_packet(pos,dx,dy,vec2(1.27,-.23),.048,11.25*time,vec2(51.5,36.1));
    let d=wind_packet(pos,dx,dy,vec2(.92,1.35),.032,12.66*time,vec2(5.5,89.));
    return LakeFacets(a.slope+b.slope+c.slope+d.slope,a.cov+b.cov+c.cov+d.cov);
}

// Gaussian slope BRDF (Bruneton, Neyret & Holzschuch 2010). In an
// orthographic camera an entire flat lake sees the same half vector.
// Preserve separate principal axes even when crests are narrower than
// a pixel. The minimum variance represents sun disc and micro-ripples.
fn capillary_density(n:vec3<f32>,h:vec3<f32>,nh:f32,cov:vec3<f32>)->vec2<f32> {
    // Rotate n to +Y along the short arc, retaining the world x,z basis.
    let tangent=h.xz-n.xz*((h.y+nh)/(1.+n.y));
    let slope=tangent/nh;
    let v=cov+vec3(.000062,.000062,0.);
    let det=max(v.x*v.y-v.z*v.z,3.84e-9);
    let e=dot(v.yxz,vec3(slope*slope,-2.*slope.x*slope.y))/det;
    let area=sqrt(det);
    let nh2=nh*nh;
    let density=exp(-.5*max(e,0.))/(6.2831853*area*nh2*nh2);
    return vec2(density,area);
}

// Local shallow water consumes the same sky, shadow, BRDF and absorption
// as a quiet lake. Optional solver data occupies two bounded pages at the
// end of ground_detail. Old fixtures without the tail read as still water.
// A finite flash is broader near the source. The surface, froth and water
// column receive the same pulse. All three are in linear scene units.
fn wet_pulse_lobe(n:vec3<f32>,v:vec3<f32>,l:vec3<f32>,rough:f32,solid_angle:f32,
                  foam:f32,silt:f32)->vec3<f32> {
    let nl=clamp(dot(n,l),0.,1.);
    let nv=clamp(dot(n,v),.012,1.);
    if nl<=0. || dot(n,v)<=0. {return vec3(0.);}
    let bisector=l+v;
    let h=bisector*inverseSqrt(max(1.e-6,dot(bisector,bisector)));
    let nh=clamp(dot(n,h),0.,1.);
    let vh=clamp(dot(v,h),0.,1.);
    let fresnel=.0204+.9796*pow(1.-vh,5.);
    let a=rough*rough;
    let a2=clamp(a*a+.25*solid_angle,.0016,.58);
    let denom=1.-nh*nh*(1.-a2);
    let d=a2/(denom*denom);
    let vis=.5/(nl*sqrt(nv*nv*(1.-a2)+a2)+nv*sqrt(nl*nl*(1.-a2)+a2));
    let spec=d*fresnel*vis;
    let scatter=mix(vec3(.011,.032,.030),vec3(.041,.038,.022),silt);
    let clear=vec3(spec/(1.+spec*.80))+scatter*(1.-fresnel);
    return nl*mix(clear,vec3(.66,.68,.69),foam);
}
fn wet_flashes(pos:vec3<f32>,n:vec3<f32>,v:vec3<f32>,rough:f32,foam:f32,silt:f32)->vec3<f32> {
    var light=vec3(0.);
    let count=min(gas_regions.count.x,8u);
    for(var i=0u;i<count;i++){
        let reg=gas_regions.regions[i];
        if reg.control.z<.001 || reg.weapon.x< -0.5 {continue;}
        let power=min(reg.source.w/32.,1.);
        let age=reg.control.y/60.;
        let gain=reg.control.z*select(1.,power*power,reg.charge.w>=.5)*
            exp(-age*select(1.15,4.,reg.weapon.x>.5));
        let radius=clamp(.28*reg.source.w,3.,16.);
        let delta=reg.source.xyz-pos;
        // Treat the emitting gas as a finite cap. A submerged impact fades
        // as its last luminous cap disappears below the surface.
        let cap=smoothstep(-radius,radius*.45,delta.y);
        let ray=delta+vec3(0.,radius*.62,0.);
        let r2=dot(ray,ray);
        if cap<=0. || ray.y<=0. || r2>90000. || gain*cap<.0005 {continue;}
        let dist=sqrt(max(r2,1.e-5));
        let l=ray/dist;
        var tint=select(vec3(5.,.75,.065),vec3(1.2,1.65,2.7),reg.weapon.x>.5);
        if reg.weapon.x>1.5 {tint=vec3(1.1,.55,2.1);}
        let flux=tint*(gain*cap*select(950.,400.,reg.weapon.x>1.5)/(110.+r2));
        let angle2=radius*radius/(radius*radius+r2);
        let lit=flux*wet_pulse_lobe(n,v,l,rough,angle2,foam,silt);
        let w=impact_light_weight(lit)*(1.-smoothstep(22500.,90000.,r2));
        if w>0. && (dist<=.6 || trace_shadow_voxel(pos+n*.25,l,dist-.55,true)) {
            light+=lit*w;
        }
    }
    return light;
}

const WAKE_STRIDE:u32=65540u;

fn wake_sample(base:u32,xz:vec2<f32>)->mat2x4<f32> {
    if ground_detail[base]!=0x57414b45u {return mat2x4<f32>();}
    let origin=vec2<f32>(vec2<i32>(bitcast<i32>(ground_detail[base+1u]),bitcast<i32>(ground_detail[base+2u])));
    let pitch=bitcast<f32>(ground_detail[base+3u]);
    if pitch!=5. && pitch!=20. {return mat2x4<f32>();}
    let p_cell=xz/pitch-origin-vec2(.5);
    let edge=min(min(p_cell.x,p_cell.y),255.-max(p_cell.x,p_cell.y));
    if edge<=0. {return mat2x4<f32>();}
    let ij=vec2<u32>(floor(p_cell));
    let at=base+4u+ij.y*256u+ij.x;
    let f=fract(p_cell);
    let a=mix(unpack4x8snorm(ground_detail[at]),unpack4x8snorm(ground_detail[at+1u]),f.x);
    let b=mix(unpack4x8snorm(ground_detail[at+256u]),unpack4x8snorm(ground_detail[at+257u]),f.x);
    return mat2x4<f32>(mix(a,b,f.y),vec4(smoothstep(0.,14.,edge),0.,0.,0.));
}

fn wake_surface(xz:vec2<f32>,footprint:f32)->vec4<f32>{
    let count=arrayLength(&ground_detail);
    if count<2u*WAKE_STRIDE {return vec4(0.);}
    let start=count-2u*WAKE_STRIDE;
    let a=wake_sample(start,xz);
    // For a grazing view of the far ring, one pixel can cover several
    // near cells. Cross-fade at the pitch of each ring so broad swell and
    // caustics survive the near-field low pass.
    let fine=a[1].x*(1.-smoothstep(3.5,12.,footprint));
    var raw=a[0];
    if fine<1. {
        let b=wake_sample(start+WAKE_STRIDE,xz);
        raw=mix(b[0]*b[1].x,a[0],fine);
    }
    let far=1.-smoothstep(14.,48.,footprint);
    return raw*vec4(.5*far,.5*far,1.-smoothstep(19.,54.,footprint),far);
}

// The footprint, wind and waves share one calibrated perceptual scale.
// E[|coherent + capillary|²] = |coherent|² + E[|capillary|²] for the
// zero-mean band. Sample its energy after anisotropic mip filtering.
fn water_slope_roughness(footprint:f32, slope2:f32)->f32 {
    return sqrt(clamp(0.062*0.062+clamp(footprint*0.024,0.0,0.28)+0.32*slope2,0.004,0.45));
}

// Called only by the hardware object query. A single ray cannot integrate
// a field of capillary normals. Retain swell, wind and wakes at every
// roughness, including the confidence rolloff. Side faces use their own
// normals. SSR, refraction and the solar highlight still use all bands.
fn water_mesh_lobe(rd:vec3<f32>,refl:vec3<f32>,rough:f32,horizontal:bool,
                   wave:vec2<f32>,fine:vec2<f32>,water_fp:f32)->vec4<f32> {
    if !horizontal {return vec4(refl,rough);}
    let mean_wave=wave-fine;
    let reflected=reflect(rd,safe_direction(vec3(mean_wave.x,1.,mean_wave.y)));
    let dir=safe_direction(vec3(reflected.x,max(reflected.y,.02),reflected.z));
    let width=water_slope_roughness(water_fp,dot(mean_wave,mean_wave)+dot(fine,fine));
    return vec4(dir,width);
}

fn liquid_light(uv:vec2<f32>,px:vec2<i32>,size:vec2<i32>,pw:vec3<f32>,bed:vec3<f32>,
                rd:vec3<f32>,sun:vec3<f32>,under:vec3<f32>,bed_mesh:bool)->vec3<f32> {
    let time=p.world_quality.y;
    let dims=max(vec2<f32>(size),vec2(1.0));
    let max_px=max(size-vec2(1),vec2(0));
    // Exact analytical XZ screen gradients on the water plane (uniform-flow-safe
    // for Naga inside `if wet_pixel`, with full 16x anisotropic mip selection).
    let ndc_w=vec2(uv.x*2.0-1.0,1.0-uv.y*2.0);
    let wf_cur=max(water_front(px),0.00001);
    let near_w=p.world_from_clip*vec4(ndc_w,1.0,1.0);
    let op_w=p.world_from_clip*vec4(ndc_w,wf_cur,1.0);
    let op_w_dy=p.world_from_clip*vec4(ndc_w+vec2(0.0,2.0/dims.y),wf_cur,1.0);
    let water_gi_fp=max(0.02,length(op_w_dy.xyz/max(abs(op_w_dy.w),1e-6)-pw));
    let w_derivs=world_plane_derivs(near_w,op_w,pw,vec3(0.0,1.0,0.0),size,water_gi_fp);
    let wx_dx=w_derivs.dpos_dx.xz;
    let wx_dy=w_derivs.dpos_dy.xz;
    let water_fp=max(length(wx_dx),length(wx_dy));

    // Optical path depth along view ray & vertical column depth (10 voxels = 1.0 m).
    let water_depth=min(max(length(pw-bed),0.0),120.0);
    let col_depth=min(max(pw.y-bed.y,0.0),120.0);

    var base_n=vec3(0.0,select(-1.0,1.0,rd.y<=0.0),0.0);
    let px_r=min(px+vec2(1,0),max_px);
    let px_d=min(px+vec2(0,1),max_px);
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
    let horiz_top=above && base_n.y>0.5;
    // Feather shoreline contact (< 1.8 voxels = 18 cm) smoothly into wet darkened bank.
    let shore_feather=select(1.0,smoothstep(0.06,1.85,col_depth),horiz_top);
    let wave_damp=select(1.0,smoothstep(0.15,2.6,col_depth),horiz_top);

    let a=noise2_grad(pw.xz*0.19+vec2(time*0.53,time*0.19));
    let b=noise2_grad(pw.xz*0.48-vec2(time*0.22,time*0.74));
    var swell=vec2(0.0);
    var crest=0.0;
    var breaking=0.0;
    let windows=wave_count();
    for(var i=0u;i<8u;i++) {
        let pulse=p.ripples[i];
        if pulse.w<=0.0 {break;}
        let life_fade=1.0-smoothstep(2.35,3.20,pulse.z);
        if life_fade<=0.001 {continue;}
        if i<windows {
            // Block analytic transmission across dry cells. The local flux
            // solver can return energy from a shore or turn around a point.
            let surface=wave_sample(i,pw,false);
            let resolved=life_fade*(1.0-smoothstep(1.0,4.0,water_fp));
            let tilt=length(surface.xy);
            let broken=surface.z*0.68+min(0.52,tilt*1.35);
            // Small capillary ridges riding the pressure front. Their
            // envelope cannot cross a dry gap even at a narrow inlet.
            let rough=a.yz*0.058+b.yz*0.039;
            swell+=(surface.xy*1.24+rough*broken)*resolved;
            breaking+=broken*life_fade;
            continue;
        }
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
    let wn1=textureSampleGrad(water_norm_foam_tex,vfx_sampler,pw.xz*0.075+vec2(time*0.032,time*0.017),wx_dx*0.075,wx_dy*0.075).xy*2.0-vec2(1.0);
    let wn2=textureSampleGrad(water_norm_foam_tex,vfx_sampler,pw.xz*0.135-vec2(time*0.021,time*0.039),wx_dx*0.135,wx_dy*0.135).xy*2.0-vec2(1.0);
    let ripple_fade_a=octave_fade(0.19,water_fp);
    let ripple_fade_b=octave_fade(0.48,water_fp);
    let cap_wave=(wn1*0.62+wn2*0.48)*0.105;
    let ambient_wave=a.yz*(0.038*ripple_fade_a)
        +b.yz*(0.020*ripple_fade_b)
        +cap_wave
        +vec2(0.018,0.010)*(sin(dot(pw.xz,vec2(0.48,0.22))+time*2.7)*ripple_fade_b);
    var wind=LakeFacets(vec2(0.),vec3(0.));
    let detailed=horiz_top && p.world_quality.z>1.5 && p.survey_grid.x>0.;
    if detailed {
        wind=lake_facets(pw.xz,wx_dx,wx_dy,time);
    }
    let gain=.28+.72*wave_damp;
    var wake=vec4(0.);
    if horiz_top {wake=wake_surface(pw.xz,water_fp);}
    let base_wave=clamp(swell+wake.xy*wave_damp,vec2(-0.45),vec2(0.45))+ambient_wave*gain;
    // The sky and scene are filtered over a broad reflection cone.
    // The narrow sun resolves the capillary normals within that cone.
    let wave=base_wave+wind.slope*(.22*gain);

    var n=safe_direction(vec3(wave.x,1.0,wave.y))*select(-1.0,1.0,base_n.y>=0.0);
    if abs(base_n.y)<0.5 {
        let vwave=noise2_grad(vec2(dot(pw.xz,vec2(0.7,0.7)),pw.y*0.55+time*3.4)).yz*0.08;
        n=safe_direction(base_n+vec3(vwave.x,vwave.y*0.35,vwave.x));
    }
    let outgoing=reflect(rd,n);
    let refl=safe_direction(vec3(outgoing.x,max(outgoing.y,0.02),outgoing.z));
    let transmitted=refract(rd,n,select(1.333,1.0/1.333,above));
    let has_refract=dot(transmitted,transmitted)>0.001;
    let cos_i=clamp(dot(n,-rd),0.0,1.0);
    // Fresnel reflectance for unpolarised light at an air-water boundary.
    let eta=select(1.333,1./1.333,above);
    let cos_t=abs(dot(n,transmitted));
    let r_s=(eta*cos_i-cos_t)/max(eta*cos_i+cos_t,1.e-5);
    let r_p=(cos_i-eta*cos_t)/max(cos_i+eta*cos_t,1.e-5);
    let f=select(1.,.5*(r_s*r_s+r_p*r_p),has_refract);

    // Beer-Lambert extinction acts along the refracted path. The world's
    // unit is one decimetre, one tenth of the unit in the survey.
    let medium=water_medium(pw.xz);
    let sigma_rgb=medium.rgb*.10;
    // The ray bends at the surface. Grazing views see down into the
    // column rather than through an arbitrarily long wedge of water.
    let distance_in_water=select(water_depth,min(water_depth,col_depth/max(.10,abs(transmitted.y))),horiz_top);
    let absorption=exp(-sigma_rgb*distance_in_water);

    // Bounded depth-guarded refraction tap (dampened smoothly at shallow shoreline).
    let refr_dist=min(water_depth,min(60.0,col_depth/max(0.20,abs(transmitted.y))));
    let refr_clip=p.clip_from_world*vec4(pw+transmitted*(refr_dist*shore_feather),1.0);
    var floor_rgb=under;
    if refr_clip.w>0.001 {
        let projected=clamp((refr_clip.xy/refr_clip.w)*vec2(0.5,-0.5)+vec2(0.5),vec2(0.0),vec2(1.0));
        let shift=(projected-uv)*dims;
        let offset=shift*min(1.0,(dims.y/200.0)/max(0.0001,length(shift)))*shore_feather;
        let tap=clamp(px+vec2<i32>(round(offset)),vec2(0),max_px);
        if any(tap!=px) {
            let tap_d=textureLoad(depth,tap,0);
            if tap_d>0.0 && water_front(tap)>tap_d {
                let tap_raw=textureLoad(scene,tap,0).rgb;
                let tap_m=bed_material(tap);
                if tap_m==0u || tap_m==15u {
                    floor_rgb=shade_bed_mesh(tap,tap_d,tap_raw,size,rd,sun);
                } else {
                    floor_rgb=tap_raw;
                }
            }
        }
    }

    // Actual incident sky + sun irradiance (never artificially over-brightened).
    // The survey stores horizons on the *bed*, which can be several metres
    // below the water. Use a single live test from the surface for the sun,
    // reflected highlight, suspended sediment and foam. The bottom is already lit.
    let v_w=-rd;
    let glint_gain=.72+.28*wave_damp;
    let facets=base_wave+wind.slope*glint_gain;
    let glint_n=select(n,safe_direction(vec3(facets.x,1.,facets.y)),detailed);
    let nl_w=saturate(dot(glint_n,sun));
    let nv_w=max(0.04,saturate(dot(glint_n,v_w)));
    let h_w=safe_direction(sun+v_w);
    let nh_w=saturate(dot(glint_n,h_w));
    let calm=p.survey_grid.x>0.;
    let specular=nl_w>0. && nh_w>.55;
    let daylight=above && p.sun.w>0. && sun.y>0.;
    var direct=1.;
    let wake_weight=smoothstep(.012,.09,max(wake.z,length(wake.xy)));
    let lit_wake=wake_weight>0.;
    if daylight && (calm || specular || lit_wake) {
        direct=mesh_sun_visibility(pw,vec3(0.,1.,0.));
        if direct>0. && !trace_shadow_voxel(pw+base_n*.22,sun,240.,true) {direct=0.;}
    }
    let incident=cloud_light(pw);
    let cloud_vis=incident*mix(1.,direct,select(wake_weight,1.,calm));
    let up_sky=vec3(0.0,1.0,0.0);
    let sky_fb=select(p.sky.rgb,eval_sky_sh(up_sky),p.world_quality.z>0.5 && p.sky_sh[6].w>0.5);
    let sky_irr=surface_irradiance(scene_sky,up_sky,sky_fb);
    let solar=surface_sun(scene_sky,pw,sun);
    let sun_irr=solar*(max(0.0,sun.y)*cloud_vis);
    let volume_irradiance=sky_irr*0.65+sun_irr*0.20;

    // Angstrom wet darkening of submerged gravel/sand bed + subtle shallow sunlight caustics.
    let wet_darken=mix(vec3(0.58,0.60,0.62),vec3(0.46,0.50,0.54),smoothstep(0.0,5.0,col_depth));
    let caustic_env=smoothstep(0.8,3.2,col_depth)*(1.0-smoothstep(10.0,22.0,col_depth))*smoothstep(0.04,0.22,sun.y)*cloud_vis;
    var caustic_mul=vec3(1.0);
    if above && caustic_env>0.005 {
        let cuv=bed.xz+sun.xz*(col_depth/max(sun.y,0.25));
        let c1=sin(dot(cuv,vec2(0.62,0.39))+time*1.85+a.x*3.1);
        let c2=sin(dot(cuv,vec2(-0.44,0.71))-time*1.45+b.x*2.9);
        let c_ridge=pow(saturate(1.0-abs(c1+c2)*0.5),3.0);
        let caustic_sun=clamp(solar*0.42,vec3(0.0),vec3(1.25));
        caustic_mul+=caustic_sun*(caustic_env*(0.16*c_ridge*ripple_fade_a+.11*wake.w));
    }
    var sediment=0.0;
    if horiz_top && col_depth<7.0 {
        sediment=bank_deposit(pw.xz)*(1.0-smoothstep(1.2,7.0,col_depth));
    }
    let mud_film=select(vec3(1.),mix(vec3(1.),vec3(.42,.39,.29),
        (1.-smoothstep(.3,3.8,col_depth))*(.77+.23*sediment)),p.survey_grid.x>0.);
    let floor_wet=floor_rgb*wet_darken*caustic_mul*mud_film*(vec3(1.0)+vec3(0.18,0.10,0.025)*sediment);

    // Mid-depth (0.5-2.0 m) dark olive-teal volume scatter -> deep basin (2.5+ m) dark slate-navy.
    let deep_t=smoothstep(8.0,28.0,col_depth);
    let scatter_albedo=mix(vec3(0.018,0.044,0.040),vec3(0.005,0.014,0.024),deep_t);
    let silt=mix(vec3(.016,.043,.039),vec3(.045,.044,.020),sediment);
    let lagoon=mix(silt,vec3(0.009,0.069,0.125),smoothstep(0.85,6.8,col_depth));
    let water_scatter=mix(scatter_albedo,lagoon,medium.a)*volume_irradiance;
    let body=mix(water_scatter,floor_wet,absorption);

    // 28-step 150 m reverse-Z Hi-Z SSR blended cleanly into sky + horizon + cloud-glow fallback.
    let water_rough=water_slope_roughness(water_fp,dot(wave,wave));
    let sky_refl=water_sky_reflection(refl,pw,sun,n,water_rough);
    var env_refl=sky_refl;
    if above {
        let ssr=trace_water_ssr(pw,refl,rd,size,dims,water_rough);
        if ssr.weight<.99 && p.world_quality.x>.5 {
            // A shadow over the water need not extend to the opposite ridge.
            let irrad=volume_irradiance+solar*(max(0.,sun.y)*(incident-cloud_vis)*.20);
            let ridge=water_relief(pw,refl,dims,irrad);
            env_refl=mix(sky_refl,ridge.rgb,ridge.weight);
        }
        // WATER_OBJECT_FALLBACK
        env_refl=mix(env_refl,ssr.rgb,ssr.weight);
    }
    var surface_rgb=mix(body,env_refl,f);
    if !above {
        let snell_dir=safe_direction(vec3(transmitted.x,max(transmitted.y,0.02),transmitted.z));
        let sky_snell=water_sky_reflection(snell_dir,pw,sun,snell_dir,water_rough)*vec3(0.68,0.84,0.90);
        let tir_under=mix(water_scatter,floor_wet,0.32);
        surface_rgb=mix(sky_snell,tir_under,f);
    }

    var glitter=vec3(0.0);
    if daylight && specular && direct>0. {
        // The non-survey path retains its footprint-broadened GGX distribution.
        let r_w=sqrt(clamp(0.062*0.062+clamp(water_fp*0.024,0.0,0.28),0.004,0.45));
        let a_w=r_w*r_w;
        let vh_w=saturate(dot(v_w,h_w));
        let f_w=0.02+0.98*pow(1.0-vh_w,5.0);
        var a2_w=max(a_w*a_w,0.0004);
        var density=0.;
        var footprint=1.;
        if detailed {
            let cov=wind.cov*(glint_gain*glint_gain);
            let lobe=capillary_density(glint_n,h_w,nh_w,cov);
            density=lobe.x;
            // Apply the highlight shoulder over the contributing part of the
            // footprint. Subpixel glints otherwise saturate an entire texel.
            footprint=sqrt(.000062/max(.000062,lobe.y));
            a2_w=.000124+cov.x+cov.y;
        } else {
            let denom_w=1.0+nh_w*nh_w*(a2_w-1.0);
            density=a2_w/(3.14159265*denom_w*denom_w);
        }
        let vis_w=0.5/(nl_w*sqrt(nv_w*nv_w*(1.0-a2_w)+a2_w)+nv_w*sqrt(nl_w*nl_w*(1.0-a2_w)+a2_w));
        let spec=density*vis_w*f_w;
        let spec_w=select(min(spec,2.2),spec/(1.+.84*spec/footprint),detailed);
        let incoming=specular_sun(solar,p.world_quality.z>0.5 && scene_sky.info.x>0.);
        glitter=incoming*(direct*incident*nl_w*spec_w);
    }

    // Detect nearby dry shoreline contact (bounded 4-tap neighbor check).
    var edge=0.0;
    if above {
        let radius=max(1,i32(round(dims.y/460.0)));
        let side=array<vec2<i32>,4>(vec2(1,0),vec2(-1,0),vec2(0,1),vec2(0,-1));
        for(var i=0u;i<4u;i++) {
            let nb=clamp(px+side[i]*radius,vec2(0),max_px);
            let nb_d=textureLoad(depth,nb,0);
            if nb_d>0.0 && nb_d>=water_front(nb) {
                let nb_uv=(vec2<f32>(nb)+vec2(0.5))/dims;
                let nb_ndc=vec2(nb_uv.x*2.0-1.0,1.0-nb_uv.y*2.0);
                let nb_w=p.world_from_clip*vec4(nb_ndc,nb_d,1.0);
                let nb_pos=nb_w.xyz/max(abs(nb_w.w),1e-6);
                let dy=abs(nb_pos.y-pw.y);
                let dxz=length(nb_pos.xz-pw.xz);
                let near_contact=(1.0-smoothstep(0.55,1.35,dy))*(1.0-smoothstep(1.4,3.0,dxz));
                edge=max(edge,near_contact);
            }
        }
    }

    // Organic, noise-broken local foam along shallow lapping edges & active wakes
    // (never a flat uniform bright cyan border; lit physically by sky + sun).
    let vfx_smooth=p.world_quality.x>0.5;
    let lap_a=0.5+0.5*sin(2.4*col_depth+4.8*a.x-time*2.35);
    let lap_b=0.5+0.5*sin(3.9*col_depth+4.1*b.x-time*1.65+1.7);
    let lap=0.60*lap_a+0.40*lap_b;
    let shore_reach=0.72+0.58*lap+(a.x-0.5)*0.45;
    let shallow_band=select(0.0,smoothstep(0.05,0.34,col_depth)*(1.0-smoothstep(0.28,shore_reach,col_depth)),horiz_top);
    let foam_base=textureSampleGrad(water_norm_foam_tex,vfx_sampler,pw.xz*0.09+vec2(time*0.012,-time*0.009),wx_dx*0.09,wx_dy*0.09).b;
    let foam_fine=textureSampleGrad(water_norm_foam_tex,vfx_sampler,pw.xz*0.21-vec2(time*0.016,time*0.011)+a.yz*0.18,wx_dx*0.21,wx_dy*0.21).b;
    let foam_tex=select(foam_base,clamp(foam_base*0.62+foam_fine*0.54,0.0,1.0),vfx_smooth);
    // Strong organic breakup ensures calm pond shorelines stay subtle & patchy.
    let breakup=smoothstep(0.46,0.82,foam_tex*0.72+a.x*0.32+b.x*0.22);
    let edge_patch=edge*smoothstep(0.38,0.84,lap*0.65+a.x*0.45)*smoothstep(0.08,0.45,col_depth);
    let shore_foam=max(shallow_band*0.58,edge_patch*0.42)*breakup*smoothstep(0.26,0.74,foam_tex+lap*0.24);
    let wake_foam=crest*(0.48+0.64*foam_tex+0.22*b.x);
    // Bubble clusters open into transparent holes at the front. Let the
    // normal carry weak return waves instead of whitening the entire disk.
    let bubbles=foam_fine*.36+foam_base*.28+a.x*.22+b.x*.14;
    let froth=breaking*(.12+.92*smoothstep(.35,.68,bubbles+.085*breaking));
    let resting=select(1.,.15,calm);
    // A return wave can be described by both a shell patch and a local
    // wake. Share one coverage and scatter once in the real incident light.
    let streak=wake.z*(.035+.71*smoothstep(.33,.71,bubbles+.09*wake.z));
    let fizz=(1.-exp(-1.24*max(0.,wake_foam)))*(.08+.56*smoothstep(.28,.68,bubbles));
    let froth_union=max(streak,max(fizz,min(froth,.86)));
    let foam_alpha=max(resting*shore_foam*(0.10+0.16*sediment),froth_union);
    let foam_lit=vec3(0.78,0.80,0.81)*(sky_irr*0.92+sun_irr*0.42);

    let bank_tint=mix(vec3(0.72,0.72,0.69),vec3(0.54,0.55,0.54),sediment);
    let bank_depth=select(1.0,0.29+0.18*a.x,p.survey_grid.x>0.);
    let bank_mud=mix(vec3(1.),vec3(.69,.64,.41),medium.a*(0.43+0.57*sediment));
    let classic_bank=under*bank_tint*bank_depth*bank_mud+env_refl*(f*0.32)+glitter*0.35;
    let meniscus=smoothstep(.02,.85,col_depth);
    // The terrain receiver already samples a wet sediment blend. Mesh
    // stones on the bank have no soil layer and still need a dark wet film.
    let thin_wet=smoothstep(.002,.18,water_depth);
    let dark_silt=select(mix(vec3(1.),bank_tint*bank_mud,meniscus*.81),
        mix(vec3(1.),bank_tint*bank_mud*.61,thin_wet),bed_mesh);
    let wet_bank_rgb=select(classic_bank,under*dark_silt+meniscus*(env_refl*(f*.29)+glitter*.35),p.survey_grid.x>0. && horiz_top);
    let water_lit=mix(wet_bank_rgb,surface_rgb+glitter,shore_feather);
    var lit=mix(water_lit,foam_lit,foam_alpha);
    if above && gas_regions.count.x>0u {
        lit+=wet_flashes(pw,n,v_w,water_rough,foam_alpha,sediment)*mix(.35,1.,shore_feather);
    }
    if !horiz_top || col_depth>2.6 || p.survey_grid.x<=0. {return lit;}
    let pore=noise2_grad(pw.xz*.57+vec2(.81,3.8)).x;
    let sand=noise2_grad(pw.xz*.21+vec2(4.3,1.3)).x;
    let irregular=(pore-.5)*.49+(sand-.5)*.58;
    let coverage=smoothstep(.02,.61,col_depth+irregular)*smoothstep(.01,.26,col_depth);
    let fade_edge=edge*(1.-smoothstep(.35,1.9,col_depth));
    return mix(under,lit,select(coverage*(1.-fade_edge*.48),thin_wet,bed_mesh));
}

// Reflection on smooth films in bare-earth depressions. Use the same
// reverse-Z screen trace and out-of-view relief as the pool. Reconstruct
// the exact planar SH basis and replace its already attenuated contribution.
fn film_reflection(base:vec3<f32>,at:vec3<f32>,rd:vec3<f32>,size:vec2<i32>,packed:u32)->vec3<f32> {
    let mirror=vec3(rd.x,-rd.y,rd.z);
    let dims=vec2<f32>(size);
    let coverage=f32(packed)/255.;
    let fallback=max(vec3(0.),eval_sky_sh(mirror));
    let coeff=vec3(.2126,.7152,.0722);
    let weighted_y=coverage*coverage*max(0.,dot(base,coeff));
    let gain=weighted_y/max(1e-6,dot(fallback,coeff));
    // The full 8.0 HDR SSR hit changes a channel by <0.001 here.
    if gain<.00012 {return base;}
    let sun=safe_direction(p.sun.xyz);
    var reflected=water_sky_reflection(mirror,at,sun,vec3(0.,1.,0.),.19);
    let hit=trace_water_ssr(at,mirror,rd,size,dims,.19);
    if hit.weight<.99 && p.world_quality.x>.5 {
        let up=vec3(0.,1.,0.);
        let sky=surface_irradiance(scene_sky,up,eval_sky_sh(up));
        let ridge=water_relief(at,mirror,dims,sky);
        reflected=mix(reflected,ridge.rgb,ridge.weight);
    }
    // FILM_OBJECT_FALLBACK
    reflected=mix(reflected,hit.rgb,hit.weight);
    // Contact occlusion has a weak chromatic term. Bound each subtraction
    // by the amount that actually survived in that channel.
    let visible=min(vec3(gain),max(base,vec3(0.))/max(fallback,vec3(1e-6)));
    return max(vec3(0.),base+(reflected-fallback)*visible);
}
