//! Explicit, CPU-only observation of a recorded scene. No window, renderer,
//! shader compilation, texture, adapter, GPU, write or benchmark threshold.
use super::*;
use bevy::mesh::VertexAttributeValues;
use std::{env, fs, time::Instant};

pub(super) fn exact(actual: &Mesh, reference: &Mesh, proxy: bool) {
    use VertexAttributeValues::*;
    for key in [
        Mesh::ATTRIBUTE_POSITION,
        Mesh::ATTRIBUTE_COLOR,
        Mesh::ATTRIBUTE_NORMAL,
        Mesh::ATTRIBUTE_UV_0,
    ] {
        if proxy && (key.id == Mesh::ATTRIBUTE_NORMAL.id || key.id == Mesh::ATTRIBUTE_UV_0.id) {
            continue;
        }
        let a = actual.try_attribute(key).unwrap();
        let b = reference.try_attribute(key).unwrap();
        macro_rules! same {
            ($x:expr, $y:expr) => {
                assert!(
                    $x.iter()
                        .flatten()
                        .map(|v| v.to_bits())
                        .eq($y.iter().flatten().map(|v| v.to_bits())),
                    "mesh attribute differs"
                )
            };
        }
        match (a, b) {
            (Float32x2(x), Float32x2(y)) => same!(x, y),
            (Float32x3(x), Float32x3(y)) => same!(x, y),
            (Float32x4(x), Float32x4(y)) => same!(x, y),
            _ => panic!("unexpected colony mesh attribute"),
        }
    }
    assert!(actual
        .indices()
        .unwrap()
        .iter()
        .eq(reference.indices().unwrap().iter()));
}

// Exercise the full fresh builder and both published representations.
// Even unchanged pages are checked. In particular a dirty joint can sit
// in a different page from its source and the endpoint two hops away.
fn verify(view: &ColonyView, colony: &Colony, ecs: &bevy::prelude::World, meshes: &Assets<Mesh>) {
    assert_eq!(
        colony.patches.len(),
        view.nodes.len().div_ceil(veins::PATCH)
    );
    colony.canopy.verify_owners(view);
    // An independent ID-ordered rebuild also checks that a different
    // spatial split did not hide or duplicate an owner or add a draw.
    let mut old = [0usize; 4];
    let mut local = [0usize; 4];
    for page in 0..colony.patches.len() {
        let mut plan = ray_proxy::Plan::default();
        let skin = veins::patch(view, page, Some(&mut plan));
        old[0] += usize::from(!skin.xyz.is_empty());
        old[1] += skin.xyz.len();
        old[2] += skin.indices.len();
        old[3] += plan.faces();
    }
    for (page, batch) in colony.patches.iter().enumerate() {
        let mut expected = ray_proxy::Plan::default();
        let skin = colony.canopy.reference(view, page, &mut expected);
        assert_eq!(skin.xyz.is_empty(), batch.live.is_none(), "page {page}");
        if let Some((entity, handle)) = &batch.live {
            local[0] += 1;
            local[1] += skin.xyz.len();
            local[2] += skin.indices.len();
            local[3] += expected.faces();
            let (fresh, bounds) = skin.finish();
            let actual = meshes.get(handle).unwrap();
            exact(actual, &fresh, false);
            let live_bounds = ecs.get::<Aabb>(*entity).unwrap();
            assert_eq!(live_bounds.center, bounds.center);
            assert_eq!(live_bounds.half_extents, bounds.half_extents);
            let plan = ecs.get::<ray_proxy::Plan>(*entity);
            assert_eq!(plan.is_some(), colony.plan_rays);
            if let Some(plan) = plan {
                assert_eq!(plan.faces(), expected.faces());
                exact(
                    &plan.build(actual).unwrap(),
                    &expected.build(&fresh).unwrap(),
                    true,
                );
            }
        }
    }
    assert!(local[0] <= old[0], "extra network asset");
    assert_eq!(local[1..], old[1..], "missing or duplicated geometry");
}

#[test]
#[ignore = "requires MYCELIUM_SAMPLE pointing at a native save"]
fn mycelium_probe_existing_snapshot_cpu() {
    let bytes = fs::read(env::var_os("MYCELIUM_SAMPLE").expect("set MYCELIUM_SAMPLE")).unwrap();
    let mut sim = BlastRange::restore_serial(config(false, false), &bytes).unwrap();
    let mut ecs = bevy::prelude::World::new();
    let mut meshes = Assets::<Mesh>::default();
    let mut materials = Assets::<Living>::default();
    let mut colony = Colony::new(0, sim.colony_view().unwrap().root, &mut materials);
    colony.plan_rays = env::var("MYCELIUM_RAYS").is_ok_and(|s| s == "1");
    let whole = env::var("MYCELIUM_WHOLE").is_ok_and(|s| s == "1");
    if whole {
        colony.canopy.whole_pages = Some(Vec::new());
    }
    let check = env::var("MYCELIUM_VERIFY").is_ok_and(|s| s == "1");
    let steps = env::var("MYCELIUM_STEPS").map_or(12, |v| v.parse::<usize>().unwrap());
    assert!((1..=240).contains(&steps));
    let mut samples = Vec::new();
    let mut counts = [0usize; 5];
    let mut bounds = Vec::new();
    let mut near = 0usize;
    let mut changed_faces = 0usize;
    let mut near_faces = 0usize;
    let mut project_us = Vec::new();
    let project = env::var("MYCELIUM_PROJECT").is_ok_and(|s| s == "1");
    let mut tick = 0;
    for frame in 0..=steps {
        if frame != 0 {
            sim.step();
        }
        let view = sim.colony_view().unwrap();
        if frame != 0 {
            assert_eq!(tick + 1, view.tick);
        }
        tick = view.tick;
        let old: Vec<_> = colony.patches.iter().map(|b| b.key).collect();
        let start = Instant::now();
        colony.snapshot(view, &sim.world, &sim.water, &mut ecs.commands(), &mut meshes);
        ecs.flush();
        let elapsed = start.elapsed().as_micros();
        if check {
            verify(view, &colony, &ecs, &meshes);
        }
        if frame == 0 {
            eprintln!(
                "mycelium cold tick={tick} slots={} pages={} rays={} snapshot_us={elapsed}",
                view.nodes.len(),
                colony.patches.len(),
                colony.plan_rays
            );
            continue;
        }
        samples.push(elapsed);
        let mut projection = std::time::Duration::ZERO;
        let root = veins::pos(view.root);
        for (page, batch) in colony.patches.iter().enumerate() {
            let Some((entity, handle)) = &batch.live else {
                continue;
            };
            counts[0] += 1;
            let mesh = meshes.get(handle).unwrap();
            counts[1] += mesh.count_vertices();
            let aabb = ecs.get::<Aabb>(*entity).unwrap();
            let radius = aabb.half_extents.length();
            let local = Vec3::from(aabb.center).distance(root) - radius <= 120.;
            near += usize::from(local);
            bounds.push(2. * radius);
            let changed = old.get(page) != Some(&batch.key);
            if changed {
                counts[2] += 1;
                counts[3] += mesh.count_vertices();
            }
            if let Some(plan) = ecs.get::<ray_proxy::Plan>(*entity) {
                counts[4] += plan.faces();
                if changed {
                    changed_faces += plan.faces();
                    if local {
                        near_faces += plan.faces();
                    }
                    // Bounds above are a locality diagnostic, never culling.
                    // Charge all changed plans, including ones a real camera
                    // could reject. Do not change the timed snapshot.
                    if project {
                        let start = Instant::now();
                        drop(std::hint::black_box(plan.build(mesh).unwrap()));
                        projection += start.elapsed();
                    }
                }
            }
        }
        project_us.push(projection.as_micros());
    }
    samples.sort_unstable();
    project_us.sort_unstable();
    bounds.sort_unstable_by(f32::total_cmp);
    let diagonal = bounds.get(bounds.len() / 2).copied().unwrap_or_default();
    eprintln!("mycelium locality diameter_p50_dm={diagonal:.2} root12_pages={} changed_faces={} root12_changed_faces={} project={project} projection_us_p50={} p95={}",
        near / steps, changed_faces / steps, near_faces / steps, project_us[(steps-1)/2], project_us[(steps*95).div_ceil(100)-1]);
    let [pages, vertices, changed, rewritten, faces] = counts.map(|v| v / steps);
    eprintln!("mycelium whole={whole} steps={steps} verify={check} through={tick} avg_pages={pages} touched={changed} vertices={vertices} republished={rewritten} planned_faces={faces} snapshot_us_p50={} p95={}",
        samples[(steps - 1)/2], samples[(steps*95).div_ceil(100)-1]);
    colony.clear(&mut ecs.commands(), &mut meshes, &mut materials);
    ecs.flush();
    assert!(meshes.is_empty() && materials.is_empty());
}
