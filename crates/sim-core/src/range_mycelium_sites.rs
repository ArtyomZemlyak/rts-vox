//! Spatial competition for a bounded set of tips and one extraction per tick.
//! Components are a scheduling hint only. They never create links or contacts.
use super::*;

type Tile = [i32; 2];
const WIDTH: i32 = MAX_TARGETS.isqrt() as i32;

#[derive(Default)]
pub(super) struct Sites {
    tiles: BTreeMap<Tile, Tile>,
    origin: Cell,
    compete_for_tips: bool,
}

impl Sites {
    fn tile(&self, p: Cell) -> Tile {
        [
            (p[2] - self.origin[2]).div_euclid(WIDTH),
            (p[0] - self.origin[0]).div_euclid(WIDTH),
        ]
    }

    pub(super) fn new(origin: Cell, targets: &[Cell]) -> Self {
        let mut regions = Self { origin, ..Self::default() };
        // Group adjacent occupied tiles, also across a tile boundary. No
        // scanning between samples, and no assumptions about authored blocks.
        let mut left: BTreeSet<_> = targets.iter().map(|&p| regions.tile(p)).collect();
        if left.len() < 2 {
            return regions;
        }
        let mut stack = Vec::new();
        let mut components = 0;
        while let Some(first) = left.pop_first() {
            components += 1;
            stack.push(first);
            while let Some(tile @ [z, x]) = stack.pop() {
                regions.tiles.insert(tile, first);
                for [dx, dz] in NEIGHBOURS {
                    let next = [z + dz, x + dx];
                    if left.remove(&next) {
                        stack.push(next);
                    }
                }
            }
        }
        // The single physical pickup is shared even with enough growth tips
        // for every area. Keep scheduling of those tips independent.
        regions.compete_for_tips = components > FRONTS;
        if components == 1 {
            regions.tiles.clear();
        }
        regions
    }

    pub(super) fn contended(&self) -> bool {
        self.compete_for_tips
    }

    pub(super) fn area(&self, p: Cell) -> Tile {
        if self.tiles.is_empty() {
            return [0; 2];
        }
        let tile = self.tile(p);
        self.tiles.get(&tile).copied().unwrap_or(tile)
    }

    pub(super) fn order(&self, source: Cell, previous: Option<Cell>) -> (bool, Tile, bool, Cell) {
        let area = self.area(source);
        // The old source can already be empty. Its tile still provides the
        // ring cursor. last_source advances only on a genuine reservation.
        (
            previous.is_some_and(|p| area <= self.area(p)),
            area,
            previous.is_some_and(|p| key(source) <= key(p)),
            key(source),
        )
    }
}
