//! One catalogue for sandbox placement, engineering and real production queues.
use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::ui::{FocusPolicy, RelativeCursorPosition};
use modding::laboratory::catalog::{Category, Element};
use panel::theme;
use sim_core::blast::battle::{commands::Command, Phase};
use std::collections::BTreeMap;
use workbench::ghost::Templates;
use workbench::Selection;

#[path = "construction/production_hud.rs"]
pub mod production_hud;
const SLOTS: usize = 16;
const QUEUE_SLOTS: usize = 16;
const QUEUE_RING_SEGMENTS: usize = 40;
const SHORTFALL_INK: Color = Color::srgb(1.0, 0.70, 0.60);
const SLOT_IDLE_BG: Color = Color::srgba(0.016, 0.032, 0.040, 0.04);
const SLOT_LOCKED_BG: Color = Color::srgba(0.016, 0.032, 0.040, 0.03);
const ICON_IDLE_TINT: Color = Color::srgba(0.90, 0.95, 1.0, 1.0);
const ICON_DEFICIT_TINT: Color = Color::srgba(0.80, 0.86, 0.92, 0.88);
const ICON_LOCKED_TINT: Color = Color::srgba(0.68, 0.76, 0.82, 0.72);
const COMPLETE_PULSE_SECS: f32 = 0.28;

pub(super) const SLOT_HOTKEYS: [(KeyCode, &str); 9] = [
    (KeyCode::KeyQ, "Q"),
    (KeyCode::KeyW, "W"),
    (KeyCode::KeyE, "E"),
    (KeyCode::KeyR, "R"),
    (KeyCode::KeyT, "T"),
    (KeyCode::KeyY, "Y"),
    (KeyCode::KeyU, "U"),
    (KeyCode::KeyI, "I"),
    (KeyCode::KeyO, "O"),
];

fn recipe_shortcut(slot: usize, catalog: &Catalog, panel: &panel::Panel) -> Option<(KeyCode, &'static str)> {
    SLOT_HOTKEYS.get(slot).copied().filter(|(key, _)| {
        catalog.pending.is_none() && !(*key == KeyCode::KeyE && panel.sandbox && !panel.free_placement)
    })
}

#[path = "construction/plans.rs"]
pub mod plans;
#[cfg(test)]
#[path = "construction/tests.rs"]
pub(super) mod tests;

pub const HEIGHT: f32 = 148.0;

pub(super) fn is_compact_dock(viewport: Vec2) -> bool {
    viewport.x < 1240. || viewport.y < 680.
}
pub(super) fn catalogue_left(viewport: Vec2) -> f32 {
    if is_compact_dock(viewport) { 186. } else { ((viewport.x - 1000.) * 0.5).max(436.) }
}
pub(super) fn catalogue_bottom(viewport: Vec2) -> f32 {
    if is_compact_dock(viewport) { 72. } else { 16. }
}
pub(super) fn catalogue_width(viewport: Vec2) -> f32 {
    if is_compact_dock(viewport) { (viewport.x - 186. - 320.).clamp(96., 720.) }
    else { (viewport.x - catalogue_left(viewport) - 226.).clamp(96., 1000.) }
}
fn catalogue_page_size(viewport: Vec2) -> usize {
    let avail = (catalogue_width(viewport) - 42.).max(84.);
    let compact = is_compact_dock(viewport);
    let stride = if compact { 112. } else { 94. };
    ((avail / stride) as usize).clamp(1, if compact { 5 } else { 8 })
}
/// Keep native-size text while giving short viewports their world space back.
pub(super) fn dock_height(viewport: Vec2) -> f32 {
    if is_compact_dock(viewport) {
        134.
    } else {
        HEIGHT
    }
}
fn quote_bottom(viewport: Vec2) -> f32 {
    (catalogue_bottom(viewport) + dock_height(viewport) + 10.0).min((viewport.y - 116.).max(0.))
}
fn quote_width(viewport: Vec2) -> f32 {
    if is_compact_dock(viewport) {
        248.
    } else {
        304.
    }
}
fn slot_center_x(viewport: Vec2, slot: usize, pages: usize, per_page: usize) -> f32 {
    let compact = is_compact_dock(viewport);
    let paginator_reserve = if pages > 1 { 56. } else { 0. };
    let avail = (catalogue_width(viewport) - 42. - paginator_reserve).max(72.);
    let basis = if compact { 96. } else { 88. };
    let card_w = ((avail - (per_page.saturating_sub(1)) as f32 * 6.) / per_page.max(1) as f32)
        .clamp(72., basis);
    let start_x = catalogue_left(viewport) + 42. + if pages > 1 { 28. } else { 0. };
    start_x + slot as f32 * (card_w + 6.) + card_w * 0.5
}
fn quote_left(viewport: Vec2, slot: usize, pages: usize, per_page: usize) -> f32 {
    let center_x = slot_center_x(viewport, slot, pages, per_page);
    let width = quote_width(viewport);
    (center_x - width * 0.5)
        .clamp(catalogue_left(viewport), (viewport.x - width - 16.).max(catalogue_left(viewport)))
        .round()
}

#[derive(Resource, Default, Clone)]
pub(super) struct UiIcons {
    pub loaded: bool,
    pub box_icon: Handle<Image>,
    pub zap: Handle<Image>,
    pub clock: Handle<Image>,
    pub lock: Handle<Image>,
    pub chevron_down: Handle<Image>,
    pub close: Handle<Image>,
}
impl UiIcons {
    pub(super) fn ensure(&mut self, images: &mut Assets<Image>) {
        if self.loaded {
            return;
        }
        let mk = |bytes: &[u8], images: &mut Assets<Image>| {
            let mut down = vec![0u8; 20 * 20 * 4];
            for y in 0..20usize {
                for x in 0..20usize {
                    let mut sum = [0f32; 4];
                    let mut max_a = 0f32;
                    for dy in 0..2usize {
                        for dx in 0..2usize {
                            let idx = ((y * 2 + dy) * 40 + (x * 2 + dx)) * 4;
                            let a = bytes[idx + 3] as f32 / 255.0;
                            max_a = max_a.max(a);
                            sum[0] += bytes[idx] as f32 * a;
                            sum[1] += bytes[idx + 1] as f32 * a;
                            sum[2] += bytes[idx + 2] as f32 * a;
                            sum[3] += a;
                        }
                    }
                    let avg_a = sum[3] * 0.25;
                    let out_a = (avg_a * 0.65 + max_a * 0.55).clamp(0.0, 1.0);
                    let dst = (y * 20 + x) * 4;
                    if sum[3] > 0.001 && out_a > 0.001 {
                        down[dst] = (sum[0] / sum[3]).round().clamp(0.0, 255.0) as u8;
                        down[dst + 1] = (sum[1] / sum[3]).round().clamp(0.0, 255.0) as u8;
                        down[dst + 2] = (sum[2] / sum[3]).round().clamp(0.0, 255.0) as u8;
                        down[dst + 3] = (out_a * 255.0).round() as u8;
                    }
                }
            }
            let mut img = Image::new(
                Extent3d {
                    width: 20,
                    height: 20,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                down,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::default(),
            );
            img.sampler = bevy::image::ImageSampler::linear();
            images.add(img)
        };
        self.box_icon = mk(include_bytes!("../../../../../data/ui/icons/box.rgba"), images);
        self.zap = mk(include_bytes!("../../../../../data/ui/icons/zap.rgba"), images);
        self.clock = mk(include_bytes!("../../../../../data/ui/icons/clock.rgba"), images);
        self.lock = mk(include_bytes!("../../../../../data/ui/icons/lock.rgba"), images);
        self.chevron_down = mk(
            include_bytes!("../../../../../data/ui/icons/chevron-down.rgba"),
            images,
        );
        self.close = mk(include_bytes!("../../../../../data/ui/icons/x.rgba"), images);
        self.loaded = true;
    }
    fn handle(&self, which: StaticIcon) -> Handle<Image> {
        match which {
            StaticIcon::Box => self.box_icon.clone(),
            StaticIcon::Zap => self.zap.clone(),
            StaticIcon::Clock => self.clock.clone(),
            StaticIcon::Lock => self.lock.clone(),
            StaticIcon::ChevronDown => self.chevron_down.clone(),
            StaticIcon::Close => self.close.clone(),
        }
    }
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum StaticIcon {
    Box,
    Zap,
    Clock,
    Lock,
    ChevronDown,
    Close,
}

pub(super) fn queue_ui_icons_init(commands: &mut Commands) {
    commands.init_resource::<UiIcons>();
    commands.queue(|world: &mut World| {
        world.init_resource::<UiIcons>();
        if !world.resource::<UiIcons>().loaded {
            if let Some(mut images) = world.get_resource_mut::<Assets<Image>>() {
                let mut icons = UiIcons::default();
                icons.ensure(&mut images);
                world.insert_resource(icons);
            }
        }
        let icons = world.resource::<UiIcons>().clone();
        if !icons.loaded {
            return;
        }
        let mut q = world.query::<(&StaticIcon, &mut ImageNode)>();
        for (which, mut img) in q.iter_mut(world) {
            let h = icons.handle(*which);
            if img.image != h {
                img.image = h;
            }
        }
    });
}

#[derive(Component)]
pub(super) enum CatalogPart {
    Filters,
    Row,
    QueuePreview,
}
/// Both the button and keyboard use the same permission; opening the editor
/// rebuilds a layout and must never reset damage in an ongoing standard battle.
pub fn editing_allowed(sim: &BlastRange, panel: Option<&panel::Panel>) -> bool {
    !sim.battle_mode() || sim.battle.phase == Phase::Setup || panel.is_some_and(|p| p.sandbox)
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Context {
    #[default]
    Hidden,
    Sandbox,
    Engineer(usize),
    Factory(usize),
}
#[derive(Resource, Default)]
pub struct Catalog {
    context: Context,
    legacy_requested: bool,
    colony_hud: bool,
    planned_rail_form: Option<(Option<u8>, u8)>,
    aux_visible: bool,
    generation: u64,
    tier: u8,
    category: u8,
    page: usize,
    pages: usize,
    queue_page: usize,
    per_page: usize,
    pending: Option<RangeUnitKind>,
    production_mode: bool,
    allied: bool,
    yaw: u8,
    pub hover: Option<([i32; 3], bool)>,
    hover_tick: Option<u32>,
    rail_ghost: Option<(Transform, u8)>,
    portal_heading: Option<i32>,
    rail_failure_seen: Option<u64>,
    rail_hover_units: usize,
    hover_issue: Option<String>,
    icons: BTreeMap<usize, Handle<Image>>,
    optical_icons: BTreeMap<usize, Handle<Image>>,
    pixel_icons: BTreeMap<usize, Handle<Image>>,
    profile_icons: BTreeMap<usize, Handle<Image>>,
    costs: BTreeMap<usize, u64>,
    last_factory_exit: Option<(u64, usize, usize)>,
    slot_pulse: Option<(RangeUnitKind, f32)>,
    capture_initialized: bool,
    rail_capture: Option<RangeUnitKind>,
    rail_capture_last: String,
    image_ready_frames: u8,
}
pub(super) struct RailPlacement<'a> {
    pub kind: RangeUnitKind,
    pub allied: bool,
    pub sandbox: bool,
    pub lane: Option<u8>,
    pub aligned: bool,
    pub issue: Option<&'a str>,
}

// Match the car's two bogies, including the grade and reverse travel.
// Converting just the heading leaves the lower end inside the deck.
fn rail_ghost_transform(pose: fx::rail::ChordSample) -> Transform {
    let vector = |v: [fx::Fx; 3]| Vec3::from_array(v.map(|x| x.to_f64_lossy() as f32));
    // damage::Frame projects the quantized horizontal heading onto the
    // plane of the car. Use that same heading even on a curved ramp.
    let head = fx::rail::heading_from_tangent(pose.tangent, 1);
    let flat = vector([fx::angle::cos(head), fx::Fx::ZERO, fx::angle::sin(head)]);
    let up = vector(pose.up).normalize();
    let forward = (flat - up * flat.dot(up)).normalize();
    let basis = Mat3::from_cols(forward, up, forward.cross(up));
    Transform::from_translation(vector(pose.pos)).with_rotation(Quat::from_mat3(&basis).normalize())
}

impl Catalog {
    fn target_page(&self, delta: i32) -> usize {
        self.page.saturating_add_signed(delta as isize).min(self.pages.saturating_sub(1))
    }

    pub(super) fn rail_access(&self) -> bool {
        matches!(self.context, Context::Sandbox | Context::Engineer(_))
    }

    pub(super) fn rail_tab(&self) -> bool {
        self.category == RAIL_CATEGORY && self.context != Context::Hidden
    }

    pub(super) fn filtered(&self) -> bool {
        self.tier != 0 || self.category != 0
    }

    pub(super) fn motion_selected(&self, action: Action) -> Option<bool> {
        match action {
            Action::Tier(0) => Some(self.tier > 0),
            Action::Tier(t) => Some(t == self.tier),
            Action::Category(c) => Some(c == self.category),
            _ => None,
        }
    }
    pub(super) fn optical_icon(&self, kind: RangeUnitKind) -> Option<Handle<Image>> {
        self.optical_icons
            .get(&kind.index())
            .or_else(|| self.icons.get(&kind.index()))
            .cloned()
    }
    pub(super) fn profile_icon(&self, kind: RangeUnitKind) -> Option<Handle<Image>> {
        self.profile_icons
            .get(&kind.index())
            .cloned()
            .or_else(|| self.optical_icon(kind))
    }
    /// Refresh resolves menu/lab visibility; spatial UI alone owns the child islands.
    pub(super) fn is_hidden(&self) -> bool {
        self.context == Context::Hidden || !self.legacy_requested
    }
    pub fn capture_ready(&self) -> bool {
        !self.legacy_requested || self.image_ready_frames >= 3
    }
    pub fn placing(&self) -> bool {
        self.pending.is_some() && self.context != Context::Hidden
    }
    pub(super) fn rail_placement(&self) -> Option<RailPlacement<'_>> {
        let kind = self.pending?;
        if !self.placing() || !(kind.rail_car() || matches!(
            kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader
        )) {
            return None;
        }
        let sandbox = self.context == Context::Sandbox;
        Some(RailPlacement {
            kind,
            allied: !sandbox || self.allied,
            sandbox,
            lane: self.hover.and(self.rail_ghost).map(|(_, lane)| lane + 1),
            aligned: self.hover.is_some() && self.portal_heading.is_some(),
            issue: self.hover.filter(|(_, invalid)| *invalid).and(self.hover_issue.as_deref()),
        })
    }

    fn report_rail_failure(&mut self, scene: &mut Scene) {
        let failure = scene.sim.rail_placement_failure();
        if self.generation != scene.generation {
            // Skip any receipt already present when entering a different map.
            self.rail_failure_seen = failure.map(|(order, _, _)| order);
            return;
        }
        if let Some((order, kind, reason)) = failure {
            self.rail_failure_seen = Some(order);
            scene.notice = format!("{} · Не удалось разместить. {reason}", name(kind));
            // An acknowledgement also unlocks the reserved site on pause.
            if self.rail_placement().is_some() {
                self.hover = None;
            }
        }
    }

    pub fn ghost(&self, kind: RangeUnitKind) -> Option<(Transform, bool)> {
        if self.pending != Some(kind) {
            return None;
        }
        let (at, invalid) = self.hover?;
        if kind.rail_car() {
            if let Some((pose, _)) = self.rail_ghost {
                return Some((pose, invalid));
            }
        }
        let heading = self.portal_heading.filter(|_| matches!(
            kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader
        ));
        let angle = heading.map_or_else(
            || f32::from(self.yaw) * std::f32::consts::FRAC_PI_2,
            |head| head as f32 * std::f32::consts::TAU / fx::angle::FULL as f32,
        );
        Some((
            Transform::from_translation(Vec3::from(at.map(|v| v as f32)))
                .with_rotation(Quat::from_rotation_y(-angle)),
            invalid,
        ))
    }
}

pub fn engineer_selected(sim: &BlastRange, edit: &Workshop) -> bool {
    edit.controlled.is_some_and(|id| {
        sim.units.get(id).is_some_and(|u| {
            sim.allied(id)
                && u.status.alive
                && matches!(
                    u.kind,
                    RangeUnitKind::SkobaDrone
                        | RangeUnitKind::Commander
                        | RangeUnitKind::GrebenStorage
                )
        })
    })
}
/// Explicitly selected engineers build this site themselves. Selecting only
/// a warehouse keeps its automatic quota-based dispatch.
pub(super) fn assign_selected_builders_queued(
    sim: &mut BlastRange,
    edit: &Workshop,
    site: usize,
    queued: bool,
) -> Option<usize> {
    let mut builders = edit.battle_selected_ids(sim);
    builders.sort_unstable();
    builders.dedup();
    builders.retain(|&id| {
        matches!(
            sim.units[id].kind,
            RangeUnitKind::SkobaDrone | RangeUnitKind::Commander
        )
    });
    if builders.is_empty() {
        let actor = edit.controlled?;
        if !sim.greben_build_admitted(actor, site) {
            return None;
        }
        let order = sim_core::blast::battle::Order::Build(site);
        return Some(usize::from(if queued {
            sim.execute_command(Command::QueueOrder {
                actor,
                order,
                destination: None,
            })
            .accepted()
        } else {
            sim.battle_order(actor, order, None)
        }));
    }
    sim.set_construction_quota(site, 0);
    Some(
        builders
            .into_iter()
            .filter(|&actor| {
                let order = sim_core::blast::battle::Order::Build(site);
                if queued {
                    sim.execute_command(Command::QueueOrder {
                        actor,
                        order,
                        destination: None,
                    })
                    .accepted()
                } else {
                    sim.battle_order(actor, order, None)
                }
            })
            .count(),
    )
}
pub(super) fn place_selected_building(
    sim: &mut BlastRange,
    edit: &Workshop,
    kind: RangeUnitKind,
    at: [i32; 3],
    queued: bool,
) -> Option<usize> {
    let mut builders = edit.battle_selected_ids(sim);
    builders.retain(|&id| {
        matches!(
            sim.units[id].kind,
            RangeUnitKind::Commander | RangeUnitKind::SkobaDrone
        )
    });
    builders.sort_unstable();
    builders.dedup();
    let actor = builders.first().copied().or(edit.controlled)?;
    if !sim
        .execute_command(Command::PlaceConstruction {
            actor,
            kind,
            at,
            queued,
        })
        .accepted()
    {
        return None;
    }
    let site = sim.construction_site_at(at)?;
    for &actor in builders.iter().skip(1) {
        let order = sim_core::blast::battle::Order::Build(site);
        if queued {
            sim.execute_command(Command::QueueOrder {
                actor,
                order,
                destination: None,
            });
        } else {
            sim.battle_order(actor, order, None);
        }
    }
    Some(site)
}
pub(super) fn context(sim: &BlastRange, panel: &panel::Panel, edit: &Workshop) -> Context {
    if edit.layout.is_none() || edit.pending.is_some() {
        return Context::Hidden;
    }
    if panel.free_placement || (edit.editing && sim.battle.phase == Phase::Setup) {
        return Context::Sandbox;
    }
    if edit.editing || !sim.battle_mode() || sim.battle.phase != Phase::Fighting {
        return if panel.sandbox {
            Context::Sandbox
        } else {
            Context::Hidden
        };
    }
    let Some(id) = edit.controlled else {
        return if panel.sandbox {
            Context::Sandbox
        } else {
            Context::Hidden
        };
    };
    if sim.unit_under_construction(id) {
        return if panel.sandbox {
            Context::Sandbox
        } else {
            Context::Hidden
        };
    }
    let Some(u) = sim
        .units
        .get(id)
        .filter(|u| u.status.alive && sim.allied(id))
    else {
        return if panel.sandbox {
            Context::Sandbox
        } else {
            Context::Hidden
        };
    };
    if matches!(
        u.kind,
        RangeUnitKind::SkobaDrone | RangeUnitKind::Commander | RangeUnitKind::GrebenStorage
    ) {
        return Context::Engineer(id);
    }
    if sim.mining().is_some_and(|m| {
        m.data().production.as_ref().is_some_and(|p| {
            p.producers
                .iter()
                .any(|p| p.kind == u.kind && !p.produces.is_empty())
        })
    }) {
        return Context::Factory(id);
    }
    if panel.sandbox {
        Context::Sandbox
    } else {
        Context::Hidden
    }
}
fn view_context(
    c: &Catalog,
    sim: &BlastRange,
    panel: &panel::Panel,
    edit: &Workshop,
) -> Context {
    let base = context(sim, panel, edit);
    match base {
        Context::Engineer(id)
            if c.production_mode && sim.units[id].kind == RangeUnitKind::GrebenStorage =>
        {
            Context::Factory(id)
        }
        _ => base,
    }
}
fn queue_actor(context: Context, sim: &BlastRange) -> Option<usize> {
    match context {
        Context::Factory(id) => Some(id),
        Context::Engineer(id) if sim.units[id].kind == RangeUnitKind::GrebenStorage => Some(id),
        _ => None,
    }
}
pub fn tier(kind: RangeUnitKind) -> u8 {
    use RangeUnitKind::*;
    match kind {
        Strider | Iris | TurretT2 | ArtilleryT2 | ArtilleryTurretT2 | LightningTank | KilFactoryT2
        | PowerPlantT2 => 2,
        Spider | Fumarole | BehemothT3 | Walker04 | ArtilleryTurretT3 | NuclearSilo | RazlomT3 | KilFactoryT3
        | PowerPlantT3 => 3,
        KilFactoryT4 | PryahaT4 | KupelT4 | NimbusT4 => 4,
        _ => 1,
    }
}
pub fn name(kind: RangeUnitKind) -> &'static str {
    crate::unit_names::names(kind).full
}

fn is_kil_factory(kind: RangeUnitKind) -> bool {
    matches!(
        kind,
        RangeUnitKind::KilFactoryT1
            | RangeUnitKind::KilFactoryT2
            | RangeUnitKind::KilFactoryT3
            | RangeUnitKind::KilFactoryT4
    )
}

fn products(sim: &BlastRange, actor: usize) -> Vec<RangeUnitKind> {
    let Some(u) = sim.units.get(actor) else {
        return vec![];
    };
    sim.mining()
        .and_then(|m| m.data().production.as_ref())
        .and_then(|p| p.producers.iter().find(|p| p.kind == u.kind))
        .map_or_else(Vec::new, |p| p.produces.clone())
}

fn all_kil_products(sim: &BlastRange) -> Vec<RangeUnitKind> {
    let Some(prod) = sim.mining().and_then(|m| m.data().production.as_ref()) else {
        return vec![];
    };
    let mut out = Vec::new();
    for p in &prod.producers {
        if is_kil_factory(p.kind) {
            for &k in &p.produces {
                if !out.contains(&k) {
                    out.push(k);
                }
            }
        }
    }
    out
}

fn required_factory_tier(sim: &BlastRange, actor: usize, kind: RangeUnitKind) -> Option<u8> {
    if products(sim, actor).contains(&kind) {
        return None;
    }
    let actor_kind = sim.units.get(actor).map(|u| u.kind)?;
    let kil = is_kil_factory(actor_kind);
    let min_t = sim
        .mining()
        .and_then(|m| m.data().production.as_ref())
        .and_then(|prod| {
            prod.producers
                .iter()
                .filter(|p| (!kil || is_kil_factory(p.kind)) && p.produces.contains(&kind))
                .map(|p| tier(p.kind))
                .min()
        });
    min_t.or_else(|| Some(tier(kind).max(2)))
}

fn tier_available_in_context(context: Context, sim: &BlastRange, t: u8) -> bool {
    match context {
        Context::Hidden => false,
        Context::Sandbox => true,
        Context::Factory(actor) => products(sim, actor).into_iter().any(|k| tier(k) == t),
        Context::Engineer(_) => RangeUnitKind::ALL
            .into_iter()
            .any(|k| k.emplacement() && tier(k) == t && sim.construction_cost(k).is_some()),
    }
}

const RAIL_CATEGORY: u8 = 4;

fn in_category(kind: RangeUnitKind, category: u8) -> bool {
    match category {
        1 => !kind.emplacement() && !kind.is_rail(),
        2 => kind.emplacement() && !kind.is_rail(),
        3 => kind.studio_chassis() || kind.fleet_tank(),
        RAIL_CATEGORY => kind.is_rail(),
        _ => true,
    }
}

fn choices(c: &Catalog, sim: &BlastRange) -> Vec<RangeUnitKind> {
    let kinds = match c.context {
        Context::Hidden => vec![],
        Context::Sandbox => RangeUnitKind::ALL.into_iter().collect(),
        Context::Engineer(_) => RangeUnitKind::ALL
            .into_iter()
            .filter(|k| k.emplacement())
            .collect(),
        Context::Factory(id) => {
            let unlocked = products(sim, id);
            if c.tier > 0
                && sim.units.get(id).is_some_and(|u| {
                    is_kil_factory(u.kind) && c.tier > tier(u.kind)
                })
            {
                all_kil_products(sim)
            } else {
                unlocked
            }
        }
    };
    let mission = sim.expedition().is_some();
    kinds
        .into_iter()
        .filter(|k| {
            (!mission || !k.is_rail()) && (c.tier == 0 || tier(*k) == c.tier)
                && in_category(*k, c.category)
        })
        .collect()
}

fn available_mass_for(
    context: Context,
    sim: &BlastRange,
    publication: Option<&super::ui_snapshot::UiSnapshot>,
) -> Option<u64> {
    match context {
        Context::Hidden | Context::Sandbox => None,
        Context::Factory(actor) => {
            if let Some(p) = publication.filter(|p| p.view.is_none()) {
                return p.matter_total.map(|(held, _)| held);
            }
            sim.production_accessible_matter(actor).or_else(|| {
                publication
                    .and_then(|p| p.matter_total)
                    .or_else(|| sim.side_store(true))
                    .map(|(held, _)| held)
            })
        }
        Context::Engineer(actor) => {
            if let Some(p) = publication.filter(|p| p.view.is_none()) {
                return p.matter_total.map(|(held, _)| held);
            }
            let store = sim.side_store(true).map(|(held, _)| held);
            if sim
                .units
                .get(actor)
                .is_some_and(|u| u.kind == RangeUnitKind::Commander)
            {
                let tank = sim.tank_fill(actor).map(|(h, _)| h);
                let has_drones = sim.units.iter().enumerate().any(|(id, u)| {
                    u.status.alive && sim.allied(id) && u.kind == RangeUnitKind::SkobaDrone
                });
                let near_store = has_drones
                    || sim.commander_accessible_matter(actor) > tank.unwrap_or(0)
                    || store == Some(0);
                if near_store {
                    match (store, tank) {
                        (Some(a), Some(b)) => Some(a.saturating_add(b)),
                        (Some(a), None) => Some(a),
                        (None, Some(b)) => Some(b),
                        (None, None) => None,
                    }
                } else {
                    tank
                }
            } else {
                store
            }
        }
    }
}

struct LiveQuote {
    mass: Option<u64>,
    work_energy: Option<u64>,
    ticks: Option<u64>,
    power_per_sec: Option<u64>,
    generation_per_sec: u64,
    locked_tier: Option<u8>,
    mass_deficit: Option<u64>,
}

/// Use the same dimensions for the label, the hover tooltip and the order.
fn deck_form(planner: Option<&super::rail::RailPlanner>, depot_lanes: u8) -> (u8, u8) {
    let planned = planner.and_then(|p| p.active.then_some(p.lanes).or(p.depot_lanes_override));
    let lanes = planned.unwrap_or(depot_lanes).clamp(1, depot_lanes.max(1));
    let slots = planner.map_or(if lanes >= 2 { 3 } else { 2 }, |p| p.depot_len_slots.clamp(2, 4));
    (lanes, slots)
}

/// Resolve the target now, exactly as the order will record it. Narrow
/// wagons and borers can have a different nearby host than a wide deck.
#[derive(Clone, Copy)]
struct DepotChoice {
    width: u8,
    slots: u8,
    train: Option<u16>,
}

impl DepotChoice {
    fn new(
        kind: RangeUnitKind, planner: Option<&rail::RailPlanner>, lanes: u8,
        parked: &[Option<u16>; modding::rail::MAX_RAIL_LANES as usize], alt: bool,
    ) -> Self {
        let (deck_width, deck_slots) = deck_form(planner, lanes);
        let width = match kind {
            RangeUnitKind::RailLoco | RangeUnitKind::RailDeck => deck_width,
            _ => 1,
        };
        let slots = if kind == RangeUnitKind::RailDeck { deck_slots } else { 2 };
        let train = if alt || planner.is_some_and(|p| p.separate_train) {
            None
        } else {
            parked[usize::from(width - 1)]
        };
        Self { width, slots, train }
    }

    fn short_track(self, sim: &BlastRange, actor: usize, kind: RangeUnitKind) -> Option<i32> {
        if self.train.is_some() {
            return None;
        }
        let (need, have) = sim.rail_depot_room(actor, kind, self.slots)?;
        (need > have).then_some(need)
    }

    fn footer(self) -> String {
        match self.train {
            Some(id) => format!("ЛКМ к #{id} · ширина {}", self.width),
            None => format!("ЛКМ — новый состав · ширина {}", self.width),
        }
    }
}

pub(super) fn depot_distance(dm: i32) -> String {
    format!("{},{} м", dm / 10, dm % 10)
}

fn live_quote(
    c: &Catalog,
    sim: &BlastRange,
    available_mass: Option<u64>,
    kind: RangeUnitKind,
    rail_planner: Option<&super::rail::RailPlanner>,
) -> LiveQuote {
    let generation_per_sec = sim.economic_rules().generation(kind);
    let mut locked_tier = None;
    let (mass, work_energy, ticks, power_per_sec) = match c.context {
        Context::Factory(actor) => {
            locked_tier = required_factory_tier(sim, actor, kind);
            let quote = if matches!(kind, RangeUnitKind::RailDeck | RangeUnitKind::RailLoco) {
                sim.rail_depot_options(actor).and_then(|(width, _)| {
                    let (lanes, slots) = deck_form(rail_planner, width);
                    sim.rail_car_quote(actor, kind, lanes, slots)
                })
            } else {
                sim.production_quote(actor, kind)
            };
            if let Some((mass, t, power)) = quote {
                let t64 = u64::from(t);
                (
                    Some(mass),
                    Some(power.saturating_mul(t64)),
                    Some(t64),
                    Some(power),
                )
            } else {
                let rules = sim.economic_rules();
                let prev_factory = match kind {
                    RangeUnitKind::KilFactoryT2 => Some(RangeUnitKind::KilFactoryT1),
                    RangeUnitKind::KilFactoryT3 => Some(RangeUnitKind::KilFactoryT2),
                    RangeUnitKind::KilFactoryT4 => Some(RangeUnitKind::KilFactoryT3),
                    _ => None,
                };
                if rules.timed_upgrades && prev_factory.is_some() {
                    let prev = prev_factory.unwrap();
                    let full = sim
                        .production_cost(kind)
                        .or_else(|| sim.construction_cost(kind));
                    let prev_cost = sim
                        .production_cost(prev)
                        .or_else(|| sim.construction_cost(prev))
                        .unwrap_or(0);
                    let delta = full.map(|f| f.saturating_sub(prev_cost));
                    let power = rules.print_power;
                    let rate = rules.upgrade_print_per_second(kind).max(1);
                    let ticks = delta.map(|d| {
                        (u128::from(d) * sim_core::TICKS_PER_SECOND as u128)
                            .div_ceil(u128::from(rate))
                            .clamp(1, u128::from(u64::MAX)) as u64
                    });
                    (
                        delta,
                        ticks.map(|t| power.saturating_mul(t)),
                        ticks,
                        Some(power),
                    )
                } else {
                    let mass = sim.production_cost(kind);
                    let req_t = locked_tier.unwrap_or_else(|| tier(kind).max(1));
                    let idx = usize::from(req_t.saturating_sub(1)).min(3);
                    let power = rules.factory_power[idx];
                    let speed_pct = u64::from(rules.factory_speed_percent[idx].max(1));
                    let base_secs = sim
                        .mining()
                        .and_then(|m| m.data().kinds.iter().find(|k| k.kind == kind))
                        .map_or(0, |k| u64::from(k.build_secs));
                    let raw_ticks =
                        (base_secs * sim_core::TICKS_PER_SECOND as u64 * 100).div_ceil(speed_pct);
                    let ticks = (raw_ticks > 0).then_some(raw_ticks);
                    (
                        mass,
                        ticks.map(|t| power.saturating_mul(t)),
                        ticks,
                        Some(power),
                    )
                }
            }
        }
        Context::Engineer(actor) => {
            let mass = c
                .costs
                .get(&kind.index())
                .copied()
                .or_else(|| sim.construction_cost(kind));
            let rules = sim.economic_rules();
            if sim
                .units
                .get(actor)
                .is_some_and(|u| u.kind == RangeUnitKind::Commander)
            {
                let work = mass.map(|m| sim.construction_energy_estimate(m));
                let pps = rules.print_power;
                let rate = rules.print_per_second.max(1);
                let ticks = mass
                    .map(|m| (m.saturating_mul(sim_core::TICKS_PER_SECOND as u64)).div_ceil(rate));
                (mass, work, ticks, Some(pps))
            } else {
                let pps = rules.drone_power;
                let batch = rules.drone_batch.max(1);
                let step = u64::from(rules.drone_service_ticks.max(1));
                let ticks = mass.map(|m| m.div_ceil(batch).saturating_mul(step));
                let work = ticks.map(|t| pps.saturating_mul(t));
                (mass, work, ticks, Some(pps))
            }
        }
        Context::Sandbox | Context::Hidden => {
            let mass = sim
                .production_cost(kind)
                .or_else(|| sim.construction_cost(kind));
            let rules = sim.economic_rules();
            if !kind.emplacement() {
                let idx = usize::from(tier(kind).saturating_sub(1)).min(3);
                let pps = rules.factory_power[idx];
                let base_secs = sim
                    .mining()
                    .and_then(|m| m.data().kinds.iter().find(|k| k.kind == kind))
                    .map_or(0, |k| u64::from(k.build_secs));
                let ticks =
                    (base_secs > 0).then_some(base_secs * sim_core::TICKS_PER_SECOND as u64);
                let work = ticks.map(|t| pps.saturating_mul(t));
                (mass, work, ticks, Some(pps))
            } else {
                let pps = rules.print_power;
                let rate = rules.print_per_second.max(1);
                let ticks = mass
                    .map(|m| (m.saturating_mul(sim_core::TICKS_PER_SECOND as u64)).div_ceil(rate));
                let work = mass.map(|m| sim.construction_energy_estimate(m));
                (mass, work, ticks, Some(pps))
            }
        }
    };
    let mass_deficit = if locked_tier.is_none()
        && !matches!(c.context, Context::Sandbox | Context::Hidden)
    {
        match (mass, available_mass) {
            (Some(m), Some(held)) if m > held => Some(m - held),
            _ => None,
        }
    } else {
        None
    };
    LiveQuote {
        mass,
        work_energy,
        ticks,
        power_per_sec,
        generation_per_sec,
        locked_tier,
        mass_deficit,
    }
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    #[cfg(test)]
    DismissPlacement,
    Tier(u8),
    Category(u8),
    Page(i32),
    ResetFilters,
    Choose(usize),
    Side(bool),
    Cancel,
    Rotate,
    #[allow(dead_code)]
    Upgrade,
    GrebenMode,
    Focus(bool),
}
#[derive(Component)]
pub(super) struct Root;
#[derive(Component)]
pub(super) struct Slot(usize);
#[derive(Component)]
pub(super) struct SlotThumbBox(#[allow(dead_code)] usize);
#[derive(Component)]
pub(super) struct Picture(usize);
#[derive(Component)]
pub(super) struct SlotPlaceholder(usize);
#[derive(Component)]
pub(super) struct SlotCostRow(#[allow(dead_code)] usize);
#[derive(Component)]
pub(super) struct SlotProgress(usize);
#[derive(Component)]
pub(super) struct SlotSubNode;

#[derive(Component, Clone, Copy)]
pub(super) enum SlotCostPart {
    MassBox(usize),
    MassText(usize),
    ZapBox(usize),
    EnergyText(usize),
    LockBox(usize),
    LockText(usize),
    QueueCount(usize),
}

#[derive(Component, Clone, Copy)]
pub(super) struct TierTab(u8);
#[derive(Component, Clone, Copy)]
pub(super) struct TierTabText(u8);
#[derive(Component, Clone, Copy)]
pub(super) struct TierTabLock(u8);
#[derive(Component, Clone, Copy)]
pub(super) struct CategoryTab(u8);
#[derive(Component, Clone, Copy)]
pub(super) struct CategoryTabText(u8);
#[derive(Component)]
pub(super) struct CatalogCancelButton;
#[derive(Component, Clone, Copy)]
pub(super) struct PageArrow(i32);
#[derive(Component)]
pub(super) struct EmptyRecipes;

#[derive(Component)]
pub(super) enum Caption {
    #[cfg_attr(not(test), allow(dead_code))]
    Heading,
    #[cfg_attr(not(test), allow(dead_code))]
    Hint,
    Rotation,
    CancelPlacement,
    Item(usize),
    Hotkey(usize),
    EmptyReason,
    CancelOrderHint,
    PageGlyph(i32),
    PageIndex,
    LineProgress,
    LineClock,
    Tier(usize),
}
#[derive(Component)]
pub(super) struct QueueWidget;
#[derive(Component)]
pub(super) struct QueueRow;
#[derive(Component)]
pub(super) struct QueueCard(usize);
#[derive(Component)]
pub(super) struct QueueImage(usize);
#[derive(Component)]
pub(super) struct QueueText(Option<usize>);
#[derive(Component)]
pub(super) struct QueuePip(usize, usize);
#[derive(Component)]
pub(super) struct SandboxControl(u8);

#[derive(Component)]
pub(super) struct RecipeTooltip;
#[derive(Component)]
pub(super) struct RecipeTooltipNotch;
#[derive(Component)]
pub(super) struct QuoteSource(usize);
#[derive(Component)]
pub(super) struct RecipeTooltipKeyBox;
#[derive(Component)]
pub(super) struct RecipeTooltipDot;
#[derive(Component)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct RecipeTooltipText;
#[derive(Component, Clone, Copy)]
pub(super) enum RecipeTooltipMeta {
    Title,
    Key,
    Role,
    Status,
    Footer,
    StatVal(usize),
    StatSub(usize),
}
#[derive(Default)]
pub(super) struct RecipeHover {
    key: Option<(u64, usize, RangeUnitKind)>,
    seconds: f32,
}

fn role_subtitle(kind: RangeUnitKind) -> &'static str {
    use RangeUnitKind::*;
    match kind {
        EclipseT1 => "Тяжёлый танк · спаренные бронебойные пушки",
        AegisVortexT1 => "Тактическая платформа · энергетический рельсотрон",
        BehemothT3 => "Тяжёлый танк · осадная пушка",
        NimbusT4 => "Квантовая установка · аннигиляционный снаряд",
        Tank => "Линейный бронетанк прорыва",
        Meridian => "Колёсный разведчик · импульсный проектор",
        Iris => "Четырёхопорный шагоход · энергоизлучатель",
        Fumarole => "Сочленённая гусеничная машина · фугасный проектор",
        PryahaT4 => "Генератор · союзные машины по обоим бортам в 60 м",
        KupelT4 => "Ремонт до 4 союзников в радиусе 52 м · переработка лома",
        EidolonTank => "Манёвренная машина огневой поддержки",
        LightningTank => "Разрядный танк энергетического контура",
        Strider => "Двуногий шагоход пересечённой местности",
        Spider => "Тяжёлый многоопорный штурмовой шагоход",
        Walker04 => "Ударный шагоход дальнего рубежа",
        RazlomT3 => "Сверхтяжёлый осадный комплекс",
        Artillery => "Самоходная артиллерия навесного огня",
        ArtilleryT2 => "Картечная установка плотного заграждения",
        Crawler => "Мобильный буровой и сборочный краулер",
        SkobaDrone => "Инженерный дрон возведения и ремонта",
        Commander => "Командный прототип развёртывания базы",
        KilFactoryT1 | KilFactoryT2 | KilFactoryT3 | KilFactoryT4 => {
            "Сборочный цех серийной техники"
        }
        GrebenStorage => "Узел хранения массы и снабжения",
        PowerPlantT1 | PowerPlantT2 | PowerPlantT3 => "Энергетический реактор контура",
        TurretT1 => "Оборонительная кинетическая турель",
        TurretT2 => "Энергетическая башня периметра",
        ArtilleryTurretT2 | ArtilleryTurretT3 => "Стационарная дальнобойная батарея",
        NuclearSilo => "Стратегическая шахта ядерного удара",
        Base => "Центральный командный узел сектора",
        RailLoco => "Тянет состав. Поставьте на свободную полосу",
        RailWagon => "Перевозит руду между погрузочными порталами",
        RailDeck => "Модульная бронеплатформа под турели, цеха и реакторы",
        RailBorer => "Проходческий щит «Крот» · горизонтальное бурение тоннелей",
        RailLoader => "Загружает и разгружает вагоны у пути",
        RailDepot => "Собирает поезда. Оставьте место для состава",
        RailFieldFactory => "Компактный полевой цех · монтируется на широкую платформу",
    }
}

/// Details use live economic quotes, never copied balance constants.
fn recipe_details(
    c: &Catalog,
    sim: &BlastRange,
    kind: RangeUnitKind,
    rail_planner: Option<&super::rail::RailPlanner>,
) -> String {
    let available = available_mass_for(c.context, sim, None);
    let q = live_quote(c, sim, available, kind, rail_planner);
    let mut info = format!("{}\u{00a0}·\u{00a0}T{}", name(kind).to_uppercase(), tier(kind));
    let mass_str = q
        .mass
        .map_or_else(|| "—".into(), economy_display::mass_cost);
    let work_str = q
        .work_energy
        .map_or_else(|| "—".into(), economy_display::energy_work);
    let time_str = q.ticks.map_or_else(
        || "—".into(),
        |t| economy_display::seconds_mmss(t, sim_core::TICKS_PER_SECOND as u64),
    );
    let power_line = if q.generation_per_sec > 0 {
        format!(
            "+{}/с выработка",
            economy_display::energy(q.generation_per_sec)
        )
    } else {
        q.power_per_sec.map_or_else(
            || "— питание".into(),
            |p| format!("{}/с питание", economy_display::energy(p)),
        )
    };
    info.push_str(&format!(
        "\nМасса {mass_str} · Энергия {work_str}\nВремя {time_str} · {power_line}"
    ));
    match c.context {
        Context::Factory(_) => {
            info.push_str("\nЛКМ — заказ · Shift — ×5 · ПКМ — отмена");
        }
        Context::Engineer(_) => {
            info.push_str("\nЛКМ — план · Shift — очередь · ПКМ — отмена");
        }
        _ => info.push_str("\nЛКМ — выбрать для размещения"),
    }
    info
}

/// The normal hover and capture preview use the same real quote, node and geometry.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn tooltip(
    c: Res<Catalog>,
    panel: Res<panel::Panel>,
    (scene, publication, rail_planner, keys): (
        Res<Scene>,
        Option<Res<super::ui_snapshot::UiSnapshot>>,
        Option<Res<super::rail::RailPlanner>>,
        Option<Res<ButtonInput<KeyCode>>>,
    ),
    time: Res<Time>,
    scale: Res<UiScale>,
    mut spatial: ResMut<spatial_ui::State>,
    windows: Query<&Window>,
    roots: Query<&Node, With<Root>>,
    cards: Query<(&Slot, &Interaction)>,
    mut hover: Local<RecipeHover>,
    mut tip: Query<
        &mut Node,
        (
            With<RecipeTooltip>,
            Without<Root>,
            Without<RecipeTooltipNotch>,
            Without<RecipeTooltipKeyBox>,
        ),
    >,
    mut notch: Query<
        &mut Node,
        (
            With<RecipeTooltipNotch>,
            Without<Root>,
            Without<RecipeTooltip>,
            Without<RecipeTooltipKeyBox>,
        ),
    >,
    mut key_box: Query<
        &mut Node,
        (
            With<RecipeTooltipKeyBox>,
            Without<Root>,
            Without<RecipeTooltip>,
            Without<RecipeTooltipNotch>,
        ),
    >,
    (mut dot, mut sources): (
        Query<&mut BackgroundColor, With<RecipeTooltipDot>>,
        Query<(&QuoteSource, &mut Visibility)>,
    ),
    mut labels: Query<&mut Text, (With<RecipeTooltipText>, Without<RecipeTooltipMeta>)>,
    mut meta: Query<
        (&RecipeTooltipMeta, &mut Text, Option<&mut TextColor>),
        Without<RecipeTooltipText>,
    >,
) {
    spatial.reserve_quote(false);
    let visible = c.generation == scene.generation
        && c.context != Context::Hidden
        && roots.iter().any(|n| n.display != Display::None);
    let preview = visible.then(|| spatial.recipe_preview()).flatten();
    let selected = preview.or_else(|| {
        visible
            .then(|| {
                cards
                    .iter()
                    .find_map(|(slot, i)| (*i == Interaction::Hovered).then_some(slot.0))
            })
            .flatten()
    });
    let list = if visible {
        choices(&c, &scene.sim)
    } else {
        Vec::new()
    };
    let per_page_fallback = windows
        .single()
        .map_or(5, |w| catalogue_page_size(w.size() / scale.0.max(0.01)));
    let per_page = if c.per_page > 0 {
        c.per_page
    } else {
        per_page_fallback
    };
    let pages = list.len().div_ceil(per_page.max(1)).max(1);
    let kind = selected.and_then(|slot| list.get(c.page * per_page.max(1) + slot).copied());
    let key = kind.map(|kind| (scene.generation, c.page, kind));
    if hover.key == key {
        hover.seconds += time.delta_secs().min(0.1);
    } else {
        hover.key = key;
        hover.seconds = 0.;
    }
    let Ok(window) = windows.single() else {
        return;
    };
    let viewport = window.size() / scale.0.max(0.01);
    let compact = is_compact_dock(viewport);
    let shown = selected.zip(kind).filter(|_| preview.is_some() || hover.seconds >= 0.12);
    for (source, mut visibility) in &mut sources {
        let next = if shown.is_some_and(|(slot, _)| slot == source.0) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visibility != next { *visibility = next; }
    }
    for mut node in &mut tip {
        let Some((slot, kind)) = shown else {
            if node.display != Display::None {
                node.display = Display::None;
            }
            continue;
        };
        spatial.reserve_quote(true);
        let tip_x = quote_left(viewport, slot, pages, per_page);
        let tip_w = quote_width(viewport);
        let left = px(tip_x);
        let bottom = px(quote_bottom(viewport));
        let width = px(tip_w);
        if node.display != Display::Flex
            || node.left != left
            || node.top != Val::Auto
            || node.bottom != bottom
            || node.width != width
        {
            node.left = left;
            node.top = Val::Auto;
            node.bottom = bottom;
            node.width = width;
            node.display = Display::Flex;
        }
        let slot_center = slot_center_x(viewport, slot, pages, per_page);
        let notch_left = px((slot_center - tip_x - 5.)
            .clamp(12., (tip_w - 22.).max(12.))
            .round());
        for mut n in &mut notch {
            if n.left != notch_left {
                n.left = notch_left;
            }
        }
        let shortcut = recipe_shortcut(slot, &c, &panel);
        let show_key = if shortcut.is_some() || c.pending.is_none() {
            Display::Flex
        } else {
            Display::None
        };
        for mut kb in &mut key_box {
            if kb.display != show_key {
                kb.display = show_key;
            }
        }

        let available = available_mass_for(c.context, &scene.sim, publication.as_deref());
        let q = live_quote(&c, &scene.sim, available, kind, rail_planner.as_deref());

        if !labels.is_empty() {
            let full = recipe_details(&c, &scene.sim, kind, rail_planner.as_deref());
            let body: Vec<&str> = full
                .lines()
                .skip(1)
                .filter(|l| !l.starts_with("ЛКМ"))
                .collect();
            let value = if body.is_empty() {
                full
            } else {
                body.join("\n")
            };
            for mut text in &mut labels {
                if text.0 != value {
                    text.0.clone_from(&value);
                }
            }
        }

        let title_str = format!("{}\u{00a0}·\u{00a0}T{}", name(kind).to_uppercase(), tier(kind));
        let key_str = shortcut.map_or_else(
            || {
                if c.pending.is_none() {
                    "[ЛКМ]".into()
                } else {
                    String::new()
                }
            },
            |(_, k)| format!("[{k}]"),
        );
        let role_str = role_subtitle(kind);

        let stat0_val = q
            .mass
            .map_or_else(|| "—".into(), economy_display::mass_cost);
        let stat0_color = if q.mass_deficit.is_some() {
            SHORTFALL_INK
        } else {
            theme::TEXT
        };
        let stat1_val = q
            .work_energy
            .map_or_else(|| "—".into(), economy_display::energy_work);
        let stat2_val = q.ticks.map_or_else(
            || "—".into(),
            |t| economy_display::seconds_mmss(t, sim_core::TICKS_PER_SECOND as u64),
        );
        let (stat3_val, stat3_sub, stat3_color) = if q.generation_per_sec > 0 {
            (
                format!("+{}/с", economy_display::energy(q.generation_per_sec)),
                "выработка",
                theme::CYAN,
            )
        } else {
            (
                q.power_per_sec
                    .map_or_else(|| "—".into(), |p| format!("{}/с", economy_display::energy(p))),
                "питание",
                theme::TEXT,
            )
        };

        let depot = match c.context {
            Context::Factory(id) if kind.rail_car() && scene.sim.units
                .get(id).is_some_and(|u| u.kind == RangeUnitKind::RailDepot) => Some(id),
            _ => None,
        };
        let alt = keys.as_ref().is_some_and(|k| k.pressed(KeyCode::AltLeft) || k.pressed(KeyCode::AltRight));
        let order = depot.and_then(|id| {
            let (lanes, parked) = scene.sim.rail_depot_options(id)?;
            Some(DepotChoice::new(kind, rail_planner.as_deref(), lanes, &parked, alt))
        });
        let short = depot.zip(order).and_then(|(id, o)| o.short_track(&scene.sim, id, kind));
        let (status_str, status_color) = if depot.is_some() && order.is_none() {
            ("Депо не подключено".into(), SHORTFALL_INK)
        } else if let Some(need) = short {
            (format!("Нужно {} от депо", depot_distance(need)), SHORTFALL_INK)
        } else if let Some(req_t) = q.locked_tier {
            (format!("Нужен завод T{req_t}"), theme::LAVENDER)
        } else if let Some(def) = q.mass_deficit {
            (
                format!("Не хватает {} массы", economy_display::mass_cost(def)),
                SHORTFALL_INK,
            )
        } else {
            match c.context {
                Context::Factory(_) => ("Доступен к производству".into(), theme::CYAN),
                Context::Engineer(_) => ("Доступен к постройке".into(), theme::CYAN),
                _ => ("Свободное размещение".into(), theme::CYAN),
            }
        };

        for mut d in &mut dot {
            if d.0 != status_color {
                d.0 = status_color;
            }
        }

        let order_footer = order.map(DepotChoice::footer);
        let footer_str = match c.context {
            Context::Factory(_) if depot.is_some() =>
                order_footer.as_deref().unwrap_or("Проложите путь рядом с депо"),
            Context::Factory(_) if q.locked_tier.is_some() => "Выберите завод нужного уровня",
            Context::Factory(_) if q.mass_deficit.is_some() => "ЛКМ — в очередь · оплата по частям",
            Context::Engineer(_) if q.mass_deficit.is_some() => "ЛКМ — план · нужна доставка массы",
            Context::Factory(_) => {
                if compact {
                    "ЛКМ — заказ · Shift — ×5"
                } else {
                    "ЛКМ — заказ · Shift — ×5 · ПКМ — отмена"
                }
            }
            Context::Engineer(_) => {
                if compact {
                    "ЛКМ — план · Shift — очередь"
                } else {
                    "ЛКМ — план · Shift — очередь · ПКМ — отмена"
                }
            }
            Context::Sandbox if kind.rail_car() => "ЛКМ — выбрать, затем укажите полосу",
            Context::Sandbox if matches!(kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader) =>
                "Укажите место у пути выбранной стороны",
            _ if c.pending.is_some() => "Q/E — поворот · ЛКМ — поставить",
            _ => "ЛКМ — выбрать для размещения",
        };

        for (m, mut text, color) in &mut meta {
            let (want, want_col) = match *m {
                RecipeTooltipMeta::Title => (title_str.as_str(), None),
                RecipeTooltipMeta::Key => (key_str.as_str(), None),
                RecipeTooltipMeta::Role => (role_str, None),
                RecipeTooltipMeta::Status => (status_str.as_str(), Some(status_color)),
                RecipeTooltipMeta::Footer => (footer_str, None),
                RecipeTooltipMeta::StatVal(0) => (stat0_val.as_str(), Some(stat0_color)),
                RecipeTooltipMeta::StatVal(1) => (stat1_val.as_str(), Some(theme::TEXT)),
                RecipeTooltipMeta::StatVal(2) => (stat2_val.as_str(), Some(theme::TEXT)),
                RecipeTooltipMeta::StatVal(_) => (stat3_val.as_str(), Some(stat3_color)),
                RecipeTooltipMeta::StatSub(0) => ("масса", None),
                RecipeTooltipMeta::StatSub(1) => ("энергия", None),
                RecipeTooltipMeta::StatSub(2) => ("время", None),
                RecipeTooltipMeta::StatSub(_) => (stat3_sub, None),
            };
            if text.0 != want {
                text.0 = want.into();
            }
            if let (Some(mut tc), Some(c_want)) = (color, want_col) {
                if tc.0 != c_want {
                    tc.0 = c_want;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_recipe_choice(
    slot: usize,
    batch: usize,
    next: Context,
    c: &mut Catalog,
    scene: &mut Scene,
    panel: &mut panel::Panel,
    edit: &mut Workshop,
    force_new_train: bool,
    rail_planner: Option<&super::rail::RailPlanner>,
) -> bool {
    let list = choices(c, &scene.sim);
    let per_page = c.per_page.max(1);
    let Some(kind) = list.get(c.page * per_page + slot).copied() else {
        return false;
    };
    if let Context::Factory(actor) = next {
        let is_rail_depot = scene
            .sim
            .units
            .get(actor)
            .is_some_and(|u| u.kind == RangeUnitKind::RailDepot);
        let (depot_lanes, parked) = if is_rail_depot {
            let Some(options) = scene.sim.rail_depot_options(actor) else {
                scene.notice = "Депо ещё не подключено к пути".into();
                return false;
            };
            options
        } else {
            (1, [None; modding::rail::MAX_RAIL_LANES as usize])
        };
        let depot_lanes = depot_lanes.clamp(1, modding::rail::MAX_RAIL_LANES);
        let choice = DepotChoice::new(kind, rail_planner, depot_lanes, &parked, force_new_train);
        let DepotChoice { width, slots, train: couple_train } = choice;
        let mut accepted = 0usize;
        for _ in 0..batch.max(1) {
            let cmd = if is_rail_depot {
                Command::QueueRailCar {
                    depot: actor,
                    kind,
                    lanes_w: width,
                    len_slots: slots,
                    train: couple_train,
                }
            } else {
                Command::Produce { actor, kind }
            };
            if scene.sim.execute_command(cmd).accepted() {
                accepted += 1;
            } else {
                break;
            }
        }
        scene.notice = if is_rail_depot && accepted > 0 {
            let width_tag = if kind == RangeUnitKind::RailDeck {
                format!(" ({width}×{slots})")
            } else if kind == RangeUnitKind::RailLoco {
                format!(" ({width} пут.)")
            } else {
                String::new()
            };
            let couple_tag = match couple_train {
                Some(tid) => format!(" · сцепка к составу #{tid}"),
                None => " · новый состав".into(),
            };
            if let Some(need) = choice.short_track(&scene.sim, actor, kind) {
                format!("В очереди ×{accepted} · нужно {} от депо", depot_distance(need))
            } else if accepted > 1 {
                format!("{}{width_tag} ×{accepted} в очереди депо{couple_tag}", name(kind))
            } else {
                format!("{}{width_tag} в очереди депо{couple_tag}", name(kind))
            }
        } else if accepted > 1 {
            format!("{} ×{accepted} добавлено в очередь", name(kind))
        } else if accepted == 1 {
            format!("{} добавлен в очередь", name(kind))
        } else if let Some(req_t) = required_factory_tier(&scene.sim, actor, kind) {
            format!("{} недоступен: нужен завод T{req_t}", name(kind))
        } else {
            "Заказ не принят: проверьте очередь и состояние завода".into()
        };
        false
    } else {
        c.pending = Some(kind);
        c.hover = None;
        c.yaw = 0;
        if c.rail_placement().is_some() {
            // A previous targeting gesture must not hide the placement
            // sheet or consume the next left click on the railway.
            panel.clear_ground_modes();
            panel.electric_support_target = false;
        } else {
            panel.ground_fire = false;
        }
        panel.construction_kind = None;
        edit.drag_start = None;
        edit.drag_current = None;
        true
    }
}

// Only offline captures use the screen centre. Select an existing recipe
// through the regular sandbox handler, without constructing anything.
fn setup_rail_capture(
    case: &str,
    scene: &Scene,
    panel: &mut panel::Panel,
    edit: &mut Workshop,
) -> Option<RangeUnitKind> {
    let kind = match case {
        "rail-car-ghost" => RangeUnitKind::RailLoco,
        "rail-loader-ghost" => RangeUnitKind::RailLoader,
        _ => return None,
    };
    scene.out.as_ref()?;
    if scene.sim.expedition().is_some() || scene.sim.layout.is_none() {
        println!("RAIL_UI {case} unavailable: free placement requires a non-expedition map");
        return None;
    }
    if edit.layout.is_none() {
        edit.layout = scene.sim.layout.clone();
    }
    panel.free_placement = true;
    panel.construction_kind = None;
    Some(kind)
}

fn choose_rail_capture(
    kind: RangeUnitKind,
    c: &mut Catalog,
    scene: &mut Scene,
    panel: &mut panel::Panel,
    edit: &mut Workshop,
    per_page: usize,
) {
    if scene.out.is_none() || c.context != Context::Sandbox {
        return;
    }
    c.category = RAIL_CATEGORY;
    let list = choices(c, &scene.sim);
    let Some(index) = list.iter().position(|k| *k == kind) else {
        println!("RAIL_UI kind={kind:?} unavailable: recipe missing");
        return;
    };
    c.per_page = per_page.max(1);
    c.page = index / c.per_page;
    let slot = index % c.per_page;
    execute_recipe_choice(slot, 1, c.context, c, scene, panel, edit, false, None);
    println!("RAIL_UI kind={kind:?} page={} slot={slot} selected={:?}", c.page, c.pending);
}

fn trace_rail_capture(c: &mut Catalog, scene: &Scene, kind: RangeUnitKind, miss: Option<&str>) {
    if scene.paused && scene.captured >= world_bindings::camera_count().max(1) {
        return; // No extra shot during the screenshot writer's drain frames.
    }
    let case = if kind == RangeUnitKind::RailLoader { "rail-loader-ghost" } else { "rail-car-ghost" };
    let pose = c.ghost(kind).map(|(t, _)| (t.translation.to_array(), t.rotation.to_array()));
    let lane = c.rail_placement().and_then(|site| site.lane);
    let reason = miss.or(c.hover_issue.as_deref());
    let resolved = c.hover.is_some() && (c.rail_ghost.is_some() || c.portal_heading.is_some());
    let line = format!(
        "RAIL_UI {case} shot={} tick={} kind={kind:?} allied={} at={:?} lane={lane:?} track_aligned={resolved} pose_xyz_quat_xyzw={pose:?} valid={} reason={reason:?}",
        scene.captured, scene.sim.tick, c.allied, c.hover.map(|(at, _)| at),
        pose.is_some() && reason.is_none(),
    );
    if line != c.rail_capture_last {
        println!("{line}");
        c.rail_capture_last = line;
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn input(
    mut c: ResMut<Catalog>,
    mut scene: ResMut<Scene>,
    mut panel: ResMut<panel::Panel>,
    mut edit: ResMut<Workshop>,
    lab: Res<laboratory::Laboratory>,
    pilot: Res<pilot::Pilot>,
    (buttons, slot_cursors): (
        Query<(&Action, &Interaction), Changed<Interaction>>,
        Query<(&Slot, &Node, &Interaction, &RelativeCursorPosition)>,
    ),
    windows: Query<&Window>,
    cameras: Query<(&Camera, &GlobalTransform), With<GasCamera>>,
    roots: Query<
        &RelativeCursorPosition,
        (
            Or<(With<panel::PanelRoot>, With<panel::HitIsland>)>,
            Without<panel::LayoutOnly>,
        ),
    >,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    (streaming, menu, knobs, mut rail_planner, rail_ray): (
        Option<Res<streaming::Streaming>>,
        Option<Res<frontend::Menu>>,
        Option<Res<knobs::Overrides>>,
        Option<ResMut<rail::RailPlanner>>,
        rail::controls::PlacementRay,
    ),
) {
    if !lab.active() && !pilot.active() {
        for (action, interaction) in &buttons {
            if let (Action::Focus(engineer), Interaction::Pressed) = (*action, *interaction) {
                if let Some(id) = scene
                    .sim
                    .units
                    .iter()
                    .enumerate()
                    .find(|(id, u)| {
                        scene.sim.allied(*id)
                            && u.status.alive
                            && if engineer {
                                matches!(
                                    u.kind,
                                    RangeUnitKind::SkobaDrone | RangeUnitKind::Commander
                                )
                            } else {
                                is_kil_factory(u.kind)
                            }
                    })
                    .map(|(id, _)| id)
                {
                    edit.select_battle_unit(&scene.sim, id, false);
                } else {
                    scene.notice = if engineer {
                        "Нет доступных инженеров"
                    } else {
                        "Нет доступных заводов"
                    }
                    .into();
                }
            }
        }
    }
    if scene.out.is_some() && !c.capture_initialized {
        c.capture_initialized = true;
        let case = std::env::var("RTS_BUILD_CAPTURE_CASE").unwrap_or_default();
        c.rail_capture = setup_rail_capture(&case, &scene, &mut panel, &mut edit);
        if c.rail_capture.is_none() && case.starts_with("rail") && scene.sim.expedition().is_none() {
            if let Some(p) = rail_planner.as_deref_mut() {
                rail::controls::capture(&case, &scene.sim, &mut edit, &mut panel, p);
            }
        }
        let want = match case.as_str() {
            "factory" => Some(RangeUnitKind::KilFactoryT1),
            "engineer" => Some(RangeUnitKind::SkobaDrone),
            "plans" => Some(RangeUnitKind::Commander),
            "walker" => Some(RangeUnitKind::Walker04),
            _ => None,
        };
        if let Some(kind) = want {
            if let Some(actor) = scene
                .sim
                .units
                .iter()
                .enumerate()
                .find(|(i, u)| u.kind == kind && scene.sim.allied(*i))
                .map(|(i, _)| i)
            {
                if scene.sim.battle.phase == Phase::Setup {
                    let _ = scene.sim.start_battle();
                }
                panel.sandbox = false;
                edit.editing = false;
                edit.controlled = Some(actor);
                edit.selected_units = vec![actor];
                if matches!(case.as_str(), "plans" | "walker") {
                    scene.paused = true;
                    scene.view = 6;
                }
            }
        }
    }
    let planned = rail_planner.as_ref().map(|p| (
        p.active.then_some(p.lanes).or(p.depot_lanes_override), p.depot_len_slots,
    ));
    if c.planned_rail_form != planned {
        c.planned_rail_form = planned;
    }
    let next = if lab.active() || pilot.active() || menu.as_ref().is_some_and(|m| m.shown()) {
        Context::Hidden
    } else {
        view_context(&c, &scene.sim, &panel, &edit)
    };
    if c.generation != scene.generation || scene.sim.rail_placement_failure()
        .is_some_and(|(order, _, _)| c.rail_failure_seen != Some(order))
    {
        c.report_rail_failure(&mut scene);
    }
    if next != c.context || c.generation != scene.generation {
        c.context = next;
        c.generation = scene.generation;
        c.pending = None;
        c.hover = None;
        c.hover_tick = None;
        c.tier = 0;
        c.category = if matches!(next, Context::Factory(id)
            if scene.sim.units.get(id).is_some_and(|u| u.kind == RangeUnitKind::RailDepot)) {
            RAIL_CATEGORY
        } else { 0 };
        if next == Context::Sandbox && scene.out.is_some() {
            match std::env::var("RTS_BUILD_CAPTURE_CASE").as_deref() {
                Ok("rail") if scene.sim.expedition().is_none() => c.category = RAIL_CATEGORY,
                Ok("fleet") => c.category = 3,
                Ok("fleet-ghost") => {
                    c.category = 3;
                    c.pending = Some(RangeUnitKind::EclipseT1);
                }
                _ => {}
            }
        }
        c.page = 0;
        c.queue_page = 0;
        c.yaw = 0;
        c.allied = true;
        c.last_factory_exit = None;
        c.slot_pulse = None;
        panel.construction_kind = None;
        c.costs.clear();
        if let Some(kind) = c.rail_capture.filter(|_| scene.out.is_some() && next == Context::Sandbox) {
            let per_page = windows.single().map_or(5, |w| {
                catalogue_page_size(w.size() / panel::hud::scale(w.size()))
            });
            choose_rail_capture(kind, &mut c, &mut scene, &mut panel, &mut edit, per_page);
        }
        // A card may still depict the previously selected producer this frame.
        // Never interpret that old click using a different actor's recipes.
        return;
    }
    if next == Context::Hidden {
        return;
    }

    let ctrl_held = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let shift_held = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let alt_held = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    let batch = if ctrl_held {
        10
    } else if shift_held {
        5
    } else {
        1
    };

    let mut selected = false;
    for (action, interaction) in &buttons {
        if *interaction != Interaction::Pressed {
            continue;
        }
        if matches!(action, Action::Page(delta) if c.target_page(*delta) == c.page) {
            continue;
        }
        if !matches!(action, Action::Focus(_)) {
            scene.notice.clear();
        }
        match *action {
            #[cfg(test)]
            Action::DismissPlacement => {
                c.pending = None;
                c.hover = None;
                panel.construction_kind = None;
            }
            Action::Tier(t) => {
                c.tier = if t == 0 || c.tier == t { 0 } else { t };
                c.page = 0;
            }
            Action::Category(t) => {
                c.category = if t == 0 || c.category == t { 0 } else { t };
                if c.rail_tab() {
                    c.tier = 0;
                    c.pending = None;
                    c.hover = None;
                    panel.construction_kind = None;
                }
                c.page = 0;
            }
            Action::Page(delta) => {
                c.page = c.target_page(delta);
            }
            Action::ResetFilters => {
                c.category = 0;
                c.tier = 0;
                c.page = 0;
            }
            Action::Side(allied) if next == Context::Sandbox => {
                c.allied = allied;
                c.hover = None;
            }
            Action::Rotate if next == Context::Sandbox => {
                c.yaw = (c.yaw + 1) % 4;
                c.hover = None;
            }
            Action::GrebenMode => {
                if queue_actor(next, &scene.sim)
                    .is_some_and(|id| scene.sim.units[id].kind == RangeUnitKind::GrebenStorage)
                {
                    c.production_mode = !c.production_mode;
                    c.pending = None;
                    c.hover = None;
                    panel.construction_kind = None;
                    return;
                }
            }
            Action::Upgrade => {
                if let Context::Factory(actor) = next {
                    scene.notice = if scene.sim.upgrade_kil(actor) {
                        "Заказ улучшения принят"
                    } else {
                        "Улучшение недоступно: проверьте материал, тир и состояние завода"
                    }
                    .into();
                }
            }
            Action::Cancel => {
                let planner = match next {
                    Context::Engineer(actor)
                        if c.pending.is_none() && !scene.sim.order_queue(actor).is_empty() =>
                    {
                        Some(actor)
                    }
                    _ => None,
                };
                if let Some(actor) = planner {
                    scene.notice = if scene
                        .sim
                        .execute_command(Command::CancelLastOrder { actor })
                        .accepted()
                    {
                        "Последний приказ отменён; начатую стройку можно продолжить"
                    } else {
                        "Планов нет"
                    }
                    .into();
                } else if let Some(actor) =
                    queue_actor(next, &scene.sim).filter(|_| c.pending.is_none())
                {
                    let outcome = scene.sim.execute_command(Command::Cancel { actor });
                    scene.notice = if outcome.accepted() {
                        "Последний заказ отменён"
                    } else {
                        "Очередь пуста"
                    }
                    .into();
                } else {
                    c.pending = None;
                    c.hover = None;
                    panel.construction_kind = None;
                }
            }
            Action::Choose(slot) => {
                if execute_recipe_choice(
                    slot,
                    batch,
                    next,
                    &mut c,
                    &mut scene,
                    &mut panel,
                    &mut edit,
                    alt_held,
                    rail_planner.as_deref(),
                ) {
                    selected = true;
                }
            }
            _ => {}
        }
    }

    // RMB on a factory recipe slot cancels the tail order when it matches that slot's unit kind.
    if c.pending.is_none() && mouse.just_pressed(MouseButton::Right) {
        if let Context::Factory(actor) = next {
            if let Some((slot, _, _, _)) = slot_cursors.iter().find(|(_, n, i, cur)| {
                n.display != Display::None && (cur.cursor_over() || **i == Interaction::Hovered)
            }) {
                let list = choices(&c, &scene.sim);
                let per_page = c.per_page.max(1);
                if let Some(&kind) = list.get(c.page * per_page + slot.0) {
                    let q = scene.sim.production_queue(actor).unwrap_or_default();
                    if q.is_empty() {
                        scene.notice = "Очередь пуста".into();
                    } else if q.last() == Some(&kind) {
                        if scene.sim.execute_command(Command::Cancel { actor }).accepted() {
                            scene.notice = format!("Отменён заказ: {}", name(kind));
                        } else {
                            scene.notice = "Очередь пуста".into();
                        }
                    } else if let Some(&last_kind) = q.last() {
                        scene.notice = format!(
                            "Отменяется с конца очереди (последний заказ: {})",
                            name(last_kind)
                        );
                    }
                    mouse.reset(MouseButton::Right);
                }
            }
        }
    }

    // Recipe slot hotkeys Q W E R T Y U I O ONLY when NOT placing a building and NOT in rail planner (`P1-19`).
    if c.pending.is_none()
        && !alt_held
        && !edit.editing
        && !rail_planner.as_ref().is_some_and(|p| p.active)
        && !knobs.as_ref().is_some_and(|k| k.editing.is_some())
        && (!ctrl_held || matches!(next, Context::Factory(_)))
    {
        let list = choices(&c, &scene.sim);
        let per_page = if c.per_page > 0 {
            c.per_page
        } else {
            windows.single().map_or(5, |w| {
                catalogue_page_size(w.size() / panel::hud::scale(w.size()))
            })
        };
        let page_len = list
            .len()
            .saturating_sub(c.page * per_page.max(1))
            .min(per_page.max(1));
        for (slot, &(key, _)) in SLOT_HOTKEYS.iter().enumerate() {
            if slot >= page_len {
                break;
            }
            if recipe_shortcut(slot, &c, &panel).is_none() {
                continue;
            }
            if keys.just_pressed(key) {
                if c.per_page == 0 {
                    c.per_page = per_page;
                }
                if execute_recipe_choice(
                    slot,
                    batch,
                    next,
                    &mut c,
                    &mut scene,
                    &mut panel,
                    &mut edit,
                    alt_held,
                    rail_planner.as_deref(),
                ) {
                    selected = true;
                }
                keys.reset(key);
                break;
            }
        }
    }

    if c.pending.is_none() {
        return;
    }
    if keys.just_pressed(KeyCode::Escape) || mouse.just_pressed(MouseButton::Right) {
        c.pending = None;
        c.hover = None;
        panel.construction_kind = None;
        keys.reset(KeyCode::Escape);
        mouse.reset(MouseButton::Right);
        return;
    }
    if next == Context::Sandbox {
        for (key, step) in [(KeyCode::KeyQ, 3), (KeyCode::KeyE, 1)] {
            if keys.just_pressed(key) {
                c.yaw = (c.yaw + step) % 4;
                c.hover = None;
                keys.reset(key);
            }
        }
    }
    let rail_capture = scene.out.is_some() && c.rail_capture.is_some() && c.rail_capture == c.pending;
    if selected || (!rail_capture && roots.iter().any(|r| r.cursor_over())) {
        c.hover = None;
        return;
    }
    let Ok(window) = windows.single() else {
        return;
    };
    // Background captures have no OS cursor. Use the same ray and placement checks.
    let cursor = if rail_capture || (scene.out.is_some()
        && std::env::var("RTS_BUILD_CAPTURE_CASE").as_deref() == Ok("fleet-ghost"))
    {
        Some(window.size() * 0.5)
    } else {
        window.cursor_position().filter(|_| window.focused)
    };
    let Some(cursor) = cursor.filter(|_| !streaming.as_ref().is_some_and(|s| s.loading())) else {
        c.hover = None;
        return;
    };
    let kind = c.pending.expect("placement");
    let Ok((camera, transform)) = cameras.single() else {
        if rail_capture {
            c.hover = None;
            trace_rail_capture(&mut c, &scene, kind, Some("expected one GasCamera"));
        }
        return;
    };
    let Ok(ray) = camera.viewport_to_world(transform, cursor) else {
        if rail_capture {
            c.hover = None;
            trace_rail_capture(&mut c, &scene, kind, Some("camera projection unavailable"));
        }
        return;
    };
    if ray.direction.y.abs() < 0.001 {
        c.hover = None;
        if rail_capture {
            trace_rail_capture(&mut c, &scene, kind, Some("ray parallel to ground"));
        }
        return;
    }
    let rail_site = kind.rail_car()
        || matches!(kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader);
    let at = if rail_site {
        let allied = next != Context::Sandbox || c.allied;
        let Some(point) = rail_ray.point(&scene, ray, allied, kind.rail_car()) else {
            c.hover = None;
            if rail_capture {
                trace_rail_capture(&mut c, &scene, kind, Some("ray missed terrain and track"));
            }
            return;
        };
        point
    } else {
        let distance = (scene.sim.ground_level() as f32 - ray.origin.y) / ray.direction.y;
        if distance < 0.0 {
            c.hover = None;
            return;
        }
        let p = ray.origin + ray.direction * distance;
        let x = (p.x / 4.0).round() as i32 * 4;
        let z = (p.z / 4.0).round() as i32 * 4;
        [x, sim_core::blast::motion::floor(&scene.sim.world, x, z), z]
    };
    if c.hover.is_none_or(|(old, _)| old != at)
        || c.hover_tick != Some(scene.sim.tick)
        // Paused workers can publish an accepted request without a tick.
        || (rail_site && c.rail_hover_units != scene.sim.units.len())
        || mouse.just_pressed(MouseButton::Left)
    {
        let yaw = if next == Context::Sandbox { c.yaw } else { 0 };
        if c.hover_issue.as_deref() == Some(scene.notice.as_str()) {
            scene.notice.clear();
        }
        c.rail_ghost = None;
        c.rail_hover_units = scene.sim.units.len();
        c.portal_heading = if matches!(kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader) {
            scene.sim.sandbox_portal_heading(kind, next != Context::Sandbox || c.allied, at)
        } else {
            None
        };
        c.hover_issue = if next == Context::Sandbox && kind.rail_car() {
            let (pose, issue) = scene.sim.sandbox_car_hint(kind, c.allied, at, yaw);
            c.rail_ghost = pose.map(|(sample, lane)| (rail_ghost_transform(sample), lane));
            issue.map(str::to_owned)
        } else if next == Context::Sandbox && rail_site {
            scene.sim.sandbox_portal_preview(kind, c.allied, at, yaw)
                .err().map(str::to_owned)
        } else {
            placement_issue(&scene.sim, kind, at, yaw, next != Context::Sandbox)
        };
        c.hover = Some((at, c.hover_issue.is_some()));
        c.hover_tick = Some(scene.sim.tick);
    }
    if rail_capture {
        trace_rail_capture(&mut c, &scene, kind, None);
        return;
    }
    if mouse.just_pressed(MouseButton::Left) {
        if c.hover.is_some_and(|(_, invalid)| invalid) {
            // The live rail sheet already states this exact refusal.
            // Keep worker acknowledgements and other notices independent.
            if panel.drawer != 0 || c.rail_placement().is_none_or(|site| site.issue.is_none()) {
                scene.notice = c
                    .hover_issue
                    .clone()
                    .unwrap_or_else(|| "Здесь разместить нельзя".into());
            }
            mouse.reset(MouseButton::Left);
            return;
        }
        let rail_request = next == Context::Sandbox && rail_site && scene.sim.is_replica();
        let result = if rail_request {
            // A slot number is only known when the worker publishes the
            // actor. Keep the user's selection until then.
            scene.sim.execute_command(Command::PlaceSandboxUnit {
                kind,
                allied: c.allied,
                at,
                yaw: c.yaw,
            }).accepted().then_some(()).ok_or("Размещение отклонено. Проверьте занятость пути")
        } else if next == Context::Sandbox {
            scene
                .sim
                .place_sandbox_unit(kind, c.allied, at, c.yaw)
                .map(|id| {
                    edit.layout = scene.sim.layout.clone();
                    if c.allied {
                        edit.select_battle_unit(&scene.sim, id, false);
                    } else if !rail_site || edit.editing {
                        edit.selected = Some(Selection::Unit(id));
                    }
                })
        } else if engineer_selected(&scene.sim, &edit) {
            let queued = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
            match place_selected_building(&mut scene.sim, &edit, kind, at, queued) {
                Some(_) => Ok(()),
                None => Err("Стройплощадка недоступна или место уже занято"),
            }
        } else {
            Err("Выберите живого союзного инженера")
        };
        match result {
            Ok(()) => {
                scene.notice = if rail_request {
                    format!("{} · заявка отправлена", name(kind))
                } else if next == Context::Sandbox && rail_site {
                    format!("{} · размещение завершено", name(kind))
                } else if next == Context::Sandbox {
                    format!("Размещён {} · без сброса симуляции", name(kind))
                } else if edit
                    .controlled
                    .is_some_and(|id| scene.sim.units[id].kind == RangeUnitKind::Commander)
                {
                    "План принят · Shift: очередь · ПКМ строителем по площадке: продолжить".into()
                } else if edit
                    .controlled
                    .is_some_and(|id| scene.sim.units[id].kind == RangeUnitKind::SkobaDrone)
                {
                    "Выбранные дроны строят эту площадку".into()
                } else {
                    "Стройплощадка создана. Дроны доставляют материал со склада".into()
                };
                if !keys.pressed(KeyCode::ShiftLeft) && !keys.pressed(KeyCode::ShiftRight) {
                    c.pending = None;
                }
                c.hover = None;
            }
            Err(e) => {
                if rail_request {
                    c.hover = Some((at, true));
                    c.hover_issue = Some(e.into());
                }
                scene.notice = e.into();
            }
        }
        mouse.reset(MouseButton::Left);
    }
}

fn placement_issue(
    sim: &BlastRange,
    kind: RangeUnitKind,
    at: [i32; 3],
    yaw: u8,
    engineer: bool,
) -> Option<String> {
    use sim_core::blast::placement::{Rejection, Validator};
    let validator = Validator::default();
    if let Err(issue) = validator.runtime(sim, kind, at, yaw) {
        return Some(match issue {
            Rejection::Outside
                if validator.runtime_bounds(kind, at, yaw).1[1] >= sim.size()[1] as i32 - 1 =>
            {
                let top = validator.runtime_bounds(kind, at, yaw).1[1];
                format!(
                    "Недостаточно высоты карты: верх здания {:.1} м, потолок {:.1} м",
                    top as f32 / 10.0,
                    sim.size()[1] as f32 / 10.0
                )
            }
            Rejection::Outside => "Часть здания выходит за край карты".into(),
            Rejection::Terrain => "Корпус пересекается с грунтом или препятствием".into(),
            Rejection::Units => "Место занято юнитом, зданием или планом стройки".into(),
            Rejection::Layout(message) => message,
        });
    }
    (engineer && !sim.can_construct(kind, true, at))
        .then(|| "Стройплощадка недоступна: ограничение строительства".into())
}

fn label(p: &mut ChildSpawnerCommands, font: &TextFont, text: &str, size: f32) -> Entity {
    p.spawn((
        Text::new(text),
        TextFont {
            font_size: FontSize::Px(size),
            ..font.clone()
        },
        TextColor(theme::TEXT),
        Pickable::IGNORE,
    ))
    .id()
}

fn button(p: &mut ChildSpawnerCommands, font: &TextFont, text: &str, action: Action) -> Entity {
    let mut e = p.spawn((
        Button,
        theme::Style::Pixel,
        action,
        optical_ui::Finish::pixel(0),
        RelativeCursorPosition::default(),
        Node {
            column_gap: px(4),
            padding: UiRect::axes(px(9.), px(5.)),
            align_items: AlignItems::Center,
            border: UiRect::bottom(px(2)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(Color::NONE),
    ));
    e.with_children(|p| {
        let id = label(p, font, text, 13.0);
        match action {
            Action::Rotate => { p.commands().entity(id).insert(Caption::Rotation); }
            Action::Cancel => { p.commands().entity(id).insert(Caption::CancelPlacement); }
            _ => {}
        }
    });
    e.id()
}

pub fn shortcuts(p: &mut ChildSpawnerCommands, font: &TextFont) {
    button(p, font, "Инженер", Action::Focus(true));
    button(p, font, "Завод", Action::Focus(false));
}

fn spawn_tooltip_stat(
    p: &mut ChildSpawnerCommands,
    font: &TextFont,
    idx: usize,
    icon: StaticIcon,
    icon_color: Color,
) {
    p.spawn((
        Node {
            flex_basis: px(0),
            flex_grow: 1.,
            min_width: px(0),
            align_items: AlignItems::Baseline,
            column_gap: px(4),
            overflow: Overflow::clip_x(),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        p.spawn((
            icon,
            ImageNode {
                color: icon_color,
                ..default()
            },
            Node {
                width: px(12),
                height: px(12),
                flex_shrink: 0.,
                align_self: AlignSelf::Center,
                ..default()
            },
            Pickable::IGNORE,
        ));
        p.spawn((
            RecipeTooltipMeta::StatVal(idx),
            Text::new("—"),
            TextFont {
                font_size: FontSize::Px(14.0),
                ..theme::data_font(font)
            },
            TextLayout::no_wrap(),
            TextColor(theme::TEXT),
            Pickable::IGNORE,
        ));
        p.spawn((
            RecipeTooltipMeta::StatSub(idx),
            Text::new(""),
            TextFont {
                font_size: FontSize::Px(12.0),
                ..font.clone()
            },
            TextLayout::no_wrap(),
            TextColor(theme::MUTED),
            Pickable::IGNORE,
        ));
    });
}

fn spawn_page_arrow(p: &mut ChildSpawnerCommands, font: &TextFont, delta: i32, glyph: &str) {
    p.spawn((
        Button,
        theme::Style::Pixel,
        panel::HitIsland,
        RelativeCursorPosition::default(),
        Action::Page(delta),
        PageArrow(delta),
        Node {
            width: px(22),
            height: px(84),
            flex_shrink: 0.,
            align_self: AlignSelf::Center,
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            border: UiRect::bottom(px(2)),
            display: Display::None,
            ..default()
        },
        BackgroundColor(Color::srgba(0.016, 0.032, 0.048, 0.48)),
        BorderColor::all(Color::NONE),
    ))
    .with_children(|p| {
        p.spawn((
            Caption::PageGlyph(delta),
            Text::new(glyph),
            TextFont {
                font_size: FontSize::Px(16.0),
                ..font.clone()
            },
            TextColor(theme::CYAN),
            Pickable::IGNORE,
        ));
        if delta > 0 {
            let index = label(p, &theme::data_font(font), "", 12.);
            p.commands().entity(index).insert((Caption::PageIndex, TextLayout::no_wrap()));
        }
    });
}

pub fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    production_hud::build(commands, camera, font);
    rail::controls::build(commands, camera, font);

    // Floating quote: readable wrapping title, quiet key annotation and native telemetry.
    commands
        .spawn((
            RecipeTooltip,
            panel::PanelRoot,
            theme::Style::Pixel,
            ui_motion::Target::panel(ui_motion::Role::Tooltip),
            UiTargetCamera(camera),
            GlobalZIndex(40),
            FocusPolicy::Pass,
            Pickable::IGNORE,
            RelativeCursorPosition::default(),
            Node {
                position_type: PositionType::Absolute,
                width: px(304),
                border: UiRect::all(px(1)),
                padding: UiRect::axes(px(11), px(8)),
                flex_direction: FlexDirection::Column,
                row_gap: px(5),
                display: Display::None,
                ..default()
            },
            BackgroundColor(theme::PANEL_TOOLTIP),
            BorderColor::all(theme::CYAN.with_alpha(0.36)),
        ))
        .with_children(|p| {
            theme::corners_sized(p, 7., theme::INSTRUMENT.with_alpha(0.44));
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(1),
                    right: px(1),
                    top: px(0),
                    height: px(1),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.62, 0.86, 1.0, 0.10)),
                Pickable::IGNORE,
            ));
            p.spawn((
                Node {
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::FlexStart,
                    column_gap: px(8),
                    width: percent(100),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Node {
                        min_width: px(0),
                        flex_grow: 1.,
                        flex_basis: px(0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    p.spawn((
                        RecipeTooltipMeta::Title,
                        Text::new(""),
                        TextFont {
                            font_size: FontSize::Px(18.0),
                            ..font.clone()
                        },
                        TextLayout::default(),
                        Node { width: percent(100), ..default() },
                        bevy::text::LetterSpacing::Px(0.7),
                        TextColor(theme::TEXT),
                        Pickable::IGNORE,
                    ));
                });
                p.spawn((
                    RecipeTooltipKeyBox,
                    Node {
                        padding: UiRect::axes(px(2), px(1)),
                        border: UiRect::ZERO,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        flex_shrink: 0.,
                        ..default()
                    },
                    BackgroundColor(Color::NONE),
                    BorderColor::all(theme::FRAME),
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    p.spawn((
                        RecipeTooltipMeta::Key,
                        Text::new(""),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..theme::data_font(font)
                        },
                        TextLayout::no_wrap(),
                        TextColor(theme::MUTED),
                        Pickable::IGNORE,
                    ));
                });
            });
            p.spawn((
                RecipeTooltipMeta::Role,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..font.clone()
                },
                TextColor(theme::MUTED),
                Pickable::IGNORE,
            ));
            p.spawn((
                Node {
                    width: percent(100),
                    height: px(1),
                    margin: UiRect::vertical(px(1)),
                    ..default()
                },
                BackgroundColor(theme::FRAME),
                Pickable::IGNORE,
            ));
            // 2x2 clean telemetry grid with 12x12 .rgba icons.
            p.spawn((
                Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Node {
                        width: percent(100),
                        column_gap: px(8),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    spawn_tooltip_stat(p, font, 0, StaticIcon::Box, theme::INSTRUMENT);
                    spawn_tooltip_stat(p, font, 1, StaticIcon::Zap, theme::INSTRUMENT);
                });
                p.spawn((
                    Node {
                        width: percent(100),
                        column_gap: px(8),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    spawn_tooltip_stat(
                        p,
                        font,
                        2,
                        StaticIcon::Clock,
                        theme::LAVENDER.with_alpha(0.86),
                    );
                    spawn_tooltip_stat(p, font, 3, StaticIcon::Zap, theme::INSTRUMENT);
                });
            });
            p.spawn((
                Node {
                    width: percent(100),
                    height: px(1),
                    margin: UiRect::vertical(px(1)),
                    ..default()
                },
                BackgroundColor(theme::FRAME),
                Pickable::IGNORE,
            ));
            p.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(2),
                    width: percent(100),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|p| {
                p.spawn((
                    Node {
                        align_items: AlignItems::Center,
                        column_gap: px(6),
                        width: percent(100),
                        overflow: Overflow::clip_x(),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    p.spawn((
                        RecipeTooltipDot,
                        Node {
                            width: px(5),
                            height: px(5),
                            flex_shrink: 0.,
                            ..default()
                        },
                        BackgroundColor(theme::CYAN),
                        Pickable::IGNORE,
                    ));
                    p.spawn((
                        RecipeTooltipMeta::Status,
                        Text::new(""),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..font.clone()
                        },
                        TextLayout::no_wrap(),
                        TextColor(theme::CYAN),
                        Pickable::IGNORE,
                    ));
                });
                p.spawn((
                    Node {
                        width: percent(100),
                        overflow: Overflow::clip_x(),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    p.spawn((
                        RecipeTooltipMeta::Footer,
                        Text::new(""),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..font.clone()
                        },
                        TextLayout::no_wrap(),
                        TextColor(theme::MUTED),
                        Pickable::IGNORE,
                    ));
                });
            });
            p.spawn((
                RecipeTooltipNotch,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(48),
                    bottom: px(-14),
                    width: px(1),
                    height: px(14),
                    border: UiRect {
                        bottom: px(0),
                        left: px(1),
                        right: px(0),
                        top: px(0),
                    },
                    ..default()
                },
                BackgroundColor(Color::NONE),
                BorderColor::all(theme::INSTRUMENT.with_alpha(0.48)),
                Pickable::IGNORE,
            ));
        });

    commands
        .spawn((
            Root,
            panel::LayoutOnly,
            Pickable::IGNORE,
            FocusPolicy::Pass,
            panel::PanelRoot,
            RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            GlobalZIndex(10),
            Node {
                position_type: PositionType::Absolute,
                left: px(186),
                right: px(320),
                bottom: px(72),
                height: px(HEIGHT),
                max_width: px(720),
                padding: UiRect::all(px(0)),
                row_gap: px(6),
                flex_direction: FlexDirection::Column,
                border: UiRect::ZERO,
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::NONE),
            BorderColor::all(Color::NONE),
        ))
        .with_children(|p| {
            // Shared type filter for the sandbox, engineer and production docks.
            p.spawn((
                CatalogPart::Filters,
                panel::HitIsland,
                RelativeCursorPosition::default(),
                BackgroundColor(Color::srgba(0.014, 0.028, 0.040, 0.69)),
                BorderColor::all(Color::NONE),
                Node {
                    padding: UiRect::axes(px(6), px(2)),
                    border: UiRect::ZERO,
                    align_self: AlignSelf::FlexStart,
                    max_width: percent(100),
                    column_gap: px(10),
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|p| {
                p.spawn((
                    FactoryLine,
                    Pickable::IGNORE,
                    Node {
                        display: Display::None,
                        align_items: AlignItems::Center,
                        column_gap: px(6),
                        flex_shrink: 0.,
                        padding: UiRect::ZERO,
                        border: UiRect::ZERO,
                        ..default()
                    },
                    BackgroundColor(Color::NONE),
                    BorderColor::all(Color::NONE),
                ))
                .with_children(|p| {
                    // Reference instrument: current silhouette, progress/time cell, then FIFO cards.
                    p.spawn((Node { width:px(44),height:px(44),flex_shrink:0.,border:UiRect::all(px(1)),border_radius:BorderRadius::MAX,align_items:AlignItems::Center,justify_content:JustifyContent::Center,..default() },BackgroundColor(theme::CYAN.with_alpha(0.06)),BorderColor::all(theme::CYAN.with_alpha(0.34)),Pickable::IGNORE))
                        .with_children(|p| {
                            for segment in 0..QUEUE_RING_SEGMENTS {
                                let a = segment as f32 * std::f32::consts::TAU / QUEUE_RING_SEGMENTS as f32 - std::f32::consts::FRAC_PI_2;
                                p.spawn((QueueWidget,QueuePip(usize::MAX,segment),Node {position_type:PositionType::Absolute,left:px(19.5+19.*a.cos()),top:px(20.+19.*a.sin()),width:px(3.2),height:px(2),..default()},UiTransform::from_rotation(Rot2::radians(a+std::f32::consts::FRAC_PI_2)),BackgroundColor(theme::FRAME),Pickable::IGNORE));
                            }
                            p.spawn((QueueImage(0),ImageNode::default(),Node {width:px(32),height:px(23),..default()},Pickable::IGNORE));
                        });
                    let data = theme::data_font(font);
                    p.spawn((Node {width:px(46),height:px(44),flex_shrink:0.,padding:UiRect::axes(px(5),px(1)),border:UiRect::all(px(1)),flex_direction:FlexDirection::Column,justify_content:JustifyContent::SpaceEvenly,align_items:AlignItems::Center,..default()},BorderColor::all(theme::CYAN.with_alpha(0.27)),BackgroundColor(theme::CYAN.with_alpha(0.085)),Pickable::IGNORE)).with_children(|p| {
                        let progress = label(p, &data, "", 16.);
                        p.commands().entity(progress).insert((Caption::LineProgress,TextColor(theme::TEXT),TextLayout::no_wrap()));
                        let clock = label(p, &data, "", 14.);
                        p.commands().entity(clock).insert((Caption::LineClock,TextColor(theme::INSTRUMENT),TextLayout::no_wrap()));
                    });
                    // Keep filter hit targets stationary when the FIFO advances.
                    p.spawn((CatalogPart::QueuePreview,Node {width:px(98),column_gap:px(6),flex_shrink:0.,align_items:AlignItems::Center,..default()},Pickable::IGNORE)).with_children(|p| {
                        for slot in 1..=2 {
                            p.spawn((QueueWidget,QueueCard(slot),Interaction::default(),RelativeCursorPosition::default(),Node {width:px(46),height:px(44),flex_shrink:0.,border:UiRect::all(px(1)),align_items:AlignItems::Center,justify_content:JustifyContent::Center,..default()},BackgroundColor(theme::CYAN.with_alpha(0.035)),BorderColor::all(theme::CYAN.with_alpha(0.08)))).with_children(|p| {
                                p.spawn((QueueImage(slot),ImageNode::default(),Node {width:px(36),height:px(26),..default()},Pickable::IGNORE));
                                p.spawn((Text::new(format!("{}",slot+1)),TextFont {font_size:FontSize::Px(12.),..data.clone()},TextColor(theme::MUTED),Node {position_type:PositionType::Absolute,right:px(3),top:px(1),..default()},Pickable::IGNORE));
                            });
                        }
                    });
                });
                for (cat_id, cat_name) in [(0u8, "Все"), (1, "Техника"), (2, "Постройки"), (RAIL_CATEGORY, "Поезда"), (3, "Новые")] {
                    p.spawn((
                        Button,
                        theme::Style::Pixel,
                        CategoryTab(cat_id),
                        Action::Category(cat_id),
                        optical_ui::Finish::pixel_filter(cat_id),
                        RelativeCursorPosition::default(),
                        Node {
                            padding: UiRect::axes(px(6), px(2)),
                            align_items: AlignItems::Center,
                            border: UiRect::bottom(px(2)),
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                        BorderColor::all(Color::NONE),
                    ))
                    .with_children(|p| {
                        p.spawn((
                            CategoryTabText(cat_id),
                            Text::new(cat_name),
                            TextFont {
                                font_size: FontSize::Px(12.5),
                                weight: bevy::text::FontWeight::NORMAL,
                                ..font.clone()
                            },
                            TextLayout::no_wrap(),
                            TextColor(theme::MUTED),
                            Pickable::IGNORE,
                        ));
                    });
                }
                rail::controls::launcher(p, font);
            });

            // Main horizontal row: [Vertical Tier Column] [‹] [Recipe Slots 104x96] [›] [× Cancel].
            p.spawn((
                CatalogPart::Row,
                Node {
                    column_gap: px(6),
                    width: percent(100),
                    height: px(96),
                    flex_grow: 0.0,
                    flex_shrink: 0.0,
                    align_items: AlignItems::Stretch,
                    ..default()
                },
            ))
            .with_children(|p| {
                // Compact vertical T1..T4 selector to the left of the slots.
                p.spawn((
                    panel::HitIsland,
                    RelativeCursorPosition::default(),
                    Node {
                        width: px(36),
                        height: percent(100),
                        flex_shrink: 0.,
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween,
                        row_gap: px(2),
                        padding: UiRect::vertical(px(2)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.014, 0.028, 0.040, 0.22)),
                ))
                .with_children(|p| {
                    for t in 1u8..=4 {
                        p.spawn((
                            Button,
                            theme::Style::Pixel,
                            TierTab(t),
                            Action::Tier(t),
                            optical_ui::Finish::pixel_filter(t),
                            ui_motion::Target {
                                role: ui_motion::Role::Tab,
                                group: 1,
                                active: Some(false),
                            },
                            RelativeCursorPosition::default(),
                            Node {
                                width: percent(100),
                                flex_grow: 1.,
                                padding: UiRect::horizontal(px(3)),
                                column_gap: px(2),
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                border: UiRect::left(px(2)),
                                ..default()
                            },
                            BackgroundColor(Color::NONE),
                            BorderColor::all(Color::NONE),
                        ))
                        .with_children(|p| {
                            p.spawn((
                                TierTabText(t),
                                Text::new(format!("T{t}")),
                                TextFont {
                                    font_size: FontSize::Px(12.0),
                                    ..theme::data_font(font)
                                },
                                TextLayout::no_wrap(),
                                TextColor(theme::LAVENDER.with_alpha(0.86)),
                                Pickable::IGNORE,
                            ));
                            p.spawn((
                                SlotSubNode,
                                TierTabLock(t),
                                StaticIcon::Lock,
                                ImageNode {
                                    color: theme::MUTED.with_alpha(0.50),
                                    ..default()
                                },
                                Node {
                                    width: px(9),
                                    height: px(9),
                                    flex_shrink: 0.,
                                    display: Display::None,
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ));
                        });
                    }
                });

                spawn_page_arrow(p, font, -1, "‹");

                for slot in 0..SLOTS {
                    p.spawn((
                        Button,
                        theme::Style::Pixel,
                        panel::HitIsland,
                        RelativeCursorPosition::default(),
                        Action::Choose(slot),
                        Slot(slot),
                        optical_ui::Finish::pixel(2),
                        Node {
                            flex_grow: 0.0,
                            flex_shrink: 1.0,
                            flex_basis: px(104),
                            min_width: px(72),
                            height: percent(100),
                            min_height: px(0),
                            flex_direction: FlexDirection::Column,
                            justify_content: JustifyContent::FlexStart,
                            padding: UiRect {
                                left: px(5),
                                right: px(5),
                                top: px(8),
                                bottom: px(4),
                            },
                            border: UiRect::bottom(px(2)),
                            align_items: AlignItems::Center,
                            row_gap: px(2),
                            ..default()
                        },
                        BackgroundColor(SLOT_IDLE_BG),
                        BorderColor::all(Color::NONE),
                    ))
                    .with_children(|p| {
                        p.spawn((QuoteSource(slot), Visibility::Hidden, Pickable::IGNORE,
                                Node { position_type: PositionType::Absolute, left: px(2), right: px(2),
                                    top: px(0), height: px(7),
                                    border: UiRect { top: px(2), left: px(1), right: px(1), bottom: px(0) },
                                    ..default() },
                                BorderColor::all(theme::FOCUS)));
                        if let Some(&(_, hk)) = SLOT_HOTKEYS.get(slot) {
                            p.spawn((
                                Caption::Hotkey(slot),
                                Text::new(hk),
                                TextFont {
                                    font_size: FontSize::Px(12.0),
                                    ..theme::data_font(font)
                                },
                                TextColor(theme::MUTED.with_alpha(0.72)),
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: px(5),
                                    top: px(3),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ));
                        }
                        p.spawn((
                            Caption::Tier(slot),
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                ..theme::data_font(font)
                            },
                            TextColor(theme::LAVENDER.with_alpha(0.82)),
                            Node {
                                position_type: PositionType::Absolute,
                                right: px(5),
                                top: px(3),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        // 72x38 technical schematic box (>= 14px horizontal breathing room in 104px slot) + 24x24 box placeholder.
                        p.spawn((
                            SlotThumbBox(slot),
                            Node {
                                width: px(72),
                                height: px(38),
                                flex_shrink: 0.0,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|p| {
                            p.spawn((
                                SlotSubNode,
                                Picture(slot),
                                ImageNode::default(),
                                Node {
                                    width: percent(100),
                                    height: percent(100),
                                    display: Display::None,
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ));
                            p.spawn((
                                SlotSubNode,
                                SlotPlaceholder(slot),
                                StaticIcon::Box,
                                ImageNode {
                                    color: theme::MUTED.with_alpha(0.40),
                                    ..default()
                                },
                                Node {
                                    width: px(24),
                                    height: px(24),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ));
                        });
                        // Single-line unit name.
                        p.spawn((
                            Node {
                                width: percent(100),
                                justify_content: JustifyContent::Center,
                                overflow: Overflow::clip_x(),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|p| {
                            let id = label(p, font, "", 14.0);
                            p.commands().entity(id).insert((
                                Caption::Item(slot),
                                bevy::text::LineHeight::Px(15.0),
                                TextLayout::no_wrap(),
                            ));
                        });
                        // Keep both resource prices visible at every viewport size.
                        p.spawn((
                            SlotCostRow(slot),
                            Node {
                                width: percent(100),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                column_gap: px(6),
                                overflow: Overflow::clip_x(),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.025, 0.045, 0.065, 0.84)),
                            Pickable::IGNORE,
                        ))
                        .with_children(|p| {
                            p.spawn((
                                SlotSubNode,
                                SlotCostPart::MassBox(slot),
                                Node {
                                    align_items: AlignItems::Center,
                                    column_gap: px(2),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|p| {
                                p.spawn((
                                    StaticIcon::Box,
                                    ImageNode {
                                        color: theme::INSTRUMENT,
                                        ..default()
                                    },
                                    Node {
                                        width: px(10),
                                        height: px(10),
                                        flex_shrink: 0.,
                                        ..default()
                                    },
                                    Pickable::IGNORE,
                                ));
                                p.spawn((
                                    SlotCostPart::MassText(slot),
                                    Text::new(""),
                                    TextFont {
                                        font_size: FontSize::Px(12.0),
                                        ..theme::data_font(font)
                                    },
                                    TextLayout::no_wrap(),
                                    TextColor(theme::TEXT.with_alpha(0.88)),
                                    Pickable::IGNORE,
                                ));
                            });
                            p.spawn((
                                SlotSubNode,
                                SlotCostPart::ZapBox(slot),
                                Node {
                                    align_items: AlignItems::Center,
                                    column_gap: px(2),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|p| {
                                p.spawn((
                                    StaticIcon::Zap,
                                    ImageNode {
                                        color: theme::INSTRUMENT,
                                        ..default()
                                    },
                                    Node {
                                        width: px(10),
                                        height: px(10),
                                        flex_shrink: 0.,
                                        ..default()
                                    },
                                    Pickable::IGNORE,
                                ));
                                p.spawn((
                                    SlotCostPart::EnergyText(slot),
                                    Text::new(""),
                                    TextFont {
                                        font_size: FontSize::Px(12.0),
                                        ..theme::data_font(font)
                                    },
                                    TextLayout::no_wrap(),
                                    TextColor(theme::TEXT.with_alpha(0.82)),
                                    Pickable::IGNORE,
                                ));
                            });
                            p.spawn((
                                SlotSubNode,
                                SlotCostPart::LockBox(slot),
                                Node {
                                    display: Display::None,
                                    align_items: AlignItems::Center,
                                    column_gap: px(3),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|p| {
                                p.spawn((
                                    StaticIcon::Lock,
                                    ImageNode {
                                        color: theme::LAVENDER.with_alpha(0.75),
                                        ..default()
                                    },
                                    Node {
                                        width: px(10),
                                        height: px(10),
                                        flex_shrink: 0.,
                                        ..default()
                                    },
                                    Pickable::IGNORE,
                                ));
                                p.spawn((
                                    SlotCostPart::LockText(slot),
                                    Text::new(""),
                                    TextFont {
                                        font_size: FontSize::Px(12.0),
                                        ..font.clone()
                                    },
                                    TextLayout::no_wrap(),
                                    TextColor(theme::LAVENDER.with_alpha(0.78)),
                                    Pickable::IGNORE,
                                ));
                            });
                        });
                        // Keep the quantity inside the thumbnail, clear of both price columns.
                        p.spawn((
                            SlotSubNode,
                            SlotCostPart::QueueCount(slot),
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                ..theme::data_font(font)
                            },
                            TextLayout::no_wrap(),
                            TextColor(theme::AMBER),
                            BackgroundColor(theme::PANEL),
                            Node {
                                position_type: PositionType::Absolute,
                                right: px(4),
                                top: px(19),
                                padding: UiRect::horizontal(px(2)),
                                display: Display::None,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        // Active assembly 2px AMBER progress bar + completion pulse along slot bottom.
                        p.spawn((
                            SlotSubNode,
                            SlotProgress(slot),
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(0),
                                bottom: px(0),
                                height: px(2),
                                width: percent(0),
                                display: Display::None,
                                ..default()
                            },
                            BackgroundColor(theme::AMBER),
                            Pickable::IGNORE,
                        ));
                    });
                }

                p.spawn((
                    SlotSubNode, EmptyRecipes, panel::HitIsland, RelativeCursorPosition::default(),
                    Node {
                        display: Display::None,
                        align_self: AlignSelf::Center,
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::FlexStart,
                        padding: UiRect::axes(px(10), px(5)),
                        row_gap: px(3),
                        ..default()
                    },
                    BackgroundColor(theme::PANEL_GLASS),
                )).with_children(|p| {
                    let reason = label(p, font, "", 14.);
                    p.commands().entity(reason).insert(Caption::EmptyReason);
                    button(p, font, "Сбросить фильтры", Action::ResetFilters);
                });
                spawn_page_arrow(p, font, 1, "›");

                p.spawn((
                    Button,
                    theme::Style::Pixel,
                    panel::HitIsland,
                    CatalogCancelButton,
                    Action::Cancel,
                    RelativeCursorPosition::default(),
                    Node {
                        width: px(28),
                        height: px(28),
                        flex_shrink: 0.0,
                        align_self: AlignSelf::Center,
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        border: UiRect::all(px(1)),
                        display: Display::None,
                        ..default()
                    },
                    BackgroundColor(SLOT_IDLE_BG),
                    BorderColor::all(theme::FRAME),
                ))
                .with_children(|p| {
                    p.spawn((
                        StaticIcon::Close,
                        ImageNode {
                            color: theme::DANGER.with_alpha(0.84),
                            ..default()
                        },
                        Node {
                            width: px(13),
                            height: px(13),
                            flex_shrink: 0.0,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                    let hint = label(p, font, "", 13.);
                    p.commands().entity(hint).insert((Caption::CancelOrderHint, TextLayout::no_wrap()));
                });
            });
        });

    // AuxRoot: sandbox placement tools, Greben mode switch, and builder plan Cancel ONLY (no factory Upgrade/Page/Cancel).
    commands
        .spawn((
            AuxRoot,
            panel::PanelRoot,
            panel::HitIsland,
            theme::Style::Pixel,
            RelativeCursorPosition::default(),
            UiTargetCamera(camera),
            GlobalZIndex(12),
            Node {
                position_type: PositionType::Absolute,
                right: px(16),
                bottom: px(136),
                max_width: px(440),
                padding: UiRect::axes(px(8), px(4)),
                border: UiRect::ZERO,
                column_gap: px(6),
                row_gap: px(4),
                flex_wrap: FlexWrap::Wrap,
                display: Display::None,
                ..default()
            },
            BackgroundColor(theme::PANEL_GLASS),
            BorderColor::all(Color::NONE),
        ))
        .with_children(|p| {
            theme::corners(p);
            for (side, n) in [(true, "Свои"), (false, "Враги")] {
                let id = button(p, font, n, Action::Side(side));
                p.commands().entity(id).insert(SandboxControl(0));
            }
            let id = button(p, font, rotation_label(None), Action::Rotate);
            p.commands().entity(id).insert(SandboxControl(4));
            let id = button(p, font, "Стройка / Техника", Action::GrebenMode);
            p.commands().entity(id).insert(SandboxControl(2));
            let id = button(p, font, "Отмена плана", Action::Cancel);
            p.commands().entity(id).insert(SandboxControl(3));
        });
    queue_ui_icons_init(commands);
}

/// Resolve the catalogue after this frame's world projection is known.
#[derive(Component)]
pub struct AuxRoot;

// The action column is 226 px wide (320 in compact mode). Keep placement
// buttons inside it even if the rail sheet occupies the full centre strip.
const RAIL_TOOL_WIDTH: f32 = 204.;

fn rotation_label(kind: Option<RangeUnitKind>) -> &'static str {
    match kind {
        Some(k) if k.rail_car() => "Развернуть",
        Some(RangeUnitKind::RailDepot | RangeUnitKind::RailLoader) => "Поворот вне пути",
        _ => "Повернуть · Q/E",
    }
}

#[derive(Component)]
pub(super) struct FactoryLine;

pub fn sync_visibility(
    catalog: Res<Catalog>,
    _spatial: Res<spatial_ui::State>,
    planner: Option<Res<rail::RailPlanner>>,
    mut roots: Query<(Has<AuxRoot>, Has<FactoryLine>, &mut Node), Or<(With<Root>, With<AuxRoot>, With<FactoryLine>)>>,
) {
    for (aux, line, mut node) in &mut roots {
        let next = if catalog.legacy_requested
            && !catalog.colony_hud
            && !planner.as_ref().is_some_and(|p| p.active)
            && (!line || matches!(catalog.context, Context::Factory(_)))
            && (!aux || (catalog.context != Context::Hidden && catalog.aux_visible))
        {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != next {
            node.display = next;
        }
    }
}

/// All bounds depend on the viewport, never on which actor is selected.
#[allow(clippy::type_complexity)]
pub fn responsive(
    windows: Query<&Window>,
    scale: Res<UiScale>,
    catalog: Option<Res<Catalog>>,
    mut nodes: Query<
        (
            &mut Node,
            Option<&Root>,
            Option<&AuxRoot>,
            Option<&Slot>,
            Option<&SlotThumbBox>,
            Option<&CatalogPart>,
            Option<&PageArrow>,
            Option<&SlotCostRow>,
        ),
        Or<(
            With<Root>,
            With<AuxRoot>,
            With<Slot>,
            With<SlotThumbBox>,
            With<CatalogPart>,
            With<PageArrow>,
            With<SlotCostRow>,
        )>,
    >,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let viewport = window.size() / scale.0.max(0.01);
    let compact = is_compact_dock(viewport);
    for (mut node, root, aux, slot, thumb_box, part, arrow, cost_row) in &mut nodes {
        if root.is_some() {
            let left = px(catalogue_left(viewport));
            let width = px(catalogue_width(viewport));
            let bottom = px(catalogue_bottom(viewport));
            if node.left != left { node.left = left; }
            if node.width != width { node.width = width; }
            if node.max_width != width { node.max_width = width; }
            if node.right != Val::Auto { node.right = Val::Auto; }
            if node.bottom != bottom { node.bottom = bottom; }
            let height = px(dock_height(viewport));
            let gap = px(if compact { 4. } else { 6. });
            if node.height != height {
                node.height = height;
            }
            if node.row_gap != gap {
                node.row_gap = gap;
            }
        }
        if aux.is_some() {
            let rail = catalog.as_ref().is_some_and(|c| c.rail_placement().is_some());
            let width = px(if rail { RAIL_TOOL_WIDTH } else { 440. });
            if node.max_width != width {
                node.max_width = width;
            }
            let bottom = px(if compact { 108. } else { 136. });
            if node.bottom != bottom {
                node.bottom = bottom;
            }
        }
        if slot.is_some() {
            let basis = px(if compact { 96. } else { 88. });
            let padding = if compact {
                UiRect {
                    left: px(4),
                    right: px(4),
                    top: px(9),
                    bottom: px(4),
                }
            } else {
                UiRect {
                    left: px(5),
                    right: px(5),
                    top: px(8),
                    bottom: px(4),
                }
            };
            let gap = px(2.);
            if node.flex_basis != basis {
                node.flex_basis = basis;
            }
            if node.padding != padding {
                node.padding = padding;
            }
            if node.row_gap != gap {
                node.row_gap = gap;
            }
        }
        if thumb_box.is_some() {
            let (width, height) = if compact {
                (px(58.), px(30.))
            } else {
                (px(72.), px(38.))
            };
            if node.width != width {
                node.width = width;
            }
            if node.height != height {
                node.height = height;
            }
        }
        match part {
            Some(CatalogPart::Filters) => {
                if node.padding != UiRect::axes(px(6), px(2)) {
                    node.padding = UiRect::axes(px(6), px(2));
                }
                let gap = px(if compact { 4. } else { 10. });
                if node.column_gap != gap {
                    node.column_gap = gap;
                }
            }
            Some(CatalogPart::QueuePreview) => {
                let display = Display::Flex;
                if node.display != display { node.display = display; }
            }
            Some(CatalogPart::Row) => {
                let height = px(if compact { 82. } else { 96. });
                if node.height != height {
                    node.height = height;
                }
            }
            None => {}
        }
        if arrow.is_some() {
            let height = px(if compact { 80. } else { 84. });
            if node.height != height {
                node.height = height;
            }
        }
        if cost_row.is_some() {
            let gap = px(2);
            if node.column_gap != gap { node.column_gap = gap; }
        }
    }
}

fn sandbox_scope_shown(
    scope: u8,
    context: Context,
    sim: &BlastRange,
    planning: bool,
    placing: bool,
) -> bool {
    match scope {
        0 => context == Context::Sandbox,
        4 => context == Context::Sandbox && placing,
        1 => matches!(
            context,
            Context::Factory(id)
                if matches!(
                    sim.units[id].kind,
                    RangeUnitKind::KilFactoryT1
                        | RangeUnitKind::KilFactoryT2
                        | RangeUnitKind::KilFactoryT3
                )
        ),
        2 => matches!(
            context,
            Context::Engineer(id) | Context::Factory(id)
                if sim.units[id].kind == RangeUnitKind::GrebenStorage
        ),
        3 => {
            (matches!(context, Context::Engineer(_)) && (planning || placing))
                || (context == Context::Sandbox && placing)
        }
        _ => false,
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn refresh(
    (mut commands, mut c, _spatial, mut ui_icons, time, scale): (
        Commands,
        ResMut<Catalog>,
        Option<Res<spatial_ui::State>>,
        Option<ResMut<UiIcons>>,
        Option<Res<Time>>,
        Option<Res<UiScale>>,
    ),
    (scene, publication, rail_planner): (
        Res<Scene>,
        Option<Res<super::ui_snapshot::UiSnapshot>>,
        Option<Res<super::rail::RailPlanner>>,
    ),
    panel: Res<panel::Panel>,
    edit: Res<Workshop>,
    lab: Res<laboratory::Laboratory>,
    pilot: Res<pilot::Pilot>,
    menu: Res<frontend::Menu>,
    templates: Option<Res<Templates>>,
    mut images: ResMut<Assets<Image>>,
    (windows, mut legacy): (
        Query<&Window>,
        Query<
            (
                &mut Node,
                Option<&panel::hud::CommandDeck>,
                Option<&panel::hud::RosterStrip>,
                Option<&panel::minimap::MiniRoot>,
                Option<&panel::hud::BriefingCard>,
            ),
            (
                Or<(
                    With<panel::hud::CommandDeck>,
                    With<panel::hud::RosterStrip>,
                    With<panel::minimap::MiniRoot>,
                    With<panel::hud::BriefingCard>,
                )>,
                Without<Root>,
                Without<Slot>,
                Without<Action>,
                Without<SandboxControl>,
                Without<SlotSubNode>,
                Without<QueueWidget>,
            ),
        >,
    ),
    mut root: Query<
        &mut Node,
        (
            With<Root>,
            Without<Slot>,
            Without<Action>,
            Without<SandboxControl>,
            Without<SlotSubNode>,
            Without<QueueWidget>,
        ),
    >,
    mut cards: Query<
        (
            &Slot,
            &mut Node,
            &mut BackgroundColor,
            &mut BorderColor,
            &Interaction,
        ),
        (
            Without<Root>,
            Without<SandboxControl>,
            Without<SlotSubNode>,
            Without<QueueWidget>,
            Without<panel::hud::CommandDeck>,
            Without<panel::hud::RosterStrip>,
            Without<panel::minimap::MiniRoot>,
            Without<panel::hud::BriefingCard>,
        ),
    >,
    (mut controls, mut sides, mut slot_sub_nodes): (
        Query<
            (
                &mut Action,
                Option<&TierTab>,
                Option<&CategoryTab>,
                Option<&PageArrow>,
                (Entity, Has<bevy::ui::InteractionDisabled>),
                Option<&SandboxControl>,
                Has<CatalogCancelButton>,
                &Interaction,
                &mut Node,
                &mut BackgroundColor,
                Option<&mut BorderColor>,
                Option<&mut ui_motion::Target>,
            ),
            (
                Without<Root>,
                Without<Slot>,
                Without<SlotSubNode>,
                Without<QueueWidget>,
                Without<panel::hud::CommandDeck>,
                Without<panel::hud::RosterStrip>,
                Without<panel::minimap::MiniRoot>,
                Without<panel::hud::BriefingCard>,
            ),
        >,
        Query<
            (&SandboxControl, &mut Node),
            (
                Without<Root>,
                Without<Slot>,
                Without<Action>,
                Without<SlotSubNode>,
                Without<QueueWidget>,
                Without<panel::hud::CommandDeck>,
                Without<panel::hud::RosterStrip>,
                Without<panel::minimap::MiniRoot>,
                Without<panel::hud::BriefingCard>,
            ),
        >,
        Query<
            (
                &mut Node,
                Option<&Picture>,
                Option<&SlotPlaceholder>,
                Option<&SlotCostPart>,
                Option<&SlotProgress>,
                Option<&TierTabLock>,
                Has<EmptyRecipes>,
                Option<&mut BackgroundColor>,
            ),
            (
                With<SlotSubNode>,
                Without<Root>,
                Without<Slot>,
                Without<Action>,
                Without<SandboxControl>,
                Without<QueueWidget>,
                Without<panel::hud::CommandDeck>,
                Without<panel::hud::RosterStrip>,
                Without<panel::minimap::MiniRoot>,
                Without<panel::hud::BriefingCard>,
            ),
        >,
    ),
    (mut text, mut pictures, mut static_icons): (
        Query<
            (
                &mut Text,
                Option<&mut TextColor>,
                Option<&Caption>,
                Option<&SlotCostPart>,
                Option<&TierTabText>,
                Option<&CategoryTabText>,
            ),
            (
                Or<(
                    With<Caption>,
                    With<SlotCostPart>,
                    With<TierTabText>,
                    With<CategoryTabText>,
                )>,
                Without<QueueText>,
            ),
        >,
        Query<(&Picture, &mut ImageNode), (Without<QueueImage>, Without<StaticIcon>)>,
        Query<(&StaticIcon, &mut ImageNode), (Without<Picture>, Without<QueueImage>)>,
    ),
    (mut queue_nodes, mut queue_text, mut queue_images): (
        Query<
            (
                &mut Node,
                Option<&QueueRow>,
                Option<&QueueCard>,
                Option<&QueuePip>,
                Option<&Interaction>,
                Option<&mut BackgroundColor>,
                Option<&mut BorderColor>,
            ),
            (
                With<QueueWidget>,
                Without<Root>,
                Without<Slot>,
                Without<Action>,
                Without<SandboxControl>,
                Without<SlotSubNode>,
            ),
        >,
        Query<
            (&QueueText, &mut Text),
            (
                Without<Caption>,
                Without<SlotCostPart>,
                Without<TierTabText>,
                Without<CategoryTabText>,
            ),
        >,
        Query<(&QueueImage, &mut ImageNode), (Without<Picture>, Without<StaticIcon>)>,
    ),
) {
    if let Some(ref mut icons) = ui_icons {
        if !icons.loaded {
            icons.ensure(&mut images);
        }
        for (which, mut img) in &mut static_icons {
            let h = icons.handle(*which);
            if img.image != h {
                img.image = h;
            }
        }
    }

    let context = if lab.active() || pilot.active() || menu.shown() {
        Context::Hidden
    } else {
        view_context(&c, &scene.sim, &panel, &edit)
    };
    let legacy_queue_ui =
        !queue_nodes.is_empty() || !queue_text.is_empty() || !queue_images.is_empty();
    let mut plans = Vec::new();
    if let Context::Engineer(actor) = context {
        plans = scene
            .sim
            .order_queue(actor)
            .into_iter()
            .filter_map(|p| match p.order {
                sim_core::blast::battle::Order::Build(site) => scene
                    .sim
                    .construction_site_state(site)
                    .filter(|s| !s.cancelled && !s.destroyed && !s.complete),
                _ => None,
            })
            .collect();
    }
    let planning = !plans.is_empty();
    let producer = if planning {
        None
    } else {
        queue_actor(context, &scene.sim)
    };
    c.legacy_requested = edit.layout.is_some() && !lab.active() && !pilot.active() && !menu.shown();
    // Keep publishing the roster icons, even while the colony owns the dock.
    // A real engineer or producer takes the normal recipe path immediately.
    c.colony_hud = context == Context::Hidden
        && panel::colony::dock::owned(scene.sim.layout.as_ref(), &panel, &edit);
    let hide_roster = context != Context::Hidden || (c.colony_hud && edit.controlled.is_none());
    c.aux_visible = context == Context::Sandbox
        || sandbox_scope_shown(2, context, &scene.sim, planning, c.pending.is_some())
        || sandbox_scope_shown(3, context, &scene.sim, planning, c.pending.is_some());
    // responsive owns viewport-dependent dimensions; refresh must not reset them.
    let _ = &mut root;
    // No selection-dependent movement: the bottom dock and minimap own fixed anchors.
    for (mut node, deck, strip, _map, _briefing) in &mut legacy {
        if (deck.is_some() || (strip.is_some() && hide_roster))
            && node.display != Display::None
        {
            node.display = Display::None;
        }
    }
    if context == Context::Hidden || context != c.context {
        for (_, mut node, _, _, _) in &mut cards {
            if node.display != Display::None {
                node.display = Display::None;
            }
        }
        if c.legacy_requested {
            if let Some(templates) = templates.as_deref() {
                let mut roster_kinds: Vec<RangeUnitKind> = Vec::new();
                for (id, u) in scene.sim.units.iter().enumerate() {
                    if u.status.alive && scene.sim.allied(id) && !roster_kinds.contains(&u.kind) {
                        roster_kinds.push(u.kind);
                    }
                }
                if roster_kinds.iter().all(|k| c.icons.contains_key(&k.index())) {
                    c.image_ready_frames = c.image_ready_frames.saturating_add(1);
                } else {
                    c.image_ready_frames = 0;
                    let missing_roster: Vec<RangeUnitKind> = roster_kinds
                        .into_iter()
                        .filter(|k| !c.icons.contains_key(&k.index()))
                        .take(4)
                        .collect();
                    for kind in missing_roster {
                        let element = Element {
                            id: format!("build-{kind:?}"),
                            name: name(kind).into(),
                            category: Category::Unit,
                            blocks: vec![],
                            units: vec![modding::range::RangeUnitDef {
                                kind,
                                allied: true,
                                at: [0; 3],
                                weapon: None,
                            }],
                            unit_yaws: vec![],
                            shields: vec![],
                        };
                        let thumbnail =
                            laboratory::visuals::transparent_thumbnail(&element, templates);
                        let (dock_img, profile_img) = spatial_ui::render_unit_icons(kind, templates)
                            .unwrap_or_else(|| {
                                let fallback = spatial_ui::hologram_thumbnail(thumbnail.clone());
                                (fallback.clone(), fallback)
                            });
                        c.pixel_icons
                            .insert(kind.index(), images.add(dock_img.clone()));
                        c.optical_icons.insert(kind.index(), images.add(dock_img));
                        c.profile_icons
                            .insert(kind.index(), images.add(profile_img));
                        c.icons.insert(
                            kind.index(),
                            images.add(laboratory::visuals::thumbnail_canvas(thumbnail)),
                        );
                    }
                }
            }
        }
        return;
    }

    let dt = time.as_ref().map_or(0.0, |t| t.delta_secs().min(0.1));
    if let Some((_, ref mut rem)) = c.slot_pulse {
        *rem = (*rem - dt).max(0.0);
        if *rem <= 0.0 {
            c.slot_pulse = None;
        }
    }
    if let Context::Factory(actor) = context {
        let cur_exit = scene.sim.production_exit(actor).map(|(uid, _)| uid);
        match c.last_factory_exit {
            Some((gen, prev_actor, prev_uid))
                if gen == scene.generation && prev_actor == actor =>
            {
                if let Some(uid) = cur_exit.filter(|&u| u != prev_uid) {
                    if let Some(u) = scene.sim.units.get(uid) {
                        c.slot_pulse = Some((u.kind, COMPLETE_PULSE_SECS));
                    }
                    c.last_factory_exit = Some((scene.generation, actor, uid));
                }
            }
            _ => {
                c.last_factory_exit =
                    Some((scene.generation, actor, cur_exit.unwrap_or(usize::MAX)));
            }
        }
    }

    c.per_page = windows.single().map_or(5, |w| {
        let s = scale
            .as_ref()
            .map_or_else(|| panel::hud::scale(w.size()), |u| u.0.max(0.01));
        catalogue_page_size(w.size() / s)
    });
    let list = choices(&c, &scene.sim);
    let pages = list.len().div_ceil(c.per_page.max(1)).max(1);
    c.pages = pages;
    c.page = c.page.min(pages - 1);
    let page: Vec<_> = list
        .into_iter()
        .skip(c.page * c.per_page)
        .take(c.per_page)
        .collect();

    let active_queue: Vec<RangeUnitKind> = if planning {
        plans.iter().map(|s| s.kind).collect()
    } else if let Some(actor) = producer {
        scene.sim.production_queue(actor).unwrap_or_default()
    } else {
        Vec::new()
    };
    let depot = producer.is_some_and(|id| {
        scene.sim.units.get(id).is_some_and(|u| u.kind == RangeUnitKind::RailDepot)
    });
    let production = producer.and_then(|actor| scene.sim.production_progress(actor));
    let progress = if planning {
        (plans[0].delivered.saturating_mul(100) / plans[0].required.max(1)).min(100)
    } else if let Some(values) = production {
        production_hud::progress_percent(depot, values)
    } else {
        0
    };

    let queue_slice_storage;
    let (queue_start, queue_pages, queue_page): (usize, usize, &[RangeUnitKind]) =
        if legacy_queue_ui {
            let queue_per_page = windows
                .single()
                .map_or(8, |w| ((w.width() - 250.0).max(54.0) / 59.0) as usize)
                .clamp(1, QUEUE_SLOTS);
            let qp = active_queue.len().div_ceil(queue_per_page).max(1);
            c.queue_page = c.queue_page.min(qp - 1);
            let qs = c.queue_page * queue_per_page;
            queue_slice_storage = &active_queue
                [qs.min(active_queue.len())..(qs + queue_per_page).min(active_queue.len())];
            (qs, qp, queue_slice_storage)
        } else {
            (0, 1, &[])
        };

    for (mut node, row, card, pip, interaction, mut background, border) in &mut queue_nodes {
        if row.is_some() && node.display != Display::None {
            node.display = Display::None;
        }
        if let Some(QueueCard(slot)) = card {
            let next_display = if *slot < queue_page.len() {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != next_display {
                node.display = next_display;
            }
            let hovered = interaction.is_some_and(|i| *i != Interaction::None);
            let next_border = BorderColor::all(theme::CYAN.with_alpha(if hovered { 0.36 } else { 0.08 }));
            if let Some(bg) = background.as_mut() {
                let next = theme::CYAN.with_alpha(if hovered { 0.16 } else { 0.035 });
                if bg.0 != next { bg.0 = next; }
            }
            if let Some(mut b) = border {
                if *b != next_border {
                    *b = next_border;
                }
            }
        }
        if let (Some(QueuePip(slot, segment)), Some(mut bg)) = (pip, background) {
            let next_display = if *slot == usize::MAX || queue_start + *slot == 0 {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != next_display {
                node.display = next_display;
            }
            let segments = if *slot == usize::MAX { QUEUE_RING_SEGMENTS as u64 } else { 10 };
            let next_bg = if (*segment as u64 + 1) * 100 <= progress * segments {
                theme::CYAN.with_alpha(0.95)
            } else {
                theme::CYAN.with_alpha(0.14)
            };
            if bg.0 != next_bg {
                bg.0 = next_bg;
            }
        }
    }
    for (QueueText(slot), mut text) in &mut queue_text {
        let next = match slot {
            None if active_queue.is_empty() => "ОЧЕРЕДЬ · пусто".into(),
            None => format!(
                "{} · {} / {}",
                if planning { "ПЛАН СТРОЙКИ" } else { "ОЧЕРЕДЬ" },
                c.queue_page + 1,
                queue_pages
            ),
            Some(slot) if *slot < queue_page.len() => format!("{}", queue_start + slot + 1),
            _ => String::new(),
        };
        if text.0 != next {
            text.0 = next;
        }
    }

    let selected_kind = edit
        .controlled
        .and_then(|id| scene.sim.units.get(id))
        .map(|u| u.kind);
    if page
        .iter()
        .chain(queue_page.iter())
        .chain(selected_kind.as_ref())
        .all(|k| c.icons.contains_key(&k.index()))
    {
        c.image_ready_frames = c.image_ready_frames.saturating_add(1);
    } else {
        c.image_ready_frames = 0;
    }
    // Share the laboratory's actual template thumbnail renderer. Up to four
    // new images per frame, cached by kind; no extra world or offscreen simulation.
    let missing: Vec<RangeUnitKind> = page
        .iter()
        .chain(queue_page.iter())
        .chain(selected_kind.as_ref())
        .copied()
        .filter(|k| !c.icons.contains_key(&k.index()))
        .fold(Vec::new(), |mut acc, k| {
            if acc.len() < 4 && !acc.contains(&k) {
                acc.push(k);
            }
            acc
        });
    for kind in missing {
        let element = Element {
            id: format!("build-{kind:?}"),
            name: name(kind).into(),
            category: Category::Unit,
            blocks: vec![],
            units: vec![modding::range::RangeUnitDef {
                kind,
                allied: true,
                at: [0; 3],
                weapon: None,
            }],
            unit_yaws: vec![],
            shields: vec![],
        };
        let Some(templates) = templates.as_deref() else {
            break;
        };
        let thumbnail = laboratory::visuals::transparent_thumbnail(&element, templates);
        let (dock_img, profile_img) =
            spatial_ui::render_unit_icons(kind, templates).unwrap_or_else(|| {
                let fallback = spatial_ui::hologram_thumbnail(thumbnail.clone());
                (fallback.clone(), fallback)
            });
        let pixel = images.add(dock_img.clone());
        c.pixel_icons.insert(kind.index(), pixel);
        let optical = images.add(dock_img);
        c.optical_icons.insert(kind.index(), optical);
        c.profile_icons
            .insert(kind.index(), images.add(profile_img));
        let icon = images.add(laboratory::visuals::thumbnail_canvas(thumbnail));
        c.icons.insert(kind.index(), icon);
    }

    if matches!(context, Context::Engineer(_)) {
        for &kind in &page {
            c.costs
                .entry(kind.index())
                .or_insert_with(|| scene.sim.construction_cost(kind).unwrap_or(0));
        }
    }

    let available_mass = available_mass_for(context, &scene.sim, publication.as_deref());
    let slot_quotes: Vec<LiveQuote> = page
        .iter()
        .map(|&k| live_quote(&c, &scene.sim, available_mass, k, rail_planner.as_deref()))
        .collect();
    let slot_counts: Vec<usize> = page
        .iter()
        .map(|&k| active_queue.iter().filter(|&&q| q == k).count())
        .collect();

    let mut slot_hot = [false; SLOTS];
    for (Slot(slot), mut node, mut background, mut border, interaction) in &mut cards {
        let shown = *slot < page.len();
        let next_display = if shown { Display::Flex } else { Display::None };
        if node.display != next_display {
            node.display = next_display;
        }
        if !shown {
            continue;
        }
        let kind = page[*slot];
        let q = &slot_quotes[*slot];
        let locked = q.locked_tier.is_some();
        let active = Some(kind) == c.pending;
        let producing = matches!(context, Context::Factory(_)) && active_queue.first() == Some(&kind);
        slot_hot[*slot] = active || producing || *interaction != Interaction::None;

        let next_bg = if !active && *interaction == Interaction::None {
            if producing { Color::srgba(0.08, 0.27, 0.33, 0.32) } else if locked {
                SLOT_LOCKED_BG
            } else {
                SLOT_IDLE_BG
            }
        } else {
            theme::button_background(*interaction, active)
        };
        if background.0 != next_bg {
            background.0 = next_bg;
        }

        let pulse_alpha = c.slot_pulse.and_then(|(pk, rem)| {
            (pk == kind).then_some((rem / COMPLETE_PULSE_SECS).clamp(0.0, 1.0))
        });
        let next_border = BorderColor::all(if let Some(pa) = pulse_alpha {
            theme::AMBER.with_alpha(0.35 + 0.65 * pa)
        } else if active || producing {
            theme::CYAN
        } else if *interaction != Interaction::None {
            theme::CYAN.with_alpha(0.45)
        } else {
            Color::NONE
        });
        if *border != next_border {
            *border = next_border;
        }
    }

    let tier_avail: [bool; 5] = [
        true,
        tier_available_in_context(context, &scene.sim, 1),
        tier_available_in_context(context, &scene.sim, 2),
        tier_available_in_context(context, &scene.sim, 3),
        tier_available_in_context(context, &scene.sim, 4),
    ];

    for (
        mut action,
        tier_tab,
        cat_tab,
        page_arrow,
        (entity, disabled),
        sandbox_ctrl,
        is_cancel_btn,
        interaction,
        mut node,
        mut background,
        border,
        motion_target,
    ) in &mut controls
    {
        if let Some(&TierTab(t)) = tier_tab {
            let active = c.tier == t;
            let want_action = if active {
                Action::Tier(0)
            } else {
                Action::Tier(t)
            };
            if *action != want_action {
                *action = want_action;
            }
            if let Some(mut tgt) = motion_target {
                if tgt.active != Some(active) {
                    tgt.active = Some(active);
                }
            }
            let next_bg = match *interaction {
                Interaction::Pressed => theme::PRESSED.with_alpha(0.32),
                Interaction::Hovered => theme::PIXEL.hover.with_alpha(0.22),
                Interaction::None => Color::NONE,
            };
            if background.0 != next_bg {
                background.0 = next_bg;
            }
            let next_border = BorderColor::all(if active {
                theme::LAVENDER
            } else if *interaction != Interaction::None {
                theme::LAVENDER.with_alpha(0.42)
            } else {
                Color::NONE
            });
            if let Some(mut b) = border {
                if *b != next_border {
                    *b = next_border;
                }
            }
            continue;
        }

        if let Some(&CategoryTab(cat)) = cat_tab {
            let visible = !(cat == RAIL_CATEGORY && scene.sim.expedition().is_some()) && match c.context {
                Context::Factory(_) if depot => matches!(cat, 0 | RAIL_CATEGORY),
                Context::Factory(_) => cat != RAIL_CATEGORY,
                Context::Engineer(_) => matches!(cat, 0 | 2 | RAIL_CATEGORY),
                Context::Sandbox => true,
                Context::Hidden => false,
            };
            let display = if visible { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
            let active = c.category == cat;
            if let Some(mut tgt) = motion_target {
                if tgt.active != Some(active) {
                    tgt.active = Some(active);
                }
            }
            let next_bg = match *interaction {
                Interaction::Pressed => theme::PRESSED.with_alpha(0.32),
                Interaction::Hovered => theme::PIXEL.hover.with_alpha(0.20),
                Interaction::None => Color::NONE,
            };
            if background.0 != next_bg {
                background.0 = next_bg;
            }
            let next_border = BorderColor::all(if active {
                theme::CYAN
            } else if *interaction != Interaction::None {
                theme::CYAN.with_alpha(0.42)
            } else {
                Color::NONE
            });
            if let Some(mut b) = border {
                if *b != next_border {
                    *b = next_border;
                }
            }
            continue;
        }

        if *action == Action::ResetFilters {
            let show = page.is_empty() && c.filtered();
            let display = if show { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
        }
        if let Some(&PageArrow(delta)) = page_arrow {
            let at_end = c.target_page(delta) == c.page;
            if at_end != disabled {
                if at_end { commands.entity(entity).insert(bevy::ui::InteractionDisabled); }
                else { commands.entity(entity).remove::<bevy::ui::InteractionDisabled>(); }
            }
            let interaction = if at_end { Interaction::None } else { *interaction };
            let next_display = if pages > 1 {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != next_display {
                node.display = next_display;
            }
            let next_bg = if interaction != Interaction::None {
                theme::button_background(interaction, false)
            } else {
                Color::srgba(0.016, 0.032, 0.048, 0.48)
            };
            if background.0 != next_bg {
                background.0 = next_bg;
            }
            let next_border =
                BorderColor::all(theme::Style::Pixel.interactive_border(interaction, false));
            if let Some(mut b) = border {
                if *b != next_border {
                    *b = next_border;
                }
            }
            continue;
        }

        if is_cancel_btn {
            let width = px(if page.is_empty() { 110 } else { 28 });
            if node.width != width { node.width = width; }
            let gap = px(if page.is_empty() { 4 } else { 0 });
            if node.column_gap != gap { node.column_gap = gap; }
            let next_display = if matches!(context, Context::Factory(_)) && !active_queue.is_empty()
            {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != next_display {
                node.display = next_display;
            }
            let next_bg = if *interaction != Interaction::None {
                theme::button_background(*interaction, false)
            } else {
                SLOT_IDLE_BG
            };
            if background.0 != next_bg {
                background.0 = next_bg;
            }
            let next_border = BorderColor::all(if *interaction != Interaction::None {
                theme::DANGER.with_alpha(0.80)
            } else {
                theme::FRAME
            });
            if let Some(mut b) = border {
                if *b != next_border {
                    *b = next_border;
                }
            }
            continue;
        }

        if let Some(scope) = sandbox_ctrl {
            // Keep the two sides together and the placement actions below
            // them. Three small buttons would strand Cancel on its own.
            let minimum = if context == Context::Sandbox && c.rail_placement().is_some() {
                px(72.)
            } else {
                Val::Auto
            };
            if node.min_width != minimum {
                node.min_width = minimum;
            }
            let shown =
                sandbox_scope_shown(scope.0, context, &scene.sim, planning, c.pending.is_some());
            let next_display = if shown { Display::Flex } else { Display::None };
            if node.display != next_display {
                node.display = next_display;
            }
        }

        let active = match *action {
            Action::Side(s) => s == c.allied,
            Action::GrebenMode => c.production_mode,
            Action::Tier(t) => t > 0 && t == c.tier,
            Action::Category(t) => t > 0 && t == c.category,
            _ => false,
        };
        let next_bg = if !active && *interaction == Interaction::None {
            Color::NONE
        } else {
            theme::button_background(*interaction, active)
        };
        if background.0 != next_bg {
            background.0 = next_bg;
        }
        let next_border = BorderColor::all(if active {
            theme::CYAN
        } else if *interaction != Interaction::None {
            theme::CYAN.with_alpha(0.42)
        } else {
            Color::NONE
        });
        if let Some(mut b) = border {
            if *b != next_border {
                *b = next_border;
            }
        }
    }

    for (scope, mut node) in &mut sides {
        let shown =
            sandbox_scope_shown(scope.0, context, &scene.sim, planning, c.pending.is_some());
        let next_display = if shown { Display::Flex } else { Display::None };
        if node.display != next_display {
            node.display = next_display;
        }
    }

    for (mut node, pic, placeholder, cost_part, slot_prog, tier_lock, empty_recipes, bg) in &mut slot_sub_nodes {
        if empty_recipes {
            let display = if page.is_empty() { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
        } else if let Some(&Picture(slot)) = pic {
            let has_icon = page
                .get(slot)
                .and_then(|k| c.pixel_icons.get(&k.index()))
                .is_some_and(|h| *h != Handle::default());
            let want = if has_icon {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != want {
                node.display = want;
            }
        } else if let Some(&SlotPlaceholder(slot)) = placeholder {
            let shown = slot < page.len()
                && page
                    .get(slot)
                    .and_then(|k| c.pixel_icons.get(&k.index()))
                    .is_none_or(|h| *h == Handle::default());
            let want = if shown { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        } else if let Some(part) = cost_part {
            let shown = match *part {
                SlotCostPart::MassBox(slot) => slot_quotes
                    .get(slot)
                    .is_some_and(|q| q.locked_tier.is_none() && q.mass.is_some()),
                SlotCostPart::ZapBox(slot) => slot_quotes.get(slot).is_some_and(|q| {
                    q.locked_tier.is_none() && (q.work_energy.is_some() || q.generation_per_sec > 0)
                }),
                SlotCostPart::LockBox(slot) => slot_quotes
                    .get(slot)
                    .is_some_and(|q| q.locked_tier.is_some()),
                SlotCostPart::QueueCount(slot) => slot_counts.get(slot).is_some_and(|&n| n > 0),
                _ => true,
            };
            let want = if shown { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        } else if let Some(&SlotProgress(slot)) = slot_prog {
            if let Some(&kind) = page.get(slot) {
                let pulse = c.slot_pulse.and_then(|(pk, rem)| {
                    (pk == kind).then_some((rem / COMPLETE_PULSE_SECS).clamp(0.0, 1.0))
                });
                let is_head = active_queue.first() == Some(&kind) && progress > 0;
                if let Some(pa) = pulse {
                    if node.display != Display::Flex {
                        node.display = Display::Flex;
                    }
                    if node.width != percent(100.) {
                        node.width = percent(100.);
                    }
                    if let Some(mut bg) = bg {
                        let c_want = theme::AMBER.with_alpha(0.40 + 0.60 * pa);
                        if bg.0 != c_want {
                            bg.0 = c_want;
                        }
                    }
                } else if is_head {
                    let w = percent(progress as f32);
                    if node.display != Display::Flex {
                        node.display = Display::Flex;
                    }
                    if node.width != w {
                        node.width = w;
                    }
                    if let Some(mut bg) = bg {
                        if bg.0 != theme::AMBER {
                            bg.0 = theme::AMBER;
                        }
                    }
                } else if node.display != Display::None {
                    node.display = Display::None;
                }
            } else if node.display != Display::None {
                node.display = Display::None;
            }
        } else if let Some(&TierTabLock(t)) = tier_lock {
            let locked = !tier_avail[usize::from(t).min(4)];
            let want = if locked {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != want {
                node.display = want;
            }
        }
    }

    for (Picture(slot), mut image) in &mut pictures {
        let handle = page
            .get(*slot)
            .and_then(|k| c.pixel_icons.get(&k.index()))
            .cloned()
            .unwrap_or_default();
        let target_tint = if handle == Handle::default() {
            Color::NONE
        } else if let Some(q) = slot_quotes.get(*slot) {
            let hot = slot_hot.get(*slot).copied().unwrap_or(false);
            if q.locked_tier.is_some() {
                if hot {
                    Color::srgba(0.70, 0.76, 0.82, 0.55)
                } else {
                    ICON_LOCKED_TINT
                }
            } else if hot {
                Color::WHITE
            } else if q.mass_deficit.is_some() {
                ICON_DEFICIT_TINT
            } else {
                ICON_IDLE_TINT
            }
        } else {
            ICON_IDLE_TINT
        };
        if image.image != handle {
            image.image = handle;
            image.color = Color::NONE;
        } else if image.color != target_tint {
            image.color = target_tint;
        }
    }

    for (QueueImage(slot), mut image) in &mut queue_images {
        let handle = queue_page
            .get(*slot)
            .and_then(|k| c.optical_icons.get(&k.index()))
            .cloned()
            .unwrap_or_default();
        let settled = if handle == Handle::default() {
            Color::NONE
        } else if *slot == 0 {
            Color::WHITE
        } else {
            Color::srgba(0.73, 0.86, 0.88, 0.52)
        };
        if image.image != handle {
            optical_ui::preview_image(&mut image, handle);
        }
        if image.color != settled {
            image.color = settled;
        }
    }

    for (mut txt, mut txt_col, cap, cost_part, tier_txt, cat_txt) in &mut text {
        if let Some(&TierTabText(t)) = tier_txt {
            let active = c.tier == t;
            let avail = tier_avail[usize::from(t).min(4)];
            let c_want = if active {
                Color::WHITE
            } else if avail {
                theme::LAVENDER.with_alpha(0.86)
            } else {
                theme::MUTED.with_alpha(0.38)
            };
            if let Some(ref mut tc) = txt_col {
                if tc.0 != c_want {
                    tc.0 = c_want;
                }
            }
            continue;
        }
        if let Some(&CategoryTabText(cat)) = cat_txt {
            let active = c.category == cat;
            let c_want = if active { theme::TEXT } else { theme::MUTED };
            if let Some(ref mut tc) = txt_col {
                if tc.0 != c_want {
                    tc.0 = c_want;
                }
            }
            continue;
        }
        if let Some(part) = cost_part {
            match *part {
                SlotCostPart::MassText(slot) => {
                    let (want, c_want) = slot_quotes.get(slot).map_or_else(
                        || (String::new(), theme::TEXT.with_alpha(0.88)),
                        |q| {
                            let mut s = q.mass.map_or_else(String::new, economy_display::mass_cost);
                            if q.mass_deficit.is_some() { s.insert_str(0, "! "); }
                            let col = if q.mass_deficit.is_some() {
                                SHORTFALL_INK
                            } else {
                                theme::TEXT.with_alpha(0.88)
                            };
                            (s, col)
                        },
                    );
                    if txt.0 != want {
                        txt.0 = want;
                    }
                    if let Some(ref mut tc) = txt_col {
                        if tc.0 != c_want {
                            tc.0 = c_want;
                        }
                    }
                }
                SlotCostPart::EnergyText(slot) => {
                    let (want, c_want) = slot_quotes.get(slot).zip(page.get(slot)).map_or_else(
                        || (String::new(), theme::TEXT.with_alpha(0.82)),
                        |(q, &kind)| {
                            if q.generation_per_sec > 0
                                && matches!(
                                    kind,
                                    RangeUnitKind::PowerPlantT1
                                        | RangeUnitKind::PowerPlantT2
                                        | RangeUnitKind::PowerPlantT3
                                )
                            {
                                (
                                    format!("+{}", economy_display::energy(q.generation_per_sec)),
                                    theme::CYAN,
                                )
                            } else {
                                (
                                    q.work_energy
                                        .map_or_else(String::new, economy_display::energy_work),
                                    theme::TEXT.with_alpha(0.82),
                                )
                            }
                        },
                    );
                    if txt.0 != want {
                        txt.0 = want;
                    }
                    if let Some(ref mut tc) = txt_col {
                        if tc.0 != c_want {
                            tc.0 = c_want;
                        }
                    }
                }
                SlotCostPart::LockText(slot) => {
                    let want = slot_quotes
                        .get(slot)
                        .and_then(|q| q.locked_tier)
                        .map_or_else(String::new, |t| format!("Нужен T{t}"));
                    if txt.0 != want {
                        txt.0 = want;
                    }
                }
                SlotCostPart::QueueCount(slot) => {
                    let n = slot_counts.get(slot).copied().unwrap_or(0);
                    let want = if n > 0 {
                        format!("×{n}")
                    } else {
                        String::new()
                    };
                    if txt.0 != want {
                        txt.0 = want;
                    }
                }
                _ => {}
            }
            continue;
        }

        let Some(caption) = cap else {
            continue;
        };
        if let Caption::Item(slot) = *caption {
            let locked = slot_quotes
                .get(slot)
                .is_some_and(|q| q.locked_tier.is_some());
            let c_want = if locked {
                theme::MUTED.with_alpha(0.48)
            } else {
                theme::TEXT
            };
            if let Some(ref mut tc) = txt_col {
                if tc.0 != c_want {
                    tc.0 = c_want;
                }
            }
        } else if let Caption::Tier(slot) = *caption {
            let locked = slot_quotes
                .get(slot)
                .is_some_and(|q| q.locked_tier.is_some());
            let c_want = theme::LAVENDER.with_alpha(if locked { 0.42 } else { 0.82 });
            if let Some(ref mut tc) = txt_col {
                if tc.0 != c_want {
                    tc.0 = c_want;
                }
            }
        }

        let mut next = match *caption {
            Caption::Heading => match context {
                Context::Sandbox => format!(
                    "ПОЛИГОН · свободное размещение · страница {}/{}",
                    c.page + 1,
                    pages
                ),
                Context::Engineer(actor) => {
                    let sites = scene.sim.construction_sites();
                    let active = sites
                        .iter()
                        .filter(|s| !s.complete && !s.cancelled && !s.destroyed)
                        .count();
                    let title = match scene.sim.units[actor].kind {
                        RangeUnitKind::GrebenStorage => "ГРЕБЕНЬ · автоматическое строительство",
                        RangeUnitKind::SkobaDrone => "ВЫБРАННЫЕ ДРОНЫ · строительство",
                        _ => "КОМАНДИР · строительство",
                    };
                    format!(
                        "{title} · стройки: {active} · страница {}/{}",
                        c.page + 1,
                        pages
                    )
                }
                Context::Factory(actor) => {
                    let waiting = if progress >= 100 && !active_queue.is_empty() {
                        if scene.sim.factory_upgrading(actor) {
                            " · ожидает места для нового корпуса"
                        } else {
                            " · ожидает свободного выезда"
                        }
                    } else {
                        ""
                    };
                    format!(
                        "ПРОИЗВОДСТВО · {} T{} · заказов: {}{} · ПКМ по карте — точка сбора",
                        name(scene.sim.units[actor].kind),
                        tier(scene.sim.units[actor].kind),
                        active_queue.len(),
                        waiting
                    )
                }
                Context::Hidden => String::new(),
            },
            Caption::Rotation => rotation_label(c.pending).into(),
            Caption::CancelPlacement => if c.rail_placement().is_some() {
                "Отмена"
            } else {
                "Отмена плана"
            }.into(),
            Caption::Hotkey(slot) => recipe_shortcut(slot, &c, &panel).map_or_else(
                || {
                    if c.pending.is_none() && page.get(slot).is_some() {
                        "ЛКМ".into()
                    } else {
                        String::new()
                    }
                },
                |(_, key)| key.into(),
            ),
            Caption::PageGlyph(delta) => {
                if let Some(ref mut ink) = txt_col {
                    let color = if c.target_page(delta) == c.page { theme::MUTED } else { theme::CYAN };
                    if ink.0 != color { ink.0 = color; }
                }
                continue;
            }
            Caption::PageIndex => format!("{}/{}", c.page + 1, pages),
            Caption::EmptyReason => if c.filtered() {
                "По этим фильтрам рецептов нет"
            } else {
                "У объекта нет доступных рецептов"
            }.into(),
            Caption::CancelOrderHint => if page.is_empty() { "Отменить заказ" } else { "" }.into(),
            Caption::LineProgress => if production.is_some() { format!("{progress}%") } else { "—".into() },
            Caption::LineClock => production.map_or_else(String::new, |(ticks,build,paid,cost)| {
                if depot {
                    production_hud::depot_time(ticks, build, producer.and_then(|id| scene.sim.rail_depot_wait(id)))
                }
                else { production_hud::production_time(ticks,build,paid,cost) }
            }),
            Caption::Item(slot) => page.get(slot).map_or(String::new(), |k| unit_names::names(*k).short.to_owned()),
            Caption::Tier(slot) => page
                .get(slot)
                .map_or(String::new(), |k| format!("T{}", tier(*k))),
            Caption::Hint => {
                if c.pending.is_some() && c.hover.is_some_and(|(_, invalid)| invalid) {
                    c.hover_issue
                        .clone()
                        .unwrap_or_else(|| "Здесь разместить нельзя".into())
                } else if context == Context::Sandbox && c.pending.is_some_and(|k| k.rail_car()) {
                    "ЛКМ по полосе · Q/E — развернуть · ПКМ — отмена".into()
                } else if !scene.notice.is_empty() {
                    let mut chars = scene.notice.chars();
                    let mut message: String = chars
                        .by_ref()
                        .take(150)
                        .map(|ch| if ch == '\n' { ' ' } else { ch })
                        .collect();
                    if chars.next().is_some() {
                        message.push('…');
                    }
                    message
                } else if page.is_empty() {
                    "В этом тире и категории доступных объектов нет".into()
                } else if c.pending == Some(RangeUnitKind::GrebenStorage)
                    && matches!(context, Context::Engineer(_))
                {
                    let rules = scene.sim.economic_rules();
                    let count = if rules.queued_crews {
                        u64::from(rules.greben_crew_drones)
                    } else {
                        8
                    };
                    let crew = scene
                        .sim
                        .production_cost(RangeUnitKind::SkobaDrone)
                        .unwrap_or(0)
                        .saturating_mul(count)
                        .saturating_add(
                            scene
                                .sim
                                .production_cost(RangeUnitKind::Crawler)
                                .unwrap_or(0),
                        );
                    if rules.queued_crews {
                        format!(
                            "ЛКМ — разместить · Команда встанет в очередь: до {} массы, время и питание · Снабжение: {} м",
                            economy_display::mass(crew),
                            scene.sim.supply_radius() / 10
                        )
                    } else {
                        format!(
                            "ЛКМ — разместить · Комплектование по запасу: до {} массы · Снабжение: {} м",
                            economy_display::mass(crew),
                            scene.sim.supply_radius() / 10
                        )
                    }
                } else if c
                    .pending
                    .is_some_and(is_kil_factory)
                    && matches!(context, Context::Engineer(_))
                    && scene.sim.supply_radius() > 0
                {
                    c.hover.map_or_else(
                        || "Укажите место: покажем стоимость подключения к складу".into(),
                        |(at, _)| {
                            scene.sim.supply_quote_at(at, true).map_or_else(
                                || {
                                    format!(
                                        "Склада в радиусе {} м нет: завод можно построить, но снабжение недоступно",
                                        scene.sim.supply_radius() / 10
                                    )
                                },
                                |(_, distance, cost)| {
                                    format!(
                                        "ЛКМ — разместить · Труба к складу: {:.1} м · стоимость {} массы",
                                        distance as f32 / 10.0,
                                        economy_display::mass(cost)
                                    )
                                },
                            )
                        },
                    )
                } else if c.pending.is_some() {
                    "ЛКМ — разместить · Shift — очередь построек · ПКМ / Esc — закрыть размещение".into()
                } else if let Context::Factory(actor) = context {
                    if scene.sim.units[actor].kind == RangeUnitKind::RailDepot {
                        if rail_planner.as_ref().is_some_and(|p| p.separate_train) {
                            "ЛКМ по машине — собрать отдельный состав".into()
                        } else {
                            "ЛКМ — присоединить к стоящему составу · Alt+ЛКМ — новый".into()
                        }
                    } else if scene.sim.units[actor].kind == RangeUnitKind::RailFieldFactory {
                        if scene.sim.is_mounted_on_rail(actor) {
                            "Полевой цех на платформе: питается от бортовых вагонов, выпуск готовых машин на стоянке.".into()
                        } else {
                            "Полевой цех: производство со склада · [M] монтаж на широкую бронеплатформу.".into()
                        }
                    } else if scene.sim.units[actor].kind == RangeUnitKind::GrebenStorage {
                        "Сборка техники: нужны масса склада и местное питание. ПКМ по слоту отменяет заказ.".into()
                    } else if scene.sim.supply_radius() == 0 {
                        "ЛКМ — заказ · Shift — ×5 · Ctrl — ×10 · ПКМ — отмена с конца очереди.".into()
                    } else if let Some((_, distance, cost)) = scene.sim.factory_supply_quote(actor)
                    {
                        format!(
                            "{} · склад {:.1} м · труба: {} массы",
                            if scene.sim.factory_supply_connected(actor) {
                                "Снабжение подключено"
                            } else {
                                "Ожидает оплаты подключения"
                            },
                            distance as f32 / 10.0,
                            economy_display::mass(cost)
                        )
                    } else {
                        let reach = scene.sim.commander_supply_reach();
                        let fp = scene.sim.units[actor].motion.pos;
                        let cmd_feeding = scene.sim.units.iter().enumerate().any(|(cid, cu)| {
                            cu.status.alive
                                && scene.sim.allied(cid)
                                && cu.kind == RangeUnitKind::Commander
                                && {
                                    let cp = cu.motion.pos;
                                    let dx = i64::from(cp[0].to_int_trunc() - fp[0].to_int_trunc());
                                    let dz = i64::from(cp[2].to_int_trunc() - fp[2].to_int_trunc());
                                    dx * dx + dz * dz <= reach * reach
                                }
                        });
                        if cmd_feeding {
                            format!(
                                "Прямое снабжение от командира ({} м) · постройте «Базу» или «Гребень» для складской сети.",
                                reach / 10
                            )
                        } else {
                            format!(
                                "Нет склада в радиусе {} м и командира в {} м — завод не получает массу.",
                                scene.sim.supply_radius() / 10,
                                reach / 10
                            )
                        }
                    }
                } else if let Context::Engineer(actor) = context {
                    if scene.sim.units[actor].kind == RangeUnitKind::Commander {
                        let reach = scene.sim.commander_supply_reach() / 10;
                        format!(
                            "Shift: очередь · ПКМ по плану: продолжить · Снабжение командира: {reach} м"
                        )
                    } else {
                        "Shift + размещение / ПКМ: очередь · ПКМ строителем по плану: продолжить".into()
                    }
                } else {
                    "Выберите карточку: выделенные дроны строят сами; «Гребень» распределяет задания автоматически.".into()
                }
            }
        };
        if matches!(caption, Caption::Heading) && context != Context::Sandbox {
            if let Some((held, cap_val)) = scene.sim.side_store(true) {
                next.push_str(&format!(
                    " · склад: {}/{}",
                    economy_display::mass(held),
                    economy_display::mass(cap_val)
                ));
            }
            if let Context::Engineer(actor) = context {
                if scene.sim.units[actor].kind == RangeUnitKind::Commander {
                    if let Some((held, cap_val)) = scene.sim.tank_fill(actor) {
                        let income = scene.sim.economic_rules().commander_matter_per_second;
                        let actual = if held >= cap_val { 0 } else { income };
                        next.push_str(&format!(
                            " · командир: {}/{} (+{}/с)",
                            economy_display::mass(held),
                            economy_display::mass(cap_val),
                            economy_display::mass(actual)
                        ));
                    }
                }
            }
            let (generation, demand) = publication
                .as_ref()
                .map_or_else(|| scene.sim.construction_energy(true), |p| p.energy_total);
            next.push_str(&format!(
                " · все сети: +{} / −{} мощн.",
                economy_display::energy(generation),
                economy_display::energy(demand)
            ));
            if let Context::Engineer(actor) | Context::Factory(actor) = context {
                let local = publication.as_ref().map_or_else(
                    || {
                        scene
                            .sim
                            .construction_power_networks()
                            .get(actor)
                            .copied()
                            .flatten()
                    },
                    |p| p.energy_local.get(actor).copied().flatten(),
                );
                if let Some((generation, demand)) = local {
                    next.push_str(&format!(
                        " · рядом: +{} / −{}",
                        economy_display::energy(generation),
                        economy_display::energy(demand)
                    ));
                    if demand > generation {
                        next.push_str(" (дефицит)");
                    }
                } else {
                    next.push_str(" · нет подключения к энергии");
                }
            }
        }
        if txt.0 != next {
            txt.0 = next;
        }
    }
}

/// Read-only bridge for the world-anchored deck. Recipes and actions still use
/// the single catalogue, permission checks, thumbnails and simulation queues.
#[cfg(test)]
pub(super) struct SpatialRecipe {
    pub kind: RangeUnitKind,
    #[allow(dead_code)]
    pub image: Handle<Image>,
}
#[cfg(test)]
pub(super) struct SpatialCatalog {
    pub recipes: Vec<SpatialRecipe>,
    pub has_work: bool,
}
#[cfg(test)]
pub(super) fn spatial_catalog(
    c: &Catalog,
    sim: &BlastRange,
    generation: u64,
    selected: usize,
) -> Option<SpatialCatalog> {
    let actor = match c.context {
        Context::Engineer(id) | Context::Factory(id) => id,
        _ => return None,
    };
    if c.generation != generation || actor != selected {
        return None;
    }
    sim.units.get(actor)?;
    let list = choices(c, sim);
    let recipes: Vec<_> = list
        .into_iter()
        .skip(c.page * c.per_page.max(1))
        .take(4)
        .map(|kind| SpatialRecipe {
            kind,
            image: c
                .optical_icons
                .get(&kind.index())
                .or_else(|| c.icons.get(&kind.index()))
                .cloned()
                .unwrap_or_default(),
        })
        .collect();
    let engineer_work = matches!(c.context, Context::Engineer(_))
        && sim.order_queue(actor).into_iter().any(|p| match p.order {
            sim_core::blast::battle::Order::Build(site) => sim
                .construction_site_state(site)
                .is_some_and(|s| !s.complete && !s.cancelled && !s.destroyed),
            _ => false,
        });
    let has_work = engineer_work
        || queue_actor(c.context, sim)
            .and_then(|id| sim.production_queue(id))
            .is_some_and(|q| !q.is_empty());
    Some(SpatialCatalog { recipes, has_work })
}
