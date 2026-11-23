//! Opt-in native inspector sequence witness for the fixed screen-space unit card.
use super::*;

#[derive(Resource, Default)]
pub(crate) struct Sequence {
    pub enabled: bool,
    pub ready: bool,
    clock: f32,
    event: usize,
    shot: usize,
    wait: usize,
    original: Option<usize>,
    records: Vec<String>,
}
impl Sequence {
    pub fn new(enabled: bool) -> Self { Self { enabled, ..default() } }
    pub fn capture(&mut self, dir: &str, state: &State, commands: &mut Commands, exit: &mut MessageWriter<AppExit>) {
        self.ready = true;
        let samples = [(0.10, "00-selected"), (0.45, "01-ranges"), (0.95, "02-switch"), (1.40, "03-deselected")];
        if let Some((at, name)) = samples.get(self.shot) {
            if self.clock >= *at {
                commands.spawn(Screenshot::primary_window()).observe(save_to_disk(format!("{dir}/{name}.png")));
                self.records.push(format!("{name}\t{:.4}\t{:?}\t{}", self.clock, state.inspected, state.visible));
                self.shot += 1;
            }
        } else {
            self.wait += 1;
            if self.wait == 25 {
                std::fs::write(
                    format!("{dir}/inspector-sequence.tsv"),
                    format!("stage\tclock\tactor\tvisible\n{}\n", self.records.join("\n")),
                ).unwrap();
                exit.write(AppExit::Success);
            }
        }
    }
}
pub(crate) fn drive(
    mut sequence: ResMut<Sequence>,
    time: Res<Time>,
    mut state: ResMut<State>,
    mut edit: ResMut<Workshop>,
    scene: Res<Scene>,
    mut controls: Query<(&Part, &mut Interaction)>,
) {
    if !sequence.enabled || !sequence.ready { return; }
    if sequence.original.is_none() { sequence.original = edit.controlled; }
    sequence.clock += time.delta_secs().min(0.1);
    state.enabled = true;
    for (_, mut i) in &mut controls { *i = Interaction::None; }
    let events = [0.30, 0.80, 1.25];
    if let Some(&at) = events.get(sequence.event) {
        if sequence.clock >= at {
            match sequence.event {
                0 => {
                    for (p, mut i) in &mut controls {
                        if *p == Part::Command(Action::Ranges) { *i = Interaction::Pressed; }
                    }
                }
                1 => {
                    edit.controlled = scene.sim.units.iter().enumerate().find_map(|(id, u)| {
                        (Some(id) != sequence.original && u.status.alive && scene.sim.allied(id)).then_some(id)
                    });
                    edit.selected_units = edit.controlled.into_iter().collect();
                }
                _ => {
                    edit.controlled = None;
                    edit.selected_units.clear();
                }
            }
            sequence.event += 1;
        }
    }
}
