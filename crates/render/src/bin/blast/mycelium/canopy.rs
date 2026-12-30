//! CPU reuse of existing network mesh fragments. No new renderer assets.
//! Cache the exact dependency graph of the current draw, not the simulation
//! or the time of a save. Local pages share ownership for both draws and rays.
use super::*;
use bevy::mesh::VertexAttributeValues;
use ray_proxy::Plan;
use veins::PATCH;
#[path = "cells.rs"]
mod cells;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Mark {
    at: Cell,
    parent: u32,
    flags: u16,
}

#[derive(Default, Clone, Copy)]
struct Slot {
    mark: Mark,
    first: u32,
    count: u8,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct End {
    vertices: u32,
    indices: u32,
    pieces: u32,
}

impl End {
    fn at(skin: &Skin, plan: Option<&Plan>) -> Self {
        Self {
            vertices: skin.xyz.len() as u32,
            indices: skin.indices.len() as u32,
            pieces: plan.map_or(0, Plan::piece_count) as u32,
        }
    }

    fn rebased(self, from: Self, to: Self) -> Self {
        Self {
            vertices: self.vertices - from.vertices + to.vertices,
            indices: self.indices - from.indices + to.indices,
            pieces: self.pieces - from.pieces + to.pieces,
        }
    }
}

// No cached second Skin. Borrow all four arrays directly from the live
// asset. A missing or replaced layout falls back to the original emitter.
struct Source<'a> {
    xyz: &'a [[f32; 3]],
    normals: &'a [[f32; 3]],
    colors: &'a [[f32; 4]],
    section: &'a [[f32; 2]],
    indices: &'a [u32],
}

impl<'a> Source<'a> {
    fn read(mesh: &'a Mesh, end: End) -> Option<Self> {
        use VertexAttributeValues::*;
        let Float32x3(xyz) = mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()? else {
            return None;
        };
        let Float32x3(normals) = mesh.try_attribute(Mesh::ATTRIBUTE_NORMAL).ok()? else {
            return None;
        };
        let Float32x4(colors) = mesh.try_attribute(Mesh::ATTRIBUTE_COLOR).ok()? else {
            return None;
        };
        let Float32x2(section) = mesh.try_attribute(Mesh::ATTRIBUTE_UV_0).ok()? else {
            return None;
        };
        let Indices::U32(indices) = mesh.indices()? else {
            return None;
        };
        let size = end.vertices as usize;
        if xyz.len() != size
            || normals.len() != size
            || colors.len() != size
            || section.len() != size
            || indices.len() != end.indices as usize
        {
            return None;
        }
        Some(Self {
            xyz,
            normals,
            colors,
            section,
            indices,
        })
    }

    fn append(&self, out: &mut Skin, start: End, end: End) {
        let range = start.vertices as usize..end.vertices as usize;
        let offset = (out.xyz.len() as u32).wrapping_sub(start.vertices);
        out.xyz.extend_from_slice(&self.xyz[range.clone()]);
        out.normals.extend_from_slice(&self.normals[range.clone()]);
        out.colors.extend_from_slice(&self.colors[range.clone()]);
        out.section.extend_from_slice(&self.section[range]);
        let ix = &self.indices[start.indices as usize..end.indices as usize];
        if offset == 0 {
            out.indices.extend_from_slice(ix);
        } else {
            // Every bud, mantle and transverse strand owns all its
            // vertices. An earlier insertion or cut only moves its base.
            out.indices
                .extend(ix.iter().map(|v| v.wrapping_add(offset)));
        }
    }
}

#[derive(Default)]
struct Page {
    ids: Vec<u32>,
    next: Vec<u32>,
    end: Vec<End>,
    plan: Option<Plan>,
}

#[derive(Default)]
pub(super) struct Cache {
    slots: Vec<Slot>,
    links: Vec<u32>,
    next: Vec<u32>,
    changed: Vec<bool>,
    dirty: Vec<bool>,
    pages: Vec<Page>,
    cells: cells::Layout,
    scratch: Vec<End>,
    // Replay the same scene with the former, whole-page builder to
    // measure geometry work separately from simulation and rasterization.
    #[cfg(test)]
    pub(super) whole_pages: Option<Vec<Option<u64>>>,
}

impl Cache {
    pub(super) fn prepare(&mut self, view: &ColonyView) {
        let count = view.nodes.len();
        #[cfg(test)]
        if let Some(keys) = self.whole_pages.as_mut() {
            keys.resize(count.div_ceil(PATCH), None);
            return;
        }
        let old_count = self.slots.len();
        self.pages.resize_with(count.div_ceil(PATCH), Page::default);
        self.slots.resize(count, Slot::default());
        self.cells.begin(count);
        self.changed.clear();
        self.next.clear();
        for (i, n) in view.nodes.iter().enumerate() {
            let (mark, links) = if n.live {
                let flags = 0x80
                    | u16::from(n.scout) << 4
                    | u16::from(n.source) << 5
                    | u16::from(n.connected) << 6
                    | veins::tier(n.strength);
                (
                    Mark {
                        at: n.at,
                        parent: n.parent.unwrap_or(u32::MAX),
                        flags,
                    },
                    n.neighbours(),
                )
            } else {
                (Mark::default(), &[][..])
            };
            let old = self.slots[i];
            self.cells.observe(i, old.mark, mark);
            let first = old.first as usize;
            self.changed.push(
                i >= old_count
                    || mark != old.mark
                    || &self.links[first..first + old.count as usize] != links,
            );
            // Physical adjacency is limited to 8 offsets on 3 planes.
            debug_assert!(links.len() <= 24);
            self.slots[i] = Slot {
                mark,
                first: self.next.len() as u32,
                count: links.len() as u8,
            };
            self.next.extend_from_slice(links);
        }
        std::mem::swap(&mut self.next, &mut self.links);

        // Match the actual old allocation, not just its upper bound.
        // A block of dead IDs or degree-two ends owned by lower IDs
        // publishes no mesh at all. Probe only up to the first owner.
        let limit = view
            .nodes
            .chunks(PATCH)
            .enumerate()
            .filter(|(page, nodes)| {
                nodes.iter().enumerate().any(|(offset, n)| {
                    n.live
                        && (n.neighbours().len() != 2
                            || n.neighbours().iter().any(|&other| {
                                let other = other as usize;
                                other > *page * PATCH + offset
                                    && view.nodes.get(other).is_some_and(|end| end.live)
                            }))
                })
            })
            .count();
        self.cells.finish(&mut self.pages, limit);

        // An item's edge depends on both endpoints. Only a degree-two
        // endpoint can pull an additional sample into center() or joint().
        // Compare local changes first. Never propagate a propagated flag.
        self.dirty.clear();
        for (i, n) in view.nodes.iter().enumerate() {
            let dirty = self.changed[i]
                || (n.live
                    && n.neighbours().iter().any(|&j| {
                        let j = j as usize;
                        if self.changed.get(j).copied().unwrap_or(true) {
                            return true;
                        }
                        let links = view.nodes[j].neighbours();
                        links.len() == 2
                            && links
                                .iter()
                                .any(|&k| self.changed.get(k as usize).copied().unwrap_or(true))
                    }));
            self.dirty.push(dirty);
        }
    }

    pub(super) fn draw(
        &mut self,
        view: &ColonyView,
        page: usize,
        previous: Option<&Mesh>,
        rays: bool,
    ) -> Option<(Skin, Option<Plan>)> {
        #[cfg(test)]
        if let Some(keys) = self.whole_pages.as_mut() {
            let key = veins::signature(view, page);
            if keys[page].replace(key) == Some(key) {
                return None;
            }
            let mut plan = rays.then(Plan::default);
            let skin = veins::patch(view, page, plan.as_mut());
            return Some((skin, plan));
        }
        let state = &mut self.pages[page];
        let last = state.end.last().copied().unwrap_or_default();
        let compatible = state.plan.is_some() == rays;
        let same = state.ids == state.next;
        if compatible
            && same
            && !state.next.iter().any(|&i| self.dirty[i as usize])
            && (last.vertices == 0 || previous.is_some())
        {
            return None;
        }
        let source = previous
            .filter(|_| compatible)
            .and_then(|mesh| Source::read(mesh, last));
        let mut skin = Skin::default();
        // Reserve close to the prior size and leave a little room for
        // additions. On a cold start let the normal builder size the page.
        if source.is_some() {
            let vertices = last.vertices as usize + 128;
            skin.xyz.reserve_exact(vertices);
            skin.normals.reserve_exact(vertices);
            skin.colors.reserve_exact(vertices);
            skin.section.reserve_exact(vertices);
            skin.indices.reserve_exact(last.indices as usize + 512);
        }
        let mut plan = rays.then(Plan::default);
        let starts = |j: usize| {
            if j == 0 {
                End::default()
            } else {
                state.end[j - 1]
            }
        };
        let mut old = 0;
        let mut i = 0;
        self.scratch.clear();
        self.scratch.reserve(state.next.len());
        while i < state.next.len() {
            let id = state.next[i];
            while old < state.ids.len() && state.ids[old] < id {
                old += 1;
            }
            if let Some(src) = source
                .as_ref()
                .filter(|_| state.ids.get(old) == Some(&id) && !self.dirty[id as usize])
            {
                // Reuse contiguous owner runs from this very same mesh.
                // A moved owner on a different mesh is emitted afresh.
                let start = old;
                let from = starts(start);
                let to = End::at(&skin, plan.as_ref());
                while i < state.next.len()
                    && state.ids.get(old) == Some(&state.next[i])
                    && !self.dirty[state.next[i] as usize]
                {
                    old += 1;
                    i += 1;
                }
                let stop = starts(old);
                src.append(&mut skin, from, stop);
                if let (Some(plan), Some(prior)) = (plan.as_mut(), state.plan.as_ref()) {
                    plan.append_pieces(prior, from.pieces as usize..stop.pieces as usize);
                }
                if to == from {
                    self.scratch.extend_from_slice(&state.end[start..old]);
                } else {
                    self.scratch
                        .extend(state.end[start..old].iter().map(|e| e.rebased(from, to)));
                }
            } else {
                let id = id as usize;
                veins::emit(view, id..id + 1, &mut skin, plan.as_mut());
                self.scratch.push(End::at(&skin, plan.as_ref()));
                i += 1;
            }
        }
        std::mem::swap(&mut self.scratch, &mut state.end);
        if !same {
            state.ids.clone_from(&state.next);
        }
        state.plan.clone_from(&plan);
        Some((skin, plan))
    }

    #[cfg(test)]
    pub(super) fn reference(&self, view: &ColonyView, page: usize, plan: &mut Plan) -> Skin {
        if self.whole_pages.is_some() {
            return veins::patch(view, page, Some(plan));
        }
        let mut skin = Skin::default();
        for &id in &self.pages[page].next {
            let id = id as usize;
            veins::emit(view, id..id + 1, &mut skin, Some(plan));
        }
        skin
    }

    #[cfg(test)]
    pub(super) fn verify_owners(&self, view: &ColonyView) {
        if self.whole_pages.is_some() {
            return;
        }
        let mut owners = vec![false; view.nodes.len()];
        assert_eq!(self.pages.len(), view.nodes.len().div_ceil(PATCH));
        for page in &self.pages {
            assert_eq!(page.ids, page.next);
            assert!(page.ids.windows(2).all(|pair| pair[0] < pair[1]));
            for &id in &page.ids {
                assert!(!std::mem::replace(&mut owners[id as usize], true));
            }
        }
        assert!(owners
            .into_iter()
            .eq(view.nodes.iter().map(|node| node.live)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::mycelium::{Config, Network};

    fn line() -> Network {
        struct Terrace;
        impl voxel::Generator for Terrace {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                match (x, y, z) {
                    (116, 3, 12) => 17,
                    (_, 0..=3, _) => 2,
                    _ => 0,
                }
            }
        }
        let world = voxel::World::new(128, 32, 32, 128, Box::new(Terrace));
        let mut n = Network::new(
            [12, 4, 12],
            Config {
                max_nodes: 104,
                search_budget: 512,
                growth_budget: 128,
                packet_limit: 4,
                hops_per_tick: 1,
                reinforcement: 8,
                decay: 1,
            },
        )
        .unwrap();
        for _ in 0..32 {
            n.grow(&world, &[[116, 3, 12]]);
            if n.request().is_some() {
                break;
            }
        }
        assert_eq!(n.nodes().len(), 104);
        n
    }

    fn project(n: &Network) -> ColonyView {
        ColonyView {
            root: [12, 4, 12],
            nodes: n.nodes().to_vec(),
            cargo: vec![],
            delivered: 0,
            mined: 0,
            tick: 17,
            attacks: vec![],
            sources: vec![],
        }
    }

    #[derive(Default)]
    struct Draw {
        cache: Cache,
        pages: Vec<Option<(Mesh, Option<Plan>)>>,
    }

    impl Draw {
        fn check(&mut self, view: &ColonyView, rays: bool) -> usize {
            self.cache.prepare(view);
            self.pages
                .resize_with(view.nodes.len().div_ceil(PATCH), || None);
            let mut changed = 0;
            for (page, slot) in self.pages.iter_mut().enumerate() {
                let prior = slot.as_ref().map(|(mesh, _)| mesh);
                if let Some((skin, plan)) = self.cache.draw(view, page, prior, rays) {
                    *slot = (!skin.xyz.is_empty()).then(|| (skin.finish().0, plan));
                    changed += 1;
                }
                let mut expected = Plan::default();
                let fresh = self.cache.reference(view, page, &mut expected);
                assert_eq!(fresh.xyz.is_empty(), slot.is_none());
                if let Some((mesh, plan)) = slot.as_ref() {
                    let reference = fresh.finish().0;
                    probe::exact(mesh, &reference, false);
                    assert_eq!(plan.is_some(), rays);
                    if let Some(plan) = plan {
                        assert_eq!(plan.faces(), expected.faces());
                        probe::exact(
                            &plan.build(mesh).unwrap(),
                            &expected.build(&reference).unwrap(),
                            true,
                        );
                    }
                }
            }
            self.cache.verify_owners(view);
            changed
        }
    }

    #[test]
    fn mycelium_cache_checks_two_hops_but_not_cargo_or_front_animation() {
        let mut view = project(&line());
        let mut draw = Draw::default();
        assert_eq!(draw.check(&view, true), 2);
        view.tick += 1;
        view.nodes[30].front = !view.nodes[30].front;
        view.nodes[31].flow = !view.nodes[31].flow;
        assert_eq!(draw.check(&view, true), 0);
        // Pick the actual physical boundary, independent of grid origin.
        // The first page owns the segment ending at j. Its position
        // and normal depend on a node two slots away in the next page.
        let x = &draw.cache.pages[0].ids;
        let j = (1..view.nodes.len() - 1)
            .find(|&i| x.contains(&((i - 1) as u32)) != x.contains(&(i as u32)))
            .unwrap();
        assert_eq!(view.nodes[j].neighbours().len(), 2);
        view.nodes[j + 1].at[2] += 1;
        assert_eq!(draw.check(&view, true), 2);
        view.nodes[j + 1].strength = u16::MAX;
        assert_eq!(draw.check(&view, true), 2);
        view.nodes[j + 1].strength -= 1;
        assert_eq!(draw.check(&view, true), 0);
        view.nodes[19].source = true;
        draw.check(&view, true);
        view.nodes[20].parent = None;
        assert_eq!(draw.check(&view, true), 1);
        view.nodes[32].connected = false;
        view.nodes[32].scout = true;
        assert_eq!(draw.check(&view, true), 1);
        assert_eq!(draw.check(&view, false), 2);
        assert_eq!(draw.check(&view, false), 0);
        assert_eq!(draw.check(&view, true), 2);
    }

    #[test]
    fn mycelium_cache_rebases_unmodified_runs_across_cuts_rollback_and_lost_assets() {
        let mut n = line();
        let full = project(&n);
        let mut draw = Draw::default();
        for rays in [false, true] {
            draw.check(&full, rays);
            draw.pages[0] = None;
            assert_eq!(draw.check(&full, rays), 1);
            let intact = n.clone();
            let mut partial = full.clone();
            for i in [6, 42, PATCH - 1, PATCH + 3] {
                assert!(n.cut(full.nodes[i].at));
                partial = project(&n);
                draw.check(&partial, rays);
            }
            draw.check(&full, rays);
            draw.check(&partial, rays);
            partial.nodes.truncate(PATCH);
            draw.check(&partial, rays);
            partial.nodes.truncate(0);
            draw.check(&partial, rays);
            assert_eq!(draw.check(&full, rays), 2);
            n = intact;
        }
    }

    #[test]
    fn mycelium_cache_local_groups_survive_recycling_without_extra_pages() {
        let mut view = project(&line());
        let mut draw = Draw::default();
        draw.check(&view, true);
        let partition = |draw: &Draw| {
            let mut ids: Vec<_> = draw.cache.pages.iter().map(|p| p.ids.clone()).collect();
            ids.sort();
            ids
        };
        let first = partition(&draw);
        // Switch owner positions across the split while keeping the very
        // same IDs. Even spanning edges are emitted exactly once.
        let a = first[0][9] as usize;
        let b = first[1][9] as usize;
        let old = view.nodes[a].at;
        view.nodes[a].at = view.nodes[b].at;
        view.nodes[b].at = old;
        assert_eq!(draw.check(&view, true), 2);
        assert_ne!(partition(&draw), first);
        assert_eq!(draw.check(&view, true), 0);
        let mut cold = Draw::default();
        cold.check(&view, true);
        assert_eq!(partition(&cold), partition(&draw));
        // Retire everything and restore without allocating map-sized storage.
        let restored = view.clone();
        for node in &mut view.nodes {
            node.live = false;
        }
        draw.check(&view, true);
        assert!(draw.pages.iter().all(Option::is_none));
        draw.check(&restored, true);
        assert_eq!(partition(&cold), partition(&draw));
    }
}
