//! Analytical anisotropic velocity-stretched 2D Gaussian splats (`unsynced`).
//!
//! Pure presentation layer (`docs/13-gpu.md`): camera-tangent covariance
//! projection runs on CPU into compact 4-vertex / 2-triangle quads, shaded by
//! a self-contained WGSL Gaussian kernel with exact zero rim at `r = 1`.

use bevy::asset::{uuid_handle, RenderAssetUsages};
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef};
use bevy::pbr::{Material, MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, PrimitiveTopology, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::{Shader, ShaderRef};

use crate::geom::MeshBuf;

/// Embedded handle for [`splat.wgsl`].
pub const SPLAT_SHADER_HANDLE: Handle<Shader> =
    uuid_handle!("9f47b8e1-6c23-4d9a-8b14-3e72a905c12d");

/// Standard Gaussian falloff exponent `sigma^-2 = 4.5` (`G(r) = exp(-0.5 * 4.5 * r^2)`).
pub const SPLAT_SHARPNESS: f32 = 4.5;

/// Unlit analytical Gaussian splat material (`@group(3) @binding(0)`).
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct SplatMaterial {
    /// Linear RGBA multiplier applied to per-vertex colour and opacity.
    #[uniform(0)]
    pub tint: Vec4,
    /// `x`: Gaussian sharpness (`4.5`), `y`: hot core boost, `z`: `1.0` for additive, `0.0` for alpha blend.
    #[uniform(0)]
    pub params: Vec4,
    /// Transparency blend pipeline selection (`AlphaMode::Add` or `AlphaMode::Blend`).
    pub alpha_mode: AlphaMode,
}

impl Default for SplatMaterial {
    fn default() -> Self {
        Self::additive(LinearRgba::WHITE, 0.25)
    }
}

impl SplatMaterial {
    /// Order-independent additive emissive splat material (`AlphaMode::Add`).
    pub fn additive(tint: LinearRgba, core_boost: f32) -> Self {
        Self {
            tint: Vec4::new(tint.red, tint.green, tint.blue, tint.alpha),
            params: Vec4::new(SPLAT_SHARPNESS, core_boost, 1.0, 0.0),
            alpha_mode: AlphaMode::Add,
        }
    }

    /// Soft alpha-blended splat material (`AlphaMode::Blend`) for dust and smoke.
    pub fn blend(tint: LinearRgba) -> Self {
        Self {
            tint: Vec4::new(tint.red, tint.green, tint.blue, tint.alpha),
            params: Vec4::new(SPLAT_SHARPNESS, 0.0, 0.0, 0.0),
            alpha_mode: AlphaMode::Blend,
        }
    }
}

impl Material for SplatMaterial {
    fn fragment_shader() -> ShaderRef {
        SPLAT_SHADER_HANDLE.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        self.alpha_mode
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        if let Some(depth_stencil) = descriptor.depth_stencil.as_mut() {
            depth_stencil.depth_write_enabled = Some(false);
        }
        Ok(())
    }
}

/// Registers [`SplatMaterial`], [`crate::vfx_gpu::GpuVfxPlugin`], and
/// [`crate::nuclear_volume::NuclearVolumetricPlugin`], and embeds `splat.wgsl`.
pub struct SplatPlugin;

impl Plugin for SplatPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<MaterialPlugin<SplatMaterial>>() {
            app.add_plugins(MaterialPlugin::<SplatMaterial>::default());
        }
        if let Some(mut shaders) = app.world_mut().get_resource_mut::<Assets<Shader>>() {
            shaders
                .insert(
                    SPLAT_SHADER_HANDLE.id(),
                    Shader::from_wgsl(include_str!("splat.wgsl"), "render/src/splat.wgsl"),
                )
                .expect("splat shader");
        }
        if !app.is_plugin_added::<crate::nuclear_volume::NuclearVolumetricPlugin>() {
            app.add_plugins(crate::nuclear_volume::NuclearVolumetricPlugin);
        }
        if !app.is_plugin_added::<crate::vfx_gpu::GpuVfxPlugin>() {
            app.add_plugins(crate::vfx_gpu::GpuVfxPlugin);
        }
    }
}

/// Analytical 2D Gaussian splat kernel on normalized quad coordinates `u, v in [-1, 1]`.
///
/// Evaluates `exp(-0.5 * (u^2 + v^2) * 4.5) * (1 - r^2)^2` for `r^2 < 1` and
/// `0.0` at `r >= 1`, guaranteeing a smooth `C^1` zero boundary so quad edges
/// never show hard corners.
#[inline]
pub fn gaussian_kernel(u: f32, v: f32) -> f32 {
    let r2 = u * u + v * v;
    if r2 >= 1.0 {
        return 0.0;
    }
    let edge = 1.0 - r2;
    (-0.5 * r2 * SPLAT_SHARPNESS).exp() * edge * edge
}

/// Evaluates [`gaussian_kernel`] from `[0..1, 0..1]` UV coordinates.
#[inline]
pub fn gaussian_kernel_uv(uv: [f32; 2]) -> f32 {
    gaussian_kernel(uv[0] * 2.0 - 1.0, uv[1] * 2.0 - 1.0)
}

/// Orthonormal camera-plane splat basis and velocity-stretched semi-axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplatBasis {
    pub view: Vec3,
    pub major: Vec3,
    pub minor: Vec3,
    pub semi_major: f32,
    pub semi_minor: f32,
    pub aspect: f32,
}

/// Projects 3D velocity onto the camera tangent plane around `pos`, returning
/// an orthonormal right-handed `(major, minor, view)` frame and clamped semi-axes.
#[inline]
pub fn project_anisotropic_basis(
    pos: Vec3,
    velocity: Vec3,
    camera_pos: Vec3,
    radius: f32,
    stretch_scale: f32,
    max_aspect: f32,
) -> SplatBasis {
    let r = radius.max(1e-4);
    let stretch = stretch_scale.max(0.0);
    let max_a = max_aspect.max(1.0);

    let to_cam = camera_pos - pos;
    let view = if to_cam.length_squared() > 1e-10 {
        to_cam.normalize()
    } else {
        Vec3::Z
    };

    let v_perp = velocity - view * velocity.dot(view);
    let speed_perp = v_perp.length();

    let (major, minor, aspect) = if speed_perp >= 1e-3 {
        let maj = v_perp / speed_perp;
        let min = view.cross(maj).normalize();
        let asp = (1.0 + speed_perp * stretch).clamp(1.0, max_a);
        (maj, min, asp)
    } else {
        let ref_up = if view.y.abs() < 0.99 { Vec3::Y } else { Vec3::X };
        let cam_right = ref_up.cross(view).normalize();
        let cam_up = view.cross(cam_right).normalize();
        (cam_right, cam_up, 1.0)
    };

    SplatBasis {
        view,
        major,
        minor,
        semi_major: r * aspect,
        semi_minor: r,
        aspect,
    }
}

/// Appends one velocity-stretched camera-facing 4-vertex, 2-triangle Gaussian
/// splat quad (`UV` in `[0..1, 0..1]`) to `buf`.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn emit_anisotropic_splat(
    buf: &mut MeshBuf,
    pos: Vec3,
    velocity: Vec3,
    camera_pos: Vec3,
    radius: f32,
    stretch_scale: f32,
    max_aspect: f32,
    color: [f32; 4],
) {
    let basis = project_anisotropic_basis(
        pos,
        velocity,
        camera_pos,
        radius,
        stretch_scale,
        max_aspect,
    );
    let ax = basis.major * basis.semi_major;
    let ay = basis.minor * basis.semi_minor;
    let start = buf.pos.len() as u32;

    buf.pos.extend([
        (pos - ax - ay).to_array(),
        (pos + ax - ay).to_array(),
        (pos + ax + ay).to_array(),
        (pos - ax + ay).to_array(),
    ]);
    buf.nrm.extend([basis.view.to_array(); 4]);
    buf.col.extend([color; 4]);
    buf.uv
        .extend([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    buf.tan
        .extend([[basis.major.x, basis.major.y, basis.major.z, 1.0]; 4]);
    buf.idx
        .extend([start, start + 1, start + 2, start, start + 2, start + 3]);
}

/// Converts a splat [`MeshBuf`] into a Bevy [`Mesh`] retaining all 5 vertex
/// attributes required by [`SplatMaterial`] (inserting an invisible off-screen
/// placeholder quad when empty so Bevy 0.19's slab allocator stays valid).
pub fn splat_mesh(mut buf: MeshBuf) -> Mesh {
    if buf.is_empty() {
        emit_anisotropic_splat(
            &mut buf,
            Vec3::new(0.0, -1000.0, 0.0),
            Vec3::ZERO,
            Vec3::new(0.0, -1000.0, 1.0),
            0.01,
            0.0,
            1.0,
            [0.0; 4],
        );
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, buf.pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, buf.nrm)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, buf.col)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, buf.uv)
    .with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, buf.tan)
    .with_inserted_indices(Indices::U32(buf.idx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaussian_kernel_is_monotonic_radial_and_zero_at_rim() {
        assert!((gaussian_kernel(0.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((gaussian_kernel_uv([0.5, 0.5]) - 1.0).abs() < 1e-6);

        let mut prev = 1.0f32;
        for step in 1..=50 {
            let r = step as f32 / 50.0;
            let g_axis = gaussian_kernel(r, 0.0);
            let g_diag = gaussian_kernel(r * std::f32::consts::FRAC_1_SQRT_2, r * std::f32::consts::FRAC_1_SQRT_2);
            assert!(
                (g_axis - g_diag).abs() < 1e-6,
                "kernel is not radially symmetric at r={r}: {g_axis} vs {g_diag}"
            );
            if step < 50 {
                assert!(g_axis < prev && g_axis > 0.0, "non-monotonic at r={r}");
            } else {
                assert_eq!(g_axis, 0.0);
            }
            prev = g_axis;
        }

        // Exact zero on the unit circle and outside it (including all 4 quad corners).
        for (u, v) in [
            (1.0, 0.0),
            (-1.0, 0.0),
            (0.0, 1.0),
            (0.0, -1.0),
            (1.0, 1.0),
            (-1.0, 1.0),
            (1.0, -1.0),
            (-1.0, -1.0),
        ] {
            assert_eq!(gaussian_kernel(u, v), 0.0);
        }
        assert!(gaussian_kernel(0.98, 0.0) < 5e-4, "rim transition is not smooth");
    }

    #[test]
    fn covariance_projection_forms_orthonormal_camera_plane_basis() {
        let cameras = [
            Vec3::new(0.0, 80.0, 120.0),
            Vec3::new(0.0, 200.0, 0.0), // straight top-down (+Y view)
            Vec3::new(-150.0, 30.0, -90.0),
            Vec3::ZERO, // degenerate coincident camera fallback
        ];
        let velocities = [
            Vec3::ZERO,
            Vec3::new(25.0, 4.0, -12.0),
            Vec3::new(0.0, 80.0, 120.0), // purely radial toward first camera
            Vec3::new(0.0, 1.0, 0.0),
        ];
        let pos = Vec3::new(10.0, 5.0, -3.0);
        for cam in cameras {
            for vel in velocities {
                let b = project_anisotropic_basis(pos, vel, cam, 2.0, 0.15, 6.0);
                assert!((b.view.length() - 1.0).abs() < 1e-5);
                assert!((b.major.length() - 1.0).abs() < 1e-5);
                assert!((b.minor.length() - 1.0).abs() < 1e-5);
                assert!(b.view.dot(b.major).abs() < 1e-5);
                assert!(b.view.dot(b.minor).abs() < 1e-5);
                assert!(b.major.dot(b.minor).abs() < 1e-5);
                // Right-handed frame facing the camera.
                assert!((b.major.cross(b.minor) - b.view).length() < 1e-5);
            }
        }
    }

    #[test]
    fn velocity_elongation_clamps_between_one_and_max_aspect() {
        let pos = Vec3::ZERO;
        let cam = Vec3::new(0.0, 0.0, 100.0);
        // Zero velocity -> isotropic aspect = 1.0.
        let still = project_anisotropic_basis(pos, Vec3::ZERO, cam, 3.0, 0.2, 5.0);
        assert_eq!(still.aspect, 1.0);
        assert_eq!(still.semi_major, 3.0);
        assert_eq!(still.semi_minor, 3.0);

        // Motion purely along the view ray projects to zero tangent velocity -> aspect = 1.0.
        let head_on = project_anisotropic_basis(pos, Vec3::new(0.0, 0.0, 90.0), cam, 3.0, 0.2, 5.0);
        assert_eq!(head_on.aspect, 1.0);

        // Moderate tangent speed -> linear stretch aligned with v_perp.
        let mid = project_anisotropic_basis(pos, Vec3::new(10.0, 0.0, 25.0), cam, 3.0, 0.2, 5.0);
        assert!((mid.aspect - 3.0).abs() < 1e-5);
        assert!((mid.semi_major - 9.0).abs() < 1e-5);
        assert!((mid.semi_minor - 3.0).abs() < 1e-5);
        assert!((mid.major - Vec3::X).length() < 1e-5);

        // Very high speed clamps cleanly at max_aspect.
        let fast = project_anisotropic_basis(pos, Vec3::new(500.0, 0.0, 0.0), cam, 3.0, 0.2, 5.0);
        assert_eq!(fast.aspect, 5.0);
        assert!((fast.semi_major - 15.0).abs() < 1e-5);
        assert!((fast.semi_minor - 3.0).abs() < 1e-5);
    }

    #[test]
    fn emit_anisotropic_splat_produces_four_vertices_and_six_outward_indices() {
        let mut buf = MeshBuf::default();
        let cam = Vec3::new(20.0, 50.0, 80.0);
        for i in 0..5 {
            emit_anisotropic_splat(
                &mut buf,
                Vec3::new(i as f32 * 4.0, 10.0, -5.0),
                Vec3::new(12.0, 3.0, -6.0),
                cam,
                1.5,
                0.1,
                4.0,
                [4.0, 2.0, 0.5, 0.9],
            );
        }
        assert_eq!(buf.pos.len(), 20);
        assert_eq!(buf.nrm.len(), 20);
        assert_eq!(buf.col.len(), 20);
        assert_eq!(buf.uv.len(), 20);
        assert_eq!(buf.tan.len(), 20);
        assert_eq!(buf.idx.len(), 30);

        for tri in buf.idx.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| Vec3::from(buf.pos[i as usize]));
            let n = Vec3::from(buf.nrm[tri[0] as usize]);
            assert!(
                (b - a).cross(c - a).dot(n) > 0.0,
                "splat triangle faces away from camera"
            );
        }

        let mesh = splat_mesh(buf);
        assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
        assert!(mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
    }

    #[test]
    fn splat_wgsl_is_self_contained_and_free_of_banned_constructs() {
        use bevy::render::render_resource::{DownlevelFlags, WgpuFeatures};
        use bevy::shader::{ShaderCache, ValidateShader};

        let src = include_str!("splat.wgsl");
        for banned in ["#import", "#ifdef", "#ifndef", "#{", "i64", "%"] {
            assert!(
                !src.contains(banned),
                "splat.wgsl contains banned construct: {banned}"
            );
        }
        assert!(src.contains("@group(3) @binding(0)"));

        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x7422_0001_u128),
        };
        let mut shader = Shader::from_wgsl(src, "splat.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|err| panic!("splat.wgsl failed naga validation: {err:?}"));
    }
}

/// Gaussian streak bounded by the visible segment, with a round end-on fallback.
pub fn streak(buf: &mut MeshBuf, tail: Vec3, head: Vec3, eye: Vec3, width: f32, colour: [f32; 4]) {
    let half = (head - tail) * 0.5;
    let mid = tail + half;
    let view = (eye - mid).normalize_or(Vec3::Z);
    let extent = (half - view * half.dot(view)).length();
    let radius = width.max(0.01);
    let stretch = (1.0 / radius - 1.0 / extent.max(radius)).max(0.0);
    emit_anisotropic_splat(buf, mid, half, eye, radius, stretch, 128.0, colour);
}
