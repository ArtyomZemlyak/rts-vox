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

    pub(super) fn sample(&self, uv: Vec2) -> Vec3 {
        let at = |q: f32, n: usize| ((q.clamp(0., 1.) * n as f32) as usize).min(n - 1);
        let i = 4 * (at(uv.y, self.height) * self.width + at(uv.x, self.width));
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

    pub(super) fn collect(&mut self, images: &Assets<Image>, materials: &Assets<StandardMaterial>) {
        let ids: HashSet<_> = materials
            .iter()
            .filter(|(_, m)| m.alpha_mode == AlphaMode::Opaque)
            .flat_map(|(_, m)| {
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
            for (_, m) in materials.iter() {
                if m.alpha_mode != AlphaMode::Opaque {
                    continue;
                }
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

/// Part of the BLAS material key. Transforms and the team tint vary per
/// instance. Roughness, metal and emissive state belong to the material.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(super) struct Recipe {
    pub maps: [Option<Id>; 3],
    scales: [u32; 3],
}

impl Recipe {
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
            scales: [m.perceptual_roughness, m.metallic, emission].map(f32::to_bits),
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
        rays::Surface::read_coated(source, coat, |p| {
            let properties = orm.map_or(Vec3::ONE, |tile| tile.sample(p));
            rays::Coating {
                rgb: albedo.map_or(Vec3::ONE, |tile| tile.sample(p)),
                roughness: roughness * properties.y,
                metallic: metallic * properties.z,
                emission: emission * emit.map_or(1., |tile| tile.sample(p).max_element()),
            }
        })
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
