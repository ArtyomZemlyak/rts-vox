use bevy::prelude::*;

/// Maximum organic trunk lean in radians (`3.8°`) so leaning conifers stay grounded.
pub const PINE_MAX_LEAN_RAD: f32 = 3.8 * std::f32::consts::PI / 180.0;
/// Grounding base sink range in world units (`-0.15..=-0.08`) so leaning trunks never float on slopes.
pub const PINE_BASE_SINK_MIN: f32 = -0.15;
pub const PINE_BASE_SINK_MAX: f32 = -0.08;
/// Maximum render-only horizontal jitter in world units (`±0.35`), strictly inside one voxel cell.
pub const PINE_MAX_JITTER_XZ: f32 = 0.35;
/// Base screen-height pixel thresholds for `pine` (LOD 0) -> `pine_mid` (LOD 1) -> `pine_far` (LOD 2).
pub const PINE_LOD_NEAR_PX: f32 = 62.0;
pub const PINE_LOD_MID_PX: f32 = 18.0;

/// Deterministic per-tree botanical silhouette, lean, grounding, and render-only
/// placement variation derived solely from integer world coordinates `(x, z)`.
/// Never alters voxel anchors, damage masks, or simulation state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PineVariation {
    /// Age-class height multiplier: sapling/young (`0.72..=0.88`), mature (`0.92..=1.10`),
    /// or tall veteran (`1.12..=1.28`).
    pub height_scale: f32,
    /// Horizontal canopy width multiplier (`height_scale * aspect_ratio`).
    pub width_scale: f32,
    /// Canopy aspect ratio (`width_scale / height_scale`) in `0.86..=1.18`.
    pub aspect_ratio: f32,
    /// Full-circle organic yaw in radians (`0.0..TAU`).
    pub yaw: f32,
    /// Gentle organic trunk lean angle in radians (`0.0..=PINE_MAX_LEAN_RAD`).
    pub lean_radians: f32,
    /// Horizontal unit direction of trunk lean (`Vec2::new(cos, sin)`).
    pub lean_dir: Vec2,
    /// Grounding base sink in world units (`-0.15..=-0.08`).
    pub base_sink: f32,
    /// Render-only horizontal jitter in world units (`x, z in -0.35..=0.35`).
    pub jitter_xz: Vec2,
}

impl PineVariation {
    /// Combined yaw + organic trunk lean rotation for both crown and paired trunk.
    #[inline]
    pub fn rest_rotation(&self) -> Quat {
        // `Vec3::Y.cross(Vec3::new(lean_dir.x, 0.0, lean_dir.y))` tilts `+Y` toward `lean_dir`.
        let lean_axis = Vec3::new(self.lean_dir.y, 0.0, -self.lean_dir.x).normalize_or(Vec3::X);
        Quat::from_axis_angle(lean_axis, self.lean_radians) * Quat::from_rotation_y(self.yaw)
    }
}

#[inline]
const fn mix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^ (h >> 16)
}

#[inline]
fn unit_f32(bits: u32) -> f32 {
    (bits & 0xFFFF) as f32 * (1.0 / 65535.0)
}

/// Pure deterministic conifer silhouette/pose variation from integer world coordinates `(x, z)`.
pub fn pine_variation(x: i32, z: i32) -> PineVariation {
    pine_at(x, z, false)
}

// Smooth in world space across streaming tile boundaries. Divide by the
// length of the four interpolation weights so that the middle of a patch
// has as much variation as a corner. Coordinates and spans are in dm.
fn stand_sample(at: Vec2, span: f32, seed: u32) -> f32 {
    let p = Vec2::new(0.8 * at.x + 0.6 * at.y, 0.8 * at.y - 0.6 * at.x) / span;
    let base = p.floor();
    let f = p - base;
    let w = f * f * (Vec2::splat(3.) - 2. * f);
    let cell = base.as_ivec2();
    let sample = |delta: IVec2| {
        let q = cell + delta;
        let h = (q.x as u32).wrapping_mul(0x9e37_79b9)
            ^ (q.y as u32).wrapping_mul(0x85eb_ca6b)
            ^ seed;
        unit_f32(mix32(h)) - 0.5
    };
    let a = sample(IVec2::ZERO) * (1. - w.x) + sample(IVec2::X) * w.x;
    let b = sample(IVec2::Y) * (1. - w.x) + sample(IVec2::ONE) * w.x;
    let inv = Vec2::ONE - w;
    let norm = w * w + inv * inv;
    (a * inv.y + b * w.y) / (norm.x * norm.y).sqrt()
}

/// The scattered forest uses the same root, tilt and yaw at all LODs.
/// Only the visual age of a tree is related to that of its neighbours.
pub fn grove_variation(x: i32, z: i32) -> PineVariation {
    pine_at(x, z, true)
}

fn pine_at(x: i32, z: i32, grouped: bool) -> PineVariation {
    let base = mix32(
        (x as u32).wrapping_mul(0x9e37_79b9)
            ^ (z as u32).wrapping_mul(0x85eb_ca6b)
            ^ 0x517c_c1b7,
    );
    let h1 = mix32(base ^ 0x27d4_eb2f);
    let h2 = mix32(base ^ 0x1656_67b1);
    let h3 = mix32(base ^ 0xd3a2_646c);
    let h4 = mix32(base ^ 0xfd70_46c5);

    let t_aspect = unit_f32(h1 >> 16);
    let (young, mature, t_height) = if grouped {
        let p = Vec2::new(x as f32, z as f32);
        let stand = stand_sample(p, 185., 0x78a1_93f7);
        let gap = stand_sample(Vec2::new(p.y - 440., p.x + 361.), 86., 0xbcae_7391);
        let tree = unit_f32(mix32(base ^ 0xf127_0c93)) - 0.5;
        let age = (stand + 0.33 * gap + 0.25 * tree) / (1. + 0.33_f32.powi(2) + 0.25_f32.powi(2)).sqrt();
        // Keep roughly one quarter young trees and one fifth veterans.
        let within = (0.4 * unit_f32(h1) + 0.6 * (age + 0.5)).clamp(0., 1.);
        (age < -0.209, age < 0.273, within)
    } else {
        let bucket = (base >> 24) % 100;
        (bucket < 22, bucket < 75, unit_f32(h1))
    };
    let (height_scale, aspect_ratio) = if young {
        // Sapling / young conifer (`0.72..=0.88`), slightly fuller lower crown.
        (0.72 + t_height * 0.16, 0.94 + t_aspect * 0.22)
    } else if mature {
        // Standard mature conifer (`0.92..=1.10`), full narrow-to-wind-sculpted aspect spread.
        (0.92 + t_height * 0.18, 0.86 + t_aspect * 0.32)
    } else {
        // Tall veteran skyline spire / wind-sculpted elder (`1.12..=1.28`).
        (1.12 + t_height * 0.16, 0.86 + t_aspect * 0.28)
    };
    let width_scale = height_scale * aspect_ratio;

    let yaw = ((h2 & 0xFFFF) as f32) * (std::f32::consts::TAU / 65536.0);
    let t_lean = unit_f32(h2 >> 16);
    // Bias most trunks gently upright (0.6°..2.4°) with occasional wind-sculpted leans up to 3.8°.
    let lean_frac = 0.15 + 0.85 * t_lean * t_lean;
    let lean_radians = PINE_MAX_LEAN_RAD * lean_frac;
    let lean_azimuth = ((h3 & 0xFFFF) as f32) * (std::f32::consts::TAU / 65536.0);
    let lean_dir = Vec2::new(lean_azimuth.cos(), lean_azimuth.sin());
    let base_sink = PINE_BASE_SINK_MAX + (PINE_BASE_SINK_MIN - PINE_BASE_SINK_MAX) * lean_frac;

    let jitter_x = (unit_f32(h4) * 2.0 - 1.0) * PINE_MAX_JITTER_XZ;
    let jitter_z = (unit_f32(h4 >> 16) * 2.0 - 1.0) * PINE_MAX_JITTER_XZ;

    PineVariation {
        height_scale,
        width_scale,
        aspect_ratio,
        yaw,
        lean_radians,
        lean_dir,
        base_sink,
        jitter_xz: Vec2::new(jitter_x, jitter_z),
    }
}

pub fn wind(anchor: Vec3, t: f32, height: f32) -> Quat {
    let phase = anchor.x * 0.027 + anchor.z * 0.041;
    let angle = 0.012 * (1.7 * t + phase).sin() + 0.004 * (4.1 * t + phase).sin();
    let limit = 0.45 / height.max(1.0);
    Quat::from_axis_angle(Vec3::new(0.6, 0.0, -0.8), angle.clamp(-limit, limit))
}

/// Screen-space pine LOD selection (`0 = pine`, `1 = pine_mid`, `2 = pine_far`) with ±15% hysteresis.
pub fn pine_lod(pixels: f32, previous: usize) -> usize {
    let factor = |i| if previous <= i { 0.85 } else { 1.15 };
    if pixels > PINE_LOD_NEAR_PX * factor(0) {
        0
    } else if pixels > PINE_LOD_MID_PX * factor(1) {
        1
    } else {
        2
    }
}

/// Subtle lateral XZ canopy volume boost for mid/far pine LODs so distant conifer
/// stands retain lush evergreen canopy mass instead of thinning into toothpick trunks.
#[inline]
pub const fn pine_lod_xz_boost(lod: usize) -> f32 {
    match lod {
        0 => 1.00,
        1 => 1.04,
        _ => 1.15,
    }
}

#[test]
fn world_props_wind_freezes_at_simulation_time_and_lod_has_hysteresis() {
    let anchor = Vec3::new(10., 0., 12.);
    let pose = wind(anchor, 1.25, 36.);
    assert_eq!(pose, wind(anchor, 1.25, 36.));
    assert_ne!(pose, wind(anchor, 1.38, 36.));
    assert!((pose * Vec3::Y * 36. - Vec3::Y * 36.).length() <= 0.451);

    // LOD 0 <-> 1 hysteresis around 62px (drop below 52.7px, promote above 71.3px).
    assert_eq!(pine_lod(62., 0), 0);
    assert_eq!(pine_lod(62., 1), 1);
    assert_eq!(pine_lod(52., 0), 1);
    assert_eq!(pine_lod(72., 1), 0);

    // LOD 1 <-> 2 hysteresis around 18px (drop below 15.3px, promote above 20.7px).
    assert_eq!(pine_lod(18., 1), 1);
    assert_eq!(pine_lod(18., 2), 2);
    assert_eq!(pine_lod(15., 1), 2);
    assert_eq!(pine_lod(21., 2), 1);
}

#[test]
fn scattered_pines_share_age_locally_and_keep_each_trunk_at_its_own_root() {
    let mut ages = [0; 3];
    let mut near = 0.;
    let mut far = 0.;
    let mut count = 0;
    for z in -32..64 {
        for x in -32..64 {
            let (x, z) = (x * 28 + 9, z * 28 + 17);
            let stock = pine_variation(x, z);
            let here = grove_variation(x, z);
            assert_eq!(here, grove_variation(x, z));
            assert_eq!(stock.rest_rotation(), here.rest_rotation());
            assert_eq!(stock.jitter_xz, here.jitter_xz);
            assert_eq!(stock.base_sink, here.base_sink);
            let h = here.height_scale;
            assert_eq!(h * here.aspect_ratio, here.width_scale);
            let group = match h {
                0.72..=0.88 => 0,
                0.92..=1.10 => 1,
                1.12..=1.28 => 2,
                _ => panic!("height scale outside the authored groups: {h}"),
            };
            ages[group] += 1;
            for (dx, dz) in [(28, 0), (0, 28)] {
                near += (h - grove_variation(x + dx, z + dz).height_scale).powi(2);
                far += (h - grove_variation(x + 12 * dx, z + 12 * dz).height_scale).powi(2);
            }
            count += 1;
        }
    }
    assert!(near > 0.1 * far && near < 0.65 * far);
    for group in ages {
        assert!(group * 10 > count && group * 10 < 7 * count);
    }
}

#[test]
fn world_props_pine_variation_is_deterministic_bounded_and_varied() {
    let mut saw_sapling = false;
    let mut saw_mature = false;
    let mut saw_veteran = false;
    let mut saw_narrow = false;
    let mut saw_broad = false;
    let mut yaw_quadrants = [false; 4];

    for cz in -8..12 {
        for cx in -8..12 {
            let x = cx * 28 + 11;
            let z = cz * 28 + 13;
            let v = pine_variation(x, z);
            assert_eq!(v, pine_variation(x, z), "pine_variation must be deterministic");

            let in_sapling = (0.72..=0.88).contains(&v.height_scale);
            let in_mature = (0.92..=1.10).contains(&v.height_scale);
            let in_veteran = (1.12..=1.28).contains(&v.height_scale);
            assert!(
                in_sapling || in_mature || in_veteran,
                "height_scale {} outside age archetypes",
                v.height_scale
            );
            saw_sapling |= in_sapling;
            saw_mature |= in_mature;
            saw_veteran |= in_veteran;

            assert!(
                (0.86..=1.18).contains(&v.aspect_ratio),
                "aspect_ratio {} out of 0.86..=1.18",
                v.aspect_ratio
            );
            assert!((v.width_scale - v.height_scale * v.aspect_ratio).abs() < 1e-5);
            saw_narrow |= v.aspect_ratio < 0.92;
            saw_broad |= v.aspect_ratio > 1.12;

            assert!(
                (0.0..std::f32::consts::TAU).contains(&v.yaw),
                "yaw {} out of 0..TAU",
                v.yaw
            );
            yaw_quadrants[((v.yaw / std::f32::consts::FRAC_PI_2) as usize).min(3)] = true;

            assert!(
                (0.0..=PINE_MAX_LEAN_RAD + 1e-6).contains(&v.lean_radians),
                "lean_radians {} exceeds 3.8 deg",
                v.lean_radians
            );
            let up = v.rest_rotation() * Vec3::Y;
            let tilt = up.y.clamp(-1.0, 1.0).acos();
            assert!(
                (tilt - v.lean_radians).abs() < 1e-4 && tilt <= PINE_MAX_LEAN_RAD + 1e-4,
                "rest_rotation tilt {tilt} mismatch lean_radians {}",
                v.lean_radians
            );

            assert!(
                (PINE_BASE_SINK_MIN - 1e-6..=PINE_BASE_SINK_MAX + 1e-6).contains(&v.base_sink),
                "base_sink {} out of -0.15..=-0.08",
                v.base_sink
            );

            assert!(
                v.jitter_xz.x.abs() <= PINE_MAX_JITTER_XZ + 1e-6
                    && v.jitter_xz.y.abs() <= PINE_MAX_JITTER_XZ + 1e-6,
                "jitter_xz {:?} exceeds +-0.35",
                v.jitter_xz
            );
            // Render-only horizontal jitter must stay strictly inside the tree's own anchor cell.
            assert_eq!((x as f32 + 0.5 + v.jitter_xz.x).floor() as i32, x);
            assert_eq!((z as f32 + 0.5 + v.jitter_xz.y).floor() as i32, z);
        }
    }

    assert!(saw_sapling && saw_mature && saw_veteran, "must span all 3 age archetypes");
    assert!(saw_narrow && saw_broad, "must span narrow spire and broad wind-sculpted crowns");
    assert!(yaw_quadrants.iter().all(|&q| q), "yaw must span full 0..TAU");
    assert_ne!(
        pine_variation(28, 28),
        pine_variation(56, 28),
        "neighboring forest cells must not be identical clones"
    );
}

#[test]
fn world_props_pine_lod_xz_boost_preserves_near_and_fills_distant_canopy() {
    assert!((pine_lod_xz_boost(0) - 1.00).abs() < 1e-6);
    assert!((pine_lod_xz_boost(1) - 1.04).abs() < 1e-6);
    assert!((1.10..=1.18).contains(&pine_lod_xz_boost(2)));
    assert!(pine_lod_xz_boost(2) > pine_lod_xz_boost(1));
}
