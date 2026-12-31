//! Placement and map-authoring tools. Edits replace a validated pristine
//! fixture; damage never leaks back into the authored layout.
#[path = "workbench/ghost.rs"]
pub mod ghost;
#[path = "workbench/studio.rs"]
pub mod studio;
use super::*;
use studio::StudioTool;
use bevy::camera::visibility::RenderLayers;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use modding::range::{RangeBlock, RangeShieldDef, RangeUnitDef};

/// Crawler tool buttons never turn another unit's ordinary RMB into mining.
/// Mixed groups retain the normal move/attack context; explicit Ctrl orders
/// still address every compatible miner in the selection.
fn selected_crawler_mode(sim: &BlastRange, ids: &[usize], mode: panel::CrawlerMode) -> panel::CrawlerMode {
    if !ids.is_empty() && ids.iter().all(|&id| sim.units[id].kind == RangeUnitKind::Crawler) {
        mode
    } else {
        panel::CrawlerMode::Move
    }
}

fn world_battle_blocks(level: i32) -> Result<Vec<RangeBlock>, String> {
    let blocks = modding::range_skirmish::WorldBattle::from_ron(include_str!(
        "../../../../../data/battle-world.ron"
    ))?
    .blocks;
    Ok(blocks
        .into_iter()
        .map(|mut b| {
            b.min[1] += level - sim_core::blast::FLOOR;
            b.max[1] += level - sim_core::blast::FLOOR;
            b
        })
        .collect())
}

fn remove_world_battle_blocks(layout: &mut RangeLayout, blocks: &[RangeBlock]) {
    layout.blocks.retain(|block| !blocks.contains(block));
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Tool {
    #[default]
    Select,
    Tank,
    Strider,
    Spider,
    LightningTank,
    EidolonTank,
    PryahaT4,
    KupelT4,
    Artillery,
    ArtilleryT2,
    ArtilleryTurretT2,
    ArtilleryTurretT3,
    NuclearSilo,
    TurretT1,
    TurretT2,
    Base,
    Concrete,
    Steel,
    Earth,
    Clear,
    Aim,
    Shield,
    Studio(StudioTool),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Selection {
    Unit(usize),
    Block(usize),
    Shield(usize),
}
/// Rounds caught by domes, kept for a few frames after their tick.
#[derive(Resource, Default)]
pub struct ShieldFlashes {
    seen: u32,
    live: Vec<ShieldFlash>,
}
struct ShieldFlash {
    at: Vec3,
    centre: Vec3,
    tick: u32,
    collapsed: bool,
}
#[derive(Component)]
pub struct EditorCamera;

/// Client-only RTS control groups (`Ctrl+1..9` to bind, `1..9` to recall,
/// double-tap within `0.35s` to focus camera on the group's centre of mass).
#[derive(Resource, Default, Clone, Debug, PartialEq, Eq)]
pub struct ControlGroups(pub [Vec<usize>; 9]);

impl ControlGroups {
    pub fn group_of(&self, unit_id: usize) -> Option<u8> {
        self.0
            .iter()
            .position(|members| members.contains(&unit_id))
            .map(|idx| idx as u8 + 1)
    }
}

pub fn setup(
    mut commands: Commands,
    edit: Res<Workshop>,
    mut config: ResMut<GizmoConfigStore>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.init_resource::<ControlGroups>();
    if edit.layout.is_none() {
        return;
    }
    ghost::setup(&mut commands, &mut meshes, &mut materials);
    // The gas composite follows the world pass and would cover ordinary
    // gizmos. Draw interaction handles with a second, transparent camera.
    let (style, _) = config.config_mut::<DefaultGizmoConfigGroup>();
    style.render_layers = RenderLayers::layer(1);
    style.line.width = 2.0;
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: 1,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            output_mode: bevy::camera::CameraOutputMode::Write {
                blend_state: Some(
                    bevy::render::render_resource::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                ),
                clear_color: ClearColorConfig::None,
            },
            is_active: true,
            ..default()
        },
        RenderLayers::layer(1),
        EditorCamera,
        Msaa::Off,
        Projection::Orthographic(OrthographicProjection::default_3d()),
        Transform::default(),
    ));
}
// Explicit disjoint filters let Bevy verify the mutable camera borrows.
#[allow(clippy::type_complexity)]
pub fn camera(
    edit: Res<Workshop>,
    main: Query<(&Transform, &Projection), (With<GasCamera>, Without<EditorCamera>)>,
    mut overlay: Query<
        (&mut Transform, &mut Projection, &mut Camera),
        (With<EditorCamera>, Without<GasCamera>),
    >,
) {
    let Ok((t, p)) = main.single() else { return };
    for (mut ot, mut op, mut c) in &mut overlay {
        *ot = *t;
        *op = p.clone();
        c.is_active = edit.layout.is_some();
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RmbDirective {
    Move,
    Dig,
    Reclaim,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct RmbPendingOrder {
    generation: u64,
    directive: RmbDirective,
    fallback_order: sim_core::blast::battle::Order,
    fallback_hit: [i32; 3],
    dig: bool,
    salvage: bool,
    queue: bool,
}

#[derive(Resource)]
pub struct Workshop {
    pub layout: Option<RangeLayout>,
    pub editing: bool,
    pub allied: bool,
    pub controlled: Option<usize>,
    pub selected_units: Vec<usize>,
    pub tool: Tool,
    pub studio: studio::State,
    studio_stroke: Option<[i32; 2]>,
    pub selected: Option<Selection>,
    pub pan: Vec2,
    pan_frame: Option<PanFrame>,
    pub(super) initial_commander_focus: Option<[i32; 3]>,
    pub zoom: f32,
    pub zone: usize,
    pub(super) colony_recall: u64,
    pub orbit: f32,
    pub pitch: f32,
    pub(super) rotate: bool,
    history: Vec<RangeLayout>,
    redo: Vec<RangeLayout>,
    range_before_battle: Option<RangeLayout>,
    hover: Option<[i32; 3]>,
    preview: Option<Preview>,
    pub(super) validator: sim_core::blast::placement::Validator,
    previous_cursor: Option<Vec2>,
    camera_drag: bool,
    pub drag_start: Option<Vec2>,
    pub drag_current: Option<Vec2>,
    pub rmb_drag_start: Option<(Vec2, [i32; 3])>,
    pub rmb_drag_current: Option<(Vec2, [i32; 3])>,
    rmb_drag_directive: Option<RmbDirective>,
    rmb_pending: Option<RmbPendingOrder>,
    pub pending: Option<(ExplosionConfig, RangeLayout)>,
}
#[derive(Clone, Copy)]
struct PanFrame {
    generation: u64,
    view: u8,
    base: Vec2,
    pan: Vec2,
}
impl Workshop {
    pub fn new(layout: Option<RangeLayout>, editing: bool) -> Self {
        let selected = if editing
            && layout
                .as_ref()
                .is_some_and(|l| l.zones.is_empty() && !l.units.is_empty())
        {
            Some(Selection::Unit(0))
        } else {
            None
        };
        let zone = layout
            .as_ref()
            .and_then(|r| r.zones.iter().position(|z| z.spawn == r.gun))
            .unwrap_or(0);
        let studio_active = layout.as_ref().is_some_and(|layout| layout.heightfield.is_some());
        Self {
            layout,
            editing,
            allied: true,
            controlled: None,
            selected_units: Vec::new(),
            zone,
            orbit: 0.0,
            pitch: 0.0,
            tool: Tool::Select,
            studio: studio::State { active: studio_active, ..default() },
            studio_stroke: None,
            selected,
            pan: Vec2::ZERO,
            pan_frame: None,
            initial_commander_focus: None,
            colony_recall: 0,
            zoom: 1.0,
            rotate: false,
            history: Vec::new(),
            redo: Vec::new(),
            range_before_battle: None,
            hover: None,
            preview: None,
            validator: default(),
            previous_cursor: None,
            camera_drag: false,
            drag_start: None,
            drag_current: None,
            rmb_drag_start: None,
            rmb_drag_current: None,
            rmb_drag_directive: None,
            rmb_pending: None,
            pending: None,
        }
    }
    pub fn clear_rmb_drag(&mut self) {
        self.rmb_drag_start = None;
        self.rmb_drag_current = None;
        self.rmb_drag_directive = None;
        self.rmb_pending = None;
    }
    pub fn battle_selected_ids(&self, sim: &BlastRange) -> Vec<usize> {
        let ids: Vec<_> = if self.selected_units.is_empty() {
            self.controlled.into_iter().collect()
        } else {
            self.selected_units.clone()
        };
        ids.into_iter()
            .filter(|&id| sim.units.get(id).is_some_and(|u| u.status.alive) && sim.allied(id))
            .collect()
    }
    pub fn select_battle_group(&mut self, sim: &BlastRange, ids: &[usize], additive: bool) {
        if additive && self.selected_units.is_empty() {
            if let Some(id) = self
                .controlled
                .filter(|&i| sim.units.get(i).is_some_and(|u| u.status.alive) && sim.allied(i))
            {
                self.selected_units.push(id);
            }
        }
        if !additive {
            self.selected_units.clear();
        }
        for &id in ids {
            if sim.units.get(id).is_some_and(|u| u.status.alive)
                && sim.allied(id)
                && !self.selected_units.contains(&id)
            {
                self.selected_units.push(id);
            }
        }
        self.selected_units.sort_unstable();
        self.controlled = self
            .controlled
            .filter(|id| self.selected_units.contains(id))
            .or_else(|| self.selected_units.first().copied());
        self.selected = self.controlled.map(Selection::Unit);
    }
    pub fn select_battle_unit(&mut self, sim: &BlastRange, id: usize, additive: bool) {
        if additive && self.selected_units.contains(&id) {
            self.selected_units.retain(|&i| i != id);
            self.controlled = self.selected_units.first().copied();
            self.selected = self.controlled.map(Selection::Unit);
        } else {
            self.select_battle_group(sim, &[id], additive);
            self.controlled = Some(id).filter(|&i| self.selected_units.contains(&i));
            self.selected = self.controlled.map(Selection::Unit);
        }
    }
    fn range_source(&self) -> Option<&RangeLayout> {
        let current = self.layout.as_ref()?;
        if current.battle { self.range_before_battle.as_ref() } else { Some(current) }
    }
    // Stock rosters assume a kilometre of flat terrain. Restore edits to
    // that range without carrying over the active battle's blocks or datum.
    fn kilometre_base(&self) -> Result<RangeLayout, String> {
        self.layout.as_ref().ok_or("No range layout")?;
        match self.range_source() {
            Some(base) if base.size[0] == 10_000 && base.size[2] == 10_000
                && base.heightfield.is_none() => Ok(base.clone()),
            _ => battle_maps::FIELDS[0].layout(),
        }
    }
    fn leave_studio(&mut self) {
        self.studio.active = false;
        self.studio_stroke = None;
        if matches!(self.tool, Tool::Studio(_)) {
            self.tool = Tool::Select;
        }
    }
    pub fn battle_preset(&mut self, config: ExplosionConfig) -> Result<(), String> {
        let mut tuning = modding::range_battle::Tuning::from_ron(include_str!(
            "../../../../../data/range-battle.ron"
        ))?;
        let mut layout = self.kilometre_base()?;
        let dy = layout.ground_level - sim_core::blast::FLOOR;
        for u in &mut tuning.units {
            u.at[1] += dy;
        }
        tuning.zone.spawn[1] += dy;
        tuning.zone.target[1] += dy;
        if let Some(s) = &mut tuning.zone.scenario {
            for p in &mut s.shots {
                p[1] += dy;
            }
        }
        let blocks = world_battle_blocks(layout.ground_level)?;
        remove_world_battle_blocks(&mut layout, &blocks);
        layout.battle = true;
        layout.idle_enemies = false;
        layout.units = tuning.units;
        layout.clear_unit_bodies();
        layout.unit_yaws.clear();
        layout.gun = tuning.zone.spawn;
        layout.target = tuning.zone.target;
        if let Some(c) = &mut layout.course {
            c.patrols.clear();
        }
        let zone = if let Some(i) = layout.zones.iter().position(|z| z.name == tuning.zone.name) {
            i
        } else {
            layout.zones.push(tuning.zone);
            layout.zones.len() - 1
        };
        self.commit_inner(layout, config, false)?;
        self.zone = zone;
        self.editing = true;
        self.selected = None;
        self.controlled = Some(0);
        self.selected_units = vec![0];
        self.pan = Vec2::ZERO;
        self.zoom = 0.85;
        self.orbit = 0.0;
        self.pitch = 0.0;
        Ok(())
    }
    #[cfg(test)]
    pub fn crawler_field(&mut self, _config: ExplosionConfig) -> Result<(), String> {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-crawler-field.ron"))?;
        layout.endless_battle = true;
        let config = ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron"))?;
        self.commit(layout, config)?;
        self.zone = 0;
        self.editing = false;
        self.selected = Some(Selection::Unit(0));
        self.controlled = Some(0);
        self.selected_units = vec![0];
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.orbit = 0.0;
        self.pitch = 0.0;
        Ok(())
    }
    pub fn skirmish(&mut self, id: u8, config: ExplosionConfig) -> Result<String, String> {
        let preset = modding::range_skirmish::stock(id as usize)?;
        let stock = RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron"))?;
        let stock_zone = modding::range_battle::Tuning::from_ron(include_str!(
            "../../../../../data/range-battle.ron"
        ))?
        .zone
        .name;
        let zone = stock
            .zones
            .iter()
            .position(|z| z.name == stock_zone)
            .ok_or("Нет боевого участка")?;
        // Apply the authored units and blocks at FLOOR, then translate the
        // whole scene once. Raising only the empty map buries the roster.
        let level = match self.range_source() {
            Some(layout) if layout.heightfield.is_none() => layout.ground_level,
            _ => battle_maps::FIELDS[0].layout()?.ground_level,
        };
        let layout = preset.apply_to(stock)?.with_ground_level(level)?;
        self.commit_inner(layout, config, false)?;
        self.zone = if preset.world_side.is_some() { 0 } else { zone };
        self.editing = true;
        self.selected = Some(Selection::Unit(0));
        self.controlled = Some(0);
        self.selected_units = vec![0];
        self.pan = if preset.mission.is_some() {
            let army: Vec<_> = preset
                .units
                .iter()
                .enumerate()
                .filter(|(_, u)| {
                    u.allied && preset.mission.as_ref().is_some_and(|m| m.focus == u.kind)
                })
                .collect();
            let centre = [0, 2].map(|axis| {
                (army.iter().map(|(_, u)| u.at[axis]).min().unwrap()
                    + army.iter().map(|(_, u)| u.at[axis]).max().unwrap()) as f32
                    * 0.5
            });
            let focused = army
                .iter()
                .min_by(|(a, u), (b, v)| {
                    let distance = |u: &RangeUnitDef| {
                        (u.at[0] as f32 - centre[0]).powi(2) + (u.at[2] as f32 - centre[1]).powi(2)
                    };
                    distance(u).total_cmp(&distance(v)).then(a.cmp(b))
                })
                .unwrap()
                .0;
            self.selected = Some(Selection::Unit(focused));
            self.controlled = Some(focused);
            self.selected_units = vec![focused];
            let focus = &preset.units[focused];
            Vec2::new(
                focus.at[0] as f32 - (preset.zone.min[0] + preset.zone.max[0]) as f32 * 0.5,
                focus.at[2] as f32 - (preset.zone.min[1] + preset.zone.max[1]) as f32 * 0.5,
            )
        } else {
            Vec2::ZERO
        };
        self.zoom = if preset.mission.is_some() {
            1.0
        } else if id == 3 {
            1.35
        } else {
            0.85
        };
        if id == 25 {
            let at = preset.units[0].at;
            self.selected = Some(Selection::Unit(0));
            self.controlled = Some(0);
            self.selected_units = vec![0];
            self.pan = Vec2::new(
                at[0] as f32 - (preset.zone.min[0] + preset.zone.max[0]) as f32 * 0.5,
                at[2] as f32 - (preset.zone.min[1] + preset.zone.max[1]) as f32 * 0.5,
            );
            self.zoom = 3.0;
        }
        self.orbit = 0.0;
        self.pitch = 0.0;
        Ok(preset.briefing)
    }
    pub fn battle_world(&mut self, config: ExplosionConfig) -> Result<String, String> {
        let mut preset = modding::range_skirmish::WorldBattle::from_ron(include_str!(
            "../../../../../data/battle-world.ron"
        ))?;
        let mut layout = self.kilometre_base()?;
        let dy = layout.ground_level - sim_core::blast::FLOOR;
        for u in &mut preset.units {
            u.at[1] += dy;
        }
        for b in &mut preset.blocks {
            b.min[1] += dy;
            b.max[1] += dy;
        }
        remove_world_battle_blocks(&mut layout, &preset.blocks);
        layout.battle = true;
        layout.idle_enemies = false;
        layout.units = preset.units;
        layout.clear_unit_bodies();
        layout.unit_yaws.clear();
        layout.blocks.extend(preset.blocks);
        let yard =
            RangeLayout::from_ron(include_str!("../../../../../data/battle-build-yard.ron"))?
                .with_ground_level(layout.ground_level)?;
        layout.size[1] = layout.size[1].max(yard.size[1]);
        layout.units.extend(yard.units);
        layout.blocks.extend(yard.blocks);
        let mut economy = modding::range_economy::RangeEconomy::stock();
        if let Some(bank) = &mut economy.bank {
            bank.base_store = bank
                .base_store
                .max(yard.ready.as_ref().map_or(0, |r| r.store));
        }
        layout.economy = Some(economy);
        layout.ready = yard.ready;
        if let Some(course) = &mut layout.course {
            course.patrols.clear();
        }
        let centre = [layout.size[0] as i32 / 2, layout.size[2] as i32 / 2];
        let focus = layout
            .units
            .iter()
            .filter(|u| u.allied && !u.kind.emplacement())
            .min_by_key(|u| (u.at[0] - centre[0]).abs() + (u.at[2] - centre[1]).abs())
            .map(|u| [u.at[0], u.at[2]]);
        let focus_zone = focus.and_then(|at| layout.zones.iter().position(|z| z.contains(at, 0)));
        let controlled = layout
            .units
            .iter()
            .position(|u| u.allied && !u.kind.emplacement());
        self.commit_inner(layout, config, false)?;
        self.editing = true;
        self.allied = true;
        self.controlled = controlled;
        self.selected = self.controlled.map(Selection::Unit);
        self.selected_units = self.controlled.into_iter().collect();
        if let Some(zone) = focus_zone {
            self.zone = zone;
        }
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.orbit = 0.0;
        self.pitch = 0.0;
        Ok(preset.briefing)
    }
    pub(super) fn trial(
        &mut self,
        trial: frontend::Trial,
        config: ExplosionConfig,
    ) -> Result<&'static str, String> {
        let (title, layout) = trial.layout()?;
        self.commit_inner(layout, config, false)?;
        self.leave_studio();
        self.editing = false;
        self.allied = true;
        self.controlled = None;
        self.selected = None;
        self.selected_units.clear();
        self.initial_commander_focus = None;
        if matches!(trial, frontend::Trial::Frontier(_, _)) {
            if self.layout.as_ref().is_some_and(colony_camera::available) {
                colony_camera::select(self, 0);
            }
            self.frontier_focus();
        } else if trial != frontend::Trial::Survey {
            colony_camera::select(self, 0);
        } else {
            self.zone = 0;
            self.pan = Vec2::ZERO;
            self.zoom = 1.0;
            self.orbit = 0.0;
            self.pitch = 0.0;
        }
        Ok(title)
    }
    pub(super) fn frontier_focus(&mut self) {
        let Some(map) = self.layout.as_ref() else { return };
        let Some(rules) = map.frontier else { return };
        let kind = rules.player.objective_unit();
        let Some(id) = map.units.iter().position(|u| u.allied && u.kind == kind) else { return };
        // A local colony begins with the colony controls. Selecting its
        // physical base here would open the machine roster at birth.
        self.controlled = (rules.player != modding::range_frontier::Faction::Mycelium).then_some(id);
        self.selected = self.controlled.map(Selection::Unit);
        self.selected_units.clear();
        self.selected_units.extend(self.controlled);
        if !colony_camera::available(map) { self.zone = 0; }
        self.allied = true;
        self.editing = false;
        self.pan = Vec2::ZERO;
        self.zoom = 1.;
        self.orbit = 0.;
        self.pitch = 0.;
        self.initial_commander_focus = if colony_camera::available(map) { None } else { Some(map.units[id].at) };
    }
    pub fn expedition(&mut self, config: ExplosionConfig) -> Result<(), String> {
        self.commit_inner(modding::range_expedition::layout()?, config, false)?;
        self.expedition_focus();
        Ok(())
    }
    /// Keep the authored survey's camera datum and centre on the actual carrier.
    pub fn expedition_focus(&mut self) {
        self.leave_studio();
        let Some(map) = &self.layout else { return };
        let Some(m) = &map.expedition else { return };
        let [x, _, z] = map.units[m.carrier].at;
        self.zone = map.zones.iter().position(|zone| zone.contains([x, z], 0)).unwrap_or(0);
        self.controlled = Some(m.carrier);
        self.selected = Some(Selection::Unit(m.carrier));
        self.selected_units = vec![m.carrier];
        self.editing = false;
        self.allied = true;
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.orbit = 0.0;
        self.pitch = 0.0;
    }
    /// Experimental standard start: one commander per side on the current map.
    pub fn commander_battle(&mut self, config: ExplosionConfig) -> Result<String, String> {
        self.commander_battle_with_setup(config, super::frontend::BattleSetup::default(), false)
    }
    pub fn commander_battle_with_setup(&mut self, config: ExplosionConfig, setup: super::frontend::BattleSetup, stock_map: bool) -> Result<String, String> {
        let field = stock_map.then(|| setup.field());
        let layout = match field {
            Some(map) => map.layout()?,
            None => self.layout.clone().ok_or("Нет карты полигона")?,
        };
        let layout = battle_maps::prepare_with_doctrines(
            layout,
            field,
            setup.second_start,
            [setup.player_stock, setup.enemy_stock],
            setup.spectator.then_some(setup.player_doctrine),
            setup.doctrine,
        )?;
        let focus = layout.units[0].at;
        // A newly selected battlefield owns its elevation datum. Translating
        // it to match the previous session can bury the bottom of quarries.
        self.commit_inner(layout, config, !stock_map)?;
        if stock_map {
            self.leave_studio();
        }
        self.initial_commander_focus = Some(focus);
        self.editing = false;
        self.allied = true;
        self.controlled = Some(0);
        self.selected = Some(Selection::Unit(0));
        self.selected_units = vec![0];
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.orbit = 0.0;
        self.pitch = 0.0;
        Ok("По одному командиру на сторону. Стройте заводы и добывайте массу; поражение командира завершает бой.".into())
    }
    /// Open any menu battlefield in free-placement sandbox mode with AI and
    /// auto-firing disabled and the full unit catalogue ready immediately.
    pub fn sandbox_map(&mut self, config: ExplosionConfig, setup: super::frontend::BattleSetup) -> Result<String, String> {
        let field = setup.field();
        let layout = battle_maps::prepare_sandbox(
            field.layout()?,
            Some(field),
            setup.second_start,
            [setup.player_stock, setup.enemy_stock],
        )?;
        let focus = layout.units[0].at;
        self.commit_inner(layout, config, false)?;
        self.leave_studio();
        self.initial_commander_focus = Some(focus);
        self.editing = false;
        self.allied = true;
        self.controlled = Some(0);
        self.selected = Some(Selection::Unit(0));
        self.selected_units = vec![0];
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.orbit = 0.0;
        self.pitch = 0.0;
        Ok("Песочница: выбирайте юниты и постройки внизу. ЛКМ — поставить, ПКМ — переместить, Space — пауза.".into())
    }
    /// Rebuild the current authored battle without changing its placements or
    /// adding a no-op entry to the editor undo stack.
    pub fn replay_battle(&mut self, config: ExplosionConfig) -> Result<(), String> {
        let layout = self.layout.clone().ok_or("Нет расстановки боя")?;
        if !layout.battle {
            return Err("Сначала выберите бой".into());
        }
        self.validator
            .validate(&layout)
            .map_err(|e| e.to_string())?;
        self.preview = None;
        self.clear_rmb_drag();
        self.pending = Some((config, layout.clone()));
        if layout.expedition.is_some() {
            self.expedition_focus();
            return Ok(());
        }
        self.editing = false;
        self.controlled = layout
            .units
            .iter()
            .position(|u| u.allied && !u.kind.emplacement());
        self.selected_units = self.controlled.into_iter().collect();
        self.selected = self.controlled.map(Selection::Unit);
        Ok(())
    }
    pub fn range_mode(&mut self, config: ExplosionConfig) -> Result<(), String> {
        self.layout.as_ref().ok_or("No range layout")?;
        // Never translate the saved range to the elevation of the active battle.
        let mut layout = match self.range_source() {
            Some(before) => before.clone(),
            None => battle_maps::FIELDS[0].layout()?,
        };
        layout.battle = false;
        layout.idle_enemies = false;
        let zone = layout
            .zones
            .iter()
            .position(|z| z.spawn == layout.gun)
            .unwrap_or(0);
        self.commit_inner(layout, config, false)?;
        self.range_before_battle = None;
        self.controlled = None;
        self.selected_units.clear();
        self.selected = None;
        self.editing = false;
        self.zone = zone;
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.orbit = 0.0;
        self.pitch = 0.0;
        Ok(())
    }
    pub fn side(&mut self, allied: bool, config: ExplosionConfig) -> Result<(), String> {
        self.allied = allied;
        self.preview = None;
        if let Some(mut layout) = self.layout.clone() {
            layout.battle = true;
            if let Some(Selection::Unit(i)) = self.selected {
                if let Some(u) = layout.units.get_mut(i) {
                    u.allied = allied;
                }
            }
            self.commit(layout, config)?;
        }
        Ok(())
    }
    pub fn sector(&self) -> Option<&modding::range::RangeZone> {
        self.layout.as_ref()?.zones.get(self.zone)
    }
    pub fn change_zone(&mut self, step: i32) {
        if !self.editing && self.layout.as_ref().is_some_and(colony_camera::available) {
            let index = (self.zone as i32 + step).rem_euclid(3) as usize;
            colony_camera::select(self, index);
            return;
        }
        let count = self.layout.as_ref().map_or(0, |r| r.zones.len());
        if count == 0 {
            return;
        }
        self.zone = (self.zone as i32 + step).rem_euclid(count as i32) as usize;
        self.selected = None;
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.orbit = 0.0;
        self.pitch = 0.0;
        self.hover = None;
        self.preview = None;
    }
    pub fn target_unit(&self, units: &[sim_core::blast::RangeUnit], attack: Option<usize>, patrol_number: usize) -> Option<usize> {
        let r = self.layout.as_ref()?;
        if let Some(i) = attack.filter(|&i| i < units.len()) {
            return Some(i);
        }
        let local = |i: usize| {
            units.get(i).is_some_and(|u| {
                self.sector()
                    .is_none_or(|z| z.contains([u.at[0], u.at[2]], 0))
            })
        };
        let patrols = r.course.as_ref().map_or(&[][..], |c| c.patrols.as_slice());
        if let Some(Selection::Unit(i)) = self.selected {
            if local(i) && (self.sector().is_some() || patrols.iter().any(|p| p.unit == i)) {
                return Some(i);
            }
        }
        patrols
            .get(patrol_number.saturating_sub(1))
            .filter(|p| local(p.unit))
            .or_else(|| patrols.iter().find(|p| local(p.unit)))
            .map(|p| p.unit)
            .or_else(|| {
                self.sector()
                    .and_then(|_| (0..units.len()).find(|&i| local(i)))
            })
    }
    pub fn pan_by(&mut self, delta: Vec2) {
        if self.layout.is_some() {
            // Framing constrains the final focus after view/zoom fitting.
            // A sector centre is not the origin of every camera view.
            self.pan += delta;
        }
    }
    /// Pan to an explicit world X/Z coordinate while preserving the player's
    /// current `zoom` (used by minimap LMB/drag and control-group double-tap).
    pub fn pan_to_world(
        &mut self,
        generation: u64,
        view: &mut u8,
        target: Vec2,
        fallback_gun: [i32; 3],
        size: [u32; 3],
    ) {
        if !matches!(*view, 1 | 6) {
            *view = 1;
        }
        let base = self
            .pan_frame
            .filter(|p| p.generation == generation && p.view == *view)
            .map(|p| p.base)
            .unwrap_or_else(|| {
                if *view == 6 {
                    Vec2::new(size[0] as f32 * 0.5, size[2] as f32 * 0.5)
                } else {
                    self.sector().map_or(
                        Vec2::new(fallback_gun[0] as f32, fallback_gun[2] as f32),
                        |z| {
                            Vec2::new(
                                (z.min[0] + z.max[0]) as f32 * 0.5,
                                (z.min[1] + z.max[1]) as f32 * 0.5,
                            )
                        },
                    )
                }
            });
        let clamped = target.clamp(Vec2::ZERO, Vec2::new(size[0] as f32, size[2] as f32));
        self.pan = clamped - base;
        if let Some(frame) = self
            .pan_frame
            .as_mut()
            .filter(|p| p.generation == generation && p.view == *view)
        {
            frame.pan = self.pan;
        }
    }
    /// Manual map browsing keeps the chosen world point when zoom/orbit
    /// changes the fitted base. Explicit new pan/sector/view inputs retain
    /// their own destinations; a new scene never inherits the old base.
    pub(super) fn frame_pan(
        &mut self,
        generation: u64,
        view: u8,
        base: Vec3,
        size: [u32; 3],
    ) -> Vec3 {
        let origin = Vec2::new(base.x, base.z);
        if matches!(view, 1 | 6) && self.pan != Vec2::ZERO {
            if let Some(was) = self
                .pan_frame
                .filter(|p| p.generation == generation && p.view == view && p.pan == self.pan)
            {
                self.pan += was.base - origin;
            }
        }
        let focus = map_pan(base, &mut self.pan, size);
        self.pan_frame = Some(PanFrame {
            generation,
            view,
            base: origin,
            pan: self.pan,
        });
        focus
    }
    /// Starting a new experiment is explicit: restore the world and use the
    /// selected sector's authored shooter and target. Browsing never mutates it.
    pub fn restart_here(&mut self, config: ExplosionConfig) -> Result<(), String> {
        let Some(zone) = self.sector() else {
            return Ok(());
        };
        let mut next = self.layout.clone().unwrap();
        next.gun = zone.spawn;
        next.target = zone.target;
        self.commit(next, config)?;
        self.selected = None;
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        Ok(())
    }
    pub fn new_studio(&mut self, bases: bool, config: ExplosionConfig) -> Result<(), String> {
        let next = if bases {
            modding::map_studio::bases(4096, 80)?
        } else {
            modding::map_studio::plain(4096, 80)?
        };
        self.commit_inner(next, config, false)?;
        self.studio.active = true;
        self.editing = true;
        self.tool = Tool::Studio(StudioTool::Brush(modding::map_studio::Brush::Raise));
        self.selected = None;
        self.selected_units.clear();
        self.controlled = None;
        self.zone = 0;
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.studio_stroke = None;
        Ok(())
    }
    fn apply_studio(
        &mut self,
        from: [i32; 2],
        to: [i32; 2],
        config: ExplosionConfig,
    ) -> Result<(), String> {
        let Tool::Studio(tool) = self.tool else {
            return Ok(());
        };
        let mut next = self.layout.clone().ok_or("No map layout")?;
        studio::apply_stroke(&mut next, tool, from, to, &self.studio)?;
        self.commit(next, config)
    }
    /// Atomic edit: validate the real body occupancy before touching history.
    pub(super) fn commit(
        &mut self,
        next: RangeLayout,
        config: ExplosionConfig,
    ) -> Result<(), String> {
        self.commit_inner(next, config, true)
    }
    fn commit_inner(
        &mut self,
        next: RangeLayout,
        config: ExplosionConfig,
        preserve_ground: bool,
    ) -> Result<(), String> {
        let level = if preserve_ground {
            self.layout.as_ref().map_or(next.ground_level, |layout| layout.ground_level)
        } else {
            next.ground_level
        };
        let next = next.with_ground_level(level)?;
        self.validator.validate(&next).map_err(|e| e.to_string())?;
        if next.battle && self.layout.as_ref().is_some_and(|old| !old.battle) {
            self.range_before_battle = self.layout.clone();
        }
        self.preview = None;
        self.clear_rmb_drag();
        self.initial_commander_focus = None;
        if let Some(old) = self.layout.replace(next) {
            if self.history.len() == 32 {
                self.history.remove(0);
            }
            self.history.push(old);
        }
        self.redo.clear();
        if self.layout.as_ref().is_none_or(|l| l.heightfield.is_none()) {
            self.leave_studio();
        }
        self.pending = Some((config, self.layout.as_ref().unwrap().clone()));
        Ok(())
    }
    fn undo(&mut self, config: ExplosionConfig, redo: bool) -> Result<(), String> {
        let stack = if redo {
            &mut self.redo
        } else {
            &mut self.history
        };
        let Some(next) = stack.last().cloned() else {
            return Ok(());
        };
        self.validator.validate(&next).map_err(|e| e.to_string())?;
        self.preview = None;
        stack.pop();
        if let Some(old) = self.layout.replace(next) {
            if redo {
                self.history.push(old);
            } else {
                self.redo.push(old);
            }
        }
        self.studio.active = self.layout.as_ref().is_some_and(|layout| layout.heightfield.is_some());
        self.studio_stroke = None;
        self.selected = None;
        self.pending = Some((config, self.layout.as_ref().unwrap().clone()));
        Ok(())
    }
    fn preview(&mut self, at: [i32; 3], radius: i32) {
        let key = PreviewKey {
            at,
            tool: self.tool,
            selected: self.selected,
            rotate: self.rotate,
            radius,
            allied: self.allied,
        };
        if self.preview.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        let Some(layout) = &self.layout else { return };
        let mut next = layout.clone();
        let selected = match self.tool {
            Tool::Select => {
                let Some(s) = self.selected else {
                    self.preview = None;
                    return;
                };
                relocate(&mut next, s, at);
                s
            }
            Tool::Studio(StudioTool::Unit(kind)) => {
                next.units.push(RangeUnitDef {
                    weapon: None,
                    allied: self.allied,
                    kind,
                    at,
                });
                Selection::Unit(next.units.len() - 1)
            }
            Tool::Studio(_) => {
                self.preview = None;
                return;
            }
            Tool::Tank
            | Tool::Strider
            | Tool::Spider
            | Tool::LightningTank
            | Tool::PryahaT4
            | Tool::KupelT4
            | Tool::EidolonTank
            | Tool::Artillery
            | Tool::ArtilleryT2
            | Tool::ArtilleryTurretT2
            | Tool::ArtilleryTurretT3
            | Tool::NuclearSilo
            | Tool::TurretT1
            | Tool::TurretT2
            | Tool::Base => {
                next.units.push(RangeUnitDef {
                    weapon: None,
                    allied: self.allied,
                    kind: if self.tool == Tool::Tank {
                        RangeUnitKind::Tank
                    } else if self.tool == Tool::Spider {
                        RangeUnitKind::Spider
                    } else if self.tool == Tool::LightningTank {
                        RangeUnitKind::LightningTank
                    } else if self.tool == Tool::PryahaT4 {
                        RangeUnitKind::PryahaT4
                    } else if self.tool == Tool::KupelT4 {
                        RangeUnitKind::KupelT4
                    } else if self.tool == Tool::EidolonTank {
                        RangeUnitKind::EidolonTank
                    } else if self.tool == Tool::NuclearSilo {
                        RangeUnitKind::NuclearSilo
                    } else if self.tool == Tool::ArtilleryTurretT3 {
                        RangeUnitKind::ArtilleryTurretT3
                    } else if self.tool == Tool::ArtilleryTurretT2 {
                        RangeUnitKind::ArtilleryTurretT2
                    } else if self.tool == Tool::ArtilleryT2 {
                        RangeUnitKind::ArtilleryT2
                    } else if self.tool == Tool::Artillery {
                        RangeUnitKind::Artillery
                    } else if self.tool == Tool::TurretT1 {
                        RangeUnitKind::TurretT1
                    } else if self.tool == Tool::TurretT2 {
                        RangeUnitKind::TurretT2
                    } else if self.tool == Tool::Base {
                        RangeUnitKind::Base
                    } else {
                        RangeUnitKind::Strider
                    },
                    at,
                });
                Selection::Unit(next.units.len() - 1)
            }
            Tool::Shield => {
                next.shields.push(RangeShieldDef { at, radius });
                Selection::Shield(next.shields.len() - 1)
            }
            Tool::Aim => {
                self.preview = None;
                return;
            }
            tool => {
                let b = block(tool, at, self.rotate, &next);
                next.blocks.push(b);
                Selection::Block(next.blocks.len() - 1)
            }
        };
        let inside = |lo: [i32; 2], hi: [i32; 2]| {
            at[0] >= lo[0] && at[0] < hi[0] && at[2] >= lo[1] && at[2] < hi[1]
        };
        let issue = if !self.studio.active
            && !next.battle
            && !inside(next.clear_min, next.clear_max)
            && !next.course.as_ref().is_some_and(|c| inside(c.min, c.max))
            && !next.zones.iter().any(|z| inside(z.min, z.max))
        {
            Some("Выберите место на подготовленной площадке".into())
        } else {
            // Authored layers may intersect within their own group. Moving
            // that group or adding a wall must not swallow another object.
            let collides = if let Selection::Block(i) = selected {
                let moved = if self.tool == Tool::Select {
                    group(layout, i)
                } else {
                    vec![i]
                };
                moved.iter().any(|j| {
                    next.blocks
                        .iter()
                        .enumerate()
                        .any(|(k, b)| !moved.contains(&k) && overlap(&next.blocks[*j], b))
                })
            } else {
                false
            };
            if collides {
                Some("Место занято другим блоком".into())
            } else {
                self.validator.validate(&next).err().map(|e| {
                    use sim_core::blast::placement::Rejection;
                    match e {
                        Rejection::Layout(_) => "Превышен лимит объектов или границы расстановки",
                        Rejection::Outside => "Часть корпуса выходит за границу карты",
                        Rejection::Terrain => "Корпус пересекается с грунтом или блоком",
                        Rejection::Units => "Место занято юнитом",
                    }
                    .into()
                })
            }
        };
        self.preview = Some(Preview {
            key,
            next,
            selected,
            issue,
        });
    }
    pub fn placement_notice(&self) -> &str {
        if !self.editing || self.hover.is_none() {
            return "";
        }
        if self.studio.active
            && matches!(
                self.tool,
                Tool::Studio(StudioTool::Brush(_))
                    | Tool::Studio(StudioTool::Feature(_))
                    | Tool::Studio(StudioTool::Object(_))
            )
        {
            return "ЛКМ — мазок · отпустить применить · ПКМ — отмена";
        }
        self.preview
            .as_ref()
            .map_or("", |p| p.issue.as_deref().unwrap_or("Можно разместить"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PreviewKey {
    at: [i32; 3],
    tool: Tool,
    selected: Option<Selection>,
    rotate: bool,
    radius: i32,
    allied: bool,
}
struct Preview {
    key: PreviewKey,
    next: RangeLayout,
    selected: Selection,
    issue: Option<String>,
}

fn snap(v: f32) -> i32 {
    (v / 4.0).round() as i32 * 4
}
/// Undamaged authored relief for editor clearings and distance guides. The
/// authoritative edited floor still comes from the world's material queries.
fn natural_ground(layout: Option<&RangeLayout>, x: i32, z: i32) -> i32 {
    let base = layout.map_or_else(
        || sim_core::blast::range_height(x as u32, z as u32) as i32,
        |layout| {
            if layout.procedural_relief {
                sim_core::blast::range_height(x as u32, z as u32) as i32
                    + layout.ground_level
                    - sim_core::blast::FLOOR
            } else {
                layout.ground_level
            }
        },
    );
    layout.map_or(base, |layout| {
        layout
            .mounds
            .iter()
            .enumerate()
            .filter_map(|(i, _)| layout.mound_height(i, x, z))
            .chain(
                layout
                    .peaks
                    .iter()
                    .filter_map(|peak| peak.height(x, z, layout.ground_level)),
            )
            .chain(
                layout
                    .ridges
                    .iter()
                    .filter_map(|ridge| ridge.height(x, z, layout.ground_level)),
            )
            .chain(layout.heightfield.as_ref().and_then(|field| field.height(x, z)))
            .max()
            .unwrap_or(base)
            .max(base)
    })
}
fn block(tool: Tool, at: [i32; 3], rotate: bool, layout: &RangeLayout) -> RangeBlock {
    if tool == Tool::Clear {
        static CLEARING: std::sync::OnceLock<modding::range::RangeEditor> =
            std::sync::OnceLock::new();
        let cfg = CLEARING.get_or_init(|| {
            modding::range::RangeEditor::from_ron(include_str!(
                "../../../../../data/range-editor.ron"
            ))
            .expect("range editor clearing")
        });
        let half = cfg.clearing_side / 2;
        let floor = if at[0] >= 0 && at[2] >= 0 {
            natural_ground(Some(layout), at[0], at[2])
        } else {
            at[1]
        };
        return RangeBlock {
            min: [at[0] - half, floor, at[2] - half],
            max: [
                at[0] + cfg.clearing_side - half,
                (floor + cfg.clearing_height).min(layout.size[1] as i32),
                at[2] + cfg.clearing_side - half,
            ],
            material: 0,
        };
    }
    let (material, mut size) = match tool {
        Tool::Concrete => (2, [12, 44, 60]),
        Tool::Steel => (3, [16, 44, 60]),
        _ => (1, [28, 28, 60]),
    };
    if rotate {
        size.swap(0, 2);
    }
    let min = [at[0] - size[0] / 2, 0, at[2] - size[2] / 2];
    RangeBlock {
        min,
        max: std::array::from_fn(|a| min[a] + size[a]),
        material,
    }
}
fn overlap(a: &RangeBlock, b: &RangeBlock) -> bool {
    (0..3).all(|i| a.min[i] < b.max[i] && b.min[i] < a.max[i])
}
/// Connected overlapping layers move/delete together (the stock wall's jacket
/// and steel core). Separate, touching test walls remain independent.
fn group(layout: &RangeLayout, id: usize) -> Vec<usize> {
    let mut ids = vec![id];
    loop {
        let before = ids.len();
        for j in 0..layout.blocks.len() {
            if !ids.contains(&j)
                && ids
                    .iter()
                    .any(|i| overlap(&layout.blocks[*i], &layout.blocks[j]))
            {
                ids.push(j);
            }
        }
        if before == ids.len() {
            break;
        }
    }
    ids
}
fn relocate(layout: &mut RangeLayout, selected: Selection, at: [i32; 3]) {
    match selected {
        Selection::Unit(i) => layout.units[i].at = at,
        Selection::Shield(i) => layout.shields[i].at = at,
        Selection::Block(i) => {
            let b = &layout.blocks[i];
            let dx = at[0] - (b.min[0] + b.max[0]) / 2;
            let dz = at[2] - (b.min[2] + b.max[2]) / 2;
            let dy = if b.material == 0 && at[0] >= 0 && at[2] >= 0 {
                natural_ground(Some(layout), at[0], at[2]) - b.min[1]
            } else {
                0
            };
            for j in group(layout, i) {
                let b = &mut layout.blocks[j];
                b.min[0] += dx;
                b.max[0] += dx;
                if b.material == 0 {
                    b.min[1] += dy;
                    // A clearing clipped by the ceiling stays open to the sky after moving down.
                    if b.max[1] != layout.size[1] as i32 {
                        b.max[1] = (b.max[1] + dy).min(layout.size[1] as i32);
                    }
                }
                b.min[2] += dz;
                b.max[2] += dz;
            }
        }
    }
}
fn remove(layout: &mut RangeLayout, selected: Selection) {
    match selected {
        Selection::Unit(i) => {
            layout.units.remove(i);
            layout.remove_unit_body(i);
            if i < layout.unit_yaws.len() {
                layout.unit_yaws.remove(i);
            }
            if let Some(c) = &mut layout.course {
                c.patrols.retain(|p| p.unit != i);
                for p in &mut c.patrols {
                    if p.unit > i {
                        p.unit -= 1;
                    }
                }
            }
        }
        Selection::Block(i) => {
            let mut ids = group(layout, i);
            ids.sort_unstable();
            for j in ids.into_iter().rev() {
                layout.blocks.remove(j);
            }
        }
        Selection::Shield(i) => {
            layout.shields.remove(i);
        }
    }
}

/// Clip the presentation ray to the actual world, then visit each crossed voxel
/// once. Camera distance costs no work, and there is no small-map distance cap.
/// The authoritative shot uses its separate swept integer collision.
pub(super) fn visit_pick_ray<T>(
    size: [u32; 3],
    ray: Ray3d,
    mut visit: impl FnMut([i32; 3]) -> Option<T>,
) -> Option<T> {
    if size.contains(&0) {
        return None;
    }
    let origin = ray.origin.to_array().map(f64::from);
    let direction = ray.direction.to_array().map(f64::from);
    let (mut enter, mut exit) = (0.0_f64, f64::INFINITY);
    for a in 0..3 {
        if direction[a] == 0.0 {
            if origin[a] < 0.0 || origin[a] >= f64::from(size[a]) {
                return None;
            }
        } else {
            let lo = -origin[a] / direction[a];
            let hi = (f64::from(size[a]) - origin[a]) / direction[a];
            enter = enter.max(lo.min(hi));
            exit = exit.min(lo.max(hi));
        }
    }
    if enter >= exit {
        return None;
    }
    let mut p = [0_i32; 3];
    let mut next = [f64::INFINITY; 3];
    let mut delta = [f64::INFINITY; 3];
    let mut step = [0_i32; 3];
    for a in 0..3 {
        let at = origin[a] + direction[a] * enter;
        // A negative ray entering exactly on a face belongs to the lower cell.
        p[a] = if direction[a] < 0.0 {
            at.ceil() - 1.0
        } else {
            at.floor()
        } as i32;
        p[a] = p[a].clamp(0, size[a] as i32 - 1);
        if direction[a] != 0.0 {
            step[a] = if direction[a] > 0.0 { 1 } else { -1 };
            let face = p[a] + i32::from(step[a] > 0);
            next[a] = (f64::from(face) - origin[a]) / direction[a];
            delta[a] = 1.0 / direction[a].abs();
        }
    }
    loop {
        if let Some(hit) = visit(p) {
            return Some(hit);
        }
        let t = next.into_iter().fold(f64::INFINITY, f64::min);
        if t >= exit {
            return None;
        }
        for a in 0..3 {
            if next[a] == t {
                p[a] += step[a];
                if p[a] < 0 || p[a] >= size[a] as i32 {
                    return None;
                }
                next[a] += delta[a];
            }
        }
    }
}

pub(super) fn pick(sim: &BlastRange, ray: Ray3d) -> Option<([i32; 3], Option<Selection>)> {
    pick_ignoring(sim, ray, &[])
}

/// Trace through selected hulls when they obscure a movement destination.
/// Other actors and terrain retain their normal hit priority.
fn pick_ignoring(sim: &BlastRange, ray: Ray3d, ignored: &[usize]) -> Option<([i32; 3], Option<Selection>)> {
    visit_pick_ray(sim.size(), ray, |p| {
        if let Some(i) = sim.units.iter().enumerate().find_map(|(i, u)|
            (!ignored.contains(&i) && u.solid(p)).then_some(i)) {
            return Some((p, Some(Selection::Unit(i))));
        }
        if sim_core::blast::material(&sim.world, p) != 0 {
            let b = sim
                .layout
                .as_ref()
                .and_then(|l| {
                    l.blocks.iter().rposition(|b| {
                        b.contains(p)
                            || (b.material == 0
                                && p[0] >= b.min[0]
                                && p[0] < b.max[0]
                                && p[2] >= b.min[2]
                                && p[2] < b.max[2]
                                && p[1] + 1 == b.min[1])
                    })
                })
                .map(Selection::Block);
            // Open ground under a dome picks the dome.
            let dome = sim
                .shields
                .iter()
                .position(|s| {
                    let (dx, dz) = (p[0] - s.at[0], p[2] - s.at[2]);
                    dx * dx + dz * dz <= s.radius * s.radius
                })
                .map(Selection::Shield);
            return Some((p, b.or(dome)));
        }
        None
    })
}

/// The orthographic camera pans in world X/Z. Scaling about the centre of
/// the unobscured viewport keeps the point below the cursor in place.
fn editor_zoom_pan(anchor: Vec3, centre: Vec3, ratio: f32) -> Vec2 {
    Vec2::new(anchor.x - centre.x, anchor.z - centre.z) * (1.0 - ratio)
}
fn ray_at_height(ray: Ray3d, y: f32) -> Option<Vec3> {
    let d = ray.direction.y;
    if d.abs() < 0.0001 {
        return None;
    }
    let t = (y - ray.origin.y) / d;
    (t.is_finite() && t >= 0.0).then(|| ray.origin + *ray.direction * t)
}
fn editor_zoom_focus(
    sim: &BlastRange,
    camera: &Camera,
    gt: &GlobalTransform,
    cursor: Vec2,
    viewport: Vec2,
    margins: [f32; 4],
) -> Option<(Vec3, Vec3)> {
    let ray = camera.viewport_to_world(gt, cursor).ok()?;
    // Only query the scene on a wheel event; skip units whose bounds are
    // nowhere near the current ray cell and cap the walk through empty air.
    let units: Vec<_> = sim.units.iter().map(|u| (u, u.bounds())).collect();
    let mut steps = 0;
    let hit = visit_pick_ray(sim.size(), ray, |p| {
        steps += 1;
        if steps > 2048 {
            return Some(None);
        }
        let unit = units
            .iter()
            .any(|(u, (lo, hi))| (0..3).all(|a| p[a] >= lo[a] && p[a] <= hi[a]) && u.solid(p));
        let water = p.iter().all(|v| *v >= 0) && sim.water.amount(p.map(|v| v as u32)) > 0;
        (unit || water || sim_core::blast::material(&sim.world, p) != 0).then_some(Some(p))
    })
    .flatten();
    let height = hit.map_or(sim.ground_level() as f32, |p| p[1] as f32 + 0.5);
    let [top, bottom, left, right] = margins;
    let center = Vec2::new(
        (left + viewport.x - right) * 0.5,
        (top + viewport.y - bottom) * 0.5,
    );
    let middle = camera.viewport_to_world(gt, center).ok()?;
    Some((ray_at_height(ray, height)?, ray_at_height(middle, height)?))
}

pub fn issue_battle_group_order(
    sim: &mut BlastRange,
    ids: &[usize],
    order: sim_core::blast::battle::Order,
    destination: Option<[i32; 2]>,
) -> usize {
    use sim_core::blast::battle::Order;
    if order != Order::Move {
        return ids
            .iter()
            .filter(|&&id| sim.battle_order(id, order, destination))
            .count();
    }
    let Some(centre) = destination else { return 0 };
    let destinations = sim.battle_formation_destinations(ids, centre);
    sim.battle_group_move(&destinations, centre)
}
fn queue_battle_group_order(sim:&mut BlastRange,ids:&[usize],order:sim_core::blast::battle::Order,destination:Option<[i32;2]>)->usize {
    use sim_core::blast::battle::{Order,commands::Command};
    let destinations=if order==Order::Move {sim.battle_formation_destinations(ids,destination.unwrap_or([0,0]))}else{Vec::new()};
    ids.iter().filter(|&&actor| {
        let destination=if order==Order::Move {destinations.iter().find(|(id,_)|*id==actor).map(|(_,at)|*at)}else{None};
        sim.execute_command(Command::QueueOrder{actor,order,destination}).accepted()
    }).count()
}

/// A marker is a direction for a real branch, not a move order for
/// stationary units. Mixed selections retain their ordinary group commands.
pub(super) fn issue_colony_direction(
    scene: &mut Scene,
    ids: &[usize],
    goal: [i32; 2],
) -> Option<bool> {
    let &[id] = ids else { return None };
    if !scene.sim.local_colony_base(id) {
        return None;
    }
    let accepted = scene.sim.battle_order(
        id,
        sim_core::blast::battle::Order::Rally(goal),
        None,
    );
    scene.notice = if accepted {
        "Направление роста задано · ПКМ перенести · S снять".into()
    } else if scene.sim.local_colony_root_lost() {
        "Корень погиб. Доставка и рост остановлены".into()
    } else {
        "Здесь рост недоступен. Укажите точку ближе к корню".into()
    };
    Some(accepted)
}

pub(super) fn issue_minimap_move_order(
    scene: &mut Scene,
    edit: &Workshop,
    mut panel: Option<&mut panel::Panel>,
    goal: [i32; 2],
    shift: bool,
) -> bool {
    if edit.editing {
        return false;
    }
    if scene.sim.battle_mode() {
        let ids = edit.battle_selected_ids(&scene.sim);
        if ids.is_empty() {
            return false;
        }
        use sim_core::blast::battle::Order;
        if !shift {
            if let Some(accepted) = issue_colony_direction(scene, &ids, goal) {
                return accepted;
            }
        }
        let factories: Vec<_> = ids
            .iter()
            .copied()
            .filter(|&id| {
                matches!(
                    scene.sim.units[id].kind,
                    RangeUnitKind::KilFactoryT1
                        | RangeUnitKind::KilFactoryT2
                        | RangeUnitKind::KilFactoryT3
                        | RangeUnitKind::KilFactoryT4
                )
            })
            .collect();
        let mut rallied = 0;
        if !shift && !factories.is_empty() {
            rallied = factories
                .iter()
                .filter(|&&id| scene.sim.set_factory_rally(id, goal))
                .count();
            if factories.len() == ids.len() {
                scene.notice = if rallied > 0 {
                    format!("Точка сбора установлена для заводов: {rallied}")
                } else {
                    "Точку сбора нельзя установить здесь".into()
                };
                return rallied > 0;
            }
        }
        let issue = if shift {
            queue_battle_group_order
        } else {
            issue_battle_group_order
        };
        let accepted = issue(&mut scene.sim, &ids, Order::Move, Some(goal));
        if accepted > 0 {
            if let Some(p) = panel.as_deref_mut() {
                p.script.clear();
                p.ground_fire = false;
                p.electric_support_target = false;
            }
            scene.notice.clear();
        } else if rallied == 0 {
            let mobile = ids
                .iter()
                .filter(|&&id| scene.sim.units.get(id).is_some_and(|u| !u.kind.emplacement()))
                .count();
            scene.notice = if mobile == 0 {
                "В выделении нет подвижных юнитов".into()
            } else {
                "Приказ недоступен: проверьте фазу боя и состояние отряда".into()
            };
        }
        return accepted > 0 || rallied > 0;
    }
    scene.sim.control();
    scene.paused = false;
    if let Some(p) = panel {
        p.ground_fire = false;
    }
    if scene.sim.order_move(goal) {
        scene.notice.clear();
        true
    } else {
        scene.notice = "Нет проезда к этой точке".into();
        false
    }
}

#[derive(Default)]
pub struct ControlGroupInputState {
    generation: Option<u64>,
    last_recall: Option<(usize, f64)>,
    last_unit_click: Option<(usize, RangeUnitKind, f64)>,
    fallback: ControlGroups,
}

const CONTROL_GROUP_KEYS: [KeyCode; 9] = [
    KeyCode::Digit1,
    KeyCode::Digit2,
    KeyCode::Digit3,
    KeyCode::Digit4,
    KeyCode::Digit5,
    KeyCode::Digit6,
    KeyCode::Digit7,
    KeyCode::Digit8,
    KeyCode::Digit9,
];

const RMB_LINE_MIN_PX_SQ: f32 = 324.0;
const RMB_LINE_MIN_WORLD_XZ_SQ: i64 = 400;
const FORMATION_MAP_EDGE: i32 = 40;

#[derive(Clone, Copy, Debug)]
pub(super) struct ScreenProjector {
    clip_from_world: Mat4,
    ndc_linear: Mat3,
    ndc_translation: Vec3,
    viewport_min: Vec2,
    viewport_max: Vec2,
    vp_scale: Vec2,
    vp_bias: Vec2,
    affine: bool,
}

impl ScreenProjector {
    pub(super) fn new(clip_from_world: Mat4, viewport: Rect) -> Option<Self> {
        let size = viewport.size();
        if clip_from_world.is_nan() || size.x <= 0.0 || size.y <= 0.0 {
            return None;
        }
        let affine = (clip_from_world.row(3) - Vec4::W).length_squared() <= 1e-10;
        Some(Self {
            clip_from_world,
            ndc_linear: Mat3::from_mat4(clip_from_world),
            ndc_translation: clip_from_world.w_axis.truncate(),
            viewport_min: viewport.min,
            viewport_max: viewport.max,
            vp_scale: Vec2::new(0.5 * size.x, -0.5 * size.y),
            vp_bias: viewport.min + 0.5 * size,
            affine,
        })
    }

    pub(super) fn from_camera(camera: &Camera, transform: &GlobalTransform) -> Option<Self> {
        let viewport = camera.logical_viewport_rect()?;
        let clip_from_world = camera.clip_from_view() * transform.to_matrix().inverse();
        Self::new(clip_from_world, viewport)
    }

    #[inline]
    pub(super) fn project_obb(
        &self,
        center: Vec3,
        ex: Vec3,
        ey: Vec3,
        ez: Vec3,
    ) -> Option<(Vec2, Vec2)> {
        if self.affine {
            let ndc_c = self.ndc_linear * center + self.ndc_translation;
            let ndc_h = (self.ndc_linear * ex).abs()
                + (self.ndc_linear * ey).abs()
                + (self.ndc_linear * ez).abs();
            if ndc_c.z + ndc_h.z < 0.0 || ndc_c.z - ndc_h.z > 1.0 {
                return None;
            }
            let vp_c = ndc_c.truncate() * self.vp_scale + self.vp_bias;
            let vp_h = ndc_h.truncate() * self.vp_scale.abs();
            return Some((vp_c - vp_h, vp_c + vp_h));
        }
        let cc = self.clip_from_world * center.extend(1.0);
        let cx = self.clip_from_world * ex.extend(0.0);
        let cy = self.clip_from_world * ey.extend(0.0);
        let cz = self.clip_from_world * ez.extend(0.0);
        if cc.w + cx.w.abs() + cy.w.abs() + cz.w.abs() <= 1e-5 {
            return None;
        }
        let mut min_ndc = Vec3::splat(f32::INFINITY);
        let mut max_ndc = Vec3::splat(f32::NEG_INFINITY);
        let mut valid = false;
        for sx in [-1.0_f32, 1.0] {
            let bx = cc + cx * sx;
            for sy in [-1.0_f32, 1.0] {
                let bxy = bx + cy * sy;
                for sz in [-1.0_f32, 1.0] {
                    let c = bxy + cz * sz;
                    if c.w > 1e-5 {
                        let ndc = c.truncate() * (1.0 / c.w);
                        min_ndc = min_ndc.min(ndc);
                        max_ndc = max_ndc.max(ndc);
                        valid = true;
                    }
                }
            }
        }
        if !valid || max_ndc.z < 0.0 || min_ndc.z > 1.0 {
            return None;
        }
        let a = min_ndc.truncate() * self.vp_scale + self.vp_bias;
        let b = max_ndc.truncate() * self.vp_scale + self.vp_bias;
        Some((a.min(b), a.max(b)))
    }

    #[inline]
    fn unit_overlaps_rect(
        &self,
        u: &sim_core::blast::RangeUnit,
        rect_lo: Vec2,
        rect_hi: Vec2,
    ) -> bool {
        let pos = Vec3::from(u.motion.pos.map(|v| v.to_f64_lossy() as f32));
        let base = Vec3::new(
            u.pose.base.x.to_f64_lossy() as f32,
            u.pose.base.y.to_f64_lossy() as f32,
            u.pose.base.z.to_f64_lossy() as f32,
        );
        let delta_pos = pos - base;
        let (c, ex, ey, ez) = frame_obb(&u.pose, &u.body, delta_pos);
        let mut acc = self.project_obb(c, ex, ey, ez);
        if let Some((umin, umax)) = acc {
            if umax.x >= rect_lo.x
                && umin.x <= rect_hi.x
                && umax.y >= rect_lo.y
                && umin.y <= rect_hi.y
            {
                return true;
            }
        }
        if u.body.segments.is_empty() {
            return false;
        }
        for (idx, (seg, seg_f)) in u.body.segments.iter().zip(&u.seg_frames).enumerate() {
            if u.seg_gone.get(idx).copied().unwrap_or(false) {
                continue;
            }
            let (sc, sex, sey, sez) = frame_obb(seg_f, &seg.body, delta_pos);
            if let Some((smin, smax)) = self.project_obb(sc, sex, sey, sez) {
                acc = Some(match acc {
                    Some((amin, amax)) => (amin.min(smin), amax.max(smax)),
                    None => (smin, smax),
                });
            }
        }
        acc.is_some_and(|(umin, umax)| {
            umax.x >= rect_lo.x
                && umin.x <= rect_hi.x
                && umax.y >= rect_lo.y
                && umin.y <= rect_hi.y
        })
    }
}

#[inline]
fn frame_obb(
    frame: &sim_core::damage::Frame,
    body: &voxel::UnitBody,
    delta_pos: Vec3,
) -> (Vec3, Vec3, Vec3, Vec3) {
    let cell_world = body.mm as f32 / voxel::unit::WORLD_MM as f32;
    let hx = 0.5 * f32::from(body.vol.nx) * cell_world;
    let hy = 0.5 * f32::from(body.vol.ny) * cell_world;
    let hz = 0.5 * f32::from(body.vol.nz) * cell_world;
    let base = Vec3::new(
        frame.base.x.to_f64_lossy() as f32,
        frame.base.y.to_f64_lossy() as f32,
        frame.base.z.to_f64_lossy() as f32,
    ) + delta_pos;
    let fx = Vec3::new(
        frame.x.x.to_f64_lossy() as f32,
        frame.x.y.to_f64_lossy() as f32,
        frame.x.z.to_f64_lossy() as f32,
    );
    let fy = Vec3::new(
        frame.y.x.to_f64_lossy() as f32,
        frame.y.y.to_f64_lossy() as f32,
        frame.y.z.to_f64_lossy() as f32,
    );
    let fz = Vec3::new(
        frame.z.x.to_f64_lossy() as f32,
        frame.z.y.to_f64_lossy() as f32,
        frame.z.z.to_f64_lossy() as f32,
    );
    let ox = hx - frame.centre[0].to_f64_lossy() as f32 * cell_world;
    let oy = hy - frame.centre[1].to_f64_lossy() as f32 * cell_world;
    let oz = hz - frame.centre[2].to_f64_lossy() as f32 * cell_world;
    let center = base + fx * ox + fy * oy + fz * oz;
    (center, fx * hx, fy * hy, fz * hz)
}

pub(super) fn battle_units_in_projected_rect(
    sim: &BlastRange,
    projector: &ScreenProjector,
    start: Vec2,
    end: Vec2,
    alt_include_structures: bool,
) -> Vec<usize> {
    let lo = start.min(end);
    let hi = start.max(end);
    let mut matched = Vec::new();
    let mut has_mobile = false;
    let mut has_structure = false;
    for (i, u) in sim.units.iter().enumerate() {
        if !sim.allied(i) || !u.status.alive {
            continue;
        }
        if projector.unit_overlaps_rect(u, lo, hi) {
            if u.kind.emplacement() {
                has_structure = true;
            } else {
                has_mobile = true;
            }
            matched.push(i);
        }
    }
    if !alt_include_structures && has_mobile && has_structure {
        matched.retain(|&id| !sim.units[id].kind.emplacement());
    }
    matched
}

fn battle_units_in_screen_rect_filtered(
    sim: &BlastRange,
    camera: &Camera,
    transform: &GlobalTransform,
    start: Vec2,
    end: Vec2,
    alt_include_structures: bool,
) -> Vec<usize> {
    let Some(projector) = ScreenProjector::from_camera(camera, transform) else {
        return Vec::new();
    };
    battle_units_in_projected_rect(sim, &projector, start, end, alt_include_structures)
}

fn battle_units_in_screen_rect(
    sim: &BlastRange,
    camera: &Camera,
    transform: &GlobalTransform,
    start: Vec2,
    end: Vec2,
) -> Vec<usize> {
    battle_units_in_screen_rect_filtered(sim, camera, transform, start, end, false)
}

fn battle_units_of_kind_in_viewport(
    sim: &BlastRange,
    projector: &ScreenProjector,
    kind: RangeUnitKind,
) -> Vec<usize> {
    sim.units
        .iter()
        .enumerate()
        .filter(|(i, u)| {
            sim.allied(*i)
                && u.status.alive
                && u.kind == kind
                && projector.unit_overlaps_rect(u, projector.viewport_min, projector.viewport_max)
        })
        .map(|(i, _)| i)
        .collect()
}

fn battle_units_of_kind_on_screen(
    sim: &BlastRange,
    camera: &Camera,
    transform: &GlobalTransform,
    kind: RangeUnitKind,
) -> Vec<usize> {
    let Some(projector) = ScreenProjector::from_camera(camera, transform) else {
        return Vec::new();
    };
    battle_units_of_kind_in_viewport(sim, &projector, kind)
}

fn rmb_line_drag_active(
    start_px: Vec2,
    start_hit: [i32; 3],
    end_px: Vec2,
    end_hit: [i32; 3],
) -> bool {
    if start_px.distance_squared(end_px) < RMB_LINE_MIN_PX_SQ {
        return false;
    }
    let dx = i64::from(end_hit[0] - start_hit[0]);
    let dz = i64::from(end_hit[2] - start_hit[2]);
    dx * dx + dz * dz >= RMB_LINE_MIN_WORLD_XZ_SQ
}

fn eligible_line_actors(
    sim: &BlastRange,
    selected_ids: &[usize],
    directive: RmbDirective,
) -> Vec<usize> {
    let mut mask = [false; modding::range::MAX_RANGE_UNITS];
    for &id in selected_ids.iter().take(mask.len()) {
        if let Some(slot) = mask.get_mut(id) {
            *slot = true;
        }
    }
    sim.units
        .iter()
        .enumerate()
        .filter(|(id, u)| {
            mask.get(*id).copied().unwrap_or(false)
                && u.status.alive
                && sim.allied(*id)
                && match directive {
                    RmbDirective::Move => !u.kind.emplacement(),
                    RmbDirective::Dig | RmbDirective::Reclaim => {
                        matches!(u.kind, RangeUnitKind::Crawler | RangeUnitKind::Commander)
                    }
                }
        })
        .map(|(id, _)| id)
        .collect()
}

fn clamp_formation_xz(size: [u32; 3], p: [i32; 2]) -> [i32; 2] {
    let min_x = FORMATION_MAP_EDGE.min(size[0] as i32 / 2);
    let max_x = (size[0] as i32 - 1 - FORMATION_MAP_EDGE).max(min_x);
    let min_z = FORMATION_MAP_EDGE.min(size[2] as i32 / 2);
    let max_z = (size[2] as i32 - 1 - FORMATION_MAP_EDGE).max(min_z);
    [p[0].clamp(min_x, max_x), p[1].clamp(min_z, max_z)]
}

fn line_front_basis(
    sim: &BlastRange,
    actors: &[usize],
    start_xz: [i32; 2],
    end_xz: [i32; 2],
) -> ([f64; 2], [f64; 2], f64) {
    let a = clamp_formation_xz(sim.size(), start_xz);
    let b = clamp_formation_xz(sim.size(), end_xz);
    let dx = f64::from(b[0] - a[0]);
    let dz = f64::from(b[1] - a[1]);
    let len = (dx * dx + dz * dz).sqrt();
    let tangent = if len > 1e-4 {
        [dx / len, dz / len]
    } else {
        [1.0, 0.0]
    };
    let n1 = [-tangent[1], tangent[0]];
    if actors.is_empty() {
        return (tangent, n1, len);
    }
    let mut sum_x = 0.0_f64;
    let mut sum_z = 0.0_f64;
    let mut count = 0usize;
    for &id in actors {
        if let Some(u) = sim.units.get(id) {
            sum_x += u.motion.pos[0].to_f64_lossy();
            sum_z += u.motion.pos[2].to_f64_lossy();
            count += 1;
        }
    }
    if count == 0 {
        return (tangent, n1, len);
    }
    let cx = sum_x / count as f64;
    let cz = sum_z / count as f64;
    let mid_x = 0.5 * f64::from(a[0] + b[0]);
    let mid_z = 0.5 * f64::from(a[1] + b[1]);
    let dot = n1[0] * (mid_x - cx) + n1[1] * (mid_z - cz);
    let forward = if dot >= 0.0 { n1 } else { [-n1[0], -n1[1]] };
    (tangent, forward, len)
}

fn line_front_heading(
    sim: &BlastRange,
    actors: &[usize],
    start_xz: [i32; 2],
    end_xz: [i32; 2],
) -> Vec2 {
    let (_, fwd, _) = line_front_basis(sim, actors, start_xz, end_xz);
    Vec2::new(fwd[0] as f32, fwd[1] as f32).normalize_or_zero()
}

fn segments_cross_or_invert(p0: [f64; 2], q0: [f64; 2], p1: [f64; 2], q1: [f64; 2]) -> bool {
    let orient = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let on_seg = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        c[0] >= a[0].min(b[0]) - 1e-6
            && c[0] <= a[0].max(b[0]) + 1e-6
            && c[1] >= a[1].min(b[1]) - 1e-6
            && c[1] <= a[1].max(b[1]) + 1e-6
    };
    let o1 = orient(p0, q0, p1);
    let o2 = orient(p0, q0, q1);
    let o3 = orient(p1, q1, p0);
    let o4 = orient(p1, q1, q0);
    if ((o1 > 1e-6 && o2 < -1e-6) || (o1 < -1e-6 && o2 > 1e-6))
        && ((o3 > 1e-6 && o4 < -1e-6) || (o3 < -1e-6 && o4 > 1e-6))
    {
        return true;
    }
    let touching = (o1.abs() <= 1e-6 && on_seg(p0, q0, p1))
        || (o2.abs() <= 1e-6 && on_seg(p0, q0, q1))
        || (o3.abs() <= 1e-6 && on_seg(p1, q1, p0))
        || (o4.abs() <= 1e-6 && on_seg(p1, q1, q0));
    if !touching {
        return false;
    }
    let dist = |a: [f64; 2], b: [f64; 2]| ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
    let cur = dist(p0, q0) + dist(p1, q1);
    let alt = dist(p0, q1) + dist(p1, q0);
    if alt + 1e-5 < cur {
        return true;
    }
    o1.abs() <= 1e-6
        && o2.abs() <= 1e-6
        && (alt - cur).abs() <= 1e-5
        && ((p1[0] - p0[0]) * (q1[0] - q0[0]) + (p1[1] - p0[1]) * (q1[1] - q0[1])) < -1e-6
}

/// Deterministic evenly-spaced line-front slots along `start_xz -> end_xz`
/// (multi-rank when spacing drops below unit footprint, walkable-snapped, and
/// paired to units without crossing trajectories).
pub fn compute_line_front_slots(
    sim: &BlastRange,
    eligible_ids: &[usize],
    start_xz: [i32; 2],
    end_xz: [i32; 2],
) -> Vec<(usize, [i32; 2])> {
    let mut selected = [false; modding::range::MAX_RANGE_UNITS];
    for &id in eligible_ids.iter().take(selected.len()) {
        if let Some(slot) = selected.get_mut(id) {
            *slot = true;
        }
    }
    let actors: Vec<usize> = sim
        .units
        .iter()
        .enumerate()
        .filter(|(id, u)| {
            selected.get(*id).copied().unwrap_or(false)
                && u.status.alive
                && !u.kind.emplacement()
                && sim.allied(*id)
        })
        .map(|(id, _)| id)
        .collect();
    let n = actors.len();
    if n == 0 {
        return Vec::new();
    }
    let size = sim.size();
    let min_x = FORMATION_MAP_EDGE.min(size[0] as i32 / 2);
    let max_x = (size[0] as i32 - 1 - FORMATION_MAP_EDGE).max(min_x);
    let min_z = FORMATION_MAP_EDGE.min(size[2] as i32 / 2);
    let max_z = (size[2] as i32 - 1 - FORMATION_MAP_EDGE).max(min_z);
    let structure_boxes: Vec<([i32; 2], [i32; 2])> = sim
        .units
        .iter()
        .filter(|u| u.status.alive && u.kind.emplacement())
        .map(|u| {
            let o = sim_core::blast::motion::Obstacle::of(&u.motion, &u.body);
            let px = o.pos[0].to_int_trunc();
            let pz = o.pos[2].to_int_trunc();
            let hx = o.half[0].to_int_trunc() + 6;
            let hz = o.half[1].to_int_trunc() + 6;
            ([px - hx, pz - hz], [px + hx, pz + hz])
        })
        .collect();
    let footprint = actors
        .iter()
        .map(|&id| {
            let o = sim_core::blast::motion::Obstacle::of(&sim.units[id].motion, &sim.units[id].body);
            let hx = o.half[0].to_f64_lossy();
            let hz = o.half[1].to_f64_lossy();
            let d = ((hx * hx + hz * hz).sqrt() * 2.0).ceil() as i32 + 12;
            ((d + 1) & !1).max(18)
        })
        .max()
        .unwrap_or(24);
    let min_sep = (footprint * 3 / 4).max(12);
    let min_sep_sq = i64::from(min_sep) * i64::from(min_sep);
    let (tangent, forward, line_len) = line_front_basis(sim, &actors, start_xz, end_xz);

    let snap_walkable = |raw: [i32; 2], placed: &[[i32; 2]]| -> [i32; 2] {
        let clamped = [raw[0].clamp(min_x, max_x), raw[1].clamp(min_z, max_z)];
        let free_sep = |cand: [i32; 2]| {
            placed.iter().all(|prev| {
                let dx = i64::from(cand[0] - prev[0]);
                let dz = i64::from(cand[1] - prev[1]);
                dx * dx + dz * dz >= min_sep_sq
            })
        };
        let walkable = |cand: [i32; 2]| -> bool {
            if cand[0] < min_x || cand[0] > max_x || cand[1] < min_z || cand[1] > max_z {
                return false;
            }
            if !free_sep(cand) {
                return false;
            }
            if structure_boxes.iter().any(|(lo, hi)| {
                cand[0] >= lo[0] && cand[0] <= hi[0] && cand[1] >= lo[1] && cand[1] <= hi[1]
            }) {
                return false;
            }
            let h0 = sim_core::blast::motion::floor(&sim.world, cand[0], cand[1]);
            if h0 + 8 >= size[1] as i32 {
                return false;
            }
            let hx0 = sim_core::blast::motion::floor(&sim.world, (cand[0] - 4).max(min_x), cand[1]);
            let hx1 = sim_core::blast::motion::floor(&sim.world, (cand[0] + 4).min(max_x), cand[1]);
            let hz0 = sim_core::blast::motion::floor(&sim.world, cand[0], (cand[1] - 4).max(min_z));
            let hz1 = sim_core::blast::motion::floor(&sim.world, cand[0], (cand[1] + 4).min(max_z));
            (hx0 - h0).abs() <= 12
                && (hx1 - h0).abs() <= 12
                && (hz0 - h0).abs() <= 12
                && (hz1 - h0).abs() <= 12
        };
        if walkable(clamped) {
            return clamped;
        }
        let step = (min_sep / 2).max(8) as f64;
        let dirs: [[f64; 2]; 8] = [
            [-forward[0], -forward[1]],
            [tangent[0], tangent[1]],
            [-tangent[0], -tangent[1]],
            [forward[0], forward[1]],
            [
                (-forward[0] + tangent[0]) * std::f64::consts::FRAC_1_SQRT_2,
                (-forward[1] + tangent[1]) * std::f64::consts::FRAC_1_SQRT_2,
            ],
            [
                (-forward[0] - tangent[0]) * std::f64::consts::FRAC_1_SQRT_2,
                (-forward[1] - tangent[1]) * std::f64::consts::FRAC_1_SQRT_2,
            ],
            [
                (forward[0] + tangent[0]) * std::f64::consts::FRAC_1_SQRT_2,
                (forward[1] + tangent[1]) * std::f64::consts::FRAC_1_SQRT_2,
            ],
            [
                (forward[0] - tangent[0]) * std::f64::consts::FRAC_1_SQRT_2,
                (forward[1] - tangent[1]) * std::f64::consts::FRAC_1_SQRT_2,
            ],
        ];
        for ring in 1..=10 {
            let r = ring as f64 * step;
            for dir in dirs {
                let cand = [
                    (clamped[0] as f64 + dir[0] * r).round() as i32,
                    (clamped[1] as f64 + dir[1] * r).round() as i32,
                ];
                if walkable(cand) {
                    return cand;
                }
            }
        }
        for ring in 1..=12 {
            let r = ring as f64 * step;
            for dir in dirs {
                let cand = [
                    (clamped[0] as f64 + dir[0] * r).round() as i32,
                    (clamped[1] as f64 + dir[1] * r).round() as i32,
                ];
                let bounded = [cand[0].clamp(min_x, max_x), cand[1].clamp(min_z, max_z)];
                if free_sep(bounded) {
                    return bounded;
                }
            }
        }
        clamped
    };

    if n == 1 {
        let b = clamp_formation_xz(size, end_xz);
        return vec![(actors[0], snap_walkable(b, &[]))];
    }

    let a = clamp_formation_xz(size, start_xz);
    let b = clamp_formation_xz(size, end_xz);
    let mid = [
        0.5 * f64::from(a[0] + b[0]),
        0.5 * f64::from(a[1] + b[1]),
    ];
    let fp = f64::from(footprint);
    let effective_len = line_len.max(fp);
    let cols = (((effective_len / fp).floor() as usize) + 1).clamp(2, n);
    let ranks = n.div_ceil(cols);
    let col_step = if cols > 1 {
        effective_len / (cols - 1) as f64
    } else {
        fp
    };
    let rank_step = fp;

    let mut slots: Vec<[i32; 2]> = Vec::with_capacity(n);
    for rank in 0..ranks {
        let in_rank = (n - rank * cols).min(cols);
        let rank_span = (in_rank.saturating_sub(1)) as f64 * col_step;
        let rank_center = [
            mid[0] - forward[0] * (rank as f64 * rank_step),
            mid[1] - forward[1] * (rank as f64 * rank_step),
        ];
        for col in 0..in_rank {
            let along = -0.5 * rank_span + col as f64 * col_step;
            let raw = [
                (rank_center[0] + tangent[0] * along).round() as i32,
                (rank_center[1] + tangent[1] * along).round() as i32,
            ];
            let snapped = snap_walkable(raw, &slots);
            slots.push(snapped);
        }
    }

    let actor_pos: Vec<[f64; 2]> = actors
        .iter()
        .map(|&id| {
            [
                sim.units[id].motion.pos[0].to_f64_lossy(),
                sim.units[id].motion.pos[2].to_f64_lossy(),
            ]
        })
        .collect();
    let mut order_idx: Vec<usize> = (0..n).collect();
    if ranks > 1 {
        order_idx.sort_by(|&i, &j| {
            let fi = -(actor_pos[i][0] * forward[0] + actor_pos[i][1] * forward[1]);
            let fj = -(actor_pos[j][0] * forward[0] + actor_pos[j][1] * forward[1]);
            fi.total_cmp(&fj).then(actors[i].cmp(&actors[j]))
        });
    }
    for rank in 0..ranks {
        let lo = rank * cols;
        let hi = (lo + cols).min(n);
        order_idx[lo..hi].sort_by(|&i, &j| {
            let ti = actor_pos[i][0] * tangent[0] + actor_pos[i][1] * tangent[1];
            let tj = actor_pos[j][0] * tangent[0] + actor_pos[j][1] * tangent[1];
            ti.total_cmp(&tj).then(actors[i].cmp(&actors[j]))
        });
    }

    let slot_f64: Vec<[f64; 2]> = slots
        .iter()
        .map(|s| [f64::from(s[0]), f64::from(s[1])])
        .collect();
    for _ in 0..n.saturating_mul(2).max(1) {
        let mut swapped = false;
        for s1 in 0..n {
            for s2 in (s1 + 1)..n {
                let p0 = actor_pos[order_idx[s1]];
                let p1 = actor_pos[order_idx[s2]];
                if segments_cross_or_invert(p0, slot_f64[s1], p1, slot_f64[s2]) {
                    order_idx.swap(s1, s2);
                    swapped = true;
                }
            }
        }
        if !swapped {
            break;
        }
    }

    (0..n).map(|s| (actors[order_idx[s]], slots[s])).collect()
}

fn pick_rmb_drag_point(sim: &BlastRange, ray: Ray3d, selected_ids: &[usize]) -> Option<[i32; 3]> {
    if let Some((hit, _)) = pick_ignoring(sim, ray, selected_ids).or_else(|| pick(sim, ray)) {
        return Some(hit);
    }
    let p = ray_at_height(ray, sim.ground_level() as f32)?;
    let size = sim.size();
    if size[0] == 0 || size[1] == 0 || size[2] == 0 {
        return None;
    }
    let x = (p.x.round() as i32).clamp(0, size[0] as i32 - 1);
    let z = (p.z.round() as i32).clamp(0, size[2] as i32 - 1);
    let y = sim_core::blast::motion::floor(&sim.world, x, z)
        .saturating_sub(1)
        .clamp(0, size[1] as i32 - 1);
    Some([x, y, z])
}

impl Workshop {
    fn active_rmb_directive(
        &self,
        sim: &BlastRange,
        crawler_mode: panel::CrawlerMode,
    ) -> RmbDirective {
        if let Some(d) = self.rmb_drag_directive {
            return d;
        }
        let ids = self.battle_selected_ids(sim);
        match selected_crawler_mode(sim, &ids, crawler_mode) {
            panel::CrawlerMode::Drill => RmbDirective::Dig,
            panel::CrawlerMode::Reclaim => RmbDirective::Reclaim,
            panel::CrawlerMode::Move => RmbDirective::Move,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn commit_single_battle_order(
    scene: &mut Scene,
    mut panel: Option<&mut panel::Panel>,
    ids: &[usize],
    order: sim_core::blast::battle::Order,
    hit: [i32; 3],
    dig: bool,
    salvage: bool,
    fire: bool,
    want_queue: bool,
) {
    use sim_core::blast::battle::Order;
    if ids.is_empty() {
        scene.notice = "Сначала выделите своих юнитов левой кнопкой".into();
        return;
    }
    if scene.sim.battle.phase == sim_core::blast::battle::Phase::Setup
        && !matches!(
            order,
            Order::Move | Order::Hold | Order::Dig(_) | Order::Reclaim(_)
        )
    {
        scene.notice = if dig {
            "Для добычи сначала начните бой или свободное управление."
        } else {
            "Стрельба выключена: сначала нажмите «Начать бой»."
        }
        .into();
        return;
    }
    let eligible = if matches!(order, Order::Dig(_) | Order::Reclaim(_)) {
        ids.iter()
            .filter(|&&id| {
                scene.sim.units.get(id).is_some_and(|u| {
                    matches!(u.kind, RangeUnitKind::Crawler | RangeUnitKind::Commander)
                })
            })
            .count()
    } else if order == Order::Move {
        ids.iter()
            .filter(|&&id| {
                scene
                    .sim
                    .units
                    .get(id)
                    .is_some_and(|u| !u.kind.emplacement())
            })
            .count()
    } else {
        ids.len()
    };
    let autonomous = scene.sim.battle.autonomous;
    let diggers: Vec<_> = if dig {
        ids.iter()
            .copied()
            .filter(|&id| {
                scene.sim.units.get(id).is_some_and(|u| {
                    matches!(u.kind, RangeUnitKind::Crawler | RangeUnitKind::Commander)
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let issue = if want_queue {
        queue_battle_group_order
    } else {
        issue_battle_group_order
    };
    let accepted = issue(
        &mut scene.sim,
        if dig { &diggers } else { ids },
        order,
        if dig { None } else { Some([hit[0], hit[2]]) },
    );
    if accepted > 0 {
        if let Some(p) = panel.as_deref_mut() {
            p.script.clear();
        }
    }
    if accepted > 0
        && fire
        && ids
            .iter()
            .all(|&id| scene.sim.units[id].kind == RangeUnitKind::NuclearSilo)
    {
        if let Some(p) = panel.as_deref_mut() {
            p.ground_fire = false;
        }
    }
    if eligible == 0 && order == Order::Move {
        scene.notice = "В выделении нет подвижных юнитов".into();
    } else if accepted == eligible && accepted > 0 && dig {
        scene.notice = if salvage {
            "Краулер: выбранный обломок, затем соседние кучи и выгрузка"
        } else {
            "Краулер: бурение"
        }
        .into();
    } else if accepted == eligible && accepted > 0 {
        if autonomous && !scene.sim.battle.autonomous {
            scene.notice =
                "Ручное управление: союзный ИИ передал вам управление. ЛКМ — выбор, ПКМ — приказ."
                    .into();
        } else {
            scene.notice.clear();
        }
    } else if accepted > 0 {
        scene.notice = format!("Приказ получили {accepted} из {eligible} юнитов");
    } else if fire
        && ids
            .iter()
            .all(|&id| scene.sim.units[id].kind == RangeUnitKind::NuclearSilo)
    {
        scene.notice = "Шахта не готова или точка вне радиуса запуска".into();
    } else {
        scene.notice = "Приказ недоступен: проверьте фазу боя и состояние отряда".into();
    }
}

// Bevy injects each resource independently into this system.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn input(
    pilot: Option<Res<pilot::Pilot>>,
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    mut panel: Option<ResMut<panel::Panel>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut wheel: MessageReader<MouseWheel>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &GlobalTransform), With<GasCamera>>,
    overrides: Option<Res<knobs::Overrides>>,
    streaming: Option<Res<streaming::Streaming>>,
    laboratory: Option<Res<laboratory::Laboratory>>,
    catalog: Option<Res<construction::Catalog>>,
    sections: Query<&fragments::PolygonSection>,
    (mut commands, time, menu, mut groups, mut group_state, rail_planner): (
        Commands,
        Option<Res<Time>>,
        Option<Res<frontend::Menu>>,
        Option<ResMut<ControlGroups>>,
        Local<ControlGroupInputState>,
        Option<Res<rail::RailPlanner>>,
    ),
) {
    let placing = catalog.as_ref().is_some_and(|c| c.placing())
        || rail_planner.as_ref().is_some_and(|r| r.active);
    if pilot.as_ref().is_some_and(|p| p.active()) {
        edit.camera_drag = false;
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
        wheel.clear();
        return;
    }
    if laboratory.as_ref().is_some_and(|l| l.flying()) {
        edit.camera_drag = false;
        edit.clear_rmb_drag();
        wheel.clear();
        return;
    }
    // A release outside the window can miss `just_released`. Do not keep an
    // old drag alive when the mouse button is no longer held.
    if !mouse.pressed(MouseButton::Left) && !mouse.just_released(MouseButton::Left) {
        edit.drag_start = None;
        edit.drag_current = None;
    }
    if !mouse.pressed(MouseButton::Right) && !mouse.just_released(MouseButton::Right) {
        edit.clear_rmb_drag();
    }
    if edit.layout.is_none() {
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
        wheel.clear();
        return;
    }
    let Ok(window) = windows.single() else {
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
        wheel.clear();
        return;
    };
    if !window.focused {
        edit.camera_drag = false;
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
        edit.previous_cursor = None;
        wheel.clear();
        return;
    }
    if edit
        .rmb_pending
        .is_some_and(|p| p.generation != scene.generation)
    {
        edit.clear_rmb_drag();
    }
    let group_state = &mut *group_state;
    if group_state.generation.is_some_and(|g| g != scene.generation) {
        group_state.fallback = ControlGroups::default();
        group_state.last_recall = None;
        group_state.last_unit_click = None;
        if let Some(ref mut g) = groups {
            **g = ControlGroups::default();
        }
    }
    group_state.generation = Some(scene.generation);
    let stock = knobs::Overrides::default();
    let overrides = overrides.as_deref().unwrap_or(&stock);
    let lab_active = laboratory.as_ref().is_some_and(|l| l.active());
    if !lab_active && !placing && keys.just_pressed(KeyCode::KeyE) {
        if !construction::editing_allowed(&scene.sim, panel.as_deref()) {
            scene.notice = "В бою строительство доступно инженерам и заводам".into();
        } else {
            edit.editing = !edit.editing;
            edit.clear_rmb_drag();
            scene.paused = true;
            scene.repeat = false;
            scene.view = 1;
            scene.notice.clear();
            if edit.editing {
                edit.selected = None;
                edit.pending = Some((
                    scene.sim.config.clone(),
                    edit.layout.as_ref().unwrap().clone(),
                ));
            }
        }
    }
    if !lab_active && keys.just_pressed(KeyCode::Home) {
        if !edit.editing && scene.sim.layout.as_ref().is_some_and(colony_camera::available) {
            colony_camera::select(&mut edit, 0);
        }
        edit.pan = Vec2::ZERO;
        edit.zoom = 1.0;
        scene.view = 1;
    }
    let editor = laboratory.as_ref().is_some_and(|l| l.editor_camera());
    let battle_camera = !lab_active && scene.sim.battle_mode();
    let blocked = panel.as_ref().is_some_and(|p| p.blocked)
        || laboratory
            .as_ref()
            .is_some_and(|l| l.active() && l.camera_ui_blocked());
    let cursor = window.cursor_position();
    if editor {
        if !mouse.pressed(MouseButton::Middle) {
            edit.camera_drag = false;
        }
        if mouse.just_pressed(MouseButton::Middle) {
            edit.camera_drag = !blocked;
        }
    }
    for ev in wheel.read() {
        if blocked {
            continue;
        }
        let y = ev.y
            * if ev.unit == MouseScrollUnit::Pixel {
                0.01
            } else {
                1.0
            };
        let before = edit.zoom;
        let close_zoom = editor || battle_camera;
        let next = (before * (-y * if close_zoom { 0.16 } else { 0.08 }).exp())
            .clamp(if close_zoom { 0.0001 } else { 0.3 }, 32.0);
        // Close battle framing is linear in zoom. The far-map transition is
        // deliberately non-linear, so retain its existing centre when crossing it.
        if (editor || battle_camera && matches!(scene.view, 1 | 6) && before <= 1.0 && next <= 1.0)
            && before > 0.0 && next != before {
            if let (Some(cursor), Ok((camera, gt))) = (cursor, cameras.single()) {
                let viewport = camera.logical_viewport_size()
                    .unwrap_or(Vec2::new(window.width(), window.height()));
                let margins = if editor {
                    laboratory.as_ref().and_then(|lab| lab.viewport_margins(viewport))
                } else {
                    let ui = panel::hud::scale(viewport);
                    Some([72.0 * ui, 238.0 * ui, 0.0, 0.0])
                };
                if let Some((anchor, centre)) = margins.and_then(|m|
                    editor_zoom_focus(&scene.sim, camera, gt, cursor, viewport, m)) {
                    edit.pan_by(editor_zoom_pan(anchor, centre, next / before));
                }
            }
        }
        edit.zoom = next;
    }
    if cursor.is_none() {
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
    }
    if !placing
        && !lab_active
        && !streaming.as_ref().is_some_and(|s| s.loading())
        && !edit.editing
        && scene.sim.battle_mode()
        && !menu.as_ref().is_some_and(|m| m.shown())
        && overrides.editing.is_none()
    {
        let mut publish_resource = false;
        let active_groups: &mut ControlGroups = match groups.as_deref_mut() {
            Some(g) => g,
            None => {
                publish_resource = true;
                &mut group_state.fallback
            }
        };
        for slot in &mut active_groups.0 {
            slot.retain(|&id| {
                scene.sim.units.get(id).is_some_and(|u| u.status.alive) && scene.sim.allied(id)
            });
        }
        let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
        let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
        let pending_build = panel.as_ref().is_some_and(|p| p.construction_kind.is_some());
        for (idx, key) in CONTROL_GROUP_KEYS.into_iter().enumerate() {
            if !keys.just_pressed(key) {
                continue;
            }
            if scene.sim.layout.as_ref().is_some_and(colony_camera::available)
                && colony_camera::shortcut(&keys, idx, !active_groups.0[idx].is_empty(), pending_build)
            {
                colony_camera::select(&mut edit, idx);
                scene.view = 1;
                group_state.last_recall = None;
                keys.clear_just_pressed(key);
                continue;
            }
            if ctrl {
                let mut live = edit.battle_selected_ids(&scene.sim);
                live.sort_unstable();
                live.dedup();
                active_groups.0[idx] = live.clone();
                scene.notice = if live.is_empty() {
                    format!("Группа {} очищена", idx + 1)
                } else {
                    format!("Группа {} · юнитов: {}", idx + 1, live.len())
                };
                keys.clear_just_pressed(key);
                if publish_resource {
                    commands.insert_resource(active_groups.clone());
                }
            } else if !pending_build {
                if !active_groups.0[idx].is_empty() {
                    let members = active_groups.0[idx].clone();
                    edit.select_battle_group(&scene.sim, &members, shift);
                    let now = time
                        .as_ref()
                        .map_or(scene.live_elapsed as f64, |t| t.elapsed_secs_f64());
                    if !shift
                        && group_state
                            .last_recall
                            .is_some_and(|(prev, t0)| prev == idx && (0.0..=0.35).contains(&(now - t0)))
                    {
                        let mut sum = Vec2::ZERO;
                        let mut count = 0usize;
                        for &id in &members {
                            if let Some(u) = scene.sim.units.get(id).filter(|u| u.status.alive) {
                                sum += Vec2::new(
                                    u.motion.pos[0].to_f64_lossy() as f32,
                                    u.motion.pos[2].to_f64_lossy() as f32,
                                );
                                count += 1;
                            }
                        }
                        if count > 0 {
                            let gun_at = scene.sim.gun.at;
                            let map_size = scene.sim.size();
                            edit.pan_to_world(
                                scene.generation,
                                &mut scene.view,
                                sum / count as f32,
                                gun_at,
                                map_size,
                            );
                        }
                        group_state.last_recall = None;
                    } else {
                        group_state.last_recall = Some((idx, now));
                    }
                }
                // Always consume Digit1..9 in battle so empty groups never leak
                // into solo-range camera shortcuts.
                keys.clear_just_pressed(key);
            }
        }
    }
    let Ok((camera, gt)) = cameras.single() else {
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
        return;
    };
    if let (Some(a), Some(b)) = (edit.previous_cursor, cursor) {
        if !blocked && mouse.pressed(MouseButton::Middle) && (!editor || edit.camera_drag) {
            let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
            if shift != editor {
                edit.orbit = (edit.orbit + (b.x - a.x) * 0.006).rem_euclid(std::f32::consts::TAU);
                let range = if editor || battle_camera { 1.5 } else { 0.6 };
                edit.pitch = (edit.pitch + (a.y - b.y) * 0.006).clamp(-range, range);
            } else if let (Ok(ra), Ok(rb)) = (
                camera.viewport_to_world(gt, a),
                camera.viewport_to_world(gt, b),
            ) {
                let d = ra.origin - rb.origin;
                edit.pan_by(Vec2::new(d.x, d.z));
            }
        }
    }
    edit.previous_cursor = cursor;
    if placing {
        edit.hover = None;
        edit.preview = None;
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
        return;
    }
    if laboratory.as_ref().is_some_and(|l| l.active()) {
        edit.hover = None;
        edit.preview = None;
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
        return;
    }
    // Camera controls remain responsive, but picking the old displayed map
    // during a staged replacement must not place/fire into another scene.
    if streaming.as_ref().is_some_and(|s| s.loading()) {
        edit.hover = None;
        edit.preview = None;
        edit.drag_start = None;
        edit.drag_current = None;
        edit.clear_rmb_drag();
        return;
    }
    if scene.sim.battle_mode() {
        edit.selected_units.retain(|&id| {
            scene.sim.units.get(id).is_some_and(|u| u.status.alive) && scene.sim.allied(id)
        });
        if edit.controlled.is_some_and(|id| {
            !scene.sim.units.get(id).is_some_and(|u| u.status.alive) || !scene.sim.allied(id)
        }) {
            edit.controlled = edit.selected_units.first().copied();
            edit.selected = edit.controlled.map(Selection::Unit);
        }
    }
    if !edit.editing {
        edit.hover = None;
        let battle = scene.sim.battle_mode();
        let fire = panel.as_ref().is_some_and(|p| p.ground_fire);
        let additive = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
        let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
        if !battle || fire || blocked {
            edit.clear_rmb_drag();
        } else if edit.rmb_drag_start.is_some() && keys.just_pressed(KeyCode::Escape) {
            edit.clear_rmb_drag();
            keys.clear_just_pressed(KeyCode::Escape);
        }
        if battle && !fire {
            if blocked {
                edit.drag_start = None;
                edit.drag_current = None;
            }
            if mouse.just_pressed(MouseButton::Left) && !blocked {
                edit.drag_start = cursor;
                edit.drag_current = cursor;
            }
            if edit.drag_start.is_some() && mouse.pressed(MouseButton::Left) {
                edit.drag_current = cursor.or(edit.drag_current);
            }
            if mouse.just_released(MouseButton::Left) {
                let start = edit.drag_start.take();
                let end = cursor.or(edit.drag_current.take());
                if let (Some(start), Some(end)) = (start, end) {
                    if start.distance_squared(end) >= 64.0 {
                        group_state.last_unit_click = None;
                        let ids = if alt {
                            battle_units_in_screen_rect_filtered(
                                &scene.sim, camera, gt, start, end, true,
                            )
                        } else {
                            battle_units_in_screen_rect(&scene.sim, camera, gt, start, end)
                        };
                        edit.select_battle_group(&scene.sim, &ids, additive);
                        return;
                    }
                    if !blocked {
                        if let Ok(ray) = camera.viewport_to_world(gt, end) {
                            let now = time
                                .as_ref()
                                .map_or(scene.live_elapsed as f64, |t| t.elapsed_secs_f64());
                            match pick(&scene.sim, ray).and_then(|(_, s)| s) {
                                Some(Selection::Unit(i))
                                    if scene.sim.allied(i) && scene.sim.units[i].status.alive =>
                                {
                                    let clicked_kind = scene.sim.units[i].kind;
                                    let double_clicked = group_state.last_unit_click.is_some_and(
                                        |(_prev_id, prev_kind, t0)| {
                                            prev_kind == clicked_kind
                                                && (0.0..=0.35).contains(&(now - t0))
                                        },
                                    );
                                    if double_clicked {
                                        let mut ids = battle_units_of_kind_on_screen(
                                            &scene.sim,
                                            camera,
                                            gt,
                                            clicked_kind,
                                        );
                                        if !ids.contains(&i) {
                                            ids.push(i);
                                            ids.sort_unstable();
                                        }
                                        edit.select_battle_group(&scene.sim, &ids, additive);
                                        edit.controlled =
                                            Some(i).filter(|id| edit.selected_units.contains(id));
                                        edit.selected = edit.controlled.map(Selection::Unit);
                                        scene.notice =
                                            format!("Выбрано на экране: {}", ids.len());
                                        group_state.last_unit_click = None;
                                    } else {
                                        edit.select_battle_unit(&scene.sim, i, additive);
                                        group_state.last_unit_click = Some((i, clicked_kind, now));
                                    }
                                }
                                Some(enemy @ Selection::Unit(_)) => {
                                    group_state.last_unit_click = None;
                                    edit.selected = Some(enemy);
                                }
                                _ if !additive => {
                                    group_state.last_unit_click = None;
                                    edit.select_battle_group(&scene.sim, &[], false);
                                }
                                _ => {
                                    group_state.last_unit_click = None;
                                }
                            }
                        }
                    }
                }
            }
        } else {
            edit.drag_start = None;
            edit.drag_current = None;
        }
        if battle && !fire && !blocked {
            if edit.rmb_drag_start.is_some()
                && mouse.pressed(MouseButton::Right)
                && !mouse.just_pressed(MouseButton::Right)
            {
                if let Some(c) = cursor {
                    if let Ok(ray) = camera.viewport_to_world(gt, c) {
                        let selected_ids = edit.battle_selected_ids(&scene.sim);
                        if let Some(drag_hit) = pick_rmb_drag_point(&scene.sim, ray, &selected_ids) {
                            edit.rmb_drag_current = Some((c, drag_hit));
                        }
                    }
                }
            }
            if mouse.just_released(MouseButton::Right) && edit.rmb_pending.is_some() {
                let start_opt = edit.rmb_drag_start.take();
                let saved_cur = edit.rmb_drag_current.take();
                let saved_dir = edit.rmb_drag_directive.take();
                let pending_opt = edit.rmb_pending.take();
                if let (Some((start_px, start_hit)), Some(pending)) = (start_opt, pending_opt) {
                    if pending.generation == scene.generation {
                        let selected_ids = edit.battle_selected_ids(&scene.sim);
                        let ctrl = keys.pressed(KeyCode::ControlLeft)
                            || keys.pressed(KeyCode::ControlRight);
                        let shift = keys.pressed(KeyCode::ShiftLeft)
                            || keys.pressed(KeyCode::ShiftRight);
                        let want_queue = pending.queue || (shift && !ctrl);
                        let end_opt = cursor
                            .and_then(|c| {
                                let ray = camera.viewport_to_world(gt, c).ok()?;
                                let hit = pick_rmb_drag_point(&scene.sim, ray, &selected_ids)?;
                                Some((c, hit))
                            })
                            .or(saved_cur);
                        let mut committed_line = false;
                        if let Some((end_px, end_hit)) = end_opt {
                            if rmb_line_drag_active(start_px, start_hit, end_px, end_hit) {
                                let directive = saved_dir.unwrap_or(pending.directive);
                                let eligible_ids =
                                    eligible_line_actors(&scene.sim, &selected_ids, directive);
                                if eligible_ids.len() >= 2 {
                                    let slots = compute_line_front_slots(
                                        &scene.sim,
                                        &eligible_ids,
                                        [start_hit[0], start_hit[2]],
                                        [end_hit[0], end_hit[2]],
                                    );
                                    if slots.len() >= 2 {
                                        use sim_core::blast::battle::{commands::Command, Order};
                                        let midpoint = clamp_formation_xz(
                                            scene.sim.size(),
                                            [
                                                (start_hit[0] + end_hit[0]) / 2,
                                                (start_hit[2] + end_hit[2]) / 2,
                                            ],
                                        );
                                        let accepted = match directive {
                                            RmbDirective::Move => {
                                                if want_queue {
                                                    slots
                                                        .iter()
                                                        .filter(|&&(actor, slot)| {
                                                            scene
                                                                .sim
                                                                .execute_command(
                                                                    Command::QueueOrder {
                                                                        actor,
                                                                        order: Order::Move,
                                                                        destination: Some(slot),
                                                                    },
                                                                )
                                                                .accepted()
                                                        })
                                                        .count()
                                                } else {
                                                    scene.sim.battle_group_move(&slots, midpoint)
                                                }
                                            }
                                            RmbDirective::Dig | RmbDirective::Reclaim => {
                                                let ceil_y = scene.sim.size()[1] as i32 - 1;
                                                slots
                                                    .iter()
                                                    .filter(|&&(actor, slot)| {
                                                        let y = sim_core::blast::motion::floor(
                                                            &scene.sim.world,
                                                            slot[0],
                                                            slot[1],
                                                        )
                                                        .saturating_sub(1)
                                                        .clamp(0, ceil_y);
                                                        let slot3d = [slot[0], y, slot[1]];
                                                        let order =
                                                            if directive == RmbDirective::Reclaim {
                                                                Order::Reclaim(slot3d)
                                                            } else {
                                                                Order::Dig(slot3d)
                                                            };
                                                        if want_queue {
                                                            scene
                                                                .sim
                                                                .execute_command(
                                                                    Command::QueueOrder {
                                                                        actor,
                                                                        order,
                                                                        destination: None,
                                                                    },
                                                                )
                                                                .accepted()
                                                        } else {
                                                            scene
                                                                .sim
                                                                .battle_order(actor, order, None)
                                                        }
                                                    })
                                                    .count()
                                            }
                                        };
                                        if accepted > 0 {
                                            if let Some(panel) = panel.as_mut() {
                                                panel.script.clear();
                                            }
                                            scene.notice = match directive {
                                                RmbDirective::Move => {
                                                    format!("Рубеж назначен · юнитов: {accepted}")
                                                }
                                                RmbDirective::Dig | RmbDirective::Reclaim => {
                                                    format!("Полоса выработки · машин: {accepted}")
                                                }
                                            };
                                        } else {
                                            scene.notice = "Приказ недоступен: проверьте фазу боя и состояние отряда".into();
                                        }
                                        committed_line = true;
                                    }
                                }
                            }
                        }
                        if !committed_line {
                            commit_single_battle_order(
                                &mut scene,
                                panel.as_deref_mut(),
                                &selected_ids,
                                pending.fallback_order,
                                pending.fallback_hit,
                                pending.dig,
                                pending.salvage,
                                false,
                                want_queue,
                            );
                        }
                        if !mouse.just_pressed(MouseButton::Right) {
                            return;
                        }
                    }
                }
            }
        }
        if !blocked {
            if let Some(c) = cursor {
                if let Ok(ray) = camera.viewport_to_world(gt, c) {
                    let initial = pick(&scene.sim, ray);
                    let selected_ids = edit.battle_selected_ids(&scene.sim);
                    let mode = selected_crawler_mode(&scene.sim, &selected_ids,
                        panel.as_ref().map_or(panel::CrawlerMode::Move, |p| p.crawler_mode));
                    let normal_move = battle && mouse.just_pressed(MouseButton::Right) && !fire
                        && !keys.pressed(KeyCode::ControlLeft) && !keys.pressed(KeyCode::ControlRight)
                        && mode == panel::CrawlerMode::Move
                        && panel.as_ref().is_none_or(|p| p.construction_kind.is_none()
                            && !p.electric_support_target);
                    let picked = if normal_move && matches!(initial, Some((_, Some(Selection::Unit(i))))
                        if selected_ids.contains(&i)) {
                        pick_ignoring(&scene.sim, ray, &selected_ids).or(initial)
                    } else { initial };
                    if let Some((hit, selection)) = picked {
                        if !battle && mouse.just_pressed(MouseButton::Left) {
                            edit.selected = selection;
                            if let Some(Selection::Unit(i)) = selection {
                                if scene.sim.allied(i) && scene.sim.units[i].status.alive {
                                    edit.controlled = Some(i);
                                }
                            }
                        }
                        if mouse.just_pressed(MouseButton::Right)
                            || (fire && mouse.just_pressed(MouseButton::Left))
                        {
                            edit.clear_rmb_drag();
                            if battle {
                                let building = panel.as_ref().and_then(|p| p.construction_kind);
                                if !fire && building.is_some() {
                                    if !panel.as_ref().is_some_and(|p| p.sandbox)
                                        && !construction::engineer_selected(&scene.sim, &edit)
                                    {
                                        if let Some(panel) = panel.as_mut() {
                                            panel.construction_kind = None;
                                        }
                                        scene.notice =
                                            "Для строительства выберите своего инженера".into();
                                        return;
                                    }
                                    let kind = building.expect("construction kind");
                                    let queued=keys.pressed(KeyCode::ShiftLeft)||keys.pressed(KeyCode::ShiftRight);
                                    scene.notice = match construction::place_selected_building(&mut scene.sim,&edit,kind,hit,queued) {
                                        Some(_) => "Площадка добавлена в план строительства".into(),
                                        None => "Здесь строить нельзя: место занято, вне карты или исчерпан лимит юнитов".into(),
                                    };
                                    return;
                                }
                                let ids = edit.battle_selected_ids(&scene.sim);
                                if !ids.is_empty() {
                                    use sim_core::blast::battle::Order;
                                    if !fire
                                        && panel.as_ref().is_some_and(|p| p.electric_support_target)
                                    {
                                        if let Some(Selection::Unit(target)) = selection {
                                            let mut accepted = 0;
                                            for &id in &ids {
                                                if scene.sim.units[id].kind
                                                    == RangeUnitKind::LightningTank
                                                    && scene.sim.battle_order(
                                                        id,
                                                        Order::Support(target),
                                                        None,
                                                    )
                                                {
                                                    accepted += 1;
                                                }
                                            }
                                            if accepted > 0 {
                                                if let Some(panel) = panel.as_mut() {
                                                    panel.electric_support_target = false;
                                                }
                                                scene.notice = format!(
                                                    "Поддержку получили {accepted} электротанков"
                                                );
                                            } else {
                                                scene.notice =
                                                    "Выберите другой живой союзный электротанк"
                                                        .into();
                                            }
                                        } else {
                                            scene.notice = "Укажите союзный электротанк ПКМ".into();
                                        }
                                        return;
                                    }
                                    let ctrl = keys.pressed(KeyCode::ControlLeft)
                                        || keys.pressed(KeyCode::ControlRight);
                                    let shift = keys.pressed(KeyCode::ShiftLeft)
                                        || keys.pressed(KeyCode::ShiftRight);
                                    if !fire && !ctrl && mode==panel::CrawlerMode::Move {
                                        if let Some(site)=scene.sim.construction_site_at(hit) {
                                            if let Some(n)=construction::assign_selected_builders_queued(&mut scene.sim,&edit,site,shift).filter(|n|*n>0) {
                                                scene.notice=format!("Продолжить строительство · строителей: {n}");return;
                                            }
                                        }
                                    }
                                    if !fire && !ctrl {
                                        if !shift && issue_colony_direction(&mut scene, &ids, [hit[0], hit[2]]).is_some() {
                                            return;
                                        }
                                        let factories: Vec<_> = ids.iter().copied().filter(|&id| matches!(
                                            scene.sim.units[id].kind,
                                            RangeUnitKind::KilFactoryT1 | RangeUnitKind::KilFactoryT2
                                                | RangeUnitKind::KilFactoryT3 | RangeUnitKind::KilFactoryT4
                                        )).collect();
                                        if !shift && !factories.is_empty() {
                                            let accepted = factories.iter().filter(|&&id|
                                                scene.sim.set_factory_rally(id, [hit[0], hit[2]])).count();
                                            scene.notice = if accepted > 0 {
                                                format!("Точка сбора установлена для заводов: {accepted}")
                                            } else {
                                                "Точку сбора нельзя установить здесь".into()
                                            };
                                            if factories.len() == ids.len() { return; }
                                        }
                                        if let Some(Selection::Unit(target)) = selection {
                                            // Only an ordinary click by a crawler group targets the portal.
                                            // A refusal must not turn into an unrelated move or repair order.
                                            if normal_move && !shift && scene.sim.allied(target)
                                                && scene.sim.units[target].kind == RangeUnitKind::RailLoader
                                                && panel.as_ref().is_none_or(|p| !p.ground_move && !p.ground_patrol)
                                                && ids.iter().all(|&id| scene.sim.units[id].kind == RangeUnitKind::Crawler)
                                            {
                                                let notice = rail::controls::unload_at_loader(&mut scene.sim, &ids, target);
                                                scene.notice = notice;
                                                return;
                                            }
                                            if !shift && scene.sim.allied(target) && scene.sim.units[target].kind == RangeUnitKind::GrebenStorage
                                                && ids.iter().any(|&id| scene.sim.units[id].kind == RangeUnitKind::Crawler) {
                                                let sent = ids.iter().copied().filter(|&id| scene.sim.execute_command(
                                                    sim_core::blast::battle::commands::Command::UnloadCrawler { actor: id, dock: Some(target) }).accepted()).count();
                                                scene.notice = if sent > 0 { format!("На разгрузку в выбранный гребень: {sent}") }
                                                    else { "Разгрузка невозможна: проверьте груз и свободное место на складе".into() };
                                                return;
                                            }
                                            if scene.sim.allied(target) && scene.sim.units[target].status.alive {
                                                let site = scene.sim.unit_construction_site(target);
                                                if let Some(site) = site {
                                                    if ids.iter().any(|&id| scene.sim.can_drone_build(id, site)) {
                                                        scene.sim.set_construction_quota(site, 0);
                                                    }
                                                }
                                                let mut accepted = 0;
                                                for &id in &ids {
                                                    let order = if site.is_some_and(|s| scene.sim.can_commander_build(id, s) || scene.sim.can_drone_build(id, s) || scene.sim.greben_build_admitted(id,s)) {
                                                        site.map(Order::Build)
                                                    } else if scene.sim.can_commander_repair(id, target) {
                                                        Some(Order::Repair(target))
                                                    } else { None };
                                                    if let Some(order) = order {
                                                        let accepted_order=if shift {scene.sim.execute_command(sim_core::blast::battle::commands::Command::QueueOrder{actor:id,order,destination:None}).accepted()}else{scene.sim.battle_order(id,order,None)};
                                                        if accepted_order { accepted += 1; }
                                                    }
                                                }
                                                if accepted > 0 {
                                                    scene.notice = if site.is_some() {
                                                        format!("Строителей направлено на площадку: {accepted}")
                                                    } else {
                                                        format!("Командиров ремонтируют цель: {accepted}")
                                                    };
                                                    return;
                                                }
                                            }
                                        }
                                    }
                                    let salvage = if ctrl {
                                        shift
                                    } else {
                                        mode == panel::CrawlerMode::Reclaim
                                    };
                                    let dig = !fire
                                        && (ctrl || mode != panel::CrawlerMode::Move)
                                        && (salvage
                                            || !ctrl
                                            || !matches!(selection, Some(Selection::Unit(_))))
                                        && ids.iter().any(|&id| {
                                            matches!(scene.sim.units[id].kind, RangeUnitKind::Crawler | RangeUnitKind::Commander)
                                        });
                                    // Pick the actual rendered fragment on the click,
                                    // rather than the ground behind it.
                                    let reclaim_point = if dig && salvage {
                                        let limit = Vec3::from(hit.map(|v| v as f32))
                                            .distance(ray.origin)
                                            + 1.0;
                                        fragments::picking::pick_visible(&scene, ray, limit, &sections)
                                            .and_then(|picked| {
                                                scene
                                                    .sim
                                                    .matter
                                                    .debris
                                                    .fragments
                                                    .iter()
                                                    .find(|f| f.id == picked.id && f.resting)
                                            })
                                            .map(|f| {
                                                [f.position.x, f.position.y, f.position.z]
                                                    .map(fx::Fx::to_int_trunc)
                                            })
                                            .or_else(|| match selection {
                                                Some(Selection::Unit(id))
                                                    if !scene.sim.units[id].status.alive =>
                                                {
                                                    Some(
                                                        scene.sim.units[id]
                                                            .motion
                                                            .pos
                                                            .map(fx::Fx::to_int_trunc),
                                                    )
                                                }
                                                _ => None,
                                            })
                                            .unwrap_or(hit)
                                    } else {
                                        hit
                                    };
                                    let order = if fire {
                                        Order::Ground(hit)
                                    } else if dig && salvage {
                                        Order::Reclaim(reclaim_point)
                                    } else if dig {
                                        Order::Dig(hit)
                                    } else if let Some(Selection::Unit(enemy)) = selection {
                                        if scene.sim.allied(enemy) {
                                            if !scene.sim.units[enemy].status.alive {
                                                return;
                                            }
                                            Order::Move
                                        } else {
                                            Order::Attack(enemy)
                                        }
                                    } else {
                                        Order::Move
                                    };
                                    if scene.sim.battle.phase
                                        == sim_core::blast::battle::Phase::Setup
                                        && !matches!(
                                            order,
                                            Order::Move
                                                | Order::Hold
                                                | Order::Dig(_)
                                                | Order::Reclaim(_)
                                        )
                                    {
                                        scene.notice = if dig {
                                            "Для добычи сначала начните бой или свободное управление."
                                        } else {
                                            "Стрельба выключена: сначала нажмите «Начать бой»."
                                        }.into();
                                        return;
                                    }
                                    let eligible =
                                        if matches!(order, Order::Dig(_) | Order::Reclaim(_)) {
                                            ids.iter()
                                                .filter(|&&id| {
                                                    matches!(scene.sim.units[id].kind, RangeUnitKind::Crawler | RangeUnitKind::Commander)
                                                })
                                                .count()
                                        } else if order == Order::Move {
                                            ids.iter()
                                                .filter(|&&id| {
                                                    scene
                                                        .sim
                                                        .units
                                                        .get(id)
                                                        .is_some_and(|u| !u.kind.emplacement())
                                                })
                                                .count()
                                        } else {
                                            ids.len()
                                        };
                                    let want_queue = shift && !ctrl;
                                    let can_defer_until_release = !fire
                                        && eligible >= 2
                                        && matches!(
                                            order,
                                            Order::Move | Order::Dig(_) | Order::Reclaim(_)
                                        )
                                        && mouse.pressed(MouseButton::Right)
                                        && !mouse.just_released(MouseButton::Right);
                                    if can_defer_until_release {
                                        let directive = match order {
                                            Order::Dig(_) => RmbDirective::Dig,
                                            Order::Reclaim(_) => RmbDirective::Reclaim,
                                            _ => RmbDirective::Move,
                                        };
                                        edit.rmb_drag_start = Some((c, hit));
                                        edit.rmb_drag_current = Some((c, hit));
                                        edit.rmb_drag_directive = Some(directive);
                                        edit.rmb_pending = Some(RmbPendingOrder {
                                            generation: scene.generation,
                                            directive,
                                            fallback_order: order,
                                            fallback_hit: hit,
                                            dig,
                                            salvage,
                                            queue: want_queue,
                                        });
                                        return;
                                    }
                                    commit_single_battle_order(
                                        &mut scene,
                                        panel.as_deref_mut(),
                                        &ids,
                                        order,
                                        hit,
                                        dig,
                                        salvage,
                                        fire,
                                        want_queue,
                                    );
                                } else {
                                    scene.notice =
                                        "Сначала выделите своих юнитов левой кнопкой".into();
                                }
                                return;
                            }
                            scene.sim.control();
                            scene.paused = false;
                            if fire {
                                if !scene.sim.order_ground_fire(hit) {
                                    scene.notice = "Орудие ещё занято".into();
                                }
                            } else if let Some(Selection::Unit(id)) = selection {
                                scene.sim.order_attack(id);
                                edit.selected = selection;
                            } else if !scene.sim.order_move([hit[0], hit[2]]) {
                                scene.notice = "Нет проезда к этой точке".into();
                            }
                        }
                    }
                }
            }
        }
        return;
    }
    edit.drag_start = None;
    edit.drag_current = None;
    edit.clear_rmb_drag();
    for (key, tool) in [
        (KeyCode::Digit1, Tool::Select),
        (KeyCode::Digit2, Tool::Tank),
        (KeyCode::Digit3, Tool::Strider),
        (KeyCode::Digit4, Tool::Concrete),
        (KeyCode::Digit5, Tool::Steel),
        (KeyCode::Digit6, Tool::Earth),
        (KeyCode::Digit7, Tool::Aim),
        (KeyCode::Digit8, Tool::Shield),
    ] {
        if keys.just_pressed(key) {
            edit.tool = tool;
            scene.notice.clear();
        }
    }
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    if !ctrl && keys.just_pressed(KeyCode::KeyQ) {
        edit.rotate = !edit.rotate;
        keys.clear_just_pressed(KeyCode::KeyQ);
    }
    let cfg = knobs::effective_config(
        scene.energy,
        scene.anni,
        scene.power,
        scene.sim.config.delivery,
        overrides,
    );
    if ctrl && (keys.just_pressed(KeyCode::KeyZ) || keys.just_pressed(KeyCode::KeyY)) {
        let redo = keys.just_pressed(KeyCode::KeyY);
        if let Err(e) = edit.undo(cfg, redo) {
            scene.notice = e;
        }
        return;
    }
    if keys.just_pressed(KeyCode::F6) {
        let path = if edit.studio.active { "out/map-studio.ron" } else { "out/range-layout.ron" };
        let result = edit.layout.as_ref().unwrap().to_ron().and_then(|text| {
            std::fs::create_dir_all("out")
                .and_then(|_| std::fs::write(path, text))
                .map_err(|e| e.to_string())
        });
        scene.notice = match result {
            Ok(()) => {
                scene.layout_file = Some(path.into());
                format!("Сохранено: {path}")
            }
            Err(e) => format!("Ошибка сохранения: {e}"),
        };
    }
    let mut next = edit.layout.as_ref().unwrap().clone();
    if keys.just_pressed(KeyCode::Delete) {
        if let Some(s) = edit.selected {
            remove(&mut next, s);
            edit.selected = None;
        } else {
            return;
        }
    } else {
        if blocked {
            edit.hover = None;
            return;
        }
        let Some(c) = cursor else {
            edit.hover = None;
            return;
        };
        let Ok(ray) = camera.viewport_to_world(gt, c) else {
            return;
        };
        // Placement uses the existing flat test pad, not the top of a wall.
        let t = (scene.sim.ground_level() as f32 - ray.origin.y) / ray.direction.y;
        let p = ray.origin + *ray.direction * t;
        let point = pick(&scene.sim, ray).map_or(p, |(hit, _)| Vec3::from(hit.map(|v| v as f32)));
        let x = snap(point.x);
        let z = snap(point.z);
        let at = [x, sim_core::blast::motion::floor(&scene.sim.world, x, z), z];
        edit.hover = Some(at);
        let left = mouse.just_pressed(MouseButton::Left);
        let right = mouse.just_pressed(MouseButton::Right);
        if edit.studio.active
            && matches!(
                edit.tool,
                Tool::Studio(StudioTool::Brush(_))
                    | Tool::Studio(StudioTool::Feature(_))
                    | Tool::Studio(StudioTool::Object(_))
            )
        {
            edit.preview = None;
            if right {
                edit.studio_stroke = None;
                edit.tool = Tool::Select;
                return;
            }
            if left {
                edit.studio_stroke = Some([x, z]);
                return;
            }
            if mouse.just_released(MouseButton::Left) {
                if let Some(from) = edit.studio_stroke.take() {
                    let result = edit.apply_studio(from, [x, z], cfg.clone());
                    scene.notice = match result {
                        Ok(()) => String::new(),
                        Err(error) => format!("Правка карты отклонена: {error}"),
                    };
                }
            }
            return;
        }
        if right && edit.tool != Tool::Select {
            edit.tool = Tool::Select;
            edit.preview = None;
            return;
        }
        if left && edit.tool == Tool::Select {
            edit.selected = pick(&scene.sim, ray).and_then(|(_, s)| s);
            edit.preview = None;
            return;
        }
        edit.preview(at, scene.sim.shield_tuning().default_radius);
        if !left && !right {
            return;
        }
        if left && edit.tool == Tool::Aim {
            let Some((hit, _)) = pick(&scene.sim, ray) else {
                return;
            };
            next.target = hit;
            next.airburst_on_target = false;
        } else if let Some(preview) = &edit.preview {
            if preview.issue.is_some() {
                return;
            }
            // The exact checked proposal under the cursor is committed.
            next = preview.next.clone();
        } else {
            return;
        }
    }

    // Classic additions stay on prepared pads. Map Studio validates its units
    // against the authored heightfield and permits editing the whole map.
    let result = edit.commit(next, cfg);
    scene.notice = match result {
        Ok(()) => String::new(),
        Err(e) => format!("Размещение отклонено: {e}"),
    };
}

/// Prefer a same-sector route; otherwise use its clear perimeter rather than
/// copying a route from the original firing pad on the other side of the map.
pub fn sector_patrol(layout: &RangeLayout, id: usize) -> Option<Vec<[i32; 2]>> {
    let unit = layout.units.get(id)?;
    let zone = layout
        .zones
        .iter()
        .find(|z| z.contains([unit.at[0], unit.at[2]], 0))?;
    if let Some(p) = layout.course.as_ref()?.patrols.iter().find(|p| {
        layout.units[p.unit].kind == unit.kind && p.points.iter().all(|p| zone.contains(*p, 32))
    }) {
        return Some(p.points.clone());
    }
    // Leave room for the stock body and its turn at the prepared boundary.
    let lo = zone.min.map(|v| v + 48);
    let hi = zone.max.map(|v| v - 48);
    Some(vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]])
}

/// A dashed line laid along the ground between two ground points with a subtle
/// dark shadow backing and denser 68% duty cycle so routes and rally lines stay
/// crisp over both sunlit sand and grass (P-25, P2-10).
fn ground_dash(
    giz: &mut Gizmos,
    sim: &BlastRange,
    a: [i32; 2],
    b: [i32; 2],
    lift: f32,
    colour: Color,
) {
    let dx = (b[0] - a[0]) as f32;
    let dz = (b[1] - a[1]) as f32;
    let periods = (Vec2::new(dx, dz).length() / 8.0).ceil().max(1.0) as i32;
    let point = |t: f32| {
        let x = a[0] as f32 + dx * t;
        let z = a[1] as f32 + dz * t;
        Vec3::new(
            x,
            sim_core::blast::motion::floor(&sim.world, x.round() as i32, z.round() as i32) as f32
                + lift,
            z,
        )
    };
    let shadow = Color::srgba(0.010, 0.024, 0.040, 0.52 * colour.to_linear().alpha);
    for k in 0..periods {
        let t0 = k as f32 / periods as f32;
        let t1 = ((k as f32 + 0.68) / periods as f32).min(1.0);
        let p0 = point(t0);
        let p1 = point(t1);
        giz.line(p0 - Vec3::Y * 0.16, p1 - Vec3::Y * 0.16, shadow);
        giz.line(p0, p1, colour);
    }
}
#[path = "workbench/ranges.rs"]
mod ranges;
/// The range marker follows dug ground but does not climb tree crowns or
/// walls. It is a distance guide; solid cover still blocks a shot.
fn ground_range(giz: &mut Gizmos, sim: &BlastRange, at: [i32; 2], radius: i32, colour: Color) {
    ground_range_arc(
        giz,
        sim,
        ranges::Arc {
            circle: ranges::Circle {
                centre: Vec2::new(at[0] as f32, at[1] as f32),
                radius: radius as f32,
            },
            start: 0.0,
            end: std::f32::consts::TAU,
        },
        colour,
    );
}
fn ground_range_arc(giz: &mut Gizmos, sim: &BlastRange, arc: ranges::Arc, colour: Color) {
    let mut previous = None;
    let segments = ((arc.end - arc.start) * 64.0 / std::f32::consts::TAU)
        .ceil()
        .max(1.0) as usize;
    for i in 0..=segments {
        let angle = arc.start + (arc.end - arc.start) * i as f32 / segments as f32;
        let point = arc.circle.centre + Vec2::from_angle(angle) * arc.circle.radius;
        let x = point.x.round() as i32;
        let z = point.y.round() as i32;
        let next = if x >= 0 && z >= 0 && x < sim.size()[0] as i32 && z < sim.size()[2] as i32 {
            let natural = natural_ground(sim.layout.as_ref(), x, z);
            let floor = sim_core::blast::motion::floor(&sim.world, x, z).min(natural);
            Some(Vec3::new(x as f32, floor as f32 + 0.7, z as f32))
        } else {
            None
        };
        if let (Some(a), Some(b)) = (previous, next) {
            giz.line(a, b, colour);
        }
        previous = next;
    }
}
fn bounds(giz: &mut Gizmos, min: Vec3, max: Vec3, color: Color) {
    giz.cube(
        Transform::from_translation((min + max) * 0.5).with_scale(max - min),
        color,
    );
}
fn shield_field(giz: &mut Gizmos, centre: Vec3, radius: f32, charge: f32, tick: u32, eye: Vec3) {
    let facing = (eye - centre).normalize_or_zero();
    let phase = tick as f32 * 0.055;
    for (band, (u, v)) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)]
        .into_iter()
        .enumerate()
    {
        let mut previous = None;
        for i in 0..=72 {
            let angle = i as f32 * std::f32::consts::TAU / 72.0;
            let ripple = 1.0
                + 0.012
                    * (angle * 7.0 + phase + band as f32).sin()
                    * (angle * 11.0 - phase * 0.7).sin();
            let point = centre + (u * angle.cos() + v * angle.sin()) * radius * ripple;
            if let Some(prev) = previous {
                if (i + band * 13) % 19 != 0 {
                    let front = ((point - centre).dot(facing) * 0.5 / radius + 0.5).clamp(0.0, 1.0);
                    let flow = 0.75 + 0.25 * (angle * 5.0 + phase + band as f32).sin();
                    let alpha = (0.08 + front * (0.18 + charge * 0.35)) * flow;
                    giz.line(prev, point, Color::srgba(0.32, 0.73, 1.0, alpha));
                }
            }
            previous = Some(point);
        }
    }
}
/// The attack radius and the independent 23 dm chassis marker are 3D
/// gizmos. Disabling a UI camera or just the ranges toggle misses the latter.
struct GunGuides {
    attack_range: bool,
    hull_and_orders: bool,
}

fn gun_guides(policy: CaptureGuides, physical: bool, armed: bool, ranges: bool, editing: bool) -> GunGuides {
    let visible = physical && !policy.hide_tactical;
    GunGuides {
        attack_range: visible && armed && ranges,
        hull_and_orders: visible && !editing,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn overlay(
    _spatial: Option<Res<spatial_ui::State>>,
    guides: Option<Res<CaptureGuides>>,
    pilot: Option<Res<pilot::Pilot>>,
    geometry: Option<Res<PolygonModels>>,
    lab: Option<Res<laboratory::Laboratory>>,
    mut giz: Gizmos,
    scene: Res<Scene>,
    edit: Res<Workshop>,
    art: Res<WitnessArt>,
    panel: Res<panel::Panel>,
    mut flashes: ResMut<ShieldFlashes>,
    camera: Query<&Transform, With<EditorCamera>>,
    mut range_outline: Local<ranges::Outline>,
) {
    let pilot_active = pilot.as_ref().is_some_and(|p| p.active());
    let policy = guides.as_deref().copied().unwrap_or_default();
    let gun = gun_guides(
        policy,
        !pilot_active && scene.sim.physical_gun(),
        scene.sim.gun.status.alive && scene.sim.gun.status.weapon,
        panel.ranges,
        edit.editing,
    );
    let inspect = !pilot_active && CaptureGuides::inspections_visible(guides);
    let wireframe_shields = geometry.is_some_and(|g| !g.0)
        || lab.as_ref().is_some_and(|l| l.metric_mode() != 0);
    let flat = Quat::from_rotation_arc(Vec3::Z, Vec3::Y);
    if !pilot_active {
        if let Some((m, progress)) = scene.sim.expedition() {
            let home = progress.ticks == m.ticks();
            let base = scene.sim.units[m.base].at;
            let centre = if home { [base[0], base[2]] } else { m.site };
            let radius = if home { m.home_radius } else { m.contest_radius };
            ground_range(&mut giz, &scene.sim, centre, radius, panel::theme::AMBER);
        }
        if let Some((point, radius)) = panel.mission.as_ref().and_then(panel::MissionRun::waypoint) {
            ground_range(
                &mut giz,
                &scene.sim,
                point,
                radius,
                Color::srgb(1.0, 0.83, 0.25),
            );
        }
    }
    if inspect && scene.sim.battle_mode() {
        // Show the exact parking positions used by hauling, rather than an
        // approximate marker at the building centre. Only selected crawlers
        // expose them, keeping large battles uncluttered.
        let selected_crawlers: Vec<_> = edit.battle_selected_ids(&scene.sim).into_iter()
            .filter(|&id| scene.sim.units.get(id).is_some_and(|u| u.status.alive && u.kind == RangeUnitKind::Crawler))
            .collect();
        if !selected_crawlers.is_empty() {
            for (dock_id, dock) in scene.sim.units.iter().enumerate() {
                if !scene.sim.allied(dock_id) { continue; }
                let Some(bays) = scene.sim.greben_crawler_bays(dock_id) else { continue; };
                let forward = Vec3::new(dock.pose.x.x.to_f64_lossy() as f32, 0.0, dock.pose.x.z.to_f64_lossy() as f32);
                let side = Vec3::new(-forward.z, 0.0, forward.x);
                for bay in bays {
                    let assigned = selected_crawlers.iter().any(|&id| scene.sim.crawler_unloading_bay(id) == Some((dock_id, bay)));
                    let color = if assigned { Color::srgb(1.0, 0.78, 0.2) } else { Color::srgb(0.15, 0.95, 1.0) };
                    let y = sim_core::blast::motion::floor(&scene.sim.world, bay[0], bay[1]) as f32 + 1.5;
                    let p = Vec3::new(bay[0] as f32, y, bay[1] as f32);
                    let corners = [p - forward * 72.0 - side * 38.0, p + forward * 72.0 - side * 38.0,
                        p + forward * 72.0 + side * 38.0, p - forward * 72.0 + side * 38.0];
                    for n in 0..4 { giz.line(corners[n], corners[(n + 1) % 4], color); }
                    giz.line(p - forward * 35.0, p + forward * 35.0, color);
                    giz.line(p + forward * 35.0, p + forward * 16.0 + side * 14.0, color);
                    giz.line(p + forward * 35.0, p + forward * 16.0 - side * 14.0, color);
                    giz.line(p, p + Vec3::Y * 30.0, color);
                    giz.circle(Isometry3d::new(p + Vec3::Y * 30.0, flat), 5.0, color);
                }
            }
        }
        let mut selected_ranges = Vec::new();
        let mut route_groups = std::collections::BTreeSet::new();
        let mut route_segments = 0usize;
        let mut rally_count = 0usize;
        for (i, u) in scene.sim.units.iter().enumerate() {
            if !u.status.alive {
                continue;
            }
            let p = Vec3::from(u.motion.pos.map(|v| v.to_f64_lossy() as f32));
            let color = if scene.sim.allied(i) {
                Color::srgba(0.55, 0.85, 0.91, 0.78)
            } else {
                Color::srgba(1.0, 0.39, 0.30, 0.86)
            };
            let radius = (u.body.vol.nx.max(u.body.vol.nz) as f32 * u.body.mm as f32
                / voxel::unit::WORLD_MM as f32
                * 0.6)
                .max(24.0);
            let selected = edit.selected_units.contains(&i)
                || (edit.selected_units.is_empty() && edit.controlled == Some(i));
            if selected && (edit.editing || !scene.sim.battle_mode()) {
                let (lo,hi)=u.bounds();
                let centre=Vec3::new((lo[0]+hi[0]) as f32*0.5,p.y+0.8,(lo[2]+hi[2]) as f32*0.5);
                let marker=radius.min(72.);
                for (x,z) in [(-1.,-1.),(-1.,1.),(1.,-1.),(1.,1.)] {
                    let corner=centre+Vec3::new(x*marker,0.,z*marker);
                    giz.line(corner,corner-Vec3::new(x*14.,0.,0.),color);
                    giz.line(corner,corner-Vec3::new(0.,0.,z*14.),color);
                }
            }
            if panel.ranges && selected && u.status.weapon {
                let reach = scene.sim.battle_attack_range(i).unwrap_or(0);
                if scene.sim.allied(i) {
                    selected_ranges.push(ranges::Circle {
                        centre: Vec2::new(p.x, p.z),
                        radius: reach as f32,
                    });
                } else {
                    ground_range(
                        &mut giz,
                        &scene.sim,
                        [u.at[0], u.at[2]],
                        reach,
                        Color::srgba(1.0, 0.48, 0.25, 0.38),
                    );
                }
            }
            if selected {
                let marker = scene.sim.local_colony_marker(i)
                    .filter(|_| !scene.sim.local_colony_root_lost());
                if let Some([x, z]) = marker.or_else(|| scene.sim.factory_rally(i)).filter(|_| rally_count < 16) {
                    rally_count += 1;
                    let goal = Vec3::new(x as f32,
                        sim_core::blast::motion::floor(&scene.sim.world, x, z) as f32 + 1.0,
                        z as f32);
                    let rally_color = if marker.is_some() {
                        panel::theme::CYAN.with_alpha(0.96)
                    } else {
                        panel::theme::AMBER.with_alpha(0.96)
                    };
                    if marker.is_none() {
                        ground_dash(&mut giz, &scene.sim, [u.at[0], u.at[2]], [x, z], 1.05, rally_color);
                    }
                    giz.circle(Isometry3d::new(goal, flat), 12.0, rally_color);
                    giz.line(goal, goal + Vec3::Y * 28.0, rally_color);
                    giz.line(goal + Vec3::Y * 28.0, goal + Vec3::new(12.0, 23.0, 0.0), rally_color);
                    giz.line(goal + Vec3::new(12.0, 23.0, 0.0), goal + Vec3::Y * 18.0, rally_color);
                }
                if panel.ranges && scene.sim.allied(i)
                    && matches!(u.kind, RangeUnitKind::GrebenStorage | RangeUnitKind::Base)
                    && scene.sim.supply_radius() > 0 {
                    ground_range(&mut giz, &scene.sim, [u.at[0], u.at[2]],
                        scene.sim.supply_radius() as i32, Color::srgba(0.3, 1.0, 0.45, 0.55));
                }
                if panel.ranges && scene.sim.allied(i) && u.kind == RangeUnitKind::KupelT4 {
                    use sim_core::blast::economy::construction::{KUPEL_REFINE_REACH, KUPEL_SINTER_REACH};
                    ground_range(&mut giz, &scene.sim, [u.at[0], u.at[2]],
                        KUPEL_SINTER_REACH as i32, Color::srgba(1.0, 0.76, 0.28, 0.50));
                    ground_range(&mut giz, &scene.sim, [u.at[0], u.at[2]],
                        KUPEL_REFINE_REACH as i32, Color::srgba(0.36, 0.96, 0.88, 0.34));
                }
            }
            if selected && scene.sim.allied(i) {
                let route_color = panel::theme::CYAN.with_alpha(0.64);
                let mut from = [u.at[0], u.at[2]];
                let destination = u.motion.path.last().copied();
                let unique = destination.is_some_and(|end| route_groups.len()<32 && route_groups.insert(
                    (from[0].div_euclid(256),from[1].div_euclid(256),end[0].div_euclid(128),end[1].div_euclid(128))));
                let rem: Vec<[i32; 2]> = u.motion.path.iter().skip(u.motion.cursor).take(if unique {16}else{0}).copied().collect();
                for (idx, &to) in rem.iter().enumerate() {
                    if route_segments >= 128 { break; }
                    route_segments += 1;
                    ground_dash(&mut giz, &scene.sim, from, to, 0.95, route_color);
                    let wy = sim_core::blast::motion::floor(&scene.sim.world, to[0], to[1]) as f32 + 1.0;
                    let wp = Vec3::new(to[0] as f32, wy, to[1] as f32);
                    if idx + 1 == rem.len() && destination == Some(to) {
                        giz.circle(Isometry3d::new(wp, flat), 9.0, panel::theme::CYAN);
                    }
                    // Optical waypoint diamond marker ◇ (ref_3_clean_hud & ref_7_styleguide).
                    let d = 5.5;
                    giz.line(wp + Vec3::new(0., 0., -d), wp + Vec3::new(d, 0., 0.), panel::theme::CYAN);
                    giz.line(wp + Vec3::new(d, 0., 0.), wp + Vec3::new(0., 0., d), panel::theme::CYAN);
                    giz.line(wp + Vec3::new(0., 0., d), wp + Vec3::new(-d, 0., 0.), panel::theme::CYAN);
                    giz.line(wp + Vec3::new(-d, 0., 0.), wp + Vec3::new(0., 0., -d), panel::theme::CYAN);
                    from = to;
                }
                // Red `[ + ]` target lock reticle on enemy targeted by a selected allied unit (ref_3_clean_hud).
                if let Some(target_id) = scene.sim.battle.actors.get(i).and_then(|a| a.target) {
                    if let Some(foe) = scene.sim.units.get(target_id).filter(|f| f.status.alive && !scene.sim.allied(target_id)) {
                        let (flo, fhi) = foe.bounds();
                        let fc = Vec3::new(
                            (flo[0] + fhi[0]) as f32 * 0.5,
                            flo[1] as f32 + 1.2,
                            (flo[2] + fhi[2]) as f32 * 0.5,
                        );
                        let ext = (((fhi[0] - flo[0]).max(fhi[2] - flo[2])) as f32 * 0.62).clamp(20.0, 64.0);
                        let leg = (ext * 0.34).max(7.0);
                        let lock_ink = panel::theme::DANGER;
                        for (sx, sz) in [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.)] {
                            let c = fc + Vec3::new(sx * ext, 0., sz * ext);
                            giz.line(c, c - Vec3::new(sx * leg, 0., 0.), lock_ink);
                            giz.line(c, c - Vec3::new(0., 0., sz * leg), lock_ink);
                        }
                        giz.line(fc - Vec3::X * 7.0, fc + Vec3::X * 7.0, lock_ink.with_alpha(0.85));
                        giz.line(fc - Vec3::Z * 7.0, fc + Vec3::Z * 7.0, lock_ink.with_alpha(0.85));
                    }
                }
            }
        }
        for &arc in range_outline.update(selected_ranges) {
            ground_range_arc(
                &mut giz,
                &scene.sim,
                arc,
                Color::srgba(0.48, 0.9, 1.0, 0.38),
            );
        }
        if !edit.editing {
            if let (Some((start_px, start_hit)), Some((cur_px, cur_hit))) =
                (edit.rmb_drag_start, edit.rmb_drag_current)
            {
                if rmb_line_drag_active(start_px, start_hit, cur_px, cur_hit) {
                    let selected_ids = edit.battle_selected_ids(&scene.sim);
                    let directive = edit.active_rmb_directive(&scene.sim, panel.crawler_mode);
                    let eligible_ids = eligible_line_actors(&scene.sim, &selected_ids, directive);
                    if eligible_ids.len() >= 2 {
                        let start_xz = [start_hit[0], start_hit[2]];
                        let cur_xz = [cur_hit[0], cur_hit[2]];
                        let slots = compute_line_front_slots(
                            &scene.sim,
                            &eligible_ids,
                            start_xz,
                            cur_xz,
                        );
                        if slots.len() >= 2 {
                            let ink = match directive {
                                RmbDirective::Move => panel::theme::CYAN,
                                RmbDirective::Dig | RmbDirective::Reclaim => panel::theme::AMBER,
                            };
                            ground_dash(
                                &mut giz,
                                &scene.sim,
                                start_xz,
                                cur_xz,
                                1.25,
                                ink.with_alpha(0.95),
                            );
                            let fwd2 =
                                line_front_heading(&scene.sim, &eligible_ids, start_xz, cur_xz);
                            let fwd3 = Vec3::new(fwd2.x, 0.0, fwd2.y);
                            let side3 = Vec3::new(-fwd2.y, 0.0, fwd2.x);
                            for &(_actor, slot) in slots.iter().take(64) {
                                let sy = sim_core::blast::motion::floor(
                                    &scene.sim.world,
                                    slot[0],
                                    slot[1],
                                ) as f32
                                    + 1.15;
                                let sp = Vec3::new(slot[0] as f32, sy, slot[1] as f32);
                                giz.circle(Isometry3d::new(sp, flat), 10.5, ink);
                                let d = 6.0;
                                giz.line(
                                    sp + Vec3::new(0.0, 0.0, -d),
                                    sp + Vec3::new(d, 0.0, 0.0),
                                    ink,
                                );
                                giz.line(
                                    sp + Vec3::new(d, 0.0, 0.0),
                                    sp + Vec3::new(0.0, 0.0, d),
                                    ink,
                                );
                                giz.line(
                                    sp + Vec3::new(0.0, 0.0, d),
                                    sp + Vec3::new(-d, 0.0, 0.0),
                                    ink,
                                );
                                giz.line(
                                    sp + Vec3::new(-d, 0.0, 0.0),
                                    sp + Vec3::new(0.0, 0.0, -d),
                                    ink,
                                );
                                if fwd3.length_squared() > 0.5 {
                                    giz.line(
                                        sp + fwd3 * 10.5,
                                        sp + fwd3 * 16.5,
                                        ink.with_alpha(0.85),
                                    );
                                }
                            }
                            if fwd3.length_squared() > 0.5 {
                                let mid_xz = clamp_formation_xz(
                                    scene.sim.size(),
                                    [(start_xz[0] + cur_xz[0]) / 2, (start_xz[1] + cur_xz[1]) / 2],
                                );
                                let my = sim_core::blast::motion::floor(
                                    &scene.sim.world,
                                    mid_xz[0],
                                    mid_xz[1],
                                ) as f32
                                    + 1.35;
                                let mp = Vec3::new(mid_xz[0] as f32, my, mid_xz[1] as f32);
                                let tip = mp + fwd3 * 28.0;
                                giz.line(mp, tip, ink);
                                giz.line(tip, tip - fwd3 * 10.0 + side3 * 7.5, ink);
                                giz.line(tip, tip - fwd3 * 10.0 - side3 * 7.5, ink);
                            }
                        }
                    }
                }
            }
        }
    } else if gun.attack_range {
        // Unit-target admission uses this same SIM-owned tactical radius.
        ground_range(
            &mut giz,
            &scene.sim,
            [scene.sim.gun.at[0], scene.sim.gun.at[2]],
            scene.sim.gun_attack_range(),
            Color::srgba(0.48, 0.9, 1.0, 0.38),
        );
    }
    // Real 3D holographic domes render live shields in modern view (`model_atlas::FieldShieldDome`);
    // restrict wireframe Gizmos rings to selected shields/units, editor placement, or Classic/F3 fallback.
    let capacity = scene.sim.shield_tuning().capacity.max(1) as f32;
    let eye = camera
        .single()
        .map_or(Vec3::ZERO, |camera| camera.translation);
    if !pilot_active && !scene.sim.shields.is_empty() {
        let selected_battle_units = if inspect && scene.sim.battle_mode() {
            edit.battle_selected_ids(&scene.sim)
        } else {
            Vec::new()
        };
        for (idx, s) in scene.sim.shields.iter().enumerate() {
            let c = Vec3::from(s.at.map(|v| v as f32));
            let shield_selected = edit.selected == Some(Selection::Shield(idx));
            let unit_selected_inside = selected_battle_units.iter().any(|&uid| {
                scene.sim.units.get(uid).is_some_and(|u| {
                    let up = Vec3::from(u.motion.pos.map(|v| v.to_f64_lossy() as f32));
                    let r = s.radius as f32 + 12.0;
                    Vec2::new(up.x - c.x, up.z - c.z).length_squared() <= r * r
                })
            });
            let draw_wireframe = wireframe_shields || (inspect && (edit.editing || shield_selected));
            let draw_ring = draw_wireframe || unit_selected_inside;
            if !draw_ring {
                continue;
            }
            let (colour, radius) = if s.down > 0 {
                (Color::srgba(0.9, 0.35, 0.25, 0.4), s.radius as f32 * 0.3)
            } else {
                let k = s.charge as f32 / capacity;
                (
                    Color::srgba(0.35 + 0.5 * (1.0 - k), 0.8, 1.0, 0.2 + 0.6 * k),
                    s.radius as f32,
                )
            };
            if draw_wireframe {
                if s.down > 0 {
                    giz.sphere(Isometry3d::from_translation(c), radius, colour)
                        .resolution(24);
                } else {
                    shield_field(
                        &mut giz,
                        c,
                        radius,
                        s.charge as f32 / capacity,
                        scene.sim.tick,
                        eye,
                    );
                }
            }
            giz.circle(Isometry3d::new(c + Vec3::Y * 0.5, flat), radius, colour);
        }
    }
    if flashes.seen != scene.sim.tick {
        if scene.sim.tick < flashes.seen {
            flashes.live.clear();
        }
        flashes.seen = scene.sim.tick;
        for h in &scene.sim.shield_hits {
            if let Some(shield) = scene.sim.shields.get(h.shield) {
                flashes.live.push(ShieldFlash {
                    at: Vec3::from(h.at.map(|v| v as f32)),
                    centre: Vec3::from(shield.at.map(|v| v as f32)),
                    tick: scene.sim.tick,
                    collapsed: h.collapsed,
                });
            }
        }
    }
    if wireframe_shields {
        for flash in &flashes.live {
            let age = scene.sim.tick.saturating_sub(flash.tick);
            let life = if flash.collapsed { 18 } else { 12 };
            if age >= life {
                continue;
            }
            let t = 1.0 - age as f32 / life as f32;
            let normal = (flash.at - flash.centre).normalize_or(Vec3::Y);
            let orientation = Quat::from_rotation_arc(Vec3::Z, normal);
            let glow = if flash.collapsed {
                Color::srgba(1.0, 0.47, 0.23, 0.85 * t)
            } else {
                Color::srgba(0.53, 0.88, 1.0, 0.88 * t)
            };
            giz.sphere(
                Isometry3d::from_translation(flash.at),
                2.0 + 2.5 * (1.0 - t),
                Color::srgba(1.0, 0.96, 0.8, t),
            );
            let wave = 4.0 + (1.0 - t) * 34.0;
            giz.circle(Isometry3d::new(flash.at, orientation), wave, glow);
            giz.circle(
                Isometry3d::new(flash.at, orientation),
                wave * 0.68,
                Color::srgba(0.55, 0.88, 1.0, 0.35 * t),
            );
        }
    }
    flashes.live.retain(|flash| {
        scene.sim.tick.saturating_sub(flash.tick) < if flash.collapsed { 18 } else { 12 }
    });
    // Shield hit effects and objective markers above are not selection UI.
    if !inspect {
        return;
    }
    if gun.hull_and_orders {
        let p = Vec3::from(scene.sim.gun.motion.pos.map(|v| v.to_f64_lossy() as f32));
        giz.circle(
            Isometry3d::new(p + Vec3::Y * 0.5, flat),
            23.0,
            Color::srgb(0.22, 0.85, 0.68),
        );
        // The way the hull will go (P-25): from where it stands through
        // the turn points it has left, a ring at each and at the goal.
        let m = &scene.sim.gun.motion;
        let teal = Color::srgba(0.22, 0.85, 0.68, 0.8);
        let mut from = [m.pos[0].to_int_trunc(), m.pos[2].to_int_trunc()];
        for goal in m.path.iter().skip(m.cursor) {
            ground_dash(&mut giz, &scene.sim, from, *goal, 0.6, teal);
            from = *goal;
        }
        for (i, goal) in m.path.iter().enumerate().skip(m.cursor) {
            let p = Vec3::new(
                goal[0] as f32,
                sim_core::blast::motion::floor(&scene.sim.world, goal[0], goal[1]) as f32 + 0.7,
                goal[1] as f32,
            );
            let last = i + 1 == m.path.len();
            giz.circle(
                Isometry3d::new(p, flat),
                if last { 5.0 } else { 2.0 },
                if last {
                    Color::srgb(0.22, 0.85, 0.68)
                } else {
                    teal
                },
            );
        }
        if let Some(i) = scene.sim.attack {
            if let Some(u) = scene.sim.units.get(i) {
                let p = Vec3::from(u.at.map(|v| v as f32));
                giz.circle(
                    Isometry3d::new(p + Vec3::Y, flat),
                    24.0,
                    Color::srgb(1.0, 0.4, 0.22),
                );
            }
        }
    }
    if !policy.hide_tactical && panel.routes {
        if let Some(c) = scene.sim.layout.as_ref().and_then(|l| l.course.as_ref()) {
            for (j, patrol) in c.patrols.iter().enumerate() {
                for i in 0..patrol.points.len() {
                    let a = patrol.points[i];
                    let b = patrol.points[(i + 1) % patrol.points.len()];
                    ground_dash(
                        &mut giz,
                        &scene.sim,
                        a,
                        b,
                        0.5,
                        if j == 0 {
                            Color::srgba(0.9, 0.68, 0.3, 0.65)
                        } else {
                            Color::srgba(0.36, 0.75, 0.9, 0.65)
                        },
                    );
                }
            }
        }
    }
    if !edit.editing {
        return;
    }

    let Some(layout) = &edit.layout else { return };
    let cyan = Color::srgb(0.3, 0.85, 0.9);
    let (lo, hi) = edit
        .sector()
        .map_or((layout.clear_min, layout.clear_max), |z| (z.min, z.max));
    let corners = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]];
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        giz.line(
            Vec3::new(a[0] as f32, layout.ground_level as f32 + 0.1, a[1] as f32),
            Vec3::new(b[0] as f32, layout.ground_level as f32 + 0.1, b[1] as f32),
            Color::srgba(0.3, 0.65, 0.7, 0.35),
        );
    }
    let flat = Quat::from_rotation_arc(Vec3::Z, Vec3::Y);
    let at = Vec3::from(layout.target.map(|v| v as f32));
    giz.circle(
        Isometry3d::new(at + Vec3::Y * 0.7, flat),
        5.0,
        Color::srgb(1.0, 0.63, 0.25),
    );
    giz.line(
        at - Vec3::X * 8.0,
        at + Vec3::X * 8.0,
        Color::srgb(1.0, 0.63, 0.25),
    );
    if let Some(s) = edit.selected {
        match s {
            Selection::Unit(i) => {
                if let Some(u) = scene.sim.units.get(i) {
                    let lo = Vec3::from(u.world_pos([0; 3]).map(|v| v as f32));
                    bounds(
                        &mut giz,
                        lo,
                        lo + Vec3::new(
                            u.body.vol.nx as f32,
                            u.body.vol.ny as f32,
                            u.body.vol.nz as f32,
                        ),
                        cyan,
                    );
                }
            }
            Selection::Block(i) => {
                if i < layout.blocks.len() {
                    for j in group(layout, i) {
                        let b = &layout.blocks[j];
                        bounds(
                            &mut giz,
                            Vec3::from(b.min.map(|v| v as f32)),
                            Vec3::from(b.max.map(|v| v as f32)),
                            cyan,
                        );
                    }
                }
            }
            Selection::Shield(i) => {
                if let Some(s) = layout.shields.get(i) {
                    giz.sphere(
                        Isometry3d::from_translation(Vec3::from(s.at.map(|v| v as f32))),
                        s.radius as f32,
                        cyan,
                    );
                }
            }
        }
    }
    if edit.studio.active
        && matches!(
            edit.tool,
            Tool::Studio(StudioTool::Brush(_))
                | Tool::Studio(StudioTool::Feature(_))
                | Tool::Studio(StudioTool::Object(_))
        )
    {
        if let Some(at) = edit.hover {
            let radius = match edit.tool {
                Tool::Studio(StudioTool::Object(_)) => 128,
                _ => edit.studio.radius,
            };
            let colour = Color::srgb(0.22, 0.9, 1.0);
            match edit.studio.shape {
                modding::map_studio::BrushShape::Circle => {
                    ground_range(&mut giz, &scene.sim, [at[0], at[2]], radius, colour);
                }
                modding::map_studio::BrushShape::Square => {
                    let corners = [
                        [at[0] - radius, at[2] - radius],
                        [at[0] + radius, at[2] - radius],
                        [at[0] + radius, at[2] + radius],
                        [at[0] - radius, at[2] + radius],
                    ];
                    for i in 0..4 {
                        ground_dash(
                            &mut giz,
                            &scene.sim,
                            corners[i],
                            corners[(i + 1) % 4],
                            0.8,
                            colour,
                        );
                    }
                }
            }
        }
    }
    if edit.hover.is_some() {
        if let Some(preview) = &edit.preview {
            let c = if preview.issue.is_none() {
                Color::srgb(0.22, 1.0, 0.42)
            } else {
                Color::srgb(1.0, 0.18, 0.12)
            };
            match preview.selected {
                Selection::Block(i) => {
                    let ids = if edit.tool == Tool::Select {
                        group(layout, i)
                    } else {
                        vec![i]
                    };
                    for j in ids {
                        let b = &preview.next.blocks[j];
                        bounds(
                            &mut giz,
                            Vec3::from(b.min.map(|v| v as f32)),
                            Vec3::from(b.max.map(|v| v as f32)),
                            c,
                        );
                    }
                }
                Selection::Unit(i) => {
                    let u = &preview.next.units[i];
                    let body = &art.pristine[u.kind.index()];
                    let size =
                        Vec3::new(body.vol.nx as f32, body.vol.ny as f32, body.vol.nz as f32);
                    let lo = Vec3::from(u.at.map(|v| v as f32))
                        - Vec3::new(size.x * 0.5, 0.0, size.z * 0.5);
                    bounds(&mut giz, lo, lo + size, c);
                }
                Selection::Shield(i) => {
                    let s = &preview.next.shields[i];
                    giz.sphere(
                        Isometry3d::from_translation(Vec3::from(s.at.map(|v| v as f32))),
                        s.radius as f32,
                        c,
                    );
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn clean_capture_hides_gun_range_and_independent_chassis_circle() {
        use super::*;
        let play = CaptureGuides::new(false, false);
        let normal = gun_guides(play, true, true, true, false);
        assert!(normal.attack_range && normal.hull_and_orders);
        let no_ranges = gun_guides(play, true, true, false, false);
        assert!(!no_ranges.attack_range && no_ranges.hull_and_orders);
        let editing = gun_guides(play, true, true, true, true);
        assert!(editing.attack_range && !editing.hull_and_orders);
        let unarmed = gun_guides(play, true, false, true, false);
        assert!(!unarmed.attack_range && unarmed.hull_and_orders);
        let absent = gun_guides(play, false, true, true, false);
        assert!(!absent.attack_range && !absent.hull_and_orders);
        for inspect in [false, true] {
            let clean = gun_guides(CaptureGuides::new(true, inspect), true, true, true, false);
            assert!(!clean.attack_range && !clean.hull_and_orders);
        }
    }

    #[test]
    fn crawler_field_opens_as_a_noncombat_economy_scene() {
        use super::*;
        let base =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron")).unwrap();
        let mut edit = Workshop::new(Some(base), false);
        edit.crawler_field(config).unwrap();
        let layout = edit.layout.as_ref().unwrap();
        assert!(layout.battle && layout.economy.is_some());
        assert!(layout.units.iter().all(|u| u.allied));
        assert_eq!(layout.units[0].kind, RangeUnitKind::Crawler);
        assert_eq!(layout.units[1].kind, RangeUnitKind::Base);
        assert!(!layout.initial_debris.is_empty());
        assert_eq!(edit.controlled, Some(0));
        assert!(edit.pending.is_some());
    }
    #[test]
    fn crawler_field_ctrl_right_click_orders_digging_in_free_control() {
        use super::*;
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use sim_core::blast::battle::Order;
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-crawler-field.ron"))
                .unwrap();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron")).unwrap();
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.start_free_control().unwrap();
        let mut workshop = Workshop::new(Some(layout), false);
        workshop.editing = false;
        workshop.controlled = Some(0);
        workshop.selected_units = vec![0];
        let mut app = panel::hud::tests::app_with_scene(sim, workshop);
        app.init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);
        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-320.0, -240.0), Vec2::new(320.0, 240.0)),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(320.0, 300.0, 320.0)
                .looking_at(Vec3::new(320.0, 0.0, 320.0), Vec3::NEG_Z),
        );
        let screen = camera
            .world_to_viewport(&gt, Vec3::new(416.0, 28.0, 248.0))
            .unwrap();
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(1600, 900)
                .with_scale_factor_override(1.0),
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(screen));
        app.world_mut().spawn(window);
        app.world_mut().spawn((camera, gt, GasCamera));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ControlLeft);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        let scene = app.world().resource::<Scene>();
        assert!(
            matches!(scene.sim.battle.actors[0].order, Order::Dig(_)),
            "{}",
            scene.notice
        );
    }
    #[test]
    fn crawler_mode_changes_ordinary_right_click_order() {
        use super::*;
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use sim_core::blast::battle::Order;
        for mode in [
            panel::CrawlerMode::Move,
            panel::CrawlerMode::Reclaim,
            panel::CrawlerMode::Drill,
        ] {
            let layout =
                RangeLayout::from_ron(include_str!("../../../../../data/range-crawler-field.ron"))
                    .unwrap();
            let config =
                ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron"))
                    .unwrap();
            let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
            sim.start_free_control().unwrap();
            let mut workshop = Workshop::new(Some(layout), false);
            workshop.editing = false;
            workshop.controlled = Some(0);
            workshop.selected_units = vec![0];
            let mut app = panel::hud::tests::app_with_scene(sim, workshop);
            app.world_mut().resource_mut::<panel::Panel>().crawler_mode = mode;
            app.world_mut().resource_mut::<panel::Panel>().script =
                modding::range_skirmish::stock(23).unwrap().script;
            app.init_resource::<ButtonInput<MouseButton>>()
                .add_message::<MouseWheel>()
                .add_systems(Update, input);
            let projection = OrthographicProjection {
                area: Rect::from_corners(Vec2::new(-320.0, -240.0), Vec2::new(320.0, 240.0)),
                near: 1.0,
                far: 1200.0,
                ..OrthographicProjection::default_3d()
            };
            let mut camera = Camera::default();
            camera.computed.clip_from_view = projection.get_clip_from_view();
            camera.computed.target_info = Some(RenderTargetInfo {
                physical_size: UVec2::new(1600, 900),
                scale_factor: 1.0,
            });
            let gt = GlobalTransform::from(
                Transform::from_xyz(320.0, 300.0, 320.0)
                    .looking_at(Vec3::new(320.0, 0.0, 320.0), Vec3::NEG_Z),
            );
            let screen = camera
                .world_to_viewport(&gt, Vec3::new(416.0, 28.0, 248.0))
                .unwrap();
            let mut window = Window {
                resolution: bevy::window::WindowResolution::new(1600, 900)
                    .with_scale_factor_override(1.0),
                focused: true,
                ..default()
            };
            window.set_cursor_position(Some(screen));
            app.world_mut().spawn(window);
            app.world_mut().spawn((camera, gt, GasCamera));
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Right);
            app.update();
            let scene = app.world().resource::<Scene>();
            let order = scene.sim.battle.actors[0].order;
            assert!(
                match mode {
                    panel::CrawlerMode::Move => matches!(order, Order::Move),
                    panel::CrawlerMode::Reclaim => matches!(order, Order::Reclaim(_)),
                    panel::CrawlerMode::Drill => matches!(order, Order::Dig(_)),
                },
                "mode {mode:?}, order {order:?}: {}",
                scene.notice
            );
            assert!(app.world().resource::<panel::Panel>().script.is_empty());
        }
    }
    #[test]
    fn electric_support_button_target_click_orders_allied_helper() {
        use super::*;
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use sim_core::blast::battle::Order;
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [1, 1];
        layout.clear_max = [639, 639];
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::LightningTank,
                at: [200, 16, 300],
                allied: true,
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::LightningTank,
                at: [200, 16, 450],
                allied: true,
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [500, 16, 400],
                allied: false,
                weapon: None,
            },
        ];
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron")).unwrap();
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.start_free_control().unwrap();
        let mut workshop = Workshop::new(Some(layout), false);
        workshop.editing = false;
        workshop.controlled = Some(0);
        workshop.selected_units = vec![0];
        let mut app = panel::hud::tests::app_with_scene(sim, workshop);
        app.world_mut()
            .resource_mut::<panel::Panel>()
            .electric_support_target = true;
        app.init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);
        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-320.0, -240.0), Vec2::new(320.0, 240.0)),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(320.0, 300.0, 320.0)
                .looking_at(Vec3::new(320.0, 0.0, 320.0), Vec3::NEG_Z),
        );
        let screen = camera
            .world_to_viewport(&gt, Vec3::new(200.0, 40.0, 450.0))
            .unwrap();
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(1600, 900)
                .with_scale_factor_override(1.0),
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(screen));
        app.world_mut().spawn(window);
        app.world_mut().spawn((camera, gt, GasCamera));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        let scene = app.world().resource::<Scene>();
        assert_eq!(
            scene.sim.battle.actors[0].order,
            Order::Support(1),
            "{}",
            scene.notice
        );
        assert!(
            !app.world()
                .resource::<panel::Panel>()
                .electric_support_target
        );
    }
    #[test]
    fn group_dig_command_reaches_a_real_crawler() {
        use super::*;
        use sim_core::blast::battle::Order;
        let e = modding::laboratory::experiments::stock()
            .into_iter()
            .find(|e| e.id == "crawler-base")
            .unwrap();
        let mut layout = e.layout;
        layout.size = [512, 128, 512];
        layout.clear_min = [1, 1];
        layout.clear_max = [511, 511];
        layout.gun = [120, 24, 256];
        layout.target = [310, 18, 256];
        layout.units[0].at = [220, 16, 256];
        layout.units[1].at = [70, 16, 256];
        layout.blocks[0].min = [300, 1, 248];
        layout.blocks[0].max = [322, 16, 264];
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron")).unwrap();
        let mut sim = BlastRange::with_layout(config, layout).unwrap();
        sim.start_free_control().unwrap();
        let face = [310, 8, 256];
        assert_eq!(
            issue_battle_group_order(&mut sim, &[0], Order::Dig(face), None),
            1
        );
        assert_eq!(sim.battle.actors[0].order, Order::Dig(face));
    }
    use super::*;
    #[test]
    fn rounded_relief_guides_and_clearings_follow_height_and_clip_to_world_ceiling() {
        let mut l =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let legacy = natural_ground(Some(&l), 240, 240);
        assert_eq!(legacy, sim_core::blast::range_height(240, 240) as i32);
        l.mounds.push(modding::range::RangeMound {
            min: [80, 16, 80],
            max: [400, 176, 400],
        });
        assert_eq!(natural_ground(Some(&l), 240, 240), 176);
        let clearing = block(Tool::Clear, [240, 176, 240], false, &l);
        assert_eq!(clearing.min[1], 176);
        assert_eq!(clearing.max[1], 192);
        l.blocks = vec![clearing];
        relocate(&mut l, Selection::Block(0), [160, 40, 240]);
        assert_eq!(l.blocks[0].min[1], natural_ground(Some(&l), 160, 240));
        assert!(l.blocks[0].max[1] <= 192);
        relocate(&mut l, Selection::Block(0), [240, 176, 240]);
        assert_eq!(l.blocks[0].min[1], 176);
        assert!(l.blocks[0].max[1] <= 192);
    }

    #[test]
    fn battle_preset_preserves_map_and_editor_sides_roundtrip() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        let blocks = layout.blocks.clone();
        let size = layout.size;
        let before_battle = layout.clone();
        let mut edit = Workshop::new(Some(layout), false);
        edit.battle_preset(config(false, false)).unwrap();
        let layout = edit.layout.as_ref().unwrap();
        assert_eq!(layout.blocks, blocks);
        assert_eq!(layout.size, size);
        assert_eq!(layout.units.iter().filter(|u| u.allied).count(), 2);
        assert_eq!(layout.units.iter().filter(|u| !u.allied).count(), 2);
        assert_eq!(
            RangeLayout::from_ron(&layout.to_ron().unwrap()).unwrap(),
            *layout
        );
        // This test checks the editor's map/side round trip. Full engine
        // startup is exercised by the commander opening simulation; do not
        // allocate two kilometre worlds just to validate editor metadata.
        let (_, pending) = edit.pending.take().unwrap();
        edit.validator.validate(&pending).unwrap();
        edit.selected = Some(Selection::Unit(2));
        edit.side(true, config(false, false)).unwrap();
        assert!(edit.layout.as_ref().unwrap().units[2].allied);
        assert!(edit.pending.as_ref().unwrap().1.battle);
        edit.range_mode(config(false, false)).unwrap();
        assert!(!edit.layout.as_ref().unwrap().battle);
        assert!(!edit.pending.as_ref().unwrap().1.battle);
        assert_eq!(
            edit.layout.as_ref().unwrap().units.len(),
            before_battle.units.len()
        );
        assert_eq!(edit.layout.as_ref(), Some(&before_battle));
        let (_, restored) = edit.pending.take().unwrap();
        edit.validator.validate(&restored).unwrap();
        assert!(edit.controlled.is_none());
    }
    #[test]
    fn commander_battle_has_headroom_for_buildings_on_the_default_map() {
        let stock = RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        for ground in [16, 80] { for height in [128, 192, 768] {
            let mut layout = stock.clone().with_ground_level(ground).unwrap();
            layout.size[1] = height;
            let mut edit = Workshop::new(Some(layout), false);
            edit.commander_battle(config(false, false)).unwrap();
            let (_, layout) = edit.pending.take().unwrap();
            assert!(layout.size[1] >= height);
            assert_eq!(layout.ground_level, ground);
            for kind in RangeUnitKind::ALL {
                let unit = sim_core::blast::RangeUnit::of_kind(kind, [500, ground, 500]);
                assert!(unit.bounds().1[1] + 1 < layout.size[1] as i32,
                    "{kind:?} top {}, world ceiling {}", unit.bounds().1[1], layout.size[1]);
            }
        } }
    }

    #[test]
    fn commander_battle_creates_a_playable_two_commander_start() {
        let layout = RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.commander_battle(config(false, false)).unwrap();
        let (config, layout) = edit.pending.take().unwrap();
        assert_eq!(layout.units.len(), 2);
        assert!(layout.units.iter().all(|u| u.kind == RangeUnitKind::Commander));
        assert_ne!(layout.units[0].allied, layout.units[1].allied);
        let r = BlastRange::with_layout(config, layout).unwrap();
        assert_eq!(r.tank_held(0), Some(modding::range_economy::Balance::stock().initial_matter));
        assert_eq!(r.tank_held(1), Some(modding::range_economy::Balance::stock().initial_matter));
    }

    #[test]
    fn world_battle_places_both_sides_beyond_prepared_sectors() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        let range_unit_count = layout.units.len();
        let config = config(false, false);
        let far = [7800, 16, 4000];
        assert!(!layout.zones.iter().any(|z| z.contains([far[0], far[2]], 0)));
        let blocks = layout.blocks.clone();
        let preset = modding::range_skirmish::WorldBattle::from_ron(include_str!(
            "../../../../../data/battle-world.ron"
        ))
        .unwrap();
        let mut probe = layout.clone();
        probe.battle = true;
        probe.units.clear();
        probe.blocks.extend(preset.blocks.clone());
        if let Some(course) = &mut probe.course {
            course.patrols.clear();
        }
        probe.units = preset.units.clone();
        sim_core::blast::placement::Validator::default()
            .validate(&probe)
            .expect("whole-map battle placement");
        for allied in [true, false] {
            let side: Vec<_> = preset.units.iter().filter(|u| u.allied == allied).collect();
            assert_eq!(side.len(), 31);
            for kind in [
                RangeUnitKind::Base,
                RangeUnitKind::Tank,
                RangeUnitKind::Strider,
                RangeUnitKind::Spider,
                RangeUnitKind::Artillery,
                RangeUnitKind::ArtilleryT2,
                RangeUnitKind::ArtilleryTurretT3,
                RangeUnitKind::TurretT1,
                RangeUnitKind::TurretT2,
            ] {
                assert!(side.iter().any(|u| u.kind == kind), "missing {kind:?}");
            }
        }
        let mut edit = Workshop::new(Some(layout), false);
        let briefing = edit.battle_world(config.clone()).unwrap();
        assert!(briefing.contains("баз"));
        assert!(edit.editing);
        assert!(edit.layout.as_ref().unwrap().battle);
        assert!(edit.sector().unwrap().contains([4850, 5580], 0));
        assert_eq!(edit.layout.as_ref().unwrap().units.len(), 64);
        assert_eq!(edit.controlled, Some(1));
        assert_eq!(
            edit.layout
                .as_ref()
                .unwrap()
                .units
                .iter()
                .filter(|u| u.kind == RangeUnitKind::Base)
                .count(),
            2
        );
        assert!(edit.layout.as_ref().unwrap().blocks.starts_with(&blocks));
        assert_eq!(
            edit.layout.as_ref().unwrap().blocks.len(),
            blocks.len()
                + preset.blocks.len()
                + RangeLayout::from_ron(include_str!("../../../../../data/battle-build-yard.ron"))
                    .unwrap()
                    .blocks
                    .len()
        );
        edit.tool = Tool::Steel;
        edit.preview(far, 60);
        let preview = edit.preview.as_ref().unwrap();
        assert_eq!(preview.issue, None, "{:?}", preview.issue);
        edit.commit(preview.next.clone(), config.clone()).unwrap();
        let remote_unit = [7860, sim_core::blast::range_height(7860, 4000) as i32, 4000];
        edit.tool = Tool::Clear;
        edit.preview(remote_unit, 60);
        let preview = edit.preview.as_ref().unwrap();
        assert_eq!(preview.issue, None, "{:?}", preview.issue);
        edit.commit(preview.next.clone(), config.clone()).unwrap();
        // Keep the placement probes independent of the new construction crew.
        let mut probe_layout = edit.layout.clone().unwrap();
        probe_layout.units.truncate(60);
        edit.commit(probe_layout, config).unwrap();
        edit.tool = Tool::Tank;
        edit.preview(remote_unit, 60);
        let preview = edit.preview.as_ref().unwrap();
        assert_eq!(preview.issue, None, "{:?}", preview.issue);
        edit.commit(edit.preview.as_ref().unwrap().next.clone(), config.clone())
            .unwrap();
        assert!(!edit
            .layout
            .as_ref()
            .unwrap()
            .zones
            .iter()
            .any(|z| z.contains([remote_unit[0], remote_unit[2]], 0)));
        for (allied, at) in [(true, [128, 16, 336]), (false, [1480, 16, 460])] {
            edit.allied = allied;
            edit.preview(at, 60);
            let preview = edit.preview.as_ref().unwrap();
            assert_eq!(preview.issue, None, "{:?}", preview.issue);
            edit.commit(preview.next.clone(), config.clone()).unwrap();
        }
        let (_, placed) = edit.pending.take().unwrap();
        assert_eq!(placed.units.len(), 63);
        assert!(placed.units[60].allied && placed.units[61].allied && !placed.units[62].allied);
        assert_eq!(
            RangeLayout::from_ron(&placed.to_ron().unwrap()).unwrap(),
            placed
        );
        // Keep this long movement check at its original 15-unit size. The
        // full 62-unit build and combat start are exercised by the HUD test.
        let mut sim_layout = placed;
        sim_layout.units = sim_layout
            .units
            .into_iter()
            .enumerate()
            .filter_map(|(i, u)| (i < 12 || i >= 60).then_some(u))
            .collect();
        let mut sim = BlastRange::with_layout(config, sim_layout).unwrap();
        let ground = remote_unit[1] as u32;
        assert!(sim
            .world
            .solid(remote_unit[0] as u32, ground - 1, remote_unit[2] as u32));
        assert!(!sim
            .world
            .solid(remote_unit[0] as u32, ground, remote_unit[2] as u32));
        sim.start_battle().unwrap();
        assert_eq!(sim.battle.phase, sim_core::blast::battle::Phase::Fighting);
        sim.step();
        assert_eq!(sim.battle_base_integrity(), Some([100, 100]));
        assert!(sim.battle.actors[12].target.is_some());
        assert!(sim.battle.actors[14].target.is_some());
        assert!(sim.battle_order(4, sim_core::blast::battle::Order::Move, Some([5050, 5800])));
        let front = sim.units[4].at;
        for _ in 0..180 {
            sim.step();
        }
        assert!(sim.units[2].at[1] < 30, "artillery climbed onto a roof");
        assert!(
            sim.units[4].at[0] > front[0] + 40 || sim.units[4].at[2] > front[2] + 40,
            "front tank stalled on the road: {:?} -> {:?}",
            front,
            sim.units[4].at
        );
        edit.range_mode(sim.config.clone()).unwrap();
        assert_eq!(edit.layout.as_ref().unwrap().blocks, blocks);
        let (c, restored) = edit.pending.take().unwrap();
        assert!(!restored.battle);
        assert_eq!(restored.units.len(), range_unit_count);
        assert_eq!(restored.gun, modding::range::stock_gun());
        BlastRange::with_layout(c, restored).unwrap();
    }
    #[test]
    fn preview_and_commit_agree_on_terrain_and_unit_collisions() {
        let (mut w, c) = fixture();
        let before = w.layout.clone();
        w.tool = Tool::Strider;
        w.preview([448, 16, 384], 60);
        let p = w.preview.as_ref().unwrap();
        assert_eq!(p.issue, None);
        let ptr = p.next.blocks.as_ptr();
        w.preview([448, 16, 384], 60);
        assert_eq!(
            w.preview.as_ref().unwrap().next.blocks.as_ptr(),
            ptr,
            "unchanged hover rebuilt the proposal"
        );
        for at in [[400, 16, 336], [439, 16, 336]] {
            w.preview(at, 60);
            let p = w.preview.as_ref().unwrap();
            assert!(p.issue.is_some());
            assert!(w.commit(p.next.clone(), c.clone()).is_err());
            assert_eq!(w.layout, before);
            assert!(w.history.is_empty());
            assert!(w.pending.is_none());
        }
        w.preview([448, 16, 384], 60);
        w.commit(w.preview.as_ref().unwrap().next.clone(), c)
            .unwrap();
        assert!(
            w.preview.is_none(),
            "edit did not invalidate the hover cache"
        );
    }
    #[test]
    fn course_placement_rotation_and_layered_moves_have_checked_previews() {
        let (mut w, _) = fixture();
        w.tool = Tool::Concrete;
        w.preview([550, 16, 570], 60);
        let p = w.preview.as_ref().unwrap();
        assert_eq!(p.issue, None, "course outside the stock pad must be green");
        let old = p.next.blocks.last().unwrap().clone();
        w.rotate = true;
        w.preview([550, 16, 570], 60);
        assert_ne!(w.preview.as_ref().unwrap().next.blocks.last(), Some(&old));
        w.preview([400, 16, 336], 60);
        assert!(
            w.preview.as_ref().unwrap().issue.is_some(),
            "new block swallowed the wall"
        );
        w.tool = Tool::Select;
        w.selected = Some(Selection::Block(1));
        w.preview([400, 16, 340], 60);
        let p = w.preview.as_ref().unwrap();
        assert_eq!(p.issue, None);
        assert_eq!(p.next.blocks[0].min[2], 286);
        assert_eq!(p.next.blocks[1].min[2], 286);
        w.preview([100, 16, 100], 60);
        assert!(w.preview.as_ref().unwrap().issue.is_some());
    }
    #[test]
    fn object_limit_is_visible_before_clicking() {
        let (mut w, _) = fixture();
        let layout = w.layout.as_mut().unwrap();
        layout.shields = vec![
            RangeShieldDef {
                at: [448, 16, 384],
                radius: 60
            };
            8
        ];
        w.tool = Tool::Shield;
        w.preview([450, 16, 380], 60);
        assert!(w.preview.as_ref().unwrap().issue.is_some());
    }
    #[test]
    fn overview_keeps_the_shooter_when_aim_moves_beyond_the_wall() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        let (w, c) = fixture();
        let mut layout = w.layout.unwrap();
        layout.target = [480, 24, 380];
        let sim = BlastRange::with_layout(c, layout).unwrap();
        let aim = Vec3::new(339.0, 34.0, 380.0);
        let offset = Vec3::new(-155.0, 250.0, 320.0);
        let (fitted, height) = overview_frame(&sim, aim, offset, 16.0 / 9.0);

        let half = Vec2::new(height * 16.0 / 9.0, height) * 0.5;
        let projection = OrthographicProjection {
            area: Rect::from_corners(-half, half),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_translation(fitted + offset).looking_at(fitted, Vec3::Y),
        );
        for x in [83.0, 173.0] {
            for y in [14.0, 66.0] {
                for z in [306.0, 366.0] {
                    let p = camera.world_to_viewport(&gt, Vec3::new(x, y, z)).unwrap();
                    assert!(
                        p.x > 0.0 && p.x < 1600.0 && p.y > 0.0 && p.y < 900.0,
                        "cropped: {p}"
                    );
                }
            }
        }
    }
    #[test]
    fn browsing_sectors_preserves_the_experiment_and_restart_moves_the_shooter() {
        let (mut w, config) = fixture();
        let zone = modding::range::RangeZone {
            name: "Test sector".into(),
            min: [80, 260],
            max: [620, 625],
            spawn: [200, 16, 336],
            target: [392, 24, 336],
            level: None,
            scenario: None,
        };
        w.layout.as_mut().unwrap().zones = vec![zone.clone(), zone];
        let before = w.layout.clone();
        w.pan = Vec2::splat(50.0);
        w.change_zone(-1);
        assert_eq!(w.zone, 1);
        assert_eq!(w.layout, before);
        assert!(w.pending.is_none());
        assert_eq!(w.pan, Vec2::ZERO);
        w.pan_by(Vec2::splat(20000.0));
        let centre = Vec3::new(350.0, 34.0, 442.5);
        let focus = map_pan(centre, &mut w.pan, w.layout.as_ref().unwrap().size);
        assert_eq!(focus.x, 640.0);
        assert_eq!(focus.z, 640.0);
        w.restart_here(config).unwrap();
        assert_eq!(w.pending.as_ref().unwrap().1.gun, [200, 16, 336]);
        assert_eq!(w.layout.as_ref().unwrap().gun, [200, 16, 336]);
        assert_eq!(w.history.len(), 1);
    }
    #[test]
    fn distant_sector_framing_is_local_and_contains_its_structures_when_rotated() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        let zone = layout
            .zones
            .iter()
            .find(|z| z.min[0] > 8000 && z.min[1] > 8000)
            .unwrap();
        for orbit in [0.0, 1.2, 2.6, 4.8] {
            let offset = Quat::from_rotation_y(orbit) * Vec3::new(-155.0, 420.0, 320.0);
            let (aim, height) = sector_frame(zone, offset, 16.0 / 9.0);
            assert!(aim.x > 8000.0 && aim.z > 8000.0);
            assert!(height < 1300.0, "fit included distant units: {height}");
            let rotation = Transform::from_translation(offset)
                .looking_at(Vec3::ZERO, Vec3::Y)
                .rotation;
            for b in &layout.blocks {
                if !zone.contains([b.min[0], b.min[2]], 0) {
                    continue;
                }
                for p in [b.min, b.max] {
                    let delta = Vec3::from(p.map(|v| v as f32)) - aim;
                    assert!((rotation * Vec3::X).dot(delta).abs() < height * 16.0 / 9.0 * 0.5);
                    assert!((rotation * Vec3::Y).dot(delta).abs() < height * 0.5);
                }
            }
        }
    }
    #[test]
    fn a_remote_target_and_its_new_route_stay_in_the_selected_sector() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        let mut w = Workshop::new(Some(layout.clone()), false);
        let units:Vec<_>=layout.units.iter().map(|u|sim_core::blast::RangeUnit::of_kind(u.kind,u.at)).collect();
        assert_eq!(w.target_unit(&units,None, 1), Some(2));
        w.change_zone(4);
        assert_eq!(w.target_unit(&units,None, 1), Some(4));
        let points = sector_patrol(&layout, 4).unwrap();
        assert!(points.iter().all(|p| layout.zones[4].contains(*p, 32)));
        w.change_zone(3);
        assert_eq!(
            w.target_unit(&units,None, 1),
            None,
            "empty far sector must not jump to the old patrol"
        );
        assert_eq!(w.target_unit(&units,Some(4), 1), Some(4), "explicit attack wins");
    }
    #[test]
    fn target_camera_follows_a_spawned_drone_and_its_live_sector_position() {
        let layout=RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        let mut w=Workshop::new(Some(layout.clone()),false);
        let mut units:Vec<_>=layout.units.iter().map(|u|sim_core::blast::RangeUnit::of_kind(u.kind,u.at)).collect();
        let id=units.len();units.push(sim_core::blast::RangeUnit::of_kind(RangeUnitKind::SkobaDrone,layout.zones[0].spawn));
        w.selected=Some(Selection::Unit(id));
        assert_eq!(w.target_unit(&units,None,1),Some(id),"spawned slot absent from authored layout");
        units[id].at=layout.zones[4].spawn;
        w.change_zone(4);w.selected=Some(Selection::Unit(id));
        assert_eq!(w.target_unit(&units,None,1),Some(id),"live position was replaced by authored coordinates");
    }
    #[test]
    fn tactical_mission_camera_starts_on_own_deployment() {
        let (mut workshop, config) = fixture();
        workshop.skirmish(7, config).unwrap();
        let zone = workshop.sector().unwrap();
        let focus = Vec2::new(
            (zone.min[0] + zone.max[0]) as f32 * 0.5,
            (zone.min[1] + zone.max[1]) as f32 * 0.5,
        ) + workshop.pan;
        let own: Vec<_> = workshop
            .layout
            .as_ref()
            .unwrap()
            .units
            .iter()
            .filter(|u| u.allied)
            .collect();
        assert!((focus.x - own[0].at[0] as f32).abs() < 200.0);
        assert!((focus.y - own[1].at[2] as f32).abs() < 300.0);
        assert!(
            focus.x < 4000.0,
            "empty centre of arena is not the deployment"
        );
    }
    #[test]
    fn tactical_mission_camera_selects_the_focus_role_near_its_centre() {
        let (mut workshop, config) = fixture();
        for id in 6..modding::range_skirmish::STOCK.len() {
            workshop.skirmish(id as u8, config.clone()).unwrap();
            let preset = modding::range_skirmish::stock(id).unwrap();
            let Some(mission) = preset.mission else {
                continue;
            };
            let selected = workshop.controlled.unwrap();
            let expected = if id == 25 {
                RangeUnitKind::GrebenStorage
            } else {
                mission.focus
            };
            assert_eq!(preset.units[selected].kind, expected);
            assert!(preset.units[selected].allied);
            let zone = workshop.sector().unwrap();
            let centre = Vec2::new(
                (zone.min[0] + zone.max[0]) as f32 * 0.5,
                (zone.min[1] + zone.max[1]) as f32 * 0.5,
            ) + workshop.pan;
            let u = &preset.units[selected];
            assert!(
                (centre - Vec2::new(u.at[0] as f32, u.at[2] as f32)).length() < 200.0,
                "selected focus outside starting centre {id}"
            );
            assert_eq!(workshop.selected_units, vec![selected]);
        }
    }
    #[test]
    fn spider_skirmish_preserves_the_map_and_places_both_armies() {
        let (mut workshop, config) = fixture();
        let briefing = workshop.skirmish(2, config).unwrap();
        assert!(!briefing.is_empty());
        let layout = workshop.layout.as_ref().unwrap();
        assert!(layout.battle);
        assert_eq!(layout.units[0].kind, RangeUnitKind::Spider);
        assert!(layout.units[0].allied);
        assert_eq!(layout.units.len(), 5);
        assert!(layout.zones.len() > 5);
        assert_eq!(workshop.controlled, Some(0));
        assert!(workshop.pending.is_some());
    }

    #[test]
    fn turret_skirmish_loads_both_emplacements_and_mobile_artillery() {
        let (mut workshop, config) = fixture();
        let briefing = workshop.skirmish(3, config.clone()).unwrap();
        assert!(briefing.contains("T1") && briefing.contains("T2"));
        let layout = workshop.layout.as_ref().unwrap();
        assert!(layout.battle);
        assert_eq!(layout.units.len(), 6);
        assert!(layout
            .units
            .iter()
            .any(|u| u.kind == RangeUnitKind::Artillery && u.allied));
        assert!(layout
            .units
            .iter()
            .any(|u| u.kind == RangeUnitKind::TurretT1 && !u.allied));
        assert!(layout
            .units
            .iter()
            .any(|u| u.kind == RangeUnitKind::TurretT2 && !u.allied));
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.start_battle().unwrap();
        for _ in 0..240 {
            sim.step();
        }
        assert!(sim.battle.actors[1].fired > 0, "artillery never fired");
        assert!(
            sim.battle.actors[4].fired > 0,
            "T2 energy cannon never fired"
        );
    }

    #[test]
    fn canister_skirmish_exposes_the_new_unit_and_preserves_the_range() {
        let (mut workshop, config) = fixture();
        assert!(workshop
            .skirmish(4, config.clone())
            .unwrap()
            .contains("шесть"));
        let layout = workshop.layout.as_ref().unwrap();
        assert!(layout.battle);
        assert_eq!(layout.units.len(), 6);
        assert_eq!(layout.units[0].kind, RangeUnitKind::ArtilleryTurretT2);
        assert_eq!(workshop.controlled, Some(0));
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.start_battle().unwrap();
        // A whole canister salvo reserves six slots of its side's half.
        // The second T2 waits for the first waves to complete (ADR-649).
        for _ in 0..900 {
            sim.step();
            if sim.battle.actors[..2].iter().all(|a| a.fired > 0) {
                break;
            }
        }
        assert!(
            sim.battle.actors[..2].iter().all(|a| a.fired > 0),
            "both canister installations must eventually fire: {:?}",
            sim.battle.actors[..2]
                .iter()
                .map(|a| a.fired)
                .collect::<Vec<_>>()
        );
        assert!(sim.matter.economy.ledger.balanced());
        assert_eq!(
            sim.battle_weapon(0),
            Some(sim_core::blast::battle::Weapon::Canister)
        );
    }

    #[test]
    fn siege_skirmish_places_both_sides_and_runs_shared_ai() {
        let (mut workshop, config) = fixture();
        assert!(workshop.skirmish(5, config).unwrap().contains("T3"));
        let layout = workshop.layout.as_ref().unwrap();
        assert_eq!(layout.units.len(), 7);
        assert_eq!(layout.units[0].kind, RangeUnitKind::ArtilleryTurretT3);
        assert_eq!(layout.units[6].kind, RangeUnitKind::ArtilleryTurretT3);
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        assert!(sim.set_ai_vs_ai(true));
        sim.start_battle().unwrap();
        for _ in 0..600 {
            sim.step();
            if [0, 6].iter().all(|&id| sim.battle.actors[id].fired > 0) {
                break;
            }
        }
        assert!(
            [0, 6].iter().all(|&id| sim.battle.actors[id].fired > 0),
            "both T3 guns must fire: {:?}",
            [sim.battle.actors[0].fired, sim.battle.actors[6].fired]
        );
        assert!(sim.matter.economy.ledger.balanced());
    }

    fn fixture() -> (Workshop, ExplosionConfig) {
        (
            Workshop::new(
                Some(
                    RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron"))
                        .unwrap(),
                ),
                true,
            ),
            scaled_config(true, false, 1000),
        )
    }
    #[test]
    fn map_studio_templates_strokes_objects_and_undo_rebuild_layout() {
        let (mut edit, config) = fixture();
        edit.new_studio(false, config.clone()).unwrap();
        assert!(edit.studio.active && edit.editing);
        let plain = edit.layout.clone().unwrap();
        assert_eq!(plain.ground_level, 80);
        assert!(plain.heightfield.is_some());
        edit.tool = Tool::Studio(StudioTool::Brush(modding::map_studio::Brush::Raise));
        edit.apply_studio([1024, 1024], [1536, 1024], config.clone()).unwrap();
        let raised = edit.layout.as_ref().unwrap();
        assert!(raised.heightfield.as_ref().unwrap().height(1280, 1024).unwrap() > 80);
        assert!(edit.pending.is_some());
        edit.undo(config.clone(), false).unwrap();
        assert_eq!(edit.layout.as_ref(), Some(&plain));
        edit.tool = Tool::Studio(StudioTool::Object(modding::map_studio::ObjectRecipe::House));
        edit.apply_studio([1536, 1536], [1536, 1536], config.clone()).unwrap();
        assert_eq!(edit.layout.as_ref().unwrap().blocks.len(), 4);
        let edited = edit.pending.take().unwrap().1;
        let scene = BlastRange::with_layout(config.clone(), edited).unwrap();
        assert_eq!(scene.world.material(1536, 80, 1536), 5);
        edit.new_studio(true, config).unwrap();
        let bases = edit.layout.as_ref().unwrap();
        assert!(bases.battle);
        assert_eq!(bases.units.iter().filter(|unit| unit.kind == RangeUnitKind::Base).count(), 2);
        assert_eq!(bases.zones.len(), 2);
        assert!(bases.zones.iter().all(|zone| zone.level == Some(80)));
        assert!(edit.pending.is_some());
    }

    #[test]
    fn battle_drag_rectangle_selects_only_visible_allies_inside_it() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        let (workshop, config) = fixture();
        let mut layout = workshop.layout.unwrap();
        layout.battle = true;
        for (id, unit) in layout.units.iter_mut().enumerate() {
            unit.allied = id < 2;
        }
        let sim = BlastRange::with_layout(config, layout).unwrap();
        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-320.0, -240.0), Vec2::new(320.0, 240.0)),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let transform = GlobalTransform::from(
            Transform::from_xyz(400.0, 300.0, 400.0)
                .looking_at(Vec3::new(400.0, 0.0, 400.0), Vec3::NEG_Z),
        );
        let points: Vec<_> = sim.units[..2]
            .iter()
            .map(|u| {
                camera
                    .world_to_viewport(
                        &transform,
                        Vec3::from(u.motion.pos.map(|v| v.to_f64_lossy() as f32)),
                    )
                    .unwrap()
            })
            .collect();
        let start = points[0].min(points[1]) - Vec2::splat(8.0);
        let end = points[0].max(points[1]) + Vec2::splat(8.0);
        assert_eq!(
            battle_units_in_screen_rect(&sim, &camera, &transform, start, end),
            [0, 1]
        );
    }
    #[test]
    fn rejected_overlap_preserves_layout_history_and_pending() {
        let (mut w, c) = fixture();
        let before = w.layout.clone().unwrap();
        let mut next = before.clone();
        next.units[0].at = [400, 16, 336];
        assert!(w.commit(next, c).is_err());
        assert_eq!(w.layout.as_ref(), Some(&before));
        assert!(w.history.is_empty());
        assert!(w.pending.is_none());
    }
    #[test]
    fn moving_layered_cover_undo_redo_and_serializing_preserve_layers() {
        let (mut w, c) = fixture();
        let before = w.layout.clone().unwrap();
        let mut next = before.clone();
        relocate(&mut next, Selection::Block(0), [400, 16, 340]);
        assert_eq!(next.blocks[0].min[2], 286);
        assert_eq!(next.blocks[1].min[2], 286);
        w.commit(next.clone(), c.clone()).unwrap();
        w.undo(c.clone(), false).unwrap();
        assert_eq!(w.layout.as_ref(), Some(&before));
        w.undo(c, true).unwrap();
        assert_eq!(w.layout.as_ref(), Some(&next));
        assert_eq!(
            RangeLayout::from_ron(&next.to_ron().unwrap()).unwrap(),
            next
        );
        remove(&mut next, Selection::Block(1));
        assert!(next.blocks.is_empty());
    }
    #[test]
    fn studio_mouse_ray_picks_the_lower_tread_and_then_looks_through_the_hole() {
        use super::*;
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/scene.ron"
        )).unwrap();
        let config = ExplosionConfig::from_ron(include_str!(
            "../../../../../data/explosion.ron"
        )).unwrap();
        let mut sim = BlastRange::with_layout(config, layout).unwrap();
        for _ in 0..31 { sim.step(); }
        let ray = |y: i32| Ray3d::new(Vec3::new(184.5, y as f32 + 0.5, 343.5), Dir3::NEG_Z);
        for (height, row) in [(82, 1), (106, 13)] {
            let (at, selected) = pick(&sim, ray(height)).unwrap();
            assert!(matches!(selected, Some(Selection::Unit(0))));
            assert_eq!(at, [184, height, 283]);
            assert_eq!(sim.units[0].hit(at), Some((2, [6, row, 0])));
        }
        let contact = pick(&sim, ray(82)).unwrap().0;
        assert!(sim.scenario_charge(contact, 1000));
        for _ in 0..52 { sim.step(); }
        assert!(sim.units[0].status.alive);
        assert!(sim.units[0].hit(contact).is_none());
        let (inner, target) = pick(&sim, ray(82)).unwrap();
        assert!(matches!(target, Some(Selection::Unit(0))));
        assert_eq!(inner, [184, 82, 277]);
        assert_eq!(sim.units[0].hit(inner), Some((2, [6, 0, 3])));
        // One row higher the hole is open and both tyres have empty space.
        assert!((188..284).all(|z| !sim.units[0].solid([184, 84, z])));
        assert!(pick(&sim, ray(84)).is_none_or(|(p, _)| p[2] < 188));
        assert!(matches!(pick(&sim, ray(106)), Some((_, Some(Selection::Unit(0))))));
    }

    #[test]
    fn pick_ray_skips_distant_air_and_visits_crossed_cells_once() {
        let mut cells = Vec::new();
        let _: Option<()> = visit_pick_ray(
            [4, 4, 4],
            Ray3d::new(Vec3::new(1.5, 8000.0, 1.5), Dir3::NEG_Y),
            |p| {
                cells.push(p);
                None
            },
        );
        assert_eq!(cells, [[1, 3, 1], [1, 2, 1], [1, 1, 1], [1, 0, 1]]);
        cells.clear();
        let _: Option<()> = visit_pick_ray(
            [4, 4, 4],
            Ray3d::new(Vec3::splat(8000.0), Dir3::new(Vec3::splat(-1.0)).unwrap()),
            |p| {
                cells.push(p);
                None
            },
        );
        assert_eq!(cells, [[3, 3, 3], [2, 2, 2], [1, 1, 1], [0, 0, 0]]);
        for ray in [
            Ray3d::new(Vec3::new(1.5, 8000.0, 1.5), Dir3::Y),
            Ray3d::new(Vec3::new(4.0, 8000.0, 1.5), Dir3::NEG_Y),
            Ray3d::new(Vec3::new(-1.0, 1.5, 1.5), Dir3::NEG_X),
        ] {
            assert_eq!(visit_pick_ray([4, 4, 4], ray, |_| Some(())), None);
        }
        assert_eq!(
            visit_pick_ray([0, 4, 4], Ray3d::new(Vec3::ZERO, Dir3::Y), |_| Some(())),
            None
        );
    }

    #[test]
    fn right_click_through_selected_commander_targets_ground_beyond_its_body() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use sim_core::blast::battle::Order;
        let (workshop, config) = fixture();
        let mut layout = workshop.layout.unwrap();
        layout.size = [1024, 256, 1024];
        layout.clear_min = [1, 1]; layout.clear_max = [1023, 1023];
        layout.battle = true; layout.gun_point = true; layout.course = None;
        layout.blocks.clear(); layout.shields.clear();
        layout.economy = Some(modding::range_economy::RangeEconomy::stock());
        layout.units = vec![RangeUnitDef { kind: RangeUnitKind::Commander, allied: true,
            at: [512, 16, 512], weapon: None }];
        let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
        sim.set_physics_workers(1); sim.set_navigation_workers(1); sim.start_free_control().unwrap();
        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-320.0, -240.0), Vec2::new(320.0, 240.0)),
            near: 1.0, far: 2000.0, ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo { physical_size: UVec2::new(1600, 900), scale_factor: 1.0 });
        let gt = GlobalTransform::from(Transform::from_xyz(850.0, 420.0, 850.0)
            .looking_at(Vec3::new(512.0, 16.0, 512.0), Vec3::Y));
        let mut picked = None;
        for y in [40.0, 60.0, 80.0, 100.0, 120.0] {
            for dx in [-24.0, -12.0, 0.0, 12.0, 24.0] {
                for dz in [-24.0, -12.0, 0.0, 12.0, 24.0] {
                    let Some(screen) = camera.world_to_viewport(&gt, Vec3::new(512.0 + dx, y, 512.0 + dz)).ok() else { continue; };
                    let Ok(ray) = camera.viewport_to_world(&gt, screen) else { continue; };
                    let original = pick(&sim, ray);
                    let ground = pick_ignoring(&sim, ray, &[0]);
                    if let (Some((a, Some(Selection::Unit(0)))), Some((b, selection))) = (original, ground) {
                        if !matches!(selection, Some(Selection::Unit(_))) && (a[0] != b[0] || a[2] != b[2])
                            && (b[0] - 512).abs().max((b[2] - 512).abs()) > 5 {
                            picked = Some((screen, b)); break;
                        }
                    }
                }
                if picked.is_some() { break; }
            }
            if picked.is_some() { break; }
        }
        let (screen, ground) = picked.expect("camera must see the selected commander over ground");
        let far_screen = camera.world_to_viewport(&gt, Vec3::new(740.0, 16.0, 512.0)).unwrap();
        let far_ground = pick_ignoring(&sim, camera.viewport_to_world(&gt, far_screen).unwrap(), &[0]).unwrap().0;
        // A remembered crawler mode must be ignored for a commander and for
        // mixed selections; it still applies to a crawler-only selection.
        sim.units.push(sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Crawler, [800, 16, 800]));
        for mode in [panel::CrawlerMode::Move, panel::CrawlerMode::Reclaim, panel::CrawlerMode::Drill] {
            assert_eq!(selected_crawler_mode(&sim, &[0], mode), panel::CrawlerMode::Move);
            assert_eq!(selected_crawler_mode(&sim, &[0, 1], mode), panel::CrawlerMode::Move);
            assert_eq!(selected_crawler_mode(&sim, &[1], mode), mode);
        }
        sim.units.pop();
        let mut workshop = Workshop::new(Some(layout), false);
        workshop.editing = false; workshop.controlled = Some(0); workshop.selected_units = vec![0];
        let mut app = panel::hud::tests::app_with_scene(sim, workshop);
        app.init_resource::<ButtonInput<MouseButton>>().add_message::<MouseWheel>().add_systems(Update, input);
        let mut window = Window { resolution: bevy::window::WindowResolution::new(1600, 900)
            .with_scale_factor_override(1.0), focused: true, ..default() };
        window.set_cursor_position(Some(screen));
        app.world_mut().spawn(window); app.world_mut().spawn((camera, gt, GasCamera));
        for mode in [panel::CrawlerMode::Move, panel::CrawlerMode::Reclaim, panel::CrawlerMode::Drill] {
            app.world_mut().resource_mut::<panel::Panel>().crawler_mode = mode;
            for (cursor, at) in [(screen, ground), (far_screen, far_ground)] {
                app.world_mut().resource_mut::<Scene>().sim.battle_order(0, Order::Hold, None);
                app.world_mut().query::<&mut Window>().single_mut(app.world_mut()).unwrap()
                    .set_cursor_position(Some(cursor));
                let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
                mouse.reset_all(); mouse.press(MouseButton::Right);
                app.update();
                let sim = &app.world().resource::<Scene>().sim;
                assert_eq!(sim.battle.actors[0].order, Order::Move, "crawler mode leaked: {mode:?}");
                assert_eq!(sim.units[0].motion.destination, Some([at[0], at[2]]));
            }
        }
        // Mining remains an explicit Ctrl+RMB command.
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        mouse.reset_all(); mouse.press(MouseButton::Right);
        app.update();
        assert!(matches!(app.world().resource::<Scene>().sim.battle.actors[0].order, Order::Dig(_)));
    }

    #[test]
    fn bounded_placements_and_click_pick_use_actual_occupancy() {
        let (mut w, c) = fixture();
        let mut next = w.layout.clone().unwrap();
        next.units.push(RangeUnitDef {
            weapon: None,
            allied: false,
            kind: RangeUnitKind::Strider,
            at: [448, 16, 385],
        });
        w.commit(next, c).unwrap();
        let (config, layout) = w.pending.take().unwrap();
        let sim = BlastRange::with_layout(config, layout).unwrap();
        let hit = pick(
            &sim,
            Ray3d::new(Vec3::new(439.0, 180.0, 336.0), Dir3::NEG_Y),
        )
        .unwrap();
        assert_eq!(hit.1, Some(Selection::Unit(1)));
        assert_eq!(
            pick(
                &sim,
                Ray3d::new(Vec3::new(439.0, 8000.0, 336.0), Dir3::NEG_Y)
            ),
            Some(hit),
        );
        let ground_ray = |height| Ray3d::new(Vec3::new(20.5, height, 20.5), Dir3::NEG_Y);
        let ground = pick(&sim, ground_ray(180.0)).unwrap();
        assert_eq!(pick(&sim, ground_ray(8000.0)), Some(ground));
        assert_ne!(sim_core::blast::material(&sim.world, ground.0), 0);
        let mut too_many = w.layout.clone().unwrap();
        while too_many.units.len() <= 8 {
            too_many.units.push(too_many.units[0].clone());
        }
        assert!(w
            .commit(too_many, scaled_config(true, false, 1000))
            .is_err());
    }

    #[test]
    fn mouse_and_keyboard_system_places_a_walker_and_undoes_without_a_window_backend() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        let (workshop, c) = fixture();
        let original = workshop.layout.clone().unwrap();
        let sim = BlastRange::with_layout(c, original.clone()).unwrap();
        let scene = Scene {
            generation: 0,
            sim,
            energy: true,
            anni: false,
            paused: true,
            frame: 0,
            finish: 420,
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
            layout_file: Some("data/range-cover.ron".into()),
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: true,
            notice: String::new(),
        };
        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(workshop)
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);
        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-320.0, -240.0), Vec2::new(320.0, 240.0)),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(320.0, 300.0, 336.0)
                .looking_at(Vec3::new(320.0, 0.0, 336.0), Vec3::NEG_Z),
        );
        let screen = camera
            .world_to_viewport(&gt, Vec3::new(448.0, 16.0, 384.0))
            .unwrap();
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(1600, 900)
                .with_scale_factor_override(1.0),
            ..default()
        };
        window.set_cursor_position(Some(screen));
        app.world_mut().spawn(window);
        app.world_mut().spawn((camera, gt, GasCamera));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Digit3);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        let w = app.world().resource::<Workshop>();
        assert_eq!(
            w.layout.as_ref().unwrap().units.len(),
            original.units.len() + 1,
            "{}",
            app.world().resource::<Scene>().notice
        );
        assert_eq!(
            w.layout.as_ref().unwrap().units[original.units.len()].kind,
            RangeUnitKind::Strider
        );
        assert_eq!(
            w.layout.as_ref().unwrap().units[original.units.len()].at,
            [448, 16, 384]
        );
        assert!(w.pending.is_some());
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        *keys = default();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyZ);
        app.update();
        assert_eq!(
            app.world().resource::<Workshop>().layout.as_ref(),
            Some(&original)
        );
        // The same input system accepts RTS commands with no keyboard keys.
        app.insert_resource(panel::Panel::new(true, false))
            .insert_resource(GasInput::default())
            .init_resource::<super::super::ui_snapshot::UiSnapshot>();
        app.add_systems(
            Update,
            (
                panel::actions.before(input),
                panel::release_keys.after(input),
            ),
        );
        *app.world_mut().resource_mut::<ButtonInput<KeyCode>>() = default();
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        app.world_mut().resource_mut::<Workshop>().pending = None;
        app.world_mut()
            .spawn((panel::Action::Play, Interaction::Pressed));
        app.update();
        assert!(!app.world().resource::<Workshop>().editing);
        assert!(app.world().resource::<Scene>().sim.player);
        assert_eq!(app.world().resource::<Scene>().sim.fire_tick, u32::MAX);
        let screen = {
            let world = app.world_mut();
            let mut q = world.query_filtered::<(&Camera, &GlobalTransform), With<GasCamera>>();
            let (c, g) = q.single(world).unwrap();
            c.world_to_viewport(g, Vec3::new(245.0, 16.0, 340.0))
                .unwrap()
        };
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world)
                .unwrap()
                .set_cursor_position(Some(screen));
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            for _ in 0..350 {
                scene.sim.step();
            }
            assert!(
                (scene.sim.gun.at[0] - 245).abs() < 8,
                "mouse move {:?}",
                scene.sim.gun.at
            );
        }
        let screen = {
            let world = app.world_mut();
            let mut q = world.query_filtered::<(&Camera, &GlobalTransform), With<GasCamera>>();
            let (c, g) = q.single(world).unwrap();
            c.world_to_viewport(g, Vec3::new(359.0, 40.0, 312.0))
                .unwrap()
        };
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world)
                .unwrap()
                .set_cursor_position(Some(screen));
        }
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        assert_eq!(app.world().resource::<Scene>().sim.attack, Some(0));
        // A click on the panel executes its action and cannot issue a ground order.
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world)
                .unwrap()
                .set_cursor_position(Some(Vec2::new(40.0, 40.0)));
        }
        app.world_mut()
            .spawn((panel::Action::Stop, Interaction::Pressed));
        app.update();
        assert!(app.world().resource::<Scene>().sim.attack.is_none());
        // Auto attack is a mouse-only command and Stop cancels its mode.
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        let auto = app
            .world_mut()
            .spawn((panel::Action::AutoAttack, Interaction::Pressed))
            .id();
        app.update();
        assert!(app.world().resource::<Scene>().sim.auto_attack);
        app.world_mut().entity_mut(auto).insert(Interaction::None);
        app.world_mut()
            .spawn((panel::Action::Stop, Interaction::Pressed));
        app.update();
        assert!(!app.world().resource::<Scene>().sim.auto_attack);
        assert!(app
            .world()
            .resource::<Scene>()
            .sim
            .gun
            .motion
            .path
            .is_empty());
        app.world_mut()
            .spawn((panel::Action::Scenario(2), Interaction::Pressed));
        app.update();
        let edit = app.world().resource::<Workshop>();
        let (config, layout) = edit.pending.as_ref().unwrap_or_else(|| {
            panic!(
                "scenario did not rebuild: {}",
                app.world().resource::<Scene>().notice
            )
        });
        assert_eq!(edit.zone, 2);
        assert_eq!(layout.gun, layout.zones[2].spawn);
        assert_eq!(layout.target, layout.zones[2].target);
        assert_eq!(config.delivery, Delivery::Blast);
        assert!(layout.course.as_ref().unwrap().patrols.is_empty());
        assert_eq!(app.world().resource::<Scene>().power, 1000);
        assert!(!app.world().resource::<panel::Panel>().drive);
        assert!(app
            .world()
            .resource::<panel::Panel>()
            .scenario_run
            .is_some());
        app.world_mut()
            .spawn((panel::Action::Scenario(9), Interaction::Pressed));
        app.update();
        let edit = app.world().resource::<Workshop>();
        let (config, layout) = edit
            .pending
            .as_ref()
            .expect("forest scenario did not rebuild");
        assert_eq!(config.delivery, Delivery::Kinetic);
        let patrols = &layout.course.as_ref().unwrap().patrols;
        assert_eq!(patrols.len(), 1);
        assert_eq!(patrols[0].unit, 7);

        // A real pointer drag in battle selects two allies, never enemies.
        let mut battle_layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        battle_layout.battle = true;
        for (id, unit) in battle_layout.units.iter_mut().enumerate() {
            unit.allied = id < 2;
        }
        let cfg = app.world().resource::<Scene>().sim.config.clone();
        let mut battle = BlastRange::with_layout(cfg, battle_layout.clone()).unwrap();
        battle.start_battle().unwrap();
        app.world_mut().resource_mut::<Scene>().sim = battle;
        {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.layout = Some(battle_layout);
            edit.editing = false;
            edit.controlled = None;
            edit.selected = None;
            edit.selected_units.clear();
        }
        let (start, end) = {
            let world = app.world_mut();
            let mut q = world.query_filtered::<(&Camera, &GlobalTransform), With<GasCamera>>();
            let (camera, transform) = q.single(world).unwrap();
            let a = camera
                .world_to_viewport(transform, Vec3::new(359.0, 16.0, 312.0))
                .unwrap();
            let b = camera
                .world_to_viewport(transform, Vec3::new(439.0, 16.0, 336.0))
                .unwrap();
            (a.min(b) - Vec2::splat(8.0), a.max(b) + Vec2::splat(8.0))
        };
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world)
                .unwrap()
                .set_cursor_position(Some(start));
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<Workshop>().drag_start.is_some());
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world).unwrap().set_cursor_position(Some(end));
        }
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        assert_eq!(app.world().resource::<Workshop>().selected_units, [0, 1]);
        assert!(app.world().resource::<Workshop>().drag_start.is_none());
        assert!(app.world().resource::<Workshop>().drag_current.is_none());
        // Focus loss may leave the mouse resource pressed with its cursor
        // still inside. Cancel the gesture rather than resuming on return.
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.drag_start = Some(start);
            edit.drag_current = Some(end);
        }
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world).unwrap().focused = false;
        }
        let zoom = app.world().resource::<Workshop>().zoom;
        let window_entity = {
            let world = app.world_mut();
            world
                .query_filtered::<Entity, With<Window>>()
                .single(world)
                .unwrap()
        };
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: 3.0,
            window: window_entity,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        assert!(app.world().resource::<Workshop>().drag_start.is_none());
        assert!(app.world().resource::<Workshop>().drag_current.is_none());
        assert_eq!(app.world().resource::<Workshop>().selected_units, [0, 1]);
        assert_eq!(
            app.world().resource::<Workshop>().zoom,
            zoom,
            "unfocused wheel must not change the camera"
        );
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world).unwrap().focused = true;
        }
        app.update();
        assert!(app.world().resource::<Workshop>().drag_start.is_none());
        // Losing focus may suppress just_released; stale rectangle state must
        // still disappear on the next update without the button held.
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.drag_start = Some(start);
            edit.drag_current = Some(end);
        }
        app.update();
        assert!(app.world().resource::<Workshop>().drag_start.is_none());
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.drag_start = Some(start);
            edit.drag_current = Some(end);
        }
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world).unwrap().set_cursor_position(None);
        }
        app.update();
        assert!(app.world().resource::<Workshop>().drag_start.is_none());
        let enemy = {
            let world = app.world_mut();
            let mut q = world.query_filtered::<(&Camera, &GlobalTransform), With<GasCamera>>();
            let (camera, transform) = q.single(world).unwrap();
            camera
                .world_to_viewport(transform, Vec3::new(300.0, 20.0, 445.0))
                .unwrap()
        };
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        {
            let world = app.world_mut();
            let mut q = world.query::<&mut Window>();
            q.single_mut(world)
                .unwrap()
                .set_cursor_position(Some(enemy));
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        assert!(app.world().resource::<Scene>().sim.battle.actors[..2]
            .iter()
            .all(|actor| actor.order == sim_core::blast::battle::Order::Attack(2)));
    }

    #[test]
    fn control_groups_bind_recall_prune_dead_and_double_tap_focuses_preserving_zoom() {
        use std::time::Duration;
        let (workshop, c) = fixture();
        let mut layout = workshop.layout.unwrap();
        layout.size = [640, 256, 640];
        layout.battle = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [64, 16, 64];
        layout.target = [580, 16, 580];
        layout.clear_min = [1, 1];
        layout.clear_max = [639, 639];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [640, 256, 640],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [640, 16, 640],
                material: 1,
            },
        ];
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [180, 16, 200],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [340, 16, 360],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [520, 16, 480],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(c, layout.clone()).unwrap();
        sim.start_battle().unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.editing = false;
        edit.zoom = 0.62;
        edit.selected_units = vec![0, 1];
        edit.controlled = Some(0);
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.init_resource::<ControlGroups>()
            .init_resource::<Time>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);
        app.world_mut().spawn(Window {
            focused: true,
            ..default()
        });

        // Ctrl+1 binds living allied units [0, 1].
        {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.press(KeyCode::ControlLeft);
            keys.press(KeyCode::Digit1);
        }
        app.update();
        assert_eq!(app.world().resource::<ControlGroups>().0[0], vec![0, 1]);
        assert_eq!(app.world().resource::<ControlGroups>().group_of(1), Some(1));
        assert_eq!(app.world().resource::<ControlGroups>().group_of(2), None);

        // Deselect, then single-press 1 to recall without moving camera or changing zoom.
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.selected_units.clear();
            edit.controlled = None;
            edit.pan = Vec2::ZERO;
        }
        app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(500));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Digit1);
        app.update();
        assert_eq!(app.world().resource::<Workshop>().selected_units, vec![0, 1]);
        assert_eq!(app.world().resource::<Workshop>().pan, Vec2::ZERO);
        assert_eq!(app.world().resource::<Workshop>().zoom, 0.62);

        // Second press within 0.35s pans camera to group centre of mass (260, 280) while keeping zoom 0.62.
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(180));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Digit1);
        app.update();
        let edit = app.world().resource::<Workshop>();
        assert_eq!(edit.zoom, 0.62);
        assert_ne!(edit.pan, Vec2::ZERO);

        // Dead units are pruned automatically on recall.
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        app.world_mut().resource_mut::<Scene>().sim.units[0].status.alive = false;
        app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(600));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Digit1);
        app.update();
        assert_eq!(app.world().resource::<ControlGroups>().0[0], vec![1]);
        assert_eq!(app.world().resource::<Workshop>().selected_units, vec![1]);

        // Empty control group keys (`2`, `3`) must still be consumed in battle
        // so they never leak into solo-range camera shortcuts.
        for empty_key in [KeyCode::Digit2, KeyCode::Digit3] {
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(empty_key);
            app.update();
            assert!(
                !app.world()
                    .resource::<ButtonInput<KeyCode>>()
                    .just_pressed(empty_key),
                "empty battle control group {empty_key:?} must be consumed"
            );
            assert_eq!(app.world().resource::<Workshop>().selected_units, vec![1]);
        }
    }

    #[test]
    fn projected_hull_box_select_catches_chassis_edges_and_prioritizes_mobile_units() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        let (workshop, c) = fixture();
        let mut layout = workshop.layout.unwrap();
        layout.size = [768, 384, 768];
        layout.battle = true;
        layout.gun_point = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [48, 16, 700];
        layout.target = [720, 16, 700];
        layout.clear_min = [1, 1];
        layout.clear_max = [767, 767];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [768, 384, 768],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [768, 16, 768],
                material: 1,
            },
        ];
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::KilFactoryT1,
                allied: true,
                at: [384, 16, 280],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [160, 16, 640],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [420, 16, 640],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [600, 16, 640],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(c, layout.clone()).unwrap();
        sim.start_free_control().unwrap();

        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-384.0, -340.0), Vec2::new(384.0, 340.0)),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(384.0, 360.0, 384.0)
                .looking_at(Vec3::new(384.0, 0.0, 384.0), Vec3::NEG_Z),
        );

        // 1) Dragging across the nose edge of Tank 2 selects it even when its centre is outside.
        let tank_center_px = camera
            .world_to_viewport(&gt, Vec3::new(420.0, 16.0, 640.0))
            .unwrap();
        let nose_lo = camera
            .world_to_viewport(&gt, Vec3::new(442.0, 16.0, 630.0))
            .unwrap();
        let nose_hi = camera
            .world_to_viewport(&gt, Vec3::new(470.0, 16.0, 650.0))
            .unwrap();
        let rect = Rect::from_corners(nose_lo, nose_hi);
        assert!(
            !rect.contains(tank_center_px),
            "centre {tank_center_px:?} must be outside edge box {rect:?}"
        );
        assert_eq!(
            battle_units_in_screen_rect(&sim, &camera, &gt, nose_lo, nose_hi),
            vec![2]
        );

        // 2) Dragging across only structures (KilFactoryT1 corner or TurretT1) selects structures normally.
        let factory_corner_a = camera
            .world_to_viewport(&gt, Vec3::new(660.0, 40.0, 480.0))
            .unwrap();
        let factory_corner_b = camera
            .world_to_viewport(&gt, Vec3::new(695.0, 40.0, 515.0))
            .unwrap();
        assert_eq!(
            battle_units_in_screen_rect(&sim, &camera, &gt, factory_corner_a, factory_corner_b),
            vec![0]
        );

        // 3) Mixed drag over KilFactoryT1 + TurretT1 + allied Tank + enemy Tank filters to mobile
        // combat units unless Alt is held.
        let all_a = Vec2::new(20.0, 20.0);
        let all_b = Vec2::new(1580.0, 880.0);
        assert_eq!(
            battle_units_in_screen_rect_filtered(&sim, &camera, &gt, all_a, all_b, false),
            vec![2]
        );
        assert_eq!(
            battle_units_in_screen_rect_filtered(&sim, &camera, &gt, all_a, all_b, true),
            vec![0, 1, 2]
        );

        // Verify live Alt modifier through `workbench::input`.
        let mut edit = Workshop::new(Some(layout), false);
        edit.editing = false;
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(1600, 900)
                .with_scale_factor_override(1.0),
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(all_a));
        app.world_mut().spawn(window);
        app.world_mut().spawn((camera, gt, GasCamera));

        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(all_b));
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        assert_eq!(app.world().resource::<Workshop>().selected_units, vec![2]);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::AltLeft);
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(all_a));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(all_b));
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        assert_eq!(
            app.world().resource::<Workshop>().selected_units,
            vec![0, 1, 2]
        );
    }

    #[test]
    fn double_click_allied_unit_selects_same_kind_on_screen_only() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use std::time::Duration;
        let (workshop, c) = fixture();
        let mut layout = workshop.layout.unwrap();
        layout.size = [1024, 256, 1024];
        layout.battle = true;
        layout.gun_point = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [48, 16, 48];
        layout.target = [960, 16, 960];
        layout.clear_min = [1, 1];
        layout.clear_max = [1023, 1023];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 256, 1024],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 16, 1024],
                material: 1,
            },
        ];
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [250, 16, 300],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [390, 16, 340],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [920, 16, 920],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Strider,
                allied: true,
                at: [320, 16, 240],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [320, 16, 410],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(c, layout.clone()).unwrap();
        sim.start_free_control().unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.editing = false;
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.init_resource::<Time>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);

        // Camera views world X in [120..520], Z in [170..470]: units 0, 1, 3, 4 are on-screen,
        // while allied Tank 2 at (920, 920) is strictly off-screen.
        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-200.0, -150.0), Vec2::new(200.0, 150.0)),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(320.0, 300.0, 320.0)
                .looking_at(Vec3::new(320.0, 0.0, 320.0), Vec3::NEG_Z),
        );
        let tank0_px = camera
            .world_to_viewport(&gt, Vec3::new(250.0, 30.0, 300.0))
            .unwrap();
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(1600, 900)
                .with_scale_factor_override(1.0),
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(tank0_px));
        app.world_mut().spawn(window);
        app.world_mut().spawn((camera, gt, GasCamera));

        let click_lmb = |app: &mut App| {
            let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            mouse.reset_all();
            mouse.press(MouseButton::Left);
            app.update();
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .clear();
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .release(MouseButton::Left);
            app.update();
        };

        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_millis(500));
        click_lmb(&mut app);
        assert_eq!(app.world().resource::<Workshop>().selected_units, vec![0]);
        assert_eq!(app.world().resource::<Workshop>().controlled, Some(0));

        // Second click within 0.35s selects all on-screen allied Tanks [0, 1] only.
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_millis(180));
        click_lmb(&mut app);
        assert_eq!(
            app.world().resource::<Workshop>().selected_units,
            vec![0, 1]
        );
        assert_eq!(app.world().resource::<Workshop>().controlled, Some(0));
        assert_eq!(
            app.world().resource::<Scene>().notice,
            "Выбрано на экране: 2"
        );
    }

    #[test]
    fn compute_line_front_slots_orders_diagonal_front_without_overlap_or_crossing() {
        let (workshop, c) = fixture();
        let mut layout = workshop.layout.unwrap();
        layout.size = [640, 256, 640];
        layout.battle = true;
        layout.gun_point = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [48, 16, 48];
        layout.target = [580, 16, 580];
        layout.clear_min = [1, 1];
        layout.clear_max = [639, 639];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [640, 256, 640],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [640, 16, 640],
                material: 1,
            },
        ];
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [120, 16, 480],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [150, 16, 260],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [260, 16, 440],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [310, 16, 290],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(c, layout).unwrap();
        sim.start_free_control().unwrap();

        let front_a = [160, 140];
        let front_b = [520, 340];
        let slots = compute_line_front_slots(&sim, &[0, 1, 2, 3], front_a, front_b);
        assert_eq!(slots.len(), 4);
        let mut actors: Vec<usize> = slots.iter().map(|&(id, _)| id).collect();
        actors.sort_unstable();
        assert_eq!(actors, vec![0, 1, 2, 3]);

        // Slots progress monotonically along `front_a -> front_b`.
        let dir = [
            f64::from(front_b[0] - front_a[0]),
            f64::from(front_b[1] - front_a[1]),
        ];
        let projections: Vec<f64> = slots
            .iter()
            .map(|&(_, s)| f64::from(s[0] - front_a[0]) * dir[0] + f64::from(s[1] - front_a[1]) * dir[1])
            .collect();
        for w in projections.windows(2) {
            assert!(w[1] > w[0], "slots must be ordered along A->B: {slots:?}");
        }

        // Pairwise non-overlapping and zero crossing trajectories.
        for i in 0..slots.len() {
            for j in (i + 1)..slots.len() {
                let (ai, si) = slots[i];
                let (aj, sj) = slots[j];
                let dx = i64::from(si[0] - sj[0]);
                let dz = i64::from(si[1] - sj[1]);
                assert!(
                    dx * dx + dz * dz >= 50 * 50,
                    "slots overlap: {si:?} vs {sj:?}"
                );
                let pi = [
                    sim.units[ai].motion.pos[0].to_f64_lossy(),
                    sim.units[ai].motion.pos[2].to_f64_lossy(),
                ];
                let pj = [
                    sim.units[aj].motion.pos[0].to_f64_lossy(),
                    sim.units[aj].motion.pos[2].to_f64_lossy(),
                ];
                assert!(
                    !segments_cross_or_invert(
                        pi,
                        [f64::from(si[0]), f64::from(si[1])],
                        pj,
                        [f64::from(sj[0]), f64::from(sj[1])],
                    ),
                    "trajectories crossed: ({ai}: {pi:?}->{si:?}) vs ({aj}: {pj:?}->{sj:?})"
                );
            }
        }

        // Narrow front triggers multi-rank packing while preserving separation and non-crossing.
        let compact = compute_line_front_slots(&sim, &[0, 1, 2, 3], [260, 180], [340, 180]);
        assert_eq!(compact.len(), 4);
        for i in 0..compact.len() {
            for j in (i + 1)..compact.len() {
                let (_, si) = compact[i];
                let (_, sj) = compact[j];
                let dx = i64::from(si[0] - sj[0]);
                let dz = i64::from(si[1] - sj[1]);
                assert!(dx * dx + dz * dz >= 40 * 40, "multi-rank overlap: {compact:?}");
            }
        }
    }

    #[test]
    fn rmb_drag_line_front_and_mining_swath_dispatch_distinct_goals_on_release() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use sim_core::blast::battle::Order;
        let (workshop, c) = fixture();
        let mut layout = workshop.layout.unwrap();
        layout.size = [1024, 256, 1024];
        layout.battle = true;
        layout.gun_point = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.economy = Some(modding::range_economy::RangeEconomy::stock());
        layout.gun = [48, 16, 48];
        layout.target = [960, 16, 960];
        layout.clear_min = [1, 1];
        layout.clear_max = [1023, 1023];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 256, 1024],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 16, 1024],
                material: 1,
            },
        ];
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [180, 16, 480],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [320, 16, 480],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [460, 16, 480],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [240, 16, 780],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [620, 16, 780],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(c, layout.clone()).unwrap();
        sim.start_free_control().unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.editing = false;
        edit.selected_units = vec![0, 1, 2];
        edit.controlled = Some(0);
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);

        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-512.0, -384.0), Vec2::new(512.0, 384.0)),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(512.0, 300.0, 512.0)
                .looking_at(Vec3::new(512.0, 0.0, 512.0), Vec3::NEG_Z),
        );
        let front_start_px = camera
            .world_to_viewport(&gt, Vec3::new(160.0, 16.0, 180.0))
            .unwrap();
        let front_end_px = camera
            .world_to_viewport(&gt, Vec3::new(460.0, 16.0, 300.0))
            .unwrap();
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(1600, 900)
                .with_scale_factor_override(1.0),
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(front_start_px));
        app.world_mut().spawn(window);
        app.world_mut().spawn((camera.clone(), gt, GasCamera));

        // 1) RMB drag release dispatches distinct FormationMove line-front slots across Tanks [0, 1, 2].
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        assert!(app.world().resource::<Workshop>().rmb_drag_start.is_some());
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(front_end_px));
        app.update();
        assert!(app.world().resource::<Workshop>().rmb_drag_current.is_some());
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Right);
        app.update();
        assert!(app.world().resource::<Workshop>().rmb_drag_start.is_none());
        assert!(app.world().resource::<Workshop>().rmb_drag_current.is_none());
        let scene = app.world().resource::<Scene>();
        assert_eq!(scene.notice, "Рубеж назначен · юнитов: 3");
        let goals: Vec<[i32; 2]> = (0..3)
            .map(|id| {
                assert_eq!(scene.sim.battle.actors[id].order, Order::Move);
                scene.sim.units[id]
                    .motion
                    .destination
                    .expect("line-front destination")
            })
            .collect();
        assert_ne!(goals[0], goals[1]);
        assert_ne!(goals[1], goals[2]);
        assert_ne!(goals[0], goals[2]);

        // 2) Ctrl + RMB drag with Crawlers [3, 4] distributes distinct Order::Dig swath targets.
        {
            let mut edit = app.world_mut().resource_mut::<Workshop>();
            edit.selected_units = vec![3, 4];
            edit.controlled = Some(3);
        }
        let swath_start_px = camera
            .world_to_viewport(&gt, Vec3::new(160.0, 16.0, 380.0))
            .unwrap();
        let swath_end_px = camera
            .world_to_viewport(&gt, Vec3::new(400.0, 16.0, 380.0))
            .unwrap();
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ControlLeft);
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(swath_start_px));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(swath_end_px));
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Right);
        app.update();
        let scene = app.world().resource::<Scene>();
        assert_eq!(scene.notice, "Полоса выработки · машин: 2");
        let Order::Dig(dig_a) = scene.sim.battle.actors[3].order else {
            panic!("expected Dig on crawler 3: {:?}", scene.sim.battle.actors[3].order);
        };
        let Order::Dig(dig_b) = scene.sim.battle.actors[4].order else {
            panic!("expected Dig on crawler 4: {:?}", scene.sim.battle.actors[4].order);
        };
        assert!(
            (dig_a[0] - dig_b[0]).abs() >= 100,
            "crawlers must spread along mining swath: {dig_a:?} vs {dig_b:?}"
        );
    }

    #[test]
    fn rmb_drag_preview_until_release_emits_zero_press_commands_and_cancels_cleanly() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use sim_core::blast::battle::{commands::Command, Order};

        let (workshop, c) = fixture();
        let mut layout = workshop.layout.unwrap();
        layout.size = [1024, 256, 1024];
        layout.battle = true;
        layout.gun_point = true;
        layout.idle_enemies = true;
        layout.course = None;
        layout.ready = None;
        layout.shields.clear();
        layout.unit_yaws.clear();
        layout.gun = [48, 16, 48];
        layout.target = [960, 16, 960];
        layout.clear_min = [1, 1];
        layout.clear_max = [1023, 1023];
        layout.blocks = vec![
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 256, 1024],
                material: 0,
            },
            modding::range::RangeBlock {
                min: [0; 3],
                max: [1024, 16, 1024],
                material: 1,
            },
        ];
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [180, 16, 480],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [320, 16, 480],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(c, layout.clone()).unwrap();
        sim.start_free_control().unwrap();
        let mut edit = Workshop::new(Some(layout), false);
        edit.editing = false;
        edit.selected_units = vec![0, 1];
        edit.controlled = Some(0);
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, input);

        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-512.0, -384.0), Vec2::new(512.0, 384.0)),
            near: 1.0,
            far: 1200.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(512.0, 300.0, 512.0)
                .looking_at(Vec3::new(512.0, 0.0, 512.0), Vec3::NEG_Z),
        );
        let p_start = camera
            .world_to_viewport(&gt, Vec3::new(200.0, 16.0, 220.0))
            .unwrap();
        let p_sub_threshold = p_start + Vec2::new(4.0, 3.0);
        let p_far = camera
            .world_to_viewport(&gt, Vec3::new(480.0, 16.0, 280.0))
            .unwrap();
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(1600, 900)
                .with_scale_factor_override(1.0),
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(p_start));
        app.world_mut().spawn(window);
        app.world_mut().spawn((camera, gt, GasCamera));

        // 1. Sub-threshold click: ZERO commands emitted on press/hold, single-click FormationMove on release.
        app.world_mut()
            .resource_mut::<Scene>()
            .sim
            .start_command_capture(16)
            .unwrap();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(p_sub_threshold));
        app.update();
        {
            let trace = app
                .world_mut()
                .resource_mut::<Scene>()
                .sim
                .finish_command_capture()
                .unwrap();
            assert!(
                trace.records.is_empty(),
                "RMB press/hold must emit zero authoritative commands: {:?}",
                trace.records
            );
        }
        app.world_mut()
            .resource_mut::<Scene>()
            .sim
            .start_command_capture(16)
            .unwrap();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Right);
        app.update();
        {
            let trace = app
                .world_mut()
                .resource_mut::<Scene>()
                .sim
                .finish_command_capture()
                .unwrap();
            assert_eq!(
                trace.records.len(),
                2,
                "sub-threshold release must emit one FormationMove per selected mobile unit"
            );
            assert!(trace
                .records
                .iter()
                .all(|r| matches!(r.command, Command::FormationMove { .. })));
        }

        // 2. Shift-queued line drag: ZERO commands on press/hold, QueueOrder on release, NEVER CancelLastOrder.
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(p_start));
        app.world_mut()
            .resource_mut::<Scene>()
            .sim
            .start_command_capture(16)
            .unwrap();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(p_far));
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Right);
        app.update();
        {
            let trace = app
                .world_mut()
                .resource_mut::<Scene>()
                .sim
                .finish_command_capture()
                .unwrap();
            assert_eq!(trace.records.len(), 2);
            assert!(
                trace
                    .records
                    .iter()
                    .all(|r| matches!(r.command, Command::QueueOrder { order: Order::Move, .. })),
                "Shift line drag must emit only QueueOrder without CancelLastOrder: {:?}",
                trace.records
            );
        }
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();

        // 3. Escape mid-drag cancels cleanly; subsequent release emits ZERO commands.
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        app.world_mut()
            .query::<&mut Window>()
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(p_start));
        app.world_mut()
            .resource_mut::<Scene>()
            .sim
            .start_command_capture(16)
            .unwrap();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        assert!(app.world().resource::<Workshop>().rmb_drag_start.is_none());
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Right);
        app.update();
        {
            let trace = app
                .world_mut()
                .resource_mut::<Scene>()
                .sim
                .finish_command_capture()
                .unwrap();
            assert!(trace.records.is_empty(), "cancelled drag must emit zero commands on release");
        }

        // 4. Generation bump mid-drag cancels cleanly; subsequent release emits ZERO commands.
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        app.world_mut()
            .resource_mut::<Scene>()
            .sim
            .start_command_capture(16)
            .unwrap();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut().resource_mut::<Scene>().generation += 1;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Right);
        app.update();
        {
            let trace = app
                .world_mut()
                .resource_mut::<Scene>()
                .sim
                .finish_command_capture()
                .unwrap();
            assert!(trace.records.is_empty(), "generation change must discard pending RMB drag");
        }
    }

    #[test]
    #[ignore = "manual R&D micro-benchmark"]
    fn bench_screen_projector_box_select_1000_and_5000_units() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use std::time::Instant;

        let (workshop, c) = fixture();
        let mut base_layout = workshop.layout.unwrap();
        base_layout.size = [512, 128, 512];
        base_layout.battle = true;
        base_layout.gun_point = true;
        base_layout.idle_enemies = true;
        base_layout.course = None;
        base_layout.ready = None;
        base_layout.shields.clear();
        base_layout.unit_yaws.clear();
        base_layout.units.clear();
        base_layout.blocks = vec![
            RangeBlock {
                min: [0; 3],
                max: [512, 128, 512],
                material: 0,
            },
            RangeBlock {
                min: [0; 3],
                max: [512, 16, 512],
                material: 1,
            },
        ];
        let mut sim = BlastRange::with_layout(c, base_layout).unwrap();

        let projection = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-1200.0, -675.0), Vec2::new(1200.0, 675.0)),
            near: 1.0,
            far: 4000.0,
            ..OrthographicProjection::default_3d()
        };
        let mut camera = Camera::default();
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::from(
            Transform::from_xyz(1500.0, 900.0, 1500.0)
                .looking_at(Vec3::new(1500.0, 0.0, 1500.0), Vec3::NEG_Z),
        );
        let box_a = Vec2::new(180.0, 120.0);
        let box_b = Vec2::new(1420.0, 780.0);

        for count in [1_000usize, 5_000usize] {
            let cols = (count as f64).sqrt().ceil() as usize;
            sim.units.clear();
            sim.layout.as_mut().unwrap().units.clear();
            for i in 0..count {
                let x = 200 + (i % cols) as i32 * 36;
                let z = 200 + (i / cols) as i32 * 36;
                let kind = match i % 8 {
                    0 => RangeUnitKind::TurretT1,
                    1 | 2 => RangeUnitKind::Strider,
                    _ => RangeUnitKind::Tank,
                };
                let mut u = sim_core::blast::RangeUnit::of_kind(kind, [x, 16, z]);
                u.motion.drive.head = ((i as i32) * 7919) & (fx::angle::FULL - 1);
                let head = u.motion.drive.head;
                u.update_pose(head);
                let allied = i % 5 != 0;
                sim.layout.as_mut().unwrap().units.push(RangeUnitDef {
                    allied,
                    kind,
                    at: [x, 16, z],
                    weapon: None,
                });
                sim.units.push(u);
            }

            let mut samples_us = Vec::with_capacity(120);
            let mut selected_len = 0usize;
            for _ in 0..120 {
                let t0 = Instant::now();
                let projector = ScreenProjector::from_camera(&camera, &gt).unwrap();
                let ids = battle_units_in_projected_rect(&sim, &projector, box_a, box_b, false);
                samples_us.push(t0.elapsed().as_secs_f64() * 1e6);
                selected_len = ids.len();
            }
            assert!(selected_len > 0);
            samples_us.sort_by(f64::total_cmp);
            let med = samples_us[samples_us.len() / 2];
            let mean = samples_us.iter().sum::<f64>() / samples_us.len() as f64;
            println!(
                "BENCH workbench::ScreenProjector units={count}: median_us={med:.2} mean_us={mean:.2} selected={selected_len}"
            );
        }
    }
}

#[cfg(test)]
mod subsoil_tests {
    use super::*;
    fn workshop() -> Workshop {
        Workshop::new(
            Some(
                RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron"))
                    .unwrap()
                    .with_ground_level(80)
                    .unwrap(),
            ),
            false,
        )
    }
    #[test]
    fn battle_and_every_mission_keep_the_deep_ground_and_valid_spawn_heights() {
        let config = super::super::config(false, false);
        let mut w = workshop();
        w.battle_preset(config).unwrap();
        assert_eq!(w.layout.as_ref().unwrap().ground_level, 80);
        assert!(w
            .layout
            .as_ref()
            .unwrap()
            .units
            .iter()
            .all(|u| u.at[1] >= 80));
        w.range_mode(config).unwrap();
        assert_eq!(w.layout.as_ref().unwrap().ground_level, 80);
        for id in 0..modding::range_skirmish::STOCK.len() {
            w.skirmish(id as u8, config)
                .unwrap_or_else(|error| panic!("mission {id}: {error}"));
            let l = w.layout.as_ref().unwrap();
            assert_eq!(l.ground_level, 80, "mission {id}");
            assert!(l.units.iter().all(|u| u.at[1] >= 80), "mission {id}");
        }
        let mut w = workshop();
        w.battle_world(config).unwrap();
        assert_eq!(w.layout.as_ref().unwrap().ground_level, 80);
        assert!(w
            .layout
            .as_ref()
            .unwrap()
            .units
            .iter()
            .all(|u| u.at[1] >= 80));
    }
    #[test]
    fn raised_camera_frames_have_identical_magnification() {
        let a = RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        let b = a.clone().with_ground_level(80).unwrap();
        let offset = Vec3::new(-155.0, 420.0, 320.0);
        for (a, b) in a.zones.iter().zip(&b.zones) {
            let (p, h) = sector_frame(a, offset, 16.0 / 9.0);
            let (q, k) = sector_frame(b, offset, 16.0 / 9.0);
            assert!((h - k).abs() < 0.001);
            assert!((q - p - Vec3::Y * 64.0).length() < 0.001);
        }
        let (p, h) = whole_map_frame(a.size, 16, offset, 16.0 / 9.0);
        let (q, k) = whole_map_frame(b.size, 80, offset, 16.0 / 9.0);
        assert!((h - k).abs() < 0.001);
        assert!((q - p - Vec3::Y * 64.0).length() < 0.001);
    }

    #[test]
    fn rotate_action_consumes_synthetic_q_while_ctrl_is_held_without_triggering_quit() {
        use super::super::session_input;
        let layout = RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        let scene = Scene {
            generation: 0,
            sim,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 100,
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
            skip_delta: true,
            notice: String::new(),
        };
        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(Workshop::new(Some(layout), true))
            .insert_resource(panel::Panel::new(true, false))
            .insert_resource(GasInput::default())
            .init_resource::<super::super::ui_snapshot::UiSnapshot>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_systems(Update, (panel::actions, input).chain());
        app.world_mut().spawn(Window {
            focused: true,
            ..default()
        });
        app.world_mut()
            .spawn((Camera::default(), GlobalTransform::default(), GasCamera));
        // 1. Hold physical ControlLeft and click Rotate (`Action::Rotate`): rotates block without triggering Ctrl+Q.
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ControlLeft);
        let btn = app
            .world_mut()
            .spawn((panel::Action::Rotate, Interaction::Pressed))
            .id();
        app.update();
        assert!(app.world().resource::<Workshop>().rotate);
        let keys = app.world().resource::<ButtonInput<KeyCode>>();
        assert!(!keys.just_pressed(KeyCode::KeyQ));
        let ctx = session_input::Context {
            battle_mode: false,
            pilot_active: false,
            pilot_consumed_escape: false,
            workshop_editing: true,
            rail_planning: false,
            lab_active: false,
            has_layout_file: false,
            has_selection: false,
            ui_scene_request: None,
        };
        let out = session_input::evaluate(keys, ctx, true);
        assert!(
            !out.quit_requested,
            "Action::Rotate under held Ctrl must not trigger Ctrl+Q exit"
        );

        // 2. Physical Ctrl+Q while editing must NOT be swallowed by block rotation and must still request quit.
        *app.world_mut().get_mut::<Interaction>(btn).unwrap() = Interaction::None;
        {
            let mut k = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            k.clear_just_pressed(KeyCode::ControlLeft);
            k.press(KeyCode::KeyQ);
        }
        app.update();
        assert!(
            app.world().resource::<Workshop>().rotate,
            "physical Ctrl+Q must not toggle block rotation"
        );
        let keys = app.world().resource::<ButtonInput<KeyCode>>();
        assert!(keys.just_pressed(KeyCode::KeyQ));
        let out2 = session_input::evaluate(keys, ctx, true);
        assert!(out2.quit_requested, "physical Ctrl+Q in editor mode must still quit");
    }
}
