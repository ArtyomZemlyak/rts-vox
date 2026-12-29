// Exact per-display-cell samples and organic volumetric scattering helpers
// shared by compute and fragment shading.
struct Cell { flow:vec4<f32>, matter:vec4<f32> };
@group(0) @binding(4) var<storage,read> gas:array<Cell>;
const N:i32=48;

// An oblique survey can pull the orthographic near plane behind the
// camera. This added depth is for terrain. Never integrate smoke or
// choose a coarser sampling step from the extra air behind the eye.
fn plume_camera_skip(origin:vec3<f32>,rd:vec3<f32>)->f32 {
    let w=vec3(p.clip_from_world[0].w,p.clip_from_world[1].w,p.clip_from_world[2].w);
    return select(0.0,max(0.0,dot(p.camera.xyz-origin,rd)),dot(w,w)<0.25);
}

// A bright point emitter and the visible slope must agree on the first
// few decimetres of the ray. The original columns can stand above the
// reconstructed surface. Starting a raw shadow ray inside such a column
// leaves parallel black cuts even on the sun-facing bank.
fn impact_visible(ro:vec3<f32>,rd:vec3<f32>,limit:f32,actors:bool,compact:bool)->bool {
    if limit<=0.0 {return true;}
    if p.world_quality.z<=1.5 || !local_contains_safe(ro) || limit>165.0 {
        return trace_shadow_voxel(ro,rd,limit,actors);
    }
    // A compact lamp (range <= 3.2 m) can graze an entire fitted
    // crater floor. Switching back to voxel columns partway through
    // the ray projects a hard wedge from the first covered step.
    // Choose by emitter range, never by distance to a pixel.
    let contact=mix(9.0,4.0,smoothstep(.15,.80,abs(rd.y)));
    let near_len=select(min(limit,contact),limit,compact);
    if !local_contains_safe(ro+rd*near_len) {
        return trace_shadow_voxel(ro,rd,limit,actors);
    }
    if trace_local(ro,rd,near_len,true,actors).material!=0u {return false;}
    if near_len>=limit {return true;}
    return trace_shadow_voxel(ro+rd*near_len,rd,limit-near_len,actors);
}

fn visibility_potential(m:vec4<f32>)->f32 {
    return (m.w*1.1+m.y*0.22)*1.55;
}
fn gas_may_show(m:vec4<f32>)->bool {
    return visibility_potential(m)>0.12;
}
fn mat_at(base:u32,q:vec3<i32>)->vec4<f32> {
    if any(q<vec3(0)) || any(q>=vec3(N)) {return vec4(0.0);}
    return gas[base+u32(q.x+N*(q.y+N*q.z))].matter;
}
fn mat(q:vec3<i32>)->vec4<f32> {return mat_at(0u,q);}
fn field_at(base:u32,v:vec3<f32>)->vec4<f32> {
    // Outside the trilinear support every one of the eight taps is zero.
    // Reject once, before computing and bounds-checking all eight addresses.
    if any(v<=vec3(-0.5)) || any(v>=vec3(f32(N)+0.5)) {return vec4(0.0);}
    let u=v-vec3(0.5);let b=vec3<i32>(floor(u));let f=fract(u);
    return mix(mix(mix(mat_at(base,b),mat_at(base,b+vec3(1,0,0)),f.x),mix(mat_at(base,b+vec3(0,1,0)),mat_at(base,b+vec3(1,1,0)),f.x),f.y),
        mix(mix(mat_at(base,b+vec3(0,0,1)),mat_at(base,b+vec3(1,0,1)),f.x),mix(mat_at(base,b+vec3(0,1,1)),mat_at(base,b+vec3(1,1,1)),f.x),f.y),f.z);
}
// Receiver-relative support of the trilinear density field along a solar ray.
// Parallel axes either exclude the ray or impose no finite distance bound.
fn smoke_span(lo:vec3<f32>,hi:vec3<f32>,sun:vec3<f32>)->vec2<f32> {
    let parallel=abs(sun)<vec3(1.e-8);
    if any(parallel & ((lo>vec3(0.)) | (hi<vec3(0.)))) {return vec2(0.);}
    let inv=vec3(1.)/select(sun,vec3(1.),parallel);
    let a=select(min(lo*inv,hi*inv),vec3(-1.e12),parallel);
    let b=select(max(lo*inv,hi*inv),vec3(1.e12),parallel);
    return vec2(max(.25,max(a.x,max(a.y,a.z))),min(b.x,min(b.y,b.z)));
}

// Average along the occupied extent, not a fixed run of seven taps at the
// receiver. Keep the calibrated extinction per world unit (0.46 per 9 units).
fn smoke_transmission(base:u32,origin:vec4<f32>,pos:vec3<f32>,sun:vec3<f32>,
                      low:vec3<f32>,high:vec3<f32>)->f32 {
    if sun.y<=0. || origin.w<=0. {return 1.;}
    let start=pos-origin.xyz;
    let pad=vec3(.5*origin.w);
    let segment=smoke_span(low-start-pad,high-start+pad,sun);
    let chord=segment.y-segment.x;
    if chord<=0. {return 1.;}
    let count=u32(clamp(ceil(chord/max(1.,1.45*origin.w)),3.,12.));
    let stride=chord/f32(count);
    var sum=0.;
    for(var j=0u;j<count;j++){
        let t=segment.x+(f32(j)+.5)*stride;
        sum+=max(0.,field_at(base,(start+sun*t)/origin.w).w);
    }
    return exp(-sum*stride*(.46/9.));
}

fn field(v:vec3<f32>)->vec4<f32> {return field_at(0u,v);}
fn hash(q:vec3<i32>)->f32 {
    var h=u32(q.x)*73856093u^u32(q.y)*19349663u^u32(q.z)*83492791u;
    h=(h^(h>>13u))*1274126177u;return f32(h&65535u)/65535.0;
}
// Deterministic per-region 3D phase offset in [0, 1]^3 hashed from the blast
// source origin so simultaneous explosions never mirror identical curl/worley lobes.
fn plume_region_noise_offset(source_xyz:vec3<f32>)->vec3<f32> {
    let q=vec3<i32>(floor(source_xyz*2.0));
    return vec3(
        hash(q+vec3(11,23,37)),
        hash(q+vec3(53,71,89)),
        hash(q+vec3(107,131,157)),
    );
}
fn noise(v:vec3<f32>)->f32 {
    let q=vec3<i32>(floor(v));let a=fract(v);let f=a*a*(vec3(3.0)-2.0*a);
    return mix(mix(mix(hash(q),hash(q+vec3(1,0,0)),f.x),mix(hash(q+vec3(0,1,0)),hash(q+vec3(1,1,0)),f.x),f.y),
        mix(mix(hash(q+vec3(0,0,1)),hash(q+vec3(1,0,1)),f.x),mix(hash(q+vec3(0,1,1)),hash(q+vec3(1,1,1)),f.x),f.y),f.z);
}

struct DisplayCell { matter:vec4<f32>, detail:vec4<f32> };
fn display_side()->u32 {return u32(ceil(f32(N)*p.origin.w/p.charge.z));}

// Build smooth organic billow density, continuous 3D density-gradient lobe normal,
// and multi-step solar self-shadowing once per display cell (eliminating discontinuous
// per-voxel hash cutoffs and cubic 2x2x2 block quantization).
fn display_cell_at(
    gas_base:u32,
    vi:vec3<i32>,
    origin_w:f32,
    charge_z:f32,
    control_y:f32,
    weapon_x:f32,
    source_w:f32,
)->DisplayCell {
    let sample_cell=vec3<f32>(vi)+vec3(0.5);
    let centre=sample_cell*charge_z;
    let gas_pos=centre/origin_w;
    let m=field_at(gas_base,gas_pos);
    var packed_matter=vec4(m.x,0.5,0.75,visibility_potential(m));
    var detail=vec4(0.0);
    if gas_may_show(m) {
        let adv=vec3(0.0,p.weapon.y*0.85,0.0);
        let b1=noise(gas_pos*1.22-adv);
        let b2=noise(gas_pos*2.65-adv*1.45+vec3(5.7,2.3,8.1));
        let billow=0.66*b1+0.34*b2;
        detail.x=billow;
        detail.y=b2;

        // Smooth domain-border feather so plumes never clip hard against the 48^3 box.
        let border_lo=smoothstep(vec3(0.2),vec3(3.2),gas_pos);
        let border_hi=smoothstep(vec3(0.2),vec3(3.2),vec3(f32(N))-gas_pos);
        let box_fade=min(min(border_lo.x,border_hi.x),min(min(border_lo.y,border_hi.y),min(border_lo.z,border_hi.z)));

        let raw_mass=(m.w*1.12+m.y*0.24)*box_fade;
        // Soft billow erosion at plume boundaries: thin edges break into round wisps
        // while dense cores retain full body.
        let erode_lo=mix(0.24,0.06,smoothstep(0.10,0.62,raw_mass));
        var occ=raw_mass*mix(0.42,1.52,billow);
        if weapon_x<=0.5 && source_w>18.0 {
            let age=control_y/60.0;
            let late=smoothstep(0.42,1.55,age);
            occ*=mix(1.0,0.60*smoothstep(0.28,0.82,billow),late*0.78);
        }
        let soft_density=max(0.0,occ-erode_lo)*smoothstep(erode_lo*0.65,erode_lo+0.20,occ)*1.18;
        detail.w=soft_density;

        if soft_density>0.002 {
            let sun=safe_direction(p.sun.xyz);
            // Smooth 3D volumetric density gradient normal replaces cubic DDA face normals.
            let gx=field_at(gas_base,gas_pos+vec3(0.95,0.0,0.0)).w-field_at(gas_base,gas_pos-vec3(0.95,0.0,0.0)).w;
            let gy=field_at(gas_base,gas_pos+vec3(0.0,0.95,0.0)).w-field_at(gas_base,gas_pos-vec3(0.0,0.95,0.0)).w;
            let gz=field_at(gas_base,gas_pos+vec3(0.0,0.0,0.95)).w-field_at(gas_base,gas_pos-vec3(0.0,0.0,0.95)).w;
            let swirl=(vec3(b1,billow,b2)-vec3(0.5))*0.18;
            let grad=-vec3(gx,gy,gz)+swirl+vec3(0.0,0.06,0.0);
            let vol_n=grad*inverseSqrt(max(dot(grad,grad),1e-6));
            packed_matter.y=clamp(0.5+0.5*dot(vol_n,sun),0.0,1.0);
            packed_matter.z=clamp(0.5+0.5*vol_n.y,0.0,1.0);
            let tau_sun=(field_at(gas_base,gas_pos+sun*1.4).w
                +field_at(gas_base,gas_pos+sun*3.2).w
                +field_at(gas_base,gas_pos+sun*5.8).w*0.55)*0.58;
            detail.z=exp(-tau_sun);
        }
    }
    return DisplayCell(packed_matter,detail);
}
fn display_cell(vi:vec3<i32>)->DisplayCell {
    return display_cell_at(0u,vi,p.origin.w,p.charge.z,p.control.y,p.weapon.x,p.source.w);
}

fn plume_hot_radiance(weapon_x:f32,t:f32)->vec3<f32> {
    if weapon_x>1.5 {
        return mix(mix(vec3(0.05,0.03,0.09),vec3(0.55,0.25,1.1),smoothstep(0.9,1.7,t)),
            vec3(2.4,1.3,4.2),smoothstep(1.8,2.9,t));
    }
    if weapon_x>0.5 {
        return mix(mix(vec3(0.045,0.09,0.17),vec3(0.20,0.55,1.8),smoothstep(0.9,1.8,t)),
            vec3(0.45,1.65,5.2),smoothstep(2.2,3.2,t));
    }
    // High-contrast blackbody incandescence: deep crimson cracks -> molten amber ->
    // bright gold -> tight > 6.0 HDR white-gold blast heart.
    let crimson=vec3(1.05,0.035,0.003);
    let amber=vec3(3.6,0.38,0.015);
    let gold=vec3(6.2,1.95,0.16);
    let white_gold=vec3(10.5,6.8,2.6);
    return mix(
        mix(crimson,amber,smoothstep(0.75,1.45,t)),
        mix(gold,white_gold,smoothstep(2.35,3.15,t)),
        smoothstep(1.55,2.30,t),
    );
}

// Dual-lobe Henyey-Greenstein phase function (normalized, clamped for numerical safety):
// strong forward silver-lining peak toward the sun + soft back-scattering fill.
fn hg_lobe(cos_theta:f32,g:f32)->f32 {
    let g2=g*g;
    let denom=max(1.0+g2-2.0*g*cos_theta,0.04);
    return (1.0-g2)/(4.0*3.14159265*denom*sqrt(denom));
}
fn smoke_phase_sun(cos_theta:f32)->f32 {
    return 0.74*hg_lobe(cos_theta,0.62)+0.26*hg_lobe(cos_theta,-0.22);
}

// Pre-filter active battle energy sources (bolts, muzzles, flashes) against the ray
// segment [ro + rd*t0, ro + rd*t1] once per ray so empty plumes pay zero inner-loop cost.
fn plume_ray_energy_mask(ro:vec3<f32>,rd:vec3<f32>,t0:f32,t1:f32)->u32 {
    if p.energy_count.x<=0.0 {return 0u;}
    let count=min(u32(p.energy_count.x),24u);
    var mask=0u;
    for(var i=0u;i<count;i++) {
        let e=p.energy_sources[i];
        if e.energy.w<=0.0 && e.beam.w<=0.0 {continue;}
        var strength=select(e.beam.w*e.beam.w,1.0,e.energy.w>0.0);
        if e.weapon.x>2.5 {strength=e.energy.w;}
        if strength<=0.005 {continue;}
        let centre=select(e.beam.xyz,e.energy.xyz,e.energy.w>0.0);
        let proj=clamp(dot(centre-ro,rd),t0,t1);
        let closest=ro+rd*proj;
        let dsq=dot(centre-closest,centre-closest);
        let reach_sq=select(select(4200.0,32000.0,e.weapon.x>2.5),900.0,e.weapon.x>3.5);
        if dsq<reach_sq {
            mask|=(1u<<i);
        }
    }
    return mask;
}

// Only skimming lights take this path. The whole segment is shorter than
// 30 voxels. Cross every voxel face inside the active terrain window, failing
// open above/outside terrain top and ignoring unit occupancy (15) & prop masks.
fn plume_light_visible(a:vec3<f32>,b:vec3<f32>)->bool {
    let d=b-a;
    if dot(d,d)<1e-6 {return true;}
    let lo=p.terrain_origin.xyz;
    let hi=vec3(lo.x+p.terrain.x,min(lo.y+p.terrain.y,max(lo.y,p.terrain_origin.w)),lo.z+p.terrain.z);
    if any(hi<=lo) {return true;}
    let inv=1.0/select(vec3(1e-30),d,d!=vec3(0.0));
    let t0v=(lo-a)*inv;
    let t1v=(hi-a)*inv;
    let near_v=min(t0v,t1v);
    let far_v=max(t0v,t1v);
    let seg0=max(0.0,max(near_v.x,max(near_v.y,near_v.z)));
    let seg1=min(1.0,min(far_v.x,min(far_v.y,far_v.z)));
    if seg0>=seg1 {return true;}
    let p0=clamp(a+d*(seg0+1e-4),lo,hi-vec3(1e-4));
    let p1=clamp(a+d*(seg1-1e-4),lo,hi-vec3(1e-4));
    let v=p1-p0;
    let stride=vec3<i32>(sign(v));
    let dt=1.0/max(abs(v),vec3(1e-12));
    let first=select(fract(p0),1.0-fract(p0),v>vec3(0.0));
    var face=select(vec3(1e20),first*dt,abs(v)>vec3(0.0));
    var q=vec3<i32>(floor(p0));
    let end=vec3<i32>(floor(p1));
    // 30 * sqrt(3) plus endpoint cells. Fail closed near numerical ties.
    for(var step=0u;step<56u;step++) {
        let m=visible_material(q,packed_material(q).y);
        if m!=0u && m!=15u {return false;}
        if all(q==end) {return true;}
        let hit=min(face.x,min(face.y,face.z));
        let axes=face<=vec3(hit);
        q+=select(vec3(0),stride,axes);
        face+=select(vec3(0.0),dt,axes);
    }
    return false;
}

// Evaluate bounded dynamic illumination inside a smoke sample from nearby flying bolts,
// charging muzzles, and the region's own detonation flash.
fn plume_dynamic_illumination(
    mask_in:u32,
    world_pos:vec3<f32>,
    rd:vec3<f32>,
    source_xyz:vec3<f32>,
    source_w:f32,
    charge_w:f32,
    weapon_x:f32,
    age:f32,
    thinness:f32,
)->vec3<f32> {
    var dyn_light=vec3(0.0);
    // Region's own transient explosion flash illuminating the cloud interior:
    if weapon_x>=-0.2 {
        let decay=select(1.35,3.8,weapon_x>0.5);
        let pulse=exp(-age*decay);
        if pulse>0.004 {
            let gain=select(1.0,min(source_w/32.0,1.0)*min(source_w/32.0,1.0),charge_w>=0.5);
            var flash=select(vec3(3.4,0.82,0.14),vec3(0.95,1.45,2.6),weapon_x>0.5);
            if weapon_x>1.5 {flash=vec3(1.1,0.52,2.2);}
            let ds=source_xyz-world_pos;
            let dsq=dot(ds,ds);
            let dir=ds*inverseSqrt(max(dsq,1e-4));
            let phase=0.35+0.65*hg_lobe(dot(rd,dir),0.38)*3.2;
            dyn_light+=flash*(pulse*gain*165.0/(42.0+dsq))*phase*thinness;
        }
    }
    var mask=mask_in;
    while mask!=0u {
        let i=firstTrailingBit(mask);
        mask&=mask-1u;
        let e=p.energy_sources[i];
        let centre=select(e.beam.xyz,e.energy.xyz,e.energy.w>0.0);
        var strength=select(e.beam.w*e.beam.w,1.0,e.energy.w>0.0);
        if e.weapon.x>2.5 {strength=e.energy.w;}
        var tint=select(vec3(0.65,1.0,1.9),vec3(1.1,0.45,2.0),e.weapon.x>1.5);
        if e.weapon.x>2.5 {tint=select(vec3(1.8,0.95,0.32),e.control.xyz*1.8,e.control.w>0.5);}
        let delta=centre-world_pos;
        let dsq=dot(delta,delta);
        let dir=delta*inverseSqrt(max(dsq,1e-4));
        if e.weapon.x>3.5 {
            if dsq>=900.0 {continue;}
            let dist=sqrt(dsq);
            if !plume_light_visible(world_pos,centre) {continue;}
            strength*=1.0-smoothstep(22.0,30.0,dist);
        }
        let phase=0.38+0.62*hg_lobe(dot(rd,dir),0.42)*3.0;
        dyn_light+=tint*(strength*95.0/(28.0+dsq))*phase*thinness;
    }
    return dyn_light;
}

fn eval_sky_sh(n:vec3<f32>)->vec3<f32> {
    let v=vec4(n,1.0);
    let q=vec4(n.x*n.y,n.y*n.z,n.z*n.z,n.z*n.x);
    let c1=n.x*n.x-n.y*n.y;
    let r=dot(p.sky_sh[0],v)+dot(p.sky_sh[3],q)+p.sky_sh[6].x*c1;
    let g=dot(p.sky_sh[1],v)+dot(p.sky_sh[4],q)+p.sky_sh[6].y*c1;
    let b=dot(p.sky_sh[2],v)+dot(p.sky_sh[5],q)+p.sky_sh[6].z*c1;
    return max(vec3(r,g,b),vec3(0.0));
}

fn plume_hash2(q:vec2<i32>)->f32 {
    var h=u32(q.x)*374761393u+u32(q.y)*668265263u;
    h=(h^(h>>13u))*1274126177u;
    return f32((h^(h>>16u))&65535u)*(1.0/65535.0);
}

fn plume_noise2(uv:vec2<f32>)->f32 {
    let i=vec2<i32>(floor(uv));
    let f=fract(uv);
    let u=f*f*f*(f*(f*6.0-15.0)+10.0);
    let a=plume_hash2(i);
    let b=plume_hash2(i+vec2(1,0));
    let c=plume_hash2(i+vec2(0,1));
    let d=plume_hash2(i+vec2(1,1));
    return mix(mix(a,b,u.x),mix(c,d,u.x),u.y);
}

// Analytic moving cloud shadow fallback matching `cloud_light(pos)` in `gas_draw.wgsl`
// when `projected_light()` is inactive (no Bevy sun cookie decal attached).
fn plume_cloud_light(pos:vec3<f32>)->f32 {
    if p.key_rgb.w<=0.0 || p.look.y!=0.0 || !analytic_cloud_shadows() {return 1.0;}
    if p.world_quality.z>1.5 {
        let track=pos.xz+vec2(14.0,6.0)*p.world_quality.y;
        let rot=vec2(track.x*0.7986355-track.y*0.6018150,track.x*0.6018150+track.y*0.7986355);
        let banks=plume_noise2(rot*0.0016+vec2(11.9,3.8));
        let wisps=plume_noise2(track*0.0043+vec2(6.7,1.9));
        return 1.0-p.key_rgb.w*smoothstep(0.39,0.72,banks*0.74+wisps*0.26);
    }
    let uv=pos.xz+p.sun.xz*((2200.0-pos.y)/max(0.16,p.sun.y))+vec2(11.0,4.0)*p.world_quality.y;
    let uv_rot=vec2(uv.x*0.7986355-uv.y*0.6018150,uv.x*0.6018150+uv.y*0.7986355)*(1.0/2900.0);
    let cover=mix(plume_noise2(uv*(1.0/1180.0)),plume_noise2(uv_rot),0.40);
    return 1.0-p.key_rgb.w*smoothstep(0.36,0.70,cover);
}

// Unified organic volumetric smoke & fire sample shader taking resolved scene
// direct solar radiance (`sun_col`, including cloud transmittance) and upper/lower
// sky irradiance (`sky_up`, `sky_down`).
fn shade_organic_plume_sample_lit(
    sample:DisplayCell,
    gas_base:u32,
    gas_pos:vec3<f32>,
    world_pos:vec3<f32>,
    rd:vec3<f32>,
    sun:vec3<f32>,
    origin_w:f32,
    source_xyz:vec3<f32>,
    source_w:f32,
    charge_w:f32,
    weapon_x:f32,
    age:f32,
    is_steam:bool,
    light_mask:u32,
    curl_worley:vec2<f32>,
    sun_col:vec3<f32>,
    sky_up:vec3<f32>,
    sky_down:vec3<f32>,
)->vec4<f32> {
    let worley=curl_worley.x;
    let curl=curl_worley.y;
    let billow=clamp(sample.detail.x*0.52+worley*0.36+curl*0.12,0.0,1.0);
    let fine=clamp(sample.detail.y*0.45+curl*0.55,0.0,1.0);
    // Sharp Perlin-Worley cauliflower lobe (R) + curl filament (G) outer smoke erosion:
    let lobe_cut=smoothstep(0.16,0.84,worley*0.72+curl*0.28);
    let edge_erode=mix(0.24,0.04,smoothstep(0.08,0.55,sample.detail.w));
    let density=max(0.0,sample.detail.w*mix(0.45,1.48,lobe_cut)-edge_erode*(1.0-lobe_cut));
    if density<=0.0015 {
        return vec4(0.0);
    }
    let lobe_sun=sample.matter.y*2.0-1.0;
    let lobe_up=sample.matter.z*2.0-1.0;
    let self_shadow=clamp(sample.detail.z,0.0,1.0);
    let shade=0.32+0.68*clamp(0.5+0.5*lobe_sun,0.0,1.0);

    // Beer-Powder multi-scattering + Henyey-Greenstein solar silver-lining rim:
    let cos_sun=dot(rd,sun);
    let raw_phase=smoke_phase_sun(cos_sun);
    let phase=raw_phase/(1.0+0.12*raw_phase);
    let powder=1.0-0.50*exp(-density*2.8);
    let up_w=clamp(0.5+0.5*lobe_up,0.0,1.0);
    let sky_amb=sky_up*(0.48+0.52*up_w);
    let ground_amb=sky_down*(1.0-0.82*up_w);

    // The survey ground can be tens of metres above world zero. Dust
    // remains near the foot of the plume on a plateau as in the lowlands.
    let dust=1.0-smoothstep(2.0,26.0,world_pos.y-source_xyz.y);
    // Deep charcoal-grey pyroclastic soot mantle aloft with cauliflower crevice depth,
    // transitioning to warm kicked-up earth dust near ground.
    let cavity=mix(0.58,1.08,worley);
    let soot_albedo=mix(vec3(0.036,0.040,0.047),vec3(0.115,0.094,0.070),dust)*cavity;
    let silver_lining=sun_col*self_shadow*phase*powder*1.75*exp(-density*0.58);
    let direct_lobe=sun_col*(shade*self_shadow*0.48);
    let thinness=0.35+0.65*exp(-density*1.4);
    let dyn_light=plume_dynamic_illumination(
        light_mask,world_pos,rd,source_xyz,source_w,charge_w,weapon_x,age,thinness
    );

    if is_steam {
        let steam=vec3(0.72,0.77,0.82)*(sky_amb*1.25+direct_lobe*0.85+silver_lining*1.15+dyn_light*0.65);
        return vec4(steam,density);
    }
    var inner_colour=select(vec3(0.32,0.042,0.004),vec3(0.04,0.07,0.12),weapon_x>0.5);
    if weapon_x>1.5 {inner_colour=vec3(0.07,0.03,0.13);}
    // Sharp glowing fissures peek through recessed dark soot crevices only in the denser inner core.
    let fissure=smoothstep(0.46,0.88,curl*0.58+(1.0-worley)*0.42);
    let dense_core=smoothstep(0.14,0.68,sample.detail.w);
    var fire_phase=1.0;
    if weapon_x<=0.5 {
        // Start with a hot compressed interior. Break the cooled mantle
        // into fissures only as the gas expands through its first few ticks.
        let ignition=(1.0-smoothstep(.03,.38,age))*smoothstep(.38,1.30,sample.matter.x);
        let vents=smoothstep(.37,.84,billow*.40+fissure*.60);
        let flame_pattern=mix(vents,.86+.14*fine,ignition)*dense_core;
        let fire_end=mix(0.62,1.15,clamp((source_w-24.0)/56.0,0.0,1.0));
        fire_phase=(1.0-smoothstep(0.05,fire_end,age+(fine-0.5)*0.34))*flame_pattern;
    }

    var interior_glow=0.0;
    if fire_phase>0.0 {
        interior_glow=field_at(gas_base,gas_pos+rd*2.4).x;
    }
    let smoke=soot_albedo*(sky_amb+ground_amb+direct_lobe+silver_lining+dyn_light)
        +dyn_light*0.065
        +inner_colour*interior_glow*exp(-age*0.45)*fire_phase;

    let core_heat=sample.matter.x*1.32+0.12+(fissure-0.52)*0.72;
    let temperature=select(core_heat,sample.matter.x*1.6+0.3+(billow-0.45)*0.8,weapon_x>0.5);
    let energy_mottle=smoothstep(0.36,0.79,billow*0.55+fine*0.45);
    let glow=select(smoothstep(0.95,1.65,temperature)*fire_phase,
        smoothstep(1.15,2.55,temperature)*mix(0.08,1.0,energy_mottle),weapon_x>0.5);
    let radiance=plume_hot_radiance(weapon_x,select(min(temperature,2.85),temperature,weapon_x>0.5));
    let flame_light=select(0.42+0.36*fissure+shade*0.18,0.48+shade*0.52,weapon_x>0.5);
    let colour=mix(smoke,radiance*flame_light,glow);
    return vec4(colour,density);
}

// Compute-pass entry point (`gas_plume_half.wgsl`): uses `eval_sky_sh` and
// analytic `plume_cloud_light` when `WorldSky` (`scene_sky`) is not bound.
fn shade_organic_plume_sample(
    sample:DisplayCell,
    gas_base:u32,
    gas_pos:vec3<f32>,
    world_pos:vec3<f32>,
    rd:vec3<f32>,
    sun:vec3<f32>,
    origin_w:f32,
    source_xyz:vec3<f32>,
    source_w:f32,
    charge_w:f32,
    weapon_x:f32,
    age:f32,
    is_steam:bool,
    light_mask:u32,
    curl_worley:vec2<f32>,
)->vec4<f32> {
    let use_sh=p.world_quality.z>0.5 && p.sky_sh[6].w>0.5;
    let sky_up=select(p.sky.rgb*0.75,eval_sky_sh(vec3(0.0,1.0,0.0)),use_sh);
    let sky_down=select(p.sky.rgb*vec3(0.50,0.28,0.14),eval_sky_sh(vec3(0.0,-1.0,0.0)),use_sh);
    let sun_col=p.key_rgb.rgb*(p.sun.w*plume_cloud_light(world_pos));
    return shade_organic_plume_sample_lit(
        sample,gas_base,gas_pos,world_pos,rd,sun,origin_w,
        source_xyz,source_w,charge_w,weapon_x,age,is_steam,light_mask,curl_worley,
        sun_col,sky_up,sky_down
    );
}

// Compress only the dense part of the smoke response. Scale premultiplied
// radiance with coverage so silhouettes and the half-res interior agree.
fn plume_result(light:vec3<f32>, transmit:f32, steam:bool)->vec4<f32> {
    let coverage=1.0-transmit;
    let scale=select(1.0-0.115*coverage*coverage,1.0,steam);
    return vec4(light*scale,1.0-coverage*scale);
}

// Strictly bounded Henyey-Greenstein (g = 0.62) backlit silver-lining rim on
// optically thin sunlit smoke wisps when viewing toward a low Golden/Dusk sun.
// Dense soot cores (low transmit or low sunlit rim exposure) stay dark charcoal.
fn plume_silver_lining_sun(
    rd:vec3<f32>,
    sun:vec3<f32>,
    transmit:f32,
    rim_exposure:f32,
    is_steam:bool,
    sun_col:vec3<f32>,
)->vec3<f32> {
    if rim_exposure<=0.001 || transmit<=0.05 {return vec3(0.0);}
    let cos_sun=dot(rd,sun);
    let hg=max(hg_lobe(cos_sun,0.62)-0.025,0.0);
    let phase=clamp(hg/(1.0+0.35*hg),0.0,0.88);
    if phase<=0.001 {return vec3(0.0);}
    let low_sun=1.0-smoothstep(0.18,0.62,sun.y);
    let rim_gate=smoothstep(0.06,0.42,transmit)*min(rim_exposure,0.75);
    let warm_tint=mix(vec3(0.92,0.86,0.78),vec3(1.18,0.72,0.32),low_sun);
    let strength=select(0.55,0.30,is_steam)*mix(0.65,1.35,low_sun);
    return min(sun_col*warm_tint*phase*rim_gate*strength,vec3(1.10));
}

fn plume_silver_lining(
    rd:vec3<f32>,
    sun:vec3<f32>,
    transmit:f32,
    rim_exposure:f32,
    is_steam:bool,
)->vec3<f32> {
    let sun_col=p.key_rgb.rgb*(p.sun.w*plume_cloud_light(p.camera.xyz+rd*220.0));
    return plume_silver_lining_sun(rd,sun,transmit,rim_exposure,is_steam,sun_col);
}
