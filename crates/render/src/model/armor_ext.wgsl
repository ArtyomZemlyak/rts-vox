// Forward, opaque VXM2 shells (layered_mode == 0.0), VXM1 Faction PBR Array
// fleet units (layered_mode == 1.0), and translucent holographic Surface::Energy
// shields (layered_mode == 2.0). Bevy 0.19.1 (with local bevy_pbr patch) owns
// all PBR lighting.
#import bevy_pbr::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_functions::{get_local_from_world, get_tag},
    mesh_view_bindings as view_bindings,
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
// Dual-purpose uniform fallback slot:
// - When layered_mode >= 1.5 (Surface::Energy shield): xyz = freshest blast/hit world position,
//   w = simulation-time age in seconds (< 0.0 when idle, active window [0.0, 0.75]).
// - When layered_mode < 1.5 (opaque units) and MeshTag == 0: fallback kinematics / hull_base_y.
@group(#{MATERIAL_BIND_GROUP}) @binding(108) var<uniform> impact: vec4<f32>;
// Shared per-instance kinematics storage buffer indexed by Bevy 0.19 `MeshTag` (`get_tag`)
// so all 5,000+ vehicles (hulls, turrets, barrels, walker limbs) of an archetype share
// ONE `Handle<ArmorMaterial>` for full GPU instancing / Multi-Draw Indirect batching:
// - slot 0: untagged fallback (defers to the `impact` uniform)
// - slot 1 (`NO_GROUND_MUD_TAG`): `vec4(0, 0, -64, -1)` for turrets & elevated child segments
// - slot `2 + unit_id`: live per-vehicle `(track_scroll, vent_heat, hull_base_y, kin_active)`
@group(#{MATERIAL_BIND_GROUP}) @binding(109) var<storage, read> kinematics: array<vec4<f32>>;

fn resolve_opaque_impact(instance_index: u32) -> vec4<f32> {
    let tag = get_tag(instance_index);
    let count = arrayLength(&kinematics);
    if tag > 0u && tag < count {
        return kinematics[tag];
    }
    return impact;
}

fn armor_unit(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len2 = dot(v, v);
    return select(fallback, v * inverseSqrt(max(len2, 1e-10)), len2 > 1e-10);
}

struct LowerHullMud {
    amount: f32,
    wet_low: f32,
    noise: f32,
}

// Physically grounded vertical lower-hull mud & field-dust gradient anchored in object-local space.
// Bottom ~25-30 pct of a 3-4 m chassis (lp.y in ~0..11 units at 10 units = 1 m) picks up irregular
// matte olive-brown field dust/dried mud, respecting burned wrecks and sharp scratched metal edges.
fn compute_lower_hull_mud(
    lp: vec3<f32>,
    ln: vec3<f32>,
    grime_tri: vec3<f32>,
    base_y: f32,
    edge_wear: f32,
    burned: f32,
    coat: f32,
    glass_guard: f32,
) -> LowerHullMud {
    let h = lp.y - base_y;
    let splash_wave = 0.5 + 0.5 * sin(lp.x * 0.17 + lp.z * 0.23);
    let mud_noise = clamp(grime_tri.r * 0.58 + grime_tri.b * 0.27 + splash_wave * 0.15, 0.0, 1.0);
    // Irregular splash ceiling (~6.8..12.4 units = 0.68..1.24 m) so transition is organic, not ruler-flat.
    let mud_ceiling = 6.8 + mud_noise * 5.6;
    let ground_guard = smoothstep(-1.4, 0.15, h);
    let height_grad = (1.0 - smoothstep(1.0, mud_ceiling, h)) * ground_guard;
    let skirt_bias = mix(0.68, 1.0, 1.0 - max(ln.y, 0.0) * 0.65);
    let edge_cut = 1.0 - clamp(edge_wear * 1.15, 0.0, 0.72);
    let raw_mud = height_grad * skirt_bias * (0.42 + 0.58 * mud_noise) * edge_cut;
    let amount = clamp(raw_mud * 0.78, 0.0, 0.76) * coat * (1.0 - burned) * glass_guard;
    let wet_low = 1.0 - smoothstep(0.4, 4.2, h);
    return LowerHullMud(amount, wet_low, mud_noise);
}

fn apply_mud_albedo(rgb: vec3<f32>, mud: LowerHullMud, iff_guard: f32) -> vec3<f32> {
    let mud_col = mix(vec3<f32>(0.34, 0.30, 0.22), vec3<f32>(0.20, 0.17, 0.125), mud.wet_low);
    let luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let desat = mix(rgb, vec3<f32>(luma), mud.amount * 0.34 * iff_guard);
    return mix(desat, mud_col, mud.amount * 0.56 * iff_guard);
}

fn apply_mud_roughness(rough: f32, mud: LowerHullMud) -> f32 {
    let mud_rough = mix(0.87, 0.96, mud.noise) - 0.10 * mud.wet_low;
    return mix(rough, max(rough, mud_rough), mud.amount);
}

fn apply_mud_metallic(metallic: f32, mud: LowerHullMud) -> f32 {
    return metallic * (1.0 - mud.amount * 0.66);
}

struct TrackScrollDelta {
    albedo_mul: f32,
    rough_add: f32,
    local_slope_x: f32,
}

// Band-limited scrolling track-cleat micro-relief along local +X (forward) when kinematics are active
// (impact.w >= 0.0, impact.x = accumulated travel distance). Zero effect on idle/static units.
fn compute_track_scroll(
    lp: vec3<f32>,
    base_y: f32,
    track_scroll: f32,
    px_world: f32,
    rubber_or_dark_outer: f32,
    mask_gate: f32,
) -> TrackScrollDelta {
    let h = lp.y - base_y;
    let y_mask = (1.0 - smoothstep(7.5, 11.2, h)) * smoothstep(-0.8, 0.2, h);
    let cleat_aa = 1.0 - smoothstep(0.35, 1.35, px_world);
    let w = clamp(rubber_or_dark_outer * y_mask * cleat_aa * mask_gate, 0.0, 1.0);
    if w <= 0.001 {
        return TrackScrollDelta(1.0, 0.0, 0.0);
    }
    let belt_dir = mix(-1.0, 1.0, smoothstep(3.2, 5.8, h));
    let phase = (lp.x - track_scroll * belt_dir) * 2.6;
    let rib = 0.5 + 0.5 * cos(phase);
    let albedo_mul = mix(1.0, mix(0.84, 1.08, rib), w);
    let rough_add = (0.5 - rib) * 0.09 * w;
    let local_slope_x = -sin(phase) * 0.30 * w;
    return TrackScrollDelta(albedo_mul, rough_add, local_slope_x);
}

// Restrained photorealistic warm amber-orange engine-vent/exhaust crevice shimmer driven by
// normalized engine load/heat (impact.y in [0..1] when impact.w >= 0.0). Subdued, never neon.
fn compute_vent_warmth(
    lp: vec3<f32>,
    base_y: f32,
    base_luma: f32,
    ao: f32,
    grime_b: f32,
    vent_heat: f32,
    mask_gate: f32,
) -> vec3<f32> {
    let heat = clamp(vent_heat, 0.0, 1.0);
    if heat <= 0.001 || mask_gate <= 0.001 {
        return vec3<f32>(0.0);
    }
    let h = lp.y - base_y;
    let cavity_v = clamp(1.0 - ao, 0.0, 1.0);
    let rear_mask = 1.0 - smoothstep(-2.0, 8.0, lp.x);
    let deck_band = smoothstep(2.5, 5.5, h) * (1.0 - smoothstep(13.0, 19.0, h));
    let dark_vent = 1.0 - smoothstep(0.08, 0.26, base_luma);
    let louver = 0.55 + 0.45 * grime_b;
    let vent_mask = smoothstep(0.18, 0.52, cavity_v) * rear_mask * deck_band * dark_vent * louver * mask_gate;
    let heat_curve = heat * heat;
    return vec3<f32>(0.68, 0.24, 0.045) * (vent_mask * heat_curve * 0.52);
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
    var hull_fill = 0.0;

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

        // Living vehicle lower-hull mud/field-dust weathering, track belt scroll & engine-vent warmth.
        let kin_impact = resolve_opaque_impact(in.instance_index);
        let kin_active = kin_impact.w >= 0.0;
        let track_scroll = select(0.0, kin_impact.x, kin_active);
        let vent_heat = select(0.0, clamp(kin_impact.y, 0.0, 1.0), kin_active);
        let hull_base_y = kin_impact.z;
        let glass_guard_v1 = select(1.0, 0.0, is_glass);
        let pre_mud_luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let mud = compute_lower_hull_mud(
            lp, ln, grime_tri, hull_base_y, edge_wear, burned, coat, glass_guard_v1,
        );
        let iff_mud_guard = select(1.0, 0.82, is_livery);
        let rubber_or_dark_outer = max(
            select(0.0, 1.0, is_rubber),
            smoothstep(4.5, 8.5, abs(lp.z)) * (1.0 - smoothstep(0.12, 0.30, pre_mud_luma)),
        );
        let track_gate = select(0.0, 1.0, kin_active) * coat * (1.0 - burned) * glass_guard_v1;
        let track = compute_track_scroll(
            lp, hull_base_y, track_scroll, px_world, rubber_or_dark_outer, track_gate,
        );
        rgb = apply_mud_albedo(rgb, mud, iff_mud_guard) * track.albedo_mul;
        hull_fill = (1.0 - smoothstep(2.0, 13.0, lp.y - hull_base_y))
            * coat * (1.0 - burned) * glass_guard_v1 * iff_mud_guard;
        rgb = rgb * mix(1.0, 0.50, burned * 0.85 * coat);
        p.material.base_color = vec4<f32>(rgb, p.material.base_color.a);

        // Rotate object-local triplanar normal relief into world space before projecting onto p.N.
        let local_normal_to_world = transpose(mat3x3<f32>(
            local_from_world[0].xyz,
            local_from_world[1].xyz,
            local_from_world[2].xyz,
        ));
        let local_relief = scan.normal_delta + vec3<f32>(track.local_slope_x, 0.0, 0.0);
        let world_delta = (local_normal_to_world * local_relief)
            / max(length(local_normal_to_world * ln), 1e-5);
        let normal_gain = select(0.55, 0.14, is_glass) * coat;
        let tan_delta = world_delta - p.N * dot(p.N, world_delta);
        p.N = armor_unit(p.N + tan_delta * normal_gain, wn);

        // Apply scanned AO, roughness, and metallic while protecting glass & emissives.
        let ao_mod = mix(1.0, clamp(scan.orm.r, 0.35, 1.0), 0.75 * coat)
            * (1.0 - grime_val * 0.16 * coat)
            * (1.0 - mud.amount * 0.14)
            * mix(1.0, 0.78, burned * coat);
        p.diffuse_occlusion = p.diffuse_occlusion * ao_mod;

        let vent_glow = compute_vent_warmth(
            lp,
            hull_base_y,
            pre_mud_luma,
            p.diffuse_occlusion.r,
            grime_tri.b,
            vent_heat,
            track_gate,
        );
        p.material.emissive = vec4<f32>(p.material.emissive.rgb + vent_glow, p.material.emissive.a);

        var r_new = p.material.perceptual_roughness;
        var m_new = p.material.metallic;
        if is_glass {
            // `p.material.perceptual_roughness` already includes Bevy's geometric specular AA;
            // apply `spec_aa_var` only for the un-AA'd `scan.orm.g` blend weight (`0.35 * coat`).
            let g_mix = mix(r_new, scan.orm.g, 0.35 * coat);
            r_new = clamp(sqrt(clamp(g_mix * g_mix + spec_aa_var * (0.35 * coat), 0.0, 1.0)), 0.10, 0.38);
            m_new = 0.0;
        } else {
            let r_base = clamp(
                mix(r_new, clamp(scan.orm.g, 0.16, 0.96), 0.65 * coat)
                    + grime_val * 0.16 * coat
                    - edge_wear * 0.14 * wear_fade,
                0.16,
                0.98,
            );
            let brushed = (layer == 1 || layer == 2) && !is_livery;
            let finish_r = select(r_base, clamp(r_base, 0.30, 0.58), brushed);
            let dry_r = mix(r_base, select(finish_r, max(0.72, r_base), is_rubber), coat);
            let r_weathered = clamp(apply_mud_roughness(dry_r, mud) + track.rough_add, 0.16, 0.98);
            let dist_floor = mix(0.16, 0.34, smoothstep(0.8, 3.5, px_world));
            r_new = max(sqrt(clamp(r_weathered * r_weathered + spec_aa_var * (0.65 * coat), 0.0, 1.0)), dist_floor);
            if is_rubber {
                m_new = min(m_new, 0.08);
            } else {
                let m_base = clamp(mix(m_new, scan.orm.b, 0.55 * coat) + edge_wear * 0.22 * wear_fade, 0.0, 0.96);
                m_new = apply_mud_metallic(m_base, mud);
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

            // Living vehicle lower-hull mud/field-dust weathering, track belt scroll & engine-vent warmth.
            let kin_impact2 = resolve_opaque_impact(in.instance_index);
            let kin_active2 = kin_impact2.w >= 0.0;
            let track_scroll2 = select(0.0, kin_impact2.x, kin_active2);
            let vent_heat2 = select(0.0, clamp(kin_impact2.y, 0.0, 1.0), kin_active2);
            let hull_base_y2 = kin_impact2.z;
            let wear_fade2 = 1.0 - smoothstep(0.6, 2.2, px_world2);
            let edge_wear2 = clamp((length(dwn2_dx) + length(dwn2_dy)) * 1.15 * wear_fade2 * (0.45 + 0.55 * grime_tri.b), 0.0, 0.55);
            let pre_mud_luma2 = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            let mud2 = compute_lower_hull_mud(
                lp, ln, grime_tri, hull_base_y2, edge_wear2, burned, coat * params.x, glass_guard,
            );
            let dark_outer2 = smoothstep(4.5, 8.5, abs(lp.z))
                * (1.0 - smoothstep(0.12, 0.32, pre_mud_luma2))
                * smoothstep(0.42, 0.72, rough);
            let track_gate2 = select(0.0, 1.0, kin_active2) * macro_mask;
            let track2 = compute_track_scroll(
                lp, hull_base_y2, track_scroll2, px_world2, dark_outer2, track_gate2,
            );
            rgb = apply_mud_albedo(rgb, mud2, iff_guard) * track2.albedo_mul;
            hull_fill = (1.0 - smoothstep(2.0, 13.0, lp.y - hull_base_y2)) * macro_mask * iff_guard;
            p.material.base_color = vec4<f32>(rgb, p.material.base_color.a);

            if abs(track2.local_slope_x) > 0.001 {
                let local_n2w = transpose(mat3x3<f32>(
                    local_from_world[0].xyz,
                    local_from_world[1].xyz,
                    local_from_world[2].xyz,
                ));
                let world_slope = (local_n2w * vec3<f32>(track2.local_slope_x, 0.0, 0.0))
                    / max(length(local_n2w * ln), 1e-5);
                let tan_slope = world_slope - p.N * dot(p.N, world_slope);
                p.N = armor_unit(p.N + tan_slope, wn_vxm2);
            }

            p.diffuse_occlusion = p.diffuse_occlusion * (1.0 - mud2.amount * 0.14);
            p.material.metallic = apply_mud_metallic(p.material.metallic, mud2);
            let vent_glow2 = compute_vent_warmth(
                lp,
                hull_base_y2,
                pre_mud_luma2,
                p.diffuse_occlusion.r,
                grime_tri.b,
                vent_heat2,
                track_gate2,
            );
            p.material.emissive = vec4<f32>(p.material.emissive.rgb + vent_glow2, p.material.emissive.a);

            // Subtle macro roughness breakup (+-0.05 max) + slight matte dust settle on top faces + lower-hull mud roughness.
            let rough_jitter = (grime_tri.b - 0.5) * 0.08 + grime_tri.r * 0.015 + top_dust * 0.02 + side_streaks * 0.015;
            let rough_delta = clamp(rough_jitter, -0.05, 0.05) * macro_mask;
            let floor_macro = select(0.12, 0.78, rough >= 0.78);
            let r_macro = clamp(rough + rough_delta, floor_macro, 0.98);
            let track_r = mix(r_macro, max(0.72, r_macro), dark_outer2 * macro_mask);
            r_cur = clamp(apply_mud_roughness(track_r, mud2) + track2.rough_add, floor_macro, 0.98);
        }
        // Distance roughness floor keeps metallic VXM2 hulls shimmer-free (`pbr_fragment.wgsl`
        // already applied Kaplanyan geometric specular AA to `rough` once).
        let dist_floor2 = mix(0.12, 0.30, smoothstep(0.8, 3.5, px_world2)) * glass_guard;
        r_cur = max(r_cur, dist_floor2);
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
    let lit = apply_pbr_lighting(p);
    // Two hemispheres in exposed linear space, before fog and tone mapping.
    // Derive ground bounce and sky fill from live exposed scene sun + environment
    // irradiance so Dusk, Overcast, and unlit scenes never receive hardcoded Golden fill.
    var reflected = vec3<f32>(0.0);
    if hull_fill > 0.001 {
        let exposure = max(view_bindings::view.exposure, 0.0);
        var env_up = max(view_bindings::lights.ambient_color.rgb, vec3<f32>(0.0)) * exposure;
        var env_down = env_up * 0.45;
#ifdef ENVIRONMENT_MAP
        let probe_idx = view_bindings::light_probes.view_cubemap_index;
        let probe_scale = max(view_bindings::light_probes.intensity_for_view, 0.0) * exposure;
        if probe_idx >= 0 && probe_scale > 0.0 {
#ifdef MULTIPLE_LIGHT_PROBES_IN_ARRAY
            env_up += textureSampleLevel(
                view_bindings::diffuse_environment_maps[probe_idx],
                view_bindings::environment_map_sampler,
                vec3<f32>(0.0, 1.0, 0.0),
                0.0,
            ).rgb * probe_scale;
            env_down += textureSampleLevel(
                view_bindings::diffuse_environment_maps[probe_idx],
                view_bindings::environment_map_sampler,
                vec3<f32>(0.0, -1.0, 0.0),
                0.0,
            ).rgb * probe_scale;
#else
            env_up += textureSampleLevel(
                view_bindings::diffuse_environment_map,
                view_bindings::environment_map_sampler,
                vec3<f32>(0.0, 1.0, 0.0),
                0.0,
            ).rgb * probe_scale;
            env_down += textureSampleLevel(
                view_bindings::diffuse_environment_map,
                view_bindings::environment_map_sampler,
                vec3<f32>(0.0, -1.0, 0.0),
                0.0,
            ).rgb * probe_scale;
#endif
        }
#endif
        var sun_horiz = vec3<f32>(0.0);
        if view_bindings::lights.n_directional_lights > 0u {
            let sun_l = view_bindings::lights.directional_lights[0u];
            sun_horiz = max(sun_l.color.rgb, vec3<f32>(0.0))
                * (exposure * 0.318309886 * max(sun_l.direction_to_light.y, 0.0));
        }
        let ground_fill = min(
            (sun_horiz + env_up) * vec3<f32>(0.034, 0.031, 0.027) + env_down * 0.15,
            vec3<f32>(0.135),
        );
        let sky_fill = min(env_up * 0.22 + sun_horiz * 0.010, vec3<f32>(0.115));
        let sky_weight = saturate(0.5 + 0.5 * p.N.y);
        let fill = mix(ground_fill, sky_fill, sky_weight);
        let shade = 1.0 - smoothstep(0.025, 0.19, dot(lit.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)));
        reflected = p.material.base_color.rgb
            * (1.0 - p.material.metallic)
            * p.diffuse_occlusion
            * fill
            * (hull_fill * shade);
    }
    out.color = main_pass_post_lighting_processing(p, vec4<f32>(lit.rgb + reflected, lit.a));
    return out;
}
