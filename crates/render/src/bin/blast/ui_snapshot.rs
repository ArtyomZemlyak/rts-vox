//! Product bridge: all HUD consumers see the same completed publication.
//! Other terrain/geometry readers are migrated independently of this roster.
use super::*;
use sim_core::blast::read_model::{Inspection, Parameters, View};

#[derive(Resource, Default)]
pub(super) struct UiSnapshot {
    pub view: Option<View>,
    pub survey: panel::colony::guide::Survey,
    pub inspection: Option<Inspection>,
    pub parameters: Option<Parameters>,
    pub paused: bool,
    pub expedition: Option<expedition::Report>,
    pub fps: f32,
    pub power: u32,
    pub weapon: u8,
    pub step_us: u128,
    pub notice: String,
    pub crawler_cargo: Vec<Option<(u64, u64, bool, bool, u64, u64, &'static str)>>,
    pub base_cargo: Vec<Option<(u64, u64)>>,
    pub electric_support: Vec<u32>,
    pub loom: Vec<(usize, usize, u64)>,
    pub crucible: Vec<(u8, u8, u16, bool)>,
    pub energy_total: (u64, u64),
    pub matter_total: Option<(u64, u64)>,
    /// `(store_held, store_cap, cmd_held, cmd_cap, crawler_raw_held)` for HUD Mass hover pill.
    pub matter_breakdown: Option<(u64, u64, u64, u64, u64)>,
    pub matter_rate_per_sec: Option<i64>,
    pub(super) matter_rate_state: Option<(u64, u32, u64, f64)>,
    pub energy_local: Vec<Option<(u64, u64)>>,
    pub(super) energy_key: Option<(u64, u32, usize)>,
    pub unfinished: Vec<bool>,
}

const DISPLAY_MASS_UNIT: f64 = 100_000.0;
const MATTER_RATE_TAU_SECS: f64 = 2.0;

pub(super) fn update_matter_rate(
    state: &mut Option<(u64, u32, u64, f64)>,
    generation: u64,
    tick: u32,
    paused: bool,
    matter_total: Option<(u64, u64)>,
) -> Option<i64> {
    let Some((held, _)) = matter_total else {
        *state = None;
        return None;
    };
    match *state {
        None => {
            *state = Some((generation, tick, held, 0.0));
            Some(0)
        }
        Some((prev_gen, prev_tick, _, _)) if prev_gen != generation || tick < prev_tick => {
            *state = Some((generation, tick, held, 0.0));
            Some(0)
        }
        Some((_, prev_tick, prev_held, ema)) if tick > prev_tick => {
            let tps = (sim_core::TICKS_PER_SECOND as f64).max(1.0);
            let dt_sec = f64::from(tick - prev_tick) / tps;
            let delta_display = (held as i128 - prev_held as i128) as f64 / DISPLAY_MASS_UNIT;
            let inst_rate = delta_display / dt_sec;
            let alpha = 1.0 - (-dt_sec / MATTER_RATE_TAU_SECS).exp();
            let mut next_ema = ema + alpha * (inst_rate - ema);
            if next_ema.abs() < 0.05 {
                next_ema = 0.0;
            }
            *state = Some((generation, tick, held, next_ema));
            Some(next_ema.round() as i64)
        }
        Some((_, prev_tick, prev_held, ema)) => {
            if paused && held != prev_held {
                *state = Some((generation, prev_tick, held, ema));
            }
            Some(ema.round() as i64)
        }
    }
}

pub(super) fn publish(
    scene: Res<Scene>,
    mut panel: ResMut<panel::Panel>,
    readouts: Query<(), With<panel::Readout>>,
    knobs: Option<Res<knobs::Overrides>>,
    values: Query<(), With<knobs::SlotValue>>,
    mut output: ResMut<UiSnapshot>,
) {
    match &mut output.view {
        Some(view) => view.update(&scene.sim, scene.generation),
        None => output.view = Some(View::new(&scene.sim, scene.generation)),
    }
    output.survey.publish(&scene);
    // A queued replay binds after its layout commits. An unrelated load/reset
    // has no such launch and must not keep another world's goals or markers.
    if !panel.battle_launch
        && panel
            .mission
            .as_ref()
            .is_some_and(|mission| !mission.belongs_to(scene.generation))
    {
        panel.mission = None;
        panel.briefing.clear();
    }
    if let (Some(mission), Some(view)) = (&mut panel.mission, &output.view) {
        mission.update(view);
    }
    // Hidden diagnostics must not scan the entire debris history every frame.
    if panel.drawer == 5 && !readouts.is_empty() {
        match &mut output.inspection {
            Some(view) => view.update(&scene.sim, scene.generation),
            None => output.inspection = Some(Inspection::new(&scene.sim, scene.generation)),
        }
    } else {
        output.inspection = None;
    }
    if knobs.is_some_and(|o| o.open) && !values.is_empty() {
        match &mut output.parameters {
            Some(view) => view.update(&scene.sim, scene.generation, knobs::material_ids()),
            None => {
                output.parameters = Some(Parameters::new(
                    &scene.sim,
                    scene.generation,
                    knobs::material_ids(),
                ))
            }
        }
    } else {
        output.parameters = None;
    }
    output.paused = scene.paused;
    output.expedition = expedition::Report::read(&scene.sim);
    output.fps = scene.fps;
    output.power = scene.power;
    output.weapon = panel::weapon_of(&scene);
    output.step_us = scene.step_us;
    output.notice.clone_from(&scene.notice);
    let store_pair = scene.sim.side_store(true);
    let mut cmd_held = 0u64;
    let mut cmd_cap = 0u64;
    let mut crawler_raw = 0u64;
    for (id, u) in scene.sim.units.iter().enumerate() {
        if !u.status.alive || !scene.sim.allied(id) || scene.sim.unit_under_construction(id) {
            continue;
        }
        if u.kind == RangeUnitKind::Commander {
            if let Some((th, tc)) = scene.sim.tank_fill(id) {
                cmd_held = cmd_held.saturating_add(th);
                cmd_cap = cmd_cap.saturating_add(tc);
            }
        } else if u.kind == RangeUnitKind::Crawler {
            if let Some((th, _)) = scene.sim.tank_fill(id) {
                crawler_raw = crawler_raw.saturating_add(th);
            }
        }
    }
    output.matter_total =
        store_pair.map(|(sh, sc)| (sh.saturating_add(cmd_held), sc.saturating_add(cmd_cap)));
    output.matter_breakdown =
        store_pair.map(|(sh, sc)| (sh, sc, cmd_held, cmd_cap, crawler_raw));
    let matter_total = output.matter_total;
    output.matter_rate_per_sec = update_matter_rate(
        &mut output.matter_rate_state,
        scene.generation,
        scene.sim.tick,
        scene.paused,
        matter_total,
    );
    let energy_key = (scene.generation, scene.sim.tick, scene.sim.units.len());
    // Rendering can run ten times per simulation tick. The graph depends on
    // simulation state, so reuse it between ticks while still reflecting
    // paused editor/command changes immediately.
    if scene.paused || output.energy_key != Some(energy_key) {
        output.energy_total = scene.sim.construction_energy(true);
        output.energy_local = scene.sim.construction_power_networks();
        output.unfinished = (0..scene.sim.units.len()).map(|id| scene.sim.unit_under_construction(id)).collect();
        output.energy_key = Some(energy_key);
    }
    output.crawler_cargo.clear();
    output
        .crawler_cargo
        .extend(scene.sim.units.iter().enumerate().map(|(i, u)| {
            matches!(u.kind, RangeUnitKind::Crawler | RangeUnitKind::Commander)
                .then(|| {
                    scene.sim.tank_fill(i).map(|(held, cap)| {
                        let (stored, limit) =
                            scene.sim.side_store(scene.sim.allied(i)).unwrap_or((0, 0));
                        let mode = match scene.sim.battle.actors.get(i).map(|a| a.order) {
                            Some(sim_core::blast::battle::Order::Dig(_)) => "БУРЕНИЕ",
                            Some(sim_core::blast::battle::Order::Reclaim(_)) => "СБОР ОБЛОМКОВ",
                            Some(sim_core::blast::battle::Order::Build(_)) => "СТРОИТЕЛЬСТВО",
                            Some(sim_core::blast::battle::Order::Repair(_)) => "РЕМОНТ",
                            _ => "ОЖИДАНИЕ",
                        };
                        (
                            held,
                            cap,
                            scene.sim.hauling(i),
                            u.status.weapon && u.status.engine,
                            stored,
                            limit,
                            mode,
                        )
                    })
                })
                .flatten()
        }));
    output.base_cargo.clear();
    output
        .base_cargo
        .extend(scene.sim.units.iter().enumerate().map(|(i, u)| {
            matches!(
                u.kind,
                RangeUnitKind::Base
                    | RangeUnitKind::GrebenStorage
                    | RangeUnitKind::KilFactoryT1
                    | RangeUnitKind::KilFactoryT2
                    | RangeUnitKind::KilFactoryT3
                    | RangeUnitKind::KilFactoryT4
            )
            .then(|| scene.sim.side_store(scene.sim.allied(i)))
            .flatten()
        }));
    output.loom.clear();
    output.loom.extend(scene.sim.units.iter().enumerate().map(|(i, u)| {
        if u.kind != modding::range::RangeUnitKind::PryahaT4 { return (0, 0, 0); }
        let [a, b] = scene.sim.pryaha_links(i);
        (a.len(), b.len(), scene.sim.unit_energy_generation(i))
    }));
    output.crucible.clear();
    output.crucible.extend(scene.sim.units.iter().enumerate().map(|(i, u)| {
        if u.kind != modding::range::RangeUnitKind::KupelT4 {
            return (0, 0, 0, false);
        }
        let bells = scene.sim.kupel_bells(i).into_iter().filter(|&b| b).count() as u8;
        let targets = scene.sim.kupel_targets(i).len() as u8;
        let (scrap, crawlers, feed) = scene.sim.kupel_sources(i);
        let sources = (scrap + crawlers).min(u16::MAX as usize) as u16;
        (bells, targets, sources, feed)
    }));
    output.electric_support.clear();
    output
        .electric_support
        .extend((0..scene.sim.units.len()).map(|i| scene.sim.electric_support_count(i)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matter_rate_ema_tracks_inflow_drain_and_resets_across_generations() {
        let mut state = None;
        assert_eq!(update_matter_rate(&mut state, 1, 0, false, None), None);
        assert!(state.is_none());

        let tps = sim_core::TICKS_PER_SECOND as u32;
        assert_eq!(
            update_matter_rate(&mut state, 1, 0, false, Some((10_000_000, 50_000_000))),
            Some(0)
        );
        // Same simulation tick across multiple render frames keeps the smoothed rate unchanged.
        assert_eq!(
            update_matter_rate(&mut state, 1, 0, false, Some((10_000_000, 50_000_000))),
            Some(0)
        );

        // Steady +24/s inflow (+2_400_000 raw mass per second) converges toward +24.
        let mut held = 10_000_000u64;
        let mut rate = Some(0);
        for sec in 1..=10 {
            held += 2_400_000;
            rate = update_matter_rate(&mut state, 1, sec * tps, false, Some((held, 50_000_000)));
        }
        assert_eq!(rate, Some(24));

        // Steady -12/s drain (-1_200_000 raw mass per second) converges toward -12.
        for sec in 11..=24 {
            held -= 1_200_000;
            rate = update_matter_rate(&mut state, 1, sec * tps, false, Some((held, 50_000_000)));
        }
        assert_eq!(rate, Some(-12));

        // Generation reset or tick rewind zeroes the rate immediately.
        assert_eq!(
            update_matter_rate(&mut state, 2, 0, false, Some((5_000_000, 50_000_000))),
            Some(0)
        );
    }
}
