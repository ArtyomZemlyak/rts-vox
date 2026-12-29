//! A single periodic mask of solar transmission. Bevy's directional
//! texture, ray-marched terrain and the fragment pass use identical R8
//! samples. No lighting or clock enters the simulation.
use bevy::{
    prelude::*,
    render::{
        render_resource::*,
        renderer::{RenderDevice, RenderQueue},
    },
};
use std::sync::OnceLock;

const DIM: u32 = 512;
// Decimetres. See projected_sun in world_irradiance.wgsl.
const PERIOD: f32 = 13600.;
// Offset chosen with both deployment zones in view over the opening minute.
pub const PIVOT: Vec3 = Vec3::new(6900., 272., 1750.);
const DRIFT: Vec3 = Vec3::new(21., 0., 12.);

/// Map-centred cloud projector anchor derived from authoritative world
/// dimensions and datum height (decimetres).
pub fn map_pivot(size: [u32; 3], ground_y: f32) -> Vec3 {
    Vec3::new(size[0] as f32 * 0.5, ground_y, size[2] as f32 * 0.5)
}

/// The cookie is perpendicular to the sun. Foreshorten its vertical axis
/// so the footprint on a horizontal plane keeps its physical scale.
/// Keep the original rotation and a unit Z axis for shadows and sunlight.
pub fn placement_at(pivot: Vec3, sun: Vec3, seconds: f32) -> (Vec3, Vec3) {
    (
        pivot + DRIFT * seconds,
        Vec3::new(0.5 * PERIOD, 0.5 * PERIOD * sun.y, 1.),
    )
}

pub fn placement(sun: Vec3, seconds: f32) -> (Vec3, Vec3) {
    placement_at(PIVOT, sun, seconds)
}

fn lattice(x: u32, y: u32, seed: u32) -> f32 {
    let v = x.wrapping_mul(0x9e3779b1) ^ y.wrapping_mul(0x85ebca77) ^ seed;
    let v = (v ^ (v >> 16)).wrapping_mul(0x7feb352d);
    let v = (v ^ (v >> 15)).wrapping_mul(0x846ca68b);
    (v ^ (v >> 16)) as f32 * (1. / 4294967296.)
}

// The integer cycles are powers of two. Wrap each lattice before
// interpolation, including the domain displacement, for a seamless field.
fn bank(uv: Vec2, cycles: UVec2, seed: u32) -> f32 {
    let p = uv * cycles.as_vec2();
    let i = p.floor().as_ivec2().as_uvec2();
    let f = p - p.floor();
    let t = f * f * (Vec2::splat(3.) - 2. * f);
    let value = |x: u32, y: u32| lattice(x & (cycles.x - 1), y & (cycles.y - 1), seed);
    let x = i.x.wrapping_add(1);
    let row = |y| value(i.x, y).lerp(value(x, y), t.x);
    row(i.y).lerp(row(i.y.wrapping_add(1)), t.y)
}

fn transmission(uv: Vec2) -> u8 {
    // Broad banks stretch across the sun, with smaller, softer wisps.
    let warp = Vec2::new(
        bank(uv, UVec2::splat(8), 619),
        bank(uv, UVec2::splat(8), 371),
    );
    let p = uv + (warp - 0.5) * 0.064;
    let cover = 0.52 * bank(p, UVec2::new(8, 16), 107)
        + 0.26 * bank(p, UVec2::splat(16), 109)
        + 0.14 * bank(p, UVec2::splat(32), 113)
        + 0.08 * bank(p, UVec2::splat(64), 127);
    let t = ((cover - 0.51) / 0.24).clamp(0., 1.);
    (255. * (1. - 0.65 * t * t * (3. - 2. * t))).round() as u8
}

fn pixels() -> &'static [u8] {
    static TILES: OnceLock<Vec<u8>> = OnceLock::new();
    TILES.get_or_init(|| {
        (0..DIM * DIM)
            .map(|p| {
                // The clustered decal sampler clamps after fract(). Duplicate the
                // border texels so crossing a tile cannot cause an intensity step.
                let axis = |v: u32| (v % (DIM - 1)) as f32 / (DIM - 1) as f32;
                let uv = Vec2::new(axis(p % DIM), axis(p / DIM));
                transmission(uv)
            })
            .collect()
    })
}

const SIZE: Extent3d = Extent3d {
    width: DIM,
    height: DIM,
    depth_or_array_layers: 1,
};

pub fn cookie() -> Image {
    let mut image = Image::new(
        SIZE,
        TextureDimension::D2,
        pixels().to_vec(),
        TextureFormat::R8Unorm,
        bevy::asset::RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = bevy::image::ImageSampler::linear();
    image
}

// Bevy binds the image indirectly through the clustered decal array.
// One immutable, single-channel copy lets the three custom passes use
// the same light without depending on bindless arrays.
#[derive(Resource, Clone)]
pub(crate) struct Deck(pub TextureView);

impl Deck {
    pub(super) fn upload(device: &RenderDevice, queue: &RenderQueue) -> Self {
        let desc = TextureDescriptor {
            label: Some("cloud bank transmission"),
            size: SIZE,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        };
        Self(
            device
                .create_texture_with_data(queue, &desc, TextureDataOrder::MipMajor, pixels())
                .create_view(&TextureViewDescriptor::default()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cloud_cookie_keeps_its_light_index_without_painting_a_red_decal() {
        use bevy::{
            ecs::system::RunSystemOnce,
            light::{ClusteredDecal, DirectionalLightTexture},
            pbr::decal::clustered::{extract_decals, RenderClusteredDecals},
            render::{sync_world::RenderEntity, MainWorld},
        };

        // Exercise Bevy's actual extraction order, including a light spawned
        // before a material decal, then hide each in successive frames.
        let mut render = World::new();
        render.init_resource::<RenderClusteredDecals>();
        let sun = render.spawn_empty().id();
        let mark = render.spawn_empty().id();
        let mut main = MainWorld::default();
        let mut images = Assets::<Image>::default();
        let projector = main.spawn((
            RenderEntity::from(sun),
            DirectionalLightTexture { image: images.add(cookie()), tiled: true },
            ViewVisibility::VISIBLE,
        )).id();
        let patch = main.spawn((
            RenderEntity::from(mark),
            ClusteredDecal {
                base_color_texture: Some(images.add(Image::default())),
                ..default()
            },
            ViewVisibility::VISIBLE,
        )).id();
        render.insert_resource(main);

        for (hide, material, total) in [(None, 1, 2), (Some(patch), 0, 1), (Some(projector), 0, 0)] {
            if let Some(e) = hide {
                render.resource_mut::<MainWorld>().entity_mut(e).insert(ViewVisibility::HIDDEN);
            }
            render.run_system_once(extract_decals).unwrap();
            let records = render.resource::<RenderClusteredDecals>();
            assert_eq!(records.material_decal_count(), material);
            assert_eq!(records.get(mark), (material > 0).then_some(0));
            assert_eq!(records.get(sun), (total > 0).then_some(material));
            assert_eq!(records.len(), total);
            assert_eq!(records.binding_index_to_textures.len(), total);
        }
    }

    #[test]
    fn overcast_uses_one_solar_mask_or_uniform_direct_light() {
        use crate::world_light::Mood;
        for range in [false, true] {
            for mood in [Mood::Golden, Mood::Dusk, Mood::Overcast] {
                let mut gas = super::super::GasParams::default();
                mood.for_site(crate::look::scene(), &mut gas, range);
                assert_eq!(gas.key_rgb.w >= 0.41, mood == Mood::Overcast);
            }
        }
        let common = include_str!("../terrain_common.wgsl");
        assert!(common.contains("return p.world_quality.x<=0.5 || p.key_rgb.w<0.41;"));
        for src in [include_str!("../gas_draw.wgsl"), include_str!("../water_pass.wgsl")] {
            let cloud = src.split_once("fn cloud_light(").unwrap().1;
            let projected = cloud.find("if projected_light() {return projected_sun(scene_sky,pos);}").unwrap();
            let uniform = cloud.find("if !analytic_cloud_shadows() {return 1.0;}").unwrap();
            assert!(projected < uniform && uniform < cloud.find("let track=").unwrap());
            assert!(src.contains("if !projected_light() && analytic_cloud_shadows() {"));
        }
        let pt = include_str!("../path_lighting.wgsl").split_once("fn pt_solar_rgb(").unwrap().1;
        assert!(pt.contains("var clouds = 1.;"));
        assert!(pt.contains("if projected_light() { clouds = projected_sun(scene_sky, ro); }"));
    }

    #[test]
    fn daylight_has_clear_and_shaded_ground_and_wraps_seamlessly() {
        let data = pixels();
        let mean = data.iter().map(|&v| v as u64).sum::<u64>() as f64 / (data.len() as f64 * 255.);
        let clear = data.iter().filter(|&&v| v >= 249).count() as f32 / data.len() as f32;
        let deep = data.iter().filter(|&&v| v <= 128).count() as f32 / data.len() as f32;
        assert!(
            (0.72..0.94).contains(&mean)
                && (0.36..0.76).contains(&clear)
                && (0.04..0.29).contains(&deep),
            "{mean} {clear} {deep}"
        );
        assert_eq!(cookie().data.as_deref(), Some(data));
        let size = DIM as usize;
        assert_eq!(&data[0..size], &data[data.len() - size..]);
        assert!(data.chunks_exact(size).all(|row| row[0] == row[size - 1]));
        for n in -256..768 {
            let p = Vec2::new(n as f32 / 512., 0.875);
            for u in [p, p.yx()] {
                assert_eq!(transmission(u), transmission(u + Vec2::new(3., -4.)));
            }
        }
        eprintln!("SOLAR mean={mean:.4} clear={clear:.4} deep={deep:.4}");
    }

    // The projected texture is optically asymmetric. Exercise both
    // level deployment rectangles sampled every 1.6 m on the actual
    // 20 Hz clock, so a change of sun or placement cannot consistently
    // put one player's starting army in deep shade.
    #[test]
    fn opening_minute_keeps_both_armies_readable() {
        let data = pixels();
        let sample = |uv: Vec2| {
            let at = ((uv - uv.floor()) * DIM as f32 - 0.5)
                .clamp(Vec2::ZERO, Vec2::splat((DIM - 1) as f32));
            let i = at.floor().as_uvec2();
            let f = at - at.floor();
            let value =
                |x: u32, y: u32| data[(y.min(DIM - 1) * DIM + x.min(DIM - 1)) as usize] as f32;
            let row = |y| value(i.x, y).lerp(value(i.x + 1, y), f.x);
            row(i.y).lerp(row(i.y + 1), f.y) / 255.
        };
        for mood in [
            crate::world_light::Mood::Golden,
            crate::world_light::Mood::Dusk,
        ] {
            let mut gas = super::super::GasParams::default();
            mood.for_site(crate::look::scene(), &mut gas, true);
            let sun = gas.sun.truncate();
            let mut worst = 0_f64;
            let mut mean = 0_f64;
            let mut floor = 1_f64;
            let mut initial = [0_f64; 2];
            for tick in (0..=1200).step_by(40) {
                let (centre, scale) = placement(sun, tick as f32 / 20.);
                let mut pose = Transform::from_translation(centre).with_scale(scale);
                pose.look_to(-sun, Vec3::Y);
                let xf = pose.compute_affine().inverse();
                let mut pair = [0_f64; 2];
                let mut count = 0;
                for x in (552..2370).step_by(16) {
                    for z in (552..2300).step_by(16) {
                        for (i, (a, b)) in [(x, z), (10000 - x, 10000 - z)].into_iter().enumerate()
                        {
                            let p = Vec3::new(a as f32, 272., b as f32);
                            let uv = xf.transform_point3(p).xy() * Vec2::new(-0.5, 0.5) + 0.5;
                            pair[i] += sample(uv) as f64;
                        }
                        count += 1;
                    }
                }
                assert_eq!(count, 12540);
                let pair = pair.map(|x| x / count as f64);
                if tick == 0 {
                    initial = pair;
                }
                let delta = (pair[0] - pair[1]).abs();
                worst = worst.max(delta);
                floor = floor.min(pair[0]).min(pair[1]);
                mean += delta / 31.;
            }
            eprintln!("SOLAR {mood:?}: start={initial:.4?} mean_diff={mean:.4} max_diff={worst:.4} min={floor:.4}");
            assert!(worst < 0.06 && floor > 0.81 && mean < 0.04);
        }
    }

    #[test]
    fn scene_projection_agrees_with_the_light_space_and_tracks_a_ray() {
        for mood in [
            crate::world_light::Mood::Golden,
            crate::world_light::Mood::Dusk,
            crate::world_light::Mood::Overcast,
        ] {
            let mut gas = super::super::GasParams::default();
            mood.for_site(crate::look::scene(), &mut gas, true);
            let sun = gas.sun.truncate();
            let az = sun.xz().normalize();
            let right = Vec2::new(az.y, -az.x);
            for t in [0., 1.4, 86., 300.] {
                let (centre, scale) = placement(sun, t);
                let mut pose = Transform::from_translation(centre).with_scale(scale);
                pose.look_to(-sun, Vec3::Y);
                let xf = pose.compute_affine().inverse();
                for p in [
                    Vec3::ZERO,
                    Vec3::new(1.2e4, 350., -280.),
                    Vec3::new(3411., 311., 4255.),
                ] {
                    let flat = (p - centre).xz() - sun.xz() * ((p.y - centre.y) / sun.y);
                    let uv = Vec2::splat(0.5) - Vec2::new(flat.dot(right), flat.dot(az)) / PERIOD;
                    for height in [-216., 0., 426., 5000.] {
                        let decal =
                            xf.transform_point3(p + sun * height).xy() * Vec2::new(-0.5, 0.5) + 0.5;
                        assert!(uv.distance(decal) < 1.5e-6, "{uv} {decal}");
                    }
                }
            }
        }
    }

    #[test]
    fn map_derived_pivot_centres_projection_and_tracks_rays_across_map_sizes() {
        for (size, ground_y) in [([10000, 1280, 10000], 272.), ([2048, 512, 4096], 16.)] {
            let pivot = map_pivot(size, ground_y);
            assert_eq!(
                pivot,
                Vec3::new(size[0] as f32 * 0.5, ground_y, size[2] as f32 * 0.5)
            );
            for mood in [
                crate::world_light::Mood::Golden,
                crate::world_light::Mood::Dusk,
                crate::world_light::Mood::Overcast,
            ] {
                let mut gas = super::super::GasParams::default();
                mood.for_site(crate::look::scene(), &mut gas, false);
                let sun = gas.sun.truncate();
                let az = sun.xz().normalize();
                let right = Vec2::new(az.y, -az.x);
                let (centre, scale) = placement_at(pivot, sun, 10.);
                assert_eq!(centre, pivot + Vec3::new(210., 0., 120.));
                let mut pose = Transform::from_translation(centre).with_scale(scale);
                pose.look_to(-sun, Vec3::Y);
                let xf = pose.compute_affine().inverse();
                let p = Vec3::new(pivot.x + 640., ground_y + 48., pivot.z - 512.);
                let flat = (p - centre).xz() - sun.xz() * ((p.y - centre.y) / sun.y);
                let uv = Vec2::splat(0.5) - Vec2::new(flat.dot(right), flat.dot(az)) / PERIOD;
                let decal =
                    xf.transform_point3(p + sun * 800.).xy() * Vec2::new(-0.5, 0.5) + 0.5;
                assert!(uv.distance(decal) < 1.5e-6, "{uv} {decal}");
            }
        }
    }
}
