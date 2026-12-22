// Forward, opaque VXM2 shells (layered_mode == 0.0), VXM1 Faction PBR Array
// fleet units (layered_mode == 1.0), and translucent holographic Surface::Energy
// shields (layered_mode == 2.0). Bevy 0.19.1 (with local bevy_pbr patch) owns
// all PBR lighting.
#import bevy_pbr::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_functions::get_local_from_world,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
}

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var grain_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var grain_sampler: sampler;
// x = cavity_enabled, y = layered_mode (0.0 = VXM2 legacy, 1.0 = VXM1 Faction PBR Array,
// 2.0 = Holographic Surface::Energy shield), z = burned_mode (0.0 = live, 1.0 = charred wreck),
// w = detail_scale (default 0.45 tiles/m) or sim_time seconds when layered_mode == 2.0.
@group(#{MATERIAL_BIND_GROUP}) @binding(102) var<uniform> params: vec4<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(103) var faction_albedo: texture_2d_array<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(104) var faction_normal: texture_2d_array<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(105) var faction_orm: texture_2d_array<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(106) var faction_grime: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(107) var faction_sampler: sampler;
// xyz = freshest blast/hit world position near an active Surface::Energy shield,
// w = simulation-time age in seconds (< 0.0 when idle, active window [0.0, 0.75]).
@group(#{MATERIAL_BIND_GROUP}) @binding(108) var<uniform> impact: vec4<f32>;

fn armor_unit(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len2 = dot(v, v);
    return select(fallback, v * inverseSqrt(max(len2, 1e-10)), len2 > 1e-10);
}

struct FactionSample {
    albedo: vec3<f32>,
    orm: vec3<f32>,
    normal_delta: vec3<f32>,
}

fn sample_faction_layer(
    layer: i32,
    ln: vec3<f32>,
    tw: vec3<f32>,
    uv_x: vec2<f32>,
    dux_dx: vec2<f32>,
    dux_dy: vec2<f32>,
    uv_y: vec2<f32>,
    duy_dx: vec2<f32>,
    duy_dy: vec2<f32>,
    uv_z: vec2<f32>,
    duz_dx: vec2<f32>,
    duz_dy: vec2<f32>,
) -> FactionSample {
    var acc_albedo = vec3<f32>(0.0);
    var acc_orm = vec3<f32>(0.0);
    var acc_delta = vec3<f32>(0.0);
    var acc_w = 0.0;

    if tw.x > 0.01 {
        let a = textureSampleGrad(faction_albedo, faction_sampler, uv_x, layer, dux_dx, dux_dy).rgb;
        let n_xy = textureSampleGrad(faction_normal, faction_sampler, uv_x, layer, dux_dx, dux_dy).rg * 2.0 - vec2<f32>(1.0);
        let o = textureSampleGrad(faction_orm, faction_sampler, uv_x, layer, dux_dx, dux_dy).rgb;
        let sx = select(-1.0, 1.0, ln.x >= 0.0);
        acc_albedo += a * tw.x;
        acc_orm += o * tw.x;
        acc_delta += vec3<f32>(0.0, n_xy.y, n_xy.x * sx) * tw.x;
        acc_w += tw.x;
    }
    if tw.y > 0.01 {
        let a = textureSampleGrad(faction_albedo, faction_sampler, uv_y, layer, duy_dx, duy_dy).rgb;
        let n_xy = textureSampleGrad(faction_normal, faction_sampler, uv_y, layer, duy_dx, duy_dy).rg * 2.0 - vec2<f32>(1.0);
        let o = textureSampleGrad(faction_orm, faction_sampler, uv_y, layer, duy_dx, duy_dy).rgb;
        let sy = select(-1.0, 1.0, ln.y >= 0.0);
        acc_albedo += a * tw.y;
        acc_orm += o * tw.y;
        acc_delta += vec3<f32>(n_xy.x, 0.0, n_xy.y * sy) * tw.y;
        acc_w += tw.y;
    }
    if tw.z > 0.01 {
        let a = textureSampleGrad(faction_albedo, faction_sampler, uv_z, layer, duz_dx, duz_dy).rgb;
        let n_xy = textureSampleGrad(faction_normal, faction_sampler, uv_z, layer, duz_dx, duz_dy).rg * 2.0 - vec2<f32>(1.0);
        let o = textureSampleGrad(faction_orm, faction_sampler, uv_z, layer, duz_dx, duz_dy).rgb;
        let sz = select(-1.0, 1.0, ln.z >= 0.0);
        acc_albedo += a * tw.z;
        acc_orm += o * tw.z;
        acc_delta += vec3<f32>(n_xy.x * sz, n_xy.y, 0.0) * tw.z;
        acc_w += tw.z;
    }

    let inv_w = 1.0 / max(acc_w, 1e-5);
    return FactionSample(acc_albedo * inv_w, acc_orm * inv_w, acc_delta * inv_w);
}

fn sample_grime_triplanar(
    tw: vec3<f32>,
    p_g: vec3<f32>,
    dg_dx: vec3<f32>,
    dg_dy: vec3<f32>,
) -> vec3<f32> {
    var acc = vec3<f32>(0.0);
    var acc_w = 0.0;
    if tw.x > 0.01 {
        acc += textureSampleGrad(
            faction_grime, faction_sampler,
            vec2<f32>(p_g.z, p_g.y), vec2<f32>(dg_dx.z, dg_dx.y), vec2<f32>(dg_dy.z, dg_dy.y),
        ).rgb * tw.x;
        acc_w += tw.x;
    }
    if tw.y > 0.01 {
        acc += textureSampleGrad(
            faction_grime, faction_sampler,
            vec2<f32>(p_g.x, p_g.z), vec2<f32>(dg_dx.x, dg_dx.z), vec2<f32>(dg_dy.x, dg_dy.z),
        ).rgb * tw.y;
        acc_w += tw.y;
    }
    if tw.z > 0.01 {
        acc += textureSampleGrad(
            faction_grime, faction_sampler,
            vec2<f32>(p_g.x, p_g.y), vec2<f32>(dg_dx.x, dg_dx.y), vec2<f32>(dg_dy.x, dg_dy.y),
        ).rgb * tw.z;
        acc_w += tw.z;
    }
    return acc / max(acc_w, 1e-5);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    var p = pbr_input_from_standard_material(in, front);
    let emissive_peak = max(p.material.emissive.r, max(p.material.emissive.g, p.material.emissive.b));
    let coat = 1.0 - smoothstep(0.05, 0.35, emissive_peak);

    if params.y >= 1.5 {
        let ndotv = saturate(abs(dot(p.N, p.V)));
        let fresnel = pow(max(1.0 - ndotv, 0.0), 2.35);
        var wave_y = 0.0;
        var world_pos = vec3<f32>(0.0);
#ifdef VERTEX_POSITIONS
        wave_y = in.world_position.y;
        world_pos = in.world_position.xyz;
#endif
        let sim_t = params.w;
        // Sim-time-locked vertical harmonic hex scan-wave (strictly frozen while paused).
        let primary = sin(wave_y * 0.42 - sim_t * 2.15);
        let harmonic = sin(wave_y * 0.95 + sim_t * 1.10);
        let sweep = clamp(0.5 + 0.5 * (0.72 * primary + 0.28 * harmonic), 0.0, 1.0);
        let scan_crest = sweep * sweep;
        let pulse_mod = mix(0.84, 1.26, sweep);
        let rim_boost = 1.0 + fresnel * (0.38 + 0.16 * sweep);
        let edge_glow = vec3<f32>(0.14, 0.76, 1.42) * fresnel * (0.58 + 0.26 * scan_crest);
        var ripple = 0.0;
        var ripple_glow = vec3<f32>(0.0);
#ifdef VERTEX_POSITIONS
        if impact.w >= 0.0 && impact.w < 0.75 {
            let dist = length(world_pos - impact.xyz);
            let radius = impact.w * 28.0;
            let band = (dist - radius) / 2.6;
            ripple = exp(-band * band) * (1.0 - impact.w / 0.75) * exp(-dist * 0.035);
            let hex_mask = clamp(0.35 + 0.65 * saturate(emissive_peak / 4.5), 0.35, 1.0);
            ripple_glow = vec3<f32>(1.15, 2.6, 3.8) * ripple * hex_mask;
        }
#endif
        p.material.emissive = vec4<f32>(
            p.material.emissive.rgb * (pulse_mod * rim_boost) + edge_glow + ripple_glow,
            p.material.emissive.a,
        );
        // Crystal-clear transparent center revealing inner reactors/cores with crisp Fresnel rim.
        let center_clear = mix(0.70, 1.0, fresnel);
        let rim_alpha = clamp(
            p.material.base_color.a * center_clear
                + fresnel * (0.32 + 0.08 * scan_crest)
                + ripple * 0.34,
            0.14,
            0.94,
        );
        p.material.base_color = vec4<f32>(
            p.material.base_color.rgb * mix(0.90, 1.16, fresnel),
            rim_alpha,
        );
    } else if params.y >= 0.5 {
#ifdef VERTEX_UVS_A
#ifdef VERTEX_POSITIONS
        let col = i32(floor(clamp(in.uv.x, 0.0, 0.9999) * 7.0));
        let row = i32(floor(clamp(in.uv.y, 0.0, 0.9999) * 4.0));
        var layer: i32 = 0;
        var is_glass = false;
        var is_rubber = false;
        let is_livery = col >= 4;
        if !is_livery {
            let finish = row * 4 + col;
            switch finish {
                case 0: { layer = 0; }             // Plate -> MilitaryPaint
                case 1: { layer = 1; }             // Gun -> GunSteel
                case 5, 12: { layer = 2; }         // Steel, Alloy -> BrushedTitanium
                case 13, 14: { layer = 3; }        // Slate, Iris -> AnodizedObsidian
                case 7, 15: { layer = 4; }         // Ivory, Ceramic -> CeramicComposite
                case 8: { layer = 5; }             // Enamel -> IndustrialEnamel
                case 3: {                          // Rubber -> VulcanizedRubber
                    layer = 6;
                    is_rubber = true;
                }
                case 9: { layer = 7; }             // Copper -> OxidizedCopper
                case 2, 10, 11: {                  // Optic, Smoked, Display -> ArmoredGlass
                    layer = 8;
                    is_glass = (finish != 11);
                }
                case 4, 6: { layer = 2; }          // Core, Energy -> BrushedTitanium (emissive protected by coat)
                default: { layer = 0; }
            }
        }

        let wn = armor_unit(in.world_normal, vec3<f32>(0.0, 1.0, 0.0));
        let wp = in.world_position.xyz;
        let dwp_dx = dpdx(wp);
        let dwp_dy = dpdy(wp);
        let dwn_dx = dpdx(wn);
        let dwn_dy = dpdy(wn);
        let px_world = max(length(dwp_dx), length(dwp_dy));
        let wear_fade = 1.0 - smoothstep(0.6, 2.2, px_world);
        let normal_var = dot(dwn_dx, dwn_dx) + dot(dwn_dy, dwn_dy);
        let spec_aa_var = min(0.25 * normal_var, 0.14);

        let local_from_world = get_local_from_world(in.instance_index);
        let lp = (local_from_world * vec4<f32>(wp, 1.0)).xyz;
        let dlp_dx = (local_from_world * vec4<f32>(dwp_dx, 0.0)).xyz;
        let dlp_dy = (local_from_world * vec4<f32>(dwp_dy, 0.0)).xyz;
        let ln = armor_unit((local_from_world * vec4<f32>(wn, 0.0)).xyz, vec3<f32>(0.0, 1.0, 0.0));

        let scale = max(params.w, 0.05) * 0.1;
        let p_s = lp * scale;
        let dp_dx = dlp_dx * scale;
        let dp_dy = dlp_dy * scale;

        let abs_ln = abs(ln);
        let w_sq = abs_ln * abs_ln;
        let w_raw = w_sq * w_sq;
        let tw = w_raw / max(w_raw.x + w_raw.y + w_raw.z, 1e-5);
        let abs_n = abs(wn);

        let uv_x = vec2<f32>(p_s.z, p_s.y);
        let dux_dx = vec2<f32>(dp_dx.z, dp_dx.y);
        let dux_dy = vec2<f32>(dp_dy.z, dp_dy.y);

        let uv_y = vec2<f32>(p_s.x, p_s.z);
        let duy_dx = vec2<f32>(dp_dx.x, dp_dx.z);
        let duy_dy = vec2<f32>(dp_dy.x, dp_dy.z);

        let uv_z = vec2<f32>(p_s.x, p_s.y);
        let duz_dx = vec2<f32>(dp_dx.x, dp_dx.y);
        let duz_dy = vec2<f32>(dp_dy.x, dp_dy.y);

        var scan = sample_faction_layer(
            layer, ln, tw,
            uv_x, dux_dx, dux_dy,
            uv_y, duy_dx, duy_dy,
            uv_z, duz_dx, duz_dy,
        );
        let burned = select(0.0, 1.0, params.z >= 0.5);
        if params.z >= 0.5 {
            let scorch = sample_faction_layer(
                9, ln, tw,
                uv_x, dux_dx, dux_dy,
                uv_y, duy_dx, duy_dy,
                uv_z, duz_dx, duz_dy,
            );
            let burn_mix = 0.82 * coat;
            scan.albedo = mix(scan.albedo, scorch.albedo, burn_mix);
            scan.orm = mix(scan.orm, scorch.orm, burn_mix);
            scan.normal_delta = mix(scan.normal_delta, scorch.normal_delta, burn_mix);
        }

        // Broad object-local grime (R) & edge-wear grain (B) at physical scale (10 units = 1 m).
        let grime_tri = sample_grime_triplanar(tw, lp * 0.018, dlp_dx * 0.018, dlp_dy * 0.018);
        let rain_uv = vec2<f32>((lp.x + lp.z) * 0.032, lp.y * 0.022);
        let drain_dx = vec2<f32>((dlp_dx.x + dlp_dx.z) * 0.032, dlp_dx.y * 0.022);
        let drain_dy = vec2<f32>((dlp_dy.x + dlp_dy.z) * 0.032, dlp_dy.y * 0.022);
        let side_mask = 1.0 - abs_n.y;
        let rain_g = textureSampleGrad(faction_grime, faction_sampler, rain_uv, drain_dx, drain_dy).g;
        let rain_streaks = rain_g * side_mask * side_mask;

        // Fade curvature-driven edge wear out with camera distance so distant subpixel edges
        // are NEVER polished into sparkling mirrors (fixes inverse-AA bug).
        let curvature = clamp((length(dwn_dx) + length(dwn_dy)) * 1.15, 0.0, 1.0) * wear_fade;
        let grime_val = clamp(grime_tri.r * 0.65 + rain_streaks * 0.55, 0.0, 1.0);
        let edge_eligible = select(1.0, 0.0, is_glass || is_rubber);
        let edge_wear = clamp(
            curvature * (0.45 + 0.85 * grime_tri.b) * coat * edge_eligible * (1.0 - burned),
            0.0,
            0.55,
        );

        // Smooth scanned albedo contrast modulation keeping team IFF & value hierarchy clear.
        let scan_luma = dot(scan.albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
        let chroma_mod = clamp(scan.albedo / max(scan_luma, 0.08), vec3<f32>(0.72), vec3<f32>(1.32));
        let contrast_gain = clamp(0.74 + 0.68 * (scan_luma - 0.28), 0.58, 1.38);
        let chroma_weight = select(0.32, 0.18, is_livery || layer == 0);
        let detail_tint = mix(vec3<f32>(1.0), chroma_mod, chroma_weight) * contrast_gain;
        var rgb = p.material.base_color.rgb * mix(vec3<f32>(1.0), detail_tint, coat);
        rgb = rgb * (1.0 - grime_val * 0.22 * coat);
        rgb = mix(rgb, max(rgb, vec3<f32>(0.36, 0.39, 0.44)), edge_wear * 0.36);
        rgb = rgb * mix(1.0, 0.50, burned * 0.85 * coat);
        p.material.base_color = vec4<f32>(rgb, p.material.base_color.a);

        // Rotate object-local triplanar normal relief into world space before projecting onto p.N.
        let local_normal_to_world = transpose(mat3x3<f32>(
            local_from_world[0].xyz,
            local_from_world[1].xyz,
            local_from_world[2].xyz,
        ));
        let world_delta = (local_normal_to_world * scan.normal_delta)
            / max(length(local_normal_to_world * ln), 1e-5);
        let normal_gain = select(0.55, 0.14, is_glass) * coat;
        let tan_delta = world_delta - p.N * dot(p.N, world_delta);
        p.N = armor_unit(p.N + tan_delta * normal_gain, wn);

        // Apply scanned AO, roughness, and metallic while protecting glass & emissives.
        let ao_mod = mix(1.0, clamp(scan.orm.r, 0.35, 1.0), 0.75 * coat)
            * (1.0 - grime_val * 0.16 * coat)
            * mix(1.0, 0.78, burned * coat);
        p.diffuse_occlusion = p.diffuse_occlusion * ao_mod;

        var r_new = p.material.perceptual_roughness;
        var m_new = p.material.metallic;
        if is_glass {
            r_new = clamp(sqrt(clamp(mix(r_new, scan.orm.g, 0.35 * coat) * mix(r_new, scan.orm.g, 0.35 * coat) + spec_aa_var, 0.0, 1.0)), 0.10, 0.38);
            m_new = 0.0;
        } else {
            let r_base = clamp(
                mix(r_new, clamp(scan.orm.g, 0.16, 0.96), 0.65 * coat)
                    + grime_val * 0.16 * coat
                    - edge_wear * 0.14 * wear_fade,
                0.16,
                0.98,
            );
            let dist_floor = mix(0.16, 0.34, smoothstep(0.8, 3.5, px_world));
            r_new = max(sqrt(clamp(r_base * r_base + spec_aa_var, 0.0, 1.0)), dist_floor);
            if is_rubber {
                m_new = min(m_new, 0.08);
            } else {
                m_new = clamp(mix(m_new, scan.orm.b, 0.55 * coat) + edge_wear * 0.22 * wear_fade, 0.0, 0.96);
            }
        }
        if params.z >= 0.5 {
            r_new = max(r_new, mix(r_new, 0.86, coat));
            m_new = m_new * mix(1.0, 0.25, coat);
        }
        p.material.perceptual_roughness = r_new;
        p.material.metallic = m_new;
#endif
#endif
    }

    let rough = p.material.perceptual_roughness;
#ifndef SCREEN_SPACE_AMBIENT_OCCLUSION
    // Bevy already estimates specular visibility in its SSAO variant. Else
    // reuse the filtered ORM read, excluding glass, lights and cold wrecks.
    let cavity = 1.0 - clamp(p.diffuse_occlusion.r, 0.0, 1.0);
    // Glossy titanium is metallic. Unpowered optical swatches are dielectric.
    let opaque = max(smoothstep(0.13, 0.17, rough), smoothstep(0.15, 0.55, p.material.metallic));
    let shell = coat * params.x * opaque;
    let visibility = 1.0 - shell * cavity * (0.40 + 0.40 * cavity);
    p.specular_occlusion = min(p.specular_occlusion, visibility);
#endif

    if params.y < 0.5 {
        var r_cur = rough;
#ifdef VERTEX_POSITIONS
        let wp = in.world_position.xyz;
        let dwp_dx = dpdx(wp);
        let dwp_dy = dpdy(wp);
        let wn_vxm2 = armor_unit(in.world_normal, vec3<f32>(0.0, 1.0, 0.0));
        let dwn2_dx = dpdx(wn_vxm2);
        let dwn2_dy = dpdy(wn_vxm2);
        let px_world2 = max(length(dwp_dx), length(dwp_dy));
        let spec_aa2 = min(0.25 * (dot(dwn2_dx, dwn2_dx) + dot(dwn2_dy, dwn2_dy)), 0.14);
        let burned = select(0.0, 1.0, params.z >= 0.5);
        // Protect dielectric glass/optics while keeping painted armor and bare metal active.
        let glass_guard = max(smoothstep(0.14, 0.22, rough), smoothstep(0.20, 0.55, p.material.metallic));
        let macro_mask = coat * params.x * (1.0 - burned) * glass_guard;
        if macro_mask > 0.001 {
            let local_from_world = get_local_from_world(in.instance_index);
            let lp = (local_from_world * vec4<f32>(wp, 1.0)).xyz;
            let dlp_dx = (local_from_world * vec4<f32>(dwp_dx, 0.0)).xyz;
            let dlp_dy = (local_from_world * vec4<f32>(dwp_dy, 0.0)).xyz;
            let ln = armor_unit((local_from_world * vec4<f32>(wn_vxm2, 0.0)).xyz, vec3<f32>(0.0, 1.0, 0.0));
            let abs_ln = abs(ln);
            let w_sq = abs_ln * abs_ln;
            let w_raw = w_sq * w_sq;
            let tw = w_raw / max(w_raw.x + w_raw.y + w_raw.z, 1e-5);
            let abs_n = abs(wn_vxm2);

            // Low-frequency object-local macro dust/grime breakup (lp * 0.014, physical 10 units = 1 m)
            // anchored to the unit chassis so weathering never slides during driving or turret rotation.
            let grime_tri = sample_grime_triplanar(tw, lp * 0.014, dlp_dx * 0.014, dlp_dy * 0.014);
            let top_dust = smoothstep(0.45, 0.92, abs_n.y) * select(0.0, 1.0, wn_vxm2.y > 0.0);
            let side_mask = 1.0 - abs_n.y;
            let rain_uv = vec2<f32>((lp.x + lp.z) * 0.026, lp.y * 0.018);
            let drain_dx = vec2<f32>((dlp_dx.x + dlp_dx.z) * 0.026, dlp_dx.y * 0.018);
            let drain_dy = vec2<f32>((dlp_dy.x + dlp_dy.z) * 0.026, dlp_dy.y * 0.018);
            let rain_g = textureSampleGrad(faction_grime, faction_sampler, rain_uv, drain_dx, drain_dy).g;
            let side_streaks = rain_g * side_mask * side_mask;

            // Preserve vivid team IFF panels while modulating neutral hull plates (~5-9 pct max).
            let rgb_max = max(p.material.base_color.r, max(p.material.base_color.g, p.material.base_color.b));
            let rgb_min = min(p.material.base_color.r, min(p.material.base_color.g, p.material.base_color.b));
            let chroma = clamp((rgb_max - rgb_min) / max(rgb_max, 0.05), 0.0, 1.0);
            let iff_guard = 1.0 - smoothstep(0.45, 0.80, chroma) * 0.55;

            let grime_darken = clamp(grime_tri.r * 0.055 + side_streaks * 0.030, 0.0, 0.085);
            let dust_tint = vec3<f32>(0.54, 0.50, 0.44);
            let dust_blend = clamp(top_dust * (0.35 + 0.65 * grime_tri.r) * 0.055, 0.0, 0.055) * iff_guard;
            var rgb = p.material.base_color.rgb * (1.0 - grime_darken * macro_mask * iff_guard);
            rgb = mix(rgb, dust_tint, dust_blend * macro_mask);
            p.material.base_color = vec4<f32>(rgb, p.material.base_color.a);

            // Subtle macro roughness breakup (+-0.05 max) + slight matte dust settle on top faces.
            let rough_jitter = (grime_tri.b - 0.5) * 0.08 + grime_tri.r * 0.015 + top_dust * 0.02 + side_streaks * 0.015;
            let rough_delta = clamp(rough_jitter, -0.05, 0.05) * macro_mask;
            let floor_macro = select(0.12, 0.78, rough >= 0.78);
            r_cur = clamp(rough + rough_delta, floor_macro, 0.98);
        }
        // Geometric Specular AA & distance roughness floor keep metallic VXM2 hulls shimmer-free.
        let dist_floor2 = mix(0.12, 0.30, smoothstep(0.8, 3.5, px_world2)) * glass_guard;
        r_cur = max(sqrt(clamp(r_cur * r_cur + spec_aa2, 0.0, 1.0)), dist_floor2);
        p.material.perceptual_roughness = r_cur;
#endif
#ifdef VERTEX_TANGENTS
#ifdef VERTEX_UVS_A
        let coord = in.uv * 100.0;
        let dcdx = dpdx(coord);
        let dcdy = dpdy(coord);
        let footprint = max(length(dcdx), length(dcdy)) * 512.0;
        var scale_guard = 1.0;
#ifdef VERTEX_POSITIONS
        let w_deriv = max(max(length(dwp_dx), length(dwp_dy)), 1e-4);
        let uv_per_world = max(length(dcdx), length(dcdy)) / w_deriv;
        scale_guard = smoothstep(0.12, 0.55, uv_per_world);
#endif
        let surface_mask = smoothstep(0.14, 0.42, r_cur) * coat;
        let fade = (1.0 - smoothstep(0.65, 3.5, footprint)) * surface_mask * scale_guard;
        if fade > 0.001 {
            let g = textureSampleGrad(grain_texture, grain_sampler, coord, dcdx, dcdy);
            let n = armor_unit(in.world_normal, vec3(0.0, 1.0, 0.0));
            let axis = select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(n.y) > 0.9);
            let ortho = armor_unit(cross(n, axis), vec3(1.0, 0.0, 0.0));
            let t = armor_unit(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz), ortho);
            let frame = mat3x3<f32>(t, cross(n, t) * select(1.0, -1.0, in.world_tangent.w < 0.0), n);
            let base_raw = transpose(frame) * p.N;
            let base = armor_unit(vec3<f32>(base_raw.xy, max(base_raw.z, 0.05)), vec3<f32>(0.0, 0.0, 1.0));
            let rnm_gain = mix(0.20, 0.68, smoothstep(0.20, 0.65, r_cur));
            let xy = (g.rg * 2.0 - 1.0) * (fade * rnm_gain);
            let r = base + vec3<f32>(0.0, 0.0, 1.0);
            let u = vec3<f32>(-xy, sqrt(max(0.0, 1.0 - dot(xy, xy))));
            p.N = armor_unit(frame * (r * (dot(r, u) / max(r.z, 0.05)) - u), n);
            let gain = mix(0.08, 0.18, smoothstep(0.24, 0.55, r_cur));
            let floor_r = select(0.105, 0.78, r_cur >= 0.78);
            p.material.perceptual_roughness = clamp(r_cur + (g.b - 0.5) * gain * fade, floor_r, 1.0);
            p.material.base_color = vec4<f32>(p.material.base_color.rgb * (1.0 + (g.a - 0.5) * 0.035 * fade), p.material.base_color.a);
        }
#endif
#endif
    }

    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(p, apply_pbr_lighting(p));
    return out;
}
