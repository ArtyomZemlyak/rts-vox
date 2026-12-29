//! Small, CPU-only copies of an existing albedo mip. Capture while the
//! original is still resident, before Bevy transfers render-only textures.
use super::*;
use bevy::{
    asset::RenderAssetUsages,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use render::model::polygon::bc;

const SIDE: usize = 128;
const MAX_TILES: usize = 128; // at most 8 MiB of RGBA8
type Id = AssetId<Image>;

pub(super) struct Tile {
    width: usize,
    height: usize,
    bytes: Vec<u8>,
    srgb: bool,
}

impl Tile {
    pub(super) fn read(image: &Image) -> Option<Self> {
        use TextureFormat::*;
        let desc = &image.texture_descriptor;
        if desc.dimension != TextureDimension::D2 || desc.size.depth_or_array_layers != 1 {
            return None;
        }
        let (compressed, srgb) = match desc.format {
            Rgba8UnormSrgb => (false, true),
            Rgba8Unorm => (false, false),
            Bc7RgbaUnormSrgb => (true, true),
            Bc7RgbaUnorm => (true, false),
            _ => return None,
        };
        let mut width = desc.size.width as usize;
        let mut height = desc.size.height as usize;
        if width == 0 || height == 0 || width.max(height) > 32768 || (compressed && width != height)
        {
            return None;
        }
        let mut tail = image.data.as_deref()?;
        for _ in 0..desc.mip_level_count {
            let count = if compressed {
                width.div_ceil(4) * height.div_ceil(4) * 16
            } else {
                width * height * 4
            };
            let (level, next) = tail.split_at_checked(count)?;
            if width.max(height) <= SIDE {
                let bytes = if compressed {
                    if !level.chunks_exact(16).all(bc::valid_rgba) {
                        return None;
                    }
                    let mut mip = Image::new_uninit(
                        Extent3d {
                            width: width as u32,
                            height: height as u32,
                            depth_or_array_layers: 1,
                        },
                        TextureDimension::D2,
                        desc.format,
                        RenderAssetUsages::MAIN_WORLD,
                    );
                    mip.data = Some(level.to_vec());
                    bc::expand(&mut mip);
                    if mip.texture_descriptor.format == desc.format {
                        return None;
                    }
                    mip.data?
                } else {
                    level.to_vec()
                };
                if bytes.len() != width * height * 4 {
                    return None;
                }
                return Some(Self {
                    width,
                    height,
                    bytes,
                    srgb,
                });
            }
            width = (width >> 1).max(1);
            height = (height >> 1).max(1);
            tail = next;
        }
        None
    }

    fn index(&self, uv: Vec2) -> usize {
        let at = |q: f32, n: usize| ((q.clamp(0., 1.) * n as f32) as usize).min(n - 1);
        4 * (at(uv.y, self.height) * self.width + at(uv.x, self.width))
    }

    fn alpha(&self, uv: Vec2) -> f32 {
        f32::from(self.bytes[self.index(uv) + 3]) / 255.
    }

    pub(super) fn sample(&self, uv: Vec2) -> Vec3 {
        let i = self.index(uv);
        let [r, g, b] = [self.bytes[i], self.bytes[i + 1], self.bytes[i + 2]];
        if self.srgb {
            let c = Color::srgb_u8(r, g, b).to_linear();
            Vec3::new(c.red, c.green, c.blue)
        } else {
            Vec3::new(r as f32, g as f32, b as f32) / 255.
        }
    }
}

#[derive(Default)]
pub(super) struct Paint {
    tiles: HashMap<Id, Tile>,
}

impl Paint {
    pub(super) fn evict(&mut self, id: Id) {
        self.tiles.remove(&id);
    }

    pub(super) fn get(&self, id: Option<Id>) -> Option<&Tile> {
        self.tiles.get(&id?)
    }

    pub(super) fn collect(
        &mut self,
        images: &Assets<Image>,
        materials: &Assets<StandardMaterial>,
        foliage: Option<&Assets<super::super::grass::FoliageMaterial>>,
    ) {
        // Preserve the actual atlas of the grouped pages through LOD
        // changes. The individual crowns use ordinary StandardMaterials.
        let layers = || {
            foliage
                .into_iter()
                .flat_map(|f| f.iter().map(|(_, m)| &m.base))
                .chain(materials.iter().map(|(_, m)| m))
                .filter(|m| matches!(m.alpha_mode, AlphaMode::Opaque | AlphaMode::Mask(_)))
        };
        let ids: HashSet<_> = layers()
            .flat_map(|m| {
                [
                    &m.base_color_texture,
                    &m.metallic_roughness_texture,
                    &m.emissive_texture,
                ]
            })
            .filter_map(|m| m.as_ref().map(Handle::id))
            .collect();
        self.tiles.retain(|id, _| ids.contains(id));
        if self.tiles.len() >= MAX_TILES {
            return;
        }
        // Preserve the albedo of the entire fleet before optional maps.
        for channel in 0..3 {
            for m in layers() {
                let Some(id) = [
                    &m.base_color_texture,
                    &m.metallic_roughness_texture,
                    &m.emissive_texture,
                ][channel]
                    .as_ref()
                    .map(Handle::id)
                else {
                    continue;
                };
                if self.tiles.contains_key(&id) {
                    continue;
                }
                if let Some(tile) = images.get(id).and_then(Tile::read) {
                    self.tiles.insert(id, tile);
                    if self.tiles.len() >= MAX_TILES {
                        return;
                    }
                }
            }
        }
    }
}

/// A projected stone keeps its StandardMaterial as a CPU source only.
/// Sample the existing mesh UVs so shared meshes still share one BLAS.
pub(super) fn source<'a>(
    materials: &'a Assets<StandardMaterial>,
    (material, shell, stone): (
        Option<&MeshMaterial3d<StandardMaterial>>,
        Option<&ShellBase>,
        Option<&StoneSource>,
    ),
    secondary: Option<&Secondary>,
) -> (Option<&'a StandardMaterial>, bool) {
    if let Some(stone) = stone {
        return (materials.get(stone.0.id()), true);
    }
    let base = material
        .map(|m| m.0.id())
        .or_else(|| shell.map(|v| v.0.0.id()))
        .and_then(|id| materials.get(id));
    (base, secondary == Some(&Secondary::RailBed))
}

/// Part of the BLAS material key. Transforms and the team tint vary per
/// instance. Roughness, metal and emissive state belong to the material.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(super) struct Recipe {
    pub maps: [Option<Id>; 3],
    pub repeat: bool,
    pub granite: bool,
    scales: [u32; 3],
    cutout: Option<[u32; 2]>,
}

impl Recipe {
    fn albedo(self, rgb: Vec3) -> Vec3 {
        if !self.granite {
            return rgb;
        }
        // Keep the hue transform in step with stone.wgsl. An instance
        // tint alone cannot lift the blue channel of a yellow scan.
        let gray = rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        rgb * 0.17 + Vec3::new(0.76, 0.81, 0.91) * gray
    }

    fn uv(self, p: Vec2) -> Vec2 {
        // Wrap stone and rail bed UVs after interpolation, including negative coordinates.
        if self.repeat { p - p.floor() } else { p }
    }

    pub fn from_material(m: &StandardMaterial, bank: &Paint, rock: bool) -> Self {
        let maps = if rock {
            [None; 3]
        } else {
            [
                &m.base_color_texture,
                &m.metallic_roughness_texture,
                &m.emissive_texture,
            ]
            .map(|tex| {
                tex.as_ref()
                    .map(Handle::id)
                    .filter(|id| bank.tiles.contains_key(id))
            })
        };
        let emission = if m.emissive_texture.is_some() && maps[2].is_none() {
            // A missing emission mask must never light up an entire hull.
            0.
        } else {
            m.emissive.red.max(m.emissive.green).max(m.emissive.blue)
        };
        Self {
            maps,
            repeat: false,
            granite: false,
            scales: [m.perceptual_roughness, m.metallic, emission].map(f32::to_bits),
            cutout: match m.alpha_mode {
                AlphaMode::Mask(cut) => {
                    Some([cut.to_bits(), m.base_color.to_linear().alpha.to_bits()])
                }
                _ => None,
            },
        }
    }
    pub fn read(self, source: &Mesh, bank: &Paint) -> Option<Arc<rays::Surface>> {
        let [albedo, orm, emit] = self.maps.map(|q| bank.get(q));
        let [roughness, metallic, emission] = self.scales.map(f32::from_bits);
        let coat = rays::Coating {
            rgb: Vec3::ONE,
            roughness,
            metallic,
            emission: if emit.is_some() { 0. } else { emission },
        };
        let sample = |p: Vec2| {
            let p = self.uv(p);
            let properties = orm.map_or(Vec3::ONE, |tile| tile.sample(p));
            rays::Coating {
                rgb: albedo.map_or(Vec3::ONE, |tile| self.albedo(tile.sample(p))),
                roughness: roughness * properties.y,
                metallic: metallic * properties.z,
                emission: emission * emit.map_or(1., |tile| tile.sample(p).max_element()),
            }
        };
        if let Some([threshold, scale]) = self.cutout {
            let layer = albedo?;
            rays::Surface::read_cutout(source, f32::from_bits(threshold), sample, |p| {
                f32::from_bits(scale) * layer.alpha(p)
            })
        } else {
            rays::Surface::read_coated(source, coat, sample)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn slab(n: u32, f: TextureFormat, bytes: Vec<u8>) -> Image {
        let mut img = Image::new_uninit(
            Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            f,
            RenderAssetUsages::RENDER_WORLD,
        );
        img.data = Some(bytes);
        img
    }

    #[test]
    fn stone_source_survives_without_standard_draw_material_and_wraps_uvs() {
        let mut materials = Assets::<StandardMaterial>::default();
        let handle = materials.add(StandardMaterial {
            base_color: Color::srgb(0.61, 0.58, 0.52),
            ..default()
        });
        let mut world = World::new();
        let entity = world
            .spawn((
                Mesh3d::default(),
                super::super::super::world_bindings::WorldProp,
                StoneSource(handle.clone()),
            ))
            .id();
        let mut query = world.query_filtered::<
            (
                Option<&MeshMaterial3d<StandardMaterial>>,
                Option<&ShellBase>,
                Option<&StoneSource>,
            ),
            (With<Mesh3d>, Eligible),
        >();
        let sources = query.get(&world, entity).unwrap();
        assert!(sources.0.is_none());
        let (base, repeat) = source(&materials, sources, None);
        assert!(std::ptr::eq(
            base.unwrap(),
            materials.get(handle.id()).unwrap()
        ));
        let stone = Recipe { repeat, granite: true, ..default() };
        let plain = Recipe { repeat, ..default() };
        assert_ne!(stone, plain);
        // Mean linear RGB of the 128px mip of Rock063 in WPK3.
        let scan = Vec3::new(0.2392, 0.2056, 0.0503);
        assert_eq!(plain.albedo(scan), scan);
        let gray = stone.albedo(scan);
        assert!((gray.max_element() - gray.min_element()) < 0.012);
        assert!(gray.min_element() > 0.18 && gray.max_element() < 0.22);
        assert_eq!(stone.uv(Vec2::new(-1.25, 2.125)), Vec2::new(0.75, 0.125));

        // A shared StandardMaterial alone must not turn a studio atlas into a tile.
        let atlas = MeshMaterial3d(handle);
        let direct = (Some(&atlas), None, None);
        assert!(!source(&materials, direct, None).1);
        assert!(source(&materials, direct, Some(&Secondary::RailBed)).1);
        assert!(!source(&materials, direct, Some(&Secondary::RailHead)).1);
    }

    #[test]
    fn secondary_tracks_wrap_world_uvs_but_studio_atlases_keep_their_edges() {
        let rail = Recipe { repeat: true, ..default() };
        let p = Vec2::new(-1.25, 106.125);
        assert_eq!(rail.uv(p), Vec2::new(0.75, 0.125));
        assert_eq!(Recipe::default().uv(Vec2::ONE), Vec2::ONE);
    }

    #[test]
    fn only_a_small_linearized_mip_is_copied_before_extraction() {
        let mut img = slab(256, TextureFormat::Rgba8UnormSrgb, vec![255; 4 * 256 * 256]);
        assert!(Tile::read(&img).is_none());
        img.texture_descriptor.mip_level_count = 2;
        assert!(Tile::read(&img).is_none());
        img.data
            .as_mut()
            .unwrap()
            .extend([128, 0, 0, 255].repeat(128 * 128));
        let tile = Tile::read(&img).unwrap();
        assert_eq!(tile.bytes.len(), 128 * 128 * 4);
        img.data = None;
        assert!((tile.sample(Vec2::ONE).x - 0.21586).abs() < 0.001);
        assert_eq!(tile.sample(Vec2::ZERO).y, 0.);
    }

    #[test]
    fn coverage_respects_linear_texture_alpha_and_material_threshold() {
        let mut images = Assets::<Image>::default();
        let texture = images.add(slab(
            2,
            TextureFormat::Rgba8UnormSrgb,
            [155, 110, 30, 128].repeat(4),
        ));
        let mut materials = Assets::<StandardMaterial>::default();
        let leaf = StandardMaterial {
            base_color_texture: Some(texture.clone()),
            alpha_mode: AlphaMode::Mask(0.42),
            ..default()
        };
        let handle = materials.add(leaf.clone());
        let mut bank = Paint::default();
        bank.collect(&images, &materials, None);
        let sample = bank.get(Some(texture.id())).unwrap();
        assert_eq!(sample.alpha(Vec2::ZERO), 128. / 255.);
        assert!(sample.sample(Vec2::ONE).y < 0.2);
        let recipe = Recipe::from_material(&leaf, &bank, false);
        assert!(recipe.cutout.is_some());
        let mut mesh = Mesh::new(
            bevy::render::render_resource::PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0., 0.], [1., 0.], [0., 1.]]);
        assert_eq!(recipe.read(&mesh, &bank).unwrap().len(), 1);
        let mut dark = leaf;
        dark.base_color = Color::srgba(1., 1., 1., 0.6);
        let tinted = Recipe::from_material(&dark, &bank, false);
        assert_ne!(recipe, tinted);
        assert!(tinted.read(&mesh, &bank).unwrap().is_empty());
        dark.alpha_mode = AlphaMode::Mask(0.2);
        assert!(Recipe::from_material(&dark, &bank, false)
            .read(&mesh, &bank)
            .is_some());
        bank.evict(texture.id());
        assert!(recipe.read(&mesh, &bank).is_none());
        drop(handle);
    }

    #[test]
    fn validated_bc7_tile_uses_the_model_decoder() {
        let mut block = vec![0xff; 16];
        block[0] = 0xc0; // BC7 mode 6 with both endpoints white
        let mut img = slab(4, TextureFormat::Bc7RgbaUnormSrgb, block);
        assert!(Tile::read(&img)
            .unwrap()
            .sample(Vec2::splat(0.35))
            .abs_diff_eq(Vec3::ONE, 0.001));
        img.data.as_mut().unwrap()[0] = 0x20;
        assert!(Tile::read(&img).is_none());
    }
}
