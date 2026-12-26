//! Clip only the distant voxels owned by a live mesh. The overview keeps the
//! original column, so atlas resets, edits and mesh removals are independent.
use super::{distant, encode_column, surface_material, BlastRange, GasInput};
use std::collections::BTreeMap;

type Spans = Vec<[i32; 2]>;

#[derive(Default)]
pub(crate) struct Caps {
    size: [u32; 3],
    // Keyed by word offset for logarithmic intersection with a merged upload.
    by_offset: BTreeMap<usize, Spans>,
}

impl Caps {
    pub(crate) fn clear(&mut self) {
        self.by_offset.clear();
    }

    pub(crate) fn sync(
        &mut self,
        sim: &BlastRange,
        gas: &mut GasInput,
        wanted: BTreeMap<[u32; 2], Spans>,
    ) {
        let size = sim.size();
        if self.size != size {
            self.clear();
            self.size = size;
        }
        let [nx, _, _] = distant::grid(size);
        let stride = distant::column_words(size[1]);
        let next: BTreeMap<usize, Spans> = wanted
            .into_iter()
            .map(|([x, z], spans)| ((x + nx * z) as usize * stride, spans))
            .collect();
        // Send contiguous columns as one patch. Large roofs span hundreds of
        // samples and each separate push also has to search pending uploads.
        let restored = self
            .by_offset
            .keys()
            .filter(|&offset| !next.contains_key(offset))
            .map(|&offset| (offset, &[][..]));
        let changed = next
            .iter()
            .filter(|&(offset, spans)| self.by_offset.get(offset) != Some(spans))
            .map(|(&offset, spans)| (offset, spans.as_slice()));
        let mut column = Vec::new();
        let mut run = Vec::new();
        let mut start = 0;
        for (offset, spans) in restored.chain(changed) {
            if !run.is_empty() && start + run.len() != offset {
                gas.distant_uploads.push(start, &run);
                run.clear();
            }
            if run.is_empty() {
                start = offset;
            }
            let words = encode(sim, offset, spans, &mut column);
            run.extend_from_slice(&words[..stride]);
        }
        if !run.is_empty() {
            gas.distant_uploads.push(start, &run);
        }
        self.by_offset = next;
    }

    pub(super) fn upload(
        caps: Option<&Self>,
        sim: &BlastRange,
        gas: &mut GasInput,
        start: usize,
        source: &[u32],
    ) {
        let mut patched = std::borrow::Cow::Borrowed(source);
        if let Some(caps) = caps.filter(|c| c.size == sim.size() && !c.by_offset.is_empty()) {
            let stride = distant::column_words(caps.size[1]);
            debug_assert_eq!(start % stride, 0);
            debug_assert_eq!(source.len() % stride, 0);
            let mut column = Vec::new();
            for (&offset, spans) in caps.by_offset.range(start..start + source.len()) {
                let words = encode(sim, offset, spans, &mut column);
                let i = offset - start;
                patched.to_mut()[i..i + stride].copy_from_slice(&words[..stride]);
            }
        }
        gas.distant_uploads.push(start, &patched);
    }
}

fn encode(
    sim: &BlastRange,
    offset: usize,
    spans: &[[i32; 2]],
    column: &mut Vec<u16>,
) -> [u32; distant::MAX_COLUMN_WORDS] {
    let size = sim.size();
    let [nx, _, step] = distant::grid(size);
    let q = (offset / distant::column_words(size[1])) as u32;
    let x = (q % nx * step + step / 2).min(size[0] - 1);
    let z = (q / nx * step + step / 2).min(size[2] - 1);
    column.resize(size[1] as usize, 0);
    sim.world.column(x, z, 0, column);
    for &[lo, hi] in spans {
        let clamp = |y: i32| y.clamp(0, size[1] as i32) as usize;
        if lo < hi {
            column[clamp(lo)..clamp(hi)].fill(0);
        }
    }
    encode_column(column, x, z, |p, m| surface_material(sim, p, m) as u16)
}
