use super::*;

const KINDS: usize = RangeUnitKind::COUNT;

// Match context, armed unit composition, shooting readiness and route geometry.
const COMMON_INPUTS: usize = META_INPUTS + 2 * KINDS + 4;
pub(super) const INPUTS: usize = COMMON_INPUTS + 11 + KINDS;
const FORECAST_INPUTS: usize = 16;
const OPENING_SCOUT_INPUTS: usize = COMMON_INPUTS + 2 * (INPUTS - COMMON_INPUTS) + FORECAST_INPUTS;
const SCOUT_INTERACTION_GEOMETRY: [usize; 6] = [0, 1, 5, 6, 7, 10];
const SCOUT_INTERACTIONS: usize = 6 * SCOUT_INTERACTION_GEOMETRY.len();
pub(super) const FINISH_TRIAL_HEADER: &str = "arena\tside\tearly_plan\tearly_tick\tfinish_tick\tplan\tinitial_features\twin\tscore\tshared\n";
const PLAN_NAMES: &[&str] = &[
    "stop-opening",
    "focus",
    "left",
    "right",
    "spread",
    "position",
    "quorum",
    "pressure",
    "cover",
    "reload-move",
    "paired-volley",
    "cover-volley",
    "aim-commit",
    "coordinated-approach",
    "coordinated-approach-alt",
    "covered-approach",
    "covered-approach-alt",
    "suppression-withdrawal",
    "reload-retreat",
    "counter-battery",
    "exposed-targets",
    "finish-damaged",
    "screen-shelter",
    "screen-spread",
    "volley-1",
    "volley-2",
    "volley-3",
    "opening-pair",
    "opening-pair-move",
    "cover-commit",
    "cover-commit-move",
    "cover-withdrawal",
    "rules-opening",
    "assigned-salvo",
    "joint-salvo",
    "joint-salvo-move",
    "joint-salvo-live",
    "opening-counterfire",
    "opening-screen",
    "opening-screen-extended",
    "opening-screen-after-volley",
    "opening-screen-pair",
    "opening-screen-alt",
    "reload-cover",
    "reload-cover-pair",
    "reload-cover-alt",
    "reload-cover-pair-alt",
    "reload-cover-left",
    "reload-cover-right",
    "evade-reload",
    "evade-round",
    "battery-commit",
    "battery-commit-all",
    "brief-left",
    "brief-right",
    "brief-focus",
    "brief-spread",
    "one-focus",
    "one-spread",
    "one-left",
    "one-right",
    "shot-focus",
    "shot-spread",
    "shot-left",
    "shot-right",
    "actor-shot-focus",
    "actor-shot-spread",
    "actor-shot-left",
    "actor-shot-right",
    "committed-volley",
    "committed-cover",
    "salvo-sidestep",
    "salvo-withdraw",
    "pressure-lock",
    "pressure-advance",
    "anchor-pair",
    "aim-spread",
    "aim-flank-left",
    "aim-flank-right",
    "disengage-one",
    "disengage-pair",
    "approach-intercept",
    "evade-and-aim",
    "split-approach",
    "split-approach-free",
    "split-approach-alt",
    "opening-escape",
];
pub(super) const ASSIGNMENT_NAMES: [&str; 16] = [
    "assignment-1",
    "assignment-2",
    "assignment-3",
    "assignment-4",
    "assignment-5",
    "assignment-6",
    "assignment-7",
    "assignment-8",
    "assignment-9",
    "assignment-10",
    "assignment-11",
    "assignment-12",
    "assignment-13",
    "assignment-14",
    "assignment-15",
    "assignment-16",
];
pub(super) const MANEUVER_NAMES: [&str; 8] = [
    "maneuver-1",
    "maneuver-2",
    "maneuver-3",
    "maneuver-4",
    "maneuver-5",
    "maneuver-6",
    "maneuver-7",
    "maneuver-8",
];
pub(super) const SUSTAIN_NAMES: [&str; 4] = ["sustain-1", "sustain-2", "sustain-3", "sustain-4"];
const PLAN_COUNT: usize =
    PLAN_NAMES.len() + ASSIGNMENT_NAMES.len() + MANEUVER_NAMES.len() + SUSTAIN_NAMES.len();

fn plan_index(name: &str) -> Option<usize> {
    PLAN_NAMES
        .iter()
        .chain(&ASSIGNMENT_NAMES)
        .chain(&MANEUVER_NAMES)
        .chain(&SUSTAIN_NAMES)
        .position(|&plan| plan == name)
}

fn duration_group(name: &str) -> &str {
    ["actor-shot-", "brief-", "one-", "shot-"]
        .into_iter()
        .find_map(|prefix| {
            name.strip_prefix(prefix)
                .filter(|base| matches!(*base, "left" | "right" | "spread" | "focus"))
        })
        .unwrap_or(name)
}

#[derive(Clone, Copy)]
pub(super) struct PlanWeights([Option<i32>; PLAN_COUNT]);

impl PlanWeights {
    pub(super) fn read(path: &str) -> Self {
        let text = fs::read_to_string(path).expect("read contact priorities");
        Self::parse(text.lines())
    }

    fn parse<'a>(lines: impl Iterator<Item = &'a str>) -> Self {
        let mut weights = [None; PLAN_COUNT];
        for line in lines.filter(|line| !line.trim().is_empty()) {
            let (name, value) = line.split_once('=').expect("plan=coefficient");
            let index = plan_index(name).expect("contact priority plan");
            let value: i32 = value.trim().parse().expect("contact priority coefficient");
            assert!((-1_000_000..=1_000_000).contains(&value));
            assert!(
                weights[index].replace(value).is_none(),
                "duplicate contact priority"
            );
        }
        assert!(
            weights.iter().any(Option::is_some),
            "empty contact priority table"
        );
        Self(weights)
    }

    fn weight(&self, name: &str) -> Option<i32> {
        let index = plan_index(name)?;
        self.0[index]
    }

    pub(super) fn order(&self, alternatives: &mut [Branch]) {
        alternatives.sort_by_key(|branch| Reverse(self.weight(branch.name).unwrap_or(0)));
    }
}

#[derive(Clone, Copy)]
pub(super) struct OpeningScout {
    weights: [i32; OPENING_SCOUT_INPUTS],
    interactions: Option<[i32; SCOUT_INTERACTIONS]>,
    priorities: PlanWeights,
    salvo_context: bool,
    pub(super) limit: usize,
}

impl OpeningScout {
    pub(super) fn read(path: &str, limit: usize) -> Self {
        assert!(
            (1..=4).contains(&limit),
            "opening shortlist size must be from 1 to 4"
        );
        let text = fs::read_to_string(path).expect("read opening shortlist weights");
        let mut lines = text.lines().peekable();
        let coefficients = parse_vec(lines.next().expect("opening shortlist coefficients"));
        assert!(
            [
                OPENING_SCOUT_INPUTS,
                OPENING_SCOUT_INPUTS + SCOUT_INTERACTIONS
            ]
            .contains(&coefficients.len()),
            "opening shortlist feature count"
        );
        assert!(coefficients
            .iter()
            .all(|weight| (-1_000_000..=1_000_000).contains(weight)));
        let (weights, tail) = coefficients.split_at(OPENING_SCOUT_INPUTS);
        let interactions = tail.try_into().ok();
        let salvo_context = lines.next_if_eq(&"@salvo-context=1").is_some();
        Self {
            weights: weights.try_into().unwrap(),
            interactions,
            priorities: PlanWeights::parse(lines),
            salvo_context,
            limit,
        }
    }

    pub(super) fn initial(path: &str, limit: usize) -> Self {
        let scout = Self::read(path, limit);
        assert!(
            scout.weights[OPENING_SCOUT_INPUTS - FORECAST_INPUTS..]
                .iter()
                .all(|&weight| weight == 0),
            "opening prefilter needs coefficients trained without forecast inputs"
        );
        scout
    }

    pub(super) fn has_explicit_plan(&self, name: &str) -> bool {
        self.priorities.weight(name).is_some()
    }

    pub(super) fn features(&self, context: &Features<'_>, branch: &Branch) -> [i8; INPUTS] {
        if self.salvo_context {
            context.salvo_branch(branch)
        } else {
            context.branch(branch)
        }
    }

    pub(super) fn retain_initial(
        &self,
        choices: &mut Vec<Branch>,
        context: &Features<'_>,
        margin: u32,
        group_durations: bool,
    ) -> Vec<Branch> {
        let before = choices.len();
        if !group_durations && before <= self.limit + 1 {
            return Vec::new();
        }
        let baseline = self.features(context, &choices[0]);
        let mut scores: Vec<_> = choices
            .iter()
            .enumerate()
            .skip(1)
            .map(|(index, branch)| {
                let features = self.features(context, branch);
                (
                    Reverse(self.initial_score(branch.name, &features, &baseline)),
                    index,
                )
            })
            .collect();
        scores.sort_unstable();
        let grouped = group_durations.then(|| {
            let mut seen = std::collections::BTreeSet::new();
            scores
                .iter()
                .copied()
                .filter(|&(_, index)| seen.insert(duration_group(choices[index].name)))
                .collect::<Vec<_>>()
        });
        let candidates = grouped.as_deref().unwrap_or(&scores);
        let limit = self.limit.min(candidates.len());
        let count = if margin == 0 || limit == 0 {
            limit
        } else {
            let (Reverse(boundary), _) = candidates[limit - 1];
            let floor = boundary - i64::from(margin) * 127;
            limit
                + candidates[limit..]
                    .iter()
                    .take_while(|(Reverse(score), _)| *score >= floor)
                    .count()
        };
        if count == scores.len() {
            return Vec::new();
        }
        let mut kept = vec![false; choices.len()];
        for &(_, index) in &candidates[..count] {
            kept[index] = true;
        }
        let mut originals: Vec<_> = choices.drain(..).map(Some).collect();
        let pruned = scores
            .into_iter()
            .filter(|&(_, index)| !kept[index])
            .map(|(_, index)| originals[index].take().unwrap())
            .collect();
        choices.extend(originals.into_iter().flatten());
        pruned
    }

    pub(super) fn initial_score(
        &self,
        plan: &str,
        features: &[i8; INPUTS],
        baseline: &[i8; INPUTS],
    ) -> i64 {
        let score: i64 = Self::context_inputs(features, baseline)
            .zip(self.weights)
            .map(|(feature, weight)| i64::from(feature) * i64::from(weight))
            .sum();
        let bias = i64::from(self.priorities.weight(plan).unwrap_or(0));
        score + self.interaction_score(features) + bias * 127
    }

    pub(super) fn retain_contact(
        &self,
        choices: &mut Vec<Branch>,
        context: &Features<'_>,
        first: &Branch,
    ) -> usize {
        let baseline = self.features(context, first);
        let scored = choices
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, branch)| self.has_explicit_plan(branch.name))
            .map(|(index, branch)| {
                let features = self.features(context, branch);
                (Reverse(self.initial_score(branch.name, &features, &baseline)), index)
            })
            .collect();
        retain_contact_ranked(choices, scored, self.limit)
    }

    fn context_inputs<'a>(
        context: &'a [i8; INPUTS],
        base_context: &'a [i8; INPUTS],
    ) -> impl Iterator<Item = i32> + 'a {
        let geom = &context[COMMON_INPUTS..];
        geom.iter()
            .copied()
            .map(i32::from)
            .chain(
                geom.iter()
                    .zip(&base_context[COMMON_INPUTS..])
                    .map(|(&value, &base)| i32::from(value) - i32::from(base)),
            )
            .chain(context[..COMMON_INPUTS].iter().copied().map(i32::from))
    }

    fn interaction_score(&self, context: &[i8; INPUTS]) -> i64 {
        let Some(weights) = &self.interactions else {
            return 0;
        };
        let value = |index| i32::from(context[index]);
        let conditions = [
            value(10),
            value(2) - value(3),
            value(8) - value(9),
            value(COMMON_INPUTS - 4),
            value(COMMON_INPUTS - 3),
            value(META_INPUTS + KINDS + RangeUnitKind::Spider.index()),
        ];
        conditions
            .into_iter()
            .flat_map(|condition| {
                SCOUT_INTERACTION_GEOMETRY
                    .into_iter()
                    .map(move |geometry| condition * value(COMMON_INPUTS + geometry) / 127)
            })
            .zip(weights)
            .map(|(feature, &weight)| i64::from(feature) * i64::from(weight))
            .sum()
    }

    pub(super) fn rank(
        &self,
        branch: &Branch,
        context: &[i8; INPUTS],
        base_context: &[i8; INPUTS],
        after: ShortOutcome,
        base: ShortOutcome,
        effects: &Effects,
    ) -> f64 {
        let features = super::features(branch, after, base, effects);
        let scaled = |v| f64::from(v) / 127.0;
        let signal = Self::context_inputs(context, base_context)
            .map(scaled)
            .chain(
                features[1..10]
                    .iter()
                    .chain(&features[13..18])
                    .map(|&v| scaled(v)),
            )
            .chain(
                [after.outcome.score, base.outcome.score]
                    .map(|score| (score / 400.0).clamp(-1.5, 1.5)),
            );
        let value: f64 = signal
            .zip(self.weights)
            .map(|(input, weight)| input * f64::from(weight))
            .sum();
        value
            + self.interaction_score(context) as f64 / 127.0
            + f64::from(self.priorities.weight(branch.name).unwrap_or(0))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Priority {
    weights: PlanWeights,
    limit: usize,
    expand_below: i32,
}

impl Priority {
    pub(super) fn read(path: &str, limit: usize, expand_below: i32) -> Self {
        assert!(
            (1..=4).contains(&limit),
            "contact priority size must be from 1 to 4"
        );
        Self {
            weights: PlanWeights::read(path),
            limit,
            expand_below,
        }
    }

    pub(super) fn retain(&self, choices: &mut Vec<Branch>, control_score: f64) -> (usize, bool) {
        if control_score <= f64::from(self.expand_below) {
            return (0, true);
        }
        let scored = choices
            .iter()
            .enumerate()
            .filter_map(|(index, branch)| {
                self.weights
                    .weight(branch.name)
                    .map(|weight| (Reverse(i64::from(weight)), index))
            })
            .collect();
        (retain_contact_ranked(choices, scored, self.limit), false)
    }
}

fn retain_contact_ranked(
    choices: &mut Vec<Branch>,
    mut scored: Vec<(Reverse<i64>, usize)>,
    limit: usize,
) -> usize {
    let count = scored.len().saturating_sub(limit);
    if count == 0 {
        return 0;
    }
    scored.sort_unstable();
    let mut index = 0;
    choices.retain(|_| {
        let keep = !scored[limit..].iter().any(|&(_, rejected)| rejected == index);
        index += 1;
        keep
    });
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_interactions_scale_signed_inputs_before_dot_product() {
        let mut context = [0; INPUTS];
        context[10] = 100;
        context[2] = 31;
        context[3] = 96;
        context[COMMON_INPUTS] = 63;
        context[COMMON_INPUTS + 5] = 105;
        let mut interactions = [0; SCOUT_INTERACTIONS];
        for (index, weight) in [(0, 7), (2, 11), (6, 13), (8, 17)] {
            interactions[index] = weight;
        }
        let scout = OpeningScout {
            weights: [0; OPENING_SCOUT_INPUTS],
            interactions: Some(interactions),
            priorities: PlanWeights([None; PLAN_COUNT]),
            salvo_context: false,
            limit: 4,
        };
        assert_eq!(scout.interaction_score(&context), -72);
    }

    #[test]
    fn opening_duration_groups_keep_other_tactics_inside_the_same_budget() {
        let units = [true, false]
            .map(|allied| RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [if allied { 420 } else { 680 }, FLOOR, 392],
                allied,
                weapon: None,
            })
            .to_vec();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("opening-duration-groups".into(), Split::Holdout, layout, 40);
        let rules = Arc::new(Tuning::disabled_zero());
        let world = restore_match(&arena, Arc::clone(&rules), rules, true);
        let observed = world.enemy_ai_observation().unwrap();
        let context = Features::new(&world, &observed, true, 40);
        let scout = OpeningScout {
            weights: [0; OPENING_SCOUT_INPUTS],
            interactions: None,
            priorities: PlanWeights::parse(
                "focus=99\nbrief-focus=100\nshot-focus=101\nleft=10\nright=9".lines(),
            ),
            salvo_context: false,
            limit: 3,
        };
        let mut choices: Vec<_> = [
            "base",
            "focus",
            "brief-focus",
            "shot-focus",
            "left",
            "right",
        ]
        .into_iter()
        .map(|name| Branch {
            name,
            ..base_contact_branch([0; super::super::super::INPUTS])
        })
        .collect();
        let mut ordinary = choices.clone();
        scout.retain_initial(&mut ordinary, &context, 0, false);
        assert!(ordinary.iter().map(|branch| branch.name).eq([
            "base",
            "focus",
            "brief-focus",
            "shot-focus"
        ]));
        let pruned = scout.retain_initial(&mut choices, &context, 0, true);
        assert!(choices.iter().map(|branch| branch.name).eq([
            "base",
            "shot-focus",
            "left",
            "right"
        ]));
        assert!(pruned
            .iter()
            .map(|branch| branch.name)
            .eq(["brief-focus", "focus"]));
    }

    #[test]
    fn contact_priority_preserves_unscored_options_and_expands_when_behind() {
        let plans = || {
            ["base", "left", "right", "spread", "reload-move"]
                .into_iter()
                .map(|name| {
                    let mut branch = base_contact_branch([0; super::super::super::INPUTS]);
                    branch.name = name;
                    branch
                })
                .collect::<Vec<_>>()
        };
        let mut weights = [None; PLAN_COUNT];
        weights[PLAN_NAMES.iter().position(|&p| p == "left").unwrap()] = Some(20);
        weights[PLAN_NAMES.iter().position(|&p| p == "right").unwrap()] = Some(20);
        weights[PLAN_NAMES.iter().position(|&p| p == "spread").unwrap()] = Some(5);
        let priority = Priority {
            weights: PlanWeights(weights),
            limit: 1,
            expand_below: -120,
        };
        let mut choices = plans();
        assert_eq!(priority.retain(&mut choices, -100.0), (2, false));
        assert!(choices
            .iter()
            .map(|branch| branch.name)
            .eq(["base", "left", "reload-move"]));
        let mut trailing = plans();
        assert_eq!(priority.retain(&mut trailing, -120.0), (0, true));
        assert_eq!(trailing.len(), 5);
    }
}

struct Anchor<'a> {
    opening: &'a str,
    opening_end: u32,
    tick: u32,
    contact: bool,
    branches: Vec<RecordedPlan<'a>>,
}

struct RecordedPlan<'a> {
    name: &'a str,
    late_score: Option<f64>,
    win: i32,
    score: f64,
}

impl Anchor<'_> {
    fn compared(&self) -> bool {
        self.branches.iter().any(|plan| plan.name == "stop-opening")
    }
}

fn anchors(source: &str) -> BTreeMap<(&str, bool), Anchor<'_>> {
    let mut lines = source.lines();
    let header: Vec<_> = lines
        .next()
        .expect("contact trials header")
        .split('\t')
        .collect();
    let [arena, side, plan, opening, opening_end, tick, contact, win, score] = [
        "arena",
        "side",
        "plan",
        "opening",
        "opening_end",
        "phase_tick",
        "contact",
        "win",
        "score",
    ]
    .map(|column| {
        header
            .iter()
            .position(|&name| name == column)
            .unwrap_or_else(|| panic!("missing trial column {column}"))
    });
    let late_score = header.iter().position(|&name| name == "score_after_160");
    let mut anchors = BTreeMap::new();
    for row in lines {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), header.len(), "contact trial row length");
        let allied = match fields[side] {
            "Allied" => true,
            "Enemy" => false,
            side => panic!("unknown trial side {side}"),
        };
        let row = Anchor {
            opening: fields[opening],
            opening_end: fields[opening_end].parse().expect("opening end tick"),
            tick: fields[tick].parse().expect("contact tick"),
            contact: fields[contact] == "1",
            branches: Vec::new(),
        };
        let anchor = anchors
            .entry((fields[arena], allied))
            .or_insert_with(|| Anchor {
                opening: row.opening,
                opening_end: row.opening_end,
                tick: row.tick,
                contact: row.contact,
                branches: Vec::new(),
            });
        assert_eq!(
            (
                anchor.opening,
                anchor.opening_end,
                anchor.tick,
                anchor.contact
            ),
            (row.opening, row.opening_end, row.tick, row.contact)
        );
        assert!(
            !anchor
                .branches
                .iter()
                .any(|branch| branch.name == fields[plan]),
            "duplicate trial branch"
        );
        let win = fields[win].parse().expect("recorded match outcome");
        let score: f64 = fields[score].parse().expect("recorded match score");
        let late_score =
            late_score.map(|col| fields[col].parse::<f64>().expect("recorded late score"));
        assert!(
            (-1..=1).contains(&win) && score.is_finite() && late_score.is_none_or(f64::is_finite)
        );
        anchor.branches.push(RecordedPlan {
            name: fields[plan],
            late_score,
            win,
            score,
        });
    }
    anchors
}

fn count(n: usize) -> i8 {
    (n.min(4) * 31) as i8
}

pub(super) struct Features<'a> {
    world: &'a BlastRange,
    observed: &'a Observation,
    allied: bool,
    common: [i8; META_INPUTS + 2 * KINDS + 4],
    ready: Vec<usize>,
}

impl<'a> Features<'a> {
    pub(super) fn new(
        world: &'a BlastRange,
        observed: &'a Observation,
        allied: bool,
        end: u32,
    ) -> Self {
        let mut common = [0; META_INPUTS + 2 * KINDS + 4];
        common[..META_INPUTS].copy_from_slice(&meta_features(world, observed, allied, end));
        for unit in observed
            .units
            .iter()
            .filter(|unit| unit.alive && unit.armed)
        {
            let index =
                META_INPUTS + usize::from(unit.allied != allied) * KINDS + unit.kind.index();
            common[index] = (i16::from(common[index]) + 31).min(127) as i8;
        }
        let ready = positions::ready_shooters(world, observed, allied);
        let enemy_ready = positions::ready_shooters(world, observed, !allied);
        let loaded = |actors: &[usize]| {
            actors
                .iter()
                .filter(|&&id| {
                    world
                        .battle_reload_until(id)
                        .unwrap_or(observed.decision_tick)
                        <= observed.decision_tick
                })
                .count()
        };
        common[META_INPUTS + 2 * KINDS..].copy_from_slice(&[
            count(ready.len()),
            count(enemy_ready.len()),
            count(loaded(&ready)),
            count(loaded(&enemy_ready)),
        ]);
        Self {
            world,
            observed,
            allied,
            common,
            ready,
        }
    }

    pub(super) fn branch(&self, branch: &Branch) -> [i8; INPUTS] {
        let routes = &branch.plan.routes;
        let members = routes.len().max(1);
        let actor = |route: &Route| self.observed.units[route.actor];
        let target = branch
            .plan
            .targeting
            .shared_target()
            .and_then(|target| self.observed.units.get(target));
        let fields = [
            count(routes.len()),
            count(routes.iter().filter(|route| route.shot).count()),
            count(
                routes
                    .iter()
                    .filter(|route| self.ready.contains(&route.actor))
                    .count(),
            ),
            count(
                routes
                    .iter()
                    .filter(|route| actor(route).kind.artillery())
                    .count(),
            ),
            count(routes.iter().filter(|route| actor(route).mobile).count()),
            (routes.iter().map(|route| route.travel).sum::<i64>() / members as i64 / 4)
                .clamp(0, 127) as i8,
            count(routes.iter().map(|route| route.exposed).sum::<usize>() / members),
            count(
                routes
                    .iter()
                    .filter(|route| {
                        let destination = UnitObservation {
                            position: route.point,
                            ..actor(route)
                        };
                        under_shield(self.world, &destination)
                    })
                    .count(),
            ),
            count(target.map_or(0, |target| {
                self.observed
                    .units
                    .iter()
                    .filter(|unit| {
                        unit.allied == self.allied && unit.ordered_target == Some(target.id)
                    })
                    .count()
            })),
            i8::from(branch.plan.move_while_reloading) * 127,
            i8::from(target.is_some_and(|target| under_shield(self.world, target))) * 127,
        ];
        let mut values = [0; INPUTS];
        values[..self.common.len()].copy_from_slice(&self.common);
        values[self.common.len()..self.common.len() + fields.len()].copy_from_slice(&fields);
        if let Some(target) = target {
            values[self.common.len() + fields.len() + target.kind.index()] = 127;
        } else if branch.name.starts_with("assignment-") || branch.name.starts_with("sustain-") {
            if let Targeting::ScreenedSalvo(assignments) | Targeting::SustainedSalvo(assignments) =
                branch.plan.targeting
            {
                for (_, target) in assignments.into_iter().flatten() {
                    let index =
                        self.common.len() + fields.len() + self.observed.units[target].kind.index();
                    values[index] = values[index].saturating_add(63);
                }
            }
        }
        values
    }

    pub(super) fn salvo_branch(&self, branch: &Branch) -> [i8; INPUTS] {
        let mut values = self.branch(branch);
        let assignments = match branch.plan.targeting {
            Targeting::CommittedSalvo(assignments)
            | Targeting::ScreenedSalvo(assignments)
            | Targeting::SustainedSalvo(assignments)
            | Targeting::CooperativeSalvo { initial: assignments } => assignments,
            _ => return values,
        };
        let targets = || {
            assignments
                .iter()
                .flatten()
                .map(|&(_, target)| &self.observed.units[target])
        };
        let total = targets().count();
        if total == 0 {
            return values;
        }

        values[COMMON_INPUTS + 8] = count(
            self.observed
                .units
                .iter()
                .filter(|unit| {
                    unit.allied == self.allied
                        && targets().any(|target| unit.ordered_target == Some(target.id))
                })
                .count(),
        );
        let share = |numerator| (127 * numerator / total) as i8;
        values[COMMON_INPUTS + 10] = share(
            targets()
                .filter(|target| under_shield(self.world, target))
                .count(),
        );
        let kinds = &mut values[INPUTS - KINDS..];
        let mut distribution = [0; KINDS];
        for target in targets() {
            distribution[target.kind.index()] += 1;
        }
        for (value, count) in kinds.iter_mut().zip(distribution) {
            *value = share(count);
        }
        values
    }
}

struct ReplayDecision {
    world: BlastRange,
    observed: Observation,
    first: Branch,
    alternatives: Vec<Branch>,
    contact: ContactOptions,
    end: u32,
}

fn replay_decision(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    (options, alternatives): (ContactOptions, OpeningAlternatives),
    anchor: &Anchor<'_>,
) -> ReplayDecision {
    let start = restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
    let initial = start.enemy_ai_observation().expect("opening observation");
    let contact = scope_contact(options, &start, &initial, allied);
    let first = opening_branches(&start, &initial, allied, arena.ticks, model, alternatives)
        .into_iter()
        .find(|branch| branch.name == anchor.opening)
        .expect("recorded opening branch");
    let end = start.tick.saturating_add(arena.ticks);
    let world = replay_prefix(start, &first, allied, anchor.opening_end, anchor.tick);
    assert_eq!(world.tick, anchor.tick, "recorded contact checkpoint");
    let observed = world
        .enemy_ai_observation()
        .expect("recorded contact observation");
    let before_fire = contact
        .opening_fire()
        .is_some_and(|fire| !fire.detected(&world, allied));
    let mut alternatives =
        contact_choices(&world, &observed, allied, model, end, contact, before_fire);
    if anchor.compared() {
        alternatives[0].name = "stop-opening";
        alternatives.insert(0, base_contact_branch(alternatives[0].plan.features));
    }
    assert!(
        anchor
            .branches
            .iter()
            .map(|branch| branch.name)
            .eq(alternatives.iter().map(|branch| branch.name)),
        "replayed branch list differs for {} (allied={allied})",
        arena.name
    );
    ReplayDecision {
        world,
        observed,
        first,
        alternatives,
        contact,
        end,
    }
}

fn replay_context(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    options: (ContactOptions, OpeningAlternatives),
    anchor: &Anchor<'_>,
) -> String {
    let side = if allied { "Allied" } else { "Enemy" };
    if !anchor.contact {
        assert!(anchor.branches.iter().map(|plan| plan.name).eq(["base"]));
        return format!("{}\t{side}\tbase\t{:?}\n", arena.name, [0; INPUTS]);
    }
    let point = replay_decision(arena, model, opponent, allied, options, anchor);
    let features = Features::new(&point.world, &point.observed, allied, point.end);
    let mut out = String::new();
    for branch in point.alternatives {
        let plan = if anchor.compared() && branch.name == "base" {
            &point.first
        } else {
            &branch
        };
        writeln!(
            out,
            "{}\t{side}\t{}\t{:?}",
            arena.name,
            branch.name,
            features.branch(plan)
        )
        .unwrap();
    }
    out
}

pub(super) fn export(
    output: &str,
    source: &str,
    arenas: &[SkirmishArena],
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    options: (ContactOptions, OpeningAlternatives),
) {
    let source = fs::read_to_string(source).expect("read prior contact trials");
    let (rows, jobs) = replay_rows(&source, arenas, |arena, allied, anchor| {
        replay_context(arena, model, opponent, allied, options, anchor)
    });
    let mut text = String::from("arena\tside\tplan\tinitial_features\n");
    text.push_str(&rows);
    assert_eq!(text.lines().count() - 1, source.lines().count() - 1);
    fs::write(output, text).expect("write contact context report");
    println!("CONTACT_CONTEXT {} {jobs}", source.lines().count() - 1);
}

pub(super) struct FinishSample {
    plan: &'static str,
    features: [i8; INPUTS],
    outcome: MatchOutcome,
    shared: bool,
}

impl FinishSample {
    pub(super) fn write(
        &self,
        out: &mut String,
        arena: &str,
        side: &str,
        early: &str,
        early_tick: u32,
        tick: u32,
    ) {
        writeln!(
            out,
            "{arena}\t{side}\t{early}\t{early_tick}\t{tick}\t{}\t{:?}\t{}\t{:.6}\t{}",
            self.plan,
            self.features,
            self.outcome.win,
            self.outcome.score,
            u8::from(self.shared)
        )
        .unwrap();
    }
}

pub(super) fn finish_sampler(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    end: u32,
    choices: &[Branch],
) -> impl Fn(&'static str, MatchOutcome, bool) -> FinishSample + use<> {
    let extractor = Features::new(world, observation, allied, end);
    let features = choices
        .iter()
        .map(|branch| (branch.name, extractor.branch(branch)))
        .collect::<BTreeMap<_, _>>();
    move |plan, outcome, shared| FinishSample {
        plan,
        features: features[plan],
        outcome,
        shared,
    }
}

fn finish_labels(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    options: (ContactOptions, OpeningAlternatives),
    anchor: &Anchor<'_>,
    limit: usize,
) -> String {
    if !anchor.contact || !anchor.compared() {
        return String::new();
    }
    let late = |plan: &RecordedPlan| plan.late_score.expect("finish trials need score_after_160");
    let base = late(
        anchor
            .branches
            .iter()
            .find(|plan| plan.name == "base")
            .unwrap(),
    );
    let mut ranked: Vec<_> = anchor
        .branches
        .iter()
        .filter(|plan| plan.name != "base" && late(plan) - base >= SHORT_MARGIN)
        .collect();
    ranked.sort_by(|a, b| late(b).total_cmp(&late(a)));
    ranked.truncate(limit);
    ranked.retain(|plan| plan.win <= 0);
    if ranked.is_empty() {
        return String::new();
    }
    let point = replay_decision(arena, model, opponent, allied, options, anchor);
    let early_end = anchor
        .tick
        .saturating_add(point.contact.duration)
        .min(point.end);
    let side = if allied { "Allied" } else { "Enemy" };
    let mut out = String::new();
    for selected in ranked {
        let early = point
            .alternatives
            .iter()
            .find(|branch| branch.name == selected.name)
            .unwrap();
        let replay = |deadline| {
            let origin = restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
            let prefix = replay_prefix(
                origin,
                &point.first,
                allied,
                anchor.opening_end,
                anchor.tick,
            );
            let (mut advanced, _) = run_branch(prefix, early, allied, early_end);
            advance_forecast(&mut advanced, deadline);
            advanced
        };
        let mut start = replay(early_end);
        let Some(observation) = advance_to_contact(&mut start, point.end) else {
            continue;
        };
        let tick = start.tick;
        let checkpoint = start.snapshot();
        let Some((mut forks, _)) = verified_contact_forks(&checkpoint, || replay(tick)) else {
            continue;
        };
        let mut baseline = forks();
        advance_forecast(&mut baseline, point.end);
        let control = assess_match(&baseline, allied);
        assert_eq!(
            control.win, selected.win,
            "recorded early outcome for {}/{side}/{}",
            arena.name, early.name
        );
        assert!(
            (control.score - selected.score).abs() <= 0.000001,
            "recorded early score for {}/{side}/{}",
            arena.name,
            early.name
        );
        let choices = finish_choices(
            &start,
            &observation,
            allied,
            model,
            point.end,
            point.contact,
        );
        let sample = finish_sampler(&start, &observation, allied, point.end, &choices);
        let cutoff = tick.saturating_add(point.contact.duration).min(point.end);
        let mut write = |name, outcome, shared| {
            sample(name, outcome, shared).write(
                &mut out,
                &arena.name,
                side,
                early.name,
                anchor.tick,
                tick,
            );
        };
        write("base", control, false);
        visit_finish_trials(
            start,
            &choices,
            allied,
            cutoff,
            point.end,
            control,
            &mut forks,
            |branch, outcome, trial| {
                write(branch.name, outcome, trial.is_none());
                false
            },
        );
    }
    out
}

pub(super) fn export_finish_trials(
    output: &str,
    source: &str,
    arenas: &[SkirmishArena],
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    options: (ContactOptions, OpeningAlternatives),
    limit: usize,
) {
    let source = fs::read_to_string(source).expect("read prior contact trials");
    let (rows, jobs) = replay_rows(&source, arenas, |arena, allied, anchor| {
        finish_labels(arena, model, opponent, allied, options, anchor, limit)
    });
    let mut text = String::from(FINISH_TRIAL_HEADER);
    text.push_str(&rows);
    fs::write(output, text).expect("write finish trials report");
    println!("FINISH_TRIALS {} {jobs}", rows.lines().count());
}

pub(super) fn export_opening_recovery(
    output: &str,
    arenas: &[SkirmishArena],
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    contact: ContactOptions,
    (plan, horizon, alternatives): (&str, u32, OpeningAlternatives),
    ticks: &[u32],
) {
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let rows: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            let allied = *allied;
            let side = if allied { "Allied" } else { "Enemy" };
            let origin = || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
            let world = origin();
            let observation = world.enemy_ai_observation().expect("opening observation");
            let clock = world.tick;
            let end = clock.saturating_add(arena.ticks);
            let cutoff = clock.saturating_add(horizon).min(end);
            let Some(first) = opening_branches(
                &world,
                &observation,
                allied,
                arena.ticks,
                model,
                alternatives,
            )
            .into_iter()
            .find(|branch| branch.name == plan) else {
                return String::new();
            };
            let replay = |tick| replay_prefix(origin(), &first, allied, cutoff, tick);
            let mut prefix = run_branch(world, &first, allied, cutoff).0;
            let control = if prefix.tick == end || !both_sides_armed(&prefix) {
                assess_match(&prefix, allied)
            } else {
                let checkpoint = prefix.snapshot();
                let baseline = verified_contact_forks(&checkpoint, || replay(prefix.tick))
                    .map_or_else(|| replay(end), |(mut fork, _)| fork());
                finish_contact_world(baseline, end, allied)
            };
            if control.win > 0 {
                return String::new();
            }
            let mut rows = String::new();
            let mut last_tick = None;
            for &offset in ticks {
                let requested = clock.saturating_add(offset);
                advance_forecast(&mut prefix, requested.min(end));
                let Some(observation) = advance_to_contact(&mut prefix, end) else {
                    continue;
                };
                let tick = prefix.tick;
                if last_tick == Some(tick) {
                    continue;
                }
                last_tick = Some(tick);
                let checkpoint = prefix.snapshot();
                let Some((mut forks, _)) = verified_contact_forks(&checkpoint, || replay(tick))
                else {
                    continue;
                };
                let start = forks();
                let choices = finish_choices(&start, &observation, allied, model, end, contact);
                let sample = finish_sampler(&start, &observation, allied, end, &choices);
                let deadline = tick.saturating_add(contact.duration).min(end);
                let mut write = |name, outcome, shared| {
                    sample(name, outcome, shared).write(
                        &mut rows,
                        &arena.name,
                        side,
                        first.name,
                        cutoff,
                        tick,
                    );
                };
                write("base", control, false);
                visit_finish_trials(
                    start,
                    &choices,
                    allied,
                    deadline,
                    end,
                    control,
                    &mut forks,
                    |branch, outcome, trial| {
                        write(branch.name, outcome, trial.is_none());
                        false
                    },
                );
            }
            rows
        })
        .collect();
    let mut report = String::from(FINISH_TRIAL_HEADER);
    for row in rows {
        report.push_str(&row);
    }
    fs::write(output, &report).expect("write opening recovery trials");
    println!("OPENING_RECOVERY_TRIALS {}", report.lines().count() - 1);
}

fn replay_rows(
    source: &str,
    arenas: &[SkirmishArena],
    render: impl Fn(&SkirmishArena, bool, &Anchor<'_>) -> String + Sync,
) -> (String, usize) {
    let anchors = anchors(source);
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .filter_map(|(arena, allied)| {
            anchors
                .get(&(arena.name.as_str(), allied))
                .map(|anchor| (arena, allied, anchor))
        })
        .collect();
    assert_eq!(
        jobs.len(),
        anchors.len(),
        "contact trials must match this seed and layout"
    );
    let rows: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied, anchor)| render(arena, *allied, anchor))
        .collect();
    (rows.concat(), jobs.len())
}
