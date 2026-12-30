//! Shared optical response of the fruit, its living channels and hull tissue.
//! All layers keep the original opaque StandardMaterial for the ray scene.
use bevy::{
    asset::uuid_handle,
    pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::{ShaderRef, ValidateShader},
};

const SHADER: Handle<Shader> = uuid_handle!("541d7644-5261-4b6e-9f6c-89af006f1363");
pub(crate) type Living = ExtendedMaterial<StandardMaterial, Pellicle>;

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub(crate) struct Pellicle {
    /// Film coverage, relief in dm, scale of the rest coordinates and reserved.
    #[uniform(100)]
    response: Vec4,
}

impl MaterialExtension for Pellicle {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
}

pub(crate) fn material(base: StandardMaterial, wetness: f32, relief: f32) -> Living {
    Living {
        base,
        extension: Pellicle {
            response: Vec4::new(wetness, relief, 1., 0.),
        },
    }
}

pub(super) fn plugin(app: &mut App) {
    if !app.world().contains_resource::<Assets<Shader>>() {
        app.init_asset::<Shader>();
    }
    let code = render::gas::world_shader_source(
        "bin/blast/mycelium/tissue.wgsl",
        include_str!("tissue.wgsl"),
    );
    let mut shader = Shader::from_wgsl(code, "embedded/mycelium/tissue.wgsl");
    shader.validate_shader = ValidateShader::Enabled;
    app.world_mut()
        .resource_mut::<Assets<Shader>>()
        .insert(SHADER.id(), shader)
        .unwrap();
    app.add_plugins(MaterialPlugin::<Living>::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mycelium_wet_finish_keeps_opaque_material_for_secondary_hits() {
        let base = StandardMaterial {
            perceptual_roughness: 0.41,
            diffuse_transmission: 0.12,
            reflectance: 0.45,
            emissive: LinearRgba::rgb(0.25, 0.09, 0.02),
            ..default()
        };
        let lit = material(base.clone(), 0.8, 0.09);
        assert_eq!(lit.base.alpha_mode, AlphaMode::Opaque);
        assert_eq!(lit.base.perceptual_roughness, base.perceptual_roughness);
        assert_eq!(lit.base.emissive, base.emissive);
        assert_eq!(lit.base.diffuse_transmission, base.diffuse_transmission);
        assert!(!lit.base.unlit && lit.base.base_color_texture.is_none());
    }
}
