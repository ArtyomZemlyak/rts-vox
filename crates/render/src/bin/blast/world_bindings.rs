//! Bind the post-menu layout to the published toroidal window, never to unit indices.
use super::*;
use render::world_props::{
    damage::{Bounds, CAP, DIRECTORY, Mask},
    instances::{pine_lod, wind},
    pack,
};
use std::collections::BTreeMap;

#[derive(Resource)]
pub(super) struct Recipes {
    maps: Vec<pack::Kit>,
    shapes: Vec<u8>,
}

impl Recipes {
    pub fn load(path: Option<std::path::PathBuf>, sim: &BlastRange) -> Self {
        if let Some(path) = path {
            let folder = path.parent().expect("world kit directory");
            let manifest: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path.as_path()).expect("world-kit manifest"))
                    .expect("world-kit JSON");
            assert_eq!(manifest["schema"], "world-kit/1");
            assert_eq!(manifest["world_mm"], 100);
            assert_eq!(manifest["vertex_stride"], 28);
            let verified = |name: &str| {
                let bytes = std::fs::read(folder.join(name)).expect("missing world-kit part");
                let digest = laboratory::replay_digest::sha256(&bytes);
                let hex = digest
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>();
                assert_eq!(manifest["sha256"][name], hex, "world-kit checksum {name}");
                bytes
            };
            let kit: pack::Kit =
                serde_json::from_slice(&verified("owners.bin")).expect("world-kit owners");
            let shapes = verified("mesh.bin");
            let lib = pack::decode(&shapes).expect("invalid world-kit mesh");
            assert!(matches_map(
                &kit,
                sim.layout.as_ref().expect("world-kit needs a scene")
            ));
            assert!(
                kit.kinds
                    .iter()
                    .all(|k| k.is_empty() || lib.contains_key(k))
            );
            assert!(
                [
                    "pine", "pine_mid", "pine_far", "grass", "boulder", "shrub", "frame"
                ]
                .iter()
                .all(|n| lib.contains_key(*n))
            );
            return Self {
                maps: vec![kit],
                shapes,
            };
        }
        Self {
            maps: pack::MAPS
                .iter()
                .map(|b| serde_json::from_slice(b).unwrap())
                .collect(),
            shapes: pack::SHAPES.to_vec(),
        }
    }
}
pub(super) fn witness(transform: &mut Transform, projection: &mut Projection, aspect: f32) -> bool {
    static CAMERA: std::sync::OnceLock<Option<[f32; 7]>> = std::sync::OnceLock::new();
    let Some(c) = CAMERA.get_or_init(|| {
        let text = std::env::var("RTS_VOX_WORLD_CAMERA").ok()?;
        let values: [f32; 7] = text
            .split(',')
            .map(str::parse)
            .collect::<Result<Vec<_>, _>>()
            .ok()?
            .try_into()
            .ok()?;
        let dir = Vec3::from_slice(&values) - Vec3::from_slice(&values[3..]);
        (values.iter().all(|n| n.is_finite())
            && dir.cross(Vec3::Y).length() > 0.01
            && values[6] >= 0.0)
            .then_some(values)
    }) else {
        return false;
    };
    *transform = Transform::from_translation(Vec3::from_slice(c))
        .looking_at(Vec3::from_slice(&c[3..]), Vec3::Y);
    *projection = if c[6] == 0. {
        Projection::Perspective(PerspectiveProjection {
            fov: 75_f32.to_radians(),
            aspect_ratio: aspect,
            near: 0.15,
            far: 20000.,
            ..default()
        })
    } else {
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                viewport_height: c[6],
            },
            far: 20000.,
            ..OrthographicProjection::default_3d()
        })
    };
    true
}

fn matches_map(kit: &pack::Kit, map: &RangeLayout) -> bool {
    let Some(dy) = map.ground_level.checked_sub(kit.ground) else {
        return false;
    };
    kit.schema == "world-kit/1"
        && !kit.blocks.is_empty()
        && kit.blocks.len() == kit.kinds.len()
        && map.blocks.len() >= kit.blocks.len()
        && kit
            .blocks
            .iter()
            .zip(&map.blocks)
            .zip(&kit.kinds)
            .all(|((a, b), k)| {
                let [x, y, z, u, v, w, m] = *a;
                y.checked_add(dy) == Some(b.min[1])
                    && [b.min[0], b.min[2]] == [x, z]
                    && v.checked_add(dy) == Some(b.max[1])
                    && [b.max[0], b.max[2]] == [u, w]
                    && i32::from(b.material) == m
                    && (k.is_empty() || (2..=5).contains(&m))
            })
}

#[derive(Clone)]
struct Instance {
    kind: String,
    pose: Transform,
}
type AssetsByName = BTreeMap<String, (Handle<Mesh>, Handle<StandardMaterial>)>;
#[derive(Resource, Default)]
pub(super) struct Batch {
    library: AssetsByName,
    generation: Option<u64>,
    window: TerrainWindow,
    entities: Vec<Entity>,
}
#[derive(Component)]
pub(super) struct Plant {
    rest: Quat,
    lod: usize,
    pine: bool,
    rigid: bool,
}

fn bounds(b: &modding::range::RangeBlock) -> Bounds {
    Bounds {
        lo: b.min,
        hi: b.max,
    }
}

fn architecture(map: &RangeLayout, kit: &pack::Kit, mask: &mut Mask, out: &mut Vec<Instance>) {
    let w = mask.window;
    let clip = Bounds {
        lo: w.origin,
        hi: [0, 1, 2].map(|i| w.span(i).end),
    };
    for (i, k) in kit.kinds.iter().enumerate() {
        let block = &map.blocks[i];
        if k.is_empty() || k == "pine" {
            continue;
        }
        let Some(b) = bounds(block).intersection(clip) else {
            continue;
        };
        let mut pieces = vec![b];
        for later in &map.blocks[i + 1..] {
            if later.material == modding::water::MATERIAL || b.intersection(bounds(later)).is_none()
            {
                continue;
            }
            let mut next = Vec::new();
            for p in pieces {
                p.subtract(bounds(later), &mut next);
            }
            pieces = next;
        }
        for p in pieces {
            let size = [0, 1, 2].map(|a| p.hi[a] - p.lo[a]);
            // Repeated bays, with finer ownership where a shell has breached one.
            let step = if k == "deck" { 100 } else { 72 };
            let count = size.map(|n| (n + step - 1) / step);
            for z in 0..count[2] {
                for y in 0..count[1] {
                    for x in 0..count[0] {
                        let edge = |d| {
                            [0, 1, 2].map(|a| p.lo[a] + size[a] * ([x, y, z][a] + d) / count[a])
                        };
                        segment(
                            mask,
                            Bounds {
                                lo: edge(0),
                                hi: edge(1),
                            },
                            block.material.into(),
                            k,
                            out,
                            0,
                        );
                    }
                }
            }
        }
    }
}

fn segment(mask: &mut Mask, b: Bounds, mat: u32, k: &str, out: &mut Vec<Instance>, depth: u32) {
    if out.len() >= 4096 || mask.bits.len() > CAP {
        return;
    }
    let extent = [0, 1, 2].map(|i| b.hi[i] - b.lo[i]);
    if !mask.intact(b, mat) {
        // Only intact pieces publish a shell. The missing piece, soot, crater
        // and any detached matter remain the existing DDA/fragment pipeline.
        let axis = (0..3).max_by_key(|&i| extent[i]).unwrap();
        if depth < 4 && extent[axis] > 16 && !matches!(k, "wall" | "masonry" | "hangar") {
            let mut a = b;
            let mut c = b;
            a.hi[axis] = b.lo[axis] + extent[axis] / 2;
            c.lo[axis] = a.hi[axis];
            for part in [a, c] {
                segment(mask, part, mat, k, out, depth + 1);
            }
        }
        return;
    }
    let mut at = Vec3::from(b.lo.map(|v| v as f32));
    let mut scale = Vec3::from(extent.map(|v| v as f32));
    let side = scale.z > scale.x && !matches!(k, "deck" | "roof" | "zinc");
    let rotation = if side {
        at.z += scale.z;
        scale = scale.zyx();
        Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
    } else {
        Quat::IDENTITY
    };
    let name = if matches!(k, "wall" | "hangar" | "masonry") && (scale.y < 18. || scale.x < 15.) {
        "frame"
    } else {
        k
    };
    mask.cover(b);
    out.push(Instance {
        kind: name.into(),
        pose: Transform {
            translation: at,
            rotation,
            scale,
        },
    });
}

fn plant(out: &mut Vec<Instance>, kind: &str, at: Vec3, width: f32, height: f32, seed: u32) {
    out.push(Instance {
        kind: kind.into(),
        pose: Transform::from_translation(at)
            .with_rotation(Quat::from_rotation_y((seed & 1023) as f32 * 0.00614))
            .with_scale(Vec3::new(width, height, width)),
    });
}

fn planted(map: &RangeLayout, kit: &pack::Kit, mask: &mut Mask, out: &mut Vec<Instance>) {
    for (i, k) in kit.kinds.iter().enumerate() {
        if k != "pine"
            || map.blocks[i].material != 5
            || kit
                .kinds
                .get(i + 1..i + 4)
                .is_none_or(|ks| ks.iter().any(|k| k != "pine"))
        {
            continue;
        }
        let group = &map.blocks[i..i + 4];
        let [x, y, z] = group[0].min;
        let origin = [(x + group[0].max[0]) / 2, y, (z + group[0].max[2]) / 2];
        let crown = &group[1];
        let height = group[3].max[1] - y;
        if !group
            .iter()
            .all(|b| mask.window.holds(b.min) && mask.window.holds(b.max.map(|v| v - 1)))
            || !mask.window.holds(crown.min)
            || !mask
                .window
                .holds([crown.max[0] - 1, y + height - 1, crown.max[2] - 1])
            || mask.cell(origin) != 5
            || mask.cell([origin[0], y - 1, origin[2]]) == 0
        {
            continue;
        }
        let mut root = bounds(&group[0]);
        root.hi[1] = crown.min[1];
        if !mask.intact(root, 5) || !group[1..].iter().all(|b| mask.intact(bounds(b), 4)) {
            continue;
        }
        mask.cover(root);
        for b in &group[1..] {
            mask.cover(bounds(b));
        }
        plant(
            out,
            "pine",
            Vec3::from(origin.map(|v| v as f32)),
            (crown.max[0] - crown.min[0]) as f32,
            height as f32,
            i as u32,
        );
    }
}

fn forest(
    mask: &mut Mask,
    tops: &[u16],
    zones: &[modding::range::RangeZone],
    out: &mut Vec<Instance>,
) {
    let w = mask.window;
    for cz in w.origin[2] / 28..=(w.span(2).end - 1) / 28 {
        for cx in w.origin[0] / 28..=(w.span(0).end - 1) / 28 {
            let seed = (cx as u32).wrapping_mul(73856093) ^ (cz as u32).wrapping_mul(19349663);
            let x = cx * 28 + 8 + (seed % 11) as i32;
            let z = cz * 28 + 8 + ((seed >> 7) % 11) as i32;
            let h = 19 + ((seed >> 13) % 18) as i32;
            let surface = |u: i32, v: i32| {
                tops[(u as u32 % w.dims[0] + w.dims[0] * (v as u32 % w.dims[2])) as usize] as i32
            };
            let pad = |u, v| zones.iter().any(|zone| zone.contains([u, v], 0));
            let (mut ax, mut az, mut top) = (x, z, surface(x, z));
            let clipped = pad(x, z);
            if clipped {
                // A prepared zone overwrites whole columns, including a tree's
                // centre. Only the original boundary allows an off-centre root.
                let Some((u, v, tip)) =
                    [(-1, 0), (1, 0), (0, -1), (0, 1)]
                        .into_iter()
                        .find_map(|(dx, dz)| {
                            let (u, v) = (x + dx, z + dz);
                            if pad(u, v) {
                                return None;
                            }
                            let high = surface(u, v);
                            (high - 5..high)
                                .rev()
                                .find(|&y| mask.cell([u, y, v]) == 5)
                                .map(|y| (u, v, y + 5))
                        })
                else {
                    continue;
                };
                (ax, az, top) = (u, v, tip);
            } else if mask.cell([x, top - 1, z]) != 4 {
                continue;
            }
            let base = top - h;
            if !w.holds([x - 8, base - 1, z - 8]) || !w.holds([x + 8, top - 1, z + 8]) {
                continue;
            }
            let mut root = base;
            while root < base + 5 && matches!(mask.cell([ax, root, az]), 1 | 6 | 7) {
                root += 1;
            }
            if !matches!(mask.cell([ax, root - 1, az]), 1 | 6 | 7)
                || !(root..top - 4).all(|y| mask.cell([ax, y, az]) == 5)
            {
                continue;
            }
            let mut rows = Vec::new();
            let mut leaves = 0;
            let mut expected = 0;
            for dy in 0..h {
                let radius = if dy > 5 {
                    ((h - dy) / 3 + (dy % 5) / 2).clamp(1, 9)
                } else {
                    0
                };
                for dz in -radius.max(1)..=radius.max(1) {
                    let mut start = None;
                    for dx in -radius.max(1)..=radius.max(1) + 1 {
                        let trunk = dx.abs() <= 1 && dz.abs() <= 1 && dy < h - 4;
                        let leaf = !trunk && dx * dx + dz * dz < radius * radius;
                        let mat = mask.cell([x + dx, base + dy, z + dz]);
                        let owned = (trunk && mat == 5) || (leaf && mat == 4);
                        expected += i32::from(leaf);
                        leaves += i32::from(leaf && owned);
                        if owned {
                            start.get_or_insert(x + dx);
                        } else if let Some(first) = start.take() {
                            rows.push(([first, base + dy, z + dz], x + dx));
                        }
                    }
                }
            }
            if leaves * (if clipped { 4 } else { 2 }) < expected {
                continue;
            }
            for (p, end) in rows {
                mask.mark_row(p, end);
            }
            plant(
                out,
                "pine",
                Vec3::new(ax as f32 + 0.5, root as f32, az as f32 + 0.5),
                (h as f32 * 0.61).min(18.) * (leaves as f32 / expected as f32).sqrt(),
                (top - root) as f32,
                seed,
            );
        }
    }
}

fn road(map: &RangeLayout, x: i32, z: i32) -> bool {
    let point = Vec2::new(x as f32, z as f32);
    map.roads.iter().any(|r| {
        r.points.windows(2).any(|s| {
            let [a, b] = [0, 1].map(|i| Vec2::from(s[i].map(|v| v as f32)));
            let v = b - a;
            let t = ((point - a).dot(v) / v.length_squared().max(1.0)).clamp(0.0, 1.0);
            point.distance_squared(a + t * v) < (0.5 * r.width as f32 + 6.).powi(2)
        })
    })
}

fn ground(map: &RangeLayout, mask: &Mask, tops: &[u16], out: &mut Vec<Instance>) {
    let w = mask.window;
    let height = |x: i32, z: i32| {
        tops[(x as u32 % w.dims[0] + w.dims[0] * (z as u32 % w.dims[2])) as usize] as i32
    };
    for j in w.origin[2] / 16..w.span(2).end / 16 {
        for i in w.origin[0] / 16..w.span(0).end / 16 {
            let seed = (i as u32).wrapping_mul(0x9e3779b9) ^ (j as u32).wrapping_mul(0x85ebca6b);
            let (x, z) = (
                i * 16 + 3 + (seed & 7) as i32,
                j * 16 + 3 + ((seed >> 7) & 7) as i32,
            );
            let y = height(x, z);
            if !w.holds([x - 2, y - 2, z - 2])
                || !w.holds([x + 2, y + 2, z + 2])
                || mask.cell([x, y, z]) != 0
            {
                continue;
            }
            let slope = (height(x - 2, z) - height(x + 2, z))
                .abs()
                .max((height(x, z - 2) - height(x, z + 2)).abs());
            let mat = mask.cell([x, y - 1, z]);
            // Talus belongs to the lower shelf, even when the peak extends
            // above the detail window. Anchor only on the current solid cell.
            let shelf = matches!(mat, 1 | 6 | 7)
                && slope <= 8
                && [(16, 0), (-16, 0), (0, 16), (0, -16)]
                    .iter()
                    .any(|&(dx, dz)| {
                        let p = [x + dx, y + 10, z + dz];
                        w.holds(p) && mask.cell(p) == 6
                    });
            let (kind, width, h) = match mat {
                _ if shelf && seed % 3 != 0 => ("boulder", 15., 9.),
                6 if (slope > 0 || y > map.ground_level + 3) && slope <= 8 && seed % 4 == 0 => {
                    ("boulder", 7., 4.)
                }
                7 if slope <= 2 && seed % 17 == 0 => ("shrub", 6., 4.),
                7 if slope <= 2 && seed % 3 == 0 => ("grass", 4., 2.8),
                _ => continue,
            };
            if road(map, x, z)
                || (x >= map.clear_min[0]
                    && z >= map.clear_min[1]
                    && x < map.clear_max[0]
                    && z < map.clear_max[1])
            {
                continue;
            }
            let size = 0.76 + ((seed >> 13) & 15) as f32 * 0.037;
            plant(
                out,
                kind,
                Vec3::new(x as f32 + 0.5, y as f32 - 0.18, z as f32 + 0.5),
                width * size,
                h * size,
                seed,
            );
        }
    }
}

fn enabled(gas: &GasInput, map: &RangeLayout, kit: Option<&pack::Kit>) -> bool {
    gas.terrain_valid
        && gas.params.world_quality.x > 0.5
        && gas.window.dims.iter().all(|n| *n > 0 && n % 8 == 0)
        && (kit.is_some() || map.forest_regions.as_ref().is_some_and(|r| !r.is_empty()))
}

pub(super) fn publish(
    mut commands: Commands,
    scene: Res<Scene>,
    recipes: Res<Recipes>,
    mut gas: ResMut<GasInput>,
    mut batch: ResMut<Batch>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let source = scene.sim.layout.as_ref().and_then(|map| {
        let kit = recipes.maps.iter().find(|k| matches_map(k, map));
        enabled(&gas, map, kit).then_some((map, kit))
    });
    let generation = source.map(|_| scene.generation);
    if generation == batch.generation
        && (generation.is_none() || (gas.window == batch.window && !gas.prop_dirty))
    {
        return;
    }
    batch.generation = generation;
    batch.window = gas.window;
    gas.prop_dirty = false;
    for entity in batch.entities.drain(..) {
        commands.entity(entity).despawn();
    }
    gas.prop_mask = default();
    gas.prop_revision = gas.prop_revision.wrapping_add(1);
    let Some((map, kit)) = source else {
        return;
    };
    if batch.library.is_empty() {
        let Some(lib) = pack::decode(&recipes.shapes) else {
            return;
        };
        for (k, (mesh, material)) in lib {
            batch
                .library
                .insert(k, (meshes.add(mesh), materials.add(material)));
        }
    }
    let mut mask = Mask {
        window: gas.window,
        words: &gas.terrain_words,
        bits: vec![0; DIRECTORY],
    };
    let mut instances = Vec::new();
    if let Some(kit) = kit {
        architecture(map, kit, &mut mask, &mut instances);
        planted(map, kit, &mut mask, &mut instances);
    }
    if map.forest_regions.as_ref().is_none_or(|r| !r.is_empty()) {
        forest(
            &mut mask,
            &gas.terrain_column_top,
            &map.zones,
            &mut instances,
        );
        ground(map, &mask, &gas.terrain_column_top, &mut instances);
    }
    if mask.bits.len() > CAP
        || instances
            .iter()
            .any(|i| !batch.library.contains_key(&i.kind))
    {
        return;
    }
    if scene.out.is_some() && scene.captured == 0 {
        let mut totals = BTreeMap::new();
        for i in &instances {
            *totals.entry(&i.kind).or_insert(0) += 1;
        }
        println!(
            "WORLD_KIT origin={:?} masks={} instances={totals:?}",
            gas.window.origin,
            (mask.bits.len() - DIRECTORY) / 16
        );
    }
    if mask.bits.len() > DIRECTORY {
        gas.prop_mask = Arc::new(mask.bits);
    }
    for i in instances {
        let (mesh, mat) = batch.library[&i.kind].clone();
        let mut entity = commands.spawn((Mesh3d(mesh), MeshMaterial3d(mat), i.pose));
        if matches!(i.kind.as_str(), "pine" | "grass" | "shrub" | "boulder") {
            entity.insert(Plant {
                rest: i.pose.rotation,
                lod: 0,
                pine: i.kind == "pine",
                rigid: i.kind == "boulder",
            });
        }
        batch.entities.push(entity.id());
    }
}

pub(super) fn animate(
    gas: Res<GasInput>,
    cameras: Query<(&Transform, &Projection), With<GasCamera>>,
    mut plants: Query<
        (&mut Plant, &mut Transform, &mut Mesh3d, &mut Visibility),
        Without<GasCamera>,
    >,
    batch: Res<Batch>,
) {
    let Ok((camera, projection)) = cameras.single() else {
        return;
    };
    if plants.is_empty() {
        return;
    }
    let lods = ["pine", "pine_mid", "pine_far"];
    let mut budget = 800_000usize;
    for (mut plant, mut pose, mut mesh, mut visibility) in &mut plants {
        let dist = pose.translation.distance(camera.translation);
        let pixels = match projection {
            Projection::Perspective(p) => 1080.0 / (2.0 * dist.max(1.) * (p.fov * 0.5).tan()),
            Projection::Orthographic(p) => 1080.0 / p.area.height().max(1.0),
            _ => 1.0,
        } * pose.scale.x;
        if plant.pine {
            let mut lod = pine_lod(pixels, plant.lod);
            if budget < 1500 {
                lod = 2;
            }
            budget = budget.saturating_sub([1040, 135, 23][lod]);
            if plant.lod != lod {
                mesh.0 = batch.library[lods[lod]].0.clone();
                plant.lod = lod;
            }
        } else {
            let vis = if pixels < 3.0 {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };
            if *visibility != vis {
                *visibility = vis;
            }
            if vis == Visibility::Hidden || plant.rigid {
                continue;
            }
        }
        let rotation =
            wind(pose.translation, gas.params.world_quality.y, pose.scale.y) * plant.rest;
        if pose.rotation != rotation {
            pose.rotation = rotation;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn world_bindings_tree_root_burn_and_empty_region() {
        let w = TerrainWindow {
            origin: [0; 3],
            dims: [32, 48, 32],
        };
        let mut words = vec![0; w.words()];
        let mut tops = vec![0; 32 * 32];
        let (x, z, base, h) = (8, 8, 4, 19);
        tops[x + 32 * z] = (base + h) as u16;
        let mut put = |p, m| {
            let i = w.index(p).unwrap();
            words[i / 8] |= m << ((i & 7) * 4);
        };
        put([8, 3, 8], 7u32);
        for dy in 0..h {
            let radius = ((h - dy) / 3 + dy % 5 / 2).clamp(1, 9);
            for dz in -8i32..=8 {
                for dx in -8i32..=8 {
                    let m = if dx.abs() <= 1 && dz.abs() <= 1 && dy < h - 4 {
                        5
                    } else if dy > 5 && dx * dx + dz * dz < radius * radius {
                        4
                    } else {
                        0
                    };
                    put([8 + dx, base + dy, 8 + dz], m);
                }
            }
        }
        let count = |words: &[u32]| {
            let mut mask = Mask {
                window: w,
                words,
                bits: vec![0; DIRECTORY],
            };
            let mut out = vec![];
            forest(&mut mask, &tops, &[], &mut out);
            assert_eq!(mask.bits.len() > DIRECTORY, !out.is_empty());
            out.len()
        };
        assert_eq!(count(&words), 1);
        for y in [base - 1, base, base + 4, base + h - 1] {
            let mut edited = words.clone();
            let i = w.index([8, y, 8]).unwrap();
            edited[i / 8] &= !(15 << ((i & 7) * 4));
            assert_eq!(count(&edited), 0);
        }
        let mut zone = battle_maps::FIELDS[2].layout().unwrap().zones[0].clone();
        zone.min = [0, 0];
        zone.max = [32, 9];
        let mut clipped = words.clone();
        let mut clipped_tops = vec![0; 32 * 32];
        for y in 0..48 {
            for z in 0..=8 {
                for x in 0..32 {
                    let i = w.index([x, y, z]).unwrap();
                    clipped[i / 8] &= !(15 << ((i & 7) * 4));
                }
            }
            if (words[w.index([8, y, 9]).unwrap() / 8] & 15) != 0 {
                clipped_tops[8 + 9 * 32] = (y + 1) as u16;
            }
        }
        let support = w.index([8, 3, 9]).unwrap();
        clipped[support / 8] |= 7 << ((support & 7) * 4);
        for expected in [1, 0] {
            let mut mask = Mask {
                window: w,
                words: &clipped,
                bits: vec![0; DIRECTORY],
            };
            let mut out = vec![];
            forest(
                &mut mask,
                &clipped_tops,
                std::slice::from_ref(&zone),
                &mut out,
            );
            assert_eq!(out.len(), expected);
            clipped[support / 8] &= !(15 << ((support & 7) * 4));
        }
        let mut map = battle_maps::FIELDS[1].layout().unwrap();
        map.blocks.clear();
        let mut gas = GasInput::default();
        gas.window = w;
        gas.params.world_quality.x = 1.;
        assert!(!enabled(&gas, &map, None));
    }

    #[test]
    fn world_bindings_ecs_wind_freezes_in_both_passes() {
        let mut app = App::new();
        app.insert_resource(GasInput::default());
        app.init_resource::<Batch>();
        app.add_systems(Update, animate);
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(0., 2., 45.),
            Projection::default(),
        ));
        let id = app
            .world_mut()
            .spawn((
                Plant {
                    rest: Quat::IDENTITY,
                    lod: 0,
                    pine: true,
                    rigid: false,
                },
                Transform::from_scale(Vec3::new(12., 28., 12.)),
                Mesh3d::default(),
                Visibility::Inherited,
            ))
            .id();
        app.update();
        let paused = *app.world().get::<Transform>(id).unwrap();
        app.update();
        assert_eq!(*app.world().get::<Transform>(id).unwrap(), paused);
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .y = 1.5;
        app.update();
        assert_ne!(*app.world().get::<Transform>(id).unwrap(), paused);
    }
    #[test]
    fn world_bindings_after_menu_and_f3() {
        for (i, id) in [2, 3, 1].into_iter().enumerate() {
            let kit: pack::Kit = serde_json::from_slice(pack::MAPS[i]).unwrap();
            let mut layout = battle_maps::FIELDS[id].layout().unwrap();
            assert!(matches_map(&kit, &layout));
            layout.units.clear();
            layout.blocks.push(modding::range::RangeBlock {
                min: [100, 100, 100],
                max: [200, 200, 200],
                material: 0,
            });
            assert!(matches_map(&kit, &layout));
            let mut gas = GasInput::default();
            gas.window.dims = [1280, 192, 1280];
            for j in 0..1000 {
                gas.params.world_quality.x = (j % 2) as f32;
                assert_eq!(enabled(&gas, &layout, Some(&kit)), j % 2 == 1);
            }
            layout.blocks[0].material = 0;
            assert!(!matches_map(&kit, &layout));
        }
    }

    #[test]
    fn world_bindings_physical_bridge_detaches_once_across_chunks() {
        struct Bridge;
        impl voxel::Generator for Bridge {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if z == 8 && ((x == 8 && y < 40) || (y == 40 && (8..60).contains(&x))) {
                    2
                } else {
                    0
                }
            }
        }
        let mut world = voxel::World::new(64, 64, 64, 100_000, Box::new(Bridge));
        let mut collapse = voxel::collapse::CollapseLayer::new(&world);
        let mut bodies = voxel::Bodies::new(16, fx::Fx::from_int(10));
        let deck = Bounds {
            lo: [8, 40, 8],
            hi: [60, 41, 9],
        };
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64; 3],
        };
        let publish_deck = |world: &voxel::World| {
            let mut words = vec![0; window.words()];
            for x in 8..60 {
                let i = window.index([x, 40, 8]).unwrap();
                words[i / 8] |= u32::from(world.material(x as u32, 40, 8)) << ((i & 7) * 4);
            }
            let mut mask = Mask {
                window,
                words: &words,
                bits: vec![0; DIRECTORY],
            };
            let mut out = vec![];
            segment(&mut mask, deck, 2, "deck", &mut out, 0);
            (out.len(), mask.bits.len() > DIRECTORY)
        };
        assert_eq!(publish_deck(&world), (1, true));
        world.queue_edit(voxel::Edit::dig(8, 4, 8));
        world.flush();
        let edits = world.edits().to_vec();
        assert_eq!(collapse.apply(&mut world, &edits, &mut bodies).detached, 1);
        world.flush();
        assert_eq!(publish_deck(&world), (0, false));
        assert_eq!(collapse.apply(&mut world, &[], &mut bodies).detached, 0);
    }

    #[test]
    fn world_bindings_support_loss_hands_back_without_a_static_shell() {
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [16; 3],
        };
        let bounds = Bounds {
            lo: [0; 3],
            hi: [16; 3],
        };
        for (mat, count) in [(0x22222222, 1), (0, 0), (0xffffffff, 0)] {
            let words = vec![mat; window.words()];
            let mut mask = Mask {
                window,
                words: &words,
                bits: vec![0; DIRECTORY],
            };
            let mut out = vec![];
            segment(&mut mask, bounds, 2, "pier", &mut out, 0);
            assert_eq!(out.len(), count);
            assert_eq!(mask.bits.len() == DIRECTORY, count == 0);
        }
    }
}
