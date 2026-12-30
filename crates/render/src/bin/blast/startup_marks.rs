//! Bounded, opt-in landmarks. Never request a pipeline or delay a frame.
use super::*;

#[path = "startup_marks/pipelines.rs"]
mod pipelines;
use bevy::ecs::schedule::common_conditions::run_once;
use bevy::render::render_resource::PipelineCache;
use bevy::render::renderer::{RenderGraph, RenderGraphSystems};
use bevy::render::{Render, RenderApp, RenderSystems};

fn sample(n: &mut u16) -> bool {
    *n = n.saturating_add(1);
    matches!(*n, 1..=4 | 8 | 12 | 16 | 24 | 32 | 64)
}

pub(super) fn install(app: &mut App, boot: StartupClock) {
    app.insert_resource(boot)
        .add_systems(
            Update,
            (
                (move || boot.record("input")).before(frontend::input).run_if(run_once),
                (move || boot.record("advanced"))
                    .after(advance)
                    .before(panel::scenario_progress)
                    .run_if(run_once),
            ),
        )
        .add_systems(
            PostUpdate,
            (
                (move || boot.record("rocks"))
                    .after(range_landscape::publish)
                    .before(range_woods::publish)
                    .run_if(run_once),
                (move || boot.record("woods"))
                    .after(range_woods::publish)
                    .before(range_scrub::publish)
                    .run_if(run_once),
            ),
        )
        .add_systems(
            Last,
            move |mut round: Local<u32>,
                  mut seen: Local<u8>,
                  scene: Res<Scene>,
                  gas: Res<GasInput>,
                  stream: Res<streaming::Streaming>,
                  catalog: Option<Res<construction::Catalog>>| {
                if *seen & 16 != 0 {
                    return;
                }
                *round = round.saturating_add(1);
                // Also cover an active --load or an interactive menu. The
                // original camera-route markers are for paused routes only.
                for (flag, name, ready) in [
                    (1u8, "gas", gas.ready.load(Ordering::Relaxed)),
                    (2, "catalog", catalog.as_ref().is_none_or(|c| c.capture_ready())),
                    (4, "distant", gas.params.distant.w >= 0.5),
                    (8, "sim-frame", scene.frame > 0),
                    (16, "capture-request", scene.captured > 0),
                ] {
                    if ready && *seen & flag == 0 {
                        *seen |= flag;
                        boot.record(&format!("main-{}-{name} streaming={}", *round, stream.loading()));
                    }
                }
                if scene.out.is_none() && *seen & 3 == 3 {
                    *seen |= 16;
                }
            },
        );

    let sync = app.get_added_plugins::<bevy::render::RenderPlugin>()
        .first().map(|plugin| plugin.synchronous_pipeline_compilation);
    let Some(render) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render.init_resource::<pipelines::Probe>();
    render.add_systems(bevy::render::RenderStartup, pipelines::device_info(sync));
    let stamp = move |label: &'static str| {
        move |mut round: Local<u16>| {
            if sample(&mut round) {
                boot.record(&format!("render-{}-{label}", *round));
            }
        }
    };
    let measured = move |label: &'static str| {
        move |mut round: Local<u16>, cache: Res<PipelineCache>, mut probe: ResMut<pipelines::Probe>| {
            if sample(&mut round) {
                boot.record(&format!("render-{}-{label}", *round));
                probe.mark(*round, label, &cache);
            }
        }
    };
    render.add_systems(
        Render,
        (
            stamp("begin").before(RenderSystems::ExtractCommands),
            stamp("assets").after(RenderSystems::PrepareAssets).before(RenderSystems::PrepareMeshes),
            measured("specialized").after(RenderSystems::Specialize).before(RenderSystems::PrepareViews),
            measured("prepared").after(RenderSystems::Prepare).before(RenderSystems::Render),
            stamp("end").after(RenderSystems::PostCleanup),
        ),
    );
    // In Bevy 0.19 process_pipeline_queue_system runs in Render just before
    // render_system, whose first operation is to run the graph. This interval
    // includes scheduler overhead. It is not a GPU timer.
    render.add_systems(
        RenderGraph,
        (move |mut round: Local<u16>, cache: Res<PipelineCache>, mut probe: ResMut<pipelines::Probe>| {
            if sample(&mut round) {
                boot.record(&format!(
                    "render-{}-graph pipelines={} waiting={}",
                    *round,
                    cache.pipelines().count(),
                    cache.waiting_pipelines().count()
                ));
                probe.mark(*round, "graph", &cache);
            }
        })
        .before(RenderGraphSystems::Begin),
    );
}
