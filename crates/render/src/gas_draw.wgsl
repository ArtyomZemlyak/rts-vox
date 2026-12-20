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
@group(0) @binding(15) var gi_sky_tex:texture_2d<f32>;
@group(0) @binding(16) var gi_bounce_tex:texture_2d<f32>;
@group(0) @binding(17) var plume_half_tex:texture_2d_array<f32>;
@group(0) @binding(18) var<storage,read> tile_lights:array<vec4<u32>>;
@group(0) @binding(19) var surf_half_tex:texture_2d<u32>;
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
fn flash_mask(base:vec3<f32>)->f32 {
    return 1.0-smoothstep(1.40,3.0,max(base.r,max(base.g,base.b)));
}

// No material G-buffer here. Estimate reflectance once from the opaque
// colour, never from earlier lights, gas or the refracted plasma core.
fn armor_albedo(base:vec3<f32>,n:vec3<f32>)->vec3<f32> {
    let light=0.20+0.75*max(0.0,dot(n,normalize(p.sun.xyz)));
    return clamp(base/light,vec3(0.045),vec3(0.82));
}

fn safe_direction(v:vec3<f32>)->vec3<f32> {
    return v*inverseSqrt(max(dot(v,v),1e-10));
}

fn armor_flash_response(base:vec3<f32>,n:vec3<f32>,v:vec3<f32>,l:vec3<f32>,radiance:vec3<f32>)->vec3<f32> {
    let nl=saturate(dot(n,l));
    let mask=flash_mask(base);
    if nl<=0.0 || mask<=0.001 {return vec3(0.0);}
    let h=safe_direction(l+v);
    let nh=saturate(dot(n,h));
    let nv=max(0.05,saturate(dot(n,v)));
    let vh=saturate(dot(v,h));
    let a2=0.02085136; // perceptual roughness 0.38, raised to the fourth
    let denom=1.0+nh*nh*(a2-1.0);
    let distribution=a2/(3.14159265*denom*denom);
    let fresnel=0.06+0.94*pow(1.0-vh,5.0);
    // Height-correlated Smith visibility, including the BRDF denominator.
    let visibility=0.5/(nl*sqrt(nv*nv*(1.0-a2)+a2)+nv*sqrt(nl*nl*(1.0-a2)+a2));
    let spec=min(3.2,distribution*visibility*fresnel);
    return (0.75*armor_albedo(base,n)+vec3(spec))*radiance*nl*mask;
}

// Local lighting from all live battle bolts; impact lighting stays with each
// atmosphere region. Reject negligible lights before a visibility query.
fn battle_energy_light(mask_in:u32,pos:vec3<f32>,normal:vec3<f32>,base:vec3<f32>,view_dir:vec3<f32>,armor:bool,offset:f32)->vec3<f32> {
    let count=min(u32(p.energy_count.x),24u);
    var mask=mask_in&((1u<<count)-1u);
    var light=vec3(0.0);
    while mask!=0u {
        let i=firstTrailingBit(mask);
        mask&=mask-1u;
        let e=p.energy_sources[i];
        if e.energy.w<=0.0 && e.beam.w<=0.0 {continue;}
        let centre=select(e.beam.xyz,e.energy.xyz,e.energy.w>0.0);
        let delta=centre-pos;let dist=max(length(delta),0.001);let direction=delta/dist;
        var strength=select(e.beam.w*e.beam.w,1.0,e.energy.w>0.0);
        if e.weapon.x>2.5 {strength=e.energy.w;}
        var tint=select(vec3(0.65,1.0,1.9),vec3(1.1,0.45,2.0),e.weapon.x>1.5);
        if e.weapon.x>2.5 {tint=select(vec3(1.8,0.95,0.32),e.control.xyz*1.8,e.control.w>0.5);}
        let flux=tint*strength/(60.0+dist*dist);
        var direct=base*flux*125.0*saturate(dot(normal,direction));
        if armor {direct=armor_flash_response(base,normal,view_dir,direction,flux*220.0);}
        let weight=impact_light_weight(direct);
        if weight>0.0 {
            let visible=trace_terrain(pos+normal*offset,direction,max(0.0,dist-0.25),false).material==0u;
            if visible {light+=direct*weight;}
        }
    }
    return light;
}
// Reflect the strata exposed by any cut. World anchoring keeps the same
// vein on adjacent faces, across rebakes of the local brick window and LODs.
fn bedrock(pos:vec3<f32>,variation:f32,footprint:f32)->vec3<f32> {
    let bed=pos.y+dot(pos.xz,vec2(0.055,-0.032))+4.5*(variation-0.725);
    let strata=fract(bed/84.0);
    let w=clamp(footprint/84.0,0.008,0.11);
    let cool=vec3(0.118,0.151,0.175);
    let limestone=vec3(0.35,0.316,0.255);
    let seam=1.0-smoothstep(0.054-w,0.054+w,abs(strata-0.69));
    let band=smoothstep(0.17-w,0.17+w,strata)-smoothstep(0.54-w,0.54+w,strata);
    let swatch=mix(cool,limestone,clamp(0.08+variation*0.52+band*0.32,0.0,1.0));
    let face=clamp(0.32+0.65*variation,0.0,1.0);
    let rock=mix(swatch,vec3(0.35,0.196,0.107),seam*0.57*face);
    return mix(rock,vec3(0.245,0.247,0.215),smoothstep(6.0,33.0,footprint));
}
// Keep panels in the tangent plane for all six voxel orientations.
// Thin joints lose coverage as their screen footprint grows.
fn panel_joint(uv:vec2<f32>,size:vec2<f32>,footprint:f32)->f32 {
    let edge=(0.5-abs(fract(uv/size)-0.5))*size;
    let radius=max(0.09,footprint*0.68);
    let coverage=1.0-smoothstep(0.24-radius,0.24+radius,min(edge.x,edge.y));
    return coverage*min(1.0,0.55/radius)*(1.0-smoothstep(2.0,6.0,footprint));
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
    let uv=select(select(pos.xy,pos.zy,abs(normal.x)>0.5),pos.xz,abs(normal.y)>0.5);
    if m==2u {
        let span=select(vec2(32.0,12.0),vec2(32.0,32.0),abs(normal.y)>0.5);
        let joint=panel_joint(uv,span,footprint);
        let slab=hash(vec3<i32>(vec2<i32>(floor(uv/span)),2));
        c=vec3(0.262,0.257,0.231)*(0.93+slab*0.14)*(1.0-joint*0.47);
    }
    if m==3u {
        let panel=panel_joint(uv,vec2(18.0,12.0),footprint);
        let steel=mix(vec3(0.105,0.147,0.176),vec3(0.207,0.099,0.048),smoothstep(0.76,1.21,variation)*0.63);
        c=steel*(1.0-0.47*panel);
    }
    if m==4u {c=mix(vec3(0.032,0.063,0.018),vec3(0.13,0.19,0.035),grain*0.65+variation*0.22);}
    if code==11u {c=mix(vec3(0.055,0.13,0.105),vec3(0.27,0.4,0.32),pow(grain,12.0));}
    if m==5u {
        let plank=panel_joint(uv,vec2(30.0,4.0),footprint);
        c=vec3(0.226,0.108,0.051)*(0.80+variation*0.28)*(1.0-plank*0.37);
    }
    if m==6u {c=bedrock(pos,variation,footprint);}
    if m==7u {
        let growth=clamp(variation*0.54+grain*0.17,0.0,1.0);
        c=mix(vec3(0.057,0.111,0.067),vec3(0.131,0.192,0.093),growth);
    }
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
    // Larger planes should not compete with half-cell unit markings.
    let amplitude=select(0.38,0.18,m==1u || m==2u || m==6u || m==7u || m==8u);
    c*=0.89+(grain-0.5)*amplitude+variation*0.14;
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
fn sample_voxel_gi(
    px:vec2<i32>,
    full_dims:vec2<i32>,
    pos:vec3<f32>,
    normal:vec3<f32>,
    sun:vec3<f32>,
    m:u32,
    footprint:f32,
)->VoxelGi {
    let half_dims=vec2<i32>(textureDimensions(gi_sky_tex));
    let hp_base=vec2<i32>(i32(u32(px.x)>>1u),i32(u32(px.y)>>1u));
    let odd=vec2<f32>(f32(u32(px.x)&1u),f32(u32(px.y)&1u))*0.5;
    let plane_tol=max(1.5,1.5*footprint);
    let dist_sq_tol=max(12.0,16.0*footprint*footprint);
    var sky_acc=vec3(0.0);
    var bounce_acc=vec3(0.0);
    var w_sum=0.0;
    var fb_sky=vec3(0.0);
    var fb_bounce=vec3(0.0);
    var fb_w=0.0;
    for(var oy=0;oy<2;oy++) {
        let wy=select(1.0-odd.y,odd.y,oy==1);
        for(var ox=0;ox<2;ox++) {
            let wx=select(1.0-odd.x,odd.x,ox==1);
            let bw=wx*wy;
            let hp_k=clamp(hp_base+vec2(ox,oy),vec2(0),half_dims-vec2(1));
            let s_sky=textureLoad(gi_sky_tex,hp_k,0);
            if s_sky.w<0.5 {continue;}
            let s_bounce=textureLoad(gi_bounce_tex,hp_k,0);
            if u32(round(s_bounce.w))!=m {continue;}
            let fp_k=min(hp_k*2,full_dims-vec2(1));
            if all(fp_k==px) {
                sky_acc+=s_sky.xyz*bw;
                bounce_acc+=s_bounce.xyz*bw;
                w_sum+=bw;
                fb_sky+=s_sky.xyz;
                fb_bounce+=s_bounce.xyz;
                fb_w+=1.0;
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
        }
    }
    if w_sum>1e-4 {
        let inv_w=1.0/w_sum;
        return VoxelGi(sky_acc*inv_w,bounce_acc*inv_w);
    }
    if fb_w>1e-4 {
        let inv_fb=1.0/fb_w;
        return VoxelGi(fb_sky*inv_fb,fb_bounce*inv_fb);
    }
    // A subpixel gun barrel need not pay for a full GI march on a miss.
    if m==0u {return VoxelGi(vec3(1.0),vec3(0.0));}
    return voxel_sky_and_bounce(pos,normal,sun,m);
}
// Analytic rough sun lobe plus a soft sky reflection at grazing angles.
fn terrain_specular(m:u32,n:vec3<f32>,v:vec3<f32>,sun:vec3<f32>,direct:f32,sky:vec3<f32>,footprint:f32)->vec3<f32> {
    var lobe=vec2(10.0,0.038);
    if m==3u || m==9u || m==10u {lobe=vec2(28.0,0.22);}
    else if m==2u || m==12u {lobe=vec2(14.0,0.07);}
    else if m==6u {lobe=vec2(16.0,0.08);}
    else if m==13u || m==14u || m==16u {lobe=vec2(22.0,0.14);}
    else if m==8u {lobe=vec2(10.0,0.055);}
    else if m==4u {return vec3(0.0);}
    let nh=saturate(dot(n,safe_direction(sun+v)));
    let grazing=pow(1.0-saturate(dot(n,v)),5.0);
    let reflection=sky*grazing*saturate(reflect(-v,n).y);
    let glint=vec3(1.0,0.89,0.74)*direct*pow(nh,lobe.x);
    return (glint+reflection)*lobe.y*(1.0-smoothstep(4.0,18.0,footprint));
}

// Opaque colour is written before the mesh/sky passes. This entry point must
// never read `scene`: the attachment is still being built, not postprocessed.
@fragment fn terrain_fragment(input:In)->@location(0) vec4<f32> {
    let px=vec2<i32>(input.position.xy);
    let d=textureLoad(depth,px,0);
    if d<=0.0 {discard;}
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let opaque=p.world_from_clip*vec4(ndc,d,1.0);
    let pos=opaque.xyz/opaque.w;
    let normal=textureLoad(normals,px,0).xyz*2.0-vec3(1.0);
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
    let full_dims=vec2<i32>(textureDimensions(depth));
    let vertical_scale=length(vec3(p.clip_from_world[0].y,p.clip_from_world[1].y,p.clip_from_world[2].y));
    let footprint=2.0/(vertical_scale*f32(full_dims.y));
    let op_dy=p.world_from_clip*vec4(ndc+vec2(0.0,2.0/max(f32(full_dims.y),1.0)),d,1.0);
    let gi_footprint=max(footprint,length(op_dy.xyz/op_dy.w-pos));
    let c=surface_colour(m,pos,normal,footprint);
    var ambient=vec3(0.26,0.34,0.44)*(0.4+0.6*max(0.0,normal.y));
    var gi_bounce=vec3(0.0);
    if metric_mode==0u && !section_face {
        let gi=sample_voxel_gi(px,full_dims,pos,normal,sun,m,gi_footprint);
        ambient*=gi.sky_filter;
        gi_bounce=gi.bounce;
    }
    var lit=c*(ambient+gi_bounce+vec3(1.0,0.89,0.74)*diffuse*p.sun.w);
    if !section_face {
        let v=safe_direction(near.xyz/near.w-pos);
        lit+=terrain_specular(m,normal,v,sun,facing*visibility*p.sun.w,ambient,gi_footprint);
        lit+=c*vec3(0.06,0.042,0.025)*(1.0-saturate(normal.y));
    }
    if metric_mode==0u && !section_face && m==6u {
        // Cool indirect fill on shadowed cliff faces. Use the existing sky
        // visibility so subterranean cuts still recede.
        let sky=clamp(ambient.b*5.0,0.0,1.0);
        lit+=c*vec3(0.151,0.164,0.18)*sky*(1.0-diffuse);
    }
    if metric_mode==0u && !section_face && m==4u {
        lit+=gi_bounce*0.04;
    }
    if section_face {lit=max(lit,c*0.72);}
    let ground_albedo=clamp(c*3.6,vec3(0.12),vec3(1.0));
    if !section_face && p.weapon.x>0.5 && (p.energy.w>0.0 || p.beam.w>0.0) {
        let centre=select(p.beam.xyz,p.energy.xyz,p.energy.w>0.0);
        let delta=centre-pos;
        let strength=select(p.beam.w*p.beam.w,1.0,p.energy.w>0.0);
        let visible=trace_terrain(pos+normal*surface_offset,normalize(delta),max(0.0,length(delta)-3.0),true).material==0u;
        lit+=ground_albedo*vec3(0.65,1.0,1.9)*strength*125.0/(60.0+dot(delta,delta))
            *max(0.06,dot(normal,normalize(delta)))*select(0.04,1.0,visible);
    }
    if !section_face && p.energy_count.x>0.0 {
        let tiles_x=(u32(full_dims.x)+15u)>>4u;
        let tile_idx=(u32(px.x)>>4u)+tiles_x*(u32(px.y)>>4u);
        let surf_mask=select(0x00ffffffu,tile_lights[tile_idx].x,tile_idx<arrayLength(&tile_lights));
        if surf_mask!=0u {
            lit+=battle_energy_light(surf_mask,pos,normal,ground_albedo,vec3(0.0),false,surface_offset);
        }
    }
    // Orthographic zoom is magnification, not kilometres of extra haze.
    // Keep the existing close-view atmosphere and bound its zoom contribution.
    let fog=1.0-exp(-length(pos-near.xyz/near.w)*p.sky.w*min(1.0,250.0*vertical_scale));
    return vec4(mix(lit,p.sky.rgb,fog),1.0);
}
@fragment fn fragment(input:In)->@location(0) vec4<f32> {
    var bg=textureSampleLevel(scene,scene_sampler,input.uv,0.0);
    if u32(p.look.y)!=0u {return bg;}
    let base=bg.rgb;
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
    let px=vec2<i32>(input.position.xy);
    let full_dims=vec2<i32>(textureDimensions(depth));
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let far=p.world_from_clip*vec4(ndc,0.00001,1.0);
    let ro=near.xyz/near.w;let rd=normalize(far.xyz/far.w-ro);
    let d=textureLoad(depth,px,0);
    let d_pos=select(0.00001,d,d>0.0);
    let opaque=p.world_from_clip*vec4(ndc,d_pos,1.0);
    let maxdist=length(opaque.xyz/opaque.w-ro);
    // Reuse the voxel prepass once for base effects and every atmosphere region.
    let world_pos=opaque.xyz/opaque.w;
    let world_normal=textureLoad(normals,px,0).xyz*2.0-vec3(1.0);
    let m=raw_material(vec3<i32>(floor(world_pos-world_normal*0.08)));
    let ground=TerrainHit(maxdist,world_normal,m);
    let sun=normalize(p.sun.xyz);
    let section_face=dot(p.section.xyz,p.section.xyz)>0.5 &&
        abs(dot(world_pos,p.section.xyz)+p.section.w)<0.04 && dot(world_normal,-p.section.xyz)>0.98;
    if section_face {return bg;}
    let mesh=d>0.0 && (m==0u || m==15u);
    if mesh {
        let dy=p.world_from_clip*vec4(ndc+vec2(0.0,2.0/f32(full_dims.y)),d,1.0);
        let gi=sample_voxel_gi(px,full_dims,world_pos,world_normal,sun,0u,length(dy.xyz/dy.w-world_pos));
        let mask=flash_mask(base);
        let sky=dot(gi.sky_filter,vec3(1.0/3.0));
        var ambient=mix(1.0,mix(0.45,1.0,sky),0.65*mask);
        // Ignore the render-only occupancy of the hull itself (material 15).
        let facing=dot(world_normal,sun);
        if facing>0.05 && trace_ground_sun(world_pos+world_normal*0.25,sun,160.0).material!=0u {
            ambient*=mix(1.0,0.38,mask*smoothstep(0.05,0.32,facing));
        }
        let bounce=armor_albedo(base,world_normal)*gi.bounce*(0.85*mask);
        // Dark, metallic flanks see the horizon even when the solar lobe
        // vanishes. Keep the fill local to sky-visible, non-emissive surfaces.
        let grazing=pow(1.0-saturate(dot(world_normal,-rd)),3.0);
        let shade=1.0-smoothstep(0.01,0.22,max(base.r,max(base.g,base.b)));
        let horizon=mix(p.sky.rgb,vec3(0.16),0.55)*gi.sky_filter*(0.155+0.085*grazing);
        let fill=horizon*shade*mask*(1.0-0.65*abs(world_normal.y));
        bg=vec4(bg.rgb*ambient+bounce+fill,bg.a);
    }
    // The PBR shadow maps do not include the raymarched wall. Add the range's
    // live muzzle/bolt direct light here, using the same wall visibility as terrain.
    if p.weapon.z>0.5 && mesh {
        let centre=select(p.beam.xyz,p.energy.xyz,p.energy.w>0.0);
        let delta=centre-world_pos;let dist=length(delta);
        let pulse=select(p.beam.w*p.beam.w,1.0,p.energy.w>0.0);
        var tint=select(vec3(1.9,0.8,0.25),vec3(0.65,1.0,1.9),p.weapon.x>0.5);
        if p.weapon.x>1.5 {tint=vec3(1.1,0.45,2.0);}
        let direct=armor_flash_response(base,world_normal,-rd,safe_direction(delta),tint*pulse*220.0/(60.0+dist*dist));
        let weight=impact_light_weight(direct);
        if weight>0.0 && any(direct>vec3(LIGHT_EPSILON)) {
            let visible=trace_terrain(world_pos+world_normal*0.15,normalize(delta),max(0.0,dist-0.25),false).material==0u;
            if visible {bg=vec4(bg.rgb+direct*weight,1.0);}
        }
    }
    var tile_masks=vec4(0u);
    if p.energy_count.x>0.0 {
        let tiles_x=(u32(full_dims.x)+15u)>>4u;
        let tile_idx=(u32(px.x)>>4u)+tiles_x*(u32(px.y)>>4u);
        if tile_idx<arrayLength(&tile_lights) {
            tile_masks=tile_lights[tile_idx];
        } else {
            tile_masks=vec4(0x00ffffffu,0x00ffffffu,0x00ffffffu,0u);
        }
    }
    let mesh_light_mask=tile_masks.y;
    if p.energy_count.x>0.0 && mesh_light_mask!=0u && mesh {
        bg=vec4(bg.rgb+battle_energy_light(mesh_light_mask,world_pos,world_normal,base,-rd,true,0.15),bg.a);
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
    if effect_length>0.0 && (p.weapon.x>1.5 || (p.energy_count.x>0.0 && (p.energy_count.w<0.5 || tile_masks.z!=0u))) {
        bg=vec4(bg.rgb*(1.0-anni_absorb_masked(effect_ro,rd,effect_length,tile_masks.z)),bg.a);
    }
    if effect_length>0.0 && (p.energy_count.w<0.5 || tile_masks.z!=0u) {
        bg=vec4(bg.rgb+energy_effect_masked(effect_ro,rd,effect_length,tile_masks.z),1.0);
    }
    let region_count=min(gas_regions.count.x,8u);
    if region_count==0u {return bg;}
    let half_dims=vec2<i32>(textureDimensions(plume_half_tex));
    let hp_base=vec2<i32>(i32(u32(px.x)>>1u),i32(u32(px.y)>>1u));
    let hp_odd=vec2<f32>(f32(u32(px.x)&1u),f32(u32(px.y)&1u))*0.5;
    let vertical_scale=length(vec3(p.clip_from_world[0].y,p.clip_from_world[1].y,p.clip_from_world[2].y));
    let ortho_fp=2.0/max(vertical_scale*f32(full_dims.y),0.0001);
    let op_dy=p.world_from_clip*vec4(ndc+vec2(0.0,2.0/max(f32(full_dims.y),1.0)),max(d,0.00001),1.0);
    let px_footprint=select(ortho_fp,max(ortho_fp,length(op_dy.xyz/op_dy.w-world_pos)),d>0.0);
    let plume_depth_tol=max(1.2,2.4*px_footprint);
    var half_plume_ok=dot(p.section.xyz,p.section.xyz)<=0.5;
    if half_plume_ok {
        for(var oy=0;oy<2;oy++) {
            let wy=select(1.0-hp_odd.y,hp_odd.y,oy==1);
            if wy<=0.0 {continue;}
            for(var ox=0;ox<2;ox++) {
                let wx=select(1.0-hp_odd.x,hp_odd.x,ox==1);
                if wx<=0.0 {continue;}
                let hp_k=clamp(hp_base+vec2(ox,oy),vec2(0),half_dims-vec2(1));
                let fp_k=min(hp_k*2,full_dims-vec2(1));
                if all(fp_k==px) {continue;}
                let d_k=textureLoad(depth,fp_k,0);
                if (d<=0.0)!=(d_k<=0.0) {half_plume_ok=false;break;}
                if d>0.0 {
                    let uv_k=(vec2<f32>(fp_k)+vec2(0.5))/vec2<f32>(full_dims);
                    let ndc_k=vec2(uv_k.x*2.0-1.0,1.0-uv_k.y*2.0);
                    let near_k=p.world_from_clip*vec4(ndc_k,1.0,1.0);
                    let op_k=p.world_from_clip*vec4(ndc_k,max(d_k,0.00001),1.0);
                    let maxdist_k=length(op_k.xyz/op_k.w-near_k.xyz/near_k.w);
                    if abs(maxdist_k-maxdist)>plume_depth_tol {half_plume_ok=false;break;}
                }
            }
            if !half_plume_ok {break;}
        }
    }
    let inv=1.0/select(vec3(1e-30),rd,rd!=vec3(0.0));
    let fog_atten=exp(-ground.t*p.sky.w);
    let surf_is_mesh=(m==0u || m==15u);
    let surf_plane_tol=max(1.5,1.5*px_footprint);
    let surf_dsq_tol=max(12.0,16.0*px_footprint*px_footprint);
    var surf_w=array<f32,4>(0.0,0.0,0.0,0.0);
    var surf_fb=array<f32,4>(0.0,0.0,0.0,0.0);
    var surf_p=array<vec4<u32>,4>(vec4(0u),vec4(0u),vec4(0u),vec4(0u));
    var surf_w_sum=0.0;
    var surf_fb_sum=0.0;
    if d>0.0 && dot(p.section.xyz,p.section.xyz)<=0.5 {
        for(var oy=0;oy<2;oy++) {
            let wy=select(1.0-hp_odd.y,hp_odd.y,oy==1);
            for(var ox=0;ox<2;ox++) {
                let wx=select(1.0-hp_odd.x,hp_odd.x,ox==1);
                let bw=wx*wy;
                let k=ox+2*oy;
                let hp_k=clamp(hp_base+vec2(ox,oy),vec2(0),half_dims-vec2(1));
                let fp_k=min(hp_k*2,full_dims-vec2(1));
                if all(fp_k==px) {
                    surf_p[k]=textureLoad(surf_half_tex,hp_k,0);
                    surf_w[k]=bw;
                    surf_w_sum+=bw;
                    surf_fb[k]=1.0;
                    surf_fb_sum+=1.0;
                    continue;
                }
                let d_k=textureLoad(depth,fp_k,0);
                if d_k<=0.0 {continue;}
                let n_k=textureLoad(normals,fp_k,0).xyz*2.0-vec3(1.0);
                let ndot=dot(n_k,world_normal);
                if ndot<=0.90 {continue;}
                let uv_k=(vec2<f32>(fp_k)+vec2(0.5))/vec2<f32>(full_dims);
                let ndc_k=vec2(uv_k.x*2.0-1.0,1.0-uv_k.y*2.0);
                let op_k=p.world_from_clip*vec4(ndc_k,d_k,1.0);
                let pos_k=op_k.xyz/op_k.w;
                let delta_p=pos_k-world_pos;
                let plane_err=abs(dot(delta_p,world_normal));
                let dsq=dot(delta_p,delta_p);
                if plane_err>surf_plane_tol || dsq>surf_dsq_tol {continue;}
                let m_k=raw_material(vec3<i32>(floor(pos_k-n_k*0.08)));
                if (m_k==0u || m_k==15u)!=surf_is_mesh {continue;}
                let qual=(ndot*ndot)*(1.0-0.5*plane_err/surf_plane_tol);
                let w=bw*qual;
                surf_p[k]=textureLoad(surf_half_tex,hp_k,0);
                surf_w[k]=w;
                surf_w_sum+=w;
                surf_fb[k]=qual;
                surf_fb_sum+=qual;
            }
        }
        if surf_w_sum<=1e-4 && surf_fb_sum>1e-4 {
            surf_w=surf_fb;
            surf_w_sum=surf_fb_sum;
        }
    }
    for(var ri=0u;ri<region_count;ri++) {
        let reg=gas_regions.regions[ri];
        let is_steam=reg.weapon.x<-0.5;
        let r_comp=ri>>1u;
        let r_shift=(ri&1u)*16u;
        if d>0.0 {
            // Every surviving region contributes a soft cloud shadow. Retiring
            // regions fade their shadow together with their visible density.
            let shadow_floor=select(0.4,0.72,is_steam);
            var sh=1.0;
            if surf_w_sum>1e-4 {
                var sh_acc=0.0;
                for(var k=0;k<4;k++) {
                    if surf_w[k]>0.0 {
                        let slot=(surf_p[k][r_comp]>>r_shift)&0xffffu;
                        sh_acc+=surf_w[k]*f32(slot&0x3fffu)*(1.0/16383.0);
                    }
                }
                sh=sh_acc/surf_w_sum;
            } else {
                sh=gas_shadow_at(reg,world_pos,sun);
            }
            bg=vec4(bg.rgb*mix(1.0,shadow_floor+(1.0-shadow_floor)*sh,reg.control.z),bg.a);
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
            let ground_albedo=clamp(base/(0.22+0.70*max(0.0,dot(ground.normal,sun))),vec3(0.10),vec3(0.95));
            let direct=ground_albedo*flash*light_gain*exp(-age*decay)*reach/(110.0+dot(delta,delta))
                *max(0.05,dot(ground.normal,normalize(delta)));
            let needs_soot=ground.material!=4u && soot>0.0;
            let light_weight=impact_light_weight(direct*reg.control.z*fog_atten);
            let needs_light=light_weight>0.0;
            if needs_soot || needs_light {
                var vw_sum=0.0;
                var v_acc=0.0;
                if surf_w_sum>1e-4 {
                    for(var k=0;k<4;k++) {
                        if surf_w[k]>0.0 {
                            let slot=(surf_p[k][r_comp]>>r_shift)&0xffffu;
                            if (slot&0x4000u)!=0u {
                                vw_sum+=surf_w[k];
                                if (slot&0x8000u)!=0u {v_acc+=surf_w[k];}
                            }
                        }
                    }
                }
                var vis_f=0.0;
                if vw_sum>=0.5*surf_w_sum && vw_sum>1e-4 {
                    vis_f=v_acc/vw_sum;
                } else {
                    let visible=trace_terrain(pos+ground.normal*surface_offset,normalize(delta),max(0.0,length(delta)-5.0),true).material==0u;
                    vis_f=select(0.0,1.0,visible);
                }
                // Hot shell residue stains the surface without turning the
                // entire crater black; a fuel-free energy bolt leaves dust
                // rather than the same carbon ring.
                let soot_strength=select(0.55,0.14,reg.weapon.x>0.5);
                if needs_soot && vis_f>0.0 {bg=vec4(bg.rgb*(1.0-soot*soot_strength*reg.control.z*vis_f),bg.a);}
                lit+=direct*light_weight*mix(0.06,1.0,vis_f);
            }
            if ground.material==1u && age>0.25 && r<24.0 {
                let fissure=smoothstep(0.73,0.82,noise(pos*0.6));
                let residual=select(vec3(1.5,0.10,0.002),vec3(0.22,0.32,0.5),reg.weapon.x>0.5);
                lit+=residual*fissure*exp(-age*0.38)*(1.0-r/24.0)*p.look.x;
            }
            bg=vec4(bg.rgb+lit*reg.control.z*fog_atten,bg.a);
        }
        // Deposited impact lighting on PBR meshes, using the same wall visibility.
        if !is_steam && reg.weapon.z>0.5 && mesh {
            let delta=reg.source.xyz-world_pos;let dist=length(delta);
            var pulse=5.0*exp(-age*select(1.15,4.0,reg.weapon.x>0.5))*reg.control.z*light_gain;
            var tint=select(vec3(1.9,0.8,0.25),vec3(0.65,1.0,1.9),reg.weapon.x>0.5);
            if reg.weapon.x>1.5 {tint=vec3(1.1,0.45,2.0);pulse*=0.7;}
            let direct=armor_flash_response(base,world_normal,-rd,safe_direction(delta),tint*pulse*220.0/(60.0+dist*dist));
            let weight=impact_light_weight(direct);
            if weight>0.0 && any(direct>vec3(LIGHT_EPSILON)) {
                var vw_sum=0.0;
                var v_acc=0.0;
                if surf_w_sum>1e-4 {
                    for(var k=0;k<4;k++) {
                        if surf_w[k]>0.0 {
                            let slot=(surf_p[k][r_comp]>>r_shift)&0xffffu;
                            if (slot&0x4000u)!=0u {
                                vw_sum+=surf_w[k];
                                if (slot&0x8000u)!=0u {v_acc+=surf_w[k];}
                            }
                        }
                    }
                }
                var vis_f=0.0;
                if vw_sum>=0.5*surf_w_sum && vw_sum>1e-4 {
                    vis_f=v_acc/vw_sum;
                } else {
                    let visible=trace_terrain(world_pos+world_normal*0.15,normalize(delta),max(0.0,dist-0.25),false).material==0u;
                    vis_f=select(0.0,1.0,visible);
                }
                if vis_f>0.0 {bg=vec4(bg.rgb+direct*weight*vis_f,1.0);}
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
        if half_plume_ok {
            let hp00=clamp(hp_base,vec2(0),half_dims-vec2(1));
            let hp10=clamp(hp_base+vec2(1,0),vec2(0),half_dims-vec2(1));
            let hp01=clamp(hp_base+vec2(0,1),vec2(0),half_dims-vec2(1));
            let hp11=clamp(hp_base+vec2(1,1),vec2(0),half_dims-vec2(1));
            let s00=textureLoad(plume_half_tex,hp00,i32(ri),0);
            let s10=textureLoad(plume_half_tex,hp10,i32(ri),0);
            let s01=textureLoad(plume_half_tex,hp01,i32(ri),0);
            let s11=textureLoad(plume_half_tex,hp11,i32(ri),0);
            let samp=mix(mix(s00,s10,hp_odd.x),mix(s01,s11,hp_odd.x),hp_odd.y);
            bg=vec4(samp.xyz+bg.rgb*samp.w,1.0);
            continue;
        }
        var light=vec3(0.0);var transmit=1.0;
        let edge=reg.charge.z;
        var normal=vec3(0.0,1.0,0.0);
        let side=reg.offsets.w;
        let gas_base=reg.offsets.x;
        let display_base=reg.offsets.y;
        let reg_cells=max(vec3(1),vec3<i32>(round(vec3(f32(N)*reg.origin.w/edge))));
        let ro_rel=ro-reg.origin.xyz;
        for(var step_i=0;step_i<360;step_i++) {
            let rem=end-t;
            if rem<=1e-4 || transmit<0.012 {break;}
            let sample_t=min(t+min(0.002,0.5*rem),end);
            let pos_rel=ro_rel+rd*sample_t;
            let vi=clamp(vec3<i32>(floor(pos_rel/edge)),vec3(0),reg_cells-vec3(1));
            let centre=(vec3<f32>(vi)+vec3(0.5))*edge;
            let gas_pos=centre/reg.origin.w;
            var sample:DisplayCell;
            if side>0u && side<=64u && all(vi>=vec3(0)) && all(vi<vec3(i32(side))) {
                let cell=vec3<u32>(vi);sample=display[display_base+cell.x+side*(cell.y+side*cell.z)];
            } else {
                sample=display_cell_at(gas_base,vi,reg.origin.w,reg.charge.z,reg.control.y,reg.weapon.x,reg.source.w);
            }
            let gm=sample.matter;
            let pos_t_rel=ro_rel+rd*t;
            let face_rel=select(vec3<f32>(vi),vec3<f32>(vi)+vec3(1.0),rd>vec3(0.0))*edge;
            let distance=select((face_rel-pos_t_rel)*inv,vec3(1e30),rd==vec3(0.0));
            let dt=max(0.005,min(distance.x,min(distance.y,distance.z)));
            let opt_dt=min(dt,rem);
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
                    let opacity=1.0-exp(-density*opt_dt*reg.control.z*ext_scale*p.weapon.w);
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
