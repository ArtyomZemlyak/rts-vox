//! A smooth cut has the same owners as a jagged one. Keep positions inside
//! the surviving cells and spread shading information over the torn tissue.
use super::*;

impl Face {
    /// Choose the shorter diagonal only when both projected areas remain
    /// positive. AC was already checked by protect_faces. No new vertices,
    /// edge splits or triangles that cross into a neighbouring cell.
    pub(super) fn use_bd(&self, knots: &[Knot]) -> bool {
        let [a, b, c, d] = self.corners.map(|i| knots[i].point);
        if b.distance_squared(d) + 1e-5 >= a.distance_squared(c) {
            return false;
        }
        (c - b).cross(d - b).dot(self.normal) > 0.035
            && (d - b).cross(a - b).dot(self.normal) > 0.035
    }
}

impl Shell {
    /// Filter only adjacent cut faces. Opposite sides of a thin wall or a
    /// bore must not cancel, even when a vertex has several incident fans.
    pub(super) fn dress_cut(&mut self, scratch: &mut [Vec3]) {
        if !self.knots.iter().any(|v| v.cut) {
            return;
        }
        for _ in 0..2 {
            scratch.fill(Vec3::ZERO);
            for f in &self.faces {
                if !f.wound {
                    continue;
                }
                let normals = f.corners.map(|i| self.knots[i].fracture);
                let mut average = Vec3::ZERO;
                for n in normals {
                    average += n * (0.25 + 0.75 * f.normal.dot(n).clamp(0., 1.));
                }
                for (i, n) in f.corners.into_iter().zip(normals) {
                    if f.normal.dot(n) >= 0. {
                        scratch[i] += average + n * 1.35;
                    }
                }
            }
            for (v, sum) in self.knots.iter_mut().zip(scratch.iter().copied()) {
                if v.cut && sum.dot(v.fracture) > 0. {
                    v.fracture = sum.normalize_or_zero();
                }
            }
        }

        // A shared lip has one colour in both material batches. A cut into
        // the heart retains its own pith. Evaluate the fibres once per knot.
        for v in self.knots.iter_mut().filter(|v| v.cut) {
            let flesh = v.pith();
            if v.normal == Vec3::ZERO {
                v.tint = flesh;
                continue;
            }
            v.tint = v.tint.lerp(flesh, 0.52);
            let proximity = fade(-0.5, 0.35, v.normal.dot(v.fracture));
            let joint = (v.normal + v.fracture).normalize_or_zero();
            v.fracture = v.fracture.lerp(joint, 0.68 * proximity).normalize_or_zero();
            v.normal = v.normal.lerp(joint, 0.51 * proximity).normalize_or_zero();
        }
    }
}

impl Knot {
    /// A shared shading normal where possible. Only grazing faces require
    /// a local correction, otherwise separate strips appear on every tread.
    pub(super) fn scar_normal(&self, face: Vec3) -> Vec3 {
        let facing = self.fracture.dot(face);
        if facing >= 0.22 {
            return self.fracture;
        }
        (self.fracture + face * (0.22 - facing)).normalize()
    }
}
