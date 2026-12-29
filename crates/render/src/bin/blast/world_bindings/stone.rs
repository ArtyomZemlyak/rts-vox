//! Continuous stone PBR for stationary, destructible geological owners.
//! Geometry, collision and the visibility mask keep the normal WKM3 lifetime.
//! The ray scene retains a StandardMaterial proxy with the same source maps.
use bevy::{
    asset::uuid_handle,
    pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::{ShaderRef, ValidateShader},
};
use render::world_props::surface::SurfaceKind;

const SHADER: Handle<Shader> = uuid_handle!("7900d737-a1b8-4874-9631-ee0aa752378d");
pub(super) type Material = ExtendedMaterial<StandardMaterial, Strata>;

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub(super) struct Strata {
    #[texture(100)]
    #[sampler(101)]
    albedo: Handle<Image>,
    #[texture(102)]
    normal: Handle<Image>,
    #[texture(103)]
    orm: Handle<Image>,
    #[uniform(104)]
    params: Vec4,
}

impl MaterialExtension for Strata {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
}

pub(crate) fn plugin(app: &mut App) {
    if !app.world().contains_resource::<Assets<Shader>>() {
        app.init_asset::<Shader>();
    }
    let source = render::gas::world_shader_source(
        "bin/blast/world_bindings/stone.wgsl",
        include_str!("stone.wgsl"),
    );
    let mut shader = Shader::from_wgsl(source, "embedded/stone.wgsl");
    shader.validate_shader = ValidateShader::Enabled;
    app.world_mut()
        .resource_mut::<Assets<Shader>>()
        .insert(SHADER.id(), shader)
        .unwrap();
    app.add_plugins(MaterialPlugin::<Material>::default());
}

// The granite slot is also used by ore piles and industrial props. An
// authored atlas on such an object must not acquire a world projection.
pub(super) fn project(
    name: &str,
    surface: SurfaceKind,
    source: &mut StandardMaterial,
    materials: Option<&mut Assets<Material>>,
    scanned: bool,
) -> Option<Handle<Material>> {
    if surface != SurfaceKind::RockGranite
        || !(name.starts_with("crag_") || name == "boulder" || name.starts_with("boulder_"))
        || source.alpha_mode != AlphaMode::Opaque
    {
        return None;
    }
    let materials = materials?;
    let mut base = source.clone();
    // Let Bevy evaluate the existing vertex colours, direct light, ambient
    // occlusion, shadows, probes and exposure exactly once. Surface maps
    // are fetched in the extension, bypassing the old per-triangle UVs.
    let albedo = base.base_color_texture.take()?;
    let normal = base.normal_map_texture.take()?;
    let orm = base.metallic_roughness_texture.take()?;
    base.occlusion_texture = None;
    let gain = if scanned { 0.62 } else { 0.92 };
    let extension = Strata {
        albedo,
        normal,
        orm,
        params: Vec4::new(1. / 4.8, gain, 0.80, 0.),
    };
    // The secondary pass caches one colour per triangle. Calibrate the
    // mean of the repeating scan, keeping the original handles shareable.
    let c = source.base_color.to_linear();
    let adjust = if scanned {
        Vec3::new(0.86, 0.99, 1.39)
    } else {
        Vec3::ONE
    } * gain;
    source.base_color = Color::linear_rgba(
        c.red * adjust.x,
        c.green * adjust.y,
        c.blue * adjust.z,
        c.alpha,
    );
    Some(materials.add(Material { base, extension }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stone_projection_keeps_all_three_maps_for_rays_and_one_visible_material() {
        let mut bank = Assets::<Material>::default();
        let mut images = Assets::<Image>::default();
        let mut source = StandardMaterial {
            base_color_texture: Some(images.add(Image::default())),
            normal_map_texture: Some(images.add(Image::default())),
            metallic_roughness_texture: Some(images.add(Image::default())),
            perceptual_roughness: 0.87,
            ..default()
        };
        source.occlusion_texture = source.metallic_roughness_texture.clone();
        let original = source.clone();
        let stone = SurfaceKind::RockGranite;
        for kind in ["fab_heap_q1", "stone", "shore_berm_q0"] {
            assert!(project(kind, stone, &mut source, Some(&mut bank), true).is_none());
        }
        assert!(project("boulder", stone, &mut source, None, true).is_none());
        assert_eq!(source.base_color, original.base_color);
        let handle = project("crag_blade_q1", stone, &mut source, Some(&mut bank), true).unwrap();
        let owner = bank.get(&handle).unwrap();
        assert!(owner.base.base_color_texture.is_none());
        assert!(owner.base.occlusion_texture.is_none());
        assert!(owner.base.normal_map_texture.is_none());
        assert!(owner.base.metallic_roughness_texture.is_none());
        assert_eq!(owner.base.base_color, original.base_color);
        assert_eq!(
            owner.base.perceptual_roughness,
            original.perceptual_roughness
        );
        assert_eq!(
            Some(&owner.extension.albedo),
            original.base_color_texture.as_ref()
        );
        assert_eq!(
            Some(&owner.extension.normal),
            original.normal_map_texture.as_ref()
        );
        assert_eq!(
            Some(&owner.extension.orm),
            original.metallic_roughness_texture.as_ref()
        );
        assert_eq!(source.base_color_texture, original.base_color_texture);
        assert_eq!(source.normal_map_texture, original.normal_map_texture);
        assert_eq!(
            source.metallic_roughness_texture,
            original.metallic_roughness_texture
        );
        assert_ne!(source.base_color, original.base_color);
        assert_eq!(bank.len(), 1);
    }
}
