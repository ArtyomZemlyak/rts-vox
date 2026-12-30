//! Render exactly the separated owners in the physical section frame.
//! This path is shared by the displayed mesh and the inspector.
use super::*;
use sim_core::burst::chunk::Chunk;

pub(crate) fn section(
    sim: &BlastRange,
    chunk: &Chunk,
    tint: [f32; 3],
    cache: Option<&mut Cache>,
) -> Vec<(Surface, MeshBuf)> {
    let id = usize::from(chunk.template);
    let Some(template) = source(sim, id) else {
        return Vec::new();
    };
    let growth = cache
        .and_then(|cache| {
            if cache
                .0
                .get(&id)
                .is_some_and(|(old, _)| old.as_ptr() != Arc::as_ptr(template))
            {
                cache.0.remove(&id);
            }
            cache.register(sim, id)
        })
        .unwrap_or_default();
    growth.detached(template, chunk, tint, &sim.config)
}

impl Growth {
    pub(super) fn detached(
        &self,
        template: &UnitBody,
        chunk: &Chunk,
        tint: [f32; 3],
        config: &modding::explosion::ExplosionConfig,
    ) -> Vec<(Surface, MeshBuf)> {
        let source = chunk.body.as_deref().unwrap_or(template);
        let damage = |c| wear(&chunk.dents, source, c, config);
        let mut shell = if let Some(body) = chunk.body.as_deref() {
            Shell::from_cells(
                template,
                cells(body),
                IVec3::ZERO,
                grid(body),
                |p| present(body, p),
                damage,
            )
        } else {
            // Tiny chips must not clone the full unit or scan the empty grid.
            let mut lo = grid(template);
            let mut hi = IVec3::ZERO;
            let cell = |c: &[u8; 3]| IVec3::from_array(c.map(i32::from));
            for p in chunk.cells.iter().map(cell) {
                lo = lo.min(p);
                hi = hi.max(p + IVec3::ONE);
            }
            if chunk.cells.is_empty() || hi.cmpgt(grid(template)).any() {
                return Vec::new();
            }
            let size = hi - lo;
            let mut occupied = vec![false; (size.x * size.y * size.z) as usize];
            for p in chunk.cells.iter().map(cell) {
                occupied[index(p - lo, size)] = true;
            }
            Shell::from_cells(
                template,
                chunk.cells.iter().map(|c| c.map(usize::from)),
                lo,
                size,
                |p| p.cmpge(lo).all() && p.cmplt(hi).all() && occupied[index(p - lo, size)],
                damage,
            )
        };

        let shelves = self.0.get_or_init(|| Shelf::discover(template));
        shell.sculpt(shelves, Vec3::from(tint), foot(template));
        let (basis, offset) = render::model::section_frames(chunk)[0];
        let pitch = f32::from(template.mm) / voxel::unit::WORLD_MM as f32;
        let centre = Vec3::from_array(
            chunk.frames[0]
                .centre
                .map(|v| v.raw() as f32 / fx::ONE_RAW as f32),
        );
        let shift = (Vec3::from(render::model::root_centre(template)) - centre) * pitch;
        shell
            .split(template)
            .into_iter()
            .zip(CHANNELS)
            .filter(|(buf, _)| !buf.idx.is_empty())
            .map(|(mut buf, ch)| {
                for p in &mut buf.pos {
                    *p = (basis * (Vec3::from_array(*p) + shift) + offset).to_array();
                }
                for n in &mut buf.nrm {
                    *n = (basis * Vec3::from_array(*n)).to_array();
                }
                for t in &mut buf.tan {
                    *t = (basis * Vec3::new(t[0], t[1], t[2]))
                        .extend(t[3])
                        .to_array();
                }
                (Surface::Finish(ch), buf)
            })
            .collect()
    }
}
