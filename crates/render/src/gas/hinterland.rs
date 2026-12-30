//! Colour and depth outside the simulated rectangle. Strips widen toward
//! the horizon, with no second set of CPU vertices and no per-pixel search.
//! One draw covers a contiguous set of columns on a visible side of the map.
use super::*;
use bevy::core_pipeline::prepass::MOTION_VECTOR_PREPASS_FORMAT;
use std::ops::Range;

pub(super) struct Exterior {
    layout: BindGroupLayoutDescriptor,
    base: CachedRenderPipelineId,
    velocity: Option<CachedRenderPipelineId>,
    installed: Option<(TextureViewId, BufferId, BindGroup)>,
    pub draws: Vec<(Range<u32>, Range<u32>)>,
}

fn layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "surrounding relief",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX_FRAGMENT,
            (
                (3, uniform_buffer::<GasParams>(false)),
                (32, sampler(SamplerBindingType::Filtering)),
                (
                    34,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
            ),
        ),
    )
}

fn steps(n: u32, fine: u32, rate: u32) -> u32 {
    // The final ring is clipped to exactly two map widths on each side.
    fine + ((n * 2 - fine) * rate).div_ceil(5)
}

// Reject a whole sector only if all eight corners of its conservative
// enclosure lie outside a common clip plane. Jitter is in this frame's clip.
fn visible(
    clip: Mat4,
    bounds: [f32; 2],
    size: Vec2,
    side: u32,
    cols: [f32; 2],
    rings: [f32; 2],
) -> bool {
    let mut mask = 63;
    for r in rings {
        for u in cols {
            let at = u * (1. + 2. * r) - r;
            let v = if side & 1 == 0 { -r } else { 1. + r };
            let xz = size
                * if side < 2 {
                    Vec2::new(at, v)
                } else {
                    Vec2::new(v, at)
                };
            for y in bounds {
                let p = clip * Vec4::new(xz.x, y, xz.y, 1.);
                let pad = p.w.abs() * 0.001 + 0.01;
                let w = p.w + pad;
                mask &= i32::from(p.x < -w)
                    | (i32::from(p.x > w) << 1)
                    | (i32::from(p.y < -w) << 2)
                    | (i32::from(p.y > w) << 3)
                    | (i32::from(p.z < -pad) << 4)
                    | (i32::from(p.z > w) << 5);
                if mask == 0 {
                    return true;
                }
            }
        }
    }
    false
}

fn sectors(
    clip: Mat4,
    bounds: [f32; 2],
    size: Vec2,
    n: u32,
    fine: u32,
    rate: u32,
    out: &mut Vec<(Range<u32>, Range<u32>)>,
) {
    let rows = steps(n, fine, rate);
    let at = |row: u32| {
        let run = row.min(fine) * rate + row.saturating_sub(fine) * 5;
        run.min(2 * n * rate) as f32 / (n * rate) as f32
    };
    // Keep a narrow contact band independent from the rest of the mountains.
    let bands = [
        0,
        10,
        fine.min(76),
        fine,
        rows.min(fine + 34 * rate),
        rows.min(fine + 114 * rate),
        rows,
    ];
    for side in 0..4 {
        for pair in bands.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            if a == b {
                continue;
            }
            let rings = [at(a), at(b)];
            let mut first = n;
            let mut last = 0;
            for k in 0..12 {
                let start = k * n / 12;
                let end = (k + 1) * n / 12;
                if start != end
                    && visible(
                        clip,
                        bounds,
                        size,
                        side,
                        [start as f32 / n as f32, end as f32 / n as f32],
                        rings,
                    )
                {
                    first = first.min(start);
                    last = last.max(end);
                }
            }
            if first < last {
                out.push((first * 2..(last + 1) * 2, side * rows + a..side * rows + b));
            }
        }
    }
}

impl Exterior {
    pub fn new(
        cache: &PipelineCache,
        terrain: &RenderPipelineDescriptor,
        shader: &Handle<Shader>,
    ) -> Self {
        let layout = layout();
        let mut desc = terrain.clone();
        desc.label = Some("distant relief depth".into());
        desc.layout = vec![layout.clone()];
        desc.primitive.topology = PrimitiveTopology::TriangleStrip;
        desc.primitive.cull_mode = None;
        desc.vertex = VertexState {
            shader: shader.clone(),
            entry_point: Some("exterior_vertex".into()),
            ..default()
        };
        desc.fragment.as_mut().unwrap().entry_point = Some("exterior_fragment".into());
        Self {
            layout,
            base: cache.queue_render_pipeline(desc),
            velocity: None,
            installed: None,
            draws: Vec::new(),
        }
    }

    pub fn prepare(&mut self, p: &GasParams, survey: Option<&GroundSurvey>) {
        self.draws.clear();
        let Some(s) = survey else {
            self.installed = None;
            return;
        };
        let Some(bounds) = s.exterior else {
            self.installed = None;
            return;
        };
        // The exterior is also present on standard runtime surveys. Match
        // range_fringes visibility without unlocking authored material layers.
        if p.world_quality.x <= 0.5
            || p.survey_grid.x <= 0.
            || p.look.y != 0.
            || p.section.truncate().length_squared() > 0.5
        {
            return;
        }
        let [nx, nz] = s.grid();
        sectors(
            p.clip_from_world,
            bounds.map(f32::from),
            Vec2::from_array(s.size.map(|s| s as f32)),
            nx.max(nz),
            s.fine_rings(),
            s.ridge_rate(),
            &mut self.draws,
        );
    }

    pub fn bind(
        &mut self,
        cache: &PipelineCache,
        device: &RenderDevice,
        uniform: &UniformBuffer<GasParams>,
        tex: &TextureView,
        sampler: &Sampler,
        motion: bool,
    ) -> Option<CachedRenderPipelineId> {
        if self.draws.is_empty() {
            return None;
        }
        let key = uniform.buffer()?.id();
        if self
            .installed
            .as_ref()
            .is_none_or(|(t, u, _)| *t != tex.id() || *u != key)
        {
            let bg = device.create_bind_group(
                "surrounding relief",
                &cache.get_bind_group_layout(&self.layout),
                &BindGroupEntries::with_indices((
                    (3, uniform.binding()?),
                    (32, sampler),
                    (34, tex),
                )),
            );
            self.installed = Some((tex.id(), key, bg));
        }
        if !motion {
            return Some(self.base);
        }
        let base = self.base;
        Some(*self.velocity.get_or_insert_with(|| {
            let mut desc = cache.get_render_pipeline_descriptor(base).clone();
            desc.label = Some("distant relief depth and motion".into());
            let fragment = desc.fragment.as_mut().unwrap();
            fragment.entry_point = Some("exterior_motion".into());
            fragment.targets.push(Some(ColorTargetState {
                format: MOTION_VECTOR_PREPASS_FORMAT,
                blend: None,
                write_mask: ColorWrites::RED | ColorWrites::GREEN,
            }));
            cache.queue_render_pipeline(desc)
        }))
    }
    pub fn group(&self) -> &BindGroup {
        &self
            .installed
            .as_ref()
            .expect("exterior draw without bind")
            .2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_frustum_covers_every_ring_and_column_once() {
        let scale = 1. / 200000.;
        let clip = Mat4::from_scale_rotation_translation(
            Vec3::splat(scale),
            Quat::IDENTITY,
            Vec3::new(0., 0., 0.5),
        );
        for (n, fine) in [
            (8, 10),
            (12, 10),
            (16, 10),
            (85, 10),
            (85, 20),
            (625, 10),
            (625, 155),
            (1024, 255),
        ] {
            for rate in [1, 2] {
                let rows = steps(n, fine, rate);
                assert!(fine * rate + 5 * (rows - fine) >= n * 2 * rate);
                assert!(fine * rate + 5 * (rows - fine - 1) < n * 2 * rate);
                let mut list = Vec::new();
                sectors(
                    clip,
                    [0., 65000.],
                    Vec2::new(16., 13.) * n as f32,
                    n,
                    fine,
                    rate,
                    &mut list,
                );
                let mut next = 0;
                for (columns, rings) in list {
                    assert_eq!(columns, 0..(2 * n + 2));
                    assert_eq!(rings.start, next);
                    next = rings.end;
                }
                assert_eq!(next, 4 * rows);
            }
        }
    }

    #[test]
    fn overhead_view_only_draws_the_adjacent_exterior() {
        let proj = Mat4::orthographic_rh(-950., 950., -540., 540., 15000., 0.);
        let aim = |x| proj * Mat4::look_to_rh(Vec3::new(x, 3400., 5500.), Vec3::NEG_Y, Vec3::Z);
        let mut draws = Vec::new();
        sectors(
            aim(5000.),
            [240., 3900.],
            Vec2::splat(10000.),
            625,
            155,
            2,
            &mut draws,
        );
        assert!(draws.is_empty());
        sectors(
            aim(300.),
            [240., 3900.],
            Vec2::splat(10000.),
            625,
            155,
            2,
            &mut draws,
        );
        assert!(!draws.is_empty());
        assert!(
            draws
                .iter()
                .all(|(_, ring)| ring.start / steps(625, 155, 2) == 2)
        );
    }

    #[test]

    fn tactical_camera_drops_hidden_terrain_but_keeps_both_visible_sides() {
        let projection = Mat4::perspective_infinite_reverse_rh(0.9, 1.8, 0.1);
        let mut draws = Vec::new();
        let size = Vec2::splat(10000.);
        let aim =
            |x, z| projection * Mat4::look_to_rh(Vec3::new(x, 1000., z), Vec3::NEG_Y, Vec3::Z);
        sectors(
            aim(5000., 5000.),
            [240., 3900.],
            size,
            625,
            155,
            2,
            &mut draws,
        );
        assert!(draws.is_empty());
        sectors(
            aim(320., 200.),
            [240., 3900.],
            size,
            625,
            155,
            2,
            &mut draws,
        );
        let sides = draws
            .iter()
            .map(|(_, r)| r.start / steps(625, 155, 2))
            .collect::<Vec<_>>();
        assert!(sides.contains(&0) && sides.contains(&2));
        assert!(sides.iter().all(|side| *side == 0 || *side == 2));
        for (columns, rings) in draws {
            assert_eq!(columns.start % 2, 0);
            assert_eq!(columns.end % 2, 0);
            assert!(columns.end <= 1252);
            assert!(!columns.is_empty() && !rings.is_empty());
        }
    }
}
