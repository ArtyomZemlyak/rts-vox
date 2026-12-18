//! Light fibres in the two open eyes use the same local anchors as the body.
//! Their state comes from the simulation. Never persist visual time or links.
use super::*;

pub(crate) fn animate(scene: Res<Scene>, visual: Res<Visual>, mut gizmos: Gizmos) {
    for (id, unit) in scene.sim.units.iter().enumerate() {
        if unit.kind != RangeUnitKind::PryahaT4 || !unit.status.alive { continue; }
        let Some(frame) = visual.frame_poses.get(id) else { continue; };
        let point = |x: f32, y: f32, z: f32| {
            frame.pos + frame.hull * (Vec3::new(x - 28., y, z - 42.) * 2.)
        };
        let links = scene.sim.pryaha_links(id);
        let pairs = links[0].len().min(links[1].len());
        let tick = scene.sim.tick as f32 + fraction(&scene);
        for (side, links) in links.iter().enumerate() {
            if links.is_empty() { continue; }
            let sign = if side == 0 { -1. } else { 1. };
            let count = if pairs == 0 { 3 } else { 4 + pairs * 3 };
            let light = if pairs == 0 {
                Color::srgba(1., 0.53, 0.14, 0.7)
            } else {
                Color::srgba(0.12, 0.93, 1., 0.76)
            };
            for i in 0..count {
                let t = i as f32 / (count - 1) as f32;
                let start = [28, 18, (42. + sign * (17. + t * 9.)) as usize];
                let end = [28, 44, (42. + sign * (19. + t * 11.)) as usize];
                if !unit.body.vol.try_get(start[0], start[1], start[2])
                    || !unit.body.vol.try_get(end[0], end[1], end[2]) { continue; }
                let a = point(28., 18.5, start[2] as f32 + 0.5);
                let b = point(28., 44., end[2] as f32 + 0.5);
                gizmos.line(a, b, light);
                if pairs != 0 {
                    let phase = (tick / 27. + t * 0.67).fract();
                    let v = if side == 0 { phase } else { 1. - phase };
                    gizmos.line(a.lerp(b, v), a.lerp(b, (v + 0.09).min(1.)), Color::WHITE);
                }
            }
        }
    }
}
