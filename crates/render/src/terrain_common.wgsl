// Shared by the voxel depth/normal prepass and colour/volume pass.
struct EnergySource { energy:vec4<f32>, beam:vec4<f32>, weapon:vec4<f32>, control:vec4<f32> };
struct Params {
    world_from_clip: mat4x4<f32>, camera: vec4<f32>, origin: vec4<f32>, source: vec4<f32>,
    control: vec4<f32>, chemistry: vec4<f32>, charge: vec4<f32>, terrain: vec4<f32>,
    terrain_origin: vec4<f32>,
    clip_from_world: mat4x4<f32>, sun: vec4<f32>, sky: vec4<f32>,
    energy:vec4<f32>, beam:vec4<f32>, weapon:vec4<f32>, look:vec4<f32>, distant:vec4<f32>, distant_bounds:vec4<f32>,
    energy_count:vec4<f32>, energy_sources:array<EnergySource,24>,
    terrain_wrap:vec4<f32>,
    section:vec4<f32>,
    gi_knobs:vec4<f32>,
    key_rgb:vec4<f32>, world_quality:vec4<f32>, ripples:array<vec4<f32>,8>,
    pressure:array<vec4<f32>,8>, pressure_age:array<vec4<f32>,2>,
    terrain_pbr:vec4<f32>, sky_sh:array<vec4<f32>,7>,
    survey_grid:vec4<f32>, survey_apron:vec4<f32>,
    light_meter:vec4<f32>,
    stable_from_clip:mat4x4<f32>, previous_from_clip:mat4x4<f32>,
};
@group(0) @binding(3) var<uniform> p: Params;
@group(0) @binding(5) var<storage, read> terrain: array<u32>;
@group(0) @binding(7) var<storage, read> bricks: array<u32>;
// Overcast already has a softer key and diffuse sky (world_light.rs).
// Without a shared projector, preserve uniform direct light on every path.
// 0.41 is the fully overcast endpoint used by overcast_damp.
fn analytic_cloud_shadows()->bool {
    return p.world_quality.x<=0.5 || p.key_rgb.w<0.41;
}

const DISTANT_MIP_BASE: u32 = 624000u;
fn wrap_voxel(q:vec3<u32>,dims:vec3<u32>)->vec3<u32> {
    // Callers have already proved q lies in [origin, origin+dims).
    // Adding the prewrapped origin gives [0, 2*dims); one subtraction
    // replaces dynamic integer division at every step of every shadow ray.
    let relative=q-vec3<u32>(p.terrain_origin.xyz)+vec3<u32>(p.terrain_wrap.xyz);
    return select(relative,relative-dims,relative>=dims);
}
fn octant_bit_set(word:u32,oct:vec3<u32>)->bool {
    let bit=oct.x+2u*(oct.y+2u*oct.z);
    return ((word>>(16u+bit))&1u)!=0u;
}
struct BrickStep { empty:bool, low:vec3<f32>, high:vec3<f32> };
fn brick_step(q:vec3<i32>)->BrickStep {
    let qf=vec3<f32>(q);
    let occupied=BrickStep(false,qf,qf+vec3(1.0));
    let dims=vec3<u32>(p.terrain.xyz);let lo=vec3<i32>(p.terrain_origin.xyz);
    if any(dims==vec3(0u)) || any((dims&vec3(7u))!=vec3(0u)) ||
       any(lo<vec3(0)) || any((vec3<u32>(lo)&vec3(7u))!=vec3(0u)) {return occupied;}
    if any(q<lo) || any(q>=lo+vec3<i32>(dims)) {return occupied;}
    let wrapped=wrap_voxel(vec3<u32>(q),dims);
    let fine=dims>>vec3(3u);
    let b8_lo=vec3<i32>(floor(qf/8.0))*8;
    if all((dims&vec3(31u))==vec3(0u)) {
        let coarse=dims>>vec3(5u);let b32=wrapped>>vec3(5u);
        let cw=bricks[fine.x*fine.y*fine.z+b32.x+coarse.x*(b32.y+coarse.y*b32.z)];
        let c_ceil=i32((cw>>8u)&0xffu);
        let c32_lo=vec3<i32>(floor(qf/32.0))*32;
        if (u32(lo.y)&31u)==0u {
            if c_ceil==0 {
                let l=vec3<f32>(c32_lo);return BrickStep(true,l,l+vec3(32.0));
            }
            if q.y>=c32_lo.y+c_ceil {
                return BrickStep(true,vec3<f32>(f32(c32_lo.x),f32(c32_lo.y+c_ceil),f32(c32_lo.z)),vec3<f32>(c32_lo+vec3(32)));
            }
            let c_min=i32(cw&0xffu);
            if q.y<c32_lo.y+c_min {
                return BrickStep(true,vec3<f32>(c32_lo),vec3<f32>(f32(c32_lo.x+32),f32(c32_lo.y+c_min),f32(c32_lo.z+32)));
            }
        }
        if (u32(lo.y)&15u)==0u {
            let oct16=(wrapped>>vec3(4u))&vec3(1u);
            if !octant_bit_set(cw,oct16) {
                let b16_lo=floor(qf/16.0)*16.0;return BrickStep(true,b16_lo,b16_lo+vec3(16.0));
            }
        }
    }
    let b8=wrapped>>vec3(3u);
    let fw=bricks[b8.x+fine.x*(b8.y+fine.y*b8.z)];
    let f_ceil=i32((fw>>8u)&0xffu);
    if f_ceil==0 {
        let l=vec3<f32>(b8_lo);return BrickStep(true,l,l+vec3(8.0));
    }
    if q.y>=b8_lo.y+f_ceil {
        return BrickStep(true,vec3<f32>(f32(b8_lo.x),f32(b8_lo.y+f_ceil),f32(b8_lo.z)),vec3<f32>(b8_lo+vec3(8)));
    }
    let f_min=i32(fw&0xffu);
    if q.y<b8_lo.y+f_min {
        return BrickStep(true,vec3<f32>(b8_lo),vec3<f32>(f32(b8_lo.x+8),f32(b8_lo.y+f_min),f32(b8_lo.z+8)));
    }
    let oct4=(wrapped>>vec3(2u))&vec3(1u);
    if !octant_bit_set(fw,oct4) {
        let b4_lo=floor(qf/4.0)*4.0;return BrickStep(true,b4_lo,b4_lo+vec3(4.0));
    }
    return occupied;
}
struct In { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> };
fn packed_material(q: vec3<i32>) -> vec2<u32> {
    let dims=vec3<i32>(p.terrain.xyz);
    let lo=vec3<i32>(p.terrain_origin.xyz);
    if any(q<lo) || any(q>=lo+dims) {return vec2(0u);}
    let m=wrap_voxel(vec3<u32>(q),vec3<u32>(dims));
    let i=m.x+u32(dims.x)*(m.y+u32(dims.y)*m.z);
    let word=terrain[i/8u];
    return vec2(word,(word>>((i&7u)*4u))&15u);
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

// Camera and sun use both masks. Sky and bounce ignore only replaced trees.
// Volumes and physics keep raw occupancy.
fn visible_material(q:vec3<i32>, material:u32)->u32 {
    if canopy_cell(vec2<u32>(q.xz),material) {return 0u;}
    if p.terrain.w<0.5 || p.world_quality.x<0.5 || material<2u || material==15u {return material;}
    let dims=vec3<u32>(p.terrain.xyz);
    let cell=wrap_voxel(vec3<u32>(q),dims);
    let b=cell>>vec3(3u);
    let index=b.x+(dims.x>>3u)*(b.y+(dims.y>>3u)*b.z);
    let addr=bricks[4387200u+index];
    if addr==0u {return material;}
    let bit=(cell.x&7u)+8u*((cell.y&7u)+8u*(cell.z&7u));
    return select(material,0u,(bricks[4387200u+addr+(bit>>5u)]&(1u<<(bit&31u)))!=0u);
}
// The streaming window is intentionally parked at strategic scale. It
// must not carve a hole in the distant field, even when it contains
// valid data from a previous view. Distant depth and shadow tests
// have to agree about which representation owns each position.
fn overview_only()->bool {
    return p.terrain.w< -0.5 && p.distant.w>0.5;
}
fn local_contains(pos:vec3<f32>)->bool {
    return !overview_only() && all(pos>=p.terrain_origin.xyz) && all(pos<p.terrain_origin.xyz+p.terrain.xyz);
}
fn local_contains_safe(pos:vec3<f32>)->bool {
    return !overview_only() && all(pos>=p.terrain_origin.xyz+vec3(0.25)) && all(pos<p.terrain_origin.xyz+p.terrain.xyz-vec3(0.25));
}
fn distant_word(q:vec2<u32>,span:u32)->vec2<u32> {
    let wide=p.distant_bounds.y>255.0;
    let stride=select(4u,8u,wide);
    let i=u32(p.distant_bounds.w)+(q.x+u32(p.distant.x)*q.y)*stride+span*select(1u,2u,wide);
    let word=terrain[i];
    if wide {return vec2(word,terrain[i+1u]);}
    return vec2((word&255u)|(((word>>8u)&255u)<<16u),
        ((word>>16u)&15u)|(((word>>20u)&15u)<<4u)|((word>>24u)<<8u));
}
fn span_material(word:vec2<u32>,y:f32)->u32 {
    return select(word.y&15u,(word.y>>4u)&15u,y>=f32((word.y>>8u)&65535u));
}
fn raw_material(q:vec3<i32>)->u32 {
    if local_contains(vec3<f32>(q)) {return packed_material(q).y;}
    if p.distant.w<0.5 || any(q<vec3(0)) || any(vec3<f32>(q)>=p.distant_bounds.xyz) {return 0u;}
    let max_cell=max(vec2<u32>(p.distant.xy),vec2(1u))-vec2(1u);
    let cell=min(vec2<u32>(vec2<f32>(q.xz)/max(p.distant.z,1.0)),max_cell);
    for(var i=0u;i<4u;i++) {
        let word=distant_word(cell,i);
        if word.x==0u {break;}
        if q.y>=i32(word.x&65535u) && q.y<i32(word.x>>16u) {return span_material(word,f32(q.y));}
    }
    return 0u;
}
// Set only by winning terrain fragments. Zero belongs to mesh or sky.
@group(0) @binding(21) var surface_id:texture_2d<u32>;
fn surface_material(pixel:vec2<i32>)->u32 {
    return textureLoad(surface_id,pixel,0).x & 15u;
}
struct TerrainHit { t:f32, normal:vec3<f32>, material:u32 };
fn trace_local_voxel(ro:vec3<f32>,rd:vec3<f32>,limit:f32,shadow:bool,actors:bool)->TerrainHit {
    if overview_only() {return TerrainHit(limit,vec3(0.,1.,0.),0u);}
    let inv=1.0/select(vec3(1e-30),rd,rd!=vec3(0.0));
    let aa=(p.terrain_origin.xyz-ro)*inv;
    let bb=(p.terrain_origin.xyz+p.terrain.xyz-ro)*inv;
    let a=min(aa,bb);let b=max(aa,bb);
    var end=min(limit,min(b.x,min(b.y,b.z)));
    var entry_y=a.y;
    let top=p.terrain_origin.w;
    if (rd.y>0.0) {
        end=min(end,(top-ro.y)*inv.y);
    } else if (ro.y+rd.y*max(0.0,max(a.x,max(a.y,a.z)))>top) {
        entry_y=max(entry_y,(top-ro.y)*inv.y);
    }
    let raw_entry=max(a.x,max(entry_y,a.z));
    let started_inside=raw_entry<=0.0;
    var t=max(0.0,raw_entry);
    var normal=vec3(0.0,1.0,0.0);
    if !started_inside {
        if a.x>=entry_y && a.x>=a.z {normal=vec3(-sign(rd.x),0.0,0.0);}
        else if entry_y>=a.z {normal=vec3(0.0,-sign(rd.y),0.0);}
        else {normal=vec3(0.0,0.0,-sign(rd.z));}
    }
    for(var j=0;j<1050;j++) {
        let rem=end-t;
        if rem<=1e-4 {break;}
        let pos=ro+rd*(t+min(0.001,0.5*rem));let q=vec3<i32>(floor(pos));
        let skip=brick_step(q);
        var low=skip.low;var high=skip.high;
        if !skip.empty {
            let packed=packed_material(q);
            let m=visible_material(q,packed.y);
            // 15 is the render-only occupancy of a PBR unit, used just for shadows.
            if m>0u && (m!=15u || actors) {
                if j==0 && started_inside && !shadow {normal=-rd;}
                return TerrainHit(t,normal,m);
            }
            if packed.x==0u && (u32(p.terrain.x)&7u)==0u {
                low.x=floor(low.x/8.0)*8.0;high.x=low.x+8.0;
            }
        }
        let face=select(low,high,rd>vec3(0.0));
        let dist=select((face-pos)*inv,vec3(1e30),rd==vec3(0.0));
        let d=max(0.002,min(dist.x,min(dist.y,dist.z)));
        normal=vec3(0.0);
        if dist.x<=dist.y && dist.x<=dist.z {normal.x=-sign(rd.x);}
        else if dist.y<=dist.z {normal.y=-sign(rd.y);} else {normal.z=-sign(rd.z);}
        t+=d+0.002;
    }
    return TerrainHit(limit,normal,0u);
}

struct DistantSkip {
    kind:u32,
    t:f32,
    q:vec2<i32>,
};

// The maximum offset of a B-spline patch is bounded by the largest
// neighbouring rise times 1 - bw(t).y*bw(s).y <= 3/4. The measured
// canyon has continuous steep beds up to eight column widths high.
// Use the same conservative bound for tile skipping and span rejection.
fn distant_headroom(edge:f32)->f32 {
    // The tile skipper cannot see the per-column continuity bit yet.
    // Match the 3/4 bound below even for the first ray entering a rock.
    if p.world_quality.z==1. && p.distant_bounds.y>255. && p.survey_grid.x>0. {
        return edge*6.;
    }
    return edge*select(3.5,6.0,p.world_quality.z>1.5);
}

// Exact integer Amanatides-Woo tile skipper: advances `q` across the exiting
// tile face without reconstructing `q` from `floor((ro + rd * t) / edge)`,
// eliminating 1-ULP f32 stalls on axis-grazing rays (|rd.x| or |rd.z| < 0.054).
fn distant_tile_step(
    ro:vec3<f32>,
    rd:vec3<f32>,
    inv:vec3<f32>,
    t:f32,
    q:vec2<i32>,
    step_xz:vec2<i32>,
    edge:f32,
    tile_cols:i32,
    cols_i:vec2<i32>,
    mip_word:u32,
)->DistantSkip {
    let qt=q/tile_cols;
    let q_lo=qt*tile_cols;
    let q_hi=min(q_lo+vec2(tile_cols),cols_i);
    let tile_lo=vec2<f32>(q_lo)*edge;
    let tile_hi=min(vec2<f32>(q_hi)*edge,p.distant_bounds.xz);
    let exit_x=select(tile_lo.x,tile_hi.x,rd.x>0.0);
    let exit_z=select(tile_lo.y,tile_hi.y,rd.z>0.0);
    let far_x=select(1e30,(exit_x-ro.x)*inv.x,rd.x!=0.0);
    let far_z=select(1e30,(exit_z-ro.z)*inv.z,rd.z!=0.0);
    let tile_exit=min(far_x,far_z);

    var do_exit=(mip_word>>16u)==0u;
    var ty_target=-1.0;
    if !do_exit {
        let pos_y=ro.y+rd.y*t;
        let max_y=f32(mip_word>>16u)+select(0.0,distant_headroom(edge),p.world_quality.x>0.5);
        if pos_y>max_y+0.01 {
            if rd.y>=0.0 {
                do_exit=true;
            } else {
                let ty=(max_y-ro.y)*inv.y;
                if ty>=tile_exit {do_exit=true;} else if ty>t+0.005 {ty_target=ty;}
            }
        } else {
            let min_y=f32(mip_word&0xffffu);
            if pos_y<min_y-0.01 {
                if rd.y<=0.0 {
                    do_exit=true;
                } else {
                    let ty=(min_y-ro.y)*inv.y;
                    if ty>=tile_exit {do_exit=true;} else if ty>t+0.005 {ty_target=ty;}
                }
            }
        }
    }
    if do_exit {
        let next_t=max(t,tile_exit);
        var nq=q;
        let q_max=q_hi-vec2(1);
        if far_x<far_z {
            nq.x=select(q_lo.x-1,q_hi.x,rd.x>0.0);
            let cz=clamp(i32(floor((ro.z+rd.z*next_t)/edge)),q_lo.y,q_max.y);
            nq.y=select(select(min(q.y,cz),max(q.y,cz),step_xz.y>0),q.y,step_xz.y==0);
        } else if far_z<far_x {
            nq.y=select(q_lo.y-1,q_hi.y,rd.z>0.0);
            let cx=clamp(i32(floor((ro.x+rd.x*next_t)/edge)),q_lo.x,q_max.x);
            nq.x=select(select(min(q.x,cx),max(q.x,cx),step_xz.x>0),q.x,step_xz.x==0);
        } else {
            nq.x=select(q_lo.x-1,q_hi.x,rd.x>0.0);
            nq.y=select(q_lo.y-1,q_hi.y,rd.z>0.0);
        }
        return DistantSkip(1u,next_t,nq);
    }
    if ty_target>0.0 {
        let q_max=q_hi-vec2(1);
        let cx=clamp(i32(floor((ro.x+rd.x*ty_target)/edge)),q_lo.x,q_max.x);
        let cz=clamp(i32(floor((ro.z+rd.z*ty_target)/edge)),q_lo.y,q_max.y);
        let nx=select(select(min(q.x,cx),max(q.x,cx),step_xz.x>0),q.x,step_xz.x==0);
        let nz=select(select(min(q.y,cz),max(q.y,cz),step_xz.y>0),q.y,step_xz.y==0);
        return DistantSkip(2u,ty_target,vec2(nx,nz));
    }
    return DistantSkip(0u,t,q);
}

// Get the highest interface at or above k after removing the runs
// replaced by tree meshes. There may be a roof, a ledge or a second
// canopy between that mesh and the floor. Runs have distinct bounds.
fn visible_run(q:vec2<u32>,k:u32,base:vec2<u32>)->vec2<u32> {
    let centre=vec2<u32>((vec2<f32>(q)+.5)*p.distant.z);
    if p.distant_bounds.y>255.0 {
        // The last run is stored in each material word. A single
        // natural run never has to fetch another word from the atlas.
        var slot=(base.y>>24u)&3u;
        for(var i=0u;i<3u;i++) {
            if slot<=k {break;}
            let upper=distant_word(q,slot);
            if !canopy_cell(centre,(upper.y>>4u)&15u) {return upper;}
            slot-=1u;
        }
    } else {
        // Compact columns have no index, only a contiguous prefix.
        var last=base;
        for(var i=k+1u;i<4u;i++) {
            let next=distant_word(q,i);
            if next.x==0u {break;}
            if !canopy_cell(centre,(next.y>>4u)&15u) {last=next;}
        }
        if last.x!=base.x {return last;}
    }
    if canopy_cell(centre,(base.y>>4u)&15u) {return vec2(0u);}
    return base;
}

fn distant_surface(q:vec2<u32>)->vec2<u32> {
    return visible_run(q,0u,distant_word(q,0u));
}

// The first five bits cover all ordinary cuts. A saturated prefix
// borrows the same spare bits from the three other material words.
// No extra reads for an untouched surface or a shallow cut.
fn distant_loss(q:vec2<i32>,y:f32)->f32 {
    if any(q<vec2(0)) || any(q>=vec2<i32>(p.distant.xy)) {return 0.;}
    let cell=vec2<u32>(q);
    let pair=distant_word(cell,0u);
    var steps=(pair.y>>26u)&31u;
    if steps==0u {return 0.;}
    if steps==31u {
        for(var i=1u;i<4u;i++) {
            let more=(distant_word(cell,i).y>>26u)&31u;
            steps+=more<<(5u*(i-1u));
        }
    }
    let dy=y-f32(pair.x>>16u);
    let gap=max(-dy,dy-2.*f32(steps));
    return 1.-smoothstep(3.,10.,gap);
}

fn distant_natural(m:u32)->bool {return m==1u || (m>=6u && m<=9u) || m==11u || m==14u;}

// The near DDA covers props, foliage and the exact local volume. A ridge
// can occlude the solar disk hundreds of metres beyond that local reach.
// Sample the updated, solid, bottom-connected run only. Never promote a
// detached bridge, a tree or a moving vehicle to a distant mountain.
// Intervals grow in world space. A failed sample is not a permanent cache.
fn ridge_sun(ro: vec3<f32>, sun: vec3<f32>, after: f32) -> f32 {
    if p.world_quality.x < .5 || p.distant.w < .5 || p.survey_grid.x <= 0.
        || p.distant_bounds.y <= 255. || sun.y < .025 || p.distant.z < 1. {
        return 1.;
    }
    let extent = p.distant_bounds.xyz;
    let edge = p.distant.z;
    let limit = min(6000., (extent.y - ro.y) / sun.y);
    let cols = vec2<u32>(p.distant.xy);
    var t = after + edge;
    var visibility = 1.;
    for (var hop = 0u; hop < 32u; hop++) {
        if t >= limit { break; }
        let pos = ro + sun * t;
        if any(pos.xz < vec2(0.)) || any(pos.xz >= extent.xz) { break; }
        let cell = vec2<u32>(pos.xz / edge);
        if any(cell >= cols) { break; }
        let run = distant_word(cell, 0u);
        let roof = f32(run.x >> 16u);
        let bias = .38 * edge;
        let y = pos.y + bias;
        let width = max(.42 * edge, .003 * t);
        if (run.x & 65535u) == 0u && roof > y - width
            && distant_natural(span_material(run, min(roof-1., y))) {
            visibility = min(visibility, smoothstep(-width, width, y - roof));
            if visibility <= .001 { return 0.; }
        }
        t *= 1.084;
    }
    return visibility;
}

// A damaged height patch must remain distinguishable from pristine
// ground. Above the first upland band the local volume moves in Y.
// Allow a supported, open cut to join its neighbours during that handoff.
// A second solid run, buried span, flat-range cut or compact map retains
// the original shelf and sheer-edge vetoes in distant_cap.
fn cap_continuity(w:vec2<u32>)->bool {
    if (w.y&0x80000000u)!=0u {return true;}
    if p.world_quality.z<=1.5 || p.distant.w<=1.5 || p.distant_bounds.y<=255. || p.terrain_wrap.w<=0. {
        return false;
    }
    let elevated=f32(w.x>>16u)>=p.terrain_wrap.w-1.+64.;
    return elevated && (w.x&65535u)==0u && (w.y&0x03000000u)==0u && (w.y&0x7c000000u)!=0u;
}

// A level quarry shelf and a hit on level ground used to take the same
// box-intersection fallback. Only relax that veto if the actual loss marks
// describe an open patch of soil on one original slope. No bridge, second
// solid interval, isolated shaft, building foundation or extreme drop.
fn exposed_bowl(q:vec2<u32>,edge:f32)->bool {
    if p.distant_bounds.y<=255. || edge<=0. {return false;}
    var low=65536.;
    var high=0.;
    var count=0u;
    var rows=0u;
    var cols=0u;
    for(var i=0u;i<9u;i++) {
        let cell=q+vec2(i%3u,i/3u)-vec2(1u);
        let w=distant_word(cell,0u);
        if (w.x&65535u)!=0u || (w.y&0x03000000u)!=0u {return false;}
        let steps=(w.y>>26u)&31u;
        // The continuation represents more than six metres of excavation.
        // Leave deep shafts to the exact solid interval.
        if steps==31u {return false;}
        if steps!=0u {
            count+=1u;
            rows|=1u<<(i/3u);
            cols|=1u<<(i%3u);
        }
        let before=f32((w.x>>16u)+2u*steps);
        low=min(low,before);
        high=max(high,before);
    }
    return count>=3u && (rows&(rows-1u))!=0u && (cols&(cols-1u))!=0u
        && high-low<=max(3.,1.6*edge);
}

// Fit only the exposed natural interface. The solids must overlap below
// both caps, so a nearby roof across a void cannot become a slope.
fn distant_cap(q:vec2<u32>,bottom:f32,top:f32,org:vec3<f32>,rd:vec3<f32>,span:f32,material:u32,supported:bool)->TerrainHit {
    let edge=p.distant.z;
    var continuous=supported;
    let bed=supported && material==6u && p.world_quality.z==1.
        && p.distant_bounds.y>255. && p.survey_grid.x>0.;
    var steep_bed=false;
    let fallback=TerrainHit(-2.0,vec3(0.0),0u);
    var h:mat3x3<f32>;var low=0.0;var high=0.0;
    for(var i=0u;i<9u;i++) {
        if i==4u {h[1][1]=0.0;continue;}
        let w=distant_surface(q+vec2(i%3u,i/3u)-vec2(1u));
        continuous=continuous && cap_continuity(w);
        let y=f32(w.x>>16u);
        let dh=(y-top)/edge;
        let base=f32(w.x&65535u);
        if abs(dh)>select(4.5,8.0,p.world_quality.z>1.5) {
            if !bed || abs(dh)>8.0 {return fallback;}
            steep_bed=true;
        }
        if !distant_natural((w.y>>4u)&15u) || !distant_natural(w.y&15u)
            || y-base<2.0*edge || min(y,top)-max(base,bottom)<edge {return fallback;}
        h[i/3u][i%3u]=dh;low=min(low,dh);high=max(high,dh);
    }
    // Bilateral continuity check: allow smooth steep slopes and convex alpine
    // ridge crests within the supported envelope, vetoing only asymmetric sheer cliffs where
    // an opposite pair jumps sharply on one side with high curvature.
    // A single missing tag anywhere in the footprint keeps the old cap.
    if steep_bed && !continuous {return fallback;}
    let c_x=abs(h[1][0]+h[1][2]);
    let c_z=abs(h[0][1]+h[2][1]);
    // Exposed cut rims can be much shorter than a quarry cliff. Keep a
    // step against a level shelf sharp on both sides, without rejecting
    // a continuous incline or a convex ridge with two descending flanks.
    let shelf_x=c_x>=1.5 && min(abs(h[1][0]),abs(h[1][2]))<0.125;
    let shelf_z=c_z>=1.5 && min(abs(h[0][1]),abs(h[2][1]))<0.125;
    let c_d1=abs(h[0][0]+h[2][2]);
    let c_d2=abs(h[0][2]+h[2][0]);
    let sheer_x=abs(h[1][0]-h[1][2])>3.5 && c_x>3.8;
    let sheer_z=abs(h[0][1]-h[2][1])>3.5 && c_z>3.8;
    let sheer_d1=abs(h[0][0]-h[2][2])>3.5 && c_d1>3.8;
    let sheer_d2=abs(h[0][2]-h[2][0])>3.5 && c_d2>3.8;
    // A regular shelf stays sharp. A measured bowl has a smooth lip on
    // the same support on both sides. The overlap and rise guards above
    // are mandatory in either case, including rays from the shadow pass.
    if !continuous && (shelf_x || shelf_z || sheer_x || sheer_z || sheer_d1 || sheer_d2) {
        if !exposed_bowl(q,edge) {return fallback;}
    }
    let off=org/edge-vec3(f32(q.x),top/edge,f32(q.y));
    let entry=patch_hit(off,rd,span/edge,h,low,high,material|16u);
    if entry.material==0u {return entry;}
    return TerrainHit(entry.t*edge,entry.normal,entry.material);
}

fn trace_distant(ro:vec3<f32>,rd:vec3<f32>,limit:f32)->TerrainHit {
    let miss=TerrainHit(limit,vec3(0.0,1.0,0.0),0u);
    if p.distant.w<0.5 {return miss;}
    let inv=1.0/select(vec3(1e-30),rd,rd!=vec3(0.0));
    let a=min(-ro*inv,(p.distant_bounds.xyz-ro)*inv);
    let b=max(-ro*inv,(p.distant_bounds.xyz-ro)*inv);
    var t=max(0.0,max(a.x,max(a.y,a.z)));
    var end=min(limit,min(b.x,min(b.y,b.z)));
    if t>=end {return miss;}
    let edge=p.distant.z;
    let cols=vec2<u32>(p.distant.xy);
    let cols_i=vec2<i32>(cols);
    if any(cols_i<=vec2(0)) {return miss;}
    let l0_dims=(cols+vec2(3u))>>vec2(2u);
    let l1_dims=(l0_dims+vec2(3u))>>vec2(2u);
    let l1_base=DISTANT_MIP_BASE+l0_dims.x*l0_dims.y;
    let has_mip=cols.x>0u && cols.y>0u && arrayLength(&bricks)>=l1_base+l1_dims.x*l1_dims.y;
    let step_xz=vec2<i32>(
        select(select(-1,1,rd.x>0.0),0,rd.x==0.0),
        select(select(-1,1,rd.z>0.0),0,rd.z==0.0),
    );
    let init_pos=ro+rd*(t+min(0.004,0.5*(end-t)));
    var q=clamp(vec2<i32>(floor(init_pos.xz/edge)),vec2(0),cols_i-vec2(1));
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
            continue;
        }
        if has_mip {
            let q1=vec2<u32>(q)>>vec2(4u);
            let w1=bricks[l1_base+q1.x+l1_dims.x*q1.y];
            let s1=distant_tile_step(ro,rd,inv,t,q,step_xz,edge,16,cols_i,w1);
            if s1.kind==1u {t=s1.t;q=s1.q;continue;}
            if s1.kind==2u {t=s1.t;q=s1.q;}
            if t>=end-1e-4 {break;}
            let q0=vec2<u32>(q)>>vec2(2u);
            let w0=bricks[DISTANT_MIP_BASE+q0.x+l0_dims.x*q0.y];
            let s0=distant_tile_step(ro,rd,inv,t,q,step_xz,edge,4,cols_i,w0);
            if s0.kind==1u {t=s0.t;q=s0.q;continue;}
            if s0.kind==2u {t=s0.t;q=s0.q;}
            if t>=end-1e-4 {break;}
        }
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
fn distant_can_precede(ro:vec3<f32>,rd:vec3<f32>,close:TerrainHit)->bool {
    if p.distant.w<0.5 {return false;}
    if close.material==0u {return true;}
    let hit_pos=ro+rd*close.t;
    if local_contains_safe(ro) && local_contains_safe(hit_pos) {return false;}
    if rd.y<-0.00001 && ro.y>=p.distant_bounds.y {
        let t_top=(p.distant_bounds.y-ro.y)/rd.y;
        if t_top>=close.t {return false;}
        if local_contains_safe(ro+rd*t_top) && local_contains_safe(hit_pos) {return false;}
    }
    return true;
}
fn trace_terrain(ro:vec3<f32>,rd:vec3<f32>,limit:f32,shadow:bool)->TerrainHit {
    let close=trace_local(ro,rd,limit,shadow,shadow);
    if !distant_can_precede(ro,rd,close) {return close;}
    let distant=trace_distant(ro,rd,close.t);
    if distant.material>0u {return distant;}
    return close;
}
fn trace_shadow_voxel(ro:vec3<f32>,rd:vec3<f32>,limit:f32,actors:bool)->bool {
    let close=trace_local_voxel(ro,rd,limit,true,actors);
    if !distant_can_precede(ro,rd,close) {return close.material==0u;}
    let distant=trace_distant(ro,rd,close.t);
    if distant.material>0u {return false;}
    return close.material==0u;
}
fn trace_ground_sun(ro:vec3<f32>,rd:vec3<f32>,limit:f32)->TerrainHit {
    var close:TerrainHit;
    // Bounded elevation-aware near-field smooth relief shadow trace: grazing Dusk
    // rays keep 14 voxels of smooth patch_hit, while Golden/Overcast keep 7.5
    // voxels so steep alpine ridges never cast horizontal raw-voxel self-shadow ledges.
    let near_len=mix(14.0,7.5,smoothstep(0.18,0.55,rd.y));
    if rd.y>=0.0 && limit>near_len {
        let near=trace_local(ro,rd,near_len,true,false);
        if near.material>0u {
            close=near;
        } else {
            let far=trace_local_voxel(ro+rd*near_len,rd,limit-near_len,true,false);
            close=TerrainHit(select(limit,near_len+far.t,far.material>0u),far.normal,far.material);
        }
    } else {
        close=trace_local(ro,rd,limit,true,false);
    }
    if !distant_can_precede(ro,rd,close) {return close;}
    let distant=trace_distant(ro,rd,close.t);
    if distant.material>0u {return distant;}
    return close;
}

fn safe_direction(v:vec3<f32>)->vec3<f32> {
    return v*inverseSqrt(max(dot(v,v),1e-10));
}


@group(0) @binding(23) var water_depth:texture_depth_2d;
fn water_front(pixel:vec2<i32>)->f32 {
    if p.world_quality.w<0.5 {return 0.0;}
    return textureLoad(water_depth,pixel,0);
}
