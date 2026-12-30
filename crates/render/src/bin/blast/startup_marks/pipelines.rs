//! Passive samples for RTS_VOX_PROFILE_START=1. The renderer is the sole
//! owner of queue processing. Never flush it to take a measurement.
use bevy::{
    prelude::{Res, Resource},
    render::{
        render_resource::{CachedPipelineState, PipelineCache, PipelineDescriptor, WgpuFeatures},
        renderer::{RenderAdapter, RenderAdapterInfo, RenderDevice},
    },
    shader::{ShaderCacheError, ShaderDefVal},
    tasks::{AsyncComputeTaskPool, ComputeTaskPool},
};
use std::{collections::{BTreeMap, HashSet}, time::Instant};

pub(super) fn device_info(sync: Option<bool>) -> impl Fn(Res<RenderAdapterInfo>, Res<RenderDevice>, Res<RenderAdapter>) {
    move |info: Res<RenderAdapterInfo>, device: Res<RenderDevice>, adapter: Res<RenderAdapter>| {
        eprintln!(
            "BOOT_RENDER backend={:?} sync_requested={} compute={} async_compute={} cache_adapter={} cache_device={}",
            info.backend,
            sync.map_or("unknown", |v| if v { "true" } else { "false" }),
            ComputeTaskPool::try_get().map_or(0, |p| p.thread_num()),
            AsyncComputeTaskPool::try_get().map_or(0, |p| p.thread_num()),
            adapter.features().contains(WgpuFeatures::PIPELINE_CACHE),
            device.features().contains(WgpuFeatures::PIPELINE_CACHE),
        );
    }
}

// Process time, not the calling thread. Render and RenderGraph systems can
// run on different workers. Includes simultaneous main-app and driver jobs
// executing in this process. No counters are compared across processes.
#[cfg(windows)]
fn cpu_us() -> Option<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime { low: u32, high: u32 }
    impl FileTime {
        fn ticks(&self) -> u64 { (u64::from(self.high) << 32) | u64::from(self.low) }
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetProcessTimes(
            handle: *mut std::ffi::c_void, created: *mut FileTime, exited: *mut FileTime,
            kernel: *mut FileTime, user: *mut FileTime,
        ) -> i32;
    }
    let [mut created, mut exited, mut kernel, mut user]: [FileTime; 4] = std::array::from_fn(|_| FileTime::default());
    // SAFETY: the process pseudo-handle is valid in this process and must
    // not be closed. All four FILETIME outputs are live and disjoint.
    let ok = unsafe {
        GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user)
    };
    if ok == 0 { return None; }
    Some(kernel.ticks().checked_add(user.ticks())? / 10)
}

#[cfg(not(windows))]
fn cpu_us() -> Option<u64> { None }

#[derive(Default)]
struct Census {
    published: usize,
    ready: usize,
    creating: usize,
    queued: usize,
    blocked: usize,
    failed: usize,
    waiting_ok: usize,
}

impl Census {
    fn add(&mut self, state: &CachedPipelineState, waiting: bool) {
        self.published += 1;
        match state {
            CachedPipelineState::Ok(_) => {
                self.ready += 1;
                self.waiting_ok += usize::from(waiting);
            }
            CachedPipelineState::Creating(_) => self.creating += 1,
            CachedPipelineState::Queued => self.queued += 1,
            CachedPipelineState::Err(ShaderCacheError::ShaderNotLoaded(_)
                | ShaderCacheError::ShaderImportNotYetAvailable) => self.blocked += 1,
            CachedPipelineState::Err(_) => self.failed += 1,
        }
    }
}

// Hypothesis only. ShaderCache keys keep the exact definition order.
// Compare a second representation without changing the submitted shader.
// Never merge same-name definitions that disagree in type or value.
fn canonical(defs: &[ShaderDefVal]) -> Option<Vec<&ShaderDefVal>> {
    fn name(d: &ShaderDefVal) -> &str {
        match d {
            ShaderDefVal::Bool(k, _) | ShaderDefVal::Int(k, _) | ShaderDefVal::UInt(k, _) => k,
        }
    }
    let mut out: Vec<_> = defs.iter().collect();
    out.sort_unstable_by(|a, b| name(a).cmp(name(b)));
    out.dedup();
    (!out.windows(2).any(|p| name(p[0]) == name(p[1]))).then_some(out)
}

fn same_descriptor(a: &PipelineDescriptor, b: &PipelineDescriptor) -> bool {
    use PipelineDescriptor::{ComputePipelineDescriptor as Compute, RenderPipelineDescriptor as Draw};
    match (a, b) {
        (Draw(a), Draw(b)) => a == b,
        (Compute(a), Compute(b)) => a == b,
        _ => false,
    }
}

// Labels are supplied by plugins. Limit the number and length printed.
// The counts are requests published, not individual compile durations.
fn top_labels(labels: BTreeMap<&str, usize>) -> String {
    let mut counts: Vec<_> = labels.into_iter().collect();
    counts.sort_unstable_by_key(|&(label, count)| (std::cmp::Reverse(count), label));
    let mut output = Vec::new();
    for (label, count) in counts.into_iter().take(6) {
        let clean: String = label.chars().take(36)
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
            .collect();
        output.push(format!("{clean}:{count}"));
    }
    if output.is_empty() { "-".into() } else { output.join(",") }
}

#[derive(Default, Resource)]
pub(super) struct Probe {
    previous: Option<(u16, Instant, Option<u64>)>,
    published: usize,
}

impl Probe {
    pub(super) fn mark(&mut self, frame: u16, mark: &'static str, cache: &PipelineCache) {
        use PipelineDescriptor::{ComputePipelineDescriptor as Compute, RenderPipelineDescriptor as Draw};
        let end = Instant::now();
        let process = cpu_us();
        let baseline = self.previous.filter(|(n, _, _)| *n == frame && mark != "specialized");
        let wall_us = baseline.map_or(0, |(_, start, _)| end.duration_since(start).as_micros());
        let cpu = baseline.and_then(|(_, _, start)| process?.checked_sub(start?));
        let waiting: HashSet<_> = cache.waiting_pipelines().collect();
        let mut c = Census::default();
        let mut render = 0;
        let mut compute = 0;
        let mut stages = 0;
        let mut keys = HashSet::new();
        let mut labels = BTreeMap::new();
        let mut descriptors: Vec<&PipelineDescriptor> = Vec::new();
        let mut duplicates = 0;
        let count = cache.pipelines().count();
        let first = if count >= self.published { self.published } else { 0 };
        // Bound exact comparisons. A label or any other field difference
        // is a distinct descriptor. No normalization or unsafe reuse.
        let compare = count <= 384 && count > first;
        for (i, p) in cache.pipelines().enumerate() {
            c.add(&p.state, waiting.contains(&i));
            let label = match &p.descriptor {
                Draw(d) => {
                    render += 1;
                    stages += 1;
                    keys.insert((d.vertex.shader.id(), d.vertex.shader_defs.as_slice()));
                    if let Some(f) = &d.fragment {
                        stages += 1;
                        keys.insert((f.shader.id(), f.shader_defs.as_slice()));
                    }
                    d.label.as_deref()
                }
                Compute(d) => {
                    compute += 1;
                    stages += 1;
                    keys.insert((d.shader.id(), d.shader_defs.as_slice()));
                    d.label.as_deref()
                }
            };
            if i >= first {
                *labels.entry(label.unwrap_or("unnamed")).or_insert(0) += 1;
            }
            if compare {
                if descriptors.iter().any(|old| same_descriptor(old, &p.descriptor)) {
                    duplicates += 1;
                }
                descriptors.push(&p.descriptor);
            }
        }
        let exact = if compare { duplicates.to_string() } else { "-".into() };
        let equivalents = if compare {
            let mut groups = HashSet::new();
            let mut collisions = 0;
            for &(id, defs) in &keys {
                if let Some(sorted) = canonical(defs) {
                    if !groups.insert((id, sorted)) { collisions += 1; }
                }
            }
            collisions.to_string()
        } else { "-".into() };
        let cpu_us_text = cpu.map_or_else(|| "-".into(), |v| v.to_string());
        // The asynchronous case can continue for many frames. Preserve
        // the original startup sampler's cadence, without per-draw output.
        eprintln!(
            "BOOT_PIPE frame={frame} mark={mark} wall_us={wall_us} cpu_us={cpu_us_text} \
             published={} added={} render={render} compute={compute} ready={} creating={} \
             queued={} blocked={} failed={} waiting={} waiting_ok={} stages={stages} \
             module_keys={} order_candidates={equivalents} exact_duplicates={exact} labels={}",
            c.published, count - first, c.ready, c.creating, c.queued, c.blocked,
            c.failed, waiting.len(), c.waiting_ok, keys.len(), top_labels(labels),
        );
        self.published = count;
        self.previous = Some((frame, Instant::now(), cpu_us()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::render_resource::{ComputePipelineDescriptor, RenderPipelineDescriptor};

    #[test]
    fn boot_pipeline_retryable_import_is_not_a_compilation_failure() {
        let mut c = Census::default();
        c.add(&CachedPipelineState::Queued, true);
        c.add(&CachedPipelineState::Err(ShaderCacheError::ShaderImportNotYetAvailable), true);
        c.add(&CachedPipelineState::Err(ShaderCacheError::CreateShaderModule("invalid".into())), false);
        assert_eq!((c.published, c.queued, c.blocked, c.failed, c.ready, c.waiting_ok), (3, 1, 1, 1, 0, 0));
    }

    #[test]
    fn boot_pipeline_exact_descriptor_keeps_shader_definitions_and_entry_points() {
        let draw = PipelineDescriptor::RenderPipelineDescriptor(Box::new(RenderPipelineDescriptor::default()));
        let make = |entry, defs| PipelineDescriptor::ComputePipelineDescriptor(Box::new(
            ComputePipelineDescriptor { entry_point: entry, shader_defs: defs, ..Default::default() }
        ));
        let empty = make(None, vec![]);
        assert!(same_descriptor(&empty, &make(None, vec![])));
        assert!(!same_descriptor(&empty, &draw));
        assert!(!same_descriptor(&empty, &make(Some("other".into()), vec![])));
        assert!(!same_descriptor(&empty, &make(None, vec!["OTHER".into()])));
    }

    #[test]
    fn boot_pipeline_definition_order_never_merges_conflicting_values() {
        let a = [ShaderDefVal::from("A"), ShaderDefVal::from("B")];
        let b = [a[1].clone(), a[0].clone(), a[0].clone()];
        assert_eq!(canonical(&a), canonical(&b));
        assert!(canonical(&[a[0].clone(), ShaderDefVal::Bool("A".into(), false)]).is_none());
        assert!(canonical(&[a[0].clone(), ShaderDefVal::UInt("A".into(), 1)]).is_none());
    }

    #[test]
    fn boot_pipeline_labels_are_bounded_sorted_and_single_line() {
        let names = BTreeMap::from([("test label\n=a", 2), ("foo", 4), ("bar", 4)]);
        assert_eq!(top_labels(names), "bar:4,foo:4,test_label__a:2");
        assert_eq!(top_labels(BTreeMap::new()), "-");
    }
}
