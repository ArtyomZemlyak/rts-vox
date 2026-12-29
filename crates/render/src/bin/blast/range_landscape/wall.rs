//! Shape the two open rock scans in their original strike / dip / relief
//! frame (scripts/range_rocks.py::fit_face). The same continuous deformation
//! applies to both simplifications, including vertices split at UV seams.
use super::{Mesh, Vec3, pack};
use bevy::mesh::VertexAttributeValues;

pub(super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("RTS_RIM_WALL").as_deref() != Ok("0"))
}

fn ease(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Follow the actual contact along strike at two distances. Reject an
/// isolated spur, gully or missing survey sample rather than tilting the
/// entire bed across it. The caller still seats both LODs on the full rim.
pub(super) fn strike_roll(
    length: f32,
    steep: f32,
    pitch: f32,
    jitter: f32,
    mut floor: impl FnMut(f32) -> f32,
) -> f32 {
    let r = (length * 0.30).clamp(5., 60.);
    let outer = (floor(r) - floor(-r)) / (2. * r);
    let inner = (floor(0.5*r) - floor(-0.5*r)) / r;
    if !outer.is_finite() || !inner.is_finite()
        || outer.abs().max(inner.abs()) > 0.36
    {
        return jitter;
    }
    let agreement = 1. - ease(0.065, 0.20, (outer - inner).abs());
    // With YXZ rotation the new right axis changes both elevation and
    // distance downhill. Compensate for that pitch when fitting the grade.
    let response = (pitch.cos() + steep*pitch.sin()).max(0.5);
    let grade = (0.8*outer + 0.2*inner) / response;
    let target = grade.atan().clamp(-0.08, 0.08);
    jitter + 0.82 * agreement * (target - jitter)
}

// A weathered end follows a cross-joint; the top and toe follow bedding.
// Offsetting these cuts independently lets short ribs run into the next
// bed without replacing the rectangular edge with a circular one.
fn recession(x: f32, t: f32, phase: f32) -> f32 {
    let joint = x + 0.16*t + 0.052*(10.*t + phase).sin() + 0.019*(25.*t - phase).sin();
    let bed = t - 0.09*x + 0.041*(8.*x - phase).sin() + 0.016*(23.*x + phase).sin();
    let end = ease(0.225, 0.425, joint.abs());
    let lip = ease(0.225, 0.435, bed.abs());
    let bevel = ease(0.475, 0.685, joint.abs() + bed.abs());
    let edge = 1. - (1. - end)*(1. - lip)*(1. - bevel);
    let cleft = 1. - ease(0.018, 0.080, (bed + 0.083).abs());
    let chip = 1. - ease(0.014, 0.076, (joint - 0.228 - 0.23*bed).abs());
    let fracture = (0.41*cleft + 0.57*chip).min(1.);
    // Retain the mass of the central bed. Recess the flanks and break
    // its long straight borders, especially where two joints intersect.
    0.058 * (edge + (1. - edge)*fracture) - 0.007*(1. - edge)
}

// The open back is buried at r=-.115. Preserve the entire contact set used
// by Profile::load (r < -.098), and the high rock ribs carrying each lip.
// For fixed x,t the map r -> r' stays strictly increasing: smoothstep
// has derivative <= 1.5/span and the largest inward cut is .058.
const BACK: f32 = -0.098;
const CORE: f32 = 0.094;

fn fade(r: f32) -> f32 {
    ease(BACK, 0.022, r) * (1. - ease(0.022, CORE, r))
}

fn sculpt(p: Vec3, n: Vec3, phase: f32) -> (Vec3, Vec3) {
    let x = p.x;
    let t = (p.y - p.z) * 0.5;
    let r = (p.y + p.z) * 0.5;
    if r <= BACK || r >= CORE {
        return (p, n);
    }
    let amount = recession(x, t, phase);
    let weight = fade(r);
    // The deformation is p' = p + (0,1,1)*d. Transform the original
    // split scan normals by the inverse transpose of this rank-one
    // Jacobian. PrototypeMesh::register rebuilds MikkTSpace and the AABB.
    let h = 0.001;
    let dx = -weight * (recession(x+h, t, phase) - recession(x-h, t, phase)) / (2.*h);
    let dt = -weight * (recession(x, t+h, phase) - recession(x, t-h, phase)) / (2.*h);
    let dr = -amount * (fade(r+h) - fade(r-h)) / (2.*h);
    let gradient = Vec3::new(dx, 0.5*(dt+dr), 0.5*(dr-dt));
    let normal = (n - gradient * ((n.y+n.z) / (1.+dr))).normalize();
    (p - Vec3::new(0., 1., 1.) * (amount*weight), normal)
}

pub(super) fn shape(entries: &mut pack::Library) {
    for (kind, phase) in [0.35, 2.6].into_iter().enumerate() {
        for lod in 0..2 {
            let name = format!("outcrop_{kind}_{lod}");
            let mesh = &mut entries.get_mut(&name).expect("open rock face").mesh;
            let (
                Some(VertexAttributeValues::Float32x3(positions)),
                Some(VertexAttributeValues::Float32x3(normals)),
            ) = (mesh.attribute(Mesh::ATTRIBUTE_POSITION), mesh.attribute(Mesh::ATTRIBUTE_NORMAL))
            else {
                panic!("missing rock scan geometry");
            };
            let (p, n): (Vec<_>, Vec<_>) = positions.iter().zip(normals).map(|(&p, &n)| {
                let (p, n) = sculpt(Vec3::from_array(p), Vec3::from_array(n), phase);
                (p.to_array(), n.to_array())
            }).unzip();
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, p);
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{STONE, instancing, rim};

    fn vertices(mesh: &Mesh) -> &[[f32; 3]] {
        let Some(VertexAttributeValues::Float32x3(v)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else { panic!("missing positions") };
        v
    }

    fn height([_, y, z]: [f32; 3]) -> f32 { 0.5 * (y + z) }

    // Positive relief integrated over projected triangle area. A vertex
    // count alone would overweight the heavily fractured ends of the scan.
    fn relief(points: &[[f32; 3]]) -> f32 {
        let plane = |[x, y, z]: [f32; 3]| (x, 0.5 * (y - z));
        points.chunks_exact(3).map(|face| {
            let (x, t) = plane(face[0]);
            let (a, b) = plane(face[1]);
            let (c, d) = plane(face[2]);
            let twice_area = ((a-x)*(d-t) - (c-x)*(b-t)).abs();
            twice_area * face.iter().map(|&p| height(p).max(0.)).sum::<f32>() / 6.
        }).sum()
    }

    #[test]
    fn wall_real_scans_keep_contacts_lips_relief_and_indexed_tangents() {
        let old = pack::decode(STONE).unwrap();
        let mut shaped = pack::decode(STONE).unwrap();
        shape(&mut shaped);
        for kind in 0..2 {
            let a = rim::Profile::load(&old, kind);
            let b = rim::Profile::load(&shaped, kind);
            assert_eq!(a.contacts, b.contacts);
            assert_eq!(a.lips, b.lips);
            for lod in 0..2 {
                let name = format!("outcrop_{kind}_{lod}");
                let raw = vertices(&old[&name].mesh);
                let next = shaped.remove(&name).unwrap().mesh;
                let cut = vertices(&next);
                assert_eq!(cut.len(), raw.len());
                let mut recessed = 0;
                for (&p, &q) in raw.iter().zip(cut) {
                    assert_eq!(p[0], q[0]);
                    assert!(((p[1]-p[2]) - (q[1]-q[2])).abs() < 2e-7);
                    if height(p) <= BACK || height(p) >= CORE {
                        assert_eq!(p, q);
                    } else {
                        assert!(height(q) >= BACK && height(q) <= CORE);
                    }
                    if height(p) > 0. && height(q) < height(p)-0.01 {
                        recessed += 1;
                    }
                }
                assert!(recessed > 20, "{name} has no substantial edge cuts");
                let kept = relief(cut) / relief(raw);
                assert!((0.68..1.12).contains(&kept), "{name} relief {kept}");
                let mesh = instancing::index_rock_mesh(next);
                instancing::assert_valid_indexed_tangent_space(&mesh);
            }
        }
        for (name, entry) in shaped {
            assert_eq!(vertices(&old[&name].mesh), vertices(&entry.mesh));
        }
    }

    #[test]
    fn wall_recession_never_folds_the_scan_and_preserves_split_normals() {
        for phase in [0.35, 2.6] {
            for x in [-0.45, -0.18, 0.07, 0.27, 0.41] {
                for t in [-0.35, -0.07, 0.18, 0.36] {
                    let mut previous = -1.;
                    for i in -120..=155 {
                        let r = i as f32 * 0.001;
                        let p = Vec3::new(x, t+r, r-t);
                        let n = Vec3::new(0.4, 1., 0.65).normalize();
                        let (q, normal) = sculpt(p, n, phase);
                        let h = height(q.to_array());
                        assert!(h > previous);
                        previous = h;
                        assert!(normal.is_normalized());
                        assert_eq!(q, sculpt(p, Vec3::Z, phase).0);
                    }
                }
            }
        }
    }

    #[test]
    fn wall_strike_follows_a_continuous_grade_and_rejects_a_missing_shoulder() {
        let grade = |x: f32| 30. + 0.05*x;
        let left = strike_roll(100., 1., 0., -0.06, grade);
        let right = strike_roll(100., 1., 0., 0.06, grade);
        assert!(left > 0. && right > left && right-left < 0.025);
        for absent in [f32::NEG_INFINITY, f32::NAN, 0., 43.] {
            let roll = strike_roll(100., 1., 0., 0.04, |x| {
                if x > 20. { absent } else { 30. }
            });
            assert_eq!(roll, 0.04);
        }
    }
}
