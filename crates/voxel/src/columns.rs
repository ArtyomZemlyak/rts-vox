//! Immutable column reader for background presentation jobs. Shares edited
//! chunks and the generator, without copying occupancy or simulation queues.
use super::{Generator, World};
use crate::store::{Mat, Paletted, AIR, CS};
use std::{collections::BTreeMap, sync::Arc};

pub struct Columns {
    size: [u32; 3],
    chunks_by_xz: BTreeMap<(u32, u32), Vec<(u32, Arc<Paletted>)>>,
    generator: Arc<dyn Generator + Send + Sync>,
}

impl Columns {
    pub fn capture(world: &World) -> Self {
        let mut chunks_by_xz: BTreeMap<(u32, u32), Vec<(u32, Arc<Paletted>)>> = BTreeMap::new();
        let cx_n = world.cx as usize;
        let cy_n = world.cy as usize;
        for (i, slot) in world.chunks.iter().enumerate() {
            if let Some(c) = slot {
                let cx = (i % cx_n) as u32;
                let cy = ((i / cx_n) % cy_n) as u32;
                let cz = (i / (cx_n * cy_n)) as u32;
                chunks_by_xz
                    .entry((cx, cz))
                    .or_default()
                    .push((cy * CS as u32, Arc::clone(c)));
            }
        }
        Self {
            size: [world.nx, world.ny, world.nz],
            chunks_by_xz,
            generator: Arc::clone(&world.gen),
        }
    }

    pub fn column(&self, x: u32, z: u32, out: &mut [Mat]) {
        out.fill(AIR);
        if x >= self.size[0] || z >= self.size[2] {
            return;
        }
        let n = out.len().min(self.size[1] as usize);
        self.generator.column(x, z, 0, &mut out[..n]);
        if self.chunks_by_xz.is_empty() {
            return;
        }
        if let Some(col_chunks) = self.chunks_by_xz.get(&(x / CS as u32, z / CS as u32)) {
            let lx = x as usize % CS;
            let lz = z as usize % CS;
            for (y0, chunk) in col_chunks {
                let y = *y0 as usize;
                if y < n {
                    for (dy, dst) in out[y..(y + CS).min(n)].iter_mut().enumerate() {
                        *dst = chunk.get(lx, dy, lz);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Ground;
    impl Generator for Ground {
        fn material(&self, _: u32, y: u32, _: u32) -> Mat {
            if y < 12 {
                7
            } else {
                AIR
            }
        }
    }
    #[test]
    fn background_columns_retain_edits_at_capture_time() {
        let mut world = World::new(64, 64, 64, 10000, Box::new(Ground));
        world.queue_edit(super::super::Edit::put(20, 40, 20, 3));
        world.flush();
        let columns = Columns::capture(&world);
        world.queue_edit(super::super::Edit::dig(20, 40, 20));
        world.flush();
        let mut old = [0; 64];
        columns.column(20, 20, &mut old);
        assert_eq!(old[40], 3);
        assert_eq!(old[11], 7);
        assert_eq!(world.material(20, 40, 20), 0);
        columns.column(64, 20, &mut old);
        assert!(old.iter().all(|m| *m == AIR));
    }
}
