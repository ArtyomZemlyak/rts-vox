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
fn column_material(v:vec2<u32>,y:u32)->u32 {
    let i=v.x+config.x*((y%config.y)+config.y*v.y);
    return (terrain[i>>3u]>>((i&7u)*4u))&15u;
}
fn soil(m:u32)->bool {return m==1u || (m>=6u && m<=8u) || m==13u || m==14u || m==16u;}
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
    var top=y_ceil;
    var word=0u;
    while top>wy {
        let y=top-1u;
        let fine=config.xyz>>vec3(3u);
        let id=(v.x>>3u)+fine.x*(((y%config.y)>>3u)+fine.y*(v.y>>3u));
        let height=(bricks[id]>>8u)&255u;
        if height<(y&7u)+1u {top=(y&~7u)+height;continue;}
        let m=column_material(v,y);
        if m!=0u {atomicMax(&top_all,top);}
        if m!=0u && m!=15u {
            atomicMax(&top_static,top);
            if soil(m) && top<65536u && supported_soil(v,y,wy) {
                let old=bricks[at];
                let dims_xz=config.xz;
                let q_xz=(v+dims_xz-relief_window.origin.xz%dims_xz)%dims_xz;
                let world_xz=relief_window.origin.xz+q_xz;
                let keep_history=all(world_xz>=relief_window.keep.xy) && all(world_xz<relief_window.keep.zw);
                let scar=keep_history && ((top<y_ceil && (old&65535u)>top) || ((old&65535u)==top && (old&0x100000u)!=0u));
                if scar {atomicOr(&tile_scar,0x8000u);}
                word=top|(m<<16u)|select(0u,0x100000u,scar);
            }
            break;
        }
        top=y;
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
    let centre=bricks[RAW_HEIGHT+id];
    let h=i32(centre&65535u);
    let dims=config.xz;
    let q=(v+dims-relief_window.origin.xz%dims)%dims;
    if h==0 || any(q<vec2(4u)) || any(q+vec2(4u)>=dims) {
        bricks[FIT_HEIGHT+id]=0u;return;
    }
    let border_dist=min(min(q.x,q.y),min(dims.x-1u-q.x,dims.y-1u-q.y));
    var min_zero_dist=min(5u,border_dist-2u);
    var lo2=h;var hi2=h;
    var sum=0.0;var mass=0.0;var valid=true;var flat_tile=true;
    for(var dz=-4;dz<=4;dz++) {
        for(var dx=-4;dx<=4;dx++) {
            let cheb=u32(max(abs(dx),abs(dz)));
            let at=vec2<u32>(vec2<i32>(v+dims)+vec2(dx,dz))%dims;
            let nh=i32(bricks[RAW_HEIGHT+at.x+config.x*at.y]&65535u);
            let d=nh-h;
            flat_tile=flat_tile && d==0;
            if nh==0 {
                min_zero_dist=min(min_zero_dist,cheb);
                if cheb<=1u {valid=false;}
                continue;
            }
            if cheb<=2u {
                lo2=min(lo2,nh);
                hi2=max(hi2,nh);
            }
            if abs(d)>16 {
                min_zero_dist=min(min_zero_dist,cheb);
                if cheb<=1u {valid=false;}
                continue;
            }
            let w=f32((5-abs(dx))*(5-abs(dz)));
            sum+=w*f32(d);mass+=w;
        }
    }
    var zero_taper=1.0;
    if min_zero_dist<=2u {zero_taper=0.0;}
    else if min_zero_dist==3u {zero_taper=0.25;}
    else if min_zero_dist==4u {zero_taper=0.65;}
    let steep_taper=1.0-smoothstep(7.0,10.0,f32(hi2-lo2));
    let delta=clamp(sum/max(mass,1.0),-2.9,2.9)*min(zero_taper,steep_taper);
    let encoded=u32(round(delta*128.0+512.0))<<21u;
    bricks[FIT_HEIGHT+id]=select(0u,centre|encoded|select(0u,0x80000000u,flat_tile),valid);
}
