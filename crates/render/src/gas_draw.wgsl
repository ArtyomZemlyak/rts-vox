// Params, terrain DDA and gas sampling helpers are prepended by the host.
@group(0) @binding(8) var<storage,read> display:array<DisplayCell>;
@group(0) @binding(12) var<storage,read> gas_bounds:array<u32>;
@group(0) @binding(0) var scene:texture_2d<f32>;
@group(0) @binding(1) var scene_sampler:sampler;
@group(0) @binding(2) var depth:texture_depth_2d;
@group(0) @binding(6) var normals:texture_2d<f32>;
@group(0) @binding(13) var<storage,read> metric_cells:array<u32>;
struct GasRegionDraw {
    origin:vec4<f32>,
    source:vec4<f32>,
    weapon:vec4<f32>,
    charge:vec4<f32>,
    control:vec4<f32>,
    offsets:vec4<u32>,
};
struct GasRegions {
    count:vec4<u32>,
    regions:array<GasRegionDraw,8>,
};
@group(0) @binding(14) var<uniform> gas_regions:GasRegions;
fn thermal_metric(cell:vec3<i32>, mode:u32, code:u32)->vec3<f32> {
    if any(cell<vec3(0)) {return vec3(0.35,0.35,0.38);}
    let slots=arrayLength(&metric_cells)/4u-16u;
    if mode==2u && (code>=16u || (metric_cells[(slots+code)*4u]&0x80000000u)==0u) {return vec3(0.35,0.35,0.38);}
    let q=vec3<u32>(cell);
    var hash=(q.x*73856093u)^(q.y*19349663u)^(q.z*83492791u);
    hash^=hash>>16u;hash*=0x7feb352du;hash^=hash>>15u;hash*=0x846ca68bu;hash^=hash>>16u;
    var value=0u;var found=false;
    for(var probe=0u;probe<32u;probe++) {
        let i=((hash+probe)&(slots-1u))*4u;
        let x=metric_cells[i];
        if x==0u {break;}
        if x==q.x+1u && metric_cells[i+1u]==q.y && metric_cells[i+2u]==q.z {
            value=metric_cells[i+3u];found=true;break;
        }
    }
    if !found && p.look.w>0.5 {return vec3(0.35,0.35,0.38);}
    var max_value=1000.0;
    if mode==2u {max_value=100.0;}
    if mode==6u {max_value=500.0;}
    if mode==7u {max_value=2000.0;}
    if mode==8u {max_value=40.0;}
    let t=clamp(f32(value)/max_value,0.0,1.0);
    if t<0.5 {let k=t*2.0;return vec3(0.08,0.2+0.65*k,0.85-0.65*k);}
    let k=(t-0.5)*2.0;return vec3(0.08+0.88*k,0.85-0.68*k,0.2-0.12*k);
}
fn terrain_property(code:u32,mode:u32)->vec3<f32> {
    let unknown=vec3(0.35,0.35,0.38);
    if code>=16u || mode==9u {return unknown;}
    let base=(arrayLength(&metric_cells)/4u-16u+code)*4u;
    if mode==3u {
        let phase=metric_cells[base]&0xffu;
        if phase==1u {return vec3(0.1,0.45,0.95);}
        if phase==2u {return vec3(0.95,0.72,0.1);}
        if phase==3u {return vec3(0.58,0.58,0.62);}
        return unknown;
    }
    let index=select(select(3u,2u,mode==5u),1u,mode==4u);
    let value=metric_cells[base+index];
    if value==0xffffffffu {return unknown;}
    if mode==10u {
        return vec3(0.18+f32(value*43u%70u)/100.0,0.18+f32(value*67u%70u)/100.0,0.18+f32(value*29u%70u)/100.0);
    }
    let max_value=select(500.0,1000.0,mode==5u);
    let t=clamp(f32(value)/max_value,0.0,1.0);
    if t<0.5 {let k=t*2.0;return vec3(0.08,0.2+0.65*k,0.85-0.65*k);}
    let k=(t-0.5)*2.0;return vec3(0.08+0.88*k,0.85-0.68*k,0.2-0.12*k);
}
// Maximum omitted direct-light contribution per HDR channel and region.
// Cloud opacity, cloud shadows, soot and hot fissures are not culled.
const LIGHT_EPSILON:f32=0.00001;
// Only transient impact glow on terrain/meshes is approximated. Use the HDR
// contribution at this pass (after terrain fog and region fade), not distance.
// Bright light retains exact visibility; smoothly extinguish negligible light
// before spending a terrain ray. Per-channel loss is less than 0.0005 per region.
// Soot still requires visibility independently, even after the glow has faded.
const IMPACT_LIGHT_EPSILON:f32=0.00025;
fn impact_light_weight(contribution:vec3<f32>)->f32 {
    let peak=max(contribution.x,max(contribution.y,contribution.z));
    return smoothstep(IMPACT_LIGHT_EPSILON,2.0*IMPACT_LIGHT_EPSILON,peak);
}
// Repeated fire deposits reset region age. They must not repeatedly light the
// whole battlefield like a fresh shell impact. Scale only their surface light
// by emitter area relative to the 32-unit shell; flame emission stays intact.
fn surface_light_gain_for(charge_w:f32,source_w:f32)->f32 {
    if charge_w<0.5 {return 1.0;}
    let radius=min(source_w/32.0,1.0);
    return radius*radius;
}
fn hot_for(weapon_x:f32,t:f32)->vec3<f32> {
    if weapon_x>1.5 {
        // The annihilation bolt (ADR-289): its dust never glows white.
        return mix(mix(vec3(0.05,0.03,0.09),vec3(0.55,0.25,1.1),smoothstep(0.9,1.7,t)),
            vec3(2.4,1.3,4.2),smoothstep(1.8,2.9,t));
    }
    if weapon_x>0.5 {
        // A narrow silver-blue core sits inside a much larger, darker cloud.
        // Broad white radiance erased the separate cubes in the impact.
        return mix(mix(vec3(0.045,0.09,0.17),vec3(0.20,0.55,1.8),smoothstep(0.9,1.8,t)),
            vec3(0.45,1.65,5.2),smoothstep(2.2,3.2,t));
    }
    let red=vec3(1.3,0.025,0.001);let orange=vec3(3.8,0.42,0.008);
    let gold=vec3(4.8,1.25,0.04);let white=vec3(9.0,5.8,2.0);
    return mix(mix(red,orange,smoothstep(0.7,1.4,t)),mix(gold,white,smoothstep(2.5,3.1,t)),smoothstep(1.6,2.4,t));
}
// Local lighting from all live battle bolts; impact lighting stays with each
// atmosphere region. Reject negligible lights before a visibility query.
fn battle_energy_light(pos:vec3<f32>,normal:vec3<f32>,albedo:vec3<f32>,gain:f32,offset:f32)->vec3<f32> {
    var light=vec3(0.0);
    for(var i=0u;i<min(u32(p.energy_count.x),24u);i++) {
        let e=p.energy_sources[i];
        if e.energy.w<=0.0 && e.beam.w<=0.0 {continue;}
        let centre=select(e.beam.xyz,e.energy.xyz,e.energy.w>0.0);
        let delta=centre-pos;let dist=max(length(delta),0.001);let direction=delta/dist;
        var strength=select(e.beam.w*e.beam.w,1.0,e.energy.w>0.0);
        if e.weapon.x>2.5 {strength=e.energy.w;}
        var tint=select(vec3(0.65,1.0,1.9),vec3(1.1,0.45,2.0),e.weapon.x>1.5);
        if e.weapon.x>2.5 {tint=select(vec3(1.8,0.95,0.32),e.control.xyz*1.8,e.control.w>0.5);}
        let direct=albedo*tint*strength*gain/(60.0+dist*dist)*max(0.0,dot(normal,direction));
        if any(direct>vec3(LIGHT_EPSILON)) {
            let visible=trace_terrain(pos+normal*offset,direction,max(0.0,dist-3.0),false).material==0u;
            if visible {light+=direct;}
        }
    }
    return light;
}
fn surface_colour(code:u32,pos:vec3<f32>,normal:vec3<f32>,footprint:f32)->vec3<f32> {
    let steel_damage=code>=9u && code<=10u;
    let concrete_damage=code==12u;
    let m=select(select(code,3u,steel_damage),2u,concrete_damage);
    // Integrate subpixel grain toward its mean instead of letting camera
    // motion turn one-voxel material speckles into screen-wide shimmer.
    let grain=mix(hash(vec3<i32>(floor(pos-normal*0.04))),0.5,smoothstep(0.65,2.0,footprint));
    let variation=mix(noise(pos*0.09),0.5,smoothstep(0.3,0.9,footprint*0.09))
        +0.45*mix(noise(pos*0.027),0.5,smoothstep(0.3,0.9,footprint*0.027));
    var c=vec3(0.14,0.082,0.038);
    if m==2u {c=vec3(0.22,0.23,0.21);}
    if m==3u {
        c=vec3(0.105,0.14,0.13);
        let panel=fract(pos.zy/vec2(12.0,10.0));
        if min(panel.x,panel.y)<0.09 {c*=0.48;}
        c=mix(c,vec3(0.18,0.095,0.04),smoothstep(0.7,0.95,variation)*0.65);
    }
    if m==4u {c=mix(vec3(0.032,0.063,0.018),vec3(0.13,0.19,0.035),grain*0.65+variation*0.22);}
    if code==11u {c=mix(vec3(0.055,0.13,0.105),vec3(0.27,0.4,0.32),pow(grain,12.0));}
    if m==5u {c=vec3(0.11,0.065,0.025);}
    if m==6u {c=mix(vec3(0.12,0.135,0.125),vec3(0.26,0.23,0.18),variation*0.6);}
    if m==7u {c=mix(vec3(0.045,0.093,0.027),vec3(0.20,0.22,0.070),smoothstep(0.40,1.05,variation));}
    if m==8u {
        c=mix(vec3(0.19,0.125,0.065),vec3(0.32,0.235,0.115),variation*0.5);
        let rut=min(abs(pos.z-324.5),abs(pos.z-347.5));
        if rut<3.0 && pos.x<158.0 {c*=0.51+0.18*step(0.5,fract(pos.x*0.58));}
    }
    if steel_damage {
        let severity=f32(code-8u)/3.0;
        let pits=noise(pos*0.22)+noise(pos*1.2)*0.14;
        let exposed=vec3(0.19,0.21,0.22)*(0.8+grain*0.2);
        let oxide=vec3(0.043,0.038,0.032);
        c=mix(exposed,oxide,smoothstep(0.32,0.88,pits+severity*0.2));
        let scratch=pow(abs(sin(pos.y*5.7+noise(pos*0.25)*14.0)),24.0);
        c+=vec3(0.022,0.023,0.02)*scratch*(1.0-severity*0.45);
    }
    if concrete_damage { c=mix(vec3(0.29,0.265,0.22),vec3(0.065,0.062,0.053),grain*0.45+0.13); }
    if code==13u { c=vec3(1.3,0.27,0.035)*(0.8+0.2*grain); }
    if code==14u { c=vec3(0.72,0.24,0.065)*(0.8+0.2*grain); }
    if code==16u { c=vec3(1.05,0.52,0.11)*(0.82+0.18*grain); }
    c*=0.70+grain*0.38+variation*0.14;
    return c*select(0.73,1.0,normal.y>0.5);
}
fn gas_shadow_at(reg:GasRegionDraw,pos:vec3<f32>,sun:vec3<f32>)->f32 {
    if reg.control.z<0.001 {return 1.0;}
    let first=(pos+sun*9.0-reg.origin.xyz)/reg.origin.w;
    let last=(pos+sun*63.0-reg.origin.xyz)/reg.origin.w;
    // All seven taps lie on this segment. An axis separating the complete
    // segment from the field proves the shadow is exactly empty.
    if any(max(first,last)<=vec3(-0.5)) || any(min(first,last)>=vec3(f32(N)+0.5)) {return 1.0;}
    var density=0.0;
    for(var j=1;j<=7;j++) {density+=field_at(reg.offsets.x,(pos+sun*f32(j)*9.0-reg.origin.xyz)/reg.origin.w).w;}
    return exp(-density*0.46);
}
struct VoxelGi {
    sky_filter:vec3<f32>,
    bounce:vec3<f32>,
};
fn sample_coarse_voxel(q:vec3<i32>)->u32 {
    if local_contains(vec3<f32>(q)) && f32(q.y)>=p.terrain_origin.w {return 0u;}
    let skip=brick_space(q);
    if q.y>=skip.x {return 0u;}
    return raw_material(q);
}
fn ground_bounce_tint(hm:u32)->vec3<f32> {
    if hm==6u {return vec3(0.38,0.35,0.29);}
    if hm==7u {return vec3(0.26,0.38,0.14);}
    if hm==8u {return vec3(0.50,0.36,0.19);}
    return vec3(0.42,0.26,0.13);
}
// Four stratified upward-hemisphere coarse probes (4..28 voxels = 0.4m..2.8m)
// stepping with brick_space + raw_material in <= 20 lookups total: macro crater
// and trench sky occlusion, chlorophyll canopy filtering + thin-leaf sun
// back-scattering, and single-bounce sunlit terrain / hot crater slag radiosity.
fn voxel_sky_and_bounce(pos:vec3<f32>,normal:vec3<f32>,sun:vec3<f32>,code:u32)->VoxelGi {
    let probe_origin=pos+normal*0.38+vec3(0.0,0.12,0.0);
    let vert_weight=1.0-max(0.0,normal.y);
    var sky_sum=vec3(0.0);
    var bounce=vec3(0.0);
    var dirs=array<vec3<f32>,4>(
        vec3(0.5798,0.7610,0.2909),
        vec3(-0.3796,0.4201,0.8242),
        vec3(-0.5798,0.7610,-0.2909),
        vec3(0.3796,0.4201,-0.8242)
    );
    var dists=array<f32,4>(4.0,10.0,18.0,28.0);
    for(var i=0u;i<4u;i++) {
        var dir=dirs[i];
        let low_probe=i==1u || i==3u;
        if normal.y>=-0.35 && dot(dir,normal)<0.05 {
            dir=normalize(dir-2.0*dot(dir,normal)*normal);
        } else if normal.y<-0.35 && low_probe {
            dir=normalize(vec3(dir.x,-0.46,dir.z));
        }
        var probe_sky=vec3(1.0);
        var leaf_hits=0u;
        for(var s=0u;s<4u;s++) {
            let dist=dists[s];
            let hm=sample_coarse_voxel(vec3<i32>(floor(probe_origin+dir*dist)));
            if hm==0u || hm==15u {continue;}
            if hm==4u {
                probe_sky=max(probe_sky*vec3(0.48,0.78,0.38),vec3(0.16,0.44,0.11));
                bounce+=vec3(0.32,0.62,0.22)*p.sun.w*(0.045/f32(leaf_hits+1u));
                leaf_hits+=1u;
                continue;
            }
            let occ=1.0-0.52*(dist-4.0)/24.0;
            probe_sky*=1.0-0.66*occ;
            if hm==13u || hm==14u || hm==16u {
                var slag=select(vec3(0.55,0.17,0.035),vec3(1.15,0.28,0.045),hm==13u);
                if hm==16u {slag=vec3(0.92,0.44,0.09);}
                bounce+=slag*(1.0-dist/32.0)*0.26*vert_weight;
            } else if low_probe && vert_weight>0.02 && (hm==1u || hm==6u || hm==7u || hm==8u) {
                let prev_sp=probe_origin+dir*max(1.0,dist-4.5);
                if sample_coarse_voxel(vec3<i32>(floor(prev_sp+sun*6.0)))==0u {
                    bounce+=ground_bounce_tint(hm)*p.sun.w*(1.0-dist/32.0)*0.22*vert_weight;
                }
            }
            break;
        }
        sky_sum+=probe_sky*0.25;
    }
    if code==4u && dot(normal,sun)<0.25 {
        if sample_coarse_voxel(vec3<i32>(floor(pos+sun*5.5)))==0u {
            let wrap=clamp((0.25-dot(normal,sun))/1.05,0.0,1.0);
            bounce+=vec3(0.32,0.62,0.22)*p.sun.w*(0.26+0.38*wrap);
        }
    } else if vert_weight>0.15 {
        let foot_p=pos+normal*5.0-vec3(0.0,4.0,0.0);
        let fm=sample_coarse_voxel(vec3<i32>(floor(foot_p)));
        if fm==13u || fm==14u || fm==16u {
            var slag_foot=select(vec3(0.50,0.15,0.03),vec3(1.05,0.26,0.04),fm==13u);
            if fm==16u {slag_foot=vec3(0.84,0.40,0.08);}
            bounce+=slag_foot*0.22*vert_weight;
        } else if fm==1u || fm==6u || fm==7u || fm==8u {
            if sample_coarse_voxel(vec3<i32>(floor(pos+normal*5.0+sun*6.0)))==0u {
                bounce+=ground_bounce_tint(fm)*p.sun.w*0.14*vert_weight;
            }
        }
    }
    return VoxelGi(sky_sum,bounce);
}
// Opaque colour is written before the mesh/sky passes. This entry point must
// never read `scene`: the attachment is still being built, not postprocessed.
@fragment fn terrain_fragment(input:In)->@location(0) vec4<f32> {
    let d=textureLoad(depth,vec2<i32>(input.position.xy),0);
    if d<=0.0 {discard;}
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let opaque=p.world_from_clip*vec4(ndc,d,1.0);
    let pos=opaque.xyz/opaque.w;
    let normal=textureLoad(normals,vec2<i32>(input.position.xy),0).xyz*2.0-vec3(1.0);
    let m=raw_material(vec3<i32>(floor(pos-normal*0.08)));
    if m==0u || m==15u {discard;}
    let metric_mode=u32(p.look.y);
    if metric_mode==1u || metric_mode==2u || metric_mode==6u || metric_mode==7u || metric_mode==8u {
        // Preserve orientation so equally-valued faces remain legible.
        let metric_shade=0.55+0.45*max(0.0,dot(normal,normalize(p.sun.xyz)));
        return vec4(thermal_metric(vec3<i32>(floor(pos-normal*0.08)),metric_mode,m)*metric_shade,1.0);
    }
    if metric_mode==3u || metric_mode==4u || metric_mode==5u || metric_mode==9u || metric_mode==10u {
        let metric_shade=0.55+0.45*max(0.0,dot(normal,normalize(p.sun.xyz)));
        return vec4(terrain_property(m,metric_mode)*metric_shade,1.0);
    }
    let sun=normalize(p.sun.xyz);
    // The cut exposes an artificial interior face. Illuminate that face for
    // inspection without adding lights or changing the rest of the scene.
    let section_face=dot(p.section.xyz,p.section.xyz)>0.5 &&
        abs(dot(pos,p.section.xyz)+p.section.w)<0.04 && dot(normal,-p.section.xyz)>0.98;
    let surface_offset=select(0.12,0.45,m>=9u && m<=10u);
    let facing=max(0.0,dot(normal,sun));
    var visibility=0.0;
    if !section_face && facing>0.0 && trace_ground_sun(pos+normal*surface_offset,sun,240.0).material==0u {
        visibility=mesh_sun_visibility(pos,normal);
    }
    let diffuse=facing*mix(0.025,1.0,visibility);
    let vertical_scale=length(vec3(p.clip_from_world[0].y,p.clip_from_world[1].y,p.clip_from_world[2].y));
    let footprint=2.0/(vertical_scale*f32(textureDimensions(depth).y));
    let c=surface_colour(m,pos,normal,footprint);
    var ambient=vec3(0.26,0.34,0.44)*(0.4+0.6*max(0.0,normal.y));
    var gi_bounce=vec3(0.0);
    if metric_mode==0u && !section_face {
        let gi=voxel_sky_and_bounce(pos,normal,sun,m);
        ambient*=gi.sky_filter;
        gi_bounce=gi.bounce;
    }
    var lit=c*(ambient+gi_bounce+vec3(1.0,0.81,0.54)*diffuse*p.sun.w);
    if metric_mode==0u && !section_face && m==4u {
        lit+=gi_bounce*0.04;
    }
    if section_face {lit=max(lit,c*0.72);}
    if p.weapon.x>0.5 && (p.energy.w>0.0 || p.beam.w>0.0) {
        let centre=select(p.beam.xyz,p.energy.xyz,p.energy.w>0.0);
        let delta=centre-pos;
        let strength=select(p.beam.w*p.beam.w,1.0,p.energy.w>0.0);
        let visible=trace_terrain(pos+normal*surface_offset,normalize(delta),max(0.0,length(delta)-3.0),true).material==0u;
        lit+=vec3(0.65,1.0,1.9)*strength*125.0/(60.0+dot(delta,delta))
            *max(0.06,dot(normal,normalize(delta)))*select(0.04,1.0,visible);
    }
    lit+=battle_energy_light(pos,normal,vec3(1.0),125.0,surface_offset);
    // Orthographic zoom is magnification, not kilometres of extra haze.
    // Keep the existing close-view atmosphere and bound its zoom contribution.
    let fog=1.0-exp(-length(pos-near.xyz/near.w)*p.sky.w*min(1.0,250.0*vertical_scale));
    return vec4(mix(lit,p.sky.rgb,fog),1.0);
}
@fragment fn fragment(input:In)->@location(0) vec4<f32> {
    var bg=textureSampleLevel(scene,scene_sampler,input.uv,0.0);
    if p.weapon.x>1.5 || p.energy_count.x>0.0 {
        // The annihilation bolt refracts what is behind it, each channel a
        // little differently (ADR-285).
        let warp=anni_warp(input.uv);
        if dot(warp,warp)>0.0 {
            let lo=vec2(0.0);let hi=vec2(1.0);
            bg=vec4(
                textureSampleLevel(scene,scene_sampler,clamp(input.uv-warp*1.15,lo,hi),0.0).r,
                textureSampleLevel(scene,scene_sampler,clamp(input.uv-warp,lo,hi),0.0).g,
                textureSampleLevel(scene,scene_sampler,clamp(input.uv-warp*0.85,lo,hi),0.0).b,
                bg.a);
        }
    }
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let far=p.world_from_clip*vec4(ndc,0.00001,1.0);
    let ro=near.xyz/near.w;let rd=normalize(far.xyz/far.w-ro);
    let d=textureLoad(depth,vec2<i32>(input.position.xy),0);
    let opaque=p.world_from_clip*vec4(ndc,max(d,0.00001),1.0);
    let maxdist=length(opaque.xyz/opaque.w-ro);
    // Reuse the voxel prepass once for base effects and every atmosphere region.
    let world_pos=opaque.xyz/opaque.w;
    let world_normal=textureLoad(normals,vec2<i32>(input.position.xy),0).xyz*2.0-vec3(1.0);
    let m=raw_material(vec3<i32>(floor(world_pos-world_normal*0.08)));
    let ground=TerrainHit(maxdist,world_normal,m);
    let sun=normalize(p.sun.xyz);
    // The PBR shadow maps do not include the raymarched wall. Add the range's
    // live muzzle/bolt direct light here, using the same wall visibility as terrain.
    if p.weapon.z>0.5 && d>0.0 && (m==0u || m==15u) {
        let centre=select(p.beam.xyz,p.energy.xyz,p.energy.w>0.0);
        let delta=centre-world_pos;let dist=length(delta);
        let pulse=select(p.beam.w*p.beam.w,1.0,p.energy.w>0.0);
        var tint=select(vec3(1.9,0.8,0.25),vec3(0.65,1.0,1.9),p.weapon.x>0.5);
        if p.weapon.x>1.5 {tint=vec3(1.1,0.45,2.0);}
        let direct=bg.rgb*tint*pulse*500.0/(60.0+dist*dist)*max(0.0,dot(world_normal,normalize(delta)));
        if any(direct>vec3(LIGHT_EPSILON)) {
            let visible=trace_terrain(world_pos+world_normal*0.15,normalize(delta),max(0.0,dist-3.0),false).material==0u;
            if visible {bg=vec4(bg.rgb+direct,1.0);}
        }
    }
    if p.energy_count.x>0.0 && d>0.0 && (m==0u || m==15u) {
        bg=vec4(bg.rgb+battle_energy_light(world_pos,world_normal,bg.rgb,500.0,0.15),bg.a);
    }
    // Restrict ray-based effects and smoke to the retained half-space, just
    // as the terrain prepass does. The underlying simulation is untouched.
    var effect_start=0.0;var effect_end=maxdist;
    if dot(p.section.xyz,p.section.xyz)>0.5 {
        let side=dot(ro,p.section.xyz)+p.section.w;
        let slope=dot(rd,p.section.xyz);
        if abs(slope)<0.000001 {
            if side<0.0 {effect_end=0.0;}
        } else {
            let crossing=-side/slope;
            if slope>0.0 {effect_start=max(effect_start,crossing);}
            else {effect_end=min(effect_end,crossing);}
        }
    }
    let effect_ro=ro+rd*max(0.0,effect_start);
    let effect_length=max(0.0,effect_end-max(0.0,effect_start));
    // The annihilation bolt swallows what is behind its core before any
    // light is added (ADR-289).
    if effect_length>0.0 && (p.weapon.x>1.5 || p.energy_count.x>0.0) {bg=vec4(bg.rgb*(1.0-anni_absorb(effect_ro,rd,effect_length)),bg.a);}
    if effect_length>0.0 {bg=vec4(bg.rgb+energy_effect(effect_ro,rd,effect_length),1.0);}
    let region_count=min(gas_regions.count.x,8u);
    if region_count==0u {return bg;}
    let inv=1.0/select(vec3(1e-30),rd,rd!=vec3(0.0));
    let fog_atten=exp(-ground.t*p.sky.w);
    for(var ri=0u;ri<region_count;ri++) {
        let reg=gas_regions.regions[ri];
        let is_steam=reg.weapon.x<-0.5;
        if d>0.0 {
            // Every surviving region contributes a soft cloud shadow. Retiring
            // regions fade their shadow together with their visible density.
            let shadow_floor=select(0.4,0.72,is_steam);
            bg=vec4(bg.rgb*mix(1.0,shadow_floor+(1.0-shadow_floor)*gas_shadow_at(reg,world_pos,sun),reg.control.z),bg.a);
        }
        let age=reg.control.y/60.0;
        let light_gain=surface_light_gain_for(reg.charge.w,reg.source.w);
        if !is_steam && reg.control.z>0.001 && d>0.0 && m>0u && m!=15u {
            let pos=world_pos;
            let surface_offset=0.45;
            var lit=vec3(0.0);
            let delta=reg.source.xyz-pos;let r=length(delta.xz);
            // Outside the stain radius its smoothstep multiplier is exactly
            // zero. Do not evaluate eight procedural hash taps per pixel of
            // every atmosphere region when no soot can reach the surface.
            var soot=0.0;
            if r<37.0 && age>0.0 && ground.material!=4u {
                soot=(1.0-smoothstep(16.0,37.0,r))*(0.62+0.30*noise(pos*0.31))*smoothstep(0.0,0.5,age);
            }
            var flash=select(vec3(5.0,0.75,0.065),vec3(1.2,1.65,2.7),reg.weapon.x>0.5);
            let decay=select(1.15,4.0,reg.weapon.x>0.5);
            var reach=950.0;
            if reg.weapon.x>1.5 {
                // The annihilation strike (ADR-289) gives off a faint violet
                // glimmer and swallows the light around the point it struck
                // while its dark sphere lasts.
                flash=vec3(1.1,0.55,2.1);reach=400.0;
                let grow=sin(min(age/0.55,1.0)*3.14159)*step(age,0.55);
                let sphere=3.0+11.0*grow;
                let swallow=(1.0-smoothstep(0.6*sphere,sphere,length(delta)))*grow;
                bg=vec4(bg.rgb*(1.0-0.97*swallow),bg.a);
            }
            let direct=flash*light_gain*exp(-age*decay)*reach/(110.0+dot(delta,delta))
                *max(0.05,dot(ground.normal,normalize(delta)));
            let needs_soot=ground.material!=4u && soot>0.0;
            let light_weight=impact_light_weight(direct*reg.control.z*fog_atten);
            let needs_light=light_weight>0.0;
            if needs_soot || needs_light {
                let visible=trace_terrain(pos+ground.normal*surface_offset,normalize(delta),max(0.0,length(delta)-5.0),true).material==0u;
                // Hot shell residue stains the surface without turning the
                // entire crater black; a fuel-free energy bolt leaves dust
                // rather than the same carbon ring.
                let soot_strength=select(0.55,0.14,reg.weapon.x>0.5);
                if needs_soot && visible {bg=vec4(bg.rgb*(1.0-soot*soot_strength*reg.control.z),bg.a);}
                lit+=direct*light_weight*select(0.06,1.0,visible);
            }
            if ground.material==1u && age>0.25 && r<24.0 {
                let fissure=smoothstep(0.73,0.82,noise(pos*0.6));
                let residual=select(vec3(1.5,0.10,0.002),vec3(0.22,0.32,0.5),reg.weapon.x>0.5);
                lit+=residual*fissure*exp(-age*0.38)*(1.0-r/24.0)*p.look.x;
            }
            bg=vec4(bg.rgb+lit*reg.control.z*fog_atten,bg.a);
        }
        // Deposited impact lighting on PBR meshes, using the same wall visibility.
        if !is_steam && reg.weapon.z>0.5 && d>0.0 && (m==0u || m==15u) {
            let delta=reg.source.xyz-world_pos;let dist=length(delta);
            var pulse=5.0*exp(-age*select(1.15,4.0,reg.weapon.x>0.5))*reg.control.z*light_gain;
            var tint=select(vec3(1.9,0.8,0.25),vec3(0.65,1.0,1.9),reg.weapon.x>0.5);
            if reg.weapon.x>1.5 {tint=vec3(1.1,0.45,2.0);pulse*=0.7;}
            let direct=bg.rgb*tint*pulse*500.0/(60.0+dist*dist)*max(0.0,dot(world_normal,normalize(delta)));
            let weight=impact_light_weight(direct);
            if weight>0.0 && any(direct>vec3(LIGHT_EPSILON)) {
                let visible=trace_terrain(world_pos+world_normal*0.15,normalize(delta),max(0.0,dist-3.0),false).material==0u;
                if visible {bg=vec4(bg.rgb+direct*weight,1.0);}
            }
        }
        if reg.control.z<0.001 {continue;}
        let lo=(reg.origin.xyz-ro)*inv;let hi=(reg.origin.xyz+vec3(f32(N)*reg.origin.w)-ro)*inv;
        let a=min(lo,hi);let b=max(lo,hi);
        var t=max(effect_start,max(0.0,max(a.x,max(a.y,a.z))));let end=min(effect_end,min(b.x,min(b.y,b.z)));
        if end<=t {continue;}
        // Only reject rays missing every potentially visible display cube. Keep
        // the original DDA start/step budget on all surviving rays. Expand for
        // trilinear support and the optional two-cell display cluster sample.
        let bbase=reg.offsets.z;
        if gas_bounds[bbase+3u]==0u {continue;}
        let low=vec3<f32>(vec3(48u-gas_bounds[bbase],48u-gas_bounds[bbase+1u],48u-gas_bounds[bbase+2u]));
        let high=vec3<f32>(vec3(gas_bounds[bbase+3u],gas_bounds[bbase+4u],gas_bounds[bbase+5u]));
        let padding=vec3(0.5*reg.origin.w+2.0*reg.charge.z);
        let blo=(reg.origin.xyz+low*reg.origin.w-padding-ro)*inv;
        let bhi=(reg.origin.xyz+high*reg.origin.w+padding-ro)*inv;
        let ba=min(blo,bhi);let bb=max(blo,bhi);
        if min(end,min(bb.x,min(bb.y,bb.z)))<max(t,max(ba.x,max(ba.y,ba.z))) {continue;}
        var light=vec3(0.0);var transmit=1.0;
        let edge=reg.charge.z;
        var normal=vec3(0.0,1.0,0.0);
        let side=reg.offsets.w;
        let gas_base=reg.offsets.x;
        let display_base=reg.offsets.y;
        for(var step_i=0;step_i<360;step_i++) {
            if t>=end || transmit<0.012 {break;}
            let pos=ro+rd*(t+0.002);
            let vi=vec3<i32>(floor((pos-reg.origin.xyz)/edge));
            let centre=(vec3<f32>(vi)+vec3(0.5))*edge;
            let gas_pos=centre/reg.origin.w;
            var sample:DisplayCell;
            if side>0u && side<=64u && all(vi>=vec3(0)) && all(vi<vec3(i32(side))) {
                let cell=vec3<u32>(vi);sample=display[display_base+cell.x+side*(cell.y+side*cell.z)];
            } else {
                sample=display_cell_at(gas_base,vi,reg.origin.w,reg.charge.z,reg.control.y,reg.weapon.x,reg.source.w);
            }
            let gm=sample.matter;
            let face=select(vec3<f32>(vi),vec3<f32>(vi)+vec3(1.0),rd>vec3(0.0))*edge+reg.origin.xyz;
            let distance=select((face-pos)*inv,vec3(1e30),rd==vec3(0.0));
            let dt=max(0.005,min(distance.x,min(distance.y,distance.z)));
            // Even the largest possible noise multiplier cannot make this cell
            // visible. Skip procedural detail only; the ray takes the same step.
            if gas_may_show(gm) {
                // Subcell detail rides upward with the plume. The coarse field owns
                // transport, silhouette, heat and constituent mass.
                let detail=sample.detail.x;
                let grain=sample.detail.y;
                let occupancy=sample.detail.w;
                if occupancy>0.12+grain*0.15 {
                    let shade=0.37+0.63*max(0.0,dot(normal,sun));
                    let self_shadow=sample.detail.z;
                    let dust=1.0-smoothstep(26.0,49.0,reg.origin.y+centre.y);
                    let base=mix(vec3(0.105,0.12,0.135),vec3(0.21,0.16,0.095),dust);
                    let interior_glow=field_at(gas_base,gas_pos+rd*2.5).x;
                    var inner_colour=select(vec3(0.26,0.048,0.004),vec3(0.04,0.07,0.12),reg.weapon.x>0.5);
                    if reg.weapon.x>1.5 {inner_colour=vec3(0.07,0.03,0.13);}
                    // The flame breaks into uneven hot pockets. Local phase offsets
                    // let dark soot appear between them before the whole cloud cools.
                    var fire_phase=1.0;
                    if reg.weapon.x<=0.5 {
                        // Correlated advected folds own the hot shape. Fine grain
                        // varies it without turning each cell into a yellow bead.
                        let flame_pattern=smoothstep(0.42,0.78,detail*0.80+grain*0.20);
                        let fire_end=mix(0.65,1.20,clamp((reg.source.w-24.0)/56.0,0.0,1.0));
                        fire_phase=(1.0-smoothstep(0.06,fire_end,age+(grain-0.5)*0.38))*flame_pattern;
                    }
                    let smoke=base*(0.23+shade*self_shadow*1.55)+
                        inner_colour*interior_glow*exp(-age*0.45)*fire_phase;
                    let temperature=gm.x*1.6+0.3+(detail-0.45)*0.8;
                    let energy_mottle=smoothstep(0.36,0.79,detail*0.55+grain*0.45);
                    let glow=select(smoothstep(0.7,1.18,temperature)*fire_phase,
                        smoothstep(1.15,2.55,temperature)*mix(0.08,1.0,energy_mottle),reg.weapon.x>0.5);
                    let radiance=hot_for(reg.weapon.x,select(min(temperature,2.35),temperature,reg.weapon.x>0.5));
                    let flame_light=select(0.30+shade*0.40,0.48+shade*0.52,reg.weapon.x>0.5);
                    var colour=mix(smoke,radiance*flame_light,glow);
                    if is_steam {
                        colour=mix(vec3(0.44,0.50,0.57),vec3(0.78,0.83,0.88),shade*self_shadow);
                    }
                    // Beer-Lambert extinction: a thin smoky edge stays transparent.
                    // A fixed 97% per display cell made smoke look like solid bricks.
                    // The look scales the extinction (ADR-283): p.weapon.w.
                    let density=max(0.0,occupancy-(0.12+grain*0.15));
                    let ext_scale=select(select(0.55,0.75,reg.weapon.x>0.5),0.36,is_steam);
                    let opacity=1.0-exp(-density*dt*reg.control.z*ext_scale*p.weapon.w);
                    light+=transmit*colour*opacity;transmit*=1.0-opacity;
                }
            }
            normal=vec3(0.0);
            if distance.x<=distance.y && distance.x<=distance.z {normal.x=-sign(rd.x);}
            else if distance.y<=distance.z {normal.y=-sign(rd.y);} else {normal.z=-sign(rd.z);}
            t+=dt+0.004;
        }
        bg=vec4(light+bg.rgb*transmit,1.0);
    }
    return bg;
}
