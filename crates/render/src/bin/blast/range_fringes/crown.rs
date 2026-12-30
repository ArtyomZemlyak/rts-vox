//! Project the silhouettes of the static, out-of-bounds woodland into
//! two static sunlight channels and the sky view at installation. Nearby
//! pines can also enter the live directional cascades.
use super::{GroundSurvey, Site};
use bevy::prelude::*;
use render::{
    gas::FringeLight, ground_survey::HORIZON_LAYERS, world_props::instances::pine_variation,
};
use std::sync::Arc;

/// The same envelope drives interactive, elevated and atlas crowns.
/// Preserve the narrower stock silhouettes on legacy layouts.
pub(crate) fn forest_width(height: i32, scattered: bool) -> f32 {
    (height as f32 * 0.61).min(if scattered { 28. } else { 18. })
}

const DENSE_EXTRA: f32 = 0.3042;

/// Root-stable width for a scattered stand. Use the same authored
/// density as planting, before a road, a clearcut or a fallen neighbour
/// removes any trees. Sample other cells at the same within-cell phase.
/// This drives both shadow-casting geometry and its distant silhouette.
pub(crate) fn stand_spread(map: &modding::range::RangeLayout, x: i32, z: i32) -> f32 {
    let Some(regions) = map.forest_regions.as_ref().filter(|_| map.scattered_forest) else {
        return 1.;
    };
    let cover = |i, j| regions.iter().filter_map(|r| r.habitat_density(i, j)).max();
    let Some(centre) = cover(x, z) else { return 1.; };
    let sides: u32 = [(28, 0), (-28, 0), (0, 28), (0, -28)].into_iter()
        .map(|(i, j)| cover(x + i, z + j).unwrap_or(0))
        .sum();
    let density = (4 * centre + sides) as f32 * 0.125;
    // Keep summed projected crown area close to the source atlas.
    let f = ((density - 24.) / 51.).clamp(0., 1.);
    0.78 + DENSE_EXTRA * (f * f * (3. - 2. * f))
}

/// Vary projected needle area around its previous mean within dense stands.
/// Reuse the density already sampled for this root. The grid is rotated
/// relative to the planting lattice and stays fixed across cuts and streaming.
/// The stem, branch mesh, LOD thresholds and physical owner keep their scale.
pub(crate) fn crown_gain(x: i32, z: i32, spread: f32) -> f32 {
    if spread <= 1. {
        return 1.;
    }
    let t = ((spread - 1.) / (0.78 + DENSE_EXTRA - 1.)).min(1.);
    let dense = t * t * (3. - 2. * t);
    let u = (3 * x + 4 * z).div_euclid(5);
    let v = (4 * x - 3 * z).div_euclid(5);
    let field = super::patch(u, v, 140, [109, 71]) * 2. - 1.;
    (1. + 0.24 * dense * field).sqrt()
}

/// A painted clearing should lose high outliers before a sheltered stand.
/// Dampen the existing age offset only towards the physical stem height.
/// Never move a root or alter branch width, a budget key shared by all LODs.
/// No painted habitat gives spread == 1, preserving the original silhouette.
pub(crate) fn stand_height(age: f32, spread: f32) -> f32 {
    let damping = if spread < 1. && age > 1. {
        0.90 * ((1. - spread) / (1. - 0.78)).min(1.)
    } else if spread > 1. && age < 1. {
        0.50 * ((spread - 1.) / (0.78 + DENSE_EXTRA - 1.)).min(1.)
    } else {
        return age;
    };
    age + (1. - age) * damping
}

/// The upright cards are sunk 0.65 dm into the ground. Restore that much
/// length so the tip meets the local mesh even on a tall, mature pine.
pub(crate) fn forest_card(
    height: i32,
    spread: f32,
    var: &render::world_props::instances::PineVariation,
) -> (f32, f32) {
    let length = height as f32 * stand_height(var.height_scale, spread);
    (forest_width(height, true) * var.width_scale, length + 0.65)
}

pub(crate) fn dimensions(
    height: i32,
    spread: f32,
    var: &render::world_props::instances::PineVariation,
) -> (f32, f32) {
    let (width, height) = forest_card(height, 1., var);
    (width * spread, height.min(70.))
}

type Coverage = [f32; 3];

struct Grid {
    nx: usize,
    nz: usize,
    size: Vec2,
}

impl Grid {
    fn plane(&self) -> usize {
        self.nx * self.nz
    }

    // A porous crown also obscures the sky when the tree is already in
    // shadow. For a small horizontal disk, the diffuse transfer kernel at
    // radius d is proportional to H² / (H² + d²)². Its integral out to d
    // is d² / (H² + d²). Use three radial bins, with the finite disk radius
    // included in H to bound the value directly beneath a wide crown.
    fn diffuse(
        &self,
        energy: &mut [Coverage],
        centre: Vec2,
        h: f32,
        width: f32,
        mut on_ground: impl FnMut(Vec2) -> f32,
    ) {
        let radius = width * 0.36;
        let area = std::f32::consts::PI * radius * radius;
        let scale = h.hypot(radius);
        // Keep only the local 80% of the kernel (d <= 2H). Half of
        // the integral lies under d <= H. Bilinear splats cover the bin
        // interiors; the far atlas integrates the same projected area.
        let mut tap = |p, weight| {
            let gain = on_ground(p).clamp(0., 1.);
            if gain > 0. {
                self.scatter(energy, p, 2, area * weight * gain);
            }
        };
        tap(centre, 0.20);
        for axis in [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y] {
            tap(centre + axis * (0.734 * scale), 0.075);
            tap(centre + (axis + axis.perp()) * (0.964 * scale), 0.075);
        }
    }

    fn scatter(&self, energy: &mut [Coverage], pos: Vec2, channel: usize, area: f32) {
        let map = pos / self.size;
        let edge = (-map).max(map - Vec2::ONE);
        let r = edge.max_element();
        if r <= 0. {
            return;
        }
        let dims = vec2(self.nx as f32, self.nz as f32);
        let cell_area = (self.size.x * self.size.y) / (dims.x * dims.y);
        let ring = r * dims.max_element();
        let rows = self.nz / 4;
        // The last fine row reads the same visibility as the outer grid.
        // Deposit into *both* footprints within the transition, then filter.
        if ring >= rows as f32 - 12. {
            let at = (map * 0.2 + Vec2::splat(0.4)) * dims - Vec2::splat(0.5);
            splat(
                energy,
                self.nx,
                0,
                self.nz,
                at,
                channel,
                area / (25. * cell_area),
            );
        }
        if ring < rows as f32 {
            let (side, along) = if edge.x >= edge.y {
                (2 + usize::from(map.x > 1.), map.y)
            } else {
                (usize::from(map.y > 1.), map.x)
            };
            let stretch = 1. + 2. * r;
            let at = vec2((along + r) * (dims.x - 1.) / stretch, ring);
            let area_per_cell =
                self.size.x * self.size.y * stretch / ((dims.x - 1.) * dims.max_element());
            splat(
                energy,
                self.nx,
                self.nz + side * rows,
                rows,
                at,
                channel,
                area / area_per_cell,
            );
        }
    }
}

fn splat(
    energy: &mut [Coverage],
    nx: usize,
    row: usize,
    count: usize,
    pos: Vec2,
    channel: usize,
    area: f32,
) {
    let [x, z] = pos.floor().as_ivec2().to_array();
    let [fx, fz] = (pos - pos.floor()).to_array();
    for (j, v) in [(z, 1. - fz), (z + 1, fz)] {
        for (i, u) in [(x, 1. - fx), (x + 1, fx)] {
            if (i as usize) < nx && (j as usize) < count {
                energy[(row + j as usize) * nx + i as usize][channel] += area * u * v;
            }
        }
    }
}

pub(super) struct Exposure {
    grid: Grid,
    suns: [(Vec2, f32); 2],
    energy: Vec<Coverage>,
}

impl Exposure {
    pub(super) fn new(survey: &GroundSurvey) -> Option<Self> {
        let [nx, nz] = survey.grid().map(|n| n as usize);
        if survey.layers() < HORIZON_LAYERS || nz / 4 < 12 || survey.exterior.is_none() {
            return None;
        }
        Some(Self {
            grid: Grid {
                nx,
                nz,
                size: Vec2::from_array(survey.size.map(|v| v as f32)),
            },
            suns: survey
                .suns
                .map(|[e, a]| (vec2(a.sin(), a.cos()), e.tan().clamp(0.11, 12.))),
            energy: vec![[0.; 3]; 2 * nx * nz],
        })
    }

    pub(super) fn pine(&mut self, survey: &GroundSurvey, site: Site) {
        let [x, _, z] = site.base;
        let var = pine_variation(x, z);
        let root = vec2(x as f32 + 0.5, z as f32 + 0.5) + var.jitter_xz;
        let Some((floor, slope)) = survey.exterior_surface(root.x, root.y) else {
            return;
        };
        let (width, h) = dimensions(site.size.round() as i32, 1.08 + 0.29 * site.moisture, &var);
        let tip = var.rest_rotation() * Vec3::Y * h;
        let slope = Vec2::from_array(slope);
        let centre = root + 0.42 * tip.xz();
        let height = (0.42 * tip.y).max(0.1);
        self.grid
            .diffuse(&mut self.energy, centre, height, width, |p| {
                let Some((y, _)) = survey.exterior_surface(p.x, p.y) else {
                    return 0.;
                };
                // No contact across a ravine or onto a higher ledge.
                (1. - ((floor - y) / height).abs()).max(0.)
            });
        for (channel, (dir, tangent)) in self.suns.into_iter().enumerate() {
            // Intersect the stem axis with its local receiver plane. Bound
            // grazing rays and clip samples that crossed another ridge.
            let denom = (tangent - dir.dot(slope)).max(0.48 * tangent);
            let run = ((tip.y - slope.dot(tip.xz())) / denom).clamp(0., 410.);
            let end = tip.xz() - dir * run;
            let length = end.length().max(width * 0.55);
            let steps = (length / 11.).ceil().clamp(2., 40.) as u32;
            for k in 0..steps {
                let t = (k as f32 + 0.5) / steps as f32;
                let p = root + t * end;
                let Some((y, _)) = survey.exterior_surface(p.x, p.y) else {
                    continue;
                };
                let expected = floor + t * (tip.y - tangent * run);
                let support = (1. - (y - expected).abs() / (0.32 * h + 8.)).clamp(0., 1.);
                let crown = if t < 0.18 { 0.12 } else { (1. - t) / 0.82 };
                let area = length * width * crown * support / steps as f32;
                self.grid.scatter(&mut self.energy, p, channel, area);
            }
        }
    }

    pub(super) fn finish(mut self, source: Arc<GroundSurvey>) -> Arc<FringeLight> {
        let grid = self.grid;
        let (nx, nz) = (grid.nx, grid.nz);
        let rows = nz / 4;
        let plane = grid.plane();
        let mut bytes = source.pixels()[14 * plane * 4..16 * plane * 4].to_vec();
        let (far, belt) = self.energy.split_at_mut(plane);
        // Two sides address the very same corner. Reunite their splats.
        for (i, a, j, b) in [
            (0, 0, 2, 0),
            (0, nx - 1, 3, 0),
            (1, 0, 2, nx - 1),
            (1, nx - 1, 3, nx - 1),
        ] {
            for r in 0..rows {
                let left = (i * rows + r) * nx + a;
                let right = (j * rows + r) * nx + b;
                for ch in 0..3 {
                    let sum = belt[left][ch] + belt[right][ch];
                    belt[left][ch] = sum;
                    belt[right][ch] = sum;
                }
            }
        }
        // Filter coverage, keeping the final strip coincident with the far
        // grid. Combine tree and terrain visibility below. Preserve the crest.
        for side in 0..4 {
            for ring in rows.saturating_sub(8)..rows {
                let r = ring as f32 / nx.max(nz) as f32;
                let across = if side % 2 == 0 { -r } else { 1. + r };
                let blend = ((rows - 1 - ring) as f32 / 7.).min(1.);
                let t = blend * blend * (3. - 2. * blend);
                for i in 0..nx {
                    let along = (i as f32 / (nx - 1) as f32) * (1. + 2. * r) - r;
                    let uv = if side < 2 {
                        vec2(along, across)
                    } else {
                        vec2(across, along)
                    };
                    let at = (uv * 0.2 + Vec2::splat(0.4)) * vec2(nx as f32, nz as f32)
                        - Vec2::splat(0.5);
                    let [x, z] = at.floor().as_ivec2().to_array();
                    let [fx, fz] = (at - at.floor()).to_array();
                    let cell = &mut belt[(side * rows + ring) * nx + i];
                    for ch in 0..3 {
                        let row = |j: i32| {
                            let idx = j.clamp(0, nz as i32 - 1) as usize * nx;
                            let v = |i: i32| far[idx + i.clamp(0, nx as i32 - 1) as usize][ch];
                            v(x) * (1. - fx) + v(x + 1) * fx
                        };
                        let distant = row(z) * (1. - fz) + row(z + 1) * fz;
                        cell[ch] = cell[ch] * t + distant * (1. - t);
                    }
                }
            }
        }
        for (pixel, coverage) in bytes.chunks_exact_mut(4).zip(self.energy) {
            for ch in 0..2 {
                if coverage[ch] > 0. {
                    let transmit = 0.12 + 0.88 * (-1.38 * coverage[ch]).exp();
                    pixel[ch] = (pixel[ch] as f32 * transmit).round() as u8;
                }
            }
            if coverage[2] > 0. {
                let sky = 0.22 + 0.78 * (-coverage[2]).exp();
                pixel[2] = (pixel[2] as f32 * sky).round() as u8;
            }
        }
        Arc::new(FringeLight { source, bytes })
    }
}

// Mirror gas_draw::exterior_address. Sample the combined terrain and
// canopy field at the same texel centres as the receiver on the ground.
// Layer zero is the broad survey. Layer one contains four fine strips.
impl Grid {
    fn transmission(&self, pixels: &[u8], world: Vec2) -> Vec3 {
        let map = world / self.size;
        let edge = (-map).max(map - Vec2::ONE);
        let r = edge.max_element();
        let dim = vec2(self.nx as f32, self.nz as f32);
        let ring = r * dim.max_element();
        let rows = self.nz / 4;
        let (uv, base, last) = if r > 0. && rows >= 12 && ring < (rows - 1) as f32 {
            let (side, along) = if edge.x >= edge.y {
                (2 + usize::from(map.x > 1.), map.y)
            } else {
                (usize::from(map.y > 1.), map.x)
            };
            let x = (along + r) / (1. + 2. * r) * (dim.x - 1.);
            (vec2(x, ring), self.nz + side * rows, rows - 1)
        } else {
            (
                (map * 0.2 + Vec2::splat(0.4)) * dim - Vec2::splat(0.5),
                0,
                self.nz - 1,
            )
        };
        let p = uv.clamp(Vec2::ZERO, vec2(dim.x - 1., last as f32));
        let [x, z] = p.as_uvec2().to_array().map(|q| q as usize);
        let [tx, tz] = p.fract().to_array();
        let row = |j: usize| {
            let load = |i: usize| {
                let k: usize = 4 * (i + self.nx * (base + j));
                Vec3::new(pixels[k] as f32, pixels[k + 1] as f32, pixels[k + 2] as f32)
            };
            load(x).lerp(load((x + 1).min(self.nx - 1)), tx)
        };
        row(z).lerp(row((z + 1).min(last)), tz) * (1. / 255.)
    }
}

// One-time vertex transfer for the non-interactive woodland only. No
// additional bindings or mip-chain lookups in the foliage pixel stage.
pub(super) fn illuminate(light: &FringeLight, mesh: &mut super::grass::TileGeometry) {
    let [nx, nz] = light.source.grid().map(|v| v as usize);
    if nx < 2
        || nz < 48
        || light.source.layers() < HORIZON_LAYERS
        || light.bytes.len() != 8 * nx * nz
    {
        return;
    }
    let grid = Grid {
        nx,
        nz,
        size: Vec2::from_array(light.source.size.map(|v| v as f32)),
    };
    let direction = light
        .source
        .suns
        .map(|[el, az]| -vec2(az.sin(), az.cos()) / el.tan().clamp(0.11, 12.));
    let ground = &light.source.pixels()[14 * nx * nz * 4..16 * nx * nz * 4];
    for (&[x, _, z], uv) in mesh.positions.iter().zip(&mut mesh.uvs_b) {
        let h = uv[1];
        if h <= 0. || !h.is_finite() {
            continue;
        }
        let world = vec2(x, z);
        let floor = grid.transmission(&light.bytes, world);
        // Project a vertex along each baked sun onto the plane at its
        // root. Sample terrain alone at that receiver to avoid counting
        // this tree's own shadow near the crown. This is approximate on
        // steep slopes, so only lift the sun from below, and cap travel.
        let mut upper = floor.xy();
        if uv[0] > 0. {
            for i in 0..2 {
                let p = world + (direction[i] * uv[0]).clamp_length_max(410.);
                let sample = if p == p.clamp(Vec2::ZERO, grid.size) {
                    // This footprint has crossed into live terrain.
                    Vec3::ONE
                } else {
                    grid.transmission(ground, p)
                };
                upper[i] = upper[i].max(sample[i]);
            }
        }
        uv[1] = encode_light(floor, upper, uv[0] / h);
    }
}

fn encode_light(cover: Vec3, upper: Vec2, height: f32) -> f32 {
    let t = height.clamp(0., 1.);
    let sky = 0.19 + 0.81 * cover.z;
    let open = t * (0.66 + 0.17 * t);
    let through = cover.xy().lerp(upper, open);
    let transfer = through.extend(sky + (1. - sky) * t * 0.54);
    let [a, b, c] = (transfer.clamp(Vec3::ZERO, Vec3::ONE) * 255.)
        .round()
        .as_uvec3()
        .to_array();
    // Exactly representable as a negative f32. Decode in the forward
    // vertex shader, before interpolation. The wind pivot remains in X.
    -(((a | b << 8 | c << 16) + 1) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canopy_light_packing_preserves_independent_suns_and_sky() {
        let decode = |packed: f32| {
            assert!(packed >= -16777216. && packed < 0.);
            let [a, b, c, zero] = ((-packed - 1.) as u32).to_le_bytes();
            assert_eq!(zero, 0);
            Vec3::new(a as f32, b as f32, c as f32) / 255.
        };
        let open = encode_light(Vec3::ONE, Vec2::ONE, 1.);
        assert_eq!(open, -16777216.);
        assert_eq!(decode(open), Vec3::ONE);
        let shade = Vec3::new(0.06, 0.82, 0.21);
        let low = decode(encode_light(shade, Vec2::ONE, 0.));
        let high = decode(encode_light(shade, Vec2::ONE, 1.));
        assert!(low.xy().abs_diff_eq(shade.xy(), 0.002));
        assert!(low.z > shade.z && high.z < 1.);
        assert!(high.cmpgt(low).all() && high.x < high.y);
        assert!(decode(encode_light(Vec3::ZERO, Vec2::ZERO, 0.99)).xy() == Vec2::ZERO);
    }

    #[test]
    fn canopy_light_matches_the_four_belts_and_switches_to_coarse_at_the_edge() {
        let grid = Grid {
            nx: 64,
            nz: 48,
            size: vec2(640., 480.),
        };
        let mut bytes = vec![0u8; grid.plane() * 8];
        for (i, p) in bytes.chunks_exact_mut(4).enumerate() {
            let row = i / grid.nx;
            let colour = if row < grid.nz {
                [231, 20, 255, 170]
            } else {
                let y = row - grid.nz;
                [
                    32 * (1 + y / 12) as u8,
                    10 * (y % 12) as u8,
                    (i % grid.nx) as u8,
                    0,
                ]
            };
            p.copy_from_slice(&colour);
        }
        let sample = |p| grid.transmission(&bytes, p) * 255.;
        for (i, p) in [
            vec2(320., -18.75),
            vec2(320., 498.75),
            vec2(-25., 240.),
            vec2(665., 240.),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(
                sample(p).abs_diff_eq(vec3(32. * (i as f32 + 1.), 25., 31.5), 0.001),
                "{i} {:?}",
                sample(p)
            );
        }
        for p in [
            vec2(-110., 240.),
            vec2(320., 480.),
            vec2(-5000., -5000.),
            vec2(640., 2600.),
        ] {
            assert!(sample(p).abs_diff_eq(vec3(231., 20., 255.), 0.001));
        }
        // Diagonal tie follows the lateral strip in exterior_address.
        assert!((sample(vec2(-20., -15.)).x - 96.).abs() < 0.001);
    }

    #[test]
    fn canopy_dense_groups_trade_area_locally_and_preserve_open_edges() {
        let dense = 0.78 + DENSE_EXTRA;
        let mut area = 0.;
        let mut nearby = 0.;
        let mut distant = 0.;
        let mut low = 0;
        let mut high = 0;
        for i in 0..96 {
            for j in 0..96 {
                let (x, z) = (i * 57, j * 59);
                assert_eq!(crown_gain(x, z, 0.78), 1.);
                assert_eq!(crown_gain(x, z, 1.), 1.);
                let g = crown_gain(x, z, dense);
                assert_eq!(g, crown_gain(x, z, dense));
                assert!((0.87..=1.115).contains(&g));
                low += i32::from(g < 0.94);
                high += i32::from(g > 1.06);
                area += g * g;
                nearby += (g - crown_gain(x + 28, z, dense)).powi(2);
                distant += (g - crown_gain(x + 280, z, dense)).powi(2);
            }
        }
        assert!(low > 200 && high > 200);
        assert!(nearby < 0.35 * distant);
        assert!((area / (96. * 96.) - 1.).abs() < 0.03);
    }

    #[test]
    fn canopy_habitat_only_reduces_deviation_from_physical_height() {
        for age in [0.72, 0.88, 0.92, 1., 1.10, 1.12, 1.28] {
            assert_eq!(stand_height(age, 1.), age);
            let mut previous = 0.;
            for step in 0..=100 {
                let spread = 0.78 + DENSE_EXTRA * step as f32 / 100.;
                let height = stand_height(age, spread);
                assert!(height >= previous);
                assert!((height - 1.).abs() <= (age - 1.).abs());
                assert!((age.min(1.)..=age.max(1.)).contains(&height));
                previous = height;
            }
        }
        assert!(stand_height(0.8, 1.0842) > 0.89);
        assert!(stand_height(1.2, 0.78) < 1.03);
    }

    #[test]
    fn canopy_spread_respects_painted_forest_gaps_and_unpainted_layouts() {
        let mut map = crate::range_woods::canopy_fixture();
        map.scattered_forest = true;
        assert_eq!(stand_spread(&map, 144, 144), 1.);
        {
            let r = &mut map.forest_regions.as_mut().unwrap()[0];
            // [64,224) touches cells 2 through 7 in both directions.
            r.habitat = "f".repeat(36);
            assert_eq!(r.habitat_density(144, 144), Some(100));
            assert_eq!(r.habitat_density(63, 144), None);
            assert_eq!(r.habitat_density(224, 144), None);
            assert_eq!(r.habitat_density(64, 64), None);
        }
        let dense = stand_spread(&map, 144, 144);
        assert!(dense > 1.);
        assert_eq!(stand_spread(&map, 0, 0), 1.);
        let r = &mut map.forest_regions.as_mut().unwrap()[0];
        r.habitat = "0".repeat(36);
        assert_eq!(r.habitat_density(144, 144), Some(0));
        let sparse = stand_spread(&map, 144, 144);
        assert!(sparse > 0.6 && sparse < 1.);
        let r = &mut map.forest_regions.as_mut().unwrap()[0];
        r.habitat.replace_range(21..22, "f");
        let island = stand_spread(&map, 144, 144);
        assert!(sparse < island && island < dense);
        map.scattered_forest = false;
        assert_eq!(stand_spread(&map, 144, 144), 1.);
    }

    #[test]
    fn coverage_conserves_area_without_wrapping_into_play_or_other_sides() {
        let g = Grid {
            nx: 128,
            nz: 128,
            size: Vec2::splat(2048.),
        };
        let mut v = vec![[0.; 3]; 2 * g.plane()];
        g.scatter(&mut v, Vec2::splat(400.), 1, 250.);
        assert!(v.iter().all(|c| *c == [0.; 3]));
        g.scatter(&mut v, vec2(400., -164.), 0, 250.);
        let first = &v[g.plane()..][..128 * 32];
        assert!(
            (first.iter().map(|a| a[0]).sum::<f32>() * 2048. * (2048. + 328.) / (128. * 127.)
                - 250.)
                .abs()
                < 0.01
        );
        assert!(v[..g.plane()]
            .iter()
            .chain(v[g.plane() + 128 * 32..].iter())
            .all(|c| *c == [0.; 3]));
        g.scatter(&mut v, vec2(1111., 3048.), 1, 147.);
        assert!((v[..g.plane()].iter().map(|a| a[1]).sum::<f32>() * 6400. - 147.).abs() < 0.01);
        assert!(v[g.plane()..].iter().all(|c| c[1] == 0.));
    }

    #[test]
    fn canopy_sky_coverage_conserves_projected_area_and_rejects_high_receivers() {
        let g = Grid {
            nx: 128,
            nz: 128,
            size: Vec2::splat(2048.),
        };
        let mut v = vec![[0.; 3]; 2 * g.plane()];
        // Entire footprint on the coarse, 8 m grid.
        let centre = vec2(1111., 3048.);
        let disk = std::f32::consts::PI * (0.36_f32 * 23.).powi(2);
        g.diffuse(&mut v, centre, 19., 23., |_| 1.);
        let total = |v: &[Coverage]| v.iter().map(|s| s[2]).sum::<f32>() * 6400.;
        assert!((total(&v) - 0.8 * disk).abs() < 0.01);
        assert!(v.iter().all(|s| s[0] == 0. && s[1] == 0.));
        v.fill([0.; 3]);
        g.diffuse(&mut v, centre, 19., 23., |_| -1.);
        assert_eq!(total(&v), 0.);
        g.diffuse(&mut v, centre, 19., 23., |p| {
            if p.x < centre.x {
                0.
            } else {
                1.
            }
        });
        assert!(total(&v) > 0.4 * disk && total(&v) < 0.8 * disk);
    }

    #[test]
    fn paired_forest_suns_and_sky_preserve_crest_and_keep_corner_pairs_closed() {
        let pack = crate::world_quality::built_in().clone();
        let mut exposure = Exposure::new(&pack).unwrap();
        let g = &exposure.grid;
        let (nx, nz) = (g.nx, g.nz);
        let rows = nz / 4;
        let plane = g.plane();
        super::super::sites(&pack, super::super::Layer::Trees, |site| {
            exposure.pine(&pack, site)
        });
        let result = exposure.finish(pack.clone());
        let mut tile = super::super::grass::TileGeometry::default();
        tile.positions = vec![[-73., 0., 320.], [-73., 44., 320.], [-69., 27., 320.]];
        tile.uvs_b = vec![[0., 44.], [44., 44.], [27., 44.]];
        illuminate(&result, &mut tile);
        for (&[wind, transfer], expected) in tile.uvs_b.iter().zip([0., 44., 27.]) {
            assert_eq!(wind, expected);
            assert!((-16777216.0..=-1.0).contains(&transfer));
            assert_eq!(transfer.fract(), 0.);
        }
        let src = &pack.pixels()[14 * plane * 4..16 * plane * 4];
        assert_eq!(result.bytes.len(), src.len());
        let mut count = [0; 3];
        let mut unequal = 0;
        for (a, b) in result.bytes.chunks_exact(4).zip(src.chunks_exact(4)) {
            assert_eq!(a[3], b[3]);
            assert!(a[2] as f32 + 0.5 >= 0.22 * b[2] as f32);
            for k in 0..3 {
                assert!(a[k] <= b[k]);
                count[k] += usize::from(a[k] < b[k]);
            }
            unequal += usize::from((b[0] - a[0]) != (b[1] - a[1]));
        }
        assert!(
            count.iter().all(|&n| n > 1000) && unequal > 1000,
            "{count:?}, {unequal}"
        );
        for (i, a, j, b) in [
            (0, 0, 2, 0),
            (0, nx - 1, 3, 0),
            (1, 0, 2, nx - 1),
            (1, nx - 1, 3, nx - 1),
        ] {
            for r in 0..rows {
                let cell = |side: usize, end: usize| {
                    let p = (plane + (side * rows + r) * nx + end) * 4;
                    &result.bytes[p..p + 4]
                };
                assert!(cell(i, a)
                    .iter()
                    .zip(cell(j, b))
                    .all(|(m, n)| m.abs_diff(*n) <= 1));
            }
        }
    }
}
