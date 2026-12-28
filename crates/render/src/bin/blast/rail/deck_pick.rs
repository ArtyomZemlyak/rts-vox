//! Mouse hits on raised track. The voxel ray usually goes straight through
//! a rendered bridge and lands metres away on the river bed. Reuse the mesh
//! builder's centreline samples, in both local and published scenes.
use super::*;

#[derive(Default)]
pub(super) struct DeckHits {
    spans: Vec<Span>,
    points: Vec<Vec3>,
}
struct Span {
    samples: std::ops::Range<usize>,
    center: Vec3,
    radius_sq: f32,
    width_sq: f32,
    bridge: bool,
}

impl DeckHits {
    pub(super) fn rebuild(&mut self, rail: Option<&PublishedRail>, pitch: f32) {
        self.spans.clear();
        self.points.clear();
        let Some(rail) = rail else {
            return;
        };
        for sec in &rail.sections {
            if !sec.allied
                || sec.samples.len() < 2
                || !matches!(sec.kind, SectionKind::Bridge | SectionKind::Surface)
                || sec.has_roof
                || matches!(
                    sec.state,
                    SectionState::Broken | SectionState::Planned | SectionState::Building
                )
            {
                continue;
            }
            let mut lo = Vec3::splat(f32::MAX);
            let mut hi = Vec3::splat(f32::MIN);
            let first = self.points.len();
            for &(pos, _) in &sec.samples {
                let p = Vec3::from_array(pos.map(|i| i as f32));
                lo = lo.min(p);
                hi = hi.max(p);
                self.points.push(p);
            }
            let width = 16. + pitch * 0.5 * f32::from(sec.lanes.saturating_sub(1));
            let center = (lo + hi) * 0.5;
            let radius = (hi - center).length() + width;
            self.spans.push(Span {
                samples: first..self.points.len(),
                center,
                radius_sq: radius * radius,
                width_sq: width * width,
                bridge: sec.kind == SectionKind::Bridge,
            });
        }
    }

    // Work in camera space only for picking. The result is a point in
    // integer cells. The normal fixed-point graph still decides admission.
    pub(super) fn pick(&self, origin: Vec3, dir: Vec3, terrain: [i32; 3]) -> Option<[i32; 3]> {
        if self.spans.is_empty() || !dir.is_normalized() || dir.y > -0.002 {
            return None;
        }
        let ground = (Vec3::from_array(terrain.map(|i| i as f32)) - origin).dot(dir);
        if !ground.is_finite() || ground < 0. {
            return None;
        }
        let mut winner = None;
        let mut best = f32::INFINITY;
        let mut depth = ground + 3.;
        let lateral = |p: Vec3| p - dir * p.dot(dir);
        for span in &self.spans {
            if lateral(span.center - origin).length_squared() > span.radius_sq {
                continue;
            }
            for pair in self.points[span.samples.clone()].windows(2) {
                let a = pair[0] - origin;
                let d = pair[1] - pair[0];
                // Measure the width in the horizontal plane. A circle
                // around the view ray over-selects at a shallow camera angle.
                let in_plane = |p: Vec3| p - dir * (p.y / dir.y);
                let axis = in_plane(d);
                let norm = axis.length_squared();
                let t = if norm < 0.0001 {
                    if d.dot(dir) < 0. {
                        1.
                    } else {
                        0.
                    }
                } else {
                    (-in_plane(a).dot(axis) / norm).clamp(0., 1.)
                };
                let p = pair[0] + d * t;
                if !span.bridge && p.y - terrain[1] as f32 <= 12. {
                    continue;
                }
                let v = p - origin;
                let z = v.y / dir.y;
                if z < 0. || z > ground + 3. {
                    continue;
                }
                let miss = in_plane(v).length_squared();
                if miss > span.width_sq {
                    continue;
                }
                // Coincident levels use lateral distance, distinct levels
                // use the first deck visible from the camera.
                if winner.is_some() {
                    let above = (depth - z) * dir.y.abs();
                    if above < -4. || (above <= 4. && (miss > best || (miss == best && z >= depth)))
                    {
                        continue;
                    }
                }
                best = miss;
                depth = z;
                winner = Some(p.round().to_array().map(|x| x as i32));
            }
        }
        winner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn span(y: i32) -> PublishedRailSection {
        PublishedRailSection {
            id: 0,
            edge: 0,
            lanes: 1,
            allied: true,
            kind: SectionKind::Bridge,
            state: SectionState::Operational,
            reserved_mask: 0,
            build_permille: 1000,
            trench_depth: 0,
            has_roof: false,
            s0_cells: 0,
            s1_cells: 260,
            sample_stride_cells: 16,
            bbox_xz: [60, 200, 320, 200],
            samples: vec![([60, y, 200], [0, 0, 1000]), ([320, y, 200], [0, 0, 1000])],
        }
    }

    #[test]
    fn rail_planner_clicks_the_visible_deck_and_stops_at_a_roof() {
        let mut view = PublishedRail::default();
        let mut picks = DeckHits::default();
        view.sections = vec![span(80)];
        picks.rebuild(Some(&view), 40.);
        let o = Vec3::new(180., 240., 40.);
        let d = Vec3::new(0., -1., 1.).normalize();
        assert_eq!(picks.pick(o, d, [180, 16, 264]), Some([180, 80, 200]));
        assert_eq!(
            picks.pick(o, d, [180, 120, 160]),
            None,
            "terrain closer than bridge"
        );
        assert_eq!(
            picks.pick(o + Vec3::Z * 19., d, [180, 16, 283]),
            None,
            "outside one lane"
        );
        view.sections[0].lanes = 2;
        picks.rebuild(Some(&view), 40.);
        assert_eq!(
            picks.pick(o + Vec3::Z * 19., d, [180, 16, 283]),
            Some([180, 80, 200])
        );
        for y in [60, 100] {
            view.sections.push(span(y));
        }
        let top = Vec3::new(137., 240., 200.);
        for _ in 0..2 {
            picks.rebuild(Some(&view), 40.);
            assert_eq!(
                picks.pick(top, Vec3::NEG_Y, [137, 18, 200]),
                Some([137, 100, 200])
            );
            view.sections.reverse();
        }
        view.sections[0].allied = false;
        view.sections[1].state = SectionState::Broken;
        view.sections[2].has_roof = true;
        picks.rebuild(Some(&view), 40.);
        assert_eq!(picks.pick(top, Vec3::NEG_Y, [137, 18, 200]), None);
    }

    #[test]
    fn rail_planner_raised_grade_hits_the_interpolated_span_and_forgets_old_map() {
        let mut sec = span(80);
        sec.kind = SectionKind::Surface;
        sec.samples[1].0[1] = 90;
        let mut view = PublishedRail::default();
        view.sections = vec![sec];
        let mut picks = DeckHits::default();
        picks.rebuild(Some(&view), 40.);
        let o = Vec3::new(190., 250., 35.);
        let d = Vec3::new(0., -1., 1.).normalize();
        assert_eq!(picks.pick(o, d, [190, 20, 265]), Some([190, 85, 200]));
        assert_eq!(
            picks.pick(o, d, [190, 77, 208]),
            None,
            "normal grade uses regular terrain pick"
        );
        picks.rebuild(None, 40.);
        assert_eq!(picks.pick(o, d, [190, 20, 265]), None);
    }
}
