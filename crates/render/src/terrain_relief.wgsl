// Two disjoint planes after the distant pyramid. The first is authoritative
// column data, the second is a filtered coefficient, never filtered in place.
struct ReliefWindow { origin:vec4<u32>, keep:vec4<u32> };
@group(0) @binding(5) var<storage,read> relief_tiles:array<u32>;
@group(0) @binding(6) var<uniform> relief_window:ReliefWindow;
const RAW_HEIGHT:u32=1059200u;
const FIT_HEIGHT:u32=2697600u;
const RAW_TILE:u32=4336000u;
const MAX_TILE:u32=4361600u;
var<workgroup> top_static:atomic<u32>;
var<workgroup> top_all:atomic<u32>;
var<workgroup> tile_scar:atomic<u32>;

fn tile_pixel(group:u32,lane:vec3<u32>)->vec2<u32> {
    var id=group;
    if (config.w&0x80000000u)==0u {id=relief_tiles[group];}
    let nx=config.x>>3u;
    return vec2(id%nx,id/nx)*8u+lane.xy;
}
// Same two bits per 40 cm cell for fitted relief, visible rays, and the
// distant cap. See gas/canopy.rs. A missing grid leaves every cell solid.
fn canopy_cell(xz:vec2<u32>,m:u32)->bool {
    if m!=4u && m!=5u {return false;}
    let base=6050176u;
    if arrayLength(&bricks)<base+3u {return false;}
    let shift=bricks[base];
    if shift==0u {return false;}
    let size=vec2(bricks[base+1u],bricks[base+2u]);
    let c=xz>>vec2(min(shift,31u));
    if any(c>=size) {return false;}
    let idx=c.x+size.x*c.y;
    let addr=base+3u+(idx>>4u);
    if addr>=arrayLength(&bricks) {return false;}
    return ((bricks[addr]>>((idx&15u)*2u+(m-4u)))&1u)!=0u;
}

// ground_history.rs follows the canopy in the existing brick buffer.
// The tag is absolute: an evicted slot must never describe a new hillside.
fn generated_soil_height(xz:vec2<u32>)->u32 {
    if (relief_window.origin.w&2u)==0u {return 0u;}
    let tile=xz>>vec2(5u);
    let slot=vec2<u32>(tile)%vec2(41u);
    let base=6459779u+514u*(slot.x+41u*slot.y);
    if base+514u>arrayLength(&bricks) {return 0u;}
    if bricks[base]!=tile.x+1u || bricks[base+1u]!=tile.y+1u {return 0u;}
    let i=(xz.x&31u)+32u*(xz.y&31u);
    return (bricks[base+2u+(i>>1u)]>>((i&1u)*16u))&65535u;
}
fn column_material(v:vec2<u32>,y:u32)->u32 {
    let i=v.x+config.x*((y%config.y)+config.y*v.y);
    return (terrain[i>>3u]>>((i&7u)*4u))&15u;
}
fn soil(m:u32)->bool {return m==1u || (m>=6u && m<=9u) || m==11u || m==13u || m==14u;}
fn supported_soil(v:vec2<u32>,y:u32,wy:u32)->bool {
    if wy>0u && y<wy+3u {return false;}
    if y>=wy+1u && !soil(column_material(v,y-1u)) {return false;}
    if y>=wy+2u && !soil(column_material(v,y-2u)) {return false;}
    if y>=wy+3u && !soil(column_material(v,y-3u)) {return false;}
    return true;
}

@compute @workgroup_size(8,8,1)
fn relief_columns(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_id) lane:vec3<u32>) {
    let v=tile_pixel(g.x,lane);
    let at=RAW_HEIGHT+v.x+config.x*v.y;
    if all(lane.xy==vec2(0u)) {
        atomicStore(&top_static,0u);
        atomicStore(&top_all,0u);
        atomicStore(&tile_scar,0u);
    }
    workgroupBarrier();
    let wy=relief_window.origin.y;
    let y_ceil=wy+config.y;
    let dims_xz=config.xz;
    let q_xz=(v+dims_xz-relief_window.origin.xz%dims_xz)%dims_xz;
    let world_xz=relief_window.origin.xz+q_xz;
    var top=y_ceil;
    var word=0u;
    var shallow_base=false;
    while top>wy {
        let y=top-1u;
        let fine=config.xyz>>vec3(3u);
        let id=(v.x>>3u)+fine.x*(((y%config.y)>>3u)+fine.y*(v.y>>3u));
        let height=(bricks[id]>>8u)&255u;
        if height<(y&7u)+1u {top=(y&~7u)+height;continue;}
        let m=column_material(v,y);
        if m!=0u {atomicMax(&top_all,top);}
        // Keep the all-occupant bound unchanged for actor queries. Only
        // the visible-ground bound can pass through a replaced canopy.
        if m!=0u && m!=15u && !canopy_cell(world_xz,m) {
            atomicMax(&top_static,top);
            if soil(m) && top<65536u && supported_soil(v,y,wy) {
                let original=generated_soil_height(world_xz);
                var loss=0u;
                if original!=0u {
                    // An uncut slope clipped at the top of the window
                    // has no exposed loss. A cut reaching down into it
                    // still exposes the part below the clipping plane.
                    let ceiling=min(original,y_ceil);
                    if top<ceiling {loss=ceiling-top;}
                } else {
                    // No reference page yet, or a non-surveyed generator.
                    let old=bricks[at];
                    let prev=old&65535u;
                    let keep_history=all(world_xz>=relief_window.keep.xy) && all(world_xz<relief_window.keep.zw);
                    if keep_history && top<=prev && top<y_ceil {loss=prev-top+(old>>21u);}
                }
                if loss>0u {atomicOr(&tile_scar,0x8000u);}
                // 16-bit top, 4-bit material, 1-bit cut, 11-bit lost height.
                word=top|(m<<16u)|select(0u,0x100000u,loss>0u)|(min(loss,2047u)<<21u);
            } else if top<=wy+3u && soil(m) {
                shallow_base=true;
            }
            break;
        }
        top=y;
    }
    // A cut may cross the lower clip plane. An empty column cannot
    // support a fitted surface, a material or a shadow. Preserve only
    // the vertical interval used for debris on neighbouring ground.
    // Require an in-window original: no evidence above a cave ceiling.
    if wy>0u && (top<=wy || shallow_base) && (relief_window.origin.w&2u)!=0u {
        let original=generated_soil_height(world_xz);
        if original>max(wy,top) && original<=y_ceil {
            word=min(original-wy,2047u)<<21u;
            atomicOr(&tile_scar,0x8000u);
        }
    }
    bricks[at]=word;
    workgroupBarrier();
    if all(lane.xy==vec2(0u)) {
        let tile=(v.x>>3u)+(config.x>>3u)*(v.y>>3u);
        bricks[RAW_TILE+tile]=min(atomicLoad(&top_static),32767u)|atomicLoad(&tile_scar)|(atomicLoad(&top_all)<<16u);
    }
}

@compute @workgroup_size(8,8,1)
fn relief_filter(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_id) lane:vec3<u32>) {
    let v=tile_pixel(g.x,lane);
    let id=v.x+config.x*v.y;
    // Every fitted coefficient lies in the convex hull of its source.
    // The full 5-cell footprint fits in this tile plus its eight neighbours.
    if all(lane.xy==vec2(0u)) {
        let tiles=config.xz>>vec2(3u);
        let tile=v>>vec2(3u);
        var bounds=vec2(0u);
        var scar_any=0u;
        for(var i=0u;i<9u;i++) {
            let at=(tile+tiles+vec2(i%3u,i/3u)-vec2(1u))%tiles;
            let w=bricks[RAW_TILE+at.x+tiles.x*at.y];
            bounds=max(bounds,vec2(w&32767u,w>>16u));
            scar_any|=w&0x8000u;
        }
        bricks[MAX_TILE+tile.x+tiles.x*tile.y]=bounds.x|scar_any|(bounds.y<<16u);
    }
    // Only the surface, material and scar survive into FIT_HEIGHT. Bits
    // 21..31 store the excavated depth in RAW_HEIGHT but the sub-voxel
    // fit and flat-patch flag here. OR-ing the loss into the fit lifts pits.
    let centre=bricks[RAW_HEIGHT+id]&0x1fffffu;
    let h=i32(centre&65535u);
    let dims=config.xz;
    let q=(v+dims-relief_window.origin.xz%dims)%dims;
    if h==0 || any(q<vec2(4u)) || any(q+vec2(4u)>=dims) {
        bricks[FIT_HEIGHT+id]=0u;return;
    }
    let centre_scar=(centre&0x100000u)!=0u;
    let border_dist=min(min(q.x,q.y),min(dims.x-1u-q.x,dims.y-1u-q.y));
    var min_zero_dist=min(5u,border_dist-2u);
    var curv1=0;
    var curv2=0;
    var curv2_sym=0;
    var scar_edge=false;
    var sum=0.0;
    var mass=25.0;
    var valid=true;
    var flat_tile=true;
    let room=i32(relief_window.origin.y+config.y)-h;
    let scroll_top=(relief_window.origin.w&1u)!=0u;
    // Bilateral opposite-pair relief filter: smooths continuous natural slopes up
    // to ~68 deg (where opposite pairs cancel and second differences stay small)
    // while keeping vertical cliffs, non-earth walls, overhangs, and sharp blast
    // crater rims crisp. Zero extra buffer loads (40 opposite pairs = 80 taps).
    for(var dz=0;dz<=4;dz++) {
        let dx_start=select(-4,1,dz==0);
        for(var dx=dx_start;dx<=4;dx++) {
            let cheb=u32(max(abs(dx),dz));
            let at_p=vec2<u32>(vec2<i32>(v+dims)+vec2(dx,dz))%dims;
            let at_m=vec2<u32>(vec2<i32>(v+dims)-vec2(dx,dz))%dims;
            let wp=bricks[RAW_HEIGHT+at_p.x+config.x*at_p.y];
            let wm=bricks[RAW_HEIGHT+at_m.x+config.x*at_m.y];
            let nhp=i32(wp&65535u);
            let nhm=i32(wm&65535u);
            let dp=nhp-h;
            let dm=nhm-h;
            flat_tile=flat_tile && dp==0 && dm==0;
            let ok_p=nhp!=0 && abs(dp)<=20;
            let ok_m=nhm!=0 && abs(dm)<=20;
            if !ok_p || !ok_m {
                min_zero_dist=min(min_zero_dist,cheb);
                if cheb<=1u {valid=false;}
            }
            let w=f32((5-abs(dx))*(5-dz));
            if ok_p && ok_m {
                let sec=abs(dp+dm);
                if cheb==1u {
                    curv1=max(curv1,sec);
                    let sp=(wp&0x100000u)!=0u;
                    let sm=(wm&0x100000u)!=0u;
                    if sp!=sm || sp!=centre_scar {scar_edge=true;}
                } else if cheb==2u {
                    if sign(dp)==sign(dm) {
                        curv2_sym=max(curv2_sym,sec);
                    } else {
                        curv2=max(curv2,sec);
                    }
                    if ((wp^wm)&0x100000u)!=0u {scar_edge=true;}
                }
                let step_jump=min(sec,max(abs(dp),abs(dm)));
                let pair_w=select(1.0-smoothstep(6.0,9.0,f32(step_jump)),1.0,cheb<=2u);
                // The streaming ceiling can censor just one member of a
                // symmetric pair. Neither member should then tilt the fit.
                let pw=select(w*pair_w,0.0,scroll_top && max(dp,dm)==room);
                sum+=pw*f32(dp+dm);
                mass+=2.0*pw;
            } else if ok_p {
                sum+=w*f32(dp);
                mass+=w;
            } else if ok_m {
                sum+=w*f32(dm);
                mass+=w;
            }
        }
    }
    var zero_taper=1.0;
    if min_zero_dist<=2u {zero_taper=0.0;}
    else if min_zero_dist==3u {zero_taper=0.25;}
    else if min_zero_dist==4u {zero_taper=0.65;}
    // Smooth convex natural ridge crests (sign(dp)==sign(dm) && !scar_edge) damp
    // curv2 to 0.60x so steep_taper stays active across granite ridge crests while
    // 90-deg vertical cliffs, engineered walls, and blast scar rims stay crisp.
    let curv2_eff=max(f32(curv2),f32(curv2_sym)*select(0.60,1.0,scar_edge));
    var curv=max(f32(curv1)*1.25,curv2_eff);
    if scar_edge {
        curv+=max(0.0,curv-4.5)*0.5;
    }
    let steep_taper=1.0-smoothstep(5.5,9.5,curv);
    var delta=clamp(sum/max(mass,1.0),-2.9,2.9)*min(zero_taper,steep_taper);
    // A clipped sample is only a lower bound. Near the upper Y plane,
    // a symmetric average would fold a rising face into a horizontal lid.
    // Extrapolate the last two measured heights along the downhill rays.
    // No new surface is added above the window, only the end coefficients
    // of the spline change. Do not extrapolate cliffs or damaged rims.
    if scroll_top && valid && !flat_tile && room==0 && !scar_edge {
        var rise=0.0;
        var count=0.0;
        for(var k=0u;k<9u;k++) {
            if k==4u {continue;}
            let row=k/3u;
            let d=vec2<i32>(i32(k-3u*row)-1,i32(row)-1);
            let a=vec2<u32>(vec2<i32>(v+dims)+d)%dims;
            let b=vec2<u32>(vec2<i32>(v+dims)+2*d)%dims;
            let c=vec2<u32>(vec2<i32>(v+dims)+3*d)%dims;
            let r1=h-i32(bricks[RAW_HEIGHT+a.x+config.x*a.y]&65535u);
            let r2=h-i32(bricks[RAW_HEIGHT+b.x+config.x*b.y]&65535u);
            let r3=h-i32(bricks[RAW_HEIGHT+c.x+config.x*c.y]&65535u);
            if r2>0 && r3>r2 && r3<19 {
                let add=select(2*r3-3*r2,r2-2*r1,r1>0);
                rise+=clamp(f32(add),0.,3.8);
                count+=1.0;
            }
        }
        delta=rise/max(count,1.)*zero_taper;
    }
    let encoded=u32(round(delta*128.0+512.0))<<21u;
    bricks[FIT_HEIGHT+id]=select(0u,centre|encoded|select(0u,0x80000000u,flat_tile),valid);
}
