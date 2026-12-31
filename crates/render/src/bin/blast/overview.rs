//! Distant terrain reads the same world and uses the same shader as the local
//! voxel window. No alternate mesh, palette, sky or zoom-triggered replacement.
use super::*;
use render::gas::distant;
use std::sync::{atomic::AtomicBool, mpsc, Mutex};
use voxel::world::columns::Columns;

#[path = "overview/sun.rs"]
mod sun;
#[path = "overview/rock_caps.rs"]
mod rock_caps;

#[derive(Resource, Default)]
pub struct Distant {
    key: Option<([u32; 3], u64)>,
    ready_key: Option<([u32; 3], u64)>,
    job: Option<Job>,
    sun: sun::State,
    words: Vec<u32>,
    upload: usize,
    dirty: BTreeSet<[u32; 2]>,
    cursor: Option<[u32; 2]>,
}

impl Distant {
    pub(super) fn staging_started(&self) -> bool {
        self.upload != 0
    }

    pub(super) fn capture_ready(&self, size: [u32; 3], generation: u64) -> bool {
        self.ready_key == Some((size, generation))
    }
}

fn pop_next_dirty(
    dirty: &mut BTreeSet<[u32; 2]>,
    cursor: &mut Option<[u32; 2]>,
) -> Option<[u32; 2]> {
    use std::ops::Bound::{Excluded, Unbounded};
    let next = match *cursor {
        Some(after) => dirty
            .range((Excluded(after), Unbounded))
            .next()
            .copied()
            .or_else(|| dirty.first().copied()),
        None => dirty.first().copied(),
    }?;
    dirty.remove(&next);
    *cursor = Some(next);
    Some(next)
}
struct Job {
    receiver: Mutex<mpsc::Receiver<Vec<u32>>>,
    cancel: Arc<AtomicBool>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn bounded_workers() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4))
}

struct OverviewSource {
    columns: Columns,
    palette: super::SurfacePalette,
}

// Both publication paths receive raw material IDs. Apply the snapshot or live
// palette exactly once, before deciding which solid interfaces can coalesce.
fn encode_column(
    column: &mut [u16],
    x: u32,
    z: u32,
    map: impl Fn([i32; 3], u16) -> u16,
) -> [u32; distant::MAX_COLUMN_WORDS] {
    for (y, m) in column.iter_mut().enumerate() {
        if *m != 0 {
            *m = map([x as i32, y as i32, z as i32], *m);
        }
    }
    distant::encode_presentation(column)
}

fn dirty_column(
    sim: &BlastRange,
    column: &mut [u16],
    x: u32,
    z: u32,
) -> [u32; distant::MAX_COLUMN_WORDS] {
    sim.world.column(x, z, 0, column);
    encode_live_column(sim, column, x, z)
}

fn encode_live_column(
    sim: &BlastRange,
    column: &mut [u16],
    x: u32,
    z: u32,
) -> [u32; distant::MAX_COLUMN_WORDS] {
    let mut words = encode_column(column, x, z, |p, m| surface_material(sim, p, m) as u16);
    if column.len() > 255 {
        if let Some(y) = sim.world.soil_height(x, z) {
            // Hiding a rendered roof must not excavate the ground beneath it.
            if y != 0 && !sim.world.solid(x, y - 1, z) {
                distant::mark_excavation(&mut words, y);
            }
        }
        if let Some(field) = sim.layout.as_ref().and_then(|map| map.heightfield.as_ref()) {
            remark_relief(&mut words, field, x as i32, z as i32);
        }
        if let Some(map) = &sim.layout {
            rock_caps::live(&mut words, map, x as i32, z as i32);
        }
    }
    words
}

// A tree or an adjacent edit can dirty an otherwise pristine column.
// Keep that column identical to the full rebuild, including after reload.
fn remark_relief(
    words: &mut [u32],
    field: &modding::range::RangeHeightfield,
    x: i32,
    z: i32,
) {
    if field.interpolated && field.relief.iter().any(|patch| {
        let [lo, hi] = patch.node_bounds();
        x >= lo[0] && z >= lo[1] && x <= hi[0] && z <= hi[1]
    }) {
        if let Some(y) = field.height(x, z) {
            distant::mark_surface(words, y as u32);
        }
    }
}

fn build_rows(
    source: &OverviewSource,
    size: [u32; 3],
    nx: u32,
    step: u32,
    stride: usize,
    z_start: u32,
    out: &mut [u32],
    cancel: &AtomicBool,
) {
    let row_words = nx as usize * stride;
    if row_words == 0 || size[0] == 0 || size[2] == 0 {
        return;
    }
    let default_remap = source.palette.is_default_remap();
    let mut column = vec![0u16; size[1] as usize];
    for (dz, row) in out.chunks_exact_mut(row_words).enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let z = ((z_start + dz as u32) * step + step / 2).min(size[2] - 1);
        for (x, dst) in row.chunks_exact_mut(stride).enumerate() {
            if x & 63 == 0 && cancel.load(Ordering::Relaxed) {
                return;
            }
            let wx = (x as u32 * step + step / 2).min(size[0] - 1);
            let original = source
                .columns
                .column_with_reference(wx, z, &mut column)
                .filter(|&y| y > 0 && column.get(y as usize - 1) == Some(&0));
            let mut encoded = if default_remap {
                distant::encode(&column)
            } else {
                encode_column(&mut column, wx, z, |p, m| source.palette.map(p, m))
            };
            if let Some(y) = original {
                distant::mark_excavation(&mut encoded[..stride], y);
            }
            dst.copy_from_slice(&encoded[..stride]);
        }
    }
}

fn build_parallel(
    source: &OverviewSource,
    size: [u32; 3],
    workers: usize,
    cancel: &AtomicBool,
) -> Vec<u32> {
    if cancel.load(Ordering::Relaxed) || size[0] == 0 || size[1] == 0 || size[2] == 0 {
        return Vec::new();
    }
    let [nx, nz, step] = distant::grid(size);
    let stride = distant::column_words(size[1]);
    let row_words = nx as usize * stride;
    let total_words = nz as usize * row_words;
    if total_words == 0 {
        return Vec::new();
    }
    let workers = workers.clamp(1, 4).min(nz as usize);
    let mut words = vec![0u32; total_words];
    if workers <= 1 {
        build_rows(source, size, nx, step, stride, 0, &mut words, cancel);
    } else {
        let rows_per_worker = (nz as usize).div_ceil(workers);
        let chunk_words = rows_per_worker * row_words;
        std::thread::scope(|s| {
            let mut rest = words.as_mut_slice();
            let mut z_start = 0u32;
            while !rest.is_empty() {
                let take = chunk_words.min(rest.len());
                let (head, tail) = rest.split_at_mut(take);
                rest = tail;
                let rows = (take / row_words) as u32;
                let z0 = z_start;
                z_start += rows;
                if rest.is_empty() {
                    build_rows(source, size, nx, step, stride, z0, head, cancel);
                } else {
                    s.spawn(move || {
                        build_rows(source, size, nx, step, stride, z0, head, cancel);
                    });
                }
            }
        });
    }
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    words
}

fn build(source: OverviewSource, size: [u32; 3], cancel: &AtomicBool) -> Vec<u32> {
    build_parallel(&source, size, bounded_workers(), cancel)
}

// A pristine height patch provides stronger evidence of continuity than
// the diagonal slope of nine distant cells. Tag its matching surface only.
// Sparse updates repeat this check. A changed elevation loses the tag.
fn mark_relief(
    words: &mut [u32],
    size: [u32; 3],
    field: &modding::range::RangeHeightfield,
    cancel: &AtomicBool,
) {
    if words.is_empty() || size[1] <= 255 || !field.interpolated {
        return;
    }
    let [nx, nz, step] = distant::grid(size);
    let stride = distant::column_words(size[1]);
    for patch in &field.relief {
        let [lo, hi] = patch.node_bounds();
        let indices = |a: usize, n: u32| {
            (lo[a] as u32 / step).min(n)..(hi[a] as u32 / step + 1).min(n)
        };
        for j in indices(1, nz) {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let z = (j * step + step / 2).min(size[2] - 1) as i32;
            for i in indices(0, nx) {
                let x = (i * step + step / 2).min(size[0] - 1) as i32;
                if x < lo[0] || z < lo[1] || x > hi[0] || z > hi[1] {
                    continue;
                }
                let index = (j * nx + i) as usize * stride;
                if let Some(y) = field.height(x, z) {
                    distant::mark_surface(&mut words[index..index + stride], y as u32);
                }
            }
        }
    }
}

#[path = "overview/caps.rs"]
mod caps;
pub(super) use caps::Caps;

pub fn sync(
    scene: Res<Scene>,
    mut far: ResMut<Distant>,
    mut gas: ResMut<GasInput>,
    batch: Option<Res<world_bindings::Batch>>,
) {
    let size = scene.sim.size();
    let key = (size, scene.generation);
    gas.distant_uploads.retire();
    if far.key != Some(key) {
        let keep_visible = far.key.is_some_and(|k| k.0 == size) && gas.params.distant.w > 0.5;
        *far = Distant {
            key: Some(key),
            ..default()
        };
        gas.params.distant = Vec4::ZERO;
        gas.params.distant_bounds = Vec4::ZERO;
        gas.distant_edits.clear();
        gas.sun_rows = None;
        if size[0] <= TERRAIN_WINDOW[0] && size[2] <= TERRAIN_WINDOW[2] {
            return;
        }
        let [nx, nz, step] = distant::grid(size);
        gas.params.distant = Vec4::new(
            nx as f32,
            nz as f32,
            step as f32,
            if keep_visible { 1.0 } else { 0.0 },
        );
        gas.params.distant_bounds = Vec4::new(
            size[0] as f32,
            size[1] as f32,
            size[2] as f32,
            render::gas::TERRAIN_WORDS as f32,
        );
        let source = OverviewSource {
            columns: Columns::capture(&scene.sim.world),
            palette: super::SurfacePalette::capture(&scene.sim),
        };
        let rocks = rock_caps::capture(scene.sim.layout.as_ref());
        let relief = scene.sim.layout.as_ref()
            .and_then(|map| map.heightfield.as_ref())
            .filter(|field| !field.relief.is_empty() && size[1] > 255)
            .cloned();
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        std::thread::Builder::new()
            .name("distant-terrain".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                let mut words = build(source, size, &worker_cancel);
                rock_caps::install(&mut words, size, &rocks, &worker_cancel);
                if let Some(field) = relief {
                    mark_relief(&mut words, size, &field, &worker_cancel);
                }
                if !worker_cancel.load(Ordering::Relaxed) {
                    println!(
                        "DISTANT built {} columns in {:.2}s",
                        words.len() / distant::column_words(size[1]),
                        started.elapsed().as_secs_f32()
                    );
                    let _ = sender.send(words);
                }
            })
            .expect("distant terrain worker");
        far.job = Some(Job {
            receiver: Mutex::new(receiver),
            cancel,
        });
    } else {
        // On entry the survey is selected later, in PostUpdate. A changed
        // generation must never sample the map from the previous scene.
        far.sun.begin(&scene.sim.world, &gas);
    }
    far.dirty.extend(std::mem::take(&mut gas.distant_edits));
    let result = far
        .job
        .as_ref()
        .and_then(|job| job.receiver.lock().unwrap().try_recv().ok());
    if let Some(words) = result {
        far.job = None;
        far.words = words;
    }
    if far.words.is_empty() {
        far.sun.publish(&mut gas);
        return;
    }
    let [nx, nz, step] = distant::grid(size);
    let stride = distant::column_words(size[1]);
    // Incremental crater/building edits also reach the far picture. A worker
    // snapshot may be older than these edits, so apply them before publication.
    let mut column = vec![0; size[1] as usize];
    let mut changed: Vec<std::ops::Range<usize>> = Vec::new();
    let far = &mut *far;
    for _ in 0..512 {
        let Some(q) = pop_next_dirty(&mut far.dirty, &mut far.cursor) else {
            break;
        };
        if q[0] >= nx || q[1] >= nz {
            continue;
        }
        far.sun.dirty(&scene.sim.world, q, step);
        let x = (q[0] * step + step / 2).min(size[0] - 1);
        let z = (q[1] * step + step / 2).min(size[2] - 1);
        let next = dirty_column(&scene.sim, &mut column, x, z);
        let i = (q[0] + nx * q[1]) as usize * stride;
        if far.words[i..i + stride] != next[..stride] {
            far.words[i..i + stride].copy_from_slice(&next[..stride]);
            if i < far.upload {
                changed.push(i..i + stride);
            }
        }
    }
    far.sun.publish(&mut gas);
    changed.sort_unstable_by_key(|r| r.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for r in changed {
        if let Some(last) = merged.last_mut() {
            if r.start <= last.end + 32 {
                last.end = last.end.max(r.end);
                continue;
            }
        }
        merged.push(r);
    }
    // Keep far.words authoritative and unmasked. The upload can span
    // unchanged columns in the gap between two edits, or a full reset slab.
    let caps = batch.as_deref().map(|b| &b.masked_distant);
    for r in merged {
        Caps::upload(caps, &scene.sim, &mut gas, r.start, &far.words[r]);
    }
    // Limit startup/reset transfer to 4 MiB per frame. Panning uploads nothing.
    let end = (far.upload + 1024 * 1024).min(far.words.len());
    if end > far.upload {
        Caps::upload(caps, &scene.sim, &mut gas, far.upload, &far.words[far.upload..end]);
        far.upload = end;
    }
    if far.upload == far.words.len() && far.dirty.is_empty() {
        gas.params.distant.w = 1.0;
        far.ready_key = Some(key);
    }
    // Preserve the existing readiness threshold. A second ready state
    // enables the four-column cut lookup on maps with terrain edits.
    if gas.params.distant.w > 0.5 && size[1] > 255 && scene.sim.world.touched_chunks() != 0 {
        gas.params.distant.w = 2.0;
    }
}

// Keep the physical medium fixed in the world. The old showcase lighting
// uses an exaggerated scale, where the original zoom compensation matters.
fn atmosphere_scale(metres: f32, height: f32, legacy: bool) -> f32 {
    let zoom = if legacy { (height / 420.).max(1.) } else { 1. };
    zoom / metres
}

/// Changing magnification preserves the optical path between two fixed
/// points, including the angular and elevation terms in surface_sun.
pub fn atmosphere(
    scene: Res<Scene>,
    mood: Res<render::world_light::Mood>,
    camera: Query<&Transform, With<GasCamera>>,
    mut atmospheres: Query<&mut GlobalTransform, With<bevy::light::Atmosphere>>,
) {
    let Ok(camera) = camera.single() else {
        return;
    };
    let ground = scene.sim.ground_level() as f32;
    let k = atmosphere_scale(
        look::scene().haze_metres_per_voxel,
        camera.translation.y - ground,
        *mood == render::world_light::Mood::Legacy,
    );
    for mut transform in &mut atmospheres {
        *transform = GlobalTransform::from(
            Transform::from_scale(Vec3::splat(k)).with_translation(Vec3::new(
                0.0,
                ground - 6_360_000.0 * k,
                0.0,
            )),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aerial_range_preserves_the_world_scale_as_the_camera_climbs() {
        for height in [-2., 4., 420., 1132., 5615., 9300.] {
            assert_eq!(atmosphere_scale(0.1, height, false), 10.);
            assert_eq!(atmosphere_scale(3.6, height, true), (height / 420.).max(1.) / 3.6);
        }
    }
    fn material(words: &[u32], height: u32, y: u32) -> u32 {
        for chunk in words.chunks_exact(if height > 255 { 2 } else { 1 }) {
            let (bottom, top, body, cap, boundary) = if height > 255 {
                (
                    chunk[0] & 65535,
                    chunk[0] >> 16,
                    chunk[1] & 15,
                    (chunk[1] >> 4) & 15,
                    (chunk[1] >> 8) & 65535,
                )
            } else {
                let w = chunk[0];
                (
                    w & 255,
                    (w >> 8) & 255,
                    (w >> 16) & 15,
                    (w >> 20) & 15,
                    w >> 24,
                )
            };
            if y >= bottom && y < top {
                return if y >= boundary { cap } else { body };
            }
        }
        0
    }
    #[test]
    fn relief_tag_is_clipped_to_the_patch_and_requires_the_published_elevation() {
        use modding::range::{RangeHeightfield, ReliefPatch};
        let size = [32, 1024, 32];
        let field = RangeHeightfield {
            origin: [0; 2],
            cell: 16,
            size: [2; 2],
            heights: vec![421; 4],
            materials: vec![6; 4],
            interpolated: true,
            relief: vec![ReliefPatch::new([2; 2], [3; 2], 4, vec![0,0,0,0,3,0,0,0,0]).unwrap()],
        };
        let stride = distant::MAX_COLUMN_WORDS;
        let mut column = vec![0; 1024];
        column[..421].fill(1);
        let mut words = distant::encode_presentation(&column).repeat(8 * 8);
        let original = words.clone();
        let cancel = AtomicBool::new(true);
        mark_relief(&mut words, size, &field, &cancel);
        assert_eq!(words, original);
        cancel.store(false, Ordering::Relaxed);
        mark_relief(&mut words, size, &field, &cancel);
        for (i, w) in words.chunks_exact(stride).enumerate() {
            let in_patch = (i % 8) < 3 && i / 8 < 3;
            assert_eq!(w[1] & distant::AUTHORED_SURFACE != 0, in_patch && i != 9);
            let mut live = distant::encode_presentation(&column);
            remark_relief(&mut live, &field, (i as i32 % 8) * 4 + 2, (i as i32 / 8) * 4 + 2);
            assert_eq!(w, live.as_slice(), "sparse vs complete rebuild at {i}");
        }
        let k = 9 * stride;
        column[421..424].fill(6);
        words[k..k + stride].copy_from_slice(&distant::encode_presentation(&column));
        mark_relief(&mut words, size, &field, &cancel);
        assert_ne!(words[k + 1] & distant::AUTHORED_SURFACE, 0);
        let mut live = distant::encode_presentation(&column);
        remark_relief(&mut live, &field, 6, 6);
        assert_eq!(&words[k..k + stride], live.as_slice());
        column[421..424].fill(0);
        let mut cut = distant::encode_presentation(&column);
        distant::mark_excavation(&mut cut, 424);
        let expected = cut;
        remark_relief(&mut cut, &field, 6, 6);
        assert_eq!(cut, expected);
    }

    #[test]
    fn distant_columns_read_authored_materials_and_actual_destruction() {
        use voxel::world::{Edit, Generator, World};
        struct Authored;
        impl Generator for Authored {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 10 {
                    1
                } else if y == 10 {
                    if z < 16 {
                        8
                    } else {
                        7
                    }
                } else if (16..32).contains(&x) && (20..24).contains(&y) {
                    3
                } else if (40..48).contains(&x) && (30..40).contains(&y) {
                    4
                } else {
                    0
                }
            }
        }
        let size = [64, 64, 64];
        let mut world = World::new(64, 64, 64, 10000, Box::new(Authored));
        world.queue_edit(Edit::dig(22, 22, 22));
        world.flush();
        let words = build(
            OverviewSource {
                columns: Columns::capture(&world),
                palette: super::super::SurfacePalette::default(),
            },
            size,
            &AtomicBool::new(false),
        );
        let [nx, nz, step] = distant::grid(size);
        let stride = distant::column_words(size[1]);
        for z in 0..nz {
            for x in 0..nx {
                let i = (x + nx * z) as usize * stride;
                for y in 0..64 {
                    let actual = material(&words[i..i + stride], size[1], y);
                    assert_eq!(
                        actual,
                        u32::from(world.material(x * step + step / 2, y, z * step + step / 2))
                    );
                }
            }
        }
    }
    #[test]
    fn distant_columns_preserve_deep_ground_and_destruction_above_255() {
        use voxel::world::{Edit, Generator, World};
        struct Deep(u32);
        impl Generator for Deep {
            fn soil_height(&self, _: u32, _: u32) -> Option<u32> {
                Some(self.0)
            }
            fn material(&self, _: u32, y: u32, _: u32) -> u16 {
                if y + 1 < self.0 {
                    1
                } else if y + 1 == self.0 {
                    7
                } else if (self.0 + 8..self.0 + 12).contains(&y) {
                    3
                } else if (self.0 + 20..self.0 + 28).contains(&y) {
                    4
                } else {
                    0
                }
            }
        }
        for (height, level) in [(256, 80), (448, 272)] {
            let size = [64, height, 64];
            let mut world = World::new(64, height, 64, 10000, Box::new(Deep(level)));
            world.queue_edit(Edit::dig(22, level + 9, 22));
            for y in level - 9..level {
                world.queue_edit(Edit::dig(30, y, 22));
            }
            world.flush();
            let words = build(
            OverviewSource {
                columns: Columns::capture(&world),
                palette: super::super::SurfacePalette::default(),
            },
            size,
            &AtomicBool::new(false),
        );
            let [nx, nz, step] = distant::grid(size);
            let stride = distant::column_words(height);
            for z in 0..nz {
                for x in 0..nx {
                    let i = (x + nx * z) as usize * stride;
                    let excavated = x * step + step / 2 == 30 && z * step + step / 2 == 22;
                    assert_eq!((words[i + 1] >> 26) & 31, if excavated { 5 } else { 0 });
                    for y in 0..height {
                        assert_eq!(
                            material(&words[i..i + stride], height, y),
                            u32::from(world.material(x * step + step / 2, y, z * step + step / 2)),
                            "height={height}, y={y}"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn survey_frame_uses_each_axis_and_keeps_all_eight_corners_out_of_the_hud() {
        let size = [10000, 1024, 10000];
        for zone in [0, 1, 3, 6] {
            let start = proving_map_offset(zone);
            assert_eq!(start.z.is_sign_negative(), matches!(zone, 0..=2 | 6));
            for (width, height) in [(1280.,720.),(1600.,900.),(1920.,1080.),(2560.,1080.),(1024.,1024.),(1000.,1440.)] {
                let viewport = Vec2::new(width,height);
                let scale = panel::hud::scale(viewport);
                let aspect = width/height;
                for [top,bottom,left,right] in [
                    [72.*scale,238.*scale,0.,0.],
                    [68.,128.,265.,140.],
                ] {
                    let room = Vec2::ONE - Vec2::new(left+right,top+bottom)/viewport;
                    for (yaw,pitch) in [(0.,0.),(0.7,-0.3),(1.6,0.2),(3.8,0.6)] {
                        let offset=orbit_offset_mode(start,yaw,pitch,false,true);
                        let (aim,span)=fit_map_frame(size,272,offset,aspect,room);
                        let rotation=Transform::from_translation(offset).looking_at(Vec3::ZERO,Vec3::Y).rotation;
                        let up=rotation*Vec3::Y;
                        let across=rotation*Vec3::X;
                        let centre=Vec2::new(width+left-right,height+top-bottom)*0.5;
                        for x in [0.,10000.] {
                            for y in [0.,1024.] {
                                for z in [0.,10000.] {
                                    let delta=Vec3::new(x,y,z)-aim;
                                    let xy=centre+Vec2::new(delta.dot(across),-delta.dot(up))*height/span;
                                    assert!(xy.x>=left&&xy.x<=width-right, "horizontal {xy:?}");
                                    assert!(xy.y>=top&&xy.y<=height-bottom, "vertical {xy:?}");
                                }
                            }
                        }
                        if width==1920. && top==72. && yaw==0. {
                            let area=1e8 * offset.normalize().y / (span*span*aspect);
                            assert!((0.34..0.36).contains(&area),"{area}");
                        }
                        if width==1000. && yaw==0. && left==0. {
                            let horizontal=span*aspect;
                            assert!(horizontal>=10000. && horizontal<10100., "{horizontal}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn full_map_fits_at_each_orbit_and_pitch() {
        let size = [10_000, 192, 10_000];
        let aspect = 16.0 / 9.0;
        for yaw in [0.0, 0.8, 2.1, 4.3] {
            for pitch in [-0.5, 0.0, 0.5] {
                let offset = orbit_offset(Vec3::new(-155.0, 420.0, 320.0), yaw, pitch);
                let (aim, height) = whole_map_frame(size, 16, offset, aspect);
                let rotation = Transform::from_translation(offset)
                    .looking_at(Vec3::ZERO, Vec3::Y)
                    .rotation;
                for x in [0.0, size[0] as f32] {
                    for y in [0.0, size[1] as f32] {
                        for z in [0.0, size[2] as f32] {
                            let relative = Vec3::new(x, y, z) - aim;
                            assert!(
                                (rotation * Vec3::X).dot(relative).abs() <= height * aspect / 2.0
                            );
                            assert!((rotation * Vec3::Y).dot(relative).abs() <= height / 2.0);
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn build_parallel_produces_bit_identical_words_across_worker_counts() {
        use voxel::world::{Edit, Generator, World};
        struct Varied(u32);
        impl Generator for Varied {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                let ridge = self.0 + ((x * 5 + z * 7) % 19);
                if y < ridge {
                    1
                } else if y == ridge {
                    if (x + z).is_multiple_of(3) {
                        10
                    } else {
                        7
                    }
                } else if (x / 12 + z / 10).is_multiple_of(4) && (ridge + 8..ridge + 12).contains(&y)
                {
                    3
                } else if (x / 14 + z / 16).is_multiple_of(5)
                    && (ridge + 18..ridge + 26).contains(&y)
                {
                    4
                } else {
                    0
                }
            }
        }

        for (size, base) in [([148, 128, 156], 20), ([108, 320, 116], 180)] {
            let mut world = World::new(size[0], size[1], size[2], 10000, Box::new(Varied(base)));
            world.queue_edit(Edit::dig(18, base + 2, 22));
            world.queue_edit(Edit::put(42, base + 30, 54, 3));
            world.queue_edit(Edit::dig(86, base + 1, 90));
            world.flush();
            let cols = OverviewSource {
                columns: Columns::capture(&world),
                palette: super::super::SurfacePalette::default(),
            };
            let cancel = AtomicBool::new(false);
            let w1 = build_parallel(&cols, size, 1, &cancel);
            let w2 = build_parallel(&cols, size, 2, &cancel);
            let w4 = build_parallel(&cols, size, 4, &cancel);
            let w8 = build_parallel(&cols, size, 8, &cancel);
            assert!(!w1.is_empty());
            assert!(w1.iter().any(|&w| w != 0));
            assert_eq!(w1, w2, "workers=2 diverged from workers=1 for size={size:?}");
            assert_eq!(w1, w4, "workers=4 diverged from workers=1 for size={size:?}");
            assert_eq!(w1, w8, "clamped workers=8 diverged for size={size:?}");
        }
    }
    #[test]
    fn build_parallel_aborts_cleanly_when_cancelled() {
        use std::sync::atomic::AtomicUsize;
        use voxel::world::{Generator, World};
        struct Cancelling {
            calls: AtomicUsize,
            cancel: Arc<AtomicBool>,
        }
        impl Generator for Cancelling {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 {
                if self.calls.fetch_add(1, Ordering::Relaxed) > 256 {
                    self.cancel.store(true, Ordering::Relaxed);
                }
                u16::from(y < 16)
            }
        }

        let size = [128, 64, 128];
        let preset = AtomicBool::new(true);
        let world = World::new(
            size[0],
            size[1],
            size[2],
            1024,
            Box::new(Cancelling {
                calls: AtomicUsize::new(0),
                cancel: Arc::new(AtomicBool::new(false)),
            }),
        );
        let cols = OverviewSource {
            columns: Columns::capture(&world),
            palette: super::super::SurfacePalette::default(),
        };
        for workers in [1, 2, 4] {
            assert!(build_parallel(&cols, size, workers, &preset).is_empty());
        }
        assert!(build(cols, size, &preset).is_empty());

        let mid_cancel = Arc::new(AtomicBool::new(false));
        let mid_world = World::new(
            size[0],
            size[1],
            size[2],
            1024,
            Box::new(Cancelling {
                calls: AtomicUsize::new(0),
                cancel: Arc::clone(&mid_cancel),
            }),
        );
        let mid_cols = OverviewSource {
            columns: Columns::capture(&mid_world),
            palette: super::super::SurfacePalette::default(),
        };
        assert!(build_parallel(&mid_cols, size, 4, &mid_cancel).is_empty());
    }

    #[test]
    fn merged_overview_upload_keeps_live_caps_and_restores_edited_column() {
        use voxel::world::Edit;
        let mut sim = BlastRange::new(config(false, false));
        let size = sim.size();
        let stride = distant::column_words(size[1]);
        let [_, _, step] = distant::grid(size);
        let x = step + step / 2;
        let z = step / 2;
        for y in 27..=40 {
            sim.world.queue_edit(Edit::put(x, y, z, 2));
        }
        sim.world.flush();
        let mut caps = Caps::default();
        let mut gas = GasInput::default();
        caps.sync(&sim, &mut gas, [([1, 0], vec![[34, 41]])].into());
        let latest = |g: &GasInput, y| {
            let (start, patch) = g.distant_uploads.patches.last().unwrap();
            material(&patch[stride - start..2 * stride - start], size[1], y)
        };
        assert_eq!(latest(&gas, 33), 2);
        assert_eq!(latest(&gas, 34), 0);
        // The middle column is in a gap bridged by the upload coalescer.
        // Subsequent ground edits must survive both the cap and its removal.
        sim.world.queue_edit(Edit::put(x, 27, z, 3));
        sim.world.flush();
        let mut column = vec![0; size[1] as usize];
        let raw = dirty_column(&sim, &mut column, x, z);
        let mut merged = vec![0; 3 * stride];
        merged[stride..2 * stride].copy_from_slice(&raw[..stride]);
        Caps::upload(Some(&caps), &sim, &mut gas, 0, &merged);
        assert_eq!(latest(&gas, 27), 3);
        assert_eq!(latest(&gas, 40), 0);
        assert_eq!(material(&merged[stride..], size[1], 40), 2);
        assert!(gas.distant_uploads.patches.last().unwrap().1[..stride].iter().all(|w| *w == 0));
        caps.sync(&sim, &mut gas, [([1, 0], vec![[39, 41]])].into());
        assert_eq!(latest(&gas, 34), 2);
        assert_eq!(latest(&gas, 39), 0);
        caps.sync(&sim, &mut gas, Default::default());
        assert_eq!(latest(&gas, 27), 3);
        assert_eq!(latest(&gas, 40), 2);
        // A wide roof emits a single upload. Gaps and another row must
        // not overwrite untouched neighbours in the distant buffer.
        let mut gas = GasInput::default();
        let plan = [0, 1, 2, 4].map(|x| ([x, 0], vec![[34, 41]]));
        caps.sync(&sim, &mut gas, plan.into());
        let patches = &gas.distant_uploads.patches;
        assert_eq!(patches.len(), 2);
        assert_eq!((patches[0].0, patches[0].1.len()), (0, 3 * stride));
        assert_eq!(material(&patches[0].1[stride..], size[1], 40), 0);
        assert_eq!((patches[1].0, patches[1].1.len()), (4 * stride, stride));
        caps.sync(&sim, &mut gas, Default::default());
        let patches = &gas.distant_uploads.patches;
        assert_eq!(patches.len(), 2);
        assert_eq!(material(&patches[0].1[stride..], size[1], 40), 2);
    }

    #[test]
    fn horizontal_prop_ownership_survives_simultaneous_vertical_and_local_edits() {
        use voxel::world::Edit;
        let mut sim = BlastRange::new(config(false, false));
        let mut gas = GasInput::default();
        gas.window = TerrainWindow { origin: [0, 8, 0], dims: [16, 16, 16] };
        gas.terrain_words = Arc::new(vec![0; gas.window.words()]);
        gas.terrain_column_top = vec![0; 16 * 16];
        sim.world.queue_edit(Edit::put(21, 30, 1, 2));
        sim.world.flush();
        apply_terrain(&sim, &mut gas, &[]);
        assert!(!gas.prop_dirty);
        sim.world.queue_edit(Edit::put(2, 20, 1, 2));
        sim.world.queue_edit(Edit::put(5, 33, 5, 3));
        sim.world.flush();
        apply_terrain(&sim, &mut gas, &[]);
        assert!(gas.prop_dirty && gas.prop_vertical_dirty);
        assert!(!gas.terrain_dirty.is_empty());
    }

    #[test]
    fn damaged_rock_and_ore_keep_their_ground_codes_while_walls_keep_their_barriers() {
        let p = [7, 12, 9];
        let mut palette = super::super::SurfacePalette::default();
        palette.steel_cost = 12;
        for work in [0, 1, 3, 4, u32::MAX] {
            palette.work.insert(p, work);
            for id in 0..=19 {
                let base = distant::terrain_nibble(id);
                let expected = match id {
                    2 if work > 0 => 12,
                    3 if work >= 4 => 10,
                    _ => base,
                };
                assert_eq!(surface_tint(id, work, 12), expected, "stream {id} {work}");
                assert_eq!(u32::from(palette.map(p, id)), expected, "overview {id} {work}");
                assert_eq!(u32::from(palette.map([0; 3], id)), base);
            }
        }
        assert_eq!(surface_tint(6, 1, 1), 6);
        assert_eq!(surface_tint(3, u32::MAX, u32::MAX), 10);
    }

    #[test]
    fn damaged_support_under_a_seam_preserves_the_cut_and_the_roof_gap() {
        let mut palette = super::super::SurfacePalette::default();
        for y in [1, 2, 3, 4, 7] {
            palette.work.insert([7, y, 9], 1);
        }
        for height in [64, 448] {
            for (raw, code) in [(1, 1), (6, 6), (7, 7), (17, 14), (18, 9), (19, 11)] {
                let mut column = vec![0u16; height as usize];
                column[..4].fill(6);
                column[4] = raw;
                column[7] = 2;
                let mut words = encode_column(&mut column, 7, 9, |p, m| palette.map(p, m));
                let first_top = if height > 255 {
                    distant::mark_excavation(&mut words, 7);
                    assert_eq!((words[1] >> 26) & 31, 1, "the cut lost two cells");
                    words[0] >> 16
                } else {
                    (words[0] >> 8) & 255
                };
                assert_eq!(first_top, 5, "the damaged support must remain one ground span");
                assert_eq!(material(&words, height, 3), 6);
                assert_eq!(material(&words, height, 4), code);
                assert_eq!(material(&words, height, 5), 0);
                assert_eq!(material(&words, height, 6), 0);
                assert_eq!(material(&words, height, 7), 12);
            }
        }
    }

    #[test]
    fn every_terrain_path_agrees_on_the_mining_palette_including_damage_and_melt() {
        let sim = BlastRange::new(config(false, false));
        let snapshot = super::super::SurfacePalette::capture(&sim);
        for id in 0..=19 {
            let code = distant::terrain_nibble(id);
            assert_eq!(surface_material(&sim, [0; 3], id), code);
            assert_eq!(u32::from(snapshot.map([0; 3], id)), code);
            assert_eq!(surface_tint(id, 0, 1), code);
            if !matches!(id, 2 | 3) {
                assert_eq!(surface_tint(id, 42, 42), code);
            }
        }
        assert_eq!(surface_tint(3, 42, 42), 10);
        assert_eq!(surface_tint(2, 42, 42), 12);
    }

    #[test]
    fn full_build_and_sparse_sync_preserve_worn_steel_concrete_and_sand_presentation() {
        use voxel::world::Edit;
        let mut sim = BlastRange::new(super::super::weapon_config(
            false,
            false,
            1000,
            modding::explosion::Delivery::Blast,
        ));
        // Place sand (10), vitrified (12), scorched (16), worn steel (3), and worn concrete (2)
        // at column sample centres `(x * step + step / 2, z * step + step / 2)`.
        let size = sim.size();
        let [nx, _, step] = distant::grid(size);
        let stride = distant::column_words(size[1]);
        let col0 = [step / 2, step / 2];
        let col1 = [step + step / 2, step / 2];
        let col2 = [2 * step + step / 2, step / 2];
        let col3 = [3 * step + step / 2, step / 2];
        for y in 0..30 {
            sim.world.queue_edit(Edit::put(col3[0], y, col3[1], 1));
        }
        sim.world.queue_edit(Edit::put(col3[0], 30, col3[1], 6));
        sim.world.queue_edit(Edit::put(col0[0], 30, col0[1], 10));
        sim.world.queue_edit(Edit::put(col0[0], 35, col0[1], 12));
        sim.world.queue_edit(Edit::put(col0[0], 40, col0[1], 16));
        sim.world.queue_edit(Edit::put(col1[0], 30, col1[1], 3));
        sim.world.queue_edit(Edit::put(col2[0], 30, col2[1], 2));
        sim.world.flush();
        sim.surface_work.insert(
            [col1[0] as i32, 30, col1[1] as i32],
            sim_core::blast::material_work(3, &sim.config),
        );
        sim.surface_work.insert(
            [col2[0] as i32, 30, col2[1] as i32],
            sim_core::blast::material_work(2, &sim.config),
        );
        sim.surface_work.insert([col3[0] as i32, 30, col3[1] as i32], 1);

        let full_words = build_parallel(
            &OverviewSource {
                columns: Columns::capture(&sim.world),
                palette: super::super::SurfacePalette::capture(&sim),
            },
            size,
            2,
            &AtomicBool::new(false),
        );
        assert_eq!(material(&full_words[0..stride], size[1], 30), 8, "sand 10 -> ochre 8");
        assert_eq!(material(&full_words[0..stride], size[1], 35), 12, "vitrified mineral crust must not glow like an energy seam");
        assert_eq!(material(&full_words[0..stride], size[1], 40), 13, "scorched 16 -> 13");
        assert_eq!(
            material(&full_words[stride..2 * stride], size[1], 30),
            10,
            "heavily worn steel must keep presentation 10 instead of remapping to sand 8"
        );
        assert_eq!(
            material(&full_words[2 * stride..3 * stride], size[1], 30),
            12,
            "worn concrete must keep presentation 12"
        );

        let granite = &full_words[3 * stride..4 * stride];
        assert_eq!(material(granite, size[1], 29), 1);
        assert_eq!(material(granite, size[1], 30), 6);
        let top_shift = if size[1] > 255 { 16 } else { 8 };
        assert_eq!((granite[0] >> top_shift) & 255, 31);
        let mut column = vec![0u16; size[1] as usize];
        for [wx, wz] in [col0, col1, col2, col3] {
            let sparse = dirty_column(&sim, &mut column, wx, wz);
            let off = (wx / step + wz / step * nx) as usize * stride;
            assert_eq!(&full_words[off..off + stride], &sparse[..stride]);
        }
    }

    #[test]
    #[ignore = "manual R&D micro-benchmark"]
    fn bench_build_parallel_1_vs_4_workers_1024x192x1024() {
        use std::time::Instant;
        use voxel::world::{Edit, Generator, World};

        struct ForestKm;
        impl Generator for ForestKm {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                let ridge = 32 + ((x * 5 + z * 7) % 28);
                if y < ridge {
                    if y + 4 >= ridge { 1 } else { 2 }
                } else if y == ridge {
                    if (x + z).is_multiple_of(5) { 7 } else { 8 }
                } else if (x / 16 + z / 14).is_multiple_of(6) && (ridge + 1..ridge + 14).contains(&y)
                {
                    if y + 5 >= ridge + 14 { 4 } else { 3 }
                } else {
                    0
                }
            }
        }

        let size = [1024u32, 192, 1024];
        let mut world = World::new(size[0], size[1], size[2], 16384, Box::new(ForestKm));
        world.queue_edit(Edit::dig(512, 36, 512));
        world.flush();
        let cols = OverviewSource {
            columns: Columns::capture(&world),
            palette: super::super::SurfacePalette::default(),
        };
        let cancel = AtomicBool::new(false);

        // Warm up generator-backed chunks once so 1 vs 2 vs 4 workers compare pure column encoding.
        let ref_words = build_parallel(&cols, size, 1, &cancel);
        assert!(!ref_words.is_empty());

        for workers in [1usize, 2, 4] {
            let mut runs_ms = Vec::with_capacity(5);
            for _ in 0..5 {
                let t0 = Instant::now();
                let words = build_parallel(&cols, size, workers, &cancel);
                runs_ms.push(t0.elapsed().as_secs_f64() * 1e3);
                assert_eq!(words, ref_words);
            }
            runs_ms.sort_by(f64::total_cmp);
            println!(
                "BENCH overview::build_parallel 1024x192x1024 workers={workers}: median_ms={:.3} min_ms={:.3} words={}",
                runs_ms[2],
                runs_ms[0],
                ref_words.len()
            );
        }
    }

    #[test]
    fn round_robin_dirty_drain_prevents_low_coordinate_starvation() {
        let mut dirty: BTreeSet<[u32; 2]> = (0..8u32).map(|x| [x, 0]).collect();
        let mut cursor = None;
        // Frame 1 drains 4 columns: `[0,0]..=[3,0]`.
        let frame1: Vec<_> = (0..4)
            .filter_map(|_| pop_next_dirty(&mut dirty, &mut cursor))
            .collect();
        assert_eq!(frame1, vec![[0, 0], [1, 0], [2, 0], [3, 0]]);
        // Continuous combat re-dirties low coordinates `[0,0]..=[3,0]` before Frame 2!
        for x in 0..4u32 {
            dirty.insert([x, 0]);
        }
        // Frame 2 must service `[4,0]..=[7,0]` instead of re-popping `[0,0]..=[3,0]` forever!
        let frame2: Vec<_> = (0..4)
            .filter_map(|_| pop_next_dirty(&mut dirty, &mut cursor))
            .collect();
        assert_eq!(frame2, vec![[4, 0], [5, 0], [6, 0], [7, 0]]);
        // Frame 3 wraps cleanly back to `[0,0]..=[3,0]`.
        let frame3: Vec<_> = (0..4)
            .filter_map(|_| pop_next_dirty(&mut dirty, &mut cursor))
            .collect();
        assert_eq!(frame3, vec![[0, 0], [1, 0], [2, 0], [3, 0]]);
        assert!(dirty.is_empty());
    }

    #[test]
    fn switching_from_large_map_to_small_map_clears_distant_bounds() {
        let mut app = App::new();
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-cover.ron"
        ))
        .unwrap();
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        assert!(sim.size()[0] <= TERRAIN_WINDOW[0] && sim.size()[2] <= TERRAIN_WINDOW[2]);

        // Seed `Distant` and `GasInput` as if a 10 km map had just been active.
        let mut far = Distant {
            key: Some(([10_000, 1024, 10_000], 0)),
            ..default()
        };
        far.dirty.insert([4, 4]);
        let mut gas = GasInput::default();
        gas.params.distant = Vec4::new(625.0, 625.0, 16.0, 1.0);
        gas.params.distant_bounds = Vec4::new(
            10_000.0,
            1024.0,
            10_000.0,
            render::gas::TERRAIN_WORDS as f32,
        );
        gas.distant_edits.insert([2, 3]);

        app.insert_resource(Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        })
        .insert_resource(far)
        .insert_resource(gas)
        .add_systems(Update, sync);

        app.update();

        let actual_gas = app.world().resource::<GasInput>();
        assert_eq!(actual_gas.params.distant, Vec4::ZERO);
        assert_eq!(actual_gas.params.distant_bounds, Vec4::ZERO);
        assert!(actual_gas.distant_edits.is_empty());
        let actual_far = app.world().resource::<Distant>();
        assert!(actual_far.job.is_none());
        assert!(actual_far.dirty.is_empty());
    }
}
