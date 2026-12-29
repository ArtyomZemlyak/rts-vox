//! Frozen physical fixtures for the native --load + --world-kit camera.
//! cargo run -p sim-cli --features foundry --example studio-carve -- \
//!     KIT/scene.ron BLOCK_INDEX x|z NEW_DIR [TRANSVERSE_CENTRE HEIGHT_CENTRE]
//! Index is zero based in the exported layout. Centres are offsets in cells.
//! The camera looks from the low side of the chosen axis. No simulation ticks.
//! impact.bin cuts a spherical recess at the centre of that face. Optional
//! aperture offsets still set the camera and rectangular cuts independently.
use fx::blob::Blob;
use modding::{
    explosion::ExplosionConfig,
    range::{RangeBlock, RangeEditor, RangeLayout},
};
use sim_core::blast::{material, BlastRange, SnapshotLimits, FLOOR};
use std::{env, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Before,
    Notch,
    Through,
    Gone,
    Impact,
}

struct Trial {
    block: RangeBlock,
    depth: usize,
    // Local axes are depth, height, transverse. Bounds are half-open.
    size: [i32; 3],
    mid: [i32; 3],
    half: [i32; 3],
}

impl Trial {
    fn new(block: RangeBlock, depth: usize, centre: &[String]) -> Result<Self> {
        let size = [depth, 1, 2 - depth].map(|i| block.max[i] - block.min[i]);
        if block.material == 0
            || size.iter().any(|&n| !(3..=256).contains(&n))
            || size.iter().product::<i32>() > 262_144
        {
            return Err(
                "need a solid block, 3..256 cells per side and at most 262144 cells".into(),
            );
        }
        let mut mid = size.map(|n| n / 2);
        if let [s, h] = centre {
            mid[2] = s.parse()?;
            mid[1] = h.parse()?;
        }
        let half = [0, (size[1] / 5).max(1), (size[2] / 8).max(1)];
        if (1..=2).any(|i| !(half[i] + 1..size[i] - half[i]).contains(&mid[i])) {
            return Err("aperture must have solid margins on all four sides".into());
        }
        Ok(Self {
            block,
            depth,
            size,
            mid,
            half,
        })
    }

    fn world(&self, [d, y, s]: [i32; 3]) -> [i32; 3] {
        let mut p = self.block.min;
        p[self.depth] += d;
        p[1] += y;
        p[2 - self.depth] += s;
        p
    }

    fn cells(&self) -> impl Iterator<Item = [i32; 3]> {
        let [depth, height, width] = self.size;
        (0..height)
            .flat_map(move |y| (0..width).flat_map(move |s| (0..depth).map(move |d| [d, y, s])))
    }

    // Match fracture::surface's blind crater in local cell coordinates.
    // On thin owners keep the aperture open at d=0 and leave the rear
    // and four lateral faces untouched. The nearest rim is one cell
    // closer on even lengths because the centre rounds toward high indices.
    fn impact(&self) -> ([i32; 3], i32) {
        let [depth, height, width] = self.size;
        let rim = (height.min(width) - 1) / 2;
        let inset = 3.min((depth - 2) / 2).min(rim - 1);
        let limit = rim.min(depth - 1 - inset);
        ([inset, height / 2, width / 2], 27.min(limit.pow(2) - 1))
    }

    fn remove(&self, stage: Stage, [d, y, s]: [i32; 3]) -> bool {
        let inside =
            |i: usize, n| (self.mid[i] - self.half[i]..self.mid[i] + self.half[i]).contains(&n);
        match stage {
            Stage::Before => false,
            Stage::Notch => {
                d < self.size[0] * 3 / 8 && inside(1, y) && s >= self.mid[2] - self.half[2]
            }
            Stage::Through => inside(1, y) && inside(2, s),
            Stage::Gone => true,
            Stage::Impact => {
                let ([inset, cy, cs], radius2) = self.impact();
                (d - inset).pow(2) + (y - cy).pow(2) + (s - cs).pow(2) <= radius2
            }
        }
    }

    fn check(&self, sim: &BlastRange, stage: Stage) -> Result<()> {
        for p in self.cells() {
            let q = self.world(p);
            let want = if self.remove(stage, p) {
                0
            } else {
                self.block.material
            };
            let actual = material(&sim.world, q);
            if actual != want {
                return Err(
                    format!("{stage:?} at {q:?}: material {actual}, expected {want}").into(),
                );
            }
        }
        Ok(())
    }

    fn dig(&self, sim: &mut BlastRange, stage: Stage) -> Result<usize> {
        if sim.world.queued() != 0 {
            return Err("the layout already has pending world edits".into());
        }
        let mut count = 0;
        for p in self.cells().filter(|&p| self.remove(stage, p)) {
            let [x, y, z] = self.world(p).map(|n| n as u32);
            sim.world.queue_dig(x, y, z);
            count += 1;
        }
        if sim.world.queued() != count {
            return Err("the world refused part of the cut".into());
        }
        while sim.world.queued() != 0 {
            let pending = sim.world.queued();
            sim.world.flush();
            if sim.world.queued() >= pending {
                return Err(format!("world queue stalled with {pending} edits").into());
            }
        }
        self.check(sim, stage)?;
        Ok(count)
    }

    fn cameras(&self, sim: &BlastRange) -> Result<String> {
        let [depth, h, w] = self.size;
        let reach = (h * 2).max(w * 3 / 2).max(12);
        let eye = self.world([-reach, self.mid[1], self.mid[2]]);
        let aim = self.world(self.mid);
        let wide = self.world([-reach, h, w * 5 / 4]);
        let centre = self.world(self.size.map(|n| n / 2));
        for p in [eye, wide] {
            if (0..3).any(|i| p[i] < 0 || p[i] as u32 >= sim.size()[i])
                || material(&sim.world, p) != 0
            {
                return Err(format!("camera blocked or outside map at {p:?}").into());
            }
        }
        // The optical axis is displaced half a cell from integer boundaries.
        // Check entry and a short exit run, excluding the owner itself.
        for d in (-reach..0).chain(depth..depth + 12) {
            let p = self.world([d, self.mid[1], self.mid[2]]);
            if material(&sim.world, p) != 0 {
                return Err(format!("axis blocked at {p:?}, adjust aperture or block").into());
            }
        }
        let pose = |a: [i32; 3], b: [i32; 3]| {
            let xyz = |p: [i32; 3]| p.map(|v| format!("{}", v as f32 + 0.5)).join(",");
            format!("{},{},0,44", xyz(a), xyz(b))
        };
        Ok(format!("{}|{}", pose(wide, centre), pose(eye, aim)))
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if !matches!(args.len(), 4 | 6) {
        return Err(
            "usage: studio-carve SCENE.ron BLOCK_INDEX x|z NEW_DIR [TRANSVERSE HEIGHT]".into(),
        );
    }
    let index: usize = args[1].parse()?;
    let depth = match args[2].as_str() {
        "x" => 0,
        "z" => 2,
        _ => return Err("axis must be x or z".into()),
    };
    let dir = Path::new(&args[3]);
    let raw = RangeLayout::from_ron(&fs::read_to_string(&args[0])?)?;
    let editor = RangeEditor::from_ron(include_str!("../../../data/range-editor.ron"))?;
    let ground = raw.ground_level.max(FLOOR + editor.subsoil_units);
    let layout = raw.with_ground_level(ground)?;
    let b = layout.blocks.get(index).ok_or("unknown block index")?;
    for (i, other) in layout.blocks.iter().enumerate() {
        if i != index && (0..3).all(|a| b.min[a] < other.max[a] && other.min[a] < b.max[a]) {
            return Err(format!("ambiguous owner, overlaps block {i}").into());
        }
    }
    let trial = Trial::new(b.clone(), depth, &args[4..])?;
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))?;
    let sim = BlastRange::with_layout(config.clone(), layout)?;
    trial.check(&sim, Stage::Before)?;
    let cameras = trial.cameras(&sim)?;
    let blocks = sim.layout.as_ref().ok_or("missing layout")?.blocks.clone();
    let baseline = sim.snapshot();
    drop(sim);
    fs::create_dir(dir)?;
    println!(
        "index={index} {:?} ground={ground} foundry={}",
        trial.block,
        cfg!(feature = "foundry")
    );
    println!("RTS_VOX_WORLD_CAMERA={cameras}");
    let restore = |bytes: &[u8]| {
        BlastRange::restore_with_limits(config.clone(), bytes, SnapshotLimits::DEFAULT)
            .map_err(|e| format!("snapshot rejected: {e}"))
    };
    for (stage, file) in [
        (Stage::Before, "before.bin"),
        (Stage::Notch, "notch.bin"),
        (Stage::Through, "through.bin"),
        (Stage::Gone, "gone.bin"),
        (Stage::Impact, "impact.bin"),
    ] {
        let mut sim = restore(&baseline)?;
        trial.check(&sim, Stage::Before)?;
        let count = trial.dig(&mut sim, stage)?;
        let mut bytes = Blob::new();
        let hash = sim.state_hash_with_scratch(&mut bytes);
        drop(sim);
        if stage == Stage::Before && bytes.v != baseline {
            return Err("uncut scene changed on restore".into());
        }
        let saved = restore(&bytes.v)?;
        if saved.layout.as_ref().ok_or("lost layout")?.blocks != blocks
            || saved.ground_level() != ground
            || saved.world.queued() != 0
            || saved.state_hash() != hash
        {
            return Err(format!("{stage:?}: layout, queue or state drift").into());
        }
        trial.check(&saved, stage)?;
        trial.check(&saved.build_replica()?, stage)?;
        fs::write(dir.join(file), &bytes.v)?;
        if stage == Stage::Impact {
            let (local, radius2) = trial.impact();
            println!("impact cell={:?} radius_squared={radius2}", trial.world(local));
        }
        println!(
            "{file} tick={} dug={count} bytes={} hash={hash:016x}",
            saved.tick,
            bytes.v.len()
        );
    }
    fs::write(dir.join("camera.txt"), cameras)?;
    Ok(())
}
