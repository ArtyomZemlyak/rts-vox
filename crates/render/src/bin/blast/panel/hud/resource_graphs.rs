//! Quiet resource history. Samples follow simulation ticks, never wall-clock animation.
use super::super::super::ui_snapshot::UiSnapshot;
use super::*;

const POINTS: usize = 48;
const WIDTH: f32 = 120.;
const HEIGHT: f32 = 10.;
const PERIOD: u32 = sim_core::TICKS_PER_SECOND as u32 / 4;

#[derive(Component)]
pub(crate) struct Trace {
    kind: usize,
    index: usize,
    fill: bool,
}

pub(crate) struct History {
    values: [[Option<f64>; 2]; POINTS],
    len: usize,
    head: usize,
    last: Option<(u64, u32)>,
}
impl Default for History {
    fn default() -> Self {
        Self {
            values: [[None; 2]; POINTS],
            len: 0,
            head: 0,
            last: None,
        }
    }
}
impl History {
    fn observe(&mut self, generation: u64, tick: u32, value: [Option<f64>; 2]) -> bool {
        if self.last.is_some_and(|(g, t)| g != generation || tick < t) {
            *self = Self::default();
        }
        if self
            .last
            .is_some_and(|(_, t)| tick.saturating_sub(t) < PERIOD)
        {
            return false;
        }
        self.values[self.head] = value;
        self.head = (self.head + 1) % POINTS;
        self.len = (self.len + 1).min(POINTS);
        self.last = Some((generation, tick));
        true
    }
    fn value(&self, index: usize, kind: usize) -> Option<f64> {
        if index < POINTS - self.len {
            return None;
        }
        let oldest = (self.head + POINTS - self.len) % POINTS;
        self.values[(oldest + index - (POINTS - self.len)) % POINTS][kind]
    }
    fn bounds(&self, kind: usize) -> (f64, f64) {
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for index in 0..POINTS {
            if let Some(value) = self.value(index, kind) {
                low = low.min(value);
                high = high.max(value);
            }
        }
        if !low.is_finite() {
            return (0., 1.);
        }
        // Do not turn tiny changes or a constant resource level into dramatic spikes.
        let span = (high - low).max(high.abs().max(low.abs()) * 0.01).max(1.);
        let middle = (low + high) * 0.5;
        (middle - span * 0.65, middle + span * 0.65)
    }
}

pub(super) fn build(p: &mut ChildSpawnerCommands, kind: usize) {
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            bottom: px(2),
            width: px(WIDTH),
            height: px(HEIGHT),
            overflow: Overflow::clip(),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        let ink = if kind == 0 {
            theme::INSTRUMENT
        } else {
            theme::AMBER
        };
        for index in 0..POINTS - 1 {
            for fill in [true, false] {
                p.spawn((
                    Trace { kind, index, fill },
                    Node {
                        display: Display::None,
                        position_type: PositionType::Absolute,
                        ..default()
                    },
                    UiTransform::default(),
                    BackgroundColor(ink.with_alpha(if fill { 0.055 } else { 0.34 })),
                    Pickable::IGNORE,
                ));
            }
        }
    });
}

pub fn refresh(
    snapshot: Res<UiSnapshot>,
    mut history: Local<History>,
    mut traces: Query<(&Trace, &mut Node, &mut UiTransform)>,
) {
    let Some(view) = snapshot.view.as_ref() else {
        return;
    };
    let values = [
        snapshot.matter_total.map(|(held, _)| held as f64),
        Some(snapshot.energy_total.0 as f64 - snapshot.energy_total.1 as f64),
    ];
    if !history.observe(view.generation, view.tick, values) {
        return;
    }
    let bounds = [history.bounds(0), history.bounds(1)];
    let step = WIDTH / (POINTS - 1) as f32;
    for (trace, mut node, mut transform) in &mut traces {
        let pair = history
            .value(trace.index, trace.kind)
            .zip(history.value(trace.index + 1, trace.kind));
        let Some((a, b)) = pair else {
            if node.display != Display::None {
                node.display = Display::None;
            }
            continue;
        };
        if node.display != Display::Flex {
            node.display = Display::Flex;
        }
        let (low, high) = bounds[trace.kind];
        let y =
            |v: f64| 1. + (1. - ((v - low) / (high - low)).clamp(0., 1.) as f32) * (HEIGHT - 2.);
        let (ya, yb) = (y(a), y(b));
        let x = trace.index as f32 * step;
        let (left, top, width, height, angle) = if trace.fill {
            (x, ya.min(yb), step, HEIGHT - ya.min(yb), 0.)
        } else {
            let length = step.hypot(yb - ya);
            (
                x + (step - length) * 0.5,
                (ya + yb) * 0.5 - 0.5,
                length,
                1.,
                (yb - ya).atan2(step),
            )
        };
        if node.left != px(left) {
            node.left = px(left);
        }
        if node.top != px(top) {
            node.top = px(top);
        }
        if node.width != px(width) {
            node.width = px(width);
        }
        if node.height != px(height) {
            node.height = px(height);
        }
        let rotation = Rot2::radians(angle);
        if transform.rotation != rotation {
            transform.rotation = rotation;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_samples_real_ticks_freezes_and_resets_without_invented_points() {
        let mut h = History::default();
        assert!(h.observe(1, 0, [Some(100.), Some(20.)]));
        assert!(!h.observe(1, 0, [Some(900.), Some(-20.)]));
        assert!(!h.observe(1, PERIOD - 1, [Some(900.), Some(-20.)]));
        assert_eq!(h.len, 1);
        assert_eq!(h.value(POINTS - 1, 0), Some(100.));
        assert!(h.observe(1, PERIOD * 10, [Some(80.), Some(-20.)]));
        assert_eq!(h.len, 2, "a missed interval is not fabricated history");
        for n in 11..100 {
            h.observe(1, n * PERIOD, [Some(n as f64), Some(-1.)]);
        }
        assert_eq!(h.len, POINTS);
        assert_eq!(h.value(0, 0), Some(52.));
        assert_eq!(h.value(POINTS - 1, 0), Some(99.));
        assert!(h.observe(2, 0, [None, Some(0.)]));
        assert_eq!(h.len, 1);
        assert_eq!(h.value(POINTS - 2, 0), None);
        assert_eq!(h.value(POINTS - 1, 0), None);
        h.observe(2, PERIOD, [Some(1.), Some(0.)]);
        assert!(h.observe(2, 0, [Some(2.), Some(0.)]));
        assert_eq!(h.len, 1, "rewinding the simulation starts a new history");
        let (low, high) = h.bounds(1);
        assert!(low.is_finite() && high > low);
    }
}
