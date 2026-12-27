@group(0) @binding(2) var mesh_depth: texture_depth_2d;
@group(0) @binding(41) var<storage, read> distant_mip: array<u32>;

struct DistantMip6Layout {
    valid: bool,
    d0: vec2<u32>,
    d1: vec2<u32>,
    d2: vec2<u32>,
    d3: vec2<u32>,
    d4: vec2<u32>,
    d5: vec2<u32>,
    o1: u32,
    o2: u32,
    o3: u32,
    o4: u32,
    o5: u32,
};

fn distant_mip6_layout(cols: vec2<u32>) -> DistantMip6Layout {
    let d0 = (cols + vec2(1u)) >> vec2(1u);
    let d1 = (d0 + vec2(1u)) >> vec2(1u);
    let d2 = (d1 + vec2(1u)) >> vec2(1u);
    let d3 = (d2 + vec2(1u)) >> vec2(1u);
    let d4 = (d3 + vec2(1u)) >> vec2(1u);
    let d5 = (d4 + vec2(1u)) >> vec2(1u);
    let o1 = d0.x * d0.y;
    let o2 = o1 + d1.x * d1.y;
    let o3 = o2 + d2.x * d2.y;
    let o4 = o3 + d3.x * d3.y;
    let o5 = o4 + d4.x * d4.y;
    let total = o5 + d5.x * d5.y;
    let valid = cols.x > 0u && cols.y > 0u && arrayLength(&distant_mip) >= total;
    return DistantMip6Layout(valid, d0, d1, d2, d3, d4, d5, o1, o2, o3, o4, o5);
}

fn distant_mip6_word(lay: DistantMip6Layout, level: u32, q: vec2<u32>) -> u32 {
    let shift = level + 1u;
    let qt = q >> vec2(shift);
    if level == 0u { return distant_mip[qt.x + lay.d0.x * qt.y]; }
    if level == 1u { return distant_mip[lay.o1 + qt.x + lay.d1.x * qt.y]; }
    if level == 2u { return distant_mip[lay.o2 + qt.x + lay.d2.x * qt.y]; }
    if level == 3u { return distant_mip[lay.o3 + qt.x + lay.d3.x * qt.y]; }
    if level == 4u { return distant_mip[lay.o4 + qt.x + lay.d4.x * qt.y]; }
    return distant_mip[lay.o5 + qt.x + lay.d5.x * qt.y];
}

// Conservative hierarchical empty-space cell skipper (`L0 = 2x2` .. `L5 = 64x64` columns).
// Skips ONLY when the entire ray segment across the coarse cell stays strictly above
// `f32(max_y) + margin` (or the cell has `max_y == 0u`), preserving overhangs/caves
// below `max_y` and matching exact 1x1 Amanatides-Woo exit indices to 1-ULP precision.
fn distant_mip6_try_skip(
    ro: vec3<f32>,
    rd: vec3<f32>,
    inv: vec3<f32>,
    t: f32,
    end: f32,
    q: vec2<i32>,
    step_xz: vec2<i32>,
    edge: f32,
    level: u32,
    cols_i: vec2<i32>,
    mip_word: u32,
    margin: f32,
) -> DistantSkip {
    let shift = level + 1u;
    let tile_cols = i32(1u << shift);
    let qt = vec2<i32>(vec2<u32>(q) >> vec2(shift));
    let q_lo = qt * tile_cols;
    let q_hi = min(q_lo + vec2(tile_cols), cols_i);
    let tile_lo = vec2<f32>(q_lo) * edge;
    let tile_hi = min(vec2<f32>(q_hi) * edge, p.distant_bounds.xz);
    let exit_x = select(tile_lo.x, tile_hi.x, rd.x > 0.0);
    let exit_z = select(tile_lo.y, tile_hi.y, rd.z > 0.0);
    let far_x = select(1e30, (exit_x - ro.x) * inv.x, rd.x != 0.0);
    let far_z = select(1e30, (exit_z - ro.z) * inv.z, rd.z != 0.0);
    let tile_exit = min(far_x, far_z);
    let seg_exit = clamp(tile_exit, t, end);

    let max_y_raw = mip_word >> 16u;
    let ray_y_enter = ro.y + rd.y * t;
    let ray_y_exit = ro.y + rd.y * seg_exit;
    let skip = max_y_raw == 0u || min(ray_y_enter, ray_y_exit) > f32(max_y_raw) + margin;
    if !skip {
        return DistantSkip(0u, t, q);
    }

    let next_t = max(t, tile_exit);
    var nq = q;
    let q_max = q_hi - vec2(1);
    if far_x < far_z {
        nq.x = select(q_lo.x - 1, q_hi.x, rd.x > 0.0);
        var cz = clamp(i32(floor((ro.z + rd.z * next_t) / edge)), q_lo.y, q_max.y);
        if step_xz.y > 0 && cz > q.y {
            if (f32(cz) * edge - ro.z) * inv.z > next_t { cz -= 1; }
        } else if step_xz.y < 0 && cz < q.y {
            if (f32(cz + 1) * edge - ro.z) * inv.z > next_t { cz += 1; }
        }
        nq.y = select(select(min(q.y, cz), max(q.y, cz), step_xz.y > 0), q.y, step_xz.y == 0);
    } else if far_z < far_x {
        nq.y = select(q_lo.y - 1, q_hi.y, rd.z > 0.0);
        var cx = clamp(i32(floor((ro.x + rd.x * next_t) / edge)), q_lo.x, q_max.x);
        if step_xz.x > 0 && cx > q.x {
            if (f32(cx) * edge - ro.x) * inv.x > next_t { cx -= 1; }
        } else if step_xz.x < 0 && cx < q.x {
            if (f32(cx + 1) * edge - ro.x) * inv.x > next_t { cx += 1; }
        }
        nq.x = select(select(min(q.x, cx), max(q.x, cx), step_xz.x > 0), q.x, step_xz.x == 0);
    } else {
        nq.x = select(q_lo.x - 1, q_hi.x, rd.x > 0.0);
        nq.y = select(q_lo.y - 1, q_hi.y, rd.z > 0.0);
    }
    return DistantSkip(1u, next_t, nq);
}

fn trace_distant_hier(ro: vec3<f32>, rd: vec3<f32>, limit: f32) -> TerrainHit {
    let miss = TerrainHit(limit, vec3(0.0, 1.0, 0.0), 0u);
    if p.distant.w < 0.5 { return miss; }
    let cols = vec2<u32>(p.distant.xy);
    let cols_i = vec2<i32>(cols);
    if any(cols_i <= vec2(0)) { return miss; }
    let mip6 = distant_mip6_layout(cols);
    if !mip6.valid {
        return trace_distant(ro, rd, limit);
    }
    let inv = 1.0 / select(vec3(1e-30), rd, rd != vec3(0.0));
    let a = min(-ro * inv, (p.distant_bounds.xyz - ro) * inv);
    let b = max(-ro * inv, (p.distant_bounds.xyz - ro) * inv);
    var t = max(0.0, max(a.x, max(a.y, a.z)));
    let end = min(limit, min(b.x, min(b.y, b.z)));
    if t >= end { return miss; }
    let edge = p.distant.z;
    let mip_margin = select(0.0, distant_headroom(edge), p.world_quality.x > 0.5) + 0.01;
    let step_xz = vec2<i32>(
        select(select(-1, 1, rd.x > 0.0), 0, rd.x == 0.0),
        select(select(-1, 1, rd.z > 0.0), 0, rd.z == 0.0),
    );
    let init_pos = ro + rd * (t + min(0.004, 0.5 * (end - t)));
    var q = clamp(vec2<i32>(floor(init_pos.xz / edge)), vec2(0), cols_i - vec2(1));
    var mip_level = 3u;
    for (var j = 0; j < 2048; j++) {
        let col_rem = end - t;
        if col_rem <= 1e-4 || any(q < vec2(0)) || any(q >= cols_i) { break; }
        let col_lo = vec2<f32>(q) * edge;
        let col_hi = min(col_lo + vec2(edge), p.distant_bounds.xz);
        let probe_xz = clamp(
            ro.xz + rd.xz * (t + min(0.004, 0.5 * col_rem)),
            col_lo + vec2(0.001),
            max(col_lo + vec2(0.001), col_hi - vec2(0.001)),
        );
        let probe_pos = vec3(probe_xz.x, ro.y + rd.y * (t + min(0.004, 0.5 * col_rem)), probe_xz.y);
        if local_contains(probe_pos) {
            let face = select(p.terrain_origin.xyz, p.terrain_origin.xyz + p.terrain.xyz, rd > vec3(0.0));
            let exits = select((face - ro) * inv, vec3(1e30), rd == vec3(0.0));
            if exits.x <= exits.y && exits.x <= exits.z {
                t = max(t, exits.x);
                let nx = select(i32(floor((face.x - 0.001) / edge)), i32(floor((face.x + 0.001) / edge)), rd.x > 0.0);
                q.x = select(min(q.x - 1, nx), max(q.x + 1, nx), rd.x > 0.0);
                let cz = i32(floor((ro.z + rd.z * t) / edge));
                q.y = select(select(min(q.y, cz), max(q.y, cz), step_xz.y > 0), q.y, step_xz.y == 0);
            } else if exits.z <= exits.y {
                t = max(t, exits.z);
                let nz = select(i32(floor((face.z - 0.001) / edge)), i32(floor((face.z + 0.001) / edge)), rd.z > 0.0);
                q.y = select(min(q.y - 1, nz), max(q.y + 1, nz), rd.z > 0.0);
                let cx = i32(floor((ro.x + rd.x * t) / edge));
                q.x = select(select(min(q.x, cx), max(q.x, cx), step_xz.x > 0), q.x, step_xz.x == 0);
            } else {
                t = max(t, exits.y) + max(0.005, 0.002 / max(abs(rd.y), 1e-4));
                let cx = i32(floor((ro.x + rd.x * t) / edge));
                let cz = i32(floor((ro.z + rd.z * t) / edge));
                q.x = select(select(min(q.x, cx), max(q.x, cx), step_xz.x > 0), q.x, step_xz.x == 0);
                q.y = select(select(min(q.y, cz), max(q.y, cz), step_xz.y > 0), q.y, step_xz.y == 0);
            }
            mip_level = max(mip_level, 3u);
            continue;
        }
        var skipped = false;
        for (var d = 0u; d < 6u; d++) {
            let mw = distant_mip6_word(mip6, mip_level, vec2<u32>(q));
            let sk = distant_mip6_try_skip(ro, rd, inv, t, end, q, step_xz, edge, mip_level, cols_i, mw, mip_margin);
            if sk.kind == 1u {
                t = sk.t;
                q = sk.q;
                mip_level = min(mip_level + 1u, 5u);
                skipped = true;
                break;
            }
            if mip_level == 0u {
                break;
            }
            mip_level -= 1u;
        }
        if skipped {
            continue;
        }
        let lo = vec2<f32>(q) * edge;
        let hi = min(lo + vec2(edge), p.distant_bounds.xz);
        let enter_x = select(-1e30, (select(hi.x, lo.x, rd.x > 0.0) - ro.x) * inv.x, rd.x != 0.0);
        let enter_z = select(-1e30, (select(hi.y, lo.y, rd.z > 0.0) - ro.z) * inv.z, rd.z != 0.0);
        let far_x = select(1e30, (select(lo.x, hi.x, rd.x > 0.0) - ro.x) * inv.x, rd.x != 0.0);
        let far_z = select(1e30, (select(lo.y, hi.y, rd.z > 0.0) - ro.z) * inv.z, rd.z != 0.0);
        let near = vec2(enter_x, enter_z);
        let column_end = min(far_x, far_z);
        var best = miss;
        for (var k = 0u; k < 4u; k++) {
            let word = distant_word(vec2<u32>(q), k);
            if word.x == 0u { break; }
            let y_lo = f32(word.x & 65535u);
            let y_hi = f32(word.x >> 16u);
            let cap = (word.y >> 4u) & 15u;
            if canopy_cell(vec2<u32>(lo + edge * 0.5), cap) { continue; }
            let stop = min(column_end, min(end, best.t));
            if p.world_quality.x > 0.5 && distant_natural(cap) && distant_natural(word.y & 15u)
               && all(q > vec2(0)) && all(vec2<u32>(q) + vec2(1u) < cols)
               && stop > t && (ro.y + rd.y * t) > y_lo && y_hi - y_lo >= 2.0 * edge {
                if min(ro.y + rd.y * t, ro.y + rd.y * stop) > y_hi + distant_headroom(edge) { continue; }
                var exposed = k == ((word.y >> 24u) & 3u);
                if !exposed && p.distant_bounds.y > 255.0 && k == 0u {
                    let upper = distant_word(vec2<u32>(q), (word.y >> 24u) & 3u);
                    exposed = canopy_cell(vec2<u32>(lo + edge * 0.5), (upper.y >> 4u) & 15u);
                }
                if p.distant_bounds.y <= 255.0 {
                    exposed = k == 3u || distant_word(vec2<u32>(q), k + 1u).x == 0u;
                }
                if exposed {
                    let c = distant_cap(vec2<u32>(q), y_lo, y_hi, ro + rd * t, rd, stop - t, cap, (word.y & 0x80000000u) != 0u);
                    if c.t > -1.5 {
                        if c.material != 0u && !local_contains(ro + rd * (t + c.t)) { best = TerrainHit(t + c.t, c.normal, c.material); }
                        continue;
                    }
                }
            }
            let ys = (vec2(y_lo, y_hi) - vec2(ro.y)) * inv.y;
            let begin = max(near.x, max(near.y, min(ys.x, ys.y)));
            let finish = min(column_end, max(ys.x, ys.y));
            let hit = max(t, begin);
            let seg_end = min(min(end, best.t), finish);
            if hit >= seg_end { continue; }
            let span_rem = seg_end - hit;
            let hit_upper = select(seg_end, bitcast<f32>(bitcast<u32>(seg_end) - 1u), seg_end > 0.0);
            let sample_hit = min(hit + min(0.005, 0.5 * span_rem), hit_upper);
            var point = ro + rd * sample_hit;
            if local_contains(point) { continue; }
            if y_hi > 0.0 {
                let top_inside = bitcast<f32>(bitcast<u32>(y_hi) - 1u);
                point.y = clamp(point.y, y_lo, top_inside);
            }
            var normal = vec3(0.0, -sign(rd.y), 0.0);
            if near.x >= near.y && near.x >= min(ys.x, ys.y) { normal = vec3(-sign(rd.x), 0.0, 0.0); }
            else if near.y >= min(ys.x, ys.y) { normal = vec3(0.0, 0.0, -sign(rd.z)); }
            best = TerrainHit(hit, normal, span_material(word, point.y));
        }
        if best.material > 0u { return best; }
        if far_x < far_z {
            q.x += step_xz.x;
            t = max(t, far_x);
        } else if far_z < far_x {
            q.y += step_xz.y;
            t = max(t, far_z);
        } else {
            q += step_xz;
            t = max(t, column_end);
        }
    }
    return miss;
}

fn trace_terrain_hier(ro: vec3<f32>, rd: vec3<f32>, limit: f32) -> TerrainHit {
    let close = trace_local(ro, rd, limit, false, false);
    if !distant_can_precede(ro, rd, close) { return close; }
    let distant = trace_distant_hier(ro, rd, close.t);
    if distant.material > 0u { return distant; }
    return close;
}

struct Out { @location(1) surface_id:u32, @location(0) normal: vec4<f32>, @builtin(frag_depth) depth: f32 };
fn intersect_world(input:In) -> Out {
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let far=p.world_from_clip*vec4(ndc,0.00001,1.0);
    let base=near.xyz/near.w;let rd=safe_direction(far.xyz/far.w-base);
    // Give the optional diagnostic section mesh a small depth interval in
    // front of the terrain ray. Normal rendering keeps this offset at zero.
    var ro=base+rd*p.look.z;
    var limit=length(far.xyz/far.w-ro);
    // Mesh-Depth Early-Z Ray Cap: stop raymarching terrain behind already-rendered
    // PBR buildings, tanks, walkers, and trees while letting coplanar intersections pass.
    let px=clamp(vec2<i32>(input.position.xy),vec2(0),vec2<i32>(textureDimensions(mesh_depth))-vec2(1));
    let md=textureLoad(mesh_depth,px,0);
    if md>0.0 {
        let mesh_w=p.world_from_clip*vec4(ndc,md,1.0);
        let mesh_t=dot(mesh_w.xyz/mesh_w.w-ro,rd);
        if mesh_t<=0.0 {discard;}
        limit=min(limit,mesh_t+0.02);
    }
    var cut_entry=false;
    if dot(p.section.xyz,p.section.xyz)>0.5 {
        let side=dot(ro,p.section.xyz)+p.section.w;
        let slope=dot(rd,p.section.xyz);
        if abs(slope)<0.000001 {
            if side<0.0 {discard;}
        } else {
            let crossing=-side/slope;
            if slope>0.0 && side<0.0 {
                if crossing>=limit {discard;}
                // At long range the nominal bias is less than one float ULP.
                let advance=crossing+max(0.001,crossing*2.3841858e-7);
                ro+=rd*advance; limit-=advance; cut_entry=true;
            } else if slope<0.0 {
                limit=min(limit,crossing);
                if limit<=0.0 {discard;}
            }
        }
    }
    var hit=trace_terrain_hier(ro,rd,limit);
    if hit.material==0u {discard;}
    if cut_entry && hit.t<0.01 {hit.normal=-p.section.xyz;}
    let clip=p.clip_from_world*vec4(ro+rd*hit.t,1.0);
    return Out(hit.material,vec4(hit.normal*0.5+vec3(0.5),1.0),clip.z/clip.w);
}

@fragment fn fragment(input:In) -> Out {
    return intersect_world(input);
}

struct MotionOut {
    @location(0) normal:vec4<f32>,
    @location(1) surface_id:u32,
    @location(2) velocity:vec2<f32>,
    @builtin(frag_depth) depth:f32,
}

// Only write where the physical hit wins the same reverse-Z test as colour.
// The raster velocity of a tree, chassis or turret in front remains intact.
@fragment fn motion_fragment(input:In) -> MotionOut {
    let hit = intersect_world(input);
    let clip = vec4(input.uv*vec2(2.0,-2.0)+vec2(-1.0,1.0),hit.depth,1.0);
    let now = p.stable_from_clip*clip;
    let prev = p.previous_from_clip*clip;
    var velocity = vec2(2.0); // off-screen history for points behind the old eye
    if prev.w>1e-6 && now.w>1e-6 {
        velocity = (now.xy/now.w-prev.xy/prev.w)*vec2(0.5,-0.5);
    }
    return MotionOut(hit.normal,hit.surface_id,velocity,hit.depth);
}

// The second depth target uses the very same water batch as section mode.
@group(0) @binding(22) var<storage,read> water_corners:array<vec4<f32>>;
@vertex fn water_vertex(@builtin(vertex_index) vertex:u32,@builtin(instance_index) instance:u32)->@builtin(position) vec4<f32> {
    let order=array<u32,6>(0u,1u,2u,0u,2u,3u);
    let q=water_corners[instance*4u+order[vertex]];
    var at=q.xyz;
    if q.w>0.5 && p.world_quality.x>0.5 {
        // A bank can retreat past the last wet cell during reconstruction.
        // Overlap its first earthen cell only. Opaque depth then cuts the
        // shoreline at the reconstructed slope, including in perspective.
        let opposite=water_corners[instance*4u+((order[vertex]+2u)&3u)];
        let corner=vec2<i32>(round(q.xz-opposite.xz));
        let cell=vec3<i32>(floor(vec3(0.5*(q.x+opposite.x),q.y-0.01,0.5*(q.z+opposite.z))));
        let ex=earth(packed_material(cell+vec3(corner.x,0,0)).y);
        let ez=earth(packed_material(cell+vec3(0,0,corner.y)).y);
        if ex {at.x+=0.94*f32(corner.x);}
        if ez {at.z+=0.94*f32(corner.y);}
        if !ex && !ez && earth(packed_material(cell+vec3(corner.x,0,corner.y)).y) {
            at.x+=0.94*f32(corner.x);
            at.z+=0.94*f32(corner.y);
        }
    }
    return p.clip_from_world*vec4(at,1.0);
}

// Only these entries read the outer survey. The four sides of a ring
// have identical endpoints. pitch and steps() are paired with hinterland.rs.
@group(0) @binding(32) var outer_sampler:sampler;
@group(0) @binding(34) var outer_survey:texture_2d_array<f32>;
struct OuterVertex {
    @builtin(position) clip:vec4<f32>,
    @location(0) normal:vec3<f32>,
    @location(1) projected:vec4<f32>,
}

@vertex fn exterior_vertex(@builtin(vertex_index) vertex:u32,
                           @builtin(instance_index) strip:u32)->OuterVertex {
    let dim=textureDimensions(outer_survey,0);
    let n=max(dim.x,dim.y);
    let rows=dim.y/4u;
    let fine=select(10u,max(rows,1u)-1u,rows>=12u && textureNumLayers(outer_survey)>=14u);
    let rate=select(1u,2u,textureNumLayers(outer_survey)>=22u);
    let steps=fine+((2u*n-fine)*rate+4u)/5u;
    let row=strip%steps+(vertex&1u);
    let side=strip/steps;
    let run=min(2u*n*rate,min(row,fine)*rate+5u*(max(row,fine)-fine));
    let radial=f32(run)/f32(n*rate);
    let along=f32(vertex>>1u)/f32(n)*(1.+2.*radial)-radial;
    let crosswise=select(-radial,1.+radial,(side&1u)!=0u);
    let uv=select(vec2(along,crosswise),vec2(crosswise,along),side>=2u);
    let xz=uv/p.survey_grid.xy;
    let inset=vec2(.5)/vec2<f32>(dim);
    var far:vec4<f32>;
    if fine>10u && row<fine {
        let c=f32(vertex>>1u)/f32(n)*f32(dim.x-1u);
        let texel=vec2(c,f32(side*rows+row))+vec2(.5);
        far=textureSampleLevel(outer_survey,outer_sampler,texel/vec2<f32>(dim),13,0.);
    } else if rate==2u && row>fine {
        // Quadrants overlap by one native row and column. Even texels
        // coincide exactly with the lower-frequency light receivers.
        let tile=vec2<f32>(dim)-1.;
        let q=clamp(2.*((uv*.2+vec2(.4))*vec2<f32>(dim)-.5),vec2(0.),2.*tile);
        let page=select(vec2(0u),vec2(1u),q>=tile);
        let st=(q-vec2<f32>(page)*tile+.5)/vec2<f32>(dim);
        far=textureSampleLevel(outer_survey,outer_sampler,st,18u+page.x+2u*page.y,0.);
    } else {
        far=textureSampleLevel(outer_survey,outer_sampler,clamp(uv*.2+vec2(.4),inset,vec2(1.)-inset),11,0.);
    }
    let weights=vec2(255.,65280.);
    var y=dot(far.xy,weights);
    var tilt=far.zw*2.-1.;
    let seam=select(6u,3u,fine>10u);
    if row<seam {
        let join=clamp(uv,inset,vec2(1.)-inset);
        let spread=f32(row)*.85/f32(n);
        let tang=select(vec2(spread,0.),vec2(0.,spread),side>=2u);
        let e0=textureSampleLevel(outer_survey,outer_sampler,clamp(join-tang,inset,vec2(1.)-inset),0,0.);
        let e1=textureSampleLevel(outer_survey,outer_sampler,clamp(join+tang,inset,vec2(1.)-inset),0,0.);
        let edge=.5*(e0+e1);
        let wy=smoothstep(0.,f32(seam),f32(row));
        let wn=smoothstep(0.,select(4.,2.,fine>10u),f32(row));
        y=mix(dot(edge.zw,weights),y,wy);
        tilt=mix(edge.xy*2.-1.,tilt,wn);
    }
    let up=sqrt(max(.002,1.-dot(tilt,tilt)));
    let clip=p.clip_from_world*vec4(xz.x,y,xz.y,1.);
    return OuterVertex(clip,vec3(tilt.x,up,tilt.y),clip);
}

struct OuterDepth {
    @location(0) normal:vec4<f32>,
    @location(1) surface_id:u32,
}
struct OuterMotion {
    @location(0) normal:vec4<f32>,
    @location(1) surface_id:u32,
    @location(2) velocity:vec2<f32>,
}

@fragment fn exterior_fragment(input:OuterVertex)->OuterDepth {
    // The upper bit keeps the visual extension out of GI and gameplay stamps.
    return OuterDepth(vec4(normalize(input.normal)*.5+vec3(.5),1.),32u|8u);
}
@fragment fn exterior_motion(input:OuterVertex)->OuterMotion {
    let now=p.stable_from_clip*input.projected;
    let prev=p.previous_from_clip*input.projected;
    var flow=vec2(2.);
    if now.w>1e-6 && prev.w>1e-6 {
        flow=(now.xy/now.w-prev.xy/prev.w)*vec2(.5,-.5);
    }
    return OuterMotion(vec4(normalize(input.normal)*.5+vec3(.5),1.),32u|8u,flow);
}
