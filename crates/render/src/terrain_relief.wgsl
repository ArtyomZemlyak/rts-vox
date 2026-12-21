// Two disjoint planes after the distant pyramid. The first is authoritative
// column data, the second is a filtered coefficient, never filtered in place.
@group(0) @binding(5) var<storage,read> relief_tiles:array<u32>;
@group(0) @binding(6) var<uniform> window_origin:vec4<u32>;
const RAW_HEIGHT:u32=1059200u;
const FIT_HEIGHT:u32=2697600u;
const RAW_TILE:u32=4336000u;
const MAX_TILE:u32=4361600u;
var<workgroup> top_static:atomic<u32>;
var<workgroup> top_all:atomic<u32>;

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
fn soil(m:u32)->bool {return m==1u || (m>=6u && m<=8u);}

@compute @workgroup_size(8,8,1)
fn relief_columns(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_id) lane:vec3<u32>) {
    let v=tile_pixel(g.x,lane);
    let at=RAW_HEIGHT+v.x+config.x*v.y;
    if all(lane.xy==vec2(0u)) {
        atomicStore(&top_static,0u);
        atomicStore(&top_all,0u);
    }
    workgroupBarrier();
    var top=window_origin.y+config.y;
    var word=0u;
    while top>window_origin.y {
        let y=top-1u;
        let fine=config.xyz>>vec3(3u);
        let id=(v.x>>3u)+fine.x*(((y%config.y)>>3u)+fine.y*(v.y>>3u));
        let height=(bricks[id]>>8u)&255u;
        if height<(y&7u)+1u {top=(y&~7u)+height;continue;}
        let m=column_material(v,y);
        if m!=0u {atomicMax(&top_all,top);}
        if m!=0u && m!=15u {
            atomicMax(&top_static,top);
            if soil(m) && y>=window_origin.y+3u && top<65536u &&
               soil(column_material(v,y-1u)) && soil(column_material(v,y-2u)) && soil(column_material(v,y-3u)) {
                let old=bricks[at];
                let scar=window_origin.w==0u && ((old&65535u)>top || ((old&65535u)==top && (old&0x100000u)!=0u));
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
        bricks[RAW_TILE+tile]=atomicLoad(&top_static)|(atomicLoad(&top_all)<<16u);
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
        for(var i=0u;i<9u;i++) {
            let at=(tile+tiles+vec2(i%3u,i/3u)-vec2(1u))%tiles;
            let w=bricks[RAW_TILE+at.x+tiles.x*at.y];
            bounds=max(bounds,vec2(w&65535u,w>>16u));
        }
        bricks[MAX_TILE+tile.x+tiles.x*tile.y]=bounds.x|(bounds.y<<16u);
    }
    let centre=bricks[RAW_HEIGHT+id];
    let h=i32(centre&65535u);
    let dims=config.xz;
    let q=(v+dims-window_origin.xz%dims)%dims;
    if h==0 || any(q<vec2(4u)) || any(q+vec2(4u)>=dims) {
        bricks[FIT_HEIGHT+id]=0u;return;
    }
    var sum=0.0;var mass=0.0;var valid=true;var flat_tile=true;
    for(var dz=-4;dz<=4;dz++) {
        for(var dx=-4;dx<=4;dx++) {
            let at=vec2<u32>(vec2<i32>(v+dims)+vec2(dx,dz))%dims;
            let nh=i32(bricks[RAW_HEIGHT+at.x+config.x*at.y]&65535u);
            let d=nh-h;
            flat_tile=flat_tile && d==0;
            if nh==0 || abs(d)>16 {
                if max(abs(dx),abs(dz))<=1 {valid=false;}
                continue;
            }
            let w=f32((5-abs(dx))*(5-abs(dz)));
            sum+=w*f32(d);mass+=w;
        }
    }
    let delta=clamp(sum/max(mass,1.0),-2.9,2.9);
    let encoded=u32(round(delta*128.0+512.0))<<21u;
    bricks[FIT_HEIGHT+id]=select(0u,centre|encoded|select(0u,0x80000000u,flat_tile),valid);
}
