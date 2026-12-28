// Zero-overdraw fragment colour shading pass (mesh_shadows.wgsl is embedded between
// the uniform header and this body by fragment_gpu.rs, completely self-contained).

struct GpuFragmentSlot {
    pos_scale: vec4<f32>,
    rot_curr: vec4<f32>,
    packed_meta: vec4<u32>,
};

struct GpuActiveMotion {
    delta_pos: vec4<f32>,
    rot_prev: vec4<f32>,
};

struct GpuMeshVertex {
    pos_shade: vec4<f32>,
    normal_pad: vec4<f32>,
};

@group(0) @binding(1) var<storage, read> slots: array<GpuFragmentSlot>;
@group(0) @binding(2) var<storage, read> active_motion: array<GpuActiveMotion>;
@group(0) @binding(3) var<storage, read> mesh_infos: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read> mesh_vertices: array<GpuMeshVertex>;
@group(0) @binding(5) var<storage, read> palette: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read> visible_meshlets: array<u32>;

@group(0) @binding(16) var prelight_ao_contact: texture_2d<f32>;
@group(0) @binding(24) var mineral_colour: texture_2d_array<f32>;
@group(0) @binding(28) var mineral_sampler: sampler;
@group(0) @binding(39) var incident_field: texture_2d_array<f32>;

struct ShadeVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) albedo: vec3<f32>,
    @location(3) @interpolate(flat) material: u32,
    @location(4) local_pos: vec3<f32>,
    @location(5) grain: vec3<f32>,
};

fn eval_sky_sh(n: vec3<f32>) -> vec3<f32> {
    let v = vec4<f32>(n, 1.0);
    let q = vec4<f32>(n.x * n.y, n.y * n.z, n.z * n.z, n.z * n.x);
    let c1 = n.x * n.x - n.y * n.y;
    let r = dot(p.sky_sh[0], v) + dot(p.sky_sh[3], q) + p.sky_sh[6].x * c1;
    let g = dot(p.sky_sh[1], v) + dot(p.sky_sh[4], q) + p.sky_sh[6].y * c1;
    let b = dot(p.sky_sh[2], v) + dot(p.sky_sh[5], q) + p.sky_sh[6].z * c1;
    return max(vec3<f32>(r, g, b), vec3<f32>(0.0));
}

fn safe_normalize_v3(v: vec3<f32>) -> vec3<f32> {
    let len_sq = dot(v, v);
    if len_sq > 1e-12 {
        return v * inverseSqrt(len_sq);
    }
    return vec3<f32>(0.0, 1.0, 0.0);
}

fn safe_normalize_q(q: vec4<f32>) -> vec4<f32> {
    let len_sq = dot(q, q);
    if len_sq > 1e-12 {
        return q * inverseSqrt(len_sq);
    }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

fn quat_rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn frag_hash3(q: vec3<i32>) -> f32 {
    var h = (u32(q.x) * 73856093u) ^ (u32(q.y) * 19349663u) ^ (u32(q.z) * 83492791u);
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) * (1.0 / 65535.0);
}

fn frag_noise3(p3: vec3<f32>) -> f32 {
    let q = vec3<i32>(floor(p3));
    let a = fract(p3);
    let f = a * a * (vec3<f32>(3.0) - 2.0 * a);
    return mix(
        mix(
            mix(frag_hash3(q), frag_hash3(q + vec3<i32>(1, 0, 0)), f.x),
            mix(frag_hash3(q + vec3<i32>(0, 1, 0)), frag_hash3(q + vec3<i32>(1, 1, 0)), f.x),
            f.y,
        ),
        mix(
            mix(frag_hash3(q + vec3<i32>(0, 0, 1)), frag_hash3(q + vec3<i32>(1, 0, 1)), f.x),
            mix(frag_hash3(q + vec3<i32>(0, 1, 1)), frag_hash3(q + vec3<i32>(1, 1, 1)), f.x),
            f.y,
        ),
        f.z,
    );
}

fn oct_decode_bent(e: vec2<f32>) -> vec3<f32> {
    var v = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    if v.z < 0.0 {
        let sx = select(-1.0, 1.0, v.x >= 0.0);
        let sy = select(-1.0, 1.0, v.y >= 0.0);
        let nx = (1.0 - abs(v.y)) * sx;
        let ny = (1.0 - abs(v.x)) * sy;
        v.x = nx;
        v.y = ny;
    }
    return safe_normalize_v3(v);
}

fn molten_blackbody(world_pos: vec3<f32>, normal: vec3<f32>, view_dir: vec3<f32>, mat_id: u32) -> vec3<f32> {
    // Two-octave ridged cellular fracture pattern: blazing white-hot seams inside cooling slag crust.
    let n0 = frag_noise3(world_pos * 1.15);
    let n1 = frag_noise3(world_pos * 2.85 + vec3<f32>(7.3, 13.1, 4.7));
    let ridge0 = max(1.0 - abs(n0 * 2.0 - 1.0), 0.0);
    let ridge1 = max(1.0 - abs(n1 * 2.0 - 1.0), 0.0);
    let seam = clamp(pow(ridge0, 2.2) * 0.68 + pow(ridge1, 2.6) * 0.42, 0.0, 1.0);
    let ndotv = saturate(dot(normal, view_dir));
    let mat_bias = select(select(0.0, -0.08, mat_id == 14u), 0.10, mat_id == 16u);
    let heat = clamp(seam * 0.85 + n0 * 0.25 + ndotv * 0.14 + mat_bias, 0.0, 1.0);
    let ember = vec3<f32>(0.55, 0.032, 0.004);
    let orange_gold = vec3<f32>(2.45, 0.48, 0.025);
    let white_hot = vec3<f32>(5.40, 2.85, 0.85);
    let lower = mix(ember, orange_gold, smoothstep(0.18, 0.62, heat));
    return mix(lower, white_hot, smoothstep(0.66, 0.94, heat));
}

@vertex
fn vs_shade(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> ShadeVertexOut {
    let vis_len = arrayLength(&visible_meshlets);
    let slots_len = arrayLength(&slots);
    let info_len = arrayLength(&mesh_infos);
    let vert_len = arrayLength(&mesh_vertices);
    let pal_len = arrayLength(&palette);
    if vis_len == 0u || slots_len == 0u || info_len == 0u || vert_len == 0u || pal_len == 0u {
        return ShadeVertexOut(vec4<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0), 0u, vec3<f32>(0.0), vec3<f32>(0.0));
    }

    let packed = visible_meshlets[min(instance_index, vis_len - 1u)];
    let slot_idx = packed >> 8u;
    let use_lod1 = (packed & 0x80u) != 0u;
    let local_meshlet = packed & 0x7fu;

    let slot = slots[min(slot_idx, slots_len - 1u)];
    let scale = slot.pos_scale.w;
    if scale <= 0.0 {
        return ShadeVertexOut(vec4<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0), 0u, vec3<f32>(0.0), vec3<f32>(0.0));
    }

    var pos = slot.pos_scale.xyz;
    var rot = slot.rot_curr;
    let active_idx = slot.packed_meta.z;
    let alpha = p.look.z;
    if active_idx != 0xffffffffu && active_idx < arrayLength(&active_motion) {
        let motion = active_motion[active_idx];
        pos = pos - motion.delta_pos.xyz * (1.0 - alpha);
        rot = safe_normalize_q(mix(motion.rot_prev, rot, alpha));
    }

    let mesh_id = slot.packed_meta.x;
    let info = mesh_infos[min(mesh_id, info_len - 1u)];
    let first_meshlet = select(info.x, info.w, use_lod1);
    let v_idx = (first_meshlet + local_meshlet) * 48u + (vertex_index & 63u);
    let v = mesh_vertices[min(v_idx, vert_len - 1u)];

    let colour_id = slot.packed_meta.y & 0xffffu;
    let material = slot.packed_meta.y >> 16u;
    let base_col = palette[min(colour_id, pal_len - 1u)];
    let metric_mode = u32(max(p.look.y, 0.0));
    let shade = select(v.pos_shade.w, 1.0, metric_mode > 0u);
    let albedo = base_col.rgb * shade;

    let local_scaled = v.pos_shade.xyz * scale;
    let seed_off = vec3<f32>(
        f32(slot_idx & 63u) * 1.73,
        f32((slot_idx >> 6u) & 63u) * 2.17,
        f32((slot_idx >> 12u) & 63u) * 1.39,
    );
    let local_pos = local_scaled + seed_off;
    let world_pos = pos + quat_rotate(rot, local_scaled);
    let world_nrm = safe_normalize_v3(quat_rotate(rot, v.normal_pad.xyz));
    let clip_pos = p.clip_from_world * vec4<f32>(world_pos, 1.0);
    // A flat fracture gets one projection in the original local frame.
    // No camera or world-space projection can slide over a tumbling face.
    var grain = vec3(0.);
    if p.world_quality.z > 1.5 && base_col.w < 0.5 && metric_mode == 0u {
        let n = abs(v.normal_pad.xyz);
        let xy = select(local_pos.xy, local_pos.xz, n.y >= n.z);
        let uv = select(xy, local_pos.zy, n.x > max(n.y,n.z));
        // Scales are shared with the quarry soil and the joint layer.
        let stone = material == 6u;
        let size = select(40., 18., stone);
        grain = vec3(uv / size, select(12., 16., stone));
    }
    return ShadeVertexOut(clip_pos, world_pos, world_nrm, albedo, material, local_pos, grain);
}

@fragment
fn fs_shade(in: ShadeVertexOut) -> @location(0) vec4<f32> {
    let gx = dpdx(in.grain.xy);
    let gy = dpdy(in.grain.xy);
    if dot(p.section.xyz, p.section.xyz) > 0.5 {
        if dot(in.world_pos, p.section.xyz) + p.section.w < 0.0 {
            discard;
        }
    }
    let normal = safe_normalize_v3(in.world_normal);
    let sun = safe_normalize_v3(p.sun.xyz);
    let metric_mode = u32(max(p.look.y, 0.0));
    if metric_mode > 0u {
        let metric_shade = 0.55 + 0.45 * max(0.0, dot(normal, sun));
        return vec4<f32>(in.albedo * metric_shade, 1.0);
    }

    let a_pt = p.world_from_clip * vec4<f32>(0.0, 0.0, 1.0, 1.0);
    let b_pt = p.world_from_clip * vec4<f32>(0.0, 0.0, 0.5, 1.0);
    let cam_forward = safe_normalize_v3(b_pt.xyz / b_pt.w - a_pt.xyz / a_pt.w);
    var view_dir = -cam_forward;
    if p.look.w < 0.5 {
        let to_cam = p.camera.xyz - in.world_pos;
        let ray_dist = length(to_cam);
        view_dir = to_cam / max(ray_dist, 1e-4);
    }

    // Pre-lighting XeGTAO octahedral bent normal for directional IBL steering and
    // PCSS contact-hardening openness. Diffuse/specular AO and contact-shadow
    // attenuation are applied once per pixel by the post-opaque `occlusion.wgsl` pass
    // so GPU debris is never darkened twice.
    let ao_dims = vec2<i32>(textureDimensions(prelight_ao_contact));
    var ao_vis = 1.0;
    var bent_normal = normal;
    if ao_dims.x > 1 && ao_dims.y > 1 {
        let ao_px = clamp(vec2<i32>(floor(in.clip_pos.xy)), vec2<i32>(0), ao_dims - vec2<i32>(1));
        let ao_texel = textureLoad(prelight_ao_contact, ao_px, 0);
        ao_vis = clamp(ao_texel.z, 0.0, 1.0);
        let bent_raw = oct_decode_bent(ao_texel.xy);
        bent_normal = safe_normalize_v3(mix(normal, bent_raw, (1.0 - ao_vis) * 0.65));
    }

    let n_dot_l = max(0.0, dot(normal, sun));
    var visibility = 0.0;
    if n_dot_l > 0.0 {
        visibility = mesh_sun_visibility_soft(in.world_pos, normal, in.clip_pos.xy, 1.0 - ao_vis);
    }

    let use_sh = p.world_quality.z > 0.5 && p.sky_sh[6].w > 0.5;
    let hemi = 0.5 + 0.5 * bent_normal.y;
    let sky_hemi = select(vec3<f32>(0.26, 0.34, 0.44), p.sky.rgb, p.key_rgb.w > 0.0);
    let ground_hemi = vec3<f32>(0.15, 0.11, 0.075);
    let indirect = select(mix(ground_hemi, sky_hemi, hemi), eval_sky_sh(bent_normal), use_sh);
    let ambient = surface_irradiance(p.scene_sky, bent_normal, indirect);
    let shared_light = p.world_quality.z > 0.5 && p.scene_sky.info.x > 0.0;
    var sun_colour = surface_sun(p.scene_sky, in.world_pos, sun);
    if projected_light() { sun_colour *= projected_sun(p.scene_sky, in.world_pos); }

    // Local-space procedural micro-roughness breakup so tumbling steel and masonry
    // fragments keep stable surface grain instead of swimming in world space (`NEW-P2-01`).
    let micro_n = frag_noise3(in.local_pos * 1.45) * 0.65
        + frag_noise3(in.local_pos * 4.10 + vec3<f32>(3.7, 9.2, 5.1)) * 0.35;
    // Neutral diffuse standard from --light-meter. Zero specular like its Bevy counterpart.
    let neutral = in.material == 65535u;
    var albedo = in.albedo;
    if in.grain.z > 0.5 && textureNumLayers(mineral_colour) >= 18u {
        let layer = i32(round(in.grain.z));
        let sample = textureSampleGrad(mineral_colour, mineral_sampler, in.grain.xy, layer, gx, gy);
        // Keep a darker, moist interior and some of the original material
        // (soil, sod, sand, rock). Unlike the sky these values are reflectance.
        let exposure = smoothstep(.18, .83, .67 * micro_n + .33 * sample.a);
        let freshly_broken = sample.rgb * mix(.49, 1.03, exposure);
        albedo = mix(albedo, freshly_broken, .83);
    }
    let is_steel = in.material == 3u;
    let is_damaged_steel = in.material == 9u || in.material == 10u;
    var metallic = 0.0;
    var roughness = clamp(mix(0.78, 0.94, micro_n), 0.78, 0.94);
    if neutral {
        roughness = 0.9;
    } else if is_steel {
        metallic = 0.78;
        roughness = clamp(mix(0.26, 0.48, micro_n), 0.26, 0.48);
    } else if is_damaged_steel {
        metallic = 0.48;
        roughness = clamp(mix(0.48, 0.72, micro_n), 0.48, 0.72);
    }

    // Full GGX Cook-Torrance microfacet PBR with height-correlated Smith visibility
    // and Schlick Fresnel rim.
    let n_dot_v = clamp(dot(normal, view_dir), 0.001, 1.0);
    let half_vec = safe_normalize_v3(sun + view_dir);
    let n_dot_h = saturate(dot(normal, half_vec));
    let v_dot_h = saturate(dot(view_dir, half_vec));

    let a = roughness * roughness;
    let a2 = max(a * a, 0.0004);
    let denom = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    let d_ggx = a2 / (3.14159265 * denom * denom);
    let vis_v = n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2);
    let vis_l = n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2);
    let vis_ggx = 0.5 / max(vis_v + vis_l, 1e-4);

    let f0 = select(mix(vec3<f32>(0.04), albedo, metallic), vec3(0.), neutral);
    let f_spec = select(f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - v_dot_h, 5.0), vec3(0.), neutral);
    let spec_brdf = min(vec3<f32>(8.0), d_ggx * vis_ggx * f_spec);
    let kd = (vec3<f32>(1.0) - f_spec) * (1.0 - metallic);

    // The solar term includes the diffuse 1/pi. Undo it exactly once
    // for the microfacet lobe. The composite only handles fallback clouds.
    let scatter = select(1.0, diffuse_scatter(normal, view_dir, sun, roughness), shared_light);
    // The local path field is already in terrain/debris exposure units.
    // The same lookup in StandardMaterial converts to unexposed units.
    // Rejecting a sample must restore the existing ambient and solar path.
    let clip_w = (p.clip_from_world * vec4(in.world_pos,1.)).w;
    let incident = local_incident(incident_field, in.clip_pos.xy, in.world_pos,
        normal, roughness, p.viewport, p.world_from_clip, clip_w, p.camera.w, 1.);
    if incident.sun >= 0. {
        visibility = mix(visibility, min(visibility,incident.sun), incident.weight);
    }
    let direct_vis = select(mix(0.04, 1.0, visibility), visibility, shared_light);
    let direct_diff = kd * albedo * sun_colour * (n_dot_l * direct_vis * scatter);
    let direct_spec = spec_brdf * specular_sun(sun_colour, shared_light) * (n_dot_l * visibility);

    let fresnel_v = pow(1.0 - n_dot_v, 5.0);
    let f_env = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * fresnel_v;
    let refl_dir = reflect(-view_dir, bent_normal);
    let refl_hemi = 0.5 + 0.5 * refl_dir.y;
    var env_sky = select(mix(ground_hemi, sky_hemi * 1.15, refl_hemi), eval_sky_sh(refl_dir), use_sh);
    var specular_share = f_env * mix(1.0, 0.35, roughness * roughness);
    var diffuse_share = vec3(1.);
    let filtered = reflected_probe(p.scene_sky, normal, reflect(-view_dir,normal), roughness);
    if filtered.w > 0. {
        env_sky = filtered.rgb;
        specular_share = probe_fresnel(f0, n_dot_v, roughness);
        diffuse_share -= specular_share;
    }
    let diffuse = mix(ambient, ambient * incident.sky + incident.bounce, incident.weight);
    let glossy = incident.reflection * (incident.weight * (1.-smoothstep(.31,.67,roughness)));
    let probe = env_sky * (1.-saturate(glossy.w)) + glossy.rgb;
    let env_diff = albedo * (1.0 - metallic) * diffuse * diffuse_share;
    let env_spec = select(specular_share * probe, vec3(0.), neutral);

    var lit = env_diff + env_spec + direct_diff + direct_spec;

    // Multi-tone cellular blackbody incandescence for molten slag/shrapnel (13 | 14 | 16)
    // anchored in local fragment coordinates so seams never swim while tumbling (`NEW-P2-01`).
    if in.material == 13u || in.material == 14u || in.material == 16u {
        lit += molten_blackbody(in.local_pos, normal, view_dir, in.material);
    }

    // The composite applies local shadows, flash response and aerial haze once.
    return vec4<f32>(lit, 1.0);
}
