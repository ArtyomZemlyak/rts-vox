//! Omnidirectional railway beacons. The steel sockets never change aspect.
//! The diffuser keeps the old 24-vertex upload per light. Shared octagonal
//! rings read as a single dot at overview scale without camera-driven rebuilds.
use super::*;

pub(super) fn aspect(sec: &PublishedRailSection) -> [f32; 4] {
    if sec.state == SectionState::Broken {
        [2.6, 0.24, 0.18, 1.0]
    } else if sec.reserved_mask != 0 {
        [2.4, 0.36, 0.16, 1.0]
    } else if matches!(sec.state, SectionState::Damaged | SectionState::Flooded) {
        [2.3, 1.55, 0.22, 1.0]
    } else {
        [0.24, 2.25, 1.10, 1.0]
    }
}

#[derive(Clone, Copy)]
pub(super) struct Head {
    foot: Vec3,
    right: Vec3,
    height: f32,
    scale: f32,
}

pub(super) fn switches(pr: &PublishedRail, pitch: f32) -> impl Iterator<Item = Head> + '_ {
    pr.rail_nodes.iter().filter(|n| n.degree >= 3).map(move |n| {
        let right = Vec3::new(-(n.tangent_milli[2] as f32), 0., n.tangent_milli[0] as f32)
            .normalize_or(Vec3::Z);
        let off = f32::from(n.lanes) * pitch * 0.5 + 8.;
        Head {
            foot: Vec3::from_array(n.pos.map(|x| x as f32)) + right * off,
            right,
            height: 17.,
            scale: 1.12,
        }
    })
}

pub(super) fn fittings(pr: &PublishedRail, pitch: f32, steel: &mut RawTriBuf) {
    for sec in &pr.sections {
        if let Some(head) = Head::section(sec, pitch) {
            head.socket(steel);
            // The pole sits beyond the outer girder. Carry it on a short
            // cantilever instead of leaving its foot suspended over water.
            if sec.kind == SectionKind::Bridge {
                let base = head.foot - Vec3::Y * 1.2;
                let along = Vec3::Y.cross(head.right);
                steel.push_beam_tapered(
                    base - head.right * 4., base + head.right * 1.45,
                    along, along, Vec3::Y, 1.6, 1.55, [0.37, 0.40, 0.43, 1.], true,
                );
            }
        }
    }
    for head in switches(pr, pitch) {
        head.mast(steel);
        head.socket(steel);
    }
}

const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
const RING: [[f32; 2]; 8] = [
    [1., 0.], [D, D], [0., 1.], [-D, D],
    [-1., 0.], [-D, -D], [0., -1.], [D, -D],
];

impl Head {
    pub(super) fn section(sec: &PublishedRailSection, pitch: f32) -> Option<Self> {
        if sec.samples.len() < 2 {
            return None;
        }
        let (pos, r) = sec.samples[0];
        let right = Vec3::new(r[0] as f32, 0., r[2] as f32).normalize_or(Vec3::Z);
        let lanes = f32::from(sec.lanes.clamp(1, MAX_RAIL_LANES));
        Some(Self {
            foot: Vec3::from_array(pos.map(|x| x as f32)) + right * (lanes * pitch * 0.5 + 8.5),
            right,
            height: 24.,
            scale: 1.,
        })
    }

    pub(super) fn mast(self, steel: &mut RawTriBuf) {
        let half = self.height * 0.5;
        let width = 0.8 * self.scale;
        steel.push_box(
            self.foot + Vec3::Y * half, Vec3::new(width, half, width),
            [0.32, 0.36, 0.41, 1.],
        );
    }

    // Each profile runs bottom to top. The final row may turn inwards
    // to form the rolled shoulder. The first index always belongs to the
    // lower ring and the second to the upper ring.
    fn lathe(self, buf: &mut RawTriBuf, rows: [(f32, f32, f32, [f32; 4]); 3]) -> u32 {
        let along = Vec3::Y.cross(self.right);
        let centre = self.foot + Vec3::Y * self.height;
        let mut start = 0;
        for (row, (y, radius, slope, color)) in rows.into_iter().enumerate() {
            start = buf.positions.len() as u32;
            for [x, z] in RING {
                let radial = along * x + self.right * z;
                let p = centre + (radial * radius + Vec3::Y * y) * self.scale;
                buf.positions.push(p.to_array());
                buf.normals.push((radial + Vec3::Y * slope).normalize().to_array());
                buf.colors.push(color);
            }
            if row != 0 {
                for i in 0..8 {
                    let a = start + i;
                    let b = start + (i + 1) % 8;
                    buf.indices.extend_from_slice(&[a - 8, a, b, a - 8, b, b - 8]);
                }
            }
        }
        start
    }

    fn socket(self, steel: &mut RawTriBuf) {
        // Die-cast socket and rolled stainless retaining rim. Both ends
        // terminate inside the pole or glass, avoiding coplanar faces.
        let graphite = [0.115, 0.14, 0.17, 1.];
        let alloy = [0.43, 0.45, 0.46, 1.];
        self.lathe(steel, [
            (-3.65, 0.75, -0.8, graphite),
            (-2.14, 2.24, -0.3, alloy),
            (-1.35, 1.86, 0.65, graphite),
        ]);
        self.lathe(steel, [
            (1.04, 1.88, -0.6, graphite),
            (1.35, 2.15, 0.15, alloy),
            (1.61, 1.72, 1.7, graphite),
        ]);
    }

    pub(super) fn lens(self, signals: &mut RawTriBuf, color: [f32; 4]) {
        let tint = |gain: f32| [color[0] * gain, color[1] * gain, color[2] * gain, color[3]];
        signals.lenses.get_or_insert_with(Vec::new).push(signals.positions.len());
        let crown = self.lathe(signals, [
            (-1.51, 1.92, 0., tint(0.49)),
            (1.27, 2.00, 0.18, tint(1.12)),
            (2.18, 1.56, 0.6, color),
        ]);
        // Keep the original HDR aspect visible from the top-down RTS view.
        for i in 1..7 {
            signals.indices.extend_from_slice(&[crown, crown + i + 1, crown + i]);
        }
    }
}

// Four lenticular bands across the glass in close views. A complete mip
// chain folds them into a uniform signal at distance. Arrows, crossing gates
// and the crown sample a constant white texel with zero derivatives.
pub(super) fn diffuser() -> Image {
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let mut row: Vec<u8> = [255, 251, 237, 197, 151, 213, 247, 255].repeat(4);
    let rgba = |v: &u8| [*v, *v, *v, 255];
    let mut image = Image::new(
        Extent3d { width: 32, height: 1, depth_or_array_layers: 1 },
        TextureDimension::D2,
        row.iter().flat_map(rgba).collect(),
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    while row.len() > 1 {
        row = row.chunks_exact(2)
            .map(|p| ((u16::from(p[0]) + u16::from(p[1])) / 2) as u8)
            .collect();
        image.data.as_mut().unwrap().extend(row.iter().flat_map(rgba));
        image.texture_descriptor.mip_level_count += 1;
    }
    image.sampler = bevy::image::ImageSampler::linear();
    image
}

pub(super) fn coordinates(count: usize, starts: &[usize]) -> Vec<[f32; 2]> {
    let mut uv = vec![[0.5 / 32., 0.5]; count];
    for &first in starts {
        uv[first..first + 8].fill([31.5 / 32., 0.5]);
    }
    uv
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::assert_strictly_outward_winding;
    use sim_core::blast::rail::PublishedRailNode;

    #[test]
    fn rail_beacon_keeps_the_aspect_and_batch_budget_on_both_update_paths() {
        let mut pr = PublishedRail::default();
        pr.sections.push(PublishedRailSection {
            id: 0, edge: 0, lanes: 4, allied: true, kind: SectionKind::Bridge,
            state: SectionState::Operational, reserved_mask: 0, build_permille: 1000,
            trench_depth: 0, has_roof: false, s0_cells: 0, s1_cells: 16,
            sample_stride_cells: 16, bbox_xz: [112, 112, 304, 304],
            samples: vec![([200, 48, 200], [-707, 0, 707]), ([211, 48, 211], [-707, 0, 707])],
        });
        pr.rail_nodes.push(PublishedRailNode {
            id: 0, pos: [200, 48, 200], tangent_milli: [707, 0, 707],
            lanes: 4, allied: true, degree: 3, switch_target: 0, switch_edge: None,
        });
        let mut hardware = RawTriBuf::default();
        fittings(&pr, 40., &mut hardware);
        assert_strictly_outward_winding(&hardware, "signal sockets, cantilever and switch post");
        assert_eq!(hardware.positions.len(), 2 * 48 + 24 + 24);
        assert_eq!(hardware.indices.len(), 3 * (2 * 64 + 12 + 12));
        for (state, mask, expected) in [
            (SectionState::Operational, 0, [0.24, 2.25, 1.10, 1.]),
            (SectionState::Operational, 8, [2.4, 0.36, 0.16, 1.]),
            (SectionState::Damaged, 0, [2.3, 1.55, 0.22, 1.]),
            (SectionState::Flooded, 0, [2.3, 1.55, 0.22, 1.]),
            (SectionState::Broken, 1, [2.6, 0.24, 0.18, 1.]),
        ] {
            pr.sections[0].state = state;
            pr.sections[0].reserved_mask = mask;
            let mut full = RawTriBuf::default();
            build_section_geometry(
                &pr.sections[0], None, 40., &|_, _, _| 8.,
                &mut RawTriBuf::default(), &mut RawTriBuf::default(),
                &mut full, &mut RawTriBuf::default(),
            );
            build_junction_signals(&pr, 40., &mut full);
            let mut fast = RawTriBuf::default();
            build_dynamic_signals(&pr, 40., &mut fast);
            assert_eq!(full.positions, fast.positions);
            assert_eq!(full.colors, fast.colors);
            assert_eq!(full.indices, fast.indices);
            assert_eq!(full.lenses, fast.lenses);
            assert_eq!(fast.positions.len(), 48);
            assert_eq!(fast.indices.len(), 2 * 38 * 3);
            assert!(fast.colors[16..24].iter().all(|&c| c == expected));
            assert!(fast.colors[40..48].iter().all(|&c| c == turnout::SWITCH_COLOR));
            assert_strictly_outward_winding(&fast, "both beacon lenses");
        }
    }

    #[test]
    fn rail_beacon_diffuser_preserves_crossings_and_filters_to_a_uniform_strip() {
        let img = diffuser();
        assert_eq!(img.texture_descriptor.mip_level_count, 6);
        let bytes = img.data.unwrap();
        assert_eq!(bytes.len(), 63 * 4);
        assert_eq!(&bytes[..4], &[255; 4]);
        assert!(bytes[62 * 4] >= 220);
        let uv = coordinates(56, &[0, 32]);
        assert_eq!(uv[0], uv[32]);
        assert_ne!(uv[0], uv[8]);
        assert!(uv[8..32].iter().all(|&p| p == [0.5 / 32., 0.5]));
        let mut pr = PublishedRail::default();
        pr.crossings.push(sim_core::blast::rail::PublishedCrossing {
            pos: [300, 32, 400], tangent_milli: [1000, 0, 0], half_width: 48, gate_closed: true,
        });
        let mut signals = RawTriBuf::default();
        build_dynamic_signals(&pr, 40., &mut signals);
        assert!(signals.lenses.as_ref().unwrap().is_empty());
        assert!(signals.into_mesh().contains_attribute(Mesh::ATTRIBUTE_UV_0));
    }
}
