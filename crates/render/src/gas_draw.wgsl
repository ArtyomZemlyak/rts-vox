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
@group(0) @binding(15) var gi_field:texture_2d_array<f32>;
@group(0) @binding(17) var plume_half_tex:texture_2d_array<f32>;
@group(0) @binding(18) var<storage,read> tile_lights:array<vec4<u32>>;
@group(0) @binding(19) var surf_half_tex:texture_2d<u32>;
@group(0) @binding(20) var<storage,read> ground_detail:array<u32>;
// Bound exclusively in terrain_colour_layout (terrain_fragment ONLY — never fragment!).
@group(0) @binding(24) var terrain_albedo_h:texture_2d_array<f32>;
@group(0) @binding(25) var terrain_normal:texture_2d_array<f32>;
@group(0) @binding(26) var terrain_rough_ao:texture_2d_array<f32>;
@group(0) @binding(27) var terrain_macro_tread:texture_2d_array<f32>;
@group(0) @binding(28) var terrain_pbr_sampler:sampler;
@group(0) @binding(34) var range_ground_tex:texture_2d_array<f32>;

// Shared WorldSky uniform bound in both terrain_colour_layout and composite_layout.
@group(0) @binding(38) var<uniform> scene_sky:WorldSky;
// Shared 6-level distant `[min_y, max_y]` pyramid bound in terrain_colour_layout and composite_layout.
@group(0) @binding(41) var<storage,read> distant_mip:array<u32>;

struct DistantMip6Layout {
    valid:bool,
    d0:vec2<u32>,
    d1:vec2<u32>,
    d2:vec2<u32>,
    d3:vec2<u32>,
    d4:vec2<u32>,
    d5:vec2<u32>,
    o1:u32,
    o2:u32,
    o3:u32,
    o4:u32,
    o5:u32,
};

fn distant_mip6_layout(cols:vec2<u32>)->DistantMip6Layout {
    let d0=(cols+vec2(1u))>>vec2(1u);
    let d1=(d0+vec2(1u))>>vec2(1u);
    let d2=(d1+vec2(1u))>>vec2(1u);
    let d3=(d2+vec2(1u))>>vec2(1u);
    let d4=(d3+vec2(1u))>>vec2(1u);
    let d5=(d4+vec2(1u))>>vec2(1u);
    let o1=d0.x*d0.y;
    let o2=o1+d1.x*d1.y;
    let o3=o2+d2.x*d2.y;
    let o4=o3+d3.x*d3.y;
    let o5=o4+d4.x*d4.y;
    let total=o5+d5.x*d5.y;
    let valid=cols.x>0u && cols.y>0u && arrayLength(&distant_mip)>=total;
    return DistantMip6Layout(valid,d0,d1,d2,d3,d4,d5,o1,o2,o3,o4,o5);
}

fn distant_mip6_word(lay:DistantMip6Layout,level:u32,q:vec2<u32>)->u32 {
    let shift=level+1u;
    let qt=q>>vec2(shift);
    if level==0u {return distant_mip[qt.x+lay.d0.x*qt.y];}
    if level==1u {return distant_mip[lay.o1+qt.x+lay.d1.x*qt.y];}
    if level==2u {return distant_mip[lay.o2+qt.x+lay.d2.x*qt.y];}
    if level==3u {return distant_mip[lay.o3+qt.x+lay.d3.x*qt.y];}
    if level==4u {return distant_mip[lay.o4+qt.x+lay.d4.x*qt.y];}
    return distant_mip[lay.o5+qt.x+lay.d5.x*qt.y];
}

fn distant_mip6_try_skip(
    ro:vec3<f32>,
    rd:vec3<f32>,
    inv:vec3<f32>,
    t:f32,
    end:f32,
    q:vec2<i32>,
    step_xz:vec2<i32>,
    edge:f32,
    level:u32,
    cols_i:vec2<i32>,
    mip_word:u32,
    margin:f32,
)->DistantSkip {
    let shift=level+1u;
    let tile_cols=i32(1u<<shift);
    let qt=vec2<i32>(vec2<u32>(q)>>vec2(shift));
    let q_lo=qt*tile_cols;
    let q_hi=min(q_lo+vec2(tile_cols),cols_i);
    let tile_lo=vec2<f32>(q_lo)*edge;
    let tile_hi=min(vec2<f32>(q_hi)*edge,p.distant_bounds.xz);
    let exit_x=select(tile_lo.x,tile_hi.x,rd.x>0.0);
    let exit_z=select(tile_lo.y,tile_hi.y,rd.z>0.0);
    let far_x=select(1e30,(exit_x-ro.x)*inv.x,rd.x!=0.0);
    let far_z=select(1e30,(exit_z-ro.z)*inv.z,rd.z!=0.0);
    let tile_exit=min(far_x,far_z);
    let seg_exit=clamp(tile_exit,t,end);

    let max_y_raw=mip_word>>16u;
    let ray_y_enter=ro.y+rd.y*t;
    let ray_y_exit=ro.y+rd.y*seg_exit;
    let skip=max_y_raw==0u || min(ray_y_enter,ray_y_exit)>f32(max_y_raw)+margin;
    if !skip {
        return DistantSkip(0u,t,q);
    }

    let next_t=max(t,tile_exit);
    var nq=q;
    let q_max=q_hi-vec2(1);
    if far_x<far_z {
        nq.x=select(q_lo.x-1,q_hi.x,rd.x>0.0);
        var cz=clamp(i32(floor((ro.z+rd.z*next_t)/edge)),q_lo.y,q_max.y);
        if step_xz.y>0 && cz>q.y {
            if (f32(cz)*edge-ro.z)*inv.z>next_t {cz-=1;}
        } else if step_xz.y<0 && cz<q.y {
            if (f32(cz+1)*edge-ro.z)*inv.z>next_t {cz+=1;}
        }
        nq.y=select(select(min(q.y,cz),max(q.y,cz),step_xz.y>0),q.y,step_xz.y==0);
    } else if far_z<far_x {
        nq.y=select(q_lo.y-1,q_hi.y,rd.z>0.0);
        var cx=clamp(i32(floor((ro.x+rd.x*next_t)/edge)),q_lo.x,q_max.x);
        if step_xz.x>0 && cx>q.x {
            if (f32(cx)*edge-ro.x)*inv.x>next_t {cx-=1;}
        } else if step_xz.x<0 && cx<q.x {
            if (f32(cx+1)*edge-ro.x)*inv.x>next_t {cx+=1;}
        }
        nq.x=select(select(min(q.x,cx),max(q.x,cx),step_xz.x>0),q.x,step_xz.x==0);
    } else {
        nq.x=select(q_lo.x-1,q_hi.x,rd.x>0.0);
        nq.y=select(q_lo.y-1,q_hi.y,rd.z>0.0);
    }
    return DistantSkip(1u,next_t,nq);
}

fn trace_distant_hier(ro:vec3<f32>,rd:vec3<f32>,limit:f32)->TerrainHit {
    let miss=TerrainHit(limit,vec3(0.0,1.0,0.0),0u);
    if p.distant.w<0.5 {return miss;}
    let cols=vec2<u32>(p.distant.xy);
    let cols_i=vec2<i32>(cols);
    if any(cols_i<=vec2(0)) {return miss;}
    let mip6=distant_mip6_layout(cols);
    if !mip6.valid {
        return trace_distant(ro,rd,limit);
    }
    let inv=1.0/select(vec3(1e-30),rd,rd!=vec3(0.0));
    let a=min(-ro*inv,(p.distant_bounds.xyz-ro)*inv);
    let b=max(-ro*inv,(p.distant_bounds.xyz-ro)*inv);
    var t=max(0.0,max(a.x,max(a.y,a.z)));
    let end=min(limit,min(b.x,min(b.y,b.z)));
    if t>=end {return miss;}
    let edge=p.distant.z;
    let mip_margin=select(0.0,distant_headroom(edge),p.world_quality.x>0.5)+0.01;
    let step_xz=vec2<i32>(
        select(select(-1,1,rd.x>0.0),0,rd.x==0.0),
        select(select(-1,1,rd.z>0.0),0,rd.z==0.0),
    );
    let init_pos=ro+rd*(t+min(0.004,0.5*(end-t)));
    var q=clamp(vec2<i32>(floor(init_pos.xz/edge)),vec2(0),cols_i-vec2(1));
    var mip_level=2u;
    for(var j=0;j<2048;j++) {
        let col_rem=end-t;
        if col_rem<=1e-4 || any(q<vec2(0)) || any(q>=cols_i) {break;}
        let col_lo=vec2<f32>(q)*edge;
        let col_hi=min(col_lo+vec2(edge),p.distant_bounds.xz);
        let probe_xz=clamp(
            ro.xz+rd.xz*(t+min(0.004,0.5*col_rem)),
            col_lo+vec2(0.001),
            max(col_lo+vec2(0.001),col_hi-vec2(0.001)),
        );
        let probe_pos=vec3(probe_xz.x,ro.y+rd.y*(t+min(0.004,0.5*col_rem)),probe_xz.y);
        if local_contains(probe_pos) {
            let face=select(p.terrain_origin.xyz,p.terrain_origin.xyz+p.terrain.xyz,rd>vec3(0.0));
            let exits=select((face-ro)*inv,vec3(1e30),rd==vec3(0.0));
            if exits.x<=exits.y && exits.x<=exits.z {
                t=max(t,exits.x);
                let nx=select(i32(floor((face.x-0.001)/edge)),i32(floor((face.x+0.001)/edge)),rd.x>0.0);
                q.x=select(min(q.x-1,nx),max(q.x+1,nx),rd.x>0.0);
                let cz=i32(floor((ro.z+rd.z*t)/edge));
                q.y=select(select(min(q.y,cz),max(q.y,cz),step_xz.y>0),q.y,step_xz.y==0);
            } else if exits.z<=exits.y {
                t=max(t,exits.z);
                let nz=select(i32(floor((face.z-0.001)/edge)),i32(floor((face.z+0.001)/edge)),rd.z>0.0);
                q.y=select(min(q.y-1,nz),max(q.y+1,nz),rd.z>0.0);
                let cx=i32(floor((ro.x+rd.x*t)/edge));
                q.x=select(select(min(q.x,cx),max(q.x,cx),step_xz.x>0),q.x,step_xz.x==0);
            } else {
                t=max(t,exits.y)+max(0.005,0.002/max(abs(rd.y),1e-4));
                let cx=i32(floor((ro.x+rd.x*t)/edge));
                let cz=i32(floor((ro.z+rd.z*t)/edge));
                q.x=select(select(min(q.x,cx),max(q.x,cx),step_xz.x>0),q.x,step_xz.x==0);
                q.y=select(select(min(q.y,cz),max(q.y,cz),step_xz.y>0),q.y,step_xz.y==0);
            }
            mip_level=max(mip_level,3u);
            continue;
        }
        var skipped=false;
        for(var d=0u;d<6u;d++) {
            let mw=distant_mip6_word(mip6,mip_level,vec2<u32>(q));
            let sk=distant_mip6_try_skip(ro,rd,inv,t,end,q,step_xz,edge,mip_level,cols_i,mw,mip_margin);
            if sk.kind==1u {
                t=sk.t;
                q=sk.q;
                mip_level=min(mip_level+1u,5u);
                skipped=true;
                break;
            }
            if mip_level==0u {break;}
            mip_level-=1u;
        }
        if skipped {continue;}
        let lo=vec2<f32>(q)*edge;let hi=min(lo+vec2(edge),p.distant_bounds.xz);
        let enter_x=select(-1e30,(select(hi.x,lo.x,rd.x>0.0)-ro.x)*inv.x,rd.x!=0.0);
        let enter_z=select(-1e30,(select(hi.y,lo.y,rd.z>0.0)-ro.z)*inv.z,rd.z!=0.0);
        let far_x=select(1e30,(select(lo.x,hi.x,rd.x>0.0)-ro.x)*inv.x,rd.x!=0.0);
        let far_z=select(1e30,(select(lo.y,hi.y,rd.z>0.0)-ro.z)*inv.z,rd.z!=0.0);
        let near=vec2(enter_x,enter_z);
        let column_end=min(far_x,far_z);
        var best=miss;
        for(var k=0u;k<4u;k++) {
            let word=distant_word(vec2<u32>(q),k);
            if word.x==0u {break;}
            let y_lo=f32(word.x&65535u);
            let y_hi=f32(word.x>>16u);
            let cap=(word.y>>4u)&15u;
            if canopy_cell(vec2<u32>(lo+edge*0.5),cap) {continue;}
            let stop=min(column_end,min(end,best.t));
            if p.world_quality.x>0.5 && distant_natural(cap) && distant_natural(word.y&15u)
               && all(q>vec2(0)) && all(vec2<u32>(q)+vec2(1u)<cols)
               && stop>t && (ro.y+rd.y*t)>y_lo && y_hi-y_lo>=2.0*edge {
                if min(ro.y+rd.y*t,ro.y+rd.y*stop)>y_hi+distant_headroom(edge) {continue;}
                if visible_run(vec2<u32>(q),k,word).x==word.x {
                    let c=distant_cap(vec2<u32>(q),y_lo,y_hi,ro+rd*t,rd,stop-t,cap,cap_continuity(word));
                    if c.t> -1.5 {
                        if c.material!=0u && !local_contains(ro+rd*(t+c.t)) {best=TerrainHit(t+c.t,c.normal,c.material);}
                        continue;
                    }
                }
            }
            let ys=(vec2(y_lo,y_hi)-vec2(ro.y))*inv.y;
            let begin=max(near.x,max(near.y,min(ys.x,ys.y)));
            let finish=min(column_end,max(ys.x,ys.y));
            let hit=max(t,begin);
            let seg_end=min(min(end,best.t),finish);
            if hit>=seg_end {continue;}
            let span_rem=seg_end-hit;
            let hit_upper=select(seg_end,bitcast<f32>(bitcast<u32>(seg_end)-1u),seg_end>0.0);
            let sample_hit=min(hit+min(0.005,0.5*span_rem),hit_upper);
            var point=ro+rd*sample_hit;
            if local_contains(point) {continue;}
            if y_hi>0.0 {
                let top_inside=bitcast<f32>(bitcast<u32>(y_hi)-1u);
                point.y=clamp(point.y,y_lo,top_inside);
            }
            var normal=vec3(0.0,-sign(rd.y),0.0);
            if near.x>=near.y && near.x>=min(ys.x,ys.y) {normal=vec3(-sign(rd.x),0.0,0.0);}
            else if near.y>=min(ys.x,ys.y) {normal=vec3(0.0,0.0,-sign(rd.z));}
            best=TerrainHit(hit,normal,span_material(word,point.y));
        }
        if best.material>0u {return best;}
        if far_x<far_z {
            q.x+=step_xz.x;
            t=max(t,far_x);
        } else if far_z<far_x {
            q.y+=step_xz.y;
            t=max(t,far_z);
        } else {
            q+=step_xz;
            t=max(t,column_end);
        }
    }
    return miss;
}

fn trace_ground_sun_hier(ro:vec3<f32>,rd:vec3<f32>,limit:f32)->TerrainHit {
    // Select the interval before invoking the full fitted traversal.
    // Keep one static copy even when the backend inlines every callee.
    let near_len=mix(14.0,7.5,smoothstep(0.18,0.55,rd.y));
    let split_ray=rd.y>=0.0 && limit>near_len;
    var close=trace_local(ro,rd,select(limit,near_len,split_ray),true,false);
    if split_ray && close.material==0u {
        let far=trace_local_voxel(ro+rd*near_len,rd,limit-near_len,true,false);
        close=TerrainHit(select(limit,near_len+far.t,far.material>0u),far.normal,far.material);
    }
    if !distant_can_precede(ro,rd,close) {return close;}
    let distant=trace_distant_hier(ro,rd,close.t);
    if distant.material>0u {return distant;}
    return close;
}

fn trace_shadow_voxel_hier(ro:vec3<f32>,rd:vec3<f32>,limit:f32,actors:bool)->bool {
    let close=trace_local_voxel(ro,rd,limit,true,actors);
    if !distant_can_precede(ro,rd,close) {return close.material==0u;}
    let distant=trace_distant_hier(ro,rd,close.t);
    if distant.material>0u {return false;}
    return close.material==0u;
}
// Bound exclusively in terrain_colour_layout (terrain_fragment ONLY — never fragment!).
@group(0) @binding(39) var root_cover:texture_2d<f32>;
// Bound exclusively in composite_layout (fragment ONLY — never terrain_fragment!).
@group(0) @binding(31) var curl_worley_3d:texture_3d<f32>;
@group(0) @binding(32) var vfx_sampler:sampler;
@group(0) @binding(33) var range_sky_tex:texture_2d<f32>;

const STAMP_DIR_BASE:u32=5u;
const STAMP_GRID_BASE:u32=16389u;
const STAMP_REFS_BASE:u32=81925u;
const STAMPS_BASE:u32=147461u;
const WATER_BASE:u32=163845u;
const WATER_DATA_BASE:u32=180229u;
fn thermal_metric(cell:vec3<i32>, mode:u32, code:u32)->vec3<f32> {
    if any(cell<vec3(0)) {return vec3(0.35,0.35,0.38);}
    let total_words=arrayLength(&metric_cells)/4u;
    if total_words<=16u {return vec3(0.35,0.35,0.38);}
    let slots=total_words-16u;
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
    let total_words=arrayLength(&metric_cells)/4u;
    if code>=16u || mode==9u || total_words<=16u {return unknown;}
    let base=(total_words-16u+code)*4u;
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
    return 1.0-smoothstep(1.12,2.25,max(base.r,max(base.g,base.b)));
}

// No material G-buffer here. Estimate reflectance once from the opaque
// colour, never from earlier lights, gas or the refracted plasma core.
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
        if e.weapon.x>4.5 {
            // Village, beacon and wreck lights have a matching PointLight on PBR meshes.
            if armor {continue;}
            let r_max=max(e.weapon.z,1.0);
            if dist>=r_max {continue;}
            strength*=1.0-smoothstep(r_max*0.65,r_max,dist);
        } else if e.weapon.x>3.5 {
            if dist>=30.0 {continue;}
            strength*=1.0-smoothstep(22.0,30.0,dist);
        }
        var tint=select(vec3(0.65,1.0,1.9),vec3(1.1,0.45,2.0),e.weapon.x>1.5);
        if e.weapon.x>2.5 {tint=select(vec3(1.8,0.95,0.32),e.control.xyz*1.8,e.control.w>0.5);}
        let flux=tint*strength/(60.0+dist*dist);
        var direct=base*flux*125.0*saturate(dot(normal,direction));
        if armor {direct=armor_flash_response(base,normal,view_dir,direction,flux*220.0);}
        let weight=impact_light_weight(direct);
        if weight>0.0 {
            let origin=pos+normal*select(offset,min(offset,0.12),e.weapon.x>3.5);
            let ray=centre-origin;
            var visible=false;
            if e.weapon.x>=5.5 && !armor {
                visible=impact_visible(origin,safe_direction(ray),max(0.0,length(ray)-0.02),false,e.weapon.z<=32.);
            } else {
                visible=trace_shadow_voxel(origin,safe_direction(ray),max(0.0,length(ray)-0.02),false);
            }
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
    let steel_damage=code==10u;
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
    if m==4u {
        // Calibrated to WKM3 FoliageCards (~vec3(0.055, 0.080, 0.032) linear) without neon checkerboard.
        let needle=clamp(variation*0.55+grain*0.25,0.0,1.0);
        c=mix(vec3(0.038,0.058,0.022),vec3(0.072,0.102,0.042),needle);
    }
    if code==9u {
        let ov=ore_vein_mask(pos,0.18,vec2(17.4,5.2));
        let vein=smoothstep(0.46,0.88,ov.x);
        c=mix(vec3(0.052,0.066,0.088),vec3(0.44,0.58,0.70),vein*0.82);
    }
    if code==11u {
        let ov=ore_vein_mask(pos,0.16,vec2(29.8,13.6));
        let crystal=smoothstep(0.42,0.88,ov.x*0.78+ov.y*0.26);
        c=mix(vec3(0.042,0.088,0.072),vec3(0.18,0.64,0.46),crystal*0.84+pow(grain,10.0)*0.16);
    }
    if m==5u {
        // Calibrated to WKM3 Bark (~vec3(0.125, 0.082, 0.048) linear) with vertical bark furrows (no orange plank).
        let furrow=noise(vec3(pos.x*0.85,pos.y*0.16,pos.z*0.85));
        let bark_t=clamp(furrow*0.65+variation*0.25,0.0,1.0);
        c=mix(vec3(0.092,0.060,0.036),vec3(0.158,0.104,0.060),bark_t);
    }
    if m==6u {c=bedrock(pos,variation,footprint);}
    if m==7u {
        let growth=clamp(variation*0.54+grain*0.17,0.0,1.0);
        c=mix(vec3(0.057,0.111,0.067),vec3(0.131,0.192,0.093),growth);
    }
    if m==8u {
        c=mix(vec3(0.19,0.125,0.065),vec3(0.32,0.235,0.115),variation*0.5);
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
    if code==14u {
        let ore=ore_vein_mask(pos,0.24,vec2(3.1,8.7));
        c=mix(vec3(0.13,0.061,0.029),vec3(0.39,0.178,0.062),smoothstep(0.22,0.85,ore.y));
    }
    // Larger planes should not compete with half-cell unit markings.
    let amplitude=select(0.38,0.18,m==1u || m==2u || m==4u || m==5u || m==6u || m==7u || m==8u);
    c*=0.89+(grain-0.5)*amplitude+variation*0.14;
    if p.world_quality.x>0.5 && (earth(m) || m==4u || m==5u) {return c*mix(0.86,1.0,smoothstep(-0.2,0.92,normal.y));}
    return c*select(0.73,1.0,normal.y>0.5);
}
fn gas_shadow_at(reg:GasRegionDraw,pos:vec3<f32>,sun:vec3<f32>)->f32 {
    if reg.control.z<.001 {return 1.;}
    let k=reg.offsets.z;
    if k+5u>=arrayLength(&gas_bounds) || gas_bounds[k+3u]==0u {return 1.;}
    let lo=vec3<f32>(vec3(48u-gas_bounds[k],48u-gas_bounds[k+1u],48u-gas_bounds[k+2u]));
    let hi=vec3<f32>(vec3(gas_bounds[k+3u],gas_bounds[k+4u],gas_bounds[k+5u]));
    return smoke_transmission(reg.offsets.x,reg.origin,pos,sun,lo*reg.origin.w,hi*reg.origin.w);
}
// Two rays on the solar disk leave an alternating pattern in broad
// penumbras. A cheap visibility check avoids the more expensive plane,
// material and normal comparisons on uniform, fully shadowed or lit rock.
fn sun_transition(px:vec2<i32>,full:vec2<i32>,current:f32)->bool {
    if current>.001 && current<.999 {return true;}
    let size=vec2<i32>(textureDimensions(gi_field));
    let base=px/gi_pitch(full,size);
    for(var j=-1;j<=1;j++){
        for(var i=-1;i<=1;i++){
            let at=clamp(base+vec2(i,j),vec2(0),size-vec2(1));
            let light=textureLoad(gi_field,at,0,0).w;
            if light>.95 && abs(light-1.-current)>.1 {return true;}
        }
    }
    return false;
}

// The sun pass records two disk rays on a reduced grid. An excavation
// exposes sharp differences in the original face normals. Here use the
// reconstructed surface to reject other receivers, while keeping only
// the scalar visibility of the sun. Never reuse their sky or bounce.
fn cut_penumbra(px:vec2<i32>,full:vec2<i32>,pos:vec3<f32>,n:vec3<f32>,sun:vec3<f32>,m:u32,
    footprint:f32,current:f32)->f32 {
    let size=vec2<i32>(textureDimensions(gi_field));
    let pitch=gi_pitch(full,size);
    if pitch<2 || footprint>.88 || current<0. {return current;}
    let base=px/pitch;
    let f=vec2<f32>(px-base*pitch)/f32(pitch);
    let extent=max(.45,footprint*f32(pitch));
    var total=vec2(0.);
    for(var j=-1;j<=2;j++) {
        for(var i=-1;i<=2;i++) {
            let at=vec2(i,j);
            let d=vec2<f32>(at)-f;
            let tent=max(vec2(0.),vec2(1.)-.25*d*d);
            let w=tent.x*tent.y;
            let halfpos=base+at;
            if w<=0. || any(halfpos<vec2(0)) || any(halfpos>=size) {continue;}
            let light=textureLoad(gi_field,halfpos,0,0).w;
            if light<.95 || u32(round(textureLoad(gi_field,halfpos,1,0).w))!=m {continue;}
            let fp=min(halfpos*pitch,full-vec2(1));
            let original=textureLoad(normals,fp,0).xyz*2.-vec3(1.);
            if dot(original,sun)<= -.08 || dot(original,n)<.38 {continue;}
            let z=textureLoad(depth,fp,0);
            if z<=0. {continue;}
            let ndc=(vec2<f32>(fp)+.5)/vec2<f32>(full)*vec2(2.,-2.)+vec2(-1.,1.);
            let world=p.world_from_clip*vec4(ndc,z,1.);
            let dp=world.xyz/world.w-pos;
            let along=abs(dot(dp,n));
            let keep=(1.-smoothstep(.38,1.35,along/extent))*(1.-smoothstep(2.5,4.,length(dp)/extent));
            total+=w*w*keep*vec2(saturate(light-1.),1.);
        }
    }
    let blend=smoothstep(.86,2.4,total.y)*(1.-smoothstep(.38,.88,footprint));
    return mix(current,total.x/max(total.y,1e-6),blend);
}

fn sample_voxel_gi(
    px:vec2<i32>,
    full_dims:vec2<i32>,
    pos:vec3<f32>,
    normal:vec3<f32>,
    sun:vec3<f32>,
    m:u32,
    footprint:f32,
)->VoxelGiSun {
    return resolve_voxel_gi(px,full_dims,pos,normal,sun,m,footprint,gi_field,normals,depth);
}
fn hash2_u(q:vec2<i32>)->f32 {
    var h=u32(q.x)*374761393u+u32(q.y)*668265263u;
    h=(h^(h>>13u))*1274126177u;
    return f32((h^(h>>16u))&65535u)*(1.0/65535.0);
}

// Quintic C^2 value noise returning `(value, d_value/du, d_value/dv)` in 4 taps.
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

fn octave_fade(freq:f32,px_fp:f32)->f32 {
    return 1.0-smoothstep(0.16,0.50,px_fp*freq);
}

// The same 128x128 directory layout as PageTable on the host. A zero
// slot means there is no detail anywhere in this region of the world.
fn detail_page(base:u32,q:vec2<u32>)->u32 {
    if any(q>=vec2(128u)) {return 0u;}
    return ground_detail[base+q.x+(q.y<<7u)];
}
fn unpack_water_height(slot:u32,q:vec2<u32>)->f32 {
    if slot==0u {return 0.0;}
    let idx=((slot-1u)<<12u)+(q.x&63u)+((q.y&63u)<<6u);
    let word=ground_detail[WATER_DATA_BASE+(idx>>1u)];
    return f32((word>>((idx&1u)*16u))&65535u);
}

// The last part of the detail buffer is a bounded set of active wet windows.
// Each pair of 10 cm samples carries signed slopes, breaking foam and a bank
// contact term. Decoding 128 as zero avoids introducing a tilt at rest.
const WAVE_BASE:u32=311301u;
const WAVE_SIDE:u32=160u;
const WAVE_COUNT:u32=3u;
const WAVE_AREA:u32=WAVE_SIDE*WAVE_SIDE;
const WAVE_STRIDE:u32=4u+2u*WAVE_AREA;

fn wave_count()->u32 {
    if p.ripples[0].w<=0.0 || arrayLength(&ground_detail)<WAVE_BASE+1u+WAVE_COUNT*WAVE_STRIDE {return 0u;}
    return min(ground_detail[WAVE_BASE],WAVE_COUNT);
}

fn decode_wave(word:u32)->vec4<f32> {
    let v=vec4<f32>(unpack4xU8(word));
    // Decode before interpolation so all four channels stay exactly zero
    // in a separate pool, even on the last bit of an SSR lookup.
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

// Sediment stays anchored as ripples move across the shore.
fn bank_deposit(xz:vec2<f32>)->f32 {
    return smoothstep(0.24,0.76,noise2_grad(xz*0.063+vec2(4.3,1.7)).x);
}

// Wet dark glossy shoreline band adjacent to water volumes (`ground_detail[3u] != 0u`).
fn sample_water_wetness(pos:vec3<f32>,code:u32)->f32 {
    if arrayLength(&ground_detail)<=WATER_BASE || ground_detail[3u]==0u {
        return 0.0;
    }
    if code==4u || code==13u {
        return 0.0;
    }
    if any(pos.xz<vec2(0.0)) || any(pos.xz>=vec2(16384.0)) {return 0.0;}
    let wf=max(pos.xz*bitcast<f32>(ground_detail[3u])-vec2(0.5),vec2(0.0));
    let a=vec2<u32>(wf);
    let b=a+vec2(1u);
    let f=fract(wf);
    let page=a>>vec2(6u);
    let s00=detail_page(WATER_BASE,page);
    // A one-cell halo is reserved around the wet band for this early out.
    if s00==0u {return 0.0;}
    var s10=s00;
    var s01=s00;
    var s11=s00;
    if (b.x&63u)==0u {s10=detail_page(WATER_BASE,page+vec2(1u,0u));s11=s10;}
    if (b.y&63u)==0u {
        s01=detail_page(WATER_BASE,page+vec2(0u,1u));
        s11=detail_page(WATER_BASE,b>>vec2(6u));
    }
    let quantum=f32(1u<<(ground_detail[1u]>>8u))*(1.0/16.0);
    let h00=unpack_water_height(s00,a)*quantum;
    let h10=unpack_water_height(s10,vec2(b.x,a.y))*quantum;
    let h01=unpack_water_height(s01,vec2(a.x,b.y))*quantum;
    let h11=unpack_water_height(s11,b)*quantum;
    let max_h=max(max(h00,h10),max(h01,h11));
    if max_h<=0.05 {
        return 0.0;
    }
    // Ignore dry zero cells when interpolating water surface elevation across the bank.
    let w00=select(0.0,(1.0-f.x)*(1.0-f.y),h00>0.05);
    let w10=select(0.0,f.x*(1.0-f.y),h10>0.05);
    let w01=select(0.0,(1.0-f.x)*f.y,h01>0.05);
    let w11=select(0.0,f.x*f.y,h11>0.05);
    let w_sum=w00+w10+w01+w11;
    if w_sum<=0.02 {
        return 0.0;
    }
    let water_y=(h00*w00+h10*w10+h01*w01+h11*w11)/w_sum;
    let lateral_reach=smoothstep(0.02,0.42,w_sum);
    let porous=(code==1u || code==5u || code==7u || code==8u);
    let deposit=bank_deposit(pos.xz);
    let wick_hi=select(2.65,4.35,porous)*mix(0.42,1.18,deposit);
    let meniscus_wave=(noise2_grad(pos.xz*0.42).x-0.5)*0.42;
    let rel_y=pos.y-water_y+meniscus_wave;
    let above_fade=1.0-smoothstep(0.08,wick_hi,rel_y);
    let below_fade=smoothstep(-5.5,-0.35,rel_y);
    let base=above_fade*below_fade*lateral_reach*mix(0.36,1.0,deposit);
    var contact=0.0;
    let windows=wave_count();
    for(var i=0u;i<windows;i++) {
        let age=p.ripples[i].z;
        contact=max(contact,wave_sample(i,pos,true).w*(1.0-smoothstep(2.4,3.2,age)));
    }
    return max(base,contact*above_fade*below_fade*lateral_reach);
}

struct GroundStampSample {
    // x = pressed tread, y = displaced shoulder. Render-only, just like
    // normal_xz. Keep hover wash and fire out of the liquid mask.
    contact:vec2<f32>,
    albedo_mul:f32,
    roughness_delta:f32,
    blast_fracture:f32,
    scorch_matte:f32,
    normal_xz:vec2<f32>,
};

// Bounded O(1) spatial-grid evaluation of dynamic vehicle tread ruts, hover vortex
// disturbance rings, and persistent scorched blast craters with height & normal gating.
fn sample_ground_stamps(pos:vec3<f32>,face_n:vec3<f32>,px_fp:f32,dpos_dx_xz:vec2<f32>,dpos_dy_xz:vec2<f32>)->GroundStampSample {
    var out=GroundStampSample(vec2(0.0),1.0,0.0,0.0,0.0,vec2(0.0));
    if arrayLength(&ground_detail)<=STAMPS_BASE || ground_detail[0u]==0u {
        return out;
    }
    let n_gate=smoothstep(0.68,0.82,face_n.y);
    if n_gate<=0.001 {
        return out;
    }
    if any(pos.xz<vec2(0.0)) || any(pos.xz>=vec2(16384.0)) {return out;}
    let cell=vec2<u32>(pos.xz)>>vec2(ground_detail[4u]);
    let slot=detail_page(STAMP_DIR_BASE,cell>>vec2(3u));
    if slot==0u {return out;}
    let index=((slot-1u)<<6u)+(cell.x&7u)+((cell.y&7u)<<3u);
    let entry=ground_detail[STAMP_GRID_BASE+index];
    let count=entry&0xffu;
    if count==0u {
        return out;
    }
    let ref_start=entry>>8u;
    let lug_fade=octave_fade(0.374,px_fp);
    var darkening=0.0;
    for(var i=0u;i<count;i++) {
        let ref_idx=STAMP_REFS_BASE+ref_start+i;
        if ref_idx>=arrayLength(&ground_detail) {break;}
        let s_idx=ground_detail[ref_idx];
        let base=STAMPS_BASE+s_idx*8u;
        if base+7u>=arrayLength(&ground_detail) {continue;}
        let spos=vec3<f32>(
            bitcast<f32>(ground_detail[base]),
            bitcast<f32>(ground_detail[base+1u]),
            bitcast<f32>(ground_detail[base+2u]),
        );
        let extent=bitcast<f32>(ground_detail[base+3u]);
        let sdir=vec2<f32>(
            bitcast<f32>(ground_detail[base+4u]),
            bitcast<f32>(ground_detail[base+5u]),
        );
        let secondary=bitcast<f32>(ground_detail[base+6u]);
        let kind_str=bitcast<f32>(ground_detail[base+7u]);
        let kind=u32(floor(kind_str));
        let strength=clamp(kind_str-f32(kind),0.0,0.96);
        if strength<=0.005 {continue;}

        let dy=abs(pos.y-spos.y);
        let d_xz=pos.xz-spos.xz;

        if kind==1u {
            // Tracked vehicle compressed rut + sidewall berm + transverse tread cleats.
            let h_gate=1.0-smoothstep(0.25,0.85,dy);
            if h_gate<=0.001 {continue;}
            let perp=vec2(-sdir.y,sdir.x);
            let along=dot(d_xz,sdir);
            let across=dot(d_xz,perp);
            let abs_along=abs(along);
            let abs_across=abs(across);
            if abs_along>extent+0.8 || abs_across>secondary*1.38 {continue;}
            let w_long=1.0-smoothstep(extent*0.70,extent+0.65,abs_along);
            let w_trough=1.0-smoothstep(secondary*0.64,secondary*1.04,abs_across);
            let w=strength*h_gate*n_gate*w_long;
            var lug_dark=0.0;
            var cleat_normal=vec2(0.0);
            var tread_r_delta=-0.16*w*w_trough;
            if p.terrain_pbr.x>0.5 && p.world_quality.x>0.5 {
                // Layer 1 of `terrain_macro_tread` (`512^2` BC7) encodes U across-track
                // (symmetric about 0.5 with center split & shoulder pads) and V along-track
                // (4 repeating chevron lugs per V tile). Anchor V in world XZ along `sdir`
                // so overlapping track stamps stay phase-continuous without seam jumps.
                let inv_w=1.0/max(secondary*2.15,0.5);
                let v_scale=0.25/max(secondary*1.15,1.8);
                let tread_u=clamp(across*inv_w+0.5,0.02,0.98);
                let tread_v=dot(pos.xz,sdir)*v_scale;
                let t_ddx=vec2(dot(dpos_dx_xz,perp)*inv_w,dot(dpos_dx_xz,sdir)*v_scale);
                let t_ddy=vec2(dot(dpos_dy_xz,perp)*inv_w,dot(dpos_dy_xz,sdir)*v_scale);
                let ts=textureSampleGrad(terrain_macro_tread,terrain_pbr_sampler,vec2(tread_u,tread_v),1,t_ddx,t_ddy);
                let tn=ts.rg*2.0-vec2(1.0);
                let th=ts.b;
                let cleat_fade=octave_fade(v_scale*2.2,px_fp);
                // Depressed rubber chevron cleat grooves darken & compact damp loam (`th -> 1.0`),
                // leaving raised disturbed soil ridges between lugs (`th -> 0.0`).
                lug_dark=(0.05+0.17*th)*cleat_fade;
                cleat_normal=(perp*tn.x-sdir*tn.y)*(0.36*w_trough*cleat_fade);
                let damp_sheen=max(0.5-ts.a,0.0)*0.56;
                tread_r_delta=-(0.09+damp_sheen*cleat_fade)*w*w_trough;
            } else {
                let lug_phase=dot(pos.xz,sdir)*2.35;
                let lug_wave=sin(lug_phase);
                let lug_deriv=cos(lug_phase)*2.35*lug_fade;
                lug_dark=0.07*(0.5+0.5*lug_wave)*lug_fade;
                cleat_normal=sdir*(lug_deriv*w_trough*0.095);
            }
            let rut_dark=w*w_trough*(0.28+lug_dark);
            if rut_dark>darkening {
                darkening=rut_dark;
            }
            // Depressed trough sidewall slope + displaced soil lip + cleat relief:
            let wall_profile=smoothstep(secondary*0.42,secondary*0.92,abs_across)
                *(1.0-smoothstep(secondary*0.95,secondary*1.34,abs_across));
            // Overlapping stamps must not turn a stationary tread into
            // an ever brighter ridge. Fade both lobes together below a pixel.
            let resolved=1.0-smoothstep(0.55,2.1,px_fp/max(secondary,0.25));
            out.contact=max(out.contact,w*resolved*vec2(w_trough,wall_profile*(1.0-w_trough)));
            let wall_slope=sign(across)*wall_profile*0.34;
            out.normal_xz+=(perp*wall_slope+cleat_normal)*w;
            out.roughness_delta=min(out.roughness_delta,tread_r_delta);
        } else if kind==2u {
            // Hover vortex dust & light thermal scour ring (zero mechanical tread bars).
            let h_gate=1.0-smoothstep(0.25,0.85,dy);
            if h_gate<=0.001 {continue;}
            let dust_n=noise2_grad(pos.xz*0.14+spos.xz*0.037).x;
            let r=max(0.0,length(d_xz)+(dust_n-0.5)*min(2.2,extent*0.18));
            if r>extent {continue;}
            let ring=smoothstep(0.0,max(secondary,0.5),r)*(1.0-smoothstep(extent*0.52,extent,r));
            let w=strength*h_gate*n_gate*(1.0-smoothstep(extent*0.78,extent,r));
            let swirl=0.68+0.32*noise2_grad(pos.xz*0.36).x;
            darkening=max(darkening,w*(0.045+0.22*ring)*swirl);
            let r_dir=d_xz*inverseSqrt(max(r*r,0.04));
            let ripple=cos(r*1.85)*octave_fade(0.30,px_fp)*ring*0.22;
            out.normal_xz+=r_dir*(ripple*w);
            out.roughness_delta+=0.05*w*ring;
        } else if kind==3u {
            // Persistent scorched blast ring & radial carbonized ejecta blanket.
            let h_gate=1.0-smoothstep(2.2,4.8,dy);
            let r=length(d_xz);
            if r>extent {continue;}
            // The ring is anchored to the rim. Ash and fractured soil also
            // cover the newly exposed floor, never the roof above a blast.
            let pit=(1.0-smoothstep(0.78,1.12,r/max(secondary,0.5)))*
                (1.0-smoothstep(0.85,1.25,max(0.0,spos.y-pos.y)/max(secondary,1.0)))*
                (1.0-smoothstep(0.5,2.2,pos.y-spos.y));
            if max(h_gate,pit)<=0.001 {continue;}
            let r_dir=d_xz*inverseSqrt(max(r*r,0.04));
            let ray_n=noise2_grad(r_dir*4.2+spos.xz*0.07).x;
            let fine_n=noise2_grad(pos.xz*0.28).x;
            var ash_grit=fine_n;
            if p.terrain_pbr.x>0.5 && p.world_quality.x>0.5 {
                let grit_s=textureSampleGrad(
                    terrain_macro_tread,
                    terrain_pbr_sampler,
                    pos.xz*0.045,
                    0,
                    dpos_dx_xz*0.045,
                    dpos_dy_xz*0.045,
                );
                ash_grit=clamp(0.52*fine_n+0.48*grit_s.b,0.0,1.0);
            }
            let outer_mod=extent*mix(0.76,1.0,0.62*ray_n+0.38*ash_grit);
            let rim=smoothstep(secondary*0.38,secondary*0.98,r)*(1.0-smoothstep(secondary*1.05,max(secondary*1.12,outer_mod),r));
            let w=strength*max(h_gate*n_gate*rim,pit*(0.62+0.38*ash_grit));
            let is_energy=sdir.y>0.5;
            let soot_cap=select(0.74,0.34,is_energy)+rim*(0.08+0.10*ray_n);
            darkening=max(darkening,w*soot_cap*(0.68+0.32*ash_grit));
            out.blast_fracture=max(out.blast_fracture,max(pit,w));
            out.scorch_matte=max(out.scorch_matte,w*select(1.0,0.65,is_energy));
            out.normal_xz+=r_dir*((ash_grit-0.5)*0.16*w*octave_fade(0.28,px_fp));
            out.roughness_delta+=0.16*w;
        }
    }
    out.albedo_mul=1.0-clamp(darkening,0.0,0.82);
    out.normal_xz=clamp(out.normal_xz,vec2(-0.48),vec2(0.48));
    return out;
}

struct TerrainPbr {
    albedo:vec3<f32>,
    normal:vec3<f32>,
    roughness:f32,
    f0:f32,
    ao:f32,
    crevice:f32,
    micro_shadow:f32,
    film:f32,
};

struct WorldDerivs {
    dpos_dx:vec3<f32>,
    dpos_dy:vec3<f32>,
};

struct PbrLayerSample {
    albedo:vec3<f32>,
    height:f32,
    normal_xy:vec2<f32>,
    roughness:f32,
    ao:f32,
    wet_bias:f32,
};

// Exact analytical tangent-plane screen derivatives via column steps on world_from_clip.
// Immune to silhouette depth-jump mip spikes and Naga uniformity restrictions.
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

fn terrain_splat_eligible(code:u32)->bool {
    // Horizontal concrete pads (code==2u && face_n.y>=0.78) enter planar PBR layer 10u
    // and height-splat organically with adjacent grass/earth; vertical concrete walls
    // are kept crisp in evaluate_terrain_pbr & planar_neighbor_material.
    return code==1u || code==2u || code==6u || code==7u || code==8u
        || ore_material(code) || code==12u || code==13u;
}

fn layer_inv_scale(layer:u32)->f32 {
    let base=p.terrain_pbr.w*48.0;
    if layer==13u {return 1.0/60.0;}
    if layer==4u || layer==8u || layer==9u || layer==10u || layer==11u {return base*(1.0/36.0);}
    if layer==5u {return base*(1.0/56.0);}
    if layer==6u {return base*(1.0/64.0);}
    if layer==7u {return base*(1.0/58.0);}
    if layer==2u {return base*(1.0/40.0);}
    return base*(1.0/48.0);
}

// Low valley floors (Caldera) expose extrusive rock. Deep cuts below
// upland ground level expose the same dark basement in quarry walls.
fn volcanic_mass(y:f32,macro_g:f32)->f32 {
    let datum=max(0.0,p.terrain_wrap.w-1.0);
    let lowland=1.0-smoothstep(42.0,190.0,datum);
    let cut=smoothstep(24.0,128.0,datum-y+(0.5-macro_g)*62.0);
    let outcrop=smoothstep(12.0,115.0,y-datum+(0.5-macro_g)*58.0);
    return max(cut,lowland*(0.68+0.32*outcrop));
}

fn voxel_to_terrain_layer(code:u32,macro_g:f32,canopy_w:f32,water_near:f32)->u32 {
    if code==1u {
        if canopy_w>0.55 {return 2u;}
        if water_near>0.35 {return 3u;}
        return 0u;
    }
    if code==7u {
        return select(1u,2u,canopy_w>0.42);
    }
    if code==8u {
        // Keep sandy shores & open sand beds visually distinct from grey road gravel.
        return select(4u,3u,water_near>0.12);
    }
    if code==2u {return 10u;}
    if code==6u {return select(6u,7u,p.terrain_wrap.w<=43.0);}
    if ore_material(code) {return 7u;}
    if code==12u {return 10u;}
    if code==13u {return 11u;}
    return 0u;
}

fn sample_pbr_layer(layer:u32,uv:vec2<f32>,ddx:vec2<f32>,ddy:vec2<f32>)->PbrLayerSample {
    let idx=i32(min(layer,textureNumLayers(terrain_albedo_h)-1u));
    // True Nyquist-safe footprint (1.0x for albedo, gentle +0.20 mip AA on normal/roughness)
    // eliminates subpixel texture shimmer during camera motion.
    let gx_n=ddx*1.15;
    let gy_n=ddy*1.15;
    let ah=textureSampleGrad(terrain_albedo_h,terrain_pbr_sampler,uv,idx,ddx,ddy);
    let n_xy=textureSampleGrad(terrain_normal,terrain_pbr_sampler,uv,idx,gx_n,gy_n).rg*2.0-vec2(1.0);
    let ra=textureSampleGrad(terrain_rough_ao,terrain_pbr_sampler,uv,idx,gx_n,gy_n);
    return PbrLayerSample(ah.rgb,ah.a,n_xy,clamp(ra.r,0.12,0.96),clamp(ra.g,0.45,1.0),ra.b);
}

// A stone bar can cover many repeats of the two-metre pebble scan.
// Three neighbouring lattice vertices supply coherent material patches.
// Rotate filtering axes with the sample and rotate the sampled slopes
// back. Base colour, height and roughness always choose the same rock.
fn gravel_patch(key:vec2<i32>,uv:vec2<f32>,dx:vec2<f32>,dy:vec2<f32>)->PbrLayerSample {
    let a=6.2831853*hash2_u(key+vec2(143,61));
    let axis=vec2(cos(a),sin(a));
    let turn=mat2x2<f32>(axis,vec2(-axis.y,axis.x));
    let shift=vec2(hash2_u(key),hash2_u(key+vec2(-71,191)));
    var chip=sample_pbr_layer(19u,turn*uv+shift,turn*dx,turn*dy);
    let tangent=vec2(1.,-1.);
    chip.normal_xy=(transpose(turn)*(chip.normal_xy*tangent))*tangent;
    return chip;
}

fn bar_pebbles(uv:vec2<f32>,dx:vec2<f32>,dy:vec2<f32>)->PbrLayerSample {
    let q=1.36*vec2(uv.x-.57735027*uv.y,1.15470054*uv.y);
    let cell=vec2<i32>(floor(q));
    let f=fract(q);
    let g=1.-f.x-f.y;
    let base=select(vec3(g,f),vec3(-g,vec2(1.)-f.yx),g<0.);
    let a=gravel_patch(cell+select(vec2(0),vec2(1),g<0.),uv,dx,dy);
    let b=gravel_patch(cell+vec2(1,0),uv,dx,dy);
    let c=gravel_patch(cell+vec2(0,1),uv,dx,dy);
    // Favour exposed grains near a seam. The opposite vertex vanishes
    // smoothly when crossing onto the adjacent triangle.
    let z=base*base*(.55+vec3(a.height,b.height,c.height));
    let w=z/(z.x+z.y+z.z);
    return PbrLayerSample(
        w.x*a.albedo+w.y*b.albedo+w.z*c.albedo,
        dot(w,vec3(a.height,b.height,c.height)),
        w.x*a.normal_xy+w.y*b.normal_xy+w.z*c.normal_xy,
        dot(w,vec3(a.roughness,b.roughness,c.roughness)),
        dot(w,vec3(a.ao,b.ao,c.ao)),
        dot(w,vec3(a.wet_bias,b.wet_bias,c.wet_bias)));
}

fn rot_anti_tile(v:vec2<f32>)->vec2<f32> {
    // 37-degree orthogonal rotation breaks axis-aligned wallpaper tiling on wide plains.
    return vec2(v.x*0.7986355-v.y*0.6018150,v.x*0.6018150+v.y*0.7986355);
}

fn inv_rot_anti_tile(v:vec2<f32>)->vec2<f32> {
    return vec2(v.x*0.7986355+v.y*0.6018150,-v.x*0.6018150+v.y*0.7986355);
}

// Frostbite height-based splat blend using scanned linear height in albedo_h.a.
fn height_alpha(a:f32,b:f32,weight_b:f32,blend_depth:f32)->f32 {
    let wb=clamp(weight_b,0.0,1.0);
    let wa=1.0-wb;
    let ha=a+wa;
    let hb=b+wb;
    let ma=max(ha,hb)-blend_depth;
    let ba=max(ha-ma,0.0);
    let bb=max(hb-ma,0.0);
    return bb/max(ba+bb,1e-4);
}

fn height_blend_pbr(a:PbrLayerSample,b:PbrLayerSample,weight_b:f32,blend_depth:f32)->PbrLayerSample {
    return lerp_layer(a,b,height_alpha(a.height,b.height,weight_b,blend_depth));
}

fn lerp_layer(a:PbrLayerSample,b:PbrLayerSample,t:f32)->PbrLayerSample {
    return PbrLayerSample(
        mix(a.albedo,b.albedo,t),
        mix(a.height,b.height,t),
        mix(a.normal_xy,b.normal_xy,t),
        mix(a.roughness,b.roughness,t),
        mix(a.ao,b.ao,t),
        mix(a.wet_bias,b.wet_bias,t),
    );
}

// 2-octave rotated/offset macro-detail breakup with strictly analytical derivatives
// (zero dpdx/dpdy in non-uniform control flow, zero %). Skips far 2nd-octave normal tap
// when px_fp > 0.85 to recover 4K texture-fetch bandwidth with zero pop.
fn sample_pbr_layer_broken(
    layer:u32,
    uv:vec2<f32>,
    ddx:vec2<f32>,
    ddy:vec2<f32>,
    macro_g:f32,
    px_fp:f32,
)->PbrLayerSample {
    let s1=sample_pbr_layer(layer,uv,ddx,ddy);
    let idx=i32(min(layer,textureNumLayers(terrain_albedo_h)-1u));
    let s2_scale=0.382;
    let uv2=rot_anti_tile(uv*s2_scale)+vec2(0.37,0.71);
    let ddx2=rot_anti_tile(ddx*s2_scale);
    let ddy2=rot_anti_tile(ddy*s2_scale);
    let ah2=textureSampleGrad(terrain_albedo_h,terrain_pbr_sampler,uv2,idx,ddx2,ddy2);
    let gx_n2=ddx2*1.15;
    let gy_n2=ddy2*1.15;
    let ra2=textureSampleGrad(terrain_rough_ao,terrain_pbr_sampler,uv2,idx,gx_n2,gy_n2);
    var n2=s1.normal_xy;
    if px_fp<=0.85 {
        let n2_raw=inv_rot_anti_tile(textureSampleGrad(terrain_normal,terrain_pbr_sampler,uv2,idx,gx_n2,gy_n2).rg*2.0-vec2(1.0));
        n2=mix(n2_raw,s1.normal_xy,smoothstep(0.55,0.85,px_fp));
    }
    let s2=PbrLayerSample(
        ah2.rgb,
        ah2.a,
        n2,
        clamp(ra2.r,0.12,0.96),
        clamp(ra2.g,0.45,1.0),
        ra2.b,
    );
    let breakup_w=clamp(0.24+0.30*smoothstep(0.20,0.80,macro_g)+0.14*smoothstep(0.45,2.4,px_fp),0.20,0.58);
    return height_blend_pbr(s1,s2,breakup_w,0.22);
}

// Height-aware column neighbor material lookup inside local_contains: reads RAW_HEIGHT
// so sloped berms and 1-voxel curbs never miss into air (accepting abs(top_y - by) <= 4),
// and accepts horizontal concrete pads/curbs while rejecting tall bunker walls.
fn planar_neighbor_material(nx:i32,by:i32,nz:i32)->u32 {
    let q=vec3(nx,by,nz);
    if local_contains(vec3<f32>(q)) && all(p.terrain.xz<=vec2(1280.0)) {
        let dims=vec3<u32>(p.terrain.xyz);
        let v=wrap_voxel(vec3<u32>(q),dims);
        let raw_w=bricks[1059200u+v.x+dims.x*v.z];
        if (raw_w&65535u)!=0u {
            let top_y=i32(raw_w&65535u)-1;
            if abs(top_y-by)<=4 {
                return (raw_w>>16u)&15u;
            }
        }
        let m0=packed_material(q).y;
        if m0==2u || m0==12u {
            let above=packed_material(vec3(nx,by+3,nz)).y;
            if above==0u || above==15u {return m0;}
            return 0u;
        }
        if m0==0u || m0==15u {
            let below=packed_material(vec3(nx,by-1,nz)).y;
            if below==2u || below==12u {return below;}
        }
        return m0;
    }
    return raw_material(q);
}

// 2x2 neighborhood material lookup with instant 1-layer fast path (~82% flat pixels = 3 taps)
// and Frostbite height-based splat blend on biome/road/concrete verge transitions.
fn sample_planar_ground(
    code:u32,
    pos:vec3<f32>,
    normal:vec3<f32>,
    derivs:WorldDerivs,
    macro_g:f32,
    canopy_w:f32,
    water_near:f32,
    px_fp:f32,
    host_share:ptr<function,f32>,
)->PbrLayerSample {
    if p.survey_grid.x>0.0 && p.world_quality.z>1.5 && natural_ground(code) && textureNumLayers(terrain_albedo_h)>=18u {
        return range_plain(pos,derivs,macro_g,canopy_w,normal);
    }
    let uv_base=vec2(pos.x,-pos.z);
    // Broaden only natural detail mips. Keep the macro tint and stamps sharp.
    let detail_filter=select(1.0,1.0+0.72*smoothstep(0.48,2.4,px_fp),natural_ground(code) && p.world_quality.z<1.5);
    let ddx_base=vec2(derivs.dpos_dx.x,-derivs.dpos_dx.z)*detail_filter;
    let ddy_base=vec2(derivs.dpos_dy.x,-derivs.dpos_dy.z)*detail_filter;
    let center_layer=voxel_to_terrain_layer(code,macro_g,canopy_w,water_near);

    var s:PbrLayerSample;
    let do_splat=natural_ground(code) || code==2u;
    if !do_splat {
        let sc=layer_inv_scale(center_layer);
        s=sample_pbr_layer(center_layer,uv_base*sc,ddx_base*sc,ddy_base*sc);
    } else {
        // Organic +-2.0 domain warp & 3.5-voxel height-aware splat stride eliminates
        // stairstep seams across concrete/road/berm <-> grass verges.
        let warp=clamp(
            noise2_grad(pos.xz*0.048+vec2(4.1,9.7)).yz*1.65+noise2_grad(pos.xz*0.16+vec2(11.3,2.7)).yz*0.55,
            vec2(-2.0),
            vec2(2.0),
        );
        let stride=3.5;
        let spos=(pos.xz+warp)/stride-vec2(0.5);
        let cell=floor(spos);
        let f=fract(spos);
        let b0=vec2<i32>(round(cell*stride));
        let b1=vec2<i32>(round((cell+vec2(1.0))*stride));
        let by=i32(floor(pos.y-normal.y*0.18));

        let m00=planar_neighbor_material(b0.x,by,b0.y);
        let m10=planar_neighbor_material(b1.x,by,b0.y);
        let m01=planar_neighbor_material(b0.x,by,b1.y);
        let m11=planar_neighbor_material(b1.x,by,b1.y);

        // Reuse the current four ground samples for a broad, continuous
        // estimate of host cover. This cannot select a mineral hit.
        if ore_material(code) && px_fp<1.6 && normal.y>.60 {
            let h00=select(0.,1.,natural_ground(m00) && !ore_material(m00));
            let h10=select(0.,1.,natural_ground(m10) && !ore_material(m10));
            let h01=select(0.,1.,natural_ground(m01) && !ore_material(m01));
            let h11=select(0.,1.,natural_ground(m11) && !ore_material(m11));
            *host_share=mix(mix(h00,h10,f.x),mix(h01,h11,f.x),f.y);
        }
        let c00=select(code,m00,terrain_splat_eligible(m00));
        let c10=select(code,m10,terrain_splat_eligible(m10));
        let c01=select(code,m01,terrain_splat_eligible(m01));
        let c11=select(code,m11,terrain_splat_eligible(m11));

        let l00=voxel_to_terrain_layer(c00,macro_g,canopy_w,water_near);
        let l10=voxel_to_terrain_layer(c10,macro_g,canopy_w,water_near);
        let l01=voxel_to_terrain_layer(c01,macro_g,canopy_w,water_near);
        let l11=voxel_to_terrain_layer(c11,macro_g,canopy_w,water_near);

        if l00==l10 && l00==l01 && l00==l11 {
            // Fast path: 1-layer with 2-octave rotated macro-detail breakup on wide natural plains.
            let sc=layer_inv_scale(l00);
            if natural_ground(code) {
                s=sample_pbr_layer_broken(l00,uv_base*sc,ddx_base*sc,ddy_base*sc,macro_g,px_fp);
            } else {
                s=sample_pbr_layer(l00,uv_base*sc,ddx_base*sc,ddy_base*sc);
            }
        } else {
            let w00=(1.0-f.x)*(1.0-f.y);
            let w10=f.x*(1.0-f.y);
            let w01=(1.0-f.x)*f.y;
            let w11=f.x*f.y;
            let la=l00;
            var wa=w00;
            var lb=255u;
            var wb=0.0;

            if l10==la {wa+=w10;} else {lb=l10;wb+=w10;}
            if l01==la {wa+=w01;}
            else if lb==255u || l01==lb {lb=l01;wb+=w01;}
            else if w01>wb {lb=l01;wb=w01;} else {wa+=w01;}
            if l11==la {wa+=w11;}
            else if lb==255u || l11==lb {lb=l11;wb+=w11;}
            else if w11>wb {lb=l11;wb=w11;} else {wa+=w11;}

            let sca=layer_inv_scale(la);
            let sa=sample_pbr_layer(la,uv_base*sca,ddx_base*sca,ddy_base*sca);
            if lb==255u || wb<=0.01 {
                s=sa;
            } else {
                let scb=layer_inv_scale(lb);
                let sb=sample_pbr_layer(lb,uv_base*scb,ddx_base*scb,ddy_base*scb);
                let blend_t=wb/max(wa+wb,1e-4);
                s=height_blend_pbr(sa,sb,blend_t,0.26);
                let has_hard=(c00==2u || c00==8u) || (c10==2u || c10==8u) || (c01==2u || c01==8u) || (c11==2u || c11==8u);
                let has_grass=c00==7u || c10==7u || c01==7u || c11==7u;
                if has_hard && has_grass {
                    // Subtle darkened dusty-gravel verge strip along concrete/road <-> grass seams (0 extra taps).
                    let verge=4.0*blend_t*(1.0-blend_t);
                    s.albedo=mix(s.albedo,s.albedo*vec3(0.76,0.72,0.64),verge*0.58);
                    s.roughness=clamp(s.roughness+verge*0.10,0.12,0.96);
                    s.ao*=1.0-verge*0.12;
                }
            }
        }
    }

    // Smoothly height-blend dry sand patches (3) into steppe loam (0) instead of a binary macro cut.
    if code==1u && canopy_w<=0.55 && water_near<=0.35 && macro_g>0.60 {
        let sc_s=layer_inv_scale(3u);
        let ss=sample_pbr_layer(3u,uv_base*sc_s,ddx_base*sc_s,ddy_base*sc_s);
        s=height_blend_pbr(s,ss,smoothstep(0.60,0.88,macro_g)*0.72,0.24);
    }
    // Separate sandy verges & dry sand shoulders (layer 3) from compacted grey road gravel (layer 4).
    if code==8u && water_near<=0.12 && (water_near>0.02 || macro_g>0.56) {
        let sc_s=layer_inv_scale(3u);
        let ss=sample_pbr_layer(3u,uv_base*sc_s,ddx_base*sc_s,ddy_base*sc_s);
        let sand_w=max(smoothstep(0.02,0.12,water_near),smoothstep(0.56,0.86,macro_g)*0.55);
        s=height_blend_pbr(s,ss,sand_w,0.22);
    }
    // Smoothly height-blend quarry basalt (7) into sedimentary rock (6) instead of a hard binary macro cut.
    if code==6u && center_layer==6u {
        let basalt=max(volcanic_mass(pos.y,macro_g),0.64*(1.0-smoothstep(0.17,0.42,macro_g)));
        if basalt>0.01 {
            let sc_b=layer_inv_scale(7u);
            let sb=sample_pbr_layer(7u,uv_base*sc_b,ddx_base*sc_b,ddy_base*sc_b);
            s=height_blend_pbr(s,sb,basalt,0.24);
        }
    }

    // Softly feather pine-needle forest floor (layer 2) around forest canopy fringes.
    if (code==7u || code==1u) && canopy_w>0.06 && canopy_w<0.62 {
        let sc_f=layer_inv_scale(2u);
        let sf=sample_pbr_layer(2u,uv_base*sc_f,ddx_base*sc_f,ddy_base*sc_f);
        let fw=smoothstep(0.06,0.52,canopy_w);
        s=height_blend_pbr(s,sf,fw,0.18);
    }
    return s;
}

struct TriplanarCliff {
    pbr:TerrainPbr,
    height:f32,
    wet_bias:f32,
};

// 2-axis vertical triplanar projection (ZY + XY) for cliffs & steep crater walls.
// Uses analytical tangent-plane gradients and tilted geological bedding warp so rock
// textures never form horizontal zebra stripes along elevation contours.
// Wall UVs use 6 m per tile. The bedding follows the ridge. Blocks break
// across it, with small secondary fractures left in the clay seams. Keep the
// macrostructure beyond the last resolved slab, including in the shadow.
fn sample_bedded_wall(layer:u32,uv:vec2<f32>,gx:vec2<f32>,gy:vec2<f32>)->PbrLayerSample {
    if layer!=13u {return sample_pbr_layer(layer,uv,gx,gy);}
    let ratio=vec2(.124,.164);
    let buttress=sample_pbr_layer(15u,uv*ratio+vec2(.34,.26),gx*ratio,gy*ratio);
    let shear=noise2_grad(uv*vec2(.27,.18)+vec2(47.6,1.3));
    let warp=vec2(.71,.34)*(shear.x-.5);
    let grad=shear.yz*vec2(.27,.18);
    let a=gx+vec2(.71,.34)*dot(grad,gx);
    let b=gy+vec2(.71,.34)*dot(grad,gy);
    let fp=max(length(a),length(b))*60.0;
    let reach=smoothstep(.71,5.1,fp);
    let beds=sample_pbr_layer(layer,uv+warp,a,b);
    let sc=vec2(.65,.72);
    let shear_b=mat2x2<f32>(vec2(.9537,.3007), vec2(-.3007,.9537));
    var block=sample_pbr_layer(17u,shear_b*((uv+warp)*sc),shear_b*(a*sc),shear_b*(b*sc));
    // OpenGL normals point along U and minus V. Conjugating the
    // inverse rotation by that Y flip yields the forward rotation.
    block.normal_xy=shear_b*block.normal_xy;
    let weight=clamp(.65+.89*(shear.x-.5)+.52*(buttress.height-.5),.27,.91);
    var result=height_blend_pbr(beds,block,weight,.36);
    if reach<1.0 {
        let scale=vec2(1.34,1.67);
        let joint=sample_pbr_layer(16u,(uv+warp)*scale,a*scale,b*scale);
        let strength=(1.0-reach)*smoothstep(.15,.80,1.02-result.height+.27*(shear.x-.5));
        result.albedo*=mix(vec3(1.),clamp(joint.albedo/vec3(.182,.138,.108),vec3(.53),vec3(1.43)),strength*.85);
        result.ao*=mix(1.,joint.ao,strength);
        result.normal_xy+=joint.normal_xy*strength*.87;
    }
    let relief=.47*buttress.height+.53*block.height;
    let cavity=smoothstep(.15,.83,relief+.15*(shear.x-.5));
    result.albedo=mix(result.albedo,buttress.albedo,reach*.42)*mix(.61,1.46,cavity);
    // Iron-rich silt in deep joints and a paler weathered crown.
    let ferric=smoothstep(.22,.71,.49*buttress.height+.51*shear.x);
    result.albedo*=mix(vec3(.89,.67,.53),vec3(1.02,1.00,.95),ferric);
    // Warp derivatives belong to the OpenGL normal as well as the mip.
    // The buttress uses its original, unwarped chart. Limit the length,
    // preserving direction even where the joint aligns with the bed.
    let uv_slope=result.normal_xy*vec2(1.,-1.);
    let mapped=uv_slope+grad*dot(vec2(.71,.34),uv_slope);
    let detail=mapped*vec2(1.,-1.)*(1.09-.44*reach)+buttress.normal_xy*.55;
    result.normal_xy=detail*inverseSqrt(1.+.82*dot(detail,detail));
    result.ao*=mix(.69,1.0,cavity);
    return result;
}

fn sample_triplanar_cliff(
    layer:u32,
    pos:vec3<f32>,
    normal:vec3<f32>,
    derivs:WorldDerivs,
    geology:vec2<f32>,
)->TriplanarCliff {
    let sc=layer_inv_scale(layer);
    let ax=abs(normal.x);
    let az=abs(normal.z);
    let wx2=ax*ax;
    let wz2=az*az;
    let wx4=wx2*wx2;
    let wz4=wz2*wz2;
    let w_sum=max(wx4+wz4,1e-5);
    let tx_w=wx4/w_sum;
    let tz_w=wz4/w_sum;

    let is_rock=layer==6u || layer==7u;
    var dip=vec2(0.0);
    var bed_y=pos.y;
    var warp=0.0;
    if is_rock || layer==13u {
        // A continuous displacement and its analytic gradient rotate bedding
        // over ~14 m blocks without seams or offsets proportional to world XZ.
        let mass=noise2_grad(pos.xz*(1.0/144.0)+vec2(7.31,13.57));
        let amplitude=select(54.0,12.0,layer==13u);
        warp=(mass.x-0.5)*amplitude;
        dip=vec2(0.07,-0.04)+mass.yz*(amplitude/144.0);
        bed_y+=dot(pos.xz,vec2(0.07,-0.04))+warp;
    }
    let row=select(1.0,-1.0,layer==13u);
    bed_y*=row;
    let dbed_dx=row*(derivs.dpos_dx.y+dot(derivs.dpos_dx.xz,dip));
    let dbed_dy=row*(derivs.dpos_dy.y+dot(derivs.dpos_dy.xz,dip));
    // A fixed 20 degree pitch per projection keeps the ledge between the
    // wall and cap in scale. Never rotate by the interpolated slope here,
    // a varying basis would drag the material across the whole mountain.
    let pitch=select(vec2(1.,0.),vec2(.9396926,.34202014),layer==13u);
    let bed_axis=vec3(dip.x,1.,dip.y)*pitch.x;

    var albedo=vec3(0.0);
    var height=0.0;
    var roughness=0.0;
    var ao=0.0;
    var wet_bias=0.0;
    var n_perturb=vec3(0.0);

    if tx_w>0.01 {
        let sx=select(-1.0,1.0,normal.x>=0.0);
        let shift=pitch.y*sx;
        let uv_x=vec2(-pos.z*sx,pitch.x*bed_y-row*shift*pos.x)*sc;
        let ddx_x=vec2(-derivs.dpos_dx.z*sx,pitch.x*dbed_dx-row*shift*derivs.dpos_dx.x)*sc;
        let ddy_x=vec2(-derivs.dpos_dy.z*sx,pitch.x*dbed_dy-row*shift*derivs.dpos_dy.x)*sc;
        let sx_samp=sample_bedded_wall(layer,uv_x,ddx_x,ddy_x);
        albedo+=sx_samp.albedo*tx_w;
        height+=sx_samp.height*tx_w;
        roughness+=sx_samp.roughness*tx_w;
        ao+=sx_samp.ao*tx_w;
        wet_bias+=sx_samp.wet_bias*tx_w;
        let up=select(vec3(0.,1.,0.),bed_axis-vec3(shift,0.,0.),layer==13u);
        n_perturb+=(vec3(0.0,0.0,-sx)*sx_samp.normal_xy.x+up*sx_samp.normal_xy.y)*tx_w;
    }
    if tz_w>0.01 {
        let sz=select(-1.0,1.0,normal.z>=0.0);
        let shift=pitch.y*sz;
        let uv_z=vec2(pos.x*sz,pitch.x*bed_y-row*shift*pos.z)*sc;
        let ddx_z=vec2(derivs.dpos_dx.x*sz,pitch.x*dbed_dx-row*shift*derivs.dpos_dx.z)*sc;
        let ddy_z=vec2(derivs.dpos_dy.x*sz,pitch.x*dbed_dy-row*shift*derivs.dpos_dy.z)*sc;
        let sz_samp=sample_bedded_wall(layer,uv_z,ddx_z,ddy_z);
        albedo+=sz_samp.albedo*tz_w;
        height+=sz_samp.height*tz_w;
        roughness+=sz_samp.roughness*tz_w;
        ao+=sz_samp.ao*tz_w;
        wet_bias+=sz_samp.wet_bias*tz_w;
        let up=select(vec3(0.,1.,0.),bed_axis-vec3(0.,0.,shift),layer==13u);
        n_perturb+=(vec3(sz,0.0,0.0)*sz_samp.normal_xy.x+up*sz_samp.normal_xy.y)*tz_w;
    }
    if is_rock || layer==13u {
        // Two oblique shear families cross the warped bedding. Suppress
        // individual seams below a pixel and break them up with scanned relief.
        let planes=vec3(bed_y+0.26*pos.x,
            dot(pos,vec3(0.82,0.29,-0.54))-0.46*warp,
            dot(pos,vec3(0.41,-0.37,0.89))+0.71*warp);
        let period=vec3(37.0,56.0,81.0);
        let gap=abs(fract((planes+(height-0.5)*2.6)/period+0.5)-0.5)*period;
        let d=min(gap.x,min(gap.y,gap.z));
        let fp=max(length(derivs.dpos_dx),length(derivs.dpos_dy));
        let aa=max(0.28,fp*0.64);
        let broken=smoothstep(0.21,0.63,0.72-height*0.57+0.27*(geology.x-0.5));
        let edge=(1.0-smoothstep(0.85-aa,0.85+aa,d))*min(1.0,1.1/aa)*broken;
        let rust=(1.0-smoothstep(0.9,3.8+aa,d))*broken*(1.0-edge)*min(1.0,3.0/aa);
        albedo*=mix(vec3(1.0),vec3(1.52,0.86,0.57),rust*geology.y);
        albedo*=1.0-0.54*edge;
        ao*=1.0-0.29*edge;
        roughness+=0.09*edge;
    }
    let tangent=n_perturb-normal*dot(normal,n_perturb);
    let n_world=safe_direction(normal+select(n_perturb*.82,tangent*.88,layer==13u));
    return TriplanarCliff(
        TerrainPbr(albedo,n_world,clamp(roughness,0.14,0.96),0.044,clamp(ao,0.48,1.0),0.0,1.0,0.),
        height,
        wet_bias,
    );
}

// Keep both steep paths on the same material selection. Only the narrow
// transition between rock types needs a second pair of projections.
fn sample_rock_face(layer:u32,pos:vec3<f32>,normal:vec3<f32>,derivs:WorldDerivs,macro_s:vec2<f32>)->TriplanarCliff {
    if layer==6u && p.world_quality.z>1.5 && textureNumLayers(terrain_albedo_h)>=18u {
        return sample_triplanar_cliff(13u,pos,normal,derivs,macro_s);
    }
    let volcanic=volcanic_mass(pos.y,macro_s.g);
    let geology=vec2(macro_s.r,0.22+0.78*volcanic);
    let basalt=select(0.0,smoothstep(0.32,0.56,volcanic+(0.5-macro_s.g)*0.46),layer==6u);
    var a=sample_triplanar_cliff(select(layer,7u,basalt>=1.0),pos,normal,derivs,geology);
    if basalt>0.0 && basalt<1.0 {
        let b=sample_triplanar_cliff(7u,pos,normal,derivs,geology);
        a.pbr.albedo=mix(a.pbr.albedo,b.pbr.albedo,basalt);
        a.pbr.normal=safe_direction(mix(a.pbr.normal,b.pbr.normal,basalt));
        a.pbr.roughness=mix(a.pbr.roughness,b.pbr.roughness,basalt);
        a.pbr.ao=mix(a.pbr.ao,b.pbr.ao,basalt);
        a.height=mix(a.height,b.height,basalt);
        a.wet_bias=mix(a.wet_bias,b.wet_bias,basalt);
    }
    return a;
}

// Decimetres. Integrate each 28 mm joint over the projected pixel interval,
// independently on X and Z so grazing views retain the resolved direction.
fn apron_finish(base:PbrLayerSample,xz:vec2<f32>,derivs:WorldDerivs)->PbrLayerSample {
    let grid=xz/60.0;
    let cell=vec2<i32>(floor(grid));
    let local=(fract(grid)-0.5)*60.0;
    let border=vec2(30.0)-abs(local);
    let footprint=max(abs(derivs.dpos_dx.xz)+abs(derivs.dpos_dy.xz),vec2(0.055));
    let half_px=0.5*footprint;
    let visibility=1.0-smoothstep(vec2(12.0),vec2(30.0),footprint);
    let overlap=min(border+half_px,vec2(0.14))-max(border-half_px,vec2(-0.14));
    let joints=clamp(overlap/footprint,vec2(0.0),vec2(1.0))*visibility;
    let joint=joints.x+joints.y-joints.x*joints.y;
    let fp=max(footprint.x,footprint.y);
    let seed=hash2_u(cell);
    let side=hash2_u(cell+vec2(41,-17));
    let grit=base.height-0.5;
    // Feather the discrete pours within a pixel of their boundary. Fine
    // effects disappear well before the projected slab is subpixel.
    let interior=clamp(border/half_px,vec2(0.0),vec2(1.0));
    let pour=interior.x*interior.y*visibility.x*visibility.y;
    let detail=1.0-smoothstep(0.8,4.0,fp);
    let drain=(1.0-smoothstep(0.0,8.0,min(border.x,border.y)))*
        smoothstep(0.22,0.84,side-0.55*grit);
    var value=1.0+(seed-0.5)*0.17-0.16*drain;
    var rough=(side-0.5)*0.16-0.065*drain;
    var chip=0.0;
    if detail>0.0 {
        chip=(1.0-smoothstep(0.55,1.8+fp,border.x+border.y+1.6*grit))*
            smoothstep(0.54,0.86,seed)*detail;
        if seed>0.89 {
            let rect=abs(local-vec2((side-0.5)*25.0,8.0))-vec2(8.0+side*7.0,5.0);
            let repair=1.0-smoothstep(-fp,fp,max(rect.x,rect.y)+grit*0.72);
            value+=(0.12-0.27*repair)*detail;
            rough+=0.05*repair*detail;
        } else if side<0.16 {
            let spill=(local-vec2((seed-0.5)*36.0,side*140.0-12.0))*vec2(0.24,0.39);
            let oil=(1.0-smoothstep(0.25,1.45,dot(spill,spill)+grit*0.91))*detail;
            value-=0.38*oil;
            rough-=0.23*oil;
        }
        // Paired scuffs traverse successive pours along service lanes.
        let lane=abs(fract((xz.x+0.12*xz.y)/97.0)-0.5)*97.0;
        let scuff=(1.0-smoothstep(0.85,2.4+fp,abs(lane-9.5)+grit))*
            smoothstep(0.18,0.68,seed+0.25*grit)*detail;
        value-=0.115*scuff;
        rough-=0.052*scuff;
    }
    var s=base;
    s.albedo*=mix(1.0,value,pour)*(1.0-0.68*joint)*(1.0-0.37*chip);
    s.roughness=clamp(s.roughness+rough*pour+0.08*joint,0.12,0.96);
    s.ao*=1.0-0.34*joint-0.18*chip;
    return s;
}

// Paint and tyre polishing on the three 14.4 m wide pads. Evaluate only
// at grade, on the concrete actually left after voxel edits.
fn range_apron(base:PbrLayerSample,xz:vec2<f32>,fp:f32)->PbrLayerSample {
    var s=base;
    let bay=clamp(round((xz.x-p.survey_apron.x)/p.survey_apron.z),-1.0,1.0);
    let dx=xz.x-p.survey_apron.x-bay*p.survey_apron.z;
    let dz=xz.y-p.survey_apron.y;
    let aa=clamp(fp*0.68,0.12,2.1);
    let wear=noise2_grad(xz/14.0).x*0.39+base.height*0.61;
    s.albedo*=vec3(0.62,0.69,0.73)*(0.72+0.52*wear);
    if abs(dx)<72.0 && dz>=0.0 && dz<p.survey_apron.w {
        let d=abs(dx);
        let dash=abs(fract(dz/37.0)-0.5)*37.0;
        let guide=max(d-0.8,dash-10.0);
        let line=max(abs(d-28.0)-0.72,abs(dz-112.0)-102.0);
        let bar=max(abs(dz-103.0)-1.5,d-28.0);
        let edge=max(abs(d-60.0)-1.3,abs(dz-112.0)-102.0);
        let paint=1.0-smoothstep(-aa,aa,min(min(guide,bar),min(line,edge)));
        let stripe=select(vec3(0.51,0.51,0.45),vec3(0.76,0.41,0.055),d>46.0 || d<2.1);
        let offset=dx+sin(dz*0.032+bay)*1.1;
        let rubber=(1.0-smoothstep(1.7,5.7+aa,abs(abs(offset)-12.8)))
            *smoothstep(0.14,0.72,wear);
        s.albedo=mix(s.albedo,stripe,paint*smoothstep(0.24,0.59,wear)*0.82);
        s.albedo*=1.0-rubber*0.63;
        s.roughness=clamp(s.roughness-rubber*0.18-paint*0.08,0.32,0.93);
    }
    return s;
}

fn evaluate_planar_pbr_sample(
    code:u32,
    pos:vec3<f32>,
    face_n:vec3<f32>,
    px_fp:f32,
    stamps:GroundStampSample,
    wet:f32,
    derivs:WorldDerivs,
    macro_g:f32,
    canopy_w:f32,
    water_near:f32,
    host_share:ptr<function,f32>,
)->PbrLayerSample {
    var samp=sample_planar_ground(code,pos,face_n,derivs,macro_g,canopy_w,water_near,px_fp,host_share);
    // Only the surviving concrete receiver owns the finish. Cut floors,
    // damaged concrete, slag and the entire blast deposit bypass it.
    if code==2u && face_n.y>=0.78 && stamps.blast_fracture==0.0 && stamps.scorch_matte==0.0 {
        samp=apron_finish(samp,pos.xz,derivs);
        if p.survey_apron.z>0.0 && abs(pos.y-(p.terrain_wrap.w-1.0))<1.0 {
            samp=range_apron(samp,pos.xz,px_fp);
        }
    }
    let uv_xz=vec2(pos.x,-pos.z);
    let ddx_xz=vec2(derivs.dpos_dx.x,-derivs.dpos_dx.z);
    let ddy_xz=vec2(derivs.dpos_dy.x,-derivs.dpos_dy.z);

    // Height-splat exposed crater mud (layer 8) & charred blast ash (layer 9).
    if stamps.blast_fracture>0.04 {
        let sc_ash=layer_inv_scale(9u);
        let ash=sample_pbr_layer(9u,uv_xz*sc_ash,ddx_xz*sc_ash,ddy_xz*sc_ash);
        // A deep deposit buries the original turf even where a tall
        // blade in the scan wins the height comparison. Keep the fine
        // height blend at the lip and leave exposed ore and rock alone.
        let a=height_alpha(samp.height,ash.height,clamp(stamps.blast_fracture*0.78,0.0,0.88),0.16);
        let soil=code==1u || code==7u || code==8u;
        let buried=select(0.,smoothstep(.42,.92,stamps.blast_fracture),
            soil && p.survey_grid.x>0. && p.world_quality.x>.5);
        samp=lerp_layer(samp,ash,max(a,buried));
    }
    if wet>0.04 {
        let sc_mud=layer_inv_scale(8u);
        let mud=sample_pbr_layer(8u,uv_xz*sc_mud,ddx_xz*sc_mud,ddy_xz*sc_mud);
        let mud_w=clamp(wet*(0.45+0.40*samp.wet_bias),0.0,0.82);
        samp=height_blend_pbr(samp,mud,mud_w,0.16);
    }
    return samp;
}

// Single screen-space depth occlusion probe using pre-projected clip coordinates
// hoisted out of the `screen_contact_shadow` loop. Returns vec3(sun_occ, mesh_occ, near_crevice_occ).
fn contact_shadow_probe(
    clip:vec4<f32>,
    sample_pos:vec3<f32>,
    origin_pos:vec3<f32>,
    v:vec3<f32>,
    t:f32,
    max_dist:f32,
    thickness:f32,
    fdims:vec2<f32>,
    full_dims:vec2<i32>,
    allow_mesh_ao:bool,
    ground_weight:f32,
)->vec3<f32> {
    if clip.w<=0.0 {return vec3(0.0);}
    let ndc_s=clip.xyz/clip.w;
    let uv_s=vec2(ndc_s.x*0.5+0.5,0.5-ndc_s.y*0.5);
    if any(uv_s<=vec2(0.002)) || any(uv_s>=vec2(0.998)) {return vec3(0.0);}
    let spx=clamp(vec2<i32>(uv_s*fdims),vec2(0),full_dims-vec2(1));
    let scene_d=textureLoad(depth,spx,0);
    if scene_d<=0.0 || scene_d<=ndc_s.z {return vec3(0.0);}
    let hit_w=p.world_from_clip*vec4(ndc_s.xy,scene_d,1.0);
    let hit_pos=hit_w.xyz/hit_w.w;
    let delta_v=dot(hit_pos-sample_pos,v);
    if delta_v<=0.12 || delta_v>=thickness {return vec3(0.0);}
    let sid=surface_material(spx);
    let is_mesh=(sid==0u || sid==15u);
    let dist_fade=1.0-smoothstep(0.55,1.0,t/max_dist);
    let thick_fade=1.0-smoothstep(thickness*0.55,thickness,delta_v);
    let base_w=dist_fade*thick_fade;
    let sun_w=base_w*select(.52*min(1.,ground_weight),1.0,is_mesh);
    let mesh_w=select(0.0,base_w,is_mesh && allow_mesh_ao);
    let hit_dist=length(hit_pos-origin_pos);
    // Crisp near-ground crevice contact AO (<= 12 world units = 1.2 m) for tracks,
    // spider claws, Walker04 footplates, and building plinths across all moods.
    let crevice_w=select(0.0,(1.0-smoothstep(1.8,12.0,hit_dist))*thick_fade,is_mesh && hit_dist<=12.0);
    return vec3(sun_w,mesh_w,crevice_w);
}

// Projected cosine-weighted solid angle of one upright box over a level
// receiver. Each horizontal edge contributes d / (2 pi) times the integral
// of 1/(h^2+d^2+s^2) along it. A visible side replaces its bottom edge
// with its top edge. Local tilt adjusts the gap at the nearest point.
// Four lanes correspond to +X, +Z, -X, -Z after folding into a quadrant.
fn box_occlusion(q:vec2<f32>,half:vec2<f32>,low:f32,high:f32)->f32 {
    let d=vec4(half-q,half+q);
    let r=half.yxyx;
    let s=q.yxyx;
    let h=select(vec4(low),vec4(high),d<vec4(0.));
    let l2=d*d+h*h;
    let t=sqrt(l2);
    let angles=atan2(2.*r*t,l2+s*s-r*r);
    return saturate(dot(d/t,angles)*.159154943);
}

const MASK_BASE:u32=WAVE_BASE+1u+WAVE_COUNT*WAVE_STRIDE;

struct BodyContact {sky:f32,joint:f32,shoulder:f32,pressure:f32};

// See gas/sky_mask/grounding.rs. One byte per 12.5 mm distance step.
// Each 32x32 grid is sampled at its vertices, including both end points.
fn sole_distance_at(start:u32,k:u32)->f32 {
    let packed=ground_detail[start+(k>>2u)];
    return f32((packed>>((k&3u)*8u))&255u)*.125;
}

fn sole_distance(profile:u32,local:vec2<f32>,half:vec2<f32>)->f32 {
    let start=MASK_BASE+16385u+ground_detail[MASK_BASE]*12u+(profile-1u)*256u;
    let xy=clamp((local/(half+vec2(24.))+vec2(1.))*15.5,vec2(0.),vec2(31.));
    let i=min(vec2<u32>(xy),vec2(30u));
    let k=i.x+i.y*32u;
    let f=xy-vec2<f32>(i);
    let lo=mix(sole_distance_at(start,k),sole_distance_at(start,k+1u),f.x);
    let hi=mix(sole_distance_at(start,k+32u),sole_distance_at(start,k+33u),f.x);
    return mix(lo,hi,f.y);
}

fn body_visibility(pos:vec3<f32>,normal:vec3<f32>,fp:f32)->BodyContact {
    if normal.y<=.43 || p.survey_grid.x<=0. || p.world_quality.z<=1.5
        || any(pos.xz<vec2(0.)) || any(pos.xz>=vec2(16384.)) { return BodyContact(1.,0.,0.,0.); }
    if arrayLength(&ground_detail)<=MASK_BASE || ground_detail[MASK_BASE]==0u {return BodyContact(1.,0.,0.,0.);}
    let tile=vec2<u32>(pos.xz)>>vec2(7u);
    let e=ground_detail[MASK_BASE+1u+tile.x+(tile.y<<7u)];
    let count=e&255u;
    var blocked=0.;
    var joint=0.;
    var shoulder=0.;
    var pressure=0.;
    for(var i=0u;i<count;i++){
        let entry=ground_detail[MASK_BASE+(e>>8u)+i];
        let b=MASK_BASE+(entry&65535u);
        let bottom=vec3(bitcast<f32>(ground_detail[b]),bitcast<f32>(ground_detail[b+1u]),bitcast<f32>(ground_detail[b+2u]));
        let height=bitcast<f32>(ground_detail[b+3u]);
        let half=vec2(bitcast<f32>(ground_detail[b+4u]),bitcast<f32>(ground_detail[b+5u]));
        let axis=vec2(bitcast<f32>(ground_detail[b+6u]),bitcast<f32>(ground_detail[b+7u]));
        let tilt=vec2(bitcast<f32>(ground_detail[b+8u]),bitcast<f32>(ground_detail[b+9u]));
        let encoded=bitcast<f32>(ground_detail[b+10u]);
        let weight=abs(encoded);
        let reach=bitcast<f32>(ground_detail[b+11u]);
        let rel=pos.xz-bottom.xz;
        let across=vec2(-axis.y,axis.x);
        let local=vec2(dot(rel,axis),dot(rel,across));
        let q=abs(local);
        let gap=length(max(q-half,vec2(0.)));
        if gap>=reach {continue;}
        let closest=clamp(local,-half,half);
        let clearance=bottom.y+dot(closest.x*axis+closest.y*across,tilt)-pos.y;
        let top=clearance+height;
        if top<=0. || clearance>=reach {continue;}
        let filter_width=.2+min(.52*fp,4.);
        let low=max(clearance,filter_width);
        let occ=box_occlusion(q,half,low,max(low,top));
        let limit=(1.-smoothstep(.64*reach,reach,max(gap,clearance)))*smoothstep(0.,filter_width,top);
        // The hull, four feet and fittings may overlap significantly. Their
        // projected solid angles must not be added as independent shadows.
        blocked=max(blocked,weight*limit*occ);
        if encoded<0. {
            // No foundation in a hollow below the floor, on a cut wall,
            // or across a newly opened crater. Keep the prism taper C1.
            let touch=(1.-smoothstep(1.8,6.,abs(clearance)))*limit;
            let profile=entry>>16u;
            if profile!=0u {
                let radius=min(clamp(.58*min(half.x,half.y),12.,24.),reach);
                if touch>.001 && gap<radius {
                    let dist=sole_distance(profile,local,half);
                    pressure=max(pressure,touch*(1.-smoothstep(1.8,radius,dist)));
                }
                continue;
            }
            let width=clamp(.34*min(half.x,half.y),5.,23.);
            let shoulder_weight=(1.-smoothstep(.23*width,width+filter_width,gap))*touch;
            shoulder=max(shoulder,shoulder_weight);
            let toe=(1.-smoothstep(.35,3.7+filter_width,gap))*touch/(1.+.10*filter_width);
            joint=max(joint,toe);
        }
    }
    let on_level=smoothstep(.75,.95,normal.y)*(1.-smoothstep(10.,28.,fp));
    return BodyContact(1.-blocked*smoothstep(.43,.88,normal.y),joint*on_level,shoulder*on_level,pressure*on_level);
}

// Graded fill is continuous across substrate boundaries. The scanned
// aggregate beds down on bare soil and lodges in the pores of concrete.
// Use the actual approach survey and live tread stamps to abrade fines.
// The grade itself never paints a line or adds a second contact shadow.
fn settled_grade(base:TerrainPbr,pos:vec3<f32>,d:WorldDerivs,fp:f32,
    pressure:f32,slab:bool,stamps:GroundStampSample,wet:f32)->TerrainPbr {
    let buried=max(stamps.blast_fracture,stamps.scorch_matte);
    let intact=pressure*(1.-smoothstep(.0,.18,buried))*(1.-saturate(wet));
    if intact<.003 || textureNumLayers(terrain_albedo_h)<5u {return base;}
    let uv=rot_anti_tile(pos.xz)/23.;
    let scan=sample_pbr_layer(4u,uv,rot_anti_tile(d.dpos_dx.xz)/23.,rot_anti_tile(d.dpos_dy.xz)/23.);
    let broad=noise2_grad(pos.xz/32.).x;
    let wind=mix(noise2_grad(rot_anti_tile(pos.xz)/9.).x,.5,smoothstep(1.7,6.,fp));
    let fines=.56*broad+.44*wind;
    let grains=smoothstep(.21,.77,scan.height+.39*(fines-.5));
    var traffic=0.;
    if textureNumLayers(range_ground_tex)>=13u {
        let work=survey_at(pos.xz,12);
        let width=vec2(64.)*(vec2(1.)-work.rg);
        let paths=(vec2(1.)-smoothstep(vec2(16.),vec2(44.),width))*vec2(1.,work.b);
        traffic=max(paths.x,paths.y);
    }
    // Preserve the lug pattern and the polished low spot. Loose material
    // remains mostly on the raised side of a track and in rough pockets.
    let tread=saturate(stamps.contact.x*1.45);
    let pushed=saturate(stamps.contact.y*1.35);
    let access=traffic*(1.-.56*fines);
    let compact=max(access,tread);
    let pore=saturate((base.roughness-.38)*1.5+.48*(1.-base.ao));
    let lodge=smoothstep(.18,.87,.44*fines+.31*grains+.32*intact+.16*pore-.24*compact+.21*pushed);
    let cover=intact*(.18+.74*lodge)*(1.-.86*tread);
    let loose=cover*select(.69,.85,slab);
    let stone=scan.albedo*mix(vec3(.68,.62,.54),vec3(.91,.84,.72),grains);
    let fines_colour=mix(vec3(.055,.041,.030),vec3(.222,.154,.095),fines);
    let mineral=mix(fines_colour,stone,(.21+.58*grains)*(1.-.4*compact));
    var s=base;
    s.albedo=mix(base.albedo,mineral,loose);
    // On concrete keep the sheen of exposed aggregate through a thin
    // deposit. Preserve directional wear on both sides of the threshold.
    let polish=intact*compact*(1.-pushed)*(1.-.85*tread)*select(.36,1.,slab);
    let relief=loose*(1.-.67*compact)*mix(.95,.33,smoothstep(.6,3.5,fp));
    let n=inv_rot_anti_tile(vec2(scan.normal_xy.x,-scan.normal_xy.y));
    s.normal=safe_direction(base.normal+vec3(n.x,0.,n.y)*relief);
    s.roughness=clamp(mix(base.roughness,scan.roughness,loose)-.095*polish,.12,.96);
    s.albedo*=1.-.12*polish;
    s.ao*=mix(1.,scan.ao,relief);
    return s;
}


// Local grade adjacent to the actual oriented lower shell. Rain and
// rolled fines collect against the edge. Further out, crushed stone
// mixes back into the surveyed yard. Decimetres, as in the sky mask.
fn foundation_finish(base:TerrainPbr,pos:vec3<f32>,derivs:WorldDerivs,fp:f32,
    body:BodyContact,stamps:GroundStampSample,wet:f32)->TerrainPbr {
    // Keep all live ruts, displaced soil, fresh ejecta and scorch on top.
    let damage=max(max(stamps.blast_fracture,stamps.scorch_matte),max(stamps.contact.x,stamps.contact.y));
    let keep=(1.-smoothstep(.04,.63,damage))*(1.-.82*saturate(wet));
    if body.shoulder*keep<.001 || textureNumLayers(terrain_albedo_h)<5u {return base;}
    let uv=rot_anti_tile(pos.xz)/18.;
    let stone=sample_pbr_layer(4u,uv,rot_anti_tile(derivs.dpos_dx.xz)/18.,rot_anti_tile(derivs.dpos_dy.xz)/18.);
    let wash=mix(noise2_grad(pos.xz*.055).x,.5,smoothstep(4.,18.,fp));
    let grains=smoothstep(.19,.81,.6*stone.height+.4*wash);
    let coverage=body.shoulder*keep;
    let blend=coverage*(.16+.52*grains);
    let grime=body.joint*(.61+.32*wash)*keep;
    let tone=mix(vec3(.051,.042,.035),stone.albedo*vec3(.67,.70,.72),.35+.47*grains);
    var surface=base;
    surface.albedo=mix(base.albedo,tone,blend)*(1.-.21*coverage);
    surface.albedo*=mix(vec3(1.),vec3(.37,.42,.46),grime);
    let n=inv_rot_anti_tile(vec2(stone.normal_xy.x,-stone.normal_xy.y));
    surface.normal=safe_direction(base.normal+vec3(n.x,0.,n.y)*blend*.83);
    surface.roughness=mix(mix(base.roughness,stone.roughness,blend),.51,grime);
    surface.ao*=mix(1.,stone.ao,blend)*(1.-.14*grime);
    return surface;
}

// 6-step screen-space contact shadow raymarch + 2-tap normal/tangent-offset penumbra
// softening and crisp <=1.2m omni crevice contact AO against the full-res depth buffer.
// Hoists p0_clip/sun_clip out of the loop and skips far terrain (px_fp > 2.2).
// Returns vec3(direct_sun_contact_vis, ambient_mesh_contact_ao, crevice_occ).
fn screen_contact_shadow(
    px:vec2<i32>,
    full_dims:vec2<i32>,
    pos:vec3<f32>,
    normal:vec3<f32>,
    v:vec3<f32>,
    sun:vec3<f32>,
    geom_facing:f32,
    px_fp:f32,
    receiver_pitch:f32,
)->vec3<f32> {
    let strength=p.terrain_pbr.y;
    if strength<=0.01 || px_fp>2.2 {return vec3(1.0,1.0,0.0);}
    let fp_fade=1.0-smoothstep(1.6,2.2,px_fp);
    let eff_strength=strength*fp_fade;
    let ign=fract(52.9829189*fract(dot(vec2<f32>(px),vec2(0.06711056,0.00583715))));
    let max_dist=clamp(px_fp*16.0,2.4,8.5);
    let step_len=max_dist*(1.0/6.0);
    let p0=pos+normal*clamp(0.18+px_fp*0.14,0.18,0.55);
    let thickness=clamp(2.2+px_fp*2.4,2.2,11.0);
    // Do not recover fine self-shadowing on unresolved slopes. A nearest
    // depth test there would probe the pixel's own tangent plane.
    let ground_weight=(1.-smoothstep(1.6,2.2,receiver_pitch))/max(fp_fade,1e-5);
    let fdims=vec2<f32>(full_dims);
    // On shaded slopes (geom_facing <= -0.05), project the march direction above
    // the tangent plane so omni contact AO still grounds tank tracks and plinths.
    let lit_side=geom_facing>-0.05;
    let probe_dir=select(safe_direction(sun-normal*(geom_facing-0.22)),sun,lit_side);
    let p0_clip=p.clip_from_world*vec4(p0,1.0);
    let sun_clip=p.clip_from_world*vec4(probe_dir,0.0);

    // At close range a single alpha-tested blade can be repeated every
    // four pixels by a fixed step. Keep the two end probes, vary only
    // the phase inside each intermediate stratum. No frame-time input.
    // Above the 2.4 dm minimum reach, step_len <= (16/6)*px_fp.
    let span=step_len*length(cross(probe_dir,v));
    let separate=smoothstep(2.67*px_fp,3.50*px_fp,span);
    var sun_occ=0.0;
    var mesh_occ=0.0;
    var crevice_occ=0.0;
    for(var k=1;k<=6;k++) {
        let fixed=f32(k)-0.55+0.45*ign;
        let phase=fract((2.*f32(k)-1.)*ign+0.618034*f32(k));
        let offset=mix(fixed, f32(k)-0.825+phase, select(0.,separate,k>1 && k<6));
        let t=offset*step_len;
        let probe=contact_shadow_probe(p0_clip+sun_clip*t,p0+probe_dir*t,pos,v,t,max_dist,thickness,fdims,full_dims,k<=4,ground_weight);
        sun_occ=max(sun_occ,probe.x);
        mesh_occ=max(mesh_occ,probe.y);
        crevice_occ=max(crevice_occ,probe.z);
    }

    // 2-tap normal-offset penumbra softening orthogonal to the march direction:
    // feathers outer shadow silhouettes while preserving crisp near-ground crevices.
    let side_raw=cross(normal,probe_dir);
    let side_fallback=select(vec3(1.0,0.0,0.0),vec3(0.0,0.0,1.0),abs(normal.x)>0.9);
    let sun_side=safe_direction(select(side_fallback,side_raw,dot(side_raw,side_raw)>1e-5));
    let pen_t=clamp(max_dist*(0.30+0.20*ign),0.55,2.8);
    let pen_spread=clamp(0.16+px_fp*0.38,0.16,0.72);
    let n_lift=normal*clamp(0.06+px_fp*0.05,0.06,0.18);
    let pen_base=p0+probe_dir*pen_t+n_lift;
    let pen_base_clip=p0_clip+sun_clip*pen_t+p.clip_from_world*vec4(n_lift,0.0);
    let pen_side_clip=p.clip_from_world*vec4(sun_side*pen_spread,0.0);
    let pen_a=contact_shadow_probe(pen_base_clip+pen_side_clip,pen_base+sun_side*pen_spread,pos,v,pen_t,max_dist,thickness,fdims,full_dims,true,ground_weight);
    let pen_b=contact_shadow_probe(pen_base_clip-pen_side_clip,pen_base-sun_side*pen_spread,pos,v,pen_t,max_dist,thickness,fdims,full_dims,true,ground_weight);

    let pen_avg=(sun_occ+pen_a.x+pen_b.x)*(1.0/3.0);
    let soft_weight=0.38*(1.0-crevice_occ*0.75);
    let final_sun_occ=clamp(max(mix(sun_occ,pen_avg,soft_weight),crevice_occ*0.92),0.0,1.0);
    let soft_mesh=max(mesh_occ,(pen_a.y+pen_b.y)*0.5);
    let final_ambient=clamp(1.0-soft_mesh*eff_strength*0.30-crevice_occ*eff_strength*0.24,0.52,1.0);
    let direct_vis=select(1.0,1.0-final_sun_occ*eff_strength,lit_side);
    return vec3(direct_vis,final_ambient,crevice_occ);
}

// 3D domain-warped geological mineral fracture vein (x), dipping sedimentary
// bedding (y), and fine crystalline fleck grain (z) shared across Ferrite (17->14 cut),
// Rich Vein (18->9), and Energy Seam (19->11).
fn ore_vein_mask(pos:vec3<f32>,freq:f32,shift:vec2<f32>)->vec3<f32> {
    let n0=noise2_grad(pos.xz*freq+vec2(pos.y*(freq*0.78),-pos.y*(freq*0.58))+shift).x;
    let n1=noise2_grad(pos.xz*(freq*2.65)+vec2(-pos.y*(freq*1.62),pos.y*(freq*1.28))+shift*1.7+vec2(7.3,2.9)).x;
    let n2=noise2_grad(pos.xz*(freq*4.30)+vec2(pos.y*(freq*2.95),-pos.y*(freq*2.35))+shift*2.3+vec2(19.1,11.4)).x;
    let r0=max(1.0-abs(n0*2.0-1.0),0.0);
    let r1=max(1.0-abs(n1*2.0-1.0),0.0);
    let vein=clamp(pow(r0,4.0)*0.68+pow(r1,4.6)*0.56,0.0,1.0);
    let bed=pos.y*0.72+dot(pos.xz,vec2(0.055,-0.032))+(n0-0.5)*4.2;
    let band=0.5+0.5*(0.70*sin(bed)+0.30*sin(bed*2.45+1.1));
    return vec3(vein,band,n2);
}

// The three hot simulation materials share terrain code 13.
fn slag_crevice_mask(pos:vec3<f32>,height_val:f32)->f32 {
    let n0=noise2_grad(pos.xz*0.68+vec2(pos.y*0.42,-pos.y*0.31)).x;
    let n1=noise2_grad(pos.xz*1.55+vec2(-pos.y*0.75,pos.y*0.58)+vec2(9.3,4.1)).x;
    let r0=max(1.0-abs(n0*2.0-1.0),0.0);
    let r1=max(1.0-abs(n1*2.0-1.0),0.0);
    let ridge=clamp(r0*r0*0.64+r1*r1*0.46,0.0,1.0);
    return smoothstep(0.52,0.89,(1.0-height_val)*0.52+ridge*0.58);
}

// Physically bounded cooling slag incandescence (deep crimson -> molten amber -> warm gold)
// with zero neon blowout.
fn slag_cooling_glow(crevice:f32)->vec3<f32> {
    let ember=vec3(0.42,0.045,0.006);
    let molten=vec3(1.12,0.22,0.022);
    let hot_core=vec3(1.38,0.48,0.065);
    let mid=mix(ember,molten,smoothstep(0.12,0.68,crevice));
    return mix(mid,hot_core,smoothstep(0.72,0.98,crevice));
}

// Analytical procedural fallback retained for F3 voxel mode, Legacy mood,
// headless tests without terrain_pbr.vpak, and non-terrain voxel materials.
fn evaluate_terrain_pbr_procedural(
    code:u32,
    pos:vec3<f32>,
    face_n:vec3<f32>,
    px_fp:f32,
    stamps:GroundStampSample,
    submerged:bool,
    wet:f32,
)->TerrainPbr {
    var albedo=surface_colour(code,pos,face_n,px_fp);
    if abs(face_n.y)<0.5 && (code==1u || code==7u || code==8u) {
        // Lift the extra artistic side tint only on exposed terrace lips.
        let cell=vec3<i32>(floor(pos-face_n*0.08));
        let above_m=raw_material(cell+vec3(0,1,0));
        if above_m==0u || above_m==15u {
            albedo*=0.88/0.73;
        }
    }
    let steel_damage=code==10u;
    let concrete_damage=code==12u;
    let m=select(select(code,3u,steel_damage),2u,concrete_damage);

    var t_u=vec3(1.0,0.0,0.0);
    var t_v=vec3(0.0,1.0,0.0);
    var uv=pos.xy;
    if abs(face_n.y)>0.5 {
        t_u=vec3(1.0,0.0,0.0);
        t_v=vec3(0.0,0.0,1.0);
        uv=pos.xz;
    } else if abs(face_n.x)>0.5 {
        t_u=vec3(0.0,0.0,1.0);
        t_v=vec3(0.0,1.0,0.0);
        uv=pos.zy;
    }

    var grad_uv=vec2(0.0);
    var crevice=0.0;
    var micro_ao=1.0;
    var roughness=0.76;
    var f0=0.04;

    if m==1u || m==8u {
        let is_road=m==8u;
        roughness=select(0.79,0.63,is_road);
        let crater_wall=abs(face_n.y)<0.5;
        let blast_mix=clamp(stamps.blast_fracture+select(0.0,0.85,crater_wall),0.0,1.0);

        let w_dune=octave_fade(0.36,px_fp)*(1.0-blast_mix)*select(1.0,0.30,is_road)*select(1.0,0.08,submerged);
        if w_dune>0.001 && abs(face_n.y)>0.5 {
            let warp=noise2_grad(uv*0.082);
            let wind_dir=vec2(0.832,0.555);
            let phase=(dot(uv,wind_dir)+2.35*(warp.x-0.5))*2.28;
            let ripple=sin(phase)+0.28*sin(2.0*phase);
            let d_ripple=(cos(phase)+0.56*cos(2.0*phase))*2.28;
            let d_phase=wind_dir+2.35*0.082*warp.yz;
            grad_uv+=d_phase*(d_ripple*0.038*w_dune);
            albedo*=1.0+ripple*0.024*w_dune;
            micro_ao*=1.0-0.08*w_dune*clamp(-ripple,0.0,1.0);
        }
        let w_clod=octave_fade(0.22,px_fp);
        if w_clod>0.001 {
            let clod=noise2_grad(uv*0.22+vec2(11.3,4.7));
            grad_uv+=clod.yz*(0.22*0.48*w_clod);
            micro_ao*=1.0-0.14*w_clod*(1.0-smoothstep(0.22,0.58,clod.x));
            albedo*=1.0+0.12*(clod.x-0.5)*w_clod;
        }
        let w_grit=octave_fade(0.92,px_fp);
        if w_grit>0.001 {
            let grit=noise2_grad(uv*0.92+vec2(3.7,19.1));
            let pebble=smoothstep(0.56,0.88,grit.x);
            grad_uv+=grit.yz*(0.92*0.26*w_grit*(0.45+0.95*pebble));
            albedo*=1.0+(pebble-0.25)*0.11*w_grit;
            roughness-=0.07*pebble*w_grit;
        }
        if blast_mix>0.02 {
            let w_f1=octave_fade(0.30,px_fp)*blast_mix;
            if w_f1>0.001 {
                let nf=noise2_grad(uv*0.30+vec2(pos.y*0.19,7.4));
                let sgn=select(-1.0,1.0,nf.x<0.5);
                let ridge=1.0-abs(2.0*nf.x-1.0);
                grad_uv+=nf.yz*(sgn*0.30*0.44*w_f1);
                micro_ao*=1.0-0.26*w_f1*(1.0-ridge);
                albedo=mix(albedo,albedo*vec3(0.74,0.68,0.62),0.45*w_f1*(1.0-ridge));
            }
            let w_f2=octave_fade(0.76,px_fp)*blast_mix;
            if w_f2>0.001 {
                let nf2=noise2_grad(uv*0.76+vec2(23.1,9.2));
                grad_uv+=nf2.yz*(0.76*0.20*w_f2);
            }
        }
    } else if m==6u {
        roughness=0.56;
        f0=0.046;
        let n_macro=noise2_grad(pos.xz*0.045);
        let bed=pos.y+dot(pos.xz,vec2(0.055,-0.032))+3.6*(n_macro.x-0.5);
        let w_strata=octave_fade(0.14,px_fp);
        if w_strata>0.001 {
            let s1=sin(bed*0.42)+0.35*sin(bed*1.15);
            let ds1=0.42*cos(bed*0.42)+0.4025*cos(bed*1.15);
            if abs(face_n.y)<0.5 {
                grad_uv.y+=ds1*0.32*w_strata;
            } else {
                grad_uv+=vec2(0.055,-0.032)*(ds1*1.4*w_strata);
            }
            let crevice=clamp(-s1*0.65,0.0,1.0);
            micro_ao*=1.0-0.30*crevice*w_strata;
            albedo*=1.0-0.16*crevice*w_strata;
        }
        let w_crack=octave_fade(0.32,px_fp);
        if w_crack>0.001 {
            let cr=noise2_grad(uv*vec2(0.34,0.18)+vec2(5.2,14.8));
            let fissure=1.0-smoothstep(0.0,0.22,abs(cr.x-0.5));
            let sgn=select(-1.0,1.0,cr.x<0.5);
            grad_uv+=cr.yz*vec2(0.34,0.18)*(sgn*0.72*w_crack);
            micro_ao*=1.0-0.28*fissure*w_crack;
            roughness+=0.10*fissure*w_crack;
        }
        let w_grain=octave_fade(0.84,px_fp);
        if w_grain>0.001 {
            let gr=noise2_grad(uv*0.84);
            grad_uv+=gr.yz*(0.84*0.20*w_grain);
        }
    } else if m==2u {
        roughness=select(0.72,0.82,concrete_damage);
        f0=0.041;
        let span=select(vec2(32.0,12.0),vec2(32.0,32.0),abs(face_n.y)>0.5);
        let w_joint=octave_fade(0.25,px_fp);
        if w_joint>0.001 {
            let cell_f=fract(uv/span);
            let edge_d=(0.5-abs(cell_f-vec2(0.5)))*span;
            let bevel_x=(1.0-smoothstep(0.12,0.85,edge_d.x))*select(-1.0,1.0,cell_f.x<0.5);
            let bevel_y=(1.0-smoothstep(0.12,0.85,edge_d.y))*select(-1.0,1.0,cell_f.y<0.5);
            grad_uv+=vec2(bevel_x,bevel_y)*(0.22*w_joint);
            let seam_ao=1.0-0.22*(1.0-smoothstep(0.0,0.65,min(edge_d.x,edge_d.y)))*w_joint;
            micro_ao*=seam_ao;
        }
        let w_agg=octave_fade(0.62,px_fp);
        if w_agg>0.001 {
            let agg=noise2_grad(uv*0.62+vec2(8.3,2.9));
            let amp=select(0.18,0.48,concrete_damage);
            grad_uv+=agg.yz*(0.62*amp*w_agg);
            roughness+=(agg.x-0.5)*0.10*w_agg;
        }
        // Broad architectural concrete weathering streaks & subtle mineral tone breakup.
        let weather=noise2_grad(uv*0.038+vec2(2.7,13.1)).x-0.5;
        albedo*=1.0+weather*0.14;
        roughness=clamp(roughness-weather*0.08,0.58,0.92);
    } else if m==3u {
        roughness=select(0.34,0.48,steel_damage);
        f0=0.085;
        let w_st=octave_fade(0.45,px_fp);
        if w_st>0.001 {
            let st=noise2_grad(uv*0.45);
            grad_uv+=st.yz*(0.45*select(0.14,0.42,steel_damage)*w_st);
        }
    } else if m==7u {
        roughness=0.83;
        let w_tf=octave_fade(0.42,px_fp);
        if w_tf>0.001 {
            let tf=noise2_grad(uv*0.42+vec2(17.1,6.3));
            grad_uv+=tf.yz*(0.42*0.44*w_tf);
            micro_ao*=1.0-0.16*w_tf*(1.0-tf.x);
        }
    } else if m==5u {
        roughness=0.70;
        let w_wd=octave_fade(0.55,px_fp);
        if w_wd>0.001 {
            let wd=noise2_grad(uv*vec2(0.18,0.85));
            grad_uv+=wd.yz*vec2(0.18,0.85)*(0.32*w_wd);
        }
    } else if code==14u {
        let ore=ore_vein_mask(pos,0.24,vec2(3.1,8.7));
        let rib=smoothstep(0.54,0.90,ore.x*0.72+ore.z*0.22+0.12);
        roughness=mix(0.74,0.34,rib);
        f0=mix(0.048,0.145,rib);
        micro_ao*=mix(0.86,1.0,rib);
        let band=noise2_grad(uv*vec2(0.21,0.62)+vec2(3.1,8.7));
        grad_uv+=band.yz*vec2(0.21,0.62)*(0.32*octave_fade(0.62,px_fp));
    } else if code==9u {
        let ov=ore_vein_mask(pos,0.18,vec2(17.4,5.2));
        let vein=smoothstep(0.44,0.88,ov.x);
        roughness=mix(0.72,0.20,vein);
        f0=mix(0.052,0.38,vein);
        micro_ao*=mix(0.82,1.0,vein);
        let w_v=octave_fade(0.42,px_fp);
        if w_v>0.001 {
            let vn=noise2_grad(uv*0.42+vec2(4.1,11.7));
            grad_uv+=vn.yz*(0.42*0.48*w_v);
        }
    } else if code==11u {
        let ov=ore_vein_mask(pos,0.16,vec2(29.8,13.6));
        let crystal=smoothstep(0.40,0.88,ov.x*0.78+ov.y*0.26);
        crevice=smoothstep(0.60,0.94,crystal);
        roughness=mix(0.76,0.16,crystal);
        f0=mix(0.048,0.12,crystal);
        micro_ao*=mix(0.84,1.0,crystal);
        let w_c=octave_fade(0.46,px_fp);
        if w_c>0.001 {
            let cn=noise2_grad(uv*0.46+vec2(15.3,6.9));
            grad_uv+=cn.yz*(0.46*0.42*w_c);
        }
    } else if code==13u {
        crevice=slag_crevice_mask(pos,0.45);
        let crack=pow(crevice,2.2);
        let crust=clamp(albedo*vec3(0.16,0.15,0.14),vec3(0.02),vec3(0.14));
        let vitrified=clamp(slag_cooling_glow(crevice)*0.32,vec3(0.0),vec3(0.75));
        albedo=clamp(mix(crust,vitrified,crack*0.45),vec3(0.02),vec3(0.75));
        roughness=mix(0.88,0.26,crack);
        micro_ao*=mix(0.74,1.0,crack);
        f0=mix(0.040,0.068,crack);
        let w_sl=octave_fade(0.44,px_fp);
        if w_sl>0.001 {
            let sl=noise2_grad(uv*0.44);
            grad_uv+=sl.yz*(0.44*0.55*w_sl);
        }
    } else if m==4u {
        roughness=0.90;
        f0=0.025;
    }

    if p.world_quality.z>0.5 && natural_ground(m) {
        let patch_tone=0.68*noise2_grad(pos.xz*0.0071).x+0.32*noise2_grad(pos.xz*0.023).x-0.5;
        albedo*=1.0+vec3(0.39,0.33,0.22)*patch_tone;
        roughness+=0.12*patch_tone;
    }
    albedo*=stamps.albedo_mul;
    roughness=clamp(roughness+stamps.roughness_delta,0.08,0.96);
    if stamps.scorch_matte>0.01 {
        let ash_rough=clamp(0.88+0.07*stamps.scorch_matte,0.88,0.95);
        roughness=mix(roughness,max(roughness,ash_rough),clamp(stamps.scorch_matte*1.15,0.0,1.0));
    }
    var n_world=face_n-t_u*grad_uv.x-t_v*grad_uv.y;
    if abs(face_n.y)>0.5 {
        n_world-=vec3(stamps.normal_xz.x,0.0,stamps.normal_xz.y);
    }
    n_world=safe_direction(n_world);

    if wet>0.001 {
        albedo*=mix(1.0,0.42,wet);
        roughness=mix(roughness,0.095,wet*0.88);
        f0=mix(f0,0.046,wet);
        n_world=safe_direction(mix(n_world,face_n,wet*0.55));
    }

    return TerrainPbr(albedo,n_world,roughness,f0,clamp(micro_ao,0.52,1.0),crevice,1.0,0.);
}

// Scanned CC0 12-layer PBR evaluation with 1-layer fast path, Frostbite height-splat
// biomes, 2-axis triplanar cliffs, macro variation, wet crater mud & charred ash.
// Called EXCLUSIVELY from terrain_fragment (never composite `fragment`).
// Combine the scans at boot, vehicle and hillside scales. All variation is
// fixed in world coordinates, so it survives window moves and camera cuts.
// The survey is centred on the physical 16-voxel samples. All axes are
// independent of the scrolling near window and the coarser distant columns.
fn survey_at(xz:vec2<f32>,layer:i32)->vec4<f32> {
    let inset=0.5/vec2<f32>(textureDimensions(range_ground_tex,0));
    let raw=xz*p.survey_grid.xy;
    let over=raw-clamp(raw,vec2(0.),vec2(1.));
    if dot(over,over)>0. {
        let out_dm=length(over/max(p.survey_grid.xy,vec2(1e-6)));
        let bend=noise2_grad(xz*0.037+vec2(5.3,11.7)).yz*min(out_dm*0.85,96.0);
        let drifted=(xz+bend)*p.survey_grid.xy;
        let spread=min(out_dm*0.45,64.0)*p.survey_grid.xy;
        let tang=select(vec2(spread.x,0.),vec2(0.,spread.y),abs(over.x)>=abs(over.y));
        let s0=textureSampleLevel(range_ground_tex,terrain_pbr_sampler,clamp(drifted-tang,inset,vec2(1.)-inset),layer,0.0);
        let s1=textureSampleLevel(range_ground_tex,terrain_pbr_sampler,clamp(drifted+tang,inset,vec2(1.)-inset),layer,0.0);
        return 0.5*(s0+s1);
    }
    let uv=clamp(raw,inset,vec2(1.)-inset);
    return textureSampleLevel(range_ground_tex,terrain_pbr_sampler,uv,layer,0.0);
}

// Use the original 4 m soil and 15 m grass repeats. Keep a second scale
// for the fractured cap so the planar surface meets the smaller face beds.
// This replaces the ordinary planar sample. Blast deposits and mud still
// go on top through evaluate_planar_pbr_sample.
// The last cap layer follows a fixed tilted plane on each side of a
// shoulder. Orient the sampling footprint and the normal in the same
// frame. Neither the view vector nor an interpolated per-pixel angle
// belongs in these coordinates: both would slide cracks across a slope.
fn joint_plane(pos:vec3<f32>,d:WorldDerivs,n:vec3<f32>,axis:vec2<f32>,
               map_uv:vec2<f32>,j:mat2x2<f32>)->PbrLayerSample {
    // Orthogonal tilt: 32 degrees towards the signed cardinal direction.
    let sin_t=.5299193;
    let cos_d=.8480481-1.;
    let right=pos.xz;
    let q=map_uv+axis*(cos_d*dot(axis,right)-sin_t*pos.y);
    let dx=j*d.dpos_dx.xz+axis*(cos_d*dot(axis,d.dpos_dx.xz)-sin_t*d.dpos_dx.y);
    let dy=j*d.dpos_dy.xz+axis*(cos_d*dot(axis,d.dpos_dy.xz)-sin_t*d.dpos_dy.y);
    var slab=sample_pbr_layer(17u,inv_rot_anti_tile(q)/57.,
        inv_rot_anti_tile(dx)/57.,inv_rot_anti_tile(dy)/57.);
    let gl=vec2(1.,-1.);
    let slope=rot_anti_tile(slab.normal_xy*gl);
    let along=dot(axis,slope);
    // Drop the component along n so the result fits the horizontal
    // normal pair. The common top pass projects it into the tangent plane.
    let xz=transpose(j)*slope+axis*(cos_d*along);
    let y=-sin_t*along;
    slab.normal_xy=(xz-n.xz*(y/max(.4,n.y)))*gl;
    return slab;
}

fn ledge_joints(pos:vec3<f32>,d:WorldDerivs,n:vec3<f32>,map_uv:vec2<f32>,
                j:mat2x2<f32>)->PbrLayerSample {
    let a=abs(n.xz);
    let incline=max(a.x,a.y);
    let up=smoothstep(.22,.44,incline);
    let sideways=smoothstep(-.15,.15,a.x-a.y);
    let x_axis=vec2(sign(n.x),0.);
    let z_axis=vec2(0.,sign(n.z));
    let first=select(z_axis,x_axis,sideways>.5);
    var part=joint_plane(pos,d,n,select(vec2(0.),first,up>.001),map_uv,j);
    let cross_weight=min(sideways,1.-sideways);
    if up>.001 {
        if cross_weight>.001 {
            let other=joint_plane(pos,d,n,select(x_axis,z_axis,sideways>.5),map_uv,j);
            part=lerp_layer(part,other,cross_weight);
        }
        if up<.999 {
            part=lerp_layer(joint_plane(pos,d,n,vec2(0.),map_uv,j),part,up);
        }
    }
    return part;
}

fn range_plain(pos:vec3<f32>,d:WorldDerivs,grain:f32,canopy:f32,normal:vec3<f32>)->PbrLayerSample {
    let ny=normal.y;
    let xz=pos.xz;
    let plant=survey_at(xz,2);
    let wash=survey_at(xz,3);
    let field=survey_at(xz,1);
    let biome=survey_at(xz,4);
    let meadow=noise2_grad(xz/97.0+vec2(8.7,3.8)).x;
    let flecks=noise2_grad(rot_anti_tile(xz)/31.0+vec2(4.0,9.2)).x;
    let variation=0.48*meadow+0.29*flecks+0.23*grain;
    let drive=smoothstep(0.31,0.64,field.x+0.16*(variation-0.5));
    let vegetation=smoothstep(0.29,0.90,0.53*plant.r+0.34*plant.b+0.73*variation
        -0.31*wash.z-0.23*canopy+0.34*(biome.w-0.52)-0.07)*drive;
    let eroded=smoothstep(0.17,0.72,plant.g+1.23*(1.0-ny)+0.33*(flecks-0.55));
    let soil=sample_pbr_layer(12u,xz/40.0,d.dpos_dx.xz/40.0,d.dpos_dy.xz/40.0);
    var s=soil;
    if vegetation>0.005 && eroded<0.995 {
        let scale=1.0/150.0;
        var turf=sample_pbr_layer(14u,xz*scale,d.dpos_dx.xz*scale,d.dpos_dy.xz*scale);
        let fresh=smoothstep(0.31,0.92,plant.b*0.52+variation*0.80+0.13*field.z-0.04);
        turf.albedo*=mix(vec3(1.63,0.91,0.65),vec3(0.75,0.90,0.52),fresh);
        s=height_blend_pbr(soil,turf,vegetation,0.37);
    }
    if eroded>0.003 {
        // Two successive shears of the slab preserve area even at the
        // steepest part of a fold. The same transform drives the texture
        // footprint and the OpenGL surface gradient on the broken edges.
        let fault=noise2_grad(vec2(xz.y/121.+26.,5.38));
        let shift_x=(fault.x-.5)*28.;
        let shear=noise2_grad(vec2((xz.x+shift_x)/164.+12.,42.41));
        let bent=xz+vec2(shift_x,(shear.x-.5)*41.);
        let a=fault.y*(28./121.);
        let b=shear.y*(41./164.);
        let strain=mat2x2<f32>(vec2(1.,b),vec2(a,1.+a*b));
        let X=strain*d.dpos_dx.xz;
        let Y=strain*d.dpos_dy.xz;
        let sc=1./83.;
        var shelf=sample_pbr_layer(15u,rot_anti_tile(bent)*sc,rot_anti_tile(X)*sc,rot_anti_tile(Y)*sc);
        let gl=vec2(1.,-1.);
        let horizontal=inv_rot_anti_tile(shelf.normal_xy*gl);
        shelf.normal_xy=(transpose(strain)*horizontal)*gl;
        // Eroded gaps retain fines, which also reduce the contrast of the
        // original scan's filled fissures under a low sun.
        let dust=.07+.21*(1.-shelf.height);
        let sediment=soil.albedo*vec3(.69,.75,.80);
        shelf.albedo=mix(shelf.albedo,sediment,dust);
        shelf.ao=mix(shelf.ao,soil.ao,dust);
        let joint_map=mat2x2<f32>(vec2(1.43,0.),vec2(0.,1.43))-.43*strain;
        var block=ledge_joints(pos,d,normal,xz-.43*(bent-xz),joint_map);
        let split=smoothstep(.15,.83,.27*fault.x+.21*shear.x+.47*meadow+.36*flecks-.15);
        block.albedo*=vec3(1.09,.86,.65);
        var cap=height_blend_pbr(shelf,block,.19+.75*split,.41);
        let joints=eroded*smoothstep(.20,.77,plant.g+.68*(1.-ny)+.32*(meadow-.5));
        // A cap kept at macro scale looked like smooth chalk over hard
        // sandstone. Carry the iron-rich bed colour and the grain of the
        // disintegrating edge up onto the shelf.
        let rind=clamp(block.albedo/vec3(.158,.122,.096),vec3(.47),vec3(1.35));
        let broken=clamp(soil.albedo/vec3(.24,.16,.09),vec3(.55),vec3(1.6));
        let warm=vec3(1.09,.77,.57)*mix(vec3(1.),broken,.32);
        cap.albedo*=mix(vec3(1.),rind*warm,joints*.61);
        let relief=cap.normal_xy+soil.normal_xy*(.44+.28*joints)
                   +block.normal_xy*((.54-.37*split)*joints);
        cap.normal_xy=relief*inverseSqrt(1.+.93*dot(relief,relief));
        cap.ao*=mix(1.,block.ao,joints*.71);
        s=height_blend_pbr(s,cap,eroded,0.41);
    }
    // Litter can accumulate on soil pockets beneath the trees. The broad
    // forest footprint must not cover an adjoining vertical rock face.
    let forest=smoothstep(0.18,0.79,biome.x+0.48*(flecks-0.47)+0.26*(grain-0.54))*drive
        *(1.0-smoothstep(0.34,0.86,eroded))*smoothstep(0.69,0.94,ny);
    if forest>0.004 && ny>0.61 {
        let tile=vec2(0.024,-0.024);
        var needles=sample_pbr_layer(2u,xz*tile,d.dpos_dx.xz*tile,d.dpos_dy.xz*tile);
        needles.albedo*=mix(vec3(0.61,0.45,0.37),vec3(0.63,0.75,0.39),meadow);
        s=height_blend_pbr(s,needles,forest*smoothstep(0.61,0.93,ny),0.38);
    }
    return s;
}

// Free water collects at the edges before it covers the pressed tread.
fn surface_film(amount:f32,contact:vec2<f32>)->f32 {
    return saturate(amount*(1.-.78*contact.x)+.31*contact.y*smoothstep(.03,.38,amount));
}

// Integrate a short column of foliage towards the sun. The live red
// channel tracks stem density, unlike the green channel of displaced
// litter. As the sun drops, shorten the height step to avoid separated
// dark replicas of a tuft. World units are decimetres.
fn stem_density(q:vec2<f32>,size:vec2<f32>)->f32 {
    let clamped=clamp(q,vec2(.5),size-.5);
    let valid=max(0.,1.-max(abs(q.x-clamped.x),abs(q.y-clamped.y)));
    return textureSampleLevel(root_cover,terrain_pbr_sampler,clamped/size,0.).r*valid;
}

// Same two broad fields as grass::habitat and range_scrub. Sample in dm,
// subtracting the cell-centre offset. Fine-scale coverage comes from the
// live PlantCover pages, never from guessing which roots survived a blast.
fn grass_field(q:vec2<f32>,salt:u32)->f32 {
    let cell=bitcast<vec2<u32>>(vec2<i32>(floor(q)));
    let hx=(cell.x+vec2(0u,1u))*0x9e3779b9u;
    let hz=(cell.y+vec2(0u,1u))*0x85ebca6bu;
    let rz=(hz<<vec2(13u))|(hz>>vec2(19u));
    var h=hx.xyxy^rz.xxyy^vec4(salt);
    h^=h>>vec4(16u); h*=0x7feb352du;
    h^=h>>vec4(15u); h*=0x846ca68bu;
    h^=h>>vec4(16u);
    let a=vec4<f32>(h&vec4(0x00ffffffu))*(1./16777215.);
    let f=fract(q);
    let t=f*f*(3.-2.*f);
    let row=mix(a.xz,a.yw,t.x);
    return mix(row.x,row.y,t.y);
}

// 14.4 by 5.76 metre bands from range_scrub::seed_bunches, continuous
// between survey sites. The half-cell offset follows range_fringes::patch.
fn cohort_band(q:vec2<f32>,clump:f32)->f32 {
    let along=dot(q,vec2(.3,.4));
    let across=dot(q,vec2(1.,-.75))+(clump-.5)*54.;
    return noise2_grad((vec2(along,across)+vec2(.5))/72.+vec2(83.,137.)).x;
}

// One extra material at most. The underlying earth is the transition
// between gaps and sod. Each scan vanishes before the layer changes.
// PBR pack depth is independent of survey depth.
fn cohort_soil(src:TerrainPbr,xy:vec2<f32>,d:WorldDerivs,fill:f32,free:f32)->TerrainPbr {
    let bare=1.-smoothstep(.17,.49,fill);
    let live=smoothstep(.49,.86,fill);
    let amount=free*(.56*bare+.68*live);
    if amount<.002 {return src;}
    let scans=textureNumLayers(terrain_albedo_h)>=20u;
    let turf=live>0.;
    let layer=select(select(0u,1u,turf),select(12u,14u,turf),scans);
    let sc=select(1./40.,1./150.,turf);
    let s=sample_pbr_layer(layer,xy*sc,d.dpos_dx.xz*sc,d.dpos_dy.xz*sc);
    // A high spot in the scan emerges first. Keep the weight bounded by
    // actual survey/traffic support even when the scan is nearly white.
    let weight=amount*mix(.56,1.,smoothstep(.16,.79,s.height));
    var out=src;
    out.albedo=mix(src.albedo,s.albedo,weight);
    out.roughness=mix(src.roughness,s.roughness,weight);
    out.ao=src.ao*mix(1.,s.ao,weight*.71);
    out.normal=safe_direction(src.normal+.74*weight*vec3(s.normal_xy.x,0.,-s.normal_xy.y));
    return out;
}

// Retain the live contact field and cut/road tests of the underlying floor.
fn grass_floor(src:TerrainPbr,code:u32,xy:vec2<f32>,plant:vec4<f32>,
    support:f32,fp:f32,derivs:WorldDerivs,site:vec2<f32>,fringe:vec4<f32>,away:f32)->TerrainPbr {
    // Ecology comes from the measured transect on the near apron. Keep
    // every field, tilt and material scan in unwrapped world coordinates.
    let route=survey_at(site,1);
    let open=mix(smoothstep(.47,.61,route.x),1.,smoothstep(0.,24.,away));
    let free=support*open*(1.-smoothstep(.13,.65,plant.g))*smoothstep(.12,.39,plant.r);
    if free<=.001 {return src;}
    var env=fringe;
    if away<=0. {env=survey_at(site,4);}
    let q=xy-vec2(.5);
    let basin=grass_field(vec2(.8*q.x+.6*q.y,.8*q.y-.6*q.x)/380.,0xa5318bc9u);
    let clump=grass_field(q/95.,0x13579bdfu);
    let meadow=saturate((basin-.32)*3.6);
    let dims=vec2<f32>(textureDimensions(root_cover,0));
    // A root-cover texel spans four dm. Never extrude its last value
    // through the apron. In-world contacts and density are unchanged.
    let near=(1.-smoothstep(4.,13.,fp))*(1.-smoothstep(0.,4.,away));
    var roots=vec2(0.);
    if near>.001 && min(dims.x,dims.y)>1. {
        let at=clamp(xy*.25,vec2(.5),dims-.5)/dims;
        roots=textureSampleLevel(root_cover,terrain_pbr_sampler,at,0.).rg*near;
    }
    // Physical moisture wins over regional dryness at a seep. Forest
    // floor and mobile scree carry less live turf than sheltered hollows.
    let water=smoothstep(.19,.70,plant.b+.19*route.z);
    var drain=saturate(.48*meadow+.40*clump+.15*(env.w-.5)+.21*roots.g);
    var out=src;
    if textureNumLayers(range_ground_tex)==14u {
        let band=cohort_band(q,clump);
        // Both receivers now have this finish. The apron owns the
        // single blend into distant soil, so no bare band at the seam.
        // Surviving beds, a sheltered moist toe and an exposed run of
        // scree have different chances of developing a living surface.
        drain=saturate(.33*meadow+.25*clump+.39*band+.21*roots.g+.24*(env.w-.5));
        let fertile=mix(drain,1.,water);
        let fill=saturate(fertile+.46*(plant.r-.72)-.50*env.g-.24*env.r);
        out=cohort_soil(src,xy,derivs,fill,free);
    }
    let leaf=smoothstep(.26,.79,mix(drain,1.,water))*(1.-.66*env.g);
    let forest=env.r;
    let loam=select(.28,1.,code==7u);
    let grass=loam*(1.-.72*forest);
    let litter=roots.g*(1.-.45*water);
    let dry=vec3(1.09,.94,.75);
    let green=vec3(.58,.94,.62);
    var tint=mix(vec3(1.),mix(dry,green,leaf),grass);
    tint*=mix(vec3(1.),vec3(.74,.68,.60),forest);
    tint*=mix(vec3(1.),vec3(.74,.80,.69),litter);
    let damp=saturate(.74*water+.28*leaf+.10*litter);
    let value=1.+.20*(clump-.5)-.13*damp;
    out.albedo*=mix(vec3(1.),tint*value,free);
    // A short, matte straw layer in actual litter beds. The stock 12-layer
    // material pack has no stem scan and keeps its original surface detail.
    let bed=free*smoothstep(.06,.86,litter)*(.24+.26*leaf);
    if bed>.002 && textureNumLayers(terrain_albedo_h)>=20u {
        let sc=1./22.;
        let stalk=sample_pbr_layer(18u,xy*sc,derivs.dpos_dx.xz*sc,derivs.dpos_dy.xz*sc);
        let hue=mix(vec3(.98,.72,.40),vec3(.40,.66,.30),leaf);
        let blade=bed*smoothstep(.07,.78,stalk.height+.11*roots.g);
        out.albedo=mix(out.albedo,stalk.albedo*hue,blade);
        out.normal=safe_direction(out.normal+blade*vec3(stalk.normal_xy.x,0.,-stalk.normal_xy.y));
        out.roughness=mix(out.roughness,stalk.roughness,blade);
    }
    // Existing shadow maps own direct light. Only ambient occlusion
    // responds to stem density, with no extra sun or contact ray.
    out.ao*=1.-.26*roots.r*free;
    out.f0=mix(out.f0,.022,free*grass*leaf);
    return out;
}

fn grass_transmission(xz:vec2<f32>,n:vec3<f32>,fp:f32,pressed:f32)->f32 {
    let sun=safe_direction(p.sun.xyz);
    let slope=dot(n,sun);
    let resolve=1.-smoothstep(4.,12.,fp);
    let upright=smoothstep(.57,.84,n.y)*(1.-.84*saturate(pressed));
    let weight=resolve*upright*smoothstep(.035,.18,slope)*smoothstep(.01,.13,sun.y);
    if weight<.002 { return 1.; }
    let size=vec2<f32>(textureDimensions(root_cover,0));
    if min(size.x,size.y)<2. { return 1.; }
    // A height h above the local tangent is reached at t=h*n.y/(n.L).
    // Limit horizontal spacing to one texel at grazing angles.
    let travel=clamp(n.y/max(.035,slope),.46,5.5);
    let step_len=min(1.43*travel,4./max(.01,length(sun.xz)));
    let step_uv=sun.xz*(.25*step_len);
    let start=.25*xz+.5*step_uv;
    let a=stem_density(start,size);
    let b=stem_density(start+step_uv,size);
    let c=stem_density(start+2.*step_uv,size);
    let d=stem_density(start+3.*step_uv,size);
    // Dense shrubs keep their crown above the shorter herbaceous layer.
    let upper=mix(.28,1.,smoothstep(.22,.62,max(c,d)));
    var column=.84*a+.91*b+.79*c*(.62+.38*upper)+.43*d*(.4+.6*upper);
    let long_ray=smoothstep(2.6,4.95,travel);
    if long_ray>0. {
        let e=stem_density(start+4.*step_uv,size);
        let f=stem_density(start+5.*step_uv,size);
        let tail=(.44*e+.27*f)*(.47+.53*smoothstep(.24,.57,max(e,f)));
        column+=long_ray*(.16*(c+d)+tail);
    }
    let transmission=exp2(-.19*step_len*column);
    return 1.-.85*weight*(1.-transmission);
}

// The same 7.6 m road-cut datum as proving_ground.heightfield.
// Components are relative elevation in dm and its derivative in XZ.
fn cut_datum(xz:vec2<f32>)->vec3<f32> {
    let course=vec2(1./183.,1./427.);
    let cross_bed=vec2(-1./289.,1./95.);
    let a=dot(xz,course);
    let b=dot(xz,cross_bed);
    let gradient=vec2(.043,-.051);
    let plane=dot(xz,gradient)+5.*(sin(a)+.47*cos(b));
    let slope=gradient+5.*(cos(a)*course-.47*sin(b)*cross_bed);
    return vec3(plane,slope);
}

// The interval is deliberately irregular. Clamp the outermost profile
// inside every interval, including the two most displaced neighbours.
// The projected width fades both facets before either can become a line
// of undersampled pixels. Coordinates, distances and slopes are in dm.
fn split_plane(t:f32,axis:vec3<f32>,salt:i32,d:WorldDerivs)->vec4<f32> {
    let i=i32(floor(t+.5));
    let offset=(hash2_u(vec2(i,salt))-.5)*.49;
    let dist=t-f32(i)-offset;
    let foot=max(abs(dot(d.dpos_dx,axis)),abs(dot(d.dpos_dy,axis)));
    let sharp=1.-smoothstep(.028,.168,foot);
    let r=abs(dist);
    let shoulder=1.-smoothstep(.052,.251,r);
    let joint=1.-smoothstep(.014,.089,r);
    let lean=sign(dist)*smoothstep(0.,.041,r)*shoulder;
    return sharp*vec4(joint,lean,shoulder,smoothstep(.04,.18,dist)*shoulder);
}

// Intervals follow the same inclined beds as the cut bank. The transverse
// breaks split those beds at a different angle. Both profiles survive a
// change of face chart and are absent from ordinary lowland soil.
fn exposed_break(src:TerrainPbr,local:vec3<f32>,n:vec3<f32>,d:WorldDerivs,
                 rock:f32,scan:vec4<f32>,moisture:f32,oxide:f32)->TerrainPbr {
    var s=src;
    let weight=scan.x*rock;
    if weight<.005 {return s;}
    let plane=cut_datum(local.xz);
    let warp=noise2_grad(local.xz/vec2(679.,411.)+vec2(.73,1.14));
    let ridge=noise2_grad(local.xz/vec2(164.,229.)+vec2(-.83,6.21));
    let disp=68.*(warp.x-.5)+9.*(ridge.x-.5);
    let grad=68.*warp.yz/vec2(679.,411.)+9.*ridge.yz/vec2(164.,229.);
    let axis=vec3(-plane.y-grad.x,1.,-plane.z-grad.y);
    let h=local.y-plane.x-disp;
    let beds=split_plane(h/76.,axis/76.,1583,d);
    let cross_axis=vec3(.817,.195,-.577);
    let start=dot(local,cross_axis)+1.35*disp;
    let through=cross_axis+vec3(grad.x,0.,grad.y)*1.35;
    let cross_cut=split_plane(start/124.,through/124.,2069,d);
    let chip=clamp(.17+.85*warp.x+.64*(ridge.x-.5),0.,1.);
    let wash=smoothstep(.15,.83,scan.y+.19*ridge.x);
    // Match the wall transition in range_ground. Let fine cover interrupt
    // transverse joints first on the brow, retaining exposed rock ribs.
    let brow=smoothstep(.46,.80,n.y)*(1.-.40*smoothstep(.42,.76,ridge.x));
    let bedding=(.57+.41*wash)*(.36+.64*chip)*(1.-.47*brow);
    let split=(.34+.56*wash)*(.94-.45*chip)*(1.-.91*brow);
    let crack=bedding*beds.x+split*cross_cut.x;
    let lip=bedding*beds.w+split*cross_cut.w;
    // The local gradient is the negative slope of the two recessed
    // planes. Bound it in the tangent plane of the actual surface.
    let slope=-.64*bedding*axis*beds.y-.74*split*through*cross_cut.y;
    let tangent=slope-n*dot(n,slope);
    let m=safe_direction(mix(s.normal,n,.22*weight)+tangent*weight);
    s.normal=select(s.normal,m,dot(m,n)>.28);
    let orange=mix(vec3(.71,.64,.59),vec3(1.13,.77,.53),oxide);
    let fresh=mix(vec3(.87,.86,.84),vec3(1.27,1.18,1.06),chip);
    let tint=mix(orange,fresh,clamp(wash+lip*.48,0.,1.));
    let retention=1.-(1.-wash)*(.11+.12*moisture);
    let pigment=tint*retention*(1.-.39*crack);
    s.albedo*=mix(vec3(1.),pigment,weight);
    s.ao*=1.-.32*weight*crack;
    s.roughness=clamp(s.roughness+.11*weight*(crack-wash),.16,.975);
    return s;
}

// Mirrors GasParams::reference_layout. Surface detail is also valid on
// other layouts, but the two plateau ends belong to the original alone.
fn reference_ground_layout()->bool {
    return p.world_quality.z == 2.0;
}

fn range_ground(src:TerrainPbr,code:u32,pos:vec3<f32>,n:vec3<f32>,derivs:WorldDerivs,
    footprint:f32,grain:f32,wet:f32,track_contact:vec2<f32>,rain:f32)->TerrainPbr {
    var s=src;
    let xy=pos.xz;
    let field=survey_at(xy,1);
    let plant=survey_at(xy,2);
    let flow=survey_at(xy,3);
    let biome=survey_at(xy,4);
    let doline=field.w;
    let watercourse=field.z;
    // The survey already resolves the solid angle lost to the terrain
    // horizon. Its macroscopic occlusion is applied once at lighting time.
    let transfer=textureNumLayers(range_ground_tex)>=11u;
    let valley=noise2_grad(rot_anti_tile(xy)/254.0+vec2(0.7,5.9)).x;
    let swale=noise2_grad(xy/69.0+vec2(valley*1.6,-valley)).x;
    let broken=noise2_grad(rot_anti_tile(xy)/16.0+vec2(swale,grain)).x;
    let flake=noise2_grad(xy/5.5+vec2(broken,-swale)).x;
    let relief=0.46*swale+0.29*broken+0.25*flake;
    let ragged=relief-0.5+(grain-0.5)*0.45;
    let map_sz=vec2(1.0)/max(p.survey_grid.xy,vec2(1e-6));
    let out_play=length(xy-clamp(xy,vec2(0.0),map_sz));
    let in_play=1.0-smoothstep(12.0,95.0,out_play);
    let verge=field.x*144.0-64.0;
    let scuff=ragged+0.38*(swale-0.5)+0.26*(valley-0.5);
    let land=survey_at(xy,5);
    let surveyed=textureNumLayers(range_ground_tex)>=23u;
    let road_cut=select(0.,smoothstep(.127,.390,1.-n.y)*smoothstep(5.,29.,pos.y-(p.terrain_wrap.w-1.))
        *smoothstep(0.,19.,verge)*(1.-smoothstep(68.,120.,verge))*in_play*(1.-land.y),surveyed);
    let plain=(1.-road_cut)*in_play;
    let road=(1.0-smoothstep(-17.0,14.0,verge+58.0*scuff))*plain;
    let shoulder=(1.0-smoothstep(-4.0,46.0,verge+77.0*scuff))*(1.0-road)*plain;
    var lane=0.0;
    var lane_use=1.;
    var wander_lane=0.;
    var offset=0.0;
    if p.survey_apron.z>0.0 {
        let bay=clamp(round((xy.x-p.survey_apron.x)/p.survey_apron.z),-1.0,1.0);
        let run=xy.y-p.survey_apron.y-p.survey_apron.w;
        // Vary wheel wear and wander within each physical lane. The
        // central lane carries lighter traffic than its neighbours.
        let surface_wear=smoothstep(.12,.77,.45*broken+.49*swale+.23*valley);
        lane_use=select(.05+.61*surface_wear,.62+.51*surface_wear,bay!=0.0);
        wander_lane=bay*(1.2+1.76*(valley-.5))+(swale-.5)*3.2;
        offset=xy.x-p.survey_apron.x-bay*p.survey_apron.z+sin(run*0.021+bay)*2.7;
        lane=(1.0-smoothstep(29.0,48.0,abs(offset)+ragged*5.0))
            *smoothstep(-2.0,6.0,run)*(1.0-smoothstep(390.0+bay*85.0,442.0+bay*85.0,run))*in_play;
    }
    let drive=max(land.z*in_play,max(lane,road));
    let rolling=smoothstep(0.065,0.33,1.0-n.y);
    let wall=smoothstep(0.20,0.54,1.0-n.y);
    let exposed=smoothstep(0.23,0.77,plant.g+ragged*0.63+rolling*0.34);
    let rock=max(road_cut,max(wall,exposed*(1.0-drive)));
    let moisture=saturate(plant.b+0.13*ragged);
    let shore=saturate(max(wet,flow.z+0.25*ragged));
    let wash=flow.w;
    // The survey stores probabilities in ground space, not colour. Keep
    // scars, actively worn lanes and the fluctuating waterline authoritative.
    var succession=vec4(0.);
    if textureNumLayers(range_ground_tex)>=23u && in_play>.001 {
        let eco=survey_at(xy,22);
        let fraction=saturate(1.+.64*ragged+.34*(broken-.5));
        succession=eco*(in_play*fraction*(1.-drive)*(1.-shore)*(1.-rolling));
    }
    var scree=vec4(0.);
    if textureNumLayers(range_ground_tex)>=24u && in_play>.001 {
        let deposit=survey_at(xy,23);
        let free=in_play*(1.-drive)*(1.-shore)*(1.-land.y);
        scree=deposit*free*vec4(1.,1.,1.-.87*road_cut,1.-.87*road_cut);
    }
    let stones_below=succession.b;
    let grove=succession.r*(1.-stones_below);
    let marsh=succession.g*(1.-.78*stones_below);
    let sage=succession.a*(1.-stones_below);
    let cover=saturate(0.31*valley+0.44*swale+0.25*broken+(grain-0.5)*0.29);
    let turf=saturate(plant.r*0.76+0.32*moisture+0.38*(1.0-cover)+0.18*ragged);
    let meadow=smoothstep(0.18,0.74,turf)*(1.0-rock)*(1.0-drive)*(1.0-0.57*shoulder)
        *(1.0-smoothstep(0.53,0.92,shore));
    let green=saturate(0.92*(1.0-smoothstep(0.31,0.75,cover))+0.56*moisture-0.24);
    let herb=mix(vec3(1.11,0.86,0.46),vec3(0.45,0.64,0.32),green);
    let dirt=mix(vec3(0.59,0.43,0.31),vec3(1.09,0.82,0.61),saturate(valley+0.49*ragged));
    let mottle=mix(0.71,1.31,smoothstep(0.26,0.79,grain*0.46+broken*0.26+flake*0.28));
    // Retain the measured texture contrast at distance. Only vary the light
    // soil / dry grass balance, leaving the colour of the underlying scan.
    let pigment=mix(dirt,herb,meadow)*vec3(1.40,1.11,0.92);
    s.albedo*=mix(vec3(1.0),pigment,0.43*(1.0-rock))*mix(1.0,mottle,0.61);
    // Most of the iron oxide is masked by organic material in the green
    // runs. Cool sage has a pale, reflective underside on the dry banks.
    // The dark conifer litter gets warmer in the sunny gaps in the canopy.
    let spray=max(marsh,max(grove,sage));
    if spray>.001 {
        let residue=mix(vec3(.48,.49,.35),vec3(.70,.80,.62),broken);
        let cuticle=mix(vec3(.43,.64,.48),vec3(.68,1.08,.96),.31+.69*swale);
        let greens=mix(vec3(.38,.78,.26),vec3(.84,.90,.38),smoothstep(.26,.65,cover));
        let leaf=mix(vec3(1.),residue,grove);
        let mat=mix(mix(leaf,cuticle,sage),greens,marsh);
        s.albedo*=mat;
        s.roughness=mix(s.roughness,.85,.58*spray);
    }
    s.f0=mix(0.020,0.033,rock);
    // The survey stores the fraction occupied by grass colonies. The same
    // value drives nearby geometry. Keep a distinct layer of dry stems and
    // broken seed heads visible after the last terrain tile has streamed out.
    // Root positions come from the very same plants that cast mesh shadows.
    // The survey describes the habitat and survives a blast. The finer field
    // tracks the surviving roots. Texture coordinates include padded pages.
    var roots=vec2(0.);
    if p.world_quality.z>1.5 {
        let dims=vec2<f32>(textureDimensions(root_cover,0));
        let out_rc=max(max(-xy,xy-dims*4.),vec2(0.));
        let rc_fade=1.-smoothstep(0.,16.,max(out_rc.x,out_rc.y));
        if rc_fade>.001 {
            let at=clamp(xy*.25,vec2(.5),dims-.5)/dims;
            roots=textureSampleLevel(root_cover,terrain_pbr_sampler,at,0.).rg*rc_fade;
        }
    }
    let habitat=smoothstep(.22,.88,plant.r+ragged*.39+.21*(swale-.5))
        *(1.-drive)*(1.-rock)*(1.-.78*shore)*(1.-.74*biome.x)*(1.-.42*shoulder);
    let root_soil=(1.-drive)*(1.-wall)*(1.-.62*wet);
    let litter=saturate(roots.g*(1.28+ragged+.56*(broken-.5)))*root_soil;
    let herb_bed=max(habitat+(1.-habitat)*litter,max(.68*marsh,.43*sage))*(1.-.91*stones_below);
    if herb_bed>.012 && textureNumLayers(terrain_albedo_h)>=20u {
        let scale=1./22.;
        let straw=sample_pbr_layer(18u,xy*scale,derivs.dpos_dx.xz*scale,derivs.dpos_dy.xz*scale);
        let fresh=smoothstep(.12,.79,moisture+.43*(1.-cover)+.28*plant.r-.28+.15*(biome.w-.5)+.22*litter);
        let stalks=mix(vec3(1.05,.82,.59),vec3(.39,.71,.30),fresh);
        let sage_leaf=mix(vec3(.40,.78,.54),vec3(.88,1.15,1.08),broken);
        let new_leaf=mix(vec3(.58,.93,.35),vec3(1.45,1.07,.27),smoothstep(.29,.79,swale));
        let hue=mix(mix(stalks,sage_leaf,sage),new_leaf,marsh);
        let crowns=smoothstep(.23,.82,straw.height+.28*ragged);
        // The rough seedbed is visible long after individual stems stop
        // resolving. Long drifts cross the finer footprints of the live roots.
        let drift=rot_anti_tile(xy)*vec2(.047,.094)+vec2(.82*swale,-.37*valley);
        let pocket=noise2_grad(drift);
        let dapple=noise2_grad(xy*.386+vec2(.54*pocket.x,.37*flake));
        let near=1.-smoothstep(.73,3.8,footprint);
        let crumbs=mix(.5,dapple.x,near);
        let cracks=straw.height+.52*ragged+.34*(crowns-.5);
        let density=.29*swale+.43*broken+.64*pocket.x+.23*crumbs+.23*cracks
            +.24*roots.g+.09*roots.r;
        let width=.16+.18*smoothstep(.72,4.,footprint);
        let stand=smoothstep(.99-width,.99+width,density);
        let bed=herb_bed*(.14+.15*crowns+.69*stand);
        let lifting=clamp(.31+.61*swale+.45*broken+.55*(flake-.5),.39,1.27);
        let blades=straw.albedo*hue*lifting*mix(vec3(1.,.92,.71),vec3(.62,.85,.58),stand);
        s.albedo=mix(s.albedo,blades,bed);
        s.albedo*=mix(1.,.76+.41*crumbs-.18*stand,herb_bed);
        let slope=straw.normal_xy*1.22+.12*pocket.yz+.072*dapple.yz*near;
        s.normal=safe_direction(s.normal+vec3(slope.x,0.,-slope.y)*bed);
        s.roughness=mix(s.roughness,straw.roughness,bed);
        let turf_ao=straw.ao*mix(.97,.68,stand);
        s.ao=select(s.ao*mix(1.,turf_ao,herb_bed),mix(s.ao,turf_ao,bed),transfer);
        s.f0=mix(s.f0,.013,herb_bed);
    }
    let base_ao=roots.r*root_soil*(1.-smoothstep(5.,17.,footprint));
    // Keep skylight occlusion centred on the roots. Direct and specular
    // sunlight follow the cast shadow and can move independently of it.
    let living=textureNumLayers(range_ground_tex)>=16u;
    if living {
        s.micro_shadow*=grass_transmission(xy,n,footprint,track_contact.x);
    }
    s.albedo*=mix(vec3(1.),vec3(.69,.77,.61),litter)*(1.-select(.24,.065,living)*base_ao);
    if !transfer {s.ao*=1.-.55*base_ao;}
    // Cross-bedded ferruginous sandstone with a softer, darker clay lens
    // under each sill. The world-space bedding continues through corners.
    if rock>0.001 {
        let local=pos-vec3(0.,p.terrain_wrap.w-1.0,0.);
        let oxidation=land.w;
        let t=local.y*0.081+0.0065*local.x-0.0033*local.z+(valley-0.5)*0.69;
        let ripple=0.5+0.5*sin(t+0.27*swale+0.29*grain);
        let strata=noise2_grad(vec2(t*1.4+0.35*swale,(local.x+local.z)*0.0037)).x;
        let seam=smoothstep(0.65,0.95,ripple*0.65+0.35*strata);
        let fracture=smoothstep(0.22,0.85,grain*0.41+0.29*broken+0.30*strata);
        let rust=mix(vec3(0.93,0.95,0.99),vec3(1.25,0.82,0.58),oxidation);
        let ledge=mix(vec3(0.46,0.40,0.34),vec3(1.18,1.10,1.0),fracture);
        let core=s.albedo;
        let siltstone=core*rust*ledge*(1.0-0.18*seam)*(0.79+0.43*swale);
        // Pale fractured beds are rough stone, including on the shelf.
        // Remove the grazing glare at the rim and retain a little texture
        // in shaded seams. Lichen colonizes the cooler sloping faces.
        let mineral=mix(vec3(.155,.15,.142),vec3(.21,.125,.076),oxidation);
        let weather=0.51*broken+0.24*flake+0.25*swale;
        let patina=smoothstep(0.58,0.84,weather+0.14*(biome.w-0.6)+0.13*moisture);
        var stone=mix(siltstone,min(mineral*1.52,siltstone+mineral*0.25),0.28);
        stone*=mix(vec3(1.),vec3(.62,.85,.58),patina*.58);
        s.albedo=mix(s.albedo,stone,rock);
        s.roughness=max(s.roughness,rock*mix(0.71,0.89,broken));
        s.ao*=mix(1.0,0.72+0.28*fracture,rock);
        s.roughness=clamp(s.roughness+0.09*(flake-0.45)*rock,0.18,0.97);
        // Weathered joint faces on the two high banks. Project the same
        // scalar field across the roof and the shear face. A changing
        // normal only selects a view of the joint, never its position.
        let shear_rock=smoothstep(.15,.55,1.-n.y)*rock;
        let slab=max(road_cut,.65*shear_rock)*in_play*(1.-land.y);
        if surveyed && slab>.012 && textureNumLayers(terrain_albedo_h)>=18u {
            let at=cut_datum(xy);
            let scaled=vec3(local.x,local.y-at.x,local.z);
            let dx=derivs.dpos_dx;
            let dy=derivs.dpos_dy;
            let scale=2.84;
            let sx=vec3(dx.x,dx.y-dot(dx.xz,at.yz),dx.z);
            let sy=vec3(dy.x,dy.y-dot(dy.xz,at.yz),dy.z);
            let joints=divide_rock(scaled*scale,n,WorldDerivs(sx*scale,sy*scale));
            let slope=joints.slope-vec3(at.y,0.,at.z)*joints.slope.y;
            let tangent=slope-n*dot(n,slope);
            let recess=saturate(.51-1.42*joints.hollow+.18*(valley-.5));
            let cement=mix(vec3(.79,.49,.32),vec3(1.59,1.15,.88),recess);
            let block=joints.albedo*cement*(.88+.21*swale);
            let split=abs(fract(scaled.y/76.+.5)-.5)*76.;
            let pixel=max(abs(sx.y),abs(sy.y));
            let bed_contact=1.-smoothstep(.0,2.1+pixel,split);
            let scarp=slab*(1.-smoothstep(27.,49.,footprint));
            s.albedo=mix(s.albedo,block,.74*scarp)
                 *(1.-.24*scarp*bed_contact*min(1.,2.1/max(pixel,.01)));
            s.normal=safe_direction(mix(s.normal,safe_direction(n+1.16*tangent),.83*scarp));
            s.roughness=mix(s.roughness,clamp(joints.rough,.63,.94),scarp);
            s.ao=mix(s.ao,joints.ao,scarp);
        }
    }
    if scree.x>.005 {
        let fault_pos=pos-vec3(0.,p.terrain_wrap.w-1.,0.);
        s=exposed_break(s,fault_pos,n,derivs,rock,scree,moisture,land.w);
    }
    // Fine gravel at the track edge, deposited silt and short green
    // verges. Noise is in metres, independent of the survey cell grid.
    let skirt=max(biome.y,rolling*plant.g*.74);
    let native_talus=smoothstep(.060,.56,skirt+.43*ragged)*smoothstep(.625,.85,n.y)
        *(1.-.94*drive)*(1.-.68*shore);
    let graded=saturate(scree.b*(.85+.36*broken+.35*ragged))*smoothstep(.44,.81,n.y);
    let powder=saturate(scree.a*(.78+.61*swale))*(1.-.7*graded)*smoothstep(.63,.9,n.y);
    let talus=max(native_talus,graded);
    let bank=land.y*smoothstep(1.0,8.0,pos.y-(p.terrain_wrap.w-1.0));
    let fan=max(shoulder,max(talus,max(rolling*(1.0-rock)*0.72,bank*(.56+.31*broken))));
    let deposited=max(powder,max(shore, max(wash, watercourse*0.44)));
    let gravel=(1.-road_cut)*max(stones_below,saturate(max(fan+drive,0.88*deposited)-rock*(0.68-0.61*talus)));
    var sorting=.5;
    if gravel>0.012 {
        let sc=1.0/33.0;
        let aggregate=sample_pbr_layer_broken(4u,xy*sc,derivs.dpos_dx.xz*sc,derivs.dpos_dy.xz*sc,swale,footprint);
        let chips=smoothstep(0.20,0.85,aggregate.height+0.27*ragged);
        let loam=mix(vec3(0.098,0.068,0.048),vec3(0.166,0.132,0.103),cover);
        let stain=smoothstep(0.33,0.70,0.40*swale+0.21*valley+0.24*broken+0.15*flake);
        let dust=loam*mix(vec3(0.67,0.62,0.60),vec3(1.26,1.14,0.97),stain);
        let scree_col=mix(dust,aggregate.albedo*vec3(1.25,0.87,0.67),0.36+0.56*chips);
        let calcite=mix(vec3(.24,.22,.187),aggregate.albedo*vec3(1.57,1.65,1.69),.26+.54*chips);
        // The channel is metres wide and a chip is a few centimetres.
        // On the floodplain, drifting fines gather between worn bars of
        // carbonate. The survey confines these seams to old riverbeds.
        var sorted_stone=calcite;
        if stones_below>.003 {
            let channel=vec2(dot(xy,vec2(.694,.72)),dot(xy,vec2(-.72,.694)));
            let bed=noise2_grad(channel*vec2(.0082,.023)
                +vec2(4.6-.7*swale,1.15*valley+.8*swale+.16*(broken-.5)));
            // Do not step at the two early-outs on a road cut or a
            // survey with only a narrow strip of sediment.
            sorting=mix(.5,bed.x,smoothstep(.003,.2,stones_below)*smoothstep(.012,.265,gravel));
            let size=.54*bed.x+.26*swale+.2*valley;
            let coat=smoothstep(.22,.74,.98-size+.09*(.5-broken)+.18*(.52-chips));
            let oxide=mix(vec3(.089,.053,.031),vec3(.183,.128,.081),stain);
            let dry=calcite*vec3(.93,.91,.85);
            let ferric=mix(aggregate.albedo*vec3(.86,.64,.49),oxide,.53+.3*(1.-chips));
            sorted_stone=mix(dry,ferric,coat*.92);
        }
        let gravel_col=mix(scree_col,sorted_stone,stones_below);
        let coating=gravel*clamp(0.46+0.42*chips+0.51*ragged,0.24,0.92);
        s.albedo=mix(s.albedo,gravel_col,coating);
        s.albedo*=mix(1.0,0.57+0.67*stain+0.23*(flake-0.5),gravel);
        let gravel_n=vec3(aggregate.normal_xy.x,0.0,-aggregate.normal_xy.y);
        s.normal=safe_direction(s.normal+gravel_n*gravel*(0.54+0.48*chips));
        // A buried surface cannot cast a second cavity shadow through
        // its cover. Use the same exposed proportions as the albedos.
        s.ao=select(s.ao*mix(1.,aggregate.ao,gravel),mix(s.ao,aggregate.ao,coating),transfer);
    }
    // Blocks disintegrate into smaller chips with the same parent colour
    // and bedding in the runout fan. Let the lichen and silt show through.
    if talus>.02 && textureNumLayers(terrain_albedo_h)>=18u {
        let scale=1./27.;
        let chips=sample_pbr_layer(15u,xy*scale,derivs.dpos_dx.xz*scale,derivs.dpos_dy.xz*scale);
        let chip=smoothstep(.22,.79,chips.height+.49*ragged);
        let mantle=talus*(.56+.42*chip);
        let red=land.w*smoothstep(.11,.61,skirt+.32*broken);
        let grain_col=chips.albedo*mix(vec3(1.,.98,.97),vec3(1.24,.67,.40),red);
        let dust_col=vec3(.204,.121,.073)*(.75+.46*swale+.34*ragged);
        let sorted=mix(grain_col,mix(dust_col,grain_col,.42+.53*chip),red);
        s.albedo=mix(s.albedo,sorted,mantle);
        s.normal=safe_direction(s.normal+vec3(chips.normal_xy.x,0.,-chips.normal_xy.y)*talus*.88);
        s.ao=select(s.ao*mix(1.,chips.ao*.83,talus),mix(s.ao,chips.ao*.83,mantle),transfer);
    }
    // The last material to settle is a fine, easily wetted mantle.
    if powder>.01 {
        let cap=powder*(.66+.23*swale)*(1.-.73*stones_below);
        let clay=mix(vec3(1.21,.96,.73),vec3(.79,.65,.56),moisture);
        s.albedo*=mix(vec3(1.),clay*(.77+.52*broken),cap);
        s.roughness=mix(s.roughness,mix(.92,.66,moisture),cap);
        s.normal=safe_direction(mix(s.normal,n,.46*cap));
    }
    // Rounded river aggregate is sorted into bars, exposed where the bank
    // is steep, and progressively buried in fine deposits on the wet side.
    let bank_strip=max(.93*stones_below,saturate(max(biome.z,shore*.74)*1.24+ragged*.26-.11));
    if bank_strip>.04 && textureNumLayers(terrain_albedo_h)>=20u {
        // Two area-preserving shears bend the bar along the wash. Apply
        // their exact Jacobian to the texture footprint and its transpose
        // to the slope. The normal and stones stay locked at every zoom.
        let crossflow=noise2_grad(vec2(xy.y*.026,16.91));
        let ax=xy.x+13.*(crossflow.x-.5);
        let backflow=noise2_grad(vec2(ax*.019,2.13));
        let bent=vec2(ax,xy.y+17.*(backflow.x-.5));
        let a=crossflow.y*(13.*.026);
        let b=backflow.y*(17.*.019);
        let jac=mat2x2<f32>(vec2(1.,b),vec2(a,1.+a*b));
        let pebbles=bar_pebbles(rot_anti_tile(bent)*.049,
            rot_anti_tile(jac*derivs.dpos_dx.xz)*.049,rot_anti_tile(jac*derivs.dpos_dy.xz)*.049);
        let pebbles_slope=transpose(jac)*inv_rot_anti_tile(pebbles.normal_xy*vec2(1.,-1.));
        // Gravel bars follow the same bent coordinates as the scans.
        // The long fraction shares the old channel with the iron fines.
        // The shorter strands shear and widen along it. A single soft
        // exposure threshold still resolves the height of individual chips.
        let strand=noise2_grad(vec2(dot(bent,vec2(.851,.526))*.022+.73*sorting,
                                    dot(bent,vec2(-.526,.851))*.047+.39*valley-.22*swale)).x;
        let bed_load=.44*(swale-.5)+.52*(sorting-.5)+.13*(valley-.5)
            +.55*(strand-.5)+.08*(grain-.5)+.26*rolling;
        let stones=smoothstep(.155,.845,.59+bed_load+1.15*(pebbles.height-.5));
        let part=bank_strip*smoothstep(.04,.12,bank_strip)*stones*(1.-drive)*(1.-wall);
        let cobble=mix(vec3(1.04,.96,.93),vec3(1.24,1.31,1.35),stones_below);
        s.albedo=mix(s.albedo,pebbles.albedo*cobble,part);
        s.normal=safe_direction(s.normal+vec3(pebbles_slope.x,0.,pebbles_slope.y)*part*.93);
        s.ao=select(s.ao*mix(1.,pebbles.ao*.84,part),mix(s.ao,pebbles.ao*.84,part),transfer);
        s.roughness=mix(s.roughness,pebbles.roughness,part);
    }
    // Fade traffic out on the loading pads and garage approaches.
    // The unsigned distance to a road's endpoint otherwise closes
    // every pair of tread marks into a perfectly round hairpin.
    let traffic=road*land.x;
    let wander=6.4*(swale-.5)+1.85*(broken-.5)+4.*(valley-.5);
    let track=field.y*96.+wander;
    let strips=mix(abs(track-13.6),abs(abs(offset+wander_lane)-12.8),lane);
    let strip=max(traffic,lane);
    var rut_dist=strips;
    var contact=1.-smoothstep(2.4,5.7+footprint,strips+ragged);
    var former=abs(track-29.+12.*(valley-.5));
    var joining=0.;
    var pass_dir=vec3(0.);
    // The survey stores an oriented distance to each centreline. Resolve
    // both track pads *after* filtering, including through-traffic at a T.
    if traffic>.001 && textureNumLayers(range_ground_tex)>=8u {
        let corridors=survey_at(xy,7);
        joining=corridors.a*(1.-lane);
        if joining>0. {
            let axis=(corridors.rgb-.5)*128.;
            let signed_rut=abs(axis)-vec3(13.6,13.,13.)+wander;
            let dist=abs(signed_rut);
            let bias=vec3(1.,.51+.45*swale,.94-.41*swale);
            let mark=(1.-smoothstep(vec3(1.95),vec3(5.5+footprint),dist+ragged))*bias;
            let intensity=1.-(1.-mark.x)*(1.-mark.y)*(1.-mark.z);
            contact=mix(contact,intensity,joining);
            let nearest=min(min(dist.x,dist.y),dist.z);
            rut_dist=mix(rut_dist,nearest,joining);
            former=mix(former,abs(abs(axis.x)-29.+12.*(valley-.5)),joining);
            let weight=max(vec3(0.),1.-(dist-nearest)*.47)*bias;
            pass_dir=weight*sign(axis)*sign(signed_rut)/max(.001,dot(weight,vec3(1.)));
        }
    }
    let tread=contact*strip*saturate((.31+.68*swale+.28*broken)*mix(1.,lane_use,lane));
    let edge_cut=1.-smoothstep(.35,1.65+footprint,abs(rut_dist-4.9));
    let edge=edge_cut*strip;
    // A wide, older pass is only visible where compacted fines survived.
    let old=(1.-smoothstep(2.,7.1+footprint,former))*traffic*smoothstep(.22,.77,cover);
    let packed=clamp(tread*(.70+.68*cover)+old*.6,0.,1.);
    // Fines wash off the crown into the ruts. The heaved shoulders are
    // left crumbly. Use the actual nearest road axis, even at a junction.
    let loose=smoothstep(.35,.76,swale*.38+valley*.21+broken*.33+flake*.16);
    let mat=drive*(1.-land.z)*(1.-packed);
    let loam=mix(vec3(.74,.58,.46),vec3(1.,.96,.89),loose);
    s.albedo*=mix(vec3(1.),loam,mat);
    // The banks contain coarse spoil. A cut exposes pale ochre while
    // vegetation catches in the stable patches. Use the same heightfield
    // as the ruts, so a patch stays fixed on a bank through zoom changes.
    if bank>.01 && textureNumLayers(terrain_albedo_h)>=20u {
        let grad=vec2(1./37.,1./36.);
        let expected=dot(survey_at(xy,0).zw,vec2(255.0,65280.0));
        let trace=clamp((pos.y-expected)*.145,-1.,1.);
        let dune=noise2_grad(xy*vec2(.032,.21)+vec2(swale*.67,broken*.85)).x;
        let incision=smoothstep(.35,.85,.56*dune+.27*broken+.19*flake-.44*trace);
        let soil=sample_pbr_layer(12u,xy*grad,derivs.dpos_dx.xz*grad,derivs.dpos_dy.xz*grad);
        let turf=sample_pbr_layer(14u,xy*.06,derivs.dpos_dx.xz*.06,derivs.dpos_dy.xz*.06);
        let deposit=smoothstep(.15,.83,soil.height*.46+.33*broken+.21*swale+.62*ragged-.29*incision);
        let shade=smoothstep(.18,.62,moisture+.24*biome.w-.41*(swale-.51));
        let cohort=.24*biome.w+.25*(1.-cover)+.28*litter+.24*roots.r+.72*ragged+.25*green;
        let colony=smoothstep(.36,.79,cohort+.49*(turf.height-.5)+.21*trace)*(1.-.84*incision);
        let mulch=turf.albedo*mix(vec3(1.,.88,.62),vec3(.71,.81,.45),shade);
        let ochre=soil.albedo*mix(vec3(.56,.39,.27),vec3(1.35,1.22,1.01),deposit);
        let part=bank*(.60+.19*flake)*(1.-packed);
        s.albedo=mix(s.albedo,mix(ochre,mulch,colony)*mix(.69,1.26,broken),part);
        s.roughness=mix(s.roughness,mix(soil.roughness,turf.roughness,colony),part);
        let slope=mix(soil.normal_xy,turf.normal_xy,colony);
        let normal_d=vec3(slope.x,0.,-slope.y);
        s.normal=safe_direction(s.normal+(normal_d-n*dot(n,normal_d))*part*1.12);
        s.ao=mix(s.ao,mix(soil.ao,turf.ao,colony),part);
        // Drainage on the four constructed banks. The firing lanes run
        // along Z and water crosses their sides. A trunk winds as it
        // descends, broadens at the toe and deposits pale grains there.
        let rise=pos.y-(p.terrain_wrap.w-1.);
        let low_bank=1.-smoothstep(4.,24.,rise);
        let lean=abs(n.x)*smoothstep(0.,.55,abs(n.x));
        let shoulder_mask=bank*(1.-smoothstep(.07,.46,lane))*(1.-wall);
        let reach=shoulder_mask*(.32+.68*smoothstep(.03,.41,lean));
        let drift=noise2_grad(xy*vec2(.023,.016)+vec2(23.1,4.7));
        let meander=xy.y+13.*(drift.x-.5)+.07*xy.x;
        let runnel=noise2_grad(vec2(meander*.061,xy.x*.013)+vec2(.94,9.3));
        let spoke=noise2_grad(vec2((meander+3.1*broken)*.185,xy.x*.041));
        let trunk=runnel.x-.52+.17*(spoke.x-.5);
        let width=.077+.054*low_bank+.056*swale;
        let runoff=smoothstep(.27,.73,.68*swale+.52*broken+.18*valley-.15);
        let fp=max(length(derivs.dpos_dx.xz),length(derivs.dpos_dy.xz));
        let blur=clamp(fp*.034,.026,.26);
        let thin=1.-smoothstep(1.7,7.4,fp);
        let cut=1.-smoothstep(width-blur,width+blur,abs(trunk));
        let fork=(1.-smoothstep(.016,.117+blur,abs(spoke.x-.53)))*smoothstep(.4,.83,broken);
        let active_cut=max(.62*fork*thin,cut)*runoff;
        let bed=reach*active_cut*thin*(.54+.53*flake);
        let seep=low_bank*bed;
        let sand=soil.albedo*vec3(1.38,.95,.58);
        let fleck=smoothstep(.33,.86,.54*soil.height+.22*turf.height+.17*flake+.21*swale);
        let chips=mix(ochre,sand,fleck)*(.60+.76*broken);
        let crown=shoulder_mask*smoothstep(12.,32.,rise)*(.45+.44*swale);
        let dry=mix(chips,mulch,saturate(.91*colony+.51*crown+.13*(1.-shade)));
        s.albedo=mix(s.albedo,dry,reach*.80);
        s.albedo*=mix(vec3(1.),vec3(.43,.34,.25),bed);
        s.albedo+=sand*(.46*seep*fleck);
        s.roughness=clamp(s.roughness-.11*seep+.055*crown,.28,.96);
        s.ao*=1.-.33*bed;
        // Place the strongest surface gradient on the lip, fading
        // it before the channel drops below pixel size.
        let contour=vec2(.07,1.)+drift.yz*vec2(.299,.208);
        let crossfall=vec2(.013*runnel.z,0.)+.061*runnel.y*contour;
        let cut_n=vec3(crossfall.x,0.,crossfall.y)*(-trunk*53.);
        let slope_n=clamp(cut_n,vec3(-.44),vec3(.44))*reach*cut*thin*runoff;
        s.normal=safe_direction(s.normal+slope_n-n*dot(n,slope_n));
    }
    s.albedo*=(1.0-.52*packed+.20*edge);
    s.roughness=clamp(s.roughness-.105*packed,0.28,0.94);
    s.f0=mix(s.f0,.022,traffic*.78);
    s.normal=safe_direction(mix(s.normal,n,packed*.28));
    if strip>.01 && rut_dist<10. && footprint<3. {
        let span=vec2(4.,0.);
        let grad=vec2(survey_at(xy+span,1).y-survey_at(xy-span,1).y,
                      survey_at(xy+span.yx,1).y-survey_at(xy-span.yx,1).y)*12.;
        var across=mix(grad*sign(track-13.6),vec2(sign(offset+wander_lane)*sign(abs(offset+wander_lane)-12.8),0.),lane);
        if joining>0. {
            let gu=survey_at(xy+span,7).rgb-survey_at(xy-span,7).rgb;
            let gv=survey_at(xy+span.yx,7).rgb-survey_at(xy-span.yx,7).rgb;
            across=mix(across,vec2(dot(gu,pass_dir),dot(gv,pass_dir))*16.,joining);
        }
        let lip=(smoothstep(.75,3.8,rut_dist)-smoothstep(3.8,6.6,rut_dist))*.26
                -(smoothstep(4.5,6.5,rut_dist)-smoothstep(6.5,9.2,rut_dist))*.15;
        let slope=strip*lip*(1.-smoothstep(.8,3.,footprint))*(1.24-.7*loose);
        s.normal=safe_direction(s.normal-vec3(across.x,0.,across.y)*slope);
        s.ao*=1.-tread*.14;
    }
    let wheelway=max(road,lane);
    if wheelway+shoulder>.004 {
        // Gravel accumulates intermittently on the raised centreline,
        // along the shoulder and in the gaps left by older wheel paths.
        let band=(1.-smoothstep(3.,10.,track+5.*ragged))*(1.-joining*.75);
        let vein=smoothstep(.15,.80,broken*.63+swale*.58+valley*.43+grain*.38-.47);
        let tooth=smoothstep(.48,.78,flake*.56+grain*.53+broken*.33-.12);
        let trail=(1.-packed)*max(shoulder,band*traffic);
        let grit=trail*vein*tooth;
        let part=clamp(shoulder*(.6+.7*ragged)+band*traffic*.64,0.,1.);
        let hue=mix(vec3(.57,.415,.28),vec3(.73,.85,.36),saturate(vein*.85+moisture-.38));
        s.albedo*=mix(vec3(1.),hue,part*vein*.86);
        s.albedo*=1.-.33*grit-.27*wheelway*(1.-vein);
        s.roughness=clamp(s.roughness+.065*part+.04*wheelway*(1.-packed),.25,.94);
        s.ao*=1.-.19*grit;
    }
    // Existing service roads, surveyed separately from the roads that
    // are physically graded. Interpolate the distance, then resolve the
    // individual tread pads. The short spurs fade out before the last point.
    // Relict alluvial channels at the two ends of the plateau. Red gravel
    // and wet clay should span the whole approach, not follow each vehicle.
    var floodplain=0.;
    var sediment=0.;
    var shingle=0.;
    if textureNumLayers(range_ground_tex)>=18u {
        if reference_ground_layout() {
            let extent=min(max(xy.x,xy.y),max(map_sz.x-xy.x,map_sz.y-xy.y));
            let terrace=pos.y-p.terrain_wrap.w+1.;
            floodplain=(1.-smoothstep(2230.,2760.,extent))*(1.-smoothstep(7.,54.,abs(terrace)))*
                in_play*(1.-drive)*(1.-wall)*(1.-shore);
        } else {
            floodplain=max(succession.g,succession.b)*(1.-wall);
        }
        if floodplain>.001 {
            let wet_bank=smoothstep(.22,.64,plant.b+.14*ragged);
            let outwash=smoothstep(.065,.34,plant.g+.18*ragged+.08*(valley-.5));
            let moss=smoothstep(.34,.79,biome.w-.19*ragged);
            shingle=floodplain*outwash;
            sediment=floodplain*wet_bank*(1.-outwash);
            let loess=mix(vec3(1.09,1.,.85),vec3(.70,.77,.45),moss*plant.r);
            let opened=.28*broken+.72*valley;
            let sunbleached=mix(vec3(.82,.87,.93),vec3(1.31,1.52,1.64),broken);
            let graded=mix(vec3(.77,.78,.79),vec3(1.19,1.29,1.34),opened);
            let grey=mix(sunbleached,graded,stones_below);
            s.albedo*=mix(vec3(1.),loess,floodplain*.55);
            s.albedo*=mix(vec3(1.),grey,shingle);
            s.albedo*=mix(vec3(1.),vec3(.46,.51,.55),sediment);
            s.roughness=clamp(s.roughness+.082*shingle-.167*sediment,.32,.94);
        }
    }

    var yard_run=0.;
    var wet_rut=0.;
    if textureNumLayers(range_ground_tex)>=13u && in_play>.001 {
        let work=survey_at(xy,12);
        if max(work.r,max(work.g*work.b,work.a))>.002 && n.y>.68 {
            let on_ground=smoothstep(.70,.95,n.y)*in_play;
            // The apron and haul lanes retain their surveyed clearance.
            let decay=smoothstep(.22,.74,.57*valley+.28*swale+.16*broken+.45*ragged);
            // Sand drifts, weathering and older washes interrupt the surface.
            let weathering=saturate(.31+.39*shingle+.48*sediment+.24*decay+.94*ragged);
            let remnant=mix(1.,.84*weathering+.16,floodplain);
            let route=service_route(work,on_ground,swale,valley,ragged,remnant);
            yard_run=route.run;
            let hard=route.hard;
            let age=route.age;
            let lanes=route.lanes;
            let scale=1./23.;
            let gravel_uv=rot_anti_tile(xy)*scale;
            let slag=sample_pbr_layer_broken(4u,gravel_uv,rot_anti_tile(derivs.dpos_dx.xz)*scale,
                rot_anti_tile(derivs.dpos_dy.xz)*scale,1.-valley,footprint);
            let chips=smoothstep(.27,.75,slag.height+.59*ragged);
            let grade=saturate(.6*swale+.49*broken+.28*valley+.28*ragged-.18);
            // Read burial across beds (7 m), pockets (1.6 m) and the
            // filtered scan. Never put a high-frequency mask on the ruts.
            let high=mix(slag.height,.5,smoothstep(1.,5.,footprint));
            let refill=smoothstep(.39,.72,.51*swale+.31*(1.-broken)+.18*high);
            // Limit the broadened edge to half the track spacing and
            // conserve contrast per area once the footprint exceeds 1 dm.
            let feather=min(footprint,8.);
            let imprint=(1.-.81*refill)*(8./(8.+max(0.,footprint-1.)));
            // Let existing root litter and sediment show through on the
            // soft margin, preserving the hardstand and physical clearances.
            let fringe=route.edge*(1.-route.run);
            let visible=1.-(1.-hard)*(.39*refill+.43*litter*fringe);
            let yard_fines=clamp(.21+.41*valley+.48*swale+.35*ragged+.08*(flake-.5),0.,1.);
            let scraped=smoothstep(.35,.76,1.-yard_fines+.26*(chips-.5));
            let coating=service_bed(vec4(s.albedo,s.roughness),vec4(slag.albedo,slag.roughness),
                route,visible,chips,grade,decay,ragged,scraped,floodplain);
            let aggregate=coating.aggregate;
            s.albedo=coating.material.rgb;
            let normals=inv_rot_anti_tile(vec2(slag.normal_xy.x,-slag.normal_xy.y));
            s.normal=safe_direction(s.normal+vec3(normals.x,0.,normals.y)*aggregate*(1.17-.43*hard));
            s.roughness=coating.material.w;
            s.ao*=mix(1.,slag.ao,aggregate);

            let ax=route.distance_dm+vec2(wander*1.58,2.4*(broken-.5)+5.7*(valley-.5));
            let offset_rut=ax-vec2(13.6,14.4);
            let dist=abs(offset_rut);
            let track_cut=(1.-smoothstep(vec2(1.82),vec2(5.16+feather),dist+vec2(ragged)))*age;
            let passage=.3*swale+.27*broken+.33*valley+.16*flake+.43*ragged;
            let polish=smoothstep(.33,.74,passage);
            // The through route carries a wider chassis. Old service
            // tracks disappear first in refill and under windblown fines.
            let strength=age*vec2(.38+.61*polish,.21+.68*smoothstep(.18,.58,.96-passage))*(1.-packed*.53);
            let pad_weight=vec2(.75,.85)*track_cut*strength;
            let cut=1.-(1.-pad_weight.x)*(1.-pad_weight.y);
            let age_offset=abs(ax-vec2(20.3-7.*(valley-.5),9.2+11.8*(swale-.5)));
            let slip=1.-smoothstep(vec2(1.8),vec2(5.1+feather),age_offset+vec2(1.75*ragged));
            let erased=saturate(slip.x*lanes.x*.61+slip.y*lanes.y*.78)*(1.-polish)*(.2+.42*broken);
            let tread_pad=mix(cut*(.54+.46*grade),1.,erased)*imprint;
            let lip=(1.-smoothstep(vec2(.52),vec2(2.4+feather),abs(dist-vec2(5.))))*strength*imprint;
            let torn=max(lip.x,lip.y)*(.63+.44*grade);
            let rise=saturate(.36*route.edge*torn+.48*torn+.34*route.edge*chips*visible);
            s.albedo*=mix(vec3(1.),vec3(.48,.41,.36),tread_pad)*(1.+rise*.35);
            s.normal=safe_direction(mix(s.normal,n,tread_pad*.45));
            s.roughness=clamp(s.roughness+.04*rise-.18*tread_pad,.31,.94);
            s.ao*=1.-.13*tread_pad;
            if min(dist.x,dist.y)<10. && footprint<3. {
                let step=vec2(4.,0.);
                let du=survey_at(xy+step,12).rg-survey_at(xy-step,12).rg;
                let dv=survey_at(xy+step.yx,12).rg-survey_at(xy-step.yx,12).rg;
                let slope=strength*imprint*sign(offset_rut)*(smoothstep(vec2(.5),vec2(3.1),dist)
                    -smoothstep(vec2(3.1),vec2(6.7),dist))*(1.-smoothstep(.75,3.,footprint));
                s.normal=safe_direction(s.normal+vec3(dot(du,slope),0.,dot(dv,slope))*2.07);
            }
            // Preserve the wider drainage mask independently of the visible tread.
            let repair=smoothstep(.41,.70,grade*.73+.47*slag.height+.42*ragged-.23);
            let puddled=hard*(1.-repair)*smoothstep(.59,.87,1.-valley+.39*ragged);
            wet_rut=tread_pad+.74*puddled+.53*coating.churn;
            yard_run=max(yard_run,saturate(hard*1.16));
        }
    }
    // Capillary darkening and shallow films in the drainage fan. The large
    // bodies are actual simulated water with a separate refraction pass.
    let puddle_mask=wash*.46+shore*.35+max(max(road,lane),yard_run*.68)*.27+.18*max(tread,wet_rut);
    let shallow=smoothstep(0.972,0.998,n.y);
    let pool=puddle_mask+0.64*(doline-0.5)+0.55*(swale-0.5)+0.38*(broken-0.5)
            +0.26*(flake-0.5)+0.25*(0.5-grain)+0.22*watercourse;
    let margin=smoothstep(0.23,0.85,biome.z+0.55*ragged)*(1.0-rolling);
    let mud=saturate(0.53*shore+0.45*margin+0.30*wash+0.18*moisture+shallow*0.4*smoothstep(0.38,0.74,pool));
    // Depression capacity comes from the survey; the waterline can also
    // move independently with the simulation. Keep upland stone matte.
    let low=saturate(.38*doline+.26*watercourse+.24*moisture+.20*wheelway+.24*yard_run);
    // The wet meadow fringe is wider than its active channel. A film can
    // accumulate at its foot where runoff and a local depression coincide.
    let catchment=smoothstep(.35,.76,.41*doline+.43*watercourse+.35*moisture);
    let rill=marsh*catchment*(.39+.23*rain);
    let collected=pool+.35*margin+.18*wash+sediment*(.066+.185*rain)+rill;
    let standing=smoothstep(.80,.96,collected+.06*low);
    let drizzled=rain*smoothstep(.46,.79,low)*smoothstep(.42,.82,collected+.22*low);
    let film=shallow*surface_film(max(standing,drizzled),track_contact);
    s.albedo=mix(s.albedo,s.albedo*vec3(0.38,0.36,0.30),mud);
    s.albedo*=mix(vec3(1.0),vec3(0.42,0.35,0.25),margin)*(1.0-0.50*film);
    s.roughness=mix(mix(s.roughness,0.62,mud),0.115,film);
    s.f0=mix(s.f0,0.0204,film);
    s.film=film;
    s.normal=safe_direction(mix(s.normal,vec3(0.0,1.0,0.0),film*0.92));
    let porous=in_play*(1.-drive)*(1.-film)*(1.-.85*shore)*(1.-.87*mud);
    s.albedo=valley_pigment(s.albedo,field,plant,biome,land,succession,rock,porous);
    let undergrowth=1.-.34*biome.x-.14*talus;
    let shade=select(mix(1.,.71+.29*plant.w,1.-film),1.-.55*base_ao,transfer);
    s.ao*=shade*undergrowth;
    return s;
}

struct TerrainPom {
    pos:vec3<f32>,
    self_shadow:f32,
    cavity_ao:f32,
};

fn sample_pom_height(
    layer_idx:i32,
    uv_sc:vec2<f32>,
    breakup_w:f32,
    ash_idx:i32,
    ash_sc:vec2<f32>,
    ash_w:f32,
    intact_concrete:bool,
    xz:vec2<f32>,
    ddx_xz:vec2<f32>,
    ddy_xz:vec2<f32>,
)->f32 {
    let uv1=xz*uv_sc;
    let ddx1=ddx_xz*uv_sc;
    let ddy1=ddy_xz*uv_sc;
    var h=textureSampleGrad(
        terrain_albedo_h,
        terrain_pbr_sampler,
        uv1,
        layer_idx,
        ddx1,
        ddy1,
    ).a;
    if breakup_w>0.001 {
        let s2_scale=0.382;
        let uv2=rot_anti_tile(uv1*s2_scale)+vec2(0.37,0.71);
        let h2=textureSampleGrad(
            terrain_albedo_h,
            terrain_pbr_sampler,
            uv2,
            layer_idx,
            rot_anti_tile(ddx1*s2_scale),
            rot_anti_tile(ddy1*s2_scale),
        ).a;
        let ha=h+(1.0-breakup_w);
        let hb=h2+breakup_w;
        let ma=max(ha,hb)-0.22;
        let ba=max(ha-ma,0.0);
        let bb=max(hb-ma,0.0);
        h=mix(h,h2,bb/max(ba+bb,1e-4));
    }
    if ash_w>0.01 {
        let h_ash=textureSampleGrad(
            terrain_albedo_h,
            terrain_pbr_sampler,
            xz*ash_sc,
            ash_idx,
            ddx_xz*ash_sc,
            ddy_xz*ash_sc,
        ).a;
        h=mix(h,h_ash,ash_w);
    }
    if intact_concrete {
        // 28 mm recessed architectural expansion joint on 6.0 m (60 dm) pours.
        let local=(fract(xz/60.0)-vec2(0.5))*60.0;
        let border=vec2(30.0)-abs(local);
        let groove=1.0-smoothstep(0.08,0.24,min(border.x,border.y));
        h=max(0.0,h-0.55*groove);
    }
    return clamp(h,0.0,1.0);
}

// Close-up (<25 m, px_fp < 0.25) 4-step Parallax Occlusion Mapping + secant
// intersection refinement + 3-tap horizon-scaled directional height self-shadow
// on terrain_albedo_h.a. Strictly 0.00 ms at RTS tactical altitudes.
fn evaluate_terrain_pom(
    code:u32,
    pos:vec3<f32>,
    face_n:vec3<f32>,
    v:vec3<f32>,
    sun:vec3<f32>,
    px_fp:f32,
    stamps:GroundStampSample,
    immersion:f32,
    wet:f32,
    derivs:WorldDerivs,
    macro_g:f32,
    canopy_w:f32,
    water_near:f32,
)->TerrainPom {
    if !(px_fp<0.25 && face_n.y>0.72 && p.world_quality.x>0.5 && p.terrain_pbr.x>0.5) {
        return TerrainPom(pos,1.0,1.0);
    }
    // Proving Ground v2 natural ground uses multi-material surveyed `range_plain` /
    // `range_ground` splats (gravel roads, rotated sandstone shelves, meadows, pebbles);
    // never cast single-layer soil clod shadows across those multi-material splats.
    if p.survey_grid.x>0.0 && p.world_quality.z>1.5 && natural_ground(code) {
        return TerrainPom(pos,1.0,1.0);
    }
    let dist_fade=1.0-smoothstep(0.10,0.25,px_fp);
    let slope_fade=smoothstep(0.72,0.86,face_n.y);
    let dry_fade=(1.0-clamp(immersion,0.0,1.0))*(1.0-0.65*clamp(wet,0.0,1.0));
    var pom_w=dist_fade*slope_fade*dry_fade;
    if pom_w<=0.001 {
        return TerrainPom(pos,1.0,1.0);
    }

    var dom_code=code;
    var layer=voxel_to_terrain_layer(code,macro_g,canopy_w,water_near);
    let do_splat=natural_ground(code) || code==2u;
    if do_splat {
        // Match `sample_planar_ground`'s 3.5-voxel domain-warped 2x2 neighbor splat
        // and smoothly attenuate POM across multi-material concrete/road/grass verges.
        let warp=clamp(
            noise2_grad(pos.xz*0.048+vec2(4.1,9.7)).yz*1.65+noise2_grad(pos.xz*0.16+vec2(11.3,2.7)).yz*0.55,
            vec2(-2.0),
            vec2(2.0),
        );
        let stride=3.5;
        let spos=(pos.xz+warp)/stride-vec2(0.5);
        let cell=floor(spos);
        let f=fract(spos);
        let b0=vec2<i32>(round(cell*stride));
        let b1=vec2<i32>(round((cell+vec2(1.0))*stride));
        let by=i32(floor(pos.y-face_n.y*0.18));

        let m00=planar_neighbor_material(b0.x,by,b0.y);
        let m10=planar_neighbor_material(b1.x,by,b0.y);
        let m01=planar_neighbor_material(b0.x,by,b1.y);
        let m11=planar_neighbor_material(b1.x,by,b1.y);

        let c00=select(code,m00,terrain_splat_eligible(m00));
        let c10=select(code,m10,terrain_splat_eligible(m10));
        let c01=select(code,m01,terrain_splat_eligible(m01));
        let c11=select(code,m11,terrain_splat_eligible(m11));

        let l00=voxel_to_terrain_layer(c00,macro_g,canopy_w,water_near);
        let l10=voxel_to_terrain_layer(c10,macro_g,canopy_w,water_near);
        let l01=voxel_to_terrain_layer(c01,macro_g,canopy_w,water_near);
        let l11=voxel_to_terrain_layer(c11,macro_g,canopy_w,water_near);

        if l00==l10 && l00==l01 && l00==l11 {
            layer=l00;
            dom_code=c00;
        } else {
            let w00=(1.0-f.x)*(1.0-f.y);
            let w10=f.x*(1.0-f.y);
            let w01=(1.0-f.x)*f.y;
            let w11=f.x*f.y;
            let la=l00;
            let ca=c00;
            var wa=w00;
            var lb=255u;
            var cb=code;
            var wb=0.0;
            if l10==la {wa+=w10;} else {lb=l10;cb=c10;wb+=w10;}
            if l01==la {wa+=w01;}
            else if lb==255u || l01==lb {lb=l01;cb=c01;wb+=w01;}
            else if w01>wb {lb=l01;cb=c01;wb=w01;} else {wa+=w01;}
            if l11==la {wa+=w11;}
            else if lb==255u || l11==lb {lb=l11;cb=c11;wb+=w11;}
            else if w11>wb {lb=l11;cb=c11;wb=w11;} else {wa+=w11;}

            let dom_w=max(wa,wb)/max(wa+wb,1e-4);
            layer=select(la,lb,wb>wa && lb!=255u);
            dom_code=select(ca,cb,wb>wa && lb!=255u);
            pom_w*=smoothstep(0.78,0.96,dom_w);
        }
    }

    // Smoothly attenuate single-layer POM where secondary biome overlays override the base layer.
    var overlay_w=0.0;
    if dom_code==1u && canopy_w<=0.55 && water_near<=0.35 && macro_g>0.60 {
        overlay_w=max(overlay_w,smoothstep(0.60,0.88,macro_g)*0.72);
    }
    if dom_code==8u && water_near<=0.12 && (water_near>0.02 || macro_g>0.56) {
        overlay_w=max(overlay_w,max(smoothstep(0.02,0.12,water_near),smoothstep(0.56,0.86,macro_g)*0.55));
    }
    if dom_code==6u && layer==6u {
        overlay_w=max(overlay_w,max(volcanic_mass(pos.y,macro_g),0.64*(1.0-smoothstep(0.17,0.42,macro_g))));
    }
    if (dom_code==7u || dom_code==1u) && canopy_w>0.06 && canopy_w<0.62 {
        overlay_w=max(overlay_w,smoothstep(0.06,0.52,canopy_w));
    }
    pom_w*=1.0-clamp(overlay_w,0.0,1.0);
    if pom_w<=0.001 {
        return TerrainPom(pos,1.0,1.0);
    }

    var pom_depth=0.18;
    if layer==10u {
        pom_depth=select(0.15,0.22,dom_code==12u);
    } else if layer==11u {
        pom_depth=0.24;
    } else if layer==6u || layer==7u {
        pom_depth=0.26;
    } else if layer==4u {
        pom_depth=0.24;
    } else if layer==3u {
        pom_depth=0.11;
    } else if layer==2u {
        pom_depth=0.16;
    } else if layer==1u {
        pom_depth=0.15;
    }

    let max_layer=textureNumLayers(terrain_albedo_h)-1u;
    let layer_idx=i32(min(layer,max_layer));
    let base_sc=layer_inv_scale(layer);
    let uv_sc=vec2(base_sc,-base_sc);
    let breakup_w=select(
        0.0,
        clamp(0.24+0.30*smoothstep(0.20,0.80,macro_g)+0.14*smoothstep(0.45,2.4,px_fp),0.20,0.58),
        natural_ground(dom_code),
    );
    let ash_idx=i32(min(9u,max_layer));
    let ash_s=layer_inv_scale(9u);
    let ash_sc=vec2(ash_s,-ash_s);
    let can_ash=dom_code!=2u && dom_code!=13u;
    let ash_w=select(0.0,smoothstep(0.08,0.72,stamps.blast_fracture)*0.82,can_ash);
    pom_depth=mix(pom_depth,0.25,ash_w);
    let intact_concrete=code==2u && face_n.y>=0.78 && stamps.blast_fracture==0.0 && stamps.scorch_matte==0.0;

    let ddx_xz=derivs.dpos_dx.xz;
    let ddy_xz=derivs.dpos_dy.xz;

    // Project view ray onto the surface tangent plane with bounded grazing reach.
    let nv=max(dot(face_n,v),0.30);
    var disp_3d=-(v-face_n*dot(face_n,v))*(pom_depth/nv);
    let max_reach=pom_depth*2.2;
    let disp_len=length(disp_3d);
    if disp_len>max_reach {
        disp_3d*=max_reach/disp_len;
    }

    // 4-step POM raymarch + secant linear intersection refinement.
    var prev_u=0.0;
    var prev_d=1.0-sample_pom_height(
        layer_idx,uv_sc,breakup_w,ash_idx,ash_sc,ash_w,intact_concrete,pos.xz,ddx_xz,ddy_xz,
    );
    var hit_u=0.0;
    if prev_d>0.001 {
        var cur_u=0.0;
        var cur_d=prev_d;
        for(var k=1u;k<=4u;k++) {
            cur_u=f32(k)*0.25;
            cur_d=1.0-sample_pom_height(
                layer_idx,uv_sc,breakup_w,ash_idx,ash_sc,ash_w,intact_concrete,
                pos.xz+disp_3d.xz*cur_u,ddx_xz,ddy_xz,
            );
            if cur_u>=cur_d {
                break;
            }
            prev_u=cur_u;
            prev_d=cur_d;
        }
        let before=max(prev_d-prev_u,0.0);
        let after=max(cur_u-cur_d,0.0);
        let sec_w=before/max(before+after,1e-5);
        hit_u=clamp(mix(prev_u,cur_u,sec_w),0.0,1.0);
    }

    let pom_pos=pos+disp_3d*(hit_u*pom_w);
    let h_hit=clamp(
        max(
            1.0-hit_u,
            sample_pom_height(
                layer_idx,uv_sc,breakup_w,ash_idx,ash_sc,ash_w,intact_concrete,
                pom_pos.xz,ddx_xz,ddy_xz,
            ),
        ),
        0.0,
        1.0,
    );
    let cavity_ao=mix(1.0,1.0-0.14*hit_u,pom_w);

    // 3-tap directional height self-shadow along the sun vector at exact physical sun elevation.
    var self_shadow=1.0;
    let sun_nl=dot(face_n,sun);
    let sun_tangent=(sun-face_n*sun_nl).xz;
    let sun_horiz=length(sun_tangent);
    let rem_h=1.0-h_hit;
    if sun_nl>0.04 && sun_horiz>1e-4 && rem_h>0.025 {
        let sun_dir_xz=sun_tangent/sun_horiz;
        let tan_sun=sun_nl/sun_horiz;
        let exit_len=min((rem_h*pom_depth)/max(tan_sun,0.14),pom_depth*3.2);
        let pom_xz=pom_pos.xz;
        let fracs=array<f32,3>(0.18,0.42,0.74);
        var occ=0.0;
        for(var s=0u;s<3u;s++) {
            let fk=fracs[s];
            let step_len=exit_len*fk;
            let ray_h=h_hit+(step_len*tan_sun)/pom_depth;
            let sample_h=sample_pom_height(
                layer_idx,uv_sc,breakup_w,ash_idx,ash_sc,ash_w,intact_concrete,
                pom_xz+sun_dir_xz*step_len,ddx_xz,ddy_xz,
            );
            occ=max(occ,(sample_h-ray_h)*(1.15-0.40*fk));
        }
        let raw_sh=1.0-clamp(occ*4.6,0.0,0.78);
        self_shadow=mix(1.0,raw_sh,pom_w*smoothstep(0.04,0.16,sun_nl));
    }

    return TerrainPom(pom_pos,self_shadow,cavity_ao);
}

// Only the winning ore hit owns this finish. Three oblique joint sets
// share a folded bed through the top, cut walls and underside (world dm).
fn mineral_outcrop(src:TerrainPbr,code:u32,pos:vec3<f32>,n:vec3<f32>,fp:f32,height:f32,
                   derivs:WorldDerivs,damage:f32,canopy:f32,host_share:f32)->TerrainPbr {
    let uv=pos.xz+pos.y*vec2(.37,-.61);
    // Change the strike and degree of fracturing over whole outcrops.
    // Warp the strata in geological space. A cut reveals a continuation
    // of the same bands, including where the exposed face turns vertical.
    let warp=noise2_grad(uv*.039+vec2(2.5,-7.8));
    let fold=(warp.x-.5)*octave_fade(.055,fp);
    let chip=(noise2_grad(uv*.235+vec2(7.8,3.2)).x-.5)*octave_fade(.29,fp);
    let strata=noise2_grad((uv+vec2(-4.1,4.6)*fold)*.104+vec2(-7.3,9.4));
    let split=(strata.x-.5)*octave_fade(.145,fp);
    let tilt=select(1.,-1.,code==11u);
    let planes=mat3x3(vec3(.026*tilt,.082,-.031),vec3(.073,-.019,.092*tilt),
                      vec3(-.135,.114*tilt,.133));
    let phase=pos*planes+fold*vec3(.89,-.87,1.32)+split*vec3(.44,.32,-.43)
        +chip*vec3(.12,.24,-.27);
    let u=fract(phase)-.5;
    // Integrate the narrow joints over the pixel, round both changes of
    // slope and lose fine chips first. fp includes grazing foreshortening.
    let pitch=fp*vec3(.145,.185,.326);
    let fade=vec3(1.)-smoothstep(vec3(.16),vec3(.50),pitch);
    let radius=clamp(.5*pitch,vec3(.009),vec3(.245));
    let gap=.5-abs(u);
    let width=vec3(.043,.026,.031);
    let cracks=fade*(1.-smoothstep(width-radius,width+radius,gap))*min(vec3(1.),width/radius);
    let joint=max(cracks.x,max(cracks.y*smoothstep(-.28,.16,split),cracks.z*.63));
    let facet=fade*sign(u)*smoothstep(vec3(0.),radius,min(gap,abs(u)));
    // Most of an exposure is matte matrix. Fresh cleavage produces small,
    // directional glints where the two mineral systems intersect. Broad
    // perfectly planar normals here used to look like a chequered floor.
    let lamina=(.5-2.*abs(u.x))*fade.x;
    let stringer=(1.-smoothstep(.018,.14+radius.x,abs(u.x+.06)))*fade.x;
    let pocket=smoothstep(.02,.38,chip+.57*split-.25*fold);
    let grade=saturate(.38+.37*lamina+.36*stringer+.58*fold+.64*split+.56*chip+.34*(height-.5));
    let fresh=smoothstep(.43,.91,grade)*(.24+.76*pocket)*(1.-joint);
    let grain=warp.yz*octave_fade(.075,fp)+.84*strata.yz*octave_fade(.17,fp);
    let slope=planes*(facet*vec3(4.1,1.8,1.1))*(.18+.49*fresh+.24*joint)
        +vec3(grain.x,.37*grain.x-.61*grain.y,grain.y)*.118;

    // Reconstruct the host fraction at the real hit from cell centres.
    // The winning ore centre contributes zero. Across either centreline
    // the quadrants switch only where the discarded weights reach zero.
    var rim=0.;
    // The wide estimate is shared at the crossover. On surveyed
    // plains with no planar splat this starts at zero. Never spend
    // both sets of reads on one pixel.
    var collar=1.96*sqrt(saturate(host_share));
    if n.y>.60 && fp<.8 {
        let cell=vec3<i32>(floor(pos-vec3(0.,.18,0.)));
        let delta=fract(pos.xz)-.5;
        let side=vec2<i32>(sign(delta));
        let f=abs(delta);
        var cover=0.;
        for(var k=1u;k<4u;k++) {
            let axes=vec2<i32>(i32(k&1u),i32(k>>1u));
            let step_xz=side*axes;
            let other=raw_material(cell+vec3(step_xz.x,0,step_xz.y));
            if natural_ground(other) && !ore_material(other) {
                let w=select(vec2(1.)-f,f,axes!=vec2(0));
                cover+=w.x*w.y;
            }
        }
        let edge=smoothstep(.015,.37+.16*chip+.08*fold,cover);
        rim=edge*smoothstep(.60,.91,n.y)*(1.-smoothstep(.25,.8,fp));
    } else if n.y>.60 && fp<6. {
        var step_xz=vec2(3.4+3.6*fold+1.9*chip,1.6*fold);
        var wide=0.;
        for(var k=0u;k<4u;k++) {
            let q=vec3<i32>(floor(pos+vec3(step_xz.x,-.18,step_xz.y)));
            let other=raw_material(q);
            if natural_ground(other) && !ore_material(other) {wide+=.49;}
            step_xz=vec2(-step_xz.y,step_xz.x);
        }
        collar=mix(collar,wide,smoothstep(.8,1.6,fp));
    }
    collar*=smoothstep(.60,.91,n.y)*(1.-smoothstep(2.,6.,fp));
    // A change in mineral grade is not a change of rock type. Continue
    // one host across adjacent deposits and carry loose soil onto the top
    // surface. Chipped sides and fresh blast cuts reveal more of the seam.
    let bed=noise2_grad(vec2(dot(uv,vec2(.014,.010)),dot(uv,vec2(-.031,.044)))+
        fold*vec2(.19,-.25)+vec2(-4.2,13.9));
    let crown=smoothstep(.38,.91,n.y)*(1.-smoothstep(.06,.78,damage));
    let band=(bed.x-.5)*octave_fade(.064,fp);
    let veins=.37*lamina+.48*stringer+.62*fold+.39*chip+.48*split+.72*band;
    let reveal=smoothstep(-.18,.52,veins+.19*(height-.5));
    let soil_cover=crown*clamp(.08+.82*collar+.23*fold-.32*band+.24*(1.-reveal),0.,.98);
    let exposure=(.76+.24*reveal-.54*crown*(1.-reveal))*(1.-.75*soil_cover);
    // 17 -> 14 ironstone, 18 -> 9 magnetite, 19 -> 11 green schist.
    var matrix=vec3(.118,.041,.019);
    var vein=vec3(.438,.189,.055);
    if code==9u {matrix=vec3(.050,.075,.099); vein=vec3(.325,.460,.552);}
    if code==11u {matrix=vec3(.032,.079,.064); vein=vec3(.094,.365,.226);}
    let rock=mix(matrix,vein,grade)*(.72+.52*height)*(1.-.53*joint);
    // The matrix carries the same normal and ground texture as the scree;
    // small glossy seams are kept apart by darker, oxidised cleavage.
    let slate=vec3(.102,.079,.055)*(.87+.42*height+.39*band+.24*chip);
    var host=mix(slate,src.albedo,.28)*(1.-.37*joint);
    var host_normal=src.normal;
    if soil_cover>.008 {
        let layer=select(0u,2u,canopy>.55);
        let scale=vec2(1.,-1.)*layer_inv_scale(layer);
        let soil=sample_pbr_layer(layer,pos.xz*scale,derivs.dpos_dx.xz*scale,derivs.dpos_dy.xz*scale);
        host=mix(host,soil.albedo*(.82+.29*height),soil_cover);
        let soil_n=vec3(soil.normal_xy.x,0.,-soil.normal_xy.y);
        host_normal=safe_direction(mix(host_normal,n+.48*soil_n,soil_cover));
    }
    var s=src;
    s.albedo=mix(host,rock*(.78+.22*reveal),exposure);
    s.normal=safe_direction(mix(host_normal,n,.32*exposure)+(slope-n*dot(slope,n))*(.48+.52*exposure));
    s.roughness=mix(max(src.roughness,.54),.79-.51*fresh+.10*joint,exposure);
    s.f0=mix(min(src.f0,.105),.046+select(.078,.212,code==9u)*fresh,exposure);
    s.ao*=1.-.39*joint*exposure;
    if code==11u {s.crevice=smoothstep(.64,.98,fresh)*.55*exposure;}
    // Reveal the same substrate already shaded under the ore. Fade
    // cleavage, glints and glow together, keeping fresh cuts exposed.
    let host_weight=rim*crown;
    if host_weight<=0. {return s;}
    s.albedo=mix(s.albedo,src.albedo,host_weight);
    s.normal=safe_direction(mix(s.normal,src.normal,host_weight));
    s.roughness=mix(s.roughness,src.roughness,host_weight);
    s.f0=mix(s.f0,src.f0,host_weight);
    s.ao=mix(s.ao,src.ao,host_weight);
    s.crevice=mix(s.crevice,src.crevice,host_weight);
    return s;
}

// A standard survey is sufficient to retain the measured rock hinge.
// This is the physical voxel code, never the layer selected for dirt.
fn standard_rock(code:u32)->bool {
    return code==6u && p.world_quality.z==1. && p.world_quality.x>.5
        && p.survey_grid.x>0. && p.terrain_pbr.x>.5 && textureNumLayers(range_ground_tex)==14u;
}

// Apply scans already present in the optional material pack to the host
// of the outcrop meshes. No fictitious height or displacement. Wall scans
// share a dipping datum on both axes, with the same gradient in the UV
// footprint and in the tangent frame. Pebbles belong on the upward plane.
fn outcrop_host(src:TerrainPbr,pos:vec3<f32>,n:vec3<f32>,d:WorldDerivs,
                support:f32,fp:f32)->TerrainPbr {
    let ecology=survey_at(pos.xz,4);
    let rock=survey_at(pos.xz,2);
    let rim=min(pos.xz,vec2(1.)/p.survey_grid.xy-pos.xz);
    let live=support*smoothstep(.0,26.,min(rim.x,rim.y))*smoothstep(-.28,-.025,n.y);
    let mass=smoothstep(.18,.77,rock.g);
    let scarp=smoothstep(.045,.38,1.-n.y);
    let supply=smoothstep(.04,.80,ecology.g);
    let amount=live*max(mass*(.48+.52*scarp),supply*.74);
    if amount<.003 {return src;}
    let oxide=survey_at(pos.xz,5).w;
    let fold=noise2_grad(pos.xz/177.+vec2(37.2,16.8));
    let dip=vec2(.11,-.075);
    let bed=pos.y+dot(pos.xz,dip)+27.*(fold.x-.5);
    let slope=dip+fold.yz*(27./177.);
    let up=vec3(slope.x,1.,slope.y);
    let dx=d.dpos_dx;
    let dy=d.dpos_dy;
    let bx=dot(dx,up);
    let by=dot(dy,up);
    let v=n*n;
    let raw=max(v*v-vec3(.006),vec3(0.));
    let w=raw/max(dot(raw,vec3(1.)),.01);
    var pigment=vec3(0.);
    var slope_n=vec3(0.);
    var grain=vec3(0.);
    if w.x>0. {
        let sc=1./91.;
        let x=sample_pbr_layer(17u,vec2(pos.z,-bed)*sc,vec2(dx.z,-bx)*sc,vec2(dy.z,-by)*sc);
        pigment+=w.x*x.albedo;
        slope_n+=w.x*(vec3(0.,0.,x.normal_xy.x)+up*x.normal_xy.y);
        grain+=w.x*vec3(x.height,x.roughness,x.ao);
    }
    if w.z>0. {
        let sc=1./91.;
        let z=sample_pbr_layer(17u,vec2(-pos.x,-bed)*sc,vec2(-dx.x,-bx)*sc,vec2(-dy.x,-by)*sc);
        pigment+=w.z*z.albedo;
        slope_n+=w.z*(vec3(-z.normal_xy.x,0.,0.)+up*z.normal_xy.y);
        grain+=w.z*vec3(z.height,z.roughness,z.ao);
    }
    if w.y>0. {
        let sc=1./82.;
        let y=sample_pbr_layer(15u,pos.xz*sc,dx.xz*sc,dy.xz*sc);
        pigment+=w.y*y.albedo;
        slope_n+=w.y*vec3(y.normal_xy.x,0.,-y.normal_xy.y);
        grain+=w.y*vec3(y.height,y.roughness,y.ao);
    }
    // Keep the mother rock's hue on volcanic and granitic maps. The
    // scanned linear grades in range_materials.py are already ochre.
    let patina=smoothstep(.38,.77,oxide+.14*(fold.x-.5));
    let neutral=mix(vec3(.85,1.02,1.24),vec3(1.09,.97,.88),patina);
    let y0=dot(src.albedo,vec3(.2126,.7152,.0722));
    let adaptation=clamp(y0/.19,.48,1.32);
    let chip=smoothstep(.12,.81,grain.x+.18*(fold.x-.5));
    let talus=supply*w.y*(1.-.58*chip);
    let weight=amount*(.48+.18*chip+.13*talus);
    let damp=rock.b*(1.-.62*rock.a);
    let basalt=1.-smoothstep(.043,.125,y0);
    let host=pigment*mix(neutral,vec3(.67,.91,1.19),basalt)*adaptation*(1.-.22*damp);
    var out=src;
    out.albedo=mix(src.albedo,host,weight);
    out.roughness=mix(src.roughness,clamp(grain.y+.08*talus,.18,.96),weight);
    out.ao=max(.48,src.ao*mix(1.,grain.z,weight*.56));
    let tangent=slope_n-n*dot(slope_n,n);
    out.normal=safe_direction(src.normal+weight*tangent*(.84-.53*smoothstep(1.,6.,fp)));
    return out;
}

fn evaluate_terrain_pbr(
    code:u32,
    pos:vec3<f32>,
    face_n:vec3<f32>,
    px_fp:f32,
    stamps:GroundStampSample,
    immersion:f32,
    wet:f32,
    derivs:WorldDerivs,
    canopy_w:f32,
    v:vec3<f32>,
)->TerrainPbr {
    // Preserve crisp F3 voxel cells, Legacy mood, vertical architectural concrete walls,
    // non-terrain voxel materials, and safe headless fallback when terrain_pbr.vpak is absent.
    let submerged=immersion>=1.0;
    let pbr_eligible=terrain_splat_eligible(code) && (code!=2u || face_n.y>=0.78);
    if p.terrain_pbr.x<0.5 || p.world_quality.x<0.5 || !pbr_eligible {
        return evaluate_terrain_pbr_procedural(code,pos,face_n,px_fp,stamps,submerged,wet);
    }

    let m_sc=p.terrain_pbr.z;
    let macro_s=textureSampleGrad(
        terrain_macro_tread,
        terrain_pbr_sampler,
        pos.xz*m_sc,
        0,
        derivs.dpos_dx.xz*m_sc,
        derivs.dpos_dy.xz*m_sc,
    );
    let macro_tint=macro_s.r-0.5;
    let macro_luma=macro_s.g-0.5;
    let macro_rough=macro_s.b-0.5;
    let water_near=mix(wet,0.85,immersion);
    let pom=evaluate_terrain_pom(
        code,pos,face_n,v,safe_direction(p.sun.xyz),px_fp,stamps,immersion,wet,derivs,macro_s.g,canopy_w,water_near,
    );
    let shade_pos=pom.pos;
    var micro_shadow=pom.self_shadow;
    var film=0.;

    var albedo:vec3<f32>;
    var n_world:vec3<f32>;
    var roughness:f32;
    var ao:f32;
    var wet_bias=0.5;
    var height_val=0.5;
    var crevice=0.0;
    var f0=0.042;

    var host_share=0.;
    let is_natural=natural_ground(code);
    let registered=p.world_quality.z>1.5 || standard_rock(code);
    let n_gain=mix(0.95,select(0.55,0.26,is_natural),smoothstep(0.35,2.2,px_fp));
    if (is_natural && face_n.y>=0.88) || (!is_natural && abs(face_n.y)>=0.78) {
        // Pure planar ground fast path (flat plains, valley floors, architectural roofs).
        let samp=evaluate_planar_pbr_sample(
            code,shade_pos,face_n,px_fp,stamps,wet,derivs,macro_s.g,canopy_w,water_near,&host_share,
        );
        albedo=samp.albedo;
        roughness=samp.roughness;
        ao=samp.ao;
        wet_bias=samp.wet_bias;
        height_val=samp.height;
        // Right-handed OpenGL NormalGL basis on horizontal ground: T=(1,0,0), B=(0,0,-1).
        // Gently attenuate high-frequency micro-normal gain with pixel footprint to prevent shimmer.
        let n_xz=vec3(samp.normal_xy.x,0.0,-samp.normal_xy.y)*n_gain;
        let delta=n_xz-vec3(stamps.normal_xz.x,0.0,stamps.normal_xz.y);
        let rise=select(0.,dot(delta,face_n),is_natural && registered);
        n_world=safe_direction(face_n+delta-face_n*rise);
    } else if (is_natural && face_n.y<=0.42) || !is_natural {
        // Pure 2-axis triplanar cliff / steep crater wall / crisp architectural wall fast path.
        var cliff_layer=6u;
        if code==2u || code==12u {cliff_layer=10u;}
        else if ore_material(code) {cliff_layer=7u;}
        else if code==13u {cliff_layer=11u;}
        else if stamps.blast_fracture>0.48 && code!=6u {cliff_layer=8u;}
        let cliff=sample_rock_face(cliff_layer,pos,face_n,derivs,macro_s.rg);
        albedo=cliff.pbr.albedo;
        n_world=cliff.pbr.normal;
        roughness=cliff.pbr.roughness;
        ao=cliff.pbr.ao;
        f0=cliff.pbr.f0;
        wet_bias=cliff.wet_bias;
        height_val=cliff.height;
        if stamps.blast_fracture>0.12 {
            let ash_char=smoothstep(0.12,0.86,stamps.blast_fracture);
            albedo*=mix(1.0,0.56,ash_char);
            roughness=clamp(roughness+0.16*ash_char,0.14,0.96);
            ao*=mix(1.0,0.82,ash_char);
        }
    } else {
        // Smooth geological slope transition (0.42 < face_n.y < 0.88 on natural terrain):
        // height-splat turf/loam organically with triplanar scree/granite/basalt,
        // C1-continuous at both fast-path boundaries to eliminate horizontal zebra banding.
        let samp=evaluate_planar_pbr_sample(
            code,shade_pos,face_n,px_fp,stamps,wet,derivs,macro_s.g,canopy_w,water_near,&host_share,
        );
        let delta=vec3(samp.normal_xy.x,0.0,-samp.normal_xy.y)*n_gain
            -vec3(stamps.normal_xz.x,0.0,stamps.normal_xz.y);
        let rise=select(0.,dot(delta,face_n),registered);
        let top_n=safe_direction(face_n+delta-face_n*rise);

        var cliff_layer=6u;
        if stamps.blast_fracture>0.48 && code!=6u {cliff_layer=8u;}
        let cliff=sample_rock_face(cliff_layer,pos,face_n,derivs,macro_s.rg);
        var cliff_albedo=cliff.pbr.albedo;
        var cliff_rough=cliff.pbr.roughness;
        var cliff_ao=cliff.pbr.ao;
        if stamps.blast_fracture>0.12 {
            let ash_char=smoothstep(0.12,0.86,stamps.blast_fracture);
            cliff_albedo*=mix(1.0,0.56,ash_char);
            cliff_rough=clamp(cliff_rough+0.16*ash_char,0.14,0.96);
            cliff_ao*=mix(1.0,0.82,ash_char);
        }

        let band_t=clamp((face_n.y-0.42)*(1.0/0.46),0.0,1.0);
        let edge_env=4.0*band_t*(1.0-band_t);
        let alt_scree=smoothstep(130.0,320.0,pos.y)*0.08;
        // Thin scree cannot cling to a near-vertical quarry wall. Keep
        // both ends identical to their adjacent single-projection paths.
        let bed=select(0.,1.-smoothstep(.0,.22,stamps.blast_fracture),p.survey_grid.x>0. && p.world_quality.z>1.5);
        let ledge=bed*(.089+.066*(cliff.height-.5));
        let top_w=smoothstep(0.44,0.86,face_n.y+((macro_s.g-0.5)*0.14-alt_scree-ledge)*edge_env);

        let cliff_samp=PbrLayerSample(
            cliff_albedo,
            mix(0.5,cliff.height,edge_env),
            vec2(0.0),
            cliff_rough,
            cliff_ao,
            cliff.wet_bias,
        );
        let top_samp=PbrLayerSample(
            samp.albedo,
            mix(0.5,samp.height,edge_env),
            samp.normal_xy,
            samp.roughness,
            samp.ao,
            samp.wet_bias,
        );
        let physical_mix=height_alpha(cliff_samp.height,top_samp.height,top_w,.22);
        let blended=lerp_layer(cliff_samp,top_samp,physical_mix);
        // Keep the shade transition registered to the visible chips.
        // The normal, grain height and albedo must cross the bed together.
        let coverage=select(top_w,physical_mix,registered);
        albedo=blended.albedo;
        roughness=blended.roughness;
        if code==6u || code==8u {
            // Fine scree settles between protruding rock ribs. Reuse the
            // two filtered heights and vanish at both projection boundaries.
            let fines=smoothstep(0.06,0.58,samp.height-cliff.height+0.32*macro_rough);
            let talus=fines*edge_env*edge_env*top_w;
            albedo*=mix(vec3(1.0),vec3(1.19,1.02,0.79),talus);
            roughness=min(0.96,roughness+0.11*talus);
        }
        ao=blended.ao;
        wet_bias=blended.wet_bias;
        height_val=mix(cliff.height,samp.height,coverage);
        f0=mix(cliff.pbr.f0,0.042,coverage);
        n_world=safe_direction(mix(cliff.pbr.normal,top_n,coverage));
    }

    // Macro albedo/luma/roughness variation breaks repetition across 1280x1280 maps.
    if natural_ground(code) {
        let warm_shift=vec3(1.0+0.18*macro_tint,1.0+0.06*macro_tint,1.0-0.16*macro_tint);
        albedo*=warm_shift*(1.0+0.26*macro_luma);
        roughness=clamp(roughness+0.16*macro_rough,0.10,0.96);
        if code==7u {
            // Exposed clods on inclined turf. Leave level meadow and forest intact.
            let batter=smoothstep(0.04,0.25,1.0-face_n.y)*(1.0-canopy_w);
            let disturbed=batter*smoothstep(0.12,0.74,0.72-height_val*0.41+0.38*macro_tint);
            let earth_y=dot(albedo,vec3(0.2126,0.7152,0.0722));
            let ochre=vec3(1.14,0.71,0.40)*min(0.145,earth_y*0.81);
            albedo=mix(albedo,ochre,disturbed);
            roughness=min(0.96,roughness+0.075*disturbed);
        }
    }

    // Dark carbonized/vitrified slag crust (diffuse albedo strictly <= 0.75);
    // hot incandescence lives in narrow fracture crevices via additive emissive.
    if code==13u {
        crevice=slag_crevice_mask(pos,height_val);
        let crack=pow(crevice,2.2);
        let crust=clamp(albedo*vec3(0.24,0.22,0.21),vec3(0.02),vec3(0.16));
        let vitrified=clamp(slag_cooling_glow(crevice)*0.34,vec3(0.0),vec3(0.75));
        albedo=clamp(mix(crust,vitrified,crack*0.45),vec3(0.02),vec3(0.75));
        roughness=mix(max(roughness,0.88),0.26,crack);
        ao*=mix(0.74,1.0,crack);
        f0=mix(0.040,0.068,crack);
    }

    let overcast_damp=smoothstep(0.34,0.41,p.key_rgb.w)*select(0.0,1.0,p.world_quality.x>0.5);
    if p.survey_grid.x>0.0 && p.world_quality.z>1.5 && is_natural && stamps.blast_fracture<0.92 && immersion<1.0 {
        let local=range_ground(TerrainPbr(albedo,n_world,roughness,f0,ao,crevice,pom.self_shadow,0.),
            code,shade_pos,face_n,derivs,px_fp,height_val,wet,stamps.contact,overcast_damp);
        // Progressively bury the surveyed surface under the ejected soil.
        // A hard threshold here printed the outline of each pressure cell.
        let cover=max(immersion,smoothstep(0.06,0.92,stamps.blast_fracture));
        albedo=mix(local.albedo,albedo,cover);
        n_world=safe_direction(mix(local.normal,n_world,cover));
        roughness=mix(local.roughness,roughness,cover);
        ao=mix(local.ao,ao,cover);
        f0=mix(local.f0,f0,cover);
        micro_shadow=mix(local.micro_shadow,micro_shadow,cover);
        // Only a surveyed terrain pass can mark a puddle for screen-space reflection.
        film=select(0.,local.film*(1.-cover),textureNumLayers(range_ground_tex)>=16u);
    }

    // Keep weathering on the physical ore only, before stamps and water.
    if ore_material(code) {
        let ore=mineral_outcrop(TerrainPbr(albedo,n_world,roughness,f0,ao,crevice,micro_shadow,film),
            code,pos,face_n,px_fp,height_val,derivs,stamps.blast_fracture,canopy_w,host_share);
        albedo=ore.albedo;
        n_world=ore.normal;
        roughness=ore.roughness;
        f0=ore.f0;
        ao=ore.ao;
        crevice=ore.crevice;
    }
    albedo*=stamps.albedo_mul;
    // Keep the dry compacted tread sheen. When a wet surface drains,
    // cleat polishing cannot override the newly exposed rough soil.
    let drained=stamps.contact.x*max(overcast_damp,wet);
    let cleat=mix(stamps.roughness_delta,max(stamps.roughness_delta,0.0),drained);
    roughness=clamp(roughness+cleat,0.08,0.96);
    if stamps.scorch_matte>0.01 {
        let ash_rough=clamp(0.88+0.07*stamps.scorch_matte,0.88,0.95);
        roughness=mix(roughness,max(roughness,ash_rough),clamp(stamps.scorch_matte*1.15,0.0,1.0));
    }

    // Shoreline Angstrom wet darkening + specular water-film gloss modulated by cavity wetness bias.
    let raw_wet_shade=p.survey_grid.x<=0.0 || p.world_quality.z<=1.5 || submerged || !is_natural || stamps.blast_fracture>=0.92;
    let w_eff=clamp(wet*(0.78+0.32*wet_bias),0.0,1.0);
    if wet>0.001 && raw_wet_shade {
        let fines=w_eff*(1.0-w_eff)*smoothstep(0.60,0.94,face_n.y)*(1.0-height_val);
        albedo*=mix(1.0,0.54,w_eff)*(vec3(1.0)+vec3(0.48,0.26,0.07)*fines);
        roughness=mix(roughness,0.13,w_eff*0.84);
        f0=mix(f0,0.046,w_eff);
        let cliff_keep=select(0.28,0.52,face_n.y>0.85);
        n_world=safe_direction(mix(n_world,face_n,w_eff*cliff_keep));
    }
    // Grazing Fresnel sky-glint micro-puddles on horizontal wet flats (including surveyed PG v2
    // shorelines) and subtle rain-damp cavity puddles on flat roads/ruts/hollows in Overcast.
    // Surveyed steppe already resolved a slope- and catchment-dependent
    // film above. Do not varnish it a second time using unrelated noise.
    if raw_wet_shade && !submerged && face_n.y>0.90 && (wet>0.001 || overcast_damp>0.01) {
        let puddle_n=noise2_grad(pos.xz*0.24+vec2(3.1,7.4)).x;
        let cavity=clamp((1.0-height_val)*0.65+wet_bias*0.35,0.0,1.0);
        let shore_puddle=smoothstep(0.42,0.78,cavity*0.72+puddle_n*0.42)*smoothstep(0.18,0.72,w_eff);
        let rain_cavity=clamp(cavity*0.65+puddle_n*0.38,0.0,1.0);
        let cool=1.0-smoothstep(.04,.40,stamps.scorch_matte);
        let rain_puddle=smoothstep(0.68,0.92,rain_cavity)*overcast_damp*0.72*cool;
        let puddle=surface_film(max(shore_puddle,rain_puddle),stamps.contact)*smoothstep(.90,.995,face_n.y);
        if puddle>0.001 {
            albedo*=mix(1.0,0.82,puddle);
            roughness=mix(roughness,0.10,puddle);
            f0=mix(f0,0.0204,puddle);
            n_world=safe_direction(mix(n_world,face_n,puddle*0.82));
        }
    }

    ao*=pom.cavity_ao;
    return TerrainPbr(albedo,n_world,roughness,f0,clamp(ao,0.48,1.0),crevice,micro_shadow,film);
}

// Projected footprint for the solar lobe and the filtered sky reflection.
fn perspective_view()->bool {
    let w=vec3(p.clip_from_world[0].w,p.clip_from_world[1].w,p.clip_from_world[2].w);
    return dot(w,w)>=.25;
}

struct TerrainSpecular {
    radiance:vec3<f32>,
    // Fraction of the planar sky term replaceable by the optical pass.
    film_gain:f32,
    // Specular share of the diffuse environment and direct sun.
    reflected:vec2<f32>,
}

fn terrain_pbr_specular(
    m:u32,
    pbr:TerrainPbr,
    v:vec3<f32>,
    sun:vec3<f32>,
    shadow_vis:f32,
    sky_ambient:vec3<f32>,
    px_fp:f32,
    sky_occ:f32,
    solar:vec3<f32>,
    normal_variance:f32,
    local_hit:vec4<f32>,
)->TerrainSpecular {
    if m==4u || pbr.f0<=0. {return TerrainSpecular(vec3(0.),0.,vec2(0.));}
    let n=pbr.normal;
    let nl=saturate(dot(n,sun));
    let nv=max(0.04,saturate(dot(n,v)));
    // The texture pyramid already includes the distribution of unresolved
    // normal-map slopes. Filter only the additional geometric variation
    // in the pixel. A flat steel plate should remain steel at any zoom.
    let base=pbr.roughness*pbr.roughness;
    let filtered=sqrt(sqrt(clamp(base*base+normal_variance,.0016,1.)));
    let legacy=max(sqrt(clamp(base+clamp(px_fp*.032,0.,.42),.014,.96)),
                   mix(.10,.24,smoothstep(.35,2.,px_fp)));
    let perc_r=select(legacy,filtered,p.world_quality.z>.5);
    let alpha=perc_r*perc_r;
    let a2=max(alpha*alpha,0.0016);

    var spec_out=vec3(0.0);
    var solar_f=0.;
    if nl>0.0 && shadow_vis>0.0 {
        let h=safe_direction(sun+v);
        let nh=saturate(dot(n,h));
        let vh=saturate(dot(v,h));
        let denom=1.0+nh*nh*(a2-1.0);
        let d_ggx=a2/(3.14159265*denom*denom);
        let f_sun=pbr.f0+(1.0-pbr.f0)*pow(1.0-vh,5.0);
        let vis_smith=0.5/(nl*sqrt(nv*nv*(1.0-a2)+a2)+nv*sqrt(nl*nl*(1.0-a2)+a2));
        solar_f=f_sun;
        // Smooth rain films return a fraction of the solar image within
        // porous mud. Retain the contrast of exposed grains and wet ruts.
        let raw_brdf=d_ggx*vis_smith*f_sun;
        let slick=smoothstep(.48,.96,pbr.film);
        let brdf=mix(min(raw_brdf,2.6),raw_brdf/(1.+6.8*raw_brdf),slick);
        spec_out+=solar*(brdf*nl*shadow_vis);
    }

    // Grazing Fresnel sky & warm horizon reflection occluded by sky visibility and AO
    // so shadowed ground preserves crisp dark depth instead of milky sky sheen.
    let gloss=1.0-perc_r;
    let f_env=pbr.f0+(max(gloss,pbr.f0)-pbr.f0)*pow(1.0-nv,5.0);
    let refl_dir=reflect(-v,n);
    var env_col:vec3<f32>;
    var film_share=0.;
    var planar_y=0.;
    var planar_sky=vec3(0.);
    if p.world_quality.z>0.5 && p.sky_sh[6].w>0.5 {
        var sh_refl=eval_sky_sh(safe_direction(refl_dir));
        if pbr.film>.54 && p.world_quality.w>.5
            && u32(p.look.y)==0u {
            // In the game camera a patch on a wet track covers several pixels
            // when close. Fade the planar lobe back to rough sky at strategic
            // zoom. The receiver and the reflected ray use the same -v.
            let resolution=select(1.-smoothstep(1.12,2.85,px_fp),1.,perspective_view());
            // Reserve only the resolvable liquid surface. Apply neither
            // this term nor reflection rays to dry polished metal/ore.
            film_share=smoothstep(.54,.96,pbr.film)*smoothstep(.955,.999,n.y)
                *(1.-smoothstep(.29,.50,perc_r))*smoothstep(.03,.16,v.y)*resolution;
            let mirror=vec3(-v.x,v.y,-v.z);
            let planar=eval_sky_sh(mirror);
            planar_sky=planar;
            planar_y=dot(planar,vec3(.2126,.7152,.0722));
            sh_refl=mix(sh_refl,planar,film_share);
        }
        let sun_align=pow(clamp(dot(refl_dir,sun)*0.5+0.5,0.0,1.0),3.0);
        env_col=sh_refl+p.key_rgb.rgb*(0.10*sun_align*gloss*shadow_vis*(1.-film_share));
    } else {
        let up_w=clamp(refl_dir.y*1.4+0.35,0.0,1.0);
        let sun_align=pow(clamp(dot(refl_dir,sun)*0.5+0.5,0.0,1.0),3.0);
        let env_horizon=mix(vec3(0.28,0.38,0.50),vec3(0.46,0.38,0.28),sun_align*0.55);
        env_col=mix(env_horizon*0.55,sky_ambient*2.35+env_horizon*0.35,up_w);
    }
    var energy=vec2(0.);
    var fresnel=f_env*(0.35+0.65*gloss);
    let probe=reflected_probe(scene_sky,n,refl_dir,perc_r);
    if probe.w>0. {
        fresnel=probe_fresnel(vec3(pbr.f0),nv,perc_r).x;
        energy=vec2(fresnel,solar_f);
        // Keep the exact planar placeholder subtracted by film_reflection.
        // Never stack the old SH highlight on the filtered HDR sky.
        env_col=mix(probe.rgb,planar_sky,film_share);
    }
    let env_gain=fresnel*pbr.ao*sky_occ;
    spec_out+=env_col*env_gain;
    if local_hit.w>0. {
        let delta=local_reflection_delta(local_hit,env_col,planar_sky,film_share,sky_occ,perc_r);
        spec_out+=delta*(fresnel*pbr.ao);
    }
    return TerrainSpecular(spec_out,film_share*env_gain*planar_y,energy);
}

fn cloud_light(pos:vec3<f32>)->f32 {
    if p.key_rgb.w<=0.0 || p.look.y!=0.0 {return 1.0;}
    if projected_light() {return projected_sun(scene_sky,pos);}
    if !analytic_cloud_shadows() {return 1.0;}
    if p.world_quality.z>1.5 {
        // Two moving cloud scales cast common pools of shade across both
        // voxel surfaces and forward-lit meshes. Units are decimetres.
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
        // Measure axial travel from the real camera, independent of near clip.
        let view=delta/max(.001,dist);
        let path=max(0.,dot(world_pos-p.camera.xyz,view));
        let top=max(0.,world_pos.y-max(0.,p.terrain_wrap.w-1.));
        let air=valley_air(view,path,top,vertical_scale,sun_dir,p.key_rgb.rgb);
        return AerialHaze(air.rgb,air.w);
    }
    if p.world_quality.z>1.5 && !is_ortho {
        // On perspective views in modern moods (`sky_param.w <= 0.0`), Bevy Atmosphere
        // (`render_sky.wgsl`) already applies `sample_aerial_view_lut` to all `depth != 0.0` pixels.
        if sky_param.w<=0.0 {
            return AerialHaze(vec3(0.0),1.0);
        }
        let view=delta/max(0.001,dist);
        let sunward=pow(saturate(0.5+0.5*dot(view,sun_dir)),6.0);
        let twilight=1.0-smoothstep(0.16,0.36,sun_dir.y);
        let ground=max(0.0,p.terrain_wrap.w-1.0);
        // Integrate an exponentially thinning dust layer along the visible
        // part of the ray. A long downward view through a valley must retain
        // low haze even if the camera itself sits well above the dust.
        let depth=max(dist-535.,0.);
        let h0=clamp((ray_origin.y+min(535.,dist)*view.y-ground)/217.,0.,16.);
        let h1=clamp((world_pos.y-ground)/217.,0.,16.);
        let dh=abs(h1-h0);
        let average=exp(-min(h0,h1))*select(1.-dh*.5,(1.-exp(-dh))/max(1e-4,dh),dh>.002);
        let tau=depth*(.000019+.000031*average+.000048*smoothstep(1640.,7450.,depth))
            +max(depth-8500.,0.)*.000019;
        let trans=exp(-tau);
        let horizon=mix(vec3(.21,.272,.397),vec3(.317,.245,.321),twilight);
        let glow=vec3(.34,.211,.152)*sunward*(1.+twilight);
        return AerialHaze((horizon+glow)*(1.0-trans),trans);
    }
    if sky_param.w<=0.0 {
        // Match the air column for terrain, forward meshes and water.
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
        // With a view LUT the clear air is already integrated by render_sky.
        // Keep a local layer of damp air in the hollows and a thinner band
        // of suspended dust aloft. Coefficients below are per decimetre.
        let view_air=p.world_quality.x>0.5 && scene_sky.info.x>0.0 && scene_sky.info.y>scene_sky.info.x;
        let rain=smoothstep(.34,.41,p.key_rgb.w);
        let valley_ext=select(.00019,mix(.000105,.000157,rain),view_air);
        let dust_ext=select(.00022,mix(.000042,.000069,rain),view_air);
        let mist_tau=max(dist-1400.0,0.0)*valley_ext*valley_int*(0.40+0.60*ridge_fade);
        let far_tau=max(dist-1800.0,0.0)*dust_ext;
        let total_fog=clamp(1.0-exp(-(far_tau+mist_tau)),0.0,0.78);
        let h_rad=horizon_sky_radiance(rd_far,sun_dir,sun_strength);
        let mist_share=mist_tau/max(far_tau+mist_tau,1e-5);
        let sun_glow=pow(clamp(dot(rd_far,sun_dir)*0.5+0.5,0.0,1.0),2.0);
        let mist_rad=mix(h_rad,h_rad*vec3(1.04,1.02,0.98)+p.key_rgb.rgb*(0.045*sun_glow),mist_share*0.65);
        return AerialHaze(mist_rad*total_fog,1.0-total_fog);
    }
    let clear_offset=select(45.0,290.0,is_ortho);
    let rd=delta/max(dist,1e-4);
    let travel=select(dist,clamp(dot(world_pos-p.camera.xyz,rd),0.,dist),is_ortho);
    let eff_dist=max(0.0,travel-clear_offset);
    if eff_dist<=1e-3 {
        return AerialHaze(vec3(0.0),1.0);
    }
    let valley=select(16.0,p.terrain_wrap.w-1.0,p.world_quality.z>0.5);
    let h0=clamp((world_pos.y-travel*rd.y-valley)*(1.0/185.0),0.0,8.0);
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

// Weighted height moments are common to a broad pressure cut and a
// smaller intact scarp. Across a cliff, measure error normal to the
// plane. A small vertical displacement alone would reject steep faces.
fn relief_plane(first:vec4<f32>,second:vec3<f32>,cross_h:vec3<f32>,scarp:bool)->vec4<f32> {
    if first.w<=select(214.,6.5,scarp) {return vec4(0.);}
    let mean=first.xyz/first.w;
    let a=second/first.w-mean.xxy*mean.xyy;
    let b=cross_h/first.w-mean*mean.z;
    let det=a.x*a.z-a.y*a.y;
    if det<select(.25,.046,scarp) {return vec4(0.);}
    let slope=(a.zx*b.xy-a.yy*b.yx)/det;
    let fit=safe_direction(vec3(-slope.x,1.,-slope.y));
    let residual=b.z-dot(slope,b.xy);
    let dist=abs(mean.z-dot(slope,mean.xy))*fit.y;
    if scarp {
        let trust=smoothstep(6.5,11.,first.w)*(1.-smoothstep(.6,1.8,dist))
            *(1.-smoothstep(.35,1.8,residual*fit.y*fit.y));
        return vec4(fit,trust);
    }
    // A steep, regularly terraced face can have a large *vertical* residual
    // and very little error along its normal. Keep the old shallow-floor
    // response and admit an incline only when the samples form one plane.
    let floor_w=smoothstep(.59,.79,fit.y)*(1.-smoothstep(.97,2.12,residual));
    let rake=smoothstep(.39,.565,fit.y)*(1.-smoothstep(.28,.66,residual*fit.y*fit.y));
    let trust=smoothstep(214.,250.,first.w)*max(floor_w,rake)
        *(1.-smoothstep(.8,2.4,dist));
    return vec4(fit,trust);
}

// Fit a plane to the local rock, rejecting unsupported columns, other
// shelves and recent cuts. Tent weights vanish at the moving boundary.
fn raw_scarp(pos:vec3<f32>)->vec4<f32> {
    let q=pos.xz-p.terrain_origin.xz;
    if any(p.terrain.xz>vec2(1280.)) || any(q<vec2(2.)) || any(q>=p.terrain.xz-vec2(2.)) {
        return vec4(0.);
    }
    let grid=pos.xz-vec2(.5);
    let at=vec2<u32>(floor(grid))-vec2(1u);
    let phase=fract(grid)+vec2(1.);
    var first=vec4(0.);
    var second=vec3(0.);
    var cross_h=vec3(0.);
    for(var j=0u;j<4u;j++){
        for(var i=0u;i<4u;i++){
            let xz=at+vec2(i,j);
            let v=wrap_voxel(vec3(xz.x,u32(p.terrain_origin.y),xz.y),vec3<u32>(p.terrain.xyz));
            let code=bricks[1059200u+v.x+u32(p.terrain.x)*v.z];
            let h=f32(code&65535u)-pos.y;
            if code>=0x100000u {return vec4(0.);}
            if code==0u || abs(h)>18. {continue;}
            let delta=vec2(f32(i),f32(j))-phase;
            let w=vec2(2.)-abs(delta);
            let k=w.x*w.y;
            first+=k*vec4(delta,h,1.);
            second+=k*delta.xxy*delta.xyy;
            cross_h+=k*h*vec3(delta,h);
        }
    }
    return relief_plane(first,second,cross_h,true);
}

// At a vertical clip plane the local height fit loses one side of its
// neighbourhood. Recover the tangent of the continuous 40 cm patch.
// Require the whole natural cap. Never bridge a hole, roof or cut.
fn surveyed_rock(pos:vec3<f32>)->vec4<f32> {
    let edge=p.distant.z;
    let u=pos.xz/edge;
    if any(u<vec2(1.)) || any(u>=p.distant.xy-vec2(1.)) {return vec4(0.);}
    let q=vec2<u32>(u);
    var h:mat3x3<f32>;
    for(var i=0u;i<9u;i++) {
        let row=i/3u;
        let col=i-3u*row;
        let w=distant_surface(q+vec2(col,row)-vec2(1u));
        // Bit 31 identifies hand-authored *fine* patches. Ordinary
        // heightfield slopes can also cross this window. Accept their
        // tangent only for a continuous, unexcavated natural column.
        if (w.x&65535u)!=0u {return vec4(0.);}
        if (w.y&0x80000000u)==0u && ((w.y&0x7f000000u)!=0u
            || !distant_natural(w.y&15u) || !distant_natural((w.y>>4u)&15u)) {
            return vec4(0.);
        }
        let dy=(f32(w.x>>16u)-pos.y)/edge;
        if abs(dy)>10.0 {return vec4(0.);}
        h[row][col]=dy;
    }
    let g=patch_field(vec3(fract(u.x),0.,fract(u.y)),h);
    let tangent=safe_direction(vec3(g.x,1.,g.z));
    let distance=abs(g.y)*edge*tangent.y;
    return vec4(tangent,1.-smoothstep(1.4,4.0,distance));
}

// For unbroken terrain, two four-sample box filters give the tent below.
// The fit uses both sides of the short terraces made by a 20 cm pressure
// grid. A second zero in its response at periods two and four also keeps
// the slope from turning a level floor into alternating bright bands.
fn cut_floor(pos:vec3<f32>)->vec4<f32> {
    let q=pos.xz-p.terrain_origin.xz;
    if any(p.terrain.xz>vec2(1280.0)) || any(q<vec2(4.0)) || any(q>=p.terrain.xz-vec2(4.0)) {
        return vec4(0.);
    }
    let centre=pos.xz-vec2(.5);
    let at=vec2<u32>(floor(centre))-vec2(3u);
    let f=fract(centre);
    var first=vec4(0.);
    var second=vec3(0.);
    var cross_h=vec3(0.);
    for(var j=0u;j<8u;j++) {
        for(var i=0u;i<8u;i++) {
            let code=relief_at(at+vec2(i,j));
            let y=f32(code&65535u)-pos.y;
            if code==0u || abs(y)>11.0 {continue;}
            let delta=vec2(f32(i),f32(j))-vec2(3.)-f;
            let h=y+f32(i32((code>>21u)&1023u)-512)/128.;
            let w=vec2(4.)-abs(delta);
            let k=w.x*w.y;
            first+=k*vec4(delta,h,1.);
            second+=k*delta.xxy*delta.xyy;
            cross_h+=k*h*vec3(delta,h);
        }
    }
    return relief_plane(first,second,cross_h,false);
}
// Strategic zoom parks the fine window. It can still overlap a crater in
// world coordinates, but its cached bricks no longer own the visible hit.
// Recover a tangent only across measured, ground-connected open runs.
fn open_cut_tangent(pos:vec3<f32>)->vec4<f32> {
    let edge=p.distant.z;
    if p.distant.w<=1.5 || p.distant_bounds.y<=255. || edge<=0. {return vec4(0.);}
    let uv=pos.xz/edge-vec2(.5);
    if any(uv<vec2(1.)) || any(uv>=p.distant.xy-vec2(2.)) {return vec4(0.);}
    let q=vec2<u32>(floor(uv))-vec2(1u);
    let phase=fract(uv)+vec2(1.);
    var first=vec4(0.);
    var second=vec3(0.);
    var cross_h=vec3(0.);
    var low=65536.;
    var high=0.;
    var count=0u;
    var rows=0u;
    var cols=0u;
    for(var j=0u;j<4u;j++) {
        for(var i=0u;i<4u;i++) {
            let w=distant_word(q+vec2(i,j),0u);
            let top=w.x>>16u;
            if (w.x&65535u)!=0u || (w.y&0x03000000u)!=0u || f32(top)<2.*edge
                || !distant_natural(w.y&15u) || !distant_natural((w.y>>4u)&15u) {return vec4(0.);}
            let dy=(f32(top)-pos.y)/edge;
            if abs(dy)>4.5 {return vec4(0.);}
            let steps=(w.y>>26u)&31u;
            // An isolated bore, a narrow trench and a deep shaft keep their
            // own edge directions. Match the wide-column interval contract.
            if steps==31u {return vec4(0.);}
            let original=f32(top+2u*steps);
            low=min(low,original);
            high=max(high,original);
            if steps>0u {
                count+=1u;
                rows|=1u<<j;
                cols|=1u<<i;
            }
            let delta=vec2(f32(i),f32(j))-phase;
            let tent=vec2(2.)-abs(delta);
            let k=tent.x*tent.y;
            first+=k*vec4(delta,dy,1.);
            second+=k*delta.xxy*delta.xyy;
            cross_h+=k*dy*vec3(delta,dy);
        }
    }
    if high-low>max(3.,2.8*edge) || count<3u || (rows&(rows-1u))==0u || (cols&(cols-1u))==0u {return vec4(0.);}
    let plane=relief_plane(first,second,cross_h,true);
    let fit_y=plane.y;
    let dist=abs(first.z+dot(first.xy,plane.xz)/max(.01,fit_y))*fit_y/first.w;
    let trust=plane.w*smoothstep(.39,.68,fit_y)*(1.-smoothstep(.22,.60,dist));
    return vec4(plane.xyz,trust);
}

// The wave samples two terrain cells at once. Light the newly exposed cut
// from the gradient of a compact density field. This remains defined while
// soil falls and several solid layers share a column. Only the receiver
// changes. Depth, silhouettes, collision and shadow casters are untouched.
fn cut_receiver(pos:vec3<f32>,n:vec3<f32>,amount:f32)->vec3<f32> {
    if amount<=0.0 || n.y< -0.25 {return n;}
    if !local_contains(pos) {
        let far_fit=open_cut_tangent(pos);
        return safe_direction(mix(n,far_fit.xyz,.86*amount*far_fit.w));
    }
    let q=pos-p.terrain_origin.xyz;
    if any(q<vec3(3.0)) || any(q>=p.terrain.xyz-vec3(3.0)) {return n;}
    let floor_fit=cut_floor(pos);
    if floor_fit.w>=.999 {
        return safe_direction(mix(n,floor_fit.xyz,.99*amount));
    }
    let centre=pos-vec3(0.5);
    let at=vec3<i32>(floor(centre))-vec3(2);
    let f=fract(centre)+vec3(2.);
    var gradient=vec3(0.);
    // The derivative of (1 - r²/R²)³ vanishes at R. Subtract the density
    // of a half-full sphere to avoid a bias at fractional cell offsets.
    for(var k=0;k<6;k++) {
        let v=f32(k)-f.z;
        for(var j=0;j<6;j++) {
            let u=f32(j)-f.y;
            let radius2=9.-v*v-u*u;
            if radius2<=0. {continue;}
            for(var i=0;i<6;i++) {
                let t=f32(i)-f.x;
                let w=radius2-t*t;
                if w<=0. {continue;}
                let m=packed_material(at+vec3(i,j,k)).y;
                if m!=0u && m!=15u && !natural_ground(m) {continue;}
                gradient+=vec3(t,u,v)*w*w*select(-.5,.5,m==0u || m==15u);
            }
        }
    }
    let fit=safe_direction(gradient);
    let solid=smoothstep(100.,390.,length(gradient));
    let side=smoothstep(-.40,.01,dot(fit,n))*smoothstep(-.20,.04,fit.y);
    let local=mix(n,fit,solid*side);
    let shape=mix(local,floor_fit.xyz,floor_fit.w);
    return safe_direction(mix(n,shape,.99*amount));
}
// Wide overview columns carry the interval removed from the original
// ground span. Fade in height as well as in plan so an intact ledge
// above a tunnel does not inherit the colour of the floor below it.
fn cut_interval(q:vec2<i32>,y:f32)->vec2<f32> {
    let mask=distant_loss(q,y);
    if mask<=0. {return vec2(0.);}
    // A deep excavation can still have a shallow lip. Decode the continuation
    // only inside a marked interval, including a saturated 31-step prefix.
    let cell=vec2<u32>(q);
    let pair=distant_word(cell,0u);
    var steps=(pair.y>>26u)&31u;
    if steps==31u {
        for(var i=1u;i<4u;i++) {
            steps+=((distant_word(cell,i).y>>26u)&31u)<<(5u*(i-1u));
        }
    }
    let depth=max(0.,f32((pair.x>>16u)+2u*steps)-y);
    return vec2(mask,mask*depth);
}
fn distant_excavation(pos:vec3<f32>)->vec2<f32> {
    let uv=pos.xz/p.distant.z-vec2(.5);
    let q=vec2<i32>(floor(uv));
    let offset=vec2<i32>(1,0);
    let weight=smoothstep(vec2(0.),vec2(1.),fract(uv));
    let s0=mix(cut_interval(q,pos.y),cut_interval(q+offset,pos.y),weight.x);
    let s1=mix(cut_interval(q+offset.yx,pos.y),cut_interval(q+vec2(1),pos.y),weight.x);
    let interval=mix(s0,s1,weight.y);
    return vec2(smoothstep(.02,.92,interval.x),interval.y/max(.02,interval.x));
}

// Convolve the true footprint of an excavation with a short ejecta skirt.
// MAX_TILE carries the union of the 3x3 neighbourhood of eight-voxel tiles.
// The disk fits that halo, so untouched ground never pays for a disk scan.
// Only the material footprint is filtered. Intersections still use the
// unmodified column heights, including the vertical lip of a deep crater.
fn range_ejecta(pos:vec3<f32>,cut:f32,depth:f32)->vec3<f32> {
    if !local_contains(pos) || any(p.terrain.xz>vec2(1280.0)) {return vec3(cut,cut,0.);}
    let dims=vec3<u32>(p.terrain.xyz);
    let v=wrap_voxel(vec3<u32>(pos),dims);
    if (bricks[4361600u+(v.x>>3u)+(dims.x>>3u)*(v.z>>3u)]&0x8000u)==0u {return vec3(cut,cut,0.);}
    let centre=bricks[1059200u+v.x+dims.x*v.z];
    let on_ground=abs(f32(centre&65535u)-pos.y)<=4.0;
    if !on_ground && depth< -3.0 {return vec3(cut,cut,0.);}
    // A jittered, world-locked disk. Read both sides of the cut and reject
    // columns across the scrolling cache boundary, even when it wraps.
    let grit=noise2_grad(pos.xz*0.48).x;
    let clods=noise2_grad(pos.xz*0.14).x;
    let plume=noise2_grad(pos.xz*0.048).x;
    let scatter=(grit-0.5)*0.25+(clods-0.5)*0.51+(plume-0.5)*0.33;
    var disk=vec2(1.3,0.0);
    var mass=0.0;
    var covered=0.0;
    var nearby=0.0;
    var lost=0.;
    let window=pos.xz-p.terrain_origin.xz;
    for (var k=0u;k<20u;k++) {
        let t=f32(k)*(1.0/20.0);
        let tap=disk*((0.91+0.18*clods)*sqrt(1.0+30.0*t));
        let offset=floor(fract(pos.xz)+tap);
        if all(window+offset>=vec2(0.0)) && all(window+offset<p.terrain.xz) {
            let at=vec2<u32>(vec2<f32>(v.xz+dims.xz)+offset)%dims.xz;
            let col=bricks[1059200u+at.x+at.y*dims.x];
            let w=1.0-t*0.56;
            let through=(col&65535u)==0u && (col>>21u)!=0u;
            let scar=w*f32((col>>20u)&1u);
            // The lip can be metres above its new floor. Confine deposition to
            // the span actually excavated, with a soft tail at either end.
            let dy=pos.y-select(f32(col&65535u),p.terrain_origin.y,through);
            let gap=max(-dy,dy-f32(col>>21u));
            let falloff=1.-smoothstep(6.,14.,gap);
            covered+=select(scar,w,through)*falloff;
            // Measure from this cut's original cap. Accumulated removals
            // already live in RAW_HEIGHT. FIT_HEIGHT has unrelated high bits.
            lost+=select(scar,w,through)*falloff*max(0.,f32(col>>21u)-dy);
            nearby+=scar*(1.-smoothstep(6.,14.,abs(dy)));
            mass+=w;
        }
        disk=vec2(-0.73737*disk.x-0.67549*disk.y,0.67549*disk.x-0.73737*disk.y);
    }
    let deposit=covered/max(1.0,mass);
    let rim=smoothstep(0.01,0.98,deposit+scatter*smoothstep(0.0,0.27,deposit));
    let shallow=mix(0.22,0.81,smoothstep(-0.30,1.42,deposit+scatter*1.7))*rim;
    let deep=smoothstep(2.4,8.5,depth);
    // The highest supported column may be absent in loose soil.
    // Learn the extent of the exposed lip from the same nearby
    // columns without painting soot on the overhang or ceiling.
    let support=smoothstep(.03,.34,nearby/max(1.,mass));
    return vec3(select(cut,mix(shallow,max(cut,rim),deep),on_ground),
        max(cut,support),lost/max(.5,covered));
}

fn ore_material(m:u32)->bool {return m==9u || m==11u || m==14u;}
fn natural_ground(m:u32)->bool {
    return m==1u || (m>=6u && m<=8u) || ore_material(m);
}

// Cleavage runs through the actual stone and breaks up into loose fines on
// gentler ground. Both fields are continuous across changes of face chart.
// 'burial' is the distance below the removed cap, never the radius of a hit.
fn cut_finish(src:TerrainPbr,code:u32,pos:vec3<f32>,n:vec3<f32>,d:WorldDerivs,
              fp:f32,burial:f32,coverage:f32,wet:f32)->TerrainPbr {
    let fade=coverage*(1.-smoothstep(.08,.70,wet))*smoothstep(-.12,.18,n.y);
    if fade<.005 || ore_material(code) || !natural_ground(code) {return src;}
    let rock=select(0.,1.,code==6u);
    let side=1.-smoothstep(.49,.91,n.y);
    let u=vec3(.039,.012,-.023);
    let v=vec3(.014,-.052,.046);
    let band=noise2_grad(vec2(dot(pos,u),dot(pos,v))+vec2(16.7,-7.6));
    let wide=octave_fade(.072,fp);
    let grain=(band.x-.5)*wide;
    let buried=smoothstep(1.1,16.,burial+3.2*grain);
    let face=smoothstep(.02,.82,.28*rock+.60*side+.31*buried+.50*grain);
    let offset=wide*2.6*(band.y*u+band.z*v);
    let bed=vec3(-.22,.86,.46);
    let cross_axis=vec3(.83,.09,-.55);
    let split=split_plane((dot(pos,bed)+2.6*grain)/9.7,(bed+offset)/9.7,1273,d);
    let joint=split_plane((dot(pos,cross_axis)-3.1*grain)/14.3,(cross_axis-1.2*offset)/14.3,5741,d);
    let broken=(.34+.66*face)*max(split.x,.85*joint.x);
    let flake=face*(.19*split.y*bed+.15*joint.y*cross_axis)+.41*offset;
    let tangent=flake-n*dot(flake,n);
    var s=src;
    let dust=vec3(1.04,.958,.856);
    let core=vec3(.86,.91,.96);
    let tint=mix(dust,core,rock*(.27+.52*buried));
    let tone=clamp(1.-.116*buried+.34*grain-.24*broken+.064*face*split.w,.62,1.14);
    s.albedo*=mix(vec3(1.),tint*tone,fade);
    s.normal=safe_direction(s.normal+tangent*fade);
    s.roughness=mix(s.roughness,max(s.roughness,.76+.11*broken),fade*.58);
    s.ao*=1.-.11*fade*broken;
    return s;
}

// Warp only the shading lookup. Surface depth, GI tags and occlusion stay
// on the original voxel, and neither air nor structures can bleed into it.
fn biome_material(m:u32,pos:vec3<f32>,footprint:f32)->u32 {
    let fade=octave_fade(0.38,footprint);
    if !natural_ground(m) || ore_material(m) || fade<=0.01 {return m;}
    let lo=noise2_grad(pos.xz*0.38+vec2(4.1,9.7));
    let hi=noise2_grad(pos.xz*1.45+vec2(17.3,2.9));
    let warp=(lo.yz*0.48+vec2(lo.x-0.5,(hi.x-0.5)*octave_fade(1.45,footprint))*1.18)*fade;
    let q=vec3<i32>(floor(pos+vec3(warp.x,-0.08,warp.y)));
    let neighbour=raw_material(q);
    return select(m,neighbour,natural_ground(neighbour) && !ore_material(neighbour));
}

// Opaque colour is written before the mesh/sky passes. This entry point must
// never read `scene`: the attachment is still being built, not postprocessed.
// Height and baked light use the identical texel convention, including
// the four expanding strips. Coarse and fine planes meet on the last ring.
fn exterior_address(xz:vec2<f32>)->vec3<f32> {
    let map=xz*p.survey_grid.xy;
    let dim=textureDimensions(range_ground_tex,0);
    let rows=dim.y/4u;
    let outwards=max(-map,map-vec2(1.));
    let r=max(outwards.x,outwards.y);
    let ring=r*f32(max(dim.x,dim.y));
    if textureNumLayers(range_ground_tex)>=14u && rows>=12u && r>0. && ring<f32(rows)-1. {
        let lateral=outwards.x>=outwards.y;
        let side=select(select(0u,1u,map.y>1.),select(2u,3u,map.x>1.),lateral);
        let along=(select(map.x,map.y,lateral)+r)/(1.+2.*r);
        let at=vec2(along*f32(dim.x-1u),f32(side*rows)+ring)+vec2(.5);
        return vec3(at/vec2<f32>(dim),1.);
    }
    let uv=map*.2+vec2(.4);
    let margin=vec2(.5)/vec2<f32>(dim);
    return vec3(clamp(uv,margin,vec2(1.)-margin),0.);
}

fn exterior_sample(at:vec3<f32>,coarse:i32,belt:i32)->vec4<f32> {
    return textureSampleLevel(range_ground_tex,terrain_pbr_sampler,at.xy,select(coarse,belt,at.z>.5),0.);
}

// The last few metres of rock and soil outside the playable cells
// receive the same hemispherical transport as the surveyed surface.
// Decode the two solar transfers before weighting, including at the seam.
struct SurveyLight {
    sky:vec3<f32>,
    sun:vec3<f32>,
    shift:vec3<f32>,
    openness:f32,
}

fn survey_light(xz:vec2<f32>,axis:vec2<f32>)->SurveyLight {
    let hemi=survey_at(xz,8);
    let morning=survey_at(xz,9);
    let evening=survey_at(xz,10);
    let direct=morning.rgb*morning.rgb*p.survey_grid.z+evening.rgb*evening.rgb*p.survey_grid.w;
    let bent=vec2(morning.a,evening.a)*2.-1.;
    let normal=axis*2.-1.;
    let delta=vec3(bent.x,sqrt(max(.0,1.-dot(bent,bent))),bent.y)
             -vec3(normal.x,sqrt(max(.0,1.-dot(normal,normal))),normal.y);
    return SurveyLight(hemi.rgb*hemi.rgb,direct,delta,hemi.a);
}

// The survey's four pages overlap by a texel. Keep the same coordinates
// as exterior_vertex on both sides of the two edges through the range.
fn outcrop_height(xz:vec2<f32>)->f32 {
    let dim=vec2<f32>(textureDimensions(range_ground_tex,0));
    let end=dim-1.;
    let uv=xz*p.survey_grid.xy*.2+vec2(.4);
    let at=clamp(2.*(uv*dim-.5),vec2(0.),2.*end);
    let page=select(vec2(0u),vec2(1u),at>=end);
    let coord=(at-vec2<f32>(page)*end+.5)/dim;
    let code=textureSampleLevel(range_ground_tex,terrain_pbr_sampler,coord,18u+page.x+2u*page.y,0.);
    return dot(code.xy,vec2(255.,65280.));
}

fn exterior_relief(xz:vec2<f32>)->f32 {
    // A horizon sample from the apron can land BACK on playable ground.
    // The runtime outer plane has 5x the pitch there. Use the recorded
    // surface instead, one linear tap with the same half-cell clamp.
    let uv=xz*p.survey_grid.xy;
    if textureNumLayers(range_ground_tex)==14u && all(uv>=vec2(0.)) && all(uv<=vec2(1.)) {
        let inset=.5/vec2<f32>(textureDimensions(range_ground_tex,0));
        let surface=textureSampleLevel(range_ground_tex,terrain_pbr_sampler,
                                       clamp(uv,inset,vec2(1.)-inset),0,0.);
        return dot(surface.zw,vec2(255.,65280.));
    }
    let at=exterior_address(xz);
    // Keep the 1.6 m transition strips inside the ridge. The half-step
    // terrain starts only beyond the last, co-registered belt texel.
    if at.z<.5 && textureNumLayers(range_ground_tex)>=22u {
        return outcrop_height(xz);
    }
    return dot(exterior_sample(at,11,13).xy,vec2(255.,65280.));
}

// Profile across and along the actual slope at 14 and 22 m. Subtract
// the central height to remove the linear part, convert vertical relief
// into displacement normal to the surface. Both values are independent
// of the viewing direction. An inclined plane produces no weathering.
fn outcrop_shape(pos:vec3<f32>,n:vec3<f32>,reach:f32)->vec2<f32> {
    if reach<.001 || textureNumLayers(range_ground_tex)<22u {return vec2(0.);}
    let down=normalize(select(vec2(.8,.6),n.xz,dot(n.xz,n.xz)>.007));
    let side=vec2(-down.y,down.x);
    let h=outcrop_height(pos.xz);
    let l=outcrop_height(pos.xz+side*142.);
    let r=outcrop_height(pos.xz-side*142.);
    let t=outcrop_height(pos.xz-down*217.);
    let b=outcrop_height(pos.xz+down*217.);
    let shape=(vec2(h)-.5*vec2(l+r,t+b))*n.y/vec2(65.,91.);
    return clamp(shape,vec2(-1.),vec2(1.))*reach;
}

// Transport the two joint systems through a fixed oblique frame. The scan
// directions stay put as the mesh normal changes. Its only role in the
// projection is to weight the views of the same slab.
struct DivideRock {
    albedo:vec3<f32>,
    slope:vec3<f32>,
    hollow:f32,
    ao:f32,
    rough:f32,
};

fn joint_chart(p0:vec3<f32>,x:vec3<f32>,y:vec3<f32>,d:WorldDerivs,
               scale:f32,offset:vec2<f32>)->DivideRock {
    let ax=vec2(dot(d.dpos_dx,x),dot(d.dpos_dx,y))*scale;
    let ay=vec2(dot(d.dpos_dy,x),dot(d.dpos_dy,y))*scale;
    let uv=vec2(dot(p0,x),dot(p0,y))*scale+offset;
    let g=sample_pbr_layer(17u,uv,ax,ay);
    // Finer cross joints of the exposed rock cut across the first scan.
    // Rotation and non-integral pitch keep adjacent fields out of phase.
    let turn=mat2x2<f32>(vec2(.4271,.9042),vec2(-.9042,.4271));
    let cut=turn*2.731;
    let b=sample_pbr_layer(16u,cut*uv,cut*ax,cut*ay);
    let cleft=clamp(.65*(.53-g.height)+.35*(.49-b.height),-.42,.42);
    let joint=smoothstep(.04,.77,.41+cleft+.16*(1.-g.ao));
    // OpenGL scan normals point towards decreasing V. Invert rotation
    // before converting from a tangent slope to a world-space vector.
    let flip=vec2(1.,-1.);
    let a=g.normal_xy*flip/max(.43,sqrt(saturate(1.-dot(g.normal_xy,g.normal_xy))));
    let c=transpose(turn)*(b.normal_xy*flip)/max(.51,sqrt(saturate(1.-dot(b.normal_xy,b.normal_xy))));
    let slope=.89*a+mix(.20,.56,joint)*c;
    let color=mix(g.albedo,b.albedo,.24+.19*joint)*mix(1.37,.64,joint);
    return DivideRock(color,x*slope.x+y*slope.y,cleft,g.ao*mix(1.,b.ao,.53),
                      mix(g.roughness,b.roughness,.35));
}

fn divide_rock(pos:vec3<f32>,normal:vec3<f32>,d:WorldDerivs)->DivideRock {
    let u=vec3(.8,0.,-.6);
    let v=vec3(0.,-1.,0.);
    let w=vec3(.6,0.,.8);
    let facing=vec3(dot(w,normal),dot(u,normal),normal.y);
    let square=facing*facing;
    let power=square*square;
    let weight=power/dot(power,vec3(1.));
    var total:DivideRock;
    var used=0.;
    for(var i=0u;i<3u;i++) {
        let q=weight[i];
        if q<.007 { continue; }
        var chart:DivideRock;
        if i==0u {
            chart=joint_chart(pos,u*.9638+v*.2667,v*.9638-u*.2667,d,1./921.,vec2(.71,.34));
        } else if i==1u {
            chart=joint_chart(pos,w*.8273-v*.5618,v*.8273+w*.5618,d,1./679.,vec2(.19,.62));
        } else {
            chart=joint_chart(pos,u*.527+w*.8499,w*.527-u*.8499,d,1./753.,vec2(.47,.08));
        }
        total.albedo+=q*chart.albedo;
        total.slope+=q*chart.slope;
        total.ao+=q*chart.ao;
        total.rough+=q*chart.rough;
        total.hollow+=q*chart.hollow;
        used+=q;
    }
    return DivideRock(total.albedo/used,total.slope/used,total.hollow/used,
                      total.ao/used,total.rough/used);
}

// A separate, sunlit backdrop. No dynamic terrain stamps, live sky rays,
// material IDs from the scene or recycled pages outside of play.
// Reuse these noise samples in exterior shading. This is the exact soil
// handoff predicate, before invoking the shared full terrain PBR evaluator.
struct ExteriorRegion {
    basin:f32,
    hummock:vec3<f32>,
    flecks:vec3<f32>,
    group:f32,
    strata:f32,
    weather:f32,
    breakage:f32,
    field_patch:f32,
    verge:bool,
    relay:f32,
    habitat:vec4<f32>,
    environment:vec4<f32>,
    probe:vec2<f32>,
    away:f32,
    rock_range:bool,
    join:f32,
    continuity:f32,
}
fn exterior_region(pos:vec3<f32>,n:vec3<f32>)->ExteriorRegion {
    let size=vec2(1.)/p.survey_grid.xy;
    let away=length(pos.xz-clamp(pos.xz,vec2(0.),size));
    let basin=noise2_grad(pos.xz/580.+vec2(5.,11.)).x;
    let hummock=noise2_grad(pos.xz/119.+vec2(basin,-basin));
    let flecks=noise2_grad(pos.xz/22.+hummock.yz);
    let group=noise2_grad(pos.xz/221.+vec2(17.,23.)).x;
    let strata=noise2_grad(vec2(pos.x*.0061+pos.z*.0058,pos.y*.0241)+vec2(hummock.x,basin*.55)).x;
    let weather=noise2_grad(pos.xz*.023+vec2(pos.y*.017,-pos.y*.018)).x;
    let band=noise2_grad(vec2(pos.x/86.+pos.z/153.,pos.y/26.)+vec2(basin,hummock.x)).x;
    let breakage=.26*strata+.39*weather+.35*band;
    let rock_range=p.world_quality.z>1.5 && textureNumLayers(range_ground_tex)>=16u;
    let field_patch=noise2_grad(pos.xz/67.+vec2(31.,43.)).x;
    // Runtime surveys stop at the last real terrain cell. Project only
    // ecology. Never export road markings, collision or digging rights.
    let verge=p.world_quality.z>.5 && p.world_quality.z<1.5 && textureNumLayers(range_ground_tex)>=14u;
    let rim=clamp(pos.xz,vec2(0.),size);
    let relay=1.-smoothstep(22.,236.+178.*field_patch,away);
    var habitat=vec4(.0);
    var environment=vec4(0.);
    var probe=rim;
    if verge && relay>0. {
        if textureNumLayers(range_ground_tex)==14u {
            // Follow the edge which feeds the apron. The same 0.43 slope
            // widens the shoulders in auto_survey/hinterland.rs. Sampling
            // *across* the edge here would paint the inland cliff twice.
            let drift=pos.xz-rim;
            let spread=vec2(-drift.y,drift.x)*.43;
            let left=clamp(rim-spread,vec2(0.),size);
            let right=clamp(rim+spread,vec2(0.),size);
            let share=.5+.34*(field_patch-.5);
            habitat=mix(survey_at(left,2),survey_at(right,2),share);
            environment=mix(survey_at(left,4),survey_at(right,4),share);
            // Coarse sediment settles first on the actual outer slope.
            // Eight survey steps exhaust a full deposit on level ground
            // in ecology::runoff. Keep bedrock distinct from loose grains.
            let level=smoothstep(.73,.97,n.y);
            let loss=smoothstep(0.,mix(72.,128.,group),away)*level;
            let fines=environment.g*loss*(1.-habitat.g);
            environment.g*=1.-loss;
            habitat.b=saturate(habitat.b+.30*fines);
            habitat.r=saturate(habitat.r+.78*.40*fines);
            // Read hydrology at the boundary. A washed gully still feeds
            // it. The road term in grass_floor fades outside playable land.
        } else {
            let inward=clamp(rim-pos.xz,vec2(-96.),vec2(96.));
            probe=clamp(rim+inward,vec2(0.),size);
            habitat=survey_at(probe,2);
            environment=survey_at(probe,4);
        }
    }
    // Keep road paint, yard ruts and baked irradiance on the surveyed side.
    // Carry the underlying pasture farther along the saddles than across
    // scarps. Only the soil response travels. Never extrude the last
    // sample of the horizon shadow beyond the ridge which cast it.
    var join=0.;
    var continuity=0.;
    let saddle=smoothstep(.68,.97,n.y);
    let local_belt=select(115.,mix(88.,168.,saddle),verge);
    let belt=select(local_belt,mix(263.,690.,saddle),rock_range);
    if away<belt*1.36 {
        let seam_noise=clamp(.58*(breakage-.5)+.42*(flecks.x-.5),-.36,.36);
        let geology=clamp(.46*(basin-.5)+.38*(group-.5)+.16*(hummock.x-.5),-.36,.36);
        let end=belt*(1.+select(seam_noise,geology,rock_range || verge));
        join=1.-smoothstep(select(0.,.144*end,rock_range || verge),end,away);
        if join>.001 {
            continuity=select(0.,1.-smoothstep(0.,115.*(1.+seam_noise),away),rock_range);
            if verge {
                continuity=1.-smoothstep(0.,min(86.,end),away);
            }
        }
    }
    return ExteriorRegion(basin,hummock,flecks,group,strata,weather,breakage,field_patch,verge,relay,habitat,environment,probe,away,rock_range,join,continuity);
}

fn exterior_surface(pos:vec3<f32>,n:vec3<f32>,rd:vec3<f32>,sun:vec3<f32>,
                    px:vec2<i32>,foot:f32,d:WorldDerivs,normal_variance:f32,
                    apron:ExteriorRegion,apron_pbr:TerrainPbr)->vec3<f32> {
    let size=vec2(1.)/p.survey_grid.xy;
    let away=apron.away;
    let fp=max(.05,foot)/sqrt(max(.09,-dot(n,rd)));
    let basin=apron.basin;
    let hummock=apron.hummock;
    let flecks=apron.flecks;
    let fines=noise2_grad(pos.xz/4.2+flecks.yz);
    let group=apron.group;
    let field_patch=apron.field_patch;
    var hollow=.42*basin+.43*group+.15*field_patch;
    if p.world_quality.z>1.5 && textureNumLayers(range_ground_tex)>=18u {
        // Same geology-scale habitats as range_fringes::sites. Change the
        // forest floor together with the trees, including outside shadow range.
        let strand=noise2_grad(vec2(4.*pos.x+3.*pos.z,4.*pos.z-3.*pos.x)/
            vec2(8650.,15570.)+vec2(67.,25.)).x;
        let ravine=noise2_grad(vec2(5.*pos.x-12.*pos.z,12.*pos.x+5.*pos.z)/
            11440.+vec2(23.,55.)).x;
        hollow=.58*(.62*strand+.38*ravine)+.19*basin+.17*group+.06*field_patch;
    }
    let verge=apron.verge;
    let relay=apron.relay;
    let habitat=apron.habitat;
    let forest=apron.environment.r;
    let sod=smoothstep(.31,.75,habitat.r);
    let tree_ground=max(smoothstep(.47,.79,hollow)*smoothstep(80.,660.,away),.72*forest*relay);
    let grove=tree_ground*smoothstep(.72,.93,n.y);
    // Use cool meadow, dry tops and warm clay in the same relief.
    // The larger habitat field breaks up the greens before the tree line.
    let field_veg=saturate(.45*hollow+.54*hummock.x+.26*flecks.x-.085);
    let flora=smoothstep(.30,.87,field_veg);
    let turf=mix(vec3(.184,.102,.049),vec3(.113,.097,.038),flora);
    let strata=apron.strata;
    let weather=apron.weather;
    let breakage=apron.breakage;
    let stone=mix(vec3(.102,.058,.043),vec3(.242,.170,.110),breakage);
    let exposed=smoothstep(.04,.25,1.-n.y+.129*(breakage-.5));
    // Large shear beneath a smaller fold. Each offset is perpendicular to
    // its own gradient, so both maps preserve volume. Unlike an XZ-only
    // warp these slide neighbouring beds past one another on a vertical cut.
    // The domains are shared across projections, independent of the camera.
    let rock_range=apron.rock_range;
    let fracture=select(0.,smoothstep(520.,4500.,away),rock_range);
    let slip_axis=vec3(.8,0.,-.6);
    let along_strike=vec2(.6,.8);
    let slip=noise2_grad(vec2(pos.y/248.+7.2,dot(pos.xz,along_strike)/575.+29.4));
    let stress=vec3(slip.z*along_strike.x/575.,slip.y/248.,slip.z*along_strike.y/575.);
    let lateral=slip_axis*(122.*fracture);
    let plate=pos+lateral*(slip.x-.5);
    let fold=noise2_grad(plate.xz/764.+vec2(4.7,51.3));
    let shear=noise2_grad(plate.xz/297.+vec2(31.7,17.2));
    let rise=(fold.x-.5)*140.+(shear.x-.5)*74.;
    let ridge=plate+vec3(0.,rise,0.);
    let tilt=fold.yz*(140./764.)+shear.yz*(74./297.);
    var albedo=mix(turf,stone,exposed);
    // A complete near soil response replaces these scans, including AO,
    // normal and roughness. Keep the original fallback for every other pack.
    let covered=verge && apron.join>=1. && textureNumLayers(range_ground_tex)==14u;
    if !covered && p.terrain_pbr.x>.5 && textureNumLayers(terrain_albedo_h)>=20u {
        let lod=log2(fp*f32(textureDimensions(terrain_albedo_h,0).x));
        let earth=textureSampleLevel(terrain_albedo_h,terrain_pbr_sampler,pos.xz/40.,12,lod-log2(40.)).rgb;
        let meadow=textureSampleLevel(terrain_albedo_h,terrain_pbr_sampler,pos.xz/150.,14,lod-log2(150.)).rgb;
        let stems=textureSampleLevel(terrain_albedo_h,terrain_pbr_sampler,pos.xz/22.,18,lod-log2(22.));
        let hue=mix(vec3(1.48,.88,.59),vec3(.68,.86,.48),flora);
        let seed=smoothstep(.21,.79,stems.w+.35*(flecks.x-.5));
        let loam=mix(earth*vec3(1.,.80,.61),meadow*hue*vec3(.98,.77,.57),.22+.73*flora);
        let dormant=mix(loam,stems.rgb*vec3(.85,.76,.41),flora*(.32+.51*seed));
        let pockets=smoothstep(.42,.81,field_veg+.2*(group-.5)+.26*(basin-.5));
        let groundcoat=mix(meadow*vec3(.71,.85,.51),stems.rgb*vec3(.58,.81,.46),.44*seed);
        let field=mix(dormant,groundcoat,select(0.,.84*pockets,rock_range));
        // Project across the face normal. A single oblique U direction
        // turns into stripes when it points straight through the wall.
        let grad=plate.y+24.*basin+8.*hummock.x+fracture*(rise-8.*hummock.x);
        let weights=n.xz*n.xz;
        let share=weights.x/max(.001,weights.x+weights.y);
        let field_front=vec2(plate.x,grad+.056*plate.x);
        let field_side=vec2(plate.z,grad+.039*plate.z);
        // Keep the salt-and-pepper chips out of the long horizontal seams.
        let u=select(field_front,rot_anti_tile(field_front)*.91,rock_range);
        let v=select(field_side,inv_rot_anti_tile(field_side)*.86,rock_range);
        let front=textureSampleLevel(terrain_albedo_h,terrain_pbr_sampler,u/118.,17,lod-log2(118.)).rgb;
        let side=textureSampleLevel(terrain_albedo_h,terrain_pbr_sampler,v/118.,17,lod-log2(118.)).rgb;
        let bedding=mix(front,side,share);
        let cliff=mix(bedding*vec3(1.15,.85,.58),stone,.31);
        albedo=mix(field*mix(vec3(1.),vec3(.44,.62,.48),grove),cliff*(.4+1.23*breakage),exposed);
    }
    // Continue green, stony and dry shoulders separately well beyond
    // the narrow PBR band. Retain the grain of the procedural surface.
    if verge && relay>0. {
        let fresh=mix(vec3(1.),vec3(.73,1.035,.94),sod);
        let mineral=mix(vec3(.134,.113,.092),vec3(.231,.215,.182),weather);
        albedo=mix(albedo,albedo*fresh,relay*(1.-exposed));
        albedo=mix(albedo,mineral,relay*.65*habitat.g);
    }
    let grit=mix(fines.x,.5,smoothstep(.72,3.8,fp));
    let pepper=mix(flecks.x,.5,smoothstep(4.,15.,fp));
    // XZ ground grain projects to long vertical grooves on a cliff.
    let soil=select(1.,1.-smoothstep(.025,.16,1.-n.y),rock_range);
    albedo*=mix(1.,(.34+.42*grit+.4*pepper+.4*hummock.x)*mix(1.,.79,flora),soil);
    let micro=hummock.yz*.095+flecks.yz*.106+fines.yz*.13*(1.-smoothstep(.72,3.8,fp));
    var lit_n=safe_direction(n+soil*vec3(micro.x,0.,micro.y));
    var ao=.88;
    var roughness=.84;
    var joint_depth=0.;
    let ledge=smoothstep(.033,.26,1.-n.y+.102*(breakage-.5));
    // The intrusive contact follows the long structure of the divide.
    // It cuts through several elevations. A recessed gully keeps colluvium
    // when the fresher, cooler faces either side are already exposed.
    let distance_off=abs(pos.xz-clamp(pos.xz,vec2(0.),size));
    let reach=select(0.,smoothstep(2720.,4310.,max(distance_off.x,distance_off.y)),
                     rock_range && textureNumLayers(range_ground_tex)>=22u);
    let form=outcrop_shape(pos,n,reach);
    let rib=clamp(.83*form.x+.36*form.y,-1.,1.);
    let strike=vec2(dot(pos.xz,vec2(.837,.547)),dot(pos.xz,vec2(-.547,.837)));
    let massif=noise2_grad(strike/vec2(3320.,5760.)+vec2(29.3,36.4)).x;
    let slip_band=noise2_grad((strike+plate.y*vec2(.21,-.37))/vec2(1420.,2940.)+vec2(19.,7.)).x;
    let uplift=1370.*(massif-.5)+813.*(slip_band-.5)+317.*rib+225.*(shear.x-.5);
    let strat_height=pos.y-p.terrain_wrap.w+reach*uplift;
    let granite=fracture*smoothstep(730.,1730.,strat_height+176.*(fold.x-.5));
    // Cross-bedding survives in the lower ironstone. It breaks the belts
    // of fine sediment on the exposed walls, following the same faults
    // through the contact with granite. Do not weather the loose apron.
    let seam=select(0.,ledge*(.37+.49*fracture)*smoothstep(117.,638.,away),rock_range);
    let mineral=max(granite,seam);
    if !covered && max(ledge,mineral)>.003 && p.terrain_pbr.x>.5 && textureNumLayers(terrain_albedo_h)>=18u {
        // Carry the horizontal slip and vertical displacement through the
        // footprint, including the original projection in the near foothills.
        let scale=.61;
        let dx=d.dpos_dx+lateral*dot(stress,d.dpos_dx);
        let dy=d.dpos_dy+lateral*dot(stress,d.dpos_dy);
        let gx=dx+vec3(0.,dot(tilt,dx.xz),0.);
        let gy=dy+vec3(0.,dot(tilt,dy.xz),0.);
        if ledge>.003 && granite<.999 {
            let shift_a=vec3(186.,97.,-142.);
            let shift_b=vec3(-51.,37.,41.);
            let near=plate+shift_a*(fold.x-.5)+shift_b*(shear.x-.5);
            let near_x=dx+shift_a*dot(fold.yz/764.,dx.xz)+shift_b*dot(shear.yz/297.,dx.xz);
            let near_y=dy+shift_a*dot(fold.yz/764.,dy.xz)+shift_b*dot(shear.yz/297.,dy.xz);
            let rock_pos=mix(near,ridge,fracture);
            let coarse=WorldDerivs(mix(near_x,gx,fracture)*scale,mix(near_y,gy,fracture)*scale);
            let edge=sample_rock_face(6u,rock_pos*scale,n,coarse,vec2(basin,hummock.x));
            let face=edge.pbr;
            let stain=smoothstep(.26,.64,edge.height+.41*(strata-.5));
            let ferric=mix(vec3(.58,.42,.33),vec3(1.09,.87,.67),stain);
            let chipped=mix(albedo,face.albedo*ferric,.65);
            albedo=mix(albedo,chipped,ledge);
            ao=mix(ao,face.ao,ledge);
            // Pull the sampled slope back through the transposed derivative.
            // Remove the normal component after the two changes of coordinates.
            let slope=face.normal-n*dot(face.normal,n);
            let lifted=slope+vec3(tilt.x,0.,tilt.y)*slope.y;
            let pushed=lifted+stress*dot(lateral,lifted);
            let cross_slope=pushed-n*dot(pushed,n);
            let distant=1.13*cross_slope;
            lit_n=safe_direction(lit_n+ledge*mix(1.49*(face.normal-n),distant,fracture));
        }
        if mineral>.001 {
            let joints=divide_rock(ridge,n,WorldDerivs(gx,gy));
            let rise_n=joints.slope+vec3(tilt.x,0.,tilt.y)*joints.slope.y;
            let foliation=rise_n+stress*dot(lateral,rise_n);
            let projected=foliation-n*dot(n,foliation);
            let luma=dot(joints.albedo,vec3(.2126,.7152,.0722));
            // Warm oxide on weathered granite. Keep quartz under the snow neutral.
            let fresh=mix(joints.albedo,vec3(luma),.69);
            let color=fresh*mix(vec3(.74,.83,.97),vec3(1.33,1.25,1.17),fold.x);
            let exposed_feldspar=smoothstep(.15,.82,.59-1.6*joints.hollow+.18*(slip.x-.5));
            let oxide=mix(vec3(.83,.41,.26),vec3(1.69,1.08,.72),exposed_feldspar);
            let block=mix(albedo,joints.albedo*oxide,.77);
            let face=mix(block,color,granite);
            albedo=mix(albedo,face,mineral);
            lit_n=safe_direction(mix(lit_n,safe_direction(n+1.02*projected),mineral));
            ao=mix(ao,joints.ao,mineral);
            roughness=mix(roughness,joints.rough,mineral);
            joint_depth=mineral*joints.hollow;
        }
    }
    // Patina remains in the joints. Fresh shoulders and compact fans
    // cut through it. The ground beneath the forest retains the old hue.
    let trench=max(0.,-form.x);
    let ribbed=max(0.,form.x);
    let throat=smoothstep(.03,.62,trench)*smoothstep(.15,.64,1.-n.y);
    let bed=clamp(.67*trench-.66*form.y,0.,1.)*smoothstep(.20,.75,n.y);
    let oxidized=mix(vec3(.71,.61,.52),vec3(.91,.97,.99),granite);
    let scree=vec3(.278,.244,.193)*oxidized*(.54+.52*breakage);
    albedo=mix(albedo,scree,.63*bed);
    albedo*=1.+.21*ribbed-.24*throat;
    ao*=1.-.14*throat;
    roughness=mix(roughness,.89,bed*.75);
    var micro_sh=1.0;
    let continuity=apron.continuity;
    let sky_gloss=rock_range && has_glossy_probe(scene_sky);
    var f0=select(0.,mix(.020,.033,ledge),sky_gloss);
    let near_fp=foot/max(.18,abs(dot(n,rd)));
    let join=apron.join;
    if join>.001 {
        let near=apron_pbr;
        roughness=mix(roughness,near.roughness,select(0.,join,rock_range || verge));
        f0=mix(f0,near.f0,select(1.,join,sky_gloss));
        // At the join the meadow already receives its own litter tint.
        let meadow_finish=verge && textureNumLayers(range_ground_tex)==14u
            && p.terrain_pbr.x>.5 && p.world_quality.z==1. && n.y>.54;
        let canopy=grove*select(1.,1.-join*sod,meadow_finish);
        var top=near.albedo*mix(vec3(1.),vec3(.59,.73,.62),canopy);
        if verge {
            // The broad face already uses the triplanar rock pass.
            // Exposed level rock and earth need only the albedo fetch.
            let flat=smoothstep(.47,.88,n.y);
            let stone_weight=habitat.g*flat;
            let earth_weight=(1.-sod)*(1.-habitat.g)*flat;
            if p.terrain_pbr.x>.5 && p.world_quality.x>.5 {
                let uv=vec2(pos.x,-pos.z);
                let dx=vec2(d.dpos_dx.x,-d.dpos_dx.z);
                let dy=vec2(d.dpos_dy.x,-d.dpos_dy.z);
                if earth_weight>.002 {
                    let k=layer_inv_scale(0u);
                    let soil_rgb=textureSampleGrad(terrain_albedo_h,terrain_pbr_sampler,uv*k,0,dx*k,dy*k).rgb;
                    top=mix(top,soil_rgb,earth_weight);
                }
                if stone_weight>.002 {
                    let k=layer_inv_scale(6u);
                    let stone_rgb=textureSampleGrad(terrain_albedo_h,terrain_pbr_sampler,uv*k,6,dx*k,dy*k).rgb;
                    top=mix(top,stone_rgb,stone_weight);
                }
            }
        }
        albedo=mix(albedo,top,join);
        lit_n=safe_direction(mix(lit_n,near.normal,join));
        ao=mix(ao,near.ao,join);
        micro_sh=mix(1.0,near.micro_shadow,join);
    }
    // Fine cavity occlusion belongs to all incoming flux. The
    // horizon only attenuates incident sky, never a second time on return.
    let surface_ao=ao;
    // Do not let a steep, sun-facing texel light the reverse of its outcrop.
    var exposed_wall=select(0.,smoothstep(.18,.40,1.-n.y),rock_range);
    var exterior_uv=vec3(0.);
    var visibility=vec4(1.,1.,1.,.5);
    var baked=0.;
    if textureNumLayers(range_ground_tex)>=16u {
        exterior_uv=exterior_address(pos.xz);
        visibility=exterior_sample(exterior_uv,14,15);
        baked=saturate(p.survey_grid.z+p.survey_grid.w);
        let shelter=1.-visibility.b;
        // Sedimentary scarps retain oxidized red beds. The less
        // weathered high ground cuts into cooler, greyer bedrock.
        let crown=visibility.a-.5;
        let back=smoothstep(1040.,9930.,away);
        let toe=smoothstep(.03,.31,-crown);
        let banded=clamp(.20*weather+.39*breakage+.41*strata+.26*crown,0.,1.);
        let chalk=smoothstep(.49,.76,banded);
        let ochre=mix(vec3(.64,.39,.27),vec3(.99,.78,.62),chalk);
        let felsic=mix(vec3(.48,.46,.49),vec3(.88,.81,.76),chalk);
        let oxide=mix(ochre,felsic,back)*mix(1.0,.73,toe);
        let buff=(1.-back)*.18*max(0.,2.*crown);
        // Old clay is warm on the scarps. At the high divide the larger,
        // exposed beds weather to muted quartz and blue-grey shale. Favour
        // folds and runoff on these faces over a light band at every course.
        let high=fracture*smoothstep(710.,1910.,strat_height);
        let block=smoothstep(.22,.79,.53*fold.x+.33*shear.x+.14*basin+.25*crown);
        let quartz=mix(vec3(.48,.58,.72),vec3(.78,.89,1.08),block);
        let regolith=mix(vec3(.72,.76,.79),vec3(.94,1.,1.05),flora);
        let foundation=mix(regolith,quartz,ledge);
        let shallow=mix(vec3(1.),oxide+vec3(buff),ledge);
        // Do not tint the meadow twice or count both horizon maps as
        // occluders where the two representations meet.
        albedo*=mix(mix(shallow,foundation,high*.86),vec3(1.),continuity);
        ao*=mix((1.-.86*shelter)*(1.-.21*toe),1.,continuity);
        // Use the same height, exposed aspect and shelter as ice_share.
        if textureNumLayers(range_ground_tex)>=18u && pos.y-p.terrain_wrap.w>1510. {
            let altitude=pos.y-p.terrain_wrap.w+1.;
            let above=altitude-3310.;
            let lee=dot(n.xz,vec2(.73,-.68));
            let basin_lip=clamp(shelter*.92-crown*1.11,-.33,.6);
            // Read the same fissure in the protected lee and the exposed
            // face. Melt starts on convex facets. Snow seats on upward
            // ledges inside the clefts, not in a second grid of noise.
            let cleft=clamp(.5+1.63*joint_depth+.39*(.86-surface_ao),0.,1.);
            let drift=(cleft-.5)*523.+(shear.x-.5)*316.+(fold.x-.5)*234.-393.*rib;
            let packed=above+369.*lee+890.*basin_lip+drift;
            let winter=smoothstep(-860.,970.,packed);
            let up=.745*n.y+.255*clamp(lit_n.y,0.,1.);
            let seat=up+.055*lee+.116*basin_lip+.024*winter;
            // Broad connected firn fields read from the tactical camera.
            // High sheltered bowls carry snow farther up the headwall.
            // Keep sheer rock and the windward side of each rib exposed.
            let ice_cap=smoothstep(170.,2060.,above);
            let seat_macro=n.y+.055*lee+.246*basin_lip+.024*winter-.09*crown;
            let bed=mix(seat_macro,seat,.23)+.10*(cleft-.5)-.09*rib;
            let firn=smoothstep(.335,.65,bed+.107*ice_cap);
            let snow_load=smoothstep(.706,1.052,winter+.39*bed+.16*basin_lip);
            let headwall=smoothstep(.18,.415,n.y);
            let mantle=firn*snow_load*headwall;
            // A broken ablation edge follows the existing grain. Keep
            // clean interiors, even on coarse material mip levels.
            let ice_edge=smoothstep(.27,.72,mantle+.19*(cleft-.5)-.11*rib);
            let freeze=smoothstep(1510.,3010.,altitude+reach*uplift*.42);
            let snow=mix(mantle,ice_edge,.66)*smoothstep(-1570.,-550.,above);
            let luma=dot(albedo,vec3(.2126,.7152,.0722));
            let granite=mix(albedo,vec3(.905,.98,1.094)*luma,.77);
            let crust=mix(vec3(.46,.55,.66),vec3(.86,.894,.93),
                smoothstep(.21,.98,.64*winter+.16*fold.x+.20*cleft-.39*basin_lip));
            albedo=mix(mix(albedo,granite,freeze),crust,snow);
            lit_n=safe_direction(mix(lit_n,n,snow*.62));
            ao=mix(ao,.98*(1.-.83*shelter),snow*.64);
            roughness=mix(roughness,.9,snow);
            exposed_wall*=1.-snow;
        }
    }
    var transfer:SurveyLight;
    var shift=vec3(0.);
    var sky_access=1.;
    if continuity>0. {
        let q=clamp(pos.xz,vec2(0.),size);
        transfer=survey_light(q,survey_at(q,0).xy);
        let edge=survey_at(q,3);
        visibility=mix(visibility,edge.xyzw,vec4(continuity,continuity,0.,0.));
        if verge {
            // The 14-layer runtime pack has no exterior sun atlas.
            // Transfer only the available fraction, with the remainder
            // evaluated by the ordinary dynamic horizon below.
            visibility=vec4(edge.xy,visibility.zw);
            baked=continuity*saturate(p.survey_grid.z+p.survey_grid.w);
        }
        sky_access=mix(1.,transfer.openness,continuity);
        shift=transfer.shift*(.85*continuity);
    }
    let nl=max(0.,dot(lit_n,sun));
    var direct=nl*micro_sh;
    var spec_vis=0.;
    if nl>0. {
        var dynamic_visibility=1.;
        if baked<.9999 {
            for(var i=0;i<6;i++) {
                let r=118.*exp2(f32(i)*.83);
                let q=pos+sun*r;
                dynamic_visibility*=smoothstep(-.052,.008,(q.y-exterior_relief(q.xz)+8.)/r);
            }
        }
        let fixed_visibility=select(0.,dot(visibility.rg,p.survey_grid.zw),baked>0.)
            *select(1.,continuity,verge);
        // A near pine also has its filtered silhouette in the survey.
        // Both approximate coverage of the same solar disc.
        var sun_mask=fixed_visibility+(1.-baked)*dynamic_visibility;
        // The inside receiver keeps the darker of the horizon and the
        // near relief. Continue that rule on the survey apron. The long
        // horizon starts at 118 dm and can step over a whole shoulder.
        // Only taps going back into the registered field can refine it.
        if verge && continuity>0. && textureNumLayers(range_ground_tex)==14u {
            let into=clamp(pos.xz,vec2(0.),size)-pos.xz;
            if dot(into,sun.xz)>0. && all(into*sun.xz>=vec2(0.)) {
                let flight=abs(into)/max(abs(sun.xz),vec2(.0001));
                let entry=max(flight.x,flight.y);
                let inset=.5/vec2<f32>(textureDimensions(range_ground_tex,0));
                var gap=4.;
                // Anchor the intervals at ray entry. Each covers two
                // survey steps. A fixed origin slides over a narrow ridge
                // and produces multiple detached strips of the same shadow.
                for(var k=0u;k<5u;k++) {
                    let q=pos+sun*(entry+16.+32.*f32(k));
                    let uv=q.xz*p.survey_grid.xy;
                    if all(uv>=vec2(0.)) && all(uv<=vec2(1.)) {
                        let sample=textureSampleLevel(range_ground_tex,terrain_pbr_sampler,
                            clamp(uv,inset,vec2(1.)-inset),0,0.);
                        gap=min(gap,q.y-dot(sample.zw,vec2(255.,65280.)));
                    }
                }
                let occluded=1.-smoothstep(-2.,1.,gap);
                sun_mask=min(sun_mask,1.-continuity*occluded);
            }
        }
        // The woodland runs out before the last cascade. Fade with
        // the scattered crowns instead of cutting through the foothills.
        if away<9450. {
            let shade=mesh_sun_visibility_soft(pos,n,vec2<f32>(px),0.);
            let caster=mix(shade,1.,smoothstep(7520.,9450.,away));
            sun_mask=select(sun_mask*caster,min(sun_mask,caster),rock_range);
        }
        // Eased ratio of projected macro and normal-mapped areas.
        let geom=dot(n,sun);
        let wall=exposed_wall*(1.-continuity);
        let area=nl*saturate(dot(n,lit_n));
        let ratio=saturate((geom+.08)/(area+.08));
        let coverage=ratio*(1.+ratio*(1.-ratio));
        let facing=mix(1.,smoothstep(-.08,.08,geom),continuity+wall)
                  *mix(1.,coverage,wall);
        direct*=sun_mask*facing;
        spec_vis=sun_mask*facing*micro_sh;
    }
    let sky_n=select(lit_n,safe_direction(lit_n+shift),continuity>0.);
    let sky=surface_irradiance(scene_sky,sky_n,eval_sky_sh(sky_n));
    let solar=surface_sun(scene_sky,pos,sun);
    let scatter=diffuse_scatter(lit_n,-rd,sun,roughness);
    let cloud_vis=cloud_light(pos);
    let ambient=sky*ao*sky_access;
    var radiance=albedo*(ambient+solar*direct*scatter*cloud_vis);
    let has_return=rock_range && textureNumLayers(range_ground_tex)>=18u && continuity<1.;
    if continuity>0. || has_return {
        let zenith=vec3(0.,1.,0.);
        let sky_energy=surface_irradiance(scene_sky,zenith,eval_sky_sh(zenith));
        if has_return {
            let code=exterior_sample(exterior_uv,16,17);
            let flux=code*code;
            // Relative solar flux vanishes off the two authored axes.
            // Warmth varies with the actual mix of rock seen by this texel.
            let fraction=saturate(flux.a/max(1.e-6,flux.x+flux.y+flux.z));
            let tint=mix(vec3(.94,1.,1.15),vec3(1.48,.91,.52),fraction);
            let hue=tint/dot(tint,vec3(.2126,.7152,.0722));
            let source=dot(flux.xy,p.survey_grid.zw)*solar*cloud_vis+flux.z*sky_energy;
            radiance+=albedo*(source*hue)*surface_ao*(1.-continuity);
        }
        let bounce=transfer.sun*solar*cloud_vis+transfer.sky*sky_energy;
        radiance+=continuity*albedo*bounce*ao;
    }
    if continuity>0. || sky_gloss {
        let material=TerrainPbr(albedo,lit_n,roughness,f0,ao,0.,micro_sh,0.);
        let key=specular_sun(solar,scene_sky.info.x>0.);
        let spec=terrain_pbr_specular(8u,material,-rd,sun,spec_vis*cloud_vis,
                                      ambient,near_fp,sky_access,key,normal_variance,vec4(0.));
        let sun_lit=albedo*(solar*direct*scatter*cloud_vis);
        let indirect=max(radiance-sun_lit,vec3(0.));
        radiance-=(indirect*spec.reflected.x+sun_lit*spec.reflected.y)*select(1.,continuity,verge);
        radiance+=select(continuity,1.,sky_gloss)*spec.radiance;
    }
    return radiance;
}

struct TerrainOut {
    @location(0) color:vec4<f32>,
    @location(1) film:u32,
}

// A sub-texel cavity sees an opening a and a diffuse wall over (1-a).
// With local reflectance rho the returning fraction at each bounce is
// (1-a)*rho. Sum the geometric series for the unresolved material only.
// Keep the survey's terrain exchange and moving contact shadows separate.
fn pore_access(ao:f32, albedo:vec3<f32>)->vec3<f32> {
    let a=saturate(ao);
    let reflectance=clamp(albedo,vec3(0.),vec3(.85));
    return vec3(a)/(vec3(1.)-(1.-a)*reflectance);
}

// Tokuyoshi & Kaplanyan (JCGT 2021), isotropic projected NDF.
fn geometric_kernel(n:vec3<f32>,sid:u32)->f32 {
    // All four lanes evaluate before any discard. Do not mix the normal
    // across material, sky, or inner/outer terrain boundaries.
    let current=vec4(n,f32(sid&47u));
    let dx=dpdxFine(current);
    let dy=dpdyFine(current);
    let spread=select(0.,dot(dx.xyz,dx.xyz),dx.w==0.)
             +select(0.,dot(dy.xyz,dy.xyz),dy.w==0.);
    return min(.18,.15915494*spread);
}

@fragment fn terrain_fragment(input:In)->TerrainOut {
    let px=vec2<i32>(input.position.xy);
    let d=textureLoad(depth,px,0);
    let normal=textureLoad(normals,px,0).xyz*2.0-vec3(1.0);
    let sid_raw=textureLoad(surface_id,px,0).x;
    let normal_variance=geometric_kernel(normal,sid_raw);
    if d<=0.0 {discard;}
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let opaque=p.world_from_clip*vec4(ndc,d,1.0);
    let pos=opaque.xyz/opaque.w;
    let m=sid_raw&15u;
    if m==0u || m==15u {discard;}
    let metric_mode=u32(p.look.y);
    if metric_mode==1u || metric_mode==2u || metric_mode==6u || metric_mode==7u || metric_mode==8u {
        // Preserve orientation so equally-valued faces remain legible.
        let metric_shade=0.55+0.45*max(0.0,dot(normal,safe_direction(p.sun.xyz)));
        return TerrainOut(vec4(thermal_metric(vec3<i32>(floor(pos-normal*0.08)),metric_mode,m)*metric_shade,1.0),0u);
    }
    if metric_mode==3u || metric_mode==4u || metric_mode==5u || metric_mode==9u || metric_mode==10u {
        let metric_shade=0.55+0.45*max(0.0,dot(normal,safe_direction(p.sun.xyz)));
        return TerrainOut(vec4(terrain_property(m,metric_mode)*metric_shade,1.0),0u);
    }
    let sun=safe_direction(p.sun.xyz);
    // The cut exposes an artificial interior face. Illuminate that face for
    // inspection without adding lights or changing the rest of the scene.
    let section_face=dot(p.section.xyz,p.section.xyz)>0.5 &&
        abs(dot(pos,p.section.xyz)+p.section.w)<0.04 && dot(normal,-p.section.xyz)>0.98;
    let full_dims=vec2<i32>(textureDimensions(depth));
    let vertical_scale=length(vec3(p.clip_from_world[0].y,p.clip_from_world[1].y,p.clip_from_world[2].y));
    let min_footprint=2.0/max(vertical_scale*f32(full_dims.y),1e-4);
    let op_dy=p.world_from_clip*vec4(ndc+vec2(0.0,2.0/max(f32(full_dims.y),1.0)),d,1.0);
    let gi_footprint=max(min_footprint,length(op_dy.xyz/op_dy.w-pos));
    // Project the pixel onto the face at grazing incidence (pilot camera).
    let ray_origin=near.xyz/near.w;
    let v=safe_direction(ray_origin-pos);
    let is_exterior=(sid_raw&32u)!=0u;
    var survey=vec4(0.5,0.5,0.0,0.0);
    var use_survey=0.0;
    var ejecta=0.0;
    var shade_geo=normal;
    var cut_light=0.;
    var burial=0.;
    var rim_light=0.;
    if !is_exterior && p.survey_grid.x>0.0 && metric_mode==0u && natural_ground(m) && !section_face {
        survey=survey_at(pos.xz,0);
        let xz=survey.xy*2.0-vec2(1.0);
        let up=safe_direction(vec3(xz.x,sqrt(max(0.001,1.0-dot(xz,xz))),xz.y));
        let height=dot(survey.zw,vec2(255.0,65280.0));
        let tolerance=1.6+6.0*(1.0-up.y);
        var cut=excavation_weight(pos);
        if p.world_quality.x>.5 && p.distant.w>1.5 && p.distant_bounds.y>255. && !local_contains(pos) {
            let interval=distant_excavation(pos);
            cut=interval.x;
            burial=interval.y;
        }
        let deposit=range_ejecta(pos,cut,height-pos.y);
        burial=max(burial,deposit.z);
        ejecta=deposit.x;
        use_survey=(1.0-smoothstep(tolerance,tolerance+3.0,abs(pos.y-height)))*(1.0-cut);
        // Retain genuine caves, subterranean cuts and freshly displaced soil.
        if normal.y< -0.5 {use_survey=0.0;}
        let steep=smoothstep(0.06,0.56,1.0-up.y);
        // A survey cell spans 1.6 m. Do not bend the measured normal of
        // a sharply folded face all the way towards the adjacent plateau.
        let bend=select(0.0,smoothstep(0.095,0.51,1.0-dot(up,normal)),(sid_raw&16u)!=0u);
        let hinge=smoothstep(.15,.55,1.-normal.y)*select(0.,1.,
            (sid_raw&16u)!=0u && (p.world_quality.z>1.5 || standard_rock(m)));
        let batter=survey_at(pos.xz,5).y*smoothstep(3.,16.,pos.y-(p.terrain_wrap.w-1.0));
        let smooth_w=mix(0.91,0.77,steep)*(1.0-0.59*bend)*(1.-max(.52*hinge,.61*batter));
        shade_geo=safe_direction(mix(normal,up,use_survey*smooth_w));
        // The edit history and the density stencil are independent of a
        // map's optional high-resolution cliff and forest texture layers.
        if p.world_quality.x>.5 && (deposit.y>0. || (local_contains(pos) && height-pos.y>3.+tolerance)) {
            // The local edit mask also covers the lip. A negative residual
            // against the pre-battle survey still identifies a deep cut
            // after loading a save, when the local mask starts afresh.
            let scar=max(deposit.y,smoothstep(3.+tolerance,8.+tolerance,height-pos.y)*smoothstep(.55,.9,up.y));
            cut_light=scar;
        }
        // A 3 x 3 height patch reverts to the density stencil at the
        // lower/upper face of a streaming volume. On steep rock this
        // produces a light/dark stripe at every newly exposed cell.
        // Keep the true hit and recover only the shading tangent.
        if p.world_quality.z>1.5 && p.distant.w>.5 && p.distant_bounds.y>255.
            && cut_light<=.01 && use_survey>.01
            && !overview_only() && all(pos.xz>=p.terrain_origin.xz)
            && all(pos.xz<p.terrain_origin.xz+p.terrain.xz) {
            // Both the local and the 40 cm hit can be selected in the
            // handoff. Fit the same receiving plane on BOTH sides of
            // each height limit, even one millimetre below the window.
            let from_floor=pos.y-p.terrain_origin.y;
            let clip=min(abs(from_floor),abs(p.terrain.y-from_floor));
            let weight=use_survey*(1.-smoothstep(10.,28.,clip))*smoothstep(.06,.32,1.-up.y);
            if weight>.005 {
                let local=raw_scarp(pos);
                var face=safe_direction(mix(up,local.xyz,.70));
                var confidence=local.w;
                if local.w<.999 {
                    let coarse=surveyed_rock(pos);
                    let slope=safe_direction(mix(up,coarse.xyz,.73*coarse.w));
                    face=safe_direction(mix(slope,face,local.w));
                    confidence=max(confidence,coarse.w);
                }
                rim_light=weight*confidence;
                shade_geo=safe_direction(mix(shade_geo,face,rim_light*.982));
            }
        }
    } else if !is_exterior && metric_mode==0u && !section_face && natural_ground(m) && p.world_quality.x>.5 {
        // A map without survey textures can still have live cut intervals.
        if local_contains(pos) {
            ejecta=excavation_weight(pos);
            if ejecta>.01 {burial=range_ejecta(pos,ejecta,0.).z;}
        } else if p.distant.w>1.5 && p.distant_bounds.y>255. {
            let interval=distant_excavation(pos);
            ejecta=interval.x;
            burial=interval.y;
        }
        if ejecta>.01 {
            cut_light=ejecta;
        }
    }
    if cut_light>.0 {
        let scar=cut_light;
        shade_geo=cut_receiver(pos,shade_geo,scar);
    }
    // Exterior plane gradients use the raw prepass normal. Only the
    // material normal and its footprint use the normalized direction.
    let derivs=world_plane_derivs(near,opaque,pos,shade_geo,full_dims,gi_footprint);
    if is_exterior {shade_geo=safe_direction(normal);}
    let footprint=gi_footprint/max(0.18,abs(dot(shade_geo,v)));

    var sky_vis=vec3(1.0);
    var gi_bounce_raw=vec3(0.0);
    var gi_sun_vis= -1.0;
    var path_weight=0.;
    var terrain_reflection=vec4(0.);
    var terrain_visibility=1.0;
    var bounce_sky=vec3(0.);
    var bounce_sun=vec3(0.);
    var sky_shift=vec3(0.);
    let exchanged=use_survey>0.0 && textureNumLayers(range_ground_tex)>=11u;
    if !is_exterior && metric_mode==0u && !section_face {
        let gi=sample_voxel_gi(px,full_dims,pos,normal,sun,m,gi_footprint);
        sky_vis=gi.sky_filter;
        gi_bounce_raw=gi.bounce;
        gi_sun_vis=gi.sun_vis;
        path_weight=gi.path_weight;
        terrain_reflection=gi.reflection;
    }
    // The achromatic horizon limits irradiance, not the hue of nearby
    // transmittance that drives the understorey material.
    let canopy_transmission=sky_vis;
    var ground_plant=vec4(0.);
    if use_survey>0.0 {
        let direct=survey_at(pos.xz,3);
        ground_plant=survey_at(pos.xz,2);
        let openness=ground_plant.w;
        var stable_sky=vec3(0.27+0.73*openness);
        if exchanged {
            // Diffuse response to unit light, stored as sqrt(linear).
            // Keep the receiver's fine normal. Bend only its sky lobe.
            let transfer=survey_light(pos.xz,survey.xy);
            bounce_sky=transfer.sky;
            bounce_sun=transfer.sun;
            sky_shift=transfer.shift;
            stable_sky=vec3(transfer.openness);
        }
        sky_vis=mix(sky_vis,min(sky_vis,stable_sky),use_survey*select(.80,1.,exchanged));
        // Retain the dynamic answer when the current sun has no matching
        // bake (for instance after changing its azimuth or overcast lighting).
        let gain=dot(p.survey_grid.zw,vec2(1.0));
        if gain>0.0 {
            let horizon=dot(direct.xy,p.survey_grid.zw)/gain;
            terrain_visibility=mix(1.0,horizon,gain*use_survey);
        }
    }
    // Pine canopy transmittance leaves a green-tinted shaded signature in sky_vis;
    // use it to transition forest ground cleanly to pine needles & dark humus (layer 2).
    var canopy_w=clamp(
        smoothstep(0.04,0.22,canopy_transmission.g-canopy_transmission.r)
            *(1.0-smoothstep(0.55,0.92,canopy_transmission.r)),
        0.0,
        1.0,
    );

    var body_contact=BodyContact(1.,0.,0.,0.);
    var shade_m=m;
    var residue=0.;
    var pbr:TerrainPbr;
    if !is_exterior && section_face {
        pbr=TerrainPbr(surface_colour(m,pos,normal,footprint),normal,0.78,0.04,1.0,0.0,1.0,0.);
    } else {
        var apron:ExteriorRegion;
        var submerged=false;
        var immersion=0.;
        var wet=0.;
        var stamps=GroundStampSample(vec2(0.),1.,0.,0.,0.,vec2(0.));
        if is_exterior {
            // Only the natural substrate joins the two regions. Neither
            // local GI nor water and ground edits extend into the horizon.
            apron=exterior_region(pos,shade_geo);
            shade_m=select(8u,7u,apron.verge);
            canopy_w=.32*apron.environment.r;
        } else {
            if metric_mode==0u && normal.y>0.5 {
                if p.terrain_pbr.x<0.5 || p.world_quality.x<0.5 {
                    shade_m=biome_material(m,pos,footprint);
                }
            }
            let interface_depth=water_front(px);
            submerged=interface_depth>d;
            immersion=select(0.,1.,submerged);
            if submerged && p.survey_grid.x>0. && natural_ground(shade_m) {
                let surface=p.world_from_clip*vec4(ndc,interface_depth,1.);
                immersion=smoothstep(0.2,2.1,surface.y/surface.w-pos.y);
            }
            wet=select(sample_water_wetness(pos,shade_m),0.0,immersion>=1.);
            stamps=sample_ground_stamps(pos,normal,footprint,derivs.dpos_dx.xz,derivs.dpos_dy.xz);
            if submerged {
                stamps=GroundStampSample(vec2(0.0),1.0,0.0,0.0,0.0,vec2(0.0));
            }
            if natural_ground(m) && !submerged {
                var scar=ejecta;
                if metric_mode!=0u {scar=excavation_weight(pos);}
                stamps.blast_fracture=max(stamps.blast_fracture,scar);
                stamps.albedo_mul*=1.0-0.11*scar;
                stamps.roughness_delta+=0.12*scar;
            }
            // A pressure wave can cross intact ground or a wall. It can only
            // leave glowing grains in a deposit, on dry ground.
            residue=max(stamps.blast_fracture,stamps.scorch_matte)*(1.-max(wet,immersion));
        }
        if !is_exterior || apron.join>.001 {
            pbr=evaluate_terrain_pbr(shade_m,pos,shade_geo,footprint,stamps,immersion,wet,derivs,canopy_w,v);
            if standard_rock(m) && (sid_raw&32u)==0u && use_survey>.001 && !submerged
                && textureNumLayers(terrain_albedo_h)>=18u {
                let work=max(max(stamps.contact.x,stamps.contact.y),max(stamps.scorch_matte,stamps.blast_fracture));
                let support=use_survey*(1.-smoothstep(.015,.29,work))*(1.-smoothstep(.14,.76,wet));
                if support>.001 {
                    pbr=outcrop_host(pbr,pos,shade_geo,derivs,support,footprint);
                }
            }
        }
        if !is_exterior && burial>.01 && cut_light>.01 && !submerged && p.terrain_pbr.x>.5 && normal.y> -.25 {
            let cover=cut_light*smoothstep(.2,2.8,burial);
            pbr=cut_finish(pbr,m,pos,shade_geo,derivs,footprint,burial,cover,wet);
        }
        // One common finishing pass, after cut rejection and before the
        // exterior lighting return. No second evaluation, stamp or GI ray.
        let fringe=is_exterior && apron.verge && apron.join>.001 && textureNumLayers(range_ground_tex)==14u;
        let receiver=select(m,shade_m,fringe);
        let supported=select(use_survey,1.,fringe);
        if p.world_quality.z==1. && p.terrain_pbr.x>.5 && supported>.001
            && (receiver==1u || receiver==7u) && !submerged && normal.y>.54 {
            let work=max(max(stamps.contact.x,stamps.contact.y),max(stamps.scorch_matte,stamps.blast_fracture));
            let support=supported*smoothstep(.54,.87,normal.y)
                *(1.-smoothstep(.015,.32,work))*(1.-smoothstep(.10,.72,wet));
            if support>.001 {
                let site=select(pos.xz,apron.probe,fringe);
                let plant=select(ground_plant,apron.habitat,fringe);
                pbr=grass_floor(pbr,receiver,pos.xz,plant,support,footprint,derivs,site,apron.environment,apron.away);
            }
        }
        if (sid_raw&32u)!=0u {
            let raw=exterior_surface(pos,shade_geo,-v,sun,px,gi_footprint,derivs,normal_variance,apron,pbr);
            let w=vec3(p.clip_from_world[0].w,p.clip_from_world[1].w,p.clip_from_world[2].w);
            let plan=dot(w,w)<.25;
            var outside=physical_aerial_haze(raw,pos,ray_origin,sun,p.sun.w,p.sky,vertical_scale,plan);
            if plan {
                // Mark the navigable edge with a thin line and a tick every 50 m.
                // Ease into cooler colours over the apron.
                let ends=vec2(1.)/p.survey_grid.xy;
                let gap=abs(pos.xz-clamp(pos.xz,vec2(0.),ends));
                let away=length(gap);
                let broad=smoothstep(.8,8.5,min_footprint);
                let width=mix(.72,1.31,broad)*max(.78,min_footprint);
                let edge=1.-smoothstep(.42,1.6,away/width);
                let along=select(pos.x,pos.z,gap.x>gap.y);
                let stride=abs(fract(along*.002+.5)-.5)*500.;
                let tick=(1.-smoothstep(.46,1.81,stride/width))*
                    (1.-smoothstep(2.4,4.6,away/width));
                let clear=smoothstep(15.,mix(1310.,2730.,broad),away);
                let grey=dot(outside,vec3(.2126,.7152,.0722));
                let cool=mix(outside,vec3(grey),.17)*vec3(.79,.845,.92);
                // Keep a precise local placement guide. At strategic altitude the
                // line would outline the entire battlefield. Retain only isolated
                // 100 m ticks, fading the intermediate marks in world space.
                let span_dm=min_footprint*f32(full_dims.y);
                let overview=smoothstep(.22,.72,span_dm*max(p.survey_grid.x,p.survey_grid.y));
                let major=1.-smoothstep(.10,.34,abs(fract(along*.001+.5)-.5));
                let guide=edge*(1.-overview);
                let mark=tick*mix(1.,.56*major,overview);
                let ink=max(guide,mark)*(.4+.46*broad);
                outside=mix(outside,cool,clear*(1.-.48*overview))+vec3(.032,.184,.284)*ink;
            }
            return TerrainOut(vec4(outside,1.),0u);
        }
        if metric_mode==0u && p.world_quality.z>1.5 && p.terrain_pbr.y>.01 {
            body_contact=body_visibility(pos,normal,footprint);
            if body_contact.pressure>.001 && !submerged && (m==2u || m==1u || m==7u || m==8u) {
                pbr=settled_grade(pbr,pos,derivs,footprint,body_contact.pressure,m==2u,stamps,wet);
            } else if body_contact.shoulder>.001 && !submerged && natural_ground(m) {
                pbr=foundation_finish(pbr,pos,derivs,footprint,body_contact,stamps,wet);
            }
        }
        // A distant span retains only its body and cap. The turf immediately
        // under a shoulder stone can be absent, so use visible coverage. Three
        // or more turf neighbours distinguish tiny flecks from a long ridge.
        if m==6u && gi_footprint>0.65 && p.world_quality.x>0.5 && p.survey_grid.x<=0.0 && !submerged {
            let lo=max(px-vec2(2),vec2(0));
            let hi=min(px+vec2(2),full_dims-vec2(1));
            let neighbours=vec4(
                surface_material(vec2(lo.x,px.y)),surface_material(vec2(hi.x,px.y)),
                surface_material(vec2(px.x,lo.y)),surface_material(vec2(px.x,hi.y)),
            );
            let coverage=dot(select(vec4(0.0),vec4(0.25),neighbours==vec4(7u)),vec4(1.0));
            let blend=0.68*smoothstep(0.50,1.0,coverage)*smoothstep(0.65,3.8,gi_footprint);
            let turf=mix(vec3(0.095,0.142,0.063),vec3(0.067,0.074,0.038),canopy_w);
            pbr.albedo=mix(pbr.albedo,turf*stamps.albedo_mul,blend);
            pbr.normal=safe_direction(mix(pbr.normal,vec3(0.0,1.0,0.0),blend));
            pbr.roughness=mix(pbr.roughness,0.84,blend);
        }
    }
    if p.light_meter.w>0.0 && all(abs(pos.xz-p.light_meter.xz)<vec2(p.light_meter.w))
        && abs(pos.y-p.light_meter.y)<.45 && normal.y>.98 {
        let u=abs(pos.x-p.light_meter.x)/p.light_meter.w;
        let grey=select(select(.06,.18,u>=1./3.),.54,u>=2./3.);
        pbr=TerrainPbr(vec3(grey),vec3(0.,1.,0.),.90,0.,1.,0.,1.,0.);
    }
    let c=pbr.albedo;
    let shade_n=pbr.normal;
    let smooth_hit=(sid_raw&16u)!=0u;
    let surface_offset=select(select(0.12,0.45,m>=9u && m<=10u),clamp(0.035+0.02*footprint,0.035,0.12),smooth_hit);
    let geom_facing=dot(shade_geo,sun);
    let micro_facing=max(0.0,dot(shade_n,sun));
    var contact_vis=1.0;
    var contact_ambient=1.0;
    var crevice_occ=0.0;
    // Omni Contact-AO Grounding: evaluate contact_ambient even on shaded sides
    // (geom_facing <= -0.05) so buildings and tank tracks anchor into the earth.
    if !section_face && metric_mode==0u && p.world_quality.z>0.5 && p.terrain_pbr.y>0.01 {
        // Contact rays have finite length in screen space. A foreshortened
        // receiver can still resolve the ray across a chassis, even if a
        // full ground texel is too wide for a terrain self-shadow test.
        let ray_scale=length(cross(sun,v));
        let ray_pitch=gi_footprint/max(.18,ray_scale);
        // Preserve the resolved close-up trace. For wider footprints
        // open the mesh path as the original ground test fades out.
        let recover=select(0.,smoothstep(1.6,2.2,footprint),p.world_quality.z>1.5 && p.survey_grid.x>0.);
        let mesh_pitch=mix(footprint,min(footprint,ray_pitch),recover);
        let contact=screen_contact_shadow(px,full_dims,pos,shade_geo,v,sun,geom_facing,mesh_pitch,footprint);
        contact_vis=contact.x;
        contact_ambient=contact.y;
        crevice_occ=contact.z;
        contact_ambient=min(contact_ambient,body_contact.sky);
    }
    var visibility=0.0;
    // Consume bilateral-upsampled half-res contact-hardening soft sun penumbra when
    // valid, falling back to exact full-res trace_ground_sun on bilateral misses,
    // F3 voxel mode, or when GI is unavailable.
    if !section_face && geom_facing>-0.08 && micro_facing>0.0 {
        var sun_vis=gi_sun_vis;
        if sun_vis<0.0 || p.world_quality.x<0.5 {
            sun_vis=select(0.0,1.0,trace_ground_sun_hier(pos+normal*surface_offset,sun,240.0).material==0u);
        }
        // The half-resolution GI pass may reject a back-facing cell
        // before it casts any ray. Recheck a disputed cut from its
        // fitted normal, using the same horizon and a real occlusion ray.
        if gi_sun_vis>=0. && geom_facing>.08 {
            var soften=cut_light;
            if soften<=.01 && use_survey>.01 && p.world_quality.z>1.5 && gi_footprint<.60
                && sun_transition(px,full_dims,sun_vis) {
                soften=use_survey*(1.-smoothstep(.20,.60,gi_footprint));
            }
            if soften>.01 {
                let disk=cut_penumbra(px,full_dims,pos,shade_geo,sun,m,gi_footprint,sun_vis);
                sun_vis=mix(sun_vis,disk,soften);
            }
        }
        // The streaming rim above is only fitted for cut_light<=.01.
        // Reuse one traversal for these mutually exclusive correction rays.
        if (cut_light>.01 || rim_light>.02) && sun_vis<.99 && geom_facing>.08 {
            let cut_face=cut_light>.01;
            let disagree=smoothstep(.015,.38,geom_facing-dot(normal,sun));
            if !cut_face || disagree>0. {
                let bias=select(.73,.55+.34*min(gi_footprint,3.),cut_face);
                let hit=trace_ground_sun_hier(pos+shade_geo*bias,sun,240.);
                if cut_face {
                    if hit.material==0u {sun_vis=max(sun_vis,disagree*cut_light);}
                } else if hit.material==0u {
                    sun_vis=max(sun_vis,rim_light);
                }
            }
        }
        if sun_vis>0.001 {
            // The path already tested triangle blockers. The cascade
            // also sees cutouts and distant casters, so retain its minimum
            // without multiplying two estimates of the same penumbra.
            let mesh_vis=mesh_sun_visibility_soft(pos,normal,vec2<f32>(px),crevice_occ);
            let ground_vis=min(sun_vis,terrain_visibility);
            visibility=mix(ground_vis*mesh_vis,min(ground_vis,mesh_vis),path_weight)*smoothstep(-0.08,0.08,geom_facing);
        }
    }
    let cloud_vis=cloud_light(pos);
    visibility*=contact_vis*cloud_vis*pbr.micro_shadow;
    let diffuse=micro_facing*select(mix(0.025*pbr.ao,1.0,visibility),visibility,p.world_quality.z>0.5);
    var ambient:vec3<f32>;
    var access=vec3(pbr.ao);
    if exchanged && p.world_quality.z>1.5 {
        access=mix(access,pore_access(pbr.ao,c),use_survey*(1.-pbr.film));
    }
    if p.world_quality.z>0.5 && p.sky_sh[6].w>0.5 {
        let sky_n=safe_direction(shade_n+sky_shift*use_survey*.85);
        ambient=surface_irradiance(scene_sky,sky_n,eval_sky_sh(sky_n))*access*contact_ambient;
    } else {
        ambient=select(vec3(0.26,0.34,0.44),p.sky.rgb,p.world_quality.z>0.5)*(0.4+0.6*max(0.0,shade_n.y))*access*contact_ambient;
    }
    ambient*=sky_vis;
    if p.world_quality.z>1.5 && metric_mode==0u && scene_sky.info.w<=0.0 {
        // Diffuse return from the opposite bank in narrow, shaded cuts.
        let wall=1.0-saturate(shade_n.y);
        ambient+=mix(vec3(0.019,0.021,0.032),vec3(0.151,0.112,0.093),wall)
            *(0.38+0.62*pbr.ao)*contact_ambient;
    }
    let solar=surface_sun(scene_sky,pos,sun);
    if exchanged {
        // The dynamic GI probes also see near terrain. Do not add a
        // second copy of this energy. Keep their response to hot slag.
        let zenith=vec3(0.,1.,0.);
        let sky_energy=surface_irradiance(scene_sky,zenith,eval_sky_sh(zenith));
        let diffuse_return=bounce_sun*solar*cloud_vis+bounce_sky*sky_energy;
        let coupled=diffuse_return*contact_ambient;
        // At high confidence the sampled return supersedes the static
        // diffuse floor. This allows blocked receivers to remain dark.
        let survey_floor=use_survey*(1.-path_weight);
        gi_bounce_raw=mix(gi_bounce_raw,max(gi_bounce_raw,coupled),survey_floor);
    }
    let gi_bounce=gi_bounce_raw*access;
    let sky_occ=dot(sky_vis,vec3(1.0/3.0))*contact_ambient;
    let shared_light=p.world_quality.z>0.5 && scene_sky.info.x>0.;
    let scatter=select(1.0,diffuse_scatter(shade_n,v,sun,pbr.roughness),shared_light);
    var lit=c*(ambient+gi_bounce+solar*(diffuse*scatter));
    var film_gain=0.;
    if !section_face {
        let spec=terrain_pbr_specular(shade_m,pbr,v,sun,visibility,ambient,footprint,sky_occ,specular_sun(solar,shared_light),normal_variance,terrain_reflection);
        lit+=spec.radiance-c*((ambient+gi_bounce)*spec.reflected.x
            +solar*(diffuse*scatter*spec.reflected.y));
        film_gain=spec.film_gain;
        let bounce_tint=select(vec3(0.06,0.042,0.025),vec3(0.012,0.008,0.0045)*sky_vis,p.world_quality.z>0.5);
        lit+=c*bounce_tint*(1.0-saturate(shade_n.y))*access*contact_ambient;
        if metric_mode==0u && shade_m==13u {
            let crack=pbr.crevice;
            lit+=slag_cooling_glow(crack)*(pow(crack,2.2)*0.62)*p.look.x;
        }
        if metric_mode==0u && shade_m==11u {
            let crystal_core=pbr.crevice;
            lit+=vec3(0.055,0.54,0.36)*(crystal_core*crystal_core*0.62)*p.look.x;
        }
    }
    if metric_mode==0u && !section_face && p.world_quality.z<0.5 && shade_m==6u {
        // Cool indirect fill on shadowed cliff faces. Use the existing sky
        // visibility so subterranean cuts still recede.
        let sky=clamp(ambient.b*5.0,0.0,1.0);
        lit+=c*vec3(0.151,0.164,0.18)*sky*(1.0-diffuse);
    }
    if section_face {lit=max(lit,c*0.72);}
    if water_front(px)>d {return TerrainOut(vec4(lit,1.0),0u);}
    let tiles_x=(u32(full_dims.x)+15u)>>4u;
    let tile_idx=(u32(px.x)>>4u)+tiles_x*(u32(px.y)>>4u);
    var tile_word=vec4(0x00ffffffu,0u,0u,255u);
    if !section_face && (p.pressure[0].w!=0.0 || p.energy_count.x>0.0) && tile_idx<arrayLength(&tile_lights) {
        tile_word=tile_lights[tile_idx];
    }
    // Place pressure and cooling embers directly on reconstructed dry ground.
    // No horizontal geometry can bridge a crater, cliff, or open water.
    if !section_face && normal.y>0.28 && metric_mode==0u && p.pressure[0].w!=0.0 {
        var active_fronts=tile_word.w&255u;
        while active_fronts!=0u {
            let i=firstTrailingBit(active_fronts);
            active_fronts&=active_fronts-1u;
            let front=p.pressure[i];
            if front.w==0.0 {break;}
            let delta=pos-front.xyz;
            if front.w<0.0 {
                // Dry, supported grav-drive. Bend the ground shading in a
                // rotating annulus. Never move depth, geometry or HUD pixels.
                if abs(delta.y)>2.0 || dot(delta.xz,delta.xz)>1.45*front.w*front.w {continue;}
                let uv=delta.xz/(-front.w);
                let radius=length(uv);
                let spin=vec2(-uv.y,uv.x);
                let phase=p.world_quality.y*3.1+radius*5.0;
                let curl=dot(spin,vec2(cos(phase),sin(phase)));
                let env=smoothstep(0.30,0.82,radius)*(1.0-smoothstep(0.84,1.20,radius));
                let grain=noise2_grad(pos.xz*0.45+spin*curl).x;
                lit=lit*(1.0+env*(grain-0.5)*0.27)+vec3(0.018,0.052,0.082)*env*(0.6+curl*curl);
                continue;
            }
            if abs(delta.y)>front.w*0.72 || dot(delta.xz,delta.xz)>3.4*front.w*front.w {continue;}
            let age=p.pressure_age[i/4u][i&3u];
            // World-space multi-scale noise breakup prevents simultaneous impacts
            // from reading as identical geometric circles.
            let ring_n0=noise2_grad(pos.xz*0.09+front.xz*0.031).x;
            let ring_n1=noise2_grad(pos.xz*0.27-front.xz*0.047).x;
            let r_warp=((ring_n0-0.5)*0.72+(ring_n1-0.5)*0.28)*min(4.8,front.w*0.22);
            let r=max(0.0,length(delta.xz)+r_warp);
            let edge=1.65*front.w*(1.0-exp(-4.5*age));
            let x=(r-edge)/max(0.8,edge*0.09);
            if age<0.75 && abs(x)<2.7 {
                let breakup=smoothstep(0.16,0.82,ring_n0*0.62+ring_n1*0.38);
                let crest=exp(-x*x*1.6)*smoothstep(0.015,0.06,age)*(1.0-smoothstep(0.12,0.75,age))*breakup;
                let motes=0.25+0.75*noise(pos*.47+vec3(ring_n0));
                let dust=mix(c*1.6,vec3(.39,.25,.13),.64);
                lit+=dust*crest*motes*(.5+.5*sky_occ);
            }
            if age>.14 && age<2.6 && r<front.w && residue>.05 {
                let scatter=noise(pos*.36);
                let grain=noise(pos*1.37+vec3(2.4*scatter));
                let coal=smoothstep(.64,.87,grain)*smoothstep(.41,.78,scatter);
                let inside=1.-smoothstep(.47,1.,r/front.w);
                let fade=smoothstep(.14,.28,age)*exp(-1.85*age)*(1.-smoothstep(1.7,2.6,age));
                let sparks=mix(vec3(.74,.033,.004),vec3(2.65,.53,.06),coal);
                lit+=sparks*(coal*inside*fade*residue)*(1.-smoothstep(.32,.83,footprint));
            }
        }
    }
    let ground_albedo=clamp(c*3.6,vec3(0.12),vec3(1.0));
    if !section_face && p.weapon.x>0.5 && (p.energy.w>0.0 || p.beam.w>0.0) {
        let centre=select(p.beam.xyz,p.energy.xyz,p.energy.w>0.0);
        let delta=centre-pos;
        let strength=select(p.beam.w*p.beam.w,1.0,p.energy.w>0.0);
        let visible=length(delta)<=0.25 || trace_shadow_voxel_hier(pos+normal*surface_offset,safe_direction(delta),max(0.0,length(delta)-3.0),true);
        lit+=ground_albedo*vec3(0.65,1.0,1.9)*strength*125.0/(60.0+dot(delta,delta))
            *max(0.06,dot(shade_n,safe_direction(delta)))*select(0.04,1.0,visible);
    }
    if !section_face && p.energy_count.x>0.0 {
        let surf_mask=tile_word.x;
        if surf_mask!=0u {
            lit+=battle_energy_light(surf_mask,pos,shade_n,ground_albedo,v,false,surface_offset);
        }
    }
    let proj_w=vec3(p.clip_from_world[0].w,p.clip_from_world[1].w,p.clip_from_world[2].w);
    let is_ortho=dot(proj_w,proj_w)<0.25;
    let air=aerial_haze_factors(pos,ray_origin,sun,p.sun.w,p.sky,vertical_scale,is_ortho);
    let out_rgb=lit*air.transmittance+air.inscatter;
    // The full fallback is already present in HDR if water is disabled,
    // a view has no active water, or its pipeline is still warming up.
    let enabled=textureNumLayers(range_ground_tex)>=16u && metric_mode==0u;
    // Encode a fraction of the incoming pixel luminance. The later
    // contact pass attenuates the surface and its reflection together.
    let luminance=max(dot(out_rgb,vec3(.2126,.7152,.0722)),1e-6);
    let gain=select(0.,film_gain*air.transmittance/luminance,enabled);
    let film=u32(round(255.*sqrt(saturate(gain))));
    return TerrainOut(vec4(out_rgb,1.0),film);
}
struct SurfaceCheck {
    px:vec2<i32>, dims:vec2<i32>, pos:vec3<f32>, normal:vec3<f32>, mesh:bool,
    plane_tol:f32, dsq_tol:f32,
};
fn surface_quality(hp:vec2<i32>,check:SurfaceCheck)->f32 {
    let fp=min(hp*2,check.dims-vec2(1));
    if all(fp==check.px) {return 1.0;}
    let d=textureLoad(depth,fp,0);
    if d<=0.0 {return 0.0;}
    let n=textureLoad(normals,fp,0).xyz*2.0-vec3(1.0);
    let ndot=dot(n,check.normal);
    if ndot<=0.90 {return 0.0;}
    let uv=(vec2<f32>(fp)+vec2(0.5))/vec2<f32>(check.dims);
    let op=p.world_from_clip*vec4(uv.x*2.0-1.0,1.0-uv.y*2.0,d,1.0);
    let pos=op.xyz/op.w;
    let delta=pos-check.pos;
    let err=abs(dot(delta,check.normal));
    if err>check.plane_tol || dot(delta,delta)>check.dsq_tol {return 0.0;}
    let m=surface_material(fp);
    if (m==0u || m==15u)!=check.mesh {return 0.0;}
    return (ndot*ndot)*(1.0-0.5*err/check.plane_tol);
}

fn plume_depth_weight(z_c:f32,z_i:f32,depth_scale:f32)->f32 {
    if (z_c<=0.0)!=(z_i<=0.0) {return 0.0;}
    if z_c<=0.0 {return 1.0;}
    return exp(-abs(z_i-z_c)*depth_scale);
}

// Fast depth- and transmittance-aware 5-tap cross bilateral denoise of `plume_half_tex`
// (center + 4 half-res neighbors): eliminates half-res IGN stipple into creamy billowing
// pyroclastic plumes while preventing smoke halos across sharp tank/building silhouettes.
fn sample_plume_bilateral(
    ri:i32,
    hp_c:vec2<i32>,
    hp_odd:vec2<f32>,
    half_dims:vec2<i32>,
    wz_cross:vec4<f32>,
)->vec4<f32> {
    let c=textureLoad(plume_half_tex,hp_c,ri,0);
    let max_hp=half_dims-vec2(1);
    let hp_xm=max(hp_c-vec2(1,0),vec2(0));
    let hp_xp=min(hp_c+vec2(1,0),max_hp);
    let hp_ym=max(hp_c-vec2(0,1),vec2(0));
    let hp_yp=min(hp_c+vec2(0,1),max_hp);
    // Fast early-out when empty/transparent so empty AABB corners skip neighbor taps.
    if c.w>0.999 && dot(c.rgb,c.rgb)<=1e-8 {
        if all(hp_odd==vec2(0.0)) {return c;}
        let hp_f=vec2(select(hp_c.x,hp_xp.x,hp_odd.x>0.0),select(hp_c.y,hp_yp.y,hp_odd.y>0.0));
        let f_tap=textureLoad(plume_half_tex,hp_f,ri,0);
        if f_tap.w>0.999 && dot(f_tap.rgb,f_tap.rgb)<=1e-8 {return c;}
    }
    let s_xm=textureLoad(plume_half_tex,hp_xm,ri,0);
    let s_xp=textureLoad(plume_half_tex,hp_xp,ri,0);
    let s_ym=textureLoad(plume_half_tex,hp_ym,ri,0);
    let s_yp=textureLoad(plume_half_tex,hp_yp,ri,0);
    let ws_xm=select(0.55,0.25,hp_odd.x>0.0);
    let ws_xp=select(0.55,0.85,hp_odd.x>0.0);
    let ws_ym=select(0.55,0.25,hp_odd.y>0.0);
    let ws_yp=select(0.55,0.85,hp_odd.y>0.0);
    let w_xm=ws_xm*wz_cross.x*exp(-abs(s_xm.w-c.w)*6.5);
    let w_xp=ws_xp*wz_cross.y*exp(-abs(s_xp.w-c.w)*6.5);
    let w_ym=ws_ym*wz_cross.z*exp(-abs(s_ym.w-c.w)*6.5);
    let w_yp=ws_yp*wz_cross.w*exp(-abs(s_yp.w-c.w)*6.5);
    let w_sum=1.0+w_xm+w_xp+w_ym+w_yp;
    return (c+s_xm*w_xm+s_xp*w_xp+s_ym*w_ym+s_yp*w_yp)*(1.0/w_sum);
}

// Sparse holes in the bilateral upsample occur at mesh silhouettes (typically
// subpixel foliage). Walk the same live voxel field as the sky pass. Start
// with ~1.4 dm steps and increasingly coarse samples up to the 24 m cutoff.
// This is an approximation for unresolved mesh pixels only. Terrain keeps
// the two exact disk rays and its full-resolution relief fallback.
fn mesh_edge_sun(origin:vec3<f32>, sun:vec3<f32>)->f32 {
    let cols=vec2<u32>(max(p.distant.xy,vec2(0.0)));
    let mip6=distant_mip6_layout(cols);
    let use_mip=p.distant.w>=0.5 && mip6.valid;
    let max_cell=max(cols,vec2(1u))-vec2(1u);
    let edge_d=max(p.distant.z,1.0);
    for(var k=1u;k<=36u;k++) {
        let u=f32(k)*(1.0/36.0);
        let q=vec3<i32>(floor(origin+sun*(u*(46.0+194.0*u))));
        let qf=vec3<f32>(q);
        let is_local=local_contains(qf);
        if !is_local && use_mip {
            if any(q<vec3(0)) || any(qf>=p.distant_bounds.xyz) {continue;}
            let cell=min(vec2<u32>(vec2<f32>(q.xz)/edge_d),max_cell);
            if q.y>=i32(distant_mip6_word(mip6,2u,cell)>>16u) {continue;}
        }
        let m=sample_coarse_voxel(q);
        if m==0u || m==15u {continue;}
        if is_local {
            if visible_material(q,m)==0u {continue;}
        }
        return 0.0;
    }
    return 1.0;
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

// The depth prepass can see a finite backdrop below the survey. Require
// the ray's datum crossing AND any finite hit to clear the entire apron.
// Both passes use this classification so sky won't pick up mesh lighting.
fn past_survey(ro:vec3<f32>,rd:vec3<f32>,d:f32,hit:vec3<f32>)->bool {
    if rd.y>=0. || p.world_quality.z<=1.5 || p.terrain_wrap.w<=0. ||
        any(p.survey_grid.xy<=vec2(0.)) || dot(p.section.xyz,p.section.xyz)>.5 {return false;}
    let datum=p.terrain_wrap.w-1.;
    if d>0. {
        let q=hit.xz*p.survey_grid.xy;
        if hit.y>=datum || (all(q>=vec2(-2.)) && all(q<=vec2(3.))) {return false;}
    }
    let foot=(ro.xz+rd.xz*((ro.y-datum)/max(-rd.y,1e-6)))*p.survey_grid.xy;
    return any(foot<vec2(-2.)) || any(foot>vec2(3.));
}

@fragment fn fragment(input:In)->@location(0) vec4<f32> {
    var bg=textureSampleLevel(scene,scene_sampler,input.uv,0.0);
    if u32(p.look.y)!=0u {return bg;}
    let base=bg.rgb;
    let px=vec2<i32>(input.position.xy);
    let full_dims=vec2<i32>(textureDimensions(depth));
    let bed_depth=textureLoad(depth,px,0);
    let water_d=water_front(px);
    let wet_pixel=water_d>bed_depth;
    let d=max(water_d,bed_depth);
    if p.weapon.x>1.5 || p.energy_count.x>0.0 {
        // The annihilation bolt refracts only pixels behind it (reverse-Z depth guard),
        // bounded to physical 6-10 px so foreground units/terrain never smear.
        let dims_f=max(vec2<f32>(full_dims),vec2(1.0));
        let warp_d=anni_warp_depth(input.uv,dims_f);
        let warp=warp_d.xy;
        let warp_depth=warp_d.z;
        let depth_tol=1e-4;
        if dot(warp,warp)>0.0 && d<=warp_depth+depth_tol {
            let lo=vec2(0.0);let hi=vec2(1.0);
            let uv_r=clamp(input.uv-warp*1.12,lo,hi);
            let uv_g=clamp(input.uv-warp,lo,hi);
            let uv_b=clamp(input.uv-warp*0.88,lo,hi);
            let max_px=full_dims-vec2(1);
            let px_r=clamp(vec2<i32>(uv_r*dims_f),vec2(0),max_px);
            let px_g=clamp(vec2<i32>(uv_g*dims_f),vec2(0),max_px);
            let px_b=clamp(vec2<i32>(uv_b*dims_f),vec2(0),max_px);
            let d_r=max(textureLoad(depth,px_r,0),water_front(px_r));
            let d_g=max(textureLoad(depth,px_g,0),water_front(px_g));
            let d_b=max(textureLoad(depth,px_b,0),water_front(px_b));
            let ch_r=select(bg.r,textureSampleLevel(scene,scene_sampler,uv_r,0.0).r,d_r<=warp_depth+depth_tol);
            let ch_g=select(bg.g,textureSampleLevel(scene,scene_sampler,uv_g,0.0).g,d_g<=warp_depth+depth_tol);
            let ch_b=select(bg.b,textureSampleLevel(scene,scene_sampler,uv_b,0.0).b,d_b<=warp_depth+depth_tol);
            bg=vec4(ch_r,ch_g,ch_b,bg.a);
        }
    }
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let far=p.world_from_clip*vec4(ndc,0.00001,1.0);
    let clip_base=near.xyz/near.w;
    let rd=safe_direction(far.xyz/far.w-clip_base);
    let skipped=plume_camera_skip(clip_base,rd);
    let ro=clip_base+rd*skipped;
    let d_pos=select(0.00001,d,d>0.0);
    let opaque=p.world_from_clip*vec4(ndc,d_pos,1.0);
    let maxdist=max(0.0,length(opaque.xyz/opaque.w-clip_base)-skipped);
    // Reuse the voxel prepass once for base effects and every atmosphere region.
    let world_pos=opaque.xyz/opaque.w;
    let world_normal=textureLoad(normals,px,0).xyz*2.0-vec3(1.0);
    let m=surface_material(px);
    let ground=TerrainHit(maxdist,world_normal,m);
    let sun=safe_direction(p.sun.xyz);
    let section_face=dot(p.section.xyz,p.section.xyz)>0.5 &&
        abs(dot(world_pos,p.section.xyz)+p.section.w)<0.04 && dot(world_normal,-p.section.xyz)>0.98;
    if section_face {return bg;}
    let proj_w=vec3(p.clip_from_world[0].w,p.clip_from_world[1].w,p.clip_from_world[2].w);
    let is_ortho=dot(proj_w,proj_w)<0.25;
    // The distant backdrop can carry finite depth below the arena. Only
    // replace it outside the world, behind the ground plane, in pilot views.
    let ground_y=p.terrain_wrap.w-1.0;
    let pilot_ground=!is_ortho && rd.y<0.0 && p.terrain_wrap.w>0.0 && ro.y>ground_y &&
        dot(p.section.xyz,p.section.xyz)<=0.5;
    let map_size=select(p.terrain.xz,p.distant_bounds.xz,p.distant.w>=0.5);
    let map_low=select(p.terrain_origin.xz,vec2(0.0),p.distant.w>=0.5);
    let outside=any(world_pos.xz<map_low) || any(world_pos.xz>=map_low+map_size);
    let beyond_map=(pilot_ground && m==0u && outside && world_pos.y<ground_y) ||
        (is_ortho && !wet_pixel && d>0. && m==0u && past_survey(clip_base,rd,d,world_pos));
    let mesh=!wet_pixel && d>0.0 && (m==0u || m==15u) && !beyond_map;
    let mesh_pos=world_pos;
    if mesh {
        let dy=p.world_from_clip*vec4(ndc+vec2(0.0,2.0/f32(full_dims.y)),d,1.0);
        let gi=sample_voxel_gi(px,full_dims,mesh_pos,world_normal,sun,0u,length(dy.xyz/dy.w-mesh_pos));
        let mask=flash_mask(base);
        let sky=dot(gi.sky_filter,vec3(1.0/3.0));
        var ambient=mix(1.0,mix(0.56,1.0,sky),0.85*mask);
        // Ignore the render-only occupancy of the hull itself (material 15).
        // When `terrain_cast` already wrote terrain relief into Bevy's sun shadow cascades,
        // direct sun is already shadowed in the main pass — never halve indirect sky IBL here.
        let facing=dot(world_normal,sun);
        let terrain_cast_active=p.world_quality.z>0.5 && p.survey_grid.x>0.0 && p.distant.w>0.5 && sun.y>=0.08
            && mesh_in_sun_cascade(mesh_pos,world_normal,sun);
        if facing>0.05 && !terrain_cast_active {
            var sun_vis=gi.sun_vis;
            if sun_vis<0.0 || p.world_quality.x<0.5 {
                if p.survey_grid.x>0.0 && p.world_quality.x>0.5 {
                    sun_vis=mesh_edge_sun(mesh_pos+world_normal*0.25,sun);
                } else {
                    sun_vis=select(0.0,1.0,trace_ground_sun_hier(mesh_pos+world_normal*0.25,sun,240.0).material==0u);
                }
            }
            if sun_vis<0.999 {
                let full_shadow=mix(1.0,0.48,mask*smoothstep(0.05,0.32,facing));
                ambient*=mix(full_shadow,1.0,sun_vis);
            }
        }
        let bounce=armor_albedo(base,world_normal)*gi.bounce*(1.15*mask);
        // Native projected sunlight already affected diffuse and specular.
        // Never dim the indirect light or emissive channels a second time.
        if !projected_light() && analytic_cloud_shadows() {
            ambient*=mix(1.0,cloud_light(mesh_pos),mask*saturate(facing*1.65));
        }
        bg=vec4(bg.rgb*ambient+bounce,bg.a);
    }
    // The PBR shadow maps do not include the raymarched wall. Add the range's
    // live muzzle/bolt direct light here, using the same wall visibility as terrain.
    if p.weapon.z>0.5 && mesh {
        let centre=select(p.beam.xyz,p.energy.xyz,p.energy.w>0.0);
        let delta=centre-mesh_pos;let dist=length(delta);
        let pulse=select(p.beam.w*p.beam.w,1.0,p.energy.w>0.0);
        var tint=select(vec3(1.9,0.8,0.25),vec3(0.65,1.0,1.9),p.weapon.x>0.5);
        if p.weapon.x>1.5 {tint=vec3(1.1,0.45,2.0);}
        let direct=armor_flash_response(base,world_normal,-rd,safe_direction(delta),tint*pulse*220.0/(60.0+dist*dist));
        let weight=impact_light_weight(direct);
        if weight>0.0 && any(direct>vec3(LIGHT_EPSILON)) {
            let visible=dist<=0.25 || trace_shadow_voxel_hier(mesh_pos+world_normal*0.15,safe_direction(delta),max(0.0,dist-0.25),false);
            if visible {bg=vec4(bg.rgb+direct*weight,1.0);}
        }
    }
    var tile_masks=vec4(0u,0u,0u,0x00ffff00u);
    if p.energy_count.x>0.0 || gas_regions.count.x>0u {
        let tiles_x=(u32(full_dims.x)+15u)>>4u;
        let tile_idx=(u32(px.x)>>4u)+tiles_x*(u32(px.y)>>4u);
        if tile_idx<arrayLength(&tile_lights) {
            let loaded=tile_lights[tile_idx];
            let has_gas=(loaded.w&0x01000000u)!=0u;
            tile_masks=vec4(loaded.xyz,select(0x00ffff00u,loaded.w,has_gas));
        } else {
            tile_masks=vec4(0x00ffffffu,0x00ffffffu,0x00ffffffu,0x00ffff00u);
        }
    }
    let mesh_light_mask=tile_masks.y;
    if p.energy_count.x>0.0 && mesh_light_mask!=0u && mesh {
        bg=vec4(bg.rgb+battle_energy_light(mesh_light_mask,mesh_pos,world_normal,base,-rd,true,0.15),bg.a);
    }
    let vertical_scale=length(vec3(p.clip_from_world[0].y,p.clip_from_world[1].y,p.clip_from_world[2].y));
    var horizon_dist=maxdist;
    // Optical water (`liquid_light`) and sky/horizon backdrops (`range_sky`, `pilot_ground`)
    // already resolved before `main_transparent_pass_3d`, so air-space `Transparent3d`
    // meshes, shields and particles sit cleanly above water, sky and the horizon plain.
    if mesh && (is_ortho || p.sky.w>0.0 || p.world_quality.z<=1.5) {
        bg=vec4(physical_aerial_haze(bg.rgb,world_pos,clip_base,sun,p.sun.w,p.sky,vertical_scale,is_ortho),bg.a);
    } else if !wet_pixel && pilot_ground && (d<=0.0 || beyond_map) {
        horizon_dist=min((ro.y-ground_y)/max(-rd.y,1e-6),14000.0);
    }
    // At strategic altitude only, let non-playable hills recede into an
    // extra band of air. Use the same light as the land being set back.
    // Keep silhouettes in the playable field and map-edge ticks intact.
    if is_ortho && d>0. && p.world_quality.z>1.5 && all(p.survey_grid.xy>vec2(0.)) {
        let span=2./max(1e-6,vertical_scale);
        let wide=smoothstep(.42,.93,span*max(p.survey_grid.x,p.survey_grid.y));
        let end=vec2(1.)/p.survey_grid.xy;
        let setback=length(world_pos.xz-clamp(world_pos.xz,vec2(0.),end));
        if wide>0. && setback>80. {
            // Depth follows the relief at the perimeter instead of laying
            // a uniform rectangular band over valley floors and trees.
            let alpine=smoothstep(530.,1610.,world_pos.y-p.terrain_wrap.w+1.);
            let basin=noise2_grad(world_pos.xz/1270.+vec2(7.,3.)).x;
            let reach=mix(2070.,3050.,basin)*(1.-.29*alpine);
            let apron=wide*smoothstep(80.,reach,setback);
            let up_dir=vec3(0.,1.,0.);
            let sky_fill=surface_irradiance(scene_sky,up_dir,eval_sky_sh(up_dir));
            let sun_fill=surface_sun(scene_sky,world_pos,sun)*max(0.,sun.y)*cloud_light(world_pos);
            let slope_light=vec3(.096,.099,.109)*(sky_fill+.52*sun_fill);
            bg=vec4(mix(bg.rgb,slope_light,(.105+.345*alpine)*apron),bg.a);
        }
    }
    // Restrict ray-based effects and smoke to the retained half-space, just
    // as the terrain prepass does. The underlying simulation is untouched.
    var effect_start=0.0;var effect_end=horizon_dist;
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
        let absorber=anni_absorb_masked(effect_ro,rd,effect_length,tile_masks.z);
        if absorber.x>0. {
            // Only radiance behind the core is absorbed. Fog in front of a
            // near bolt covers a shorter segment than fog at the receiver.
            let front=effect_ro+rd*absorber.y;
            let air=aerial_haze_factors(front,clip_base,sun,p.sun.w,p.sky,vertical_scale,is_ortho);
            bg=vec4(bg.rgb-max(vec3(0.),bg.rgb-air.inscatter)*absorber.x,bg.a);
        }
    }
    if effect_length>0.0 && (p.energy_count.w<0.5 || tile_masks.z!=0u) {
        bg=vec4(bg.rgb+energy_effect_masked(effect_ro,rd,effect_length,tile_masks.z),1.0);
    }
    let region_count=min(gas_regions.count.x,8u);
    if region_count==0u {return bg;}
    let region_mask=(1u<<region_count)-1u;
    let tile_vol_mask=((tile_masks.w>>8u)&0xffu)&region_mask;
    let tile_recv_mask=((tile_masks.w>>16u)&0xffu)&region_mask;
    var active_regs=tile_vol_mask|tile_recv_mask;
    if dot(p.section.xyz,p.section.xyz)>0.5 {active_regs=region_mask;}
    if active_regs==0u {return bg;}
    // A missed volume is not enough: its projected shadow, radial stain
    // and light can all reach receivers outside the gas AABB.
    let inv=1.0/select(vec3(1e-30),rd,rd!=vec3(0.0));
    var surf_haze=AerialHaze(vec3(0.0),1.0);
    if d>0.0 && !beyond_map {
        surf_haze=aerial_haze_factors(world_pos,clip_base,sun,p.sun.w,p.sky,vertical_scale,is_ortho);
    }
    let fog_atten=surf_haze.transmittance;
    var volumes=0u;var receivers=0u;
    var cand=active_regs;
    while cand!=0u {
        let i=firstTrailingBit(cand);
        cand&=cand-1u;
        let reg=gas_regions.regions[i];
        if reg.control.z<0.001 {continue;}
        let bit=1u<<i;
        let rel=world_pos-reg.origin.xyz;
        let start=reg.offsets.z;
        if gas_bounds[start+3u]!=0u {
            let low=vec3<f32>(vec3(48u-gas_bounds[start],48u-gas_bounds[start+1u],48u-gas_bounds[start+2u]))*reg.origin.w;
            let high=vec3<f32>(vec3(gas_bounds[start+3u],gas_bounds[start+4u],gas_bounds[start+5u]))*reg.origin.w;
            let jitter=vec3(0.5*reg.origin.w+2.0*reg.charge.z);
            let lo=(reg.origin.xyz+low-jitter-ro)*inv;
            let hi=(reg.origin.xyz+high+jitter-ro)*inv;
            let a=min(lo,hi);let b=max(lo,hi);
            if max(effect_start,max(a.x,max(a.y,a.z)))<min(effect_end,min(b.x,min(b.y,b.z))) {
                volumes|=bit;
            }
            let pad=vec3(reg.origin.w*0.5+2.0);
            let span=smoke_span(low-rel-pad,high-rel+pad,sun);
            if d>0.0 && !beyond_map && sun.y>0. && span.y>span.x {
                receivers|=bit;
            }
        }
        if wet_pixel || d<=0.0 || beyond_map || reg.weapon.x< -0.5 {continue;}
        let delta=reg.source.xyz-world_pos;
        let age=reg.control.y/60.0;
        let gain=surface_light_gain_for(reg.charge.w,reg.source.w)*reg.control.z*
                 exp(-age*select(1.15,4.0,reg.weapon.x>0.5));
        // Upper bounds include the capped specular term and the brightest tint.
        let nl=dot(world_normal,safe_direction(delta));
        let bound=select(4513.0*max(0.05,nl)*fog_atten,8500.0*saturate(nl)*fog_atten,mesh);
        let peak=bound*gain/(select(110.0,60.0,mesh)+dot(delta,delta));
        if (!mesh && dot(delta.xz,delta.xz)<1369.0) || ((!mesh || reg.weapon.z>0.5) && peak>IMPACT_LIGHT_EPSILON) {
            receivers|=bit;
        }
    }
    if (volumes|receivers)==0u {return bg;}
    let half_dims=vec2<i32>(textureDimensions(plume_half_tex));
    let hp_base=vec2<i32>(i32(u32(px.x)>>1u),i32(u32(px.y)>>1u));
    let hp_odd=vec2<f32>(f32(u32(px.x)&1u),f32(u32(px.y)&1u))*0.5;
    let ortho_fp=2.0/max(vertical_scale*f32(full_dims.y),0.0001);
    let op_dy=p.world_from_clip*vec4(ndc+vec2(0.0,2.0/max(f32(full_dims.y),1.0)),max(d,0.00001),1.0);
    let px_footprint=select(ortho_fp,max(ortho_fp,length(op_dy.xyz/op_dy.w-world_pos)),d>0.0);
    let plume_depth_tol=max(1.2,2.4*px_footprint);
    let allow_half=!wet_pixel && dot(p.section.xyz,p.section.xyz)<=0.5;
    var min_neighbor_dist=maxdist;
    var max_neighbor_dist=maxdist;
    var min_hit=world_pos;
    var max_hit=world_pos;
    var same_surface=true;
    if allow_half && volumes!=0u {
        for(var oy=0;oy<=i32(u32(px.y)&1u);oy++) {
            for(var ox=0;ox<=i32(u32(px.x)&1u);ox++) {
                let hp_k=min(hp_base+vec2(ox,oy),half_dims-vec2(1));
                let fp_k=min(hp_k*2,full_dims-vec2(1));
                if all(fp_k==px) {continue;}
                let d_k=max(water_front(fp_k),textureLoad(depth,fp_k,0));
                let uv_k=(vec2<f32>(fp_k)+vec2(0.5))/vec2<f32>(full_dims);
                let ndc_k=vec2(uv_k.x*2.0-1.0,1.0-uv_k.y*2.0);
                let near_k=p.world_from_clip*vec4(ndc_k,1.0,1.0);
                let op_k=p.world_from_clip*vec4(ndc_k,max(d_k,0.00001),1.0);
                let hit=op_k.xyz/op_k.w;
                let dist=max(0.0,length(hit-near_k.xyz/near_k.w)-skipped);
                min_hit=min(min_hit,hit);
                max_hit=max(max_hit,hit);
                min_neighbor_dist=min(min_neighbor_dist,dist);
                max_neighbor_dist=max(max_neighbor_dist,dist);
                same_surface=same_surface && ((d<=0.0)==(d_k<=0.0));
            }
        }
    }
    let smooth_depth=same_surface && (d<=0.0 ||
        max(max_neighbor_dist-maxdist,maxdist-min_neighbor_dist)<=plume_depth_tol);
    let hp_c=min(hp_base,half_dims-vec2(1));
    var plume_wz_cross=vec4(1.0);
    if allow_half && volumes!=0u {
        let max_hp=half_dims-vec2(1);
        let max_fp=full_dims-vec2(1);
        // Orthographic scene depth is linear. Use a world-space filter
        // width tied to pixel size, independent of both clip planes.
        let ortho_scale=length(p.world_from_clip[2].xyz)/clamp(plume_depth_tol,2.4,16.);
        let depth_scale=select(28.0/max(d,1e-5),ortho_scale,is_ortho);
        let fp_xm=min(max(hp_c-vec2(1,0),vec2(0))*2,max_fp);
        let fp_xp=min(min(hp_c+vec2(1,0),max_hp)*2,max_fp);
        let fp_ym=min(max(hp_c-vec2(0,1),vec2(0))*2,max_fp);
        let fp_yp=min(min(hp_c+vec2(0,1),max_hp)*2,max_fp);
        let z_xm=max(textureLoad(depth,fp_xm,0),water_front(fp_xm));
        let z_xp=max(textureLoad(depth,fp_xp,0),water_front(fp_xp));
        let z_ym=max(textureLoad(depth,fp_ym,0),water_front(fp_ym));
        let z_yp=max(textureLoad(depth,fp_yp,0),water_front(fp_yp));
        plume_wz_cross=vec4(
            plume_depth_weight(d,z_xm,depth_scale),
            plume_depth_weight(d,z_xp,depth_scale),
            plume_depth_weight(d,z_ym,depth_scale),
            plume_depth_weight(d,z_yp,depth_scale),
        );
    }

    var surf_w=vec4(0.0);
    var surf_w_sum=0.0;
    var surf_p:array<vec4<u32>,4>;
    if receivers!=0u && allow_half && all(hp_odd==vec2(0.0)) {
        surf_p[0]=textureLoad(surf_half_tex,hp_base,0);
        surf_w=vec4(1.0,0.0,0.0,0.0);surf_w_sum=1.0;
    } else if receivers!=0u && allow_half {
        let hp11=min(hp_base+vec2(1),half_dims-vec2(1));
        let check=SurfaceCheck(px,full_dims,world_pos,world_normal,m==0u || m==15u,
            max(1.5,1.5*px_footprint),max(12.0,16.0*px_footprint*px_footprint));
        let hp10=vec2(hp11.x,hp_base.y);
        let hp01=vec2(hp_base.x,hp11.y);
        let quality=vec4(surface_quality(hp_base,check),surface_quality(hp10,check),
                         surface_quality(hp01,check),surface_quality(hp11,check));
        let x=hp_odd.x;let y=hp_odd.y;
        surf_w=quality*vec4(1.0-x,x,1.0-x,x)*vec4(1.0-y,1.0-y,y,y);
        surf_w_sum=dot(surf_w,vec4(1.0));
        if surf_w_sum<=1e-4 {
            surf_w=quality;
            surf_w_sum=dot(quality,vec4(1.0));
        }
        surf_p[0]=textureLoad(surf_half_tex,hp_base,0);
        surf_p[1]=textureLoad(surf_half_tex,hp10,0);
        surf_p[2]=textureLoad(surf_half_tex,hp01,0);
        surf_p[3]=textureLoad(surf_half_tex,hp11,0);
    }
    for(var ri=0u;ri<region_count;ri++) {
        if ((volumes|receivers)&(1u<<ri))==0u {continue;}
        let reg=gas_regions.regions[ri];
        let is_steam=reg.weapon.x<-0.5;
        let r_comp=ri>>1u;
        let r_shift=(ri&1u)*16u;
        // A lane per spatial tap. Invalid samples already have zero weight.
        let slots=vec4(surf_p[0][r_comp],surf_p[1][r_comp],surf_p[2][r_comp],surf_p[3][r_comp])>>vec4(r_shift);
        let receiver=(receivers&(1u<<ri))!=0u;
        if receiver && d>0.0 {
            // Every surviving region contributes a soft cloud shadow. Retiring
            // regions fade their shadow together with their visible density.
            let shadow_floor=select(0.4,0.72,is_steam);
            var sh=1.0;
            if surf_w_sum>1e-4 {
                let shadow=vec4<f32>(slots&vec4(0x3fffu))*(1.0/16383.0);
                sh=dot(surf_w,shadow)/surf_w_sum;
            } else {
                sh=gas_shadow_at(reg,world_pos,sun);
            }
            let shadow_mul=mix(1.0,shadow_floor+(1.0-shadow_floor)*sh,reg.control.z);
            let unhazed_sh=max(vec3(0.0),bg.rgb-surf_haze.inscatter);
            bg=vec4(unhazed_sh*shadow_mul+surf_haze.inscatter,bg.a);
        }
        let age=reg.control.y/60.0;
        let light_gain=surface_light_gain_for(reg.charge.w,reg.source.w);
        if receiver && !wet_pixel && !is_steam && reg.control.z>0.001 && d>0.0 && m>0u && m!=15u {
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
                let unhazed_sw=max(vec3(0.0),bg.rgb-surf_haze.inscatter);
                bg=vec4(unhazed_sw*(1.0-0.97*swallow)+surf_haze.inscatter,bg.a);
            }
            let ground_albedo=clamp(base/(0.22+0.70*max(0.0,dot(ground.normal,sun))),vec3(0.10),vec3(0.95));
            let direct=ground_albedo*flash*light_gain*exp(-age*decay)*reach/(110.0+dot(delta,delta))
                *max(0.05,dot(ground.normal,safe_direction(delta)));
            let needs_soot=ground.material!=4u && soot>0.0;
            let light_weight=impact_light_weight(direct*reg.control.z*fog_atten);
            let needs_light=light_weight>0.0;
            if needs_soot || needs_light {
                let valid=select(vec4(0.0),surf_w,(slots&vec4(0x4000u))!=vec4(0u));
                let vw_sum=dot(valid,vec4(1.0));
                let v_acc=dot(valid,vec4<f32>((slots>>vec4(15u))&vec4(1u)));
                var vis_f=0.0;
                if vw_sum>=0.5*surf_w_sum && vw_sum>1e-4 {
                    vis_f=v_acc/vw_sum;
                } else {
                    let visible=length(delta)<=0.25 || impact_visible(pos+ground.normal*surface_offset,safe_direction(delta),max(0.0,length(delta)-5.0),true,false);
                    vis_f=select(0.0,1.0,visible);
                }
                // Hot shell residue stains the surface without turning the
                // entire crater black; a fuel-free energy bolt leaves dust
                // rather than the same carbon ring.
                let soot_strength=select(0.55,0.14,reg.weapon.x>0.5);
                if needs_soot && vis_f>0.0 {
                    let unhazed_st=max(vec3(0.0),bg.rgb-surf_haze.inscatter);
                    bg=vec4(unhazed_st*(1.0-soot*soot_strength*reg.control.z*vis_f)+surf_haze.inscatter,bg.a);
                }
                lit+=direct*light_weight*mix(0.06,1.0,vis_f);
            }
            if ground.material==1u && age>0.25 && r<24.0 {
                let fissure=smoothstep(0.73,0.82,noise(pos*0.6));
                let hot=select(vec3(1.5,0.10,0.002),vec3(0.22,0.32,0.5),reg.weapon.x>0.5);
                let residual=select(hot,vec3(0.105,0.080,0.145),reg.weapon.x>1.5);
                let cooling=select(0.58,2.4,reg.weapon.x>1.5);
                lit+=residual*fissure*exp(-age*cooling)*(1.0-r/24.0)*p.look.x;
            }
            bg=vec4(bg.rgb+lit*reg.control.z*fog_atten,bg.a);
        }
        // Deposited impact lighting on PBR meshes, using the same wall visibility.
        if receiver && !is_steam && reg.weapon.z>0.5 && mesh {
            let delta=reg.source.xyz-world_pos;let dist=length(delta);
            var pulse=5.0*exp(-age*select(1.15,4.0,reg.weapon.x>0.5))*reg.control.z*light_gain;
            var tint=select(vec3(1.9,0.8,0.25),vec3(0.65,1.0,1.9),reg.weapon.x>0.5);
            if reg.weapon.x>1.5 {tint=vec3(1.1,0.45,2.0);pulse*=0.7;}
            let direct=armor_flash_response(base,world_normal,-rd,safe_direction(delta),tint*pulse*220.0/(60.0+dist*dist))*fog_atten;
            let weight=impact_light_weight(direct);
            if weight>0.0 && any(direct>vec3(LIGHT_EPSILON)) {
                let valid=select(vec4(0.0),surf_w,(slots&vec4(0x4000u))!=vec4(0u));
                let vw_sum=dot(valid,vec4(1.0));
                let v_acc=dot(valid,vec4<f32>((slots>>vec4(15u))&vec4(1u)));
                var vis_f=0.0;
                if vw_sum>=0.5*surf_w_sum && vw_sum>1e-4 {
                    vis_f=v_acc/vw_sum;
                } else {
                    let visible=dist<=0.25 || trace_shadow_voxel_hier(world_pos+world_normal*0.15,safe_direction(delta),max(0.0,dist-0.25),false);
                    vis_f=select(0.0,1.0,visible);
                }
                if vis_f>0.0 {bg=vec4(bg.rgb+direct*weight*vis_f,1.0);}
            }
        }
        if (volumes&(1u<<ri))==0u {continue;}
        let lo=(reg.origin.xyz-ro)*inv;let hi=(reg.origin.xyz+vec3(f32(N)*reg.origin.w)-ro)*inv;
        let a=min(lo,hi);let b=max(lo,hi);
        var t=max(effect_start,max(0.0,max(a.x,max(a.y,a.z))));let end=min(effect_end,min(b.x,min(b.y,b.z)));
        if end<=t {continue;}
        // Expand bounds for trilinear support and the jittered ray steps.
        let bbase=reg.offsets.z;
        if gas_bounds[bbase+3u]==0u {continue;}
        let low=vec3<f32>(vec3(48u-gas_bounds[bbase],48u-gas_bounds[bbase+1u],48u-gas_bounds[bbase+2u]));
        let high=vec3<f32>(vec3(gas_bounds[bbase+3u],gas_bounds[bbase+4u],gas_bounds[bbase+5u]));
        let padding=vec3(0.5*reg.origin.w+2.0*reg.charge.z);
        let blo=(reg.origin.xyz+low*reg.origin.w-padding-ro)*inv;
        let bhi=(reg.origin.xyz+high*reg.origin.w+padding-ro)*inv;
        let ba=min(blo,bhi);let bb=max(blo,bhi);
        let seg_start=max(t,max(ba.x,max(ba.y,ba.z)));
        let box_far=min(bb.x,min(bb.y,bb.z));
        let seg_end=min(end,box_far);
        if seg_end<=seg_start {continue;}
        let plume_front_clip=p.clip_from_world*vec4(ro+rd*seg_start,1.0);
        let plume_depth=select(1.0,clamp(plume_front_clip.z/max(plume_front_clip.w,1e-4),0.0,1.0),plume_front_clip.w>0.0);
        // Neighbouring rays can leave a slanted view of the box at different
        // distances. Require all endpoints beyond a common exit plane too.
        let beyond=any(select(max_hit<=reg.origin.xyz+low*reg.origin.w-padding,
                              min_hit>=reg.origin.xyz+high*reg.origin.w+padding,rd>vec3(0.0)));
        if allow_half && (smooth_depth || (box_far<=min_neighbor_dist && beyond)) {
            let samp=sample_plume_bilateral(i32(ri),hp_c,hp_odd,half_dims,plume_wz_cross);
            if samp.w<=0.999 || dot(samp.rgb,samp.rgb)>1e-8 {
                bg=composite_plume(samp,bg.rgb,base,input.uv,full_dims,age,reg.control.z,is_steam,wet_pixel,d,plume_depth);
            }
            continue;
        }
        var light=vec3(0.0);var transmit=1.0;var rim_exposure=0.0;
        let edge=max(reg.charge.z,0.5);
        let sampling=plume_steps(px,edge,seg_end-seg_start,age,smoothstep(180.0,900.0,seg_start),is_steam);
        let step_base=sampling.x;
        let reg_noise_off=plume_region_noise_offset(reg.source.xyz);
        let gas_base=reg.offsets.x;
        let reg_cells=max(vec3(1),vec3<i32>(round(vec3(f32(N)*reg.origin.w/edge))));
        let ro_rel=ro-reg.origin.xyz;
        let plume_lights=plume_ray_energy_mask(ro,rd,seg_start,seg_end);
        let plume_use_sh=p.world_quality.z>0.5 && p.sky_sh[6].w>0.5;
        let plume_up_dir=vec3(0.0,1.0,0.0);
        let plume_dn_dir=vec3(0.0,-1.0,0.0);
        let plume_up_fb=select(p.sky.rgb*0.75,eval_sky_sh(plume_up_dir),plume_use_sh);
        let plume_dn_fb=select(p.sky.rgb*vec3(0.50,0.28,0.14),eval_sky_sh(plume_dn_dir),plume_use_sh);
        let plume_sky_up=surface_irradiance(scene_sky,plume_up_dir,plume_up_fb);
        let plume_sky_down=surface_irradiance(scene_sky,plume_dn_dir,plume_dn_fb);
        t=seg_start+min(step_base*sampling.y,(seg_end-seg_start)*0.5);
        var empty_run=0u;
        var last_empty_stride=0.0;
        var refine_until=seg_start;
        for(var step_i=0;step_i<160;step_i++) {
            let rem=seg_end-t;
            if rem<=1e-3 || transmit<0.020 {break;}
            let dt=min(step_base,rem);
            let sample_t=t+0.5*dt;
            let pos_rel=ro_rel+rd*sample_t;
            let sample=sample_display_smooth(pos_rel,edge,reg_cells,reg);
            if sample.detail.w<=0.001 {
                if t<refine_until {
                    t+=dt;
                    last_empty_stride=0.0;
                    empty_run=0u;
                } else {
                    let empty_mul=min(3.0,1.5+0.375*f32(empty_run));
                    let stride=min(step_base*empty_mul,rem);
                    t+=stride;
                    last_empty_stride=stride;
                    empty_run=min(empty_run+1u,8u);
                }
                continue;
            }
            if last_empty_stride>step_base*1.01 {
                let back=min(0.5*last_empty_stride,t-seg_start);
                refine_until=t;
                last_empty_stride=0.0;
                empty_run=0u;
                if back>1e-3 {
                    t-=back;
                    continue;
                }
            }
            empty_run=0u;
            last_empty_stride=0.0;
            let sample_world=ro+rd*sample_t;
            let gas_pos=pos_rel/reg.origin.w;
            let cw=plume_eddies(sample_world,reg.source.xyz,reg_noise_off,sample_t,age,!is_steam && reg.weapon.x<.5);
            let sample_sun=surface_sun(scene_sky,sample_world,sun)*cloud_light(sample_world);
            let shaded=shade_organic_plume_sample_lit(
                sample,gas_base,gas_pos,sample_world,rd,sun,reg.origin.w,
                reg.source.xyz,reg.source.w,reg.charge.w,reg.weapon.x,age,is_steam,plume_lights,cw,
                sample_sun,plume_sky_up,plume_sky_down
            );
            if shaded.w>0.0015 {
                let ext_scale=select(select(0.58,0.78,reg.weapon.x>0.5),0.36,is_steam);
                let contact_fade=plume_contact(edge,maxdist-sample_t);
                let opacity=1.0-exp(-shaded.w*contact_fade*dt*reg.control.z*ext_scale*p.weapon.w);
                light+=transmit*shaded.xyz*opacity;
                rim_exposure+=transmit*opacity*clamp(sample.detail.z,0.0,1.0)*exp(-shaded.w*1.9);
                transmit*=1.0-opacity;
            }
            t+=dt;
        }
        let rim_pos=ro+rd*(0.5*(seg_start+seg_end));
        let rim_sun=surface_sun(scene_sky,rim_pos,sun)*cloud_light(rim_pos);
        light+=select(
            plume_silver_lining(rd,sun,transmit,rim_exposure,is_steam),
            plume_silver_lining_sun(rd,sun,transmit,rim_exposure,is_steam,rim_sun),
            p.world_quality.z>0.5,
        );
        let plume=plume_result(light,transmit,is_steam);
        bg=composite_plume(plume,bg.rgb,base,input.uv,full_dims,age,reg.control.z,is_steam,wet_pixel,d,plume_depth);
    }
    return bg;
}

fn thermal_haze_bg(
    uv:vec2<f32>,
    full_dims:vec2<i32>,
    bg_rgb:vec3<f32>,
    base_rgb:vec3<f32>,
    plume_hot:f32,
    sim_t:f32,
    center_depth:f32,
    plume_depth:f32,
)->vec3<f32> {
    let depth_tol=1e-4;
    // Reverse-Z depth guard: reject foreground pixels strictly closer than the hot plume front.
    if center_depth>plume_depth+depth_tol {return bg_rgb;}
    let strength=smoothstep(0.04,0.45,plume_hot);
    let dims_f=max(vec2<f32>(full_dims),vec2(1.0));
    let inv_dims=vec2(1.0)/dims_f;
    let px_f=uv*dims_f;
    // Smooth high-frequency convective thermal shimmer bounded strictly <= 2.2 texels.
    let t=sim_t*7.5;
    let w1=sin(px_f.y*0.24-t+sin(px_f.x*0.09+t*0.45)*2.2);
    let w2=cos(px_f.x*0.21+px_f.y*0.13-t*1.18);
    let grad=noise2_grad(px_f*0.065+vec2(0.0,sim_t*2.4)).yz;
    let raw_off=vec2(w1*0.65+grad.x*0.45,w2*0.55+grad.y*0.45);
    let px_off=clamp(raw_off*(2.2*strength),vec2(-2.2),vec2(2.2));
    let uv_off=clamp(uv+px_off*inv_dims,vec2(0.0),vec2(1.0));
    let spx=clamp(vec2<i32>(uv_off*dims_f),vec2(0),full_dims-vec2(1));
    let sample_depth=max(textureLoad(depth,spx,0),water_front(spx));
    if sample_depth>plume_depth+depth_tol {return bg_rgb;}
    let refracted=textureSampleLevel(scene,scene_sampler,uv_off,0.0).rgb;
    let refracted_lit=max(refracted+(bg_rgb-base_rgb),vec3(0.0));
    return mix(bg_rgb,refracted_lit,strength*0.72);
}

fn composite_plume(
    plume:vec4<f32>,
    bg_rgb:vec3<f32>,
    base_rgb:vec3<f32>,
    uv:vec2<f32>,
    full_dims:vec2<i32>,
    age:f32,
    control_z:f32,
    is_steam:bool,
    wet_pixel:bool,
    center_depth:f32,
    plume_depth:f32,
)->vec4<f32> {
    var back=bg_rgb;
    if p.world_quality.x>0.5 && !is_steam && !wet_pixel && plume.w>0.02 {
        let plume_peak=max(plume.r,max(plume.g,plume.b));
        let plume_cov=clamp(1.0-plume.w,0.0,1.0);
        let plume_hot=(max(plume_peak-0.28,0.0)*0.55+plume_cov*exp(-age*0.85)*0.45)*control_z;
        if plume_hot>0.04 {
            back=thermal_haze_bg(uv,full_dims,back,base_rgb,plume_hot,p.world_quality.y,center_depth,plume_depth);
        }
    }
    return vec4(plume.xyz+back*plume.w,1.0);
}

// Angular join shared by the atmospheric sky and the upper-hemisphere HDR.
// At the tangent both must meet the same air as the projected plain below.
const HORIZON_BLEND_END:f32=0.094;

fn sky_above_plain(rd:vec3<f32>,sun:vec3<f32>,upper:vec3<f32>)->vec3<f32> {
    let tangent=horizon_sky_radiance(rd,sun,p.sun.w);
    return mix(tangent,upper,smoothstep(0.0,HORIZON_BLEND_END,rd.y));
}

// Upper-hemisphere HDR, aligned in azimuth and elevation to the live key.
// Keep the atmosphere's solar disc and circumsolar glare. The scan has no
// terrain or horizon geometry. Depth, shadows and fog remain camera-driven.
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
    let hdr_sky=sky*tint*mix(1.92,1.13,dusk)+vec3(1.6,0.58,0.17)*dusk*haze;
    let air=open_sky_rgb(hdr_sky,rd.y,blue,dusk,haze);
    let disc=smoothstep(0.9988,0.99997,dot(rd,sun));
    return sky_above_plain(rd,sun,mix(air,max(atmosphere,air),disc));
}

// Pre-transparent sky/horizon background pass (`GasSystems::SkyBackground`).
// Runs after `render_sky` and before `main_transmissive_pass_3d` / `main_transparent_pass_3d`
// so `range_sky` and `pilot_ground` never overwrite `Transparent3d` objects in `Composite`.
@fragment fn sky_background_fragment(input:In)->@location(0) vec4<f32> {
    if u32(p.look.y)!=0u {discard;}
    let proj_w=vec3(p.clip_from_world[0].w,p.clip_from_world[1].w,p.clip_from_world[2].w);
    let is_ortho=dot(proj_w,proj_w)<0.25;
    let px=vec2<i32>(input.position.xy);
    let bed_depth=textureLoad(depth,px,0);
    let water_d=water_front(px);
    let wet_pixel=water_d>bed_depth;
    let d=max(water_d,bed_depth);
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let far=p.world_from_clip*vec4(ndc,0.00001,1.0);
    let ro=near.xyz/near.w;
    let rd=safe_direction(far.xyz/far.w-ro);
    if is_ortho {
        // Preserve all water, terrain and props. Only replace empty sky or
        // a depth-only backdrop below the datum beyond the outer ring.
        if wet_pixel || (d>0. && surface_material(px)!=0u) {discard;}
        let hit=p.world_from_clip*vec4(ndc,d,1.);
        if !past_survey(ro,rd,d,hit.xyz/hit.w) {discard;}
        return vec4(horizon_sky_radiance(rd,safe_direction(p.sun.xyz),p.sun.w),1.);
    }
    let d_pos=select(0.00001,d,d>0.0);
    let opaque=p.world_from_clip*vec4(ndc,d_pos,1.0);
    let world_pos=opaque.xyz/opaque.w;
    let world_normal=textureLoad(normals,px,0).xyz*2.0-vec3(1.0);
    let section_face=dot(p.section.xyz,p.section.xyz)>0.5 &&
        abs(dot(world_pos,p.section.xyz)+p.section.w)<0.04 && dot(world_normal,-p.section.xyz)>0.98;
    if section_face {discard;}
    let open_sky=d<=0.0 && rd.y>=0.0;
    let use_range_sky=p.world_quality.z>1.5 && open_sky && p.key_rgb.r>p.key_rgb.b;
    let ground_y=p.terrain_wrap.w-1.0;
    let has_plain=p.terrain_wrap.w>0.0 && ro.y>ground_y && dot(p.section.xyz,p.section.xyz)<=0.5;
    let modern_sky=p.world_quality.z>0.5 && p.sky.w<=0.0;
    // Without a panorama, render_sky supplies the upper hemisphere. Only
    // join empty rays over a visible plain. Keep finite hits and water intact.
    if open_sky && !use_range_sky && has_plain && modern_sky && rd.y<HORIZON_BLEND_END {
        let sky=textureLoad(scene,px,0);
        return vec4(sky_above_plain(rd,safe_direction(p.sun.xyz),sky.rgb),sky.a);
    }
    let pilot_ground=!wet_pixel && rd.y<0.0 && has_plain;
    var use_pilot_ground=false;
    if pilot_ground {
        let m=surface_material(px);
        let map_size=select(p.terrain.xz,p.distant_bounds.xz,p.distant.w>=0.5);
        let map_low=select(p.terrain_origin.xz,vec2(0.0),p.distant.w>=0.5);
        let outside=any(world_pos.xz<map_low) || any(world_pos.xz>=map_low+map_size);
        let beyond_map=m==0u && outside && world_pos.y<ground_y;
        use_pilot_ground=d<=0.0 || beyond_map;
    }
    if !use_range_sky && !use_pilot_ground {discard;}
    let full_dims=vec2<i32>(textureDimensions(depth));
    let sun=safe_direction(p.sun.xyz);
    var bg=textureLoad(scene,px,0);
    if use_range_sky {
        bg=vec4(range_sky(rd,sun,bg.rgb),bg.a);
    }
    if use_pilot_ground {
        let vertical_scale=length(vec3(p.clip_from_world[0].y,p.clip_from_world[1].y,p.clip_from_world[2].y));
        let distance=min((ro.y-ground_y)/max(-rd.y,1e-6),14000.0);
        let plain=ro+rd*distance;
        let fp=2.0*distance/max(vertical_scale*f32(full_dims.y),1e-4);
        let up=vec3(0.0,1.0,0.0);
        let raw_hm=u32(round(clamp(p.gi_knobs.w,0.0,15.0)));
        let horizon_m=select(8u,raw_hm,natural_ground(raw_hm));
        let albedo=surface_colour(horizon_m,plain,up,fp/max(0.18,-rd.y));
        let sh_up=select(p.sky.rgb,eval_sky_sh(up),p.sky_sh[6].w>0.5);
        let ambient=select(vec3(0.26,0.34,0.44),surface_irradiance(scene_sky,up,sh_up),p.world_quality.z>0.5);
        let vis_h=cloud_light(plain);
        let solar_h=surface_sun(scene_sky,plain,sun);
        let surface=TerrainPbr(albedo,up,select(0.76,0.63,horizon_m==8u),0.04,1.0,0.0,1.0,0.);
        let spec=terrain_pbr_specular(horizon_m,surface,-rd,sun,vis_h,ambient,fp,1.0,
            specular_sun(solar_h,p.world_quality.z>0.5 && scene_sky.info.x>0.),0.,vec4(0.));
        let lit=albedo*(ambient*(1.-spec.reflected.x)
            +solar_h*max(0.0,sun.y)*vis_h*(1.-spec.reflected.y))+spec.radiance;
        let horizon_col=horizon_sky_radiance(rd,sun,p.sun.w);
        let far_trans=exp(-max(distance-1400.0,0.0)*0.00028);
        let haze=select(
            physical_aerial_haze(lit,plain,ro,sun,p.sun.w,p.sky,vertical_scale,false),
            mix(horizon_col,lit,far_trans),
            modern_sky,
        );
        let tangent_col=select(bg.rgb,horizon_col,modern_sky);
        bg=vec4(mix(tangent_col,haze,smoothstep(0.0,0.018,-rd.y)),bg.a);
    }
    return bg;
}
