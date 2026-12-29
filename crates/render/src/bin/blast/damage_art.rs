//! Map each visual skin cell to nearby authoritative root material once.
//! A segment's own volume is authoritative since ADR-278 (its cells take
//! hits in their frame); the root projection still opens the plates that
//! merely cover damaged root steps.
use bevy::prelude::*;
use voxel::unit::UnitBody;

type Cell = [u8; 3];

// Same inclusive cell-centred +/-6 cube and first match in Z/Y/X order
// as the scalar search. A 13-bit window touches at most two X words.
#[inline]
fn backing(vol: &voxel::topo::unit::UnitVol, point: Vec3) -> Option<Cell> {
    let dims = IVec3::new(i32::from(vol.nx), i32::from(vol.ny), i32::from(vol.nz));
    if !point.is_finite()
        || point.cmplt(Vec3::splat(-6.)).any()
        || point.cmpge(dims.as_vec3() + Vec3::splat(6.)).any()
    {
        return None;
    }
    let q = point.floor().as_ivec3();
    let lo = (q - IVec3::splat(6)).max(IVec3::ZERO);
    let hi = (q + IVec3::splat(6)).min(dims - IVec3::ONE);
    if lo.cmpgt(hi).any() {
        return None;
    }
    let squared = |p: IVec3| (p.as_vec3() + Vec3::splat(0.5) - point).length_squared();
    // Use the nearest in-bounds centre only as a distance ceiling. An
    // earlier occupied cell may tie it on a bisector or after rounding.
    let near = q.clamp(lo, hi);
    let mut best = if vol.get(near.x as usize, near.y as usize, near.z as usize) {
        squared(near)
    } else {
        f32::INFINITY
    };
    let mut owner = None;
    let word = lo.x as usize >> 6;
    let shift = lo.x & 63;
    let crosses = word != (hi.x as usize >> 6);
    let mask = (1u64 << (hi.x - lo.x + 1)) - 1;
    for z in lo.z..=hi.z {
        let dz = z as f32 + 0.5 - point.z;
        if dz * dz > best {
            continue;
        }
        for y in lo.y..=hi.y {
            let dy = y as f32 + 0.5 - point.y;
            if Vec3::new(0., dy, dz).length_squared() > best {
                continue;
            }
            let row = vol.col(y as usize, z as usize);
            let mut bits = row[word] >> shift;
            if crosses {
                bits |= row[word + 1] << (64 - shift);
            }
            bits &= mask;
            while bits != 0 {
                let x = lo.x + bits.trailing_zeros() as i32;
                let d = squared(IVec3::new(x, y, z));
                if d < best || (owner.is_none() && d == best) {
                    best = d;
                    owner = Some([x as u8, y as u8, z as u8]);
                }
                // Past the containing cell all later X centres are
                // farther along this row. Equal distances keep the first.
                if x >= q.x {
                    break;
                }
                bits &= bits - 1;
            }
        }
    }
    owner
}

pub struct SkinBindings {
    cells: Vec<Vec<Option<Cell>>>,
}
impl SkinBindings {
    /// Structural segments are authoritative on their own and must not be
    /// clipped when an unrelated nearby root cell is removed.
    pub fn structural(_body: &UnitBody) -> Self {
        // Structural segments have no mapping to the root, at any resolution.
        Self { cells: Vec::new() }
    }
    #[track_caller]
    pub fn new(body: &UnitBody) -> Self {
        static TIMED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let timed = *TIMED.get_or_init(|| std::env::var("RTS_VOX_PROFILE_START").as_deref() == Ok("1"));
        let start = timed.then(|| (super::profile::render_sample(), std::time::Instant::now()));
        let centre = Vec3::from(render::model::root_centre(body));
        let frames = render::model::segment_frames(body, 0.01);
        let mut cells = Vec::new();
        for (seg, frame) in body.segments.iter().zip(frames) {
            let b = &seg.body;
            let pivot = Vec3::from(render::model::pivot_centre(&seg.attach));
            let mut map = vec![None; b.vol.nx as usize * b.vol.ny as usize * b.vol.nz as usize];
            for z in 0..b.vol.nz {
                for y in 0..b.vol.ny {
                    for x in 0..b.vol.nx {
                        if !b.vol.get(x as usize, y as usize, z as usize) {
                            continue;
                        }
                        let local = Vec3::new(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5);
                        let point = centre + frame.pos + frame.rot * (local - pivot);
                        map[index(b, [x, y, z])] = backing(&body.vol, point);
                    }
                }
            }
            cells.push(map);
        }
        if let Some((before, clock)) = start {
            let elapsed = clock.elapsed().as_micros();
            let pair = before.zip(super::profile::render_sample())
                .filter(|(a, b)| a.os_thread == b.os_thread);
            let cpu = pair.and_then(|(a, b)| b.time_ns?.checked_sub(a.time_ns?));
            let cycles = pair.and_then(|(a, b)| b.cycles?.checked_sub(a.cycles?));
            eprintln!(
                "BOOT_SKIN site={} root={}x{}x{} segments={} wall_us={elapsed} thread_ns={cpu:?} cycles={cycles:?}",
                std::panic::Location::caller(), body.vol.nx, body.vol.ny, body.vol.nz, body.segments.len(),
            );
        }
        Self { cells }
    }
    pub fn owner(&self, pristine: &UnitBody, seg: usize, p: Cell) -> Option<Cell> {
        let b = &pristine.segments[seg].body;
        if p[0] >= b.vol.nx || p[1] >= b.vol.ny || p[2] >= b.vol.nz {
            return None;
        }
        self.cells.get(seg)?[index(b, p)]
    }
    pub fn clipped(&self, pristine: &UnitBody, current: &UnitBody, seg: usize) -> UnitBody {
        let mut b = current.segments[seg].body.clone();
        if self.cells.is_empty() { return b; }
        for z in 0..b.vol.nz {
            for y in 0..b.vol.ny {
                for x in 0..b.vol.nx {
                    if let Some(p) = self.owner(pristine, seg, [x, y, z]) {
                        if !current.vol.get(p[0] as usize, p[1] as usize, p[2] as usize) {
                            b.remove(x as usize, y as usize, z as usize);
                        }
                    }
                }
            }
        }
        b
    }
}
fn index(b: &UnitBody, p: Cell) -> usize {
    p[0] as usize + b.vol.nx as usize * (p[1] as usize + b.vol.ny as usize * p[2] as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::topo::unit::UnitVol;

    // Original scalar implementation, including traversal and exact tie rule.
    fn scalar(vol: &UnitVol, point: Vec3) -> Option<Cell> {
        let q = point.floor().as_ivec3();
        let mut nearest = None;
        let mut distance = f32::INFINITY;
        // A skin may sit outside the root bounds. Search the backing
        // material, not the attachment coordinate or an air sample.
        for dz in -6..=6 {
            for dy in -6..=6 {
                for dx in -6..=6 {
                    let p = q + IVec3::new(dx, dy, dz);
                    if p.cmplt(IVec3::ZERO).any()
                        || p.cmpge(IVec3::new(
                            vol.nx as i32,
                            vol.ny as i32,
                            vol.nz as i32,
                        ))
                        .any()
                    {
                        continue;
                    }
                    if !vol.get(p.x as usize, p.y as usize, p.z as usize) {
                        continue;
                    }
                    let d =
                        (p.as_vec3() + Vec3::splat(0.5) - point).length_squared();
                    if d < distance {
                        distance = d;
                        nearest = Some([p.x as u8, p.y as u8, p.z as u8]);
                    }
                }
            }
        }
        nearest
    }

    #[test]
    fn backing_matches_scalar_at_bisectors_boundaries_and_word_seams() {
        let mut tied = UnitVol::new(130, 4, 4);
        for x in [63, 64] {
            tied.set(x, 1, 1, true);
        }
        let mid = Vec3::new(64., 1.5, 1.5);
        assert_eq!(backing(&tied, mid), Some([63, 1, 1]));
        tied.set(64, 0, 1, true);
        tied.set(64, 1, 0, true);
        let corner = Vec3::new(64., 1., 1.);
        assert_eq!(backing(&tied, corner), Some([64, 1, 0]));
        assert_eq!(backing(&tied, corner), scalar(&tied, corner));
        for width in [1, 13, 63, 64, 65, 127, 128, 129, 192, 255] {
            let mut vol = UnitVol::new(width, 7, 5);
            let w = usize::from(width);
            assert_eq!(backing(&vol, Vec3::ZERO), None);
            for z in 0..5 {
                for y in 0..7 {
                    for x in 0..w {
                        let bit = (x * 13 + y * 37 + z * 19) % 31 < 9;
                        vol.set(x, y, z, bit);
                    }
                }
            }
            for x in [-7., -6., -0.1, 0., 1., 62.99, 63., 64., 64.001, 69., 128., 192.,
                      w as f32 - 0.5, w as f32 + 5.99, w as f32 + 6.] {
                for (y, z) in [(0., 0.), (2.5, 3.25), (-4., 1.8), (6.8, 3.), (8., 9.)] {
                    let p = Vec3::new(x, y, z);
                    assert_eq!(backing(&vol, p), scalar(&vol, p), "width={width} at {p:?}");
                }
            }
        }
    }

    fn compare_segment_owners(body: &UnitBody) {
        let fast = SkinBindings::new(body);
        let centre = Vec3::from(render::model::root_centre(body));
        let frames = render::model::segment_frames(body, 0.01);
        let mut checked = 0;
        for (id, (seg, frame)) in body.segments.iter().zip(frames).enumerate() {
            let pivot = Vec3::from(render::model::pivot_centre(&seg.attach));
            let vol = &seg.body.vol;
            for z in 0..vol.nz {
                for y in 0..vol.ny {
                    for x in 0..vol.nx {
                        let p = [x, y, z];
                        let expected = if vol.get(x as usize, y as usize, z as usize) {
                            let local = Vec3::from(p.map(|c| f32::from(c) + 0.5));
                            let point = centre + frame.pos + frame.rot * (local - pivot);
                            checked += 1;
                            scalar(&body.vol, point)
                        } else {
                            None
                        };
                        assert_eq!(fast.owner(body, id, p), expected, "seg={id} cell={p:?}");
                    }
                }
            }
        }
        assert!(checked > 0);
    }

    #[test]
    fn backing_matches_scalar_on_every_tank_skin_cell() {
        compare_segment_owners(&voxel::unit::tank());
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn backing_matches_scalar_on_foundry_articulated_bodies() {
        use modding::range::RangeUnitKind::{Commander, Walker04};
        for kind in [Commander, Walker04] {
            let body = sim_core::blast::foundry::template(kind).expect("registered articulated body");
            assert!(body.segments.len() > 1);
            compare_segment_owners(body.as_ref());
        }
    }

    #[test]
    fn structural_greben_portal_uses_its_own_damage() {
        let pristine = voxel::unit::greben_storage();
        let bindings = SkinBindings::structural(&pristine);
        let mut damaged = pristine.clone();
        assert!(damaged.remove(0, 0, 20));
        let count = damaged.segments[0].body.solid_count();
        assert_eq!(bindings.clipped(&pristine, &damaged, 0).solid_count(), count);
        let cell = (0..damaged.segments[0].body.vol.nx as usize)
            .find(|&x| damaged.segments[0].body.vol.get(x, 0, 0)).unwrap();
        damaged.segments[0].body.remove(cell, 0, 0);
        assert_eq!(bindings.clipped(&pristine, &damaged, 0).solid_count(), count - 1);
    }
    #[test]
    fn actual_range_cuts_exposed_panels_and_keeps_sheltered_panels() {
        let c = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../../../data/energy-cannon.ron"
        ))
        .unwrap();
        let layout = modding::range::RangeLayout::from_ron(include_str!(
            "../../../../../data/range-cover.ron"
        ))
        .unwrap();
        let mut range = sim_core::blast::BlastRange::with_layout(c, layout).unwrap();
        for _ in 0..250 {
            range.step();
        }
        let (lost, root_lost): (Vec<u32>, Vec<u32>) = range
            .units
            .iter()
            .map(|u| {
                let reference;
                let pristine = if let Some(tpl) = u.authored_template() {
                    &**tpl
                } else {
                    reference = sim_core::blast::RangeUnit::of_kind(u.kind, [0; 3]);
                    &reference.body
                };
                let bindings = SkinBindings::new(pristine);
                let skin_lost: u32 = pristine
                    .segments
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        s.body.solid_count()
                            - bindings.clipped(pristine, &u.body, i).solid_count()
                    })
                    .sum();
                let body_lost = pristine.solid_count() - u.body.solid_count();
                (skin_lost, body_lost)
            })
            .unzip();
        println!(
            "actual cover: projected skin cells removed={lost:?}, root cells removed={root_lost:?}"
        );
        #[cfg(feature = "foundry")]
        let foundry_segmentless = range.units[0].authored_template().is_some_and(|tpl| {
            sim_core::blast::foundry::kind_of(tpl) == Some(range.units[0].kind)
                && tpl.segments.is_empty()
        });
        #[cfg(not(feature = "foundry"))]
        let foundry_segmentless = false;
        if foundry_segmentless {
            assert_eq!(lost[0], 0);
            assert_eq!(lost[1], 0);
            assert!(
                root_lost[0] > 20,
                "actual exposed foundry unit did not lose expected root armour"
            );
            assert_eq!(root_lost[1], 0);
        } else {
            assert!(
                lost[0] > 20,
                "actual exposed skins still concealed destroyed root material"
            );
            assert_eq!(lost[1], 0);
        }
    }
    #[test]
    fn outer_plate_opens_a_local_hole_while_its_mount_survives() {
        let pristine = voxel::unit::tank();
        let bindings = SkinBindings::new(&pristine);
        let mut damaged = pristine.clone();
        let seg = 0;
        let b = &pristine.segments[seg].body;
        let mut owners = std::collections::BTreeSet::new();
        for z in 4..10 {
            for y in 0..b.vol.ny {
                for x in 3..6 {
                    if let Some(p) = bindings.owner(&pristine, seg, [x, y, z]) {
                        owners.insert(p);
                    }
                }
            }
        }
        let anchor = pristine.segments[seg].attach.at;
        for p in owners {
            if p != [anchor.0 as u8, anchor.1 as u8, anchor.2 as u8] {
                damaged.remove(p[0] as usize, p[1] as usize, p[2] as usize);
            }
        }
        assert_eq!(
            pristine
                .vol
                .get(anchor.0 as usize, anchor.1 as usize, anchor.2 as usize),
            damaged
                .vol
                .get(anchor.0 as usize, anchor.1 as usize, anchor.2 as usize)
        );
        let cut = bindings.clipped(&pristine, &damaged, seg);
        assert!(cut.solid_count() > 0 && cut.solid_count() < b.solid_count());
        assert_eq!(
            bindings.clipped(&pristine, &pristine, seg).vol.cols,
            b.vol.cols
        );
        // The opposite side of this very plate remains intact.
        assert!(cut.vol.get(0, 0, b.vol.nz as usize - 1));
    }
}
