//! One cursor owner and one set of commands for all rail buttons and keys.
//! The same dock presents track design, depot configuration and train routing.
use super::*;
use bevy::ui::RelativeCursorPosition;
use panel::theme;
use sim_core::blast::rail::{DepotWait, RailCouplingIssue, RailPlanIssue, RailTractionIssue, TrackFault};

const NO_STORE: &str = "На карте без склада стройка и ремонт недоступны";
const RAIL_SCENARIO: &str = "F10 → Колония и испытания → Железная дорога";

/// Reuse the track renderer's spans only for the current map.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct PlacementRay<'w> {
    rendered: Option<Res<'w, RailRenderState>>,
}

impl PlacementRay<'_> {
    pub(crate) fn point(
        &self,
        scene: &Scene,
        ray: Ray3d,
        allied: bool,
        car: bool,
    ) -> Option<[i32; 3]> {
        // Only terrain occludes a bridge here. The admission check handles
        // occupied lanes and vehicles without a unit search at every voxel.
        let terrain = workbench::visit_pick_ray(scene.sim.size(), ray, |p| {
            (sim_core::blast::material(&scene.sim.world, p) != 0).then_some(p)
        });
        self.rendered
            .as_deref()
            .filter(|r| r.generation == Some(scene.generation))
            .and_then(|r| {
                let target = if car {
                    deck_pick::Target::Car(allied)
                } else {
                    deck_pick::Target::Portal(allied)
                };
                r.pick_decks.intersect(ray.origin, *ray.direction, terrain, target)
            })
            .or_else(|| terrain.map(|[x, y, z]| [x, y + 1, z]))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Tool {
    #[default]
    Track,
    Repair,
    Crossing,
    Switch,
    Remove,
    Route {
        train: u16,
        stop: Option<Stop>,
    },
}

// Command::AppendRailStop uses its own wire codes, distinct from WaitMode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum Stop {
    Pause = 0,
    Load = 1,
    Unload = 2,
}

impl Stop {
    fn label(self) -> &'static str {
        match self {
            Self::Pause => "Пауза",
            Self::Load => "Погрузка",
            Self::Unload => "Выгрузка",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Act {
    Open,
    Close,
    Commit,
    Continue,
    Bend,
    Undo,
    Width(i8),
    Level,
    Tool(Tool),
    Length(i8),
    Separate,
    Couple,
    Uncouple,
    Bore,
    Loader,
    Unmount,
    Mount,
}

#[derive(Component)]
pub(super) struct Bind(pub(super) Act, pub(super) bool);

pub(super) fn issue(fault: RailPlanIssue) -> &'static str {
    match fault {
        RailPlanIssue::Geometry(TrackFault::Width) => "Уменьшите число параллельных путей",
        RailPlanIssue::Geometry(TrackFault::MissingPoints) => "Укажите начало и конец пути",
        RailPlanIssue::Geometry(TrackFault::Bounds) => "Отступите от границы карты",
        RailPlanIssue::Geometry(TrackFault::Loop) => "Точки совпали или образуют петлю",
        RailPlanIssue::Geometry(TrackFault::TooShort) => "Разнесите точки дальше друг от друга",
        RailPlanIssue::Geometry(TrackFault::Radius) => "Крутой поворот. Увеличьте радиус дуги",
        RailPlanIssue::Geometry(TrackFault::Grade) => "Крутой уклон. Удлините подъём",
        RailPlanIssue::Headroom => "Мало места над путём. Очистите трассу буром",
        RailPlanIssue::StartOverlap => "Начало перекрывает путь. Сместите первую точку",
        RailPlanIssue::EndOverlap => "Конец перекрывает путь. Сместите последнюю точку",
        RailPlanIssue::NodeLimit => "На карте достигнут предел узлов",
        RailPlanIssue::EdgeLimit => "На карте достигнут предел веток",
        RailPlanIssue::SectionLimit => "Лимит секций. Сократите длину участка",
        RailPlanIssue::Unavailable => "Нужен узел или свободная прямая без повреждений",
        RailPlanIssue::BattleEnded => "Бой завершён. Строительство закрыто",
    }
}

pub(super) fn coupling_hint(issue: RailCouplingIssue) -> &'static str {
    use RailCouplingIssue::*;
    match issue {
        SameTrain | Tail => "Подведите вагон к хвосту по той же колее",
        Lead => "Остановите ведущий состав на рельсах",
        Rear => "Остановите второй состав на рельсах",
        Hostile => "Сцеплять можно только свои составы",
        CarLimit => "Слишком много вагонов. Отцепите один",
        Width => "Для сцепки нужен более широкий путь",
        Distance => "Подведите второй состав ближе к хвосту",
        Level => "Составы на разных уровнях",
        Space => "Нужно свободное место под весь состав",
        Selection => "Среди выбранных нет подходящего состава",
    }
}

pub(super) fn instruction(p: &RailPlanner) -> &'static str {
    match p.tool {
        Tool::Repair => "ЛКМ по повреждённому пути — ремонт",
        Tool::Remove => "ЛКМ по свободному пути — снести всю ветку",
        Tool::Crossing => "ЛКМ по пути — установить переезд",
        Tool::Switch => "ЛКМ — перевести стрелку. Маршрут важнее",
        Tool::Route { stop, .. } => match stop {
            None => "ЛКМ по пути — заменить маршрут одним рейсом",
            Some(Stop::Pause) => "ЛКМ по пути — добавить остановку",
            Some(Stop::Load) => "ЛКМ по пути — ждать загрузки всех вагонов",
            Some(Stop::Unload) => "ЛКМ по пути — ждать разгрузки всех вагонов",
        },
        Tool::Track => match p.waypoints.len() {
            0 if p.end.is_some() => "ЛКМ — новая ветка · «Продолжить» — от конца",
            0 => "ЛКМ по земле или рельсам — начало пути",
            1 => "ЛКМ — конец прямой. ПКМ — убрать начало",
            2 if p.bend => "ЛКМ — закрепить конец дуги. ПКМ — прямая",
            2 if p.ready() => "Enter — строить · «Поворот» — задать дугу",
            2 => "ПКМ — убрать точку · «Поворот» — задать дугу",
            _ if p.ready() => "Enter — строить · ПКМ — изменить конец",
            _ => "ПКМ — убрать конец и выбрать точку заново",
        },
    }
}

pub(super) fn on_network(sim: &BlastRange, p: [i32; 3]) -> bool {
    nearest_track_edge_s(sim, p, 24).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    id: u16,
    s: i32,
    pub(super) at: [i32; 3],
    pub(super) lanes: u8,
}

fn target(sim: &BlastRange, tool: Tool, point: Option<[i32; 3]>) -> Option<Target> {
    let point = point?;
    if tool == Tool::Switch {
        let id = nearest_junction_node(sim, point, 120)?;
        let (at, lanes) = if let Some(r) = &sim.rails {
            let n = r.nodes.get(usize::from(id))?.as_ref()?;
            (n.pos, n.lanes)
        } else {
            let n = sim
                .published_rail
                .as_ref()?
                .rail_nodes
                .iter()
                .find(|n| n.id == id)?;
            (n.pos, n.lanes)
        };
        return Some(Target {
            id,
            s: 0,
            at,
            lanes,
        });
    }
    let (id, s) = nearest_track_edge_s(sim, point, if tool == Tool::Crossing { 80 } else { 96 })?;
    let (at, lanes) = if let Some(r) = &sim.rails {
        let lanes = r.edges.get(usize::from(id))?.as_ref()?.lanes;
        let at = r
            .sample_edge_center(id, Fx::from_int(s))?
            .pos
            .map(Fx::to_int_trunc);
        (at, lanes)
    } else {
        let sec = sim
            .published_rail
            .as_ref()?
            .sections
            .iter()
            .find(|sec| sec.edge == id && (sec.s0_cells..=sec.s1_cells).contains(&s))?;
        let index = ((s - sec.s0_cells) / sec.sample_stride_cells.max(1)) as usize;
        let sample = if s == sec.s1_cells {
            sec.samples.last()
        } else {
            sec.samples.get(index)
        }?;
        (sample.0, sec.lanes)
    };
    Some(Target { id, s, at, lanes })
}

// A repair or demolition affects the entire edge. Show both ends and the
// full width so the player can see which of two close tracks will change.
fn highlight(sim: &BlastRange, p: &mut RailPlanner) {
    p.samples.clear();
    let Some(t) = p.target else { return };
    if !matches!(p.tool, Tool::Repair | Tool::Remove) {
        return;
    }
    if let Some(r) = &sim.rails {
        let Some(edge) = r.edges.get(usize::from(t.id)).and_then(Option::as_ref) else {
            return;
        };
        let end = edge.total_len.to_int_trunc();
        let step = (end / 512).max(8) as usize;
        p.samples.extend(
            (0..end)
                .step_by(step)
                .chain(std::iter::once(end))
                .filter_map(|s| r.sample_edge_center(t.id, Fx::from_int(s)))
                .map(|c| c.pos.map(|v| v.to_f64_lossy() as f32)),
        );
    } else if let Some(frame) = &sim.published_rail {
        let mut parts: Vec<_> = frame
            .sections
            .iter()
            .filter(|sec| sec.edge == t.id)
            .collect();
        parts.sort_unstable_by_key(|sec| sec.s0_cells);
        for sec in parts {
            p.samples
                .extend(sec.samples.iter().map(|(at, _)| at.map(|v| v as f32)));
        }
        p.samples.dedup();
    }
}

#[derive(Clone, Copy)]
struct RouteInfo {
    lanes: u8,
    cargo: bool,
    derailed: bool,
    traction: Option<&'static str>,
}

fn traction_hint(issue: RailTractionIssue) -> &'static str {
    match issue {
        RailTractionIssue::NoLoco => "Нет локомотива. Нужна сцепка",
        RailTractionIssue::Engine => "Повреждён двигатель локомотива",
        RailTractionIssue::Power => "Не хватает энергии для тяги",
        RailTractionIssue::Insufficient => "Мало тяги. Укоротите состав",
    }
}

fn route_info(sim: &BlastRange, train: u16) -> Option<RouteInfo> {
    let (lanes, state, cargo) = if let Some(net) = &sim.rails {
        let t = net
            .trains
            .get(usize::from(train))?
            .as_ref()
            .filter(|t| t.allied)?;
        (t.lanes, t.state, t.cars.iter().any(|c| c.cargo.is_some()))
    } else {
        let frame = sim.published_rail.as_ref()?;
        let t = frame.trains.iter().find(|t| t.id == train && t.allied)?;
        let cargo = t.car_units.iter().any(|&uid| {
            sim.units.get(uid).is_some_and(|u| {
                u.status.alive
                    && matches!(u.kind, RangeUnitKind::RailWagon | RangeUnitKind::RailBorer)
            })
        });
        (t.lanes, t.state, cargo)
    };
    Some(RouteInfo {
        lanes,
        cargo,
        derailed: matches!(state, TrainState::Derailing | TrainState::DerailSettled),
        traction: sim.rail_traction_issue(train).map(traction_hint),
    })
}

fn route_issue(
    info: Option<RouteInfo>,
    stop: Option<Stop>,
    hit: Option<Target>,
) -> Option<&'static str> {
    let Some(info) = info else {
        return Some("Состав недоступен. Выберите другой");
    };
    if info.derailed {
        Some("Состав сошёл с рельсов. Выберите другой")
    } else if !info.cargo && matches!(stop, Some(Stop::Load | Stop::Unload)) {
        Some("Нет грузового вагона. Выберите паузу")
    } else if hit.is_some_and(|t| t.lanes < info.lanes) {
        Some("Узкий путь. Выберите ветку шириной с состав")
    } else {
        None
    }
}

fn send_train(
    sim: &mut BlastRange,
    train: u16,
    hit: Target,
    stop: Option<Stop>,
) -> Result<String, &'static str> {
    if let Some(reason) = route_issue(route_info(sim, train), stop, Some(hit)) {
        return Err(reason);
    }
    let Target {
        id: target_edge,
        s: target_s,
        ..
    } = hit;
    let command = if let Some(mode) = stop {
        Command::AppendRailStop {
            train,
            edge: target_edge,
            s: target_s,
            action: mode as u8,
        }
    } else {
        Command::DispatchTrain {
            train,
            target_edge,
            target_s,
        }
    };
    if !sim.execute_command(command).accepted() {
        Err("Нет маршрута. Проверьте стыки и состояние пути")
    } else if let Some(mode) = stop {
        Ok(format!(
            "Состав {train} · {} · ветка {target_edge}",
            mode.label()
        ))
    } else if let Some(reason) = sim.rail_traction_issue(train) {
        Ok(format!("Рейс задан · {}", traction_hint(reason)))
    } else {
        Ok(format!("Состав {train} следует к ветке {target_edge}"))
    }
}

pub(super) fn dispatch(
    sim: &mut BlastRange,
    train: u16,
    p: [i32; 3],
    append: bool,
) -> Option<String> {
    let stop = append.then_some(Stop::Pause);
    let hit = target(sim, Tool::Route { train, stop }, Some(p))?;
    Some(send_train(sim, train, hit, stop).unwrap_or_else(String::from))
}

fn service(sim: &mut BlastRange, tool: Tool, hit: Option<Target>) -> Result<String, &'static str> {
    // Repair changes even a passable damaged section to Building. Without
    // a bank that section could never reopen.
    if tool == Tool::Repair && sim.side_store(true).is_none() {
        return Err(NO_STORE);
    }
    let hit = hit.ok_or("Наведите курсор на свой путь или стрелку")?;
    if let Tool::Route { train, stop } = tool {
        return send_train(sim, train, hit, stop);
    }
    let Target { id: edge, s, .. } = hit;
    if tool == Tool::Switch {
        let out = sim.execute_command(Command::ToggleRailSwitch {
            node: edge,
            branch: None,
        });
        return if out.accepted() {
            Ok(format!("Стрелка #{edge} переведена. Заданный маршрут имеет приоритет"))
        } else {
            Err("Стрелка занята проходящим составом")
        };
    }
    let (cmd, success, rejected) = match tool {
        Tool::Repair => (
            Command::RepairRail { edge },
            "Ветка поставлена в ремонт",
            "Ремонт не требуется или путь занят",
        ),
        Tool::Remove => (
            Command::DemolishRail { edge },
            "Ветка разобрана",
            "Для сноса освободите ветку и депо",
        ),
        Tool::Crossing => (
            Command::AddRailCrossing { edge, s },
            "Переезд установлен",
            "Здесь нельзя поставить переезд. Выберите другую точку",
        ),
        _ => return Err("Выберите действие с путём"),
    };
    if sim.execute_command(cmd).accepted() {
        Ok(success.into())
    } else {
        Err(rejected)
    }
}

fn commit(p: &mut RailPlanner, scene: &mut Scene) {
    if scene.sim.side_store(true).is_none() {
        scene.notice = NO_STORE.into();
        return;
    }
    if p.waypoints.len() < 2 || p.bend {
        scene.notice = instruction(p).into();
        return;
    }
    // Always quote committed points again against current simulation state.
    p.evaluate_live(&scene.sim);
    if !p.ready() {
        scene.notice = p.reason.into();
        return;
    }
    let mut waypoints = [[0; 3]; 3];
    let count = p.waypoints.len();
    waypoints[..count].copy_from_slice(&p.waypoints);
    let result = scene.sim.execute_command(Command::BuildRail {
        waypoints,
        count: count as u8,
        lanes: p.lanes,
        allied: true,
        prebuilt: false,
    });
    if result.accepted() {
        let last = p
            .samples
            .last()
            .map(|sample| sample.map(|v| v.round() as i32))
            .or_else(|| p.waypoints.last().copied());
        let locked = p.tunnel_plane_lock;
        p.clear();
        p.end = last;
        p.tunnel_plane_lock = locked;
        scene.notice = "Ветка в очереди. Оплата по мере строительства".into();
    } else {
        p.evaluate_live(&scene.sim);
        let reason = if p.valid {
            "Заказ не принят. Проверьте подключение пути"
        } else {
            p.reason
        };
        p.message = Some(reason);
        scene.notice = reason.into();
    }
}

pub(super) fn close(p: &mut RailPlanner, scene: &mut Scene) {
    p.active = false;
    p.clear();
    scene.notice = "Управление путями закрыто".into();
}

pub(super) fn plan(
    scene: &mut Scene,
    p: &mut RailPlanner,
    click: Option<Act>,
    mouse: &mut ButtonInput<MouseButton>,
    keys: &mut ButtonInput<KeyCode>,
    hover: Option<[i32; 3]>,
    captured: bool,
    plain: bool,
) {
    let left = !captured && mouse.just_pressed(MouseButton::Left);
    let right = !captured && mouse.just_pressed(MouseButton::Right);
    if left {
        mouse.reset(MouseButton::Left);
    }
    if right {
        mouse.reset(MouseButton::Right);
    }
    let action = click.or_else(|| {
        if keys.just_pressed(KeyCode::Escape) {
            keys.reset(KeyCode::Escape);
            return Some(Act::Close);
        }
        if right {
            return Some(Act::Undo);
        }
        if !plain {
            return None;
        }
        let bindings = [
            (KeyCode::Backspace, Act::Undo),
            (KeyCode::KeyC, Act::Level),
            (KeyCode::BracketLeft, Act::Width(-1)),
            (KeyCode::BracketRight, Act::Width(1)),
            (KeyCode::Enter, Act::Commit),
            (KeyCode::NumpadEnter, Act::Commit),
            (KeyCode::KeyR, Act::Tool(Tool::Repair)),
            (KeyCode::Delete, Act::Tool(Tool::Remove)),
            (KeyCode::KeyX, Act::Tool(Tool::Crossing)),
            (KeyCode::KeyT, Act::Tool(Tool::Switch)),
        ];
        let (key, action) = bindings
            .into_iter()
            .find(|(key, _)| keys.just_pressed(*key))?;
        keys.reset(key);
        Some(action)
    });
    if action == Some(Act::Close) {
        close(p, scene);
        return;
    }
    if let Some(Act::Tool(tool)) = action {
        if click.is_some() {
            p.tool = tool;
            p.bend = false;
            p.issue_at = None;
            p.message = None;
            p.hover = None;
            p.target = None;
            p.samples.clear();
            scene.notice = instruction(p).into();
        } else {
            let hit = target(&scene.sim, tool, hover);
            scene.notice = service(&mut scene.sim, tool, hit).unwrap_or_else(String::from);
        }
        return;
    }
    if p.tool != Tool::Track {
        let route = matches!(p.tool, Tool::Route { .. });
        let mut done = action == Some(Act::Undo);
        if !done {
            p.hover = hover;
            let hit = target(&scene.sim, p.tool, hover);
            let changed = if route || p.tool == Tool::Crossing {
                hit != p.target
            } else {
                hit.map(|t| (t.id, t.lanes)) != p.target.map(|t| (t.id, t.lanes))
            };
            if changed {
                p.message = None;
            }
            p.target = hit;
            if changed
                || p.last_checked
                    .is_none_or(|tick| scene.sim.tick.wrapping_sub(tick) >= 12)
            {
                p.last_checked = Some(scene.sim.tick);
                highlight(&scene.sim, p);
            }
            if left {
                match service(&mut scene.sim, p.tool, hit) {
                    Ok(notice) => {
                        done = true;
                        scene.notice = notice;
                    }
                    Err(reason) => {
                        p.message = Some(reason);
                        scene.notice = reason.into();
                    }
                }
            }
        }
        if done {
            if route {
                p.active = false;
                p.clear();
            } else {
                p.tool = Tool::Track;
                p.message = None;
                p.target = None;
                p.hover = None;
                p.evaluate_live(&scene.sim);
            }
            if action == Some(Act::Undo) {
                scene.notice = "Выбор цели отменён".into();
            }
        }
        return;
    }
    let changed_hover = p.hover != hover;
    if changed_hover {
        p.hover = hover;
    }
    if left || action.is_some() {
        p.message = None;
    }
    match action {
        Some(Act::Bend) if p.waypoints.len() == 2 => p.bend = !p.bend,
        Some(Act::Undo) if p.bend => p.bend = false,
        Some(Act::Undo) => {
            if p.waypoints.pop().is_none() {
                close(p, scene);
                return;
            }
        }
        Some(Act::Width(delta)) => p.adjust_lanes(delta),
        Some(Act::Level) => p.tunnel_plane_lock = !p.tunnel_plane_lock,
        Some(Act::Commit) => {
            commit(p, scene);
            return;
        }
        Some(Act::Continue) if p.waypoints.is_empty() => {
            if let Some(end) = p.end.take() {
                p.waypoints.push(end);
            }
        }
        None if left => match hover {
            None => p.message = Some("Укажите точку на карте"),
            Some(_) if p.waypoints.len() >= 3 => {
                p.message = Some("Не больше трёх точек. Уберите последнюю")
            }
            Some(point) if p.waypoints.last() == Some(&point) => {
                p.message = Some("Точка уже задана. Выберите другую")
            }
            Some(point) => {
                p.end = None;
                p.bend = false;
                p.waypoints.push(point);
            }
        },
        _ => {}
    }
    let periodic = !p.waypoints.is_empty()
        && p.last_checked
            .is_none_or(|tick| scene.sim.tick.wrapping_sub(tick) >= 12);
    if action.is_some() || left || (changed_hover && (p.waypoints.len() == 1 || p.bend)) || periodic
    {
        p.evaluate_live(&scene.sim);
        if action.is_some() || left {
            scene.notice = if scene.sim.side_store(true).is_none() {
                NO_STORE.into()
            } else {
                p.notice_text()
            };
        }
    }
}

struct Item {
    title: &'static str,
    action: Act,
    on: bool,
    disabled: bool,
}
#[derive(Default)]
struct Sheet {
    title: String,
    hint: String,
    detail: String,
    alert: bool,
    items: [Vec<Item>; 2],
}
// Reuse the railway dock while the catalogue owns the cursor. It has three
// unwrapped lines. Keep both button rows empty so no stale order is offered.
fn placement_sheet(site: &construction::RailPlacement<'_>) -> Sheet {
    let side = if site.allied { "Союзники" } else { "Противник" };
    let mut title = format!("{} · {side}", crate::unit_names::names(site.kind).short);
    if let Some(lane) = site.lane {
        title.push_str(&format!(" · Полоса {lane}"));
    }
    let mut view = Sheet { title, ..default() };
    if let Some(reason) = site.issue {
        view.alert = true;
        let (problem, advice) = reason.split_once(". ").unwrap_or_else(|| {
            if reason.chars().count() > 44 {
                let end = reason.char_indices().nth(44).map_or(reason.len(), |(i, _)| i);
                if let Some(i) = reason[..end].rfind(' ') {
                    return (&reason[..i], &reason[i + 1..]);
                }
            }
            let help = if site.allied && reason == "Укажите рельсы выбранной стороны" {
                "ПКМ — отмена · затем J — проложить путь"
            } else {
                "ПКМ — отмена"
            };
            (reason, help)
        });
        view.hint = problem.into();
        view.detail = advice.into();
    } else {
        view.hint = if site.kind.rail_car() {
            if site.lane.is_some() {
                "ЛКМ по полосе — поставить · Q/E — разворот"
            } else {
                "Наведите курсор на свободные рельсы"
            }
        } else if site.aligned {
            "ЛКМ — поставить вдоль пути"
        } else if site.sandbox {
            "Вне пути · ЛКМ — поставить · Q/E — поворот"
        } else {
            "ЛКМ у пути — начать строительство"
        }.into();
        view.detail = if site.sandbox {
            "Shift+ЛКМ — поставить ещё · ПКМ — отмена"
        } else {
            "Shift+ЛКМ — в очередь · ПКМ — отмена"
        }.into();
    }
    view
}

impl Sheet {
    fn add(&mut self, row: usize, title: &'static str, action: Act, on: bool, disabled: bool) {
        self.items[row].push(Item {
            title,
            action,
            on,
            disabled,
        });
    }
}

// Rail construction draws only from the allied store. The header total
// also includes commander tanks, which cannot pay for a track section.
fn bank(sim: &BlastRange, snapshot: Option<&ui_snapshot::UiSnapshot>) -> Option<u64> {
    // The live world (including a worker replica) decides if a bank exists.
    // A HUD snapshot from the previous map must not enable an order.
    let (held, _) = sim.side_store(true)?;
    Some(snapshot.and_then(|s| s.matter_breakdown).map_or(held, |b| b.0))
}

fn money(cost: u64, held: Option<u64>, draft: bool) -> (String, bool) {
    let approx = if draft { "≈ " } else { "" };
    let amount = economy_display::mass(cost);
    match held {
        None => (NO_STORE.into(), true),
        Some(h) if h < cost => (
            format!(
                "{approx}{amount} материи · не хватает {} · оплата частями",
                economy_display::mass(cost - h)
            ),
            true,
        ),
        _ => (
            format!("{approx}{amount} материи · оплата по мере стройки"),
            false,
        ),
    }
}

fn planning(p: &RailPlanner, held: Option<u64>) -> Sheet {
    let mut view = Sheet {
        hint: instruction(p).into(),
        ..default()
    };
    if p.tool != Tool::Track {
        view.title = match p.tool {
            Tool::Repair => "РЕМОНТ ПУТИ".into(),
            Tool::Remove => "СНОС ВЕТКИ".into(),
            Tool::Crossing => "ПЕРЕЕЗД".into(),
            Tool::Switch => "СТРЕЛКА".into(),
            Tool::Route { train, stop } => format!(
                "СОСТАВ {train}  /  {}",
                if stop.is_some() {
                    "НОВАЯ ОСТАНОВКА"
                } else {
                    "ОТПРАВЛЕНИЕ"
                }
            ),
            Tool::Track => unreachable!(),
        };
        view.detail = match (p.message, p.target) {
            (Some(reason), _) => reason.into(),
            (None, Some(t)) if p.tool == Tool::Switch => format!("Стрелка {} · ПКМ — отмена", t.id),
            (None, Some(t)) if matches!(p.tool, Tool::Repair | Tool::Remove) => {
                format!("Вся ветка {} · Ширина {} · ПКМ — отмена", t.id, t.lanes)
            }
            (None, Some(t)) => format!(
                "Ветка {} · {} м · Ширина {} · ПКМ — отмена",
                t.id,
                t.s / 10,
                t.lanes
            ),
            _ => "ПКМ или Esc — отменить выбор цели".into(),
        };
        view.alert = p.message.is_some() || p.tool == Tool::Remove;
        view.add(0, "Отмена", Act::Undo, false, false);
        return view;
    }
    let count = p.waypoints.len();
    let level = if p.tunnel_plane_lock {
        "Тоннель"
    } else {
        "Рельеф"
    };
    let kind = if p.bend {
        "Примерка дуги"
    } else if p.valid {
        p.reason
    } else {
        level
    };
    let link = match p.links {
        [true, true] => " · у сети с двух сторон",
        [true, false] => " · старт у пути",
        [false, true] => " · конец у пути",
        [false, false] => "",
    };
    view.title = format!("ПУТЬ  {count}/3  ·  Ширина {}  ·  {kind}{link}", p.lanes);
    if let Some(message) = p.message {
        view.detail = message.into();
        view.alert = true;
    } else if p.bend && (p.hover.is_none() || p.hover.as_ref() == p.waypoints.last()) {
        view.detail = "Ведите курсор за вторую точку. Заказ ещё не отправлен".into();
    } else if p.valid {
        (view.detail, view.alert) = money(p.est_cost_iu, held, count < 2 || p.bend);
    } else if !p.reason.is_empty() {
        view.detail = p.reason.into();
        view.alert = true;
    } else if p.end.is_some() {
        view.alert = held.is_none();
        view.detail = if view.alert {
            "Участок в очереди. Для стройки нужен склад материи"
        } else {
            "Участок в очереди. Материя списывается частями"
        }
        .into();
    } else {
        view.detail = if p.tunnel_plane_lock {
            "Горизонт по первой точке. Сначала расчистите тоннель"
        } else {
            "2 точки — прямая · 3 — дуга · [ ] — ширина"
        }
        .into();
    }
    let no_store = held.is_none();
    if no_store {
        view.hint = RAIL_SCENARIO.into();
        if p.reason.is_empty() && p.message.is_none() {
            view.detail = NO_STORE.into();
        }
        view.alert = true;
    }
    view.add(0, "− путь", Act::Width(-1), false, p.lanes <= 1);
    view.add(0, "+ путь", Act::Width(1), false, p.lanes >= MAX_RAIL_LANES);
    view.add(0, "Тоннель C", Act::Level, p.tunnel_plane_lock, false);
    if count > 0 {
        view.add(0, "Назад", Act::Undo, false, false);
    }
    view.add(0, "Выход Esc", Act::Close, false, false);
    if count == 0 {
        if p.end.is_some() {
            view.add(1, "Продолжить", Act::Continue, true, false);
        }
        view.add(1, "Ремонт", Act::Tool(Tool::Repair), false, no_store);
        view.add(1, "Переезд", Act::Tool(Tool::Crossing), false, false);
        view.add(1, "Стрелка", Act::Tool(Tool::Switch), false, false);
        view.add(1, "Снос", Act::Tool(Tool::Remove), false, false);
    } else {
        view.add(
            1,
            if no_store {
                "Нет склада"
            } else if p.bend {
                "Закрепите дугу"
            } else if count == 1 {
                "Укажите конец пути"
            } else if p.valid {
                "Построить   Enter"
            } else {
                "Устраните препятствие"
            },
            Act::Commit,
            p.ready() && !no_store,
            !p.ready() || no_store,
        );
        if count == 2 {
            view.add(
                1,
                if p.bend {
                    "Вернуть прямую"
                } else {
                    "Поворот"
                },
                Act::Bend,
                p.bend,
                false,
            );
        }
    }
    view
}

/// Reuse the planner's buttons and hit island. Picking a mode only changes
/// the cursor until a valid track is clicked, even if the train has moved.
fn route_sheet(p: &RailPlanner, train: u16, stop: Option<Stop>, info: Option<RouteInfo>) -> Sheet {
    let mut view = planning(p, None);
    let cargo = info.is_some_and(|t| t.cargo);
    if stop.is_some() {
        view.items[0].clear();
        for mode in [Stop::Pause, Stop::Load, Stop::Unload] {
            view.add(
                0,
                mode.label(),
                Act::Tool(Tool::Route {
                    train,
                    stop: Some(mode),
                }),
                stop == Some(mode),
                mode != Stop::Pause && !cargo,
            );
        }
        view.add(0, "Отмена", Act::Undo, false, false);
    }
    if let Some(reason) = route_issue(info, stop, p.target) {
        view.detail = reason.into();
        view.alert = true;
    } else if let Some(reason) = info.filter(|_| stop.is_none() && p.message.is_none()).and_then(|i| i.traction) {
        // Keep the order available. Traction may return after dispatch.
        view.detail = reason.into();
        view.alert = true;
    } else if p.message.is_none() && p.target.is_none() {
        view.detail = match stop {
            Some(Stop::Pause) if !cargo => "Для погрузки и выгрузки нужен грузовой вагон",
            Some(Stop::Pause) => "Выберите режим остановки и точку на пути",
            Some(Stop::Load) => "Все вагоны должны быть в зоне погрузки",
            Some(Stop::Unload) => "Все вагоны должны быть в зоне выгрузки",
            None => "ПКМ или Esc — отменить выбор цели",
        }
        .into();
    }
    view
}

fn depot_advice(
    view: &mut Sheet,
    wait: Option<DepotWait>,
    separate: bool,
    modular: Option<u16>,
    narrow: Option<u16>,
    short: Option<(i32, i32)>,
) {
    use construction::depot_distance;
    // An order waiting at the front takes precedence over the next
    // recipe. Show its recorded host even if a new train is now closer.
    if let Some(reason) = wait {
        view.alert = true;
        match reason {
            DepotWait::ShortTrack { needed_dm, available_dm } => {
                view.hint = "Выпуск задержан. До конца пути мало места".into();
                view.detail = format!("Нужно {} · есть {}", depot_distance(needed_dm), depot_distance(available_dm));
            }
            DepotWait::Occupied => {
                view.hint = "Выпуск задержан. Путь у депо занят".into();
                view.detail = "Отведите стоящий состав от депо".into();
            }
            DepotWait::Coupling { train } => {
                view.hint = format!("Задержка сцепки с составом #{train}");
                view.detail = "Остановите его у депо. Оставьте место сзади".into();
            }
        }
    } else if let Some((need, have)) = short {
        view.alert = true;
        view.hint = "Мало места для нового локомотива".into();
        view.detail = format!("От депо нужно {} · есть {}", depot_distance(need), depot_distance(have));
    } else if separate {
        view.hint = "Каждый заказ — отдельный состав".into();
        view.detail = "Для сцепки отключите «Новый состав»".into();
    } else if modular != narrow {
        let target = |id: Option<u16>| id.map_or_else(|| "отдельно".into(), |id| format!("к #{id}"));
        view.hint = format!("Локомотив и платформа — {}", target(modular));
        view.detail = format!("Вагон и бур — {} · Alt — новый", target(narrow));
    } else if let Some(train) = modular {
        view.hint = format!("ЛКМ → состав #{train} · Alt+ЛКМ — новый");
        view.detail = "Ширина меняется у локомотива и платформы".into();
    } else {
        view.hint = "ЛКМ по локомотиву внизу — новый состав".into();
        view.detail = "Дождитесь его выпуска, затем закажите вагон".into();
    }
}

fn depot_sheet(p: &RailPlanner, sim: &BlastRange, id: usize) -> Sheet {
    let mut view = Sheet::default();
    view.add(0, "Путь J", Act::Open, false, false);
    if sim.side_store(true).is_none() || sim.mining().is_none_or(|m| m.data().production.is_none()) {
        view.title = "ДЕПО  /  СБОРКА НЕДОСТУПНА".into();
        view.hint = RAIL_SCENARIO.into();
        view.detail = "Для сборки нужен сценарий со складом и производством".into();
        view.alert = true;
    } else if let Some((lanes, station)) = sim.rail_depot_options(id) {
        let width = p
            .depot_lanes_override
            .unwrap_or(lanes)
            .clamp(1, lanes.max(1));
        let slots = p.depot_len_slots.clamp(2, 4);
        view.title = format!(
            "ДЕПО  ·  Ширина {width} из {lanes}  ·  Платформа {} м",
            slots * 6
        );
        let modular = station[usize::from(width - 1)];
        let short = if p.separate_train || modular.is_none() {
            sim.rail_depot_room(id, RangeUnitKind::RailLoco, 2).filter(|(need, have)| need > have)
        } else {
            None
        };
        depot_advice(&mut view, sim.rail_depot_wait(id), p.separate_train, modular, station[0], short);
        view.add(0, "Новый состав", Act::Separate, p.separate_train, false);
        view.add(1, "− ширина", Act::Width(-1), false, width == 1);
        view.add(1, "+ ширина", Act::Width(1), false, width == lanes);
        view.add(1, "− 6 м", Act::Length(-1), false, slots == 2);
        view.add(1, "+ 6 м", Act::Length(1), false, slots == 4);
    } else {
        view.title = "ДЕПО  /  НЕТ ПОДКЛЮЧЕНИЯ".into();
        view.hint = "Проложите путь рядом с депо".into();
        view.detail = "После подключения выберите локомотив внизу".into();
        view.alert = true;
    }
    view
}

fn train_sheet(sim: &BlastRange, id: usize, train: u16) -> Sheet {
    let mut view = Sheet::default();
    let borer = |uid: usize| {
        sim.units
            .get(uid)
            .is_some_and(|u| u.kind == RangeUnitKind::RailBorer)
    };
    let state = if let Some(net) = sim.rails.as_ref() {
        net.trains
            .get(usize::from(train))
            .and_then(Option::as_ref)
            .map(|t| {
                (
                    t.cars.len(),
                    t.lanes,
                    t.state,
                    t.cars.iter().any(|car| borer(car.unit_id)),
                )
            })
    } else {
        sim.published_rail
            .as_ref()
            .and_then(|frame| frame.trains.iter().find(|t| t.id == train))
            .map(|t| {
                (
                    t.car_units.len(),
                    t.lanes,
                    t.state,
                    t.car_units.iter().copied().any(borer),
                )
            })
    };
    let (cars, lanes, status, has_borer) = state.unwrap_or((1, 1, TrainState::Idle, false));
    view.title = format!("СОСТАВ {train}  ·  Машин {cars}  ·  Ширина {lanes}");
    view.hint = "ПКМ — ехать · Shift+ПКМ — добавить остановку".into();
    view.detail = match status {
        TrainState::Moving => "В пути. Для сцепки остановите составы рядом",
        TrainState::WaitingSignal => "Ожидание сигнала. Проверьте свободный путь",
        TrainState::Boring => "Идёт проходка тоннеля",
        TrainState::Loading => "Ждёт полной загрузки. Проверьте погрузчик",
        TrainState::Unloading => "Ждёт полной выгрузки. Проверьте погрузчик",
        TrainState::Bracing => "Состав на опорах",
        TrainState::Derailing | TrainState::DerailSettled => "Сход с рельсов. Проверьте путь",
        TrainState::Idle => "K — сцепить с вагоном сзади · Shift+K — отцепить",
    }
    .into();
    if let Some(issue) = sim.rail_traction_issue(train)
        .filter(|_| matches!(status, TrainState::Moving | TrainState::Idle))
    {
        view.hint = if matches!(issue, RailTractionIssue::NoLoco) {
            "Выберите локомотив впереди · K — сцепить"
        } else if status == TrainState::Moving {
            "Маршрут задан. Состав не может тронуться"
        } else {
            "ПКМ по пути — задать маршрут"
        }.into();
        view.detail = traction_hint(issue).into();
        view.alert = true;
    }
    view.add(0, "Путь J", Act::Open, false, false);
    view.add(
        0,
        "Отправить",
        Act::Tool(Tool::Route { train, stop: None }),
        true,
        false,
    );
    view.add(
        0,
        "+ остановка",
        Act::Tool(Tool::Route {
            train,
            stop: Some(Stop::Pause),
        }),
        false,
        false,
    );
    view.add(1, "Сцепить K", Act::Couple, false, false);
    view.add(1, "Отцепить", Act::Uncouple, false, cars < 2);
    if has_borer {
        let boring = status == TrainState::Boring;
        view.add(
            1,
            if boring {
                "Остановить бур"
            } else {
                "Бурить B"
            },
            Act::Bore,
            boring,
            false,
        );
    }
    if sim.is_mounted_on_rail(id) {
        view.add(1, "Снять", Act::Unmount, false, false);
    }
    view
}

fn loader_status(sim: &BlastRange, id: usize) -> Option<(sim_core::blast::rail::LoaderMode, bool)> {
    if let Some(net) = &sim.rails {
        let loader = net.loaders.iter().find(|l| l.unit_id == id)?;
        return Some((loader.mode, sim.matter.economy.ledger.room(loader.buffer) > 0));
    }
    let frame = sim.published_rail.as_ref()?;
    let loader = frame.loaders.iter().find(|l| l.unit_id == id)?;
    Some((loader.mode, loader.buffer_iu < frame.tuning.loader_buffer_iu))
}

pub(crate) fn unload_at_loader(sim: &mut BlastRange, ids: &[usize], target: usize) -> String {
    use sim_core::blast::{battle::commands::Command, rail::LoaderMode};
    if !sim.units[target].status.alive || sim.unit_under_construction(target) {
        return "Для сдачи нужен готовый погрузчик".into();
    }
    match loader_status(sim, target) {
        None => return "Погрузчик не подключён к пути".into(),
        Some((LoaderMode::UnloadFromTrain, _)) => {
            return "Выберите погрузчик и нажмите L для погрузки".into();
        }
        Some((_, false)) => return "Буфер полон. Подведите вагон со свободным местом".into(),
        Some((LoaderMode::LoadToTrain, true)) => {}
    }
    let mut loaded = false;
    let mut sent = 0;
    for &actor in ids {
        if sim.tank_fill(actor).is_none_or(|(held, _)| held == 0) {
            continue;
        }
        loaded = true;
        if !sim.units[actor].status.engine {
            continue;
        }
        let outcome = sim.execute_command(Command::UnloadCrawler { actor, dock: Some(target) });
        // The replica has no live RailNet. Its local admission can reject while
        // record_player_command still sends the request to the authority.
        if outcome.accepted() || (sim.is_replica() && sim.has_client_outbox_pending()) {
            sent += 1;
        }
    }
    if !loaded {
        "Бак пуст. Сначала соберите сырьё".into()
    } else if sent == 0 {
        "Сдача недоступна. Проверьте двигатель и фазу боя".into()
    } else {
        format!("Приказ на сдачу в погрузчик передан · {sent}/{}", ids.len())
    }
}

fn selection(
    p: &RailPlanner,
    sim: &BlastRange,
    edit: &Workshop,
    cat: &construction::Catalog,
    held: Option<u64>,
    idle: panel::colony::dock::Idle,
) -> Option<Sheet> {
    if p.active {
        if let Tool::Route { train, stop } = p.tool {
            return Some(route_sheet(p, train, stop, route_info(sim, train)));
        }
        return Some(planning(p, held));
    }
    let selected = edit
        .controlled
        .or_else(|| edit.selected_units.first().copied())
        .filter(|&id| {
            sim.units
                .get(id)
                .is_some_and(|u| u.status.alive && sim.allied(id))
        });
    let mut view = Sheet::default();
    view.add(0, "Путь J", Act::Open, true, false);
    if let Some(id) = selected {
        let kind = sim.units[id].kind;
        if kind == RangeUnitKind::RailDepot {
            return Some(depot_sheet(p, sim, id));
        }
        if kind.rail_car() || sim.is_mounted_on_rail(id) {
            if let Some(train) = sim.consist_of(id) {
                return Some(train_sheet(sim, id, train));
            }
            view.title = "ВНЕ СОСТАВА".into();
            view.hint = "Соберите локомотив в подключённом депо".into();
            view.detail = "Составу нужен целый путь подходящей ширины".into();
            return Some(view);
        }
        if kind == RangeUnitKind::RailLoader {
            view.title = "Ж/Д ПОГРУЗЧИК".into();
            use sim_core::blast::rail::LoaderMode;
            let mode = loader_status(sim, id).map(|(mode, _)| mode);
            let (hint, detail, action) = match mode {
                Some(LoaderMode::LoadToTrain) => (
                    "Краулер · «Движение» · ПКМ по погрузчику",
                    "Смесь из бака → буфер → вагон",
                    "На выгрузку L",
                ),
                Some(LoaderMode::UnloadFromTrain) => (
                    "Сырьё из вагона → склад",
                    "Остановите вагон у погрузчика",
                    "На погрузку L",
                ),
                None => (
                    "Нет подключения к пути",
                    "Проложите путь рядом с погрузчиком",
                    "Сменить режим L",
                ),
            };
            view.hint = hint.into();
            view.detail = detail.into();
            view.alert = mode.is_none();
            view.add(0, action, Act::Loader, false, mode.is_none());
            return Some(view);
        }
        if kind == RangeUnitKind::RailFieldFactory && sim.battle_mode() {
            view.title = "ПОЛЕВОЙ ЦЕХ".into();
            view.hint = "Подведите пустую платформу и остановите состав".into();
            view.detail = "ПКМ по платформе — установить цех".into();
            view.add(0, "На платформу M", Act::Mount, false, false);
            return Some(view);
        }
    }
    if cat.rail_tab() {
        view.title = "ЖЕЛЕЗНАЯ ДОРОГА".into();
        if sim.side_store(true).is_none() {
            view.hint = RAIL_SCENARIO.into();
            view.detail = NO_STORE.into();
            view.alert = true;
        } else {
            view.hint = "J → ЛКМ на старте и в конце → Enter".into();
            view.detail = if sim.mining().is_some_and(|m| m.data().production.is_some()) {
                "Поставьте депо у пути и закажите локомотив"
            } else {
                "Здесь можно строить путь, но нет производства поездов"
            }.into();
        }
        return Some(view);
    }
    // Only this passive shortcut competes for the colony's idle dock.
    // J itself still enters the explicit planner on an uncovered map.
    if idle == panel::colony::dock::Idle::Track && cat.is_hidden() && sim.side_store(true).is_some() {
        view.items[0][0].title = "Проложить путь  J";
        return Some(view);
    }
    None
}

/// A fixed witness camera can inspect an ordinary draft without sending
/// commands, moving units or modifying the saved track. Aim across the cut
/// at (620, 32, 1040) in rail-frontline for a bridge or a steep descent.
fn preview_at(sim: &BlastRange, p: &mut RailPlanner, view: Option<[f32; 8]>, blocked: bool) {
    let size = sim.size();
    let (x, z, span) = view.map_or(
        (size[0] as i32 / 2, size[2] as i32 / 2, 216),
        |[_, _, _, x, _, z, height, _]| {
            (
                x.round() as i32,
                z.round() as i32,
                if height > 0. {
                    (height * 0.5).clamp(64., 224.) as i32
                } else {
                    216
                },
            )
        },
    );
    let point = |x: i32, z: i32| {
        let snap = |value: i32, axis: usize| {
            (value / 4 * 4).clamp(8, size[axis].saturating_sub(9).max(8) as i32)
        };
        let x = snap(x, 0);
        let z = snap(z, 2);
        let y = sim_core::blast::motion::floor(&sim.world, x, z)
            .clamp(4, size[1].saturating_sub(9).max(4) as i32);
        [x, y, z]
    };
    p.clear();
    p.active = true;
    p.lanes = 1;
    p.waypoints.push(point(x.saturating_sub(span), z));
    p.waypoints
        .push(point(if blocked { x } else { x.saturating_add(span) }, z));
    p.evaluate_live(sim);
    if blocked && p.valid {
        // On flat ground use an actual short-radius bend as the failure.
        p.waypoints.push(point(x, z.saturating_add(80)));
        p.evaluate_live(sim);
    }
}

pub(crate) fn capture(
    case: &str,
    sim: &BlastRange,
    edit: &mut Workshop,
    panel: &mut panel::Panel,
    p: &mut RailPlanner,
) {
    if !matches!(
        case,
        "rail" | "rail-plan" | "rail-bend" | "rail-blocked" | "rail-train" | "rail-depot"
    ) {
        return;
    }
    edit.editing = false;
    edit.select_battle_group(sim, &[], false);
    panel.sandbox = case == "rail";
    panel.free_placement = panel.sandbox;
    match case {
        "rail-plan" | "rail-bend" | "rail-blocked" => {
            preview_at(
                sim,
                p,
                world_bindings::profile_camera(),
                case == "rail-blocked",
            );
            if case == "rail-bend" {
                if let Some([x, y, z]) = p.waypoints.last().copied() {
                    p.hover = Some([x + 16, y, z + 296]);
                    p.bend = true;
                    p.evaluate_live(sim);
                }
            }
            println!(
                "RAIL_UI {case} points={:?} samples={} valid={} cost={} reason={} marker={:?} draft={} ready={}",
                p.waypoints,
                p.samples.len(),
                p.valid,
                p.est_cost_iu,
                p.reason,
                p.issue_at,
                p.bend,
                p.ready(),
            );
        }
        "rail-train" | "rail-depot" => {
            let candidate = sim
                .units
                .iter()
                .enumerate()
                .filter_map(|(id, unit)| {
                    if !unit.status.alive || !sim.allied(id) {
                        return None;
                    }
                    if case == "rail-depot" && unit.kind == RangeUnitKind::RailDepot {
                        Some((0, id))
                    } else if case == "rail-train" && unit.kind == RangeUnitKind::RailLoco {
                        Some((sim.consist_of(id)?, id))
                    } else {
                        None
                    }
                })
                .min();
            if let Some((_, id)) = candidate {
                edit.select_battle_unit(sim, id, false);
            }
            println!("RAIL_UI {case} actor={:?}", edit.controlled);
        }
        _ => {}
    }
}

#[derive(Component, Clone, Copy)]
pub(super) enum Part {
    Console,
    Row(usize),
    Button(usize, usize),
    Launcher,
}

#[derive(Component, Clone, Copy)]
pub(super) enum Line {
    Title,
    Hint,
    Detail,
    Button(usize, usize),
}

fn text(p: &mut ChildSpawnerCommands, font: &TextFont, line: Line, size: f32, color: Color) {
    p.spawn((
        line,
        Text::new(""),
        TextFont {
            font_size: FontSize::Px(size),
            ..font.clone()
        },
        TextColor(color),
        TextLayout::no_wrap(),
        Pickable::IGNORE,
    ));
}

/// Lives in the existing catalogue's filter strip and uses its hit island.
pub(crate) fn launcher(p: &mut ChildSpawnerCommands, font: &TextFont) {
    p.spawn((
        Part::Launcher,
        Bind(Act::Open, false),
        Button,
        theme::Style::Pixel,
        optical_ui::Finish::pixel_filter(4),
        RelativeCursorPosition::default(),
        Node {
            display: Display::None,
            height: px(24.),
            padding: UiRect::axes(px(7.), px(2.)),
            border: UiRect::bottom(px(2.)),
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(theme::CYAN.with_alpha(0.10)),
        BorderColor::all(theme::CYAN.with_alpha(0.42)),
    ))
    .with_children(|p| {
        p.spawn((
            Text::new("Путь J"),
            TextFont {
                font_size: FontSize::Px(13.),
                ..font.clone()
            },
            TextColor(theme::CYAN),
            TextLayout::no_wrap(),
            Pickable::IGNORE,
        ));
    });
}

const SLOTS: usize = 5;
pub(crate) fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    commands
        .spawn((
            Part::Console,
            panel::PanelRoot,
            panel::HitIsland,
            UiTargetCamera(camera),
            RelativeCursorPosition::default(),
            Interaction::default(),
            GlobalZIndex(21),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                flex_direction: FlexDirection::Column,
                row_gap: px(3.),
                padding: UiRect::axes(px(10.), px(6.)),
                border: UiRect::new(px(2.), px(1.), px(1.), px(1.)),
                ..default()
            },
            BackgroundColor(theme::PANEL_SHEET),
            BorderColor::all(theme::CYAN.with_alpha(0.44)),
        ))
        .with_children(|p| {
            text(p, font, Line::Title, 14., theme::CYAN);
            text(p, font, Line::Hint, 13., theme::TEXT);
            text(p, font, Line::Detail, 13., theme::INSTRUMENT);
            for row in 0..2 {
                p.spawn((
                    Part::Row(row),
                    Pickable::IGNORE,
                    Node {
                        width: percent(100),
                        column_gap: px(4.),
                        height: px(27.),
                        flex_shrink: 0.,
                        align_items: AlignItems::Stretch,
                        ..default()
                    },
                ))
                .with_children(|p| {
                    for slot in 0..SLOTS {
                        p.spawn((
                            Part::Button(row, slot),
                            Bind(Act::Close, false),
                            Button,
                            theme::Style::Pixel,
                            optical_ui::Finish::pixel_filter(slot as u8),
                            RelativeCursorPosition::default(),
                            Node {
                                display: Display::None,
                                flex_grow: 1.,
                                flex_shrink: 0.,
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                border: UiRect::bottom(px(2.)),
                                padding: UiRect::axes(px(3.), px(1.)),
                                ..default()
                            },
                            BackgroundColor(theme::BUTTON),
                            BorderColor::all(theme::FRAME),
                        ))
                        .with_children(|p| {
                            text(p, font, Line::Button(row, slot), 13., theme::TEXT)
                        });
                    }
                });
            }
        });
}

fn bounds(viewport: Vec2, raised: bool, small: bool) -> (f32, f32, f32) {
    let compact = construction::is_compact_dock(viewport);
    let start = construction::catalogue_left(viewport);
    let end = viewport.x - if compact { 320. } else { 226. };
    let available = (end - start).max(0.);
    let width = if small {
        184.
    } else {
        available.clamp(390., 540.)
    }
    .min((viewport.x - 12.).max(0.));
    let left = (start + (available - width) * 0.5).clamp(6., (viewport.x - width - 6.).max(6.));
    let base = if compact { 72. } else { 16. };
    let bottom = if raised || width > available {
        base + construction::dock_height(viewport) + 6.
    } else {
        base
    };
    (left, bottom.min((viewport.y - 144.).max(0.)), width)
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn refresh(
    planner: Res<RailPlanner>,
    scene: Res<Scene>,
    edit: Res<Workshop>,
    catalog: Option<Res<construction::Catalog>>,
    windows: Query<&Window>,
    cards: Query<&Interaction, With<construction::Slot>>,
    scale: Option<Res<UiScale>>,
    roster: Query<&Node, (With<panel::hud::RosterStrip>, Without<Part>, Without<Line>)>,
    (menu, lab, pilot, panel, settings): (
        Option<Res<frontend::Menu>>,
        Option<Res<laboratory::Laboratory>>,
        Option<Res<pilot::Pilot>>,
        Option<Res<panel::Panel>>,
        Option<Res<knobs::Overrides>>,
    ),
    (mining, geo, publication): (
        Option<Res<mining_regions::ToolState>>,
        Option<Res<geo_scan::GeoScanState>>,
        Option<Res<ui_snapshot::UiSnapshot>>,
    ),
    mut nodes: Query<(
        &Part,
        &mut Node,
        Option<&mut Bind>,
        Option<&Interaction>,
        Option<&mut BackgroundColor>,
        Option<&mut BorderColor>,
    )>,
    mut labels: Query<(&Line, &mut Text, &mut TextColor, &mut Node), Without<Part>>,
) {
    let (Some(cat), Ok(window)) = (catalog, windows.single()) else {
        return;
    };
    let viewport = window.size() / scale.as_ref().map_or(1., |s| s.0.max(0.01));
    let placement = cat.rail_placement();
    let allowed = scene.sim.expedition().is_none()
        && edit.layout.is_some()
        && edit.pending.is_none()
        && (!edit.editing || placement.is_some())
        && !menu.is_some_and(|m| m.shown())
        && !lab.is_some_and(|l| l.active())
        && !pilot.is_some_and(|p| p.active())
        && (!cat.placing() || placement.is_some())
        // Recipe tooltips own this strip while the pointer is on a card.
        // Return it as soon as the player points at the world again.
        && !(placement.is_some() && cards.iter().any(|i| *i == Interaction::Hovered))
        // scenarios_open only expands rows inside the drawer. It is true
        // by default even on a fresh map with the drawer fully closed.
        && !controls_blocked(scene.sim.battle.phase, panel.as_deref(), settings.as_deref())
        && !ground_order(panel.as_deref())
        && !placing_mining_tool(mining.as_deref(), geo.as_deref())
        && !geo
            .as_ref()
            .is_some_and(|g| g.demo_active()
                || (placement.is_none() && !planner.active && g.selected_beacon.is_some()));
    let launch = allowed && !cat.placing() && cat.rail_access() && !planner.active && !cat.rail_tab();
    let view = if !allowed {
        None
    } else if let Some(site) = &placement {
        Some(placement_sheet(site))
    } else {
        let held = if planner.active && planner.tool == Tool::Track {
            bank(&scene.sim, publication.as_deref())
        } else {
            None
        };
        let idle = panel::colony::dock::idle(
            scene.sim.layout.as_ref(),
            scene.sim.battle.phase,
            panel.as_deref(),
            &edit,
            mining.as_deref(),
            geo.as_deref(),
        );
        selection(&planner, &scene.sim, &edit, &cat, held, idle)
    };
    // The live roster shares catalogue anchors on every faction. Its
    // display is resolved by hud::refresh and construction::refresh first.
    let roster_visible = roster.iter().any(|n| n.display != Display::None);
    let (left, bottom, width) = bounds(
        viewport,
        roster_visible || (!cat.is_hidden() && !planner.active),
        view.as_ref().is_some_and(|v| v.title.is_empty()),
    );
    let item = |r: usize, i: usize| view.as_ref()?.items[r].get(i);
    for (part, mut node, bind, interaction, bg, border) in &mut nodes {
        let visible = match *part {
            Part::Launcher => launch,
            Part::Console => view.is_some(),
            Part::Row(r) => item(r, 0).is_some(),
            Part::Button(r, i) => item(r, i).is_some(),
        };
        let display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if !visible {
            // A previous-frame Pressed must not reopen a hidden console.
            if let Some(mut bind) = bind {
                if !bind.1 {
                    bind.1 = true;
                }
            }
            continue;
        }
        if matches!(part, Part::Console) {
            if node.left != px(left) {
                node.left = px(left);
            }
            if node.width != px(width) {
                node.width = px(width);
            }
            if node.bottom != px(bottom) {
                node.bottom = px(bottom);
            }
            if let Some(mut border) = border {
                let color = if view.as_ref().is_some_and(|v| v.alert) {
                    theme::AMBER
                } else {
                    theme::CYAN
                };
                let wanted = BorderColor::all(color.with_alpha(0.58));
                if *border != wanted {
                    *border = wanted;
                }
            }
            continue;
        }
        let slot = match *part {
            Part::Button(r, i) => item(r, i),
            Part::Launcher => None,
            _ => continue,
        };
        let disabled = slot.is_some_and(|s| s.disabled);
        if let Some(mut bind) = bind {
            if let Some(slot) = slot {
                if bind.0 != slot.action {
                    bind.0 = slot.action;
                }
            }
            if bind.1 != disabled {
                bind.1 = disabled;
            }
        }
        let active = slot.is_none_or(|s| s.on);
        let danger = slot.is_some_and(|s| s.action == Act::Tool(Tool::Remove));
        let accent = if danger { theme::DANGER } else { theme::CYAN };
        let over = interaction.is_some_and(|i| *i == Interaction::Hovered);
        let color = if disabled {
            theme::FRAME.with_alpha(0.16)
        } else if interaction.is_some_and(|i| *i == Interaction::Pressed) {
            theme::PRESSED
        } else if over {
            accent.with_alpha(0.28)
        } else if active {
            accent.with_alpha(0.18)
        } else {
            theme::BUTTON.with_alpha(0.58)
        };
        if let Some(mut bg) = bg {
            if bg.0 != color {
                bg.0 = color;
            }
        }
        if let Some(mut border) = border {
            let color = if disabled {
                theme::FRAME
            } else if over || active {
                accent
            } else {
                accent.with_alpha(0.26)
            };
            let wanted = BorderColor::all(color);
            if *border != wanted {
                *border = wanted;
            }
        }
    }
    let Some(view) = view.as_ref() else { return };
    for (line, mut text, mut color, mut node) in &mut labels {
        let (value, ink) = match *line {
            Line::Title => (view.title.as_str(), theme::CYAN),
            Line::Hint => (
                view.hint.as_str(),
                if placement.is_some() && view.alert { theme::AMBER } else { theme::TEXT },
            ),
            Line::Detail => (
                view.detail.as_str(),
                if view.alert {
                    theme::AMBER
                } else {
                    theme::INSTRUMENT
                },
            ),
            Line::Button(r, i) => {
                let Some(button) = view.items[r].get(i) else {
                    continue;
                };
                (
                    button.title,
                    if button.disabled {
                        theme::MUTED
                    } else if button.on {
                        theme::CYAN
                    } else if button.action == Act::Tool(Tool::Remove) {
                        theme::DANGER_TEXT
                    } else {
                        theme::TEXT
                    },
                )
            }
        };
        let display = if value.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
        if text.0 != value {
            text.0 = value.into();
        }
        if color.0 != ink {
            color.0 = ink;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_ui_yields_the_colony_strip_and_disables_hidden_actions() {
        use panel::colony::dock;
        use sim_core::blast::battle::Phase;
        let mut map = RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-mycelium-probe.ron"
        )).unwrap();
        // Supply a real bank so this also exercises the economic colony case.
        map.economy = Some(modding::range_economy::RangeEconomy::stock());
        let mut sim = BlastRange::with_layout(config(false, false), map.clone()).unwrap();
        sim.set_navigation_workers(1);
        sim.set_physics_workers(1);
        sim.start_battle().unwrap();
        assert!(sim.side_store(true).is_some());
        let mut app = panel::hud::tests::app_with_scene(sim, Workshop::new(Some(map), false));
        app.init_resource::<RailPlanner>()
            .init_resource::<construction::Catalog>()
            .init_resource::<UiScale>()
            .add_systems(PostUpdate, (dock::refresh, refresh).chain());
        let world = app.world_mut();
        world.resource_mut::<panel::Panel>().sandbox = false;
        let camera = world.spawn_empty().id();
        world.spawn(Window::default());
        panel::colony::build(&mut world.commands(), camera, &TextFont::default());
        build(&mut world.commands(), camera, &TextFont::default());
        world.flush();
        let read = |app: &mut App| {
            app.update();
            let w = app.world_mut();
            let colony = w.query_filtered::<&Node, With<dock::Dock>>().single(w).unwrap().display;
            let mut sheet = false;
            for (part, n, bind) in w.query::<(&Part, &Node, Option<&Bind>)>().iter(w) {
                if matches!(part, Part::Console) {
                    sheet = n.display == Display::Flex;
                }
                if let Some(bind) = bind {
                    assert!(n.display != Display::None || bind.1);
                }
            }
            (colony == Display::Flex, sheet)
        };
        assert_eq!(read(&mut app), (true, false));
        app.world_mut().resource_mut::<RailPlanner>().active = true;
        assert_eq!(read(&mut app), (false, true));
        app.world_mut().resource_mut::<panel::Panel>().drawer = 1;
        assert_eq!(read(&mut app), (false, false));
        app.world_mut().resource_mut::<panel::Panel>().drawer = 0;
        assert_eq!(read(&mut app), (false, true));
        app.world_mut().resource_mut::<RailPlanner>().active = false;
        assert_eq!(read(&mut app), (true, false));
        app.world_mut().resource_mut::<Scene>().sim.battle.phase = Phase::Victory;
        assert_eq!(read(&mut app), (false, false));
    }

    #[test]
    fn rail_ui_live_panel_keeps_placement_visible_when_scenario_rows_are_expanded() {
        let scene = scene(true);
        let panel = panel::Panel::new(false, false);
        assert!(panel.scenarios_open && panel.drawer == 0);
        let mut app = App::new();
        app.insert_resource(Workshop::new(scene.sim.layout.clone(), false))
            .insert_resource(scene)
            .insert_resource(panel)
            .init_resource::<RailPlanner>()
            .insert_resource(construction::tests::car_tool(Some(0), None))
            .add_systems(Update, refresh);
        let camera = app.world_mut().spawn_empty().id();
        app.world_mut().spawn(Window {
            resolution: bevy::window::WindowResolution::new(1280, 720)
                .with_scale_factor_override(1.),
            ..default()
        });
        construction::build(&mut app.world_mut().commands(), camera, &TextFont::default());
        app.world_mut().flush();
        let read = |app: &mut App, visible| {
            app.update();
            let w = app.world_mut();
            let mut console = false;
            for (part, node) in w.query::<(&Part, &Node)>().iter(w) {
                if matches!(part, Part::Console) {
                    console = true;
                    assert_eq!(node.display == Display::Flex, visible);
                } else {
                    assert_eq!(node.display, Display::None);
                }
            }
            assert!(console);
            let mut lines = [String::new(), String::new(), String::new()];
            for (line, text, node) in w.query::<(&Line, &Text, &Node)>().iter(w) {
                let index = match line {
                    Line::Title => 0,
                    Line::Hint => 1,
                    Line::Detail => 2,
                    Line::Button(..) => continue,
                };
                if visible { assert_eq!(node.display, Display::Flex); }
                lines[index].clone_from(&text.0);
            }
            lines
        };
        let [title, hint, _] = read(&mut app, true);
        assert!(title.contains("Полоса 1") && hint.contains("ЛКМ по полосе"));
        let card = {
            let w = app.world_mut();
            w.query_filtered::<Entity, With<construction::Slot>>().iter(w).next().unwrap()
        };
        app.world_mut().entity_mut(card).insert(Interaction::Hovered);
        read(&mut app, false);
        app.world_mut().entity_mut(card).insert(Interaction::None);
        read(&mut app, true);
        app.world_mut().resource_mut::<panel::Panel>().drawer = 1;
        read(&mut app, false);
        app.world_mut().resource_mut::<panel::Panel>().drawer = 0;
        for (reason, problem, advice) in [
            ("Путь занят. Сдвиньте вагон вдоль пути", "Путь занят", "Сдвиньте вагон вдоль пути"),
            ("Полоса занята. Укажите свободную полосу", "Полоса занята", "Укажите свободную полосу"),
        ] {
            app.insert_resource(construction::tests::car_tool(Some(1), Some(reason)));
            let [title, hint, detail] = read(&mut app, true);
            assert!(title.contains("Полоса 2"));
            assert_eq!((hint.as_str(), detail.as_str()), (problem, advice));
        }
        app.insert_resource(construction::tests::car_tool(None, None));
        let [title, hint, _] = read(&mut app, true);
        assert!(!title.contains("Полоса") && hint.contains("рельсы"));
    }

    #[test]
    fn rail_ui_placement_dock_shows_side_lane_controls_and_refusal_without_stale_buttons() {
        let mut site = construction::RailPlacement {
            kind: RangeUnitKind::RailLoco,
            allied: false,
            sandbox: true,
            lane: Some(8),
            aligned: false,
            issue: None,
        };
        let check = |view: &Sheet| {
            assert!(view.items.iter().all(Vec::is_empty));
            for text in [&view.title, &view.hint, &view.detail] {
                assert!(!text.is_empty() && text.chars().count() <= 44, "{text}");
            }
        };
        let view = placement_sheet(&site);
        check(&view);
        assert!(view.title.contains("Противник") && view.title.contains("Полоса 8"));
        assert!(view.hint.contains("Q/E") && view.hint.contains("ЛКМ"));
        assert!(view.detail.contains("Shift") && view.detail.contains("ПКМ"));
        site.issue = Some("Полоса занята. Укажите свободную полосу");
        let view = placement_sheet(&site);
        check(&view);
        assert!(view.alert && view.hint.contains("занята") && view.detail.contains("свободную"));
        site.lane = None;
        site.allied = true;
        site.issue = Some("Укажите рельсы выбранной стороны");
        let view = placement_sheet(&site);
        check(&view);
        assert!(view.detail.contains("ПКМ") && view.detail.contains('J'));
        site.issue = None;
        site.kind = RangeUnitKind::RailLoader;
        for aligned in [true, false] {
            site.aligned = aligned;
            let view = placement_sheet(&site);
            check(&view);
            assert_eq!(view.hint.contains("Q/E"), !aligned);
        }
    }

    #[test]
    fn rail_ui_depot_explains_the_existing_order_before_the_next_one() {
        let mut view = Sheet::default();
        depot_advice(&mut view, None, false, None, None, None);
        assert!(view.hint.contains("локомотиву") && view.detail.contains("Дождитесь его выпуска"));
        depot_advice(&mut view, None, false, Some(8), Some(3), None);
        assert!(view.hint.contains("#8") && view.detail.contains("#3"));
        depot_advice(&mut view, None, true, Some(8), Some(3), None);
        assert!(view.hint.contains("отдельный") && !view.detail.contains('#'));
        depot_advice(&mut view, None, false, None, None, Some((136, 100)));
        assert!(view.alert && view.detail.contains("13,6 м") && view.detail.contains("10,0 м"));
        for (reason, clue) in [
            (DepotWait::Coupling { train: 65535 }, "#65535"),
            (DepotWait::Occupied, "занят"),
            (DepotWait::ShortTrack { needed_dm: 240, available_dm: 120 }, "24,0 м"),
        ] {
            let mut view = Sheet::default();
            depot_advice(&mut view, Some(reason), true, Some(9), None, Some((136, 100)));
            assert!(view.alert && (view.hint.contains(clue) || view.detail.contains(clue)));
            assert!(!view.detail.contains("13,6"));
            assert!(view.hint.chars().count() <= 44 && view.detail.chars().count() <= 44);
        }
    }

    #[test]
    fn rail_ui_traction_is_advisory_and_route_errors_take_priority() {
        let p = RailPlanner {
            active: true,
            tool: Tool::Route { train: 1, stop: None },
            ..default()
        };
        for (issue, clue) in [
            (RailTractionIssue::NoLoco, "локомотива"),
            (RailTractionIssue::Engine, "двигатель"),
            (RailTractionIssue::Power, "энергии"),
            (RailTractionIssue::Insufficient, "тяги"),
        ] {
            let info = RouteInfo {
                lanes: 2, cargo: true, derailed: false, traction: Some(traction_hint(issue)),
            };
            let view = route_sheet(&p, 1, None, Some(info));
            assert!(view.alert && view.detail.contains(clue));
            assert!(route_issue(Some(info), None, None).is_none());
            let wreck = RouteInfo { derailed: true, ..info };
            let view = route_sheet(&p, 1, None, Some(wreck));
            assert!(view.alert && view.detail.contains("сошёл"));
        }
    }

    #[test]
    fn rail_ui_wagon_keeps_dispatch_and_explains_why_it_cannot_start() {
        let mut scene = scene(true);
        let train = scene.sim.spawn_rail_train_at(
            true, 1, 0, Fx::from_int(240), 1, &[(RangeUnitKind::RailWagon, 1, 2)],
        ).unwrap();
        let id = scene.sim.rails.as_ref().unwrap().trains[usize::from(train)]
            .as_ref().unwrap().cars[0].unit_id;
        let before = train_sheet(&scene.sim, id, train);
        assert!(before.alert && before.detail.contains("локомотива"));
        assert!(!before.items[0][1].disabled);
        let hit = Target { id: 0, s: 360, at: [0; 3], lanes: 1 };
        let notice = send_train(&mut scene.sim, train, hit, None).unwrap();
        assert!(notice.contains("задан") && notice.contains("локомотива"));
        let after = train_sheet(&scene.sim, id, train);
        assert!(after.alert && !after.detail.contains("В пути"));
        scene.sim.rails.as_mut().unwrap().trains[usize::from(train)]
            .as_mut().unwrap().state = TrainState::WaitingSignal;
        let signal = train_sheet(&scene.sim, id, train);
        assert!(signal.detail.contains("сигнала"));
    }

    #[test]
    fn rail_ui_coupling_hints_explain_the_actual_selection() {
        use RailCouplingIssue::*;
        for (issue, clue) in [
            (Tail, "хвосту"), (Selection, "выбранных"), (Lead, "ведущий"),
            (Rear, "второй"), (Hostile, "свои"), (CarLimit, "много"),
            (Distance, "ближе"), (Level, "уровнях"), (Width, "широкий"), (Space, "место"),
        ] {
            let hint = coupling_hint(issue);
            assert!(hint.contains(clue) && hint.chars().count() <= 44, "{issue:?}: {hint}");
            assert!(!hint.contains("выберите два"));
        }
    }

    #[test]
    fn rail_ui_separates_a_cursor_quote_from_orders_and_preserves_locked_points() {
        let mut p = RailPlanner::default();
        p.active = true;
        p.waypoints = vec![[24, 16, 100]];
        p.hover = Some([480, 16, 100]);
        p.est_cost_iu = 10_000;
        p.valid = true;
        assert_eq!(p.preview_points().len(), 2);
        assert!(!p.ready());
        assert!(!p.notice_text().contains("Enter"));
        let draft = planning(&p, Some(0));
        assert!(draft.hint.contains("ЛКМ") && !draft.hint.contains("Enter"));
        assert!(
            draft.alert && draft.detail.contains("не хватает") && draft.detail.contains("частями")
        );
        assert!(draft.items[1][0].disabled);
        p.waypoints.push(p.hover.take().unwrap());
        p.hover = Some([256, 216, 256]);
        assert_eq!(p.preview_points(), p.waypoints);
        assert!(p.ready());
        assert!(p.notice_text().contains("Enter"));
        let missing = planning(&p, None);
        assert!(missing.alert && missing.detail.contains("без склада"));
        assert!(missing.items[1][0].disabled && !missing.items[1][0].on);
        assert!(!missing.items[1][0].title.contains("Enter"));
        assert_eq!(missing.hint, RAIL_SCENARIO);
        assert!(!planning(&p, Some(0)).items[1][0].disabled);
        let straight = planning(&p, Some(20_000));
        assert!(!straight.alert && !straight.items[1][0].disabled);
        assert!(straight.hint.contains("Enter") && straight.hint.contains("Поворот"));
        p.bend = true;
        assert!(!instruction(&p).contains("Enter"));
        p.bend = false;
        p.waypoints.push(p.hover.unwrap());
        assert!(instruction(&p).contains("Enter"));
        p.waypoints.pop();
        p.valid = false;
        p.reason = issue(RailPlanIssue::Geometry(TrackFault::Grade));
        let blocked = planning(&p, None);
        assert!(blocked.alert && blocked.detail.contains("уклон"));
        assert!(blocked.items[1][0].disabled);
        assert!(!blocked.hint.contains("Enter"));
        assert!(issue(RailPlanIssue::Unavailable).contains("без повреждений"));
    }

    #[test]
    fn rail_ui_layout_clears_the_catalogue_minimap_and_command_column() {
        for viewport in [
            Vec2::new(800., 450.),
            Vec2::new(960., 540.),
            Vec2::new(1280., 720.),
            Vec2::new(1600., 900.),
            Vec2::new(1920., 1080.),
            Vec2::new(3840., 2160.) / 2.,
        ] {
            let compact = construction::is_compact_dock(viewport);
            let base = if compact { 72. } else { 16. };
            let dock = base + construction::dock_height(viewport);
            for raised in [false, true] {
                let (left, bottom, width) = bounds(viewport, raised, false);
                assert!(left >= 0. && left + width <= viewport.x);
                assert!(width >= 390. && bottom + 134. <= viewport.y);
                if raised {
                    assert!(bottom > dock);
                }
                if bottom < dock {
                    assert!(left >= construction::catalogue_left(viewport));
                    assert!(left + width <= viewport.x - if compact { 320. } else { 226. });
                }
            }
        }
        use bevy::ecs::system::{IntoSystem, System};
        let mut w = World::new();
        IntoSystem::into_system(refresh).initialize(&mut w);
        IntoSystem::into_system(super::super::handle_rail_planner_input).initialize(&mut w);
    }

    // A flat 64 m field exercises the real command path without a full map.
    fn scene(with_track: bool) -> Scene {
        scene_with_units(with_track, &[])
    }

    fn scene_with_units(with_track: bool, extra: &[(RangeUnitKind, [i32; 3])]) -> Scene {
        rail_scene(with_track, extra, true)
    }

    fn rail_scene(with_track: bool, extra: &[(RangeUnitKind, [i32; 3])], economic: bool) -> Scene {
        use modding::range::{RangeLayout, RangeUnitDef};
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
        layout.size = [640, 128, 640];
        layout.clear_min = [16, 16];
        layout.clear_max = [624, 624];
        layout.ground_level = 16;
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.battle = true;
        layout.endless_battle = true;
        if with_track {
            layout.rails.push(modding::rail::RangeRailLine {
                waypoints: vec![[96, 16, 304], [512, 16, 304]],
                lanes: 1,
                allied: true,
                prebuilt: true,
            });
        }
        layout.units = [(true, [100, 16, 100]), (false, [540, 16, 540])]
            .into_iter()
            .map(|(allied, at)| RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied,
                at,
                weapon: None,
            })
            .collect();
        layout.units.extend(extra.iter().map(|&(kind, at)| RangeUnitDef {
            kind,
            allied: true,
            at,
            weapon: None,
        }));
        let mut economy = modding::range_economy::RangeEconomy::stock();
        if let Some(balance) = economy.balance.as_mut() {
            balance.ai = None;
        }
        layout.economy = economic.then_some(economy);
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../../../../data/energy-cannon.ron"
        ))
        .unwrap();
        let mut sim = BlastRange::with_layout(cfg, layout.clone()).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        sim.start_battle().unwrap();
        panel::hud::tests::app_with_scene(sim, Workshop::new(Some(layout), false))
            .world_mut()
            .remove_resource::<Scene>()
            .unwrap()
    }

    #[test]
    fn rail_ui_no_store_keeps_the_draft_and_rejects_button_and_enter_on_both_worlds() {
        let mut scene = rail_scene(true, &[], false);
        let stale = ui_snapshot::UiSnapshot {
            matter_breakdown: Some((9_000, 10_000, 0, 0, 0)),
            ..default()
        };
        for replica in [false, true] {
            if replica {
                scene.sim = scene.sim.build_replica().unwrap();
            }
            scene.sim.enable_client_outbox(true);
            assert_eq!(bank(&scene.sim, Some(&stale)), None);
            let mut p = RailPlanner { active: true, ..default() };
            let menu = planning(&p, None);
            assert_eq!(menu.hint, RAIL_SCENARIO);
            let disabled = |tool| menu.items[1].iter()
                .find(|b| b.action == Act::Tool(tool)).unwrap().disabled;
            assert!(disabled(Tool::Repair));
            assert!(!disabled(Tool::Switch) && !disabled(Tool::Crossing));
            let hit = target(&scene.sim, Tool::Repair, Some([304, 16, 304]));
            assert!(hit.is_some());
            assert_eq!(service(&mut scene.sim, Tool::Repair, hit), Err(NO_STORE));
            p.waypoints = vec![[96, 16, 400], [512, 16, 400]];
            p.evaluate_live(&scene.sim);
            assert!(p.ready(), "{}", p.reason);
            let points = p.waypoints.clone();
            for click in [Some(Act::Commit), None] {
                let mut keys = ButtonInput::default();
                if click.is_none() {
                    keys.press(KeyCode::Enter);
                }
                scene.notice.clear();
                plan(
                    &mut scene, &mut p, click, &mut ButtonInput::default(),
                    &mut keys, None, false, true,
                );
                assert_eq!(scene.notice, NO_STORE);
                assert_eq!(p.waypoints, points);
                assert!(p.active && !keys.just_pressed(KeyCode::Enter));
                assert!(!scene.sim.has_client_outbox_pending());
            }
        }
    }

    #[test]
    fn rail_ui_replica_with_empty_store_can_still_queue_paid_track() {
        let mut scene = scene(false);
        scene.sim = scene.sim.build_replica().unwrap();
        scene.sim.enable_client_outbox(true);
        assert_eq!(bank(&scene.sim, None), Some(0));
        let mut p = RailPlanner {
            active: true,
            waypoints: vec![[96, 16, 304], [512, 16, 304]],
            ..default()
        };
        commit(&mut p, &mut scene);
        assert!(p.waypoints.is_empty() && p.end.is_some());
        assert!(matches!(scene.sim.take_client_outbox().as_slice(),
            [Command::BuildRail { allied: true, prebuilt: false, .. }]
        ));
    }

    #[test]
    fn rail_ui_crawler_rmb_targets_loader_or_explains_refusal() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        use sim_core::blast::battle::commands::Command;
        let mut sim = scene_with_units(true, &[
            (RangeUnitKind::Crawler, [422, 16, 176]),
            (RangeUnitKind::RailLoader, [422, 16, 304]),
        ]).sim;
        let mut edit = Workshop::new(sim.layout.clone(), false);
        edit.controlled = Some(3);
        let view = selection(
            &RailPlanner::default(), &sim, &edit, &construction::Catalog::default(),
            None, panel::colony::dock::Idle::None,
        ).unwrap();
        assert!(view.hint.contains("ПКМ") && view.hint.contains("погрузчику"));
        assert!(view.detail.contains("из бака"));
        assert!(view.items[0].iter().any(|b| b.title == "На выгрузку L"));
        edit.controlled = Some(2);
        edit.selected_units = vec![2];
        sim.enable_client_outbox(true);
        let mut camera = Camera::default();
        camera.computed.clip_from_view = OrthographicProjection {
            area: Rect::from_corners(Vec2::new(-320., -240.), Vec2::new(320., 240.)),
            near: 1.,
            far: 1200.,
            ..OrthographicProjection::default_3d()
        }.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1600, 900),
            scale_factor: 1.,
        });
        let gt = GlobalTransform::from(Transform::from_xyz(422., 300., 304.)
            .looking_at(Vec3::new(422., 0., 304.), Vec3::NEG_Z));
        // Aim at actual portal steel. A rail vehicle can pass through its centre.
        let cursor = (-40..=40).step_by(4)
            .flat_map(|x| (-40..=40).step_by(4).map(move |z| (x, z)))
            .find_map(|(x, z)| {
                let p = Vec3::new(422.5 + x as f32, 24., 304.5 + z as f32);
                let screen = camera.world_to_viewport(&gt, p).ok()?;
                let ray = camera.viewport_to_world(&gt, screen).ok()?;
                matches!(workbench::pick(&sim, ray), Some((_, Some(workbench::Selection::Unit(3)))))
                    .then_some(screen)
            }).expect("pick a solid loader voxel");
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(1600, 900).with_scale_factor_override(1.),
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(cursor));
        let mut app = panel::hud::tests::app_with_scene(sim, edit);
        app.init_resource::<ButtonInput<MouseButton>>()
            .add_message::<bevy::input::mouse::MouseWheel>()
            .add_systems(Update, workbench::input);
        app.world_mut().spawn(window);
        app.world_mut().spawn((camera, gt, GasCamera));
        fn click(app: &mut App) -> Mut<'_, Scene> {
            let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            mouse.reset(MouseButton::Right);
            mouse.press(MouseButton::Right);
            app.update();
            app.world_mut().resource_mut::<Scene>()
        }
        {
            let mut s = click(&mut app);
            assert!(s.notice.contains("Бак пуст"), "{}", s.notice);
            assert!(!s.sim.hauling(2) && !s.sim.has_client_outbox_pending());
            let tank = s.sim.mining().unwrap().tank(2).unwrap();
            s.sim.matter.economy.ledger.generate(tank, 2_000_000);
            assert!(s.sim.execute_command(Command::ToggleRailLoaderMode { loader: 3 }).accepted());
            let _ = s.sim.take_client_outbox();
        }
        {
            let mut s = click(&mut app);
            assert!(s.notice.contains("нажмите L"), "{}", s.notice);
            assert!(!s.sim.hauling(2) && !s.sim.has_client_outbox_pending());
            assert!(s.sim.execute_command(Command::ToggleRailLoaderMode { loader: 3 }).accepted());
            let _ = s.sim.take_client_outbox();
        }
        for replica in [false, true] {
            if replica {
                app.world_mut().resource_mut::<Scene>().sim.set_replica_mode(true);
            }
            let mut s = click(&mut app);
            assert!(s.notice.contains("передан"), "{}", s.notice);
            assert!(s.sim.hauling(2));
            assert!(matches!(s.sim.take_client_outbox().as_slice(),
                [Command::UnloadCrawler { actor: 2, dock: Some(3) }]));
        }
    }

    #[test]
    fn rail_ui_stop_choices_explain_missing_cargo_and_narrow_track() {
        let stop = Some(Stop::Pause);
        let p = RailPlanner {
            active: true,
            tool: Tool::Route { train: 3, stop },
            ..default()
        };
        let info = RouteInfo {
            lanes: 2,
            cargo: false,
            derailed: false,
            traction: None,
        };
        let view = route_sheet(&p, 3, stop, Some(info));
        assert!(view.detail.contains("грузовой вагон"));
        let row = &view.items[0];
        assert!(row.len() <= SLOTS && row[0].on && !row[0].disabled);
        assert!(row[1].disabled && row[2].disabled);
        assert_eq!(row[3].action, Act::Undo);
        let hit = Target {
            id: 1,
            s: 16,
            at: [0; 3],
            lanes: 1,
        };
        assert!(route_issue(Some(info), Some(Stop::Load), None).is_some());
        assert!(route_issue(Some(info), None, Some(hit)).is_some());
        let p = RailPlanner {
            target: Some(hit),
            ..p
        };
        let view = route_sheet(&p, 3, stop, Some(info));
        assert!(view.alert && view.detail.contains("Узкий путь"));
        assert!(route_issue(Some(RouteInfo { lanes: 1, ..info }), stop, Some(hit)).is_none());
    }

    #[test]
    fn rail_ui_stop_buttons_set_real_schedule_only_after_target_click() {
        use sim_core::blast::rail::WaitMode;
        let mut scene = scene(true);
        let train = scene
            .sim
            .spawn_rail_train_at(
                true,
                1,
                0,
                Fx::from_int(300),
                1,
                &[
                    (RangeUnitKind::RailLoco, 1, 2),
                    (RangeUnitKind::RailWagon, 1, 2),
                ],
            )
            .unwrap();
        let schedule = |s: &Scene| {
            s.sim.rails.as_ref().unwrap().trains[usize::from(train)]
                .as_ref()
                .unwrap()
                .schedule
                .iter()
                .map(|st| st.wait_mode)
                .collect::<Vec<_>>()
        };
        let entry = train_sheet(&scene.sim, 0, train).items[0][2].action;
        let Act::Tool(tool) = entry else {
            panic!("missing stop button")
        };
        let mut keys = ButtonInput::default();
        let mut mouse = ButtonInput::default();
        for (mode, cancel) in [
            (Stop::Load, true),
            (Stop::Load, false),
            (Stop::Unload, false),
        ] {
            let mut p = RailPlanner {
                active: true,
                tool,
                ..default()
            };
            let Tool::Route { stop, .. } = tool else {
                unreachable!()
            };
            let sheet = route_sheet(&p, train, stop, route_info(&scene.sim, train));
            let choice = sheet.items[0]
                .iter()
                .find(|i| i.title == mode.label())
                .unwrap();
            assert!(!choice.disabled);
            let before = schedule(&scene);
            plan(
                &mut scene,
                &mut p,
                Some(choice.action),
                &mut mouse,
                &mut keys,
                None,
                true,
                true,
            );
            assert_eq!(
                p.tool,
                Tool::Route {
                    train,
                    stop: Some(mode)
                }
            );
            assert_eq!(schedule(&scene), before);
            if cancel {
                plan(
                    &mut scene,
                    &mut p,
                    Some(Act::Undo),
                    &mut mouse,
                    &mut keys,
                    None,
                    true,
                    true,
                );
                assert_eq!(schedule(&scene), before);
            } else {
                mouse.press(MouseButton::Left);
                let x = if mode == Stop::Load { 496 } else { 414 };
                plan(
                    &mut scene,
                    &mut p,
                    None,
                    &mut mouse,
                    &mut keys,
                    Some([x, 16, 304]),
                    false,
                    true,
                );
                assert!(!mouse.just_pressed(MouseButton::Left));
            }
            assert!(!p.active && p.tool == Tool::Track);
        }
        // The first shuttle stop also records a timed return to the origin.
        assert_eq!(
            schedule(&scene),
            [
                WaitMode::UntilFull,
                WaitMode::FixedTicks,
                WaitMode::UntilEmpty
            ]
        );
        dispatch(&mut scene.sim, train, [460, 16, 304], true).unwrap();
        assert_eq!(schedule(&scene).last(), Some(&WaitMode::FixedTicks));
        dispatch(&mut scene.sim, train, [480, 16, 304], false).unwrap();
        assert_eq!(schedule(&scene), [WaitMode::HoldPosition]);
        scene.sim.set_replica_mode(true);
        assert!(route_info(&scene.sim, train).unwrap().cargo);
    }

    #[test]
    fn rail_ui_mouse_build_undo_continue_and_close_without_enter() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        let scene = scene(false);
        let snapshot = ui_snapshot::UiSnapshot {
            matter_total: Some((9_000, 15_000)),
            matter_breakdown: Some((2_000, 5_000, 7_000, 10_000, 1_000)),
            ..default()
        };
        assert_eq!(bank(&scene.sim, Some(&snapshot)), Some(2_000));
        let mut witness = RailPlanner::default();
        preview_at(&scene.sim, &mut witness, None, false);
        assert!(witness.ready() && witness.est_cost_iu > 0);
        assert!(!witness.samples.is_empty());
        preview_at(&scene.sim, &mut witness, None, true);
        assert!(!witness.ready() && !witness.reason.is_empty());
        assert!(witness.issue_at.is_some());
        assert!(!witness.samples.is_empty());
        assert!(scene.sim.rails.is_none());
        let mut app = App::new();
        app.insert_resource(Workshop::new(scene.sim.layout.clone(), false))
            .insert_resource(scene)
            .insert_resource(snapshot)
            .init_resource::<construction::Catalog>()
            .init_resource::<RailPlanner>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, (handle_rail_planner_input, refresh).chain());
        let mut window = Window {
            resolution: bevy::window::WindowResolution::new(960, 540)
                .with_scale_factor_override(1.),
            focused: true,
            ..default()
        };
        window.set_cursor_position(Some(Vec2::new(480., 270.)));
        app.world_mut().spawn(window);
        let mut camera = Camera::default();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(960, 540),
            scale_factor: 1.,
        });
        let mut projection = OrthographicProjection::default_3d();
        projection.update(960., 540.);
        camera.computed.clip_from_view = projection.get_clip_from_view();
        let camera = app.world_mut().spawn((camera, GasCamera)).id();
        build(
            &mut app.world_mut().commands(),
            camera,
            &TextFont::default(),
        );
        app.world_mut().flush();
        app.update();

        // The default (non-colony) battle still offers J. At compact
        // scale this must be above the roster, even without a catalogue.
        let roster = app.world_mut().spawn((panel::hud::RosterStrip, Node::default())).id();
        app.update();
        let w = app.world_mut();
        let (_, console) = w.query::<(&Part, &Node)>().iter(w)
            .find(|(part, _)| matches!(part, Part::Console)).unwrap();
        assert_eq!(console.display, Display::Flex);
        assert_eq!(console.bottom, px(bounds(Vec2::new(960., 540.), true, true).1));
        w.despawn(roster);
        app.update();

        fn button(app: &mut App, act: Act, disabled: bool) {
            let world = app.world_mut();
            let id = world
                .query::<(Entity, &Bind, &Node)>()
                .iter(world)
                .find(|(_, bind, node)| {
                    bind.0 == act && bind.1 == disabled && node.display == Display::Flex
                })
                .unwrap_or_else(|| panic!("missing visible {act:?} disabled={disabled}"))
                .0;
            world.entity_mut(id).insert(Interaction::Pressed);
            world
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
            app.update();
            app.world_mut().entity_mut(id).insert(Interaction::None);
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .reset(MouseButton::Left);
        }
        let pick = |app: &mut App, x: f32| {
            let tr = Transform::from_xyz(x + 0.5, 800., 304.5).looking_to(-Vec3::Y, -Vec3::Z);
            app.world_mut()
                .entity_mut(camera)
                .insert(GlobalTransform::from(tr));
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
            app.update();
            assert!(!app
                .world()
                .resource::<ButtonInput<MouseButton>>()
                .just_pressed(MouseButton::Left));
        };
        fn planner(app: &App) -> &RailPlanner {
            app.world().resource::<RailPlanner>()
        }
        button(&mut app, Act::Open, false);
        assert!(planner(&app).active);
        button(&mut app, Act::Width(1), false);
        assert_eq!(planner(&app).lanes, 2);
        button(&mut app, Act::Width(-1), false);
        pick(&mut app, 96.);
        assert_eq!(planner(&app).waypoints.len(), 1);
        assert!(!planner(&app).ready());
        pick(&mut app, 108.);
        assert!(!planner(&app).ready());
        button(&mut app, Act::Commit, true);
        assert_eq!(planner(&app).waypoints.len(), 2);
        button(&mut app, Act::Undo, false);
        pick(&mut app, 512.);
        let p = planner(&app);
        assert!(p.ready() && p.est_cost_iu > 0, "{}", p.reason);
        let end = p.waypoints[1];
        let straight_price = p.est_cost_iu;
        assert_eq!((end[0], end[2]), (512, 304));
        button(&mut app, Act::Bend, false);
        let aim = Transform::from_xyz(576.5, 800., 416.5).looking_to(-Vec3::Y, -Vec3::Z);
        app.world_mut()
            .entity_mut(camera)
            .insert(GlobalTransform::from(aim));
        app.update();
        let p = planner(&app);
        assert!(p.bend && !p.ready());
        assert_eq!(p.preview_points().len(), 3);
        assert_eq!(p.waypoints.len(), 2);
        assert!(planning(p, None).items[1][0].disabled);
        // The old shortcut is still reachable when its button is disabled.
        button(&mut app, Act::Commit, true);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Enter);
        app.update();
        assert!(app.world().resource::<Scene>().sim.rails.is_none());
        button(&mut app, Act::Undo, false);
        let p = planner(&app);
        assert!(!p.bend && p.ready());
        assert_eq!(p.waypoints.last(), Some(&end));
        assert_eq!(p.est_cost_iu, straight_price);
        button(&mut app, Act::Commit, false);
        assert_eq!(planner(&app).end, Some(end));
        assert!(planner(&app).waypoints.is_empty());
        button(&mut app, Act::Continue, false);
        assert_eq!(&planner(&app).waypoints, &[end]);
        button(&mut app, Act::Close, false);
        assert!(!planner(&app).active && planner(&app).waypoints.is_empty());
        button(&mut app, Act::Open, false);
        button(&mut app, Act::Tool(Tool::Remove), false);
        // A miss leaves target mode armed, with no accidental demolition.
        pick(&mut app, 624.);
        assert_eq!(planner(&app).tool, Tool::Remove);
        assert!(planner(&app).message.is_some() && planner(&app).target.is_none());
        let hover = Transform::from_xyz(304.5, 800., 309.5).looking_to(-Vec3::Y, -Vec3::Z);
        app.world_mut()
            .entity_mut(camera)
            .insert(GlobalTransform::from(hover));
        app.update();
        let p = planner(&app);
        let aimed = p.target.expect("target marker for demolition");
        assert_eq!(aimed.at[2], 304);
        assert!(p.samples.len() > 2 && p.message.is_none());
        assert_eq!(p.samples.first().unwrap()[0].round(), 96.);
        assert_eq!(p.samples.last().unwrap()[0].round(), 512.);
        assert!(planning(p, None).detail.contains("Вся ветка"));
        button(&mut app, Act::Undo, false);
        assert!(planner(&app).target.is_none() && planner(&app).samples.is_empty());
        button(&mut app, Act::Close, false);
        let mut scene = app.world_mut().resource_mut::<Scene>();
        assert_eq!(
            scene
                .sim
                .rails
                .as_ref()
                .unwrap()
                .edges
                .iter()
                .flatten()
                .count(),
            1
        );
        scene.sim.set_replica_mode(true);
        let mut p = RailPlanner::default();
        p.tool = Tool::Repair;
        p.target = target(&scene.sim, p.tool, Some([304, end[1], 309]));
        assert_eq!(p.target.map(|t| t.id), Some(aimed.id));
        highlight(&scene.sim, &mut p);
        assert!(p.samples.len() > 2);
        assert_eq!(p.samples.first().unwrap()[0].round(), 96.);
        assert_eq!(p.samples.last().unwrap()[0].round(), 512.);
    }
}
