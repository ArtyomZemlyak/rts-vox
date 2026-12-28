//! Compose a separate RT-only module. Keep terrain traversal identical to the
//! live irradiance cache, including editable bricks and distant canopy masks.
pub(super) const ENTRY: &str = "build";

pub(super) fn compose(
    common: &str,
    shadows: &str,
    gi: &str,
    irradiance: &str,
    radiance_cache: &str,
    path: &str,
) -> Option<String> {
    // The prefix contains the bounded world trace, material table and cache
    // uniforms. Do not copy the cache update kernels or its light estimator.
    // Missing sections in external shader overrides leave standard GI intact.
    let (transport, _) = radiance_cache.split_once("fn rc_eval_combat_lights(")?;
    if !transport.contains("fn rc_trace_local(")
        || !transport.contains("fn rc_trace_distant_hier(")
        || !transport.contains("fn rc_material_emissive(")
        || !path.contains("fn build(")
        || [common, shadows, gi, irradiance]
            .iter()
            .any(|s| s.trim().is_empty())
    {
        return None;
    }
    let surfaces = include_str!("../ray_surface.wgsl");
    Some(format!(
        "enable wgpu_ray_query;\n{common}\n{shadows}\n{gi}\n{irradiance}\n{transport}\n{surfaces}\n{path}"
    ))
}
