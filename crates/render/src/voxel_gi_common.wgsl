// Shared by the reduced-resolution pass and the terrain edge fallback.
// Derive pitch from the actual allocation, including odd-sized views.
fn gi_pitch(full: vec2<i32>, reduced: vec2<i32>) -> i32 {
    return select(2, 3, any(full > 2 * reduced));
}
struct VoxelGi {
    sky_filter: vec3<f32>,
    bounce: vec3<f32>,
};
struct RadianceCacheParams {
    l0_origin_spacing: vec4<f32>,
    l1_origin_spacing: vec4<f32>,
    l0_prev_origin: vec4<i32>,
    l1_prev_origin: vec4<i32>,
    l1_slice_prev_origin: vec4<i32>,
    l0_origin_cell: vec4<i32>,
    l1_origin_cell: vec4<i32>,
    l0_dims_inv: vec4<f32>,
    l1_dims_inv: vec4<f32>,
    frame_flags: vec4<u32>,
    hysteresis: vec4<f32>,
};
struct RadianceSample {
    bounce: vec3<f32>,
    sky_vis: f32,
    coverage: f32,
};
fn radiance_cascade_weight(world_pos: vec3<f32>, origin_spacing: vec4<f32>, dims: vec3<f32>) -> f32 {
    let spacing = max(origin_spacing.w, 1.0);
    let rel = (world_pos - origin_spacing.xyz) / spacing;
    let margin = min(rel, dims - rel);
    let wx = smoothstep(0.75, 2.75, margin.x);
    let wy = smoothstep(0.50, 2.00, margin.y);
    let wz = smoothstep(0.75, 2.75, margin.z);
    return wx * wy * wz;
}
fn sample_radiance_cascade(
    tex: texture_3d<f32>,
    smp: sampler,
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    origin_spacing: vec4<f32>,
    dims_inv: vec4<f32>,
) -> vec4<f32> {
    let spacing = max(origin_spacing.w, 1.0);
    let ry = max(dims_inv.y, 1.0);
    let inv_h = 1.0 / (6.0 * ry);
    let y_local = clamp((world_pos.y - origin_spacing.y) / spacing, 0.502, ry - 0.502);
    let u = world_pos.x * dims_inv.w;
    let w = world_pos.z * dims_inv.w;
    let fx = select(1.0, 0.0, normal.x >= 0.0);
    let fy = select(3.0, 2.0, normal.y >= 0.0);
    let fz = select(5.0, 4.0, normal.z >= 0.0);
    let sx = textureSampleLevel(tex, smp, vec3(u, (fx * ry + y_local) * inv_h, w), 0.0);
    let sy = textureSampleLevel(tex, smp, vec3(u, (fy * ry + y_local) * inv_h, w), 0.0);
    let sz = textureSampleLevel(tex, smp, vec3(u, (fz * ry + y_local) * inv_h, w), 0.0);
    let nn = normal * normal;
    let bounce = max(sx.rgb * nn.x + sy.rgb * nn.y + sz.rgb * nn.z, vec3(0.0));
    let sky_vis = clamp(sx.a * nn.x + sy.a * nn.y + sz.a * nn.z, 0.0, 1.0);
    return vec4(bounce, sky_vis);
}
fn sample_radiance_cache_2cascade(
    l0_tex: texture_3d<f32>,
    l1_tex: texture_3d<f32>,
    smp: sampler,
    rc: RadianceCacheParams,
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    normal_bias: f32,
) -> RadianceSample {
    let sample_pos = world_pos + normal * normal_bias;
    let w0 = radiance_cascade_weight(sample_pos, rc.l0_origin_spacing, rc.l0_dims_inv.xyz);
    // Attenuate the same L1 point that we sample. This bias also matches
    // Bevy's live irradiance volume for a coincident mesh.
    let l1_pos = world_pos + normal * max(normal_bias, rc.l1_origin_spacing.w * 0.22);
    let w1 = radiance_cascade_weight(l1_pos, rc.l1_origin_spacing, rc.l1_dims_inv.xyz);
    // L0 owns its entire share. L1 can only replace the remaining
    // fallback. An almost absent L1 must not halve the weight of L0.
    let far_share = (1.0 - w0) * w1;
    let cov = w0 + far_share;
    if cov <= 0.001 {
        return RadianceSample(vec3(0.0), 1.0, 0.0);
    }
    var s0 = vec4(0.0, 0.0, 0.0, 1.0);
    var s1 = vec4(0.0, 0.0, 0.0, 1.0);
    if w0 > 0.0 {
        s0 = sample_radiance_cascade(l0_tex, smp, sample_pos, normal, rc.l0_origin_spacing, rc.l0_dims_inv);
    }
    if far_share > 0.0 {
        s1 = sample_radiance_cascade(l1_tex, smp, l1_pos, normal, rc.l1_origin_spacing, rc.l1_dims_inv);
    }
    let blended = mix(s0, s1, far_share / cov);
    return RadianceSample(blended.rgb, blended.a, cov);
}
fn sample_coarse_voxel(q: vec3<i32>) -> u32 {
    if local_contains(vec3<f32>(q)) && f32(q.y) >= p.terrain_origin.w { return 0u; }
    if p.world_quality.x>0.5 && local_contains(vec3<f32>(q)) && all(p.terrain.xz<=vec2(1280.0)) {
        let col=relief_at(vec2<u32>(q.xz));
        let dy=q.y-i32(col&65535u);
        if col!=0u && dy>= -2 && dy<=2 {
            let dh=f32(i32((col>>21u)&1023u)-512)/128.0;
            return select(0u,(col>>16u)&15u,f32(dy)+0.5<dh);
        }
    }
    // A single probe cannot advance across empty space. The packed word
    // is cheaper than traversing both levels of brick bounds first.
    // Replacement crowns already cast raster shadows and transmit light.
    // Probing the hidden scaffold as well would light them a second time,
    // but only at bilateral hits. Keep non-forest wood and windows intact.
    let material = raw_material(q);
    if canopy_cell(vec2<u32>(q.xz), material) { return 0u; }
    return material;
}
fn ground_bounce_tint(hm: u32) -> vec3<f32> {
    if hm == 2u { return vec3(0.46, 0.43, 0.37); }
    if hm == 12u { return vec3(0.38, 0.35, 0.30); }
    if hm == 6u { return vec3(0.38, 0.35, 0.29); }
    if hm == 7u { return vec3(0.28, 0.38, 0.16); }
    if hm == 8u { return vec3(0.50, 0.36, 0.19); }
    if hm == 9u { return vec3(0.23, 0.28, 0.34); }
    if hm == 11u { return vec3(0.09, 0.23, 0.15); }
    if hm == 14u { return vec3(0.40, 0.19, 0.07); }
    return vec3(0.42, 0.26, 0.13);
}
fn is_bounce_ground(hm: u32) -> bool {
    return hm == 1u || hm == 2u || hm == 6u || hm == 7u || hm == 8u || hm == 9u || hm == 11u || hm == 12u || hm == 14u;
}
fn voxel_sky_and_bounce(pos: vec3<f32>, normal: vec3<f32>, sun: vec3<f32>, code: u32) -> VoxelGi {
    let probe_origin = pos + normal * 0.38 + vec3(0.0, 0.12, 0.0);
    let vert_weight = 1.0 - max(0.0, normal.y);
    var sky_sum = vec3(0.0);
    var bounce = vec3(0.0);
    var dirs = array<vec3<f32>, 4>(
        vec3(0.5798, 0.7610, 0.2909),
        vec3(-0.3796, 0.4201, 0.8242),
        vec3(-0.5798, 0.7610, -0.2909),
        vec3(0.3796, 0.4201, -0.8242)
    );
    var dists = array<f32, 4>(4.5, 13.0, 25.5, 42.0);
    for (var i = 0u; i < 4u; i++) {
        var dir = dirs[i];
        let low_probe = i == 1u || i == 3u;
        if normal.y >= -0.35 && dot(dir, normal) < 0.05 {
            dir = safe_direction(dir - 2.0 * dot(dir, normal) * normal);
        } else if normal.y < -0.35 && low_probe {
            dir = safe_direction(vec3(dir.x, -0.46, dir.z));
        }
        var probe_sky = vec3(1.0);
        var leaf_hits = 0u;
        for (var s = 0u; s < 4u; s++) {
            let dist = dists[s];
            let hm = sample_coarse_voxel(vec3<i32>(floor(probe_origin + dir * dist)));
            if hm == 0u || hm == 15u { continue; }
            if hm == 4u {
                probe_sky = max(probe_sky * min(vec3(1.0), vec3(0.48, 0.78, 0.38) * (p.gi_knobs.x / 0.64)), vec3(0.16, 0.44, 0.11));
                bounce += vec3(0.32, 0.62, 0.22) * p.sun.w * (0.045 / f32(leaf_hits + 1u));
                leaf_hits += 1u;
                continue;
            }
            let occ = 1.0 - 0.52 * (dist - 4.5) / 37.5;
            probe_sky *= 1.0 - p.gi_knobs.y * occ;
            if hm == 13u {
                let slag = vec3(1.15, 0.28, 0.045);
                bounce += slag * (1.0 - dist / 48.0) * 0.26 * vert_weight;
            } else if low_probe && vert_weight > 0.02 && is_bounce_ground(hm) {
                let prev_sp = probe_origin + dir * max(1.0, dist - 5.0);
                if sample_coarse_voxel(vec3<i32>(floor(prev_sp + sun * 6.0))) == 0u {
                    bounce += ground_bounce_tint(hm) * p.sun.w * (1.0 - dist / 48.0) * 0.24 * vert_weight;
                }
            }
            break;
        }
        sky_sum += probe_sky * 0.25;
    }
    if code == 4u && dot(normal, sun) < 0.25 {
        if sample_coarse_voxel(vec3<i32>(floor(pos + sun * 5.5))) == 0u {
            let wrap = clamp((0.25 - dot(normal, sun)) / 1.05, 0.0, 1.0);
            bounce += vec3(0.32, 0.62, 0.22) * p.sun.w * (0.26 + 0.38 * wrap);
        }
    } else if vert_weight > 0.15 {
        let foot_p = pos + normal * 6.0 - vec3(0.0, 4.5, 0.0);
        let fm = sample_coarse_voxel(vec3<i32>(floor(foot_p)));
        if fm == 13u {
            let slag_foot = vec3(1.05, 0.26, 0.04);
            bounce += slag_foot * 0.22 * vert_weight;
        } else if is_bounce_ground(fm) {
            if sample_coarse_voxel(vec3<i32>(floor(pos + normal * 6.0 + sun * 6.0))) == 0u {
                bounce += ground_bounce_tint(fm) * p.sun.w * 0.16 * vert_weight;
            }
        }
    }
    return VoxelGi(sky_sum, bounce * select(vec3(1.0),p.key_rgb.rgb*0.78,p.world_quality.z>0.5) * (p.gi_knobs.z / 0.54));
}

// One cross-bilateral reconstruction for the exposed surface and the bed below water.
// Meshes use their prepass roughness band. The terrain prepass only has
// the physical voxel material. Choose a proposal here and keep continuous
// roughness, surface normals and Fresnel at the final shaded sample.
fn gi_reflection_band(m:u32,packed:f32)->u32 {
    if m == 0u || m == 15u {return u32(round(saturate(packed)*3.));}
    if m == 4u || m == 5u {return 3u;}
    if m == 3u || m == 9u || m == 10u || m == 11u {return 1u;}
    return 2u;
}

// Incoming local radiance is premultiplied by hit coverage. Leave the
// exact planar placeholder for the full-resolution wet-film pass and
// subtract only the non-planar environment displaced by the hit.
fn local_reflection_delta(hit:vec4<f32>,env:vec3<f32>,planar:vec3<f32>,
                          share:f32,sky_occ:f32,rough:f32)->vec3<f32> {
    let fraction=1.-saturate(share);
    let sky=max(vec3(0.),env-planar*share);
    let weight=1.-smoothstep(.42,.70,rough);
    return weight*(fraction*hit.rgb-sky*sky_occ*saturate(hit.w));
}

struct VoxelGiSun {
    sky_filter:vec3<f32>,
    bounce:vec3<f32>,
    sun_vis:f32,
    path_weight:f32,
    reflection:vec4<f32>,
};
fn resolve_voxel_gi(
    px:vec2<i32>,
    full_dims:vec2<i32>,
    pos:vec3<f32>,
    normal:vec3<f32>,
    sun:vec3<f32>,
    m:u32,
    footprint:f32,
    gi_input:texture_2d_array<f32>,
    encoded_normals:texture_2d<f32>,
    surface_depth:texture_depth_2d,
)->VoxelGiSun {
    let gi_dims=vec2<i32>(textureDimensions(gi_input));
    let pitch=gi_pitch(full_dims,gi_dims);
    let hp_base=px/pitch;
    let odd=vec2<f32>(px-hp_base*pitch)/f32(pitch);
    // The reduced pass samples hp * pitch, without a half-texel offset.
    // Reconstruct visibility at that same location as sky and bounce.
    // Filtering the disk is done by the two penumbra rays, not by shifting
    // this four-tap footprint towards positive screen coordinates.
    let plane_tol=max(1.5,1.5*footprint);
    let dist_sq_tol=max(12.0,16.0*footprint*footprint);
    var sky_acc=vec3(0.0);
    var bounce_acc=vec3(0.0);
    var w_sum=0.0;
    var fb_sky=vec3(0.0);
    var fb_bounce=vec3(0.0);
    var fb_w=0.0;
    // A quarter of a material code encodes trust in the traced light.
    // The base producer writes integer codes, including for all diagnostics.
    var path_acc=vec2(0.);
    // The ordinary GI field ends at layer 1. Only a completed path
    // resolve binds the third, premultiplied local reflection layer.
    let specular=textureNumLayers(gi_input)>2u && m!=0u && m!=15u;
    var local=vec4(0.);
    var sun_acc=0.0;
    var sun_w_sum=0.0;
    var sun_fb=vec2(0.0);
    for(var oy=0;oy<2;oy++) {
        let wy=select(1.0-odd.y,odd.y,oy==1);
        for(var ox=0;ox<2;ox++) {
            let wx=select(1.0-odd.x,odd.x,ox==1);
            let bw=wx*wy;
            let hp_k=clamp(hp_base+vec2(ox,oy),vec2(0),gi_dims-vec2(1));
            let s_sky=textureLoad(gi_input,hp_k,0,0);
            if s_sky.w<0.5 {continue;}
            let s_bounce=textureLoad(gi_input,hp_k,1,0);
            if u32(round(s_bounce.w))!=m {continue;}
            let confidence=saturate(4.*(s_bounce.w-f32(m)));
            let has_sun=s_sky.w>=0.95;
            let s_sun=clamp(s_sky.w-1.0,0.0,1.0);
            let fp_k=min(hp_k*pitch,full_dims-vec2(1));
            if all(fp_k==px) {
                sky_acc+=s_sky.xyz*bw;
                bounce_acc+=s_bounce.xyz*bw;
                path_acc+=confidence*vec2(bw,1.);
                if specular && confidence>0. {
                    local+=textureLoad(gi_input,hp_k,2,0)*bw;
                }
                w_sum+=bw;
                fb_sky+=s_sky.xyz;
                fb_bounce+=s_bounce.xyz;
                fb_w+=1.0;
                if has_sun {
                    sun_acc+=s_sun*bw;
                    sun_w_sum+=bw;
                    sun_fb+=vec2(s_sun,1.0);
                }
                continue;
            }
            let n_k=textureLoad(encoded_normals,fp_k,0).xyz*2.0-vec3(1.0);
            let ndot=dot(n_k,normal);
            if ndot<=0.90 {continue;}
            let d_k=textureLoad(surface_depth,fp_k,0);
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
            path_acc+=confidence*vec2(w,qual);
            if specular && confidence>0. && ndot>.978 {
                let w_normal=smoothstep(.978,.999,ndot);
                local+=textureLoad(gi_input,hp_k,2,0)*(w*w_normal);
            }
            w_sum+=w;
            fb_sky+=s_sky.xyz*qual;
            fb_bounce+=s_bounce.xyz*qual;
            fb_w+=qual;
            if has_sun {
                sun_acc+=s_sun*w;
                sun_w_sum+=w;
                sun_fb+=vec2(s_sun,1.0)*qual;
            }
        }
    }
    // At a material edge the only accepted neighbouring tap can have
    // zero bilinear weight. Preserve the same-plane fallback in that case.
    let visibility=select(sun_fb,vec2(sun_acc,sun_w_sum),sun_w_sum>1e-4);
    let out_sun=select(-1.0,visibility.x/max(visibility.y,1e-4),
                       visibility.y>1e-4 && p.world_quality.x>0.5);
    if w_sum>1e-4 {
        let inv_w=1.0/w_sum;
        return VoxelGiSun(sky_acc*inv_w,bounce_acc*inv_w,out_sun,saturate(path_acc.x*inv_w),
                          local/max(.5,w_sum));
    }
    if fb_w>1e-4 {
        let inv_fb=1.0/fb_w;
        return VoxelGiSun(fb_sky*inv_fb,fb_bounce*inv_fb,out_sun,saturate(path_acc.y*inv_fb),vec4(0.));
    }
    // A subpixel gun barrel need not pay for a full GI march on a miss.
    if m==0u {return VoxelGiSun(vec3(1.0),vec3(0.0),-1.0,0.,vec4(0.));}
    let gi=voxel_sky_and_bounce(pos,normal,sun,m);
    return VoxelGiSun(gi.sky_filter,gi.bounce,-1.0,0.,vec4(0.));
}
