//! A surface-relative plan and a west-to-east section of the *same* sampled
//! columns as the field mesh. No raycasts or world reads from either chart.
use super::*;
use bevy::ui::RelativeCursorPosition;

#[path = "plot.rs"]
mod plot;
#[path = "scope_ui.rs"]
mod ui;
pub(crate) use ui::refresh;
pub(crate) use ui::{build, card_width, subtitle, Scope};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Slice {
    #[default]
    All,
    Top,
    Mid,
    Deep,
}

impl Slice {
    const TABS: [Self; 4] = [Self::All, Self::Top, Self::Mid, Self::Deep];
    const LEVELS: [Self; 3] = [Self::Top, Self::Mid, Self::Deep];

    pub(crate) fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "all" => Self::All,
            "top" => Self::Top,
            "mid" => Self::Mid,
            "deep" => Self::Deep,
            _ => return None,
        })
    }

    fn step(self, delta: i32) -> Self {
        Self::TABS[(self as i32 + delta).rem_euclid(Self::TABS.len() as i32) as usize]
    }

    pub(super) fn includes(self, layers: u8) -> bool {
        self == Self::All || layers & (1 << self as u8) != 0
    }

    fn name(self) -> &'static str {
        match self {
            Self::All => "Все",
            Self::Top => "Верх",
            Self::Mid => "Середина",
            Self::Deep => "Глубина",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Column {
    pub dist: f32,
    pub surface: i32,
    pub bands: [BandSpan; 3],
}

impl Column {
    // Layer number is a material id ordering, never a depth ordering.
    fn ordered(self) -> impl Iterator<Item = (u16, BandSpan)> {
        let mut beds = std::array::from_fn::<_, 3, _>(|i| (LAYER_MATS[i], self.bands[i]));
        beds.sort_unstable_by_key(|(mat, bed)| (self.surface - bed.y_hi, *mat));
        beds.into_iter().filter(|(_, bed)| bed.count >= COHERENT)
    }
}

pub(super) struct Grid {
    side: usize,
    step: i32,
    // Three equally high depth bands. Round upwards to whole metres, so
    // changing slope cannot make the final part of a seam disappear.
    interval: i32,
    columns: Vec<Option<Column>>,
}

impl Grid {
    pub(super) fn new(side: usize, step: i32) -> Self {
        Self {
            side,
            step,
            interval: 10,
            columns: vec![None; side * side],
        }
    }

    pub(super) fn record(&mut self, i: usize, dist: f32, surface: i32, bands: [BandSpan; 3]) {
        for bed in bands.iter().filter(|b| b.count >= COHERENT) {
            self.interval = self.interval.max(((surface - bed.y_lo + 29) / 30) * 10);
        }
        self.columns[i] = Some(Column {
            dist,
            surface,
            bands,
        });
    }

    pub(super) fn column(&self, i: usize) -> Option<&Column> {
        self.columns.get(i)?.as_ref()
    }

    fn offset(&self, i: usize) -> [i32; 2] {
        [i % self.side, i / self.side].map(|n| (n as i32 - (self.side / 2) as i32) * self.step)
    }

    fn nearest(&self, offset: [i32; 2]) -> Option<usize> {
        let [x, z] =
            offset.map(|n| (n as f32 / self.step as f32).round() as i32 + (self.side / 2) as i32);
        (x >= 0 && z >= 0 && x < self.side as i32 && z < self.side as i32)
            .then(|| z as usize * self.side + x as usize)
    }

    fn level(&self, depth: i32) -> Slice {
        Slice::LEVELS[(depth / self.interval).clamp(0, 2) as usize]
    }

    /// Intersect half-open depth intervals [top, bottom), both measured
    /// down from the local terrain. A bed crossing a cut belongs to both.
    pub(super) fn layers(&self, surface: i32, bed: BandSpan) -> u8 {
        if bed.count < COHERENT {
            return 0;
        }
        let mut mask = 0;
        for (i, slice) in Slice::LEVELS.into_iter().enumerate() {
            let from = i as i32 * self.interval;
            if surface - bed.y_hi < from + self.interval && surface - bed.y_lo > from {
                mask |= 1 << slice as u8;
            }
        }
        mask
    }
}

pub(super) struct Probe {
    grid: Grid,
    revision: u64,
    pub slice: Slice,
    // None follows the recommended quarry; manual picks stay in world units
    // when calibration changes the sample pitch from 3.2 to 4 metres.
    manual: Option<[i32; 2]>,
}

impl Probe {
    pub(super) fn new(grid: Grid) -> Self {
        Self {
            grid,
            revision: 0,
            slice: Slice::All,
            manual: None,
        }
    }

    pub(super) fn replace_grid(&mut self, grid: Grid) {
        self.grid = grid;
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn contains(&self, slice: Slice, hot: HotspotSample) -> bool {
        slice.includes(self.grid.layers(
            hot.surface_y,
            BandSpan {
                y_hi: hot.ore_hi,
                y_lo: hot.ore_lo,
                count: hot.ore_vox as u16,
            },
        ))
    }
}

#[derive(Clone, Copy)]
struct View<'a> {
    grid: &'a Grid,
    clear: f32,
    reveal: f32,
    peak: Option<usize>,
    focus: Option<usize>,
    slice: Slice,
    calibrated: bool,
}

impl<'a> View<'a> {
    fn new(b: &'a GeoBeacon) -> Self {
        let grid = &b.scope.grid;
        let mut view = Self {
            grid,
            clear: b.clear_radius_f,
            reveal: b.reveal_r,
            peak: None,
            focus: None,
            slice: b.scope.slice,
            calibrated: b.is_calibrated_t2(),
        };
        let visible = |d| grid.nearest(d).filter(|&i| view.visible(i).is_some());
        let peak = b
            .hotspot
            .and_then(|h| visible([h.xz[0] - b.pos[0], h.xz[1] - b.pos[2]]));
        let focus = match b.scope.manual {
            Some(d) => visible(d),
            None => peak.or_else(|| visible([0, 0])),
        };
        view.peak = peak;
        view.focus = focus;
        view
    }

    fn visible(self, i: usize) -> Option<&'a Column> {
        self.grid.column(i).filter(|c| c.dist <= self.reveal)
    }

    // Keep a steady reading between pulses. Use exactly the field's static
    // dropout pattern, including when effects are reduced to zero.
    fn beds(self, i: usize, mut col: Column) -> impl Iterator<Item = (u16, BandSpan)> {
        let edge = (self.grid.side / 2) as f32 * self.grid.step as f32;
        let atten = smoothstep(self.clear, edge, col.dist);
        if atten > 0.02 {
            let [x, z] = self.grid.offset(i).map(|d| d / self.grid.step);
            for (layer, bed) in col.bands.iter_mut().enumerate() {
                if dropped_signal(atten, stratum_noise(x, z, layer)) {
                    *bed = BandSpan::default();
                }
            }
        }
        col.ordered()
    }

    fn row(self) -> usize {
        self.focus
            .map_or(self.grid.side / 2, |i| i / self.grid.side)
    }

    fn pick(self, chart: Chart, cursor: &RelativeCursorPosition) -> Option<(usize, Slice)> {
        // Bevy already accounted for UiScale, DPI, borders and clipping.
        if !cursor.cursor_over() {
            return None;
        }
        let uv = cursor.normalized? + Vec2::splat(0.5);
        if !uv.is_finite() || uv.min_element() < 0.0 || uv.max_element() >= 1.0 {
            return None;
        }
        let side = self.grid.side;
        let x = (uv.x * side as f32) as usize;
        let (row, slice) = match chart {
            Chart::Plan => ((uv.y * side as f32) as usize, self.slice),
            Chart::Section => (self.row(), Slice::LEVELS[(uv.y * 3.0) as usize]),
        };
        let i = row * side + x;
        self.visible(i).map(|_| (i, slice))
    }
}

#[derive(Component, Clone, Copy)]
pub(crate) enum Chart {
    Plan,
    Section,
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    Filter(Slice),
    Peak,
}

pub(crate) fn step_depth(geo: &mut GeoScanState, keys: &mut ButtonInput<KeyCode>) -> bool {
    let mut stepped = false;
    for (key, step) in [(KeyCode::PageUp, -1), (KeyCode::PageDown, 1)] {
        if !keys.just_pressed(key) {
            continue;
        }
        let Some(b) = geo.beacons.iter_mut().find(|b| Some(b.id) == geo.selected_beacon) else {
            return false;
        };
        b.scope.slice = b.scope.slice.step(step);
        keys.clear_just_pressed(key);
        stepped = true;
    }
    stepped
}

pub(crate) fn input(
    geo: &mut GeoScanState,
    keys: &mut ButtonInput<KeyCode>,
    shortcuts: bool,
    charts: &Query<(&Chart, &Interaction, &RelativeCursorPosition)>,
    controls: &Query<(&Control, &Interaction), Changed<Interaction>>,
) {
    if shortcuts {
        step_depth(geo, keys);
    }
    let Some(b) = geo
        .beacons
        .iter_mut()
        .find(|b| Some(b.id) == geo.selected_beacon)
    else {
        return;
    };
    for (control, interaction) in controls {
        if *interaction != Interaction::Pressed {
            continue;
        }
        match *control {
            Control::Filter(slice) => b.scope.slice = slice,
            Control::Peak => {
                b.scope.manual = None;
                b.scope.slice = Slice::All;
            }
        }
    }
    for (&chart, interaction, cursor) in charts {
        if *interaction == Interaction::Pressed {
            if let Some((i, slice)) = View::new(b).pick(chart, cursor) {
                b.scope.manual = Some(b.scope.grid.offset(i));
                b.scope.slice = slice;
            }
        }
    }
}

pub(super) fn draw_cursor(giz: &mut Gizmos, b: &GeoBeacon) {
    let view = View::new(b);
    let Some(focus) = view.focus else { return };
    let grid = view.grid;
    let above = |i| {
        let column = view.visible(i)?;
        let [dx, dz] = grid.offset(i);
        Some(Vec3::new(
            (b.pos[0] + dx) as f32,
            column.surface as f32 + 1.6,
            (b.pos[2] + dz) as f32,
        ))
    };
    // Broken line on the surface, matching the cross-section in the panel.
    // Never bridge an unsampled building, the map edge or the pulse front.
    let first = view.row() * grid.side;
    for i in first..first + grid.side - 1 {
        if let (Some(a), Some(z)) = (above(i), above(i + 1)) {
            giz.line(a, a.lerp(z, 0.62), theme::TEXT.with_alpha(0.74));
        }
    }
    if let Some(point) = above(focus) {
        draw_diamond(giz, point, grid.step as f32 * 0.66, Color::WHITE);
        draw_diamond(giz, point, grid.step as f32 * 0.52, theme::CYAN);
    }
}
