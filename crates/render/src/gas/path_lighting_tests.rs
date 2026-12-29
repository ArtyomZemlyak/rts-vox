//! CPU-only checks of the optional path kernel. No render device or adapter.
use super::{path_source, shadows};
use bevy::{
    asset::AssetId,
    render::render_resource::{DownlevelFlags, WgpuFeatures},
    shader::{Shader, ShaderCache, ValidateShader},
};
use naga::{AddressSpace, ImageClass, ImageDimension, StorageAccess, StorageFormat, TypeInner};

const PATH: &str = include_str!("../path_lighting.wgsl");
const CACHE: &str = include_str!("../radiance_cache_update.wgsl");

fn compose(cache: &str, path: &str) -> Option<String> {
    path_source::compose(
        concat!(
            include_str!("../terrain_common.wgsl"),
            "\n",
            include_str!("../terrain_surface.wgsl")
        ),
        &shadows::source(include_str!("../mesh_shadows.wgsl")),
        include_str!("../voxel_gi_common.wgsl"),
        include_str!("../world_irradiance.wgsl"),
        cache,
        path,
    )
}

#[test]
fn path_lighting_shader_cache_and_reachable_bindings() {
    // Includes dead bindings from the shared modules. What matters for wgpu
    // is the reachable set of the actual entry point after composition.
    let src = compose(CACHE, PATH).unwrap();
    assert!(CACHE.contains("ridge_sun(ro, sun, limit)"));
    assert_eq!(src.matches("fn ridge_sun(").count(), 1);
    let module =
        naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    assert_eq!(module.entry_points.len(), 1);
    let entry = &module.entry_points[0];
    assert_eq!(entry.name, path_source::ENTRY);
    assert_eq!(entry.stage, naga::ShaderStage::Compute);
    assert_eq!(entry.workgroup_size, [8, 8, 1]);
    let uses = info.get_entry_point(0);
    let mut groups = [Vec::new(), Vec::new()];
    for (handle, var) in module.global_variables.iter() {
        if uses[handle].is_empty() {
            continue;
        }
        let Some(slot) = &var.binding else {
            continue;
        };
        groups[slot.group as usize].push(slot.binding);
        let kind = &module.types[var.ty].inner;
        match (slot.group, slot.binding) {
            (0, 15..=17) => assert!(matches!(
                kind,
                TypeInner::Image {
                    dim: ImageDimension::D2, arrayed: false,
                    class: ImageClass::Storage { format: StorageFormat::Rgba16Float, access },
                } if *access == StorageAccess::STORE
            )),
            (0, 50) => assert!(matches!(
                kind,
                TypeInner::Image {
                    dim: ImageDimension::Cube,
                    arrayed: false,
                    class: ImageClass::Sampled { .. },
                }
            )),
            (0, 3 | 11 | 38 | 47 | 48) => assert_eq!(var.space, AddressSpace::Uniform),
            (0, 5 | 7 | 13 | 41) | (1, 1) => assert!(matches!(
                var.space, AddressSpace::Storage { access } if access == StorageAccess::LOAD
            )),
            (1, 0) => assert!(matches!(
                kind,
                TypeInner::AccelerationStructure {
                    vertex_return: false
                }
            )),
            _ => assert_eq!(var.space, AddressSpace::Handle),
        }
    }
    groups[0].sort_unstable();
    groups[1].sort_unstable();
    assert_eq!(
        groups[0],
        [
            2, 3, 5, 6, 7, 11, 13, 15, 16, 17, 21, 24, 26, 28, 34, 35, 36, 37, 38, 40, 41, 42, 43,
            44, 47, 48, 50
        ]
    );
    assert_eq!(groups[1], [0, 1]);

    let mut cache = ShaderCache::<(), ()>::new(
        (),
        WgpuFeatures::EXPERIMENTAL_RAY_QUERY,
        DownlevelFlags::all(),
        |_, _, _| Ok(()),
    );
    let id = AssetId::<Shader>::Uuid {
        uuid: bevy::asset::uuid::Uuid::from_u128(0x7061_7468_3238),
    };
    let mut shader = Shader::from_wgsl(src, "path_lighting.wgsl");
    shader.validate_shader = ValidateShader::Enabled;
    cache.set_shader(id, shader);
    cache.get(0, id, &[]).unwrap_or_else(|e| panic!("{e:?}"));
}

#[test]
fn path_lighting_scans_are_guarded_by_layer_counts_and_live_damage() {
    let start = PATH.find("fn pt_ground(").unwrap();
    let end = PATH.find("fn pt_mesh(").unwrap();
    let ground = &PATH[start..end];
    let before = |test: &str, action: &str| {
        assert!(ground.find(test).unwrap() < ground.find(action).unwrap());
    };
    before("p.terrain_pbr.x < 0.5 || layers < 12u", "pt_scan(layer,");
    before("p.world_quality.x < 0.5", "pt_scan(layer,");
    before("survey_layers < 6u", "textureSampleLevel(path_survey,");
    before("survey_layers >= 13u", "path_pbr_sampler, uv, 12,");
    before("if trust <= 0.001", "path_pbr_sampler, uv, 12,");
    before("path_pbr_sampler, uv, 12,", "service_route(");
    before("service_route(", "service_bed(");
    before("service_bed(", "valley_pigment(");
    before("survey_layers >= 23u", "path_pbr_sampler, uv, 22,");
    before("survey_layers >= 24u", "path_pbr_sampler, uv, 23,");
    before("if trust <= 0.001", "path_pbr_sampler, uv, 23,");
    before("excavation_weight(pos)", "let field = textureSampleLevel");
    before("distant_loss(", "let field = textureSampleLevel");
    before("let extended = layers >= 20u", "select(6u, 15u, extended)");
    assert!(
        ground.contains("min(textureNumLayers(path_albedo_h), textureNumLayers(path_rough_ao))")
    );
}

#[test]
fn path_lighting_keeps_fallback_and_uses_bounded_active_terrain() {
    assert!(!include_str!("../voxel_gi.wgsl").contains("rayQuery"));
    assert!(compose("", PATH).is_none());
    assert!(compose(CACHE, "").is_none());
    let partial = CACHE.replace("fn rc_trace_local(", "fn incompatible(");
    assert!(compose(&partial, PATH).is_none());
    for line in PATH.lines() {
        let code = line.split("//").next().unwrap();
        assert!(
            !code.contains('%') && !code.contains("normalize("),
            "{code}"
        );
    }
    for needle in [
        "const PT_MAX_SEGMENTS: u32 = 2u;",
        "const PT_MAX_SAMPLES: u32 = 4u;",
        "const PT_MAX_STRIDE: u32 = 4u;",
        "clamp(path_state.y, 1u, PT_MAX_SEGMENTS)",
        "clamp(path_state.z & 255u, 1u, PT_MAX_SAMPLES)",
        "gi_reflection_band(sid & 15u,normal_sample.w)",
        "if band < 3u && period > 0u",
        "textureStore(path_reflection, hp, local)",
        "clamp(path_state.w, 1u, PT_MAX_STRIDE)",
        "rc_trace_local(ro, rd, limit, PT_LOCAL_STEPS)",
        "rc_trace_distant_hier(ro, rd, ground.t, PT_DISTANT_STEPS)",
        "if ground.exhausted != 0u { return pt_empty(-1.); }",
        "if far.exhausted != 0u { return pt_empty(-1.); }",
        "if !rc_distant_mip6_layout(vec2<u32>(p.distant.xy)).valid",
        "if !(ground.t >= PT_NEAR) { return pt_empty(-1.); }",
        "0.5 * (*light).sun_disk_angular_size",
        "(u32(lamp.color_flags.w) & 1u) == 0u",
        "material == 0u || material == 15u",
        "cycles * samples + i",
        "pt_late_direct(ro, normal, v, mat, sun, solar_dir, secondary_key)",
        "pt_late_direct(secondary, hit.normal, -scatter.direction, hit.surface,",
        "pt_select_light(ro, normal, v, mat, light_key, vec3(0.), solar_dir)",
        "pt_select_light(ro, n, v, mat, key, source, direction)",
        "ridge_sun(ro, direction, PT_SUN_REACH)",
        "ridge_sun(origin, direction, PT_SUN_REACH)",
        "probe_radiance(scene_sky, rd, 0.)",
        "ray_surface(ro, rd, PT_NEAR, reach, shadow)",
    ] {
        assert!(PATH.contains(needle), "missing path guard: {needle}");
    }
    let shared = include_str!("../ray_surface.wgsl");
    for guard in [
        "select(0u, RAY_FLAG_TERMINATE_ON_FIRST_HIT, shadow)",
        "primitive >= (count - base) / step",
        "const RAY_LEAF_LIMIT: u32 = 24u;",
        "if n == RAY_LEAF_LIMIT { return ray_empty(-1.); }",
        "rayQueryGetCandidateIntersection(&query)",
        "rayQueryConfirmIntersection(&query)",
    ] {
        assert!(
            shared.contains(guard),
            "missing shared surface guard: {guard}"
        );
    }
    assert!(!shared.contains("RAY_FLAG_FORCE_OPAQUE"));
}

// CPU mirror of the integer permutation, excluding only the initial hash.
// Verify every possible rotation instead of depending on any particular hash.
#[test]
fn path_lighting_stride_covers_complete_and_partial_tiles_once() {
    for stride in 1u32..=4 {
        let count = stride * stride;
        for offset in 0..count {
            let mut visits = [0; 16];
            for frame in 0..count {
                let phase = (frame % count + offset) % count;
                let x = phase % stride;
                let y = (phase / stride + x) % stride;
                visits[(stride * y + x) as usize] += 1;
            }
            for w in 1..=stride {
                for h in 1..=stride {
                    for y in 0..h {
                        for x in 0..w {
                            assert_eq!(visits[(stride * y + x) as usize], 1);
                        }
                    }
                }
            }
        }
    }
}

// A fixed-light analytic case. For a normal-incidence view, the GGX VNDF
// maps the cap to N.H^2 = (1-u)/(1-u+alpha^2*u). Compare the sampled specular
// estimator against independent midpoint integration of pi*f*cos over L.
#[test]
fn path_lighting_visible_ggx_matches_the_direct_response() {
    fn g1(cosine: f64, a2: f64) -> f64 {
        2. * cosine / (cosine + (a2 + (1. - a2) * cosine * cosine).sqrt())
    }
    fn fresnel(cosine: f64) -> f64 {
        0.04 + 0.96 * (1. - cosine).powi(5)
    }
    let count = 16384;
    for roughness in [0.25f64, 0.5, 0.9] {
        let a2 = roughness.powi(4);
        let mut sampled = 0.;
        let mut integrated = 0.;
        for i in 0..count {
            let u = (f64::from(i) + 0.5) / f64::from(count);
            let nh2 = (1. - u) / (1. - u + a2 * u);
            let nl = 2. * nh2 - 1.;
            if nl > 0. {
                sampled += fresnel(nh2.sqrt()) * g1(nl, a2);
            }
            let h2 = 0.5 * (1. + u);
            let denom = 1. + h2 * (a2 - 1.);
            integrated += 0.5 * a2 / (denom * denom) * g1(u, a2) * fresnel(h2.sqrt());
        }
        let difference = (sampled - integrated).abs() / f64::from(count);
        assert!(
            difference < 1e-5,
            "roughness={roughness}, error={difference}"
        );
    }
}
