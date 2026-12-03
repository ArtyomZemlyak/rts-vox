use super::*;
use positions::PositionProfile;

#[path = "formation_context.rs"]
mod context;
#[path = "formation_targeting.rs"]
pub(super) mod targeting;

const INPUTS: usize = 27;
const SHORT_MARGIN: f64 = 12.0;
const MODEL_MARGIN: i64 = 127 * 1000;
const OPENING_FEATURES: [usize; 5] = [0, 10, 11, 12, 15];
const APPROACH_SCORE_OFFSETS: [u32; 4] = [0, 40, 80, 160];
const APPROACH_INPUTS: usize = APPROACH_SCORE_OFFSETS.len() * 2 + INPUTS + 2;

#[derive(Clone)]
struct Branch {
    name: &'static str,
    plan: Plan,
    opening_policy: Option<(Arc<Tuning>, Arc<Tuning>)>,
}

#[derive(Clone, Copy)]
struct OpeningAlternatives {
    priority_targets: bool,
    screen_plans: bool,
    volley_plans: bool,
    aim_commit: bool,
    opening_pairs: bool,
    cover_commit: bool,
    assigned_salvo: bool,
    joint_targets: bool,
    opening_response: bool,
    response_alternate: bool,
    response_model_threat: bool,
    response_early_escape: bool,
    opening_reload_cover: bool,
    assignment_sweep: bool,
    projectile_evasion: bool,
    battery_commit: bool,
    brief_orders: bool,
    order_release: bool,
    salvo_screen: bool,
    pressure_lock: bool,
    pressure_advance: bool,
    anchor_pair: bool,
    aim_spread: bool,
    flank_aim: bool,
    disengage: bool,
    intercept: bool,
    covered_lanes: bool,
    split_approach: bool,
    split_approach_targets: bool,
    suppression_routes: bool,
}

impl OpeningAlternatives {
    fn parse(flags: &[String]) -> Self {
        let enabled = |flag| flags.iter().any(|arg| arg == flag);
        Self {
            priority_targets: enabled("--priority-targets"),
            screen_plans: enabled("--screen-plans"),
            volley_plans: enabled("--volley-plans"),
            aim_commit: enabled("--aim-commit"),
            opening_pairs: enabled("--opening-pairs"),
            cover_commit: enabled("--opening-cover-commit"),
            assigned_salvo: enabled("--opening-assigned-salvo"),
            joint_targets: enabled("--opening-joint-targets"),
            opening_response: enabled("--opening-response"),
            response_alternate: enabled("--opening-response-alternate"),
            response_model_threat: enabled("--opening-response-model-threat"),
            response_early_escape: enabled("--opening-response-early-escape"),
            opening_reload_cover: enabled("--opening-reload-cover"),
            assignment_sweep: enabled("--opening-assignment-sweep"),
            projectile_evasion: enabled("--opening-evasion"),
            battery_commit: enabled("--opening-battery-commit"),
            brief_orders: enabled("--opening-brief"),
            order_release: enabled("--opening-order-release"),
            salvo_screen: enabled("--opening-salvo-screen"),
            pressure_lock: enabled("--opening-pressure-lock"),
            pressure_advance: enabled("--opening-pressure-advance"),
            anchor_pair: enabled("--opening-anchor-pair"),
            aim_spread: enabled("--opening-aim-spread"),
            flank_aim: enabled("--opening-flank-aim"),
            disengage: enabled("--opening-disengage"),
            intercept: enabled("--opening-intercept"),
            covered_lanes: enabled("--opening-covered-lanes"),
            split_approach: enabled("--opening-split-approach"),
            split_approach_targets: enabled("--opening-split-approach-targets"),
            suppression_routes: enabled("--opening-suppression-routes"),
        }
    }
}

fn opening_branches(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    duration: u32,
    model: &Tuning,
    alternatives: OpeningAlternatives,
) -> Vec<Branch> {
    let mut choices = branches(world, observation, allied, duration);
    if alternatives.priority_targets {
        append_target_branches(&mut choices, world, observation, allied);
    }
    if alternatives.screen_plans {
        append_screen_branches(&mut choices, world, observation, allied);
    }
    if alternatives.volley_plans {
        append_volley_branches(&mut choices, world, observation, allied, model);
    }
    if alternatives.aim_commit {
        append_aim_commit(&mut choices, world, observation, allied);
    }
    if alternatives.opening_pairs {
        append_opening_pairs(&mut choices, world, observation, allied, model);
    }
    if alternatives.cover_commit {
        append_cover_commit(&mut choices, world, observation, allied, model);
    }
    if alternatives.assigned_salvo {
        append_assigned_salvo(&mut choices, world, observation, allied, model);
    }
    if alternatives.joint_targets {
        targeting::append_joint_targets(&mut choices, world, observation, allied, model);
    }
    if alternatives.assignment_sweep {
        targeting::append_assignment_sweep(&mut choices, world, observation, allied, model);
    }
    if alternatives.opening_response || alternatives.response_early_escape {
        targeting::append_opening_response(
            &mut choices,
            world,
            observation,
            allied,
            model,
            targeting::ResponseOptions {
                alternate: alternatives.response_alternate,
                model_threat: alternatives.response_model_threat,
                early_escape: alternatives.response_early_escape,
            },
        );
    }
    if alternatives.opening_reload_cover {
        let flanks: Vec<_> = choices
            .iter()
            .filter_map(|branch| {
                let name = match branch.name {
                    "left" => "reload-cover-left",
                    "right" => "reload-cover-right",
                    _ => return None,
                };
                let mut flank = branch.clone();
                flank.name = name;
                flank.plan.targeting = Targeting::ReloadCover {
                    paired: false,
                    alternate: false,
                };
                flank.plan.move_while_reloading = true;
                Some(flank)
            })
            .collect();
        choices.extend(flanks);
        let movers = observation
            .units
            .iter()
            .filter(|unit| unit.allied == allied && unit.alive && unit.armed && unit.can_reposition)
            .count();
        let features = choices[0].plan.features;
        for (name, paired, alternate) in [
            ("reload-cover", false, false),
            ("reload-cover-alt", false, true),
            ("reload-cover-pair", true, false),
            ("reload-cover-pair-alt", true, true),
        ]
        .into_iter()
        .take(2 * movers.min(2))
        {
            choices.push(Branch {
                name,
                opening_policy: None,
                plan: Plan {
                    strategy: Strategy::Focus,
                    routes: Vec::new(),
                    features,
                    targeting: Targeting::ReloadCover { paired, alternate },
                    move_while_reloading: true,
                },
            });
        }
    }
    if alternatives.battery_commit {
        append_battery_commit(&mut choices, world, observation, allied, model);
    }
    if alternatives.salvo_screen {
        append_salvo_screen(&mut choices, world, observation, allied);
    }
    if alternatives.pressure_lock || alternatives.pressure_advance {
        append_pressure_openings(
            &mut choices,
            world,
            observation,
            allied,
            model,
            alternatives,
        );
    }
    if alternatives.anchor_pair {
        append_anchor_pair(&mut choices, world, observation, allied);
    }
    if alternatives.disengage {
        append_disengage(&mut choices, world, observation, allied);
    }
    if alternatives.intercept {
        append_intercept(&mut choices, world, observation, allied);
    }
    if alternatives.covered_lanes {
        append_coordinated_approach(&mut choices, world, observation, allied, true);
    }
    if alternatives.split_approach || alternatives.split_approach_targets {
        let target_limit = 1 + usize::from(alternatives.split_approach_targets);
        let splits = positions::split_approaches(world, observation, allied, target_limit);
        for (split, name) in splits.into_iter().zip(["split-approach", "split-approach-alt"]) {
            let Some((target, routes)) = split else {
                continue;
            };
            let plan = Plan {
                strategy: Strategy::Position,
                routes: routes.into(),
                features: choices[0].plan.features,
                targeting: Targeting::Screened(target),
                move_while_reloading: false,
            };
            if alternatives.split_approach_targets && name == "split-approach" {
                choices.push(Branch {
                    name: "split-approach-free",
                    opening_policy: None,
                    plan: Plan {
                        targeting: Targeting::Autonomous,
                        ..plan.clone()
                    },
                });
            }
            choices.push(Branch {
                name,
                opening_policy: None,
                plan,
            });
        }
    }
    if alternatives.suppression_routes {
        append_suppression_withdrawal(&mut choices, world, observation, allied);
    }
    if alternatives.aim_spread {
        choices.push(Branch {
            name: "aim-spread",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features: choices[0].plan.features,
                targeting: Targeting::AimSpread,
                move_while_reloading: false,
            },
        });
    }
    if alternatives.flank_aim {
        let aimed_flanks: Vec<_> = choices
            .iter()
            .filter_map(|branch| {
                let name = match branch.name {
                    "left" => "aim-flank-left",
                    "right" => "aim-flank-right",
                    _ => return None,
                };
                Some(Branch {
                    name,
                    opening_policy: None,
                    plan: Plan {
                        targeting: Targeting::AimSpread,
                        ..branch.plan.clone()
                    },
                })
            })
            .collect();
        choices.extend(aimed_flanks);
    }
    if alternatives.brief_orders {
        let short: Vec<_> = choices
            .iter()
            .filter_map(|branch| {
                let name = match branch.name {
                    "left" => "brief-left",
                    "right" => "brief-right",
                    "focus" => "brief-focus",
                    "spread" => "brief-spread",
                    _ => return None,
                };
                Some(Branch {
                    name,
                    opening_policy: None,
                    plan: Plan {
                        strategy: Strategy::Brief,
                        routes: branch.plan.routes.clone(),
                        features: branch.plan.features,
                        targeting: branch.plan.targeting,
                        move_while_reloading: branch.plan.move_while_reloading,
                    },
                })
            })
            .collect();
        choices.extend(short);
    }
    if alternatives.order_release {
        let short = [
            ("focus", "one-focus", "shot-focus", "actor-shot-focus"),
            ("spread", "one-spread", "shot-spread", "actor-shot-spread"),
            ("left", "one-left", "shot-left", "actor-shot-left"),
            ("right", "one-right", "shot-right", "actor-shot-right"),
        ]
        .into_iter()
        .filter_map(|(source, one, shot, actors)| {
            let original = choices.iter().find(|branch| branch.name == source)?;
            Some(
                [
                    (one, Strategy::OneDeadline),
                    (shot, Strategy::UntilEditedShot),
                    (actors, Strategy::ReleaseActorsAfterShot),
                ]
                .map(|(name, strategy)| {
                    let mut branch = original.clone();
                    branch.name = name;
                    branch.plan.strategy = strategy;
                    branch
                }),
            )
        })
        .flatten()
        .collect::<Vec<_>>();
        choices.extend(short);
    }
    if alternatives.projectile_evasion
        && observation.units.iter().any(|actor| {
            actor.allied == allied && actor.armed && actor.alive && actor.can_reposition
        })
    {
        let features = choices[0].plan.features;
        for (name, reloading_only) in [("evade-reload", true), ("evade-round", false)] {
            choices.push(Branch {
                name,
                opening_policy: None,
                plan: Plan {
                    strategy: Strategy::Focus,
                    routes: Vec::new(),
                    features,
                    targeting: Targeting::EvadeRound { reloading_only },
                    move_while_reloading: false,
                },
            });
        }
    }
    choices
}

const NAMES: [&str; 9] = [
    "base", "focus", "left", "right", "spread", "position", "quorum", "pressure", "cover",
];

pub(in super::super) const META_ORDER_ACTIONS: [&str; 6] = [
    "focus", "left", "right", "pressure", "cover", "joint-salvo-live",
];
pub(in super::super) const META_COMBINED_ROUTES: [&str; 4] = ["left", "right", "pressure", "cover"];
const FIRST_PAIRED_ORDER: usize = META_ORDER_ACTIONS.len() + META_COMBINED_ROUTES.len();
pub(in super::super) const META_PAIRED_ORDERS: usize = 2;
const REACTIVE_FLANKS: [(&str, FlankRelease); 4] = [
    ("left", FlankRelease::FiringLane),
    ("right", FlankRelease::FiringLane),
    ("left", FlankRelease::LoadedInLane),
    ("right", FlankRelease::LoadedInLane),
];
pub(in super::super) const META_REACTIVE_ORDERS: usize = REACTIVE_FLANKS.len();
pub(in super::super) const META_ROLE_ORDERS: usize = 6;
pub(in super::super) const META_FORMATION_ORDERS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlankRelease {
    Arrival,
    FiringLane,
    LoadedInLane,
}

fn paired_flank_routes(world: &BlastRange, observation: &Observation, allied: bool) -> Option<[Route; 2]> {
    let left = flank_routes(world, observation, allied, -1);
    let right = flank_routes(world, observation, allied, 1);
    let ready = positions::ready_shooters(world, observation, allied);
    left.iter()
        .flat_map(|a| right.iter().map(move |b| (a, b)))
        .filter(|(a, b)| a.actor != b.actor && positions::compatible(observation, a, b))
        .min_by_key(|(a, b)| {
            (
                usize::from(ready.contains(&a.actor)) + usize::from(ready.contains(&b.actor)),
                Reverse(usize::from(a.shot) + usize::from(b.shot)),
                a.exposed + b.exposed,
                a.travel.max(b.travel),
                a.travel.abs_diff(b.travel),
                a.actor,
                b.actor,
                a.point,
                b.point,
            )
        })
        .map(|(a, b)| [*a, *b])
}

#[derive(Clone, PartialEq, Eq)]
pub(in super::super) struct OpeningOrderPolicy {
    plan: Plan,
    previous_target: Option<usize>,
    release: FlankRelease,
    first_attack: Option<(usize, usize)>,
    committed: [Option<ShotCommitment>; 2],
}

impl OpeningOrderPolicy {
    pub(in super::super) fn new(
        world: &BlastRange,
        observation: &Observation,
        allied: bool,
        ticks: u32,
        action: usize,
        paired_flanks: bool,
        formation_start: usize,
    ) -> Option<Self> {
        if let Some(formation) = action.checked_sub(formation_start) {
            return Self::formation_option(world, observation, allied, formation);
        }
        let reactive_start = FIRST_PAIRED_ORDER + usize::from(paired_flanks) * META_PAIRED_ORDERS;
        if (FIRST_PAIRED_ORDER..reactive_start).contains(&action) {
            let routes = paired_flank_routes(world, observation, allied)?;
            return Some(Self::paired(routes, action == FIRST_PAIRED_ORDER + 1));
        }
        if META_ORDER_ACTIONS.get(action) == Some(&"joint-salvo-live") {
            return Self::from_branches(&[], action, reactive_start);
        }
        let branches = branches(world, observation, allied, ticks);
        Self::single(&branches, world, observation, allied, action, reactive_start)
    }

    pub(in super::super) fn all<'a>(
        world: &'a BlastRange,
        observation: &'a Observation,
        allied: bool,
        ticks: u32,
        count: usize,
        paired_flanks: bool,
        formation_start: usize,
    ) -> impl Iterator<Item = Option<Self>> + 'a {
        let branches = branches(world, observation, allied, ticks);
        let reactive_start = FIRST_PAIRED_ORDER + usize::from(paired_flanks) * META_PAIRED_ORDERS;
        let paired = paired_flanks.then(|| paired_flank_routes(world, observation, allied)).flatten();
        (0..count).map(move |action| {
            if let Some(formation) = action.checked_sub(formation_start) {
                Self::formation_option(world, observation, allied, formation)
            } else if (FIRST_PAIRED_ORDER..reactive_start).contains(&action) {
                paired.map(|routes| Self::paired(routes, action == FIRST_PAIRED_ORDER + 1))
            } else {
                Self::single(&branches, world, observation, allied, action, reactive_start)
            }
        })
    }

    fn formation_option(
        world: &BlastRange,
        observation: &Observation,
        allied: bool,
        formation: usize,
    ) -> Option<Self> {
        let mut policy = Self {
            plan: base_contact_branch([0; super::INPUTS]).plan,
            previous_target: None,
            release: FlankRelease::Arrival,
            first_attack: None,
            committed: [None; 2],
        };
        match formation {
            0 | 1 => {
                let mut choices = vec![base_contact_branch([0; super::INPUTS])];
                append_coordinated_approach(&mut choices, world, observation, allied, formation == 0);
                policy.plan = choices.into_iter().nth(1)?.plan;
            }
            2 => {
                let model = world.battle_ai_ml_tuning(allied);
                let ordinary = decide_tactical_ml(
                    world, world.enemy_ai_tuning(), world.enemy_ai_radii(), observation, allied, model,
                );
                let available = available_shooters(world, observation, &ordinary);
                let (actors, target) = choose_ready_pair(world, observation, allied, &available)?;
                policy.plan.targeting = Targeting::Autonomous;
                policy.committed = actors.map(|actor| Some(ShotCommitment {
                    actor, target, release_after: u64::from(world.battle.actors[actor].fired) + 1,
                }));
            }
            3 => {
                let routes = positions::suppression_routes(world, observation, allied);
                if routes.is_empty() {
                    return None;
                }
                policy.plan.routes = routes;
                policy.plan.targeting = Targeting::CooperativeSalvo { initial: [None; 4] };
                policy.release = FlankRelease::LoadedInLane;
            }
            _ => return None,
        }
        Some(policy)
    }

    fn single(
        branches: &[Branch],
        world: &BlastRange,
        observation: &Observation,
        allied: bool,
        action: usize,
        reactive_start: usize,
    ) -> Option<Self> {
        let role_start = reactive_start + META_REACTIVE_ORDERS;
        let Some(role) = action.checked_sub(role_start) else {
            return Self::from_branches(branches, action, reactive_start);
        };
        let direction = role % 2;
        let mut policy = Self::from_branches(branches, reactive_start + 2 + direction, reactive_start)?;
        let [route] = policy.plan.routes.as_mut_slice() else { return None };
        match role / 2 {
            0 => {
                let point = route.point;
                let replacement = observation.units.iter()
                    .filter(|actor| actor.id != route.actor && can_flank(actor, allied))
                    .filter_map(|actor| flank_route_to(world, observation, actor, point))
                    .filter(|other| other.travel > 40).min_by_key(flank_rank)?;
                *route = replacement;
            }
            1 => {
                let side = if direction == 0 { -1 } else { 1 };
                *route = flank_routes(world, observation, allied, side).into_iter()
                    .filter(|other| other.actor == route.actor && other.point != route.point)
                    .min_by_key(flank_rank)?;
            }
            2 => {
                let proposals = policy.clone().first_orders(world, observation, allied);
                policy.first_attack = Some(targeting::alternate_opening_shot(world, observation, allied, &proposals)?);
            }
            _ => return None,
        }
        Some(policy)
    }

    fn paired(routes: [Route; 2], fire_when_ready: bool) -> Self {
        Self {
            plan: Plan {
                strategy: if fire_when_ready { Strategy::Position } else { Strategy::Focus },
                routes: routes.to_vec(),
                features: [0; super::INPUTS],
                targeting: Targeting::CooperativeSalvo { initial: [None; 4] },
                move_while_reloading: false,
            },
            previous_target: None,
            release: FlankRelease::Arrival,
            first_attack: None,
            committed: [None; 2],
        }
    }

    fn from_branches(branches: &[Branch], action: usize, reactive_start: usize) -> Option<Self> {
        let combined = action >= META_ORDER_ACTIONS.len();
        let (name, release) = if action >= reactive_start {
            *REACTIVE_FLANKS.get(action - reactive_start)?
        } else if combined {
            (META_COMBINED_ROUTES[action - META_ORDER_ACTIONS.len()], FlankRelease::Arrival)
        } else {
            (META_ORDER_ACTIONS[action], FlankRelease::Arrival)
        };
        let salvo = Targeting::CooperativeSalvo { initial: [None; 4] };
        let plan = if name == "joint-salvo-live" {
            Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features: [0; super::INPUTS],
                targeting: salvo,
                move_while_reloading: false,
            }
        } else {
            let mut plan = branches.iter().find(|branch| branch.name == name)?.plan.clone();
            if combined {
                if plan.routes.is_empty() {
                    return None;
                }
                plan.targeting = salvo;
            }
            plan
        };
        Some(Self { plan, previous_target: None, release, first_attack: None, committed: [None; 2] })
    }

    pub(in super::super) fn describe(&self, proposals: &[Decision]) -> [i32; 8] {
        let routes = self.plan.routes.iter().filter(|route| {
            proposals.iter().any(|proposal| proposal.actor == route.actor
                && matches!(proposal.order, AiOrder::Move(_)))
        });
        let mut attacks = BTreeMap::new();
        for proposal in proposals {
            if let AiOrder::Attack(target) = proposal.order {
                *attacks.entry(target).or_insert(0) += 1;
            }
        }
        let mut result = [1, 0, 0, 0, 0, 0, attacks.len() as i32, attacks.values().copied().max().unwrap_or(0)];
        for route in routes {
            result[1] += 1;
            result[2] += route.travel as i32;
            result[3] += route.exposed as i32;
            result[4] += i32::from(route.shot);
        }
        result[5] = attacks.values().sum();
        result
    }

    pub(in super::super) fn continue_orders(
        &mut self,
        world: &BlastRange,
        observation: &Observation,
        allied: bool,
    ) -> Vec<Decision> {
        if self.plan.strategy.assigns_positions() && !self.plan.routes.is_empty() {
            let target = self.plan.targeting.shared_target();
            if target.is_some_and(|id| !observation.units[id].alive || !observation.units[id].armed) {
                self.plan.routes.clear();
            }
            let ready = positions::ready_shooters_with_cover(
                world, observation, allied, target, matches!(self.plan.targeting, Targeting::Screened(_)),
            );
            self.plan.routes.retain(|route| !ready.contains(&route.actor));
        } else if self.release != FlankRelease::Arrival {
            self.plan.routes.retain(|route| {
                let actor = &observation.units[route.actor];
                let ready = self.release == FlankRelease::FiringLane
                    || world.battle_reload_until(route.actor).is_some_and(|until| until <= observation.decision_tick);
                !(actor.alive && actor.armed && ready && observation.units.iter().any(|enemy| {
                    enemy.alive && enemy.armed && enemy.allied != allied
                        && fire_line(world, actor, height(world, actor), enemy)
                }))
            });
        }
        self.plan.routes.retain(|route| {
            dist_euclid(observation.units[route.actor].position, route.point) > 40
        });
        self.first_orders(world, observation, allied)
    }

    pub(in super::super) fn first_orders(
        &mut self,
        world: &BlastRange,
        observation: &Observation,
        allied: bool,
    ) -> Vec<Decision> {
        let mut proposals = proposed_orders(
            world,
            observation,
            allied,
            &self.plan.routes,
            &mut self.previous_target,
            self.plan.targeting,
        );
        if matches!(self.plan.targeting, Targeting::CooperativeSalvo { .. }) {
            targeting::update_salvo_with_moves(world, observation, allied, &mut proposals);
        }
        if self.committed.iter().any(Option::is_some) {
            continue_salvo(world, observation, &mut self.committed, &mut proposals, None);
        }
        if let Some((actor, target)) = self.first_attack.take() {
            let order = AiOrder::Attack(target);
            if let Some(shot) = proposals.iter_mut().find(|proposal| proposal.actor == actor) {
                debug_assert!(matches!(shot.order, AiOrder::Attack(_)));
                shot.order = order;
            } else {
                proposals.push(Decision { actor, order });
            }
        }
        proposals
    }
}

fn branches(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    ticks: u32,
) -> Vec<Branch> {
    let standard = plans(world, observation, allied, ticks, false);
    let mut result: Vec<_> = standard
        .into_iter()
        .map(|plan| Branch {
            name: plan.strategy.name(),
            plan,
            opening_policy: None,
        })
        .collect();
    let context = result[0].plan.features;
    result.push(Branch {
        name: "spread",
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes: Vec::new(),
            features: context,
            targeting: Targeting::Spread,
            move_while_reloading: false,
        },
    });
    let position_plans = plans(world, observation, allied, ticks, true);
    result.extend(
        position_plans
            .into_iter()
            .filter(|plan| plan.strategy.assigns_positions())
            .map(|plan| Branch {
                name: plan.strategy.name(),
                plan,
                opening_policy: None,
            }),
    );
    let ready = positions::ready_shooters(world, observation, allied);
    for (name, profile, targeting) in [
        (
            "pressure",
            PositionProfile {
                standoffs: [65, 50],
                lateral: 84,
                exposure_cost: 48,
            },
            Targeting::Spread,
        ),
        (
            "cover",
            PositionProfile {
                standoffs: [94, 78],
                lateral: 148,
                exposure_cost: 192,
            },
            Targeting::Focus,
        ),
    ] {
        let routes =
            positions::position_routes_with_profile(world, observation, allied, &ready, profile);
        if routes.is_empty() || routes.len() + ready.len() < 2 {
            continue;
        }
        let repeated = result.iter().any(|branch| {
            branch.plan.strategy == Strategy::Position
                && branch.plan.targeting == targeting
                && branch
                    .plan
                    .routes
                    .iter()
                    .map(|r| (r.actor, r.point))
                    .eq(routes.iter().map(|r| (r.actor, r.point)))
        });
        if !repeated {
            result.push(Branch {
                name,
                opening_policy: None,
                plan: Plan {
                    strategy: Strategy::Position,
                    routes,
                    features: context,
                    targeting,
                    move_while_reloading: false,
                },
            });
        }
    }
    result
}

#[derive(Clone, Copy)]
struct ShortOutcome {
    outcome: MatchOutcome,
    shots: [i64; 2],
    in_sight: [i64; 2],
}

fn summarize(world: &BlastRange, allied: bool) -> ShortOutcome {
    let mut shots = [0; 2];
    for (actor, state) in world.battle.actors.iter().enumerate() {
        shots[usize::from(world.allied(actor) != allied)] += i64::from(state.fired);
    }
    let in_sight = world.enemy_ai_observation().map_or([0; 2], |observation| {
        [
            positions::ready_shooters(world, &observation, allied).len() as i64,
            positions::ready_shooters(world, &observation, !allied).len() as i64,
        ]
    });
    ShortOutcome {
        outcome: assess_match(world, allied),
        shots,
        in_sight,
    }
}

fn quantize(value: f64) -> i32 {
    value.round().clamp(-127.0, 127.0) as i32
}

fn opening_inputs(branch: &Branch) -> [i32; INPUTS] {
    let mut values = [0; INPUTS];
    values[0] = 127;
    values[10] = i32::from(branch.plan.features[10]);
    values[11] = i32::from(branch.plan.features[5]);
    values[12] = i32::from(branch.plan.features[6]);
    values[15] = (branch.plan.routes.len().min(4) * 31) as i32;
    if let Some(index) = NAMES.iter().position(|name| *name == branch.name) {
        values[18 + index] = 127;
    }
    values
}

fn features(
    branch: &Branch,
    short: ShortOutcome,
    control: ShortOutcome,
    effects: &Effects,
) -> [i32; INPUTS] {
    let own = short.outcome;
    let base = control.outcome;
    let mut values = opening_inputs(branch);
    let physical = [
        quantize((own.score - base.score) * 127.0 / 400.0),
        quantize(f64::from(own.own_armed - base.own_armed) * 31.0),
        quantize(f64::from(own.opp_armed - base.opp_armed) * 31.0),
        quantize((own.own_dmg_pct - base.own_dmg_pct) * 127.0),
        quantize((own.opp_dmg_pct - base.opp_dmg_pct) * 127.0),
        ((short.shots[0] - control.shots[0]) * 12).clamp(-127, 127) as i32,
        ((short.shots[1] - control.shots[1]) * 12).clamp(-127, 127) as i32,
        ((short.in_sight[0] - control.in_sight[0]) * 31).clamp(-127, 127) as i32,
        ((short.in_sight[1] - control.in_sight[1]) * 31).clamp(-127, 127) as i32,
    ];
    values[1..10].copy_from_slice(&physical);
    values[13] = (effects.moves.min(8) * 15) as i32;
    values[14] = (effects.attacks.min(8) * 15) as i32;
    values[16] = (effects.multi_move_ticks.min(8) * 15) as i32;
    values[17] = (effects.releases.min(4) * 31) as i32;
    values
}

struct OpeningForecast {
    short: ShortOutcome,
    later: Vec<f64>,
    full: Option<MatchOutcome>,
    phase: Option<(u32, &'static str, &'static str)>,
    raw: Option<MatchOutcome>,
}

struct OpeningProbe<'a> {
    horizon: u32,
    alternatives: OpeningAlternatives,
    score_ticks: &'a [u32],
    record_context: bool,
    record_salvo_context: bool,
    record_orders: bool,
    complete_matches: bool,
    settled_results: bool,
    contact: Option<ContactOptions>,
    selected: Option<&'a str>,
    raw_outcomes: bool,
    reuse_adaptive: bool,
}

fn same_opening_commands(a: &Plan, b: &Plan) -> bool {
    a.strategy == b.strategy
        && a.targeting == b.targeting
        && a.move_while_reloading == b.move_while_reloading
        && a.routes
            .iter()
            .map(|route| (route.actor, route.point))
            .eq(b.routes.iter().map(|route| (route.actor, route.point)))
}

fn write_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    allied: bool,
    probe: &OpeningProbe<'_>,
) -> (String, usize) {
    let mut origin = || restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let opening = origin();
    let observation = opening
        .enemy_ai_observation()
        .expect("search opening observation");
    let mut choices = opening_branches(
        &opening,
        &observation,
        allied,
        arena.ticks,
        model,
        probe.alternatives,
    );
    if let Some(selected) = probe.selected {
        choices.retain(|branch| {
            branch.name == "base" || selected.split(',').any(|name| name == branch.name)
        });
    }
    let contact = probe
        .contact
        .map(|contact| scope_contact(contact, &opening, &observation, allied));
    let start = opening.tick;
    let end = start.saturating_add(arena.ticks);
    let cutoff = start.saturating_add(probe.horizon).min(end);
    let initial_context = probe.record_context.then(|| {
        let context = context::Features::new(&opening, &observation, allied, end);
        choices
            .iter()
            .map(|branch| {
                (
                    context.branch(branch),
                    probe.record_salvo_context.then(|| context.salvo_branch(branch)),
                )
            })
            .collect::<Vec<_>>()
    });
    let mut opening = Some(opening);
    let mut control = None;
    let mut forecasted: Vec<(Option<AcceptedOrders>, OpeningForecast)> = Vec::new();
    let mut plans: Vec<(usize, usize, Effects)> = Vec::new();
    let mut reused = 0;
    let side = if allied { "Allied" } else { "Enemy" };
    let mut text = String::new();
    for (branch_index, branch) in choices.iter().enumerate() {
        let reuse_adaptive = probe.reuse_adaptive && branch.opening_policy.is_none();
        let reused_plan = plans.iter().find(|(prior, _, _)| {
            branch.opening_policy.is_none()
                && same_opening_commands(&branch.plan, &choices[*prior].plan)
        });
        let (index, effects) = if let Some((_, index, effects)) = reused_plan {
            reused += 1;
            (*index, effects.clone())
        } else {
            let world = opening.take().unwrap_or_else(&mut origin);
            let (mut world, mut effects) = run_branch_traced(
                world,
                branch,
                allied,
                cutoff,
                false,
                OpeningTrace {
                    orders: contact.is_none() || reuse_adaptive,
                    first_fire: contact.and_then(|options| options.opening_fire()),
                },
            );
            let orders = effects.orders.take();
            let cached = orders.as_ref().and_then(|orders| {
                forecasted
                    .iter()
                    .position(|(seen, _)| seen.as_ref() == Some(orders))
            });
            let index = if let Some(index) = cached {
                reused += 1;
                index
            } else {
                let short = summarize(&world, allied);
                let checkpoint = (contact.is_some()
                    && (probe.raw_outcomes || !probe.score_ticks.is_empty()))
                .then(|| world.snapshot());
                let later = probe
                    .score_ticks
                    .iter()
                    .map(|&offset| {
                        let tick = start.saturating_add(offset).min(end);
                        advance_forecast(&mut world, tick);
                        assess_match(&world, allied).score
                    })
                    .collect();
                let mut raw = None;
                let (full, phase) = if let Some(contact) = contact {
                    let world = if let Some(checkpoint) = checkpoint.as_deref() {
                        let mut rebuild = || run_branch(origin(), branch, allied, cutoff).0;
                        let restored = verified_contact_forks(checkpoint, &mut rebuild)
                            .map(|(mut fork, _)| fork());
                        let adapted = restored.unwrap_or_else(rebuild);
                        if probe.raw_outcomes {
                            raw = Some(finish_contact_world(world, end, allied));
                        }
                        adapted
                    } else {
                        world
                    };
                    let (outcome, replanned) = resolve_opening(
                        (world, effects.clone()),
                        branch,
                        allied,
                        (cutoff, end),
                        Some(contact),
                        &mut origin,
                        model,
                    );
                    (
                        Some(outcome),
                        Some((replanned.tick, replanned.selected, replanned.finish.plan)),
                    )
                } else if probe.complete_matches {
                    (Some(finish_contact_world(world, end, allied)), None)
                } else if probe.settled_results && (world.tick == end || !both_sides_armed(&world))
                {
                    (Some(assess_match(&world, allied)), None)
                } else {
                    (None, None)
                };
                forecasted.push((
                    orders,
                    OpeningForecast {
                        short,
                        later,
                        full,
                        phase,
                        raw,
                    },
                ));
                forecasted.len() - 1
            };
            if (contact.is_none() || reuse_adaptive) && branch.opening_policy.is_none() {
                plans.push((branch_index, index, effects.clone()));
            }
            (index, effects)
        };
        let OpeningForecast {
            short,
            later,
            full,
            phase,
            raw,
        } = &forecasted[index].1;
        let short = *short;
        let baseline = *control.get_or_insert(short);
        let features = features(branch, short, baseline, &effects);
        let delta = short.outcome.score - baseline.outcome.score;
        write!(
            text,
            "{}\t{side}\t{}\t{:?}\t{:.6}\t{:.6}",
            arena.name, branch.name, features, short.outcome.score, delta,
        )
        .unwrap();
        if let Some(full) = full {
            write!(text, "\t{}\t{:.6}", full.win, full.score).unwrap();
        } else if probe.settled_results {
            text.push_str("\t\t");
        }
        write!(
            text,
            "\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            short.shots[0],
            short.shots[1],
            effects.ticks,
            effects.attacks,
            effects.moves,
            effects.multi_move_ticks,
            effects.releases,
        )
        .unwrap();
        for score in later {
            write!(text, "\t{score:.6}").unwrap();
        }
        if let Some(context) = &initial_context {
            let (initial, salvo) = &context[branch_index];
            write!(text, "\t{initial:?}").unwrap();
            if let Some(salvo) = salvo {
                write!(text, "\t{salvo:?}").unwrap();
            }
        }
        if let Some((tick, plan, finish)) = phase {
            write!(text, "\t{tick}\t{plan}\t{finish}").unwrap();
        }
        if let Some(raw) = raw {
            write!(text, "\t{}\t{:.6}", raw.win, raw.score).unwrap();
        }
        if probe.record_orders {
            write!(
                text,
                "\t{:?}",
                forecasted[index]
                    .0
                    .as_ref()
                    .expect("recorded opening orders")
            )
            .unwrap();
        }
        text.push('\n');
    }
    (text, reused)
}

pub(in super::super) fn probe_search(args: &[String]) {
    let output = args.get(3).expect("plan search trials TSV");
    let (arenas, model, horizon) = if args.get(4).is_some_and(|arg| arg == "--lab") {
        let arenas = laboratory_arenas(Some(args.get(5).expect("laboratory scenario ID")));
        assert_eq!(arenas.len(), 1, "unknown AI comparison scenario");
        let model = Arc::new(
            Tuning::from_ron(&fs::read_to_string(&args[2]).expect("read model"))
                .expect("parse model"),
        );
        let horizon = args
            .get(6)
            .expect("forecast ticks")
            .parse()
            .expect("unsigned horizon");
        (arenas, model, horizon)
    } else {
        arenas_and_model(args, 0, Split::Train)
    };
    let alternatives = OpeningAlternatives::parse(&args[7..]);
    let teacher_only = args[7..].iter().any(|arg| arg == "--opening-teacher-only");
    let mut score_ticks = args[7..]
        .windows(2)
        .find(|pair| pair[0] == "--score-at")
        .map_or_else(Vec::new, |pair| {
            pair[1]
                .split(',')
                .map(|tick| tick.parse::<u32>().expect("unsigned score tick"))
                .collect()
        });
    if teacher_only && score_ticks.is_empty() {
        score_ticks.push(horizon.saturating_add(120));
    }
    score_ticks.sort_unstable();
    score_ticks.dedup();
    assert!(
        score_ticks.iter().all(|&tick| tick > horizon),
        "score ticks must follow the forecast horizon"
    );
    assert!(
        model.is_active() && horizon > 0,
        "plan search requires an active base model and positive horizon"
    );
    let flags = &args[7..];
    let record_salvo_context = flags.iter().any(|arg| arg == "--opening-context-salvos");
    let record_context =
        teacher_only || record_salvo_context || flags.iter().any(|arg| arg == "--opening-context");
    let contact = flags
        .iter()
        .any(|arg| arg == "--opening-adaptive-results")
        .then(|| {
            assert!(!teacher_only, "adaptive outcomes require complete matches");
            parse_contact_options(flags).expect("--opening-adaptive-results requires --replan")
        });
    let record_orders = flags.iter().any(|arg| arg == "--opening-orders");
    let reuse_adaptive = flags.iter().any(|arg| arg == "--opening-reuse-adaptive");
    assert!(
        !record_orders || contact.is_none(),
        "--opening-orders requires raw opening trials"
    );
    assert!(
        !reuse_adaptive || contact.is_some_and(|options| options.approach_weights.is_none()),
        "--opening-reuse-adaptive requires adaptive results without learned continuation scoring"
    );
    let probe = OpeningProbe {
        horizon,
        alternatives,
        score_ticks: &score_ticks,
        record_context,
        record_salvo_context,
        record_orders,
        complete_matches: !teacher_only,
        settled_results: args[7..]
            .iter()
            .any(|arg| arg == "--opening-settled-results"),
        contact,
        raw_outcomes: contact.is_some() && flags.iter().any(|arg| arg == "--opening-raw-outcomes"),
        reuse_adaptive,
        selected: flags
            .windows(2)
            .find(|pair| pair[0] == "--only-opening")
            .map(|pair| pair[1].as_str()),
    };
    let opponent = opponent_model(&args[7..]);
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let rows: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| write_trials(arena, &model, &opponent, *allied, &probe))
        .collect();
    let mut text = String::from("arena\tside\tplan\tfeatures\tshort_score\tshort_delta");
    if probe.complete_matches || probe.settled_results {
        text.push_str("\twin\tscore");
    }
    text.push_str(
        "\town_shots\topp_shots\tedited_ticks\tattacks\tmoves\tmulti_move_ticks\treleases",
    );
    for tick in &score_ticks {
        write!(text, "\tscore_{tick}").unwrap();
    }
    if record_context {
        text.push_str("\tinitial_features");
    }
    if record_salvo_context {
        text.push_str("\tsalvo_context_features");
    }
    if contact.is_some() {
        text.push_str("\tphase_tick\tphase_plan\tfinish_plan");
    }
    if probe.raw_outcomes {
        text.push_str("\traw_win\traw_score");
    }
    if record_orders {
        text.push_str("\topening_orders");
    }
    text.push('\n');
    let mut reused = 0;
    for (row, reused_here) in rows {
        reused += reused_here;
        text.push_str(&row);
    }
    let count = text.lines().count() - 1;
    fs::write(output, text).expect("write plan search trials");
    if args[7..].iter().any(|arg| arg == "--opening-reuse-report") {
        println!("OPENING_FORECAST_REUSES {reused}");
    }
    println!("SEARCH_TRIALS {count} {}", jobs.len());
}

enum Ranking {
    Short,
    Model(Vec<i32>),
    Opening(Vec<i32>),
}

#[derive(Clone, Copy)]
struct SearchOptions {
    contact: Option<ContactOptions>,
    settle_blocked_ticks: u32,
    settle_fired_ticks: u32,
    settle_on_abstention: bool,
    rules_opening: bool,
    cover_confirm_ticks: u32,
    opening_scout: Option<context::OpeningScout>,
    opening_prefilter: Option<(context::OpeningScout, u32)>,
    opening_prefilter_widen: usize,
    group_opening_durations: bool,
    compare_settled_contact: bool,
    opening_retry: bool,
    opening_retry_ranked: bool,
    opening_pruned_retry: bool,
    opening_pruned_retry_early: bool,
    recover_routes: bool,
    terminal_retry: Option<TerminalRetryOptions>,
    terrain_fallback: Option<TerminalRetryOptions>,
    assignment_retry: Option<TerminalRetryOptions>,
    fire_recovery: Option<FireRecoveryOptions>,
    alternatives: OpeningAlternatives,
}

#[derive(Clone, Copy)]
struct FireRecoveryOptions {
    priority: context::PlanWeights,
    limit: usize,
    record_trials: bool,
    incoming_only: bool,
    response_only: bool,
}

#[derive(Default)]
struct FireRecovery {
    tick: u32,
    checked: usize,
    used: bool,
    samples: Vec<context::FinishSample>,
}

#[derive(Clone, Copy)]
struct ContactOptions {
    duration: u32,
    on_fire: bool,
    close_only: bool,
    approach_lead: Option<u32>,
    approach_own_fire: bool,
    approach_focus: bool,
    approach_covered: bool,
    approach_response: Option<context::OpeningScout>,
    response_model_threat: bool,
    approach_weights: Option<[i32; APPROACH_INPUTS]>,
    approach_shortlist: Option<ApproachShortlist>,
    approach_min_physical_gain: Option<i32>,
    priority: Option<ContactPriority>,
    finish_replan: Option<u32>,
    finalist: bool,
    finalist_late: bool,
    finish_continuation: bool,
    finish_retreat: bool,
    finish_targets: bool,
    finish_first_win: Option<context::PlanWeights>,
    record_finish: bool,
    keep_late: bool,
    compare_opening: Option<u32>,
    joint: bool,
    cover_pair: bool,
    aim_commit: bool,
    joint_targets: bool,
}

#[derive(Clone, Copy)]
enum ContactPriority {
    Fixed(context::Priority),
    Contextual {
        scout: context::OpeningScout,
        expand_below: i32,
    },
}

impl ContactOptions {
    fn opening_fire(&self) -> Option<OpeningFire> {
        self.approach_lead.map(|_| {
            if self.approach_own_fire {
                OpeningFire::OwnSide
            } else {
                OpeningFire::EitherSide
            }
        })
    }
}

#[derive(Clone, Copy)]
struct ApproachShortlist {
    weights: [i32; APPROACH_INPUTS],
    limit: usize,
    expand_below: Option<i32>,
}

fn scope_contact(
    mut options: ContactOptions,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) -> ContactOptions {
    if !options.close_only && options.approach_lead.is_none() {
        return options;
    }
    let short = short_opening(observation, allied);
    if short {
        options.approach_lead = None;
    }
    if options.close_only {
        let close = short && !blocked_fire(world, observation, allied);
        options.on_fire &= close;
        options.joint &= close || options.approach_lead.is_some();
    }
    options
}

impl Ranking {
    fn score(&self, delta: f64, inputs: &[i32; INPUTS]) -> Option<f64> {
        match self {
            Self::Short => (delta >= SHORT_MARGIN).then_some(delta),
            Self::Model(weights) | Self::Opening(weights) => {
                let score: i64 = inputs
                    .iter()
                    .zip(weights)
                    .map(|(&input, &weight)| i64::from(input) * i64::from(weight))
                    .sum();
                (score >= MODEL_MARGIN).then_some(score as f64)
            }
        }
    }
}

fn search_match(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    horizon: u32,
    ranking: &Ranking,
    options: SearchOptions,
) -> (MatchOutcome, &'static str, Replan) {
    let opening = restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
    let observation = opening
        .enemy_ai_observation()
        .expect("search opening observation");
    let contact = options
        .contact
        .map(|contact| scope_contact(contact, &opening, &observation, allied));
    let mut choices = opening_branches(
        &opening,
        &observation,
        allied,
        arena.ticks,
        model,
        options.alternatives,
    );
    let mut recovery_routes = Vec::new();
    if options.recover_routes {
        (choices, recovery_routes) = choices.into_iter().partition(|branch| {
            !matches!(branch.plan.targeting, Targeting::Screened(_))
                && branch.name != "suppression-withdrawal"
        });
    }
    let base_features = choices[0].plan.features;
    if options.rules_opening {
        choices.push(Branch {
            name: "rules-opening",
            opening_policy: Some((Arc::new(Tuning::disabled_zero()), Arc::clone(model))),
            plan: Plan {
                strategy: Strategy::Base,
                routes: Vec::new(),
                features: choices[0].plan.features,
                targeting: Targeting::Focus,
                move_while_reloading: false,
            },
        });
    }
    let (mut choices, cover) = if options.cover_confirm_ticks > 0 {
        choices
            .into_iter()
            .partition(|branch| !matches!(branch.plan.targeting, Targeting::CommittedPair { .. }))
    } else {
        (choices, Vec::new())
    };
    let end = opening.tick.saturating_add(arena.ticks);
    let cutoff = opening.tick.saturating_add(horizon).min(end);
    let retry_priorities = options
        .opening_prefilter
        .filter(|_| options.opening_retry_ranked)
        .map(|(model, _)| {
            let context = context::Features::new(&opening, &observation, allied, end);
            let baseline = model.features(&context, &choices[0]);
            choices
                .iter()
                .map(|branch| {
                    (
                        branch.name,
                        model.initial_score(branch.name, &model.features(&context, branch), &baseline),
                    )
                })
                .collect::<BTreeMap<_, _>>()
        });
    let mut pruned = options
        .opening_prefilter
        .filter(|(model, _)| options.group_opening_durations || choices.len() > model.limit + 1)
        .map_or_else(Vec::new, |(model, margin)| {
            let context = context::Features::new(&opening, &observation, allied, end);
            model.retain_initial(
                &mut choices,
                &context,
                margin,
                options.group_opening_durations,
            )
        });
    let score_tick =
        if options.settle_blocked_ticks > 0 && blocked_fire(&opening, &observation, allied) {
            cutoff.saturating_add(options.settle_blocked_ticks).min(end)
        } else {
            cutoff
        };
    let mut origin = || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
    let trace = OpeningTrace {
        first_fire: contact.and_then(|options| options.opening_fire()),
        ..OpeningTrace::default()
    };
    let conditional = (options.settle_on_abstention && score_tick > cutoff)
        || (score_tick == cutoff && options.settle_fired_ticks > 0);
    let (mut world, mut first, mut effects, mut score_tick, mut forecast_stats) = if conditional {
        search_with_fallback(
            opening,
            choices,
            allied,
            OpeningFallback {
                observation: &observation,
                cutoff,
                blocked_tick: score_tick,
                fired_tick: cutoff.saturating_add(options.settle_fired_ticks).min(end),
                end,
                scout: options.opening_scout.as_ref(),
                retry: options.opening_retry,
                retry_priorities: retry_priorities.as_ref(),
                first_fire: trace.first_fire,
            },
            &mut origin,
        )
    } else {
        let (world, first, effects) = search_phase(
            opening,
            choices,
            allied,
            (cutoff, score_tick),
            ranking,
            trace,
            &mut origin,
        );
        (
            world,
            first,
            effects,
            score_tick,
            OpeningForecastStats::default(),
        )
    };
    if first.name == "base" && options.opening_prefilter_widen > 0 {
        let additional = options.opening_prefilter_widen.min(pruned.len());
        forecast_stats.initial_widened = additional;
        if additional > 0 {
            (world, first, effects) = search_against_opening(
                (world, first, effects),
                pruned.drain(..additional),
                allied,
                (cutoff, score_tick),
                ranking,
                trace,
                &mut origin,
            );
        }
    }
    if !cover.is_empty() {
        let control = first.name;
        let confirm_tick = cutoff
            .saturating_add(options.cover_confirm_ticks)
            .min(end)
            .max(score_tick);
        let choices = std::iter::once(first).chain(cover).collect();
        let (confirmed, candidate, measured) = search_phase(
            origin(),
            choices,
            allied,
            (cutoff, confirm_tick),
            &Ranking::Short,
            trace,
            &mut origin,
        );
        first = candidate;
        if first.name != control {
            world = confirmed;
            effects = measured;
            score_tick = confirm_tick;
        }
    }
    let (mut outcome, mut replanned) = resolve_opening(
        (world, effects),
        &first,
        allied,
        (cutoff, end),
        contact,
        &mut origin,
        model,
    );
    if options.compare_settled_contact
        && forecast_stats.fired_only
        && first.name != "base"
        && outcome.win <= 0
    {
        let control = base_contact_branch(base_features);
        let prefix = run_branch_traced(origin(), &control, allied, cutoff, false, trace);
        let (control_outcome, control_replan) = resolve_opening(
            prefix,
            &control,
            allied,
            (cutoff, end),
            contact,
            &mut origin,
            model,
        );
        forecast_stats.contact_checked = true;
        if control_outcome.win > outcome.win {
            outcome = control_outcome;
            replanned = control_replan;
            first = control;
            score_tick = cutoff;
            forecast_stats.contact_used = true;
        }
    }
    forecast_stats.initial_pruned = pruned.len();
    let retries = std::mem::take(&mut forecast_stats.retries);
    if outcome.win <= 0
        && (!retries.is_empty() || options.opening_pruned_retry && !pruned.is_empty())
    {
        let retry_tick = if options.opening_pruned_retry_early {
            cutoff
        } else if forecast_stats.retry_tick > 0 {
            forecast_stats.retry_tick
        } else {
            cutoff
                .saturating_add(options.settle_fired_ticks)
                .min(end)
                .max(score_tick)
        };
        let observed = retries
            .into_iter()
            .filter(|retry| {
                retry.branch.name != first.name
                    && !(forecast_stats.contact_checked && retry.branch.name == "base")
            })
            .take(2)
            .map(|retry| (retry.branch, retry.preview, Some(retry.rank)));
        let discarded = pruned
            .into_iter()
            .take(if options.opening_pruned_retry { 2 } else { 0 })
            .map(|branch| (branch, None, None));
        let baseline_resolved = (first.name == "base" && first.opening_policy.is_none())
            || forecast_stats.contact_checked;
        let mut retried_orders = Vec::new();
        let mut candidates: Vec<_> = observed.chain(discarded).collect();
        if let Some(scores) = &retry_priorities {
            candidates.sort_by_key(|(branch, _, _)| Reverse(scores[branch.name]));
        }
        let mut trials = candidates
            .into_iter()
            .filter_map(|(branch, retained, early_rank)| {
                let was_pruned = early_rank.is_none();
                forecast_stats.pruned_reconsidered += u8::from(was_pruned);
                let (mut preview, mut effects) = if let Some(preview) = retained {
                    forecast_stats.retry_reused += 1;
                    preview
                } else {
                    run_branch_traced(
                        origin(),
                        &branch,
                        allied,
                        cutoff,
                        false,
                        OpeningTrace {
                            orders: options.opening_pruned_retry,
                            ..trace
                        },
                    )
                };
                if options.opening_pruned_retry && branch.opening_policy.is_none() {
                    let orders = effects
                        .orders
                        .take()
                        .or_else(|| (effects.ticks == 0).then(Vec::new));
                    if let Some(orders) = orders {
                        if (baseline_resolved && orders.is_empty())
                            || retried_orders.contains(&orders)
                        {
                            forecast_stats.pruned_equivalent += 1;
                            return None;
                        }
                        retried_orders.push(orders);
                    }
                }
                advance_forecast(&mut preview, retry_tick);
                let rank = retry_priorities
                    .as_ref()
                    .and_then(|scores| scores.get(branch.name))
                    .map(|&priority| priority as f64)
                    .or_else(|| early_rank.filter(|_| options.opening_pruned_retry_early))
                    .unwrap_or_else(|| assess_match(&preview, allied).score);
                Some((rank, branch, preview, effects, was_pruned))
            });
        let next = if retry_priorities.is_some() {
            trials.next()
        } else {
            trials.reduce(|a, b| if a.0 >= b.0 { a } else { b })
        };
        if let Some((_, branch, preview, effects, was_pruned)) = next {
            forecast_stats.retry_checked = !was_pruned;
            forecast_stats.retry_plan = branch.name;
            let (trial, trial_replan) = resolve_opening(
                (preview, effects),
                &branch,
                allied,
                (cutoff, end),
                contact,
                &mut origin,
                model,
            );
            if trial.win > outcome.win {
                outcome = trial;
                replanned = trial_replan;
                first = branch;
                score_tick = retry_tick;
                forecast_stats.retry_used = !was_pruned;
                forecast_stats.pruned_used = was_pruned;
            }
        }
    }
    if outcome.win <= 0 {
        if let Some((contact, recovery)) = contact
            .zip(options.fire_recovery)
            .filter(|(_, recovery)| recovery.incoming_only || replanned.before_fire)
        {
            let (trial_stats, recovered) = recover_after_fire(
                &first,
                allied,
                (cutoff, end),
                outcome,
                (contact, recovery),
                &mut origin,
                model,
            );
            forecast_stats.fire_recovery = trial_stats;
            if let Some((trial, replan)) = recovered {
                outcome = trial;
                score_tick = end;
                replanned = replan;
            }
        }
    }
    if outcome.win <= 0 && !recovery_routes.is_empty() {
        forecast_stats.route_forecasts = recovery_routes.len();
        let (_, candidate, preview) = recovery_routes
            .into_iter()
            .map(|branch| {
                let preview = run_branch_traced(origin(), &branch, allied, cutoff, false, trace);
                (assess_match(&preview.0, allied).score, branch, preview)
            })
            .reduce(|a, b| if a.0 >= b.0 { a } else { b })
            .unwrap();
        let (trial, trial_replan) = resolve_opening(
            preview,
            &candidate,
            allied,
            (cutoff, end),
            contact,
            &mut origin,
            model,
        );
        if trial.win > outcome.win {
            outcome = trial;
            replanned = trial_replan;
            first = candidate;
            score_tick = cutoff;
            forecast_stats.route_used = true;
        }
    }
    for (recovery, terrain_fallback) in [
        (options.terminal_retry, false),
        (options.terrain_fallback, true),
        (options.assignment_retry, false),
    ] {
        if outcome.win > 0 {
            break;
        }
        let Some(recovery) = recovery else { continue };
        if terrain_fallback && forecast_stats.terminal_retry.available {
            continue;
        }
        let (decision, trial) = try_terminal_openings(
            &mut origin,
            allied,
            (cutoff, end),
            model,
            options.alternatives,
            (contact, recovery),
            outcome,
        );
        forecast_stats.terminal_retry.merge(decision);
        if let Some((branch, result, trial_replan)) = trial {
            outcome = result;
            first = branch;
            score_tick = end;
            replanned = trial_replan;
        }
    }
    replanned.score_tick = score_tick;
    replanned.opening_forecast = forecast_stats;
    (outcome, first.name, replanned)
}

#[derive(Default)]
struct TerminalRetry {
    available: bool,
    checked: usize,
    equivalent: usize,
    used: bool,
    delayed_plans: Vec<&'static str>,
    checked_plans: Vec<&'static str>,
}

impl TerminalRetry {
    fn merge(&mut self, other: Self) {
        self.available |= other.available;
        self.checked += other.checked;
        self.equivalent += other.equivalent;
        self.used |= other.used;
        self.delayed_plans.extend(other.delayed_plans);
        self.checked_plans.extend(other.checked_plans);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalScope {
    General,
    Response,
    Assignment,
    Terrain,
}

#[derive(Clone, Copy)]
struct TerminalRetryOptions {
    scout: context::OpeningScout,
    checks: usize,
    settle: u32,
    scope: TerminalScope,
    adaptive: bool,
    stop_on_gain: bool,
    listed_only: bool,
}

fn try_terminal_openings(
    origin: &mut impl FnMut() -> BlastRange,
    allied: bool,
    (cutoff, end): (u32, u32),
    model: &Tuning,
    active: OpeningAlternatives,
    (contact, recovery): (Option<ContactOptions>, TerminalRetryOptions),
    control: MatchOutcome,
) -> (TerminalRetry, Option<(Branch, MatchOutcome, Replan)>) {
    let TerminalRetryOptions {
        scout,
        checks,
        settle,
        scope,
        adaptive,
        stop_on_gain,
        listed_only,
    } = recovery;
    let contact = contact.filter(|_| adaptive);
    let restored = origin();
    let observation = restored
        .enemy_ai_observation()
        .expect("recovery observation");
    let alternatives = OpeningAlternatives {
        brief_orders: true,
        projectile_evasion: true,
        disengage: true,
        covered_lanes: true,
        suppression_routes: true,
        aim_spread: true,
        ..active
    };
    let mut choices = if scope == TerminalScope::Assignment {
        let mut choices = branches(&restored, &observation, allied, end - restored.tick);
        let ordinary = choices.len();
        targeting::append_assignment_sweep(&mut choices, &restored, &observation, allied, model);
        choices.drain(1..ordinary);
        choices
    } else if matches!(scope, TerminalScope::Response | TerminalScope::Terrain) {
        let mut features = [0; super::INPUTS];
        features[..META_INPUTS].copy_from_slice(&meta_features(
            &restored,
            &observation,
            allied,
            end,
        ));
        let mut choices = vec![base_contact_branch(features)];
        if scope == TerminalScope::Response {
            targeting::append_opening_response(
                &mut choices,
                &restored,
                &observation,
                allied,
                model,
                targeting::ResponseOptions {
                    alternate: active.response_alternate,
                    model_threat: active.response_model_threat,
                    early_escape: active.response_early_escape,
                },
            );
        } else {
            append_disengage(&mut choices, &restored, &observation, allied);
            append_coordinated_approach(&mut choices, &restored, &observation, allied, true);
            append_suppression_withdrawal(&mut choices, &restored, &observation, allied);
        }
        choices
    } else {
        opening_branches(
            &restored,
            &observation,
            allied,
            end - restored.tick,
            model,
            alternatives,
        )
    };
    if scope != TerminalScope::General && choices.len() == 1 {
        return (TerminalRetry::default(), None);
    }
    let context = context::Features::new(&restored, &observation, allied, end);
    let baseline = scout.features(&context, &choices[0]);
    if listed_only {
        choices.retain(|branch| scout.has_explicit_plan(branch.name));
        if choices.is_empty() {
            return (TerminalRetry::default(), None);
        }
    } else if scope != TerminalScope::General {
        choices.remove(0);
    }
    choices.sort_by_cached_key(|branch| {
        Reverse(scout.initial_score(branch.name, &scout.features(&context, branch), &baseline))
    });
    let shortlist = 2 * scout.limit;
    let extras = (settle > 0 && matches!(scope, TerminalScope::General | TerminalScope::Terrain))
        .then(|| {
            let is_disengagement =
                |branch: &Branch| matches!(branch.name, "disengage-one" | "disengage-pair");
            let is_withdrawal = |branch: &Branch| branch.name == "suppression-withdrawal";
            let is_screened =
                |branch: &Branch| matches!(branch.plan.targeting, Targeting::Screened(_));
            [
                is_disengagement as fn(&Branch) -> bool,
                is_withdrawal,
                is_screened,
            ]
            .into_iter()
            .filter_map(|eligible| choices.iter().position(eligible))
            .filter(|&index| index >= shortlist)
            .map(|index| choices[index].clone())
            .collect::<Vec<_>>()
        });
    choices.truncate(shortlist);
    if let Some(extras) = extras {
        choices.extend(extras);
    }

    let mut initial = Some(restored);
    let mut histories = Vec::new();
    let mut delayed = Vec::new();
    let mut stats = TerminalRetry {
        available: true,
        ..TerminalRetry::default()
    };
    let mut best = control;
    let mut replacement = None;
    let mut settled_win = false;
    let mut finish = |branch: Branch,
                      preview: (BlastRange, Effects),
                      opening_end,
                      settled: bool,
                      origin: &mut _| {
        stats.checked += 1;
        stats.checked_plans.push(branch.name);
        let (trial, replanned) = if let Some(contact) = contact.filter(|_| !settled) {
            resolve_opening(
                preview,
                &branch,
                allied,
                (cutoff, end),
                Some(contact),
                origin,
                model,
            )
        } else {
            (
                finish_contact_world(preview.0, end, allied),
                Replan {
                    opening_end,
                    ..Replan::default()
                },
            )
        };
        if trial.win > control.win && (trial.win, trial.score) > (best.win, best.score) {
            best = trial;
            replacement = Some((branch, trial, replanned));
        }
        stats.checked == checks || best.win > 0 || stop_on_gain && best.win > control.win
    };
    for branch in choices {
        let world = initial.take().unwrap_or_else(&mut *origin);
        let (mut world, mut effects) = run_branch_traced(
            world,
            &branch,
            allied,
            cutoff,
            false,
            OpeningTrace {
                orders: true,
                first_fire: contact.and_then(|options| options.opening_fire()),
            },
        );
        let history = effects
            .orders
            .take()
            .expect("terminal retry opening orders");
        if histories.contains(&history) {
            stats.equivalent += 1;
            continue;
        }
        histories.push(history);
        let opening_end = world.tick;
        if settle > 0 {
            advance_forecast(&mut world, cutoff.saturating_add(settle).min(end));
            let outcome = assess_match(&world, allied);
            if outcome.win > 0 && (world.tick == end || !both_sides_armed(&world)) {
                stats.delayed_plans.push(branch.name);
                finish(branch, (world, effects), opening_end, true, origin);
                settled_win = true;
                break;
            }
            delayed.push((outcome.score, branch, (world, effects), opening_end));
        } else if finish(branch, (world, effects), opening_end, false, origin) {
            break;
        }
    }
    delayed.sort_by(|a, b| b.0.total_cmp(&a.0));
    stats
        .delayed_plans
        .extend(delayed.iter().map(|(_, branch, _, _)| branch.name));
    if !settled_win {
        for (_, branch, preview, opening_end) in delayed {
            if finish(branch, preview, opening_end, false, origin) {
                break;
            }
        }
    }
    stats.used = replacement.is_some();
    (stats, replacement)
}

fn recover_after_fire(
    first: &Branch,
    allied: bool,
    (cutoff, end): (u32, u32),
    control: MatchOutcome,
    (contact, options): (ContactOptions, FireRecoveryOptions),
    origin: &mut impl FnMut() -> BlastRange,
    model: &Tuning,
) -> (FireRecovery, Option<(MatchOutcome, Replan)>) {
    let mut evasive = None;
    let mut threatened = |world: &BlastRange| {
        if world.battle.rounds.is_empty() {
            return false;
        }
        evasive = world.enemy_ai_observation().and_then(|observation| {
            evasive_fire_response(world, &observation, allied, [0; super::INPUTS])
        });
        evasive.is_some()
    };
    let stop = if options.incoming_only {
        OpeningStop::Condition(&mut threatened)
    } else {
        OpeningStop::FirstFire
    };
    let (start, _) = run_branch_with_stop(
        origin(),
        first,
        allied,
        cutoff,
        stop,
        OpeningTrace::default(),
    );
    let tick = start.tick;
    if tick >= cutoff
        || !shots_fired(&start)
        || !both_sides_armed(&start)
        || options.incoming_only && evasive.is_none()
    {
        return (FireRecovery::default(), None);
    }
    let Some(observation) = start.enemy_ai_observation() else {
        return (FireRecovery::default(), None);
    };
    let responses = if options.response_only {
        let mut choices = vec![base_contact_branch([0; super::INPUTS])];
        targeting::append_opening_response(
            &mut choices,
            &start,
            &observation,
            allied,
            model,
            targeting::ResponseOptions::default(),
        );
        if choices.len() == 1 {
            return (FireRecovery::default(), None);
        }
        Some(choices)
    } else {
        None
    };
    let features = meta_features(&start, &observation, allied, end);
    let checkpoint = start.snapshot();
    let Some((mut forks, rebuilt)) = verified_contact_forks(&checkpoint, || {
        replay_prefix(origin(), first, allied, tick, tick)
    }) else {
        return (FireRecovery::default(), None);
    };
    let mut baseline = forks();
    advance_forecast(&mut baseline, end);
    let anchor = assess_match(&baseline, allied);
    let mut report = FireRecovery {
        tick,
        checked: 1,
        ..FireRecovery::default()
    };
    let mut best = control;
    let mut selected = "";
    if anchor.win > control.win {
        best = anchor;
        selected = "base";
    }
    if best.win <= 0 {
        let mut choices = responses.unwrap_or_else(|| {
            let mut choices = finish_choices(&start, &observation, allied, model, end, contact);
            let response = evasive.or_else(|| {
                evasive_fire_response(&start, &observation, allied, choices[0].plan.features)
            });
            if let Some(mut response) = response {
                response.plan.features = choices[0].plan.features;
                choices.insert(1, response);
            }
            choices
        });
        options.priority.order(&mut choices[1..]);
        let sample = options
            .record_trials
            .then(|| context::finish_sampler(&start, &observation, allied, end, &choices));
        if let Some(sample) = &sample {
            report.samples.push(sample("base", anchor, false));
        }
        let phase_cutoff = tick.saturating_add(contact.duration).min(end);
        visit_finish_trials(
            start,
            &choices,
            allied,
            phase_cutoff,
            end,
            anchor,
            &mut forks,
            |branch, trial, world| {
                report.checked += usize::from(world.is_some());
                if let Some(sample) = &sample {
                    report
                        .samples
                        .push(sample(branch.name, trial, world.is_none()));
                }
                if trial.win > control.win && (trial.win, trial.score) > (best.win, best.score) {
                    best = trial;
                    selected = branch.name;
                }
                report.checked > options.limit || best.win > 0
            },
        );
    }
    let recovered = (best.win > control.win).then(|| {
        (
            best,
            Replan {
                contact: true,
                changed: true,
                rebuilt,
                tick,
                selected,
                features,
                opening_end: tick,
                opening_decision: if selected == "base" {
                    "stop"
                } else {
                    "replace"
                },
                decision_score_tick: end,
                ..Replan::default()
            },
        )
    });
    report.used = recovered.is_some();
    (report, recovered)
}

fn evasive_fire_response(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    features: [i8; super::INPUTS],
) -> Option<Branch> {
    let ready = positions::ready_shooters(world, observation, allied);
    let sole_shooter = match ready.as_slice() {
        [] => return None,
        [id] => Some(*id),
        _ => None,
    };
    let mut excluded = vec![false; observation.units.len()];
    if let Some(id) = sole_shooter {
        excluded[id] = true;
    }
    let order = evasion::proposals(world, observation, allied, false, &excluded)?;
    let AiOrder::Move(point) = order.order else {
        return None;
    };
    let actor = &observation.units[order.actor];
    let destination = UnitObservation {
        position: point,
        ..*actor
    };
    let floor = ground_top_near(&world.world, point[0], point[1], height(world, actor));
    let exposed = observation
        .units
        .iter()
        .filter(|foe| {
            foe.allied != allied
                && foe.alive
                && foe.armed
                && approaching_fire_line(world, foe, &destination, floor, false)
        })
        .count();
    Some(Branch {
        name: "evade-and-aim",
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Brief,
            routes: vec![Route {
                actor: order.actor,
                point,
                exposed,
                travel: dist_euclid(actor.position, point),
                shot: false,
            }],
            features,
            targeting: Targeting::AimSpread,
            move_while_reloading: false,
        },
    })
}

fn resolve_opening(
    (mut world, effects): (BlastRange, Effects),
    first: &Branch,
    allied: bool,
    (cutoff, end): (u32, u32),
    contact: Option<ContactOptions>,
    origin: &mut impl FnMut() -> BlastRange,
    model: &Tuning,
) -> (MatchOutcome, Replan) {
    let mut replanned = Replan::default();
    let mut opening_end = world.tick.min(cutoff);
    if let Some(contact) = contact {
        let opening;
        (world, opening) = prepare_replan((world, effects), first, allied, cutoff, contact, origin);
        opening_end = opening.executed;
        (world, replanned) = replan(world, first, allied, opening, end, contact, origin, model);
        if !replanned.finalist_used
            && (contact.keep_late || replanned.opening_decision == "continue")
            && opening_end < cutoff
            && replanned.contact
            && !replanned.changed
        {
            let early_attempt = replanned.tick;
            let decision = replanned.opening_decision;
            let decision_score_tick = replanned.decision_score_tick;
            let stop_gain = replanned.stop_gain;
            let before_fire = replanned.before_fire;
            let forecast_reuses = replanned.forecast_reuses;
            let forecast_ticks_saved = replanned.forecast_ticks_saved;
            let forecast_pruned = replanned.forecast_pruned;
            let forecast_expanded = replanned.forecast_expanded;
            (world, replanned, opening_end) =
                resume_late(world, first, allied, cutoff, end, contact, origin, model);
            replanned.deferred_from = early_attempt;
            replanned.opening_decision = decision;
            replanned.decision_score_tick = decision_score_tick;
            replanned.stop_gain = stop_gain;
            replanned.before_fire = before_fire;
            replanned.forecast_reuses = forecast_reuses;
            replanned.forecast_ticks_saved = forecast_ticks_saved;
            replanned.forecast_pruned = forecast_pruned;
            replanned.forecast_expanded = forecast_expanded;
        }
    }
    replanned.opening_end = opening_end;
    (finish_contact_world(world, end, allied), replanned)
}

fn blocked_fire(world: &BlastRange, observation: &Observation, allied: bool) -> bool {
    let mut ground_shooters = 0;
    let mut blocked = 0;
    for actor in observation.units.iter().filter(|actor| {
        actor.allied == allied
            && actor.armed
            && actor.alive
            && actor.can_reposition
            && !actor.kind.artillery()
    }) {
        ground_shooters += 1;
        let reachable = observation.units.iter().filter(|target| {
            target.allied != allied && target.armed && target.alive && actor.in_weapon_reach(target)
        });
        let mut in_range = false;
        let mut clear = false;
        for target in reachable {
            in_range = true;
            if fire_line(world, actor, height(world, actor), target) {
                clear = true;
                break;
            }
        }
        blocked += usize::from(in_range && !clear);
    }
    blocked > 0 && blocked * 2 >= ground_shooters
}

fn append_target_branches(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let foes: Vec<_> = observation
        .units
        .iter()
        .filter(|target| target.allied != allied && target.alive && target.armed)
        .collect();
    let batteries = foes.iter().filter(|target| target.kind.artillery()).count();
    let sheltered = foes
        .iter()
        .filter(|target| under_shield(world, target))
        .count();
    let features = choices[0].plan.features;
    for (name, targeting, count) in [
        ("counter-battery", Targeting::CounterBattery, batteries),
        ("exposed-targets", Targeting::Exposed, sheltered),
    ] {
        if count == 0 || count == foes.len() {
            continue;
        }
        choices.push(Branch {
            name,
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features,
                targeting,
                move_while_reloading: false,
            },
        });
    }
}

fn append_screen_branches(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let attack = proposed_orders(
        world,
        observation,
        allied,
        &[],
        &mut None,
        Targeting::Spread,
    );
    if attack.len() < 2 {
        return;
    }
    let lateral = contact_waypoints(world, observation, &attack);
    let range_axis = contact_waypoints_on_axis(world, observation, &attack, true);
    let features = choices[0].plan.features;
    let route = |waypoint: &ContactWaypoint| Route {
        actor: waypoint.actor,
        point: waypoint.point,
        exposed: waypoint.incoming_after,
        travel: dist_euclid(observation.units[waypoint.actor].position, waypoint.point),
        shot: true,
    };
    let branch = |name, routes| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes,
            features,
            targeting: Targeting::Autonomous,
            move_while_reloading: false,
        },
    };
    let shield_entry = |option: &ContactWaypoint| {
        let actor = &observation.units[option.actor];
        let destination = UnitObservation {
            position: option.point,
            ..*actor
        };
        (
            under_shield(world, actor),
            under_shield(world, &destination),
        )
    };
    let shelter = lateral
        .iter()
        .chain(&range_axis)
        .filter_map(|option| {
            let (covered, destination_covered) = shield_entry(option);
            let enters = !covered && destination_covered;
            let reduction = option.incoming.saturating_sub(option.incoming_after);
            let keeps_shelter = !covered || destination_covered;
            (keeps_shelter && option.incoming_after <= option.incoming && (enters || reduction > 0))
                .then_some((
                    (
                        enters,
                        reduction,
                        option.reload,
                        option.friendly_gap,
                        Reverse(option.actor),
                        Reverse(option.point),
                    ),
                    route(option),
                ))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, chosen)| chosen);
    if let Some(chosen) = shelter {
        choices.push(branch("screen-shelter", vec![chosen]));
    }
    let mut spread: Vec<_> = lateral
        .iter()
        .filter_map(|option| {
            let actor = &observation.units[option.actor];
            let gap = observation
                .units
                .iter()
                .filter(|unit| unit.allied == allied && unit.alive && unit.id != actor.id)
                .map(|unit| dist_euclid(actor.position, unit.position))
                .min()
                .unwrap_or(1024);
            let gain = option.friendly_gap - gap;
            let (covered, destination_covered) = shield_entry(option);
            (gain >= 24
                && option.friendly_gap >= 96
                && (!covered || destination_covered)
                && option.incoming_after <= option.incoming)
                .then_some((
                    (
                        gain,
                        option.reload,
                        option.friendly_gap,
                        Reverse(option.actor),
                        Reverse(option.point),
                    ),
                    route(option),
                ))
        })
        .collect();
    spread.sort_by_key(|(key, _)| Reverse(*key));
    if let Some((_, first)) = spread.first().copied() {
        let mut routes = vec![first];
        if attack.len() >= 3 {
            if let Some((_, second)) = spread.iter().find(|(_, other)| {
                other.actor != first.actor && positions::compatible(observation, &first, other)
            }) {
                routes.push(*second);
            }
        }
        if !shelter.is_some_and(|one| {
            routes.len() == 1 && one.actor == first.actor && one.point == first.point
        }) {
            choices.push(branch("screen-spread", routes));
        }
    }
}

fn append_volley_branches(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let standard = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let mut candidates = Vec::new();
    for decision in standard {
        let actor = &observation.units[decision.actor];
        let reload = world
            .battle_reload_until(actor.id)
            .unwrap_or(observation.decision_tick)
            .saturating_sub(observation.decision_tick);
        if !actor.alive || !actor.armed || reload > 40 {
            continue;
        }
        for target in observation
            .units
            .iter()
            .filter(|target| target.allied != allied && target.alive && target.armed)
        {
            if decision.order == AiOrder::Attack(target.id)
                || !fire_line(world, actor, height(world, actor), target)
            {
                continue;
            }
            let turn = turret_turn(world, actor, target);
            candidates.push((
                under_shield(world, target),
                reload,
                turn,
                dist_euclid(actor.position, target.position),
                actor.id,
                target.id,
            ));
        }
    }
    candidates.sort_unstable();
    let mut seen = BTreeSet::new();
    let first_per_actor = candidates
        .into_iter()
        .filter(|candidate| seen.insert(candidate.4));
    let features = choices[0].plan.features;
    for (name, (_, _, _, _, actor, target)) in ["volley-1", "volley-2", "volley-3"]
        .into_iter()
        .zip(first_per_actor)
    {
        choices.push(Branch {
            name,
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features,
                targeting: Targeting::FirstVolley { actor, target },
                move_while_reloading: false,
            },
        });
    }
}

fn append_salvo_screen(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let tick = observation.decision_tick;
    let ready_by = tick.saturating_add(world.enemy_ai_tuning().decision_ticks);
    let (own, foes): (Vec<&UnitObservation>, Vec<&UnitObservation>) = observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.armed)
        .partition(|unit| unit.allied == allied);
    let will_fire =
        |unit: &UnitObservation| world.battle_reload_until(unit.id).unwrap_or(tick) <= ready_by;
    let reference: Vec<_> = own
        .iter()
        .filter(|unit| unit.can_reposition && !under_shield(world, unit))
        .filter_map(|unit| {
            let threat = foes
                .iter()
                .copied()
                .filter(|foe| {
                    will_fire(foe)
                        && fire_line(world, foe, height(world, foe), unit)
                        && fire_line(world, unit, height(world, unit), foe)
                })
                .min_by_key(|foe| {
                    (
                        foe.ordered_target != Some(unit.id),
                        turret_turn(world, foe, unit),
                        foe.id,
                    )
                })?;
            Some(Decision {
                actor: unit.id,
                order: AiOrder::Attack(threat.id),
            })
        })
        .collect();
    let features = choices[0].plan.features;
    for (name, along) in [("salvo-sidestep", false), ("salvo-withdraw", true)] {
        let waypoints = contact_waypoints_on_axis(world, observation, &reference, along);
        let candidate = waypoints
            .into_iter()
            .filter_map(|route| {
                let actor = &observation.units[route.actor];
                let target = &observation.units[route.target];
                let destination = UnitObservation {
                    position: route.point,
                    ..*actor
                };
                let middle = std::array::from_fn::<_, 2, _>(|axis| {
                    actor.position[axis] + (route.point[axis] - actor.position[axis]) / 2
                });
                let y = height(world, actor);
                if (ground_top_near(&world.world, middle[0], middle[1], y) - y).abs() > 12 {
                    return None;
                }
                let shielded = under_shield(world, &destination);
                let before = turret_turn(world, target, actor);
                let after = turret_turn(world, target, &destination);
                let angles_gained = after.saturating_sub(before);
                if route.incoming_after > route.incoming
                    || (!shielded
                        && route.incoming_after == route.incoming
                        && (along || angles_gained == 0))
                {
                    return None;
                }
                if along && route.after_distance <= route.distance {
                    return None;
                }
                Some((
                    (
                        Reverse(shielded),
                        Reverse(route.incoming - route.incoming_after),
                        target.ordered_target != Some(actor.id),
                        before,
                        Reverse(angles_gained),
                        Reverse(route.friendly_gap),
                        actor.id,
                        route.point,
                    ),
                    route,
                ))
            })
            .min_by_key(|(key, _)| *key);
        let Some((_, route)) = candidate else {
            continue;
        };
        let target = &observation.units[route.target];
        let covering = own
            .iter()
            .copied()
            .filter(|unit| {
                unit.id != route.actor && will_fire(unit) && !under_shield(world, target)
            })
            .filter(|unit| fire_line(world, unit, height(world, unit), target))
            .min_by_key(|unit| (turret_turn(world, unit, target), unit.id));
        let targeting = covering.map_or(Targeting::Autonomous, |unit| {
            Targeting::CommittedSalvo([Some((unit.id, target.id)), None, None, None])
        });
        choices.push(Branch {
            name,
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Brief,
                routes: vec![Route {
                    actor: route.actor,
                    point: route.point,
                    exposed: route.incoming_after,
                    travel: dist_euclid(observation.units[route.actor].position, route.point),
                    shot: true,
                }],
                features,
                targeting,
                move_while_reloading: false,
            },
        });
    }
}

fn append_suppression_withdrawal(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let routes = positions::suppression_routes(world, observation, allied);
    if !routes.is_empty() {
        choices.push(Branch {
            name: "suppression-withdrawal",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes,
                features: choices[0].plan.features,
                targeting: Targeting::Autonomous,
                move_while_reloading: false,
            },
        });
    }
}

fn append_disengage(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let (own, foes): (Vec<&UnitObservation>, Vec<&UnitObservation>) = observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.armed)
        .partition(|unit| unit.allied == allied);
    let outnumbered = foes.len() > own.len();
    let sheltered = |route: &Route| {
        let destination = UnitObservation {
            position: route.point,
            ..observation.units[route.actor]
        };
        under_shield(world, &destination)
    };
    let reference: Vec<_> = own
        .into_iter()
        .filter(|actor| actor.can_reposition && !under_shield(world, actor))
        .filter(|actor| {
            outnumbered
                || !foes
                    .iter()
                    .any(|target| fire_line(world, actor, height(world, actor), target))
        })
        .filter_map(|actor| {
            let threat = foes
                .iter()
                .filter(|foe| approaching_fire_line(world, foe, actor, height(world, actor), true))
                .min_by_key(|foe| {
                    (
                        !foe.in_weapon_reach(actor),
                        foe.ordered_target != Some(actor.id),
                        turret_turn(world, foe, actor),
                        foe.id,
                    )
                })?;
            Some(Decision {
                actor: actor.id,
                order: AiOrder::Attack(threat.id),
            })
        })
        .collect();
    let waypoints =
        contact_waypoints_with_pattern(world, observation, &reference, WaypointPattern::Disengage);
    let mut routes: Vec<_> = waypoints
        .into_iter()
        .map(|point| {
            let route = Route {
                actor: point.actor,
                point: point.point,
                exposed: point.incoming_after,
                travel: dist_euclid(observation.units[point.actor].position, point.point),
                shot: false,
            };
            (
                Reverse(point.incoming.saturating_sub(point.incoming_after)),
                route,
            )
        })
        .collect();
    routes.sort_by_key(|&(saved, route)| {
        (
            Reverse(sheltered(&route)),
            saved,
            route.exposed,
            route.travel,
            route.actor,
            route.point,
        )
    });
    let Some((_, first)) = routes.first().copied() else {
        return;
    };
    let second = routes.into_iter().map(|(_, route)| route).find(|route| {
        route.actor != first.actor && positions::compatible(observation, &first, route)
    });
    let features = choices[0].plan.features;
    let mut branch = |name, routes: Vec<Route>| {
        let strategy = if routes.iter().any(sheltered) {
            Strategy::Focus
        } else {
            Strategy::Brief
        };
        choices.push(Branch {
            name,
            opening_policy: None,
            plan: Plan {
                strategy,
                routes,
                features,
                targeting: Targeting::Autonomous,
                move_while_reloading: false,
            },
        });
    };
    branch("disengage-one", vec![first]);
    if let Some(second) = second {
        branch("disengage-pair", vec![first, second]);
    }
}

fn append_intercept(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let (own, foes): (Vec<&UnitObservation>, Vec<&UnitObservation>) = observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.armed)
        .partition(|unit| unit.allied == allied);
    let profile = PositionProfile {
        standoffs: [94, 82],
        lateral: 120,
        exposure_cost: 224,
    };
    let plan = foes
        .into_iter()
        .filter(|target| !under_shield(world, target))
        .filter_map(|target| {
            let threatened = own
                .iter()
                .filter(|actor| {
                    approaching_fire_line(world, target, actor, height(world, actor), true)
                })
                .count();
            if threatened == 0
                || own
                    .iter()
                    .any(|actor| fire_line(world, actor, height(world, actor), target))
            {
                return None;
            }
            let routes = positions::position_routes_for(
                world,
                observation,
                allied,
                &[],
                profile,
                Some(target.id),
            );
            if routes.len() < 2 {
                return None;
            }
            let exposure = routes.iter().map(|route| route.exposed).sum::<usize>();
            let travel = routes.iter().map(|route| route.travel).max().unwrap();
            Some(((Reverse(threatened), exposure, travel, target.id), routes))
        })
        .min_by_key(|(key, _)| *key);
    if let Some(((_, _, _, target), routes)) = plan {
        choices.push(Branch {
            name: "approach-intercept",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Position,
                routes,
                features: choices[0].plan.features,
                targeting: Targeting::Coordinated(target),
                move_while_reloading: false,
            },
        });
    }
}

fn append_pressure_openings(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
    alternatives: OpeningAlternatives,
) {
    use sim_core::blast::battle::Weapon;

    let ordinary = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let available = available_shooters(world, observation, &ordinary);
    let ready_by = observation
        .decision_tick
        .saturating_add(world.enemy_ai_tuning().decision_ticks);
    let threats: Vec<_> = observation
        .units
        .iter()
        .filter(|target| {
            target.allied != allied
                && target.alive
                && target.armed
                && !under_shield(world, target)
                && matches!(
                    world.battle_weapon(target.id),
                    Some(Weapon::MachineGun | Weapon::Laser)
                )
                && world.battle_reload_until(target.id).unwrap_or(ready_by) <= ready_by
        })
        .filter_map(|target| {
            let threatened = observation
                .units
                .iter()
                .filter(|own| {
                    own.allied == allied
                        && own.alive
                        && own.armed
                        && !under_shield(world, own)
                        && fire_line(world, target, height(world, target), own)
                })
                .count();
            (threatened > 0).then_some((target, threatened))
        })
        .collect();
    if alternatives.pressure_lock {
        let candidate = threats
            .iter()
            .copied()
            .filter_map(|(target, threatened)| {
                let [first, second] = ready_pair_for_target(world, target, &available, None)?;
                let actors = [first.2, second.2];
                let changed = available.iter().any(|(actor, _, order)| {
                    actors.contains(&actor.id) && *order != AiOrder::Attack(target.id)
                });
                if !changed {
                    return None;
                }
                Some((
                    (
                        Reverse(threatened),
                        first.0.max(second.0),
                        first.1 + second.1,
                        target.id,
                    ),
                    actors,
                    target.id,
                ))
            })
            .min_by_key(|(key, _, _)| *key);
        if let Some((_, [first, second], target)) = candidate {
            choices.push(salvo_branch(
                "pressure-lock",
                [Some((first, target)), Some((second, target)), None, None],
                choices[0].plan.features,
            ));
        }
    }
    if alternatives.pressure_advance && !threats.is_empty() {
        let advance = threats
            .into_iter()
            .filter_map(|(target, threatened)| {
                let (reload, aim, covering) = available
                    .iter()
                    .filter(|(unit, _, _)| fire_line(world, unit, height(world, unit), target))
                    .map(|(unit, reload, _)| (*reload, turret_turn(world, unit, target), unit.id))
                    .min()?;
                let ready =
                    positions::ready_shooters_for(world, observation, allied, Some(target.id));
                let profile = PositionProfile {
                    standoffs: [78, 64],
                    lateral: 96,
                    exposure_cost: 160,
                };
                let route = positions::position_routes_for(
                    world,
                    observation,
                    allied,
                    &ready,
                    profile,
                    Some(target.id),
                )
                .into_iter()
                .min_by_key(|route| (route.exposed, route.travel, route.actor, route.point))?;
                Some((
                    (
                        Reverse(threatened),
                        route.exposed,
                        route.travel,
                        reload,
                        aim,
                        target.id,
                    ),
                    route,
                    covering,
                    target.id,
                ))
            })
            .min_by_key(|(key, _, _, _)| *key);
        if let Some((_, route, covering, target)) = advance {
            let mut branch = salvo_branch(
                "pressure-advance",
                [Some((covering, target)), None, None, None],
                choices[0].plan.features,
            );
            branch.plan.strategy = Strategy::Position;
            branch.plan.routes.push(route);
            choices.push(branch);
        }
    }
}

fn append_anchor_pair(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let (own, foes): (Vec<&UnitObservation>, Vec<&UnitObservation>) = observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.armed)
        .partition(|unit| unit.allied == allied);
    if own.len() < 2 || own.len() > foes.len() {
        return;
    }
    let exposure: Vec<_> = own
        .iter()
        .map(|&actor| {
            let incoming = foes
                .iter()
                .filter(|foe| fire_line(world, foe, height(world, foe), actor))
                .count();
            (actor, incoming)
        })
        .collect();
    let profile = PositionProfile {
        standoffs: [88, 72],
        lateral: 120,
        exposure_cost: 192,
    };
    let mut best = None;
    for target in foes
        .iter()
        .copied()
        .filter(|target| !under_shield(world, target))
    {
        let ready = positions::ready_shooters_for(world, observation, allied, Some(target.id));
        if ready.is_empty() {
            continue;
        }
        for &(actor, incoming) in &exposure {
            let already_ready = ready.contains(&actor.id);
            if !actor.can_reposition || (already_ready && (incoming == 0 || ready.len() < 2)) {
                continue;
            }
            for route in positions::routes_for(world, observation, actor, profile, Some(target.id))
            {
                if route.exposed > incoming || (already_ready && route.exposed == incoming) {
                    continue;
                }
                let destination = UnitObservation {
                    position: route.point,
                    ..*actor
                };
                if under_shield(world, &destination) {
                    continue;
                }
                let key = (
                    Reverse(incoming - route.exposed),
                    Reverse(ready.len() + usize::from(!already_ready)),
                    route.exposed,
                    route.travel,
                    target.id,
                    actor.id,
                    route.point,
                );
                if best.as_ref().is_none_or(|(current, _, _)| key < *current) {
                    best = Some((key, target.id, route));
                }
            }
        }
    }
    if let Some((_, target, route)) = best {
        choices.push(Branch {
            name: "anchor-pair",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: vec![route],
                features: choices[0].plan.features,
                targeting: Targeting::Coordinated(target),
                move_while_reloading: false,
            },
        });
    }
}

fn append_assigned_salvo(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let ordinary = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let opponents: Vec<_> = observation
        .units
        .iter()
        .filter(|target| target.allied != allied && target.alive && target.armed)
        .collect();
    let mut shooters: Vec<_> = available_shooters(world, observation, &ordinary)
        .into_iter()
        .filter_map(|(actor, reload, ordinary)| {
            let targets = opponents
                .iter()
                .copied()
                .filter(|target| fire_line(world, actor, height(world, actor), target))
                .collect::<Vec<_>>();
            (!targets.is_empty()).then_some((targets, actor, reload, ordinary))
        })
        .collect();
    shooters.sort_by_key(|(targets, actor, reload, _)| (targets.len(), *reload, actor.id));
    let mut allocated = BTreeMap::<usize, usize>::new();
    let mut modified = false;
    let mut assignments = [None; 4];
    for (slot, (targets, actor, _, ordinary)) in assignments.iter_mut().zip(shooters) {
        let target = targets
            .into_iter()
            .min_by_key(|target| {
                (
                    under_shield(world, target),
                    allocated.get(&target.id).copied().unwrap_or(0),
                    !fire_line(world, target, height(world, target), actor),
                    turret_turn(world, actor, target),
                    target.id,
                )
            })
            .unwrap();
        *allocated.entry(target.id).or_default() += 1;
        *slot = Some((actor.id, target.id));
        modified |= ordinary != AiOrder::Attack(target.id);
    }
    if allocated.len() >= 2 && modified {
        choices.push(salvo_branch(
            "assigned-salvo",
            assignments,
            choices[0].plan.features,
        ));
    }
}

fn salvo_branch(
    name: &'static str,
    assignments: [Option<(usize, usize)>; 4],
    features: [i8; super::INPUTS],
) -> Branch {
    Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes: Vec::new(),
            features,
            targeting: Targeting::CommittedSalvo(assignments),
            move_while_reloading: false,
        },
    }
}

fn append_battery_commit(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    use sim_core::blast::ai::Policy as _;

    let ordinary = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let arms: Vec<_> = available_shooters(world, observation, &ordinary)
        .into_iter()
        .filter(|(actor, reload, order)| {
            actor.kind.artillery()
                && *reload == 0
                && matches!(order, AiOrder::Move(_))
                && !under_shield(world, actor)
        })
        .map(|(actor, _, _)| actor)
        .collect();
    if arms.is_empty() {
        return;
    }
    let rules = Rules {
        tuning: world.enemy_ai_tuning(),
        radii: world.enemy_ai_radii(),
        controlled_allied: allied,
    };
    let fallback = rules.decide(observation);
    let mut shots: Vec<_> = arms
        .into_iter()
        .filter_map(|actor| {
            let AiOrder::Attack(id) = fallback
                .iter()
                .find(|decision| decision.actor == actor.id)?
                .order
            else {
                return None;
            };
            let target = &observation.units[id];
            (target.alive && target.armed && fire_line(world, actor, height(world, actor), target))
                .then(|| {
                    (
                        under_shield(world, target),
                        turret_turn(world, actor, target),
                        actor.id,
                        target.id,
                    )
                })
        })
        .collect();
    shots.sort_unstable();
    if let Some(&(_, _, actor, target)) = shots.first() {
        let features = choices[0].plan.features;
        choices.push(salvo_branch(
            "battery-commit",
            [Some((actor, target)), None, None, None],
            features,
        ));
        if shots.len() >= 2 {
            let mut assignments = [None; 4];
            for (slot, (_, _, actor, target)) in assignments.iter_mut().zip(shots) {
                *slot = Some((actor, target));
            }
            choices.push(salvo_branch("battery-commit-all", assignments, features));
        }
    }
}

fn append_aim_commit(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let opportunity = observation.units.iter().any(|actor| {
        actor.allied == allied
            && actor.armed
            && actor.alive
            && observation
                .units
                .iter()
                .filter(|target| {
                    target.allied != allied
                        && target.armed
                        && target.alive
                        && fire_line(world, actor, height(world, actor), target)
                })
                .take(2)
                .count()
                == 2
    });
    if opportunity {
        choices.push(Branch {
            name: "aim-commit",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features: choices[0].plan.features,
                targeting: Targeting::AimCommit,
                move_while_reloading: false,
            },
        });
    }
}

fn run_branch(
    world: BlastRange,
    branch: &Branch,
    allied: bool,
    cutoff: u32,
) -> (BlastRange, Effects) {
    run_branch_until(world, branch, allied, cutoff, false)
}

fn run_branch_until(
    world: BlastRange,
    branch: &Branch,
    allied: bool,
    cutoff: u32,
    stop_on_fire: bool,
) -> (BlastRange, Effects) {
    run_branch_traced(
        world,
        branch,
        allied,
        cutoff,
        stop_on_fire,
        OpeningTrace::default(),
    )
}

fn run_branch_traced(
    world: BlastRange,
    branch: &Branch,
    allied: bool,
    cutoff: u32,
    stop_on_fire: bool,
    trace: OpeningTrace,
) -> (BlastRange, Effects) {
    run_branch_with_stop(
        world,
        branch,
        allied,
        cutoff,
        OpeningStop::for_fire(stop_on_fire),
        trace,
    )
}

fn run_branch_with_stop(
    mut world: BlastRange,
    branch: &Branch,
    allied: bool,
    cutoff: u32,
    stop: OpeningStop<'_>,
    mut trace: OpeningTrace,
) -> (BlastRange, Effects) {
    let set_side = |world: &mut BlastRange, policy: &Arc<Tuning>| {
        let policy = Some(Arc::clone(policy));
        if allied {
            world.set_battle_ai_ml_overrides(policy, None);
        } else {
            world.set_battle_ai_ml_overrides(None, policy);
        }
    };
    if let Some((initial, resume)) = &branch.opening_policy {
        trace.orders = false;
        set_side(&mut world, initial);
        let (mut world, effects) =
            run_opening_traced(world, &branch.plan, allied, cutoff, stop, trace);
        set_side(&mut world, resume);
        (world, effects)
    } else {
        run_opening_traced(world, &branch.plan, allied, cutoff, stop, trace)
    }
}

fn finish_selected_opening(
    world: BlastRange,
    selected: &Branch,
    allied: bool,
    cutoff: u32,
    on_fire: bool,
    origin: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, u32) {
    let world = if on_fire || world.tick > cutoff {
        run_branch_until(origin(), selected, allied, cutoff, on_fire).0
    } else {
        world
    };
    let opening_end = world.tick;
    (world, opening_end)
}

fn search_phase(
    opening: BlastRange,
    choices: Vec<Branch>,
    allied: bool,
    (cutoff, score_tick): (u32, u32),
    ranking: &Ranking,
    trace: OpeningTrace,
    fork: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, Branch, Effects) {
    let mut choices = choices.into_iter();
    let base = choices.next().expect("baseline search arm");
    if matches!(ranking, Ranking::Opening(_)) {
        let mut selected = base;
        let mut best_rank = 0.0;
        for branch in choices {
            let score = ranking.score(0.0, &opening_inputs(&branch));
            if let Some(rank) = score.filter(|&score| score > best_rank) {
                selected = branch;
                best_rank = rank;
            }
        }
        let (world, effects) = run_branch_traced(opening, &selected, allied, cutoff, false, trace);
        return (world, selected, effects);
    }
    let (mut baseline, effects) = run_branch_traced(opening, &base, allied, cutoff, false, trace);
    advance_forecast(&mut baseline, score_tick);
    search_against_opening(
        (baseline, base, effects),
        choices,
        allied,
        (cutoff, score_tick),
        ranking,
        trace,
        fork,
    )
}

fn search_against_opening(
    (mut best, mut best_branch, mut best_effects): (BlastRange, Branch, Effects),
    choices: impl IntoIterator<Item = Branch>,
    allied: bool,
    (cutoff, score_tick): (u32, u32),
    ranking: &Ranking,
    trace: OpeningTrace,
    fork: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, Branch, Effects) {
    let mut best_rank = 0.0;
    let control_score = assess_match(&best, allied).score;
    let control = matches!(ranking, Ranking::Model(_)).then(|| summarize(&best, allied));
    for branch in choices {
        let (mut world, effects) = run_branch_traced(fork(), &branch, allied, cutoff, false, trace);
        advance_forecast(&mut world, score_tick);
        let delta = assess_match(&world, allied).score - control_score;
        let rank = if let Some(control) = control {
            ranking.score(
                delta,
                &features(&branch, summarize(&world, allied), control, &effects),
            )
        } else {
            ranking.score(delta, &[0; INPUTS])
        };
        if let Some(rank) = rank.filter(|&rank| rank > best_rank) {
            best_rank = rank;
            best_branch = branch;
            best = world;
            best_effects = effects;
        }
    }
    (best, best_branch, best_effects)
}

fn advance_forecast(world: &mut BlastRange, tick: u32) {
    while world.tick < tick && both_sides_armed(world) {
        world.step();
    }
}

struct OpeningFallback<'a> {
    observation: &'a Observation,
    cutoff: u32,
    blocked_tick: u32,
    fired_tick: u32,
    end: u32,
    scout: Option<&'a context::OpeningScout>,
    retry: bool,
    retry_priorities: Option<&'a BTreeMap<&'static str, i64>>,
    first_fire: Option<OpeningFire>,
}

#[derive(Default)]
struct OpeningForecastStats {
    reused: usize,
    initial_pruned: usize,
    initial_widened: usize,
    late_checked: usize,
    late_pruned: usize,
    fired_only: bool,
    contact_checked: bool,
    contact_used: bool,
    retries: Vec<OpeningRetry>,
    retry_tick: u32,
    retry_checked: bool,
    retry_used: bool,
    retry_plan: &'static str,
    retry_reused: u8,
    pruned_reconsidered: u8,
    pruned_equivalent: u8,
    pruned_used: bool,
    route_forecasts: usize,
    route_used: bool,
    terminal_retry: TerminalRetry,
    fire_recovery: FireRecovery,
}

struct OpeningRetry {
    rank: f64,
    branch: Branch,
    preview: Option<(BlastRange, Effects)>,
}

impl OpeningForecastStats {
    fn remember_retry(&mut self, rank: f64, branch: &Branch) {
        if self.retry_tick == 0 {
            return;
        }
        // The chosen branch and an already tested baseline can both be excluded.
        const RETAINED: usize = 4;
        let index = self
            .retries
            .partition_point(|candidate| candidate.rank.total_cmp(&rank).is_ge());
        if index < RETAINED {
            self.retries.insert(
                index,
                OpeningRetry {
                    rank,
                    branch: branch.clone(),
                    preview: None,
                },
            );
            self.retries.truncate(RETAINED);
        }
    }

    fn retain_retry(&mut self, name: &'static str, world: BlastRange, mut effects: Effects) {
        if let Some(retry) = self
            .retries
            .iter_mut()
            .find(|retry| retry.branch.name == name)
        {
            effects.orders = None;
            retry.preview = Some((world, effects));
        }
    }
}

struct ScoutedOpening {
    rank: f64,
    index: usize,
    world: BlastRange,
    branch: Branch,
    effects: Effects,
}

fn search_with_fallback(
    opening: BlastRange,
    choices: Vec<Branch>,
    allied: bool,
    fallback: OpeningFallback<'_>,
    fork: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, Branch, Effects, u32, OpeningForecastStats) {
    let OpeningFallback {
        observation,
        cutoff,
        blocked_tick,
        fired_tick,
        end,
        scout,
        retry,
        retry_priorities,
        first_fire,
    } = fallback;
    let initial_context = scout.map(|model| {
        let context = context::Features::new(&opening, observation, allied, end);
        choices
            .iter()
            .map(|branch| model.features(&context, branch))
            .collect::<Vec<_>>()
    });
    let mut choices = choices.into_iter();
    let base = choices.next().expect("baseline search arm");
    let trace = OpeningTrace {
        orders: true,
        first_fire,
    };
    let (mut best, mut best_effects) =
        run_branch_traced(opening, &base, allied, cutoff, false, trace);
    let fired = fired_tick > cutoff
        && both_sides_armed(&best)
        && best.battle.actors.iter().any(|actor| actor.fired > 0);
    let score_tick = if fired {
        blocked_tick.max(fired_tick)
    } else {
        blocked_tick
    };
    let scout = scout.filter(|_| score_tick > cutoff);
    let base_short = scout.map(|_| summarize(&best, allied));
    let early_score = base_short.map_or_else(
        || assess_match(&best, allied).score,
        |short| short.outcome.score,
    );
    let later_score = if scout.is_none() && score_tick > cutoff {
        advance_forecast(&mut best, score_tick);
        assess_match(&best, allied).score
    } else {
        early_score
    };
    let mut selected_early = false;
    let mut best_branch = base;
    let mut gain = 0.0;
    let mut forecasted: Vec<_> = best_effects.orders.take().into_iter().collect();
    let mut stats = OpeningForecastStats::default();
    let retry_rank = |name, early| {
        retry_priorities
            .and_then(|scores| scores.get(name))
            .map_or(early, |&priority| priority as f64)
    };
    if retry && score_tick > cutoff {
        stats.retry_tick = score_tick;
        stats.remember_retry(retry_rank(best_branch.name, early_score), &best_branch);
    }
    let mut shortlisted: Vec<ScoutedOpening> = Vec::new();
    let mut eligible = 0;
    for (index, branch) in choices.enumerate() {
        let (mut world, mut effects) =
            run_branch_traced(fork(), &branch, allied, cutoff, false, trace);
        if let Some(orders) = effects.orders.take_if(|_| scout.is_none()) {
            if forecasted.contains(&orders) {
                stats.reused += 1;
                continue;
            }
            forecasted.push(orders);
        }
        let short = scout
            .filter(|_| !selected_early)
            .map(|_| summarize(&world, allied));
        let early = short.map_or_else(
            || assess_match(&world, allied).score,
            |value| value.outcome.score,
        );
        stats.remember_retry(retry_rank(branch.name, early), &branch);
        let early_gain = early - early_score;
        let replace = if early_gain >= SHORT_MARGIN {
            if !selected_early || early_gain > gain {
                selected_early = true;
                effects.orders = None;
                gain = early_gain;
                for trial in shortlisted.drain(..) {
                    stats.retain_retry(trial.branch.name, trial.world, trial.effects);
                }
                true
            } else {
                false
            }
        } else if !selected_early && score_tick > cutoff {
            if let Some((scout, inputs)) = scout.zip(initial_context.as_ref()) {
                let rank = scout.rank(
                    &branch,
                    &inputs[index + 1],
                    &inputs[0],
                    short.unwrap(),
                    base_short.unwrap(),
                    &effects,
                );
                shortlisted.push(ScoutedOpening {
                    rank,
                    index,
                    world,
                    branch,
                    effects,
                });
                shortlisted.sort_by(|a, b| b.rank.total_cmp(&a.rank).then(a.index.cmp(&b.index)));
                if shortlisted.len() > scout.limit {
                    let rejected = shortlisted.pop().unwrap();
                    stats.retain_retry(rejected.branch.name, rejected.world, rejected.effects);
                }
                eligible += 1;
                continue;
            }
            stats.late_checked += 1;
            advance_forecast(&mut world, score_tick);
            let later_gain = assess_match(&world, allied).score - later_score;
            if later_gain >= SHORT_MARGIN && later_gain > gain {
                gain = later_gain;
                true
            } else {
                false
            }
        } else {
            false
        };
        if replace {
            stats.retain_retry(best_branch.name, best, best_effects);
            best = world;
            best_branch = branch;
            best_effects = effects;
        } else {
            stats.retain_retry(branch.name, world, effects);
        }
    }
    if scout.is_some() && !selected_early {
        stats.late_pruned = eligible - shortlisted.len();
        advance_forecast(&mut best, score_tick);
        let later_score = assess_match(&best, allied).score;
        shortlisted.sort_by_key(|trial| trial.index);
        for ScoutedOpening {
            mut world,
            branch,
            mut effects,
            ..
        } in shortlisted
        {
            if let Some(orders) = effects.orders.take() {
                if forecasted.contains(&orders) {
                    stats.reused += 1;
                    stats.retain_retry(branch.name, world, effects);
                    continue;
                }
                forecasted.push(orders);
            }
            stats.late_checked += 1;
            advance_forecast(&mut world, score_tick);
            let later_gain = assess_match(&world, allied).score - later_score;
            if later_gain >= SHORT_MARGIN && later_gain > gain {
                stats.retain_retry(best_branch.name, best, best_effects);
                best = world;
                best_branch = branch;
                best_effects = effects;
                gain = later_gain;
            } else {
                stats.retain_retry(branch.name, world, effects);
            }
        }
    }
    stats.fired_only = !selected_early && blocked_tick == cutoff && score_tick > cutoff;
    (
        best,
        best_branch,
        best_effects,
        if selected_early { cutoff } else { score_tick },
        stats,
    )
}

#[derive(Default)]
struct Replan {
    contact: bool,
    changed: bool,
    rebuilt: bool,
    skipped: bool,
    before_fire: bool,
    forecast_reuses: usize,
    forecast_ticks_saved: u32,
    forecast_pruned: usize,
    forecast_expanded: bool,
    finalist_checked: u8,
    finalist_used: bool,
    finalist_late_plan: &'static str,
    finish: FinishDecision,
    tick: u32,
    score_tick: u32,
    opening_forecast: OpeningForecastStats,
    opening_end: u32,
    deferred_from: u32,
    opening_decision: &'static str,
    decision_score_tick: u32,
    stop_gain: f64,
    selected: &'static str,
    features: [i8; META_INPUTS],
}

#[derive(Default)]
struct FinishDecision {
    tick: u32,
    plan: &'static str,
    skipped: usize,
    samples: Vec<context::FinishSample>,
}

fn advance_to_contact(world: &mut BlastRange, end: u32) -> Option<Observation> {
    let wait = world.tick.saturating_add(80).min(end);
    let mut deadline = world.enemy_ai_observation()?.decision_tick;
    while deadline < wait && both_sides_armed(world) {
        while world.tick < deadline && both_sides_armed(world) {
            world.step();
        }
        if both_sides_armed(world) && shots_fired(world) {
            return world.enemy_ai_observation();
        }
        deadline = deadline.saturating_add(world.enemy_ai_tuning().decision_ticks);
    }
    None
}

fn contact_choices(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
    duration: u32,
    contact: ContactOptions,
    before_fire: bool,
) -> Vec<Branch> {
    let mut choices = branches(world, observation, allied, duration);
    if !before_fire {
        choices.retain(|branch| !matches!(branch.plan.strategy, Strategy::Left | Strategy::Right));
    } else {
        if contact.approach_focus {
            append_coordinated_approach(&mut choices, world, observation, allied, false);
        }
        if contact.approach_covered {
            append_coordinated_approach(&mut choices, world, observation, allied, true);
        }
        if let Some(scout) = &contact.approach_response {
            let mut responses = vec![choices[0].clone()];
            targeting::append_opening_response(
                &mut responses,
                world,
                observation,
                allied,
                model,
                targeting::ResponseOptions {
                    alternate: true,
                    model_threat: contact.response_model_threat,
                    early_escape: false,
                },
            );
            let context = context::Features::new(world, observation, allied, duration);
            scout.retain_initial(&mut responses, &context, 0, false);
            choices.extend(responses.into_iter().skip(1));
        }
    }
    let orders = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let options = contact_waypoints(world, observation, &orders);
    let dodge = options
        .iter()
        .filter(|route| route.reload >= 20 && route.incoming_after < route.incoming)
        .max_by_key(|route| {
            (
                route.incoming - route.incoming_after,
                route.reload,
                Reverse(route.actor),
                route.step,
            )
        });
    if let Some(option) = dodge {
        choices.push(Branch {
            name: "reload-move",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: vec![Route {
                    actor: option.actor,
                    point: option.point,
                    exposed: option.incoming_after,
                    travel: 96,
                    shot: true,
                }],
                features: [0; super::INPUTS],
                targeting: Targeting::Focus,
                move_while_reloading: true,
            },
        });
    }
    if contact.joint && (!contact.close_only || contact.on_fire || before_fire) {
        append_contact_joint(
            &mut choices,
            world,
            observation,
            allied,
            &orders,
            &options,
            contact.cover_pair,
        );
    }
    if contact.aim_commit {
        append_aim_commit(&mut choices, world, observation, allied);
    }
    if contact.joint_targets {
        targeting::append_joint_targets(&mut choices, world, observation, allied, model);
    }
    choices
}

fn append_coordinated_approach(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    screened: bool,
) {
    let profile = if screened {
        PositionProfile {
            standoffs: [88, 63],
            lateral: 152,
            exposure_cost: 144,
        }
    } else {
        PositionProfile {
            standoffs: [73, 56],
            lateral: 104,
            exposure_cost: 112,
        }
    };
    let mut candidates = Vec::new();
    for enemy in observation
        .units
        .iter()
        .filter(|unit| unit.allied != allied && unit.alive && unit.armed)
        .take(4)
    {
        let target = Some(enemy.id);
        let ready =
            positions::ready_shooters_with_cover(world, observation, allied, target, screened);
        let routes = positions::position_routes_with_cover(
            world,
            observation,
            allied,
            &ready,
            profile,
            target,
            screened,
        );
        let participants = ready.len() + routes.len();
        if routes.is_empty() || participants < 2 {
            continue;
        }
        let exposure = routes.iter().map(|route| route.exposed).sum::<usize>();
        let travel = routes.iter().map(|route| route.travel).max().unwrap_or(0);
        let key = (
            Reverse(participants),
            Reverse(ready.len()),
            exposure,
            travel,
            enemy.id,
        );
        candidates.push((key, enemy.id, routes));
    }
    candidates.sort_by_key(|(key, _, _)| *key);
    let features = choices[0].plan.features;
    let names = if screened {
        ["covered-approach", "covered-approach-alt"]
    } else {
        ["coordinated-approach", "coordinated-approach-alt"]
    };
    for (name, (_, target, routes)) in names.into_iter().zip(candidates) {
        choices.push(Branch {
            name,
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Position,
                routes,
                features,
                targeting: if screened {
                    Targeting::Screened(target)
                } else {
                    Targeting::Coordinated(target)
                },
                move_while_reloading: false,
            },
        });
    }
}

fn append_contact_joint(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    orders: &[Decision],
    waypoints: &[ContactWaypoint],
    cover_pair: bool,
) {
    let available = available_shooters(world, observation, orders);
    let targets = observation
        .units
        .iter()
        .filter(|target| target.allied != allied && target.alive && target.armed);
    let features = choices[0].plan.features;
    let branch = |name, targeting, routes, move_while_reloading| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes,
            features,
            targeting,
            move_while_reloading,
        },
    };

    if let Some((actors, target)) = choose_ready_pair(world, observation, allied, &available) {
        choices.push(branch(
            "paired-volley",
            Targeting::VolleyPair { actors, target },
            Vec::new(),
            false,
        ));
        if cover_pair {
            let targeting = Targeting::CommittedPair { actors, target };
            choices.push(branch("committed-volley", targeting, Vec::new(), false));
            let reload = world.enemy_ai_tuning().decision_ticks;
            let routes = waypoints.iter().filter(|option| option.reload >= reload);
            if let Some(route) = protected_pair_move(world, observation, allied, routes, actors) {
                choices.push(branch("committed-cover", targeting, vec![route], true));
            }
        }
    }

    let shot = targets
        .flat_map(|target| {
            available.iter().filter_map(move |(actor, reload, order)| {
                (*order != AiOrder::Attack(target.id)
                    && fire_line(world, actor, height(world, actor), target))
                .then(|| {
                    (
                        under_shield(world, target),
                        *reload,
                        turret_turn(world, actor, target),
                        actor.id,
                        target.id,
                    )
                })
            })
        })
        .min();
    if let Some((_, _, _, actor, target)) = shot {
        let shelter = waypoints
            .iter()
            .filter(|option| {
                option.actor != actor
                    && option.reload >= 20
                    && option.incoming_after < option.incoming
                    && dist_euclid(option.point, observation.units[actor].position) >= 96
            })
            .max_by_key(|option| {
                (
                    option.incoming - option.incoming_after,
                    option.reload,
                    Reverse(option.actor),
                    Reverse(option.point),
                )
            });
        if let Some(option) = shelter {
            let route = Route {
                actor: option.actor,
                point: option.point,
                exposed: option.incoming_after,
                travel: dist_euclid(observation.units[option.actor].position, option.point),
                shot: true,
            };
            choices.push(branch(
                "cover-volley",
                Targeting::FirstVolley { actor, target },
                vec![route],
                true,
            ));
        }
    }
}

type AvailableShooter<'a> = (&'a UnitObservation, u32, AiOrder);

fn available_shooters<'a>(
    world: &BlastRange,
    observation: &'a Observation,
    orders: &[Decision],
) -> Vec<AvailableShooter<'a>> {
    orders
        .iter()
        .filter_map(|order| {
            let actor = &observation.units[order.actor];
            let reload = world
                .battle_reload_until(actor.id)
                .unwrap_or(observation.decision_tick)
                .saturating_sub(observation.decision_tick);
            (actor.alive && actor.armed && reload <= 20).then_some((actor, reload, order.order))
        })
        .collect()
}

fn ready_pair_for_target(
    world: &BlastRange,
    target: &UnitObservation,
    available: &[AvailableShooter<'_>],
    exclude: Option<usize>,
) -> Option<[(u32, u32, usize, AiOrder); 2]> {
    let mut shooters: Vec<_> = available
        .iter()
        .filter(|(actor, _, _)| {
            exclude != Some(actor.id) && fire_line(world, actor, height(world, actor), target)
        })
        .map(|(actor, reload, order)| {
            (*reload, turret_turn(world, actor, target), actor.id, *order)
        })
        .collect();
    shooters.sort_unstable_by_key(|&(reload, turn, actor, _)| (reload, turn, actor));
    let [a, b, ..] = shooters.as_slice() else {
        return None;
    };
    Some([*a, *b])
}

fn choose_ready_pair(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    available: &[AvailableShooter<'_>],
) -> Option<([usize; 2], usize)> {
    observation
        .units
        .iter()
        .filter(|target| target.allied != allied && target.alive && target.armed)
        .filter_map(|target| {
            let [a, b] = ready_pair_for_target(world, target, available, None)?;
            if [a.3, b.3] == [AiOrder::Attack(target.id); 2] {
                return None;
            }
            Some((
                (
                    under_shield(world, target),
                    a.0.max(b.0),
                    a.1 + b.1,
                    target.id,
                ),
                [a.2, b.2],
            ))
        })
        .min_by_key(|(key, _)| *key)
        .map(|((_, _, _, target), actors)| (actors, target))
}

fn append_cover_commit(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let orders = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let available = available_shooters(world, observation, &orders);
    let (own, foes): (Vec<_>, Vec<_>) = observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.armed)
        .partition(|unit| unit.allied == allied);
    let exposed: Vec<_> = own
        .iter()
        .map(|actor| {
            let incoming = foes
                .iter()
                .filter(|foe| fire_line(world, foe, height(world, foe), actor))
                .count();
            (*actor, incoming)
        })
        .filter(|(actor, incoming)| *incoming >= 2 && !under_shield(world, actor))
        .collect();
    let candidate = foes
        .iter()
        .filter_map(|target| {
            let [a, b] = ready_pair_for_target(world, target, &available, None)?;
            let (risk, aim) = exposed
                .iter()
                .filter(|(actor, _)| fire_line(world, target, height(world, target), actor))
                .map(|(actor, risk)| (*risk, Reverse(turret_turn(world, target, actor))))
                .max()?;
            Some((
                (
                    under_shield(world, target),
                    Reverse(risk),
                    aim.0,
                    a.0.max(b.0),
                    a.1 + b.1,
                    target.id,
                ),
                [a.2, b.2],
            ))
        })
        .min_by_key(|(key, _)| *key);
    let Some(((_, _, _, _, _, target), actors)) = candidate else {
        return;
    };
    let features = choices[0].plan.features;
    let branch = |name, actors, target, routes| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes,
            features,
            targeting: Targeting::CommittedPair { actors, target },
            move_while_reloading: false,
        },
    };
    choices.push(branch("cover-commit", actors, target, Vec::new()));
    if let Some(route) = protected_pair_move(
        world,
        observation,
        allied,
        &contact_waypoints(world, observation, &orders),
        actors,
    ) {
        choices.push(branch("cover-commit-move", actors, target, vec![route]));
    }
    let available = &available;
    let withdrawal = exposed
        .iter()
        .filter(|(actor, _)| actor.can_reposition)
        .flat_map(|(actor, _)| {
            foes.iter().filter_map(move |foe| {
                if !fire_line(world, foe, height(world, foe), actor) {
                    return None;
                }
                let [a, b] = ready_pair_for_target(world, foe, available, Some(actor.id))?;
                let reference = [Decision {
                    actor: actor.id,
                    order: AiOrder::Attack(foe.id),
                }];
                let options = contact_waypoints_with_pattern(
                    world,
                    observation,
                    &reference,
                    WaypointPattern::CoverWithdrawal,
                );
                let best = options.into_iter().min_by_key(|route| {
                    (
                        Reverse(route.incoming - route.incoming_after),
                        route.incoming_after,
                        route.step.unsigned_abs(),
                    )
                })?;
                let route = Route {
                    actor: actor.id,
                    point: best.point,
                    exposed: best.incoming_after,
                    travel: dist_euclid(actor.position, best.point),
                    shot: false,
                };
                Some((
                    (
                        Reverse(best.incoming - best.incoming_after),
                        under_shield(world, foe),
                        best.incoming_after,
                        a.0.max(b.0),
                        a.1 + b.1,
                        route.travel,
                        actor.id,
                        foe.id,
                    ),
                    [a.2, b.2],
                    foe.id,
                    route,
                ))
            })
        })
        .min_by_key(|(key, _, _, _)| *key);
    if let Some((_, actors, target, route)) = withdrawal {
        choices.push(branch("cover-withdrawal", actors, target, vec![route]));
    }
}

fn append_opening_pairs(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let orders = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let available = available_shooters(world, observation, &orders);
    let Some((actors, target)) = choose_ready_pair(world, observation, allied, &available) else {
        return;
    };
    let route = choices
        .iter()
        .filter(|branch| branch.plan.strategy.assigns_positions())
        .flat_map(|branch| branch.plan.routes.iter())
        .filter(|route| !actors.contains(&route.actor))
        .min_by_key(|route| (route.exposed, route.travel, route.actor, route.point))
        .copied();
    let features = choices[0].plan.features;
    let branch = |name, strategy, routes| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy,
            routes,
            features,
            targeting: Targeting::VolleyPair { actors, target },
            move_while_reloading: false,
        },
    };
    choices.push(branch("opening-pair", Strategy::Focus, Vec::new()));
    if let Some(route) = route {
        choices.push(branch("opening-pair-move", Strategy::Position, vec![route]));
    } else if let Some(route) = protected_pair_move(
        world,
        observation,
        allied,
        &contact_waypoints(world, observation, &orders),
        actors,
    ) {
        choices.push(branch("opening-pair-move", Strategy::Focus, vec![route]));
    }
}

fn protected_pair_move<'a>(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    options: impl IntoIterator<Item = &'a ContactWaypoint>,
    shooters: [usize; 2],
) -> Option<Route> {
    options
        .into_iter()
        .filter_map(|option| {
            if shooters.contains(&option.actor) || option.incoming_after > option.incoming {
                return None;
            }
            let unit = observation.units[option.actor];
            let destination = UnitObservation {
                position: option.point,
                ..unit
            };
            let sheltered = under_shield(world, &unit);
            let destination_sheltered = under_shield(world, &destination);
            if sheltered && !destination_sheltered {
                return None;
            }
            let gap = observation
                .units
                .iter()
                .filter(|other| other.alive && other.allied == allied && other.id != unit.id)
                .map(|other| dist_euclid(other.position, unit.position))
                .min()
                .unwrap_or(1024);
            let spacing = option.friendly_gap - gap;
            let cover_gain = !sheltered && destination_sheltered;
            let exposure_reduction = option.incoming - option.incoming_after;
            if !cover_gain && exposure_reduction == 0 && spacing < 24 {
                return None;
            }
            let route = Route {
                actor: option.actor,
                point: option.point,
                exposed: option.incoming_after,
                travel: dist_euclid(unit.position, option.point),
                shot: true,
            };
            Some((
                (
                    cover_gain,
                    exposure_reduction,
                    spacing,
                    Reverse(option.actor),
                    Reverse(option.point),
                ),
                route,
            ))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, chosen)| chosen)
}

struct OpeningWindow {
    executed: u32,
    planned: u32,
    continuation: Option<(BlastRange, Effects)>,
    before_fire: bool,
}

fn prepare_replan(
    (world, effects): (BlastRange, Effects),
    first: &Branch,
    allied: bool,
    cutoff: u32,
    contact: ContactOptions,
    origin: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, OpeningWindow) {
    if let Some((lead, fire)) = contact.approach_lead.zip(contact.opening_fire()) {
        let OpeningFireTrace {
            first_deadline,
            interval,
            observed_at,
        } = effects.first_fire.unwrap_or_else(|| {
            let start = origin();
            let first_deadline = start.enemy_ai_observation().unwrap().decision_tick;
            let interval = start.enemy_ai_tuning().decision_ticks;
            let mut fired = |world: &BlastRange| fire.detected(world, allied);
            let preview = run_branch_with_stop(
                start,
                first,
                allied,
                cutoff,
                OpeningStop::Condition(&mut fired),
                OpeningTrace::default(),
            )
            .0;
            OpeningFireTrace {
                first_deadline,
                interval,
                observed_at: fire.detected(&preview, allied).then_some(preview.tick),
            }
        });
        if let Some(observed_at) = observed_at.filter(|&tick| tick >= first_deadline) {
            let elapsed_deadlines = (observed_at - first_deadline) / interval;
            let tick = first_deadline + elapsed_deadlines.saturating_sub(lead) * interval;
            let early = run_branch(origin(), first, allied, tick).0;
            if tick < cutoff && both_sides_armed(&early) && !fire.detected(&early, allied) {
                return (
                    early,
                    OpeningWindow {
                        executed: tick,
                        planned: cutoff,
                        continuation: Some((world, effects)),
                        before_fire: true,
                    },
                );
            }
        }
    }
    let (world, executed, continuation) = if contact.on_fire && contact.compare_opening.is_some() {
        let early = run_branch_until(origin(), first, allied, cutoff, true).0;
        let executed = early.tick;
        (early, executed, Some((world, effects)))
    } else {
        let (world, executed) =
            finish_selected_opening(world, first, allied, cutoff, contact.on_fire, origin);
        (world, executed, None)
    };
    (
        world,
        OpeningWindow {
            executed,
            planned: cutoff,
            continuation,
            before_fire: false,
        },
    )
}

fn replan_observation(world: &mut BlastRange, end: u32, before_fire: bool) -> Option<Observation> {
    if before_fire {
        world.enemy_ai_observation()
    } else {
        advance_to_contact(world, end)
    }
}

fn continuation_score_tick(
    tick: u32,
    cutoff: u32,
    planned: u32,
    end: u32,
    contact: ContactOptions,
    before_fire: bool,
) -> Option<u32> {
    contact
        .compare_opening
        .filter(|_| (contact.on_fire || before_fire) && tick < planned)
        .map(|extra| cutoff.max(planned).saturating_add(extra).min(end))
}

fn continued_opening(
    origin: &mut impl FnMut() -> BlastRange,
    first: &Branch,
    allied: bool,
    planned: u32,
    score_tick: u32,
) -> (BlastRange, Effects) {
    let (mut world, effects) = run_branch(origin(), first, allied, planned.min(score_tick));
    advance_forecast(&mut world, score_tick);
    (world, effects)
}

fn base_contact_branch(features: [i8; super::INPUTS]) -> Branch {
    Branch {
        name: "base",
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Base,
            routes: Vec::new(),
            features,
            targeting: Targeting::Focus,
            move_while_reloading: false,
        },
    }
}

struct ApproachTrace {
    scores: [f64; APPROACH_SCORE_OFFSETS.len()],
    fields: [i32; INPUTS],
}

#[derive(Clone, Copy)]
struct ContactForecast {
    short: Option<ShortOutcome>,
    scores: [f64; APPROACH_SCORE_OFFSETS.len()],
    final_score: f64,
    tick: u32,
}

fn approach_scores(
    world: &mut BlastRange,
    allied: bool,
    timing: (u32, u32),
    short_score: f64,
) -> [f64; APPROACH_SCORE_OFFSETS.len()] {
    let (score_tick, end) = timing;
    let mut scores = [short_score; APPROACH_SCORE_OFFSETS.len()];
    for (result, extra) in scores.iter_mut().zip(APPROACH_SCORE_OFFSETS).skip(1) {
        advance_forecast(world, score_tick.saturating_add(extra).min(end));
        *result = assess_match(world, allied).score;
    }
    scores
}

fn contact_forecast(
    world: &mut BlastRange,
    allied: bool,
    score_tick: u32,
    end: u32,
    learned: bool,
) -> ContactForecast {
    advance_forecast(world, score_tick);
    let short = learned.then(|| summarize(world, allied));
    let mut scores = [0.0; APPROACH_SCORE_OFFSETS.len()];
    let final_score = if let Some(short) = short {
        scores = approach_scores(world, allied, (score_tick, end), short.outcome.score);
        scores[scores.len() - 1]
    } else {
        assess_match(world, allied).score
    };
    ContactForecast {
        short,
        scores,
        final_score,
        tick: world.tick,
    }
}

fn contact_rollout(
    start: BlastRange,
    branch: &Branch,
    allied: bool,
    cutoff: u32,
    before_fire: bool,
) -> (BlastRange, Effects) {
    // Alternative branches from one checkpoint use the same autonomous AI.
    // If their accepted overrides match, their subsequent simulation matches.
    if before_fire && branch.opening_policy.is_none() {
        run_opening_recording(start, &branch.plan, allied, cutoff, false, true)
    } else {
        run_branch(start, branch, allied, cutoff)
    }
}

fn approach_rank(
    base: &ApproachTrace,
    candidate: &ApproachTrace,
    tick: u32,
    weights: &[i32; APPROACH_INPUTS],
) -> f64 {
    let deltas: [f64; APPROACH_SCORE_OFFSETS.len()] =
        std::array::from_fn(|i| candidate.scores[i] - base.scores[i]);
    deltas
        .iter()
        .map(|&delta| (delta / 400.0).clamp(-1.5, 1.5))
        .chain(
            deltas
                .iter()
                .map(|&delta| delta.signum() * (delta.abs() / 0.04).ln_1p() / 10.0),
        )
        .chain(
            candidate
                .fields
                .iter()
                .zip(base.fields)
                .map(|(&branch, base)| f64::from(branch - base) / 127.0),
        )
        .chain([1.0, f64::from(tick) / 100.0])
        .zip(weights)
        .map(|(value, &weight)| value * f64::from(weight))
        .sum()
}

fn replan(
    mut world: BlastRange,
    first: &Branch,
    allied: bool,
    opening: OpeningWindow,
    end: u32,
    contact: ContactOptions,
    origin: &mut impl FnMut() -> BlastRange,
    model: &Tuning,
) -> (BlastRange, Replan) {
    let mut stats = Replan::default();
    let Some(observation) = replan_observation(&mut world, end, opening.before_fire) else {
        return (world, stats);
    };
    stats.contact = true;
    stats.before_fire = opening.before_fire;
    let tick = world.tick;
    stats.tick = tick;
    stats.features = meta_features(&world, &observation, allied, end);
    let cutoff = tick.saturating_add(contact.duration).min(end);
    let score_tick = continuation_score_tick(
        tick,
        cutoff,
        opening.planned,
        end,
        contact,
        opening.before_fire,
    );
    let continued = score_tick.map(|score_tick| {
        stats.opening_decision = "continue";
        stats.decision_score_tick = score_tick;
        if let Some((mut preview, effects)) = opening
            .continuation
            .filter(|(preview, _)| preview.tick <= score_tick)
        {
            advance_forecast(&mut preview, score_tick);
            (preview, effects)
        } else {
            continued_opening(origin, first, allied, opening.planned, score_tick)
        }
    });
    let mut choices = contact_choices(
        &world,
        &observation,
        allied,
        model,
        end,
        contact,
        opening.before_fire,
    );
    let checkpoint = world.snapshot();
    let Some((mut forks, rebuilt)) = verified_contact_forks(&checkpoint, || {
        replay_prefix(origin(), first, allied, opening.executed, tick)
    }) else {
        stats.skipped = true;
        return (world, stats);
    };
    stats.rebuilt = rebuilt;
    if let Some(((mut best, base_effects), score_tick)) = continued.zip(score_tick) {
        let weights = contact
            .approach_weights
            .as_ref()
            .filter(|_| opening.before_fire);
        let control = weights.map(|_| summarize(&best, allied));
        let base_trace = control.map(|control| {
            let last_offset = APPROACH_SCORE_OFFSETS[APPROACH_SCORE_OFFSETS.len() - 1];
            stats.decision_score_tick = score_tick.saturating_add(last_offset).min(end);
            ApproachTrace {
                scores: approach_scores(
                    &mut best,
                    allied,
                    (score_tick, end),
                    control.outcome.score,
                ),
                fields: features(
                    &base_contact_branch(choices[0].plan.features),
                    control,
                    control,
                    &base_effects,
                ),
            }
        });
        let control_score = assess_match(&best, allied).score;
        let (skipped_initial, priority_expanded) = match contact.priority {
            None => (0, false),
            Some(ContactPriority::Fixed(priority)) => priority.retain(&mut choices, control_score),
            Some(ContactPriority::Contextual { scout, expand_below }) => {
                if control_score <= f64::from(expand_below) {
                    (0, true)
                } else {
                    let context = context::Features::new(&world, &observation, allied, end);
                    (scout.retain_contact(&mut choices, &context, first), false)
                }
            }
        };
        let shortlist = contact
            .approach_shortlist
            .as_ref()
            .zip(base_trace.as_ref())
            .zip(control);
        let expanded = shortlist.is_some_and(|((scout, _), _)| {
            scout
                .expand_below
                .is_some_and(|threshold| control_score <= f64::from(threshold))
        });
        let shortlist = shortlist.filter(|_| !expanded);
        let weights = weights.filter(|_| !expanded);
        let forecast_tick = if expanded {
            stats.decision_score_tick
        } else {
            score_tick
        };
        let mut current = Some(world);
        let mut best_rank = 0.0;
        let mut selected = "continue-opening";
        let mut selected_branch: Option<Branch> = None;
        let mut continuation = None;
        let mut finalist: Option<(f64, &'static str, BlastRange)> = None;
        let mut retain_finalist = |rank, name, trial| {
            if finalist.as_ref().is_none_or(|(best, _, _)| rank > *best) {
                finalist = Some((rank, name, trial));
            }
        };
        let mut forecasts: Vec<(AcceptedOrders, ContactForecast)> = Vec::new();
        let mut rank_full = |branch: Branch, mut trial: BlastRange, mut effects: Effects| {
            let cached = effects.orders.as_ref().and_then(|orders| {
                forecasts
                    .iter()
                    .find(|(history, _)| history == orders)
                    .map(|(_, forecast)| *forecast)
            });
            let forecast = cached.unwrap_or_else(|| {
                contact_forecast(&mut trial, allied, forecast_tick, end, weights.is_some())
            });
            if cached.is_none() {
                if let Some(orders) = effects.orders.take() {
                    forecasts.push((orders, forecast));
                }
            }
            let (rank, margin) = if let (Some(base), Some(control), Some(weights)) =
                (&base_trace, control, weights)
            {
                let short = forecast.short.expect("learned contact forecast");
                let trace = ApproachTrace {
                    scores: forecast.scores,
                    fields: features(&branch, short, control, &effects),
                };
                (approach_rank(base, &trace, tick, weights), 600.0)
            } else {
                (forecast.final_score - control_score, SHORT_MARGIN)
            };
            if branch.name == "stop-opening" {
                stats.stop_gain = forecast.final_score - control_score;
            }
            let physical_gain = forecast.final_score - control_score;
            let meets_floor = weights.is_none()
                || contact
                    .approach_min_physical_gain
                    .is_none_or(|floor| physical_gain >= f64::from(floor));
            if meets_floor && rank >= margin && rank > best_rank {
                advance_forecast(&mut trial, forecast.tick);
                let previous = std::mem::replace(&mut best, trial);
                if contact.finalist {
                    if let Some(previous_branch) = selected_branch.take() {
                        retain_finalist(best_rank, previous_branch.name, previous);
                    } else {
                        continuation = Some(previous);
                    }
                }
                best_rank = rank;
                selected = branch.name;
                if contact.finish_replan.is_some() {
                    selected_branch = Some(branch);
                }
            } else {
                if cached.is_some() && trial.tick < forecast.tick {
                    stats.forecast_reuses += 1;
                    stats.forecast_ticks_saved += forecast.tick - trial.tick;
                }
                if contact.finalist && cached.is_none() && meets_floor {
                    retain_finalist(rank, branch.name, trial);
                }
            }
        };
        let mut alternatives = Vec::new();
        let mut considered = 0;
        for (index, mut branch) in choices.into_iter().enumerate() {
            let start = current.take().unwrap_or_else(&mut forks);
            if branch.name == "base" {
                branch.name = "stop-opening";
            }
            let (mut trial, effects) =
                contact_rollout(start, &branch, allied, cutoff, opening.before_fire);
            if let Some(((scout, base), control)) =
                shortlist.filter(|_| branch.name != "stop-opening")
            {
                advance_forecast(&mut trial, score_tick);
                let short = summarize(&trial, allied);
                let mut scores = base.scores;
                scores[0] = short.outcome.score;
                let trace = ApproachTrace {
                    scores,
                    fields: features(&branch, short, control, &effects),
                };
                let rank = approach_rank(base, &trace, tick, &scout.weights);
                alternatives.push((rank, index, branch, trial, effects));
                alternatives
                    .sort_by(|left, right| right.0.total_cmp(&left.0).then(left.1.cmp(&right.1)));
                alternatives.truncate(scout.limit);
                considered += 1;
            } else {
                rank_full(branch, trial, effects);
            }
        }
        let pruned = considered - alternatives.len();
        alternatives.sort_by_key(|(_, index, _, _, _)| *index);
        for (_, _, branch, trial, effects) in alternatives {
            rank_full(branch, trial, effects);
        }
        stats.forecast_pruned = skipped_initial + pruned;
        stats.forecast_expanded = expanded || priority_expanded;
        if let (Some(branch), Some(limit)) = (selected_branch, contact.finish_replan) {
            if cutoff < end && end - cutoff <= limit {
                drop(forks);
                (best, stats.finish) =
                    replan_finish(best, allied, cutoff, end, contact, model, |deadline| {
                        let prefix = replay_prefix(origin(), first, allied, opening.executed, tick);
                        let (mut advanced, _) = run_branch(prefix, &branch, allied, cutoff);
                        advance_forecast(&mut advanced, deadline);
                        advanced
                    });
                if contact.finalist {
                    let mut incumbent = assess_match(&best, allied).win;
                    let alternatives = continuation
                        .map(|world| ("continue-opening", world))
                        .into_iter()
                        .chain(finalist.map(|(_, name, world)| (name, world)));
                    for (name, mut trial) in alternatives {
                        if incumbent > 0 {
                            break;
                        }
                        stats.finalist_checked += 1;
                        advance_forecast(&mut trial, end);
                        let challenger = assess_match(&trial, allied).win;
                        if challenger > incumbent {
                            best = trial;
                            selected = name;
                            incumbent = challenger;
                            stats.finish = FinishDecision::default();
                            stats.finalist_used = true;
                        }
                    }
                    if incumbent <= 0 && contact.finalist_late && opening.executed < opening.planned
                    {
                        let continued = run_branch(origin(), first, allied, opening.planned).0;
                        let late_options = ContactOptions {
                            finalist: false,
                            finalist_late: false,
                            ..contact
                        };
                        let (mut trial, late, _) = replan_after_opening(
                            continued,
                            first,
                            allied,
                            (opening.planned, end),
                            late_options,
                            origin,
                            model,
                        );
                        advance_forecast(&mut trial, end);
                        stats.finalist_checked += 1;
                        if assess_match(&trial, allied).win > incumbent {
                            best = trial;
                            selected = "continue-opening";
                            stats.finish = late.finish;
                            stats.finalist_used = true;
                            stats.finalist_late_plan = late.selected;
                        }
                    }
                }
            }
        }
        stats.selected = selected;
        stats.changed = selected != "continue-opening";
        stats.opening_decision = match selected {
            "continue-opening" => "continue",
            "stop-opening" => "stop",
            _ => "replace",
        };
        return (best, stats);
    }
    let (world, selected, _) = search_phase(
        world,
        choices,
        allied,
        (cutoff, cutoff),
        &Ranking::Short,
        OpeningTrace::default(),
        &mut forks,
    );
    stats.changed = selected.plan.strategy != Strategy::Base;
    stats.selected = selected.name;
    (world, stats)
}

fn replan_finish(
    mut world: BlastRange,
    allied: bool,
    opening_end: u32,
    end: u32,
    options: ContactOptions,
    model: &Tuning,
    mut replay: impl FnMut(u32) -> BlastRange,
) -> (BlastRange, FinishDecision) {
    advance_forecast(&mut world, end);
    let control = assess_match(&world, allied);
    let mut decision = FinishDecision::default();
    if control.win > 0 {
        return (world, decision);
    }
    let mut start = replay(opening_end);
    let Some(observation) = advance_to_contact(&mut start, end) else {
        return (world, decision);
    };
    let tick = start.tick;
    decision.tick = tick;
    let checkpoint = start.snapshot();
    let Some((mut forks, _)) = verified_contact_forks(&checkpoint, || replay(tick)) else {
        return (world, decision);
    };
    let mut choices = finish_choices(&start, &observation, allied, model, end, options);
    if let Some(weights) = options.finish_first_win {
        weights.order(&mut choices[1..]);
    }
    let sample = options
        .record_finish
        .then(|| context::finish_sampler(&start, &observation, allied, end, &choices));
    if let Some(sample) = &sample {
        decision.samples.push(sample("base", control, false));
    }
    let cutoff = tick.saturating_add(options.duration).min(end);
    let mut best = control;
    decision.plan = "base";
    decision.skipped = visit_finish_trials(
        start,
        &choices,
        allied,
        cutoff,
        end,
        control,
        &mut forks,
        |branch, outcome, trial| {
            if let Some(sample) = &sample {
                decision
                    .samples
                    .push(sample(branch.name, outcome, trial.is_none()));
            }
            if outcome.win > control.win && (outcome.win, outcome.score) > (best.win, best.score) {
                if let Some(trial) = trial {
                    best = outcome;
                    world = trial;
                    decision.plan = branch.name;
                    return options.finish_first_win.is_some() && best.win > 0;
                }
            }
            false
        },
    );
    (world, decision)
}

fn finish_choices(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
    end: u32,
    options: ContactOptions,
) -> Vec<Branch> {
    let contact = ContactOptions {
        close_only: false,
        ..options
    };
    let mut choices = contact_choices(world, observation, allied, model, end, contact, false);
    if options.finish_retreat {
        append_reload_retreat(&mut choices, world, observation, allied, model);
    }
    if options.finish_targets {
        append_target_branches(&mut choices, world, observation, allied);
        append_finish_damaged(&mut choices, world, observation, allied);
    }
    choices
}

fn append_finish_damaged(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let shooters = observation
        .units
        .iter()
        .filter(|actor| actor.allied == allied && actor.armed && actor.alive);
    let (low, high) = observation
        .units
        .iter()
        .filter(|target| target.allied != allied && target.armed && target.alive)
        .filter(|target| {
            shooters
                .clone()
                .any(|actor| fire_line(world, actor, height(world, actor), target))
        })
        .map(|target| damage_percent(world, target.id))
        .fold((100, 0), |(low, high), damage| {
            (low.min(damage), high.max(damage))
        });
    if high.saturating_sub(low) >= 5 {
        choices.push(Branch {
            name: "finish-damaged",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features: choices[0].plan.features,
                targeting: Targeting::FinishDamaged,
                move_while_reloading: false,
            },
        });
    }
}

fn append_reload_retreat(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let orders = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let waypoints =
        contact_waypoints_with_pattern(world, observation, &orders, WaypointPattern::Retreat);
    if let Some(waypoint) = waypoints.iter().min_by_key(|route| {
        (
            Reverse(route.incoming - route.incoming_after),
            route.incoming_after,
            Reverse(route.reload),
            route.step.unsigned_abs(),
            route.actor,
        )
    }) {
        choices.push(Branch {
            name: "reload-retreat",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: vec![Route {
                    actor: waypoint.actor,
                    point: waypoint.point,
                    exposed: waypoint.incoming_after,
                    travel: dist_euclid(observation.units[waypoint.actor].position, waypoint.point),
                    shot: false,
                }],
                features: choices[0].plan.features,
                targeting: Targeting::Autonomous,
                move_while_reloading: true,
            },
        });
    }
}

fn visit_finish_trials(
    start: BlastRange,
    choices: &[Branch],
    allied: bool,
    cutoff: u32,
    end: u32,
    control: MatchOutcome,
    forks: &mut impl FnMut() -> BlastRange,
    mut visit: impl FnMut(&Branch, MatchOutcome, Option<BlastRange>) -> bool,
) -> usize {
    let mut choice_start = Some(start);
    let mut forecasted = vec![(AcceptedOrders::new(), control)];
    for (index, branch) in choices.iter().enumerate().skip(1) {
        let start = choice_start.take().unwrap_or_else(&mut *forks);
        let (mut trial, effects) = contact_rollout(start, branch, allied, cutoff, true);
        let cached = effects.orders.as_ref().and_then(|orders| {
            forecasted
                .iter()
                .find(|(history, _)| orders == history)
                .map(|(_, outcome)| *outcome)
        });
        let stop = if let Some(outcome) = cached {
            visit(branch, outcome, None)
        } else {
            advance_forecast(&mut trial, end);
            let outcome = assess_match(&trial, allied);
            if let Some(orders) = effects.orders {
                forecasted.push((orders, outcome));
            }
            visit(branch, outcome, Some(trial))
        };
        if stop {
            return choices.len() - index - 1;
        }
    }
    0
}

fn replay_prefix(
    world: BlastRange,
    branch: &Branch,
    allied: bool,
    opening_end: u32,
    tick: u32,
) -> BlastRange {
    let (mut world, _) = run_branch(world, branch, allied, opening_end);
    while world.tick < tick && both_sides_armed(&world) {
        world.step();
    }
    world
}

fn resume_late(
    mut world: BlastRange,
    first: &Branch,
    allied: bool,
    cutoff: u32,
    end: u32,
    contact: ContactOptions,
    origin: &mut impl FnMut() -> BlastRange,
    model: &Tuning,
) -> (BlastRange, Replan, u32) {
    if first.plan.strategy == Strategy::Base
        && first.opening_policy.is_none()
        && world.tick <= cutoff
    {
        advance_forecast(&mut world, cutoff);
    } else {
        world = run_branch(origin(), first, allied, cutoff).0;
    }
    replan_after_opening(world, first, allied, (cutoff, end), contact, origin, model)
}

fn replan_after_opening(
    world: BlastRange,
    first: &Branch,
    allied: bool,
    (cutoff, end): (u32, u32),
    contact: ContactOptions,
    origin: &mut impl FnMut() -> BlastRange,
    model: &Tuning,
) -> (BlastRange, Replan, u32) {
    let opening_end = world.tick;
    let later = ContactOptions {
        joint: false,
        ..contact
    };
    let opening = OpeningWindow {
        executed: opening_end,
        planned: cutoff,
        continuation: None,
        before_fire: false,
    };
    let (mut world, mut stats) = replan(world, first, allied, opening, end, later, origin, model);
    if contact.finish_continuation
        && opening_end < end
        && contact
            .finish_replan
            .is_some_and(|limit| end - opening_end <= limit)
    {
        (world, stats.finish) = replan_finish(
            world,
            allied,
            opening_end,
            end,
            contact,
            model,
            |deadline| replay_prefix(origin(), first, allied, cutoff, deadline),
        );
    }
    (world, stats, opening_end)
}

fn verified_contact_forks<'a>(
    checkpoint: &'a [u8],
    mut rebuild: impl FnMut() -> BlastRange + 'a,
) -> Option<(impl FnMut() -> BlastRange + 'a, bool)> {
    let restore = move || {
        BlastRange::restore(config(), checkpoint).map(|mut restored| {
            restored.set_physics_workers(1);
            restored
        })
    };
    let restored = restore().filter(|world| world.snapshot() == checkpoint);
    let rebuilt = restored.is_none();
    let mut initial = Some(if let Some(world) = restored {
        world
    } else {
        let world = rebuild();
        if world.snapshot() != checkpoint {
            return None;
        }
        world
    });
    Some((
        move || {
            initial.take().unwrap_or_else(|| {
                if rebuilt {
                    rebuild()
                } else {
                    restore().expect("verified contact checkpoint")
                }
            })
        },
        rebuilt,
    ))
}

struct ContactTrial {
    short: ShortOutcome,
    later_scores: Vec<f64>,
    full: MatchOutcome,
}

#[derive(Clone, Copy)]
struct ContactTrialOptions<'a> {
    contact: ContactOptions,
    alternatives: OpeningAlternatives,
    prefilter: Option<(context::OpeningScout, u32)>,
    group_durations: bool,
    initial_context: bool,
    score_after: &'a [u32],
}

fn write_contact_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    horizon: u32,
    options: ContactTrialOptions<'_>,
) -> String {
    let mut origin = || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
    let opening = origin();
    let observation = opening
        .enemy_ai_observation()
        .expect("contact trial opening");
    let contact = scope_contact(options.contact, &opening, &observation, allied);
    let end = opening.tick.saturating_add(arena.ticks);
    let mut choices = opening_branches(
        &opening,
        &observation,
        allied,
        arena.ticks,
        model,
        options.alternatives,
    );
    if let Some((scout, margin)) = options
        .prefilter
        .filter(|(scout, _)| options.group_durations || choices.len() > scout.limit + 1)
    {
        let context = context::Features::new(&opening, &observation, allied, end);
        scout.retain_initial(&mut choices, &context, margin, options.group_durations);
    }
    let opening_cutoff = opening.tick.saturating_add(horizon).min(end);
    let (world, first, effects) = search_phase(
        opening,
        choices,
        allied,
        (opening_cutoff, opening_cutoff),
        &Ranking::Short,
        OpeningTrace {
            first_fire: contact.opening_fire(),
            ..OpeningTrace::default()
        },
        &mut origin,
    );
    let (mut world, mut opening) = prepare_replan(
        (world, effects),
        &first,
        allied,
        opening_cutoff,
        contact,
        &mut origin,
    );
    let opening_end = opening.executed;
    let observation = replan_observation(&mut world, end, opening.before_fire);
    let side = if allied { "Allied" } else { "Enemy" };
    let mut text = String::new();
    let mut branch_set = observation
        .as_ref()
        .map(|obs| {
            contact_choices(
                &world,
                obs,
                allied,
                model,
                end,
                contact,
                opening.before_fire,
            )
        })
        .unwrap_or_else(|| vec![base_contact_branch([0; super::INPUTS])]);
    let tick = world.tick;
    let cutoff = tick.saturating_add(contact.duration).min(end);
    let compared = observation
        .is_some()
        .then(|| {
            continuation_score_tick(
                tick,
                cutoff,
                opening_cutoff,
                end,
                contact,
                opening.before_fire,
            )
        })
        .flatten();
    let score_tick = compared.unwrap_or(cutoff);
    if compared.is_some() {
        branch_set[0].name = "stop-opening";
        branch_set.insert(0, base_contact_branch(branch_set[0].plan.features));
    }
    let initial_context: Vec<_> = if options.initial_context {
        let context = observation
            .as_ref()
            .map(|obs| context::Features::new(&world, obs, allied, end));
        branch_set
            .iter()
            .map(|branch| {
                let plan = if compared.is_some() && branch.name == "base" {
                    &first
                } else {
                    branch
                };
                context
                    .as_ref()
                    .map_or([0; context::INPUTS], |features| features.branch(plan))
            })
            .collect()
    } else {
        Vec::new()
    };
    let checkpoint = world.snapshot();
    let mut forks = (branch_set.len() > 1)
        .then(|| {
            verified_contact_forks(&checkpoint, || {
                replay_prefix(origin(), &first, allied, opening_end, tick)
            })
        })
        .flatten();
    let mut world = Some(world);
    let mut baseline = None;
    let mut trials: Vec<(AcceptedOrders, ContactTrial)> = Vec::new();
    for (branch_index, branch) in branch_set.into_iter().enumerate() {
        let continued = compared.is_some() && branch.name == "base";
        let (mut state, mut effects) = if continued {
            opening
                .continuation
                .take()
                .filter(|(state, _)| state.tick <= score_tick)
                .unwrap_or_else(|| {
                    let mut reference_origin =
                        || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
                    continued_opening(
                        &mut reference_origin,
                        &first,
                        allied,
                        opening_cutoff,
                        score_tick,
                    )
                })
        } else {
            let state = match world.take() {
                Some(world) => world,
                None => {
                    let Some((fork, _)) = forks.as_mut() else {
                        break;
                    };
                    fork()
                }
            };
            contact_rollout(state, &branch, allied, cutoff, opening.before_fire)
        };
        let saved = effects
            .orders
            .as_ref()
            .and_then(|orders| trials.iter().position(|(history, _)| history == orders));
        let measured = saved.is_none().then(|| {
            advance_forecast(&mut state, score_tick);
            let short = summarize(&state, allied);
            let later_scores = options.score_after
                .iter()
                .map(|&extra| {
                    advance_forecast(&mut state, score_tick.saturating_add(extra).min(end));
                    assess_match(&state, allied).score
                })
                .collect();
            let terminal = if (contact.keep_late || continued)
                && opening_end < opening_cutoff
                && observation.is_some()
                && branch.name == "base"
            {
                let mut later_origin =
                    || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
                resume_late(
                    state,
                    &first,
                    allied,
                    opening_cutoff,
                    end,
                    contact,
                    &mut later_origin,
                    model,
                )
                .0
            } else {
                state
            };
            ContactTrial {
                short,
                later_scores,
                full: finish_contact_world(terminal, end, allied),
            }
        });
        let result = saved.map_or_else(|| measured.as_ref().unwrap(), |index| &trials[index].1);
        let short = result.short;
        let full = result.full;
        let baseline = *baseline.get_or_insert(short);
        let delta = short.outcome.score - baseline.outcome.score;
        let features = features(&branch, short, baseline, &effects);
        write!(
            text,
            "{}\t{side}\t{}\t{:?}\t{:.6}\t{:.6}\t{}\t{:.6}\t{}\t{}\t{tick}\t{}\t{opening_end}\t{}\t{}\t{score_tick}",
            arena.name,
            branch.name,
            features,
            short.outcome.score,
            delta,
            full.win,
            full.score,
            first.name,
            u8::from(observation.is_some()),
            effects.ticks,
            effects.attacks,
            effects.moves,
        )
        .unwrap();
        for later in &result.later_scores {
            write!(text, "\t{later:.6}").unwrap();
        }
        if let Some(features) = initial_context.get(branch_index) {
            write!(text, "\t{features:?}").unwrap();
        }
        text.push('\n');
        if let (Some(orders), Some(measured)) = (effects.orders.take(), measured) {
            trials.push((orders, measured));
        }
    }
    text
}

pub(in super::super) fn probe_replan(args: &[String]) {
    let output = args.get(3).expect("contact search trials TSV");
    let (arenas, model, horizon) = arenas_and_model(args, 0, Split::Train);
    let flags = args.get(8..).unwrap_or_default();
    let contact = parse_contact_options(flags).expect("contact trial horizon --replan");
    let alternatives = OpeningAlternatives::parse(flags);
    let opponent = opponent_model(flags);
    if let Some(pair) = flags.windows(2).find(|pair| pair[0] == "--after-opening") {
        let ticks = flags
            .windows(2)
            .find(|pair| pair[0] == "--recovery-ticks")
            .expect("--after-opening requires --recovery-ticks");
        let mut ticks: Vec<u32> = ticks[1]
            .split(',')
            .map(|tick| tick.parse().expect("recovery tick"))
            .collect();
        ticks.sort_unstable();
        ticks.dedup();
        assert!(
            ticks[0] >= horizon,
            "recovery ticks must follow the opening"
        );
        context::export_opening_recovery(
            output,
            &arenas,
            &model,
            &opponent,
            contact,
            (&pair[1], horizon, alternatives),
            &ticks,
        );
        return;
    }
    if let Some(pair) = flags.windows(2).find(|pair| pair[0] == "--context-from") {
        context::export(output, &pair[1], &arenas, &model, &opponent, (contact, alternatives));
        return;
    }
    if let Some(pair) = flags
        .windows(2)
        .find(|pair| pair[0] == "--finish-trials-from")
    {
        let limit = flags
            .windows(2)
            .find(|pair| pair[0] == "--finish-trial-limit")
            .map_or(1, |pair| {
                pair[1].parse().expect("number of eligible early plans")
            });
        assert!(limit > 0);
        context::export_finish_trials(
            output, &pair[1], &arenas, &model, &opponent, (contact, alternatives), limit,
        );
        return;
    }
    let mut score_after: Vec<u32> = flags
        .windows(2)
        .find(|pair| pair[0] == "--score-after")
        .map_or_else(Vec::new, |pair| {
            pair[1]
                .split(',')
                .map(|value| value.parse().expect("score offsets"))
                .collect()
        });
    score_after.sort_unstable();
    score_after.dedup();
    assert!(model.is_active() && horizon > 0);
    let probe_options = ContactTrialOptions {
        contact,
        alternatives,
        prefilter: opening_prefilter(flags),
        group_durations: flags.iter().any(|arg| arg == "--opening-duration-groups"),
        initial_context: flags.iter().any(|arg| arg == "--contact-context"),
        score_after: &score_after,
    };
    assert!(
        !probe_options.group_durations || probe_options.prefilter.is_some(),
        "--opening-duration-groups requires --opening-prefilter"
    );
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let rows: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            write_contact_trials(
                arena,
                &model,
                &opponent,
                *allied,
                horizon,
                probe_options,
            )
        })
        .collect();
    let mut report = String::from("arena\tside\tplan\tfeatures\tshort_score\tshort_delta\twin\tscore\topening\tcontact\tphase_tick\tedited_ticks\topening_end\tattacks\tmoves\tscore_at");
    for offset in &score_after {
        write!(report, "\tscore_after_{offset}").unwrap();
    }
    if probe_options.initial_context {
        report.push_str("\tinitial_features");
    }
    report.push('\n');
    for row in rows {
        report.push_str(&row);
    }
    let count = report.lines().count() - 1;
    fs::write(output, report).expect("write contact trial report");
    println!("CONTACT_TRIALS {count} {}", jobs.len());
}

fn read_approach_weights(path: &str) -> [i32; APPROACH_INPUTS] {
    let text = fs::read_to_string(path).expect("read approach weights");
    let weights = parse_vec(text.trim());
    assert!(weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)));
    weights.try_into().expect("37 approach coefficients")
}

fn scout_args<'a>(flags: &'a [String], flag: &str) -> Option<(&'a str, usize)> {
    let index = flags.iter().position(|arg| arg == flag)?;
    let path = flags.get(index + 1).expect("opening shortlist weights");
    let limit = flags
        .get(index + 2)
        .expect("opening shortlist size")
        .parse()
        .expect("opening shortlist size");
    Some((path, limit))
}

fn opening_prefilter(flags: &[String]) -> Option<(context::OpeningScout, u32)> {
    let margin = flags
        .iter()
        .position(|arg| arg == "--opening-prefilter-margin")
        .map(|index| {
            flags
                .get(index + 1)
                .expect("opening prefilter margin")
                .parse()
                .expect("unsigned opening prefilter margin")
        });
    let scout = scout_args(flags, "--opening-prefilter")
        .map(|(path, limit)| (context::OpeningScout::initial(path, limit), margin.unwrap_or(0)));
    assert!(
        margin.is_none() || scout.is_some(),
        "--opening-prefilter-margin requires --opening-prefilter"
    );
    scout
}

fn parse_contact_options(flags: &[String]) -> Option<ContactOptions> {
    let duration = flags
        .windows(2)
        .find(|pair| pair[0] == "--replan")
        .map(|pair| pair[1].parse::<u32>().expect("second forecast ticks"));
    let close_only = flags.iter().any(|arg| arg == "--replan-close-fire");
    let on_fire = close_only || flags.iter().any(|arg| arg == "--replan-on-fire");
    let approach_lead: Option<u32> = flags
        .windows(2)
        .find(|pair| pair[0] == "--replan-lead")
        .map(|pair| pair[1].parse().expect("lead in decision intervals"));
    let approach_own_fire = flags.iter().any(|arg| arg == "--replan-lead-own");
    let approach_focus = flags.iter().any(|arg| arg == "--approach-focus");
    let approach_covered = flags.iter().any(|arg| arg == "--approach-covered");
    let approach_response = flags
        .iter()
        .position(|arg| arg == "--approach-response")
        .map(|index| {
            let weights = flags.get(index + 1).expect("approach response weights");
            let limit = flags
                .get(index + 2)
                .expect("approach response shortlist size")
                .parse()
                .expect("approach response shortlist size");
            context::OpeningScout::initial(weights, limit)
        });
    let approach_weights = flags
        .windows(2)
        .find(|pair| pair[0] == "--approach-weights")
        .map(|pair| read_approach_weights(&pair[1]));
    let approach_min_physical_gain = flags
        .windows(2)
        .find(|pair| pair[0] == "--approach-min-physical-gain")
        .map(|pair| {
            pair[1]
                .parse()
                .expect("minimum physical gain for learned approach")
        });
    let expand_below = flags
        .windows(2)
        .find(|pair| pair[0] == "--approach-expand-below")
        .map(|pair| {
            pair[1]
                .parse()
                .expect("ending score for expanded approach search")
        });
    let approach_shortlist = flags
        .iter()
        .position(|arg| arg == "--approach-shortlist")
        .map(|index| {
            let weights =
                read_approach_weights(flags.get(index + 1).expect("shortlist weights file"));
            let limit = flags
                .get(index + 2)
                .expect("shortlist size")
                .parse()
                .expect("shortlist size");
            let horizons = APPROACH_SCORE_OFFSETS.len();
            assert!(
                weights[1..horizons]
                    .iter()
                    .chain(&weights[horizons + 1..2 * horizons])
                    .all(|&weight| weight == 0),
                "shortlist weights must exclude later scores"
            );
            assert!(
                approach_weights.is_some() && (1..=4).contains(&limit),
                "--approach-shortlist requires --approach-weights and a size from 1 to 4"
            );
            ApproachShortlist {
                weights,
                limit,
                expand_below,
            }
        });
    let contextual_priority = flags.iter().any(|arg| arg == "--contact-priority-context");
    let priority = flags
        .iter()
        .position(|arg| arg == "--contact-priority")
        .map(|index| {
            let file = flags.get(index + 1).expect("contact priority file");
            let limit = flags
                .get(index + 2)
                .expect("contact priority limit")
                .parse()
                .expect("contact priority limit");
            let expand = flags
                .get(index + 3)
                .expect("contact priority expansion score")
                .parse()
                .expect("contact priority expansion score");
            if contextual_priority {
                ContactPriority::Contextual {
                    scout: context::OpeningScout::initial(file, limit),
                    expand_below: expand,
                }
            } else {
                ContactPriority::Fixed(context::Priority::read(file, limit, expand))
            }
        });
    assert!(
        !contextual_priority || priority.is_some(),
        "--contact-priority-context requires --contact-priority"
    );
    let finish_replan: Option<u32> = flags
        .windows(2)
        .find(|pair| pair[0] == "--replan-finish")
        .map(|pair| {
            pair[1]
                .parse()
                .expect("maximum remaining ticks for finish replan")
        });
    let finish_continuation = flags
        .iter()
        .any(|arg| arg == "--replan-finish-continuation");
    let finalist_late = flags.iter().any(|arg| arg == "--contact-finalist-late");
    let finalist = finalist_late || flags.iter().any(|arg| arg == "--contact-finalist");
    let finish_retreat = flags.iter().any(|arg| arg == "--replan-finish-retreat");
    let finish_targets = flags.iter().any(|arg| arg == "--replan-finish-targets");
    let finish_first_win = flags
        .windows(2)
        .find(|pair| pair[0] == "--finish-first-win")
        .map(|pair| context::PlanWeights::read(&pair[1]));
    let keep_late = flags.iter().any(|arg| arg == "--keep-late-on-abstention");
    let compare_opening = flags
        .windows(2)
        .find(|pair| pair[0] == "--compare-opening")
        .map(|pair| pair[1].parse::<u32>().expect("comparison forecast ticks"));
    let cover_pair = flags.iter().any(|arg| arg == "--contact-cover-pair");
    let joint = cover_pair || flags.iter().any(|arg| arg == "--contact-joint");
    let aim_commit = flags.iter().any(|arg| arg == "--aim-commit");
    let joint_targets = flags.iter().any(|arg| arg == "--replan-joint-targets");
    assert!(
        duration.is_none_or(|ticks| ticks > 0),
        "positive second forecast ticks required"
    );
    assert!(
        duration.is_some() || !(on_fire || joint || approach_lead.is_some()),
        "additional contact modes require --replan"
    );
    assert!(
        !(keep_late || compare_opening.is_some()) || on_fire || approach_lead.is_some(),
        "opening continuation requires a first-fire mode"
    );
    assert!(
        approach_lead.is_none_or(|lead| lead > 0)
            && (approach_lead.is_none() || compare_opening.is_some()),
        "positive --replan-lead and --compare-opening required for planning before first fire"
    );
    assert!(
        !approach_focus || approach_lead.is_some(),
        "--approach-focus requires --replan-lead"
    );
    assert!(
        !approach_own_fire || approach_lead.is_some(),
        "--replan-lead-own requires --replan-lead"
    );
    assert!(
        !approach_covered || approach_lead.is_some(),
        "--approach-covered requires --replan-lead"
    );
    assert!(
        approach_response.is_none() || approach_lead.is_some(),
        "--approach-response requires --replan-lead"
    );
    assert!(
        approach_weights.is_none() || (approach_lead.is_some() && compare_opening == Some(0)),
        "--approach-weights requires --replan-lead and --compare-opening 0"
    );
    assert!(
        approach_min_physical_gain.is_none() || approach_weights.is_some(),
        "--approach-min-physical-gain requires --approach-weights"
    );
    assert!(
        expand_below.is_none() || approach_shortlist.is_some(),
        "--approach-expand-below requires --approach-shortlist"
    );
    assert!(
        priority.is_none() || (compare_opening.is_some() && approach_weights.is_none()),
        "--contact-priority requires --compare-opening with physical scoring"
    );
    assert!(
        finish_replan.is_none_or(|limit| limit > 0)
            && (finish_replan.is_none() || compare_opening.is_some()),
        "--replan-finish requires a positive horizon and --compare-opening"
    );
    assert!(
        !finish_continuation || finish_replan.is_some(),
        "--replan-finish-continuation requires --replan-finish"
    );
    assert!(
        !finalist || (duration.is_some() && finish_replan.is_some()),
        "--contact-finalist requires --replan and --replan-finish"
    );
    assert!(
        finish_first_win.is_none() || (duration.is_some() && finish_replan.is_some()),
        "--finish-first-win requires --replan and --replan-finish"
    );
    duration.map(|duration| ContactOptions {
        duration,
        on_fire,
        close_only,
        approach_lead,
        approach_own_fire,
        approach_focus,
        approach_covered,
        approach_response,
        response_model_threat: flags
            .iter()
            .any(|arg| arg == "--opening-response-model-threat"),
        approach_weights,
        approach_shortlist,
        approach_min_physical_gain,
        priority,
        finish_replan,
        finalist,
        finalist_late,
        finish_continuation,
        finish_retreat,
        finish_targets,
        finish_first_win,
        record_finish: false,
        keep_late,
        compare_opening,
        joint,
        cover_pair,
        aim_commit,
        joint_targets,
    })
}

pub(in super::super) fn benchmark_search(args: &[String]) {
    let policy = args.get(3).expect("short or plan search coefficients");
    let output = args.get(4).expect("plan search CSV");
    let (arenas, model, horizon, start_flags) = if matches!(
        args.get(5).map(String::as_str),
        Some("--laboratory" | "--arc-variants")
    ) {
        let path = args.get(2).expect("laboratory model RON");
        let (arenas, horizon_arg) = if args[5] == "--arc-variants" {
            let (seed, variants) = procedural_budget(args, 6);
            (arc_variants(seed, variants), 8)
        } else {
            (laboratory_arenas(None), 6)
        };
        let horizon = args
            .get(horizon_arg)
            .expect("laboratory forecast ticks")
            .parse()
            .expect("unsigned horizon");
        let model = Arc::new(
            Tuning::from_ron(&fs::read_to_string(path).expect("read model")).expect("parse model"),
        );
        (arenas, model, horizon, horizon_arg + 1)
    } else {
        let (arenas, model, horizon) = arenas_and_model(args, 1, Split::Holdout);
        (arenas, model, horizon, 9)
    };
    assert!(model.is_active() && horizon > 0);
    let flags = args.get(start_flags..).unwrap_or_default();
    let opening_only = flags.iter().any(|arg| arg == "--opening-only");
    let mut contact = parse_contact_options(flags);
    for finish_flag in ["--replan-finish-retreat", "--replan-finish-targets"] {
        assert!(
            !flags.iter().any(|arg| arg == finish_flag)
                || contact.is_some_and(|options| options.finish_replan.is_some()),
            "{finish_flag} requires --replan-finish"
        );
    }
    let finish_label_report = flags
        .windows(2)
        .find(|pair| pair[0] == "--finish-label-report")
        .map(|pair| &pair[1]);
    if finish_label_report.is_some() {
        let contact = contact
            .as_mut()
            .filter(|options| options.finish_replan.is_some())
            .expect("--finish-label-report requires --replan-finish");
        contact.record_finish = true;
    }
    let scout_args = |flag: &str| scout_args(flags, flag);
    let opening_prefilter = opening_prefilter(flags);
    let opening_prefilter_widen = flags
        .windows(2)
        .find(|pair| pair[0] == "--opening-prefilter-widen")
        .map_or(0, |pair| {
            let count = pair[1].parse().expect("additional opening forecasts");
            assert!((1..=4).contains(&count), "opening widening allows from 1 to 4 extra forecasts");
            count
        });
    let fire_recovery_label_report = flags
        .windows(2)
        .find(|pair| pair[0] == "--fire-recovery-label-report")
        .map(|pair| &pair[1]);
    let incoming_only = flags.iter().any(|arg| arg == "--recover-incoming");
    let fire_recovery = scout_args("--recover-after-fire").map(|(path, limit)| {
        assert!(
            contact.is_some_and(|options| incoming_only || options.approach_lead.is_some())
                && (1..=8).contains(&limit),
            "--recover-after-fire requires --replan-lead or --replan with --recover-incoming, and a limit from 1 to 8"
        );
        FireRecoveryOptions {
            priority: context::PlanWeights::read(path),
            limit,
            record_trials: fire_recovery_label_report.is_some(),
            incoming_only,
            response_only: flags.iter().any(|arg| arg == "--recover-first-response"),
        }
    });
    assert!(
        fire_recovery_label_report.is_none() || fire_recovery.is_some(),
        "--fire-recovery-label-report requires --recover-after-fire"
    );
    assert!(
        !incoming_only || fire_recovery.is_some(),
        "--recover-incoming requires --recover-after-fire"
    );
    assert!(
        fire_recovery.is_some() || !flags.iter().any(|arg| arg == "--recover-first-response"),
        "--recover-first-response requires --recover-after-fire"
    );
    let terminal_settle = flags
        .windows(2)
        .find(|pair| pair[0] == "--opening-terminal-settle")
        .map_or(0, |pair| {
            pair[1].parse().expect("terminal retry forecast ticks")
        });
    let terrain_settle = flags
        .windows(2)
        .find(|pair| pair[0] == "--opening-terrain-settle")
        .map(|pair| pair[1].parse().expect("terrain retry forecast ticks"));
    let terminal_checks: Option<usize> = flags
        .windows(2)
        .find(|pair| pair[0] == "--opening-terminal-checks")
        .map(|pair| pair[1].parse().expect("terminal retry check count"));
    let terminal_stop_on_gain = flags
        .iter()
        .any(|arg| arg == "--opening-terminal-stop-on-gain");
    let terminal_adaptive = flags.iter().any(|arg| arg == "--opening-terminal-adaptive");
    let terrain_routes_only = flags
        .iter()
        .any(|arg| arg == "--opening-terrain-routes-only");
    let options = SearchOptions {
        contact,
        settle_blocked_ticks: flags
            .windows(2)
            .find(|pair| pair[0] == "--settle-blocked")
            .map_or(0, |pair| pair[1].parse().expect("blocked forecast ticks")),
        settle_fired_ticks: flags
            .windows(2)
            .find(|pair| pair[0] == "--settle-fired")
            .map_or(0, |pair| pair[1].parse().expect("contact forecast ticks")),
        settle_on_abstention: flags.iter().any(|arg| arg == "--settle-on-abstention"),
        rules_opening: flags.iter().any(|arg| arg == "--rules-opening"),
        cover_confirm_ticks: flags
            .windows(2)
            .find(|pair| pair[0] == "--cover-confirm")
            .map_or(0, |pair| pair[1].parse().expect("cover confirmation ticks")),
        opening_scout: scout_args("--opening-shortlist")
            .map(|(path, limit)| context::OpeningScout::read(path, limit)),
        opening_prefilter,
        opening_prefilter_widen,
        group_opening_durations: flags.iter().any(|arg| arg == "--opening-duration-groups"),
        compare_settled_contact: flags.iter().any(|flag| flag == "--settle-contact-compare"),
        opening_retry: flags.iter().any(|arg| arg == "--opening-retry"),
        opening_retry_ranked: flags.iter().any(|arg| arg == "--opening-retry-ranked"),
        opening_pruned_retry: flags.iter().any(|arg| arg == "--opening-pruned-retry"),
        opening_pruned_retry_early: flags
            .iter()
            .any(|arg| arg == "--opening-pruned-retry-early"),
        recover_routes: flags.iter().any(|arg| arg == "--opening-recover-routes"),
        terminal_retry: scout_args("--opening-terminal-retry").map(|(path, limit)| {
            let checks = terminal_checks.unwrap_or(limit);
            assert!(
                (1..=limit).contains(&checks),
                "--opening-terminal-checks must be between 1 and the terminal retry limit"
            );
            TerminalRetryOptions {
                scout: context::OpeningScout::initial(path, limit),
                checks,
                settle: terminal_settle,
                scope: if flags.iter().any(|arg| arg == "--opening-terminal-response") {
                    TerminalScope::Response
                } else {
                    TerminalScope::General
                },
                adaptive: terminal_adaptive,
                stop_on_gain: terminal_stop_on_gain,
                listed_only: flags.iter().any(|arg| arg == "--opening-terminal-listed"),
            }
        }),
        terrain_fallback: scout_args("--opening-terrain-fallback").map(|(path, limit)| {
            TerminalRetryOptions {
                scout: context::OpeningScout::initial(path, limit),
                checks: limit,
                settle: terrain_settle.unwrap_or(terminal_settle),
                scope: if terrain_routes_only {
                    TerminalScope::Terrain
                } else {
                    TerminalScope::General
                },
                adaptive: false,
                stop_on_gain: terminal_stop_on_gain,
                listed_only: false,
            }
        }),
        assignment_retry: scout_args("--opening-assignment-retry").map(|(path, limit)| {
            TerminalRetryOptions {
                scout: context::OpeningScout::initial(path, limit),
                checks: limit,
                settle: terminal_settle,
                scope: TerminalScope::Assignment,
                adaptive: false,
                stop_on_gain: false,
                listed_only: false,
            }
        }),
        fire_recovery,
        alternatives: OpeningAlternatives::parse(flags),
    };
    let phase_report = flags
        .windows(2)
        .find(|pair| pair[0] == "--phase-report")
        .map(|pair| &pair[1]);
    assert!(
        policy == "short"
            || (contact.is_none()
                && options.settle_blocked_ticks == 0
                && options.settle_fired_ticks == 0
                && !options.rules_opening
                && options.opening_prefilter.is_none()
                && !options.alternatives.priority_targets
                && !options.alternatives.screen_plans
                && !options.alternatives.volley_plans
                && !options.alternatives.aim_commit
                && !options.alternatives.opening_pairs
                && !options.alternatives.cover_commit
                && !options.alternatives.assigned_salvo
                && !options.alternatives.projectile_evasion
                && !options.alternatives.battery_commit
                && !options.alternatives.brief_orders
                && !options.alternatives.salvo_screen
                && !options.alternatives.pressure_lock
                && !options.alternatives.pressure_advance
                && !options.alternatives.anchor_pair
                && !options.alternatives.aim_spread
                && !options.alternatives.flank_aim
                && !options.alternatives.disengage
                && !options.alternatives.intercept),
        "additional searches require short ranking"
    );
    assert!(
        !options.settle_on_abstention || options.settle_blocked_ticks > 0,
        "settling after abstention requires --settle-blocked"
    );
    assert!(
        options.cover_confirm_ticks == 0 || options.alternatives.cover_commit,
        "--cover-confirm requires --opening-cover-commit"
    );
    assert!(
        options.opening_scout.is_none()
            || options.settle_on_abstention
            || options.settle_fired_ticks > 0,
        "--opening-shortlist requires a deferred opening forecast"
    );
    assert!(
        !options.compare_settled_contact
            || (options.contact.is_some() && options.settle_fired_ticks > 0),
        "--settle-contact-compare requires --replan and --settle-fired"
    );
    assert!(
        !options.opening_retry
            || (options.settle_fired_ticks > 0
                && (options.settle_blocked_ticks == 0 || options.settle_on_abstention)),
        "opening retry needs a conditional extended forecast"
    );
    assert!(
        !options.opening_retry_ranked
            || options.opening_retry && options.opening_prefilter.is_some(),
        "--opening-retry-ranked requires --opening-retry and --opening-prefilter"
    );
    assert!(
        !options.opening_pruned_retry || options.opening_prefilter.is_some(),
        "--opening-pruned-retry requires --opening-prefilter"
    );
    assert!(
        !options.group_opening_durations || options.opening_prefilter.is_some(),
        "--opening-duration-groups requires --opening-prefilter"
    );
    assert!(
        options.opening_prefilter_widen == 0
            || options.opening_prefilter.is_some() && !opening_only,
        "--opening-prefilter-widen requires --opening-prefilter and physical forecasts"
    );
    assert!(
        !options.opening_pruned_retry_early || options.opening_pruned_retry,
        "--opening-pruned-retry-early requires --opening-pruned-retry"
    );
    assert!(
        options.terminal_retry.is_some()
            || !flags.iter().any(|arg| arg == "--opening-terminal-response"),
        "--opening-terminal-response requires --opening-terminal-retry"
    );
    assert!(
        terminal_checks.is_none() || options.terminal_retry.is_some(),
        "--opening-terminal-checks requires --opening-terminal-retry"
    );
    assert!(
        options.terminal_retry.is_some()
            || !flags.iter().any(|arg| arg == "--opening-terminal-listed"),
        "--opening-terminal-listed requires --opening-terminal-retry"
    );
    assert!(
        !terminal_stop_on_gain || options.terminal_retry.is_some(),
        "--opening-terminal-stop-on-gain requires --opening-terminal-retry"
    );
    assert!(
        options.terrain_fallback.is_none()
            || options.terminal_retry.is_some_and(|retry| retry.scope == TerminalScope::Response),
        "--opening-terrain-fallback requires --opening-terminal-response and --opening-terminal-retry"
    );
    assert!(
        !terrain_routes_only || options.terrain_fallback.is_some(),
        "--opening-terrain-routes-only requires --opening-terrain-fallback"
    );
    assert!(
        terrain_settle.is_none() || options.terrain_fallback.is_some(),
        "--opening-terrain-settle requires --opening-terrain-fallback"
    );
    assert!(
        !terminal_adaptive || options.terminal_retry.is_some() && contact.is_some(),
        "--opening-terminal-adaptive requires --opening-terminal-retry and --replan"
    );
    let ranking = if policy == "short" {
        assert!(!opening_only, "opening-only ranking requires coefficients");
        Ranking::Short
    } else {
        let weights = parse_vec(
            fs::read_to_string(policy)
                .expect("read plan search weights")
                .trim(),
        );
        assert!(
            weights.len() == INPUTS && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w))
        );
        if opening_only {
            assert!(
                weights.iter().enumerate().all(|(i, &weight)| {
                    weight == 0 || i >= 18 || OPENING_FEATURES.contains(&i)
                }),
                "opening-only coefficients require observable inputs"
            );
            Ranking::Opening(weights)
        } else {
            Ranking::Model(weights)
        }
    };
    let opponent = opponent_model(flags);
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let results: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            search_match(
                arena, &model, &opponent, *allied, horizon, &ranking, options,
            )
        })
        .collect();
    let mut text = String::from(BATTLE_RESULT_HEADER);
    let mut selected = BTreeMap::<&str, usize>::new();
    let mut replans = [0; 4];
    let mut phases = String::new();
    let mut finish_labels = finish_label_report.map(|_| String::from(context::FINISH_TRIAL_HEADER));
    let mut fire_recovery_labels =
        fire_recovery_label_report.map(|_| String::from(context::FINISH_TRIAL_HEADER));
    let report_lead = contact
        .is_some_and(|options| options.approach_lead.is_some() || options.priority.is_some());
    let report_finish = contact.is_some_and(|options| options.finish_replan.is_some());
    let report_first_win = contact.is_some_and(|options| options.finish_first_win.is_some());
    let report_contact_finalist = contact.is_some_and(|options| options.finalist);
    let report_contact_finalist_late = contact.is_some_and(|options| options.finalist_late);
    let report_opening_reuse = flags.iter().any(|arg| arg == "--opening-reuse-report");
    let report_opening_late = flags.iter().any(|arg| arg == "--opening-late-report");
    if phase_report.is_some() {
        phases.push_str(
            "arena\tside\topening\tcontact\tphase_tick\tphase_plan\tfeatures\trebuilt\tskipped\tscore_tick\topening_end\tdeferred_from\topening_decision\tdecision_score_tick\tstop_gain",
        );
        if report_lead {
            phases
                .push_str("\tbefore_fire\tforecast_reuses\tforecast_ticks_saved\tforecast_pruned\tforecast_expanded");
        }
        if report_finish {
            phases.push_str("\tfinish_tick\tfinish_plan");
        }
        if report_first_win {
            phases.push_str("\tfinish_skipped");
        }
        if report_contact_finalist {
            phases.push_str("\tcontact_finalist_checked\tcontact_finalist_used");
        }
        if report_contact_finalist_late {
            phases.push_str("\tcontact_finalist_late_plan");
        }
        if report_opening_reuse {
            phases.push_str("\topening_reuses");
        }
        if report_opening_late {
            phases.push_str("\topening_late_checked\topening_late_pruned");
        }
        if options.opening_prefilter.is_some() {
            phases.push_str("\topening_initial_pruned");
        }
        if options.opening_prefilter_widen > 0 {
            phases.push_str("\topening_initial_widened");
        }
        if options.compare_settled_contact {
            phases.push_str("\topening_contact_checked\topening_contact_used");
        }
        if options.opening_retry {
            phases.push_str("\topening_retry_checked\topening_retry_used\topening_retry_reused");
        }
        if options.opening_retry_ranked {
            phases.push_str("\topening_retry_plan");
        }
        if options.opening_pruned_retry {
            phases.push_str(
                "\topening_pruned_reconsidered\topening_pruned_used\topening_pruned_equivalent",
            );
        }
        if options.fire_recovery.is_some() {
            phases.push_str("\tfire_recovery_checked\tfire_recovery_used\tfire_recovery_tick");
        }
        if options.recover_routes {
            phases.push_str("\topening_route_forecasts\topening_route_used");
        }
        if options.terminal_retry.is_some() || options.assignment_retry.is_some() {
            phases.push_str(
                "\topening_terminal_checked\topening_terminal_equivalent\topening_terminal_delayed\topening_terminal_used\topening_terminal_delayed_plans\topening_terminal_checked_plans",
            );
        }
        phases.push('\n');
    }
    for ((arena, allied), (result, branch, replan)) in jobs.iter().zip(results) {
        *selected.entry(branch).or_default() += 1;
        replans[0] += usize::from(replan.contact);
        replans[1] += usize::from(replan.changed);
        replans[2] += usize::from(replan.rebuilt);
        replans[3] += usize::from(replan.skipped);
        let side = if *allied { "Allied" } else { "Enemy" };
        if phase_report.is_some() {
            write!(
                phases,
                "{}\t{side}\t{branch}\t{}\t{}\t{}\t{:?}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.6}",
                arena.name,
                u8::from(replan.contact),
                replan.tick,
                replan.selected,
                replan.features,
                u8::from(replan.rebuilt),
                u8::from(replan.skipped),
                replan.score_tick,
                replan.opening_end,
                replan.deferred_from,
                replan.opening_decision,
                replan.decision_score_tick,
                replan.stop_gain,
            )
            .unwrap();
            if report_lead {
                write!(
                    phases,
                    "\t{}\t{}\t{}\t{}\t{}",
                    u8::from(replan.before_fire),
                    replan.forecast_reuses,
                    replan.forecast_ticks_saved,
                    replan.forecast_pruned,
                    u8::from(replan.forecast_expanded)
                )
                .unwrap();
            }
            if report_finish {
                write!(phases, "\t{}\t{}", replan.finish.tick, replan.finish.plan).unwrap();
            }
            if report_first_win {
                write!(phases, "\t{}", replan.finish.skipped).unwrap();
            }
            if report_contact_finalist {
                write!(
                    phases,
                    "\t{}\t{}",
                    replan.finalist_checked,
                    u8::from(replan.finalist_used)
                )
                .unwrap();
            }
            if report_contact_finalist_late {
                write!(phases, "\t{}", replan.finalist_late_plan).unwrap();
            }
            if report_opening_reuse {
                write!(phases, "\t{}", replan.opening_forecast.reused).unwrap();
            }
            if report_opening_late {
                write!(
                    phases,
                    "\t{}\t{}",
                    replan.opening_forecast.late_checked, replan.opening_forecast.late_pruned
                )
                .unwrap();
            }
            if options.opening_prefilter.is_some() {
                write!(phases, "\t{}", replan.opening_forecast.initial_pruned).unwrap();
            }
            if options.opening_prefilter_widen > 0 {
                write!(phases, "\t{}", replan.opening_forecast.initial_widened).unwrap();
            }
            if options.compare_settled_contact {
                write!(
                    phases,
                    "\t{}\t{}",
                    u8::from(replan.opening_forecast.contact_checked),
                    u8::from(replan.opening_forecast.contact_used)
                )
                .unwrap();
            }
            if options.opening_retry {
                write!(
                    phases,
                    "\t{}\t{}\t{}",
                    u8::from(replan.opening_forecast.retry_checked),
                    u8::from(replan.opening_forecast.retry_used),
                    replan.opening_forecast.retry_reused,
                )
                .unwrap();
            }
            if options.opening_retry_ranked {
                write!(phases, "\t{}", replan.opening_forecast.retry_plan).unwrap();
            }
            if options.opening_pruned_retry {
                write!(
                    phases,
                    "\t{}\t{}\t{}",
                    replan.opening_forecast.pruned_reconsidered,
                    u8::from(replan.opening_forecast.pruned_used),
                    replan.opening_forecast.pruned_equivalent,
                )
                .unwrap();
            }
            if options.fire_recovery.is_some() {
                write!(
                    phases,
                    "\t{}\t{}\t{}",
                    replan.opening_forecast.fire_recovery.checked,
                    u8::from(replan.opening_forecast.fire_recovery.used),
                    replan.opening_forecast.fire_recovery.tick,
                )
                .unwrap();
            }
            if options.recover_routes {
                write!(
                    phases,
                    "\t{}\t{}",
                    replan.opening_forecast.route_forecasts,
                    u8::from(replan.opening_forecast.route_used),
                )
                .unwrap();
            }
            if options.terminal_retry.is_some() || options.assignment_retry.is_some() {
                let retry = &replan.opening_forecast.terminal_retry;
                write!(
                    phases,
                    "\t{}\t{}\t{}\t{}\t{}\t{}",
                    retry.checked,
                    retry.equivalent,
                    retry.delayed_plans.len(),
                    u8::from(retry.used),
                    retry.delayed_plans.join(","),
                    retry.checked_plans.join(","),
                )
                .unwrap();
            }
            phases.push('\n');
        }
        if let Some(labels) = &mut finish_labels {
            let (early, tick) = if replan.opening_decision == "continue" {
                ("continue-opening", replan.deferred_from)
            } else {
                (replan.selected, replan.tick)
            };
            for sample in &replan.finish.samples {
                sample.write(labels, &arena.name, side, early, tick, replan.finish.tick);
            }
        }
        if let Some(labels) = &mut fire_recovery_labels {
            let recovery = &replan.opening_forecast.fire_recovery;
            for sample in &recovery.samples {
                sample.write(labels, &arena.name, side, branch, 0, recovery.tick);
            }
        }
        append_match_result(&mut text, &arena.name, "HOLDOUT", side, &result);
    }
    fs::write(output, text).expect("write plan search CSV");
    if let Some(path) = phase_report {
        fs::write(path, phases).expect("write plan search phases");
    }
    if let Some((path, labels)) = finish_label_report.zip(finish_labels) {
        fs::write(path, labels).expect("write finish labels report");
    }
    if let Some((path, labels)) = fire_recovery_label_report.zip(fire_recovery_labels) {
        fs::write(path, labels).expect("write fire recovery labels report");
    }
    print!("SEARCH_MATCHES {}", jobs.len());
    for (name, count) in selected {
        print!(" {name}:{count}");
    }
    println!();
    if contact.is_some() {
        println!(
            "SEARCH_REPLAN {} {} {} {}",
            replans[0], replans[1], replans[2], replans[3]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_round_allows_one_fighter_to_move_and_the_other_to_aim() {
        let units = [true, false]
            .into_iter()
            .flat_map(|allied| {
                [350, 650].map(move |z| RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [if allied { 330 } else { 790 }, FLOOR, z],
                    allied,
                    weapon: None,
                })
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("incoming-round-test".into(), Split::Holdout, layout, 160);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let mut world = restore_match(&arena, model, rules, true);
        let mut coordinated = false;
        while world.tick < 80 && !coordinated {
            let observation = world.enemy_ai_observation().unwrap();
            if let Some(branch) =
                evasive_fire_response(&world, &observation, true, [0; super::super::INPUTS])
            {
                let mover = branch.plan.routes[0].actor;
                let orders = proposed_orders(
                    &world,
                    &observation,
                    true,
                    &branch.plan.routes,
                    &mut None,
                    branch.plan.targeting,
                );
                assert!(orders
                    .iter()
                    .any(|order| order.actor == mover && matches!(order.order, AiOrder::Move(_))));
                assert!(
                    !orders
                        .iter()
                        .any(|order| order.actor == mover
                            && matches!(order.order, AiOrder::Attack(_)))
                );
                coordinated = orders
                    .iter()
                    .any(|order| order.actor != mover && matches!(order.order, AiOrder::Attack(_)));
            }
            world.step();
        }
        assert!(
            coordinated,
            "expected an incoming shot while a second fighter can aim"
        );
    }

    #[test]
    fn first_fire_stops_before_orders_and_replays_the_same_checkpoint() {
        let units = [true, false]
            .into_iter()
            .flat_map(|allied| {
                [370, 625].map(move |z| RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [if allied { 420 } else { 720 }, FLOOR, z],
                    allied,
                    weapon: None,
                })
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("first-fire-test".into(), Split::Holdout, layout, 160);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let origin = || restore_match(&arena, Arc::clone(&model), Arc::clone(&rules), true);
        let mut opponent_fired = origin();
        let opponent = (0..opponent_fired.battle.actors.len())
            .find(|&id| !opponent_fired.allied(id))
            .unwrap();
        opponent_fired.battle.actors[opponent].fired = 1;
        assert!(OpeningFire::EitherSide.detected(&opponent_fired, true));
        assert!(!OpeningFire::OwnSide.detected(&opponent_fired, true));
        assert!(OpeningFire::OwnSide.detected(&opponent_fired, false));
        let start = origin();
        let observation = start.enemy_ai_observation().unwrap();
        let close_mode = ContactOptions {
            duration: 100,
            on_fire: true,
            close_only: true,
            approach_lead: None,
            approach_own_fire: false,
            approach_focus: false,
            approach_covered: false,
            approach_response: None,
            response_model_threat: false,
            approach_weights: None,
            approach_shortlist: None,
            approach_min_physical_gain: None,
            priority: None,
            finish_replan: None,
            finalist: false,
            finalist_late: false,
            finish_continuation: false,
            finish_retreat: false,
            finish_targets: false,
            finish_first_win: None,
            record_finish: false,
            keep_late: false,
            compare_opening: None,
            joint: true,
            cover_pair: false,
            aim_commit: false,
            joint_targets: false,
        };
        let near = scope_contact(close_mode, &start, &observation, true);
        assert!(near.on_fire && near.joint);
        let mut distant = observation.clone();
        for unit in distant.units.iter_mut().filter(|unit| !unit.allied) {
            unit.position[0] += 2048;
        }
        let distant = scope_contact(close_mode, &start, &distant, true);
        assert!(!distant.on_fire && !distant.joint);
        let choices = branches(&start, &observation, true, arena.ticks);
        for name in ["base", "focus"] {
            let branch = choices.iter().find(|branch| branch.name == name).unwrap();
            let (mut preview, _) = run_branch_until(origin(), branch, true, 120, true);
            let tick = preview.tick;
            assert!(tick < 120 && tick > start.tick && shots_fired(&preview));
            assert_eq!(
                advance_to_contact(&mut preview, 160).unwrap().decision_tick,
                tick
            );
            let previous = tick.saturating_sub(preview.enemy_ai_tuning().decision_ticks);
            assert!(!shots_fired(
                &run_branch(origin(), branch, true, previous).0
            ));
            assert!(
                replay_prefix(origin(), branch, true, tick, tick).snapshot() == preview.snapshot()
            );
            let contact = ContactOptions {
                approach_lead: Some(1),
                compare_opening: Some(80),
                ..distant
            };
            let trace = OpeningTrace {
                first_fire: Some(OpeningFire::EitherSide),
                ..OpeningTrace::default()
            };
            for (cutoff, expected) in [(previous, None), (tick, Some(tick)), (120, Some(tick))] {
                let (traced, effects) =
                    run_branch_traced(origin(), branch, true, cutoff, false, trace);
                assert_eq!(effects.first_fire.unwrap().observed_at, expected);
                assert_eq!(
                    traced.snapshot(),
                    run_branch(origin(), branch, true, cutoff).0.snapshot()
                );
            }
            let full = run_branch_traced(origin(), branch, true, 120, false, trace);
            let mut restores = 0;
            let mut clone_origin = || {
                restores += 1;
                origin()
            };
            let (mut early, opening) =
                prepare_replan(full, branch, true, 120, contact, &mut clone_origin);
            assert_eq!(restores, 1);
            assert!(opening.before_fire);
            assert!(opening.continuation.is_some());
            assert_eq!(opening.executed, previous);
            assert_eq!(
                replan_observation(&mut early, 160, opening.before_fire)
                    .unwrap()
                    .decision_tick,
                previous
            );
            assert!(early.snapshot() == run_branch(origin(), branch, true, previous).0.snapshot());
        }
    }

    #[test]
    fn volley_alternative_changes_only_the_first_deadline() {
        let units = [
            ([420, FLOOR, 420], true),
            ([685, FLOOR, 410], false),
            ([680, FLOOR, 570], false),
        ]
        .into_iter()
        .map(|(at, allied)| RangeUnitDef {
            kind: RangeUnitKind::Tank,
            at,
            allied,
            weapon: None,
        })
        .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("volley-opening-test".into(), Split::Holdout, layout, 80);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let world = restore_match(&arena, Arc::clone(&model), rules, true);
        let observation = world.enemy_ai_observation().unwrap();
        let mut choices = branches(&world, &observation, true, arena.ticks);
        append_volley_branches(&mut choices, &world, &observation, true, &model);
        let candidate = choices
            .iter()
            .find(|branch| branch.name == "volley-1")
            .unwrap();
        let (_, effects) = run_branch(world, candidate, true, 60);
        assert_eq!((effects.ticks, effects.attacks, effects.moves), (1, 1, 0));
    }

    #[test]
    fn opening_context_records_a_shared_salvo_target() {
        let locations = [
            ([420, FLOOR, 370], true, RangeUnitKind::Tank),
            ([420, FLOOR, 625], true, RangeUnitKind::Tank),
            ([720, FLOOR, 370], false, RangeUnitKind::Strider),
            ([720, FLOOR, 625], false, RangeUnitKind::Tank),
        ];
        let units = locations
            .into_iter()
            .map(|(at, allied, kind)| RangeUnitDef {
                kind,
                at,
                allied,
                weapon: None,
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("salvo-context-test".into(), Split::Holdout, layout, 80);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let world = restore_match(&arena, model, rules, true);
        let observation = world.enemy_ai_observation().unwrap();
        let context = context::Features::new(&world, &observation, true, arena.ticks);
        let focussed = salvo_branch(
            "pressure-lock",
            [Some((0, 2)), Some((1, 2)), None, None],
            [0; super::super::INPUTS],
        );
        let divided = salvo_branch(
            "assigned-salvo",
            [Some((0, 2)), Some((1, 3)), None, None],
            [0; super::super::INPUTS],
        );
        let target_kind = context::INPUTS - RangeUnitKind::COUNT + RangeUnitKind::Strider.index();
        assert_eq!(context.branch(&focussed)[target_kind], 127);
        assert_eq!(context.branch(&divided)[target_kind], 0);
        assert_eq!(context.salvo_branch(&focussed)[target_kind], 127);
        let richer = context.salvo_branch(&divided);
        assert_eq!(richer[target_kind], 63);
        let tank_kind = context::INPUTS - RangeUnitKind::COUNT + RangeUnitKind::Tank.index();
        assert_eq!(richer[tank_kind], 63);
    }

    #[test]
    fn advance_preserves_a_route_when_only_another_target_is_ready() {
        let locations = [
            ([620, FLOOR, 500], true, RangeUnitKind::Tank),
            ([100, FLOOR, 770], true, RangeUnitKind::Tank),
            ([1000, FLOOR, 500], false, RangeUnitKind::Strider),
            ([420, FLOOR, 770], false, RangeUnitKind::Strider),
        ];
        let units = locations
            .into_iter()
            .map(|(at, allied, kind)| RangeUnitDef {
                kind,
                at,
                allied,
                weapon: None,
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("pressure-advance-test".into(), Split::Holdout, layout, 80);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let world = restore_match(&arena, Arc::clone(&model), rules, true);
        let observation = world.enemy_ai_observation().unwrap();
        assert!(positions::ready_shooters(&world, &observation, true).contains(&1));
        assert!(!positions::ready_shooters_for(&world, &observation, true, Some(2)).contains(&1));
        let alternatives = OpeningAlternatives::parse(&["--opening-pressure-advance".to_owned()]);
        let branches = opening_branches(
            &world,
            &observation,
            true,
            arena.ticks,
            &model,
            alternatives,
        );
        let advance = branches
            .iter()
            .find(|branch| branch.name == "pressure-advance")
            .unwrap();
        assert_eq!(advance.plan.targeting.shared_target(), Some(2));
        assert_eq!(advance.plan.routes[0].actor, 1);
        let (_, effects) = run_branch(world, advance, true, 40);
        assert!(effects.moves > 0);
    }

    #[test]
    fn rules_opening_restores_the_model_and_can_be_replayed() {
        let units = [true, false]
            .into_iter()
            .map(|allied| RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [if allied { 420 } else { 680 }, FLOOR, 490],
                allied,
                weapon: None,
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("rules-opening-test".into(), Split::Holdout, layout, 60);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let opponent = Arc::clone(&model);
        let branch = Branch {
            name: "rules-opening",
            opening_policy: Some((Arc::clone(&rules), Arc::clone(&model))),
            plan: Plan {
                strategy: Strategy::Base,
                routes: Vec::new(),
                features: [0; super::super::INPUTS],
                targeting: Targeting::Focus,
                move_while_reloading: false,
            },
        };
        for allied in [true, false] {
            let origin =
                || restore_match(&arena, Arc::clone(&model), Arc::clone(&opponent), allied);
            let mut reference =
                restore_match(&arena, Arc::clone(&rules), Arc::clone(&opponent), allied);
            let cutoff = reference.tick + 40;
            while reference.tick < cutoff && both_sides_armed(&reference) {
                reference.step();
            }
            if allied {
                reference.set_battle_ai_ml_overrides(Some(Arc::clone(&model)), None);
            } else {
                reference.set_battle_ai_ml_overrides(None, Some(Arc::clone(&model)));
            }
            let (mut preview, _) = run_branch(origin(), &branch, allied, cutoff);
            assert!(reference.snapshot() == preview.snapshot());
            reference.step();
            preview.step();
            assert!(reference.snapshot() == preview.snapshot());
            let checkpoint = preview.snapshot();
            let (mut forks, rebuilt) = verified_contact_forks(&checkpoint, || {
                replay_prefix(origin(), &branch, allied, cutoff, preview.tick)
            })
            .expect("branch checkpoint");
            assert!(!rebuilt);
            assert!(forks().snapshot() == checkpoint);
            assert!(forks().snapshot() == checkpoint);
        }
    }
}
