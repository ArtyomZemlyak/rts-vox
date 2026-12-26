//! Project the silhouettes of the static, out-of-bounds woodland into
//! the two existing direct-light channels. Cross cards cast no geometric
//! shadow. Only their common crown contributes and only at installation.
use super::{GroundSurvey, Site};
use bevy::prelude::*;
use render::{
    gas::FringeLight, ground_survey::HORIZON_LAYERS, world_props::instances::pine_variation,
};
use std::sync::Arc;

pub(crate) fn dimensions(
    height: i32,
    spread: f32,
    var: &render::world_props::instances::PineVariation,
) -> (f32, f32) {
    let width = (height as f32 * 0.61).min(28.) * var.width_scale * spread;
    let height = (height as f32 * var.height_scale + 0.65).min(70.);
    (width, height)
}

type Coverage = [f32; 2];

struct Grid {
    nx: usize,
    nz: usize,
    size: Vec2,
}

impl Grid {
    fn plane(&self) -> usize {
        self.nx * self.nz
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
        if survey.layers() != HORIZON_LAYERS || nz / 4 < 12 || survey.exterior.is_none() {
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
            energy: vec![[0.; 2]; 2 * nx * nz],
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
        let mut bytes = source.pixels()[14 * plane * 4..].to_vec();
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
                for ch in 0..2 {
                    let sum = belt[left][ch] + belt[right][ch];
                    belt[left][ch] = sum;
                    belt[right][ch] = sum;
                }
            }
        }
        // Filter coverage, keeping the final strip coincident with the far
        // grid. Ground occlusion, sky fraction and the crest field are intact.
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
                    for ch in 0..2 {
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
        }
        Arc::new(FringeLight { source, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_conserves_area_without_wrapping_into_play_or_other_sides() {
        let g = Grid {
            nx: 128,
            nz: 128,
            size: Vec2::splat(2048.),
        };
        let mut v = vec![[0.; 2]; 2 * g.plane()];
        g.scatter(&mut v, Vec2::splat(400.), 1, 250.);
        assert!(v.iter().all(|c| *c == [0.; 2]));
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
            .all(|c| *c == [0.; 2]));
        g.scatter(&mut v, vec2(1111., 3048.), 1, 147.);
        assert!((v[..g.plane()].iter().map(|a| a[1]).sum::<f32>() * 6400. - 147.).abs() < 0.01);
        assert!(v[g.plane()..].iter().all(|c| c[1] == 0.));
    }

    #[test]
    fn paired_forest_suns_only_attenuate_direct_light_and_keep_corner_pairs_closed() {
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
        let src = &pack.pixels()[14 * plane * 4..];
        let mut count = [0; 2];
        let mut unequal = 0;
        for (a, b) in result.bytes.chunks_exact(4).zip(src.chunks_exact(4)) {
            assert_eq!(a[2..], b[2..]);
            for k in 0..2 {
                assert!(a[k] <= b[k]);
                count[k] += usize::from(a[k] < b[k]);
            }
            unequal += usize::from((b[0] - a[0]) != (b[1] - a[1]));
        }
        assert!(
            count[0] > 1000 && count[1] > 1000 && unequal > 1000,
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
