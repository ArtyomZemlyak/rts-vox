//! Mobile actors on the forest range. Shared drive and suspension, integer
//! route planning against the current destructible voxel world.
use crate::drive::{self, Drive, Limits};
use crate::TICKS_PER_SECOND as TICKS;
use fx::{
    angle,
    blob::{Blob, Scan},
    Fx,
};
use phys::{Chassis, V3};
use voxel::{UnitBody, World};
use nav::vehicle::transition::{TransitionProof, Policy as TransitionPolicy, Reason as TransitionReason};

#[path = "range_flight.rs"]
mod flight;
#[path = "range_steering.rs"]
mod steering;
#[path = "range_visibility.rs"]
mod visibility;
#[path = "range_route_smoothing.rs"]
mod route_smoothing;
pub(super) use route_smoothing::RouteHulls;
#[path = "range_traffic.rs"]
mod traffic_index;
pub(super) use traffic_index::{HullNeighbors, LiveHulls, TrafficIndex};

#[cfg(test)]
#[path = "range_passing_tests.rs"]
mod passing_tests;
#[cfg(test)]
#[path = "range_maneuver_tests.rs"]
mod geometry_maneuver_tests;

#[cfg(test)]
#[path = "range_body_inertia_tests.rs"]
mod body_inertia_tests;

#[cfg(test)]
#[path = "range_leg_clearance_tests.rs"]
mod leg_clearance_tests;

#[cfg(test)]
#[path = "range_height_tests.rs"]
mod height_tests;

#[cfg(test)]
#[path = "range_biped_support_tests.rs"]
mod biped_support_tests;

#[cfg(test)]
#[path = "range_live_support_tests.rs"]
mod live_support_tests;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Obstacle {
    /// Transient movement intent; never disables physical contact admission.
    pub moving: bool,
    /// Live mobile unit that still owns an active movement destination.
    pub has_goal: bool,
    /// Destroyed mobile hulk (`!alive && !emplaced`).
    pub wreck: bool,
    pub pos: [Fx; 3],
    /// Physical height. Zero denotes a projected 2D planning/test boundary.
    pub height: Fx,
    /// Elevated root carapace bottom above `pos[1]` for articulated walkers.
    pub clearance: Fx,
    pub head: i32,
    pub half: [Fx; 2],
}

/// Immutable beginning-of-motion traffic sample; physical admission still uses
/// the live, serially accepted hull positions. Rebuilt, never saved.
pub(super) struct Traffic {
    obstacle: Obstacle,
    passing_half: Fx,
    direction: [Fx; 2],
    velocity: Fx,
    intent: bool,
    moving: bool,
    leg_side_guard: bool,
    reach: Fx,
    passing_reach: Fx,
    walker_intent: Option<(i32, [Fx; 2])>,
}
impl Traffic {
    pub(super) fn of_unit(u: &super::RangeUnit) -> Self {
        if !u.status.alive {
            return Self {
                obstacle: Obstacle::of_unit(u),
                passing_half: Fx::ZERO,
                direction: [Fx::ZERO; 2],
                velocity: Fx::ZERO,
                intent: false,
                moving: false,
                leg_side_guard: u.motion.leg_side_guard,
                reach: Fx::ZERO,
                passing_reach: Fx::ZERO,
                walker_intent: None,
            };
        }
        Self::of(&u.motion, &u.body, u.status.engine && u.motion.can_drive(u.mobility))
    }
    pub(super) fn of(m: &Motion, b: &UnitBody, active: bool) -> Self {
        let obstacle = Obstacle::of(m, b);
        let intent = active && m.enabled && m.destination.is_some() && m.escape_left == 0;
        // Parked actors neither request advice nor contribute traffic. Avoid
        // roots/trigonometry for bases and idle units; collision bodies above
        // are still complete and remain in the live physical obstacle list.
        if !m.enabled || m.destination.is_none() || m.escape_left != 0 {
            return Self { obstacle, passing_half: Fx::ZERO, direction: [Fx::ZERO; 2],
                velocity: m.drive.vel, intent: false, moving: false,
                leg_side_guard: m.leg_side_guard,
                reach: Fx::ZERO, passing_reach: Fx::ZERO, walker_intent: None };
        }
        let radius = obstacle.half[0].mul(obstacle.half[0])
            .add(obstacle.half[1].mul(obstacle.half[1])).sqrt();
        let turn = m.navigation.recovery_turn_deg * angle::FULL / 360;
        let sine = angle::sin(turn);
        let reach = Fx::from_int(4 * (m.shape(b).half[0].max(m.shape(b).half[1])
            + m.navigation.cell_units));
        // Tracks cannot adopt arbitrary yaw while passing. Reserving a full
        // circle unnecessarily closes the gap between two neighbouring rows.
        let side_peak = angle::atan2(obstacle.half[0].raw(), obstacle.half[1].raw());
        let passing_half = if !m.leg_side_guard && turn < side_peak {
            obstacle.half[1].mul(angle::cos(turn)).add(obstacle.half[0].mul(sine))
        } else { radius };
        Self {
            walker_intent: (!m.rigs.is_empty()).then(|| {
                let goal=m.destination.unwrap();
                let way=angle::atan2(Fx::from_int(goal[1]).sub(m.pos[2]).raw(),
                    Fx::from_int(goal[0]).sub(m.pos[0]).raw());
                (way,[angle::cos(way),angle::sin(way)])
            }),
            leg_side_guard: m.leg_side_guard,
            reach,
            passing_reach: reach.div(sine.max(Fx::from_ratio(1, 8))),
            passing_half,
            obstacle,
            direction: m.travel_direction(),
            velocity: m.drive.vel,
            intent,
            // A short refusal belongs to the moving queue. Persistent
            // obstruction ages into a static blocker using saved recovery time.
            moving: intent
                && m.blocked_ticks < m.navigation.recovery_ticks.saturating_mul(2)
                && (m.cursor < m.path.len()
                    || m.drive.vel > Fx::ZERO
                    || (m.path.is_empty() && !m.needs_recovery)),
        }
    }
}
#[derive(Clone, Copy, Debug)]
struct TrafficNeighbor {
    pos: [Fx; 2],
    vel: [Fx; 2],
    d_sq: Fx,
    /// Canonical slice-independent tie-break key:
    /// - `(0, actor_id as i64, 0)` for `TrafficIndex` candidates
    /// - `(1, pos_x_raw, pos_z_raw)` for `others` (`LiveHulls` / full list)
    /// - `(u8::MAX, i64::MAX, i64::MAX)` when empty
    key: (u8, i64, i64),
}

impl TrafficNeighbor {
    #[inline]
    fn is_some(&self) -> bool {
        self.key.0 != u8::MAX
    }
}

impl Default for TrafficNeighbor {
    fn default() -> Self {
        Self {
            pos: [Fx::ZERO; 2],
            vel: [Fx::ZERO; 2],
            d_sq: Fx::MAX,
            key: (u8::MAX, i64::MAX, i64::MAX),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct TrafficHint {
    speed: Fx,
    /// Local preferred heading, recomputed from the phase snapshot. It does
    /// not replace the route or grant permission to cross any obstacle.
    way: Option<i32>,
    alt_way: Option<i32>,
    yield_priority: bool,
    is_overtake: bool,
    oncoming_gap: Option<Fx>,
    pair_width: Fx,
    /// Up to 3 nearest moving/intent units in world coordinates (projected into the unified
    /// `nav_head` frame together with static `others` inside `Motion::step`).
    neighbors: [TrafficNeighbor; 3],
    /// Whether classical following/passing advice is active (`following || way.is_some()`).
    active: bool,
}

/// A local continuation computed against the pre-commit obstacle snapshot.
/// The original motion/search stays untouched until its blockers are validated.
#[derive(Clone)]
pub(super) struct PreparedLocalHunt {
    origin: [Fx; 2],
    shape: nav::vehicle::Shape,
    blockers: Vec<Obstacle>,
    checked: Vec<HuntClearance>,
    result: HuntAdvance,
}
#[derive(Clone, Copy)]
struct HuntClearance {
    position: [Fx; 2],
    head: i32,
    clear: bool,
}
/// Exact current-pose query plus its warm probe. The source borrows prevent
/// edits to terrain/rubble until the enclosing motion phase consumes it.
pub(super) struct PreparedGround<'a> {
    world: &'a World,
    rubble: &'a nav::vehicle::Rubble,
    position: [Fx; 2],
    head: i32,
    shape: nav::vehicle::Shape,
    current: nav::vehicle::Pose,
    probe: nav::vehicle::Probe<'a>,
}
impl PreparedGround<'_> {
    #[inline]
    pub(super) fn meta(&self) -> ([Fx; 2], i32, nav::vehicle::Shape, nav::vehicle::Pose) {
        (self.position, self.head, self.shape, self.current)
    }
}

pub(super) enum PreparedCoarse {
    Done {
        spent: u64,
    },
    HandOver {
        spent: u64,
        to: [i32; 2],
        is_entry: bool,
        refused: bool,
    },
}

/// Speculative full motor step for an unobstructed mobile unit (walker or
/// tracked/wheeled vehicle) against a local obstacle snapshot. Validated
/// against live obstacles and blocker targets in `motion_order`.
pub(super) struct PreparedMotionStep {
    pub(super) used_local_hunt: bool,
    pub(super) has_other_units: bool,
    pub(super) blockers: Vec<Obstacle>,
    pub(super) blocker_targets: Vec<usize>,
    pub(super) motion: Motion,
    pub(super) stages: Vec<&'static str>,
    pub(super) ground_meta: Option<([Fx; 2], i32, nav::vehicle::Shape, nav::vehicle::Pose)>,
}
pub(super) type PreparedWalkerStep = PreparedMotionStep;

/// At most four nominal support points, in their original reduction order.
struct SupportSet {
    support: [phys::Support; 4],
    ground: [Fx; 4],
    len: usize,
}
impl SupportSet {
    fn slices(&self) -> (&[phys::Support], &[Fx]) {
        (&self.support[..self.len], &self.ground[..self.len])
    }
}
/// A whole-map search in flight (ADR-680) and the ticks it has waited
/// for its answer: the range serves the oldest first, ties by slot.
#[derive(Clone, Debug)]
pub(super) struct CoarsePending {
    search: nav::vehicle::coarse::Search,
    waited: u32,
}
enum CoarseAdvance {
    Pending,
    Planned(nav::vehicle::Route, [Fx; 2]),
    /// Refused; with the lattice entry the fine planner leads the hull to
    /// when no corridor leaves its start (ADR-691).
    Refused(Option<[i32; 2]>),
}
#[derive(Clone)]
enum HuntAdvance {
    Pending(std::sync::Arc<nav::vehicle::Hunt>, bool),
    Restart,
    Planned(nav::vehicle::Route, [Fx; 2]),
}
/// Inputs from accepted hull motion. Feet use the previous tick for suspension,
/// then advance against the tick's immutable terrain before contacts or felling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FeetStep {
    linear: V3,
    angular: i32,
    cycles: Fx,
}

#[derive(Clone, Debug)]
struct PreparedFeet {
    position:[Fx;3],head:i32,up:V3,phase:i32,step:FeetStep,
    feet:FeetScratch,trace:Option<crate::gait::AnchorTrace>,
}

#[derive(Clone, Copy)]
struct SupportForecast {
    turning: bool,
    allow_continuation: bool,
    has_rubble: bool,
    intent:Option<(V3,i32,i32)>,
    ride: phys::Ride,
    previous_velocity: V3,
    balance: bool,
    drive: Drive,
    limits: Limits,
    factor: Fx,
    direction: Option<[Fx;2]>,
}

/// Exact heights within one immutable motor selection only. Column-invariant
/// cells (zero overlapping unstable pieces below ceiling) share one integer
/// cell entry across all fractional sole rotations; occupied cells memoize the
/// exact `(x, z)`. No entry survives a root commit.
#[derive(Clone, Debug)]
struct FeetScratch {
    inline: [crate::gait::Foot; 8],
    spill: Vec<crate::gait::Foot>,
    len: usize,
}
impl FeetScratch {
    #[inline]
    fn from_slice(src: &[crate::gait::Foot]) -> Self {
        let len = src.len();
        if len <= 8 {
            Self {
                inline: std::array::from_fn(|i| src.get(i).cloned().unwrap_or_default()),
                spill: Vec::new(),
                len,
            }
        } else {
            Self {
                inline: Default::default(),
                spill: src.to_vec(),
                len,
            }
        }
    }
}
impl std::ops::Deref for FeetScratch {
    type Target = [crate::gait::Foot];
    #[inline]
    fn deref(&self) -> &Self::Target {
        if self.len <= 8 {
            &self.inline[..self.len]
        } else {
            &self.spill
        }
    }
}
impl std::ops::DerefMut for FeetScratch {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        if self.len <= 8 {
            &mut self.inline[..self.len]
        } else {
            &mut self.spill
        }
    }
}
impl<'a> IntoIterator for &'a FeetScratch {
    type Item = &'a crate::gait::Foot;
    type IntoIter = std::slice::Iter<'a, crate::gait::Foot>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        (&**self).iter()
    }
}
impl<'a> IntoIterator for &'a mut FeetScratch {
    type Item = &'a mut crate::gait::Foot;
    type IntoIter = std::slice::IterMut<'a, crate::gait::Foot>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        (&mut **self).iter_mut()
    }
}

const MOTOR_CLEAN_BUCKETS: usize = 2048;
const MOTOR_EXACT_BUCKETS: usize = 2048;
const MOTOR_SUPPORT_BUCKETS: usize = 2048;

/// Reusable generation-tagged motor selection memo.Allocated once on the first
/// articulated pass of a walker; `begin_pass` advances the generation counter
/// in O(1) without clearing 30 KiB of stack per tick, and 2-way associative
/// sets prevent self-eviction across 8-legged multi-trial lookaheads. Never
/// outlives a single immutable motor or foot pass, and never saved or hashed.
struct MotorScratch {
    gen: std::cell::Cell<u32>,
    floor_clean: Vec<[std::cell::Cell<(u32, i32, i32, Fx)>; 2]>,
    floor_clean_ways: [std::cell::Cell<u64>; MOTOR_CLEAN_BUCKETS / 64],
    floor_exact: Vec<[std::cell::Cell<(u32, Fx, Fx, Fx)>; 2]>,
    floor_exact_ways: [std::cell::Cell<u64>; MOTOR_EXACT_BUCKETS / 64],
    surf_clean: Vec<[std::cell::Cell<(u32, i32, i32, nav::vehicle::support::Sample)>; 2]>,
    surf_clean_ways: [std::cell::Cell<u64>; MOTOR_CLEAN_BUCKETS / 64],
    surf_exact: Vec<[std::cell::Cell<(u32, Fx, Fx, Fx, nav::vehicle::support::Sample)>; 2]>,
    surf_exact_ways: [std::cell::Cell<u64>; MOTOR_EXACT_BUCKETS / 64],
    support: Vec<[std::cell::Cell<(u32, [Fx; 2], i32, [Fx; 4])>; 2]>,
    support_ways: [std::cell::Cell<u64>; MOTOR_SUPPORT_BUCKETS / 64],
}
impl Default for MotorScratch {
    fn default() -> Self {
        let zero_sample = nav::vehicle::support::Sample {
            height: Fx::ZERO,
            source: nav::vehicle::support::SupportRef::default(),
            validity: nav::vehicle::support::Validity::Unsupported,
        };
        Self {
            gen: std::cell::Cell::new(0),
            floor_clean: (0..MOTOR_CLEAN_BUCKETS)
                .map(|_| [std::cell::Cell::new((0, 0, 0, Fx::ZERO)), std::cell::Cell::new((0, 0, 0, Fx::ZERO))])
                .collect(),
            floor_clean_ways: std::array::from_fn(|_| std::cell::Cell::new(0)),
            floor_exact: (0..MOTOR_EXACT_BUCKETS)
                .map(|_| [std::cell::Cell::new((0, Fx::ZERO, Fx::ZERO, Fx::ZERO)), std::cell::Cell::new((0, Fx::ZERO, Fx::ZERO, Fx::ZERO))])
                .collect(),
            floor_exact_ways: std::array::from_fn(|_| std::cell::Cell::new(0)),
            surf_clean: (0..MOTOR_CLEAN_BUCKETS)
                .map(|_| [std::cell::Cell::new((0, 0, 0, zero_sample)), std::cell::Cell::new((0, 0, 0, zero_sample))])
                .collect(),
            surf_clean_ways: std::array::from_fn(|_| std::cell::Cell::new(0)),
            surf_exact: (0..MOTOR_EXACT_BUCKETS)
                .map(|_| [std::cell::Cell::new((0, Fx::ZERO, Fx::ZERO, Fx::ZERO, zero_sample)), std::cell::Cell::new((0, Fx::ZERO, Fx::ZERO, Fx::ZERO, zero_sample))])
                .collect(),
            surf_exact_ways: std::array::from_fn(|_| std::cell::Cell::new(0)),
            support: (0..MOTOR_SUPPORT_BUCKETS)
                .map(|_| [std::cell::Cell::new((0, [Fx::ZERO; 2], 0, [Fx::ZERO; 4])), std::cell::Cell::new((0, [Fx::ZERO; 2], 0, [Fx::ZERO; 4]))])
                .collect(),
            support_ways: std::array::from_fn(|_| std::cell::Cell::new(0)),
        }
    }
}
impl MotorScratch {
    #[inline]
    fn next_pass(&self) {
        let next = self.gen.get().wrapping_add(1);
        if next == 0 {
            for s in &self.floor_clean { for w in s { let mut v = w.get(); v.0 = 0; w.set(v); } }
            for s in &self.floor_exact { for w in s { let mut v = w.get(); v.0 = 0; w.set(v); } }
            for s in &self.surf_clean { for w in s { let mut v = w.get(); v.0 = 0; w.set(v); } }
            for s in &self.surf_exact { for w in s { let mut v = w.get(); v.0 = 0; w.set(v); } }
            for s in &self.support { for w in s { let mut v = w.get(); v.0 = 0; w.set(v); } }
            for w in &self.floor_clean_ways { w.set(0); }
            for w in &self.floor_exact_ways { w.set(0); }
            for w in &self.surf_clean_ways { w.set(0); }
            for w in &self.surf_exact_ways { w.set(0); }
            for w in &self.support_ways { w.set(0); }
            self.gen.set(1);
        } else {
            self.gen.set(next);
        }
    }
    #[inline]
    fn pick_way(g: u32, g0: u32, g1: u32, bucket: usize, ways: &[std::cell::Cell<u64>]) -> usize {
        if g0 != g {
            0
        } else if g1 != g {
            1
        } else {
            let word = bucket >> 6;
            let bit = 1u64 << (bucket & 63);
            let m = ways[word].get();
            let w = usize::from(m & bit != 0);
            ways[word].set(m ^ bit);
            w
        }
    }
    #[inline]
    fn floor_at(&self, x: Fx, z: Fx, read: impl FnOnce() -> (Fx, bool)) -> Fx {
        let g = self.gen.get();
        let ix = (x.raw() >> 32) as i32;
        let iz = (z.raw() >> 32) as i32;
        let ch = (ix as u32).wrapping_mul(73_856_093) ^ (iz as u32).wrapping_mul(19_349_663);
        let ckey = ((ch ^ (ch >> 11)) as usize) & (MOTOR_CLEAN_BUCKETS - 1);
        let cset = &self.floor_clean[ckey];
        let c0 = cset[0].get();
        if c0.0 == g && c0.1 == ix && c0.2 == iz {
            return c0.3;
        }
        let c1 = cset[1].get();
        if c1.0 == g && c1.1 == ix && c1.2 == iz {
            return c1.3;
        }
        let a = x.raw() as u64;
        let b = z.raw() as u64;
        let eh = a.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ b.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let ekey = ((eh ^ (eh >> 32) ^ (eh >> 16)) as usize) & (MOTOR_EXACT_BUCKETS - 1);
        let eset = &self.floor_exact[ekey];
        let e0 = eset[0].get();
        if e0.0 == g && e0.1 == x && e0.2 == z {
            return e0.3;
        }
        let e1 = eset[1].get();
        if e1.0 == g && e1.1 == x && e1.2 == z {
            return e1.3;
        }
        let (height, clean) = read();
        if clean {
            let way = Self::pick_way(g, c0.0, c1.0, ckey, &self.floor_clean_ways);
            cset[way].set((g, ix, iz, height));
        } else {
            let way = Self::pick_way(g, e0.0, e1.0, ekey, &self.floor_exact_ways);
            eset[way].set((g, x, z, height));
        }
        height
    }
    #[inline]
    fn sample_at(
        &self,
        x: Fx,
        y: Fx,
        z: Fx,
        read: impl FnOnce() -> (nav::vehicle::support::Sample, bool),
    ) -> nav::vehicle::support::Sample {
        let g = self.gen.get();
        let ix = (x.raw() >> 32) as i32;
        let iz = (z.raw() >> 32) as i32;
        let ch = (ix as u32).wrapping_mul(73_856_093) ^ (iz as u32).wrapping_mul(19_349_663);
        let ckey = ((ch ^ (ch >> 11)) as usize) & (MOTOR_CLEAN_BUCKETS - 1);
        let cset = &self.surf_clean[ckey];
        let c0 = cset[0].get();
        if c0.0 == g && c0.1 == ix && c0.2 == iz {
            return c0.3;
        }
        let c1 = cset[1].get();
        if c1.0 == g && c1.1 == ix && c1.2 == iz {
            return c1.3;
        }
        let a = x.raw() as u64;
        let b = y.raw() as u64;
        let c = z.raw() as u64;
        let eh = a.wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ b.wrapping_mul(0xbf58_476d_1ce4_e5b9)
            ^ c.wrapping_mul(0x94d0_49bb_1331_11eb);
        let ekey = ((eh ^ (eh >> 32) ^ (eh >> 16)) as usize) & (MOTOR_EXACT_BUCKETS - 1);
        let eset = &self.surf_exact[ekey];
        let e0 = eset[0].get();
        if e0.0 == g && e0.1 == x && e0.2 == y && e0.3 == z {
            return e0.4;
        }
        let e1 = eset[1].get();
        if e1.0 == g && e1.1 == x && e1.2 == y && e1.3 == z {
            return e1.4;
        }
        let (sample, clean) = read();
        if clean {
            let way = Self::pick_way(g, c0.0, c1.0, ckey, &self.surf_clean_ways);
            cset[way].set((g, ix, iz, sample));
        } else {
            let way = Self::pick_way(g, e0.0, e1.0, ekey, &self.surf_exact_ways);
            eset[way].set((g, x, y, z, sample));
        }
        sample
    }
    #[inline]
    fn support_at(&self, pos: [Fx; 2], head: i32, read: impl FnOnce() -> [Fx; 4]) -> [Fx; 4] {
        let g = self.gen.get();
        let a = pos[0].raw() as u64;
        let b = pos[1].raw() as u64;
        let h = head as u32 as u64;
        let sh = a.wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ b.wrapping_mul(0xbf58_476d_1ce4_e5b9)
            ^ h.wrapping_mul(0x94d0_49bb_1331_11eb);
        let bucket = ((sh ^ (sh >> 32) ^ (sh >> 16)) as usize) & (MOTOR_SUPPORT_BUCKETS - 1);
        let set = &self.support[bucket];
        let s0 = set[0].get();
        if s0.0 == g && s0.1 == pos && s0.2 == head {
            return s0.3;
        }
        let s1 = set[1].get();
        if s1.0 == g && s1.1 == pos && s1.2 == head {
            return s1.3;
        }
        let floors = read();
        let way = Self::pick_way(g, s0.0, s1.0, bucket, &self.support_ways);
        set[way].set((g, pos, head, floors));
        floors
    }
}

std::thread_local! {
    static MOTOR_SCRATCH: std::cell::RefCell<Box<MotorScratch>> =
        std::cell::RefCell::new(Box::default());
}
#[inline]
fn with_motor_scratch<R>(f: impl FnOnce(&MotorScratch) -> R) -> R {
    MOTOR_SCRATCH.with(|slot| match slot.try_borrow_mut() {
        Ok(guard) => {
            guard.next_pass();
            f(&guard)
        }
        Err(_) => {
            let fallback = MotorScratch::default();
            fallback.next_pass();
            f(&fallback)
        }
    })
}

static TRAFFIC_PROBE_PASS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

#[inline]
pub(super) fn next_traffic_probe_pass() -> u64 {
    TRAFFIC_PROBE_PASS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[derive(Default)]
struct WorkerTrafficColumns {
    pass: u64,
    world_ptr: usize,
    rubble_ptr: usize,
    yielding: Vec<voxel::store::Mat>,
    underpass_ref: Option<(u32, u32)>,
    columns: nav::vehicle::Columns,
}

std::thread_local! {
    static TRAFFIC_COLUMNS: std::cell::RefCell<WorkerTrafficColumns> =
        std::cell::RefCell::new(WorkerTrafficColumns::default());
}

#[inline]
fn with_traffic_probe<'a, R>(
    w: &'a World,
    rubble: &'a nav::vehicle::Rubble,
    yielding: &[voxel::store::Mat],
    underpass_ref: Option<(u32, u32)>,
    pass_id: u64,
    f: impl FnOnce(&mut nav::vehicle::Probe<'a>) -> R,
) -> R {
    let world_ptr = w as *const World as usize;
    let rubble_ptr = rubble as *const nav::vehicle::Rubble as usize;
    TRAFFIC_COLUMNS.with(|slot| match slot.try_borrow_mut() {
        Ok(mut guard) => {
            if guard.pass != pass_id
                || guard.world_ptr != world_ptr
                || guard.rubble_ptr != rubble_ptr
                || guard.yielding.as_slice() != yielding
                || guard.underpass_ref != underpass_ref
            {
                guard.columns.clear();
                guard.pass = pass_id;
                guard.world_ptr = world_ptr;
                guard.rubble_ptr = rubble_ptr;
                guard.yielding.clear();
                guard.yielding.extend_from_slice(yielding);
                guard.underpass_ref = underpass_ref;
            }
            let cols = std::mem::take(&mut guard.columns);
            let mut probe = nav::vehicle::Probe::for_search(w, yielding, cols)
                .with_rubble(rubble)
                .with_underpass_ref_opt(underpass_ref);
            let out = f(&mut probe);
            guard.columns = probe.take_columns();
            out
        }
        Err(_) => {
            let mut probe = nav::vehicle::Probe::with_yield(w, yielding)
                .with_rubble(rubble)
                .with_underpass_ref_opt(underpass_ref);
            f(&mut probe)
        }
    })
}

const MAX_SEGMENT_PROOFS: usize = 32;

/// Transient memoized pose sequence for a future route segment (`seg_idx > cursor`).
/// Excluded from `save` and simulation hashes; dirty steps are invalidated via `Changed`
/// using exact `nav::vehicle::reach(shape)` bounds so partial craters only re-probe touched steps.
#[derive(Clone, Debug)]
struct VerifiedSegment {
    seg_from: [i32; 2],
    seg_to: [i32; 2],
    pose_head: i32,
    shape: nav::vehicle::Shape,
    world_dims: [u32; 3],
    yielding: Vec<voxel::store::Mat>,
    bbox_lo: [i32; 2],
    bbox_hi: [i32; 2],
    reach: i32,
    poses: Vec<Option<nav::vehicle::Pose>>,
}

enum CurrentSegmentCheck {
    Passable,
    SafePrefix([i32; 2]),
    Blocked,
}

struct ScratchSurface<'s, 'a, 'w> {
    scratch: &'s MotorScratch,
    probe: &'a std::cell::RefCell<nav::vehicle::Probe<'w>>,
}
impl nav::vehicle::support::Surface for ScratchSurface<'_, '_, '_> {
    #[inline]
    fn sample(&self, x: Fx, y: Fx, z: Fx) -> nav::vehicle::support::Sample {
        self.scratch
            .sample_at(x, y, z, || self.probe.borrow_mut().support_sample_cell(x, y, z))
    }
    #[inline]
    fn validity(&self, source: nav::vehicle::support::SupportRef) -> nav::vehicle::support::Validity {
        self.probe.borrow().source_validity(source)
    }
}

struct ScratchSurfaceRef<'s, 'a, 'p, 'w> {
    scratch: &'s MotorScratch,
    probe: &'a std::cell::RefCell<&'p mut nav::vehicle::Probe<'w>>,
}
impl nav::vehicle::support::Surface for ScratchSurfaceRef<'_, '_, '_, '_> {
    #[inline]
    fn sample(&self, x: Fx, y: Fx, z: Fx) -> nav::vehicle::support::Sample {
        self.scratch
            .sample_at(x, y, z, || self.probe.borrow_mut().support_sample_cell(x, y, z))
    }
    #[inline]
    fn validity(&self, source: nav::vehicle::support::SupportRef) -> nav::vehicle::support::Validity {
        self.probe.borrow().source_validity(source)
    }
}

#[cfg(test)]
struct MotorFloorMemo {
    clean_cells:[std::cell::Cell<Option<(i32,i32,Fx)>>;256],
    exact_cells:[std::cell::Cell<Option<(Fx,Fx,Fx)>>;128],
}
#[cfg(test)]
impl Default for MotorFloorMemo {
    fn default()->Self {
        Self{
            clean_cells:std::array::from_fn(|_|std::cell::Cell::new(None)),
            exact_cells:std::array::from_fn(|_|std::cell::Cell::new(None)),
        }
    }
}
#[cfg(test)]
impl MotorFloorMemo {
    #[cfg(test)]
    #[inline]
    fn at(&self,x:Fx,z:Fx,read:impl FnOnce()->Fx)->Fx {
        self.at_cell(x,z,||(read(),false))
    }
    #[inline]
    fn at_cell(&self,x:Fx,z:Fx,read:impl FnOnce()->(Fx,bool))->Fx {
        let ix=(x.raw()>>32) as i32;let iz=(z.raw()>>32) as i32;
        let ckey=((ix as u32).wrapping_mul(73_856_093)^(iz as u32).wrapping_mul(19_349_663)) as usize &255;
        if let Some((ox,oz,h))=self.clean_cells[ckey].get() {
            if ox==ix && oz==iz {return h;}
        }
        let a=x.raw() as u64;let b=z.raw() as u64;
        let ekey=((a^(a>>32)).wrapping_mul(73_856_093)^(b^(b>>32)).wrapping_mul(19_349_663)) as usize &127;
        if let Some((ox,oz,h))=self.exact_cells[ekey].get() {
            if ox==x && oz==z {return h;}
        }
        let (height,clean)=read();
        if clean {self.clean_cells[ckey].set(Some((ix,iz,height)));}
        else {self.exact_cells[ekey].set(Some((x,z,height)));}
        height
    }
}

/// Phase-local `Surface` wrapper within one immutable motor selection.
/// Never outlives a root commit.
#[cfg(test)]
struct MotorSurface<'a,'p,'w> {
    probe:&'a std::cell::RefCell<&'p mut nav::vehicle::Probe<'w>>,
    clean_cells:[std::cell::Cell<Option<(i32,i32,nav::vehicle::support::Sample)>>;256],
    exact_cells:[std::cell::Cell<Option<(Fx,Fx,Fx,nav::vehicle::support::Sample)>>;128],
}
#[cfg(test)]
impl<'a,'p,'w> MotorSurface<'a,'p,'w> {
    fn new(probe:&'a std::cell::RefCell<&'p mut nav::vehicle::Probe<'w>>)->Self {
        Self{
            probe,
            clean_cells:std::array::from_fn(|_|std::cell::Cell::new(None)),
            exact_cells:std::array::from_fn(|_|std::cell::Cell::new(None)),
        }
    }
}
#[cfg(test)]
impl nav::vehicle::support::Surface for MotorSurface<'_,'_,'_> {
    #[inline]
    fn sample(&self,x:Fx,y:Fx,z:Fx)->nav::vehicle::support::Sample {
        let ix=(x.raw()>>32) as i32;let iz=(z.raw()>>32) as i32;
        let ckey=((ix as u32).wrapping_mul(73_856_093)^(iz as u32).wrapping_mul(19_349_663)) as usize &255;
        if let Some((ox,oz,sample))=self.clean_cells[ckey].get() {
            if ox==ix && oz==iz {return sample;}
        }
        let a=x.raw() as u64;let b=y.raw() as u64;let c=z.raw() as u64;
        let ekey=((a^(a>>32)).wrapping_mul(73_856_093)
            ^(b^(b>>32)).wrapping_mul(83_492_791)
            ^(c^(c>>32)).wrapping_mul(19_349_663)) as usize &127;
        if let Some((ox,oy,oz,sample))=self.exact_cells[ekey].get() {
            if ox==x && oy==y && oz==z {return sample;}
        }
        let (sample,clean)=self.probe.borrow_mut().support_sample_cell(x,y,z);
        if clean {self.clean_cells[ckey].set(Some((ix,iz,sample)));}
        else {self.exact_cells[ekey].set(Some((x,y,z,sample)));}
        sample
    }
    #[inline]
    fn validity(&self,source:nav::vehicle::support::SupportRef)->nav::vehicle::support::Validity {
        self.probe.borrow().source_validity(source)
    }
}

/// Exact four-point support floors within one immutable motor selection only.
/// Two-way 128-set cache retains an entire 80-tick braking trajectory across
/// candidate trials without self-eviction; never outlives a root commit.
#[cfg(test)]
struct MotorSupportMemo {
    cells:[[std::cell::Cell<Option<([Fx;2],i32,[Fx;4])>>;2];128],
    ways:std::cell::Cell<u128>,
}
#[cfg(test)]
impl Default for MotorSupportMemo {
    fn default()->Self {
        Self{
            cells:std::array::from_fn(|_|[std::cell::Cell::new(None),std::cell::Cell::new(None)]),
            ways:std::cell::Cell::new(0),
        }
    }
}
#[cfg(test)]
impl MotorSupportMemo {
    #[inline]
    fn at(&self,pos:[Fx;2],head:i32,read:impl FnOnce()->[Fx;4])->[Fx;4] {
        let a=pos[0].raw() as u64;let b=pos[1].raw() as u64;let h=head as u32 as u64;
        let bucket=((a^(a>>32)).wrapping_mul(73_856_093)
            ^(b^(b>>32)).wrapping_mul(19_349_663)
            ^h.wrapping_mul(83_492_791)) as usize &127;
        let set=&self.cells[bucket];
        for way in 0..2 {
            if let Some((old_pos,old_head,floors))=set[way].get() {
                if old_pos==pos && old_head==head {return floors;}
            }
        }
        let floors=read();
        let way=if set[0].get().is_none() {0} else if set[1].get().is_none() {1} else {
            let m=self.ways.get();
            let w=((m>>bucket)&1) as usize;
            self.ways.set(m^(1u128<<bucket));
            w
        };
        set[way].set(Some((pos,head,floors)));
        floors
    }
}

/// Derived terrain facts only. Suspension and contacts still advance every tick.
#[derive(Clone, Copy, Debug)]
struct GroundMemo {
    position: [Fx; 2],
    head: i32,
    shape: nav::vehicle::Shape,
    pose: Option<nav::vehicle::Pose>,
    floors: Option<[Fx; 4]>,
}
impl GroundMemo {
    fn matches(&self, position: [Fx; 2], head: i32, shape: nav::vehicle::Shape) -> bool {
        self.position == position && self.head == head && self.shape == shape
    }
    fn touched(&self, changed: &nav::vehicle::Changed) -> bool {
        // Sum is a conservative radius for every rotated footprint, contact
        // span and grade probe; changes anywhere in a column invalidate it.
        let r = self.shape.half[0].abs()
            + self.shape.half[1].abs()
            + self.shape.span.abs()
            + self.shape.step.abs()
            + self.shape.detail_halo()
            + 4;
        changed.touches(
            self.position.map(|p| p.to_int_trunc() - r),
            self.position.map(|p| p.to_int_trunc() + r),
        )
    }
}
impl Obstacle {
    pub(super) fn of_unit(u: &super::RangeUnit) -> Self {
        let mut obstacle = Self::of(&u.motion, &u.body);
        let can_move = u.status.alive && u.status.engine && u.motion.can_drive(u.mobility);
        obstacle.moving &= can_move;
        obstacle.has_goal &= can_move;
        if !u.status.alive {
            obstacle.wreck = true;
            match u.wreck_occupied_top() {
                Some(i32::MIN) => {
                    obstacle.height = Fx::ZERO;
                    obstacle.half = [Fx::ZERO; 2];
                }
                Some(top_y) => {
                    let actual = Fx::from_int(top_y).sub(obstacle.pos[1]).max(Fx::ONE);
                    if !u.motion.emplaced && !u.motion.rigs.is_empty() {
                        let collapsed_cap = obstacle
                            .height
                            .sub(u.motion.root_clearance)
                            .max(Fx::from_int(16));
                        obstacle.height = actual.min(collapsed_cap);
                    } else {
                        obstacle.height = actual;
                    }
                }
                None => {
                    if !u.motion.emplaced && !u.motion.rigs.is_empty() {
                        obstacle.height = obstacle
                            .height
                            .sub(u.motion.root_clearance)
                            .max(Fx::from_int(16));
                    }
                }
            }
        }
        obstacle
    }
    pub fn of(m: &Motion, b: &UnitBody) -> Self {
        let has_goal = m.enabled && !m.emplaced && m.destination.is_some();
        Self {
            moving: has_goal
                && m.blocked_ticks < m.navigation.recovery_ticks
                && m.escape_left == 0,
            has_goal,
            wreck: false,
            pos: m.pos,
            height: Fx::from_ratio(b.vol.ny as i32 * b.mm as i32, voxel::unit::WORLD_MM as i32),
            clearance: if m.rigs.is_empty() {
                Fx::ZERO
            } else {
                m.root_clearance
            },
            // A biped's navigation footprint stays stable while its torso
            // turns. Otherwise a square's diagonal wedges it between objects
            // even though neither foot has moved toward either obstacle.
            // Articulated hit geometry remains in the unit's damage volumes.
            head: if m.leg_side_guard { 0 } else { m.drive.head },
            half: [
                Fx::from_ratio(
                    b.vol.nx as i32 * b.mm as i32,
                    2 * voxel::unit::WORLD_MM as i32,
                ),
                Fx::from_ratio(
                    b.vol.nz as i32 * b.mm as i32,
                    2 * voxel::unit::WORLD_MM as i32,
                ),
            ],
        }
    }
    fn overlaps_height(&self, y: Fx, height: Fx) -> bool {
        self.height == Fx::ZERO || height == Fx::ZERO
            || (self.pos[1] < y.add(height) && y < self.pos[1].add(self.height))
    }
    #[inline]
    fn is_spider_footprint(&self, include_effective: bool) -> bool {
        (self.half[0] == Fx::from_int(88)
            && (self.half[1] == Fx::from_int(80) || self.half[1] == Fx::from_int(84)))
            || (include_effective
                && self.half[0] == Fx::from_int(56)
                && self.half[1] == Fx::from_int(56))
    }
    #[inline]
    fn walker_cross_caps(&self) -> (Fx, Fx) {
        let cm_per_unit = (i32::from(voxel::unit::WORLD_MM) / 10).max(1);
        let wt = &stock_packs().walking_terrain;
        if (self.half[0] >= Fx::from_int(160) && self.half[1] >= Fx::from_int(160))
            || (self.half[0] == Fx::from_int(52) && self.half[1] == Fx::from_int(60))
        {
            (
                Fx::from_int((wt.biped.max_step_cm / cm_per_unit).max(1)),
                Fx::from_int(11),
            )
        } else if self.is_spider_footprint(true) {
            (
                Fx::from_int(spider_tuning().step.max(1)),
                Fx::from_int(54),
            )
        } else if (self.half[0] == Fx::from_int(72) && self.half[1] == Fx::from_int(72))
            || (self.half[0] == Fx::from_int(24) && self.half[1] == Fx::from_int(24))
        {
            (
                Fx::from_int((wt.multiped.max_step_cm / cm_per_unit).max(1)),
                Fx::from_int(32),
            )
        } else {
            (
                Fx::from_int((wt.biped.max_step_cm / cm_per_unit).max(1)),
                Fx::ZERO,
            )
        }
    }
    #[inline]
    fn walker_can_cross_wreck(walker: &Self, wreck: &Self) -> bool {
        let wreck_top = wreck.pos[1].add(wreck.height);
        if wreck_top > walker.pos[1].add(walker.clearance) {
            return false;
        }
        let (step_limit, straddle_half) = walker.walker_cross_caps();
        if wreck_top <= walker.pos[1].add(step_limit) {
            return true;
        }
        let eff = wreck.base_half(walker);
        eff[0].min(eff[1]) <= straddle_half
    }
    pub(super) fn overlaps_obstacle(&self, other: &Self) -> bool {
        if (self.wreck && self.half == [Fx::ZERO; 2])
            || (other.wreck && other.half == [Fx::ZERO; 2])
        {
            return false;
        }
        if !self.overlaps_height(other.pos[1], other.height) {
            return false;
        }
        if self.height > Fx::ZERO && other.height > Fx::ZERO {
            if other.wreck
                && !self.wreck
                && self.clearance > Fx::ZERO
                && Self::walker_can_cross_wreck(self, other)
            {
                return false;
            }
            if self.wreck
                && !other.wreck
                && other.clearance > Fx::ZERO
                && Self::walker_can_cross_wreck(other, self)
            {
                return false;
            }
        }
        true
    }
    fn base_half(&self, vs: &Self) -> [Fx; 2] {
        let vs_giant = (vs.wreck || vs.height >= Fx::from_int(300))
            && vs.half[0] >= Fx::from_int(160)
            && vs.half[1] >= Fx::from_int(160);
        if (self.wreck || self.height >= Fx::from_int(300))
            && self.half[0] >= Fx::from_int(160)
            && self.half[1] >= Fx::from_int(160)
        {
            if !vs_giant {
                [
                    self.half[0].min(Fx::from_int(52)),
                    self.half[1].min(Fx::from_int(60)),
                ]
            } else {
                [
                    self.half[0].min(Fx::from_int(72)),
                    self.half[1].min(Fx::from_int(88)),
                ]
            }
        } else if (self.wreck || (self.height >= Fx::from_int(85) && self.height <= Fx::from_int(115)))
            && self.half[0] == Fx::from_int(72)
            && self.half[1] == Fx::from_int(72)
        {
            [Fx::from_int(24), Fx::from_int(24)]
        } else if (self.wreck || (self.height >= Fx::from_int(85) && self.height <= Fx::from_int(115)))
            && self.is_spider_footprint(false)
        {
            if vs_giant {
                [Fx::from_int(42), Fx::from_int(42)]
            } else {
                [Fx::from_int(56), Fx::from_int(56)]
            }
        } else {
            self.half
        }
    }
    pub(super) fn effective_half(&self, vs: &Self) -> [Fx; 2] {
        if self.height <= Fx::ZERO || vs.height <= Fx::ZERO {
            return self.half;
        }
        self.base_half(vs)
    }
    pub(super) fn penetration(&self, other: &Self) -> Fx {
        if !self.overlaps_obstacle(other) { return Fx::ZERO; }
        let self_half = self.effective_half(other);
        let other_half = other.effective_half(self);
        // A rotation cannot extend either hull beyond the sum of its half
        // extents. Reject distant pairs before trigonometry and four SAT axes.
        let reach = self_half[0]
            .add(self_half[1])
            .add(other_half[0])
            .add(other_half[1]);
        if other.pos[0].sub(self.pos[0]).abs() > reach
            || other.pos[2].sub(self.pos[2]).abs() > reach
        {
            return Fx::ZERO;
        }
        let axes = |head: i32| {
            let c = angle::cos(head);
            let s = angle::sin(head);
            [[c, s], [s.neg(), c]]
        };
        let a = axes(self.head);
        let b = axes(other.head);
        let dot = |u: [Fx; 2], v: [Fx; 2]| u[0].mul(v[0]).add(u[1].mul(v[1]));
        let delta = [other.pos[0].sub(self.pos[0]), other.pos[2].sub(self.pos[2])];
        let mut depth = Fx::MAX;
        for n in a.iter().chain(&b) {
            let ra = dot(*n, a[0])
                .abs()
                .mul(self_half[0])
                .add(dot(*n, a[1]).abs().mul(self_half[1]));
            let rb = dot(*n, b[0])
                .abs()
                .mul(other_half[0])
                .add(dot(*n, b[1]).abs().mul(other_half[1]));
            let overlap = ra.add(rb).sub(dot(delta, *n).abs());
            // Zero is the minimum possible answer. Most pairs are far
            // apart; a separating axis makes the other three unnecessary.
            if overlap <= Fx::ZERO {
                return Fx::ZERO;
            }
            depth = depth.min(overlap);
        }
        depth
    }
    /// Path search uses the same small contact tolerance as movement.
    fn blocks_route(&self, other: &Self) -> bool {
        self.penetration(other) > HULL_CONTACT_SLOP
    }
    fn within(&self, from: [Fx; 2], radius: Fx) -> bool {
        let reach = radius.add(self.half[0].max(self.half[1]));
        self.pos[0].sub(from[0]).abs() <= reach && self.pos[2].sub(from[1]).abs() <= reach
    }
}
// Allow up to 40 cm of hull-edge contact for both moving units and
// emplacements; beyond it, an existing penetration may only decrease.
pub(super) const HULL_CONTACT_SLOP: Fx = Fx::from_int(4);
fn hull_contact_blocks(previous: &Obstacle, candidate: &Obstacle, other: &Obstacle) -> bool {
    blocks_at_depth(previous, candidate, other, HULL_CONTACT_SLOP)
}
fn blocks_at_depth(previous: &Obstacle, candidate: &Obstacle, other: &Obstacle, allowed: Fx) -> bool {
    let penetration = candidate.penetration(other);
    if penetration <= allowed { return false; }
    let before = previous.penetration(other);
    if penetration != before { return penetration > before; }
    // A hull already touching a long side must be able to slide out along it.
    // Equal SAT depth alone used to reject that escape on every tick. Do not
    // allow the symmetric move toward the other hull's centre.
    let distance = |p: &Obstacle| {
        let x = p.pos[0].sub(other.pos[0]);
        let z = p.pos[2].sub(other.pos[2]);
        x.mul(x).add(z.mul(z))
    };
    distance(candidate) <= distance(previous)
}
/// A chunk can settle inside the conservative hull box after a burst.
/// Once there is a route to follow, try a normal straight gear that moves
/// the chassis away. Admission still checks the original SAT depths.
fn depart_lodged_wreck(
    previous: Obstacle,
    wreck: &Obstacle,
    old: Drive,
    speed: Fx,
    lim: &Limits,
    factor: Fx,
) -> Option<(Drive, drive::Move, Obstacle)> {
    if !wreck.wreck || wreck.moving {
        return None;
    }
    let before = previous.penetration(wreck);
    if before <= HULL_CONTACT_SLOP {
        return None;
    }
    let x = previous.pos[0].sub(wreck.pos[0]);
    let z = previous.pos[2].sub(wreck.pos[2]);
    let c = angle::cos(old.head);
    let s = angle::sin(old.head);
    let along = x.mul(c).add(z.mul(s));
    let gear = if along < Fx::ZERO { speed.neg() } else { speed };
    let (drive, mut step) = drive::advance(old, old.head, gear, lim, factor, Fx::from_ratio(1, TICKS));
    if drive.head != old.head || x.mul(step.dx).add(z.mul(step.dz)) <= Fx::ZERO {
        return None;
    }
    let mut candidate = previous;
    candidate.pos[0] = previous.pos[0].add(step.dx);
    candidate.pos[2] = previous.pos[2].add(step.dz);
    let after = candidate.penetration(wreck);
    if after > before {
        // Q32.32 rounds the drive vector and both terms of the separation
        // projection down independently. A tangent can gain up to three
        // low bits. Round the endpoint outward and retest, keeping the
        // physical contact threshold and the no-deepening rule unchanged.
        if after.raw() - before.raw() > 3 {
            return None;
        }
        let side = z.mul(c).sub(x.mul(s));
        let outward = Fx(8 * side.raw().signum());
        step.dx = step.dx.sub(s.mul(outward));
        step.dz = step.dz.add(c.mul(outward));
        candidate.pos[0] = previous.pos[0].add(step.dx);
        candidate.pos[2] = previous.pos[2].add(step.dz);
    }
    (!hull_contact_blocks(&previous, &candidate, wreck)).then_some((drive, step, candidate))
}
/// Manoeuvres in one escape cycle: astern, ahead, then each turning both ways.
const ESCAPES: u32 = 6;
// One spider edge probes a much wider footprint than a tank edge. The shared
// node allowance is therefore not a shared time allowance in a large battle.
const SPIDER_SEARCH_SLICE: usize = 96;
/// Farthest a burst pushes a hull, world units from its centre (ADR-286).
const IMPULSE_REACH: i32 = 64;
/// How far from the edge of the world an order may still be given, world
/// units (ADR-315). A hull needs room to turn at the far end of a route,
/// and the planner's goal ring reaches four cells.
pub(super) const EDGE: i32 = 40;
/// The widest world these checks accept when the world itself is not at
/// hand: they guard a restored snapshot against nonsense, and the exact
/// bound is the world's own, where the world is known.
const MAX_SIDE: i32 = 16384;
const LEGACY_SNAPSHOT_HEIGHT: i32 = 384;

/// Active opening detour subgoal selected by `DamageRouteHead` for an asymmetrically damaged
/// walker (`SE(2) x C2` heading-equivariant). Holds the detour waypoint across early limb-debris
/// `terrain_changed` replans until the missing hip clears `clearance` units laterally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DamageOpeningDetour {
    pub waypoint: [i32; 2],
    pub final_goal: [i32; 2],
    pub origin: [i32; 2],
    pub head: i32,
    pub away_sign: i32,
    pub clearance: i32,
    pub ticks_elapsed: u32,
}

/// The second 16-bit phase belongs either to a pair of rolling lanes
/// or to the feet of a hybrid. The body determines which at load time.
#[derive(Clone, Copy, Debug)]
enum Wheels {
    None,
    Axles(i32),
    Hybrid(i32),
}

#[derive(Clone, Debug)]
pub struct Motion {
    /// Immutable template capability, reconstructed before loading motion.
    /// This is not a tuned speed and does not add saved state.
    pub(super) emplaced: bool,
    /// From the same immutable load paths as the terrain. Rebuilt on restore.
    pub(super) root_grid: Option<std::sync::Arc<super::foundation::RootGrid>>,
    /// Reconstructed from kind; turn cadence and contact limits for Walker 04.
    walker_turn_guard: bool,
    /// Two-legged articulated rigs keep their contacts on their own sides.
    leg_side_guard: bool,
    /// First-line local yard detours for ground vehicles.
    /// Reconstructed capability, not saved state or a movement-speed setting.
    flat_detours: bool,
    /// Rebuilt from the template on restore, like the motor limits.
    tracked_drive: bool,
    pub pos: [Fx; 3],
    pub drive: Drive,
    pub hull: Chassis,
    /// One saved angle per locomotion mode: stride, rolling phase, or
    /// the trailing chassis heading relative to the parent.
    pub phase: i32,
    wheels: Wheels,
    pub path: Vec<[i32; 2]>,
    pub cursor: usize,
    pub destination: Option<[i32; 2]>,
    /// The current route ends at a checked intermediate point, not the order.
    pub partial_path: bool,
    pub route: Vec<[i32; 2]>,
    pub waypoint: usize,
    pub laps: u32,
    pub enabled: bool,
    /// Derived from the authoritative actor order before each motion phase.
    pub(crate) pilot: Option<[i8; 2]>,
    pub blocked: bool,
    pub chassis: modding::tuning::Chassis,
    pub speed: i32,
    pub step: i32,
    /// Terrain acceptance, distinct from the damaged hull's roll limit.
    terrain_tilt_pct: i32,
    terrain_approach_pct: i32,
    pub arrival: i32,
    pub alignment: i32,
    pub replan: u32,
    /// Yielding cells the hull stood in after this tick's move: the cut the
    /// range turns into debris. Transient; recomputed every step.
    pub cut: Vec<[u32; 3]>,
    /// Support floors used by the last suspension step, for diagnostics.
    pub floors: [Fx; 4],
    /// Planting state of each leg, in leg order (ADR-279); empty for a
    /// tracked hull. Saved.
    pub feet: Vec<crate::gait::Foot>,
    /// Legs that left the body whole (ADR-278): they neither step nor
    /// carry (ADR-280). Saved.
    pub legs_lost: Vec<bool>,
    /// Legs that lost more than the buckling share of their links
    /// (ADR-281): folded under the hip, carrying nothing. Saved.
    pub legs_buckled: Vec<bool>,
    /// Sideways velocity a burst gave the hull, world units per second in
    /// the horizontal plane (ADR-286); the brakes and the terrain spend it.
    /// Saved.
    pub shove: V3,
    /// Contact generated during this motion tick: index in `others` and
    /// incoming velocity along the line to that hull. Consumed by the
    /// range after all actors have committed their positions, never saved.
    contact: Option<(usize, V3)>,
    /// Attempted velocity before admission/braking in this motion phase.
    /// Derived scratch, reset each phase and never saved or hashed.
    contact_velocity: V3,
    /// Derived swept collision candidates; rebuilt from live hulls every step.
    contact_candidates: traffic_index::CollisionCandidates,
    /// Consumed by the next step; derived from the immutable traffic phase.
    traffic_hint: Option<TrafficHint>,
    /// Destroyed hulk's own `STRUCTURE_KIND` ID (`(slot as u64) & ID_MASK`),
    /// excluded from `Probe` floor/support queries so a collapsing wreck never
    /// rests its feet or suspension on its own carapace/limbs. Derived per-tick.
    excluded_wreck_structure: Option<u64>,
    /// Derived per-tick sparse 2-layer underpass/tunnel floor hint `(ref_y, min_headroom)`.
    /// Always `None` on rail-free maps (zero overhead and bit-identical behavior).
    underpass_ref: Option<(u32, u32)>,
    /// Bounded opt-in diagnostics; observations never enter save/hash state.
    anchor_trace: Option<Box<crate::gait::AnchorTrace>>,
    /// Optional per-instance ML policy override for offline training and A/B tests;
    /// `None` uses the immutable stock pack `data/walking-ml.ron`. Never saved.
    ml_override: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
    /// Optional per-instance walking-terrain capability override for zero-recompile sweeps;
    /// `None` uses the immutable stock pack `data/walking-terrain.ron`. Never saved.
    terrain_override: Option<std::sync::Arc<modding::walking_terrain::Tuning>>,
    /// Optional per-instance spider step ceiling override (`data/spider.ron`). Never saved.
    spider_step_override: Option<i32>,
    /// Optional per-instance heavy walker turn step override (`data/walker-rig.ron`). Never saved.
    walker_turn_step_override: Option<i32>,
    /// Standing and walking pelvis crouch offset derived from `.ron` rig data. Never saved.
    ride_drop: Fx,
    /// Legs computed once from the body.
    rigs: Vec<crate::gait::LegRig>,
    /// Pristine root's lowest occupied row; legs are separate articulated volumes.
    /// Derived once, never a second terrain query or a saved state variable.
    root_clearance: Fx,
    terrain_detail: i32,
    /// Derived freshness gate: restored evidence is checked before admission.
    support_fresh:bool,
    /// Share of a buckled leg's rest reach its foot keeps, thousandths
    /// (ADR-288), from the integrity data.
    fold_milli: u32,
    /// Clearance of a walker with fewer than two legs carrying, per cent
    /// of the ride's (ADR-304), from the integrity data.
    collapse_pct: i32,
    // Installed engine sizing is based on the pristine machine. Losing armour
    // must not silently resize the motor each movement tick.
    drive_scale: Fx,
    /// Derived from the same initial body mass as drive_scale; no tick history.
    surface_loss: Fx,
    /// Derived gait geometry; live chassis inputs are checked before reuse.
    /// Not serialized and never an answer about terrain or body integrity.
    step_cycle: drive::StepCycleCache,
    navigation: modding::navigation::Navigation,
    /// Maximum graph work per tick for this hull's footprint, derived from
    /// its kind and therefore restored with the body rather than serialized.
    search_slice_limit: usize,
    /// Reconstructed from the unit kind, never a mutable search state.
    coarse_local_grade: bool,
    /// Nodes expanded and poses probed by the last plan: diagnostics, not
    /// state.
    pub last_plan: [u32; 2],
    /// Columns scanned and surface samples taken by it (P-29).
    pub last_probe: [u64; 2],
    /// Window candidate trials rejected during the last motor step; diagnostics, not state.
    pub last_window_rejections: u32,
    /// First transition refusal reason encountered during the last motor step; diagnostics, not state.
    pub last_window_reason: Option<TransitionReason>,
    /// A route search still walking its frontier (ADR-306). An existing
    /// route remains usable while its replacement is pending; every step
    /// still checks the current terrain and hulls. CoW `Arc` makes
    /// speculative `Motion::clone()` `O(1)`.
    hunt: Option<std::sync::Arc<nav::vehicle::Hunt>>,
    /// A whole-map search still walking under the range's shared work
    /// allowance (ADR-680). Like `hunt`, it keeps the current route usable
    /// while it runs. Saved by the range in its own snapshot section.
    coarse: Option<std::sync::Arc<CoarsePending>>,
    /// Coarse work this hull may spend in the current call; `None` runs a
    /// coarse search to its end at once (a hull stepped outside a range).
    /// Scratch set by the range before each call; never saved.
    coarse_budget: Option<u64>,
    /// Coarse work spent since the range last set the allowance. Scratch.
    coarse_spent: u64,
    /// True if any coarse-planner branch inspected or touched `coarse_budget`
    /// since the range last called `allow_coarse`. Scratch; never saved.
    coarse_touched: bool,
    /// The coming call sets a fine search up without walking it
    /// (ADR-691): the range's continuation shares pay its work. Scratch
    /// set by the range around a call; never saved.
    fine_unwalked: bool,
    /// The last call walked a fine search's start in place. Scratch read
    /// back by the range, which charges its start allowance (ADR-691).
    walked_start: bool,
    /// Scratch result for scheduling the just-completed search. Later
    /// recovery decisions use the saved pair (blocked, needs_recovery).
    dry: bool,
    /// Yielding vegetation this hull fells instead of treating as a wall.
    yielding: Vec<voxel::store::Mat>,
    blocked_ticks: u32,
    /// Ticks left in the current escape manoeuvre; zero while following
    /// the plan.
    escape_left: u32,
    /// Escape manoeuvres begun since the last waypoint. The next one to
    /// try cycles astern, ahead, then astern and ahead turning each way
    /// (ADR-275).
    escape: u32,
    /// A completed refusal needs recovery: either no start exit, or an
    /// exhausted reachable pocket. Saved in the former stranded flag.
    needs_recovery: bool,
    recovery_head: i32,
    recovery_origin: [Fx; 2],
    next_plan: u32,
    /// The range hands out permission to begin a search each tick
    /// (ADR-312); `started` reports back whether this hull used it. Both
    /// are scratch for the tick, not state: the range sets them before
    /// every step, and a hull stepped by anything else may always begin.
    may_start: bool,
    /// Per-tick continuation allowance assigned by the range. Scratch,
    /// recomputed before motion after loading; standalone callers use tuning.
    resume_budget: Option<usize>,
    /// This tick's validated continuation was run before spatially ordered
    /// motion. Never serialized; the enclosing tick is atomic.
    prepared_hunt: bool,
    /// Newly accepted route awaiting corridor string-pulling in the current call.
    unsmoothed_plan: bool,
    /// Notification applied before shared admission in this atomic motion
    /// phase. Consumed by the physical step, never saved or hashed.
    prepared_terrain_change: bool,
    /// Pure terrain answers carried between ticks; changed pages are dropped
    /// before each use. Scratch only, never serialized.
    terrain_columns: nav::vehicle::Columns,
    ground_memo: Option<GroundMemo>,
    /// Transient future-segment clearance proofs (`seg_idx > cursor`); never saved or hashed.
    segment_proofs: Vec<VerifiedSegment>,
    seen_world_source: (usize, usize, u64),
    /// Transient cap supplied by the range's fragment room before each tick.
    /// Standalone motion retains the complete cut list.
    pub(crate) cut_limit: usize,
    /// Scratch inside one atomic range tick; never saved or hashed.
    defer_feet: bool,
    pending_feet: Option<FeetStep>,
    prepared_feet: Option<PreparedFeet>,
    started: bool,
    damage_detour: Option<DamageOpeningDetour>,
    suppress_damage_opening: bool,
}
/// Fair continuation shares in stable slot order. Rotate the remainder so
/// even a total smaller than the number of hunts cannot starve a slot.
pub(super) fn resume_share(
    total: usize,
    cap: usize,
    count: usize,
    rank: usize,
    tick: u32,
) -> usize {
    if count == 0 {
        return 0;
    }
    let offset = (rank + count - tick as usize % count) % count;
    (total / count + usize::from(offset < total % count)).min(cap)
}
pub(super) fn spider_tuning() -> &'static modding::spider::Tuning {
    static T: std::sync::OnceLock<modding::spider::Tuning> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        modding::spider::Tuning::from_ron(include_str!("../../../data/spider.ron"))
            .expect("spider tuning")
    })
}
/// The stock packs every hull is built from, parsed once per process
/// (analysis 240, B2): four RON files per unit made a 60-unit layout parse
/// 240 files. Each is a pure function of a compiled-in constant, so the
/// cache is that constant, not state.
struct StockPacks {
    tracked_motion: modding::tracked_motion::Tuning,
    terrain_motion: modding::terrain_motion::Tuning,
    walking_terrain: modding::walking_terrain::Tuning,
    walking_ml: modding::walking_ml::Tuning,
    sim: crate::Tuning,
    course: modding::range::RangeCourse,
    navigation: modding::navigation::Navigation,
    integrity: modding::integrity::Integrity,
}
pub fn stock_walking_ml() -> &'static modding::walking_ml::Tuning {
    &stock_packs().walking_ml
}
#[inline]
pub(super) fn tracked_step_height() -> i32 {
    stock_packs().course.step_height.max(1)
}
/// Shared by initial roster placement, course reload and factory production.
pub(super) fn course_speed(kind:modding::range::RangeUnitKind,c:&modding::range::RangeCourse)->i32 {
    use modding::range::RangeUnitKind::*;
    if kind.emplacement() {0}
    else if let Some(speed)=stock_packs().tracked_motion.speed(kind,c.tank_speed) {speed}
    else {match kind {
        Spider=>spider_tuning().speed,
        Commander=>((c.walker_speed*9/10).max(1)/3).max(1),
        Walker04=>(c.walker_speed*9/10).max(1),
        RailLoco | RailWagon | RailDeck | RailBorer => 120,
        _=>c.walker_speed,
    }}
}
fn stock_packs() -> &'static StockPacks {
    static P: std::sync::OnceLock<StockPacks> = std::sync::OnceLock::new();
    P.get_or_init(|| StockPacks {
        terrain_motion: modding::terrain_motion::Tuning::from_ron(include_str!("../../../data/terrain-motion.ron")).expect("terrain motion"),
        tracked_motion: modding::tracked_motion::Tuning::from_ron(include_str!("../../../data/tracked-motion.ron")).expect("tracked motion"),
        walking_terrain: modding::walking_terrain::Tuning::from_ron(include_str!("../../../data/walking-terrain.ron")).expect("walking terrain"),
        walking_ml: modding::walking_ml::Tuning::from_ron(include_str!("../../../data/walking-ml.ron")).expect("walking ml"),
        sim: crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).expect("tuning"),
        course: modding::range::RangeLayout::from_ron(include_str!(
            "../../../data/range-cover.ron"
        ))
        .expect("range tuning")
        .course
        .expect("course tuning"),
        navigation: modding::navigation::Navigation::from_ron(include_str!(
            "../../../data/range-navigation.ron"
        ))
        .expect("navigation"),
        integrity: modding::integrity::Integrity::from_ron(include_str!(
            "../../../data/unit-integrity.ron"
        ))
        .expect("unit integrity tuning"),
    })
}
impl Motion {
    #[inline]
    pub(super) fn stable_hull_head(&self) -> bool {
        self.leg_side_guard
    }
    #[inline]
    pub(crate) fn damage_detour(&self) -> Option<DamageOpeningDetour> {
        self.damage_detour
    }
    #[inline]
    pub(crate) fn set_damage_detour(&mut self, detour: Option<DamageOpeningDetour>) {
        self.damage_detour = detour;
    }
    #[inline]
    fn active_search_destination(&self) -> Option<[i32; 2]> {
        self.damage_detour
            .filter(|d| Some(d.final_goal) == self.destination)
            .map(|d| d.waypoint)
            .or(self.destination)
    }
    pub(super) fn omnidirectional_walk(&self) -> bool {
        self.leg_side_guard
    }
    /// Bipeds and 8-legged radial walkers translate toward the next foothold while turning.
    /// Derived from saved route state, so lead/traffic agree after restore too.
    fn travel_direction(&self) -> [Fx; 2] {
        if self.omnidirectional_walk() && self.pilot.is_none() && self.escape_left == 0 {
            if let Some(goal) = self
                .path
                .get(self.cursor)
                .copied()
                .or(self.active_search_destination())
            {
                let d = [Fx::from_int(goal[0]).sub(self.pos[0]), Fx::from_int(goal[1]).sub(self.pos[2])];
                let length = d[0].mul(d[0]).add(d[1].mul(d[1])).sqrt();
                if length > Fx::ZERO { return d.map(|v| v.div(length)); }
            }
        }
        [angle::cos(self.drive.head), angle::sin(self.drive.head)]
    }
    pub(crate) fn velocity(&self) -> V3 {
        let direction = self.travel_direction();
        V3::new(direction[0].mul(self.drive.vel), Fx::ZERO, direction[1].mul(self.drive.vel))
    }
    /// Actual travel includes reversing and walkers' lateral route motion.
    /// At rest the chassis heading is the neutral direction of its weapons.
    pub(crate) fn travel_heading(&self) -> i32 {
        if self.drive.vel == Fx::ZERO { return self.drive.head; }
        let forward = if self.omnidirectional_walk() && self.pilot.is_none() && self.escape_left == 0 {
            self.path.get(self.cursor).copied().or(self.active_search_destination()).and_then(|goal| {
                let dx=Fx::from_int(goal[0]).sub(self.pos[0]);
                let dz=Fx::from_int(goal[1]).sub(self.pos[2]);
                (dx!=Fx::ZERO || dz!=Fx::ZERO).then(||angle::atan2(dz.raw(),dx.raw()))
            }).unwrap_or(self.drive.head)
        } else {self.drive.head};
        angle::norm(forward + if self.drive.vel < Fx::ZERO {angle::FULL/2} else {0})
    }
    fn invalidate_ground(&mut self, changed: Option<&nav::vehicle::Changed>) {
        if self
            .ground_memo
            .as_ref()
            .is_some_and(|m| changed.is_none_or(|c| m.touched(c)))
        {
            self.ground_memo = None;
        }
        self.dirty_segment_proofs(changed);
    }
    #[inline]
    fn sync_world_source(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        changed: Option<&nav::vehicle::Changed>,
    ) {
        let cur = (w as *const World as usize, rubble as *const nav::vehicle::Rubble as usize, w.mutation_epoch());
        if self.seen_world_source != cur {
            if self.seen_world_source.0 != 0
                && (self.seen_world_source.0 != cur.0 || changed.is_none_or(|c| c.is_empty()))
            {
                self.terrain_columns.clear();
                self.ground_memo = None;
                self.segment_proofs.clear();
            }
            self.seen_world_source = cur;
        }
    }
    fn dirty_segment_proofs(&mut self, changed: Option<&nav::vehicle::Changed>) {
        if self.segment_proofs.is_empty() {
            return;
        }
        let Some(changed) = changed else {
            self.segment_proofs.clear();
            return;
        };
        if changed.is_empty() {
            return;
        }
        for entry in &mut self.segment_proofs {
            if !changed.touches(entry.bbox_lo, entry.bbox_hi) {
                continue;
            }
            let steps = entry.poses.len().saturating_sub(1);
            if steps == 0 {
                entry.poses.fill(None);
                continue;
            }
            let r = entry.reach;
            let dx = entry.seg_to[0] - entry.seg_from[0];
            let dz = entry.seg_to[1] - entry.seg_from[1];
            for (step, slot) in entry.poses.iter_mut().enumerate() {
                if slot.is_none() {
                    continue;
                }
                let ratio = Fx::from_ratio(step as i32, steps as i32);
                let px = Fx::from_int(entry.seg_from[0])
                    .add(Fx::from_int(dx).mul(ratio))
                    .to_int_trunc();
                let pz = Fx::from_int(entry.seg_from[1])
                    .add(Fx::from_int(dz).mul(ratio))
                    .to_int_trunc();
                if changed.touches([px - r, pz - r], [px + r + 1, pz + r + 1]) {
                    *slot = None;
                }
            }
        }
    }
    fn ground_slot(
        memo: &mut Option<GroundMemo>,
        position: [Fx; 2],
        head: i32,
        shape: nav::vehicle::Shape,
    ) -> &mut GroundMemo {
        if memo
            .as_ref()
            .is_none_or(|m| !m.matches(position, head, shape))
        {
            *memo = Some(GroundMemo {
                position,
                head,
                shape,
                pose: None,
                floors: None,
            });
        }
        memo.as_mut().expect("prepared ground slot")
    }
    fn cached_pose(
        memo: &mut Option<GroundMemo>,
        probe: &mut nav::vehicle::Probe<'_>,
        position: [Fx; 2],
        head: i32,
        shape: nav::vehicle::Shape,
    ) -> nav::vehicle::Pose {
        let slot = Self::ground_slot(memo, position, head, shape);
        *slot
            .pose
            .get_or_insert_with(|| probe.pose_crush_flag(position, head, shape))
    }
    fn cached_floors(
        memo: &mut Option<GroundMemo>,
        probe: &mut nav::vehicle::Probe<'_>,
        position: [Fx; 2],
        head: i32,
        shape: nav::vehicle::Shape,
    ) -> [Fx; 4] {
        let slot = Self::ground_slot(memo, position, head, shape);
        *slot
            .floors
            .get_or_insert_with(|| probe.support_floors(position, head, shape))
    }
    /// Cheap local traffic advice, without any terrain search or route edit.
    pub(super) fn traffic_hint(
        &self,
        b: &UnitBody,
        id: usize,
        traffic: &[Traffic],
        response: crate::mobility::Mobility,
    ) -> Option<TrafficHint> {
        self.traffic_hint_from(b, id, traffic, response, 0..traffic.len())
    }
    pub(super) fn traffic_hint_near(
        &self, b: &UnitBody, id: usize, traffic: &[Traffic],
        response: crate::mobility::Mobility, candidates: &[usize],
    ) -> Option<TrafficHint> {
        self.traffic_hint_from(b, id, traffic, response, candidates.iter().copied())
    }
    fn traffic_hint_from(
        &self, b: &UnitBody, id: usize, traffic: &[Traffic],
        response: crate::mobility::Mobility, candidates: impl Iterator<Item = usize>,
    ) -> Option<TrafficHint> {
        if !self.enabled
            || self.escape_left != 0
            || self.destination.is_none()
            || !self.can_drive(response)
        {
            return None;
        }
        let goal = self
            .path
            .get(self.cursor)
            .copied()
            .or(self.active_search_destination())?;
        let want = angle::atan2(
            Fx::from_int(goal[1]).sub(self.pos[2]).raw(),
            Fx::from_int(goal[0]).sub(self.pos[0]).raw(),
        );
        let limits = Limits::of(&self.chassis, TICKS);
        // During a gentle turn, traffic is still closing along the current
        // heading, not the future waypoint's direction. Large turns do not
        // brake for a vehicle in another lane; passing advice is independent.
        let follow_angle = (self.navigation.recovery_turn_deg * angle::FULL / 360).max(limits.turn);
        let following = angle::diff(want, self.drive.head).abs() <= follow_angle;
        let route_way = want;
        let route_forward = [angle::cos(route_way), angle::sin(route_way)];
        let forward = [angle::cos(self.drive.head), angle::sin(self.drive.head)];
        let dot = |a: [Fx; 2], b: [Fx; 2]| a[0].mul(b[0]).add(a[1].mul(b[1]));
        let own = Obstacle::of(self, b);
        let reach = traffic.get(id).map_or_else(|| Fx::from_int(
            4 * (self.shape(b).half[0].max(self.shape(b).half[1]) + self.navigation.cell_units),
        ), |t| t.reach);
        let margin = Fx::from_int(self.navigation.plan_margin);
        let passing_half = traffic.get(id).map_or_else(||
            own.half[0].mul(own.half[0]).add(own.half[1].mul(own.half[1])).sqrt(),
            |t| t.passing_half);
        let mut hint = TrafficHint {
            speed: Fx::from_int(self.speed),
            way: None,
            alt_way: None,
            yield_priority: false,
            is_overtake: false,
            oncoming_gap: None,
            pair_width: Fx::ZERO,
            neighbors: [TrafficNeighbor::default(); 3],
            active: false,
        };
        let mut nb_slots = [TrafficNeighbor::default(); 3];
        let mut passing: Option<(Fx, usize, i32, Option<i32>, bool, bool, Option<Fx>, Fx)> = None;
        let mut passing_sides = [false; 2];
        let mut passing_gap: Option<Fx> = None;
        let turn = self.navigation.recovery_turn_deg * angle::FULL / 360;
        let aligned = angle::cos(turn);
        // The warning distance includes enough run-up to gain lateral
        // clearance at the installed avoidance angle, even for wide robots.
        let turn_sine = angle::sin(turn).max(Fx::from_ratio(1, 8));
        let passing_reach = traffic.get(id).map_or_else(|| reach.div(turn_sine), |t| t.passing_reach);
        let brake = response
            .limits(&limits, false)
            .brake
            .mul(self.drive_scale.mul(self.traction_load(self.hull.load)));
        for other_id in candidates {
            let other = &traffic[other_id];
            if other_id == id
                || !other.intent
                || !own.overlaps_obstacle(&other.obstacle)
                || other.velocity < Fx::ZERO
                || !other.obstacle.within([self.pos[0], self.pos[2]], passing_reach)
            {
                continue;
            }
            let delta = [
                other.obstacle.pos[0].sub(self.pos[0]),
                other.obstacle.pos[2].sub(self.pos[2]),
            ];
            if !self.rigs.is_empty() {
                let d_sq = delta[0].mul(delta[0]).add(delta[1].mul(delta[1]));
                let cand = TrafficNeighbor {
                    pos: [other.obstacle.pos[0], other.obstacle.pos[2]],
                    vel: [
                        other.velocity.mul(other.direction[0]),
                        other.velocity.mul(other.direction[1]),
                    ],
                    d_sq,
                    key: (0, other_id as i64, 0),
                };
                if (cand.d_sq, cand.key) < (nb_slots[2].d_sq, nb_slots[2].key) {
                    nb_slots[2] = cand;
                    if (nb_slots[2].d_sq, nb_slots[2].key) < (nb_slots[1].d_sq, nb_slots[1].key) {
                        nb_slots.swap(1, 2);
                    }
                    if (nb_slots[1].d_sq, nb_slots[1].key) < (nb_slots[0].d_sq, nb_slots[0].key) {
                        nb_slots.swap(0, 1);
                    }
                }
            }
            // A common passing convention breaks the head-on symmetry before
            // contact. Resolve the closest conflict only: summing repulsion
            // vectors can cancel in a crowd and changes with neighbour count.
            // Work in the route frame, so a temporary avoidance turn cannot
            // immediately make us forget the approaching vehicle.
            // Intent may diverge substantially while differently sized robots
            // pass. Keep a wider cone than the following rule, but exclude
            // perpendicular traffic and a column rounding its own corner.
            let own_eff = own.effective_half(&other.obstacle);
            let other_eff = other.obstacle.effective_half(&own);
            let own_eff_radius = own_eff[0].max(own_eff[1]);
            let own_pair_pass_half = if own_eff != own.half {
                own_eff[0].mul(own_eff[0]).add(own_eff[1].mul(own_eff[1])).sqrt()
            } else {
                passing_half
            };
            let other_pair_pass_half = if other_eff != other.obstacle.half {
                other_eff[0]
                    .mul(other_eff[0])
                    .add(other_eff[1].mul(other_eff[1]))
                    .sqrt()
            } else {
                other.passing_half
            };
            // Walkers can have temporary local detour waypoints facing each
            // other after a crossing. Preserve their command-space passing
            // side until the rear hull clears, while respecting long canyon
            // corridor bends so passing never aims across a solid wall.
            let cmd_pair = traffic
                .get(id)
                .and_then(|t| t.walker_intent)
                .zip(other.walker_intent);
            let (pair_way, pair_forward, other_direction) = match cmd_pair {
                Some(((c_way, c_fwd), (o_way, o_fwd))) => {
                    let other_way =
                        angle::atan2(other.direction[1].raw(), other.direction[0].raw());
                    let single_seg_biped_detour = self.leg_side_guard
                        && other.leg_side_guard
                        && self.cursor + 1 >= self.path.len();
                    if !single_seg_biped_detour
                        && (angle::diff(route_way, c_way).abs() > angle::FULL / 12
                            || angle::diff(other_way, o_way).abs() > angle::FULL / 12)
                    {
                        (route_way, route_forward, other.direction)
                    } else {
                        (c_way, c_fwd, o_fwd)
                    }
                }
                None => (route_way, route_forward, other.direction),
            };
            if turn > 0 && dot(pair_forward, other_direction) < turn_sine.neg()
                && (!self.rigs.is_empty() || dot(forward, other_direction) < Fx::ZERO) {
                let ahead = dot(delta, pair_forward);
                let across = delta[0].mul(pair_forward[1]).sub(delta[1].mul(pair_forward[0]));
                let extent = |head: i32, h: [Fx; 2], axis: [Fx; 2]| {
                    let c = angle::cos(head); let s = angle::sin(head);
                    axis[0].mul(c).add(axis[1].mul(s)).abs().mul(h[0])
                        .add(axis[1].mul(c).sub(axis[0].mul(s)).abs().mul(h[1]))
                };
                let length = extent(own.head, own_eff, pair_forward)
                    .add(extent(other.obstacle.head, other_eff, pair_forward))
                    .add(margin);
                // Radii cover the permitted passing yaw sweep. They are
                // computed once per actor in the immutable traffic snapshot,
                // not per pair; rotated route projections must not inflate
                // the same clearance repeatedly as a large robot sidesteps.
                let width = if self.leg_side_guard && other.leg_side_guard {
                    // Both collision rectangles stay fixed as their torsos
                    // turn. Reserve their actual lateral projections, not a
                    // circumcircle needed by a rotating tracked chassis.
                    let lateral = [pair_forward[1].neg(), pair_forward[0]];
                    let superheavy_pair = own.height >= Fx::from_int(300)
                        || other.obstacle.height >= Fx::from_int(300);
                    let opposing_commands = cmd_pair.is_some_and(|((_, c_fwd), (_, o_fwd))| {
                        dot(c_fwd, o_fwd) < Fx::from_ratio(-4, 5)
                    });
                    let (a_half, b_half) = if superheavy_pair && opposing_commands {
                        (own.half, other.obstacle.half)
                    } else {
                        (own_eff, other_eff)
                    };
                    extent(own.head, a_half, lateral)
                        .add(extent(other.obstacle.head, b_half, lateral))
                        .add(margin)
                } else { own_pair_pass_half.add(other_pair_pass_half).add(margin) };
                let raw_warning = length.add(width.mul(aligned).div(turn_sine))
                    .add(Fx::from_int(self.navigation.corner_lookahead_units));
                let warning = if self.leg_side_guard {
                    raw_warning.min(
                        length
                            .add(width.mul(Fx::from_int(2)))
                            .add(Fx::from_int(64)),
                    )
                } else if !self.rigs.is_empty() {
                    raw_warning.add(Fx::from_int(self.speed))
                } else {
                    raw_warning
                };
                // Keep the separation until the rear of the other hull has
                // passed too. Dropping advice at centre crossing lets a slow
                // commander turn straight into the fast walker's trailing side.
                if ahead > length.neg() && across.abs() < width.add(margin) && ahead < warning.min(passing_reach) {
                    // Bias away from an existing offset; exact ties pass to
                    // the right. Do not assume the other hull can cooperate.
                    let raw_gap = ahead.sub(length);
                    let gap = raw_gap.max(Fx::from_int(self.navigation.cell_units));
                    let offset = width.sub(across.abs()).add(margin).max(Fx::ZERO);
                    let correction = angle::atan2(offset.raw(), gap.raw());
                    let max_walker_corr = if self.leg_side_guard {
                        if raw_gap <= Fx::from_int(48) {
                            angle::QUARTER
                        } else {
                            angle::FULL / 6
                        }
                    } else if !self.rigs.is_empty() && raw_gap <= Fx::from_int(64) {
                        angle::FULL / 5
                    } else {
                        turn
                    };
                    // Bipeds already translate independently of torso yaw.
                    // A close, very wide walker can sidestep; limiting that
                    // step to a tank's steering angle guarantees a collision.
                    let correction = correction.min(max_walker_corr);
                    let side_pos = across > Fx::ZERO;
                    let way = angle::norm(pair_way + if side_pos { correction } else { -correction });
                    let alt_offset = width.add(across.abs()).add(margin).max(Fx::ZERO);
                    let alt_corr_raw = angle::atan2(alt_offset.raw(), gap.raw());
                    let alt_corr = alt_corr_raw.min(max_walker_corr);
                    let alt_way = angle::norm(pair_way + if side_pos { -alt_corr } else { alt_corr });
                    passing_sides[usize::from(side_pos)] = true;
                    if id > other_id {
                        passing_gap = Some(passing_gap.map_or(raw_gap, |old| old.min(raw_gap)));
                    }
                    if passing.is_none_or(|(near, slot, _, _, _, _, _, _)| (ahead.abs(), other_id) < (near, slot)) {
                        passing = Some((
                            ahead.abs(),
                            other_id,
                            way,
                            Some(alt_way),
                            id > other_id,
                            false,
                            Some(raw_gap),
                            width,
                        ));
                    }
                }
            }
            let cross_reach = if !self.rigs.is_empty() {
                reach.max(passing_reach.min(Fx::from_int(144)))
            } else {
                reach
            };
            if !other.moving || !following || !other.obstacle.within([self.pos[0], self.pos[2]], cross_reach) {
                continue;
            }
            let ahead = dot(delta, forward);
            if ahead <= Fx::ZERO {
                continue;
            }
            // Predict crossings only for the higher slot. A stable priority
            // prevents both vehicles from yielding indefinitely. This is a
            // bounded velocity-obstacle approximation, not a path search.
            if id > other_id && other.velocity > Fx::ZERO {
                let cross = |a: [Fx; 2], b: [Fx; 2]| a[0].mul(b[1]).sub(a[1].mul(b[0]));
                let determinant = cross(forward, other.direction);
                if determinant.abs() >= Fx::from_ratio(1, 2) {
                    let own_distance = cross(delta, other.direction).div(determinant);
                    let other_distance = cross(delta, forward).div(determinant);
                    let desired = Fx::from_int(self.speed)
                        .mul(response.engine)
                        .mul(response.traction);
                    let horizon = if self.rigs.is_empty() {
                        Fx::from_int(3)
                    } else {
                        Fx::from_int(4)
                    };
                    let clearance = own_eff_radius
                        .add(other_eff[0].max(other_eff[1]))
                        .add(margin);
                    // Compare distances first: a nearly stationary neighbour
                    // would otherwise overflow fixed-point time division.
                    // Never brake once `own_distance <= clearance`: a hull whose nose
                    // is already inside the crossing corridor must clear it promptly
                    // rather than parking across the priority unit's lane.
                    if own_distance > clearance
                        && other_distance > clearance.neg()
                        && desired > Fx::ZERO
                        && own_distance <= desired.mul(horizon)
                        && other_distance <= other.velocity.mul(horizon)
                    {
                        let own_time = own_distance.div(desired);
                        let other_time = other_distance.max(Fx::ZERO).div(other.velocity);
                        let slower = desired.min(other.velocity);
                        let two = Fx::from_int(2);
                        let window = if clearance >= slower.mul(two) {
                            two
                        } else {
                            clearance.div(slower)
                        };
                        if own_time.sub(other_time).abs() <= window {
                            let gap = own_distance.sub(clearance);
                            hint.speed = hint
                                .speed
                                .min(drive::stopping_speed(gap, brake, TICKS, hint.speed));
                        }
                    }
                }
            }
            if !other.obstacle.within([self.pos[0], self.pos[2]], reach) {
                continue;
            }
            if other.velocity >= hint.speed {
                continue;
            }
            let across = delta[1].mul(forward[0]).sub(delta[0].mul(forward[1])).abs();
            let facing = dot(forward, other.direction);
            let side = forward[0]
                .mul(other.direction[1])
                .sub(forward[1].mul(other.direction[0]))
                .abs();
            let both_stopped = self.drive.vel == Fx::ZERO && other.velocity == Fx::ZERO;
            let follow_own = if both_stopped { own.half } else { own_eff };
            let follow_other = if both_stopped {
                other.obstacle.half
            } else {
                other_eff
            };
            let follow_own_radius = follow_own[0].max(follow_own[1]);
            let width = facing
                .abs()
                .mul(follow_other[1])
                .add(side.mul(follow_other[0]));
            let own_side = follow_own[1];
            if across >= own_side.add(width).add(margin) {
                continue;
            }
            // Converging lanes can each see the other hull just ahead in
            // their own frame. Order the pair in a shared heading instead:
            // only one can follow, so two stopped neighbours cannot deadlock.
            let common_ahead = dot(delta, [forward[0].add(other.direction[0]),
                forward[1].add(other.direction[1])]);
            if facing >= aligned
                && (common_ahead > Fx::ZERO || common_ahead == Fx::ZERO && id > other_id) {
                let length = facing
                    .abs()
                    .mul(follow_other[0])
                    .add(side.mul(follow_other[1]));
                let gap = ahead.sub(follow_own_radius).sub(length).sub(margin);
                let closing = drive::stopping_speed(gap, brake, TICKS, hint.speed);
                hint.speed = hint
                    .speed
                    .min(other.velocity.mul(facing).max(Fx::ZERO).add(closing));
                // Walkers in a platoon steer laterally around a slower or paused
                // walker ahead when terrain permits, instead of tailgating behind
                // it and stalling the column.
                if !self.rigs.is_empty()
                    && turn > 0
                    && other.velocity >= Fx::ZERO
                    && other.velocity < Fx::from_int(self.speed).mul(Fx::from_ratio(4, 5))
                    && passing.is_none_or(|(near, slot, _, _, _, is_ov, _, _)| {
                        is_ov && (ahead.abs(), other_id) < (near, slot)
                    })
                {
                    let signed_across =
                        delta[0].mul(route_forward[1]).sub(delta[1].mul(route_forward[0]));
                    let ov_width = own_side.add(width).add(margin);
                    let ov_gap = gap.max(Fx::from_int(self.navigation.cell_units));
                    let ov_off = ov_width.sub(signed_across.abs()).add(margin).max(Fx::ZERO);
                    let ov_corr = angle::atan2(ov_off.raw(), ov_gap.raw());
                    let max_biped_corr = angle::FULL / 6;
                    let ov_corr = if self.leg_side_guard { ov_corr.min(max_biped_corr) } else { ov_corr.min(turn) };
                    let side_pos = signed_across > Fx::ZERO;
                    let ov_way =
                        angle::norm(route_way + if side_pos { ov_corr } else { -ov_corr });
                    let alt_off = ov_width.add(signed_across.abs()).add(margin).max(Fx::ZERO);
                    let alt_corr_raw = angle::atan2(alt_off.raw(), ov_gap.raw());
                    let alt_corr =
                        if self.leg_side_guard { alt_corr_raw.min(max_biped_corr) } else { alt_corr_raw.min(turn) };
                    let ov_alt =
                        angle::norm(route_way + if side_pos { -alt_corr } else { alt_corr });
                    passing = Some((
                        ahead.abs(),
                        other_id,
                        ov_way,
                        Some(ov_alt),
                        id > other_id,
                        true,
                        Some(gap),
                        ov_width,
                    ));
                }
            }
        }
        // Between two oncoming rows, steering for the nearest hull can
        // alternate sides forever. Let the stable lower slot clear first;
        // the yielding hull still steers and uses its normal braking curve.
        // A simple pair or a column never enters this zipper rule.
        if passing_sides.iter().all(|&side| side) {
            if let Some(gap) = passing_gap {
                // Braking speed is monotone in the available gap. One solve
                // for the tightest constraint replaces a solve per neighbour.
                hint.speed = hint.speed.min(drive::stopping_speed(
                    gap, brake, TICKS, Fx::from_int(self.speed)));
            }
        }
        if let Some((_, _, way, alt_way, yield_priority, is_overtake, oncoming_gap, pair_width)) = passing {
            hint.way = Some(way);
            hint.alt_way = alt_way;
            hint.yield_priority = yield_priority;
            hint.is_overtake = is_overtake;
            hint.oncoming_gap = oncoming_gap;
            hint.pair_width = pair_width;
        }
        hint.neighbors = nb_slots;
        hint.active = following || hint.way.is_some();
        let has_neighbors = nb_slots[0].is_some();
        (hint.active || has_neighbors).then_some(hint)
    }
    pub(super) fn set_traffic_hint(&mut self, hint: Option<TrafficHint>) {
        self.traffic_hint = hint;
    }
    pub(super) fn set_excluded_wreck_structure(&mut self, id: Option<u64>) {
        self.excluded_wreck_structure = id;
    }
    /// Rebind sparse 2-layer underpass/tunnel reference during snapshot restore without
    /// wiping restored in-flight `Hunt` sweep cursors.
    pub(super) fn install_underpass_ref(&mut self, opt: Option<(u32, u32)>) {
        self.underpass_ref = opt;
        if let Some(hunt) = &mut self.hunt {
            std::sync::Arc::make_mut(hunt).install_underpass_ref(opt);
        }
        if let Some(coarse) = &mut self.coarse {
            std::sync::Arc::make_mut(coarse).search.set_underpass_ref(opt);
        }
    }
    pub(super) fn set_underpass_ref(&mut self, opt: Option<(u32, u32)>) {
        if self.underpass_ref != opt {
            self.underpass_ref = opt;
            self.terrain_columns = Default::default();
            self.ground_memo = None;
            self.segment_proofs.clear();
            if let Some(hunt) = &mut self.hunt {
                std::sync::Arc::make_mut(hunt).set_underpass_ref(opt);
            }
            if let Some(coarse) = &mut self.coarse {
                std::sync::Arc::make_mut(coarse).search.set_underpass_ref(opt);
            }
        }
    }
    pub fn new(at: [i32; 3], kind: modding::range::RangeUnitKind, body: &UnitBody) -> Self {
        let packs = stock_packs();
        let t = &packs.sim;
        let mut chassis = match kind {
            k if k.fleet_tank() => t.tracked,
            modding::range::RangeUnitKind::Tank
            | modding::range::RangeUnitKind::LightningTank
            | modding::range::RangeUnitKind::PryahaT4
            | modding::range::RangeUnitKind::KupelT4
            | modding::range::RangeUnitKind::Meridian
            | modding::range::RangeUnitKind::Fumarole
            | modding::range::RangeUnitKind::EidolonTank
            | modding::range::RangeUnitKind::Crawler
            | modding::range::RangeUnitKind::Artillery
            | modding::range::RangeUnitKind::ArtilleryT2
            | modding::range::RangeUnitKind::ArtilleryTurretT2
            | modding::range::RangeUnitKind::ArtilleryTurretT3
            | modding::range::RangeUnitKind::NuclearSilo
            | modding::range::RangeUnitKind::TurretT1
            | modding::range::RangeUnitKind::TurretT2
            | modding::range::RangeUnitKind::Base
            | modding::range::RangeUnitKind::RailLoco
            | modding::range::RangeUnitKind::RailWagon
            | modding::range::RangeUnitKind::RailDeck
            | modding::range::RangeUnitKind::RailBorer
            | modding::range::RangeUnitKind::RailLoader
            | modding::range::RangeUnitKind::RailDepot
            | modding::range::RangeUnitKind::RailFieldFactory => t.tracked,
            modding::range::RangeUnitKind::Spider => spider_tuning().chassis,
            _ => t.walking,
        };
        let tracked = packs.tracked_motion.speed(kind,packs.course.tank_speed).is_some();
        if tracked {
            chassis.thrust=chassis.thrust.saturating_mul(packs.tracked_motion.acceleration_multiplier);
            chassis.brake=chassis.brake.saturating_mul(packs.tracked_motion.brake_multiplier);
        }
        let cm_per_unit = (i32::from(voxel::unit::WORLD_MM) / 10).max(1);
        let mut ride_drop = Fx::ZERO;
        if kind == modding::range::RangeUnitKind::Commander {
            let rig = super::commander::tuning();
            chassis.thrust = (chassis.thrust.saturating_mul(rig.thrust_pct) / 100).max(1);
            chassis.turn = rig.turn_deg_s;
            chassis.inertia = (chassis.inertia.saturating_mul(rig.inertia_pct) / 100).max(1);
            chassis.support_x_cm = rig.support_x_cm;
            chassis.support_z_cm = rig.support_z_cm;
            chassis.max_tilt_pct = rig.max_tilt_pct;
            chassis.settle_tilt_pct = rig.settle_tilt_pct;
            if let Some(gait) = chassis.gait.as_mut() {
                gait.stride_cm = rig.stride_cm;
                gait.duty_pct = rig.duty_pct;
                gait.lift_cm = rig.lift_cm;
                gait.offset_pct = rig.offset_pct;
                gait.body_sway_pct = rig.body_sway_pct;
            }
            ride_drop = Fx::from_ratio(rig.ride_drop_cm, cm_per_unit);
        }
        if kind == modding::range::RangeUnitKind::Walker04 {
            let rig = super::walker::tuning();
            chassis.turn = rig.turn_deg_s;
            chassis.support_x_cm = rig.support_x_cm;
            chassis.support_z_cm = rig.support_z_cm;
            chassis.max_tilt_pct = rig.max_tilt_pct;
            chassis.inertia = rig.inertia;
            chassis.settle_tilt_pct = rig.settle_tilt_pct;
            if let Some(gait) = chassis.gait.as_mut() {
                gait.stride_cm = rig.stride_cm;
                gait.duty_pct = rig.duty_pct;
                gait.lift_cm = rig.lift_cm;
                gait.offset_pct = rig.offset_pct;
                gait.body_sway_pct = rig.body_sway_pct;
            }
            chassis.thrust = (chassis.thrust.saturating_mul(rig.thrust_pct) / 100).max(1);
            chassis.brake = (chassis.brake.saturating_mul(rig.brake_pct) / 100).max(1);
            ride_drop = Fx::from_ratio(rig.ride_drop_cm, cm_per_unit);
        }
        let r = crate::ride::ride_of(&chassis);
        let c = &packs.course;
        let mut navigation = packs.navigation;
        if kind == modding::range::RangeUnitKind::Strider {
            // One extra 10 cm cell prevents the gait from repeatedly
            // clipping a wall corner while preserving narrow passages.
            navigation.plan_margin = navigation.plan_margin.max(3);
        }
        let yielding = navigation.fell.materials.to_vec();
        let rigs = crate::gait::rigs_of(body);
        let needs_rest_crouch = rigs.first().is_some_and(|rig| {
            let max_len = rig.l1.add(rig.l2).mul(Fx::from_ratio(92, 100));
            rig.ankle.sub(rig.hip).len_sq() > max_len.mul(max_len)
        });
        if rigs.len() >= 4 && needs_rest_crouch {
            let cap = if rigs.len() > 4 {
                packs.walking_terrain.spider
            } else {
                packs.walking_terrain.multiped
            };
            ride_drop = Fx::from_ratio(cap.ride_drop_cm, cm_per_unit);
        }
        let root_clearance=if rigs.is_empty() {Fx::ZERO} else {
            (0..usize::from(body.vol.ny)).find(|&y| (0..usize::from(body.vol.nz)).any(|z| {
                let at=(z*usize::from(body.vol.ny)+y)*usize::from(body.vol.words);
                body.vol.cols[at..at+usize::from(body.vol.words)].iter().any(|v|*v!=0)
            })).map_or(Fx::ZERO,|y|Fx::from_ratio(y as i32*i32::from(body.mm),i32::from(voxel::unit::WORLD_MM)))
        };
        if let Some(g)=chassis.gait.as_mut() {
            if g.lane_duty_pct>0 && crate::gait::lane_stride(&rigs,Fx::from_ratio(g.duty_pct,100))
                .is_some_and(|limit|limit<Fx::from_ratio(g.stride_cm,voxel::unit::WORLD_MM as i32/10)) {
                g.duty_pct=g.duty_pct.min(i32::from(g.lane_duty_pct));
            }
            if let Some(limit)=crate::gait::lane_stride(&rigs,Fx::from_ratio(g.duty_pct,100)) {
                let cm=limit.mul(Fx::from_int(voxel::unit::WORLD_MM as i32/10)).to_int_trunc();
                g.stride_cm=g.stride_cm.min(cm.max(1));
            }
        }
        let body_mass=(u128::from(body.volume_mm3())*chassis.density as u128/1_000_000_000).max(1);
        let reference_mass=u128::from(packs.terrain_motion.reference_mass_kg);
        let surface_loss=Fx::from_ratio(packs.terrain_motion.max_loss_pct,100)
            .mul(Fx(((reference_mass<<32)/(reference_mass+body_mass)) as i64));
        let feet = vec![crate::gait::Foot::default(); rigs.len()];
        let integrity = &packs.integrity;
        let fold_milli = integrity.leg_fold_pct.clamp(0, 100) as u32 * 10;
        let collapse_pct = integrity.collapse_clearance_pct.clamp(0, 100);
        let legs_lost = vec![false; rigs.len()];
        let legs_buckled = vec![false; rigs.len()];
        let init_y = Fx::from_int(at[1]).sub(ride_drop);
        let mut motion = Self {
            emplaced: kind.emplacement(),
            root_grid: None,
            walker_turn_guard: rigs.len() == 2 || matches!(kind, modding::range::RangeUnitKind::Walker04 | modding::range::RangeUnitKind::Commander),
            leg_side_guard: rigs.len()==2,
            flat_detours: !kind.emplacement() && kind != modding::range::RangeUnitKind::SkobaDrone,
            tracked_drive: tracked,
            step_cycle: Default::default(),
            pos: [Fx::from_int(at[0]), init_y, Fx::from_int(at[2])],
            drive: Drive {
                head: 0,
                vel: Fx::ZERO,
                yaw_rate: 0,
            },
            hull: Chassis::resting(init_y, &r),
            phase: 0,
            wheels: match (body.wheel_radius > 0, rigs.is_empty()) {
                (true, false) => Wheels::Hybrid(0),
                (true, true) if body.segments.len() == 4 => Wheels::Axles(0),
                _ => Wheels::None,
            },
            path: Vec::new(),
            cursor: 0,
            destination: None,
            partial_path: false,
            route: Vec::new(),
            waypoint: 0,
            laps: 0,
            enabled: false,
            pilot: None,
            blocked: false,
            chassis,
            speed: course_speed(kind,c),
            step: if kind.emplacement() {
                0
            } else if kind == modding::range::RangeUnitKind::Spider {
                spider_tuning().step
            } else if tracked {
                c.step_height
            } else {
                c.walker_step_height
            },
            terrain_tilt_pct: if tracked {
                c.tank_terrain_tilt_pct
            } else {
                c.walker_terrain_tilt_pct
            },
            terrain_approach_pct: if tracked {
                c.tank_terrain_approach_pct
            } else {
                c.walker_terrain_approach_pct
            },
            arrival: c.arrival,
            alignment: c.turn_alignment_pct,
            replan: c.replan_ticks,
            cut: Vec::new(),
            floors: [Fx::ZERO; 4],
            feet,
            legs_lost,
            legs_buckled,
            shove: V3::ZERO,
            contact: None,
            contact_velocity: V3::ZERO,
            traffic_hint: None,
            excluded_wreck_structure: None,
            underpass_ref: None,
            anchor_trace: None,
            ml_override: None,
            terrain_override: None,
            spider_step_override: None,
            walker_turn_step_override: None,
            coarse_local_grade: !rigs.is_empty(),
            rigs,
            root_clearance,
            terrain_detail: 0,
            fold_milli,
            collapse_pct,
            navigation,
            search_slice_limit: match kind {
                modding::range::RangeUnitKind::Spider
                | modding::range::RangeUnitKind::Walker04 => SPIDER_SEARCH_SLICE,
                modding::range::RangeUnitKind::RazlomT3 => 48,
                modding::range::RangeUnitKind::Strider => 96,
                _ => usize::MAX,
            },
            yielding,
            blocked_ticks: 0,
            escape_left: 0,
            escape: 0,
            needs_recovery: false,
            recovery_head: 0,
            recovery_origin: [Fx::from_int(at[0]), Fx::from_int(at[2])],
            next_plan: 0,
            may_start: true,
            resume_budget: None,
            prepared_hunt: false,
            unsmoothed_plan: false,
            prepared_terrain_change: false,
            terrain_columns: nav::vehicle::Columns::default(),
            contact_candidates: Default::default(),
            ground_memo: None,
            segment_proofs: Vec::new(),
            seen_world_source: (0, 0, 0),
            cut_limit: usize::MAX,
            defer_feet: false,
            pending_feet: None,
            prepared_feet: None,
            started: false,
            damage_detour: None,
            suppress_damage_opening: false,
            last_plan: [0; 2],
            last_probe: [0; 2],
            last_window_rejections: 0,
            last_window_reason: None,
            hunt: None,
            coarse: None,
            coarse_budget: None,
            coarse_spent: 0,
            coarse_touched: false,
            fine_unwalked: false,
            walked_start: false,
            dry: false,
            ride_drop,
            surface_loss,
            support_fresh:false,
            drive_scale: drive::drive_factor(
                i64::from(chassis.mass) * 1000,
                body_mass as i64,
            ),
        };
        motion.apply_walking_terrain(c);
        motion
    }
    /// Initial spawn and course changes use the same cached capability.
    pub(super) fn apply_walking_terrain(&mut self,c:&modding::range::RangeCourse) {
        if self.rigs.is_empty() {
            let cm_per_unit=voxel::unit::WORLD_MM as i32/10;
            let cm=stock_packs().terrain_motion.track_detail_cm;
            self.terrain_detail=((cm+cm_per_unit-1)/cm_per_unit).min(self.step.max(0));
            return;
        }
        let profiles = *self.active_walking_terrain();
        let p=if self.rigs.len()>4 {profiles.spider} else if self.rigs.len()>=4 {profiles.multiped} else {profiles.biped};
        let is_walker04 = self.rigs.len() == 2 && self.rigs[0].hip.y > Fx::from_int(50);
        let (min_sw, max_sw, ds_min) = if self.rigs.len() == 2 && self.walker_turn_guard {
            if is_walker04 {
                let wr = super::walker::tuning();
                (wr.min_swing_ticks, wr.max_swing_ticks, wr.ds_min_ticks)
            } else {
                let cr = super::commander::tuning();
                (cr.min_swing_ticks, cr.max_swing_ticks, cr.ds_min_ticks)
            }
        } else {
            (p.min_swing_ticks, p.max_swing_ticks, 0)
        };
        for rig in &mut self.rigs {
            rig.min_swing_ticks = min_sw;
            rig.max_swing_ticks = max_sw;
            rig.ds_min_ticks = ds_min;
        }
        let leg_limit=self.rigs.iter().map(|r|r.l1.add(r.l2)).min().unwrap_or(Fx::ZERO)
            .mul(Fx::from_ratio(p.leg_reach_pct,100)).to_int_trunc().max(1);
        let cm_per_unit=voxel::unit::WORLD_MM as i32/10;
        let requested=if self.rigs.len()>4 {self.spider_step_override.unwrap_or_else(||spider_tuning().step)}
            else {(c.walker_step_height*p.step_pct/100).max(1)};
        self.step=requested
            .min((p.max_step_cm/cm_per_unit).max(1)).min(leg_limit);
        let m = Fx::from_ratio(self.chassis.max_tilt_pct.clamp(1, 100), 100);
        let tan_tilt = Fx::ONE.sub(m.mul(m)).max(Fx::ZERO).sqrt().div(m);
        let support_half = Fx::from_ratio(
            self.chassis.support_x_cm.max(self.chassis.support_z_cm) * 10,
            voxel::unit::WORLD_MM as i32,
        )
        .max(Fx::ONE);
        let g = Fx::from_int(leg_limit)
            .add(support_half.mul(tan_tilt))
            .div(support_half);
        let geom_min_up_pct = Fx::ONE
            .div(Fx::ONE.add(g.mul(g)).sqrt())
            .mul(Fx::from_int(100))
            .to_int_trunc()
            .clamp(1, 100);
        self.terrain_tilt_pct = c
            .walker_terrain_tilt_pct
            .max(p.min_up_pct)
            .max(geom_min_up_pct);
        self.terrain_approach_pct=c.walker_terrain_approach_pct.min(p.approach_pct);
        let detail=self.rigs.iter().map(|r|r.sole.width()).min().unwrap_or(Fx::ZERO)
            .mul(Fx::from_ratio(p.detail_pct,100));
        let whole=detail.to_int_trunc().max(0);
        self.terrain_detail=(whole+i32::from(detail>Fx::from_int(whole)))
            .min(p.max_detail_cm/cm_per_unit);
    }
    /// Apply one mass-scaled resistance target. Only this environmental
    /// component eases in; a lower goal/turn/brake target always wins.
    fn surface_speed(&self,requested:Fx,forest:bool,rough:bool)->Fx {
        let tree_loss=if forest {self.surface_loss.min(Fx::from_ratio(100-self.navigation.fell.speed_pct,100))}
            else {Fx::ZERO};
        let loss=tree_loss.max(if rough {self.surface_loss} else {Fx::ZERO});
        if loss==Fx::ZERO {return requested;}
        let magnitude=requested.abs();
        let step=Fx::from_int(self.speed).mul(loss).div(Fx::from_int(stock_packs().terrain_motion.blend_ticks));
        let cap=magnitude.mul(Fx::ONE.sub(loss))
            .max(self.drive.vel.abs().sub(step)).min(magnitude);
        if requested<Fx::ZERO {cap.neg()} else {cap}
    }

    pub fn completed_order_ring(&self) -> i32 {
        4 * self.navigation.cell_units + self.arrival
    }

    #[inline]
    pub fn ground_pos(&self) -> [Fx; 3] {
        [self.pos[0], self.pos[1].add(self.ride_drop), self.pos[2]]
    }

    pub fn frame(&self, b: &UnitBody) -> crate::damage::Frame {
        crate::damage::Frame::new(
            b,
            V3::new(self.pos[0], self.pos[1], self.pos[2]),
            self.drive.head,
            self.hull.up,
        )
    }
    /// A burst's push on this hull (ADR-286, ADR-297, ADR-302): `newton_s`
    /// newton-seconds of the wave's pressure the body absorbed, landing on
    /// the point of the hull's box nearest the burst, at the burst's height
    /// within the hull's — the face the wave met. A burst inside the box,
    /// or just below its footprint, pushes through the centre of mass.
    /// Returns the point.
    pub fn impulse(&mut self, b: &UnitBody, at: [i32; 3], newton_s: u64) -> [i32; 3] {
        let shape = self.shape(b);
        let (c, s) = (
            fx::angle::cos(self.drive.head),
            fx::angle::sin(self.drive.head),
        );
        let burst = [
            Fx::from_int(at[0]),
            Fx::from_int(at[1]),
            Fx::from_int(at[2]),
        ];
        let (dx, dz) = (burst[0].sub(self.pos[0]), burst[2].sub(self.pos[2]));
        let half = shape.half.map(Fx::from_int);
        let local_x = dx.mul(c).add(dz.mul(s));
        let local_z = dz.mul(c).sub(dx.mul(s));
        let u = local_x.max(half[0].neg()).min(half[0]);
        let v = local_z.max(half[1].neg()).min(half[1]);
        let bottom = self.pos[1];
        let top = bottom.add(Fx::from_int(shape.height));
        let mut through = [
            self.pos[0].add(u.mul(c)).sub(v.mul(s)),
            burst[1].max(bottom).min(top),
            self.pos[2].add(u.mul(s)).add(v.mul(c)),
        ]
        .map(Fx::to_int_trunc);
        // A ground burst can be below the belly yet inside the hull's
        // horizontal footprint. The closest point is then straight above
        // the burst: treating its whole pressure as vertical launches an
        // off-centre tank in place. The wave loads more of the underside
        // toward the centre of mass, giving that push a horizontal part.
        if through == at
            || (burst[1] < bottom && local_x.abs() < half[0] && local_z.abs() < half[1])
        {
            let r = crate::ride::ride_of(&self.chassis);
            through =
                [self.pos[0], self.pos[1].add(r.clearance), self.pos[2]].map(Fx::to_int_trunc);
        }
        self.impulse_through(b, at, through, newton_s);
        through
    }
    /// The push of `newton_s` newton-seconds landing at `through`, the
    /// point the wave's pressure on this body centres on (ADR-302). It acts
    /// along the line from the burst to that point — the wave's own
    /// direction where it met the body — so a blast beside a hull shoves
    /// it sideways, one under its belly lifts it, and a tall body is not
    /// thrown up merely for carrying its mass high; its moment about the
    /// centre of mass rolls or pitches the hull through the ride's radius
    /// of gyration. The range derives the newton-seconds from the pressure
    /// the body absorbed, so the falling off with distance and the shadow
    /// of cover are the wave's. The mass is the chassis' own, not the
    /// volume left: a hull that lost its plates is not thrown twenty times
    /// as far. The horizontal part becomes a shove the brakes and the
    /// terrain spend, the vertical part a hop through the suspension.
    /// Bursts farther than the reach do nothing.
    pub fn impulse_through(
        &mut self,
        b: &UnitBody,
        at: [i32; 3],
        through: [i32; 3],
        newton_s: u64,
    ) {
        // Emplacements are anchored to the ground; damage still applies to
        // their voxels, but a shell must not shove the whole command base.
        if newton_s == 0 || self.speed == 0 {
            return;
        }
        let r = crate::ride::ride_of(&self.chassis);
        let centre = V3::new(self.pos[0], self.pos[1].add(r.clearance), self.pos[2]);
        let burst = V3::new(
            Fx::from_int(at[0]),
            Fx::from_int(at[1]),
            Fx::from_int(at[2]),
        );
        let reach = Fx::from_int(IMPULSE_REACH);
        if centre.sub(burst).len_sq() > reach.mul(reach) {
            return;
        }
        let hit = V3::new(
            Fx::from_int(through[0]),
            Fx::from_int(through[1]),
            Fx::from_int(through[2]),
        );
        let d = hit.sub(burst);
        let dist2 = d.len_sq();
        if dist2 == Fx::ZERO {
            return;
        }
        let dist = dist2.sqrt().max(Fx::ONE);
        let dir = d.scale(Fx::ONE.div(dist));
        let newton_s = newton_s.min(i32::MAX as u64);
        let mass_kg = if self.chassis.mass > 0 {
            self.chassis.mass.saturating_mul(1000)
        } else {
            (u128::from(b.volume_mm3()) * self.chassis.density.max(1) as u128 / 1_000_000_000)
                .clamp(1, i32::MAX as u128) as i32
        };
        let units_per_metre = (1000 / i32::from(voxel::unit::WORLD_MM)).max(1);
        // No single push throws a hull faster than the chassis allows: a
        // bolt in the body presses on every cell at once, and the sum has
        // no ceiling of its own (ADR-304).
        let dv = Fx::from_int(newton_s as i32)
            .div(Fx::from_int(mass_kg))
            .mul(Fx::from_int(units_per_metre))
            .min(Fx::from_int(
                self.chassis.push_max_mps.max(1) * units_per_metre,
            ));
        let push = dir.scale(dv);
        self.shove = self.shove.add(V3::new(push.x, Fx::ZERO, push.z));
        self.hull.vy = self.hull.vy.add(push.y);
        // The push lands where the pressure did: its moment about the
        // centre of mass rolls or pitches the hull, no faster than the
        // chassis allows.
        let torque = hit.sub(centre).cross(push);
        let k2 = r.inertia.max(Fx::ONE);
        let w = self
            .hull
            .w
            .add(V3::new(torque.x.div(k2), Fx::ZERO, torque.z.div(k2)));
        let spin = w.x.mul(w.x).add(w.z.mul(w.z)).sqrt();
        let spin_max = Fx::from_int(self.chassis.spin_max_deg_s.max(1))
            .mul(Fx::from_ratio(314159, 100000))
            .div(Fx::from_int(180));
        self.hull.w = if spin > spin_max {
            w.scale(spin_max.div(spin))
        } else {
            w
        };
    }
    /// Spend the shove against the brakes for one tick; the terrain spends
    /// the rest when it refuses the slide.
    fn brake_shove(&mut self, lim: &Limits) {
        let len2 = self.shove.len_sq();
        if len2 == Fx::ZERO {
            // Fixed-point projection can leave a sub-grid vector whose
            // squared length rounds to zero. It must not keep a hull active.
            self.shove = V3::ZERO;
            return;
        }
        let len = len2.sqrt();
        // ADR-874 increases commanded speed and braking together. The
        // speed imparted by a pressure wave or contact is already in
        // physical units. Apply the kinetic resistance of sliding tracks
        // to the nominal brake force with the current load response.
        let drag = if self.tracked_drive {
            let t = &stock_packs().tracked_motion;
            lim.brake.div(Fx::from_int(t.brake_multiplier))
                .mul(Fx::from_ratio(t.skid_brake_pct, 100))
        } else {
            lim.brake
        };
        let left = len.sub(drag).max(Fx::ZERO);
        self.shove = if left == Fx::ZERO {
            V3::ZERO
        } else {
            self.shove.scale(left.div(len))
        };
    }
    /// Separate a refused shove into its contact-normal and sliding parts.
    /// A driven hull also offers the speed it had at the refused pose: its
    /// drive is stopped by the collision, but the other hull receives part
    /// of that normal speed in the range's stable second phase.
    fn record_contact(&mut self, index: usize, other: &Obstacle, attempted: V3) {
        let line = V3::new(
            other.pos[0].sub(self.pos[0]),
            Fx::ZERO,
            other.pos[2].sub(self.pos[2]),
        );
        let distance2 = line.len_sq();
        if distance2 == Fx::ZERO {
            self.shove = V3::ZERO;
            return;
        }
        let toward = attempted.dot(line);
        if toward <= Fx::ZERO {
            self.shove = V3::ZERO;
            return;
        }
        let normal = line.scale(toward.div(distance2));
        let shove_toward = self.shove.dot(line).max(Fx::ZERO);
        self.shove = self.shove.sub(line.scale(shove_toward.div(distance2)));
        self.contact = Some((index, normal));
    }
    pub(super) fn take_contact(&mut self) -> Option<(usize, V3)> {
        self.contact.take()
    }
    pub(super) fn clear_contact(&mut self) {
        self.contact = None;
        self.contact_velocity = V3::ZERO;
    }
    pub(super) fn contact_velocity(&self) -> V3 {
        self.contact_velocity
    }
    pub(super) fn set_contact_velocity(&mut self, v: V3) {
        self.contact_velocity = v;
    }
    pub(super) fn receive_contact(&mut self, velocity: V3) {
        if self.speed != 0 {
            self.shove = self.shove.add(velocity);
        }
    }
    /// The legs of this hull, in template order; empty for a tracked one.
    pub fn rigs(&self) -> &[crate::gait::LegRig] {
        &self.rigs
    }
    /// Supports of a walker (ADR-280): the chassis' nominal point of every
    /// leg it still has, over the probed floor of that point. A lost leg
    /// carries nothing, and neither does a buckled one (ADR-281). A foot in the air keeps its leg's support: the
    /// gait stabilises the hull actively, and a passive spring that let go
    /// of the swinging leg rocked the hull to fourteen degrees on flat
    /// ground. The point of application stays nominal and the floor the
    /// probe's: a stance foot keeps its world point while the hull moves,
    /// and both the sole's own height and the foot's own position under a
    /// spring with four units of travel threw the hull up by whole units
    /// on crater and trench runs; the probe under the nominal point is
    /// what the planner accepted (ADR-272). `None` for a tracked hull and
    /// with fewer than two legs left.
    fn leg_supports(&self, nominal: &[phys::Support; 4], floors: &[Fx; 4]) -> Option<SupportSet> {
        if self.rigs.is_empty() {
            return None;
        }
        let mut support = *nominal;
        let mut ground = *floors;
        let mut len = 0;
        // A body with fewer legs than nominal points stands on long feet:
        // each leg carries heel and toe, every point on its own side
        // (ADR-288), so a two-legged body stands whole and falls onto a
        // buckled leg.
        let long_feet = self.rigs.len() < 4;
        // Two-legged bodies carry front and rear corners on a single side
        // leg; only multi-legged walkers have distinct per-quadrant feet
        // whose clamped contact heights refine the nominal corner floors.
        let use_real = !long_feet && self.terrain_capability().real_foot_supports;
        // Support order, not leg order: the suspension sums in index order,
        // and a whole walker must add up exactly as the nominal four do.
        for i in 0..4 {
            let mut carried = false;
            let mut gy = Fx::ZERO;
            let mut count = 0i32;
            let mut on_structure = false;
            for ((rig, foot), (lost, buckled)) in self
                .rigs
                .iter()
                .zip(&self.feet)
                .zip(self.legs_lost.iter().zip(&self.legs_buckled))
            {
                let s = rig.support.min(3);
                if (s == i || (long_feet && s % 2 == i % 2)) && !*lost && !*buckled {
                    carried = true;
                    if use_real && foot.ready() && foot.planted() {
                        if let Some(c) = foot.contact {
                            let bottom = rig.sole.min_y();
                            gy = gy.add(c.pos.y.add(bottom));
                            count += 1;
                            on_structure |= foot
                                .support
                                .source
                                .is_some_and(|src| src.kind == nav::vehicle::support::STRUCTURE_KIND);
                        }
                    }
                }
            }
            if carried {
                support[len] = nominal[i];
                let lo_limit = Fx::ONE;
                let hi_limit = if on_structure {
                    Fx::from_int(self.step.max(1))
                } else {
                    Fx::ONE
                };
                ground[len] = if count > 0 {
                    gy.div(Fx::from_int(count))
                        .clamp(floors[i].sub(lo_limit), floors[i].add(hi_limit))
                } else {
                    floors[i]
                };
                len += 1;
            }
        }
        (len >= 2).then_some(SupportSet {
            support,
            ground,
            len,
        })
    }

    /// Preserve the existing contact regression tests' owned inspection view.
    #[cfg(test)]
    fn foot_supports(
        &self,
        nominal: &[phys::Support; 4],
        floors: &[Fx; 4],
    ) -> Option<(Vec<phys::Support>, Vec<Fx>)> {
        self.leg_supports(nominal, floors).map(|set| {
            let (support, ground) = set.slices();
            (support.to_vec(), ground.to_vec())
        })
    }
    /// A parked hull's slide under a burst's shove (ADR-286): the same
    /// acceptance as a driven move. Terrain spends a refused shove; a hull
    /// contact passes part of it to that hull (ADR-359). Returns the accepted
    /// displacement.
    fn slide(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        b: &UnitBody,
        others: &[Obstacle],
        response: crate::mobility::Mobility,
    ) -> V3 {
        self.contact_velocity = self.shove;
        if self.shove.len_sq() == Fx::ZERO {
            return V3::ZERO;
        }
        let lim = response.limits(&Limits::of(&self.chassis, TICKS), true);
        let mut ground =
            nav::vehicle::Probe::around(w, &self.yielding, [self.pos[0], self.pos[2]], 96)
                .with_rubble(rubble)
                .without_structure_opt(self.excluded_wreck_structure).with_underpass_ref_opt(self.underpass_ref);
        let shape = self.shape(b);
        let current = ground.pose_crush_flag([self.pos[0], self.pos[2]], self.drive.head, shape);
        let nx = self.pos[0].add(self.shove.x.div(Fx::from_int(TICKS)));
        let nz = self.pos[2].add(self.shove.z.div(Fx::from_int(TICKS)));
        let target = ground.pose_crush_flag([nx, nz], self.drive.head, shape);
        let previous = Obstacle::of(self, b);
        let mut candidate = previous;
        candidate.pos[0] = nx;
        candidate.pos[2] = nz;
        self.contact_candidates.rebuild(&previous,
            self.shove.x.abs().max(self.shove.z.abs()).div(Fx::from_int(TICKS)), others);
        let collision = self.contact_candidates.for_shove(&previous, &candidate, others);
        let (x, z) = (nx.to_int_trunc(), nz.to_int_trunc());
        let mut transition=TransitionProof::geometry([self.pos[0],self.pos[2]],[nx,nz],current,target,shape,
            TransitionPolicy::passive(shape,true,target.blocked<current.blocked));
        let terrain_allowed = transition.accepted()
            && x >= EDGE
            && z >= EDGE
            && x < w.nx as i32 - EDGE
            && z < w.nz as i32 - EDGE
;
        if !terrain_allowed && transition.accepted() {transition.refuse(TransitionReason::Bounds);}
        if collision.is_some() {transition.refuse(TransitionReason::Obstacle);}
        if self.anchor_trace.is_some() {
            self.transition_sources(&mut ground,&mut transition,[self.drive.head;2],shape);
            self.anchor_trace.as_deref_mut().unwrap().transition=Some(transition);
        }
        let allowed = terrain_allowed && collision.is_none();
        let moved = if allowed {
            let d = V3::new(nx.sub(self.pos[0]), Fx::ZERO, nz.sub(self.pos[2]));
            self.pos[0] = nx;
            self.pos[2] = nz;
            self.floors = {
                let f = target.floors;
                [f[3], f[1], f[2], f[0]]
            };
            d
        } else {
            if terrain_allowed {
                if let Some(index) = collision {
                    self.record_contact(index, &others[index], self.shove);
                }
            } else {
                self.shove = V3::ZERO;
                self.contact_velocity = V3::ZERO;
            }
            V3::ZERO
        };
        self.brake_shove(&lim);
        // What yields to a shoved hull falls as it does to a driven one
        // (ADR-452): slid into standing trunks, the hull stood in them
        // until it next drove.
        if self.rigs.is_empty()
            && ((allowed && target.crush > 0) || (!allowed && current.crush > 0))
        {
            self.cut = ground.crushed_limit(
                [self.pos[0], self.pos[2]],
                self.drive.head,
                shape,
                self.cut_limit,
            );
        }
        moved
    }
    /// Whether the legs carry the hull: a tracked hull always, a walker
    /// with at least two legs neither lost nor buckled (ADR-280). A walker
    /// with fewer sits at the collapse clearance on its folded legs
    /// (ADR-304): dead, or with every leg gone or buckled.
    fn carried(&self) -> bool {
        self.rigs.is_empty()
            || self
                .legs_lost
                .iter()
                .zip(&self.legs_buckled)
                .filter(|(lost, buckled)| !**lost && !**buckled)
                .count()
                >= 2
    }
    pub(super) fn can_drive(&self, response: crate::mobility::Mobility) -> bool {
        response.engine > Fx::ZERO && response.traction > Fx::ZERO && self.carried()
    }
    /// Passive settling reads neighbours only when a horizontal shove exists.
    /// Driven motion includes failed engines in its live obstacle domain.
    pub(super) fn needs_obstacles(&self, driven: bool) -> bool {
        driven && self.enabled || self.shove != V3::ZERO
    }
    /// Conservative domain of a motor-only tick. Planning may inspect remote
    /// goals or an older search origin, so it deliberately retains a full list.
    /// No guessed local radius is substituted for any planning consumer.
    pub(super) fn step_neighbor_region(&self, own: &Obstacle,
        response: crate::mobility::Mobility) -> Option<([Fx; 2], Fx)> {
        if self.may_start
            || (self.hunt.is_some() && !self.prepared_hunt)
            || self.unsmoothed_plan
        {
            return None;
        }
        // advance approaches its target without overshooting. Existing
        // momentum or the maximum requested speed therefore bounds all
        // acceleration/braking outcomes without rebuilding chassis Limits.
        let mut peak = Fx::from_int(self.speed).mul(response.engine).mul(response.traction).abs();
        if self.navigation.escape_speed_pct > 100 {
            peak = peak.mul(Fx::from_ratio(self.navigation.escape_speed_pct, 100));
        }
        if let Some([throttle, _]) = self.pilot {
            peak = peak.mul(Fx::from_int(i32::from(throttle).abs().max(1)));
        }
        let travel = self.drive.vel.abs().max(peak)
            .add(self.shove.x.abs().max(self.shove.z.abs())).div(Fx::from_int(TICKS));
        let collision = own.half[0].add(own.half[1]).add(travel).add(Fx::ONE);
        // A rounded preview reaches at most preview to the corner, then at
        // most preview along its next leg. Coast reaches only one preview.
        // Cover that whole square, every body yaw and the margin used by it.
        // A single step can also sweep past the penultimate waypoint (`cursor + 2 >= path.len()`),
        // reach the final waypoint `g`, and inspect `destination` inside the goal ring.
        let goal_ring_reach = if self.rigs.is_empty()
            && !self.partial_path
            && self.route.is_empty()
            && self.cursor < self.path.len()
            && self.cursor + 2 >= self.path.len()
        {
            if let Some(d) = self.destination {
                let g = self.path[self.path.len() - 1];
                let ring = 4 * self.navigation.cell_units;
                let g_dist_inf = Fx::from_int(g[0])
                    .sub(self.pos[0])
                    .abs()
                    .max(Fx::from_int(g[1]).sub(self.pos[2]).abs());
                let g_gate = travel.add(Fx::from_int(
                    self.arrival.max(0) + self.navigation.cell_units.max(0) + 4,
                ));
                if d != g && g_dist_inf <= g_gate && (0..2).all(|a| (d[a] - g[a]).abs() <= ring) {
                    let d_reach = Fx::from_int(d[0])
                        .sub(self.pos[0])
                        .abs()
                        .max(Fx::from_int(d[1]).sub(self.pos[2]).abs());
                    d_reach
                        .add(travel)
                        .add(own.half[0])
                        .add(own.half[1])
                        .add(Fx::from_int(self.navigation.plan_margin.max(0) + 4))
                } else {
                    Fx::ZERO
                }
            } else {
                Fx::ZERO
            }
        } else {
            Fx::ZERO
        };
        let unwedge_walker = !self.rigs.is_empty()
            && (self.blocked_ticks >= 3 || self.escape >= ESCAPES || self.escape_left > 0);
        let min_preview = if unwedge_walker {
            108.max(self.navigation.cell_units.saturating_add(8))
        } else {
            48.max(self.navigation.cell_units.saturating_add(8))
        };
        let preview = Fx::from_int(self.navigation.corner_lookahead_units.max(0))
            .mul(Fx::from_int(2))
            .max(Fx::from_int(min_preview))
            .add(own.half[0]).add(own.half[1])
            .add(Fx::from_int(self.navigation.plan_margin + 2));
        Some(([self.pos[0], self.pos[2]], collision.max(preview).max(goal_ring_reach)))
    }
    /// Installed propulsion can try to recover a stance. Buckled legs do not
    /// permanently remove this ability; lost legs and severed machinery do.
    pub(super) fn can_reposition(&self, response: crate::mobility::Mobility) -> bool {
        response.engine > Fx::ZERO
            && response.traction > Fx::ZERO
            && (self.rigs.is_empty() || self.legs_lost.iter().filter(|lost| !**lost).count() >= 2)
    }
    /// The ride of this hull now: the chassis' ride at the range's gravity
    /// and the body's own mobility (ADR-305), low on its legs when none
    /// carries them (ADR-304).
    #[inline]
    fn traction_load(&self, hull_load: Fx) -> Fx {
        if !self.rigs.is_empty()
            && self.carried()
            && hull_load > Fx::ZERO
            && self.chassis.max_tilt_pct >= 95
        {
            Fx::ONE
        } else {
            hull_load
        }
    }
    fn ride_now(
        &self,
        b: &UnitBody,
        gravity: i32,
        response: crate::mobility::Mobility,
    ) -> phys::Ride {
        let mut r = crate::ride::ride_of(&self.chassis);
        r.gravity = Fx::from_int(gravity);
        r.preload = r.gravity.div(Fx::from_int(4));
        if self.carried() && self.ride_drop > Fx::ZERO {
            let max_drop = self.root_clearance.sub(Fx::from_int(2)).max(Fx::ZERO);
            let drop = self.ride_drop.min(max_drop);
            r.clearance = r.clearance.sub(drop).max(Fx::ONE);
        }
        if !self.rigs.is_empty()
            && (self.legs_lost.iter().any(|lost| *lost)
                || self.legs_buckled.iter().any(|buckled| *buckled))
        {
            let damaged_min_up = Fx::from_ratio(
                stock_packs()
                    .sim
                    .chassis(modding::tuning::ChassisKind::Walking)
                    .max_tilt_pct
                    .clamp(0, 100),
                100,
            );
            r.min_up = r.min_up.min(damaged_min_up);
        }
        if !self.carried() {
            // The surviving root lands on its belly. Empty space where
            // the legs used to be is not a contact surface. Keep the
            // original body origin / suspension anchor relationship.
            let low = (0..b.vol.ny as usize)
                .find(|&y| {
                    (0..b.vol.nz as usize).any(|z| {
                        let start = (z * b.vol.ny as usize + y) * b.vol.words as usize;
                        b.vol.cols[start..start + b.vol.words as usize]
                            .iter()
                            .any(|v| *v != 0)
                    })
                });
            // No surviving root cannot carry the old standing height. Fall back
            // to the pristine root belly height (`root_clearance`) so detaching
            // the remaining root cells into `SectionJob` (`low == None`) never
            // shrinks `belly` back down to `r.clearance` and launches the wreck up.
            let fallback_belly = if self.root_clearance > Fx::ZERO {
                self.root_clearance
            } else {
                r.clearance
            };
            let belly = low.map_or(fallback_belly, |y| {
                Fx::from_ratio(y as i32 * b.mm as i32, voxel::unit::WORLD_MM as i32)
            });
            let gap = r.clearance.mul(Fx::from_ratio(self.collapse_pct, 100));
            r.clearance = r.clearance.sub(belly).add(gap);
            r.preload = Fx::ZERO;
            r.travel = r.travel.min(gap.max(Fx::ONE));
            r.damping = r.damping.max(r.stiffness.mul(Fx::from_int(2)));
        }
        response.ride(r)
    }
    /// Passive physics remains active without a drive order. Zero velocity
    /// does not prove support: terrain may disappear or a hop reach its apex.
    fn settle(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        b: &UnitBody,
        gravity: i32,
        response: crate::mobility::Mobility,
    ) {
        let (hc, hs) = crate::ride::heading_of(self.drive.head);
        let mut ground =
            nav::vehicle::Probe::around(w, &self.yielding, [self.pos[0], self.pos[2]], 96)
                .with_rubble(rubble)
                .without_structure_opt(self.excluded_wreck_structure).with_underpass_ref_opt(self.underpass_ref);
        let shape = self.shape(b);
        let position = [self.pos[0], self.pos[2]];
        let f = Self::cached_floors(
            &mut self.ground_memo,
            &mut ground,
            position,
            self.drive.head,
            shape,
        );
        let floors = [f[3], f[1], f[2], f[0]];
        self.floors = floors;
        let rigid_axle = self.rigs.is_empty() && (b.wheel_radius > 0 || b.rear_trailer);
        let (nominal, step_floors) = if rigid_axle {
            // Extrapolate `shape.support` floors along the fitted terrain plane
            // to the rigid-axle body corners so `phys::step` pitches at the true
            // terrain grade `g` while keeping springs at the clamped corner arms.
            (
                Self::rigid_axle_supports(b, shape.half),
                Self::rigid_axle_floors(b, shape, floors),
            )
        } else {
            (crate::ride::supports_of(&self.chassis), floors)
        };
        let legs = self.leg_supports(&nominal, &step_floors);
        let (support, ground) = legs
            .as_ref()
            .map_or((nominal.as_slice(), step_floors.as_slice()), SupportSet::slices);
        let mut r = self.ride_now(b, gravity, response);
        if self.terrain_capability().real_foot_supports && !support.is_empty() && support.len() != 4
        {
            r.preload = r.preload.mul(Fx::from_int(4)).div(Fx::from_int(support.len() as i32));
        }
        let dead_walker = !self.rigs.is_empty()
            && !self.carried()
            && (0..self.rigs.len()).all(|i| self.legs_lost[i] || self.legs_buckled[i]);
        let pre_step_y = self.hull.y;
        if dead_walker && self.hull.vy > Fx::ZERO {
            self.hull.vy = Fx::ZERO;
        }
        phys::step(
            &mut self.hull,
            support,
            ground,
            (hc, hs),
            V3::ZERO,
            &r,
            Fx::from_ratio(1, TICKS),
        );
        if dead_walker {
            if self.hull.vy > Fx::ZERO {
                self.hull.vy = Fx::ZERO;
            }
            let floor_top = support
                .iter()
                .zip(ground.iter())
                .fold(Fx::MIN, |acc, (s, &g)| {
                    let rx = s.x.mul(hc).sub(s.z.mul(hs));
                    let rz = s.x.mul(hs).add(s.z.mul(hc));
                    let lift = self.hull.up.x.mul(rx).add(self.hull.up.z.mul(rz)).neg();
                    acc.max(g.add(r.clearance).sub(r.travel).sub(lift))
                });
            if self.hull.y > pre_step_y && pre_step_y >= floor_top {
                self.hull.y = pre_step_y;
            }
        }
        if rigid_axle {
            self.clamp_rigid_axle_floors(b, shape, floors);
        }
        self.pos[1] = self
            .hull
            .y
            .sub(crate::ride::ride_of(&self.chassis).clearance);
    }
    /// A footing carries a rigid building, not a sprung vehicle. Check the
    /// actual world columns down to its buried toe; loose rubble cannot
    /// lift it or supply an attachment. A broken footing uses normal physics.
    pub(super) fn hold_foundation(&mut self, w: &World, b: &UnitBody) -> bool {
        if !self.emplaced || self.pos[1] != Fx::from_int(self.pos[1].to_int_trunc()) {
            return false;
        }
        let t = super::foundation::tuning();
        let shape = self.shape(b);
        let y = self.pos[1].to_int_trunc();
        let (c, s) = crate::ride::heading_of(self.drive.head);
        let mut count = 0;
        let anchored = self.root_grid.as_ref().map(|grid| (grid, self.frame(b)));
        let n = anchored.as_ref().map_or(9, |(g, _)| g.anchors.len());
        for i in 0..n {
            let [x, z] = if let Some((grid, frame)) = &anchored {
                let a = &grid.anchors[i];
                if y != grid.y || !a.attached(y, b, frame) {
                    continue;
                }
                a.xz
            } else {
                // Original nine slab columns in the original iteration order.
                let sx = i as i32 / 3 - 1;
                let sz = i as i32 % 3 - 1;
                let dx = Fx::from_int(sx * shape.half[0].max(shape.support[0]));
                let dz = Fx::from_int(sz * shape.half[1].max(shape.support[1]));
                [
                    self.pos[0].add(dx.mul(c)).sub(dz.mul(s)).to_int_trunc(),
                    self.pos[2].add(dx.mul(s)).add(dz.mul(c)).to_int_trunc(),
                ]
            };
            if x < 0 || z < 0 || y <= 0 || x >= w.nx as i32 || z >= w.nz as i32 {
                continue;
            }
            if w.material(x as u32, (y - 1) as u32, z as u32) == t.material
                && ((y - t.depth).max(0)..y).all(|h| w.material(x as u32, h as u32, z as u32) == t.material)
                // A deep cut below the footing must not leave an attached
                // slab floating on its own. Bedrock at y=0 is the world frame.
                && (0..(y - t.depth).max(0)).all(|h| w.material(x as u32, h as u32, z as u32) != 0)
            {
                count += 1;
                if count >= t.supports {
                    break;
                }
            }
        }
        if count < t.supports {
            return false;
        }
        self.hull = Chassis::resting(self.pos[1], &crate::ride::ride_of(&self.chassis));
        self.floors = [self.pos[1]; 4];
        self.shove = V3::ZERO;
        true
    }
    #[cfg(test)]
    pub(super) fn passive(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        b: &UnitBody,
        gravity: i32,
        response: crate::mobility::Mobility,
        others: &[Obstacle],
    ) {
        self.passive_changed(w, rubble, b, gravity, response, others, None);
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn passive_changed(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        b: &UnitBody,
        gravity: i32,
        response: crate::mobility::Mobility,
        others: &[Obstacle],
        changed: Option<&nav::vehicle::Changed>,
    ) {
        self.invalidate_ground(changed);
        if let Some(chg) = changed {
            self.note_parked_terrain_change(chg);
        }
        self.cut.clear();
        self.clear_contact();
        if self.hold_foundation(w, b) {
            self.drive.vel = Fx::ZERO;
            self.drive.yaw_rate = 0;
            self.terrain_columns = nav::vehicle::Columns::default();
            return;
        }
        // Passive motion does not receive the per-tick changed-page set.
        // Its last driven answers must not survive edits made while parked.
        self.terrain_columns = nav::vehicle::Columns::default();
        // Nothing drives a parked hull (ADR-434): its position already
        // stops advancing, and a speed kept from the last driven tick
        // led the aim at a standing target, went into contacts and
        // spilled pieces, and came back at once when driving resumed.
        self.drive.vel = Fx::ZERO;
        self.drive.yaw_rate = 0;
        let moved = self.slide(w, rubble, b, others, response);
        let previous_hull=self.hull;
        self.settle(w, rubble, b, gravity, response);
        self.refresh_footing(w, rubble, b, changed);
        if !self.rigs.is_empty() {let root=self.frame(b);self.fit_stance_height(w,rubble,b,previous_hull,&root,Fx::ZERO,V3::ZERO,0);}
        self.step_feet(w, rubble, b, moved, 0, Fx::ZERO);
    }
    /// Only the enclosing range can defer feet: it joins every job before
    /// changing terrain, applying contacts, observing poses or saving state.
    pub(super) fn defer_feet(&mut self) {
        debug_assert!(!self.defer_feet && self.pending_feet.is_none());
        self.defer_feet = true;
    }
    #[inline]
    pub(super) fn invalidate_support_fresh(&mut self) {
        self.support_fresh = false;
    }
    #[inline]
    fn sync_emergency_swing(&mut self) {
        let emergency_swing = self.shove != V3::ZERO || !self.hull.grounded();
        for rig in &mut self.rigs {
            rig.emergency_swing = emergency_swing;
        }
    }
    pub(super) fn finish_feet(&mut self, w: &World, rubble: &nav::vehicle::Rubble, b: &UnitBody) {
        self.defer_feet = false;
        if let Some(step) = self.pending_feet.take() {
            self.step_feet(w, rubble, b, step.linear, step.angular, step.cycles);
        }
    }
    /// Advance a walker's feet one tick from the motion just accepted
    /// (ADR-279): the displacement, yaw step and phase advance of this
    /// tick, the terrain under each sole, and whether the hull carries
    /// load. A lost leg keeps its last state.
    fn transition_sources(&self,ground:&mut nav::vehicle::Probe<'_>,proof:&mut TransitionProof,heads:[i32;2],shape:nav::vehicle::Shape) {
        if self.rigs.is_empty() {ground.resolve_transition_sources(proof,heads,shape);return;}
        proof.heads=heads;
        if self.feet.len()>256 {proof.refuse(TransitionReason::Budget);return;}
        for (leg,foot) in self.feet.iter().enumerate() {
            if self.legs_lost[leg] || self.legs_buckled[leg] {continue;}
            let Some(contact)=foot.contact else {continue;};let Some(source)=foot.support.source else {continue;};
            let validity=ground.source_validity(source);
            // The ankle is above the surface by the occupied sole's offset.
            // Query its first supported probe (or an occupied probe while
            // rejected), not the ankle and not a nominal hull corner.
            let index=if foot.support.supported_mask==0 {0}else{foot.support.supported_mask.trailing_zeros() as usize};
            let p=self.rigs[leg].sole.probes().get(index).copied().unwrap_or(V3::ZERO);
            let axes=contact.axes();let at=contact.pos.add(axes[0].scale(p.x)).add(axes[1].scale(p.y)).add(axes[2].scale(p.z));
            let query=std::cell::RefCell::new(&mut *ground);
            proof.sources.push(nav::vehicle::support::Surface::sample(&query,at.x,at.y,at.z));
            proof.soles.push(nav::vehicle::transition::SoleEvidence {leg,at:[contact.pos.x,contact.pos.y,contact.pos.z],probe_at:[at.x,at.y,at.z],source,
                signature:foot.support.signature,supported_mask:foot.support.supported_mask,samples:foot.support.samples,
                planted:foot.planted(),ready:foot.ready(),validity});
        }
        proof.sources_checked=true;
    }

    pub fn trace_anchors(&mut self, enabled:bool) {
        if enabled {self.anchor_trace.get_or_insert_with(Default::default).compare_footholds = false;}
        else {self.anchor_trace=None;}
    }
    pub fn compare_traced_footholds(&mut self) {
        if let Some(trace) = self.anchor_trace.as_deref_mut() {
            trace.compare_footholds = true;
        }
    }
    pub fn anchor_trace(&self)->Option<&crate::gait::AnchorTrace> {self.anchor_trace.as_deref()}
    pub fn clear_anchor_trace(&mut self) {if let Some(t)=self.anchor_trace.as_deref_mut(){t.clear();}}

    /// Read-only obstacle footprint `(full_half, effective_half, height, head)` for X-ray visualization.
    pub fn obstacle_footprint(&self, body: &UnitBody) -> ([Fx; 2], [Fx; 2], Fx, i32) {
        let obs = Obstacle::of(self, body);
        let low = Obstacle {
            height: Fx::from_int(32),
            ..obs
        };
        (obs.half, obs.effective_half(&low), obs.height, obs.head)
    }

    /// Read-only search & stall state `(fine_hunt_active, coarse_active, blocked_ticks)`.
    pub fn search_pending(&self) -> (bool, bool, u32) {
        (self.hunt.is_some(), self.coarse.is_some(), self.blocked_ticks)
    }

    pub fn set_walking_ml_override(
        &mut self,
        ml: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
    ) {
        self.ml_override = ml;
    }

    #[inline]
    pub fn active_walking_ml(&self) -> &modding::walking_ml::Tuning {
        match self.ml_override.as_deref() {
            Some(ml) => ml,
            None => stock_walking_ml(),
        }
    }

    #[inline]
    pub fn active_walking_terrain(&self) -> &modding::walking_terrain::Tuning {
        self.terrain_override
            .as_deref()
            .unwrap_or(&stock_packs().walking_terrain)
    }

    pub fn set_walking_terrain_override(
        &mut self,
        wt: Option<std::sync::Arc<modding::walking_terrain::Tuning>>,
        course: &modding::range::RangeCourse,
    ) {
        self.terrain_override = wt;
        self.apply_walking_terrain(course);
    }

    pub fn set_navigation_override(
        &mut self,
        body: &UnitBody,
        kind: modding::range::RangeUnitKind,
        mut nav: modding::navigation::Navigation,
    ) {
        let _ = body;
        if kind == modding::range::RangeUnitKind::Strider
            && nav.plan_margin == stock_packs().navigation.plan_margin
        {
            nav.plan_margin = nav.plan_margin.max(3);
        }
        self.yielding = nav.fell.materials.to_vec();
        self.navigation = nav;
        self.search_slice_limit = match kind {
            modding::range::RangeUnitKind::Spider
            | modding::range::RangeUnitKind::Walker04 => SPIDER_SEARCH_SLICE,
            modding::range::RangeUnitKind::RazlomT3 => 48,
            modding::range::RangeUnitKind::Strider => 96,
            _ => usize::MAX,
        };
        self.ground_memo = None;
    }

    /// Rebuilds walking chassis, gait, drive scaling, and terrain capability from
    /// optional runtime `.ron` overrides (`sim.ron`, `spider.ron`, `walker-rig.ron`)
    /// without recompiling. Returns `true` if the resting hull pose was re-settled.
    pub fn apply_chassis_overrides(
        &mut self,
        body: &UnitBody,
        kind: modding::range::RangeUnitKind,
        course: &modding::range::RangeCourse,
        sim: Option<&crate::Tuning>,
        spider: Option<&modding::spider::Tuning>,
        walker_rig: Option<&modding::walker_rig::Tuning>,
    ) -> bool {
        self.spider_step_override = spider.map(|s| s.step);
        self.walker_turn_step_override = walker_rig.map(|w| w.turn_step_degrees);
        let mut resettled = false;
        if !self.rigs.is_empty()
            && (sim.is_some()
                || spider.is_some()
                || walker_rig.is_some()
                || self.terrain_override.is_some())
        {
            let packs = stock_packs();
            let t = sim.unwrap_or(&packs.sim);
            let mut chassis = match kind {
                modding::range::RangeUnitKind::Spider => {
                    spider.unwrap_or_else(|| spider_tuning()).chassis
                }
                _ => t.walking,
            };
            let cm_per_unit = (i32::from(voxel::unit::WORLD_MM) / 10).max(1);
            let old_ride_drop = self.ride_drop;
            let mut new_ride_drop = Fx::ZERO;
            if kind == modding::range::RangeUnitKind::Commander {
                let rig = super::commander::tuning();
                chassis.thrust = (chassis.thrust.saturating_mul(rig.thrust_pct) / 100).max(1);
                chassis.turn = rig.turn_deg_s;
                chassis.inertia = (chassis.inertia.saturating_mul(rig.inertia_pct) / 100).max(1);
                chassis.support_x_cm = rig.support_x_cm;
                chassis.support_z_cm = rig.support_z_cm;
                chassis.max_tilt_pct = rig.max_tilt_pct;
                chassis.settle_tilt_pct = rig.settle_tilt_pct;
                if let Some(gait) = chassis.gait.as_mut() {
                    gait.stride_cm = rig.stride_cm;
                    gait.duty_pct = rig.duty_pct;
                    gait.lift_cm = rig.lift_cm;
                    gait.offset_pct = rig.offset_pct;
                    gait.body_sway_pct = rig.body_sway_pct;
                }
                new_ride_drop = Fx::from_ratio(rig.ride_drop_cm, cm_per_unit);
            }
            if kind == modding::range::RangeUnitKind::Walker04 {
                let rig = walker_rig.unwrap_or_else(|| super::walker::tuning());
                chassis.turn = rig.turn_deg_s;
                chassis.support_x_cm = rig.support_x_cm;
                chassis.support_z_cm = rig.support_z_cm;
                chassis.max_tilt_pct = rig.max_tilt_pct;
                chassis.inertia = rig.inertia;
                chassis.settle_tilt_pct = rig.settle_tilt_pct;
                if let Some(gait) = chassis.gait.as_mut() {
                    gait.stride_cm = rig.stride_cm;
                    gait.duty_pct = rig.duty_pct;
                    gait.lift_cm = rig.lift_cm;
                    gait.offset_pct = rig.offset_pct;
                    gait.body_sway_pct = rig.body_sway_pct;
                }
                chassis.thrust = (chassis.thrust.saturating_mul(rig.thrust_pct) / 100).max(1);
                chassis.brake = (chassis.brake.saturating_mul(rig.brake_pct) / 100).max(1);
                new_ride_drop = Fx::from_ratio(rig.ride_drop_cm, cm_per_unit);
            }
            let needs_rest_crouch = self.rigs.first().is_some_and(|rig| {
                let max_len = rig.l1.add(rig.l2).mul(Fx::from_ratio(92, 100));
                rig.ankle.sub(rig.hip).len_sq() > max_len.mul(max_len)
            });
            if self.rigs.len() >= 4 && needs_rest_crouch {
                let wt = self.active_walking_terrain();
                let cap = if self.rigs.len() > 4 { wt.spider } else { wt.multiped };
                new_ride_drop = Fx::from_ratio(cap.ride_drop_cm, cm_per_unit);
            }
            self.ride_drop = new_ride_drop;
            if let Some(g) = chassis.gait.as_mut() {
                if g.lane_duty_pct > 0
                    && crate::gait::lane_stride(&self.rigs, Fx::from_ratio(g.duty_pct, 100))
                        .is_some_and(|limit| {
                            limit < Fx::from_ratio(g.stride_cm, voxel::unit::WORLD_MM as i32 / 10)
                        })
                {
                    g.duty_pct = g.duty_pct.min(i32::from(g.lane_duty_pct));
                }
                if let Some(limit) =
                    crate::gait::lane_stride(&self.rigs, Fx::from_ratio(g.duty_pct, 100))
                {
                    let cm = limit
                        .mul(Fx::from_int(voxel::unit::WORLD_MM as i32 / 10))
                        .to_int_trunc();
                    g.stride_cm = g.stride_cm.min(cm.max(1));
                }
            }
            let chassis_changed = chassis != self.chassis || old_ride_drop != self.ride_drop;
            self.chassis = chassis;
            let body_mass =
                (u128::from(body.volume_mm3()) * chassis.density as u128 / 1_000_000_000).max(1);
            let reference_mass = u128::from(packs.terrain_motion.reference_mass_kg);
            self.surface_loss = Fx::from_ratio(packs.terrain_motion.max_loss_pct, 100)
                .mul(Fx(((reference_mass << 32) / (reference_mass + body_mass)) as i64));
            self.drive_scale = drive::drive_factor(
                i64::from(chassis.mass) * 1000,
                body_mass as i64,
            );
            if kind == modding::range::RangeUnitKind::Spider {
                self.speed = spider.map_or_else(|| course_speed(kind, course), |s| s.speed);
            }
            self.step_cycle = Default::default();
            self.ground_memo = None;
            if chassis_changed
                && self.destination.is_none()
                && self.drive.vel == Fx::ZERO
                && self.phase == 0
            {
                let delta_drop = old_ride_drop.sub(self.ride_drop);
                self.pos[1] = self.pos[1].add(delta_drop);
                if !self.enabled {
                    self.hull = Chassis::resting(self.pos[1], &crate::ride::ride_of(&self.chassis));
                } else {
                    self.hull.y = self.hull.y.add(delta_drop);
                }
                resettled = true;
            }
        } else if kind == modding::range::RangeUnitKind::Spider && spider.is_some() {
            self.speed = spider.map_or_else(|| course_speed(kind, course), |s| s.speed);
        }
        self.apply_walking_terrain(course);
        if let Some(wr) = walker_rig.filter(|_| kind == modding::range::RangeUnitKind::Walker04) {
            for rig in &mut self.rigs {
                rig.min_swing_ticks = wr.min_swing_ticks;
                rig.max_swing_ticks = wr.max_swing_ticks;
                rig.ds_min_ticks = wr.ds_min_ticks;
            }
        }
        resettled
    }

    pub(super) fn rehydrate_active_searches(&mut self, world_size: [u32; 2]) {
        if let Some(hunt) = self.hunt.take() {
            let mut b = Blob::new();
            hunt.save(&mut b);
            let mut sc = Scan::new(&b.v);
            self.hunt = nav::vehicle::Hunt::load_with_surface(
                &mut sc,
                &self.yielding,
                self.terrain_detail,
                self.rigs.is_empty(),
            )
            .map(|mut h| {
                h.install_underpass_ref(self.underpass_ref);
                std::sync::Arc::new(h)
            });
        }
        if self.coarse.is_some() {
            let mut b = Blob::new();
            self.save_coarse(&mut b);
            self.coarse = None;
            let mut sc = Scan::new(&b.v);
            let _ = self.load_coarse(&mut sc, world_size);
        }
    }

    #[inline]
    fn make_alt_memo(&self) -> crate::gait::AlternativeMemo {
        crate::gait::AlternativeMemo::with_ml_and_pilot(
            self.ml_override.clone(),
            self.pilot.is_some(),
        )
        .with_foothold_tracing(self.anchor_trace.as_deref())
    }

    #[inline]
    fn has_damaged_legs(&self) -> bool {
        self.legs_lost.iter().any(|v| *v) || self.legs_buckled.iter().any(|v| *v)
    }

    /// A rolling stance is admitted as a set. No leg may be lost, suspended
    /// above a rut, or planted on an invalid support. Fall back to the normal
    /// walking solver without modifying any contact if one wheel fails.
    fn try_rolling_stance(
        &mut self,
        world: &World,
        rubble: &nav::vehicle::Rubble,
        body: &UnitBody,
    ) -> bool {
        if self.rigs.len() != 4 || !self.hull.grounded() || self.shove != V3::ZERO
            || self.has_damaged_legs()
            || self.feet.iter().any(|f| f.contact.is_some() && !f.planted())
        {
            return false;
        }
        let root = self.frame(body);
        let ceiling = self.foot_ceiling(&root);
        let profile = self.terrain_capability();
        let head = self.drive.head;
        let probe = std::cell::RefCell::new(
            nav::vehicle::Probe::for_search(world, &self.yielding, std::mem::take(&mut self.terrain_columns))
                .with_rubble(rubble)
                .without_structure_opt(self.excluded_wreck_structure).with_underpass_ref_opt(self.underpass_ref),
        );
        let mut next = std::array::from_fn::<_, 4, _>(|_| crate::gait::Foot::default());
        let ok = with_motor_scratch(|scratch| {
            let surface = ScratchSurface { scratch, probe: &probe };
            let floor = |x: Fx, z: Fx| {
                scratch.floor_at(x, z, || probe.borrow_mut().foot_floor_cell(x, z, ceiling))
            };
            for (rig, foot) in self.rigs.iter().zip(&mut next) {
                let centre = root.base.add(root.x.scale(rig.ankle.x))
                    .add(root.y.scale(rig.ankle.y)).add(root.z.scale(rig.ankle.z));
                let contact = rig.sole.contact(centre, head, &floor);
                if rig.sole_world_probes(&contact).iter().any(|p| floor(p.x, p.z) != self.floors[0]) {
                    return false;
                }
                foot.set_planted_touchdown(&root, head, contact);
                foot.assess_support_memo(rig, &root, head, &surface, &floor, profile, Fx::ZERO,
                    false, None, None);
                if !foot.ready() {
                    return false;
                }
            }
            true
        });
        self.terrain_columns = probe.into_inner().take_columns();
        if ok {
            self.feet.clone_from_slice(&next);
            self.prepared_feet = None;
            self.cut_feet(world, body);
        }
        ok
    }

    pub fn wheel_phase(&self) -> i32 {
        match self.wheels {
            Wheels::Hybrid(angle) => angle,
            _ => self.phase,
        }
    }

    // At a turn the left and right lanes follow different arcs. Project
    // both actual displacements on the bisector of the old and new axes.
    // Using the same quantized bases as Frame::world also handles a pivot
    // in place, reversed steering, and wrapping through zero heading.
    fn roll_axles(&mut self, b: &UnitBody, old_pos: [Fx; 3], old_head: i32) {
        let turn = angle::diff(self.drive.head, old_head);
        if !matches!(self.wheels, Wheels::Axles(_)) {
            self.phase = angle::norm(self.phase.wrapping_add(self.wheel_advance(b, old_pos)));
            return;
        }
        let (x0, z0) = crate::ride::heading_of(old_head);
        let (x1, z1) = crate::ride::heading_of(self.drive.head);
        let (x, z) = crate::ride::heading_of(old_head.wrapping_add(turn / 2));
        let travel = self.pos[0].sub(old_pos[0]).mul(x).add(self.pos[2].sub(old_pos[2]).mul(z));
        let scale = Fx::from_ratio(angle::FULL * 113, 710);
        // Round both signed increments. Always rounding down would leave
        // a slow drift, even after driving back over exactly the same path.
        let steps = |radians: Fx| radians.mul(scale).add(Fx::from_ratio(1,2)).to_int_trunc();
        let forward = steps(travel.div(Self::wheel_radius(b)));
        self.phase = angle::norm(self.phase.wrapping_add(forward));
        if turn == 0 {
            return;
        }
        // The wheel pivot is at the inboard edge of its lane. Use the
        // centre of the original tyre, even if its outside row is gone.
        let seg = &b.segments[0];
        let half_track_twice = i32::from(b.vol.nz)
            - 2 * (i32::from(seg.attach.at.2) - i32::from(seg.attach.pivot.2))
            - i32::from(seg.body.vol.nz);
        let lever = Fx::from_ratio(half_track_twice, 2 * i32::from(b.wheel_radius));
        let sweep = z1.sub(z0).mul(x).sub(x1.sub(x0).mul(z));
        let delta = steps(lever.mul(sweep));
        if let Wheels::Axles(split) = &mut self.wheels {
            *split = angle::norm(split.wrapping_add(delta));
        }
    }

    pub(super) fn wheel_angles(&self) -> [i32; 2] {
        match self.wheels {
            Wheels::Axles(delta) => [
                angle::norm(self.phase.wrapping_add(delta)),
                angle::norm(self.phase.wrapping_sub(delta)),
            ],
            _ => [self.wheel_phase(); 2],
        }
    }

    // Divide the approach into half-radius intervals. Use the same signed
    // motion and braking budget as steering, including reverse travel.
    fn hybrid_approach_speed(
        &self,
        b: &UnitBody,
        ground: &mut nav::vehicle::Probe<'_>,
        speed: Fx,
        brake: Fx,
    ) -> Fx {
        let radius = Self::wheel_radius(b);
        // Allow one second per radius for the legs to cross an edge.
        if speed.abs() <= radius {
            return speed;
        }
        let root = self.frame(b);
        let ceiling = self.foot_ceiling(&root);
        let direction = if speed < Fx::ZERO { root.x.scale(Fx::ONE.neg()) } else { root.x };
        let mut limit = speed.abs();
        let mut reference = None;
        for rig in &self.rigs {
            let at = root.base.add(root.x.scale(rig.ankle.x))
                .add(root.y.scale(rig.ankle.y)).add(root.z.scale(rig.ankle.z));
            for step in 0..=8 {
                let distance = radius.mul(Fx::from_ratio(step, 2));
                let p = at.add(direction.scale(distance));
                let y = ground.foot_floor_cell(p.x, p.z, ceiling);
                if y != *reference.get_or_insert(y) {
                    let room = distance.sub(radius);
                    limit = drive::stopping_speed_to(room, brake, TICKS, limit, radius);
                    break;
                }
            }
        }
        if speed < Fx::ZERO { limit.neg() } else { limit }
    }

    fn wheel_radius(b: &UnitBody) -> Fx {
        Fx::from_ratio(i32::from(b.wheel_radius) * i32::from(b.mm), i32::from(voxel::unit::WORLD_MM))
    }

    // The aft track pair follows the path taken by the hitch. Its axle is
    // halfway down the trailing chassis. Recover the previous axle from
    // the saved bend, then aim it towards the new hitch, respecting stops.
    // Stationary steering holds its last bend exactly (no angle drift).
    fn trailer_phase(&self, b: &UnitBody, old_pos: [Fx; 3], old_head: i32) -> i32 {
        if self.pos[0] == old_pos[0] && self.pos[2] == old_pos[2] && self.drive.head == old_head {
            return self.phase;
        }
        let pivot = &b.segments[0].attach;
        let unit = Fx::from_ratio(i32::from(b.mm), 2 * i32::from(voxel::unit::WORLD_MM));
        let dx = unit.mul(Fx::from_int(2 * i32::from(pivot.at.0) - i32::from(b.vol.nx)));
        let dz = unit.mul(Fx::from_int(2 * i32::from(pivot.at.2) - i32::from(b.vol.nz)));
        let hitch = |pos: [Fx;3], head| {
            let (c,s) = crate::ride::heading_of(head);
            [pos[0].add(dx.mul(c)).sub(dz.mul(s)), pos[2].add(dx.mul(s)).add(dz.mul(c))]
        };
        let arm = unit.mul(Fx::from_int(i32::from(pivot.at.0)));
        let (c,s) = crate::ride::heading_of(old_head.wrapping_add(self.phase));
        let [a,b] = hitch(old_pos,old_head);
        let [x,z] = hitch(self.pos,self.drive.head);
        let x = x.sub(a).add(c.mul(arm));
        let z = z.sub(b).add(s.mul(arm));
        let heading = if x == Fx::ZERO && z == Fx::ZERO {
            old_head.wrapping_add(self.phase)
        } else {
            angle::atan2(z.raw(),x.raw())
        };
        let limit = angle::FULL * i32::from(stock_packs().sim.studio_joint_deg) / 360;
        angle::norm(angle::diff(heading,self.drive.head).clamp(-limit,limit))
    }

    fn wheel_advance(&self, b: &UnitBody, old_pos: [Fx; 3]) -> i32 {
        // Use the accepted displacement along the axle's rolling direction.
        let (c, s) = crate::ride::heading_of(self.drive.head);
        let travel = self.pos[0].sub(old_pos[0]).mul(c).add(self.pos[2].sub(old_pos[2]).mul(s));
        let radius = Self::wheel_radius(b);
        travel.div(radius).mul(Fx::from_ratio(angle::FULL * 113, 710)).to_int_trunc()
    }

    fn rigid_axle_half(b: &UnitBody, shape_half: [i32; 2]) -> [Fx; 2] {
        let body_x = Fx::from_ratio(
            i32::from(b.vol.nx) * i32::from(b.mm),
            2 * i32::from(voxel::unit::WORLD_MM),
        );
        let body_z = Fx::from_ratio(
            i32::from(b.vol.nz) * i32::from(b.mm),
            2 * i32::from(voxel::unit::WORLD_MM),
        );
        [
            Fx::from_int(shape_half[0]).max(body_x),
            Fx::from_int(shape_half[1]).max(body_z),
        ]
    }

    fn rigid_axle_supports(b: &UnitBody, shape_half: [i32; 2]) -> [phys::Support; 4] {
        let [hx, hz] = Self::rigid_axle_half(b, shape_half);
        [
            phys::Support::new(hx, hz),
            phys::Support::new(hx, hz.neg()),
            phys::Support::new(hx.neg(), hz),
            phys::Support::new(hx.neg(), hz.neg()),
        ]
    }

    fn rigid_axle_plane(shape: nav::vehicle::Shape, base_floors: [Fx; 4]) -> (Fx, Fx) {
        let sx = Fx::from_int(shape.support[0]);
        let sz = Fx::from_int(shape.support[1]);
        let min_up = shape.min_up.max(Fx::from_ratio(1, 100));
        let max_grade = Fx::ONE
            .sub(min_up.mul(min_up))
            .max(Fx::ZERO)
            .sqrt()
            .div(min_up);
        let minmod = |a: Fx, b: Fx| -> Fx {
            if a > Fx::ZERO && b > Fx::ZERO {
                a.min(b)
            } else if a < Fx::ZERO && b < Fx::ZERO {
                a.max(b)
            } else {
                Fx::ZERO
            }
        };
        // Fit the slope from the actual `shape.support` sample arms:
        // base_floors = [(+sx,+sz), (+sx,-sz), (-sx,+sz), (-sx,-sz)].
        // `minmod` avoids extrapolating single-corner crater drops, and zeroing
        // when both parallel edges exceed `max_grade` avoids false lift over
        // cliffs/sheer crater walls.
        let gx = if sx > Fx::ZERO {
            let span_x = sx.add(sx);
            let gx_r = base_floors[0].sub(base_floors[2]).div(span_x);
            let gx_l = base_floors[1].sub(base_floors[3]).div(span_x);
            if gx_r.abs() > max_grade && gx_l.abs() > max_grade {
                Fx::ZERO
            } else {
                minmod(gx_r, gx_l).clamp(max_grade.neg(), max_grade)
            }
        } else {
            Fx::ZERO
        };
        let gz = if sz > Fx::ZERO {
            let span_z = sz.add(sz);
            let gz_f = base_floors[0].sub(base_floors[1]).div(span_z);
            let gz_r = base_floors[2].sub(base_floors[3]).div(span_z);
            if gz_f.abs() > max_grade && gz_r.abs() > max_grade {
                Fx::ZERO
            } else {
                minmod(gz_f, gz_r).clamp(max_grade.neg(), max_grade)
            }
        } else {
            Fx::ZERO
        };
        (gx, gz)
    }

    fn rigid_axle_floors(
        b: &UnitBody,
        shape: nav::vehicle::Shape,
        base_floors: [Fx; 4],
    ) -> [Fx; 4] {
        let [hx, hz] = Self::rigid_axle_half(b, shape.half);
        let sx = Fx::from_int(shape.support[0]);
        let sz = Fx::from_int(shape.support[1]);
        let (gx, gz) = Self::rigid_axle_plane(shape, base_floors);
        let dx = hx.sub(sx);
        let dz = hz.sub(sz);
        [
            base_floors[0].add(gx.mul(dx)).add(gz.mul(dz)),
            base_floors[1].add(gx.mul(dx)).sub(gz.mul(dz)),
            base_floors[2].sub(gx.mul(dx)).add(gz.mul(dz)),
            base_floors[3].sub(gx.mul(dx)).sub(gz.mul(dz)),
        ]
    }

    fn clamp_rigid_axle_floors(
        &mut self,
        b: &UnitBody,
        shape: nav::vehicle::Shape,
        base_floors: [Fx; 4],
    ) {
        let clearance = crate::ride::ride_of(&self.chassis).clearance;
        let base_y = self.hull.y.sub(clearance);
        let frame = crate::damage::Frame::new(
            b,
            V3::new(self.pos[0], base_y, self.pos[2]),
            self.drive.head,
            self.hull.up,
        );
        let [half_x, half_z] = Self::rigid_axle_half(b, shape.half);
        let hx = half_x.max(frame.centre[0].div(frame.scale));
        let hz = half_z.max(frame.centre[2].div(frame.scale));
        let sx = Fx::from_int(shape.support[0]);
        let sz = Fx::from_int(shape.support[1]);
        let (gx, gz) = Self::rigid_axle_plane(shape, base_floors);
        let (hc, hs) = crate::ride::heading_of(self.drive.head);
        // Project the tilted local axes onto horizontal heading/right so each
        // corner queries the fitted terrain plane at its actual horizontal XZ.
        let xx = frame.x.x.mul(hc).add(frame.x.z.mul(hs));
        let xz = frame.x.z.mul(hc).sub(frame.x.x.mul(hs));
        let zx = frame.z.x.mul(hc).add(frame.z.z.mul(hs));
        let zz = frame.z.z.mul(hc).sub(frame.z.x.mul(hs));
        let corners = [
            (hx, hz, sx, sz, base_floors[0]),
            (hx, hz.neg(), sx, sz.neg(), base_floors[1]),
            (hx.neg(), hz, sx.neg(), sz, base_floors[2]),
            (hx.neg(), hz.neg(), sx.neg(), sz.neg(), base_floors[3]),
        ];
        let mut max_sink = Fx::ZERO;
        let mut clamped = 0i32;
        for (cx, cz, sample_x, sample_z, sample_floor) in corners {
            let lx = cx.mul(xx).add(cz.mul(zx));
            let lz = cx.mul(xz).add(cz.mul(zz));
            let floor = sample_floor
                .add(gx.mul(lx.sub(sample_x)))
                .add(gz.mul(lz.sub(sample_z)));
            let corner_y = base_y.add(frame.x.y.mul(cx)).add(frame.z.y.mul(cz));
            let sink = floor.sub(corner_y);
            if sink > Fx::ZERO {
                clamped += 1;
                if sink > max_sink {
                    max_sink = sink;
                }
            }
        }
        if b.rear_trailer
            && b.wheel_radius == 0
            && self.phase != 0
            && !b.segments.is_empty()
            && hx > Fx::ZERO
            && hz > Fx::ZERO
        {
            let pivot = &b.segments[0].attach;
            let unit = Fx::from_ratio(i32::from(b.mm), 2 * i32::from(voxel::unit::WORLD_MM));
            let hitch_x = unit.mul(Fx::from_int(2 * i32::from(pivot.at.0) - i32::from(b.vol.nx)));
            let hitch_z = unit.mul(Fx::from_int(2 * i32::from(pivot.at.2) - i32::from(b.vol.nz)));
            let (cp, sp) = crate::ride::heading_of(self.phase);
            for (dz_corner, sample_z, sample_floor) in
                [(hz, sz, base_floors[2]), (hz.neg(), sz.neg(), base_floors[3])]
            {
                let dx = hx.neg().sub(hitch_x);
                let dz = dz_corner.sub(hitch_z);
                let tx = hitch_x.add(dx.mul(cp)).sub(dz.mul(sp));
                let tz = hitch_z.add(dx.mul(sp)).add(dz.mul(cp));
                let lx = tx.mul(xx).add(tz.mul(zx));
                let lz = tx.mul(xz).add(tz.mul(zz));
                let floor = sample_floor
                    .add(gx.mul(lx.sub(sx.neg())))
                    .add(gz.mul(lz.sub(sample_z)));
                let corner_y = base_y.add(frame.x.y.mul(tx)).add(frame.z.y.mul(tz));
                let sink = floor.sub(corner_y);
                if sink > Fx::ZERO {
                    clamped += 1;
                    if sink > max_sink {
                        max_sink = sink;
                    }
                }
            }
        }
        if max_sink > Fx::ZERO {
            self.hull.y = self.hull.y.add(max_sink);
            if self.hull.vy < Fx::ZERO {
                self.hull.vy = Fx::ZERO;
            }
            self.hull.load = self.hull.load.max(Fx::from_ratio(clamped.min(4), 4));
        }
    }

    fn step_feet(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        b: &UnitBody,
        linear: V3,
        angular: i32,
        cycles: Fx,
        ) {
        let Some(g) = self.chassis.gait.as_ref() else {
            return;
        };
        if self.rigs.is_empty() {
            return;
        }
        if self.defer_feet {
            debug_assert!(self.pending_feet.is_none());
            self.pending_feet = Some(FeetStep {
                linear,
                angular,
                cycles,
            });
            return;
        }
        let gait = crate::gait::Gait::of(g);
        let root = self.frame(b);
        // A slow walk lifts less: the picture's rule, in per-second terms.
        let lift_scale = self.walking_lift_for(&root, &gait, cycles);
        // Reuse the motor's already invalidated, same-phase column pages.
        // Store rubble-inclusive answers on both paths: bare foot queries
        // must not poison the next motor query with a missing rubble top.
        let ground = std::cell::RefCell::new(
            nav::vehicle::Probe::for_search(
                w,
                &self.yielding,
                std::mem::take(&mut self.terrain_columns),
            )
            .with_rubble(rubble)
            .without_structure_opt(self.excluded_wreck_structure).with_underpass_ref_opt(self.underpass_ref),
        );
        let ceiling = self.foot_ceiling(&root);
        let profile=self.terrain_capability();
        let share = profile.min_support_pct;
        let carried = self.carried();
        let lock_anchors=self.has_support_window();
        let guided_biped=self.guided_biped(b);
        let spread = Self::walking_spread(&root);
        let grounded = self.hull.grounded();
        let head = self.drive.head;
        let phase = self.phase;
        let fold_milli = self.fold_milli;
        let side_guard = self.leg_side_guard;
        let multilegged = self.rigs.len() > 4;
        let was_swing_mask: u16 =
            if multilegged && carried && self.chassis.mass >= 250 && self.hull.grounded() {
                self.feet
                    .iter()
                    .enumerate()
                    .take(16)
                    .fold(0u16, |acc, (idx, f)| {
                        if !self.legs_lost[idx] && !self.legs_buckled[idx] && !f.planted() {
                            acc | (1u16 << idx)
                        } else {
                            acc
                        }
                    })
            } else {
                0
            };
        self.sync_emergency_swing();
        let prepared=self.prepared_feet.take().filter(|p|p.position==self.pos && p.head==head
            && p.up==self.hull.up && p.phase==phase && p.step==FeetStep{linear,angular,cycles}
            && lock_anchors && p.feet.len()==self.feet.len());
        if let Some(prepared) = prepared {
            self.feet.clone_from_slice(&prepared.feet);
            if let (Some(trace), Some(events)) = (self.anchor_trace.as_deref_mut(), prepared.trace) {
                trace.append(events);
            }
        } else {
            with_motor_scratch(|scratch| {
                let floor = |x: Fx, z: Fx| {
                    scratch.floor_at(x, z, || ground.borrow_mut().foot_floor_cell(x, z, ceiling))
                };
                let stance = crate::gait::Stance {
                    grounded,
                    root: &root,
                    head,
                    phase,
                    lift_scale,
                    linear,
                    angular,
                    cycles,
                    gait: &gait,
                    floor: &floor,
                };
                let surface_memo = ScratchSurface { scratch, probe: &ground };
                let alt_memo = self.make_alt_memo();
                let pre_step_contacts: Vec<Option<V3>> = if multilegged {
                    self.feet.iter().map(|f| f.contact.map(|c| c.pos)).collect()
                } else {
                    Vec::new()
                };
                Self::advance_walking_feet_heel_guard(
                    &self.rigs, &mut self.feet, &self.legs_lost,
                    &self.legs_buckled, &stance, side_guard,
                    share, carried, lock_anchors,
                    spread, fold_milli, guided_biped, self.anchor_trace.as_deref_mut(),
                    &surface_memo, profile, Some(&alt_memo), self.pilot.is_none(),
                );
                if let Some(t) = self.anchor_trace.as_deref_mut() {
                    t.merge_foothold(alt_memo.take_foothold_trace());
                }
                if !lock_anchors {
                    let alt_memo2 = self.make_alt_memo();
                    for (i, (rig, foot)) in self.rigs.iter().zip(&mut self.feet).enumerate() {
                        if !self.legs_lost[i] && !self.legs_buckled[i] {
                            if let Some(t) = self.anchor_trace.as_deref_mut() {
                                t.leg = i;
                            }
                            foot.reproject_stance_traced(
                                rig, &root, head, &floor, multilegged, self.anchor_trace.as_deref_mut(),
                            );
                            if foot.planted()
                                && (foot.support.readiness == crate::gait::Readiness::Pending
                                    || foot.contact.is_some_and(|c| {
                                        let d = c.pos.sub(root.base);
                                        !rig.contact_reachable(V3::new(
                                            d.dot(root.x),
                                            d.dot(root.y),
                                            d.dot(root.z),
                                        ))
                                    }))
                            {
                                foot.assess_support_memo(
                                    rig, &root, head, &surface_memo, &floor, profile,
                                    gait.lift.mul(lift_scale), false, Some(&alt_memo2),
                                    self.anchor_trace.as_deref_mut(),
                                );
                            }
                        }
                    }
                }
                if multilegged {
                    for (i, (rig, foot)) in self.rigs.iter().zip(&mut self.feet).enumerate() {
                        if !self.legs_lost[i] && !self.legs_buckled[i] {
                            let prev_pos = pre_step_contacts.get(i).copied().flatten();
                            let trace = self.anchor_trace.as_deref_mut();
                            if let Some(t) = trace {
                                t.leg = i;
                                foot.clamp_arriving_reach(rig, &root, head, prev_pos, Some(t));
                            } else {
                                foot.clamp_arriving_reach(rig, &root, head, prev_pos, None);
                            }
                        }
                    }
                }
            });
        }
        if was_swing_mask != 0 {
            let mut touchdowns = 0i32;
            for (idx, f) in self.feet.iter().enumerate().take(16) {
                if (was_swing_mask & (1u16 << idx)) != 0
                    && !self.legs_lost[idx]
                    && !self.legs_buckled[idx]
                    && f.planted()
                    && f.ready()
                {
                    touchdowns += 1;
                }
            }
            if touchdowns > 0 {
                let thud = Fx::from_ratio(7, 10).mul(Fx::from_int(touchdowns.min(2)));
                let next_vy = self.hull.vy.sub(thud).max(Fx::from_int(-2));
                self.hull.vy = next_vy.min(self.hull.vy);
            }
        }
        self.terrain_columns = ground.into_inner().take_columns();
        self.cut_feet(w, b);
    }

    // A recovery support polygon is admitted by geometry, never by lowering
    // the ordinary gait's support count. Lost and buckled legs cannot vote.
    fn support_triangle(
        feet: &[crate::gait::Foot],
        lost: &[bool],
        buckled: &[bool],
        root: &crate::damage::Frame,
        exclude: Option<usize>,
    ) -> bool {
        let points: Vec<_> = feet
            .iter()
            .enumerate()
            .filter(|(i, f)| {
                Some(*i) != exclude && !lost[*i] && !buckled[*i] && f.ready()
            })
            .filter_map(|(i, f)| f.contact.map(|c| (c.pos, i)))
            .collect();
        crate::gait::support_polygon(&points, root)
    }

    /// Shared by motor support preview and the deferred articulation phase.
    /// Previewing the same liftoff decisions prevents a departing foot from
    /// pulling the hull down immediately before its swing starts.
    #[cfg(test)]
    fn advance_walking_feet(rigs: &[crate::gait::LegRig], feet: &mut [crate::gait::Foot],
        lost: &[bool], buckled: &[bool], stance: &crate::gait::Stance<'_>,
        side_guard: bool, share: i32, carried: bool, lock_anchors: bool, spread: Fx, fold_milli: u32, guided_biped: bool,
        trace:Option<&mut crate::gait::AnchorTrace>,surface:&dyn nav::vehicle::support::Surface,profile:modding::walking_terrain::Capability) {
        Self::advance_walking_feet_memo(rigs,feet,lost,buckled,stance,side_guard,share,carried,lock_anchors,spread,fold_milli,guided_biped,trace,surface,profile,None);
    }

    #[cfg(test)]
    fn advance_walking_feet_memo(rigs: &[crate::gait::LegRig], feet: &mut [crate::gait::Foot],
        lost: &[bool], buckled: &[bool], stance: &crate::gait::Stance<'_>,
        side_guard: bool, share: i32, carried: bool, lock_anchors: bool, spread: Fx, fold_milli: u32, guided_biped: bool,
        trace:Option<&mut crate::gait::AnchorTrace>,surface:&dyn nav::vehicle::support::Surface,profile:modding::walking_terrain::Capability,
        alt_memo:Option<&crate::gait::AlternativeMemo>) {
        Self::advance_walking_feet_heel_guard(rigs,feet,lost,buckled,stance,side_guard,share,carried,lock_anchors,spread,fold_milli,guided_biped,trace,surface,profile,alt_memo,true);
    }

    fn advance_walking_feet_heel_guard(rigs: &[crate::gait::LegRig], feet: &mut [crate::gait::Foot],
        lost: &[bool], buckled: &[bool], stance: &crate::gait::Stance<'_>,
        side_guard: bool, share: i32, carried: bool, lock_anchors: bool, spread: Fx, fold_milli: u32, guided_biped: bool,
        trace:Option<&mut crate::gait::AnchorTrace>,surface:&dyn nav::vehicle::support::Surface,profile:modding::walking_terrain::Capability,
        alt_memo:Option<&crate::gait::AlternativeMemo>,skip_heel_nudge:bool) {
        if rigs.len()<=8 {
            Self::advance_walking_feet_sized_memo::<8>(rigs,feet,lost,buckled,stance,side_guard,share,carried,lock_anchors,spread,fold_milli,guided_biped,trace,surface,profile,alt_memo,skip_heel_nudge);
        } else {
            Self::advance_walking_feet_sized_memo::<256>(rigs,feet,lost,buckled,stance,side_guard,share,carried,lock_anchors,spread,fold_milli,guided_biped,trace,surface,profile,alt_memo,skip_heel_nudge);
        }
    }

    fn advance_walking_feet_braking(rigs: &[crate::gait::LegRig], feet: &mut [crate::gait::Foot],
        lost: &[bool], buckled: &[bool], stance: &crate::gait::Stance<'_>,
        side_guard: bool, share: i32, carried: bool, lock_anchors: bool, spread: Fx, fold_milli: u32, guided_biped: bool,
        trace:Option<&mut crate::gait::AnchorTrace>,surface:&dyn nav::vehicle::support::Surface,profile:modding::walking_terrain::Capability,
        alt_memo:Option<&crate::gait::AlternativeMemo>) {
        Self::advance_walking_feet_heel_guard(rigs,feet,lost,buckled,stance,side_guard,share,carried,lock_anchors,spread,fold_milli,guided_biped,trace,surface,profile,alt_memo,true);
    }

    #[cfg(test)]
    fn advance_walking_feet_sized<const N:usize>(rigs: &[crate::gait::LegRig], feet: &mut [crate::gait::Foot],
        lost: &[bool], buckled: &[bool], stance: &crate::gait::Stance<'_>,
        side_guard: bool, share: i32, carried: bool, lock_anchors: bool, spread: Fx, fold_milli: u32, guided_biped: bool,
        trace:Option<&mut crate::gait::AnchorTrace>,surface:&dyn nav::vehicle::support::Surface,profile:modding::walking_terrain::Capability) {
        Self::advance_walking_feet_sized_memo::<N>(rigs,feet,lost,buckled,stance,side_guard,share,carried,lock_anchors,spread,fold_milli,guided_biped,trace,surface,profile,None,false);
    }

    fn advance_walking_feet_sized_memo<const N:usize>(rigs: &[crate::gait::LegRig], feet: &mut [crate::gait::Foot],
        lost: &[bool], buckled: &[bool], stance: &crate::gait::Stance<'_>,
        side_guard: bool, share: i32, carried: bool, lock_anchors: bool, spread: Fx, fold_milli: u32, guided_biped: bool,
        mut trace:Option<&mut crate::gait::AnchorTrace>,surface:&dyn nav::vehicle::support::Surface,profile:modding::walking_terrain::Capability,
        alt_memo:Option<&crate::gait::AlternativeMemo>,in_braking:bool) {
        if lock_anchors && stance.cycles==Fx::ZERO && stance.linear==V3::ZERO && stance.angular==0
            && feet.iter().all(|f|f.ready()) {
            for foot in feet {
                foot.stance_age = foot.stance_age.saturating_add(1);
                foot.rebase(stance.root,stance.head);
            }
            return;
        }
        let mut was_planted_age = [0u16; N];
        for (idx, foot) in feet.iter().enumerate().take(N) {
            if foot.planted() {
                was_planted_age[idx] = foot.stance_age.saturating_add(1);
            }
        }
        // Two-legged walkers must finish existing swings before admitting a
        // new lift. Independent urgent/lane starts otherwise overlap even when
        // duty > 50%. This is O(legs), uses saved Foot state, and never gates
        // a route. The same decisions are previewed before body admission.
        let biped = side_guard && rigs.len() == 2;
        let carrying = if biped {
            crate::gait::Foot::departure_share()
        } else {
            Fx::ONE
        };
        // Reserve the existing biped placement width when choosing lift
        // deadlines and future footholds. Keep authored/saved rigs unchanged:
        // this local plan never refits an already planted world contact.
        let biped_rigs = (guided_biped && lock_anchors).then(|| std::array::from_fn::<_,2,_>(|i| {
            let mut rig=rigs[i].clone();
            let edge_margin = if rig.l1.add(rig.l2) <= Fx::from_int(45) {
                (rig.sole.width().div(Fx::from_int(8))).max(Fx::from_ratio(16, 1000))
            } else {
                Fx::ZERO
            };
            let side=rig.ankle.z.abs().mul(spread).add(edge_margin);
            if rig.ankle.z<Fx::ZERO {rig.lane.max[1]=rig.lane.max[1].min(side.neg());}
            else {rig.lane.min[1]=rig.lane.min[1].max(side);}
            rig
        }));
        let rigs=biped_rigs.as_ref().map_or(rigs,|planned|planned.as_slice());
        let healthy = lost.iter().zip(buckled).filter(|(a,b)| !**a && !**b).count();
        let any_damaged = lost.iter().any(|v| *v) || buckled.iter().any(|v| *v);
        let ml = match alt_memo {
            Some(memo) => memo.active_ml(),
            None => stock_walking_ml(),
        };
        let limp_summary = (!ml.is_classical() && any_damaged && healthy >= 2 && stance.cycles > Fx::ZERO)
            .then(|| {
                crate::walking_ml::summarize_body(
                    ml,
                    rigs,
                    feet,
                    lost,
                    buckled,
                    stance.root,
                    stance.phase,
                    &stance.gait.offset,
                )
            });
        let coordinated = carried && rigs.len() <= 256 &&
            (biped || rigs.len() >= 4 && share > 0);
        let minimum = if biped {1} else {(healthy * share as usize / 100).max(1)};
        let can_recover=coordinated && rigs.len()>4 && healthy==rigs.len() && minimum==(rigs.len()/2).max(3);
        let mut immediate_blocked=false;
        let mut has_landing_goal=false;
        let mut landing_feet:[Option<crate::gait::Foot>;N]=std::array::from_fn(|_|None);
        let mut pre_contacts=[None::<crate::gait::Contact>;N];
        if can_recover {
            for (idx,foot) in feet.iter().enumerate() {
                if foot.next_landing(&rigs[idx],stance.gait,stance.cycles).is_some_and(|t|t<=Fx::ONE) {
                    if foot.support.readiness==crate::gait::Readiness::Rejected {
                        immediate_blocked=true;
                        break;
                    }
                    landing_feet[idx]=Some(foot.clone());
                    has_landing_goal=true;
                }
            }
            if immediate_blocked || has_landing_goal {
                for (idx,foot) in feet.iter().enumerate() {
                    if foot.planted() {
                        pre_contacts[idx]=foot.contact;
                    }
                }
            }
        }
        let mut planted_at_start = [None::<crate::gait::Contact>; N];
        if rigs.len() == 4 {
            for (idx, foot) in feet.iter().enumerate().take(4) {
                if !lost[idx] && !buckled[idx] && foot.planted() {
                    planted_at_start[idx] = foot.contact;
                }
            }
        }
        let avoid_planted_heel = |i: usize,
                                  rig: &crate::gait::LegRig,
                                  foot: &mut crate::gait::Foot,
                                  planted_snap: &[Option<crate::gait::Contact>; N]| {
            if in_braking
                || rigs.len() != 4
                || rig.lane.head != 0
                || !foot.planted()
                || stance.root.y.y < Fx::from_ratio(998, 1000)
            {
                return;
            }
            let Some(c) = foot.contact else {
                return;
            };
            let d = c.pos.sub(stance.root.base);
            let mut local = V3::new(
                d.dot(stance.root.x),
                d.dot(stance.root.y),
                d.dot(stance.root.z),
            );
            let orig_x = local.x;
            for j in 0..4 {
                if j == i || rigs[j].ankle.z != rig.ankle.z {
                    continue;
                }
                let Some(nc) = planted_snap[j] else {
                    continue;
                };
                if c.pos.y.sub(nc.pos.y).abs() > Fx::from_ratio(1, 20) {
                    continue;
                }
                let dn = nc.pos.sub(stance.root.base);
                let nx = dn.dot(stance.root.x);
                let cell = Fx::ONE.div(stance.root.scale.max(Fx::from_ratio(1, 1000)));
                if rigs[j].ankle.x > rig.ankle.x {
                    let front_heel = rigs[j].sole.min_x().neg().max(Fx::ZERO);
                    let rear_toe = rig.sole.max_x().max(Fx::ZERO);
                    let sep = front_heel.add(rear_toe).add(cell.mul(Fx::from_ratio(502, 1000)));
                    let max_allow = nx.sub(sep);
                    if local.x > max_allow {
                        let cap_back = local.x.sub(Fx::from_int(2)).max(rig.ankle.x);
                        local.x = max_allow.max(cap_back);
                    }
                } else if rigs[j].ankle.x < rig.ankle.x {
                    let rear_toe = rigs[j].sole.max_x().max(Fx::ZERO);
                    let front_heel = rig.sole.min_x().neg().max(Fx::ZERO);
                    let sep = front_heel.add(rear_toe).add(cell.mul(Fx::from_ratio(502, 1000)));
                    let min_allow = nx.add(sep);
                    if local.x < min_allow {
                        let cap_fwd = local.x.add(Fx::from_int(2)).min(rig.ankle.x);
                        local.x = min_allow.min(cap_fwd);
                    }
                }
            }
            if local.x != orig_x {
                let world_pos = stance
                    .root
                    .base
                    .add(stance.root.x.scale(local.x))
                    .add(stance.root.y.scale(local.y))
                    .add(stance.root.z.scale(local.z));
                let nudged = rig.sole.contact(world_pos, c.head, stance.floor);
                let dn = nudged.pos.sub(stance.root.base);
                let ln = V3::new(
                    dn.dot(stance.root.x),
                    dn.dot(stance.root.y),
                    dn.dot(stance.root.z),
                );
                if rig.contact_reachable(ln)
                    && crate::gait::Foot::ready_at(rig, nudged, surface, profile)
                {
                    foot.set_planted_touchdown(stance.root, stance.head, nudged);
                }
            }
        };
        let mut recovery_allowed:Option<bool>=None;
        let mut advanced = [false; N];
        if coordinated {
            for (i, ((rig, foot), (lost, buckled))) in rigs.iter().zip(feet.iter_mut())
                .zip(lost.iter().zip(buckled)).enumerate() {
                if !*lost && !*buckled && !foot.planted() {
                    if let Some(t)=trace.as_deref_mut(){t.leg=i;}
                    let initial=foot.contact.is_none();
                    if side_guard && stance.grounded && lock_anchors && !initial {
                        foot.fit_walker_landing_side(rig,stance,spread,guided_biped,trace.as_deref_mut());
                    }
                    foot.step_ready_traced_memo(rig, stance, false, false, lock_anchors,carrying,surface,profile,alt_memo,trace.as_deref_mut());
                    if side_guard && stance.grounded && (!lock_anchors || initial) {
                        foot.keep_walker_side_traced(rig, stance.root, stance.head, spread, stance.floor,false,initial,trace.as_deref_mut());
                    }
                    if foot.planted() {
                        avoid_planted_heel(i, rig, foot, &planted_at_start);
                        foot.assess_support_memo(rig,stance.root,stance.head,surface,stance.floor,profile,stance.gait.lift.mul(stance.lift_scale),false,alt_memo,trace.as_deref_mut());
                    }
                    advanced[i] = true;
                }
            }
        }
        let mut supports = feet.iter().enumerate().filter(|(i, f)|
            !lost[*i] && !buckled[*i] && f.ready()).count();
        let mut lifted_in_step = 0usize;
        let mut quadrant=[0usize;4];let mut quadrant_legs=[0usize;4];
        if coordinated && rigs.len()>4 {
            for (i,(rig,foot)) in rigs.iter().zip(feet.iter()).enumerate() {
                if !lost[i] && !buckled[i] {
                    quadrant_legs[rig.support.min(3)]+=1;
                    quadrant[rig.support.min(3)]+=usize::from(foot.ready());
                }
            }
        }
        // Admit the earliest geometric deadline first, with the leg index
        // breaking ties. A boolean 'urgent' is insufficient: two legs may
        // both need a step within a swing, but only one runs out of lane now.
        let mut order=std::array::from_fn::<_,N,_>(|i|i);
        let mut deadlines=[Fx::MAX;N];
        if coordinated && (!biped || guided_biped) {
            for (i,(rig,foot)) in rigs.iter().zip(feet.iter()).enumerate() {
                deadlines[i]=foot.lift_deadline(rig,stance,Fx::from_ratio(profile.stance_reach_pct,100));
                if guided_biped {deadlines[i]=deadlines[i].min(foot.heading_deadline(stance));}
                if let Some(ref summary) = limp_summary {
                    if !lost[i] && !buckled[i] && deadlines[i] < Fx::MAX && deadlines[i] > Fx::ZERO {
                        let lmod = crate::walking_ml::eval_limp_leg(
                            ml,
                            summary,
                            i,
                            rig,
                            foot,
                            lost[i],
                            buckled[i],
                            stance.root,
                            stance.phase,
                            &stance.gait.offset,
                        );
                        deadlines[i] = deadlines[i].add(lmod.deadline_delta).max(Fx::from_ratio(1, 1000));
                    }
                }
            }
            order[..rigs.len()].sort_unstable_by_key(|&i|(deadlines[i],i));
        }
        let cohorts=coordinated && rigs.len()==4 && healthy==4 && minimum==2;
        let mut paired=[false;N];
        if cohorts && supports==4 {
            for &i in &order[..4] {
                if advanced[i] || !feet[i].requests_step(&rigs[i],stance,Fx::from_ratio(profile.stance_reach_pct,100)) {continue;}
                let partner=(0..4).find(|&j|j!=i && !advanced[j]
                    && rigs[i].hip.x.mul(rigs[j].hip.x)<Fx::ZERO
                    && rigs[i].hip.z.mul(rigs[j].hip.z)<Fx::ZERO);
                if let Some(j)=partner {
                    paired[i]=true;paired[j]=true;break;
                }
            }
        }
        let any_rail_blocked = immediate_blocked
            || rigs.iter().zip(&landing_feet[..rigs.len()]).any(|(rig, f)| {
                f.as_ref().is_some_and(|foot| foot.blocked_landing(rig, stance))
            })
            || feet.iter().enumerate().any(|(k, f)| {
                !lost[k]
                    && !buckled[k]
                    && !f.planted()
                    && (f.support.readiness == crate::gait::Readiness::Rejected
                        || f.blocked_landing(&rigs[k], stance))
            });
        for slot in 0..rigs.len() {
            let i=if coordinated {order[slot]} else {slot};
            if let Some(t)=trace.as_deref_mut(){t.leg=i;}
            if lost[i] {
                continue;
            }
            if buckled[i] {
                if carried {
                    feet[i].fold(&rigs[i], stance.root, stance.head, fold_milli, stance.floor);
                } else {
                    feet[i].fold_collapsed(&rigs[i], stance.root, stance.head, fold_milli, stance.floor);
                }
            } else {
                if coordinated && advanced[i] { continue; }
                // With four healthy legs, the final pair must span both axes.
                // Two adjacent feet meet the count but leave the opposite side
                // without a stance while the hull turns over it.
                let shin_emergency = coordinated
                    && rigs.len() == 4
                    && supports > minimum
                    && feet[i].planted()
                    && feet[i].contact.is_some_and(|c| {
                        let d = c.pos.sub(stance.root.base);
                        let loc = V3::new(
                            d.dot(stance.root.x),
                            d.dot(stance.root.y),
                            d.dot(stance.root.z),
                        );
                        let pose = rigs[i].solve_contact(loc);
                        rigs[i].hip.x < Fx::ZERO
                            && pose.ankle.y.sub(pose.knee.y)
                                >= rigs[i].l2.mul(Fx::from_ratio(14, 100))
                    });
                let balanced_pair = if shin_emergency {
                    true
                } else if coordinated && rigs.len() == 4 && healthy == 4 && supports == 3 {
                    let mut remaining = rigs.iter().zip(feet.iter()).enumerate()
                        .filter(|(j, (_, f))| *j != i && f.ready()).map(|(_, (r, _))| r);
                    match (remaining.next(), remaining.next()) {
                        (Some(a), Some(b)) => a.hip.x.mul(b.hip.x) < Fx::ZERO
                            && a.hip.z.mul(b.hip.z) < Fx::ZERO,
                        _ => false,
                    }
                } else { true };
                let unblocked_imminent = feet.iter().enumerate().any(|(k, f)| {
                    !lost[k]
                        && !buckled[k]
                        && !f.planted()
                        && f.support.readiness != crate::gait::Readiness::Rejected
                        && !f.blocked_landing(&rigs[k], stance)
                        && landing_feet[k]
                            .as_ref()
                            .is_none_or(|lf| !lf.blocked_landing(&rigs[k], stance))
                        && f.next_landing(&rigs[k], stance.gait, stance.cycles.max(Fx::from_ratio(1, 80)))
                            .is_some_and(|rem| rem <= Fx::ONE)
                });
                let recovery=can_recover && supports==minimum
                    && lifted_in_step == 0
                    && !unblocked_imminent
                    && (immediate_blocked || has_landing_goal)
                    && Self::support_triangle(feet, lost, buckled, stance.root, Some(i))
                    && *recovery_allowed.get_or_insert_with(|| {
                        let blocked=immediate_blocked || rigs.iter().zip(&landing_feet[..rigs.len()]).any(|(rig,f)| {
                            f.as_ref().is_some_and(|foot| foot.blocked_landing(rig,stance))
                        });
                        if !blocked {return false;}
                        let mut low=Fx::MAX;let mut high=Fx::MIN;
                        for (rig,c) in rigs.iter().zip(&pre_contacts[..rigs.len()]) {
                            if let Some(c)=c {
                                let axes=c.axes();
                                let top=rig.sole.probes().iter().map(|p| {
                                    let at=c.pos.add(axes[0].scale(p.x)).add(axes[1].scale(p.y)).add(axes[2].scale(p.z));
                                    (stance.floor)(at.x,at.z)
                                }).max().unwrap_or(c.pos.y);
                                low=low.min(top);high=high.max(top);
                            }
                        }
                        high>low && high.sub(low)>Fx::ONE.div(stance.root.scale)
                    });
                let rig = &rigs[i];
                let was_planted = feet[i].planted();
                let was_ready = feet[i].ready();
                let was_contact = feet[i].contact;
                let initial = feet[i].contact.is_none();
                let group = rig.support.min(3);
                let keep_quadrant=rigs.len()>4 && quadrant_legs[group]>1;
                let max_airborne = if rigs.len() > 4 {
                    (healthy / 2).max(1).min(healthy.saturating_sub(minimum))
                } else {
                    healthy.saturating_sub(minimum)
                };
                let wave_reserve_ok = !(rigs.len() > 4
                    && stance.root.y.y < Fx::from_ratio(998, 1000)
                    && !any_rail_blocked
                    && healthy == rigs.len()
                    && supports == minimum.saturating_add(1))
                    || deadlines[i] <= Fx::from_int(2);
                let under_airborne_cap =
                    biped || healthy.saturating_sub(supports) < max_airborne && wave_reserve_ok;
                let min_own_stance = (rig.min_swing_ticks as u16 / 2).max(rig.ds_min_ticks);
                let ds_ok = !biped
                    || healthy < 2
                    || !stance.grounded
                    || rig.emergency_swing
                    || (was_planted_age[1 - i] >= rig.ds_min_ticks
                        && was_planted_age[i] >= min_own_stance);
                let allow_unpaired_cohort =
                    any_rail_blocked || stance.linear.len_sq() <= Fx::from_int(25);
                // Count and quadrant guards alone admit adjacent lifts whose remaining
                // feet all lie to one side of the hull. Four or more surviving legs
                // must retain a real support polygon; three-leg recovery stays dynamic.
                let stable_after_lift = || {
                    rigs.len() <= 4
                        || healthy < 4
                        || !was_ready
                        || recovery
                        || Self::support_triangle(feet, lost, buckled, stance.root, Some(i))
                };
                let allow=!coordinated || recovery || supports > minimum && under_airborne_cap && balanced_pair && ds_ok
                    && (!keep_quadrant || quadrant[group]>1)
                    && (!cohorts || paired[i] || allow_unpaired_cohort && supports == 3 && balanced_pair)
                    && stable_after_lift();
                let foot = &mut feet[i];
                if side_guard && stance.grounded && lock_anchors && !initial {
                    foot.fit_walker_landing_side(rig,stance,spread,guided_biped,trace.as_deref_mut());
                }
                let biased_rig = limp_summary.as_ref().and_then(|summary| {
                    if !allow && foot.planted() {
                        return None;
                    }
                    let lmod = crate::walking_ml::eval_limp_leg(
                        ml,
                        summary,
                        i,
                        rig,
                        foot,
                        lost[i],
                        buckled[i],
                        stance.root,
                        stance.phase,
                        &stance.gait.offset,
                    );
                    if lmod.ankle_dx == Fx::ZERO && lmod.ankle_dz == Fx::ZERO {
                        return None;
                    }
                    let mut adj = rig.clone();
                    let rest_sq = rig.ankle.sub(rig.hip).len_sq();
                    let max_sq = rest_sq;
                    let min_d = rig.l1.sub(rig.l2).abs().mul(Fx::from_ratio(115, 100));
                    let min_sq = min_d.mul(min_d);
                    let mut dx = lmod.ankle_dx;
                    let mut dz = lmod.ankle_dz;
                    for _ in 0..3 {
                        let shifted = rig.lane_target(V3::new(
                            rig.ankle.x.add(dx),
                            rig.ankle.y,
                            rig.ankle.z.add(dz),
                        ));
                        let d_sq = shifted.sub(rig.hip).len_sq();
                        if d_sq <= max_sq && d_sq >= min_sq && rig.contact_reachable(shifted) {
                            adj.ankle = shifted;
                            break;
                        }
                        dx = dx.mul(Fx::from_ratio(1, 2));
                        dz = dz.mul(Fx::from_ratio(1, 2));
                    }
                    Some(adj)
                });
                let step_rig = biased_rig.as_ref().unwrap_or(rig);
                foot.step_ready_traced_memo(step_rig,stance,allow,cohorts && paired[i],lock_anchors,carrying,surface,profile,alt_memo,trace.as_deref_mut());
                if initial && side_guard && stance.grounded {
                    foot.keep_walker_side_traced(rig,stance.root,stance.head,spread,stance.floor,false,true,trace.as_deref_mut());
                }
                if foot.planted() && (!was_planted || foot.support.readiness==crate::gait::Readiness::Pending) {
                    if !was_planted {
                        avoid_planted_heel(i, rig, foot, &planted_at_start);
                    }
                    foot.assess_support_memo(rig,stance.root,stance.head,surface,stance.floor,profile,stance.gait.lift.mul(stance.lift_scale),false,alt_memo,trace.as_deref_mut());
                }
                if coordinated && was_ready && !foot.ready() {
                    if recovery {if let (Some(t),Some(c))=(trace.as_deref_mut(),foot.contact) {
                        t.record(crate::gait::AnchorReason::SupportRecovery,was_contact,c,Some(c),true,false);
                    }}
                    supports -= 1;
                    if keep_quadrant {quadrant[group]-=1;}
                }
                if side_guard && stance.grounded && !initial && !lock_anchors {
                    foot.keep_walker_side_traced(rig, stance.root, stance.head, spread, stance.floor,false,initial,trace.as_deref_mut());
                }
                if coordinated && !was_ready && foot.ready() {supports+=1;if keep_quadrant {quadrant[group]+=1;}}
                if coordinated {
                    if was_planted && !foot.planted() {
                        lifted_in_step += 1;
                    }
                    advanced[i]=true;
                }
            }
        }
    }

    fn terrain_capability(&self) -> modding::walking_terrain::Capability {
        let profiles = self.active_walking_terrain();
        if self.rigs.len() > 4 {profiles.spider}
        else if self.rigs.len() >= 4 {profiles.multiped} else {profiles.biped}
    }

    fn foot_ceiling(&self, root: &crate::damage::Frame) -> Fx {
        self.rigs.iter().map(|r| root.base.y
            .add(root.x.y.mul(r.hip.x)).add(root.y.y.mul(r.hip.y)).add(root.z.y.mul(r.hip.z)))
            .max().unwrap_or(root.base.y)
    }

    fn has_support_window(&self)->bool {
        let inverted_spider_shin = self.rigs.len() > 4
            && self.blocked_ticks >= 4
            && self
                .rigs
                .iter()
                .zip(&self.feet)
                .enumerate()
                .any(|(i, (rig, foot))| {
                    !self.legs_lost[i]
                        && !self.legs_buckled[i]
                        && foot.overstretched_stance(rig)
                });
        (self.leg_side_guard && self.rigs.len()==2
            || self.rigs.len()>=4
                && self.terrain_capability().min_support_pct>=50
                && !inverted_spider_shin)
            && self.carried() && self.hull.grounded() && self.shove==V3::ZERO
            && !self.legs_lost.iter().any(|v|*v) && !self.legs_buckled.iter().any(|v|*v)
    }

    fn guided_biped(&self,b:&UnitBody)->bool {
        self.leg_side_guard && self.walker_turn_guard && b.mm!=500
    }

    fn walking_spread(root:&crate::damage::Frame)->Fx {
        if root.scale==Fx::from_ratio(i32::from(voxel::unit::WORLD_MM),500) {
            Fx::from_ratio(super::walker::tuning().spread_pct, 100)
        } else {
            Fx::from_ratio(super::commander::tuning().spread_pct, 100)
        }
    }

    fn walking_lift(&self,gait:&crate::gait::Gait,cycles:Fx)->Fx {
        cycles.mul(Fx::from_int(TICKS)).mul(gait.stride).mul(Fx::from_int(4))
            .div(Fx::from_int(self.speed.max(1))).min(Fx::ONE)
    }

    fn walking_lift_for(&self, root: &crate::damage::Frame, gait: &crate::gait::Gait, cycles: Fx) -> Fx {
        let base = self.walking_lift(gait, cycles);
        let ml = self.active_walking_ml();
        if !ml.is_classical() && cycles > Fx::ZERO && self.carried() && self.has_damaged_legs() {
            let summary = crate::walking_ml::summarize_body(
                ml,
                &self.rigs,
                &self.feet,
                &self.legs_lost,
                &self.legs_buckled,
                root,
                self.phase,
                &gait.offset,
            );
            let plan = crate::walking_ml::eval_limp_hull(
                ml,
                &summary,
                self.drive.head,
                self.hull.up,
                self.hull.w,
                Fx::from_int(98),
            );
            base.mul(plan.lift_mult).min(Fx::ONE)
        } else {
            base
        }
    }

    /// Motor prediction and committed articulation use the same turning
    /// cadence, including the large biped's geometry-derived turn steps.
    fn walking_advance(&self,c:drive::StepCycle,b:&UnitBody,path:Fx,yaw:i32)->i32 {
        let mut advanced=c.advance(path,yaw);
        if self.walker_turn_guard {
            let step = if b.mm == 500 {
                self.walker_turn_step_override
                    .unwrap_or_else(|| super::walker::tuning().turn_step_degrees)
                    .max(1)
            } else {
                super::commander::tuning().turn_step_degrees.max(1)
            };
            let turning = (i64::from(yaw.abs()) * 360 / i64::from(step)) as i32;
            advanced = advanced.max(turning);
        } else if self.rigs.len() == 4 && yaw != 0 {
            advanced = advanced.max(c.advance(Fx::ZERO, yaw).saturating_mul(2));
        }
        advanced
    }

    /// Check the support window before publishing a translated/turned hull.
    /// Feet may finish or start their coordinated step at this pose, but a
    /// surviving stance must fit the leg reach and its motor height window.
    fn walking_motion_fits(&self,b:&UnitBody,at:[Fx;3],head:i32,body_yaw:i32,linear:V3,angular:i32,advanced:i32,
        window:SupportForecast,floor:&dyn Fn(Fx,Fx)->Fx,surface:&dyn nav::vehicle::support::Surface,support_floor:&dyn Fn([Fx;2],i32)->[Fx;4],
        alt_memo:Option<&crate::gait::AlternativeMemo>)->Result<(),TransitionReason> {
        let velocity=V3::new(at[0].sub(self.pos[0]),Fx::ZERO,at[2].sub(self.pos[2])).scale(Fx::from_int(TICKS));
        let mut hull=self.walking_ride_preview(self.hull,[at[0],at[2]],head,velocity,window.previous_velocity,window,support_floor,true);
        let mut root=crate::damage::Frame::new(b,V3::new(at[0],hull.y.sub(crate::ride::ride_of(&self.chassis).clearance),at[2]),head,hull.up);
        let Some(g)=self.chassis.gait.as_ref() else {return Ok(());};
        let gait=crate::gait::Gait::of(g);
        let stance=crate::gait::Stance {grounded:true,root:&root,head,
            phase:angle::norm(self.phase.wrapping_add(advanced)),lift_scale:self.walking_lift(&gait,Fx::from_ratio(advanced,angle::FULL)),
            linear,angular,cycles:Fx::from_ratio(advanced,angle::FULL),gait:&gait,floor};
        let mut feet=FeetScratch::from_slice(&self.feet);
        Self::advance_walking_feet_heel_guard(&self.rigs,&mut feet,&self.legs_lost,&self.legs_buckled,
            &stance,self.leg_side_guard,self.terrain_capability().min_support_pct,true,true,
            Self::walking_spread(&root),self.fold_milli,self.guided_biped(b),None,surface,self.terrain_capability(),alt_memo,self.pilot.is_none());
        if !self.constrain_walking_pose_rubble(b,head,self.hull,&feet,&mut hull,&mut root,window.has_rubble) {return Err(TransitionReason::LandingRejected);}
        for f in feet.iter_mut() {f.rebase(&root,head);}
        let stance=crate::gait::Stance {grounded:true,root:&root,head,
            phase:angle::norm(self.phase.wrapping_add(advanced)),lift_scale:self.walking_lift(&gait,Fx::from_ratio(advanced,angle::FULL)),
            linear,angular,cycles:Fx::from_ratio(advanced,angle::FULL),gait:&gait,floor};
        let lane_tolerance = if self.rigs.len() == 4 {
            let scale = if self.pilot.is_none()
                && (self.drive.vel.abs() < Fx::from_int(30)
                    || self.hull.up.y < Fx::from_ratio(999, 1000))
            {
                3
            } else {
                2
            };
            Fx::from_ratio(scale * i32::from(b.mm), 2 * i32::from(voxel::unit::WORLD_MM))
        } else {
            Fx::from_ratio(1, 1000)
        };
        let no_yaw_root = (!self.rigs.is_empty() && body_yaw != 0)
            .then(|| crate::damage::Frame::new(b, root.base, self.drive.head, hull.up));
        let mut supports=0;
        for (rig,foot) in self.rigs.iter().zip(&feet) {
            let Some(c)=foot.contact else {continue;};
            // An airborne ankle still has a yaw joint. The body must not
            // outrun its actual swing pose; fixed stance contacts never turn.
            if self.guided_biped(b)
                && (self.pilot.is_some_and(|p|p!=[0,0]) || self.destination.is_some())
                && angle::diff(c.head,head).abs()>crate::gait::Foot::heading_limit() {
                return Err(TransitionReason::Lane);
            }
            if !foot.planted() && !foot.departing() {continue;}
            let d=c.pos.sub(root.base);
            let local=V3::new(d.dot(root.x),d.dot(root.y),d.dot(root.z));
            // Height fitting has already spent its bounded travel. Validate
            // the executed joint target; do not grant that travel a second time.
            if !rig.contact_reachable(local) {return Err(TransitionReason::Reach);}
            if foot.planted()
                && self.pilot.is_some_and(|[th, turn]| turn != 0 || th < 0 || self.drive.vel < Fx::ZERO)
                && self.rigs.len() == 4
                && b.mm <= voxel::unit::WORLD_MM
            {
                let x_clamped = local.x.max(rig.lane.min[0]).min(rig.lane.max[0]);
                if x_clamped.sub(local.x).abs() > Fx::ONE {
                    return Err(TransitionReason::Lane);
                }
            }
            if foot.planted() && body_yaw!=0 {
                let base_tol_sq = lane_tolerance.mul(lane_tolerance);
                let inner_ok = if b.mm > voxel::unit::WORLD_MM {
                    true
                } else if self.pilot.is_none() && (self.speed <= 40 || self.rigs.len() == 4) {
                    true
                } else if self.rigs.len() >= 4 {
                    false
                } else if rig.ankle.z < Fx::ZERO {
                    local.z <= rig.lane.max[1]
                } else {
                    local.z >= rig.lane.min[1]
                };
                let lane_clamped = rig.lane_target(local);
                let allowed_sq = if let Some(ref nr) = no_yaw_root.as_ref().filter(|_| inner_ok) {
                    let dn = c.pos.sub(nr.base);
                    let ln = V3::new(dn.dot(nr.x), dn.dot(nr.y), dn.dot(nr.z));
                    base_tol_sq.max(rig.lane_target(ln).sub(ln).len_sq())
                } else {
                    base_tol_sq
                };
                if lane_clamped.sub(local).len_sq() > allowed_sq {
                    return Err(TransitionReason::Lane);
                }
            }
            supports+=usize::from(foot.ready());
        }
        let mut minimum=if self.leg_side_guard && self.rigs.len()==2 {1}
            else {self.rigs.len()*self.terrain_capability().min_support_pct as usize/100};
        if supports==3 && self.rigs.len()>4 && minimum==(self.rigs.len()/2).max(3) && Self::support_triangle(&feet, &self.legs_lost, &self.legs_buckled, &root, None) {minimum=3;}
        if supports<minimum {return Err(TransitionReason::WindowUnready);}
        if window.turning {
            // Strider lanes are placement/lift-order targets. Its existing
            // touchdown solver admits physically reachable contacts outside
            // them after tilt/yaw; they must not be refitted as stance anchors.
            // The coordinator orders lifts by lane/reach deadline. A four-leg
            // cohort needs the returning diagonal, not the first lone ankle.
            let times=self.rigs.iter().zip(&feet).filter_map(|(r, f)|f.next_landing(r,&gait,stance.cycles));
            let landing=if self.rigs.len()==4 {times.max()}else{times.min()}.unwrap_or(Fx::ONE);
            if let Err(err) = self.braking_support_window(b,&root,&feet,minimum,landing,window,&stance,hull,surface,support_floor,alt_memo,true) {
                let has_incoming = feet
                    .iter()
                    .enumerate()
                    .any(|(i, f)| !self.legs_lost[i] && !self.legs_buckled[i] && !f.ready());
                if window.allow_continuation && has_incoming {
                    self.braking_support_window(b,&root,&feet,minimum,landing,window,&stance,hull,surface,support_floor,alt_memo,false).map_err(|_| err)?;
                } else {
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn blend_lookahead_floors(&self, floors: [Fx; 4], ahead_raw: Option<[Fx; 4]>) -> [Fx; 4] {
        let Some(af) = ahead_raw else {
            return floors;
        };
        let ahead = [af[3], af[1], af[2], af[0]];
        let cap = Fx::from_int(self.step.max(1));
        let max_grade = cap.mul(Fx::from_int(2));
        std::array::from_fn(|k| {
            if self.rigs.len() == 4 && ahead[k].sub(floors[k]).abs() > max_grade {
                return floors[k];
            }
            let clamped = ahead[k].clamp(floors[k].sub(cap), floors[k].add(cap));
            floors[k]
                .mul(Fx::from_ratio(3, 4))
                .add(clamped.mul(Fx::from_ratio(1, 4)))
        })
    }

    fn apply_slope_crouch(&self, ride: &mut phys::Ride, floors: &[Fx; 4]) {
        if self.rigs.is_empty() || !self.carried() {
            return;
        }
        let (min_f, max_f) = floors
            .iter()
            .fold((floors[0], floors[0]), |(lo, hi), &h| (lo.min(h), hi.max(h)));
        let spread = max_f.sub(min_f);
        let detail = Fx::from_int(self.terrain_detail.max(1));
        let max_grade = Fx::from_int(self.step.max(1).saturating_mul(2));
        if spread > detail && (self.rigs.len() != 4 || spread <= max_grade) {
            let max_crouch = if self.rigs.len() == 2 && ride.clearance > Fx::from_int(35) {
                Fx::from_int(1)
            } else {
                ride.clearance.mul(Fx::from_ratio(1, 10))
            };
            let crouch = spread
                .sub(detail)
                .mul(Fx::from_ratio(1, 4))
                .min(max_crouch);
            ride.clearance = ride.clearance.sub(crouch);
            if !self.has_damaged_legs() {
                ride.settle_tilt = ride.settle_tilt.min(Fx::from_ratio(18, 100));
                ride.settle_catch = ride.settle_catch.min(Fx::from_ratio(30, 100));
            }
        }
    }

    fn walking_ride_preview(&self,mut hull:phys::Chassis,at:[Fx;2],head:i32,
        velocity:V3,previous:V3,window:SupportForecast,
        support_floor:&dyn Fn([Fx;2],i32)->[Fx;4],
        lookahead:bool)->phys::Chassis {
        let f=support_floor(at,head);let base_floors=[f[3],f[1],f[2],f[0]];
        let lookahead_ok = lookahead
            && !self.rigs.is_empty()
            && self.carried()
            && (velocity.x.abs() > Fx::from_ratio(1, 4)
                || velocity.z.abs() > Fx::from_ratio(1, 4));
        let ahead_raw = lookahead_ok.then(|| {
            let dt_la = Fx::from_ratio(3, 20);
            support_floor(
                [at[0].add(velocity.x.mul(dt_la)), at[1].add(velocity.z.mul(dt_la))],
                head,
            )
        });
        let floors = self.blend_lookahead_floors(base_floors, ahead_raw);
        let mut ride = window.ride;
        self.apply_slope_crouch(&mut ride, &base_floors);
        let nominal=crate::ride::supports_of(&self.chassis);
        let legs=self.leg_supports(&nominal,&floors);
        let (supports,ground)=legs.as_ref().map_or((nominal.as_slice(),floors.as_slice()),SupportSet::slices);
        let acceleration=velocity.sub(previous).scale(Fx::from_int(TICKS));
        let peak=acceleration.x.abs().max(acceleration.z.abs()).max(ride.gravity);
        let share=Fx::from_ratio(i32::from(self.chassis.gait.map_or(0,|g|g.body_sway_pct)),100);
        let sway=if window.balance && peak>Fx::ZERO {acceleration.scale(share.mul(ride.gravity.div(peak)))}else{V3::ZERO};
        phys::step(&mut hull,supports,ground,crate::ride::heading_of(head),sway,&ride,Fx::from_ratio(1,TICKS));
        hull
    }

    /// Existence of a bounded continuation, not a constant-speed demand.
    /// All hypothetical ticks use the installed transmission and immutable
    /// current contacts. No neighbour pose or actual foot state is changed.
    fn braking_support_window(&self,b:&UnitBody,root:&crate::damage::Frame,feet:&[crate::gait::Foot],
        minimum:usize,landing:Fx,window:SupportForecast,stance:&crate::gait::Stance<'_>,mut hull:phys::Chassis,surface:&dyn nav::vehicle::support::Surface,support_floor:&dyn Fn([Fx;2],i32)->[Fx;4],alt_memo:Option<&crate::gait::AlternativeMemo>,brake_linear:bool)->Result<(),TransitionReason> {
        let span=landing.to_int_trunc()+i32::from(landing.raw()&0xffff_ffff!=0);
        let brake=window.limits.brake.mul(window.factor);
        if window.drive.vel.abs()>brake.mul(Fx::from_int(80)) {return Err(TransitionReason::SpeedBound);}
        let linear_stop=if window.drive.vel==Fx::ZERO {0} else if brake>Fx::ZERO {
            let t=window.drive.vel.abs().div(brake);t.to_int_trunc()+i32::from(t.raw()&0xffff_ffff!=0)
        } else {return Err(TransitionReason::NoBrake);};
        let alpha=window.limits.turn_acc.mul(window.factor).to_int_trunc().max(1);
        let yaw_stop=(window.drive.yaw_rate.abs() + alpha - 1) / alpha;
        let ticks=span.max(linear_stop).max(yaw_stop).max(1);
        if ticks>80 || self.rigs.len()>256 {return Err(TransitionReason::TickBound);}
        let mut incoming_buf=[0usize;256];let mut incoming_len=0;
        for (i,f) in feet.iter().enumerate() {if !f.ready() {incoming_buf[incoming_len]=i;incoming_len+=1;}}
        let incoming=&incoming_buf[..incoming_len];
        let mut preview=FeetScratch::from_slice(feet);
        let mut position=root.base;let mut drive=window.drive;let mut phase=stance.phase;
        let direction=window.direction.unwrap_or([angle::cos(drive.head),angle::sin(drive.head)]);
        let mut previous_velocity=V3::new(direction[0].mul(drive.vel),Fx::ZERO,direction[1].mul(drive.vel));
        let cycle=drive::StepCycle::of(&self.chassis);
        let p=self.terrain_capability();
        let horizon = if brake_linear {
            let (pad, cap) = if self.pilot.is_some() { (6, 80) } else { (3, 40) };
            (ticks as usize).saturating_add(pad).min(cap)
        } else {
            (span.max(1) as usize).saturating_add(4).min(24)
        };
        for _ in 0..horizon {
            let factor = self.drive_scale.mul(self.traction_load(hull.load));
            let (next, mut movement) = drive::advance(
                drive,
                if brake_linear {
                    drive::NO_WAY
                } else {
                    drive.head
                },
                if brake_linear { Fx::ZERO } else { drive.vel },
                &window.limits,
                factor,
                Fx::from_ratio(1, TICKS),
            );
            if let Some(direction)=window.direction {
                let travel=next.vel.div(Fx::from_int(TICKS));
                movement.dx=direction[0].mul(travel);movement.dz=direction[1].mul(travel);
            }
            let linear=V3::new(movement.dx,Fx::ZERO,movement.dz);
            let angular=angle::diff(next.head,drive.head);
            let advanced=cycle.map_or(0,|c|
                self.walking_advance(c,b,linear.len_sq().sqrt(),angular)).max(window.intent.map_or(0,|(_,_,c)|c));
            phase=angle::norm(phase.wrapping_add(advanced));
            position=position.add(linear);drive=next;
            let velocity=linear.scale(Fx::from_int(TICKS));
            let previous_hull=hull;
            hull=self.walking_ride_preview(hull,[position.x,position.z],drive.head,velocity,previous_velocity,window,support_floor,b.mm <= voxel::unit::WORLD_MM && (self.pilot.is_some() || self.rigs.len() != 4 || !window.has_rubble));
            previous_velocity=velocity;position.y=hull.y.sub(crate::ride::ride_of(&self.chassis).clearance);
            let mut pose=crate::damage::Frame::new(b,position,drive.head,hull.up);
            let cycles=Fx::from_ratio(advanced,angle::FULL);
            let (foot_linear,foot_yaw)=window.intent.map_or((linear,angular),|(l,a,_)|(l,a));
            let future=crate::gait::Stance {root:&pose,head:drive.head,phase,linear:foot_linear,angular:foot_yaw,cycles,
                lift_scale:self.walking_lift(stance.gait,cycles),..*stance};
            Self::advance_walking_feet_braking(&self.rigs,&mut preview,&self.legs_lost,&self.legs_buckled,
                &future,self.leg_side_guard,p.min_support_pct,true,true,Self::walking_spread(&pose),self.fold_milli,self.guided_biped(b),None,surface,self.terrain_capability(),alt_memo);
            if !self.constrain_walking_pose_rubble(b,drive.head,previous_hull,&preview,&mut hull,&mut pose,window.has_rubble) {
                for (rig,foot) in self.rigs.iter().zip(&preview) {
                    if !foot.planted() && !foot.departing() {continue;}
                    let Some(c)=foot.contact else {continue;};
                    let d=c.pos.sub(pose.base);
                    let local=V3::new(d.dot(pose.x),d.dot(pose.y),d.dot(pose.z));
                    if !rig.contact_reachable(local) {
                        let hip=pose.base.add(pose.x.scale(rig.hip.x)).add(pose.y.scale(rig.hip.y)).add(pose.z.scale(rig.hip.z));
                        let dx=c.pos.x.sub(hip.x);let dz=c.pos.z.sub(hip.z);
                        let far=rig.l1.add(rig.l2).mul(Fx::from_ratio(999,1000));
                        let span=dx.mul(dx).add(dz.mul(dz))>far.mul(far);
                        return Err(match (foot.departing(),span) {(true,true)=>TransitionReason::DepartingSpan,(true,false)=>TransitionReason::DepartingHeight,
                            (false,true)=>TransitionReason::StanceSpan,(false,false)=>TransitionReason::StanceHeight});
                    }
                }
                return Err(TransitionReason::VerticalStep);
            }
            position.y=pose.base.y;
            for f in preview.iter_mut() {f.rebase(&pose,drive.head);}
            let check_yaw_lane = window.drive.yaw_rate != 0 || window.intent.is_some_and(|(_, yaw, _)| yaw != 0);
            let no_yaw_pose = (!self.rigs.is_empty() && check_yaw_lane)
                .then(|| crate::damage::Frame::new(b, pose.base, self.drive.head, hull.up));
            let imminent_handoff = incoming.iter().any(|&idx| {
                !preview[idx].planted()
                    && preview[idx]
                        .next_landing(&self.rigs[idx], stance.gait, cycles.max(Fx::from_ratio(1, 80)))
                        .is_some_and(|rem| rem <= Fx::from_int(2))
            });
            let mut count=0;let mut groups=[0usize;4];let mut pair=[None;2];
            for (idx,(rig,foot)) in self.rigs.iter().zip(&preview).enumerate() {
                let Some(c)=foot.contact else {continue;};
                if self.guided_biped(b)
                    && self.pilot.is_some_and(|p| p != [0, 0])
                    && feet[idx].planted()
                    && foot.planted()
                    && feet[idx].contact == Some(c)
                    && angle::diff(c.head, drive.head).abs() > crate::gait::Foot::heading_limit()
                {
                    return Err(TransitionReason::ReachLane);
                }
                if !foot.planted() && !foot.departing() {continue;}
                let d=c.pos.sub(pose.base);
                let local=V3::new(d.dot(pose.x),d.dot(pose.y),d.dot(pose.z));
                let reachable=rig.contact_reachable(local);
                let base_eps = if self.rigs.len() == 4 {
                    let scale = if self.pilot.is_none()
                        && (self.drive.vel.abs() < Fx::from_int(30)
                            || self.hull.up.y < Fx::from_ratio(999, 1000))
                    {
                        3
                    } else {
                        2
                    };
                    Fx::from_ratio(
                        scale * i32::from(b.mm),
                        2 * i32::from(voxel::unit::WORLD_MM),
                    )
                } else {
                    Fx::from_ratio(1, 1000)
                };
                let eps = if imminent_handoff && self.rigs.len() < 4 {
                    base_eps.max(Fx::from_ratio(
                        2 * i32::from(b.mm),
                        i32::from(voxel::unit::WORLD_MM),
                    ))
                } else {
                    base_eps
                };
                let inner_ok = if b.mm > voxel::unit::WORLD_MM {
                    true
                } else if self.pilot.is_none() && (self.speed <= 40 || self.rigs.len() == 4) {
                    true
                } else if self.rigs.len() >= 4 {
                    false
                } else if rig.ankle.z < Fx::ZERO {
                    local.z <= rig.lane.max[1]
                } else {
                    local.z >= rig.lane.min[1]
                };
                let lane_clamped = rig.lane_target(local);
                let allowed_sq = if let Some(ref np) = no_yaw_pose.as_ref().filter(|_| inner_ok) {
                    let dn = c.pos.sub(np.base);
                    let ln = V3::new(dn.dot(np.x), dn.dot(np.y), dn.dot(np.z));
                    eps.mul(eps).max(rig.lane_target(ln).sub(ln).len_sq())
                } else {
                    eps.mul(eps)
                };
                if !reachable || foot.planted() && check_yaw_lane && lane_clamped.sub(local).len_sq()>allowed_sq {return Err(TransitionReason::ReachLane);}
                if foot.planted()
                    && self.pilot.is_some_and(|[th, turn]| turn != 0 || th < 0 || self.drive.vel < Fx::ZERO)
                    && self.rigs.len() == 4
                    && b.mm <= voxel::unit::WORLD_MM
                {
                    let x_clamped = local.x.max(rig.lane.min[0]).min(rig.lane.max[0]);
                    if x_clamped.sub(local.x).abs() > Fx::ONE {
                        return Err(TransitionReason::ReachLane);
                    }
                }
                if foot.ready() {
                    if count<2 {pair[count]=Some(rig);}
                    count+=1;groups[rig.support.min(3)]+=1;
                }
            }
            let tripod_ok = self.rigs.len() > 4
                && (count == 3 && minimum == (self.rigs.len() / 2).max(3) || groups.iter().any(|&n| n == 0))
                && Self::support_triangle(&preview, &self.legs_lost, &self.legs_buckled, &pose, None);
            let step_min = if count == 3 && self.rigs.len() > 4 && minimum == (self.rigs.len() / 2).max(3) && tripod_ok {
                3
            } else {
                minimum
            };
            if count < step_min
                || self.rigs.len() > 4 && groups.iter().any(|&n| n == 0) && !tripod_ok
            {
                return Err(TransitionReason::WindowUnready);
            }
            if self.rigs.len()==4 && count==2 {
                let (a,b)=(pair[0].unwrap(),pair[1].unwrap());
                if a.hip.x.mul(b.hip.x)>=Fx::ZERO || a.hip.z.mul(b.hip.z)>=Fx::ZERO {return Err(TransitionReason::Diagonal);}
            }
            let ready=if self.rigs.len()==4 {
                !incoming.is_empty() && incoming.iter().all(|&i|preview[i].ready())
            } else {incoming.iter().any(|&i|preview[i].ready())};
            if !brake_linear && (ready || incoming.is_empty() && drive.yaw_rate==0) {
                let continuation=crate::gait::Stance {root:&pose,head:drive.head,phase,linear:foot_linear,angular:foot_yaw,cycles,
                    lift_scale:self.walking_lift(stance.gait,cycles),..*stance};
                return self.braking_support_window(
                    b,
                    &pose,
                    &preview,
                    minimum,
                    Fx::ONE,
                    SupportForecast {
                        drive,
                        factor: self.drive_scale.mul(self.traction_load(hull.load)),
                        ..window
                    },
                    &continuation,
                    hull,
                    surface,
                    support_floor,
                    alt_memo,
                    true,
                );
            }
            // With no incoming cohort, yaw at rest closes the rolling window.
            // The second continuation instead proves a complete bounded stop.
            if brake_linear && drive.yaw_rate==0 && drive.vel==Fx::ZERO {return Ok(());}
            if drive.yaw_rate==0 && drive.vel==Fx::ZERO && advanced==0
                && hull.y==previous_hull.y && hull.vy==previous_hull.vy
                && hull.up==previous_hull.up && hull.w==previous_hull.w
                && hull.load==previous_hull.load && preview.iter().all(crate::gait::Foot::planted) {
                break;
            }
        }

        Err(TransitionReason::NoHandoff)
    }

    /// A support reaction constrains the physical chassis before publication.
    /// Fixed world contacts never move: spend suspension travel and, only when
    /// necessary, dissipate this tick's tilt increment. Admission, lookahead
    /// and execution use this identical bounded constraint.
    #[cfg(test)]
    fn constrain_walking_pose(&self,b:&UnitBody,head:i32,previous:phys::Chassis,
        feet:&[crate::gait::Foot],hull:&mut phys::Chassis,root:&mut crate::damage::Frame)->bool {
        self.constrain_walking_pose_rubble(b,head,previous,feet,hull,root,false)
    }

    #[allow(clippy::too_many_arguments)]
    fn constrain_walking_pose_rubble(&self,b:&UnitBody,head:i32,previous:phys::Chassis,
        feet:&[crate::gait::Foot],hull:&mut phys::Chassis,root:&mut crate::damage::Frame,has_rubble:bool)->bool {
        let protected=|i:usize| !self.legs_lost[i] && !self.legs_buckled[i]
            && (feet[i].planted() || feet[i].departing());
        let ride=crate::ride::ride_of(&self.chassis);
        let bound=if self.rigs.len()==4 { Fx::from_ratio(i32::from(b.mm),2*i32::from(voxel::unit::WORLD_MM)) }
            else {ride.travel.mul(Fx::from_ratio(self.terrain_capability().stance_drop_pct,100))};
        let reachable=|pose:&crate::damage::Frame| self.rigs.iter().enumerate().all(|(i,rig)| {
            if !protected(i) {return true;}
            feet[i].contact.is_none_or(|c| {
                let d=c.pos.sub(pose.base);
                rig.contact_reachable(V3::new(d.dot(pose.x),d.dot(pose.y),d.dot(pose.z)))
            })
        });
        let previous_y=previous.y.sub(ride.clearance);
        let expected_y = previous_y.add(previous.vy.div(Fx::from_int(TICKS)));
        if !self.rigs.is_empty()
            && self.carried()
            && previous.grounded()
            && !self.has_damaged_legs()
        {
            let up_delta = hull.up.sub(previous.up);
            let up_delta_sq = up_delta.len_sq();
            let max_up_step = if b.mm > voxel::unit::WORLD_MM {
                Fx::from_ratio(9, 100)
            } else {
                Fx::from_ratio(7, 100)
            };
            if up_delta_sq > max_up_step.mul(max_up_step) {
                let scale = max_up_step.div(up_delta_sq.sqrt()).min(Fx::ONE);
                let trial_up = previous.up.add(up_delta.scale(scale));
                let n = trial_up.len_sq();
                if n > Fx::ZERO {
                    let capped_up = trial_up.scale(Fx::ONE.div(n.sqrt()));
                    let capped_root = crate::damage::Frame::new(b, root.base, head, capped_up);
                    if reachable(&capped_root) {
                        hull.up = capped_up;
                        hull.w = hull.w.scale(scale);
                        *root = capped_root;
                        return true;
                    }
                }
            }
        }
        if reachable(root) {return true;}
        let raw=*root;let mut best:Option<(Fx,usize,crate::damage::Frame,V3,Fx)>=None;
        // Preserve ordinary spring fitting first. If that interval has no safe
        // pose, a grounded four-legged chassis may retain its previous height.
        // Reaction stays inside installed travel and the published step budget;
        // this does not move contacts or grant an instantaneous full-travel snap.
        let reaction = if self.rigs.len() < 4 {
            if b.mm > voxel::unit::WORLD_MM {
                Fx::from_int(self.step).mul(Fx::from_ratio(5, 9))
            } else {
                Fx::from_int(self.step).mul(Fx::from_ratio(3, 4))
            }
        } else {
            ride.travel
                .mul(Fx::from_ratio(self.terrain_capability().stance_drop_pct, 100))
                .max(Fx::from_int(self.step).mul(Fx::from_ratio(1, 2)))
        };
        let max_drop = ride
            .travel
            .mul(Fx::from_ratio(self.terrain_capability().stance_drop_pct, 100));
        let stationary_step = raw.base.x.sub(self.pos[0]).abs() <= Fx::from_ratio(1, 1000)
            && raw.base.z.sub(self.pos[2]).abs() <= Fx::from_ratio(1, 1000);
        let floor_low_guard = (self.carried() && !self.rigs.is_empty())
            .then(|| {
                let mut min_foot_floor: Option<Fx> = None;
                let mut max_foot_floor: Option<Fx> = None;
                for (i, rig) in self.rigs.iter().enumerate() {
                    if !protected(i) {
                        continue;
                    }
                    let Some(c) = feet[i].contact else {
                        continue;
                    };
                    let bottom = rig.sole.min_y();
                    let ff = c.pos.y.add(bottom);
                    min_foot_floor = Some(min_foot_floor.map_or(ff, |m| m.min(ff)));
                    max_foot_floor = Some(max_foot_floor.map_or(ff, |m| m.max(ff)));
                }
                min_foot_floor.zip(max_foot_floor).map(|(ff, ff_hi)| {
                    let step_cap = Fx::from_int(self.step.saturating_mul(3) / 2);
                    let relief = if self.rigs.len() == 4
                        && !self.has_damaged_legs()
                        && !has_rubble
                        && hull.up.y >= Fx::from_ratio(999, 1000)
                        && previous.up.y >= Fx::from_ratio(999, 1000)
                    {
                        ff_hi.sub(ff).max(Fx::ZERO).min(step_cap)
                    } else {
                        step_cap
                    };
                    let fg = ff
                        .sub(self.ride_drop)
                        .sub(max_drop)
                        .sub(relief);
                    if stationary_step {
                        fg.min(previous_y)
                    } else {
                        fg.min(previous_y.max(raw.base.y))
                    }
                })
            })
            .flatten();
        for retain in [false,true] {
            if retain && self.rigs.is_empty() {break;}
            let centre=if retain {previous_y}else{raw.base.y};
            let mut tried_up=[V3::ZERO;9];let mut up_count=0;
            for index in 0..=8 {
                let share=Fx::from_ratio(8-index as i32,8);
                let trial=previous.up.add(hull.up.sub(previous.up).scale(share));
                let n=trial.len_sq();if n<=Fx::ZERO {continue;}
                let up=trial.scale(Fx::ONE.div(n.sqrt()));
                // Equal normalized tilt repeats the same reach/cost. Its first
                // index already wins the tie, including angular damping.
                if tried_up[..up_count].contains(&up) {continue;}
                tried_up[up_count]=up;up_count+=1;
                let tilt_cost = if b.mm > voxel::unit::WORLD_MM {
                    ride.inertia.mul(up.sub(hull.up).len_sq())
                } else {
                    ride.inertia.mul(
                        up.sub(hull.up)
                            .len_sq()
                            .add(up.sub(previous.up).len_sq().mul(Fx::from_ratio(1, 2))),
                    )
                };
                if best.as_ref().is_some_and(|(old,_,_,_,_)| tilt_cost >= *old) {
                    continue;
                }
                let mut pose=crate::damage::Frame::new(b,raw.base,head,up);
                let (mut low, mut high)=if retain && self.pilot.is_some() && self.rigs.len() == 4 {
                    let num = if hull.up.y >= Fx::from_ratio(998, 1000)
                        && previous.up.y >= Fx::from_ratio(998, 1000)
                    {
                        49
                    } else {
                        85
                    };
                    let step_cap_y = Fx::from_ratio(
                        num * i32::from(b.mm),
                        100 * i32::from(voxel::unit::WORLD_MM),
                    );
                    let lo = centre.sub(step_cap_y).max(raw.base.y.sub(reaction));
                    let hi = centre.add(step_cap_y).min(raw.base.y.add(reaction));
                    (floor_low_guard.map_or(lo, |fg| lo.max(fg)), hi)
                } else if retain {
                    let lo = previous_y.min(raw.base.y).sub(reaction);
                    (
                        floor_low_guard.map_or(lo, |fg| lo.max(fg)),
                        previous_y.max(raw.base.y).add(reaction),
                    )
                } else {
                    let lo = centre.sub(bound);
                    (
                        floor_low_guard.map_or(lo, |fg| lo.max(fg)),
                        centre.add(bound),
                    )
                };
                for (i,rig) in self.rigs.iter().enumerate() {
                    if !protected(i) {continue;}
                    let Some(c)=feet[i].contact else {continue;};
                    let hip=pose.x.scale(rig.hip.x).add(pose.y.scale(rig.hip.y)).add(pose.z.scale(rig.hip.z));
                    let dx=pose.base.x.add(hip.x).sub(c.pos.x);
                    let dz=pose.base.z.add(hip.z).sub(c.pos.z);
                    let far=rig.l1.add(rig.l2).mul(Fx::from_ratio(999,1000));
                    let square=far.mul(far).sub(dx.mul(dx).add(dz.mul(dz)));
                    if square<Fx::ZERO {low=Fx::ONE;high=Fx::ZERO;break;}
                    let extent=square.sqrt();let centre=c.pos.y.sub(hip.y);
                    low=low.max(centre.sub(extent));high=high.min(centre.add(extent));
                }
                if low>high {continue;}
                let mid0=centre.max(low).min(high);
                let mut candidates=[mid0;5];
                let mut cand_len=3;
                candidates[1]=low;candidates[2]=high;
                if !self.rigs.is_empty() {
                    pose.base.y=mid0;
                    if !reachable(&pose) {
                        // Intersecting only outer spheres leaves inner-fold
                        // violations to snap all the way to low/high (±bound).
                        // Bracket and bisect the nearest valid heights to mid0.
                        let mut brackets = [Fx::ZERO; 18];
                        brackets[0] = low;
                        brackets[1] = high;
                        let mut n_brackets = 2usize;
                        let margin=Fx::from_ratio(2,100);
                        for (i,rig) in self.rigs.iter().enumerate() {
                            if !protected(i) {continue;}
                            let Some(c)=feet[i].contact else {continue;};
                            let hip=pose.x.scale(rig.hip.x).add(pose.y.scale(rig.hip.y)).add(pose.z.scale(rig.hip.z));
                            let dx=pose.base.x.add(hip.x).sub(c.pos.x);
                            let dz=pose.base.z.add(hip.z).sub(c.pos.z);
                            let near=rig.l1.sub(rig.l2).abs().max(Fx::from_ratio(1,1000));
                            let inner_sq=near.mul(near).sub(dx.mul(dx).add(dz.mul(dz)));
                            if inner_sq>=Fx::ZERO {
                                let ext=inner_sq.sqrt().add(margin);
                                let cy=c.pos.y.sub(hip.y);
                                if n_brackets + 2 <= brackets.len() {
                                    brackets[n_brackets] = cy.sub(ext).max(low).min(high);
                                    brackets[n_brackets + 1] = cy.add(ext).max(low).min(high);
                                    n_brackets += 2;
                                }
                            }
                        }
                        let mut best_lo:Option<Fx>=None;
                        let mut best_hi:Option<Fx>=None;
                        for &y in &brackets[..n_brackets] {
                            pose.base.y=y;
                            if !reachable(&pose) {continue;}
                            if y<=mid0 && best_lo.is_none_or(|b|y>b) {best_lo=Some(y);}
                            if y>=mid0 && best_hi.is_none_or(|b|y<b) {best_hi=Some(y);}
                        }
                        cand_len=1;
                        if let Some(mut good)=best_lo {
                            let mut bad=mid0;
                            for _ in 0..5 {
                                let mid=good.add(bad).mul(Fx::from_ratio(1,2));
                                pose.base.y=mid;
                                if reachable(&pose) {good=mid;} else {bad=mid;}
                            }
                            candidates[cand_len]=good;cand_len+=1;
                        }
                        if let Some(mut good)=best_hi {
                            let mut bad=mid0;
                            for _ in 0..5 {
                                let mid=bad.add(good).mul(Fx::from_ratio(1,2));
                                pose.base.y=mid;
                                if reachable(&pose) {good=mid;} else {bad=mid;}
                            }
                            candidates[cand_len]=good;cand_len+=1;
                        }
                        candidates[cand_len]=low;cand_len+=1;
                        candidates[cand_len]=high;cand_len+=1;
                    }
                }
                let heights=&candidates[..cand_len];
                for (height_index,&y) in heights.iter().enumerate() {
                    if heights[..height_index].contains(&y) {continue;}
                    pose.base.y=y;
                    if !reachable(&pose) {continue;}
                    let dy=y.sub(centre);
                    let vdy = y.sub(expected_y);
                    let cost = dy
                        .mul(dy)
                        .add(vdy.mul(vdy).mul(Fx::from_ratio(1, 2)))
                        .add(tilt_cost);
                    if best.as_ref().is_none_or(|(old,k,_,_,_)| (cost,index)<(*old,*k)) {
                        best=Some((cost,index,pose,up,share));
                    }
                }
            }
            if best.is_some() {break;}
        }
        let Some((_,_,pose,up,share))=best else {return false;};
        let dy=pose.base.y.sub(raw.base.y);
        hull.y=hull.y.add(dy);hull.up=up;hull.w=hull.w.scale(share);
        if dy<Fx::ZERO {hull.vy=hull.vy.min(Fx::ZERO);}
        if dy>Fx::ZERO {hull.vy=hull.vy.max(Fx::ZERO);}
        *root=pose;
        true
    }

    /// Same actual contact geometry for motor admission and lookahead.
    fn walking_height_drop(&self,root:&crate::damage::Frame,preview:&[crate::gait::Foot],locked:bool)->Fx {
        let p=self.terrain_capability();
        let mut top=root.base.y;
        for (i,(rig,lost)) in self.rigs.iter().zip(&self.legs_lost).enumerate() {
            if *lost || self.legs_buckled[i] {continue;}
            // Validate the actual post-suspension proposal before publication.
            // A departing foot no longer votes as support, but its executed
            // contact must remain reachable too; lane refits cannot prove it.
            let departing=preview[i].departing();
            let Some(c)=preview[i].contact.filter(|_|preview[i].planted() || departing) else {continue;};
            let hip=root.x.scale(rig.hip.x).add(root.y.scale(rig.hip.y)).add(root.z.scale(rig.hip.z));
            let dx=root.base.x.add(hip.x).sub(c.pos.x);
            let dz=root.base.z.add(hip.z).sub(c.pos.z);
            let dy=root.base.y.add(hip.y).sub(c.pos.y);
            let reserve=if departing || self.rigs.len()==4 && locked {
                Fx::from_ratio(999,1000)
            } else {Fx::from_ratio(p.stance_reach_pct,100)};
            let reach=rig.l1.add(rig.l2).mul(reserve);
            let remaining=reach.mul(reach).sub(dx.mul(dx).add(dz.mul(dz)));
            if remaining>Fx::ZERO && dy>Fx::ZERO && dy.mul(dy)>remaining {
                top=top.min(c.pos.y.add(remaining.sqrt()).sub(hip.y));
            }
        }
        let limit=crate::ride::ride_of(&self.chassis).travel.mul(Fx::from_ratio(p.stance_drop_pct,100));
        root.base.y.sub(top).max(Fx::ZERO).min(limit)
    }

    /// Dirty-page filtering keeps parked walkers free of repeated sole reads.
    /// This runs in the motor phase, before support fitting and deferred feet.
    fn refresh_footing(&mut self, w: &World, rubble: &nav::vehicle::Rubble,
        b: &UnitBody, changed: Option<&nav::vehicle::Changed>) {
        self.refresh_footing_with_probe(w, rubble, b, changed, None);
    }

    fn refresh_footing_with_probe<'a>(&mut self, w: &'a World, rubble: &'a nav::vehicle::Rubble,
        b: &UnitBody, changed: Option<&nav::vehicle::Changed>,
        probe: Option<&mut nav::vehicle::Probe<'a>>) {
        // A severed/buckled limb cannot retain a cached Ready vote, even on a
        // quiet page or immediately after restoring the damaged hull.
        for (i,foot) in self.feet.iter_mut().enumerate() {
            if self.legs_lost[i] || self.legs_buckled[i] {
                foot.support.readiness=crate::gait::Readiness::Rejected;
                foot.support.reason=crate::gait::SupportReason::Unsupported;
            }
        }
        if self.rigs.is_empty() || self.support_fresh && changed.is_some_and(|c| c.is_empty()) && rubble.support_changes().is_empty()
            && !self.feet.iter().any(|f|f.planted() && f.support.readiness==crate::gait::Readiness::Pending) { return; }
        let root = self.frame(b);
        // Sole assessment precedes the motor's normal for_local() query.
        // Apply the same edit/rubble invalidation here; a prepared motor can
        // lend its warm Probe directly so pages stay warm across the whole step.
        let mut owned_probe = match probe {
            Some(_) => None,
            None => {
                let columns = std::mem::take(&mut self.terrain_columns);
                let p = match changed {
                    Some(changed) => nav::vehicle::Probe::for_local(w, &self.yielding, columns, changed),
                    None => nav::vehicle::Probe::for_search(w, &self.yielding, Default::default()),
                };
                Some(
                    p.with_rubble(rubble)
                        .without_structure_opt(self.excluded_wreck_structure).with_underpass_ref_opt(self.underpass_ref),
                )
            }
        };
        let probe_ref: &mut nav::vehicle::Probe<'a> = match probe {
            Some(p) => p,
            None => owned_probe.as_mut().unwrap(),
        };
        let ground = std::cell::RefCell::new(probe_ref);
        let ceiling = self.foot_ceiling(&root);
        let floor = |x: Fx, z: Fx| ground.borrow_mut().foot_floor_below(x, z, ceiling);
        let profile=self.terrain_capability();
        for (i, (rig, foot)) in self.rigs.iter().zip(&mut self.feet).enumerate() {
            if self.legs_lost[i] || self.legs_buckled[i] { continue; }
            let Some(c) = (if foot.planted(){foot.contact}else{foot.placement()}) else { continue; };
            // A rotation-independent L1 bound: no trigonometry, square root,
            // or transformed voxel walk for the many unaffected parked soles.
            let radius = rig.sole.l1_radius();
            let at = [c.pos.x.to_int_trunc(), c.pos.z.to_int_trunc()];
            let lo = at.map(|v| v.saturating_sub(radius));
            let hi = at.map(|v| v.saturating_add(radius));
            let dirty=changed.is_none_or(|c| c.touches(lo,hi)) || rubble.support_changes().touches(lo,hi);
            if foot.planted() && (!self.support_fresh || foot.support.readiness==crate::gait::Readiness::Pending) || dirty {
                if !foot.planted() {foot.invalidate_placement();continue;}
                if let Some(t)=self.anchor_trace.as_deref_mut(){t.leg=i;}
                foot.assess_support(rig,&root,self.drive.head,&ground,&floor,profile,
                    self.chassis.gait.as_ref().map(crate::gait::Gait::of).map_or(Fx::ZERO,|g|g.lift),true,self.anchor_trace.as_deref_mut());
            }
        }
        drop(ground);
        if let Some(mut owned) = owned_probe {
            self.terrain_columns = owned.take_columns();
        }
        self.support_fresh=true;
    }

    #[cfg(test)]
    pub(crate) fn invalidate_support_fresh_for_test(&mut self) {
        self.support_fresh = false;
        self.ground_memo = None;
        self.segment_proofs.clear();
        self.terrain_columns = nav::vehicle::Columns::default();
    }

    /// The motor commits hull height before any later hull sees it. Preview
    /// existing supports and imminent landings; the feet phase may refine
    /// contacts afterwards, but cannot move the accepted blocker pose.
    fn fit_stance_height(&mut self,w:&World,rubble:&nav::vehicle::Rubble,b:&UnitBody,previous_hull:phys::Chassis,root:&crate::damage::Frame,cycles:Fx,linear:V3,angular:i32) {
        self.prepared_feet=None;
        self.sync_emergency_swing();
        if !self.hull.grounded() || !self.carried() {return;}
        let Some(gait)=self.chassis.gait.as_ref().map(crate::gait::Gait::of) else {return;};
        let ground=std::cell::RefCell::new(nav::vehicle::Probe::for_search(
            w,&self.yielding,std::mem::take(&mut self.terrain_columns)).with_rubble(rubble).without_structure_opt(self.excluded_wreck_structure).with_underpass_ref_opt(self.underpass_ref));
        let p=self.terrain_capability();
        let ceiling=self.foot_ceiling(root);
        let lift_scale = self.walking_lift_for(root, &gait, cycles);
        let head = self.drive.head;
        let phase = self.phase;
        let lock=self.has_support_window();
        let carried = self.carried();
        let guided = self.guided_biped(b);
        let mut preview = FeetScratch::from_slice(&self.feet);
        let mut events=self.anchor_trace.as_ref().map(|_|crate::gait::AnchorTrace::default());
        let mut fitted=*root;
        with_motor_scratch(|scratch| {
            let floor=|x:Fx,z:Fx|scratch.floor_at(x,z,||ground.borrow_mut().foot_floor_cell(x,z,ceiling));
            let surface_memo = ScratchSurface { scratch, probe: &ground };
            let alt_memo = self.make_alt_memo();
            let stance=crate::gait::Stance {grounded:true,root,head,phase,
                lift_scale,linear,angular,cycles,gait:&gait,floor:&floor};
            Self::advance_walking_feet_heel_guard(&self.rigs,&mut preview,&self.legs_lost,&self.legs_buckled,
                &stance,self.leg_side_guard,p.min_support_pct,carried,lock,
                Self::walking_spread(root),self.fold_milli,guided,events.as_mut(),&surface_memo,p,Some(&alt_memo),self.pilot.is_none());
            if lock {
                let px_i = root.base.x.to_int_trunc();
                let pz_i = root.base.z.to_int_trunc();
                let has_rubble = rubble.touches([px_i - 64, pz_i - 64], [px_i + 64, pz_i + 64]) || rubble.structures().touches([px_i - 64, pz_i - 64], [px_i + 64, pz_i + 64]);
                let mut hull=self.hull;
                if self.constrain_walking_pose_rubble(b,head,previous_hull,&preview,&mut hull,&mut fitted,has_rubble) {
                    let _ = scratch;
                    self.hull=hull;self.pos[1]=fitted.base.y;
                } else {
                    // An edited support/physical reaction can make the accepted
                    // chassis pose impossible for an old contact. Before publishing
                    // that pose, withdraw only its unreachable weight votes. Keep
                    // the actual take-off point and start ordinary recovery; neither
                    // the anchor nor the chassis is teleported to fake support.
                    for (i,(rig,foot)) in self.rigs.iter().zip(&mut preview).enumerate() {
                        if self.legs_lost[i] || self.legs_buckled[i] || !foot.planted() {continue;}
                        let Some(c)=foot.contact else {continue;};
                        let d=c.pos.sub(fitted.base);
                        if !rig.contact_reachable(V3::new(d.dot(fitted.x),d.dot(fitted.y),d.dot(fitted.z))) {
                            if let Some(t)=events.as_mut(){t.leg=i;}
                            foot.assess_support_memo(rig,&fitted,head,&surface_memo,&floor,p,
                                gait.lift.mul(lift_scale),false,Some(&alt_memo),events.as_mut());
                        }
                    }
                }
            } else {
                let drop=self.walking_height_drop(root,&preview,false);
                self.pos[1]=self.pos[1].sub(drop);self.hull.y=self.hull.y.sub(drop);
                if drop>Fx::ZERO {self.hull.vy=self.hull.vy.min(Fx::ZERO);}
                fitted.base.y=self.pos[1];
            }
        });
        self.terrain_columns=ground.into_inner().take_columns();
        if lock {
            for (i,(rig,foot)) in self.rigs.iter().zip(&mut preview).enumerate() {
                if self.rigs.len()>4 && !self.legs_lost[i] && !self.legs_buckled[i] {
                    let prev_pos = self.feet.get(i).and_then(|f| f.contact.map(|c| c.pos));
                    if let Some(t)=events.as_mut() {t.leg=i;}
                    foot.clamp_arriving_reach(rig,&fitted,self.drive.head,prev_pos,events.as_mut());
                }
                foot.rebase(&fitted,self.drive.head);
            }
            self.prepared_feet=Some(PreparedFeet {position:self.pos,head:self.drive.head,up:self.hull.up,
                phase:self.phase,step:FeetStep{linear,angular,cycles},feet:preview,trace:events});
        }
    }
    /// Yielding vegetation touches a walker's actual feet, including a
    /// swinging foot, rather than the empty rectangle between its legs.
    #[cfg(test)]
    fn legacy_cut_feet18(&mut self, w: &World, b: &UnitBody) {
        if self.rigs.is_empty() {
            return;
        }
        self.cut.clear();
        let root = self.frame(b);
        let mut frames = crate::damage::segment_frames(&root, b, self.drive.head, self.drive.head);
        let mut cells = std::collections::BTreeSet::new();
        // Reuse the column buffer across every foot. Procedural vegetation
        // computes its XZ geometry once; edited chunks are overlaid by World.
        let mut materials = Vec::new();
        for (leg, rig) in self.rigs.iter().enumerate() {
            if self.legs_lost[leg] {
                continue;
            }
            let (Some(part), Some(contact)) = (rig.foot, self.feet[leg].contact.as_ref()) else {
                continue;
            };
            crate::gait::leg_frames(rig, &root, contact, &mut frames);
            let foot = &b.segments[part].body;
            let frame = &frames[part];
            let dims = [foot.vol.nx, foot.vol.ny, foot.vol.nz].map(i32::from);
            let mut lo = [i32::MAX; 3];
            let mut hi = [i32::MIN; 3];
            for corner in 0..8 {
                let p = frame.world(
                    [0, 1, 2]
                        .map(|a| Fx::from_int(if corner & (1 << a) == 0 { 0 } else { dims[a] })),
                );
                for (a, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                    lo[a] = lo[a].min((v.raw() >> 32) as i32);
                    hi[a] = hi[a].max((v.raw() >> 32) as i32);
                }
            }
            for z in lo[2].max(0)..=hi[2].min(w.nz as i32 - 1) {
                for x in lo[0].max(0)..=hi[0].min(w.nx as i32 - 1) {
                    // Above the column's ceiling there is only air
                    // (ADR-313): most of a foot's box asks nothing.
                    let top = w.column_ceiling(x as u32, z as u32) as i32 - 1;
                    let bottom = lo[1].max(0);
                    let top = hi[1].min(w.ny as i32 - 1).min(top);
                    if bottom > top {
                        continue;
                    }
                    materials.resize((top - bottom + 1) as usize, voxel::store::AIR);
                    w.column(x as u32, z as u32, bottom as u32, &mut materials);
                    for (dy, &material) in materials.iter().enumerate() {
                        let y = bottom + dy as i32;
                        let p = [x as u32, y as u32, z as u32];
                        if !self.yielding.contains(&material) {
                            continue;
                        }
                        let local = frame.local(V3::new(
                            Fx::from_int(x).add(Fx::from_ratio(1, 2)),
                            Fx::from_int(y).add(Fx::from_ratio(1, 2)),
                            Fx::from_int(z).add(Fx::from_ratio(1, 2)),
                        ));
                        if (0..3).all(|a| local[a] >= Fx::ZERO && local[a] < Fx::from_int(dims[a]))
                        {
                            let q = local.map(|v| v.to_int_trunc() as usize);
                            if foot.vol.get(q[0], q[1], q[2]) {
                                cells.insert(p);
                            }
                        }
                    }
                }
            }
        }
        // Same column order and claim quota as the tracked hull's cut.
        let mut cells: Vec<_> = cells.into_iter().collect();
        cells.sort_unstable_by_key(|p| (p[2], p[0], p[1]));
        let mut claimed = 0;
        for p in cells {
            if !w.on_frame(p[0], p[1], p[2]) {
                if claimed == self.cut_limit {
                    break;
                }
                claimed += 1;
            }
            self.cut.push(p);
        }
    }
    fn cut_feet(&mut self, w: &World, b: &UnitBody) {
        if self.rigs.is_empty() {
            return;
        }
        self.cut.clear();
        let yielding_air = self.yielding.contains(&voxel::store::AIR);
        if !yielding_air && self.yielding.iter().all(|&m| m == voxel::store::AIR) {
            return;
        }
        let root = self.frame(b);
        let mut frames = crate::damage::segment_frames(&root, b, self.drive.head, self.drive.head);
        let mut cells = std::collections::BTreeSet::new();
        // Reuse the column buffer, material cursor and hit-Y list across feet.
        // Testing rotated foot occupancy and bit-volume solidity first avoids
        // procedural terrain column evaluations on bare ground under soles.
        let mut materials = Vec::new();
        let mut mat_cursor = World::mat_cursor();
        let mut hit_ys = Vec::with_capacity(16);
        let half = Fx::from_ratio(1, 2);
        for (leg, rig) in self.rigs.iter().enumerate() {
            if self.legs_lost[leg] {
                continue;
            }
            let (Some(part), Some(contact)) = (rig.foot, self.feet[leg].contact.as_ref()) else {
                continue;
            };
            crate::gait::leg_frames(rig, &root, contact, &mut frames);
            let foot = &b.segments[part].body;
            let frame = &frames[part];
            let dims = [foot.vol.nx, foot.vol.ny, foot.vol.nz].map(i32::from);
            let dims_fx = dims.map(Fx::from_int);
            let mut lo = [i32::MAX; 3];
            let mut hi = [i32::MIN; 3];
            for corner in 0..8 {
                let p = frame.world(
                    [0, 1, 2]
                        .map(|a| Fx::from_int(if corner & (1 << a) == 0 { 0 } else { dims[a] })),
                );
                for (a, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                    lo[a] = lo[a].min((v.raw() >> 32) as i32);
                    hi[a] = hi[a].max((v.raw() >> 32) as i32);
                }
            }
            let (x0, x1) = (lo[0].max(0), hi[0].min(w.nx as i32 - 1));
            let (y0, mut y1) = (lo[1].max(0), hi[1].min(w.ny as i32 - 1));
            let (z0, z1) = (lo[2].max(0), hi[2].min(w.nz as i32 - 1));
            if x0 > x1 || y0 > y1 || z0 > z1 {
                continue;
            }
            if !yielding_air {
                let box_top =
                    w.column_box_ceiling([x0 as u32, z0 as u32], [x1 as u32 + 1, z1 as u32 + 1]) as i32 - 1;
                y1 = y1.min(box_top);
                if y0 > y1
                    || !w.any_solid_box(
                        [x0 as u32, y0 as u32, z0 as u32],
                        [x1 as u32, y1 as u32, z1 as u32],
                    )
                {
                    continue;
                }
            }
            for z in z0..=z1 {
                let fz = Fx::from_int(z).add(half);
                for x in x0..=x1 {
                    let bottom = y0;
                    // Preserve the original column domain even if authored
                    // yielding materials include AIR.
                    let top = y1.min(w.column_ceiling(x as u32, z as u32) as i32 - 1);
                    if bottom > top {
                        continue;
                    }
                    let fx = Fx::from_int(x).add(half);
                    hit_ys.clear();
                    for y in bottom..=top {
                        if !yielding_air && !w.solid(x as u32, y as u32, z as u32) {
                            continue;
                        }
                        let local = frame.local(V3::new(fx, Fx::from_int(y).add(half), fz));
                        if (0..3).all(|a| local[a] >= Fx::ZERO && local[a] < dims_fx[a]) {
                            let q = local.map(|v| v.to_int_trunc() as usize);
                            if foot.vol.get(q[0], q[1], q[2]) {
                                hit_ys.push(y);
                            }
                        }
                    }
                    match hit_ys.as_slice() {
                        [] => {}
                        &[y] => {
                            let material =
                                w.material_cached(&mut mat_cursor, x as u32, y as u32, z as u32);
                            if self.yielding.contains(&material) {
                                cells.insert([x as u32, y as u32, z as u32]);
                            }
                        }
                        ys => {
                            let first = ys[0];
                            let last = *ys.last().unwrap();
                            materials.resize((last - first + 1) as usize, voxel::store::AIR);
                            w.column(x as u32, z as u32, first as u32, &mut materials);
                            for &y in ys {
                                if self.yielding.contains(&materials[(y - first) as usize]) {
                                    cells.insert([x as u32, y as u32, z as u32]);
                                }
                            }
                        }
                    }
                }
            }
        }
        // Same column order and claim quota as the tracked hull's cut.
        let mut cells: Vec<_> = cells.into_iter().collect();
        cells.sort_unstable_by_key(|p| (p[2], p[0], p[1]));
        let mut claimed = 0;
        for p in cells {
            if !w.on_frame(p[0], p[1], p[2]) {
                if claimed == self.cut_limit {
                    break;
                }
                claimed += 1;
            }
            self.cut.push(p);
        }
    }
    fn keeps_move(&self, w: &World, to: [i32; 2]) -> bool {
        self.destination == Some(to) && self.route.is_empty() && self.pilot.is_none()
            && (0..2).all(|a| to[a] >= EDGE && to[a] < [w.nx, w.nz][a] as i32 - EDGE)
            && (self.searching() || self.cursor < self.path.len() || self.damage_detour.is_some())
    }
    /// A nearby final target in the rear cone of a tracked chassis.
    /// Reverse travel uses the installed recovery gear, not a new speed cap.
    fn reverse_aim(&self, to: [i32; 2], b: &UnitBody) -> Option<(i32, Fx)> {
        if self.chassis.gait.is_some() { return None; }
        let d = [Fx::from_int(to[0]).sub(self.pos[0]), Fx::from_int(to[1]).sub(self.pos[2])];
        let reach = Fx::from_int(self.shape(b).half[0] * 2);
        let distance = d[0].mul(d[0]).add(d[1].mul(d[1]));
        if distance == Fx::ZERO || distance > reach.mul(reach) { return None; }
        let way = angle::norm(angle::atan2(d[1].raw(), d[0].raw()) + angle::FULL / 2);
        let alignment = angle::cos(angle::diff(way, self.drive.head));
        (alignment > Fx::from_ratio(self.alignment, 100)).then_some((way, alignment))
    }
    /// Prove a short rear lane without reserving an unnecessary half-turn.
    /// Flat tile bounds and a swept SAT test cover the whole translation.
    fn flat_reverse_path(&mut self, w: &World, to: [i32; 2], b: &UnitBody,
        others: &[Obstacle], rubble: &nav::vehicle::Rubble) -> bool {
        if self.reverse_aim(to, b).is_none() || self.blocked || self.needs_recovery { return false; }
        let own = Obstacle::of(self, b);
        let from = [own.pos[0], own.pos[2]];
        let end = to.map(Fx::from_int);
        let delta = [end[0].sub(from[0]), end[1].sub(from[1])];
        let axes = |head: i32| {
            let c = angle::cos(head); let s = angle::sin(head);
            [[c, s], [s.neg(), c]]
        };
        let dot = |a: [Fx; 2], b: [Fx; 2]| a[0].mul(b[0]).add(a[1].mul(b[1]));
        let own_axes = axes(own.head);
        for other in others {
            if !own.overlaps_obstacle(other) { continue; }
            let other_axes = axes(other.head);
            let offset = [own.pos[0].sub(other.pos[0]), own.pos[2].sub(other.pos[2])];
            let mut enter = Fx::ZERO; let mut leave = Fx::ONE;
            for axis in own_axes.iter().chain(&other_axes) {
                let radius = |basis: [[Fx; 2]; 2], half: [Fx; 2]| {
                    dot(*axis, basis[0]).abs().mul(half[0])
                        .add(dot(*axis, basis[1]).abs().mul(half[1]))
                };
                let reach = radius(own_axes, own.half).add(radius(other_axes, other.half))
                    .sub(HULL_CONTACT_SLOP);
                let at = dot(offset, *axis); let travel = dot(delta, *axis);
                let end = at.add(travel);
                if at.min(end) >= reach || at.max(end) <= reach.neg() {
                    enter = Fx::ONE; leave = Fx::ZERO; break;
                }
                // Divide only at a crossing within this segment. Ratios stay
                // in [0,1], even for an almost parallel one-bit translation.
                if travel > Fx::ZERO {
                    if at < reach.neg() { enter = enter.max(reach.neg().sub(at).div(travel)); }
                    if end > reach { leave = leave.min(reach.sub(at).div(travel)); }
                } else if travel < Fx::ZERO {
                    if at > reach { enter = enter.max(reach.sub(at).div(travel)); }
                    if end < reach.neg() { leave = leave.min(reach.neg().sub(at).div(travel)); }
                }
                if enter >= leave { break; }
            }
            if enter < leave { return false; }
        }
        let c = angle::cos(own.head).abs(); let s = angle::sin(own.head).abs();
        let radius = [c.mul(own.half[0]).add(s.mul(own.half[1])),
            s.mul(own.half[0]).add(c.mul(own.half[1]))];
        let lo = [0, 1].map(|a| from[a].min(end[a]).sub(radius[a]).to_int_trunc() - 1);
        let hi = [0, 1].map(|a| from[a].max(end[a]).add(radius[a]).to_int_trunc() + 1);
        if lo.iter().any(|&a| a < 0) || hi[0] >= w.nx as i32 || hi[1] >= w.nz as i32
            || rubble.touches(lo, hi) { return false; }
        let mut floor: Option<[u16; 2]> = None;
        for z in lo[1] as u32 / 8..=hi[1] as u32 / 8 {
            for x in lo[0] as u32 / 8..=hi[0] as u32 / 8 {
                let Some([low, high]) = w.prepared_floor_tile(x, z, self.navigation.fell.materials) else { return false; };
                let [min, max] = floor.map_or([low, high], |[a, b]| [a.min(low), b.max(high)]);
                if low != high || max.saturating_sub(min) > 1 { return false; }
                floor = Some([min, max]);
            }
        }
        self.path = vec![to]; self.cursor = 0; self.partial_path = false;
        self.dry = false; self.blocked_ticks = 0; self.escape = 0;
        self.last_plan = [0; 2]; self.last_probe = [0; 2];
        true
    }
    fn in_place_rotation_clear(
        &self,
        own: &Obstacle,
        at: [Fx; 2],
        from_head: i32,
        to_head: i32,
        blockers: &[Obstacle],
        include_moving: bool,
    ) -> bool {
        if self.stable_hull_head() || from_head == to_head {
            return true;
        }
        let diff = i64::from(angle::diff(to_head, from_head));
        for step_k in 1..=8_i64 {
            let mut cand = *own;
            cand.pos[0] = at[0];
            cand.pos[2] = at[1];
            cand.head = angle::norm((i64::from(from_head) + diff * step_k / 8) as i32);
            if blockers
                .iter()
                .any(|o| (include_moving || !o.moving) && hull_contact_blocks(own, &cand, o))
            {
                return false;
            }
        }
        true
    }
    fn initial_chord_clear_of_stationary_blockers(
        &self,
        from: [Fx; 2],
        shape: nav::vehicle::Shape,
        own: &Obstacle,
        path: &[[i32; 2]],
        others: &[Obstacle],
    ) -> bool {
        let Some(&wp0) = path.first() else {
            return false;
        };
        let blockers = self.local_blockers(from, shape, others);
        self.clear_departure(from, own, wp0, &blockers)
    }

    /// Check the turn and first 9.6 m under the live contact rule. A hull
    /// within detection range in the next lane need not prevent a departure.
    fn clear_departure(
        &self,
        from: [Fx; 2],
        own: &Obstacle,
        wp0: [i32; 2],
        blockers: &[Obstacle],
    ) -> bool {
        if !blockers.iter().any(|o| !o.moving) {
            return true;
        }
        let end0 = wp0.map(Fx::from_int);
        let dx0 = end0[0].sub(from[0]);
        let dz0 = end0[1].sub(from[1]);
        let len0 = dx0.mul(dx0).add(dz0.mul(dz0)).sqrt();
        let way0 = if len0 > Fx::ONE {
            angle::atan2(dz0.raw(), dx0.raw())
        } else {
            self.drive.head
        };
        if !self.omnidirectional_walk()
            && !self.in_place_rotation_clear(own, from, self.drive.head, way0, blockers, false)
        {
            return false;
        }
        let probe_len = len0.min(Fx::from_int(96));
        if probe_len > Fx::ONE {
            let dir0 = [dx0.div(len0), dz0.div(len0)];
            for step_k in 1..=6 {
                let d_k = probe_len.mul(Fx::from_ratio(step_k, 6));
                let mut cand = *own;
                cand.pos[0] = from[0].add(dir0[0].mul(d_k));
                cand.pos[2] = from[1].add(dir0[1].mul(d_k));
                if !self.stable_hull_head() {
                    cand.head = way0;
                }
                if blockers
                    .iter()
                    .any(|o| !o.moving && hull_contact_blocks(own, &cand, o))
                {
                    return false;
                }
            }
        }
        true
    }
    #[allow(clippy::too_many_arguments)]
    fn corridor_bypass_goal(
        &self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        from: [Fx; 2],
        shape: nav::vehicle::Shape,
        own: &Obstacle,
        raw_path: &[[i32; 2]],
        others: &[Obstacle],
    ) -> Option<[i32; 2]> {
        let mut corr_pts = raw_path.to_vec();
        nav::vehicle::coarse::smooth_corridor_path_underpass(
            w,
            rubble,
            shape,
            self.coarse_config(),
            self.underpass_ref,
            from,
            &mut corr_pts,
            48,
            |_, _| true,
        );
        let isqrt = |n: i64| -> i32 {
            if n <= 0 {
                return 0;
            }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x {
                x = y;
                y = (x + n / x) / 2;
            }
            x as i32
        };
        let blockers = self.local_blockers(from, shape, others);
        let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
        for target_arc in [96i32, 128, 160, 200, 240, 288, 336, 384] {
            let mut seg_start = [from[0].to_int_trunc(), from[1].to_int_trunc()];
            let mut acc = 0i32;
            let mut sample: Option<([i32; 2], i32)> = None;
            for &p in &corr_pts {
                let dx = i64::from(p[0] - seg_start[0]);
                let dz = i64::from(p[1] - seg_start[1]);
                let seg_len = isqrt(dx * dx + dz * dz);
                if acc + seg_len >= target_arc && seg_len > 0 {
                    let rem = i64::from(target_arc - acc);
                    let seg_way = if self.omnidirectional_walk() {
                        self.drive.head
                    } else {
                        angle::atan2((dz << 16) as i64, (dx << 16) as i64)
                    };
                    sample = Some((
                        [
                            seg_start[0] + ((dx * rem) / i64::from(seg_len)) as i32,
                            seg_start[1] + ((dz * rem) / i64::from(seg_len)) as i32,
                        ],
                        seg_way,
                    ));
                    break;
                }
                acc += seg_len;
                seg_start = p;
            }
            let Some((cand_pt, seg_way)) = sample else {
                break;
            };
            if cand_pt[0] < EDGE
                || cand_pt[1] < EDGE
                || cand_pt[0] >= w.nx as i32 - EDGE
                || cand_pt[1] >= w.nz as i32 - EDGE
            {
                continue;
            }
            if probe
                .geometry_pose(cand_pt.map(Fx::from_int), seg_way, shape)
                .refused()
            {
                continue;
            }
            let mut cand_obs = *own;
            cand_obs.pos[0] = Fx::from_int(cand_pt[0]);
            cand_obs.pos[2] = Fx::from_int(cand_pt[1]);
            if !self.stable_hull_head() {
                cand_obs.head = seg_way;
            }
            if blockers.iter().any(|o| o.blocks_route(&cand_obs)) {
                continue;
            }
            return Some(cand_pt);
        }
        corr_pts.last().copied()
    }
    fn wall_blocks_in_place_turn(&self, b: &UnitBody, others: &[Obstacle]) -> bool {
        if !self.rigs.is_empty() {
            return false;
        }
        let own = Obstacle::of(self, b);
        let diag = own.half[0]
            .mul(own.half[0])
            .add(own.half[1].mul(own.half[1]))
            .sqrt();
        let wall_reach = diag.add(Fx::from_int(self.navigation.plan_margin + 12));
        let from = [own.pos[0], own.pos[2]];
        if !others
            .iter()
            .any(|o| !o.moving && own.overlaps_obstacle(o) && o.within(from, wall_reach))
        {
            return false;
        }
        let head = self.drive.head;
        [
            angle::FULL / 8,
            -angle::FULL / 8,
            angle::QUARTER,
            -angle::QUARTER,
        ]
        .into_iter()
        .any(|off| {
            let mut cand = own;
            cand.head = angle::norm(head + off);
            others
                .iter()
                .filter(|o| !o.moving)
                .any(|o| hull_contact_blocks(&own, &cand, o))
        })
    }
    /// When a long tracked hull sits parallel alongside a building wall that
    /// prevents pivoting in place, and either the destination lies behind it
    /// or a pit/cliff blocks the lane ahead, reverse straight along `-head`
    /// until the hull clears the wall corner and can turn freely.
    fn wall_reverse_unwedge_prefix(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) -> bool {
        if !self.rigs.is_empty() || self.blocked || self.fine_unwalked || self.escape > 0 {
            return false;
        }
        let from = [self.pos[0], self.pos[2]];
        let head = self.drive.head;
        let head_dir = [angle::cos(head), angle::sin(head)];
        let shape = self.shape(b);
        let route_shape = nav::vehicle::Shape {
            reach: if shape.span >= 2 {
                self.navigation.plan_margin.max(0)
            } else {
                0
            },
            ..shape
        };
        let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
        let mut prev_pose = probe.geometry_pose(from, head, shape);
        if prev_pose.blocked != 0 || prev_pose.tilt {
            return false;
        }
        let wall_blocks =
            !prev_pose.refused() && !self.needs_recovery && self.wall_blocks_in_place_turn(b, others);
        let lip_stranded = !wall_blocks && self.needs_recovery && (prev_pose.refused() || {
            let step_d = Fx::from_int(self.navigation.cell_units.max(8));
            [0, -angle::FULL / 8, angle::FULL / 8].into_iter().all(|off| {
                let yaw = angle::norm(head + off);
                let dir = [angle::cos(yaw), angle::sin(yaw)];
                let pt = [
                    from[0].add(dir[0].mul(step_d)),
                    from[1].add(dir[1].mul(step_d)),
                ];
                let (px, pz) = (pt[0].to_int_trunc(), pt[1].to_int_trunc());
                px < EDGE
                    || pz < EDGE
                    || px >= w.nx as i32 - EDGE
                    || pz >= w.nz as i32 - EDGE
                    || probe.geometry_pose(pt, yaw, route_shape).refused()
            })
        });
        if !wall_blocks && !lip_stranded {
            return false;
        }
        if wall_blocks {
            let to_delta = [Fx::from_int(to[0]).sub(from[0]), Fx::from_int(to[1]).sub(from[1])];
            let to_behind = to_delta[0]
                .mul(head_dir[0])
                .add(to_delta[1].mul(head_dir[1]))
                < Fx::ZERO;
            let ahead_terrain_refused = !to_behind && {
                [Fx::from_int(24), Fx::from_int(48), Fx::from_int(72)]
                    .into_iter()
                    .any(|dist| {
                        let pt = [
                            from[0].add(head_dir[0].mul(dist)),
                            from[1].add(head_dir[1].mul(dist)),
                        ];
                        let (px, pz) = (pt[0].to_int_trunc(), pt[1].to_int_trunc());
                        if px < EDGE || pz < EDGE || px >= w.nx as i32 - EDGE || pz >= w.nz as i32 - EDGE
                        {
                            return true;
                        }
                        let next_pose = probe.geometry_pose(pt, head, shape);
                        next_pose.refused()
                            || !TransitionProof::geometry(
                                from,
                                pt,
                                prev_pose,
                                next_pose,
                                shape,
                                TransitionPolicy::motor(shape, prev_pose.steep, true),
                            )
                            .accepted()
                    })
            };
            if !to_behind && !ahead_terrain_refused {
                return false;
            }
        }
        let max_d = (shape.half[0] * 2 - 4).max(32);
        let astern_way = angle::norm(head + angle::HALF);
        let astern_dir = [angle::cos(astern_way), angle::sin(astern_way)];
        let own = Obstacle::of(self, b);
        let mut prev_pt = from;
        let mut longest_clear: Option<[i32; 2]> = None;
        let mut d = 32;
        while d <= max_d {
            let dist = Fx::from_int(d);
            let pt_fx = [
                from[0].add(astern_dir[0].mul(dist)),
                from[1].add(astern_dir[1].mul(dist)),
            ];
            let pt = pt_fx.map(Fx::to_int_trunc);
            if pt[0] < EDGE || pt[1] < EDGE || pt[0] >= w.nx as i32 - EDGE || pt[1] >= w.nz as i32 - EDGE
            {
                break;
            }
            let mid_fx = [
                prev_pt[0].add(pt_fx[0]).mul(Fx::from_ratio(1, 2)),
                prev_pt[1].add(pt_fx[1]).mul(Fx::from_ratio(1, 2)),
            ];
            let mid_pose = probe.geometry_pose(mid_fx, head, shape);
            let next_pose = probe.geometry_pose(pt_fx, head, shape);
            if mid_pose.refused()
                || next_pose.refused()
                || !TransitionProof::geometry(
                    prev_pt,
                    mid_fx,
                    prev_pose,
                    mid_pose,
                    shape,
                    TransitionPolicy::motor(shape, prev_pose.steep, true),
                )
                .accepted()
                || !TransitionProof::geometry(
                    mid_fx,
                    pt_fx,
                    mid_pose,
                    next_pose,
                    shape,
                    TransitionPolicy::motor(shape, mid_pose.steep, true),
                )
                .accepted()
            {
                break;
            }
            let mut hull_blocked = false;
            for sample in [mid_fx, pt_fx] {
                let mut cand = own;
                cand.pos[0] = sample[0];
                cand.pos[2] = sample[1];
                if others
                    .iter()
                    .filter(|o| !o.moving)
                    .any(|o| hull_contact_blocks(&own, &cand, o))
                {
                    hull_blocked = true;
                    break;
                }
            }
            if hull_blocked {
                break;
            }
            if d >= 48 {
                longest_clear = Some(pt);
            }
            // Check turn freedom 8 units before `pt` so arrival within `arrival_radius`
            // is already completely clear of the side wall.
            let stop_fx = [
                from[0].add(astern_dir[0].mul(Fx::from_int((d - 8).max(16)))),
                from[1].add(astern_dir[1].mul(Fx::from_int((d - 8).max(16)))),
            ];
            let turns_clear = [
                angle::FULL / 8,
                -angle::FULL / 8,
                angle::QUARTER,
                -angle::QUARTER,
            ]
            .into_iter()
            .all(|off| {
                let yaw = angle::norm(head + off);
                let mut cand = own;
                cand.pos[0] = stop_fx[0];
                cand.pos[2] = stop_fx[1];
                cand.head = yaw;
                !probe.geometry_pose(stop_fx, yaw, shape).refused()
                    && !others
                        .iter()
                        .filter(|o| !o.moving)
                        .any(|o| hull_contact_blocks(&own, &cand, o))
            });
            if turns_clear
                && (!lip_stranded || !probe.geometry_pose(stop_fx, head, route_shape).refused())
            {
                self.path = vec![pt];
                self.cursor = 0;
                self.partial_path = true;
                self.blocked = false;
                self.needs_recovery = false;
                self.dry = false;
                return true;
            }
            prev_pt = pt_fx;
            prev_pose = next_pose;
            d += 24;
        }
        if let Some(pt) = longest_clear {
            self.path = vec![pt];
            self.cursor = 0;
            self.partial_path = true;
            self.blocked = false;
            self.needs_recovery = false;
            self.dry = false;
            return true;
        }
        false
    }
    /// Tick-zero direct chord for short/medium walker orders across verified terrain
    /// and neighbor-free corridors, eliminating multi-tick oriented-A* startup lag.
    fn direct_walker_path(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) -> bool {
        if self.rigs.is_empty()
            || self.fine_unwalked
            || self.blocked
            || self.needs_recovery
            || self.escape != 0
            || !self.route.is_empty()
        {
            return false;
        }
        if to[0] < EDGE
            || to[1] < EDGE
            || to[0] >= w.nx as i32 - EDGE
            || to[1] >= w.nz as i32 - EDGE
        {
            return false;
        }
        let from = [self.pos[0], self.pos[2]];
        let end = to.map(Fx::from_int);
        let delta = [end[0].sub(from[0]), end[1].sub(from[1])];
        let dist = delta[0].mul(delta[0]).add(delta[1].mul(delta[1])).sqrt();
        if dist <= Fx::ONE || dist > Fx::from_int(72) {
            return false;
        }
        let shape = self.shape(b);
        let way = angle::atan2(delta[1].raw(), delta[0].raw());
        let end_head = if self.omnidirectional_walk() {
            self.drive.head
        } else {
            way
        };
        let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
        let p0 = probe.pose_crush_flag(from, self.drive.head, shape);
        let pe = probe.pose_crush_flag(end, end_head, shape);
        if p0.refused() || pe.refused() || p0.crush != 0 || pe.crush != 0 {
            return false;
        }
        if !self.omnidirectional_walk() {
            let p_turn = probe.pose_crush_flag(from, way, shape);
            if p_turn.refused()
                || p_turn.crush != 0
                || !TransitionProof::geometry(
                    from,
                    from,
                    p0,
                    p_turn,
                    shape,
                    TransitionPolicy::motor(shape, p0.steep, true),
                )
                .accepted()
            {
                return false;
            }
        }
        let own = Obstacle::of(self, b);
        let margin = Fx::from_int(self.navigation.plan_margin);
        let mut padded = own;
        padded.half = padded.half.map(|h| h.add(margin));
        if !self.stable_hull_head() {
            padded.head = way;
            if others
                .iter()
                .any(|o| padded.penetration(o) > Fx::ZERO)
            {
                return false;
            }
        }
        let head_diff = angle::diff(end_head, self.drive.head);
        for k in 0..=6 {
            let t = Fx::from_ratio(k, 6);
            padded.pos[0] = from[0].add(delta[0].mul(t));
            padded.pos[2] = from[1].add(delta[1].mul(t));
            padded.head = if self.stable_hull_head() {
                0
            } else {
                angle::norm(
                    self.drive
                        .head
                        .wrapping_add(((i128::from(head_diff) * i128::from(t.raw())) >> 32) as i32),
                )
            };
            if others
                .iter()
                .any(|o| padded.penetration(o) > Fx::ZERO)
            {
                return false;
            }
        }
        if !steering::walker_corridor_poses_clear(
            w,
            &self.yielding,
            rubble,
            shape,
            from,
            end,
            None,
            self.drive.head,
            end_head,
            6,
        ) {
            return false;
        }
        self.path = vec![to];
        self.cursor = 0;
        self.partial_path = self.damage_detour.is_some();
        self.dry = false;
        self.blocked_ticks = 0;
        self.escape = 0;
        self.last_plan = [0; 2];
        self.last_probe = [0; 2];
        true
    }
    pub fn damage_route_context(
        &self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        rubble: &nav::vehicle::Rubble,
    ) -> Option<crate::walking_ml::DamageRouteContext> {
        self.damage_route_context_with_obstacles(w, to, b, &[], rubble)
    }

    fn damage_route_context_with_obstacles(
        &self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) -> Option<crate::walking_ml::DamageRouteContext> {
        if self.rigs.is_empty() || !self.has_damaged_legs() {
            return None;
        }
        let mut body_span = Fx::from_int(8);
        let mut missing_x = Fx::ZERO;
        let mut missing_z = Fx::ZERO;
        let mut missing_cnt = 0i32;
        let mut pending_limb_voxels = false;
        for (i, rig) in self.rigs.iter().enumerate() {
            body_span = body_span.max(rig.hip.x.abs()).max(rig.hip.z.abs());
            let lost = self.legs_lost.get(i).copied().unwrap_or(false);
            let buckled = self.legs_buckled.get(i).copied().unwrap_or(false);
            if lost || buckled {
                missing_cnt += 1;
                missing_x = missing_x.add(rig.hip.x);
                missing_z = missing_z.add(rig.hip.z);
            }
            if lost {
                let has_seg_voxels = b
                    .legs
                    .get(i)
                    .and_then(|leg| b.segments.get(usize::from(leg.thigh)))
                    .is_some_and(|seg| seg.body.vol.cols.iter().any(|&col| col != 0));
                pending_limb_voxels |= has_seg_voxels;
            }
        }
        if missing_cnt == 0 || missing_z == Fx::ZERO {
            return None;
        }
        let away_sign = if missing_z > Fx::ZERO { -1 } else { 1 };
        let (hc, hs) = crate::ride::heading_of(self.drive.head);
        let max_x = w.nx as i32 - 1;
        let max_z = w.nz as i32 - 1;
        let box_around = |cx: i32, cz: i32, rad: i32| -> ([i32; 2], [i32; 2]) {
            (
                [(cx - rad).clamp(0, max_x), (cz - rad).clamp(0, max_z)],
                [(cx + rad).clamp(0, max_x), (cz + rad).clamp(0, max_z)],
            )
        };
        let obs_near = |cx: i32, cz: i32, rad: i32| -> bool {
            others.iter().any(|o| {
                (o.pos[0].to_int_trunc() - cx).abs() <= rad + o.half[0].to_int_trunc()
                    && (o.pos[2].to_int_trunc() - cz).abs() <= rad + o.half[1].to_int_trunc()
            })
        };

        let mean_mx = missing_x.div(Fx::from_int(missing_cnt));
        let hip_dl = Fx::from_int(-away_sign).mul(body_span.add(Fx::from_int(14)));
        let hip_wx = self.pos[0]
            .add(mean_mx.mul(hc))
            .sub(hip_dl.mul(hs))
            .to_int_trunc();
        let hip_wz = self.pos[2]
            .add(mean_mx.mul(hs))
            .add(hip_dl.mul(hc))
            .to_int_trunc();
        let (hip_lo, hip_hi) = box_around(hip_wx, hip_wz, 24);
        let has_hip_debris =
            pending_limb_voxels || rubble.touches(hip_lo, hip_hi) || obs_near(hip_wx, hip_wz, 30);

        let ahd_df = Fx::from_int(48);
        let ahd_wx = self.pos[0].add(ahd_df.mul(hc)).to_int_trunc();
        let ahd_wz = self.pos[2].add(ahd_df.mul(hs)).to_int_trunc();
        let (ahd_lo, ahd_hi) = box_around(ahd_wx, ahd_wz, 24);
        let has_ahead_blocker =
            rubble.touches(ahd_lo, ahd_hi) || obs_near(ahd_wx, ahd_wz, 32);

        let awy_df = Fx::from_int(42);
        let awy_dl = Fx::from_int(away_sign * 64);
        let awy_wx = self.pos[0]
            .add(awy_df.mul(hc))
            .sub(awy_dl.mul(hs))
            .to_int_trunc();
        let awy_wz = self.pos[2]
            .add(awy_df.mul(hs))
            .add(awy_dl.mul(hc))
            .to_int_trunc();
        let away_flank_clear = awy_wx >= EDGE
            && awy_wz >= EDGE
            && awy_wx < w.nx as i32 - EDGE
            && awy_wz < w.nz as i32 - EDGE
            && !obs_near(awy_wx, awy_wz, 30);

        let gait_off = self
            .chassis
            .gait
            .as_ref()
            .map_or([0; 4], |g| crate::gait::Gait::of(g).offset);
        let step_h = self.shape(b).step;
        crate::walking_ml::build_damage_route_context(
            w,
            &self.yielding,
            self.pos,
            self.drive.head,
            to,
            EDGE,
            &self.rigs,
            &self.legs_lost,
            &self.legs_buckled,
            self.phase,
            &gait_off,
            step_h,
            has_hip_debris,
            has_ahead_blocker,
            away_flank_clear,
        )
    }

    fn try_activate_damage_detour(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) {
        if self.rigs.is_empty() || !self.has_damaged_legs() {
            return;
        }
        let (action, wp, away_sign) = {
            let ml = self.active_walking_ml();
            if !ml.damage_route_active() {
                return;
            }
            let Some(ctx) = self.damage_route_context_with_obstacles(w, to, b, others, rubble)
            else {
                return;
            };
            let (action, Some(wp)) = crate::walking_ml::eval_damage_start_route(ml, &ctx) else {
                return;
            };
            (action, wp, ctx.away_sign)
        };
        if wp == to {
            return;
        }
        let clearance = match action {
            crate::walking_ml::DamageRouteAction::WideAway => 58,
            crate::walking_ml::DamageRouteAction::BackShortAway => 38,
            crate::walking_ml::DamageRouteAction::Direct => return,
        };
        self.damage_detour = Some(DamageOpeningDetour {
            waypoint: wp,
            final_goal: to,
            origin: [self.pos[0].to_int_trunc(), self.pos[2].to_int_trunc()],
            head: angle::norm(self.drive.head),
            away_sign,
            clearance,
            ticks_elapsed: 0,
        });
    }

    #[inline]
    fn damage_detour_lateral_progress(&self, detour: &DamageOpeningDetour) -> i32 {
        let (hc, hs) = crate::ride::heading_of(detour.head);
        let dx_i = (i64::from(self.pos[0].to_int_trunc()) - i64::from(detour.origin[0]))
            .clamp(-1_000_000, 1_000_000) as i32;
        let dz_i = (i64::from(self.pos[2].to_int_trunc()) - i64::from(detour.origin[1]))
            .clamp(-1_000_000, 1_000_000) as i32;
        let lat_left = Fx::from_int(dz_i).mul(hc).sub(Fx::from_int(dx_i).mul(hs));
        let lat_away = if detour.away_sign > 0 {
            lat_left
        } else {
            lat_left.neg()
        };
        lat_away.to_int_trunc()
    }

    fn damage_detour_handover_due(&self) -> bool {
        let Some(detour) = self.damage_detour else {
            return false;
        };
        if self.destination != Some(detour.final_goal) || !self.has_damaged_legs() {
            return true;
        }
        if self.damage_detour_lateral_progress(&detour) >= detour.clearance {
            return true;
        }
        let dx = i64::from(detour.waypoint[0]) - i64::from(self.pos[0].to_int_trunc());
        let dz = i64::from(detour.waypoint[1]) - i64::from(self.pos[2].to_int_trunc());
        let reach = i64::from(self.arrival.max(self.navigation.cell_units + 4));
        if dx.saturating_mul(dx).saturating_add(dz.saturating_mul(dz)) <= reach * reach {
            return true;
        }
        detour.ticks_elapsed >= 160 || self.escape >= 2
    }

    /// Ask for a route to `to` and walk one tick's worth of the search
    /// (ADR-306). `false` once the answer is known to be no route; while
    /// the search goes on the order stands and this is `true`.
    pub fn move_to(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) -> bool {
        self.move_to_observed(w, to, b, others, rubble, None, |_| {})
    }
    #[allow(clippy::too_many_arguments)]
    fn move_to_observed(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        prepared: Option<&PreparedGround<'_>>,
        completed: impl FnMut(&'static str),
    ) -> bool {
        if self.keeps_move(w, to) {
            self.dry = false;
            self.enabled = true;
            return true;
        }
        // A changed order supersedes the old route. Repeating a live goal
        // retains its path/frontier instead of returning to its first corner.
        self.damage_detour = None;
        self.path.clear();
        self.segment_proofs.clear();
        self.partial_path = false;
        self.cursor = 0;
        self.plan_to_observed(w, to, b, others, rubble, prepared, completed)
    }
    /// Accept a group order without starting every hull's route search in the
    /// input frame. The normal motion scheduler starts these searches under
    /// `searches_started_per_tick`, using the world as it is on that tick.
    pub fn queue_move(&mut self, w: &World, to: [i32; 2]) -> bool {
        let far = [w.nx as i32 - EDGE, w.nz as i32 - EDGE];
        if !(0..2).all(|a| (EDGE..far[a]).contains(&to[a])) {
            return false;
        }
        // Repeated clicks (and repeated AI intent) must not restart a useful
        // detour at its first corner or erase a budgeted search every tick.
        // A different destination, patrol override or spent path still starts
        // a new order through the ordinary reset below.
        if self.keeps_move(w, to) {
            self.enabled = true;
            return true;
        }
        self.damage_detour = None;
        self.route.clear();
        self.path.clear();
        self.segment_proofs.clear();
        self.partial_path = false;
        self.cursor = 0;
        self.hunt = None;
        self.coarse = None;
        self.destination = Some(to);
        self.enabled = true;
        self.blocked = false;
        self.needs_recovery = false;
        self.blocked_ticks = 0;
        self.escape = 0;
        self.escape_left = 0;
        self.next_plan = 0;
        true
    }
    /// Parked hulls remain in every detour. Brief contact with a moving
    /// neighbour does not freeze the entire queue into a wall for A*; a
    /// persistent refusal or recovery manoeuvre still admits all nearby hulls.
    fn local_blockers(
        &self,
        from: [Fx; 2],
        shape: nav::vehicle::Shape,
        others: &[Obstacle],
    ) -> Vec<Obstacle> {
        self.local_blockers_iter(from, shape, others.iter().copied())
    }
    fn local_blockers_iter(
        &self,
        from: [Fx; 2],
        shape: nav::vehicle::Shape,
        others: impl Iterator<Item = Obstacle>,
    ) -> Vec<Obstacle> {
        let own_max = shape.half[0].max(shape.half[1]);
        let radius = Fx::from_int(4 * (own_max + self.navigation.cell_units));
        let moving_radius = Fx::from_int(own_max + 5 * self.navigation.cell_units);
        let moving_age = if self.rigs.is_empty() {
            self.navigation.recovery_ticks
        } else {
            (self.navigation.recovery_ticks / 2).max(1)
        };
        let travel = self.travel_direction();
        let own_obs = Obstacle {
            pos: [from[0], self.pos[1], from[1]],
            height: Fx::from_int(shape.height),
            clearance: if self.rigs.is_empty() {
                Fx::ZERO
            } else {
                self.root_clearance
            },
            half: shape.half.map(Fx::from_int),
            ..Obstacle::default()
        };
        others
            .filter(|o| own_obs.overlaps_obstacle(o))
            .filter(|o| {
                if !o.moving {
                    o.within(from, radius)
                } else {
                    let dx = o.pos[0].sub(from[0]);
                    let dz = o.pos[2].sub(from[1]);
                    let ahead = dx.mul(travel[0]).add(dz.mul(travel[1]));
                    (self.blocked_ticks >= moving_age || self.escape > 0)
                        && o.within(from, moving_radius)
                        && (self.escape > 0 || ahead > Fx::from_int(-8))
                }
            })
            .collect()
    }
    /// Local routes can round a hull in one or two corners before a full
    /// voxel search. Tracked hulls reserve their whole turning radius;
    /// bipeds translate along these legs while turning.
    /// A tracked recovery can also prove a dirty yard one leg at a time.
    /// A blocked turn or an exhausted local budget falls back to A*.
    fn flat_hull_detour(&mut self, w: &World, to: [i32; 2], b: &UnitBody,
        others: &[Obstacle], rubble: &nav::vehicle::Rubble) -> bool {
        // One broken hull often leaves loose cells inside its own bounds.
        // The rectangle around an entire detour covers those cells even
        // when neither turn visits them. Keep the normal search budget and
        // prove both legs against actual debris on the approach, while
        // there is still room to turn. Retries can try the other axis too.
        let tracked_probe = self.rigs.is_empty()
            && self.path.is_empty()
            && !self.fine_unwalked;
        let tracked_retry = tracked_probe && self.escape > 0;
        if !self.flat_detours
            || (!self.omnidirectional_walk() && self.escape >= 2 && !tracked_retry)
        {
            return false;
        }
        let from = [self.pos[0], self.pos[2]];
        let end = to.map(Fx::from_int);
        let own = Obstacle::of(self, b);
        let blockers = self.local_blockers(from, self.shape(b), others);
        let bounds = |o: &Obstacle, padding: Fx| {
            let o_eff = o.effective_half(&own);
            let mut s_eff = own.effective_half(o);
            if !self.leg_side_guard {
                let radius = s_eff[0].mul(s_eff[0]).add(s_eff[1].mul(s_eff[1])).sqrt();
                s_eff = [radius; 2];
            }
            let c = angle::cos(o.head).abs(); let s = angle::sin(o.head).abs();
            let reach = [c.mul(o_eff[0]).add(s.mul(o_eff[1])),
                s.mul(o_eff[0]).add(c.mul(o_eff[1]))];
            [0, 1].map(|a| {
                let r = reach[a].add(s_eff[a]).add(padding);
                [o.pos[a * 2].sub(r), o.pos[a * 2].add(r)]
            })
        };
        let contact_bounds = |o: &Obstacle| {
            let o_eff = o.effective_half(&own);
            let s_eff = own.effective_half(o);
            let min_s = s_eff[0].min(s_eff[1]);
            let c = angle::cos(o.head).abs();
            let s = angle::sin(o.head).abs();
            let reach = [
                c.mul(o_eff[0]).add(s.mul(o_eff[1])),
                s.mul(o_eff[0]).add(c.mul(o_eff[1])),
            ];
            [0, 1].map(|a| {
                let r = reach[a].add(min_s).sub(HULL_CONTACT_SLOP);
                [o.pos[a * 2].sub(r), o.pos[a * 2].add(r)]
            })
        };
        let intersects = |a: [Fx; 2], z: [Fx; 2], box_: [[Fx; 2]; 2]| -> Option<Fx> {
            let mut enter = Fx::ZERO; let mut leave = Fx::ONE;
            for axis in 0..2 {
                let d = z[axis].sub(a[axis]);
                if d == Fx::ZERO {
                    if a[axis] < box_[axis][0] || a[axis] > box_[axis][1] { return None; }
                } else {
                    let x = box_[axis][0].sub(a[axis]).div(d);
                    let y = box_[axis][1].sub(a[axis]).div(d);
                    enter = enter.max(x.min(y)); leave = leave.min(x.max(y));
                    if enter > leave { return None; }
                }
            }
            (leave > Fx::ZERO).then_some(enter)
        };
        let padding = Fx::from_int(self.navigation.plan_margin.max(1));
        let Some((_, blocker)) = blockers.iter().enumerate()
            .filter_map(|(id, o)| intersects(from, end, bounds(o, HULL_CONTACT_SLOP.neg()))
                .map(|t| ((t, id), o)))
            .min_by_key(|(key, _)| *key) else { return false; };
        // Moving traffic is followed/yielded to, not given a frozen yard
        // detour. A real contact can still use the ordinary local search.
        if blocker.moving { return false; }
        let single_box = bounds(blocker, padding);
        let mut box_ = single_box;
        let axis = usize::from(end[1].sub(from[1]).abs() > end[0].sub(from[0]).abs());
        let mut best: Option<(Fx, Vec<[i32; 2]>)> = None;
        // The stable biped collision rectangle does not rotate with its
        // torso, but the terrain probe still samples yawed belly/support
        // positions. Prove their whole reach, not just the collision box.
        let terrain = self.shape(b);
        let x=Fx::from_int(terrain.half[0].max(terrain.support[0]));
        let z=Fx::from_int(terrain.half[1].max(terrain.support[1]));
        let terrain_reach = x.mul(x).add(z.mul(z)).sqrt().to_int_trunc() + 1
            + terrain.span.max(0) + terrain.step.max(0) + 2;
        let mut walker_pose_budget: i32 = 160;
        for variant in 0..3 {
            let clustered = variant != 0;
            if clustered {
                if best.as_ref().is_some_and(|(_, path)| path.last() == Some(&to)) { break; }
                // Try the envelope of a small connected cluster only after
                // the ordinary two-corner route failed. Never drop blockers:
                // dense yards retain the normal budgeted oriented search.
                const MAX_CLUSTER: usize = 8;
                box_ = single_box;
                let boxes: Vec<_> = blockers.iter().filter(|o| !o.moving)
                    .filter(|o| variant != 1 || intersects(from, end,
                        bounds(o, HULL_CONTACT_SLOP.neg())).is_some())
                    .map(|o| bounds(o, padding)).collect();
                let mut included = vec![false; boxes.len()];
                let mut count = 0;
                let mut oversized = false;
                loop {
                    let mut grew = false;
                    for (i, next) in boxes.iter().enumerate() {
                        if included[i] || (0..2).any(|a| next[a][0] > box_[a][1] || next[a][1] < box_[a][0]) { continue; }
                        if count == MAX_CLUSTER { oversized = true; break; }
                        included[i] = true; count += 1; grew = true;
                        for a in 0..2 { box_[a][0] = box_[a][0].min(next[a][0]); box_[a][1] = box_[a][1].max(next[a][1]); }
                    }
                    if oversized || !grew { break; }
                }
                if oversized || box_ == single_box { continue; }
            }
        let interior = clustered && (0..2).all(|a| end[a] >= box_[a][0] && end[a] <= box_[a][1]);
        if interior && blockers.iter().any(|o| {
            let limits = bounds(o, HULL_CONTACT_SLOP.neg());
            (0..2).all(|a| end[a] >= limits[a][0] && end[a] <= limits[a][1])
        }) { break; }
        for orientation in 0..if interior || tracked_retry { 2 } else { 1 } {
        let axis = if orientation == 0 { axis } else { 1 - axis };
        let side = 1 - axis;
        let forward = usize::from(end[axis] >= from[axis]);
        // On a diagonal approach, a single visible corner may suffice.
        // Test both edges before spending the remaining local pose
        // budget on the two-corner routes. Walkers retain their order.
        let short = tracked_probe && !clustered && orientation == 0;
        for candidate in 0..if short { 4 } else { 2 } {
            let edge = candidate % 2;
            // Round outwards so conversion to grid coordinates cannot put a
            // corner back into the expanded obstacle.
            let rounded = |value: Fx, high: bool| {
                let n = value.to_int_trunc();
                if high { n + 1 } else { n - 1 }
            };
            let mut a = [0; 2]; let mut z = [0; 2];
            a[axis] = rounded(box_[axis][1 - forward], forward == 0);
            z[axis] = rounded(box_[axis][forward], forward == 1);
            a[side] = rounded(box_[side][edge], edge == 1); z[side] = a[side];
            // A free pocket inside the cluster envelope is not a solid
            // building. Leave by this side, round the far edge, then enter
            // the pocket from that edge; validate every leg below. Starting
            // inside the envelope must not send us back to its near corner.
            let already_along_flank = from[axis] >= box_[axis][0]
                && from[axis] <= box_[axis][1]
                && if edge == 0 {
                    from[side] <= box_[side][0].add(HULL_CONTACT_SLOP)
                } else {
                    from[side] >= box_[side][1].sub(HULL_CONTACT_SLOP)
                };
            if interior && from[axis] >= box_[axis][0] && from[axis] <= box_[axis][1] {
                a[axis] = from[axis].to_int_trunc();
            }
            let mut path = if short && candidate < 2 {
                if already_along_flank { continue; }
                // Both entry and exit must clear the padded hull. Check
                // support, turns, other obstacles and rubble below exactly
                // like the ordinary route along the flank.
                let Some(corner) = [a, z].into_iter().find(|&p| {
                    let c = p.map(Fx::from_int);
                    intersects(from, c, single_box).is_none()
                        && intersects(c, end, single_box).is_none()
                }) else { continue; };
                vec![corner]
            } else if already_along_flank && !interior {
                vec![z]
            } else {
                vec![a, z]
            };
            if interior {
                let mut entry = z;
                entry[side] = to[side];
                path.push(entry);
            }
            // Keep this fast path local even for a cross-map order. The real
            // destination is retained; its continuation uses normal routing.
            if (0..2).all(|axis| (to[axis] - path.last().unwrap()[axis]).abs() <= self.navigation.global_min_distance) {
                path.push(to);
            } else if tracked_probe {
                // A partial route along the near face can be clear all the
                // way to its last corner but still lead straight back into
                // this hull. Test the exit against the original blocker.
                // Other obstacles on a long order remain for the next plan.
                let exit = path.last().unwrap().map(Fx::from_int);
                if intersects(exit, end, single_box).is_some() { continue; }
            }
            if path.iter().any(|p| p[0] < EDGE || p[1] < EDGE
                || p[0] >= w.nx as i32 - EDGE || p[1] >= w.nz as i32 - EDGE) { continue; }
            let mut start = from; let mut cost = Fx::ZERO; let mut clear = true;
            let mut seg_prev_hd = self.drive.head;
            for (seg_idx, &point) in path.iter().enumerate() {
                let end = point.map(Fx::from_int);
                let delta = [end[0].sub(start[0]), end[1].sub(start[1])];
                let seg_len = delta[0].mul(delta[0]).add(delta[1].mul(delta[1])).sqrt();
                let seg_hd = if self.omnidirectional_walk() || seg_len <= Fx::ONE {
                    seg_prev_hd
                } else {
                    angle::atan2(delta[1].raw(), delta[0].raw())
                };
                if !self.omnidirectional_walk()
                    && !self.in_place_rotation_clear(
                        &own,
                        start,
                        seg_prev_hd,
                        seg_hd,
                        &blockers,
                        false,
                    )
                {
                    clear = false; break;
                }
                let mut used_circum_relaxation = false;
                if blockers.iter().any(|o| {
                    let b_slop = bounds(o, HULL_CONTACT_SLOP.neg());
                    let start_in_circum = seg_idx == 0
                        && !self.rigs.is_empty()
                        && (0..2).all(|ax| start[ax] >= b_slop[ax][0] && start[ax] <= b_slop[ax][1]);
                    if start_in_circum {
                        used_circum_relaxation = true;
                    }
                    let check_box = if start_in_circum {
                        contact_bounds(o)
                    } else {
                        b_slop
                    };
                    intersects(start, end, check_box).is_some()
                }) {
                    clear = false; break;
                }
                if used_circum_relaxation && !self.stable_hull_head() && seg_len > Fx::ZERO {
                    let samples = (seg_len.to_int_trunc() / 8).clamp(4, 16);
                    let mut chord_ok = true;
                    for step_k in 1..=samples {
                        let t_k = Fx::from_ratio(step_k, samples);
                        let mut cand = own;
                        cand.pos[0] = start[0].add(delta[0].mul(t_k));
                        cand.pos[2] = start[1].add(delta[1].mul(t_k));
                        cand.head = seg_hd;
                        if blockers
                            .iter()
                            .any(|o| !o.moving && hull_contact_blocks(&own, &cand, o))
                        {
                            chord_ok = false;
                            break;
                        }
                    }
                    if !chord_ok {
                        clear = false; break;
                    }
                }
                cost = cost.add(seg_len);
                start = end;
                seg_prev_hd = seg_hd;
            }
            if !clear { continue; }
            let remaining = [end[0].sub(start[0]), end[1].sub(start[1])];
            cost = cost.add(Fx::hypot(remaining[0], remaining[1]));
            let mut lo = [from[0].to_int_trunc(), from[1].to_int_trunc()];
            let mut hi = lo;
            for p in &path { for a in 0..2 { lo[a] = lo[a].min(p[a]); hi[a] = hi[a].max(p[a]); } }
            for a in 0..2 { let r = (own.half[a].to_int_trunc() + self.navigation.plan_margin + 1).max(terrain_reach);
                lo[a] -= r; hi[a] += r; }
            if lo.iter().any(|&v| v < 0)
                || hi[0] >= w.nx as i32
                || hi[1] >= w.nz as i32
            {
                continue;
            }
            let mut floor_flat = true;
            let mut floor: Option<[u16; 2]> = None;
            'tiles: for z in lo[1] as u32 / 8..=hi[1] as u32 / 8 {
                for x in lo[0] as u32 / 8..=hi[0] as u32 / 8 {
                    let Some([low, high]) =
                        w.prepared_floor_tile(x, z, self.navigation.fell.materials)
                    else {
                        floor_flat = false;
                        break 'tiles;
                    };
                    let [min, max] =
                        floor.map_or([low, high], |[a, b]| [a.min(low), b.max(high)]);
                    if low != high || max.saturating_sub(min) > 1 {
                        floor_flat = false;
                        break 'tiles;
                    }
                    floor = Some([min, max]);
                }
            }
            let has_debris = rubble.touches(lo, hi);
            if !floor_flat || has_debris {
                clear = false;
            }
            if !clear
                && !self.fine_unwalked
                && walker_pose_budget > 0
                && (if self.rigs.is_empty() {
                    !has_debris || tracked_probe
                } else {
                    floor_flat || has_debris || self.blocked || self.escape > 0
                })
            {
                let mut seg_ok = true;
                let mut prev_pt = from;
                let mut prev_hd = self.drive.head;
                for &pt in &path {
                    let next_pt = pt.map(Fx::from_int);
                    let seg_dx = next_pt[0].sub(prev_pt[0]);
                    let seg_dz = next_pt[1].sub(prev_pt[1]);
                    let seg_len = seg_dx.mul(seg_dx).add(seg_dz.mul(seg_dz)).sqrt();
                    if seg_len > Fx::from_int(640) {
                        seg_ok = false;
                        break;
                    }
                    let next_hd = if self.omnidirectional_walk() || seg_len <= Fx::ONE {
                        prev_hd
                    } else {
                        angle::atan2(seg_dz.raw(), seg_dx.raw())
                    };
                    let pivot_samples = if !self.omnidirectional_walk() && prev_hd != next_hd {
                        4
                    } else {
                        0
                    };
                    let samples = (seg_len.to_int_trunc() / 10).clamp(4, 32);
                    if walker_pose_budget < samples + pivot_samples {
                        seg_ok = false;
                        break;
                    }
                    walker_pose_budget -= samples + pivot_samples;
                    if pivot_samples > 0 {
                        let mid_hd = angle::norm(prev_hd + angle::diff(next_hd, prev_hd) / 2);
                        if !steering::walker_corridor_poses_clear(
                            w,
                            &self.yielding,
                            rubble,
                            terrain,
                            prev_pt,
                            prev_pt,
                            None,
                            prev_hd,
                            mid_hd,
                            2,
                        ) || !steering::walker_corridor_poses_clear(
                            w,
                            &self.yielding,
                            rubble,
                            terrain,
                            prev_pt,
                            prev_pt,
                            None,
                            mid_hd,
                            next_hd,
                            2,
                        ) {
                            seg_ok = false;
                            break;
                        }
                    }
                    if !steering::walker_corridor_poses_clear(
                        w,
                        &self.yielding,
                        rubble,
                        terrain,
                        prev_pt,
                        next_pt,
                        None,
                        if !self.omnidirectional_walk() { next_hd } else { prev_hd },
                        next_hd,
                        samples,
                    ) {
                        seg_ok = false;
                        break;
                    }
                    prev_pt = next_pt;
                    prev_hd = next_hd;
                }
                clear = seg_ok;
            }
            if clear && best.as_ref().is_none_or(|(old, _)| cost < *old) { best = Some((cost, path)); }
        }
        }
        }
        let Some((_, path)) = best else { return false; };
        if self.blocked
            && self.partial_path
            && self.cursor < self.path.len()
            && path.first() == self.path.get(self.cursor)
        {
            return false;
        }
        self.partial_path = self.damage_detour.is_some() || path.last().copied() != Some(to);
        self.path = path; self.cursor = 0;
        self.segment_proofs.clear();
        self.blocked = false; self.needs_recovery = false; self.dry = false;
        self.blocked_ticks = 0;
        self.last_plan = [0; 2]; self.last_probe = [0; 2];
        true
    }
    /// Replanning retains the current route while a replacement is pending.
    /// A temporary blocker can leave before the search finishes; execution
    /// may then resume under the same live collision checks as any move.
    #[cfg(test)]
    fn plan_to(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) -> bool {
        self.plan_to_observed(w, to, b, others, rubble, None, |_| {})
    }
    #[allow(clippy::too_many_arguments)]
    fn plan_to_observed(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        prepared: Option<&PreparedGround<'_>>,
        mut completed: impl FnMut(&'static str),
    ) -> bool {
        // A direct route or a deferred search can return without take_plan.
        // Do not carry the previous search's retry delay into this answer.
        self.dry = false;
        let from = [self.pos[0], self.pos[2]];
        let shape = self.shape(b);
        let far = [w.nx as i32 - EDGE, w.nz as i32 - EDGE];
        if self.damage_detour.is_some_and(|d| d.final_goal != to) {
            self.damage_detour = None;
        }
        let fresh_damage_opening = !self.suppress_damage_opening
            && self.damage_detour.is_none()
            && !self.partial_path
            && self.path.is_empty()
            && self.escape == 0
            && !self.blocked
            && self.route.is_empty();
        // A fresh destination supersedes the recovery cycle of the old
        // order. Replanning the same destination preserves its attempt count.
        let changed_destination = self.destination != Some(to);
        if changed_destination {
            self.escape = 0;
            self.blocked_ticks = 0;
            self.needs_recovery = false;
        }
        self.escape_left = 0;
        self.destination = (0..2)
            .all(|a| (EDGE..far[a]).contains(&to[a]))
            .then_some(to);
        self.enabled = true;
        // A new request supersedes any search of the old one, fine or
        // whole-map (ADR-680): the hull owns at most one of each.
        self.hunt = None;
        self.coarse = None;
        if fresh_damage_opening && self.destination == Some(to) {
            self.try_activate_damage_detour(w, to, b, others, rubble);
        }
        let to = self
            .damage_detour
            .filter(|d| Some(d.final_goal) == self.destination)
            .map_or(to, |d| d.waypoint);
        if self.destination.is_some() && self.flat_reverse_path(w, to, b, others, rubble) {
            completed("plan_reverse");
            return true;
        }
        if self.destination.is_some() && self.wall_reverse_unwedge_prefix(w, to, b, others, rubble)
        {
            completed("plan_reverse");
            return true;
        }
        if self.destination.is_some() && self.direct_walker_path(w, to, b, others, rubble) {
            completed("plan_direct");
            return true;
        }
        // A temporary traffic contact does not invalidate the terrain
        // corridor. Reuse global routing when there are no persistent local
        // blockers; otherwise use the oriented hull-aware detour below.
        let own = Obstacle::of(self, b);
        let terrain_block = !self.rigs.is_empty()
            && self.blocked
            && self.blocked_ticks > 0
            && !others.iter().any(|o| {
                o.moving
                    && own.overlaps_obstacle(o)
                    && (0..2).all(|a| {
                        o.pos[a * 2].sub(from[a]).abs()
                            <= o.half[0]
                                .add(o.half[1])
                                .add(own.half[0])
                                .add(own.half[1])
                                .add(Fx::from_int(16))
                    })
            });
        let avoid = if self.rigs.is_empty() {
            self.escape > 0
                || terrain_block
                || self.flat_detours && {
                    let near = self.local_blockers(from, shape, others);
                    // A parked neighbour is alongside only while its centre
                    // lies between our nose and stern. Preserve the local
                    // planner for obstacles ahead and for traffic or recovery.
                    let alongside = |other: &Obstacle| {
                        let [dx, dz] = self.travel_direction();
                        let along = other.pos[0]
                            .sub(from[0])
                            .mul(dx)
                            .add(other.pos[2].sub(from[1]).mul(dz));
                        !other.moving
                            && !other.has_goal
                            && !other.wreck
                            && along.abs() <= own.half[0]
                    };
                    !near.is_empty()
                        && (!changed_destination
                            || self.destination.is_none()
                            || self.blocked
                            || self.needs_recovery
                            || !near.iter().all(alongside)
                            || !self.clear_departure(from, &own, to, &near))
                }
        } else {
            let mut padded = own;
            padded.half = padded.half.map(|h| h.add(HULL_CONTACT_SLOP));
            let close_blocker = self.flat_detours
                && self
                    .local_blockers(from, shape, others)
                    .iter()
                    .any(|o| o.moving || o.penetration(&padded) > Fx::ZERO);
            self.escape > 0 || terrain_block || self.blocked || close_blocker
        };
        if self.destination.is_some() && self.flat_hull_detour(w, to, b, others, rubble) {
            completed("plan_hull_detour");
            return true;
        }
        let coarse_min_dist = if !self.rigs.is_empty() && (self.path.is_empty() || self.blocked) {
            96.min(self.navigation.global_min_distance)
        } else if !self.rigs.is_empty()
            && !self.leg_side_guard
            && shape.half[0].max(shape.half[1]) >= 60
        {
            160.min(self.navigation.global_min_distance)
        } else {
            self.navigation.global_min_distance
        };
        let wants_coarse_dist = (0..2).any(|a| {
            from[a].sub(Fx::from_int(to[a])).abs() >= Fx::from_int(coarse_min_dist)
        });
        let adjacent_hull = !self.rigs.is_empty()
            && others.iter().any(|o| {
                let self_eff = own.effective_half(o);
                let other_eff = o.effective_half(&own);
                let self_reach = if self.omnidirectional_walk() {
                    self_eff[0].max(self_eff[1]).add(Fx::from_int(16))
                } else {
                    self_eff[0]
                        .mul(self_eff[0])
                        .add(self_eff[1].mul(self_eff[1]))
                        .sqrt()
                        .add(Fx::from_int(48))
                };
                let close = self_reach.add(other_eff[0].max(other_eff[1]));
                own.overlaps_obstacle(o)
                    && (0..2).all(|a| o.pos[a * 2].sub(from[a]).abs() <= close)
            });
        let prefer_global_coarse = !avoid
            || (!self.rigs.is_empty()
                && (self.escape >= 1 || self.needs_recovery)
                && self.path.is_empty()
                && !adjacent_hull);
        let mut corridor_fallback: Option<nav::vehicle::Route> = None;
        let mut fine_goal = to;
        let mut corridor_guided_fine = false;
        if avoid
            && !prefer_global_coarse
            && !self.rigs.is_empty()
            && self.coarse.is_none()
            && self.route.is_empty()
            && self.destination.is_some()
            && wants_coarse_dist
        {
            self.coarse_touched = true;
            if !(self.fine_unwalked && self.coarse_budget == Some(0)) {
                if let Ok(search) = nav::vehicle::coarse::Search::new(
                    [w.nx, w.nz],
                    shape,
                    from,
                    to,
                    self.coarse_config(),
                ) {
                    let saved_budget = self.coarse_budget;
                    let saved_spent = self.coarse_spent;
                    if saved_budget == Some(0) {
                        self.coarse_budget = Some(4_096);
                        self.coarse_spent = 0;
                    }
                    let pending = std::sync::Arc::new(CoarsePending { search, waited: 0 });
                    let advance = self.walk_coarse(pending, shape, w, rubble);
                    if saved_budget == Some(0) {
                        self.coarse_budget = saved_budget;
                        self.coarse_spent = saved_spent;
                    }
                    match advance {
                        CoarseAdvance::Planned(plan, _) => {
                            if let Some(wp) = self.corridor_bypass_goal(
                                w,
                                rubble,
                                from,
                                shape,
                                &own,
                                &plan.path,
                                others,
                            ) {
                                fine_goal = wp;
                                corridor_guided_fine = wp != to;
                            }
                            corridor_fallback = Some(plan);
                        }
                        CoarseAdvance::Refused(Some(entry)) if !self.rigs.is_empty() => {
                            if self.try_direct_entry(w, entry, b, others, rubble) {
                                completed("plan_coarse");
                                return true;
                            }
                        }
                        CoarseAdvance::Refused(_) => {}
                        CoarseAdvance::Pending => {
                            self.coarse = None;
                        }
                    }
                }
            }
        }
        if prefer_global_coarse
            && self.route.is_empty()
            // Finish a checked local bypass before returning to the global map.
            && (!self.partial_path
                || self.cursor >= self.path.len()
                || self.early_partial_continuation())
            && self.destination.is_some()
            && wants_coarse_dist
        {
            self.coarse_touched = true;
            // The whole-map search walks under the range's shared work
            // allowance (ADR-680). An answer within this call's share is
            // taken at once; otherwise the order stands, the current route
            // stays usable, and the range continues the search next tick.
            if let Ok(search) = nav::vehicle::coarse::Search::new(
                [w.nx, w.nz],
                shape,
                from,
                to,
                self.coarse_config(),
            ) {
                let pending = std::sync::Arc::new(CoarsePending { search, waited: 0 });
                match self.walk_coarse(pending, shape, w, rubble) {
                    CoarseAdvance::Pending => {
                        completed("plan_coarse");
                        self.blocked = false;
                        self.dry = false;
                        return true;
                    }
                    CoarseAdvance::Planned(plan, _) => {
                        completed("plan_coarse");
                        if self.initial_chord_clear_of_stationary_blockers(
                            from,
                            shape,
                            &own,
                            &plan.path,
                            others,
                        ) {
                            self.take_plan(plan);
                            self.smooth_accepted_path(w, b, others, rubble);
                            return true;
                        }
                        if let Some(wp) = self.corridor_bypass_goal(
                            w,
                            rubble,
                            from,
                            shape,
                            &own,
                            &plan.path,
                            others,
                        ) {
                            fine_goal = wp;
                            corridor_guided_fine = wp != to;
                        }
                    }
                    CoarseAdvance::Refused(Some(entry)) => {
                        completed("plan_coarse");
                        if self.try_direct_entry(w, entry, b, others, rubble) {
                            return true;
                        }
                        let ok = self.start_fine(w, entry, b, others, rubble, prepared, completed);
                        self.try_unwedge_start(w, b, others, rubble, Some(entry));
                        return ok || !self.path.is_empty();
                    }
                    CoarseAdvance::Refused(None) => {}
                }
            }
            completed("plan_coarse");
        }
        let ok = self.start_fine_inner(
            w,
            fine_goal,
            b,
            others,
            rubble,
            prepared,
            !corridor_guided_fine,
            completed,
        );
        if self.path.is_empty() && !self.hunting() {
            if let Some(plan) = corridor_fallback {
                if self.initial_chord_clear_of_stationary_blockers(
                    from,
                    shape,
                    &own,
                    &plan.path,
                    others,
                ) {
                    self.take_plan(plan);
                    self.smooth_accepted_path(w, b, others, rubble);
                    return !self.blocked;
                }
            }
            self.try_unwedge_start(w, b, others, rubble, None);
        }
        ok || !self.path.is_empty()
    }
    /// The configuration of this hull's whole-map searches.
    pub(crate) fn coarse_config(&self) -> nav::vehicle::coarse::Config {
        nav::vehicle::coarse::Config {
            cell: self.navigation.global_cell_units,
            nodes: self.navigation.global_nodes,
            yielding: self.navigation.fell.materials,
            local_grade: self.coarse_local_grade,
            restarts: self.navigation.global_restarts,
        }
    }
    /// Walk a whole-map search with what is left of this call's allowance.
    fn walk_coarse(
        &mut self,
        mut pending_arc: std::sync::Arc<CoarsePending>,
        shape: nav::vehicle::Shape,
        w: &World,
        rubble: &nav::vehicle::Rubble,
    ) -> CoarseAdvance {
        self.coarse_touched = true;
        let budget = self.coarse_budget.unwrap_or(u64::MAX);
        let left = budget.saturating_sub(self.coarse_spent);
        if left == 0 {
            self.coarse = Some(pending_arc);
            return CoarseAdvance::Pending;
        }
        let pending = std::sync::Arc::make_mut(&mut pending_arc);
        pending.search.set_underpass_ref(self.underpass_ref);
        if !self.rigs.is_empty()
            && pending.search.spent() == 0
            && left >= pending.search.max_test()
            && self.active_search_destination() == Some(pending.search.goal())
        {
            let origin = pending.search.origin();
            let goal = pending.search.goal();
            let cfg = self.coarse_config();
            let cell = cfg.cell.max(1);
            let end_node = [
                (goal[0].div_euclid(cell) * cell + cell / 2).clamp(EDGE, w.nx as i32 - EDGE - 1),
                (goal[1].div_euclid(cell) * cell + cell / 2).clamp(EDGE, w.nz as i32 - EDGE - 1),
            ];
            if !nav::vehicle::coarse::corridor_segment_clear(
                w, rubble, shape, cfg, end_node, goal,
            ) {
                let mut probe =
                    nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
                let goal_offs = [
                    [-16, 0],
                    [16, 0],
                    [0, -16],
                    [0, 16],
                    [-24, 0],
                    [24, 0],
                    [0, -24],
                    [0, 24],
                    [-16, -16],
                    [16, -16],
                    [-16, 16],
                    [16, 16],
                    [-32, 0],
                    [32, 0],
                    [0, -32],
                    [0, 32],
                    [-24, -24],
                    [24, -24],
                    [-24, 24],
                    [24, 24],
                    [-40, 0],
                    [40, 0],
                    [0, -40],
                    [0, 40],
                    [-48, 0],
                    [48, 0],
                    [0, -48],
                    [0, 48],
                ];
                for [ox, oz] in goal_offs {
                    let alt = [goal[0] + ox, goal[1] + oz];
                    if alt[0] < EDGE
                        || alt[1] < EDGE
                        || alt[0] >= w.nx as i32 - EDGE
                        || alt[1] >= w.nz as i32 - EDGE
                    {
                        continue;
                    }
                    if probe
                        .geometry_pose(alt.map(Fx::from_int), self.drive.head, shape)
                        .refused()
                    {
                        continue;
                    }
                    let alt_node = [
                        (alt[0].div_euclid(cell) * cell + cell / 2)
                            .clamp(EDGE, w.nx as i32 - EDGE - 1),
                        (alt[1].div_euclid(cell) * cell + cell / 2)
                            .clamp(EDGE, w.nz as i32 - EDGE - 1),
                    ];
                    if !nav::vehicle::coarse::corridor_segment_clear(
                        w, rubble, shape, cfg, alt_node, alt,
                    ) {
                        continue;
                    }
                    if let Ok(alt_search) =
                        nav::vehicle::coarse::Search::new([w.nx, w.nz], shape, origin, alt, cfg)
                    {
                        pending.search = alt_search;
                        break;
                    }
                }
            }
        }
        let (answer, prefix, spent) = if self.path.is_empty() {
            pending.search.advance_with_prefix(w, rubble, left)
        } else {
            let (answer, spent) = pending.search.advance(w, rubble, left);
            (answer, None, spent)
        };
        self.coarse_spent = self.coarse_spent.saturating_add(spent);
        match answer {
            None => {
                if self.path.is_empty() && !(self.rigs.is_empty() && self.escape > 0) {
                    if let Some(prefix) = prefix {
                        self.take_prefix(prefix, pending.search.origin());
                    }
                }
                self.coarse = Some(pending_arc);
                CoarseAdvance::Pending
            }
            Some(Ok(mut plan)) => {
                if !self.rigs.is_empty() && !plan.partial {
                    if let Some(dest) = self.active_search_destination() {
                        if let Some(&alt) = plan.path.last() {
                            if alt != dest {
                                let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding)
                                    .with_rubble(rubble)
                                    .with_underpass_ref_opt(self.underpass_ref);
                                let dx = dest[0] - alt[0];
                                let dz = dest[1] - alt[1];
                                let steps = dx.abs().max(dz.abs());
                                for s in 0..=steps {
                                    let cand = if steps == 0 {
                                        dest
                                    } else {
                                        [
                                            dest[0] - dx * s / steps,
                                            dest[1] - dz * s / steps,
                                        ]
                                    };
                                    if !probe
                                        .geometry_pose(
                                            cand.map(Fx::from_int),
                                            self.drive.head,
                                            shape,
                                        )
                                        .refused()
                                    {
                                        if cand != alt {
                                            plan.path.push(cand);
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                CoarseAdvance::Planned(plan, pending.search.origin())
            }
            Some(Err(nav::vehicle::coarse::Refusal::Entry { at })) => {
                CoarseAdvance::Refused(Some(at))
            }
            Some(Err(nav::vehicle::coarse::Refusal::StartCorridor)) if !self.rigs.is_empty() => {
                let origin_i = pending.search.origin().map(Fx::to_int_trunc);
                let cfg = self.coarse_config();
                let cell = cfg.cell.max(1);
                let base_c = [
                    origin_i[0].div_euclid(cell),
                    origin_i[1].div_euclid(cell),
                ];
                let mut cands: Vec<(i64, [i32; 2])> = Vec::with_capacity(49);
                for dz in -3..=3 {
                    for dx in -3..=3 {
                        let pt = [
                            (base_c[0] + dx) * cell + cell / 2,
                            (base_c[1] + dz) * cell + cell / 2,
                        ];
                        if pt[0] < EDGE
                            || pt[1] < EDGE
                            || pt[0] >= w.nx as i32 - EDGE
                            || pt[1] >= w.nz as i32 - EDGE
                        {
                            continue;
                        }
                        let d2 = i64::from(pt[0] - origin_i[0]).pow(2)
                            + i64::from(pt[1] - origin_i[1]).pow(2);
                        cands.push((d2, pt));
                    }
                }
                cands.sort_by_key(|&(d2, _)| d2);
                let mut probe =
                    nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
                for (_, pt) in cands {
                    let probe_head = if self.omnidirectional_walk()
                        || (pt[0] == origin_i[0] && pt[1] == origin_i[1])
                    {
                        self.drive.head
                    } else {
                        angle::atan2(
                            i64::from(pt[1] - origin_i[1]) << 16,
                            i64::from(pt[0] - origin_i[0]) << 16,
                        )
                    };
                    if probe
                        .geometry_pose(pt.map(Fx::from_int), probe_head, shape)
                        .refused()
                    {
                        continue;
                    }
                    if !nav::vehicle::coarse::corridor_segment_clear(w, rubble, shape, cfg, pt, pt)
                    {
                        continue;
                    }
                    let halo_ok = [[-10, 0], [10, 0], [0, -10], [0, 10]].into_iter().all(
                        |[hx, hz]| {
                            let hp = [pt[0] + hx, pt[1] + hz];
                            hp[0] >= EDGE
                                && hp[1] >= EDGE
                                && hp[0] < w.nx as i32 - EDGE
                                && hp[1] < w.nz as i32 - EDGE
                                && nav::vehicle::coarse::corridor_segment_clear(
                                    w, rubble, shape, cfg, hp, hp,
                                )
                        },
                    );
                    if halo_ok {
                        return CoarseAdvance::Refused(Some(pt));
                    }
                }
                CoarseAdvance::Refused(None)
            }
            Some(Err(nav::vehicle::coarse::Refusal::GoalCorridor))
                if !self.rigs.is_empty()
                    && self.active_search_destination() == Some(pending.search.goal()) =>
            {
                let origin = pending.search.origin();
                let goal = pending.search.goal();
                let cfg = self.coarse_config();
                let cell = cfg.cell.max(1);
                let mut probe =
                    nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
                let offsets = [
                    [-16, 0],
                    [16, 0],
                    [0, -16],
                    [0, 16],
                    [-24, 0],
                    [24, 0],
                    [0, -24],
                    [0, 24],
                    [-16, -16],
                    [16, -16],
                    [-16, 16],
                    [16, 16],
                    [-32, 0],
                    [32, 0],
                    [0, -32],
                    [0, 32],
                    [-24, -24],
                    [24, -24],
                    [-24, 24],
                    [24, 24],
                    [-32, -32],
                    [32, -32],
                    [-32, 32],
                    [32, 32],
                    [-40, 0],
                    [40, 0],
                    [0, -40],
                    [0, 40],
                ];
                for [ox, oz] in offsets {
                    let alt = [goal[0] + ox, goal[1] + oz];
                    if alt[0] < EDGE
                        || alt[1] < EDGE
                        || alt[0] >= w.nx as i32 - EDGE
                        || alt[1] >= w.nz as i32 - EDGE
                    {
                        continue;
                    }
                    if probe
                        .geometry_pose(alt.map(Fx::from_int), self.drive.head, shape)
                        .refused()
                    {
                        continue;
                    }
                    let snap = [
                        ((alt[0] + cell / 2) / cell * cell).clamp(EDGE, w.nx as i32 - EDGE - 1),
                        ((alt[1] + cell / 2) / cell * cell).clamp(EDGE, w.nz as i32 - EDGE - 1),
                    ];
                    if !nav::vehicle::coarse::corridor_segment_clear(
                        w, rubble, shape, cfg, snap, alt,
                    ) {
                        continue;
                    }
                    if let Ok(alt_search) = nav::vehicle::coarse::Search::new(
                        [w.nx, w.nz],
                        shape,
                        origin,
                        alt,
                        cfg,
                    ) {
                        let alt_pending = std::sync::Arc::new(CoarsePending {
                            search: alt_search,
                            waited: pending.waited,
                        });
                        return self.walk_coarse(alt_pending, shape, w, rubble);
                    }
                }
                CoarseAdvance::Refused(None)
            }
            Some(Err(_)) => CoarseAdvance::Refused(None),
        }
    }
    /// Begin the oriented fine search toward `to` from where the hull
    /// stands: the start of every short order, and of a long one the
    /// whole-map planner refused.
    #[allow(clippy::too_many_arguments)]
    fn start_fine(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        prepared: Option<&PreparedGround<'_>>,
        completed: impl FnMut(&'static str),
    ) -> bool {
        self.start_fine_inner(w, to, b, others, rubble, prepared, true, completed)
    }
    #[allow(clippy::too_many_arguments)]
    fn start_fine_inner(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        prepared: Option<&PreparedGround<'_>>,
        allow_prefix: bool,
        mut completed: impl FnMut(&'static str),
    ) -> bool {
        let from = [self.pos[0], self.pos[2]];
        let shape = self.shape(b);
        let orig_to = to;
        // Never turn a rejected off-map order into a valid local waypoint, and
        // never place an artificial local horizon prefix onto blocked terrain/rubble
        // (matching the factory check in `local_goal`).
        let to = if allow_prefix && self.destination.is_some() {
            let cand = self.local_goal(to, b, others);
            if cand != to {
                if self.fine_unwalked {
                    cand
                } else {
                    let mut check =
                        nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
                    let pose =
                        check.geometry_pose(cand.map(Fx::from_int), self.drive.head, shape);
                    if pose.blocked != 0 || pose.tilt || pose.steep {
                        to
                    } else {
                        cand
                    }
                }
            } else {
                to
            }
        } else {
            to
        };
        if self.fine_unwalked {
            // Set up only: the goal ring, the direct sweep and the frontier
            // walk under the range's continuation shares from the next
            // motion phase (ADR-691). Nothing of the scene's work is spent
            // where the order is given.
            let mut ground = nav::vehicle::Probe::for_search(
                w,
                &self.yielding,
                nav::vehicle::Columns::default(),
            )
            .with_rubble(rubble)
            .with_underpass_ref_opt(self.underpass_ref);
            match nav::vehicle::Hunt::begin(
                &mut ground,
                shape,
                from,
                self.drive.head,
                to,
                self.search(w),
            ) {
                nav::vehicle::Hunting::Done(mut plan) => {
                    if plan.path.is_empty() && plan.nodes == 0 && to != orig_to {
                        return self.start_fine_inner(
                            w, orig_to, b, others, rubble, prepared, false, completed,
                        );
                    }
                    self.mark_entry(to, &mut plan);
                    self.take_plan(plan);
                    self.smooth_accepted_path(w, b, others, rubble);
                }
                nav::vehicle::Hunting::Open(hunt) => {
                    self.hunt = Some(std::sync::Arc::new(*hunt));
                    self.blocked = false;
                    // A pending query is not proof that invalidated ground
                    // is safe again. A checked plan/prefix releases the hold.
                    self.dry = false;
                }
            }
            completed("plan_fine");
            return !self.blocked;
        }
        self.walked_start = true;
        let half = shape.half.map(Fx::from_int);
        let blockers = self.local_blockers(from, shape, others);
        let own_clearance = if self.rigs.is_empty() {
            Fx::ZERO
        } else {
            self.root_clearance
        };
        let own_start = Obstacle {
            height: Fx::from_int(shape.height),
            clearance: own_clearance,
            moving: false,
            has_goal: false,
            wreck: false,
            pos: [from[0], self.pos[1], from[1]],
            head: if self.stable_hull_head() { 0 } else { self.drive.head },
            half,
        };
        let clear = |p: [Fx; 2], head: i32| {
            // Walkers keep a rotationally stable collision footprint so turning
            // beside a hull does not strand the local search.
            let head = if self.stable_hull_head() { 0 } else { head };
            let cand = Obstacle {
                height: Fx::from_int(shape.height),
                clearance: own_clearance,
                moving: false,
                has_goal: false,
                wreck: false,
                pos: [p[0], self.pos[1], p[1]],
                head,
                half,
            };
            self.hunt_pose_clear(&own_start, cand, &blockers)
        };
        // Prepared motion geometry already invalidated changed pages against
        // this tick's immutable sources. Share its exact column answers, not
        // its pose: route contacts can use a different approach margin.
        let columns = prepared
            .filter(|p| {
                std::ptr::eq(p.world, w)
                    && std::ptr::eq(p.rubble, rubble)
                    && p.probe.matches_yielding(&self.yielding)
            })
            .map(|p| p.probe.fork_route().take_columns())
            .unwrap_or_default();
        let mut ground = nav::vehicle::Probe::for_search(w, &self.yielding, columns)
            .with_rubble(rubble)
            .with_underpass_ref_opt(self.underpass_ref);
        let budget = self
            .navigation
            .search_nodes_per_tick
            .min(self.search_slice_limit)
            .max(1);
        let mut prepare = |request: nav::vehicle::StartSweep,
                           ground: &mut nav::vehicle::Probe<'_>| {
            use rayon::prelude::*;
            let shape = request.shape;
            let count_crush = request.count_crush;
            let samples = &request.samples;
            let prefix =
                ground.route_prefix_cost(shape, &samples[..4], count_crush, |p| request.prefix_open(p));
            if !request.prefix_open(&prefix) {
                return nav::vehicle::PreparedSweep {
                    poses: samples[..4].iter().copied().zip(prefix).collect(),
                    ..Default::default()
                };
            }
            let batches: Vec<_> = samples[4..]
                .par_chunks(4)
                .with_max_len(1)
                .map(|batch| {
                    let mut probe = ground.fork_route();
                    let answers = probe.route_samples_cost(shape, batch, count_crush);
                    let reads = [probe.scans, probe.samples];
                    (
                        batch.iter().copied().zip(answers).collect::<Vec<_>>(),
                        probe.take_columns(),
                        reads,
                    )
                })
                .collect();
            let mut poses: Vec<_> = samples[..4].iter().copied().zip(prefix).collect();
            let mut columns = None;
            let mut reads = [0u64; 2];
            for (answers, cache, work) in batches {
                poses.extend(answers);
                columns = Some(cache);
                for a in 0..2 {
                    reads[a] = reads[a].wrapping_add(work[a]);
                }
            }
            nav::vehicle::PreparedSweep {
                poses,
                columns,
                reads,
            }
        };
        let prepare: Option<&mut nav::vehicle::PrepareStart<'_>> =
            (shape.half.iter().all(|&n| n >= 40) && rayon::current_num_threads() >= 4)
                .then_some(&mut prepare);
        match nav::vehicle::Hunt::start_bounded_sweep_observed(
            &mut ground,
            shape,
            from,
            self.drive.head,
            to,
            self.search(w),
            &clear,
            budget,
            prepare,
            &mut completed,
        ) {
            nav::vehicle::Hunting::Done(mut plan) => {
                if plan.path.is_empty() && plan.nodes == 0 && to != orig_to {
                    return self.start_fine_inner(
                        w, orig_to, b, others, rubble, prepared, false, completed,
                    );
                }
                self.mark_entry(to, &mut plan);
                self.take_plan(plan);
                self.smooth_accepted_path(w, b, others, rubble);
            }
            nav::vehicle::Hunting::Open(hunt) => {
                // Starting consumed this tick's bounded share. Goal probes,
                // the direct sweep and frontier resume on the next tick.
                self.hunt = Some(std::sync::Arc::new(*hunt));
                self.blocked = false;
                self.dry = false;
            }
        }
        completed("plan_fine");
        !self.blocked
    }
    /// A global refusal or a live contact needs a local maneuver, not an
    /// exact oriented sweep across the entire map. Keep the real order and
    /// lead toward it by one local horizon; mark_entry keeps this a prefix.
    fn local_goal(&self, to: [i32; 2], body: &UnitBody, others: &[Obstacle]) -> [i32; 2] {
        // A moving hull already has a checked route to use while a pursuit
        // replacement is searched. Preserve that full replacement.
        if self.cursor < self.path.len() && !self.blocked {
            return to;
        }
        let from = [self.pos[0], self.pos[2]];
        let delta = [0, 1].map(|a| Fx::from_int(to[a]).sub(from[a]));
        let distance = delta[0].abs().max(delta[1].abs());
        let ring = 4 * self.navigation.cell_units;
        let horizon = self.navigation.global_min_distance.max(2 * ring);
        // The fine planner may move its target by a goal ring. Leave two
        // rings between the prefix and the real order so mark_entry cannot
        // mistake a snapped prefix for arrival at that order.
        if distance <= Fx::from_int(horizon + 2 * ring) {
            return to;
        }
        let fraction = Fx::from_int(horizon).div(distance);
        let point = [0, 1].map(|a| from[a].add(delta[a].mul(fraction)).to_int_trunc());
        let mut candidate = Obstacle::of(self, body);
        candidate.pos[0] = Fx::from_int(point[0]);
        candidate.pos[2] = Fx::from_int(point[1]);
        if !self.stable_hull_head() {
            let hx = candidate.half[0];
            let hz = candidate.half[1];
            let turn_r = hx
                .mul(hx)
                .add(hz.mul(hz))
                .sqrt()
                .add(Fx::from_int(
                    self.navigation.plan_margin + self.navigation.cell_units,
                ));
            candidate.half = [turn_r; 2];
        }
        // An artificial prefix inside a factory has no goal-ring endpoint:
        // repeating that search cannot ever find a way around the factory.
        // Keep the real order as this search's target instead. The frontier
        // still obeys the same node/work quotas and can report a trapped start.
        if others.iter().any(|o| !o.moving
            && candidate.overlaps_obstacle(o)
            && o.blocks_route(&candidate)) { to } else { point }
    }
    /// The planner's budget and rules for this hull. Its bounds are the
    /// world's, less a margin at the edge (ADR-315).
    fn search(&self, w: &World) -> nav::vehicle::Search {
        nav::vehicle::Search {
            cell: self.navigation.cell_units,
            min: [EDGE; 2],
            max: [w.nx as i32 - EDGE, w.nz as i32 - EDGE],
            nodes: self.navigation.search_nodes,
            crush_cost: if self.rigs.is_empty() {self.navigation.fell.cost_per_column} else {0},
            crush_cap: self.navigation.fell.cost_cap,
            margin: self.navigation.plan_margin,
            heuristic_pct: self.navigation.heuristic_pct,
        }
    }
    /// A search's answer becomes the hull's route.
    fn take_plan(&mut self, plan: nav::vehicle::Route) {
        // A search that ran the open set dry found the goal cut off in the
        // world as it is; the goal stays, since the world changes — a hull
        // moves, a tree falls, a crater fills — but the next try waits four
        // replan periods, not one (P-17). A goal with no cell to stand on
        // near it is refused without a search and retried as before.
        self.dry = plan.exhausted && plan.nodes > 0;
        self.blocked = plan.path.is_empty();
        self.needs_recovery = plan.stranded || self.dry;
        self.last_plan = [plan.nodes, plan.poses];
        self.last_probe = [plan.scans, plan.samples];
        self.partial_path = plan.partial || (self.damage_detour.is_some() && !plan.path.is_empty());
        self.path = plan.path;
        self.segment_proofs.clear();
        self.cursor = 0;
        self.unsmoothed_plan = false;
    }
    pub(super) fn can_retarget_in_stride(&self, to: [i32; 2]) -> bool {
        if !self.enabled
            || self.pilot.is_some()
            || self.cursor >= self.path.len()
            || self.blocked
            || self.escape_left != 0
            || self.needs_recovery
            || self.drive.vel <= Fx::ZERO
        {
            return false;
        }
        let travel = self.travel_direction();
        let dx = Fx::from_int(to[0]).sub(self.pos[0]);
        let dz = Fx::from_int(to[1]).sub(self.pos[2]);
        let dist_sq = Fx::dist_sq_wide(dx, dz);
        if dist_sq == 0 {
            return false;
        }
        let dot = travel[0].mul(dx).add(travel[1].mul(dz));
        if dot >= Fx::ZERO {
            true
        } else if self.leg_side_guard || self.rigs.len() >= 4 {
            dot.sq_u128().saturating_mul(2) <= dist_sq
        } else {
            dot.sq_u128().saturating_mul(16) <= dist_sq
        }
    }
    fn passing_way_clear(
        &self,
        w: &World,
        probe: &mut nav::vehicle::Probe<'_>,
        shape: nav::vehicle::Shape,
        cand_way: i32,
        original_way: i32,
        probe_dist: Fx,
    ) -> bool {
        if probe_dist <= Fx::ONE {
            return true;
        }
        let here = [self.pos[0], self.pos[2]];
        let cur_head = if self.leg_side_guard {
            self.drive.head
        } else {
            cand_way
        };
        let cur_pose = probe.geometry_pose(here, self.drive.head, shape);
        let dir = [angle::cos(cand_way), angle::sin(cand_way)];
        let mid_dist = probe_dist.mul(Fx::from_ratio(1, 2));
        let mid = [
            here[0].add(dir[0].mul(mid_dist)),
            here[1].add(dir[1].mul(mid_dist)),
        ];
        let end = [
            here[0].add(dir[0].mul(probe_dist)),
            here[1].add(dir[1].mul(probe_dist)),
        ];
        for pt in [mid, end] {
            let (px, pz) = (pt[0].to_int_trunc(), pt[1].to_int_trunc());
            if px < EDGE || pz < EDGE || px >= w.nx as i32 - EDGE || pz >= w.nz as i32 - EDGE {
                return false;
            }
        }
        let mid_pose = probe.geometry_pose(mid, cur_head, shape);
        if mid_pose.refused() {
            return false;
        }
        let end_pose = probe.geometry_pose(end, cur_head, shape);
        if end_pose.refused() {
            return false;
        }
        let policy_mid = TransitionPolicy::motor(shape, cur_pose.steep, true);
        if !TransitionProof::geometry(here, mid, cur_pose, mid_pose, shape, policy_mid).accepted() {
            return false;
        }
        let policy_end = TransitionPolicy::motor(shape, mid_pose.steep, true);
        if !TransitionProof::geometry(mid, end, mid_pose, end_pose, shape, policy_end).accepted() {
            return false;
        }
        if !self.rigs.is_empty() {
            let orig_dir = [angle::cos(original_way), angle::sin(original_way)];
            let orig_end = [
                here[0].add(orig_dir[0].mul(probe_dist)),
                here[1].add(orig_dir[1].mul(probe_dist)),
            ];
            let orig_pose = probe.geometry_pose(orig_end, self.drive.head, shape);
            let min_of = |p: &nav::vehicle::Pose| p.floors.iter().copied().fold(p.floors[0], Fx::min);
            let cur_min = min_of(&cur_pose);
            let orig_min = min_of(&orig_pose);
            let cand_min = min_of(&mid_pose).min(min_of(&end_pose));
            if cur_min.sub(cand_min) > Fx::from_int(5) && orig_min.sub(cand_min) > Fx::from_int(4) {
                return false;
            }
            let clamp_col = |pt: [Fx; 2]| {
                [
                    pt[0].to_int_trunc().clamp(0, w.nx as i32 - 1),
                    pt[1].to_int_trunc().clamp(0, w.nz as i32 - 1),
                ]
            };
            let [hx, hz] = clamp_col(here);
            let cur_fl = probe.floor(hx, hz);
            let [ox, oz] = clamp_col(orig_end);
            let orig_fl = probe.floor(ox, oz);
            let [mx, mz] = clamp_col(mid);
            let [ex, ez] = clamp_col(end);
            let cand_fl = probe.floor(ex, ez).min(probe.floor(mx, mz));
            if cur_fl - cand_fl > 5 && orig_fl - cand_fl > 4 {
                return false;
            }
            let lat_half = Fx::from_int(shape.half[1].max(shape.support[1]));
            let perp = [dir[1].neg(), dir[0]];
            let orig_perp = [orig_dir[1].neg(), orig_dir[0]];
            for sign in [Fx::ONE, Fx::ONE.neg()] {
                let c_edge = clamp_col([
                    end[0].add(perp[0].mul(lat_half).mul(sign)),
                    end[1].add(perp[1].mul(lat_half).mul(sign)),
                ]);
                let o_edge = clamp_col([
                    orig_end[0].add(orig_perp[0].mul(lat_half).mul(sign)),
                    orig_end[1].add(orig_perp[1].mul(lat_half).mul(sign)),
                ]);
                let c_efl = probe.floor(c_edge[0], c_edge[1]);
                let o_efl = probe.floor(o_edge[0], o_edge[1]);
                if cur_fl - c_efl > 5 && o_efl - c_efl > 4 {
                    return false;
                }
            }
        }
        true
    }
    fn passing_hull_clear(
        &self,
        b: &UnitBody,
        others: &[Obstacle],
        cand_way: i32,
        probe_dist: Fx,
        check_moving: bool,
    ) -> bool {
        if probe_dist <= Fx::ONE {
            return true;
        }
        let own = Obstacle::of(self, b);
        let mut cand = own;
        if !self.leg_side_guard {
            cand.head = cand_way;
        }
        let dir = [angle::cos(cand_way), angle::sin(cand_way)];
        let steps: &[Fx] = if probe_dist > Fx::from_int(20) {
            &[
                Fx::from_ratio(1, 4),
                Fx::from_ratio(1, 2),
                Fx::from_ratio(3, 4),
                Fx::ONE,
            ]
        } else {
            &[Fx::from_ratio(1, 2), Fx::ONE]
        };
        for &frac in steps {
            let d = probe_dist.mul(frac);
            cand.pos[0] = self.pos[0].add(dir[0].mul(d));
            cand.pos[2] = self.pos[2].add(dir[1].mul(d));
            if others
                .iter()
                .filter(|o| check_moving || !o.moving)
                .any(|o| hull_contact_blocks(&own, &cand, o))
            {
                return false;
            }
        }
        true
    }
    /// A route searched from `from` taken up by a hull that moved on while
    /// the search ran (ADR-462): a turn point near the search's start that
    /// the hull has already passed, being past it along the leg that
    /// leaves it, is skipped, so the hull does not turn back for it. Only
    /// those within the reach a search holds for: farther on, and the
    /// route's end, are followed as planned.
    fn take_up(&mut self, from: [Fx; 2]) {
        let here = [self.pos[0], self.pos[2]];
        if here == from {
            return;
        }
        let reach = Fx::from_int(self.navigation.retarget_units);
        let point = |p: [i32; 2]| p.map(Fx::from_int);
        while self.cursor + 1 < self.path.len() {
            let (turn, next) = (
                point(self.path[self.cursor]),
                point(self.path[self.cursor + 1]),
            );
            let near = [turn[0].sub(from[0]), turn[1].sub(from[1])];
            let passed = [here[0].sub(turn[0]), here[1].sub(turn[1])];
            let leg = [next[0].sub(turn[0]), next[1].sub(turn[1])];
            if Fx::dist_sq_wide(near[0], near[1]) > reach.sq_u128()
                || passed[0].mul(leg[0]).add(passed[1].mul(leg[1])) <= Fx::ZERO
            {
                break;
            }
            self.cursor += 1;
        }
    }
    /// A preview never replaces a usable path or leads back to its already
    /// traversed endpoint. The search stays alive and owns the real order.
    fn take_prefix(&mut self, prefix: nav::vehicle::Route, from: [Fx; 2]) {
        let Some(end) = prefix.path.last().copied() else {
            return;
        };
        let end = end.map(Fx::from_int);
        let here = [self.pos[0], self.pos[2]];
        let ahead = [0, 1].map(|a| end[a].sub(here[a]));
        let leg = [0, 1].map(|a| end[a].sub(from[a]));
        if ahead[0].mul(leg[0]).add(ahead[1].mul(leg[1])) <= Fx::ZERO {
            return;
        }
        self.take_plan(prefix);
        self.take_up(from);
    }
    /// A new goal for a hull already under way (ADR-462): it keeps driving
    /// its route while the new search runs, and takes the new route up
    /// from where it has got to. A hull with no route left, blocked or
    /// escaping is ordered as by [`Motion::move_to`].
    pub fn retarget(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) -> bool {
        self.retarget_observed(w, to, b, others, rubble, |_| {})
    }
    /// The same immediate pursuit order, with observations of route startup.
    /// Callbacks never enter the search inputs or determine its allowance.
    pub(super) fn retarget_observed(
        &mut self,
        w: &World,
        to: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        completed: impl FnMut(&'static str),
    ) -> bool {
        if self.keeps_move(w, to) {
            self.enabled = true;
            return true;
        }
        if self.cursor >= self.path.len() || self.blocked || self.escape_left > 0 {
            return self.move_to_observed(w, to, b, others, rubble, None, completed);
        }
        self.plan_to_observed(w, to, b, others, rubble, None, completed)
    }
    /// Whether a route search is still walking its frontier (ADR-306),
    /// fine or whole-map (ADR-680).
    pub fn searching(&self) -> bool {
        self.hunt.is_some() || self.coarse.is_some()
    }
    /// Whether a fine search is in flight: what continuation shares count.
    pub(super) fn hunting(&self) -> bool {
        self.hunt.is_some()
    }
    /// Whether the fine search in flight is still in its start: the goal
    /// ring or the direct sweep (ADR-691).
    #[cfg(test)]
    pub(super) fn starting(&self) -> bool {
        self.hunt.as_ref().is_some_and(|h| h.starting())
    }
    /// Ticks a whole-map search in flight has waited, if there is one.
    pub fn coarse_waited(&self) -> Option<u32> {
        self.coarse.as_ref().map(|c| c.waited)
    }
    /// The most one corridor test of the search in flight can cost.
    pub(super) fn coarse_max_test(&self) -> u64 {
        self.coarse.as_ref().map_or(0, |c| c.search.max_test())
    }
    /// Work the whole-map search in flight has spent, if there is one.
    pub fn coarse_work(&self) -> Option<u64> {
        self.coarse.as_ref().map(|c| c.search.spent())
    }
    /// The coarse work this hull may spend in the coming call (ADR-680);
    /// `None` runs a whole-map search to its end at once.
    pub fn allow_coarse(&mut self, budget: Option<u64>) {
        self.coarse_budget = budget;
        self.coarse_spent = 0;
        self.coarse_touched = false;
    }
    /// Coarse work spent since the allowance was last set.
    pub fn coarse_spent(&self) -> u64 {
        self.coarse_spent
    }
    #[inline]
    pub(super) fn coarse_touched(&self) -> bool {
        self.coarse_touched
    }
    /// Whether the coming call sets fine searches up without walking them
    /// (ADR-691); the range clears it after the call.
    pub fn defer_fine(&mut self, unwalked: bool) {
        self.fine_unwalked = unwalked;
        self.walked_start = false;
    }
    /// Whether a call since [`Motion::defer_fine`] walked a fine search's
    /// start in place.
    pub fn walked_start(&self) -> bool {
        self.walked_start
    }
    /// The range's continuation of a whole-map search in flight (ADR-680):
    /// note what changed in the world since the last tick, walk on with
    /// `budget`, and take the answer up. Returns the work spent. The
    /// first call of a tick counts the tick as waited; a second round of
    /// the range's leftover passes no changes and counts nothing.
    /// Successful paths only borrow frozen hulls for shortcut checks.
    /// Materialise an owned obstacle list at most once on fine fallback
    /// and never if the fallback is deferred (ADR-691).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn continue_coarse_in(
        &mut self,
        w: &World,
        b: &UnitBody,
        others: impl FnOnce() -> Vec<Obstacle>,
        rubble: &nav::vehicle::Rubble,
        tick: u32,
        changed: &nav::vehicle::Changed,
        budget: u64,
        first: bool,
        full_tick_budget: bool,
        hulls: RouteHulls<'_>,
    ) -> u64 {
        let Some(mut pending) = self.coarse.take() else {
            return 0;
        };
        std::sync::Arc::make_mut(&mut pending).search.note(changed);
        // As for the fine search (ADR-462): the search holds while the hull
        // drives on or brakes within `retarget_units` of where it began. An
        // escape, or a hull carried farther, drops it; the order stands and
        // asks again under the start allowance.
        let shape = self.shape(b);
        let from = pending.search.origin();
        let (dx, dz) = (self.pos[0].sub(from[0]), self.pos[2].sub(from[1]));
        let reach = Fx::from_int(self.navigation.retarget_units);
        if self.escape_left > 0
            || Fx::dist_sq_wide(dx, dz) > reach.sq_u128()
            || pending.search.shape().passability_key() != shape.passability_key()
        {
            self.next_plan = tick;
            return 0;
        }
        let to = pending.search.goal();
        self.allow_coarse(Some(budget));
        let result = self.walk_coarse(pending, shape, w, rubble);
        let spent = self.coarse_spent;
        self.allow_coarse(None);
        match result {
            CoarseAdvance::Pending if spent == 0 && budget > 0 && full_tick_budget => {
                // Its next atomic corridor test cannot fit even in an
                // otherwise empty tick. Keep the order and hand it to the
                // existing fine planner instead of overspending or waiting
                // forever. The range supplies this flag: its active budget
                // can differ from this motion's cloned navigation settings.
                self.coarse = None;
                self.hand_over(w, to, false, b, others, rubble);
            }
            CoarseAdvance::Pending if first => {
                if let Some(c) = &mut self.coarse {
                    let c = std::sync::Arc::make_mut(c);
                    c.waited = c.waited.saturating_add(1);
                }
            }
            CoarseAdvance::Pending => {}
            // The cadence of the next try is the one the request set: a
            // start in the hull's own step counted it from the start, an
            // order left it as it was, as with the one-call planner.
            CoarseAdvance::Planned(plan, from) => {
                self.take_plan(plan);
                self.take_up(from);
                self.smooth_corridor(w, b, rubble, hulls);
            }
            CoarseAdvance::Refused(entry) => {
                // A refusal hands the order to the fine planner, exactly as
                // the one-call planner did: in place while the range's
                // start allowance lasts, set up unwalked past it (ADR-691).
                // With no corridor out of the start, the fine planner
                // leads the hull to the lattice entry, not to the goal.
                if self.hand_over(w, entry.unwrap_or(to), entry.is_some(), b, others, rubble) {
                    self.next_plan = tick.saturating_add(self.replan);
                }
            }
        }
        spent
    }
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn continue_coarse(
        &mut self,
        w: &World,
        b: &UnitBody,
        others: impl FnOnce() -> Vec<Obstacle>,
        rubble: &nav::vehicle::Rubble,
        tick: u32,
        changed: &nav::vehicle::Changed,
        budget: u64,
        first: bool,
        full_tick_budget: bool,
    ) -> u64 {
        self.continue_coarse_in(
            w, b, others, rubble, tick, changed, budget, first, full_tick_budget, RouteHulls::default(),
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_coarse_round0(
        &mut self,
        w: &World,
        b: &UnitBody,
        rubble: &nav::vehicle::Rubble,
        tick: u32,
        changed: &nav::vehicle::Changed,
        budget: u64,
        full_tick_budget: bool,
        hulls: RouteHulls<'_>,
    ) -> PreparedCoarse {
        let Some(mut pending) = self.coarse.take() else {
            return PreparedCoarse::Done { spent: 0 };
        };
        std::sync::Arc::make_mut(&mut pending).search.note(changed);
        let shape = self.shape(b);
        let from = pending.search.origin();
        let (dx, dz) = (self.pos[0].sub(from[0]), self.pos[2].sub(from[1]));
        let reach = Fx::from_int(self.navigation.retarget_units);
        if self.escape_left > 0
            || Fx::dist_sq_wide(dx, dz) > reach.sq_u128()
            || pending.search.shape().passability_key() != shape.passability_key()
        {
            self.next_plan = tick;
            return PreparedCoarse::Done { spent: 0 };
        }
        let to = pending.search.goal();
        self.allow_coarse(Some(budget));
        let result = self.walk_coarse(pending, shape, w, rubble);
        let spent = self.coarse_spent;
        self.allow_coarse(None);
        match result {
            CoarseAdvance::Pending if spent == 0 && budget > 0 && full_tick_budget => {
                self.coarse = None;
                PreparedCoarse::HandOver {
                    spent,
                    to,
                    is_entry: false,
                    refused: false,
                }
            }
            CoarseAdvance::Pending => {
                if let Some(c) = &mut self.coarse {
                    let c = std::sync::Arc::make_mut(c);
                    c.waited = if c.waited == u32::MAX {
                        u32::MAX
                    } else {
                        c.waited + 1
                    };
                }
                PreparedCoarse::Done { spent }
            }
            CoarseAdvance::Planned(plan, from) => {
                self.take_plan(plan);
                self.take_up(from);
                self.smooth_corridor(w, b, rubble, hulls);
                PreparedCoarse::Done { spent }
            }
            CoarseAdvance::Refused(entry) => PreparedCoarse::HandOver {
                spent,
                to: entry.unwrap_or(to),
                is_entry: entry.is_some(),
                refused: true,
            },
        }
    }
    pub(super) fn commit_coarse_round0(
        &mut self,
        w: &World,
        b: &UnitBody,
        others: impl FnOnce() -> Vec<Obstacle>,
        rubble: &nav::vehicle::Rubble,
        tick: u32,
        outcome: PreparedCoarse,
    ) -> u64 {
        match outcome {
            PreparedCoarse::Done { spent } => spent,
            PreparedCoarse::HandOver {
                spent,
                to,
                is_entry,
                refused,
            } => {
                let direct = self.hand_over(w, to, is_entry, b, others, rubble);
                if refused && direct {
                    self.next_plan = tick.saturating_add(self.replan);
                }
                spent
            }
        }
    }
    #[inline]
    pub(super) fn restore_terrain_columns_from(&mut self, other: &mut Self) {
        self.terrain_columns = std::mem::take(&mut other.terrain_columns);
    }
    pub(super) fn recover_spec_ground<'a>(
        &mut self,
        spec: &mut PreparedWalkerStep,
        w: &'a World,
        rubble: &'a nav::vehicle::Rubble,
    ) -> Option<PreparedGround<'a>> {
        self.restore_terrain_columns_from(&mut spec.motion);
        let (position, head, shape, current) = spec.ground_meta?;
        let cols = std::mem::take(&mut self.terrain_columns);
        let probe = nav::vehicle::Probe::for_search(w, &self.yielding, cols)
            .with_rubble(rubble)
            .with_underpass_ref_opt(self.underpass_ref);
        Some(PreparedGround {
            world: w,
            rubble,
            position,
            head,
            shape,
            current,
            probe,
        })
    }
    /// A whole-map search passes its order to the fine planner (ADR-691):
    /// started in place, with the other hulls, unless the range set fine
    /// searches up unwalked for this call; then no hull list is built.
    fn hand_over(
        &mut self,
        w: &World,
        to: [i32; 2],
        is_entry: bool,
        b: &UnitBody,
        others: impl FnOnce() -> Vec<Obstacle>,
        rubble: &nav::vehicle::Rubble,
    ) -> bool {
        let others = if self.fine_unwalked {
            Vec::new()
        } else {
            others()
        };
        if is_entry && self.try_direct_entry(w, to, b, &others, rubble) {
            return true;
        }
        self.start_fine(w, to, b, &others, rubble, None, |_| {});
        self.try_unwedge_start(w, b, &others, rubble, is_entry.then_some(to));
        false
    }
    fn try_direct_entry(
        &mut self,
        w: &World,
        entry: [i32; 2],
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
    ) -> bool {
        if !self.leg_side_guard || self.fine_unwalked {
            return false;
        }
        let here = [self.pos[0], self.pos[2]];
        let here_i = here.map(Fx::to_int_trunc);
        let push = [
            entry[0] + (entry[0] - here_i[0]).signum() * 6,
            entry[1] + (entry[1] - here_i[1]).signum() * 6,
        ];
        let shape = self.shape(b);
        let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
        let cur = probe.geometry_pose(here, self.drive.head, shape);
        let own = Obstacle::of(self, b);
        for target in [push, entry] {
            if target[0] < EDGE
                || target[1] < EDGE
                || target[0] >= w.nx as i32 - EDGE
                || target[1] >= w.nz as i32 - EDGE
            {
                continue;
            }
            let end = target.map(Fx::from_int);
            let dx = end[0].sub(here[0]);
            let dz = end[1].sub(here[1]);
            let dist = dx.mul(dx).add(dz.mul(dz)).sqrt();
            if dist <= Fx::ONE || dist > Fx::from_int(84) {
                continue;
            }
            let way = angle::atan2(dz.raw(), dx.raw());
            let head = if self.leg_side_guard {
                self.drive.head
            } else {
                way
            };
            if !self.omnidirectional_walk()
                && !self.in_place_rotation_clear(&own, here, self.drive.head, head, others, true)
            {
                continue;
            }
            if probe.geometry_pose(end, head, shape).refused() {
                continue;
            }
            let steps = (dist.to_int_trunc() / 4).clamp(1, 22);
            let mut prev_pt = here;
            let mut prev_pose = cur;
            let mut clear = true;
            for s in 1..=steps {
                let frac = Fx::from_ratio(s, steps);
                let pt = [here[0].add(dx.mul(frac)), here[1].add(dz.mul(frac))];
                let pose = probe.geometry_pose(pt, head, shape);
                let belly_ok = pose.blocked == 0
                    || pose.blocked < prev_pose.blocked
                    || (pose.blocked == prev_pose.blocked
                        && probe.keeps_belly_contacts(
                            (prev_pt, head, prev_pose),
                            (pt, head, pose),
                            shape,
                        ));
                if !TransitionProof::geometry(
                    prev_pt,
                    pt,
                    prev_pose,
                    pose,
                    shape,
                    TransitionPolicy::motor(shape, prev_pose.steep, belly_ok),
                )
                .accepted()
                {
                    clear = false;
                    break;
                }
                let mut cand = own;
                cand.pos[0] = pt[0];
                cand.pos[2] = pt[1];
                if !self.leg_side_guard {
                    cand.head = head;
                }
                if others.iter().any(|o| hull_contact_blocks(&own, &cand, o)) {
                    clear = false;
                    break;
                }
                prev_pt = pt;
                prev_pose = pose;
            }
            if clear {
                self.path = vec![target];
                self.segment_proofs.clear();
                self.cursor = 0;
                self.partial_path = true;
                self.blocked = false;
                self.needs_recovery = false;
                self.dry = false;
                if self.omnidirectional_walk() {
                    self.escape = 0;
                }
                return true;
            }
        }
        false
    }
    fn try_unwedge_start(
        &mut self,
        w: &World,
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        preferred_entry: Option<[i32; 2]>,
    ) {
        self.try_unwedge_start_inner(w, b, others, rubble, preferred_entry, None, false, None);
    }
    #[allow(clippy::too_many_arguments)]
    fn try_unwedge_start_avoiding<'a>(
        &mut self,
        w: &'a World,
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &'a nav::vehicle::Rubble,
        preferred_entry: Option<[i32; 2]>,
        avoid_way: Option<i32>,
        ground: Option<&mut nav::vehicle::Probe<'a>>,
    ) {
        self.try_unwedge_start_inner(w, b, others, rubble, preferred_entry, avoid_way, false, ground);
    }
    #[allow(clippy::too_many_arguments)]
    fn try_unwedge_start_inner<'a>(
        &mut self,
        w: &'a World,
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &'a nav::vehicle::Rubble,
        preferred_entry: Option<[i32; 2]>,
        avoid_way: Option<i32>,
        before_scheduled_search: bool,
        ground: Option<&mut nav::vehicle::Probe<'a>>,
    ) {
        if self.rigs.is_empty()
            || (avoid_way.is_none() && !self.path.is_empty())
            || self.hunting()
            || self.fine_unwalked
        {
            return;
        }
        let shape = self.shape(b);
        let mut owned_probe = match ground {
            Some(_) => None,
            None => Some(nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref)),
        };
        let probe: &mut nav::vehicle::Probe<'_> = match ground {
            Some(p) => p,
            None => owned_probe.as_mut().unwrap(),
        };
        let here = [self.pos[0], self.pos[2]];
        let cur = probe.geometry_pose(here, self.drive.head, shape);
        // A walker can wait many ticks for its next search slot. A completed
        // block survives a save, unlike the last planner call's scratch result.
        // A route just cut by an edit has needs_recovery but no block yet.
        // Give it a fresh search before trying a sideways escape on clear ground.
        let stalled = self.needs_recovery && self.blocked;
        if before_scheduled_search && !cur.refused() && !stalled {
            return;
        }
        let stranded_start = self.needs_recovery || avoid_way.is_some();
        if cur.blocked == 0 && !stranded_start {
            return;
        }
        let here_i = here.map(Fx::to_int_trunc);
        let goal_ref = self.active_search_destination().unwrap_or(here_i);
        let mut cands: Vec<[i32; 2]> = Vec::with_capacity(64);
        if let Some(e) = preferred_entry {
            cands.push(e);
        }
        let dirs = [
            [-1, 0],
            [1, 0],
            [0, -1],
            [0, 1],
            [-1, -1],
            [1, -1],
            [-1, 1],
            [1, 1],
        ];
        let radii: &[i32] = if avoid_way.is_some() {
            &[28, 40, 56, 76, 100]
        } else {
            &[16, 24, 36, 48, 64, 80, 104]
        };
        let tx = i64::from(goal_ref[0] - here_i[0]);
        let tz = i64::from(goal_ref[1] - here_i[1]);
        let tlen = ((tx * tx + tz * tz) as u64).isqrt().max(1) as i64;
        let ahead_pt = [
            (i64::from(here_i[0]) + tx * 32 / tlen)
                .clamp(EDGE as i64, w.nx as i64 - EDGE as i64 - 1) as i32,
            (i64::from(here_i[1]) + tz * 32 / tlen)
                .clamp(EDGE as i64, w.nz as i64 - EDGE as i64 - 1) as i32,
        ];
        let goal_way = angle::atan2(tz << 16, tx << 16);
        let direct_ahead_refused = tlen > 36
            && probe
                .geometry_pose(ahead_pt.map(Fx::from_int), goal_way, shape)
                .refused();
        // Signed lateral offset from the `here -> goal_ref` axis relative to `goal_ref`:
        // when skirting a wide pit/wall, candidates must keep expanding laterally past
        // the obstacle lip rather than pulling back toward the blocked centerline.
        let origin_ref = [
            self.recovery_origin[0].to_int_trunc(),
            self.recovery_origin[1].to_int_trunc(),
        ];
        let ox = i64::from(goal_ref[0] - origin_ref[0]);
        let oz = i64::from(goal_ref[1] - origin_ref[1]);
        let cross_here = i64::from(here_i[0] - goal_ref[0]) * oz
            - i64::from(here_i[1] - goal_ref[1]) * ox;
        for (ri, &r) in radii.iter().enumerate() {
            let ring_pts: [[i32; 2]; 8] =
                dirs.map(|[dx, dz]| [here_i[0] + dx * r, here_i[1] + dz * r]);
            if direct_ahead_refused {
                let mut scored: Vec<((bool, bool, usize, i64), [i32; 2])> =
                    Vec::with_capacity(8);
                for p in ring_pts {
                    let gx = i64::from(goal_ref[0] - p[0]);
                    let gz = i64::from(goal_ref[1] - p[1]);
                    let glen = ((gx * gx + gz * gz) as u64).isqrt().max(1) as i64;
                    let fwd = [
                        (i64::from(p[0]) + gx * 36 / glen)
                            .clamp(EDGE as i64, w.nx as i64 - EDGE as i64 - 1)
                            as i32,
                        (i64::from(p[1]) + gz * 36 / glen)
                            .clamp(EDGE as i64, w.nz as i64 - EDGE as i64 - 1)
                            as i32,
                    ];
                    let p_way = angle::atan2(gz << 16, gx << 16);
                    let fwd_blocked = glen > 40
                        && probe
                            .geometry_pose(fwd.map(Fx::from_int), p_way, shape)
                            .refused();
                    let cross_p =
                        i64::from(p[0] - goal_ref[0]) * oz - i64::from(p[1] - goal_ref[1]) * ox;
                    let backtracks_skirt = cross_here.abs() > 8 * (ox.abs() + oz.abs()).max(1)
                        && (cross_p.signum() != cross_here.signum()
                            || cross_p.abs() < cross_here.abs());
                    scored.push(((fwd_blocked, backtracks_skirt, ri, gx * gx + gz * gz), p));
                }
                scored.sort_by_key(|&(k, _)| k);
                cands.extend(scored.into_iter().map(|(_, p)| p));
            } else {
                let mut ring_pts = ring_pts;
                ring_pts.sort_by_key(|p| {
                    let gx = i64::from(p[0] - goal_ref[0]);
                    let gz = i64::from(p[1] - goal_ref[1]);
                    gx * gx + gz * gz
                });
                cands.extend_from_slice(&ring_pts);
            }
        }
        if direct_ahead_refused {
            // Promote any outer-ring candidate that already sees clear ground past
            // the pit rim ahead of inner-ring candidates still facing the pit wall.
            cands.sort_by_key(|&p| {
                let gx = i64::from(goal_ref[0] - p[0]);
                let gz = i64::from(goal_ref[1] - p[1]);
                let glen = ((gx * gx + gz * gz) as u64).isqrt().max(1) as i64;
                let fwd = [
                    (i64::from(p[0]) + gx * 36 / glen)
                        .clamp(EDGE as i64, w.nx as i64 - EDGE as i64 - 1)
                        as i32,
                    (i64::from(p[1]) + gz * 36 / glen)
                        .clamp(EDGE as i64, w.nz as i64 - EDGE as i64 - 1)
                        as i32,
                ];
                let p_way = angle::atan2(gz << 16, gx << 16);
                glen > 40
                    && probe
                        .geometry_pose(fwd.map(Fx::from_int), p_way, shape)
                        .refused()
            });
        }
        let own = Obstacle::of(self, b);
        'cand: for entry in &cands {
            let entry = *entry;
            if entry[0] < EDGE
                || entry[1] < EDGE
                || entry[0] >= w.nx as i32 - EDGE
                || entry[1] >= w.nz as i32 - EDGE
            {
                continue;
            }
            let end = [
                if self.omnidirectional_walk() && entry[0] == here_i[0] {
                    here[0]
                } else {
                    Fx::from_int(entry[0])
                },
                if self.omnidirectional_walk() && entry[1] == here_i[1] {
                    here[1]
                } else {
                    Fx::from_int(entry[1])
                },
            ];
            let way = angle::atan2(end[1].sub(here[1]).raw(), end[0].sub(here[0]).raw());
            if let Some(bad_way) = avoid_way {
                if angle::diff(way, bad_way).abs() < angle::FULL / 6 {
                    continue;
                }
            }
            let head = if self.omnidirectional_walk() {
                self.drive.head
            } else {
                way
            };
            let end_pose = probe.geometry_pose(end, head, shape);
            if avoid_way.is_some() {
                if end_pose.tilt || end_pose.blocked > cur.blocked {
                    continue;
                }
            } else {
                if end_pose.refused() {
                    continue;
                }
                if probe
                    .geometry_pose(end, angle::norm(head + angle::FULL / 8), shape)
                    .refused()
                {
                    continue;
                }
            }
            let mid = [
                here[0].add(end[0]).mul(Fx::from_ratio(1, 2)),
                here[1].add(end[1]).mul(Fx::from_ratio(1, 2)),
            ];
            let mid_pose = probe.geometry_pose(mid, head, shape);
            if mid_pose.tilt || mid_pose.blocked > cur.blocked {
                continue;
            }
            let delta = [end[0].sub(here[0]), end[1].sub(here[1])];
            let dist = delta[0].mul(delta[0]).add(delta[1].mul(delta[1])).sqrt();
            if dist <= Fx::ONE {
                continue;
            }
            let step_d = Fx::from_int(4).min(dist);
            let first = [
                here[0].add(delta[0].mul(step_d).div(dist)),
                here[1].add(delta[1].mul(step_d).div(dist)),
            ];
            let first_pose = probe.geometry_pose(first, head, shape);
            if avoid_way.is_none() {
                let first_clear = first_pose.blocked == 0
                    || first_pose.blocked < cur.blocked
                    || (first_pose.blocked == cur.blocked
                        && probe.keeps_belly_contacts(
                            (here, self.drive.head, cur),
                            (first, head, first_pose),
                            shape,
                        ));
                if !first_clear {
                    continue;
                }
            }
            if avoid_way.is_some() {
                let start_pose = if self.omnidirectional_walk() {
                    cur
                } else {
                    let turned = probe.geometry_pose(here, head, shape);
                    if turned.tilt || turned.blocked > cur.blocked {
                        continue;
                    }
                    turned
                };
                let min_fl = |p: &nav::vehicle::Pose| {
                    p.floors.iter().copied().fold(p.floors[0], Fx::min)
                };
                let cur_min = min_fl(&start_pose);
                let mut prev_pt = here;
                let mut prev_p = start_pose;
                for step_k in 1..=6 {
                    let t_k = Fx::from_ratio(step_k, 6);
                    let pt_k = [
                        here[0].add(delta[0].mul(t_k)),
                        here[1].add(delta[1].mul(t_k)),
                    ];
                    let pose_k = probe.geometry_pose(pt_k, head, shape);
                    if pose_k.tilt
                        || pose_k.blocked > cur.blocked
                        || cur_min.sub(min_fl(&pose_k)) > Fx::from_int(22)
                        || !TransitionProof::geometry(
                            prev_pt,
                            pt_k,
                            prev_p,
                            pose_k,
                            shape,
                            TransitionPolicy::motor(shape, prev_p.steep, true)
                                .unbounded_grade_exit(),
                        )
                        .accepted()
                    {
                        continue 'cand;
                    }
                    prev_pt = pt_k;
                    prev_p = pose_k;
                }
            } else {
                if !TransitionProof::geometry(
                    here,
                    first,
                    cur,
                    first_pose,
                    shape,
                    TransitionPolicy::motor(shape, cur.steep, true),
                )
                .accepted()
                {
                    continue;
                }
                if cur.blocked == 0
                    && !steering::walker_corridor_poses_clear_with_probe(
                        probe,
                        shape,
                        here,
                        end,
                        None,
                        self.drive.head,
                        head,
                        6,
                    )
                {
                    continue;
                }
            }
            if !self.omnidirectional_walk()
                && !self.in_place_rotation_clear(&own, here, self.drive.head, head, others, true)
            {
                continue 'cand;
            }
            for check_pt in [first, mid, end] {
                let mut cand = own;
                cand.pos[0] = check_pt[0];
                cand.pos[2] = check_pt[1];
                if !self.stable_hull_head() {
                    cand.head = head;
                }
                if others.iter().any(|o| hull_contact_blocks(&own, &cand, o)) {
                    continue 'cand;
                }
            }
            self.path = vec![entry];
            self.segment_proofs.clear();
            self.cursor = 0;
            self.partial_path = true;
            self.blocked = false;
            self.needs_recovery = false;
            self.dry = false;
            if self.omnidirectional_walk() {
                self.escape = 0;
            }
            return;
        }
        if cur.blocked == 0 {
            return;
        }
        let mut best_hop: Option<(usize, i64, [i32; 2])> = None;
        for r in [16, 24, 36, 48] {
            for [dx, dz] in dirs {
                let entry = [here_i[0] + dx * r, here_i[1] + dz * r];
                if entry[0] < EDGE
                    || entry[1] < EDGE
                    || entry[0] >= w.nx as i32 - EDGE
                    || entry[1] >= w.nz as i32 - EDGE
                {
                    continue;
                }
                let end = [
                    if dx == 0 { here[0] } else { Fx::from_int(entry[0]) },
                    if dz == 0 { here[1] } else { Fx::from_int(entry[1]) },
                ];
                let way = angle::atan2(end[1].sub(here[1]).raw(), end[0].sub(here[0]).raw());
                let head = if self.omnidirectional_walk() {
                    self.drive.head
                } else {
                    way
                };
                let end_pose = probe.geometry_pose(end, head, shape);
                if end_pose.steep || end_pose.tilt || end_pose.blocked >= cur.blocked {
                    continue;
                }
                let delta = [end[0].sub(here[0]), end[1].sub(here[1])];
                let dist = delta[0].mul(delta[0]).add(delta[1].mul(delta[1])).sqrt();
                if dist <= Fx::ONE {
                    continue;
                }
                let step_d = Fx::from_int(4).min(dist);
                let first = [
                    here[0].add(delta[0].mul(step_d).div(dist)),
                    here[1].add(delta[1].mul(step_d).div(dist)),
                ];
                let first_pose = probe.geometry_pose(first, head, shape);
                let first_clear = first_pose.blocked < cur.blocked
                    || (first_pose.blocked == cur.blocked
                        && probe.keeps_belly_contacts(
                            (here, self.drive.head, cur),
                            (first, head, first_pose),
                            shape,
                        ));
                if !first_clear || end_pose.blocked > first_pose.blocked {
                    continue;
                }
                if !TransitionProof::geometry(
                    here,
                    first,
                    cur,
                    first_pose,
                    shape,
                    TransitionPolicy::motor(shape, cur.steep, true),
                )
                .accepted()
                    || !TransitionProof::geometry(
                        first,
                        end,
                        first_pose,
                        end_pose,
                        shape,
                        TransitionPolicy::motor(shape, first_pose.steep, true),
                    )
                    .accepted()
                {
                    continue;
                }
                if !self.omnidirectional_walk()
                    && !self.in_place_rotation_clear(
                        &own,
                        here,
                        self.drive.head,
                        head,
                        others,
                        true,
                    )
                {
                    continue;
                }
                let mut cand = own;
                cand.pos[0] = first[0];
                cand.pos[2] = first[1];
                if !self.stable_hull_head() {
                    cand.head = head;
                }
                if others.iter().any(|o| hull_contact_blocks(&own, &cand, o)) {
                    continue;
                }
                cand.pos[0] = end[0];
                cand.pos[2] = end[1];
                if others.iter().any(|o| hull_contact_blocks(&own, &cand, o)) {
                    continue;
                }
                let gx = i64::from(entry[0] - goal_ref[0]);
                let gz = i64::from(entry[1] - goal_ref[1]);
                let key = (end_pose.blocked, gx * gx + gz * gz);
                if best_hop.is_none_or(|(b_blk, b_d, _)| key < (b_blk, b_d)) {
                    best_hop = Some((key.0, key.1, entry));
                }
            }
        }
        if let Some((_, _, entry)) = best_hop {
            self.path = vec![entry];
            self.segment_proofs.clear();
            self.cursor = 0;
            self.partial_path = true;
            self.blocked = false;
            self.needs_recovery = false;
            self.dry = false;
            if self.omnidirectional_walk() {
                self.escape = 0;
            }
        }
    }
    /// The whole-map search in flight as bytes (ADR-680), for the range's
    /// snapshot section; nothing when there is none.
    pub(super) fn save_coarse(&self, b: &mut Blob) {
        if let Some(c) = &self.coarse {
            b.u32(c.waited);
            c.search.save(b);
        }
    }
    fn valid_coarse_goal(&self, goal: [i32; 2]) -> bool {
        let Some(dest) = self.active_search_destination() else {
            return false;
        };
        if goal == dest {
            return true;
        }
        if self.rigs.is_empty() {
            return false;
        }
        let d = [goal[0] - dest[0], goal[1] - dest[1]];
        matches!(
            d,
            [-16, 0]
                | [16, 0]
                | [0, -16]
                | [0, 16]
                | [-24, 0]
                | [24, 0]
                | [0, -24]
                | [0, 24]
                | [-16, -16]
                | [16, -16]
                | [-16, 16]
                | [16, 16]
                | [-32, 0]
                | [32, 0]
                | [0, -32]
                | [0, 32]
                | [-24, -24]
                | [24, -24]
                | [-24, 24]
                | [24, 24]
                | [-32, -32]
                | [32, -32]
                | [-32, 32]
                | [32, 32]
                | [-40, 0]
                | [40, 0]
                | [0, -40]
                | [0, 40]
                | [-48, 0]
                | [48, 0]
                | [0, -48]
                | [0, 48]
        )
    }
    /// Read a whole-map search in flight back; `false` when the bytes do
    /// not describe one this hull could own.
    pub(super) fn load_coarse(&mut self, s: &mut Scan, size: [u32; 2]) -> bool {
        let waited = s.u32();
        let Some(mut search) = nav::vehicle::coarse::Search::load_with_surface(s, size, self.terrain_detail, self.rigs.is_empty()) else {
            return false;
        };
        search.set_grade_slack(Fx::from_ratio(
            self.navigation.grade_exit_slack_mm,
            voxel::unit::WORLD_MM as i32,
        ));
        search.set_underpass_ref(self.underpass_ref);
        if !self.enabled || !self.valid_coarse_goal(search.goal()) {
            return false;
        }
        self.coarse = Some(std::sync::Arc::new(CoarsePending { search, waited }));
        true
    }
    fn has_recovery_goal(&self) -> bool {
        // A refused manoeuvre drops its path prefix before trying the
        // other gear. Preserve that finite sequence even for a waypoint
        // without a long-term destination. An explicit stop clears it.
        self.escape > 0 || self.destination.is_some() || self.cursor < self.path.len()
    }
    /// A refused route owns the hull until its bounded escape sequence ends.
    /// Changing the goal meanwhile resets the attempt counter and prevents
    /// the unit from ever finishing a manoeuvre on difficult terrain.
    pub fn recovering(&self) -> bool {
        self.escape_left > 0 || (self.blocked && self.escape < ESCAPES && self.has_recovery_goal())
    }
    /// Diagnostic state for movement traces: attempts begun and ticks left
    /// in the current manoeuvre.
    pub fn recovery_state(&self) -> [u32; 2] {
        [self.escape, self.escape_left]
    }
    /// Cells the search in flight has expanded so far; zero when none is
    /// in flight or when it has not walked yet (ADR-314).
    pub fn frontier_nodes(&self) -> u32 {
        self.hunt.as_ref().map_or(0, |h| h.nodes())
    }
    /// Nodes expanded and poses probed by the fine search in flight, if
    /// there is one; both zero for one set up unwalked (ADR-691).
    pub fn fine_work(&self) -> Option<[u32; 2]> {
        self.hunt.as_ref().map(|h| [h.nodes(), h.poses()])
    }
    #[cfg(test)]
    pub(crate) fn route_wait_evidence(&self)->(bool,u32,bool,bool) {
        (self.needs_recovery,self.blocked_ticks,self.dry,self.hunt.as_ref().is_some_and(|h|h.starting()))
    }
    #[cfg(test)]
    pub(super) fn seed_recovery_for_test(
        &mut self,
        escape: u32,
        use_recovery_ticks: bool,
        needs_recovery: bool,
        next_plan: u32,
    ) {
        self.escape = escape;
        self.escape_left = 0;
        if use_recovery_ticks {
            self.blocked_ticks = self.navigation.recovery_ticks;
        }
        self.needs_recovery = needs_recovery;
        self.next_plan = next_plan;
    }
    /// One tick's worth of the search in flight, if there is one. A world
    /// that changed under it drops what it scanned, not the search.
    #[allow(clippy::too_many_arguments)]
    fn hunt_step(
        &mut self,
        w: &World,
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        tick: u32,
        changed: &nav::vehicle::Changed,
        detail: impl Fn(&'static str),
        sweep_detail: impl Fn(usize, bool) + Sync,
    ) {
        let Some(hunt) = self.hunt.take() else {
            return;
        };
        let blockers = self.local_blockers(hunt.origin(), self.shape(b), others);
        let result = self.advance_hunt_mode::<true>(
            hunt,
            w,
            b,
            &blockers,
            rubble,
            changed,
            None,
            detail,
            sweep_detail,
        );
        self.apply_hunt(result, tick);
        if self.unsmoothed_plan {
            self.smooth_accepted_path(w, b, others, rubble);
        }
    }
    /// Pure continuation over owned search scratch and immutable surroundings.
    /// Both speculative and serial paths use the same calculation and commit.
    #[allow(clippy::too_many_arguments)]
    fn advance_hunt_mode<const LOCAL: bool>(
        &self,
        mut hunt_arc: std::sync::Arc<nav::vehicle::Hunt>,
        w: &World,
        b: &UnitBody,
        blockers: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        changed: &nav::vehicle::Changed,
        checked: Option<&std::cell::RefCell<Vec<HuntClearance>>>,
        detail: impl Fn(&'static str),
        sweep_detail: impl Fn(usize, bool) + Sync,
    ) -> HuntAdvance {
        let shape_now = self.shape(b);
        if hunt_arc.shape().passability_key() != shape_now.passability_key() {
            return HuntAdvance::Restart;
        }
        let allow_prefix = self.omnidirectional_walk() || self.escape == 0;
        let slice = self
            .resume_budget
            .unwrap_or(self.navigation.search_nodes_per_tick);
        if slice == 0 {
            // Changes must still invalidate cached terrain during a skipped slice.
            detail("route_forget_begin");
            let hunt = std::sync::Arc::make_mut(&mut hunt_arc);
            hunt.set_underpass_ref(self.underpass_ref);
            hunt.forget(changed);
            detail("route_forget_end");
            return HuntAdvance::Pending(hunt_arc, allow_prefix);
        }
        if !hunt_arc.starts_at([self.pos[0], self.pos[2]], self.drive.head) {
            // A hull driving on its route or braking while the new search
            // runs moves by design: the search holds while the hull is
            // within `retarget_units` of where it began, and the new route
            // is taken up from where it has got to (ADR-462). Restarting at
            // every displacement dropped a search sliced over ticks on
            // each tick of a braking hull: a start on every tick of the
            // braking and a full stop for every new goal of a pursuit. An
            // escape manoeuvre, or a hull carried further, still starts
            // over: retain the order and restart through the normal shared
            // allowance after the escape.
            let from = hunt_arc.origin();
            let (dx, dz) = (self.pos[0].sub(from[0]), self.pos[2].sub(from[1]));
            let reach = Fx::from_int(self.navigation.retarget_units);
            let cell_r = Fx::from_int(self.navigation.cell_units);
            let stale_blocked_prefix = !self.rigs.is_empty()
                && self.blocked
                && self.blocked_ticks >= self.navigation.recovery_ticks.saturating_mul(6).max(48)
                && Fx::dist_sq_wide(dx, dz) >= cell_r.sq_u128();
            if self.escape_left > 0
                || stale_blocked_prefix
                || Fx::dist_sq_wide(dx, dz) > reach.sq_u128()
            {
                return HuntAdvance::Restart;
            }
        }
        detail("route_forget_begin");
        let hunt = std::sync::Arc::make_mut(&mut hunt_arc);
        hunt.set_underpass_ref(self.underpass_ref);
        hunt.forget(changed);
        detail("route_forget_end");
        let half = shape_now.half.map(Fx::from_int);
        let own_clearance = if self.rigs.is_empty() {
            Fx::ZERO
        } else {
            self.root_clearance
        };
        let clearance_head = self.stable_hull_head().then_some(0);
        let hunt_origin = hunt.origin();
        let own_start = Obstacle {
            height: Fx::from_int(shape_now.height),
            clearance: own_clearance,
            moving: false,
            has_goal: false,
            wreck: false,
            pos: [hunt_origin[0], self.pos[1], hunt_origin[1]],
            head: clearance_head.unwrap_or(self.drive.head),
            half,
        };
        let is_clear = |p: [Fx; 2], head: i32| {
            let head = clearance_head.unwrap_or(head);
            let cand = Obstacle {
                height: Fx::from_int(shape_now.height),
                clearance: own_clearance,
                moving: false,
                has_goal: false,
                wreck: false,
                pos: [p[0], self.pos[1], p[1]],
                head,
                half,
            };
            self.hunt_pose_clear(&own_start, cand, blockers)
        };
        let clear = |p: [Fx; 2], head: i32| {
            let head = clearance_head.unwrap_or(head);
            let answer = is_clear(p, head);
            if let Some(checked) = checked {
                checked.borrow_mut().push(HuntClearance {
                    position: p,
                    head,
                    clear: answer,
                });
            }
            answer
        };
        detail("route_query_begin");
        let prepared = if (LOCAL || checked.is_none() && blockers.is_empty())
            && self.shape(b).half.iter().all(|&n| n >= 40)
            && rayon::current_thread_index().is_some()
            && rayon::current_num_threads() >= 4
        {
            hunt.sweep_samples(slice)
                // Nearby hulls are immutable for this speculative continuation.
                // A blocked prefix would discard the wide terrain preparation;
                // test it without recording callbacks ahead of the actual search.
                .filter(|(_, samples)| {
                    blockers.is_empty() || samples[..4].iter().all(|&(p, head)| is_clear(p, head))
                })
                .map(|(shape, samples)| {
                    use rayon::prelude::*;
                    let count_crush = hunt.counts_crush();
                    let mut seed = hunt.sweep_probe(w, rubble);
                    let prefix = seed
                        .route_prefix_cost(shape, &samples[..4], count_crush, |p| {
                            hunt.sweep_prefix_open(p)
                        });
                    if !hunt.sweep_prefix_open(&prefix) {
                        return nav::vehicle::PreparedSweep {
                            poses: samples[..4].iter().copied().zip(prefix).collect(),
                            reads: [seed.scans, seed.samples],
                            columns: Some(seed.take_columns()),
                        };
                    }
                    let poses: Vec<_> = samples[4..]
                        .par_chunks(8)
                        .enumerate()
                        .with_max_len(1)
                        .map(|(id, batch)| {
                            sweep_detail(id, true);
                            let mut ground = seed.fork_route();
                            let poses = ground.route_samples_cost(shape, batch, count_crush);
                            let reads = [ground.scans, ground.samples];
                            let columns = ground.take_columns();
                            sweep_detail(id, false);
                            (poses, columns, reads)
                        })
                        .collect();
                    let mut answers = Vec::with_capacity(samples.len());
                    answers.extend(prefix);
                    let mut reads = [seed.scans, seed.samples];
                    let mut columns = None;
                    for (poses, cache, work) in poses {
                        answers.extend(poses);
                        columns = Some(cache);
                        for a in 0..2 {
                            reads[a] = reads[a].wrapping_add(work[a]);
                        }
                    }
                    nav::vehicle::PreparedSweep {
                        poses: samples.into_iter().zip(answers).collect(),
                        columns,
                        reads,
                    }
                })
                .unwrap_or_default()
        } else {
            nav::vehicle::PreparedSweep::default()
        };
        let plan = hunt.advance_in_prepared(w, rubble, &clear, slice, prepared);
        detail("route_query_end");
        match plan {
            Some(mut plan) => {
                let goal = hunt.goal();
                let origin = hunt.origin();
                self.mark_entry(goal, &mut plan);
                HuntAdvance::Planned(plan, origin)
            }
            None => HuntAdvance::Pending(hunt_arc, allow_prefix),
        }
    }
    /// A route to a lattice entry (ADR-691) is a prefix of the order: the
    /// hull keeps its destination and asks for the rest on arriving. A
    /// search's goal lies within its goal ring, four cells, of the order's
    /// destination unless it leads to an entry instead.
    fn mark_entry(&self, goal: [i32; 2], plan: &mut nav::vehicle::Route) {
        let ring = 4 * self.navigation.cell_units;
        if !plan.path.is_empty()
            && self
                .destination
                .is_some_and(|d| (0..2).any(|a| (goal[a] - d[a]).abs() > ring))
        {
            plan.partial = true;
        }
    }
    fn apply_hunt(&mut self, result: HuntAdvance, tick: u32) {
        match result {
            HuntAdvance::Planned(plan, from) => {
                self.hunt = None;
                // The cadence of the next try counts from the answer, not
                // from the question (ADR-306).
                self.take_plan(plan);
                self.take_up(from);
                self.unsmoothed_plan = !self.path.is_empty();
                self.next_plan = tick.saturating_add(self.replan_after_search());
            }
            HuntAdvance::Pending(hunt, allow_prefix) => {
                if self.path.is_empty() && allow_prefix {
                    if let Some(prefix) = hunt.prefix_route() {
                        self.take_prefix(prefix, hunt.origin());
                    }
                }
                self.hunt = Some(hunt);
            }
            HuntAdvance::Restart => {
                self.hunt = None;
                self.next_plan = tick;
            }
        }
    }
    #[cfg(test)]
    pub(super) fn prepare_local_hunt(
        &self,
        w: &World,
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        changed: &nav::vehicle::Changed,
    ) -> Option<PreparedLocalHunt> {
        self.prepare_local_hunt_observed(w, b, others, rubble, changed, |_| {})
    }
    /// Test after terrain continuation: it may already have completed the
    /// search. Inactive actors need no neighbour snapshot allocation.
    pub(super) fn needs_local_hunt(&self) -> bool {
        self.enabled
            && !self.prepared_hunt
            && self.resume_budget != Some(0)
            && self.hunt.is_some()
    }
    #[cfg(test)]
    pub(super) fn prepare_local_hunt_observed(
        &self,
        w: &World,
        b: &UnitBody,
        others: &[Obstacle],
        rubble: &nav::vehicle::Rubble,
        changed: &nav::vehicle::Changed,
        detail: impl Fn(&'static str),
    ) -> Option<PreparedLocalHunt> {
        self.prepare_local_hunt_tasks_iter(
            w,
            b,
            others.iter().copied(),
            rubble,
            changed,
            detail,
            |_, _| {},
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_local_hunt_tasks_iter(
        &self,
        w: &World,
        b: &UnitBody,
        others: impl Iterator<Item = Obstacle>,
        rubble: &nav::vehicle::Rubble,
        changed: &nav::vehicle::Changed,
        detail: impl Fn(&'static str),
        sweep_detail: impl Fn(usize, bool) + Sync,
    ) -> Option<PreparedLocalHunt> {
        if !self.needs_local_hunt() {
            return None;
        }
        let hunt = self.hunt.as_ref()?;
        let origin = hunt.origin();
        let shape = self.shape(b);
        let blockers = self.local_blockers_iter(origin, shape, others);
        let checked = std::cell::RefCell::new(Vec::new());
        // Only the budgeted continuation's callback reads are retained. The
        // recorder is local to this worker; serial searches do not allocate it.
        detail("local_clone_begin");
        let candidate = std::sync::Arc::clone(hunt);
        detail("local_clone_end");
        detail("local_advance_begin");
        let result = self.advance_hunt_mode::<true>(
            candidate,
            w,
            b,
            &blockers,
            rubble,
            changed,
            Some(&checked),
            &detail,
            sweep_detail,
        );
        detail("local_advance_end");
        Some(PreparedLocalHunt {
            origin,
            shape,
            blockers,
            checked: checked.into_inner(),
            result,
        })
    }
    /// Later actors observe earlier accepted positions. A moved blocker is
    /// harmless if every queried pose still has the same clearance answer.
    pub(super) fn accept_local_hunt(
        &mut self,
        prepared: PreparedLocalHunt,
        b: &UnitBody,
        others: &[Obstacle],
        tick: u32,
    ) -> bool {
        let shape = self.shape(b);
        if shape != prepared.shape {
            return false;
        }
        let blockers = self.local_blockers(prepared.origin, shape, others);
        let unchanged = blockers == prepared.blockers;
        if !unchanged
            && !prepared.checked.iter().all(|q| {
                let half = shape.half.map(Fx::from_int);
                let own_clearance = if self.rigs.is_empty() {
                    Fx::ZERO
                } else {
                    self.root_clearance
                };
                let own_start = Obstacle {
                    height: Fx::from_int(shape.height),
                    clearance: own_clearance,
                    moving: false,
                    has_goal: false,
                    wreck: false,
                    pos: [prepared.origin[0], self.pos[1], prepared.origin[1]],
                    head: if self.stable_hull_head() { 0 } else { self.drive.head },
                    half,
                };
                let cand = Obstacle {
                    height: Fx::from_int(shape.height),
                    clearance: own_clearance,
                    moving: false,
                    has_goal: false,
                    wreck: false,
                    pos: [q.position[0], self.pos[1], q.position[1]],
                    head: q.head,
                    half,
                };
                let clear = self.hunt_pose_clear(&own_start, cand, &blockers);
                clear == q.clear
            })
        {
            return false;
        }
        // Identical callback answers reproduce every branch of the original
        // continuation. Terrain/rubble and this actor remain fixed in the phase;
        // neighbors can change without invalidating unread or harmless poses.
        self.apply_hunt(prepared.result, tick);
        self.prepared_hunt = true;
        true
    }
    #[inline]
    pub(super) fn apply_spec_local_hunt(&mut self, prepared: PreparedLocalHunt, tick: u32) {
        self.apply_hunt(prepared.result, tick);
        self.prepared_hunt = true;
    }
    #[inline]
    pub(super) fn has_unsmoothed_plan(&self) -> bool {
        self.unsmoothed_plan
    }
    fn hunt_pose_clear(
        &self,
        own_start: &Obstacle,
        cand: Obstacle,
        blockers: &[Obstacle],
    ) -> bool {
        let pad = if self.rigs.is_empty() {
            Fx::from_int(self.navigation.plan_margin.max(1))
        } else {
            Fx::ZERO
        };
        let mut start_padded = *own_start;
        let mut cand_padded = cand;
        if pad > Fx::ZERO {
            start_padded.half = start_padded.half.map(|h| h.add(pad));
            cand_padded.half = cand_padded.half.map(|h| h.add(pad));
        }
        !blockers.iter().any(|o| {
            if o.moving || pad <= Fx::ZERO {
                hull_contact_blocks(own_start, &cand, o)
            } else {
                hull_contact_blocks(&start_padded, &cand_padded, o)
            }
        })
    }
    /// Ticks until the next search after the last one: four replan periods
    /// when it ran the open set dry, one otherwise (P-17).
    fn replan_after_search(&self) -> u32 {
        if self.dry {
            if !self.rigs.is_empty() {
                self.active_walking_terrain().portal_replan_ticks
            } else {
                self.replan.saturating_mul(4)
            }
        } else {
            self.replan
        }
    }
    /// May this hull begin a search this tick, and did it. The range
    /// hands the permission out under a ceiling (ADR-312); a hull refused
    /// keeps its order and asks again next tick.
    pub(super) fn allow_resume(&mut self, work: usize) {
        self.resume_budget = Some(work.min(self.search_slice_limit));
    }
    pub fn allow_start(&mut self, may: bool) {
        self.may_start = may;
        self.started = false;
    }
    pub fn started_search(&self) -> bool {
        self.started
    }
    /// Invalidate only the currently executed swept leg, before search shares
    /// are assigned. No terrain samples or graph work are performed here.
    #[cfg(test)]
    fn uncached_segment_still_passable(
        &self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        shape: nav::vehicle::Shape,
        seg_from: [i32; 2],
        seg_to: [i32; 2],
        is_current_seg: bool,
    ) -> bool {
        let dx = i64::from(seg_to[0]) - i64::from(seg_from[0]);
        let dz = i64::from(seg_to[1]) - i64::from(seg_from[1]);
        if dx == 0 && dz == 0 {
            return true;
        }
        if !shape.wide_high_belly()
            && !nav::vehicle::coarse::corridor_segment_clear(
                w,
                rubble,
                shape,
                self.coarse_config(),
                seg_from,
                seg_to,
            )
        {
            return false;
        }
        let way = angle::atan2(dz << 16, dx << 16);
        let pose_head = way;
        let start_head = if is_current_seg {
            self.drive.head
        } else {
            pose_head
        };
        let dist = dx.unsigned_abs().max(dz.unsigned_abs());
        let steps = dist.div_ceil(4).max(1);
        let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
        let mut prev_pose: Option<nav::vehicle::Pose> = None;
        for step in 0..=steps {
            let pt = [
                Fx::from_int(seg_from[0]).add(
                    Fx::from_int(seg_to[0] - seg_from[0])
                        .mul(Fx::from_ratio(step as i32, steps as i32)),
                ),
                Fx::from_int(seg_from[1]).add(
                    Fx::from_int(seg_to[1] - seg_from[1])
                        .mul(Fx::from_ratio(step as i32, steps as i32)),
                ),
            ];
            let head = if step == 0 { start_head } else { pose_head };
            let pose = probe.pose_crush_flag(pt, head, shape);
            if pose.blocked != 0 || pose.tilt || (pose.steep && step > 0) {
                return false;
            }
            if let Some(prev) = prev_pose {
                if !TransitionProof::geometry_accepted(
                    prev,
                    pose,
                    TransitionPolicy::fine(shape, prev.steep && step == 1),
                ) {
                    return false;
                }
            }
            prev_pose = Some(pose);
        }
        true
    }
    #[cfg(test)]
    fn uncached_safe_segment_prefix(
        &self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        shape: nav::vehicle::Shape,
        seg_from: [i32; 2],
        seg_to: [i32; 2],
    ) -> Option<[i32; 2]> {
        let dx = i64::from(seg_to[0]) - i64::from(seg_from[0]);
        let dz = i64::from(seg_to[1]) - i64::from(seg_from[1]);
        let dist = dx.unsigned_abs().max(dz.unsigned_abs());
        if dist < 40 {
            return None;
        }
        let way = angle::atan2(dz << 16, dx << 16);
        let pose_head = way;
        let steps = dist.div_ceil(4).max(1);
        let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
        let mut prev_pose: Option<nav::vehicle::Pose> = None;
        let mut last_ok = 0u64;
        for step in 0..=steps {
            let pt = [
                Fx::from_int(seg_from[0]).add(
                    Fx::from_int(seg_to[0] - seg_from[0])
                        .mul(Fx::from_ratio(step as i32, steps as i32)),
                ),
                Fx::from_int(seg_from[1]).add(
                    Fx::from_int(seg_to[1] - seg_from[1])
                        .mul(Fx::from_ratio(step as i32, steps as i32)),
                ),
            ];
            let head = if step == 0 { self.drive.head } else { pose_head };
            let pose = probe.pose_crush_flag(pt, head, shape);
            if pose.blocked != 0 || pose.tilt || (pose.steep && step > 0) {
                break;
            }
            if let Some(prev) = prev_pose {
                if !TransitionProof::geometry_accepted(
                    prev,
                    pose,
                    TransitionPolicy::fine(shape, prev.steep && step == 1),
                ) {
                    break;
                }
            }
            last_ok = step;
            prev_pose = Some(pose);
        }
        let cfg = self.coarse_config();
        let mut safe_step = if last_ok > 4 {
            last_ok - 4
        } else if last_ok >= 3 {
            last_ok - 2
        } else {
            0
        };
        while safe_step > 0 {
            let safe_pt = [
                Fx::from_int(seg_from[0])
                    .add(
                        Fx::from_int(seg_to[0] - seg_from[0])
                            .mul(Fx::from_ratio(safe_step as i32, steps as i32)),
                    )
                    .to_int_trunc(),
                Fx::from_int(seg_from[1])
                    .add(
                        Fx::from_int(seg_to[1] - seg_from[1])
                            .mul(Fx::from_ratio(safe_step as i32, steps as i32)),
                    )
                    .to_int_trunc(),
            ];
            if (safe_pt[0] - seg_from[0])
                .abs()
                .max((safe_pt[1] - seg_from[1]).abs())
                < 8
            {
                return None;
            }
            if shape.wide_high_belly()
                || nav::vehicle::coarse::corridor_segment_clear(w, rubble, shape, cfg, seg_from, safe_pt)
            {
                return Some(safe_pt);
            }
            safe_step = safe_step.saturating_sub(2);
        }
        None
    }
    fn check_current_segment(
        &self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        probe: &mut nav::vehicle::Probe<'_>,
        shape: nav::vehicle::Shape,
        seg_from: [i32; 2],
        seg_to: [i32; 2],
    ) -> CurrentSegmentCheck {
        let dx = i64::from(seg_to[0]) - i64::from(seg_from[0]);
        let dz = i64::from(seg_to[1]) - i64::from(seg_from[1]);
        if dx == 0 && dz == 0 {
            return CurrentSegmentCheck::Passable;
        }
        let cfg = self.coarse_config();
        let corridor_ok = shape.wide_high_belly()
            || nav::vehicle::coarse::corridor_segment_clear(w, rubble, shape, cfg, seg_from, seg_to);
        let dist = dx.unsigned_abs().max(dz.unsigned_abs());
        if !corridor_ok && dist < 40 {
            return CurrentSegmentCheck::Blocked;
        }
        let pose_head = angle::atan2(dz << 16, dx << 16);
        let steps = dist.div_ceil(4).max(1);
        let mut prev_pose: Option<nav::vehicle::Pose> = None;
        let mut last_ok = 0u64;
        let mut all_poses_ok = true;
        for step in 0..=steps {
            let pt = [
                Fx::from_int(seg_from[0]).add(
                    Fx::from_int(seg_to[0] - seg_from[0])
                        .mul(Fx::from_ratio(step as i32, steps as i32)),
                ),
                Fx::from_int(seg_from[1]).add(
                    Fx::from_int(seg_to[1] - seg_from[1])
                        .mul(Fx::from_ratio(step as i32, steps as i32)),
                ),
            ];
            let head = if step == 0 { self.drive.head } else { pose_head };
            let pose = probe.geometry_pose(pt, head, shape);
            if pose.blocked != 0 || pose.tilt || (pose.steep && step > 0) {
                all_poses_ok = false;
                break;
            }
            if let Some(prev) = prev_pose {
                if !TransitionProof::geometry_accepted(
                    prev,
                    pose,
                    TransitionPolicy::fine(shape, prev.steep && step == 1),
                ) {
                    all_poses_ok = false;
                    break;
                }
            }
            last_ok = step;
            prev_pose = Some(pose);
        }
        if all_poses_ok && corridor_ok {
            return CurrentSegmentCheck::Passable;
        }
        if dist < 40 {
            return CurrentSegmentCheck::Blocked;
        }
        // Stop at least 16 world units before the first refused sample so the
        // moving hull remains well clear of a newly excavated crater rim.
        let mut safe_step = if last_ok > 4 {
            last_ok - 4
        } else if last_ok >= 3 {
            last_ok - 2
        } else {
            0
        };
        while safe_step > 0 {
            let safe_pt = [
                Fx::from_int(seg_from[0])
                    .add(
                        Fx::from_int(seg_to[0] - seg_from[0])
                            .mul(Fx::from_ratio(safe_step as i32, steps as i32)),
                    )
                    .to_int_trunc(),
                Fx::from_int(seg_from[1])
                    .add(
                        Fx::from_int(seg_to[1] - seg_from[1])
                            .mul(Fx::from_ratio(safe_step as i32, steps as i32)),
                    )
                    .to_int_trunc(),
            ];
            if (safe_pt[0] - seg_from[0])
                .abs()
                .max((safe_pt[1] - seg_from[1]).abs())
                < 8
            {
                return CurrentSegmentCheck::Blocked;
            }
            if shape.wide_high_belly()
                || nav::vehicle::coarse::corridor_segment_clear(w, rubble, shape, cfg, seg_from, safe_pt)
            {
                return CurrentSegmentCheck::SafePrefix(safe_pt);
            }
            safe_step = safe_step.saturating_sub(2);
        }
        CurrentSegmentCheck::Blocked
    }
    fn future_segment_still_passable(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        probe: &mut nav::vehicle::Probe<'_>,
        shape: nav::vehicle::Shape,
        seg_from: [i32; 2],
        seg_to: [i32; 2],
    ) -> bool {
        let dx = i64::from(seg_to[0]) - i64::from(seg_from[0]);
        let dz = i64::from(seg_to[1]) - i64::from(seg_from[1]);
        if dx == 0 && dz == 0 {
            return true;
        }
        let pose_head = angle::atan2(dz << 16, dx << 16);
        let world_dims = [w.nx, w.ny, w.nz];
        if !shape.wide_high_belly()
            && !nav::vehicle::coarse::corridor_segment_clear(
                w,
                rubble,
                shape,
                self.coarse_config(),
                seg_from,
                seg_to,
            )
        {
            self.segment_proofs.retain(|e| {
                !(e.seg_from == seg_from && e.seg_to == seg_to && e.pose_head == pose_head)
            });
            return false;
        }
        let dist = dx.unsigned_abs().max(dz.unsigned_abs());
        let steps = dist.div_ceil(4).max(1);
        let expected_len = steps as usize + 1;
        let idx = match self.segment_proofs.iter().position(|e| {
            e.seg_from == seg_from
                && e.seg_to == seg_to
                && e.pose_head == pose_head
                && e.shape == shape
                && e.world_dims == world_dims
                && e.yielding.as_slice() == self.yielding.as_slice()
                && e.poses.len() == expected_len
        }) {
            Some(i) => i,
            None => {
                if self.segment_proofs.len() >= MAX_SEGMENT_PROOFS {
                    self.segment_proofs.remove(0);
                }
                let reach = nav::vehicle::reach(shape) + shape.reach.max(0) + 2;
                let bbox_lo = [
                    seg_from[0].min(seg_to[0]) - reach,
                    seg_from[1].min(seg_to[1]) - reach,
                ];
                let bbox_hi = [
                    seg_from[0].max(seg_to[0]) + reach + 1,
                    seg_from[1].max(seg_to[1]) + reach + 1,
                ];
                self.segment_proofs.push(VerifiedSegment {
                    seg_from,
                    seg_to,
                    pose_head,
                    shape,
                    world_dims,
                    yielding: self.yielding.clone(),
                    bbox_lo,
                    bbox_hi,
                    reach,
                    poses: vec![None; expected_len],
                });
                self.segment_proofs.len() - 1
            }
        };
        let mut prev_pose: Option<nav::vehicle::Pose> = None;
        for step in 0..=steps {
            let pose = match self.segment_proofs[idx].poses[step as usize] {
                Some(cached) => cached,
                None => {
                    let pt = [
                        Fx::from_int(seg_from[0]).add(
                            Fx::from_int(seg_to[0] - seg_from[0])
                                .mul(Fx::from_ratio(step as i32, steps as i32)),
                        ),
                        Fx::from_int(seg_from[1]).add(
                            Fx::from_int(seg_to[1] - seg_from[1])
                                .mul(Fx::from_ratio(step as i32, steps as i32)),
                        ),
                    ];
                    let p = probe.geometry_pose(pt, pose_head, shape);
                    self.segment_proofs[idx].poses[step as usize] = Some(p);
                    p
                }
            };
            if pose.blocked != 0 || pose.tilt || (pose.steep && step > 0) {
                self.segment_proofs.remove(idx);
                return false;
            }
            if let Some(prev) = prev_pose {
                if !TransitionProof::geometry_accepted(
                    prev,
                    pose,
                    TransitionPolicy::fine(shape, prev.steep && step == 1),
                ) {
                    self.segment_proofs.remove(idx);
                    return false;
                }
            }
            prev_pose = Some(pose);
        }
        true
    }
    #[cfg(test)]
    pub(super) fn terrain_changed_in_world(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        body: &UnitBody,
        tick: u32,
        changed: &nav::vehicle::Changed,
    ) {
        self.terrain_changed_in_world_pass(
            w,
            rubble,
            body,
            tick,
            changed,
            next_traffic_probe_pass(),
        );
    }
    pub(super) fn terrain_changed_in_world_pass(
        &mut self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        body: &UnitBody,
        tick: u32,
        changed: &nav::vehicle::Changed,
        pass_id: u64,
    ) {
        self.terrain_changed_inner(Some((w, rubble, pass_id)), body, tick, changed);
    }
    pub(super) fn terrain_changed(
        &mut self,
        body: &UnitBody,
        tick: u32,
        changed: &nav::vehicle::Changed,
    ) {
        self.terrain_changed_inner(None, body, tick, changed);
    }
    fn terrain_changed_inner(
        &mut self,
        live_world: Option<(&World, &nav::vehicle::Rubble, u64)>,
        body: &UnitBody,
        tick: u32,
        changed: &nav::vehicle::Changed,
    ) {
        if let Some((w, rubble, _)) = live_world {
            self.sync_world_source(w, rubble, Some(changed));
        }
        self.dirty_segment_proofs(Some(changed));
        self.prepared_terrain_change = true;
        if changed.is_empty() || !self.enabled || self.destination.is_none()
        {
            return;
        }
        if self.cursor >= self.path.len() {
            return;
        }
        let from = [self.pos[0].to_int_trunc(), self.pos[2].to_int_trunc()];
        let shape = self.shape(body);
        let radius = if self.rigs.is_empty() {
            // L1 encloses every heading of the tracked hull and belt footprint.
            shape.half[0].max(shape.support[0])
                + shape.half[1].max(shape.support[1])
                + self.navigation.plan_margin
                + 1
        } else {
            // Walkers contact the ground through their support stance, while
            // coarse detours clear obstacles by `min(half) + 1` (or `sup_r`).
            // Using `2 * half` here falsely invalidated freshly planned crater
            // detours every tick while fragments settled inside the bypassed pit.
            shape.support[0].max(shape.support[1])
                + shape.detail_halo()
                + self.navigation.plan_margin
                + 1
        };
        let ground_half = if shape.wide_high_belly() {
            [0, 1].map(|a| shape.support[a] + shape.detail_halo() + 4)
        } else {
            [0, 1].map(|a| shape.half[a].max(shape.support[a]))
        };
        let minimum = if self.leg_side_guard && self.rigs.len() == 2 {
            1
        } else {
            self.rigs.len() * self.terrain_capability().min_support_pct as usize / 100
        };
        let near = if self.rigs.is_empty() {
            // A tracked hull cuts trees inside its own crushing footprint;
            // live pose/collision checks still inspect the current world every
            // tick, so felling edits on the hull's own page must not clear
            // the route and force an admission stop.
            Some([0, 1].map(|a| {
                ground_half[a]
                    + self.navigation.fell.radius
                    + nav::vehicle::Changed::page_side()
            }))
        } else if self.has_support_window()
            && self.feet.iter().filter(|f| f.ready()).count() >= minimum
        {
            // Existing and incoming soles already own this near region, and
            // felling trees within fell.radius on the walker's own page must
            // never self-invalidate an otherwise valid walking route.
            let mut near = [0, 1].map(|a| {
                ground_half[a]
                    + self.navigation.fell.radius
                    + nav::vehicle::Changed::page_side()
            });
            for (rig, foot) in self.rigs.iter().zip(&self.feet) {
                let sole = rig.sole.l1_radius();
                for c in [foot.contact, foot.placement()].into_iter().flatten() {
                    for (a, v) in [c.pos.x, c.pos.z].into_iter().enumerate() {
                        near[a] = near[a].max(
                            v.sub(self.pos[if a == 0 { 0 } else { 2 }])
                                .abs()
                                .to_int_trunc()
                                .saturating_add(sole),
                        );
                    }
                }
            }
            Some(near)
        } else {
            None
        };
        let mut first_touched = None;
        let mut current_safe_prefix: Option<[i32; 2]> = None;
        if !self.rigs.is_empty() {
            if let Some((w, rubble, pass_id)) = live_world {
                let first_hit = (self.cursor..self.path.len()).find(|&seg_idx| {
                    let seg_to = self.path[seg_idx];
                    let seg_from = if seg_idx == self.cursor {
                        from
                    } else {
                        self.path[seg_idx - 1]
                    };
                    if seg_idx == self.cursor {
                        if let Some(near) = near {
                            changed.touches_segment_beyond(from, seg_to, radius, near)
                        } else {
                            changed.touches_segment(from, seg_to, radius)
                        }
                    } else {
                        changed.touches_segment(seg_from, seg_to, radius)
                    }
                });
                let Some(first_hit) = first_hit else {
                    return;
                };
                let yielding = self.yielding.clone();
                let underpass_ref = self.underpass_ref;
                with_traffic_probe(w, rubble, &yielding, underpass_ref, pass_id, |probe| {
                    for seg_idx in first_hit..self.path.len() {
                        let seg_to = self.path[seg_idx];
                        let seg_from = if seg_idx == self.cursor {
                            from
                        } else {
                            self.path[seg_idx - 1]
                        };
                        if seg_idx > first_hit {
                            let touched = if seg_idx == self.cursor {
                                if let Some(near) = near {
                                    changed.touches_segment_beyond(from, seg_to, radius, near)
                                } else {
                                    changed.touches_segment(from, seg_to, radius)
                                }
                            } else {
                                changed.touches_segment(seg_from, seg_to, radius)
                            };
                            if !touched {
                                continue;
                            }
                        }
                        if seg_idx == self.cursor {
                            match self.check_current_segment(w, rubble, probe, shape, seg_from, seg_to) {
                                CurrentSegmentCheck::Passable => continue,
                                CurrentSegmentCheck::SafePrefix(pt) => {
                                    current_safe_prefix = Some(pt);
                                    first_touched = Some(seg_idx);
                                    break;
                                }
                                CurrentSegmentCheck::Blocked => {
                                    first_touched = Some(seg_idx);
                                    break;
                                }
                            }
                        } else if self.future_segment_still_passable(
                            w, rubble, probe, shape, seg_from, seg_to,
                        ) {
                            continue;
                        } else {
                            first_touched = Some(seg_idx);
                            break;
                        }
                    }
                });
            } else {
                for seg_idx in self.cursor..self.path.len() {
                    let seg_to = self.path[seg_idx];
                    let seg_from = if seg_idx == self.cursor {
                        from
                    } else {
                        self.path[seg_idx - 1]
                    };
                    let touched = if seg_idx == self.cursor {
                        if let Some(near) = near {
                            changed.touches_segment_beyond(from, seg_to, radius, near)
                        } else {
                            changed.touches_segment(from, seg_to, radius)
                        }
                    } else {
                        changed.touches_segment(seg_from, seg_to, radius)
                    };
                    if touched {
                        first_touched = Some(seg_idx);
                        break;
                    }
                }
            }
        } else {
            for seg_idx in self.cursor..self.path.len() {
                let seg_to = self.path[seg_idx];
                let seg_from = if seg_idx == self.cursor {
                    from
                } else {
                    self.path[seg_idx - 1]
                };
                let touched = if seg_idx == self.cursor {
                    if let Some(near) = near {
                        changed.touches_segment_beyond(from, seg_to, radius, near)
                    } else {
                        changed.touches_segment(from, seg_to, radius)
                    }
                } else {
                    changed.touches_segment(seg_from, seg_to, radius)
                };
                if touched {
                    first_touched = Some(seg_idx);
                    break;
                }
            }
        }
        let Some(seg_idx) = first_touched else {
            return;
        };
        self.prepared_hunt = false;
        self.unsmoothed_plan = false;
        if seg_idx > self.cursor {
            self.path.truncate(seg_idx);
            let tail_start = self.cursor;
            let path_ref = &self.path;
            self.segment_proofs.retain(|e| {
                path_ref
                    .get(tail_start..)
                    .is_some_and(|s| s.windows(2).any(|w_pts| w_pts[0] == e.seg_from && w_pts[1] == e.seg_to))
            });
            // Leave `partial_path = false` so `retargeted_path()` & `wants_start()`
            // immediately begin the replacement search in flight (ADR-462) instead
            // of waiting until the hull brakes to a stop at the truncated prefix end.
            self.partial_path = false;
            self.blocked = false;
            self.needs_recovery = false;
            self.dry = false;
            self.next_plan = tick;
            return;
        }
        if let Some(safe_pt) = current_safe_prefix {
            self.path.clear();
            self.segment_proofs.clear();
            self.path.push(safe_pt);
            self.cursor = 0;
            self.partial_path = false;
            self.blocked = false;
            self.needs_recovery = false;
            self.dry = false;
            self.next_plan = tick;
            return;
        }
        self.path.clear();
        self.segment_proofs.clear();
        self.cursor = 0;
        self.partial_path = false;
        self.blocked = false;
        // A checked continuation must release this saved safety hold. A
        // pending query alone cannot resume startup movement into a crater.
        self.needs_recovery = true;
        self.dry = false;
        self.next_plan = tick;
        // Keep velocity and in-flight searches (`hunt`/`coarse` forget/note
        // changed pages themselves, and `blocked_ticks`/`escape` must not reset
        // while digging or felling runs every tick).
    }
    /// Whether this tick's step may begin a new route search, read before
    /// the step. A superset of the start conditions in `step_observed_ground`:
    /// the range only uses it to choose who is offered the shared start
    /// allowance (analysis 240, C3), and an offer that is not taken is lost
    /// for this tick, never mis-spent.
    fn retargeted_path(&self) -> bool {
        !self.partial_path
            && self.path.last().is_some_and(|goal| {
                self.destination.is_some_and(|d| {
                    (0..2).any(|a| (d[a] - goal[a]).abs() > 4 * self.navigation.cell_units)
                })
            })
    }
    fn early_partial_continuation(&self) -> bool {
        if self.rigs.is_empty()
            || self.damage_detour.is_some()
            || !self.partial_path
            || self.cursor >= self.path.len()
            || self.blocked
            || self.needs_recovery
        {
            return false;
        }
        let Some(&last) = self.path.last() else {
            return false;
        };
        let Some(dest) = self.destination else {
            return false;
        };
        if (0..2).all(|a| (dest[a] - last[a]).abs() <= 4 * self.navigation.cell_units) {
            return false;
        }
        let pos_i = [self.pos[0].to_int_trunc(), self.pos[2].to_int_trunc()];
        let mut prev = pos_i;
        let mut rem = 0i64;
        for &pt in &self.path[self.cursor..] {
            rem += i64::from((pt[0] - prev[0]).abs().max((pt[1] - prev[1]).abs()));
            prev = pt;
        }
        let threshold = if self.path.len() == 1 {
            i64::from(self.navigation.retarget_units)
        } else {
            64
        };
        rem <= threshold
    }
    pub(super) fn wants_start(&self, tick: u32) -> bool {
        self.enabled
            && self.escape_left == 0
            && (self.damage_detour_handover_due()
                || (!self.searching()
                    && ((self.destination.is_some()
                        && (self.blocked
                            || self.path.is_empty()
                            || self.retargeted_path()
                            || self.early_partial_continuation())
                        && tick >= self.next_plan)
                        || (self.cursor == self.path.len()
                            && !self.route.is_empty()
                            && !self.partial_path))))
    }
    /// Override the global graph allowance (zero selects the oriented planner).
    pub fn set_global_search_limit(&mut self, nodes: usize) {
        self.navigation.global_nodes = nodes;
    }
    /// Fine planner budget and weight, for benches and tests; the data sets them.
    pub fn set_search(&mut self, nodes: usize, heuristic_pct: u32) {
        // Explicit fine-search diagnostics bypass the whole-map planner.
        self.navigation.global_nodes = 0;
        self.navigation.search_nodes = nodes;
        self.navigation.heuristic_pct = heuristic_pct;
    }
    pub fn stop(&mut self) {
        self.damage_detour = None;
        self.hunt = None;
        self.coarse = None;
        self.unsmoothed_plan = false;
        self.path.clear();
        self.segment_proofs.clear();
        self.partial_path = false;
        self.cursor = 0;
        self.destination = None;
        self.blocked = false;
        self.blocked_ticks = 0;
        self.escape_left = 0;
        self.escape = 0;
        self.needs_recovery = false;
        self.next_plan = 0;
    }
    pub(super) fn clear_dead_navigation(&mut self) {
        self.stop();
        self.route.clear();
        self.waypoint = 0;
        self.prepared_hunt = false;
    }
    pub(super) fn note_parked_terrain_change(&mut self, changed: &nav::vehicle::Changed) {
        if changed.is_empty() {
            return;
        }
        if let Some(hunt) = &mut self.hunt {
            std::sync::Arc::make_mut(hunt).forget(changed);
        }
        if let Some(pending) = &mut self.coarse {
            std::sync::Arc::make_mut(pending).search.note(changed);
        }
    }
    /// The footprint the range probes with, for diagnostics and tests.
    pub fn probe_shape(&self, b: &UnitBody) -> nav::vehicle::Shape {
        self.shape(b)
    }
    pub(crate) fn standable_pose_clear(
        &self,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        b: &UnitBody,
        others: &[Obstacle],
        pos: [i32; 2],
        head: i32,
    ) -> bool {
        if pos[0] < EDGE
            || pos[1] < EDGE
            || pos[0] >= w.nx as i32 - EDGE
            || pos[1] >= w.nz as i32 - EDGE
        {
            return false;
        }
        let shape = self.shape(b);
        let mut probe = nav::vehicle::Probe::with_yield(w, &self.yielding).with_rubble(rubble).with_underpass_ref_opt(self.underpass_ref);
        if probe
            .geometry_pose(pos.map(Fx::from_int), head, shape)
            .refused()
        {
            return false;
        }
        let mut cand = Obstacle::of(self, b);
        cand.pos[0] = Fx::from_int(pos[0]);
        cand.pos[2] = Fx::from_int(pos[1]);
        cand.head = if self.stable_hull_head() { 0 } else { head };
        let pad = Fx::from_int(self.navigation.plan_margin).max(HULL_CONTACT_SLOP);
        cand.half = cand.half.map(|h| h.add(pad));
        !others
            .iter()
            .any(|o| !o.moving && cand.overlaps_obstacle(o) && cand.penetration(o) > Fx::ZERO)
    }
    fn straight_escape_clear(
        &self,
        w: &World,
        probe: &mut nav::vehicle::Probe<'_>,
        b: &UnitBody,
        others: &[Obstacle],
        head: i32,
        travel_way: i32,
        dist: Fx,
    ) -> bool {
        let shape = self.shape(b);
        let here = [self.pos[0], self.pos[2]];
        let dir = [angle::cos(travel_way), angle::sin(travel_way)];
        let mid = [
            here[0].add(dir[0].mul(dist.mul(Fx::from_ratio(1, 2)))),
            here[1].add(dir[1].mul(dist.mul(Fx::from_ratio(1, 2)))),
        ];
        let end = [
            here[0].add(dir[0].mul(dist)),
            here[1].add(dir[1].mul(dist)),
        ];
        for pt in [mid, end] {
            let (px, pz) = (pt[0].to_int_trunc(), pt[1].to_int_trunc());
            if px < EDGE || pz < EDGE || px >= w.nx as i32 - EDGE || pz >= w.nz as i32 - EDGE {
                return false;
            }
        }
        let cur_pose = probe.geometry_pose(here, head, shape);
        let mid_pose = probe.geometry_pose(mid, head, shape);
        if mid_pose.refused() {
            return false;
        }
        let end_pose = probe.geometry_pose(end, head, shape);
        if end_pose.refused() {
            return false;
        }
        if !TransitionProof::geometry(
            here,
            mid,
            cur_pose,
            mid_pose,
            shape,
            TransitionPolicy::motor(shape, cur_pose.steep, true),
        )
        .accepted()
        {
            return false;
        }
        if !TransitionProof::geometry(
            mid,
            end,
            mid_pose,
            end_pose,
            shape,
            TransitionPolicy::motor(shape, mid_pose.steep, true),
        )
        .accepted()
        {
            return false;
        }
        let own = Obstacle::of(self, b);
        let mut cand = own;
        cand.head = head;
        for pt in [mid, end] {
            cand.pos[0] = pt[0];
            cand.pos[2] = pt[1];
            if others
                .iter()
                .filter(|o| !o.moving)
                .any(|o| hull_contact_blocks(&own, &cand, o))
            {
                return false;
            }
        }
        true
    }
    fn turn_escape_clear(
        &self,
        probe: &mut nav::vehicle::Probe<'_>,
        b: &UnitBody,
        others: &[Obstacle],
        check_head: i32,
    ) -> bool {
        let shape = self.shape(b);
        let here = [self.pos[0], self.pos[2]];
        let cur = probe.geometry_pose(here, self.drive.head, shape);
        let next = probe.geometry_pose(here, check_head, shape);
        if next.refused()
            || !TransitionProof::geometry(
                here,
                here,
                cur,
                next,
                shape,
                TransitionPolicy::motor(shape, cur.steep, true),
            )
            .accepted()
        {
            return false;
        }
        let own = Obstacle::of(self, b);
        let mut cand = own;
        cand.head = check_head;
        !others
            .iter()
            .filter(|o| !o.moving)
            .any(|o| hull_contact_blocks(&own, &cand, o))
    }
    pub(crate) fn shape(&self, b: &UnitBody) -> nav::vehicle::Shape {
        let units = voxel::unit::WORLD_MM as i32;
        let terrain_tilt = if self.legs_lost.iter().any(|lost| *lost)
            || self.legs_buckled.iter().any(|buckled| *buckled)
        {
            self.chassis
                .max_tilt_pct
                .min(stock_packs().sim.chassis(modding::tuning::ChassisKind::Walking).max_tilt_pct)
        } else {
            self.terrain_tilt_pct
        };
        nav::vehicle::Shape {
            continuous: self.rigs.is_empty(), detail: self.terrain_detail,
            half: [
                b.vol.nx as i32 * b.mm as i32 / units / 2,
                b.vol.nz as i32 * b.mm as i32 / units / 2,
            ],
            support: [
                self.chassis.support_x_cm * 10 / units,
                self.chassis.support_z_cm * 10 / units,
            ],
            clearance: Fx::from_ratio(self.chassis.clearance_cm * 10, units).max(self.root_clearance),
            step: self.step,
            min_up: Fx::from_ratio(terrain_tilt, 100),
            height: b.vol.ny as i32 * b.mm as i32 / units,
            span: self.chassis.contact_cm * 10 / units,
            reach: 0,
            grade_slack: Fx::from_ratio(self.navigation.grade_exit_slack_mm, units),
            ramp: Fx::from_ratio(self.terrain_approach_pct, 100),
        }
    }
    // Drive phase takes explicit body, world, clock and contact inputs.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        w: &World,
        b: &UnitBody,
        alive: bool,
        engine: bool,
        response: crate::mobility::Mobility,
        others: &[Obstacle],
        tick: u32,
        gravity: i32,
        rubble: &nav::vehicle::Rubble,
        changed: &nav::vehicle::Changed,
    ) {
        self.step_observed(
            w,
            b,
            alive,
            engine,
            response,
            others,
            tick,
            gravity,
            rubble,
            changed,
            |_| {},
        );
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_observed(
        &mut self,
        w: &World,
        b: &UnitBody,
        alive: bool,
        engine: bool,
        response: crate::mobility::Mobility,
        others: &[Obstacle],
        tick: u32,
        gravity: i32,
        rubble: &nav::vehicle::Rubble,
        changed: &nav::vehicle::Changed,
        completed: impl FnMut(&'static str),
    ) {
        self.step_observed_ground(
            w,
            b,
            alive,
            engine,
            response,
            others,
            !others.is_empty(),
            tick,
            gravity,
            rubble,
            changed,
            None,
            completed,
        );
    }
    pub(super) fn prepare_ground<'a>(
        &mut self,
        w: &'a World,
        b: &UnitBody,
        rubble: &'a nav::vehicle::Rubble,
        changed: &nav::vehicle::Changed,
    ) -> Option<PreparedGround<'a>> {
        self.sync_world_source(w, rubble, Some(changed));
        self.invalidate_ground(Some(changed));
        if !self.enabled {
            return None;
        }
        let mut probe = nav::vehicle::Probe::for_local(
            w,
            &self.yielding,
            std::mem::take(&mut self.terrain_columns),
            changed,
        )
        .with_rubble(rubble)
        .without_structure_opt(self.excluded_wreck_structure).with_underpass_ref_opt(self.underpass_ref);
        let position = [self.pos[0], self.pos[2]];
        let shape = self.shape(b);
        let current = Self::cached_pose(
            &mut self.ground_memo,
            &mut probe,
            position,
            self.drive.head,
            shape,
        );
        if !self.rigs.is_empty() && (self.drive.vel != Fx::ZERO || self.destination.is_some()) {
            let head = self.travel_heading();
            let (hc, hs) = crate::ride::heading_of(head);
            let max_x = (w.nx as i32).saturating_sub(1).max(0);
            let max_z = (w.nz as i32).saturating_sub(1).max(0);
            let lat_r = shape.half[1].max(24);
            for fwd in [0i32, 24, 48] {
                let cx = position[0].add(hc.mul(Fx::from_int(fwd)));
                let cz = position[1].add(hs.mul(Fx::from_int(fwd)));
                for side in [-lat_r, 0, lat_r] {
                    let px = cx.sub(hs.mul(Fx::from_int(side))).to_int_trunc().clamp(0, max_x);
                    let pz = cz.add(hc.mul(Fx::from_int(side))).to_int_trunc().clamp(0, max_z);
                    let _ = probe.foot_floor(Fx::from_int(px), Fx::from_int(pz));
                }
            }
        }
        Some(PreparedGround {
            world: w,
            rubble,
            position,
            head: self.drive.head,
            shape,
            current,
            probe,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_observed_ground<'a>(
        &mut self,
        w: &'a World,
        b: &UnitBody,
        alive: bool,
        engine: bool,
        response: crate::mobility::Mobility,
        others: &[Obstacle],
        has_other_units: bool,
        tick: u32,
        gravity: i32,
        rubble: &'a nav::vehicle::Rubble,
        changed: &nav::vehicle::Changed,
        mut prepared: Option<PreparedGround<'a>>,
        mut completed: impl FnMut(&'static str),
    ) {
        if let Some(trace)=self.anchor_trace.as_deref_mut() {trace.transition=None;}
        self.last_window_rejections = 0;
        self.last_window_reason = None;
        self.sync_world_source(w, rubble, Some(changed));
        self.invalidate_ground(Some(changed));
        if !std::mem::take(&mut self.prepared_terrain_change) {
            if alive && engine && self.can_drive(response) {
                self.terrain_changed(b, tick, changed);
            }
            self.prepared_terrain_change = false;
        }
        self.cut.clear();
        self.clear_contact();
        let traffic_hint = self.traffic_hint.take();
        let traffic_advice = traffic_hint.filter(|h| h.active);
        if self.enabled && self.hold_foundation(w, b) {
            self.drive.vel = Fx::ZERO;
            self.drive.yaw_rate = 0;
            self.terrain_columns = nav::vehicle::Columns::default();
            completed("ride");
            return;
        }
        if !self.enabled {
            // A parked hull that a burst pushed slides and rocks (ADR-286);
            // a parked walker still stands on its feet, and its hull on them.
            self.passive_changed(w, rubble, b, gravity, response, others, Some(changed));
            return;
        }
        let engine = engine && self.can_drive(response);
        if self.pilot.is_none() {
            if !alive {
                self.clear_dead_navigation();
            } else if !engine {
                self.prepared_hunt = false;
                self.note_parked_terrain_change(changed);
            } else {
                // A search begun on an earlier tick walks on before anything asks
                // for another (ADR-306). Running this before opening-detour handover
                // keeps 1-worker serial `hunt_step` and N-worker `accept_local_hunt`
                // synchronized at the exact same post-hunt state.
                if !std::mem::take(&mut self.prepared_hunt) {
                    self.hunt_step(w, b, others, rubble, tick, changed, |_| {}, |_, _| {});
                } else if self.unsmoothed_plan {
                    self.smooth_accepted_path(w, b, others, rubble);
                }
                if self.escape_left == 0 && self.may_start && self.damage_detour_handover_due() {
                    if let Some(detour) = self.damage_detour.take() {
                        if self.destination == Some(detour.final_goal) {
                            self.unsmoothed_plan = false;
                            self.started = true;
                            let in_stride = self.can_retarget_in_stride(detour.final_goal);
                            self.destination = None;
                            self.suppress_damage_opening = true;
                            if in_stride {
                                self.partial_path = false;
                                self.plan_to_observed(
                                    w,
                                    detour.final_goal,
                                    b,
                                    others,
                                    rubble,
                                    prepared.as_ref(),
                                    &mut completed,
                                );
                            } else {
                                self.move_to_observed(
                                    w,
                                    detour.final_goal,
                                    b,
                                    others,
                                    rubble,
                                    prepared.as_ref(),
                                    &mut completed,
                                );
                            }
                            self.suppress_damage_opening = false;
                            self.next_plan = tick.saturating_add(self.replan_after_search());
                        }
                    }
                }
                if !self.searching()
                    && self.escape_left == 0
                    && !(self.escape > 0
                        && self.escape < ESCAPES
                        && self.blocked_ticks >= self.navigation.recovery_ticks)
                    && self.path.is_empty()
                    && self.destination.is_some()
                    && self.may_start
                {
                    let pre_ground = prepared.as_mut().and_then(|p| {
                        (std::ptr::eq(p.world, w)
                            && std::ptr::eq(p.rubble, rubble)
                            && p.probe.matches_yielding(&self.yielding))
                        .then_some(&mut p.probe)
                    });
                    self.try_unwedge_start_inner(
                        w,
                        b,
                        others,
                        rubble,
                        None,
                        None,
                        tick >= self.next_plan,
                        pre_ground,
                    );
                }
                completed("hunt");
                // Finish a checked prefix before searching its continuation. Replacing
                // it on the cadence from a moving source can lead back behind the hull
                // into the pocket it just left. A block or a new pursuit goal still
                // requests a replacement; real steps always check fresh geometry.
                if self.escape >= ESCAPES
                    && self.escape_left == 0
                    && self.path.is_empty()
                    && !self.searching()
                    && self.destination.is_some()
                    && has_other_units
                {
                    let own_obs = Obstacle::of(self, b);
                    let pad = Fx::from_int(self.navigation.cell_units + 8);
                    let contact_near = others.iter().any(|o| {
                        if !own_obs.overlaps_obstacle(o) {
                            return false;
                        }
                        let s_eff = own_obs.effective_half(o);
                        let o_eff = o.effective_half(&own_obs);
                        let reach = s_eff[0]
                            .max(s_eff[1])
                            .add(o_eff[0].max(o_eff[1]))
                            .add(pad);
                        (0..2).all(|a| o.pos[a * 2].sub(own_obs.pos[a * 2]).abs() <= reach)
                    });
                    let retry_ready =
                        !contact_near || (!self.rigs.is_empty() && tick >= self.next_plan);
                    if !contact_near
                        || (retry_ready && (self.needs_recovery || tick >= self.next_plan))
                    {
                        self.escape = 0;
                        self.blocked = false;
                        self.needs_recovery = false;
                        self.next_plan = self.next_plan.min(tick.saturating_add(2));
                    }
                }
                if !self.rigs.is_empty()
                    && self.escape_left == 0
                    && self.path.is_empty()
                    && !self.searching()
                    && self.destination.is_some()
                    && has_other_units
                {
                    let portal_ticks = self.active_walking_terrain().portal_replan_ticks;
                    self.next_plan = self.next_plan.min(tick.saturating_add(portal_ticks));
                }
                if !self.searching()
                    && self.escape_left == 0
                    && (self.blocked
                        || self.path.is_empty()
                        || self.retargeted_path()
                        || self.early_partial_continuation())
                    && tick >= self.next_plan
                    && self.may_start
                {
                    if let Some(goal) = self.destination {
                        self.started = true;
                        self.plan_to_observed(
                            w,
                            goal,
                            b,
                            others,
                            rubble,
                            prepared.as_ref(),
                            &mut completed,
                        );
                        self.next_plan = tick.saturating_add(self.replan_after_search());
                    }
                }
                if self.cursor == self.path.len()
                    && !self.searching()
                    && self.escape_left == 0
                    && !self.route.is_empty()
                    && !self.partial_path
                    && (!self.blocked || (tick.is_multiple_of(self.replan) && tick >= self.next_plan))
                    && self.may_start
                {
                    let goal = self.route[self.waypoint];
                    self.started = true;
                    self.move_to_observed(
                        w,
                        goal,
                        b,
                        others,
                        rubble,
                        prepared.as_ref(),
                        &mut completed,
                    );
                    if self.dry {
                        self.next_plan = tick.saturating_add(self.replan_after_search());
                    }
                }
                if let Some(detour) = &mut self.damage_detour {
                    detour.ticks_elapsed = detour.ticks_elapsed.saturating_add(1);
                }
                completed("plan");
            }
        }
        // Unpack `PreparedGround` early (immediately after planning) so steering,
        // traffic shoulder probes, escape checks, and footing refresh all share the
        // warm column pages instead of allocating cold `Probe::with_yield` instances.
        let shape = self.shape(b);
        let (mut ground, current) = match prepared {
            Some(p)
                if std::ptr::eq(p.world, w)
                    && std::ptr::eq(p.rubble, rubble)
                    && p.position == [self.pos[0], self.pos[2]]
                    && p.head == self.drive.head
                    && p.shape == shape
                    && p.probe.matches_yielding(&self.yielding) =>
            {
                completed("ground_accepted");
                (p.probe, p.current)
            }
            other => {
                let columns = match other {
                    Some(mut p) => {
                        completed("ground_rejected");
                        // Pages are still exact source-world answers. Only a
                        // matching source can seed the ordinary current query.
                        if std::ptr::eq(p.world, w)
                            && std::ptr::eq(p.rubble, rubble)
                            && p.probe.matches_yielding(&self.yielding)
                        {
                            p.probe.take_columns()
                        } else {
                            Default::default()
                        }
                    }
                    None => std::mem::take(&mut self.terrain_columns),
                };
                let mut ground =
                    nav::vehicle::Probe::for_local(w, &self.yielding, columns, changed)
                        .with_rubble(rubble)
                        .without_structure_opt(self.excluded_wreck_structure).with_underpass_ref_opt(self.underpass_ref);
                let current = Self::cached_pose(
                    &mut self.ground_memo,
                    &mut ground,
                    [self.pos[0], self.pos[2]],
                    self.drive.head,
                    shape,
                );
                (ground, current)
            }
        };
        let mut want = drive::NO_WAY;
        let mut speed = Fx::ZERO;
        let mut walk_direction = None;
        let mut actively_yielding = false;
        let mut has_classical_passing = false;
        let base_limits = Limits::of(&self.chassis, TICKS);
        let drive_factor = self.drive_scale.mul(self.traction_load(self.hull.load));
        let brake = response.limits(&base_limits, false).brake.mul(drive_factor);
        if self.pilot.is_none() {
            // Consume reached intermediate walker points before choosing this
            // tick's steering. Previously arrival requested NO_WAY for a full
            // tick, braking at each corner even with a clear continuation.
            if (self.leg_side_guard
                || (!self.rigs.is_empty() && self.navigation.corner_lookahead_units > 0))
                && alive
                && engine
                && self.escape_left == 0
            {
                let step_reach = if self.leg_side_guard {
                    Fx::from_ratio(self.speed, TICKS)
                } else {
                    self.drive.vel.abs().div(Fx::from_int(TICKS))
                };
                let arrival = Fx::from_ratio(self.navigation.corner_arrival_mm,
                    voxel::unit::WORLD_MM as i32).min(Fx::from_int(self.arrival))
                    .max(step_reach);
                while self.cursor + 1 < self.path.len() {
                    let p = self.path[self.cursor];
                    let dx = Fx::from_int(p[0]).sub(self.pos[0]);
                    let dz = Fx::from_int(p[1]).sub(self.pos[2]);
                    if Fx::dist_sq_wide(dx, dz) > arrival.sq_u128() { break; }
                    self.cursor += 1;
                    self.escape = 0;
                }
            }
            // Route work is shared and may take several ticks. Start toward
            // the order now; every actual step still checks fresh terrain and
            // hulls below. A refused step hands control back to the search.
            // Never charge provisionally back into a stationary hull after an
            // escape or while a tracked hull's detour search is in flight.
            let provisional_clear = if self.cursor >= self.path.len()
                && !self.omnidirectional_walk()
                && (self.searching() || self.started)
                && traffic_advice.is_none()
            {
                if let Some(dest) = self.active_search_destination() {
                    let here = [self.pos[0], self.pos[2]];
                    let dest_f = dest.map(Fx::from_int);
                    let d = [dest_f[0].sub(here[0]), dest_f[1].sub(here[1])];
                    let dist = Fx::hypot(d[0], d[1]);
                    let max_probe = if self.may_start || self.hunt.is_some() {
                        48
                    } else {
                        (2 * self.navigation.corner_lookahead_units.max(0)).min(48)
                    };
                    let probe_d = dist.min(Fx::from_int(max_probe));
                    let head_d = dist.min(Fx::from_int(max_probe.min(32)));
                    let goal_way = if dist > Fx::ONE {
                        angle::atan2(d[1].raw(), d[0].raw())
                    } else {
                        self.drive.head
                    };
                    self.passing_hull_clear(b, others, goal_way, probe_d, false)
                        && self.passing_hull_clear(
                            b,
                            others,
                            self.drive.head,
                            head_d,
                            false,
                        )
                } else {
                    true
                }
            } else {
                true
            };
            let provisional = self.cursor >= self.path.len()
                && !(self.escape > 0 && (self.searching() || self.started))
                && provisional_clear
                && (!self.blocked
                    || traffic_advice.is_some_and(|hint| {
                        hint.way.is_some() || hint.yield_priority || hint.oncoming_gap.is_some()
                    }))
                && !self.needs_recovery && self.destination.is_some();
            if alive && engine && self.escape_left == 0
                && (self.cursor < self.path.len() || provisional) {
                let original = if provisional { self.active_search_destination().unwrap() }
                    else { self.path[self.cursor] }.map(Fx::from_int);
                let original_way = angle::atan2(
                    original[1].sub(self.pos[2]).raw(),
                    original[0].sub(self.pos[0]).raw(),
                );
                let original_alignment =
                    angle::cos(angle::diff(original_way, self.drive.head)).max(Fx::ZERO);
                let steering = if provisional { None } else {
                    self.moving_steering_with_probe(
                        w,
                        b,
                        others,
                        rubble,
                        original_way,
                        original_alignment,
                        Some(&mut ground),
                    )
                };
                if steering.is_some_and(|s| s.passed) {
                    self.cursor += 1;
                    self.escape = 0;
                }
                let goal = if provisional { self.active_search_destination().unwrap() } else { self.path[self.cursor] };
                let dx = Fx::from_int(goal[0]).sub(self.pos[0]);
                let dz = Fx::from_int(goal[1]).sub(self.pos[2]);
                let arrival = if !provisional
                    && (self.partial_path
                        || self.cursor + 1 < self.path.len()
                        || self.retargeted_path())
                {
                    let base_corner = Fx::from_ratio(
                        self.navigation.corner_arrival_mm,
                        voxel::unit::WORLD_MM as i32,
                    )
                    .min(Fx::from_int(self.arrival))
                    // At 20 Hz a fast unit's full step can exceed the 5 cm
                    // corner radius and overshoot straight intermediate waypoints.
                    .max(if self.leg_side_guard {
                        Fx::from_ratio(self.speed, TICKS)
                    } else {
                        self.drive.vel.abs().div(Fx::from_int(TICKS))
                    });
                    let uneven_biped = self.leg_side_guard && {
                        let gx = goal[0].clamp(0, w.nx as i32 - 1) as u32 / 8;
                        let gz = goal[1].clamp(0, w.nz as i32 - 1) as u32 / 8;
                        let flat_tile = w
                            .prepared_floor_tile(gx, gz, self.navigation.fell.materials)
                            .is_some_and(|[lo, hi]| lo == hi);
                        !flat_tile
                            || rubble.touches([goal[0] - 4, goal[1] - 4], [goal[0] + 4, goal[1] + 4])
                    };
                    let multiped_partial_end = !self.rigs.is_empty()
                        && !self.leg_side_guard
                        && self.partial_path
                        && self.cursor + 1 == self.path.len();
                    (if multiped_partial_end {
                        base_corner.max(Fx::from_int(self.navigation.cell_units))
                    } else if uneven_biped {
                        base_corner.max(Fx::from_int(3))
                    } else {
                        base_corner
                    })
                    .min(Fx::from_int(self.arrival))
                } else {
                    Fx::from_int(self.arrival)
                };
                let orbit_passed = !provisional
                    && steering.is_none()
                    && self.cursor + 1 < self.path.len()
                    && {
                        let next = self.path[self.cursor + 1];
                        let lx = Fx::from_int(next[0] - goal[0]);
                        let lz = Fx::from_int(next[1] - goal[1]);
                        let r_orb = Fx::from_int(self.navigation.cell_units + 2);
                        let non_reversal = if !self.rigs.is_empty() {
                            true
                        } else {
                            lx.mul(angle::cos(self.drive.head))
                                .add(lz.mul(angle::sin(self.drive.head)))
                                > Fx::ZERO
                        };
                        non_reversal
                            && Fx::dist_sq_wide(dx, dz) <= r_orb.sq_u128()
                            && dx.mul(lx).add(dz.mul(lz)) <= Fx::ZERO
                            && Fx::from_int(next[0])
                                .sub(self.pos[0])
                                .mul(lx)
                                .add(Fx::from_int(next[1]).sub(self.pos[2]).mul(lz))
                                > Fx::ZERO
                            && {
                                let nway = angle::atan2(
                                    Fx::from_int(next[1]).sub(self.pos[2]).raw(),
                                    Fx::from_int(next[0]).sub(self.pos[0]).raw(),
                                );
                                self.passing_way_clear(
                                    w,
                                    &mut ground,
                                    shape,
                                    nway,
                                    nway,
                                    Fx::from_int(8),
                                ) && (!self.rigs.is_empty()
                                    || self.passing_hull_clear(
                                        b,
                                        others,
                                        nway,
                                        Fx::from_int(8),
                                        false,
                                    ))
                            }
                    };
                if Fx::dist_sq_wide(dx, dz) <= arrival.sq_u128() || orbit_passed {
                    if provisional {
                        if self.damage_detour.is_some() {
                            self.next_plan = tick.saturating_add(1);
                        } else {
                            self.destination = None;
                            self.escape = 0;
                            self.hunt = None;
                            self.coarse = None;
                        }
                    } else {
                    self.cursor += 1;
                    self.escape = 0;
                    // A fine search can end on a neighbouring standable tile.
                    // Keep the player's last few metres if the walking motor
                    // now has an unobstructed corridor to the actual order.
                    // The direct probe never starts a search or moves the hull.
                    if self.cursor == self.path.len()
                        && !self.partial_path
                        && !self.rigs.is_empty()
                        && self.route.is_empty()
                        && self.damage_detour.is_none()
                        && !self.searching()
                    {
                        if let Some(d) = self.destination {
                            let ring = 4 * self.navigation.cell_units;
                            let gap = [0, 1].map(|a| {
                                Fx::from_int(d[a]).sub(self.pos[2 * a]).abs()
                            });
                            if d != goal
                                && (0..2).all(|a| (d[a] - goal[a]).abs() <= ring)
                                && gap[0].max(gap[1]) > Fx::from_int(self.arrival)
                            {
                                self.direct_walker_path(w, d, b, others, rubble);
                            }
                        }
                    }
                    if self.cursor == self.path.len()
                        && !self.partial_path
                        && self.rigs.is_empty()
                        && self.route.is_empty()
                    {
                        if let Some(d) = self.destination {
                            let goal = self.path[self.cursor - 1];
                            let ring = 4 * self.navigation.cell_units;
                            if d != goal && (0..2).all(|a| (d[a] - goal[a]).abs() <= ring)
                            {
                                let rem_x = Fx::from_int(d[0]).sub(self.pos[0]);
                                let rem_z = Fx::from_int(d[1]).sub(self.pos[2]);
                                let rem_d = rem_x.mul(rem_x).add(rem_z.mul(rem_z)).sqrt();
                                let end_head = if rem_d > Fx::ONE {
                                    angle::atan2(rem_z.raw(), rem_x.raw())
                                } else {
                                    self.drive.head
                                };
                                let here = [self.pos[0], self.pos[2]];
                                let in_bounds = d[0] >= EDGE
                                    && d[1] >= EDGE
                                    && d[0] < w.nx as i32 - EDGE
                                    && d[1] < w.nz as i32 - EDGE;
                                let terrain_clear = in_bounds
                                    && !ground
                                        .pose_crush_flag(d.map(Fx::from_int), end_head, shape)
                                        .refused()
                                    && steering::walker_corridor_poses_clear_with_probe(
                                        &mut ground,
                                        shape,
                                        here,
                                        here,
                                        None,
                                        self.drive.head,
                                        end_head,
                                        8,
                                    )
                                    && steering::walker_corridor_poses_clear_with_probe(
                                        &mut ground,
                                        shape,
                                        here,
                                        d.map(Fx::from_int),
                                        None,
                                        end_head,
                                        end_head,
                                        4,
                                    );
                                let settled_clear = terrain_clear && {
                                    let own = Obstacle::of(self, b);
                                    let mut cand = own;
                                    cand.head = end_head;
                                    let mut end_padded = cand;
                                    end_padded.pos[0] = Fx::from_int(d[0]);
                                    end_padded.pos[2] = Fx::from_int(d[1]);
                                    let pad = Fx::from_int(self.navigation.plan_margin)
                                        .max(HULL_CONTACT_SLOP);
                                    end_padded.half = end_padded.half.map(|h| h.add(pad));
                                    let dir = [angle::cos(end_head), angle::sin(end_head)];
                                    !others.iter().filter(|o| !o.has_goal).any(|o| {
                                        if end_padded.overlaps_obstacle(o)
                                            && end_padded.penetration(o) > Fx::ZERO
                                        {
                                            return true;
                                        }
                                        for num in [1, 2, 3, 4] {
                                            let step_d = rem_d.mul(Fx::from_ratio(num, 4));
                                            let mut step_cand = cand;
                                            step_cand.pos[0] = here[0].add(dir[0].mul(step_d));
                                            step_cand.pos[2] = here[1].add(dir[1].mul(step_d));
                                            if hull_contact_blocks(&own, &step_cand, o) {
                                                return true;
                                            }
                                        }
                                        false
                                    })
                                };
                                if settled_clear {
                                    self.path.push(d);
                                }
                            }
                        }
                    }
                    let reached_end = self.cursor == self.path.len();
                    let completed_order = reached_end
                        && !self.partial_path
                        && self.destination.is_some_and(|d| {
                            let goal = self.path[self.cursor - 1];
                            let ring = 4 * self.navigation.cell_units;
                            (0..2).all(|a| (d[a] - goal[a]).abs() <= ring)
                        });
                    if completed_order {
                        // A pending replacement must not revive a completed
                        // order or overwrite the next prefix/patrol request.
                        self.hunt = None;
                        self.coarse = None;
                    }
                    if reached_end && !completed_order {
                        // Keep the player's goal and patrol waypoint. The next tick
                        // requests a continuation under the normal start allowance.
                        self.path.clear();
                        self.cursor = 0;
                        self.next_plan = tick.saturating_add(1);
                    } else if completed_order {
                        self.destination = None;
                        self.damage_detour = None;
                    }
                    if completed_order && !self.route.is_empty() {
                        self.waypoint = (self.waypoint + 1) % self.route.len();
                        if self.waypoint == 0 {
                            self.laps += 1;
                        }
                    }
                    }
                } else {
                    let mut aim = steering.map_or([dx, dz], |s| s.delta);
                    want = steering.map_or(original_way, |s| s.way);
                    let base_speed = Fx::from_int(self.speed)
                        .mul(response.engine)
                        .mul(response.traction);
                    speed = base_speed;
                    if let Some(hint) = traffic_advice {
                        speed = speed.min(hint.speed);
                        if !self.rigs.is_empty()
                            && hint.speed <= base_speed.mul(Fx::from_ratio(1, 3))
                        {
                            actively_yielding = true;
                        }
                    }
                    let mut single_lane_retreat: Option<i32> = None;
                    let passing = traffic_advice.and_then(|hint| {
                        let goal_dist = Fx::hypot(dx, dz);
                        let probe_dist = Fx::from_int(16).min(goal_dist);
                        let ov_hull_dist = Fx::from_int(48).min(goal_dist);
                        if provisional {
                            if let Some(way) = hint.way {
                                if self.rigs.is_empty() {
                                    return Some(way);
                                }
                                let ok = self.passing_way_clear(
                                    w,
                                    &mut ground,
                                    shape,
                                    way,
                                    original_way,
                                    probe_dist,
                                ) && self.passing_hull_clear(
                                    b,
                                    others,
                                    way,
                                    probe_dist,
                                    hint.is_overtake,
                                );
                                if ok {
                                    return Some(way);
                                }
                            }
                            if !hint.yield_priority || hint.oncoming_gap.is_none() {
                                return None;
                            }
                        }
                        if let Some(way) = hint.way {
                            let way_ok = !provisional
                                && self.passing_way_clear(
                                    w,
                                    &mut ground,
                                    shape,
                                    way,
                                    original_way,
                                    probe_dist,
                                )
                                && self.passing_hull_clear(
                                    b,
                                    others,
                                    way,
                                    if hint.is_overtake { ov_hull_dist } else { probe_dist },
                                    hint.is_overtake,
                                );
                            if way_ok {
                                if hint.is_overtake
                                    && self.passing_hull_clear(b, others, way, ov_hull_dist, true)
                                {
                                    speed = speed.max(base_speed.mul(Fx::from_ratio(3, 4)));
                                }
                                return Some(way);
                            }
                        }
                        if hint.is_overtake {
                            if let Some(alt) = hint.alt_way {
                                if self.passing_way_clear(
                                    w,
                                    &mut ground,
                                    shape,
                                    alt,
                                    original_way,
                                    probe_dist,
                                ) && self
                                    .passing_hull_clear(b, others, alt, ov_hull_dist, true)
                                {
                                    speed = speed.max(base_speed.mul(Fx::from_ratio(3, 4)));
                                    return Some(alt);
                                }
                            }
                            return None;
                        }
                        let alt_terrain_ok = hint.alt_way.is_some_and(|alt| {
                            self.passing_way_clear(w, &mut ground, shape, alt, original_way, probe_dist)
                        });
                        if alt_terrain_ok {
                            if let Some(alt) = hint.alt_way {
                                if self.passing_hull_clear(b, others, alt, ov_hull_dist, true) {
                                    return Some(alt);
                                }
                            }
                        }
                        let route_hull_blocked =
                            !self.passing_hull_clear(b, others, original_way, probe_dist, true);
                        let alt_hull_ok = alt_terrain_ok
                            && hint.alt_way.is_some_and(|alt| {
                                self.passing_hull_clear(b, others, alt, probe_dist, true)
                            });
                        if !alt_terrain_ok || (route_hull_blocked && !alt_hull_ok) {
                            if !hint.yield_priority {
                                speed = base_speed;
                            } else if let Some(gap) = hint.oncoming_gap {
                                let portal_ticks = self.active_walking_terrain().portal_replan_ticks;
                                self.next_plan = self.next_plan.min(
                                    tick.saturating_add(portal_ticks),
                                );
                                let min_side = Fx::from_int(18);
                                let left_way = angle::norm(original_way - angle::QUARTER);
                                let right_way = angle::norm(original_way + angle::QUARTER);
                                let left_shoulder = self.passing_way_clear(
                                    w, &mut ground, shape, left_way, left_way, min_side,
                                );
                                let right_shoulder = self.passing_way_clear(
                                    w, &mut ground, shape, right_way, right_way, min_side,
                                );
                                if gap <= Fx::from_int(104) {
                                    let shoulder_dist = Fx::from_int(14);
                                    let pull_deg = if self.leg_side_guard {
                                        68
                                    } else if !self.rigs.is_empty() {
                                        55
                                    } else {
                                        40
                                    };
                                    let pull_ang = pull_deg * angle::FULL / 360;
                                    let pull_left = angle::norm(original_way - pull_ang);
                                    let pull_right = angle::norm(original_way + pull_ang);
                                    let prefer_right = hint
                                        .way
                                        .is_some_and(|w_way| angle::diff(w_way, original_way) > 0);
                                    let (first_pull, second_pull, first_90, second_90) =
                                        if prefer_right {
                                            (
                                                right_shoulder.then_some(pull_right),
                                                left_shoulder.then_some(pull_left),
                                                (self.leg_side_guard && right_shoulder)
                                                    .then_some(right_way),
                                                (self.leg_side_guard && left_shoulder)
                                                    .then_some(left_way),
                                            )
                                        } else {
                                            (
                                                left_shoulder.then_some(pull_left),
                                                right_shoulder.then_some(pull_right),
                                                (self.leg_side_guard && left_shoulder)
                                                    .then_some(left_way),
                                                (self.leg_side_guard && right_shoulder)
                                                    .then_some(right_way),
                                            )
                                        };
                                    for side_way in [first_pull, second_pull, first_90, second_90]
                                        .into_iter()
                                        .flatten()
                                    {
                                        if self.passing_way_clear(
                                            w,
                                            &mut ground,
                                            shape,
                                            side_way,
                                            original_way,
                                            shoulder_dist,
                                        ) && self.passing_hull_clear(
                                            b,
                                            others,
                                            side_way,
                                            shoulder_dist,
                                            true,
                                        ) {
                                            speed = base_speed.mul(Fx::from_ratio(3, 5));
                                            actively_yielding = true;
                                            return Some(side_way);
                                        }
                                    }
                                }
                                let pair_span = hint.pair_width.max(Fx::from_int(
                                    2 * shape.half[1] + self.navigation.plan_margin + 4,
                                ));
                                let two_lane_for_pair = self.passing_way_clear(
                                    w, &mut ground, shape, left_way, left_way, pair_span,
                                ) || self.passing_way_clear(
                                    w, &mut ground, shape, right_way, right_way, pair_span,
                                );
                                if !two_lane_for_pair && gap <= Fx::from_int(112) {
                                    let base_rev = angle::norm(original_way + angle::FULL / 2);
                                    let rev_skew = angle::FULL / 18;
                                    let rev_dist = Fx::from_int(12);
                                    for r_way in [
                                        base_rev,
                                        angle::norm(base_rev - rev_skew),
                                        angle::norm(base_rev + rev_skew),
                                    ] {
                                        if self.passing_way_clear(
                                            w, &mut ground, shape, r_way, r_way, rev_dist,
                                        ) && self.passing_hull_clear(
                                            b, others, r_way, rev_dist, true,
                                        ) {
                                            single_lane_retreat = Some(r_way);
                                            break;
                                        }
                                    }
                                    if single_lane_retreat.is_none() && route_hull_blocked {
                                        actively_yielding = true;
                                        speed = Fx::ZERO;
                                    }
                                } else if route_hull_blocked {
                                    actively_yielding = true;
                                    speed = Fx::ZERO;
                                }
                            }
                        }
                        None
                    });
                    has_classical_passing = passing.is_some() || single_lane_retreat.is_some();
                    if let Some(way) = passing {
                        want = way;
                        // A heading is enough for the local transmission; the
                        // original goal below still determines when to brake.
                        aim = [angle::cos(way), angle::sin(way)].map(|v|
                            v.mul(Fx::from_int(self.navigation.corner_lookahead_units.max(1))));
                    }
                    let alignment = if passing.is_some() {
                        angle::cos(angle::diff(want, self.drive.head)).max(Fx::ZERO)
                    } else { steering.map_or(original_alignment, |s| s.alignment) };
                    // A checked, rounded corner is not a stop. Brake for the
                    // a little beyond the short steering preview, capped by
                    // the conservative distance to the following waypoint.
                    // Real terrain and hull contact are still checked each tick.
                    let next_wp = self.path.get(self.cursor + 1).copied();
                    let exit_speed = if !self.rigs.is_empty() {
                        if let Some(next) = next_wp {
                            let here = self.path[self.cursor];
                            let leg_next = [
                                Fx::from_int(next[0] - here[0]),
                                Fx::from_int(next[1] - here[1]),
                            ];
                            if leg_next == [Fx::ZERO, Fx::ZERO] {
                                Fx::ZERO
                            } else {
                                let next_way = angle::atan2(leg_next[1].raw(), leg_next[0].raw());
                                let bend = angle::diff(next_way, original_way).abs();
                                let rounded_turn = self.navigation.corner_lookahead_units > 0
                                    && (self.leg_side_guard
                                        || steering.is_some_and(|s| s.rounded));
                                let heavy_holonomic =
                                    self.leg_side_guard && b.mm > voxel::unit::WORLD_MM;
                                let max_bend = if heavy_holonomic {
                                    angle::FULL / 2 + 1
                                } else if rounded_turn {
                                    115 * angle::FULL / 360
                                } else if self.leg_side_guard
                                    || steering.is_some_and(|s| s.rounded)
                                {
                                    80 * angle::FULL / 360
                                } else {
                                    (self.navigation.straight_through_deg * angle::FULL / 360)
                                        .max(base_limits.pivot) + 1
                                };
                                if bend < max_bend {
                                    let min_floor = if rounded_turn {
                                        Fx::from_ratio(25, 100)
                                    } else if heavy_holonomic {
                                        Fx::from_ratio(20, 100)
                                    } else {
                                        Fx::ZERO
                                    };
                                    let cos_speed = speed.mul(angle::cos(bend).max(min_floor));
                                    if !self.leg_side_guard
                                        && self.navigation.corner_lookahead_units > 0
                                    {
                                        cos_speed.min(steering::fillet_exit_speed(
                                            bend,
                                            self.navigation.corner_lookahead_units,
                                            base_limits.turn,
                                            TICKS,
                                            speed,
                                            min_floor,
                                        ))
                                    } else {
                                        cos_speed
                                    }
                                } else {
                                    Fx::ZERO
                                }
                            }
                        } else if (self.leg_side_guard && self.partial_path
                            || !self.rigs.is_empty()
                                && self.navigation.global_nodes > 0
                                && (self.retargeted_path() || self.partial_path))
                            && !provisional
                            && !self.blocked
                            && !self.needs_recovery
                        {
                            self.destination.map_or(Fx::ZERO, |dest| {
                                let here = self.path[self.cursor];
                                let rem = [
                                    Fx::from_int(dest[0] - here[0]),
                                    Fx::from_int(dest[1] - here[1]),
                                ];
                                if rem[0].abs().max(rem[1].abs()) <= Fx::from_int(self.arrival) {
                                    Fx::ZERO
                                } else {
                                    let dest_way = angle::atan2(rem[1].raw(), rem[0].raw());
                                    let bend = angle::diff(dest_way, original_way).abs();
                                    if bend <= 60 * angle::FULL / 360 {
                                        speed
                                            .mul(angle::cos(bend).max(Fx::ZERO))
                                            .mul(Fx::from_ratio(1, 2))
                                    } else {
                                        Fx::ZERO
                                    }
                                }
                            })
                        } else {
                            Fx::ZERO
                        }
                    } else if !steering.is_some_and(|s| s.rounded) {
                        next_wp.map_or(Fx::ZERO, |next| {
                            let here = self.path[self.cursor];
                            let leg_next = [
                                Fx::from_int(next[0] - here[0]),
                                Fx::from_int(next[1] - here[1]),
                            ];
                            if leg_next == [Fx::ZERO, Fx::ZERO] {
                                Fx::ZERO
                            } else {
                                let next_way = angle::atan2(leg_next[1].raw(), leg_next[0].raw());
                                let turn_err = angle::diff(next_way, self.drive.head).abs();
                                let straight_limit =
                                    (self.navigation.straight_through_deg * angle::FULL / 360)
                                        .max(base_limits.pivot);
                                if turn_err <= straight_limit {
                                    drive::corner_speed(
                                        leg_next,
                                        turn_err,
                                        base_limits.turn,
                                        TICKS,
                                        speed,
                                    )
                                } else {
                                    Fx::ZERO
                                }
                            }
                        })
                    } else {
                        Fx::ZERO
                    };
                    let distance = steering::braking_distance(
                        [self.pos[0], self.pos[2]],
                        if steering.is_some_and(|s| s.rounded) {
                            aim
                        } else {
                            [dx, dz]
                        },
                        next_wp,
                        steering.is_some_and(|s| s.rounded) || self.omnidirectional_walk(),
                    );
                    speed = drive::stopping_speed_to(
                        distance,
                        brake,
                        crate::TICKS_PER_SECOND,
                        speed,
                        exit_speed,
                    );
                    // On a checked route, keep rolling through a modest
                    // forward-facing correction even when the large rounded
                    // preview is unavailable. Tracked hulls pivot on the spot
                    // from standstill or when a stationary hull blocks their
                    // current heading so they never charge back into a building
                    // before turning onto the detour leg.
                    let rolling_correction = if !self.omnidirectional_walk() {
                        steering.is_none()
                            && alignment > Fx::from_ratio(25, 100)
                            && (alignment > Fx::from_ratio(self.alignment, 100)
                                || self.passing_hull_clear(
                                    b,
                                    others,
                                    self.drive.head,
                                    Fx::from_int(44),
                                    false,
                                ))
                    } else {
                        steering.is_none() && alignment > Fx::from_ratio(25, 100)
                    };
                    let sharp_rolling_clear = if !self.rigs.is_empty()
                        && !self.leg_side_guard
                        && self.navigation.corner_lookahead_units > 0
                        && self.escape_left == 0
                        && steering.is_none()
                        && passing.is_none()
                        && alignment <= Fx::from_ratio(42, 100)
                    {
                        let coast_dist = Fx::from_int(16);
                        let mid_way = angle::norm(
                            self.drive.head + angle::diff(want, self.drive.head) / 2,
                        );
                        self.passing_way_clear(w, &mut ground, shape, self.drive.head, want, coast_dist)
                            && self.passing_way_clear(w, &mut ground, shape, mid_way, want, coast_dist)
                            && self.passing_hull_clear(b, others, self.drive.head, coast_dist, true)
                    } else {
                        true
                    };
                    let pre_corner_speed = speed;
                    if !self.omnidirectional_walk() && (steering.is_some() || rolling_correction || passing.is_some()) {
                        speed = drive::corner_speed(
                            aim,
                            angle::diff(want, self.drive.head),
                            base_limits.turn,
                            TICKS,
                            speed,
                        );
                        if !self.rigs.is_empty() && steering.is_none() && passing.is_none() {
                            speed = speed.min(steering::regulated_turn_speed(
                                aim,
                                self.drive.head,
                                base_limits.turn,
                                TICKS,
                                self.navigation.corner_lookahead_units,
                                speed,
                            ));
                        }
                        if self.rigs.len() >= 4
                            && self.navigation.corner_lookahead_units > 0
                            && passing.is_none()
                            && sharp_rolling_clear
                        {
                            let rolling_floor = pre_corner_speed
                                .min(base_speed.mul(Fx::from_ratio(25, 100)));
                            speed = speed.max(rolling_floor);
                        }
                    }
                    let threshold = if steering.is_some() || passing.is_some() {
                        self.navigation.moving_turn_alignment_pct
                    } else if rolling_correction {
                        25
                    } else {
                        self.alignment
                    };
                    // A short final order behind a tracked hull does not
                    // require a half-turn. Beside a wall that pivot may be
                    // impossible even though the straight rear lane is open.
                    // Use the existing low-speed reverse gear; normal braking
                    // and live pose/contact checks still govern each step.
                    let reverse = (steering.is_none()
                        && passing.is_none()
                        && (!self.partial_path
                            || self.drive.vel < Fx::ZERO
                            || self.wall_blocks_in_place_turn(b, others)
                            || (self.path.len() == 1
                                && ground
                                    .pose_crush_flag(
                                        [self.pos[0], self.pos[2]],
                                        self.drive.head,
                                        nav::vehicle::Shape {
                                            reach: if shape.span >= 2 {
                                                self.navigation.plan_margin.max(0)
                                            } else {
                                                0
                                            },
                                            ..shape
                                        },
                                    )
                                    .refused()))
                        && self.cursor + 1 >= self.path.len())
                        .then(|| self.reverse_aim(goal, b))
                        .flatten();
                    if self.omnidirectional_walk() {
                        // Bipeds and 8-legged radial walkers step along the aim
                        // vector while their torso/carapace slews toward `want`.
                        let length = Fx::hypot(aim[0], aim[1]);
                        walk_direction = Some([aim[0].div(length), aim[1].div(length)]);
                        if !self.leg_side_guard {
                            speed = speed.mul(alignment.max(Fx::from_ratio(55, 100)));
                        }
                    } else if let Some((reverse_way, reverse_alignment)) = reverse {
                        want = reverse_way;
                        speed = speed.mul(Fx::from_ratio(self.navigation.escape_speed_pct, 100))
                            .mul(reverse_alignment).neg();
                    } else if !self.rigs.is_empty()
                        && !self.leg_side_guard
                        && self.navigation.corner_lookahead_units > 0
                        && self.escape_left == 0
                        && passing.is_none()
                        && sharp_rolling_clear
                        && angle::cos(angle::diff(want, self.drive.head))
                            >= Fx::from_ratio(
                                if self.rigs.len() == 4 { -71 } else { -42 },
                                100,
                            )
                    {
                        let min_align = if self.rigs.len() == 4 {
                            Fx::from_ratio(22, 100)
                        } else {
                            Fx::from_ratio(25, 100)
                        };
                        speed = speed.mul(alignment.max(min_align));
                    } else if !self.rigs.is_empty()
                        && alignment > Fx::from_ratio(
                            if passing.is_some() {
                                28
                            } else if steering.is_some() {
                                self.navigation.moving_turn_alignment_pct
                            } else {
                                42
                            },
                            100,
                        )
                    {
                        let eff_align = if passing.is_some() {
                            if !self.leg_side_guard
                                && angle::diff(want, self.drive.head).abs() > angle::FULL / 36
                            {
                                Fx::from_ratio(15, 100)
                            } else {
                                alignment.max(Fx::from_ratio(35, 100))
                            }
                        } else {
                            alignment
                        };
                        speed = speed.mul(eff_align);
                    } else if alignment > Fx::from_ratio(threshold, 100)
                        && (self.drive.vel > Fx::ZERO
                            || steering.is_some()
                            || rolling_correction
                            || angle::diff(want, self.drive.head).abs() <= base_limits.turn)
                    {
                        speed = speed.mul(alignment);
                    } else {
                        speed = Fx::ZERO;
                        // The planner reserves a pivot, not a moving curve. Finish
                        // braking along the checked segment before rotating.
                        if self.drive.vel.abs() > brake {
                            want = self.drive.head;
                        }
                    }
                    if let Some(rev_way) = single_lane_retreat {
                        actively_yielding = true;
                        let rev_spd = base_speed
                            .mul(Fx::from_ratio(self.navigation.escape_speed_pct, 100));
                        let rev_cos_gate = if !self.rigs.is_empty() {
                            Fx::from_ratio(1, 2)
                        } else {
                            Fx::from_ratio(7, 10)
                        };
                        if self.omnidirectional_walk() {
                            want = self.drive.head;
                            walk_direction = Some([angle::cos(rev_way), angle::sin(rev_way)]);
                            speed = rev_spd;
                        } else if angle::cos(angle::diff(original_way, self.drive.head))
                            >= rev_cos_gate
                        {
                            want = self.drive.head;
                            walk_direction = None;
                            speed = rev_spd.neg();
                        } else {
                            want = original_way;
                            speed = Fx::ZERO;
                        }
                    }
                }
            }
            // Repeat recovery only after a net move of at least half a navigation
            // cell. Returning to the same spot cannot renew the cycle forever.
            if self.escape > 0 && self.escape_left == 0 {
                let dx = self.pos[0].sub(self.recovery_origin[0]);
                let dz = self.pos[2].sub(self.recovery_origin[1]);
                let clear_dist = if !self.omnidirectional_walk() {
                    Fx::from_ratio(self.navigation.cell_units, 2)
                } else if self.escape >= ESCAPES {
                    Fx::from_int(self.navigation.cell_units)
                } else {
                    Fx::from_int(28)
                };
                if (self.escape >= ESCAPES || self.omnidirectional_walk())
                    && Fx::dist_sq_wide(dx, dz) >= clear_dist.sq_u128()
                {
                    self.escape = 0;
                }
            }
            if actively_yielding {
                self.blocked_ticks = 0;
            }
            let crater_rim_rejected = self.rigs.len() >= 4
                && !self.partial_path
                && !actively_yielding
                && self.escape_left == 0
                && self.blocked_ticks >= 3
                && !self.searching()
                && want != drive::NO_WAY
                && (self.feet.iter().enumerate().any(|(i, f)| {
                    !self.legs_lost[i]
                        && !self.legs_buckled[i]
                        && !f.planted()
                        && f.support.readiness == crate::gait::Readiness::Rejected
                }));
            if alive && engine && crater_rim_rejected {
                let old_path_first = self.path.get(self.cursor).copied();
                self.try_unwedge_start_avoiding(
                    w,
                    b,
                    others,
                    rubble,
                    None,
                    Some(want),
                    Some(&mut ground),
                );
                if let Some(&new_pt) = self.path.first() {
                    if Some(new_pt) != old_path_first {
                        self.blocked_ticks = 0;
                        self.escape = 0;
                        let dx_n = Fx::from_int(new_pt[0]).sub(self.pos[0]);
                        let dz_n = Fx::from_int(new_pt[1]).sub(self.pos[2]);
                        want = angle::atan2(dz_n.raw(), dx_n.raw());
                        speed = Fx::ZERO;
                    }
                }
            }
            if alive
                && engine
                && !actively_yielding
                // Recovery serves a route. A wreck landing on a parked
                // hull must not restart its motor while it holds position.
                && self.has_recovery_goal()
                && self.blocked_ticks >= self.navigation.recovery_ticks
                && self.escape_left == 0
                && !self.searching()
                && self.escape < ESCAPES
            {
                if self.escape == 0 {
                    self.recovery_origin = [self.pos[0], self.pos[2]];
                }
                let base_esc_ticks = self.navigation.escape_ticks;
                self.escape_left = if !self.omnidirectional_walk() {
                    let sh = self.shape(b);
                    let hx = Fx::from_int(sh.half[0]);
                    let hz = Fx::from_int(sh.half[1]);
                    let diag = hx.mul(hx).add(hz.mul(hz)).sqrt();
                    let need = diag.sub(hx.min(hz)).add(Fx::from_int(
                        self.navigation.plan_margin + self.navigation.cell_units + 2,
                    ));
                    let esc_vel = Fx::from_int(self.speed)
                        .mul(response.engine)
                        .mul(response.traction)
                        .mul(Fx::from_ratio(self.navigation.escape_speed_pct.max(1), 100));
                    let accel = response
                        .limits(&base_limits, false)
                        .accel
                        .mul(drive_factor);
                    if esc_vel > Fx::ZERO && accel > Fx::ZERO {
                        let max_ticks = base_esc_ticks.saturating_mul(4);
                        let mut v = Fx::ZERO;
                        let mut covered = Fx::ZERO;
                        let mut t = 0u32;
                        while t < max_ticks && covered < need {
                            v = v.add(accel).min(esc_vel);
                            covered = covered.add(v.div(Fx::from_int(TICKS)));
                            t += 1;
                        }
                        t.max(base_esc_ticks)
                    } else {
                        base_esc_ticks
                    }
                } else {
                    base_esc_ticks
                };
                self.recovery_head = if self.omnidirectional_walk() && want != drive::NO_WAY {
                    want
                } else {
                    self.drive.head
                };
                self.blocked_ticks = 0;
                self.escape = self.escape.wrapping_add(1);
            } else if alive
                && engine
                && !self.rigs.is_empty()
                && !actively_yielding
                && self.escape >= ESCAPES
                && self.escape_left == 0
                && self.blocked_ticks >= self.navigation.recovery_ticks
                && !self.searching()
                && want != drive::NO_WAY
            {
                let old_path_first = self.path.get(self.cursor).copied();
                self.blocked_ticks = 0;
                self.try_unwedge_start_avoiding(
                    w,
                    b,
                    others,
                    rubble,
                    None,
                    Some(want),
                    Some(&mut ground),
                );
                if let Some(&new_pt) = self.path.first() {
                    if Some(new_pt) != old_path_first {
                        self.escape = 0;
                        let dx_n = Fx::from_int(new_pt[0]).sub(self.pos[0]);
                        let dz_n = Fx::from_int(new_pt[1]).sub(self.pos[2]);
                        want = angle::atan2(dz_n.raw(), dx_n.raw());
                        speed = Fx::ZERO;
                    }
                }
            }
            if self.escape_left > 0 && alive && engine {
                // Astern, ahead, then astern and ahead turning each way, the
                // turn from the first tick: a hull wedged on one side leaves by
                // the other, and one whose every turn is refused where it
                // stands turns while it moves.
                let attempt = self.escape.wrapping_sub(1) % ESCAPES;
                let mut astern = attempt.is_multiple_of(2);
                let sign = match attempt {
                    0 | 1 => 0,
                    2 | 5 => 1,
                    _ => -1,
                };
                let mut turn = sign * self.navigation.recovery_turn_deg * angle::FULL / 360;
                if self.omnidirectional_walk() {
                    let rec_turn = self.navigation.recovery_turn_deg * angle::FULL / 360;
                    let esc_off = match attempt {
                        0 => angle::HALF,
                        1 => angle::HALF.wrapping_add(rec_turn),
                        2 => angle::HALF.wrapping_sub(rec_turn),
                        3 => -rec_turn,
                        4 => rec_turn,
                        _ => 0,
                    };
                    let esc_way = angle::norm(self.recovery_head.wrapping_add(esc_off));
                    want = self.drive.head;
                    walk_direction = Some([angle::cos(esc_way), angle::sin(esc_way)]);
                    speed = Fx::from_int(self.speed)
                        .mul(response.engine)
                        .mul(response.traction)
                        .mul(Fx::from_ratio(self.navigation.escape_speed_pct, 100));
                } else {
                    {
                        let head_dir = [
                            angle::cos(self.recovery_head),
                            angle::sin(self.recovery_head),
                        ];
                        let backed = self.recovery_origin[0]
                            .sub(self.pos[0])
                            .mul(head_dir[0])
                            .add(self.recovery_origin[1].sub(self.pos[2]).mul(head_dir[1]));
                        let astern_way = angle::norm(self.recovery_head + angle::HALF);
                        let ahead_clear = self.straight_escape_clear(
                            w,
                            &mut ground,
                            b,
                            others,
                            self.recovery_head,
                            self.recovery_head,
                            Fx::from_int(32),
                        );
                        let astern_clear = self.straight_escape_clear(
                            w,
                            &mut ground,
                            b,
                            others,
                            self.recovery_head,
                            astern_way,
                            Fx::from_int(24),
                        );
                        if !astern
                            && astern_clear
                            && (!ahead_clear
                                || backed >= Fx::from_int(2 * self.navigation.cell_units))
                        {
                            astern = true;
                        }
                        if turn != 0 && astern && astern_clear {
                            let step_yaw = turn.signum() * (angle::FULL / 36);
                            let check_head = angle::norm(self.recovery_head + step_yaw);
                            if !self.turn_escape_clear(&mut ground, b, others, check_head) {
                                turn = 0;
                            }
                        }
                    }
                    want = angle::norm(self.recovery_head + turn);
                    walk_direction = None;
                    let pct = self.navigation.escape_speed_pct * if astern { -1 } else { 1 };
                    speed = Fx::from_int(self.speed)
                        .mul(response.engine)
                        .mul(response.traction)
                        .mul(Fx::from_ratio(pct, 100));
                }
            }
        } else if let Some([throttle, turn]) = self.pilot.filter(|_| alive && engine) {
            speed = Fx::from_int(self.speed)
                .mul(response.engine)
                .mul(response.traction)
                .mul(Fx::from_int(i32::from(throttle)));
            if throttle != 0 {
                want = self.drive.head;
            }
            if turn != 0 {
                // A rolling heading target requests sustained steering; advance
                // still applies the installed turn rate and angular acceleration.
                want = angle::norm(
                    self.drive.head + i32::from(turn) * base_limits.pivot.max(base_limits.turn),
                );
            }
        }
        let mut lim = response.limits(&base_limits, want == drive::NO_WAY);
        if walk_direction.is_some() { lim.pivot_speed = Fx::ONE; }
        self.refresh_footing_with_probe(w, rubble, b, Some(changed), Some(&mut ground));
        let old = self.drive;
        let previous_hull=self.hull;
        let old_pos = self.pos;
        // Use the actual walking direction, independent of the torso's yaw.
        // This is phase-local input, not a second velocity history to save.
        let old_velocity = if !self.rigs.is_empty() {
            let direction = walk_direction.unwrap_or([angle::cos(old.head), angle::sin(old.head)]);
            V3::new(direction[0].mul(old.vel), Fx::ZERO, direction[1].mul(old.vel)).add(self.shove)
        } else { V3::ZERO };
        let (min_floor, max_floor) = current.floors.iter().fold(
            (current.floors[0], current.floors[0]),
            |(lo, hi), &h| (lo.min(h), hi.max(h)),
        );
        let uneven = max_floor.sub(min_floor) > Fx::from_int(self.terrain_detail);
        speed=self.surface_speed(speed,current.crush>0,uneven);
        if matches!(self.wheels, Wheels::Hybrid(_)) {
            speed = self.hybrid_approach_speed(b, &mut ground, speed, brake);
        }
        self.last_window_rejections = 0;
        self.last_window_reason = None;
        let (tick_ml_summary, limp_plan) = {
            let ml = self.active_walking_ml();
            let active_tick = alive
                && engine
                && self.carried()
                && !self.rigs.is_empty()
                && (want != drive::NO_WAY
                    || self.drive.vel != Fx::ZERO
                    || self.drive.yaw_rate != 0
                    || self.shove != V3::ZERO);
            let damaged = self.has_damaged_legs();
            if !ml.is_classical() && active_tick && (damaged || ml.is_full_ml()) {
                let gait_off = self
                    .chassis
                    .gait
                    .as_ref()
                    .map_or([0; 4], |g| crate::gait::Gait::of(g).offset);
                let root_now = self.frame(b);
                let summary = crate::walking_ml::summarize_body(
                    ml,
                    &self.rigs,
                    &self.feet,
                    &self.legs_lost,
                    &self.legs_buckled,
                    &root_now,
                    self.phase,
                    &gait_off,
                );
                let steep_tilt = self.hull.up.x.abs().add(self.hull.up.z.abs())
                    > Fx::from_ratio(14, 100);
                if ml.is_full_ml()
                    && speed != Fx::ZERO
                    && (self.shove != V3::ZERO || (steep_tilt && self.rigs.len() <= 2))
                {
                    let yaw_diff = if want == drive::NO_WAY {
                        0
                    } else {
                        angle::diff(want, old.head)
                    };
                    let proactive = crate::walking_ml::eval_motor_prefs(
                        ml,
                        &summary,
                        old.vel,
                        speed,
                        Fx::from_int(self.speed.max(1)),
                        yaw_diff,
                        old.yaw_rate,
                        lim.turn.max(1),
                        old.head,
                        self.hull.up,
                        None,
                    );
                    speed = speed.mul(proactive.proactive_speed_scale());
                }
                let plan = if damaged || (ml.is_full_ml() && self.shove != V3::ZERO) {
                    crate::walking_ml::eval_limp_hull(
                        ml,
                        &summary,
                        old.head,
                        self.hull.up,
                        self.hull.w,
                        Fx::from_int(gravity),
                    )
                } else {
                    crate::walking_ml::LimpHullPlan::default()
                };
                (Some(summary), plan)
            } else {
                (None, crate::walking_ml::LimpHullPlan::default())
            }
        };
        if limp_plan.active && self.has_damaged_legs() && speed != Fx::ZERO {
            let healthy_cnt = self
                .rigs
                .iter()
                .enumerate()
                .filter(|(i, _)| !self.legs_lost[*i] && !self.legs_buckled[*i])
                .count();
            let any_buckled = self
                .legs_buckled
                .iter()
                .take(self.rigs.len())
                .any(|&b| b);
            if any_buckled || healthy_cnt <= 4 {
                speed = speed.mul(limp_plan.speed_scale);
            }
        }
        let classical_traffic_active = traffic_advice.is_some_and(|h| {
            h.way.is_some()
                || h.alt_way.is_some()
                || h.oncoming_gap.is_some()
                || h.speed < Fx::from_int(self.speed)
        });
        let classical_intervened =
            has_classical_passing || actively_yielding || classical_traffic_active;
        let has_traffic_neighbor =
            classical_intervened || traffic_hint.is_some_and(|h| h.neighbors[0].is_some());
        // Level-2 Exteroceptive Terrain (`3x5`) + Multi-Walker Traffic (`3x4`) Steering (`v5`):
        // proactively shapes speed & steering angle BEFORE a step refusal occurs on boulders,
        // steep rims, and narrow bridge/squad crossings, with zero cost on open flat ground in `Hybrid`.
        // Arbitrate on actual classical traffic intervention (`!classical_intervened`) rather than
        // mere `following` (`traffic_advice.is_none()`), so solo straight-line walkers retain
        // `NavHead` terrain warnings while narrow head-on passing keeps a single lateral owner!
        let pre_nav_want = want;
        let mut traced_nav: Option<crate::gait::NavTrace> = None;
        let mut has_steering_neighbor = has_traffic_neighbor;
        let nav_steering = {
            let ml = self.active_walking_ml();
            let can_sample_nav = alive
                && engine
                && self.carried()
                && !self.rigs.is_empty()
                && self.pilot.is_none()
                && self.escape_left == 0
                && want != drive::NO_WAY
                && speed > Fx::ZERO;
            let eval_nav = crate::walking_ml::nav_ml_active(ml)
                && !classical_intervened
                && self.cursor < self.path.len()
                && can_sample_nav;
            if eval_nav || (self.anchor_trace.is_some() && can_sample_nav) {
                let mut body_span = Fx::from_int(8);
                for r in &self.rigs {
                    body_span = body_span.max(r.hip.x.abs()).max(r.hip.z.abs());
                }
                body_span = body_span.min(Fx::from_int(22));
                let nav_head = if let Some(dir) = walk_direction {
                    angle::atan2(dir[1].raw(), dir[0].raw())
                } else {
                    self.travel_heading()
                };
                // Merge moving/intent candidates (`traffic_hint`) and nearby static/recovering
                // unit obstacles (`others` where `!o.moving`) by exact world `(d_sq, key)` with
                // world-position dedup, then project ALL winners in one unified `nav_head` frame.
                let mut merged =
                    traffic_hint.map_or([TrafficNeighbor::default(); 3], |h| h.neighbors);
                let turn = self.navigation.recovery_turn_deg * angle::FULL / 360;
                let turn_sine = angle::sin(turn).max(Fx::from_ratio(1, 8));
                let reach = Fx::from_int(
                    4 * (shape.half[0].max(shape.half[1]) + self.navigation.cell_units),
                );
                let passing_reach = reach.div(turn_sine).max(Fx::ONE);
                if !others.is_empty() {
                    let own = Obstacle::of(self, b);
                    // Stay strictly inside `step_neighbor_region` (`LiveHulls` ADR-866 invariant)
                    // and tie-break by canonical world coordinates so `LiveHulls::candidates` and
                    // full `HullNeighbors::gather` produce 100% bit-identical `NavHead` inputs.
                    let static_reach = Fx::from_int(self.navigation.corner_lookahead_units.max(0))
                        .mul(Fx::from_int(2))
                        .add(own.half[0])
                        .add(own.half[1])
                        .add(Fx::from_int(self.navigation.plan_margin + 2))
                        .min(passing_reach);
                    let dedup_tol = Fx::from_ratio(1, 4);
                    for o in others {
                        if o.moving
                            || !own.overlaps_obstacle(o)
                            || !o.within([self.pos[0], self.pos[2]], static_reach)
                        {
                            continue;
                        }
                        if merged.iter().any(|m| {
                            m.is_some()
                                && m.pos[0].sub(o.pos[0]).abs() <= dedup_tol
                                && m.pos[1].sub(o.pos[2]).abs() <= dedup_tol
                        }) {
                            continue;
                        }
                        let rx = o.pos[0].sub(self.pos[0]);
                        let rz = o.pos[2].sub(self.pos[2]);
                        let cand = TrafficNeighbor {
                            pos: [o.pos[0], o.pos[2]],
                            vel: [Fx::ZERO, Fx::ZERO],
                            d_sq: rx.mul(rx).add(rz.mul(rz)),
                            key: (1, o.pos[0].raw(), o.pos[2].raw()),
                        };
                        if (cand.d_sq, cand.key) < (merged[2].d_sq, merged[2].key) {
                            merged[2] = cand;
                            if (merged[2].d_sq, merged[2].key) < (merged[1].d_sq, merged[1].key) {
                                merged.swap(1, 2);
                            }
                            if (merged[1].d_sq, merged[1].key) < (merged[0].d_sq, merged[0].key) {
                                merged.swap(0, 1);
                            }
                        }
                    }
                }
                let mut neighbors = [None; 3];
                if merged[0].is_some() {
                    has_steering_neighbor = true;
                    // Anchor traffic neighbor lateral sign (`dz`) to route heading (`pre_nav_want`)
                    // whenever walking forward along the route (`cos >= 0.70`), preventing hull
                    // micro-yaw over sand ripples from flipping `dz` across zero mid-pass!
                    let nb_frame_head = if angle::cos(angle::diff(pre_nav_want, nav_head))
                        >= Fx::from_ratio(7, 10)
                    {
                        pre_nav_want
                    } else {
                        nav_head
                    };
                    let spd_den = Fx::from_int(self.speed.max(1));
                    let (nc, ns) = crate::ride::heading_of(nb_frame_head);
                    let own_vx = old.vel.mul(nc);
                    let own_vz = old.vel.mul(ns);
                    for (k, nb) in merged.iter().enumerate() {
                        if !nb.is_some() {
                            continue;
                        }
                        let rx = nb.pos[0].sub(self.pos[0]);
                        let rz = nb.pos[1].sub(self.pos[2]);
                        let dx_l = rx.mul(nc).add(rz.mul(ns));
                        let dz_l = rz.mul(nc).sub(rx.mul(ns));
                        let rel_vx = own_vx.sub(nb.vel[0]);
                        let rel_vz = own_vz.sub(nb.vel[1]);
                        let closing = rel_vx.mul(nc).add(rel_vz.mul(ns));
                        let crossing = rel_vz.mul(nc).sub(rel_vx.mul(ns));
                        neighbors[k] = Some(crate::walking_ml::NeighborEye {
                            dx: crate::walking_ml::fx_ratio_i8(dx_l, passing_reach),
                            dz: crate::walking_ml::fx_ratio_i8(dz_l, passing_reach),
                            closing_vx: crate::walking_ml::fx_ratio_i8(closing, spd_den),
                            cross_vz: crate::walking_ml::fx_ratio_i8(crossing, spd_den),
                        });
                    }
                }
                let out = if eval_nav {
                    let yaw_diff = angle::diff(want, nav_head);
                    crate::walking_ml::eval_nav_steering(
                        ml,
                        w,
                        &self.yielding,
                        self.ground_pos(),
                        nav_head,
                        body_span,
                        self.step,
                        &neighbors,
                        old.vel,
                        Fx::from_int(self.speed.max(1)),
                        yaw_diff,
                        old.yaw_rate,
                        lim.turn.max(1),
                        self.rigs.len(),
                        self.blocked_ticks,
                    )
                } else {
                    crate::walking_ml::NavSteering::default()
                };
                if self.anchor_trace.is_some() {
                    let (probe_xz, dh_grid, floor_y, mut any_hazard) =
                        crate::walking_ml::inspect_nav_grid(
                            w,
                            &self.yielding,
                            self.ground_pos(),
                            nav_head,
                            body_span,
                            self.step,
                        );
                    let mut nb_trace = [crate::gait::NeighborTrace::default(); 3];
                    for k in 0..3 {
                        if let Some(neighbor) = neighbors[k] {
                            any_hazard = true;
                            nb_trace[k] = crate::gait::NeighborTrace {
                                valid: true,
                                world_pos: merged[k].pos,
                                world_vel: merged[k].vel,
                                dx: neighbor.dx,
                                dz: neighbor.dz,
                                closing_vx: neighbor.closing_vx,
                                cross_vz: neighbor.cross_vz,
                            };
                        }
                    }
                    traced_nav = Some(crate::gait::NavTrace {
                        sampled: true,
                        evaluated: eval_nav,
                        active: out.active,
                        any_hazard,
                        floor_y,
                        nav_head,
                        raw_want: pre_nav_want,
                        steered_want: pre_nav_want,
                        steer_applied: false,
                        steer_yaw_delta: out.steer_yaw_delta,
                        speed_scale: out.speed_scale,
                        veer_pref_bias: out.veer_pref_bias,
                        turn_caution: out.turn_caution,
                        dh_grid,
                        probe_xz,
                        neighbors: nb_trace,
                    });
                }
                out
            } else {
                crate::walking_ml::NavSteering::default()
            }
        };
        let mut nav_steer_applied = false;
        if nav_steering.active {
            speed = speed.mul(nav_steering.speed_scale);
            // Suppress additional `steer_yaw_delta` whenever classical `passing` / `single_lane_retreat`
            // already supplies a verified deflection, OR if the steered heading would enter terrain
            // hazard/wall within 10 world units (prevents nudging off narrow causeways or bridges).
            let steer_delta = if has_classical_passing {
                0
            } else {
                nav_steering.steer_yaw_delta
            };
            if steer_delta != 0 {
                let steered_want = angle::norm(want.wrapping_add(steer_delta));
                let check_dist = Fx::from_int(if has_steering_neighbor {
                    14
                } else {
                    10
                });
                let hull_ok = others.is_empty()
                    || self.passing_hull_clear(b, others, steered_want, check_dist, true);
                if hull_ok
                    && self.passing_way_clear(w, &mut ground, shape, steered_want, want, check_dist)
                {
                    want = steered_want;
                    nav_steer_applied = true;
                    if let Some(dir) = walk_direction.as_mut() {
                        let (dc, ds) = crate::ride::heading_of(steer_delta);
                        let nx = dir[0].mul(dc).sub(dir[1].mul(ds));
                        let nz = dir[0].mul(ds).add(dir[1].mul(dc));
                        *dir = [nx, nz];
                    }
                }
            }
        }
        if self.anchor_trace.is_some() {
            let ml_mode = self.active_walking_ml().mode;
            let healthy_cnt = self
                .rigs
                .iter()
                .enumerate()
                .filter(|(i, _)| !self.legs_lost[*i] && !self.legs_buckled[*i])
                .count();
            let damaged_cnt = self.rigs.len().saturating_sub(healthy_cnt);
            if let Some(trace) = self.anchor_trace.as_deref_mut() {
                trace.motor_command = Some((speed, want, traffic_advice.map(|h| h.speed)));
                trace.ml.mode = ml_mode;
                trace.ml.limp = crate::gait::LimpTrace {
                    active: limp_plan.active && (damaged_cnt > 0 || self.shove != V3::ZERO),
                    healthy_legs: healthy_cnt.min(255) as u8,
                    damaged_legs: damaged_cnt.min(255) as u8,
                    speed_scale: limp_plan.speed_scale,
                    sway_local_x: limp_plan.sway_local_x,
                    sway_local_z: limp_plan.sway_local_z,
                    preload_boost: limp_plan.preload_boost,
                    lift_mult: limp_plan.lift_mult,
                };
                if let Some(mut nt) = traced_nav {
                    nt.steered_want = want;
                    nt.steer_applied = nav_steer_applied;
                    trace.ml.nav = nt;
                }
            }
        }
        let (mut next, mut delta) = drive::advance(
            old,
            want,
            speed,
            &lim,
            drive_factor,
            Fx::from_ratio(1, TICKS),
        );
        if let Some(direction) = walk_direction {
            let travel = next.vel.div(Fx::from_int(TICKS));
            delta.dx = direction[0].mul(travel);
            delta.dz = direction[1].mul(travel);
        }
        let mut support_advance=0;
        // Each candidate carries its own installed drive and foot cadence.
        // A support wait retains the route; it does not rewrite a published pose.
        let mut requested_step=V3::new(delta.dx,Fx::ZERO,delta.dz);
        let mut requested_yaw=angle::diff(next.head,old.head);
        // Multiped stance admission is independent of terrain/collision
        // refusal: a short support wait neither cancels nor replans a route.
        let mut transition_cause=None;
        let mut support_hold=false;
        self.sync_emergency_swing();
        let support_window=self.has_support_window();
        if support_window {
            if let Some(c)=self.step_cycle.get(&self.chassis) {
                let travel=V3::new(delta.dx,Fx::ZERO,delta.dz).len_sq().sqrt();
                // Support waits can reset actual torso yaw acceleration.
                // Feet still prepare the requested turn at the installed
                // rate; body motion itself remains drive::advance's result.
                let nominal_yaw=angle::diff(next.head,old.head);
                let airborne_rejected = self.guided_biped(b)
                    && self.feet.iter().enumerate().any(|(i, f)| {
                        !self.legs_lost[i]
                            && !self.legs_buckled[i]
                            && !f.planted()
                            && f.support.readiness == crate::gait::Readiness::Rejected
                    });
                let preparing_turn=self.guided_biped(b) && want!=drive::NO_WAY && !airborne_rejected;
                let command_yaw=if preparing_turn {
                    angle::diff(want,old.head).clamp(-lim.turn,lim.turn)
                } else {nominal_yaw};
                let cadence_yaw=if command_yaw.abs()>nominal_yaw.abs() {command_yaw}else{nominal_yaw};
                let cadence=self.walking_advance(c,b,travel,cadence_yaw);
                if preparing_turn {
                    requested_yaw=if nominal_yaw!=0 && nominal_yaw.signum()!=command_yaw.signum() {
                        nominal_yaw
                    } else {cadence_yaw};
                }
                if let Some(t)=self.anchor_trace.as_deref_mut() {t.motor_step=Some([i64::from(cadence),0,0,0,0]);}
                if cadence>0 {
                    // Probe owns mutable column memoization through RefCell
                    // while the bounded preview calls the sole floor closure.
                    let ceiling=self.foot_ceiling(&self.frame(b));
                    with_motor_scratch(|scratch| {
                    let probe=std::cell::RefCell::new(&mut ground);
                    let surface_memo=ScratchSurfaceRef{scratch,probe:&probe};
                    let own_obs = Obstacle::of(self, b);
                    let traffic_bound = Fx::from_int(self.navigation.corner_lookahead_units.max(0))
                        .mul(Fx::from_int(2))
                        .add(own_obs.half[0])
                        .add(own_obs.half[1])
                        .add(Fx::from_int(self.navigation.plan_margin + 2))
                        .min(Fx::from_int(32));
                    let multi_traffic = classical_intervened
                        || (nav_steering.active && has_steering_neighbor)
                        || others.iter().any(|o| {
                            own_obs.overlaps_obstacle(o)
                                && o.within([self.pos[0], self.pos[2]], traffic_bound)
                        });
                    let max_rim_evals: u16 = if self.rigs.len() > 4 {
                        28
                    } else if b.mm > voxel::unit::WORLD_MM {
                        12
                    } else if multi_traffic {
                        72
                    } else {
                        20
                    };
                    let alt_memo=crate::gait::AlternativeMemo::with_ml_budget_and_pilot(self.ml_override.clone(),max_rim_evals,self.pilot.is_some()).with_foothold_tracing(self.anchor_trace.as_deref());
                    let floor=|x:Fx,z:Fx|scratch.floor_at(x,z,||probe.borrow_mut().foot_floor_cell(x,z,ceiling));
                    let support_floor=|at,head|scratch.support_at(at,head,||probe.borrow_mut().support_floors(at,head,shape));
                    let window_reason=std::cell::Cell::new(None);
                    // Saturated actuator commands often produce the exact same
                    // drive/move. World, feet and intent are immutable in this
                    // selection: share only the proof result within this call.
                    let px_i = self.pos[0].to_int_trunc();
                    let pz_i = self.pos[2].to_int_trunc();
                    let local_rubble =
                        rubble.touches([px_i - 64, pz_i - 64], [px_i + 64, pz_i + 64]) || rubble.structures().touches([px_i - 64, pz_i - 64], [px_i + 64, pz_i + 64]);
                    let fit_cache=std::cell::RefCell::new(Vec::<((drive::Drive,drive::Move,V3,i32,Option<[Fx;2]>),Result<(),TransitionReason>)>::new());
                    let window_evals=std::cell::Cell::new(0u32);
                    let fits_dir=|candidate:drive::Drive,movement:drive::Move,nominal_intent:bool,dir_override:Option<[Fx;2]>| {
                        let actual=V3::new(movement.dx,Fx::ZERO,movement.dz);
                        let cand_yaw=angle::diff(candidate.head,old.head);
                        let (foot_linear,foot_yaw,foot_cadence)=if !nominal_intent || (airborne_rejected && cand_yaw==0) {
                            (actual,if preparing_turn && cand_yaw!=0 {requested_yaw}else{cand_yaw},cadence)
                        } else {(requested_step,requested_yaw,cadence)};
                        let key=(candidate,movement,foot_linear,foot_yaw,dir_override);
                        let cached={let cache=fit_cache.borrow();cache.iter().find(|(k,_)|*k==key).map(|(_,r)|*r)};
                        let result=if let Some(result)=cached {result} else {
                            let eval_idx=window_evals.get();
                            window_evals.set(eval_idx.saturating_add(1));
                            let allow_continuation=self.pilot.is_some()
                                || if self.rigs.len() > 4 {
                                    eval_idx < 5 || (cand_yaw == 0 && eval_idx < 8)
                                } else if b.mm > voxel::unit::WORLD_MM {
                                    eval_idx < 2 || (cand_yaw == 0 && eval_idx < 4)
                                } else if multi_traffic {
                                    eval_idx < 20
                                } else {
                                    eval_idx < 5 || (cand_yaw == 0 && eval_idx < 10)
                                };
                            let result=self.walking_motion_fits(b,[self.pos[0].add(movement.dx),self.pos[1],self.pos[2].add(movement.dz)],candidate.head,cand_yaw,
                                foot_linear,foot_yaw,foot_cadence,SupportForecast{turning:cadence>0,allow_continuation,has_rubble:local_rubble,intent:Some((foot_linear,foot_yaw,foot_cadence)),ride:self.ride_now(b,gravity,response),previous_velocity:old_velocity,balance:alive&&engine,drive:candidate,limits:lim,factor:drive_factor,direction:dir_override},&floor,&surface_memo,&support_floor,Some(&alt_memo));
                            fit_cache.borrow_mut().push((key,result));result
                        };
                        if window_reason.get().is_none() {window_reason.set(result.err());}
                        result.is_ok()
                    };
                    let fits=|candidate:drive::Drive,movement:drive::Move,nominal_intent:bool| {
                        fits_dir(candidate,movement,nominal_intent,walk_direction)
                    };
                    // Commit the cadence used by the proof even when the
                    // nominal body step fits; articulation must execute the
                    // same lift/landing phase that admitted that body pose.
                    if self.guided_biped(b) {support_advance=cadence;}
                    if !fits(next,delta,true) {
                        let mut rejected=1;let mut selected:Option<((Fx,i32),drive::Drive,drive::Move,bool)>=None;
                        let nominal=next;
                        let ml_cfg = self.active_walking_ml();
                        let morph_motor_w = crate::walking_ml::morphology_motor_weight_milli(
                            ml_cfg,
                            self.rigs.len(),
                        );
                        let solo_or_damaged = !ml_cfg.is_hybrid()
                            || !has_traffic_neighbor
                            || self.has_damaged_legs();
                        let window_limits_possible = !ml_cfg.is_classical()
                            && solo_or_damaged
                            && ml_cfg.motor_weight_milli > 0
                            && (matches!(
                                window_reason.get(),
                                Some(TransitionReason::WindowUnready | TransitionReason::NoHandoff)
                            ) || (self.rigs.len() > 4
                                && matches!(
                                    window_reason.get(),
                                    Some(TransitionReason::LandingRejected)
                                )))
                            && self.rigs.len() != 4;
                        let motor_active = !ml_cfg.is_classical()
                            && solo_or_damaged
                            && !self.rigs.is_empty()
                            && (morph_motor_w > 0 || window_limits_possible);
                        let motor_prefs = if motor_active {
                            let summary = match tick_ml_summary {
                                Some(s) => s,
                                None => {
                                    let gait_off = self.chassis.gait.as_ref().map_or([0; 4], |g| crate::gait::Gait::of(g).offset);
                                    let root_now = self.frame(b);
                                    crate::walking_ml::summarize_body(
                                        ml_cfg,
                                        &self.rigs,
                                        &self.feet,
                                        &self.legs_lost,
                                        &self.legs_buckled,
                                        &root_now,
                                        self.phase,
                                        &gait_off,
                                    )
                                }
                            };
                            let yaw_diff = if want == drive::NO_WAY { 0 } else { angle::diff(want, old.head) };
                            Some(
                                crate::walking_ml::eval_motor_prefs(
                                    ml_cfg,
                                    &summary,
                                    old.vel,
                                    speed,
                                    Fx::from_int(self.speed.max(1)),
                                    yaw_diff,
                                    old.yaw_rate,
                                    lim.turn.max(1),
                                    old.head,
                                    self.hull.up,
                                    window_reason.get(),
                                )
                                .with_nav_bias(nav_steering),
                            )
                        } else if !classical_intervened
                            && nav_steering.active
                            && nav_steering.veer_pref_bias != 0
                        {
                            Some(crate::walking_ml::MotorPrefs::nav_only(nav_steering))
                        } else {
                            None
                        };
                        let apply_walk_dir=|cand:drive::Drive,mut mov:drive::Move| {
                            if let Some(direction)=walk_direction {
                                let travel=cand.vel.div(Fx::from_int(TICKS));
                                mov.dx=direction[0].mul(travel);mov.dz=direction[1].mul(travel);
                            }
                            (cand,mov)
                        };
                        let braking={
                            let (c,m)=drive::advance(old,old.head,Fx::ZERO,&lim,drive_factor,Fx::from_ratio(1,TICKS));
                            apply_walk_dir(c,m)
                        };
                        let momentum_hold={
                            let (c,m)=drive::advance(old,old.head,old.vel,&lim,drive_factor,Fx::from_ratio(1,TICKS));
                            apply_walk_dir(c,m)
                        };
                        // Compact deduplicated 9-trial tempo/yaw ladder + momentum-hold:
                        // cuts worst-case 80-tick window evaluations by ~3x while keeping
                        // binary speed refinement and exact traced == untraced selection.
                        const SHARES: [(i32, i32, i32, i32); 16] = [
                            (1, 1, 1, 2),
                            (1, 1, 0, 1),
                            (15, 16, 1, 1),
                            (7, 8, 7, 8),
                            (3, 4, 1, 1),
                            (3, 4, 1, 2),
                            (3, 4, 0, 1),
                            (5, 8, 5, 8),
                            (1, 2, 1, 1),
                            (1, 2, 1, 2),
                            (1, 2, 0, 1),
                            (3, 8, 3, 8),
                            (1, 4, 1, 1),
                            (1, 4, 0, 1),
                            (0, 1, 1, 1),
                            (0, 1, 1, 2),
                        ];
                        let mut trials=[((Fx::ZERO,0i32),old,delta);20];
                        let mut n_trials=0usize;
                        let small_yaw_trim = want != drive::NO_WAY
                            && angle::diff(want, old.head).abs() <= lim.turn.max(1) / 2;
                        for (idx,(sn,sd,yn,yd)) in SHARES.into_iter().enumerate() {
                            if self.pilot.is_none()
                                && ((sn == 0 && speed.abs() > Fx::ZERO)
                                    || sd == 16
                                    || (sd == 8 && sn != 7)
                                    || (sd > 1 && yn == 1 && yd == 2)
                                    || (self.rigs.len() != 4 && sn == 1 && sd == 4 && yn == 0)
                                    || (small_yaw_trim && yn == 1 && yd == 2))
                            {
                                continue;
                            }
                            let speed_share=Fx::from_ratio(sn,sd);
                            let yaw_share=Fx::from_ratio(yn,yd);
                            let target=if want==drive::NO_WAY {want} else {old.head.wrapping_add(
                                (i128::from(angle::diff(want,old.head))*i128::from(yaw_share.raw())>>32)as i32)};
                            let mut trial_lim = lim;
                            if motor_prefs.is_some_and(|p| p.biped)
                                && self.shove == V3::ZERO
                                && want != drive::NO_WAY
                                && angle::diff(want, old.head).abs() >= angle::FULL / 18
                                && yn > 0
                                && yn < yd
                            {
                                let alpha = lim.turn_acc.mul(drive_factor).to_int_trunc().max(1);
                                trial_lim.turn = (((i64::from(lim.turn) * i64::from(yn))
                                    / i64::from(yd))
                                .max(1) as i32)
                                    .max(old.yaw_rate.abs().saturating_sub(alpha));
                            }
                            let trial_speed = if sn > 0 && self.pilot.is_none() && speed > Fx::ZERO {
                                let min_cruise = Fx::from_int(self.speed)
                                    .mul(Fx::from_ratio(18, 100))
                                    .min(speed);
                                speed.mul(speed_share).max(min_cruise)
                            } else {
                                speed.mul(speed_share)
                            };
                            let (c,m)=drive::advance(old,target,trial_speed,&trial_lim,drive_factor,Fx::from_ratio(1,TICKS));
                            let (candidate,movement)=apply_walk_dir(c,m);
                            if (candidate,movement)==(next,delta)
                                || trials[..n_trials].iter().any(|(_,tc,tm)|(*tc,*tm)==(candidate,movement)) {
                                continue;
                            }
                            let dv=candidate.vel.sub(nominal.vel).div(Fx::from_int(self.speed.max(1)));
                            let da=Fx::from_ratio(angle::diff(candidate.head,nominal.head),lim.turn.max(1));
                            let base_cost = dv.mul(dv).add(da.mul(da));
                            let cost = motor_prefs.map_or(base_cost, |p| p.adjust_trial_cost(speed_share, yaw_share, base_cost));
                            trials[n_trials]=((cost,idx as i32+1),candidate,movement);
                            n_trials+=1;
                        }
                        if momentum_hold!=(next,delta)
                            && !trials[..n_trials].iter().any(|(_,tc,tm)|(*tc,*tm)==momentum_hold) {
                            let (candidate,movement)=momentum_hold;
                            let dv=candidate.vel.sub(nominal.vel).div(Fx::from_int(self.speed.max(1)));
                            let da=Fx::from_ratio(angle::diff(candidate.head,nominal.head),lim.turn.max(1));
                            let base_cost = dv.mul(dv).add(da.mul(da));
                            let cost = motor_prefs.map_or(base_cost, |p| p.adjust_hold_cost(base_cost));
                            trials[n_trials]=((cost,17),candidate,movement);
                            n_trials+=1;
                        }
                        if old.yaw_rate != 0 {
                            for (tag, hold_vel) in [(18, Fx::ZERO), (19, old.vel)] {
                                if tag == 18 && self.pilot.is_none() && speed.abs() > Fx::ZERO {
                                    continue;
                                }
                                let (c, m) = drive::advance(
                                    old,
                                    angle::norm(old.head.wrapping_add(old.yaw_rate)),
                                    hold_vel,
                                    &lim,
                                    drive_factor,
                                    Fx::from_ratio(1, TICKS),
                                );
                                let yh = apply_walk_dir(c, m);
                                if yh != (next, delta)
                                    && !trials[..n_trials].iter().any(|(_, tc, tm)| (*tc, *tm) == yh)
                                {
                                    let (candidate, movement) = yh;
                                    let dv = candidate
                                        .vel
                                        .sub(nominal.vel)
                                        .div(Fx::from_int(self.speed.max(1)));
                                    let da = Fx::from_ratio(
                                        angle::diff(candidate.head, nominal.head),
                                        lim.turn.max(1),
                                    );
                                    let base_cost = dv.mul(dv).add(da.mul(da));
                                    let cost = motor_prefs
                                        .map_or(base_cost, |p| p.adjust_hold_cost(base_cost));
                                    trials[n_trials] = ((cost, tag), candidate, movement);
                                    n_trials += 1;
                                }
                            }
                        }
                        trials[..n_trials].sort_unstable_by_key(|(key,_,_)|*key);
                        let first_refusal = window_reason.get();
                        let (nom_cap, actual_cap, veer_cap) = if self.pilot.is_some() {
                            (usize::MAX, 6, usize::MAX)
                        } else if self.leg_side_guard {
                            let min_ac = if b.mm > voxel::unit::WORLD_MM { 2 } else { 4 };
                            let (nc, ac, vc) = motor_prefs
                                .map_or((usize::MAX, min_ac, usize::MAX), |p| p.window_limits(first_refusal));
                            (nc, ac.max(min_ac), vc)
                        } else {
                            let min_ac = if has_classical_passing { 4 } else { 0 };
                            let (nc, ac, vc) = motor_prefs
                                .map_or((usize::MAX, min_ac, usize::MAX), |p| p.window_limits(first_refusal));
                            (nc, ac.max(min_ac), vc)
                        };
                        let nom_limit = n_trials.min(nom_cap);
                        for &(key,cand,mov) in &trials[..nom_limit] {
                            if fits(cand,mov,true) {
                                selected=Some((key,cand,mov,true));
                                break;
                            } else {
                                rejected+=1;
                            }
                        }
                        if selected.is_none() && actual_cap > 0 {
                            let mut tried_actual = 0usize;
                            for &(key,cand,mov) in &trials[..n_trials] {
                                if tried_actual >= actual_cap {
                                    break;
                                }
                                if mov.dx==Fx::ZERO && mov.dz==Fx::ZERO && cand.head==old.head {
                                    continue;
                                }
                                tried_actual += 1;
                                if fits(cand,mov,false) {
                                    selected=Some(((key.0,key.1+10),cand,mov,false));
                                    break;
                                } else {
                                    rejected+=1;
                                }
                            }
                        }
                        if selected.is_none() {
                            let mut fallbacks=[((Fx::ZERO,0i32),old,delta);2];
                            let mut n_fb=0usize;
                            for (tag,(candidate,movement)) in [(26,momentum_hold),(27,braking)] {
                                if fallbacks[..n_fb].iter().any(|(_,tc,tm)|(*tc,*tm)==(candidate,movement)) {
                                    continue;
                                }
                                let dv=candidate.vel.sub(nominal.vel).div(Fx::from_int(self.speed.max(1)));
                                let da=Fx::from_ratio(angle::diff(candidate.head,nominal.head),lim.turn.max(1));
                                fallbacks[n_fb]=((dv.mul(dv).add(da.mul(da)),tag),candidate,movement);
                                n_fb+=1;
                            }
                            fallbacks[..n_fb].sort_unstable_by_key(|(key,_,_)|*key);
                            for &(key,cand,mov) in &fallbacks[..n_fb] {
                                if fits(cand,mov,false) {
                                    selected=Some((key,cand,mov,false));
                                    break;
                                } else {
                                    rejected+=1;
                                }
                            }
                        }
                        let veer_needed=selected.as_ref().is_none_or(|(_,d,m,n)|
                            !*n && d.head==old.head && m.dx==Fx::ZERO && m.dz==Fx::ZERO);
                        if veer_needed && !self.rigs.is_empty() && self.pilot.is_none()
                            && self.escape_left==0 && want!=drive::NO_WAY && speed>Fx::ZERO {
                            let mut veer_trials=[((Fx::ZERO,0i32),old,delta,walk_direction);6];
                            let mut n_veer=0usize;
                            if walk_direction.is_some() || angle::cos(angle::diff(want,old.head))>Fx::from_ratio(25,100) {
                                for (tag,num,den) in [(40i32,3,4),(41i32,1,2)] {
                                    let (cand,mut mov)=drive::advance(old,old.head,speed.mul(Fx::from_ratio(num,den)),&lim,drive_factor,Fx::from_ratio(1,TICKS));
                                    if let Some(direction)=walk_direction {
                                        let tr=cand.vel.div(Fx::from_int(TICKS));
                                        mov.dx=direction[0].mul(tr);mov.dz=direction[1].mul(tr);
                                    }
                                    if mov.dx!=Fx::ZERO || mov.dz!=Fx::ZERO {
                                        let dv=cand.vel.sub(nominal.vel).div(Fx::from_int(self.speed.max(1)));
                                        let da=Fx::from_ratio(angle::diff(cand.head,nominal.head),lim.turn.max(1));
                                        veer_trials[n_veer]=((dv.mul(dv).add(da.mul(da)),tag),cand,mov,walk_direction);
                                        n_veer+=1;
                                    }
                                }
                            }
                            for (idx,deg) in [14i32,-14,28,-28].into_iter().enumerate() {
                                let veer_way=angle::norm(want+deg*angle::FULL/360);
                                let (veer_dir,veer_spd)=if walk_direction.is_some() {
                                    (Some([angle::cos(veer_way),angle::sin(veer_way)]),speed.mul(Fx::from_ratio(3,4)))
                                } else {
                                    let align=angle::cos(angle::diff(veer_way,old.head)).max(Fx::ZERO);
                                    if align<=Fx::from_ratio(25,100) {continue;}
                                    (None,speed.mul(Fx::from_ratio(3,4)).mul(align))
                                };
                                let (cand,mut mov)=drive::advance(old,veer_way,veer_spd,&lim,drive_factor,Fx::from_ratio(1,TICKS));
                                if let Some(direction)=veer_dir {
                                    let tr=cand.vel.div(Fx::from_int(TICKS));
                                    mov.dx=direction[0].mul(tr);mov.dz=direction[1].mul(tr);
                                }
                                if mov.dx!=Fx::ZERO || mov.dz!=Fx::ZERO {
                                    let dv=cand.vel.sub(nominal.vel).div(Fx::from_int(self.speed.max(1)));
                                    let da=Fx::from_ratio(angle::diff(cand.head,nominal.head),lim.turn.max(1));
                                    let base_cost = dv.mul(dv).add(da.mul(da));
                                    let cost = motor_prefs.map_or(base_cost, |p| p.adjust_veer_cost(deg, base_cost));
                                    veer_trials[n_veer]=((cost,42+idx as i32),cand,mov,veer_dir);
                                    n_veer+=1;
                                }
                            }
                            let veer_slice=&mut veer_trials[..n_veer];
                            veer_slice.sort_unstable_by_key(|(key,_,_,_)|*key);
                            let veer_limit = veer_slice.len().min(veer_cap);
                            let mut veer_pick:Option<((Fx,i32),drive::Drive,drive::Move,Option<[Fx;2]>)>=None;
                            for &(key,cand,mov,vdir) in veer_slice[..veer_limit].iter() {
                                if fits_dir(cand,mov,false,vdir) {
                                    veer_pick=Some((key,cand,mov,vdir));
                                    break;
                                } else {
                                    rejected+=1;
                                }
                            }
                            if let Some((key,cand,mov,vdir))=veer_pick {
                                walk_direction=vdir;
                                selected=Some((key,cand,mov,false));
                            }
                        }
                        // Refine an already proved translation without losing
                        // that safe fallback. Actuator limits are applied again
                        // to every midpoint; four trials bound the work.
                        if let Some((_,safe,_,true))=selected {
                            if safe.head==nominal.head && safe.yaw_rate==nominal.yaw_rate {
                                let mut good=safe.vel;let mut bad=nominal.vel;
                                for rank in 0..4 {
                                    let middle=good.add(bad).mul(Fx::from_ratio(1,2));
                                    let (candidate,mut movement)=drive::advance(old,want,middle,&lim,drive_factor,Fx::from_ratio(1,TICKS));
                                    if candidate.head!=nominal.head || candidate.yaw_rate!=nominal.yaw_rate {break;}
                                    if candidate.vel==good || candidate.vel==bad {break;}
                                    if let Some(direction)=walk_direction {
                                        let travel=candidate.vel.div(Fx::from_int(TICKS));
                                        movement.dx=direction[0].mul(travel);movement.dz=direction[1].mul(travel);
                                    }
                                    if fits_dir(candidate,movement,true,walk_direction) {
                                        good=candidate.vel;
                                        let dv=candidate.vel.sub(nominal.vel).div(Fx::from_int(self.speed.max(1)));
                                        selected=Some(((dv.mul(dv),28+rank),candidate,movement,true));
                                    } else {bad=candidate.vel;rejected+=1;}
                                }
                            }
                        }
                        // A rejected landing at a cliff may need room before
                        // another turn is possible. A stationary safe brake is
                        // not progress: try one actuator-bounded astern step,
                        // with the same complete support proof and no yaw.
                        let waiting_landing=self.feet.iter().enumerate().any(|(i,f)|
                            !self.legs_lost[i] && !self.legs_buckled[i] && !f.planted()
                            && f.support.readiness==crate::gait::Readiness::Rejected);
                        let stationary=selected.as_ref().is_none_or(|(_,d,m,_)|
                            d.head==old.head && m.dx==Fx::ZERO && m.dz==Fx::ZERO);
                        if !self.rigs.is_empty() && walk_direction.is_none() && self.pilot.is_none()
                            && self.destination.is_some() && waiting_landing && stationary {
                            let retreat=Fx::from_int(self.speed).mul(response.engine).mul(response.traction)
                                .mul(Fx::from_ratio(self.navigation.escape_speed_pct,100)).neg();
                            let retreat=self.surface_speed(retreat,current.crush>0,uneven);
                            let (candidate,movement)=drive::advance(old,old.head,retreat,&lim,drive_factor,Fx::from_ratio(1,TICKS));
                            if (movement.dx!=Fx::ZERO || movement.dz!=Fx::ZERO) && fits_dir(candidate,movement,false,walk_direction) {
                                selected=Some(((Fx::ZERO,36),candidate,movement,false));
                            }
                        }
                        let pacing_needed = selected.as_ref().is_none_or(|(_, d, m, _)| {
                            d.head == old.head && m.dx == Fx::ZERO && m.dz == Fx::ZERO
                        });
                        let pacing_aligned = walk_direction.is_some()
                            || want != drive::NO_WAY
                                && angle::cos(angle::diff(want, old.head))
                                    >= Fx::from_ratio(85, 100);
                        if pacing_needed
                            && !(waiting_landing
                                && walk_direction.is_none()
                                && self.rigs.len() != 4)
                            && pacing_aligned
                            && alive
                            && engine
                            && !self.rigs.is_empty()
                            && self.pilot.is_none()
                            && self.escape_left == 0
                            && want != drive::NO_WAY
                            && speed > Fx::ZERO
                        {
                            let dir = walk_direction
                                .unwrap_or([angle::cos(old.head), angle::sin(old.head)]);
                            let cap_vel = braking.0.vel.max(speed.mul(Fx::from_ratio(1, 5)));
                            for (rank, (num, den)) in
                                [(1, 2), (1, 3), (1, 4), (1, 5)].into_iter().enumerate()
                            {
                                let (cand, mov) = if waiting_landing && walk_direction.is_none() {
                                    drive::advance(
                                        old,
                                        old.head,
                                        speed.mul(Fx::from_ratio(num, den)),
                                        &lim,
                                        drive_factor,
                                        Fx::from_ratio(1, TICKS),
                                    )
                                } else {
                                    let pace_vel = speed.mul(Fx::from_ratio(num, den)).min(cap_vel);
                                    let tr = pace_vel.div(Fx::from_int(TICKS));
                                    (
                                        drive::Drive {
                                            head: old.head,
                                            vel: pace_vel,
                                            yaw_rate: 0,
                                        },
                                        drive::Move {
                                            dx: dir[0].mul(tr),
                                            dz: dir[1].mul(tr),
                                        },
                                    )
                                };
                                if mov.dx == Fx::ZERO && mov.dz == Fx::ZERO {
                                    continue;
                                }
                                if fits_dir(cand, mov, false, walk_direction) {
                                    let dv = cand
                                        .vel
                                        .sub(nominal.vel)
                                        .div(Fx::from_int(self.speed.max(1)));
                                    selected =
                                        Some(((dv.mul(dv), 50 + rank as i32), cand, mov, false));
                                    break;
                                } else {
                                    rejected += 1;
                                }
                            }
                        }
                        let unready=selected.is_none();
                        let (chosen,move_chosen,nominal_intent)=selected.map(|(_,d,m,n)|(d,m,n)).unwrap_or((braking.0,braking.1,false));
                        (next,delta)=(chosen,move_chosen);
                        let chosen_stationary =
                            next.head == old.head && delta.dx == Fx::ZERO && delta.dz == Fx::ZERO;
                        if unready {
                            // Refused continuation is not permission to commit
                            // the unproved brake pose. Hold XY/yaw while spending
                            // one tick of installed braking instead of wiping
                            // momentum instantaneously on a 1-tick stance wait.
                            support_hold=true;
                            delta.dx=Fx::ZERO;delta.dz=Fx::ZERO;
                            next.vel=if alive && engine && want!=drive::NO_WAY && speed>Fx::ZERO && old.vel>Fx::ZERO {
                                braking.0.vel.max(Fx::ZERO)
                            } else if alive && engine && want!=drive::NO_WAY && speed<Fx::ZERO && old.vel<Fx::ZERO {
                                braking.0.vel.min(Fx::ZERO)
                            } else if old.vel.abs() > Fx::ZERO {
                                braking.0.vel
                            } else {
                                Fx::ZERO
                            };
                            next.head=old.head;next.yaw_rate=0;
                        } else if chosen_stationary
                            && alive
                            && engine
                            && self.pilot.is_none()
                            && want != drive::NO_WAY
                            && (speed.abs() > Fx::ZERO || nominal.head != old.head)
                        {
                            // A zero-displacement, zero-yaw brake accepted only
                            // because standing in place fits current supports is
                            // still a support hold when motion was requested.
                            support_hold = true;
                        }
                        if !nominal_intent {
                            requested_step=V3::new(delta.dx,Fx::ZERO,delta.dz);
                            if !preparing_turn || next.head==old.head {requested_yaw=angle::diff(next.head,old.head);}
                        }
                        support_advance=cadence;
                        self.last_window_rejections = rejected as u32;
                        self.last_window_reason = window_reason.get();
                        transition_cause=window_reason.get();
                        if let Some(trace)=self.anchor_trace.as_deref_mut(){
                            trace.window(rejected,true,unready);
                            trace.window_reason=window_reason.get().map(TransitionReason::as_str);
                            trace.ml.motor = crate::gait::MotorTrace {
                                support_window: true,
                                nominal_accepted: false,
                                evaluated: motor_active,
                                first_refusal: window_reason.get().map(TransitionReason::as_str),
                                nom_cap: nom_cap.min(999) as u16,
                                actual_cap: actual_cap.min(999) as u16,
                                veer_cap: veer_cap.min(999) as u16,
                                trials_built: n_trials.min(255) as u8,
                                trials_rejected: rejected.min(u16::MAX as u32) as u16,
                                selected_tag: selected.map_or(-1, |((_, tag), _, _, _)| tag.clamp(-32_000, 32_000) as i16),
                                speed_share_pref: motor_prefs.map_or(Fx::ZERO, |p| p.speed_share_pref),
                                yaw_share_pref: motor_prefs.map_or(Fx::ZERO, |p| p.yaw_share_pref),
                                veer_sign_pref: motor_prefs.map_or(0, |p| p.veer_sign_pref),
                                hold_bias: motor_prefs.map_or(Fx::ZERO, |p| p.hold_bias),
                                proactive_speed_scale: motor_prefs.map_or(Fx::ONE, |p| p.proactive_speed_scale()),
                                rim_evals_used: alt_memo.rim_evals_used(),
                                rim_evals_budget: max_rim_evals,
                            };
                            trace.merge_foothold(alt_memo.take_foothold_trace());
                        }
                    } else if let Some(trace) = self.anchor_trace.as_deref_mut() {
                        trace.ml.motor = crate::gait::MotorTrace {
                            support_window: true,
                            nominal_accepted: true,
                            evaluated: false,
                            first_refusal: None,
                            nom_cap: 999,
                            actual_cap: 0,
                            veer_cap: 999,
                            trials_built: 0,
                            trials_rejected: 0,
                            selected_tag: 0,
                            speed_share_pref: Fx::ONE,
                            yaw_share_pref: Fx::ONE,
                            veer_sign_pref: 0,
                            hold_bias: Fx::ZERO,
                            proactive_speed_scale: Fx::ONE,
                            rim_evals_used: alt_memo.rim_evals_used(),
                            rim_evals_budget: max_rim_evals,
                        };
                        trace.merge_foothold(alt_memo.take_foothold_trace());
                    }
                    });
                }
            }
        }
        let previous = Obstacle::of(self, b);
        self.contact_velocity = V3::new(
            delta.dx.mul(Fx::from_int(TICKS)),
            Fx::ZERO,
            delta.dz.mul(Fx::from_int(TICKS)),
        )
        .add(self.shove);
        self.drive = next;
        // A burst's shove rides along with the drive's own step (ADR-286)
        // and is spent by the brakes, or by the terrain if it refuses.
        let mut nx = self.pos[0]
            .add(delta.dx)
            .add(self.shove.x.div(Fx::from_int(TICKS)));
        let mut nz = self.pos[2]
            .add(delta.dz)
            .add(self.shove.z.div(Fx::from_int(TICKS)));
        let (x, z) = (nx.to_int_trunc(), nz.to_int_trunc());
        // A stationary hull has the same clearance answer, but still gets
        // its suspension, gravity and contact processing below.
        let probed_position = [nx, nz];
        let probed_head = next.head;
        let probed_pose = if probed_position == [self.pos[0], self.pos[2]] && probed_head == old.head {
            current
        } else {
            ground.pose_crush_flag(probed_position, probed_head, shape)
        };
        let mut target = probed_pose;
        completed("terrain_pose");
        let mut candidate = Obstacle::of(self, b);
        candidate.pos[0] = nx;
        candidate.pos[2] = nz;
        // Every alternative below advances the same old drive by at most one
        // acceleration step. Include shove and all yaw sweeps conservatively.
        let travel = old.vel.abs().add(lim.accel.mul(drive_factor))
            .add(self.shove.x.abs().max(self.shove.z.abs())).div(Fx::from_int(TICKS));
        self.contact_candidates.rebuild(&previous, travel, others);
        let mut collision = if self.shove == V3::ZERO {
            self.contact_candidates.first(&previous, &candidate, others)
        } else {
            self.contact_candidates.for_shove(&previous, &candidate, others)
        };
        // A hull never enters a pose that leans it past its limit or
        // grounds more of its belly. The contact grade is a softer rule: a
        // rise the hull already stands in may be left through another such
        // pose, and an escape manoeuvre disregards it altogether, since it
        // exists to leave a spot where every planned move met exactly that
        // refusal. Belly, tilt, bounds and collisions still hold.
        let allow_partial_belly_exit =
            self.escape_left > 0 || (!self.rigs.is_empty() && self.partial_path);
        let belly_clear = target.blocked == 0
            || target.blocked < current.blocked
            || (allow_partial_belly_exit
                && target.blocked == current.blocked
                && ground.keeps_belly_contacts(
                    ([self.pos[0], self.pos[2]], old.head, current),
                    ([nx, nz], next.head, target),
                    shape,
                ));
        let policy = if self.shove != V3::ZERO || !alive || !engine {
            TransitionPolicy::passive(shape, self.escape_left > 0 || current.steep, belly_clear)
        } else {
            TransitionPolicy::motor(shape, self.escape_left > 0 || current.steep, belly_clear)
        };
        let policy = if self.escape_left > 0 {
            policy.unbounded_grade_exit()
        } else {
            policy
        };
        let mut transition = TransitionProof::geometry(
            [self.pos[0], self.pos[2]],
            [nx, nz],
            current,
            target,
            shape,
            policy,
        );
        let mut terrain_allowed = transition.accepted()
            && x >= EDGE
            && z >= EDGE
            && x < w.nx as i32 - EDGE
            && z < w.nz as i32 - EDGE
;
        if !terrain_allowed && transition.accepted() {transition.refuse(TransitionReason::Bounds);}
        let mut support_alternative=false;
        if let Some(trace)=self.anchor_trace.as_deref_mut() {
            trace.motor_terrain=Some([current.blocked as i64,target.blocked as i64,
                i64::from(current.steep),i64::from(target.steep),i64::from(target.tilt),
                target.height.sub(current.height).raw(),i64::from(self.step),
                collision.map_or(-1,|i|i as i64),i64::from(terrain_allowed)]);
        }
        if alive && engine && (next.head != old.head || (allow_partial_belly_exit && current.blocked > 0))
            && (!terrain_allowed || collision.is_some()) {
            // Translation and yaw are independent freedoms at a contact.
            // A tracked hull may continue straight until its rear clears a
            // wall instead of repeatedly cancelling its entire rolling turn.
            // Bipeds retain their independent side/back step. No lateral
            // sliding is introduced for tracked vehicles.
            let travel = next.vel.div(Fx::from_int(TICKS));
            let (base_dx, base_dz) = if walk_direction.is_some() { (delta.dx, delta.dz) }
                else { (angle::cos(old.head).mul(travel), angle::sin(old.head).mul(travel)) };
            let axis_trials: [(Fx, Fx); 3] = if base_dz.abs() >= base_dx.abs() {
                [(base_dx, base_dz), (Fx::ZERO, base_dz), (base_dx, Fx::ZERO)]
            } else {
                [(base_dx, base_dz), (base_dx, Fx::ZERO), (Fx::ZERO, base_dz)]
            };
            let nearly_cardinal = base_dx.abs().mul(Fx::from_int(4)) < base_dz.abs()
                || base_dz.abs().mul(Fx::from_int(4)) < base_dx.abs();
            let sharp_away_from_static_hull = self.rigs.is_empty()
                && self.escape_left == 0
                && want != drive::NO_WAY
                && angle::diff(want, old.head).abs() > angle::FULL / 12
                && collision.is_some_and(|idx| {
                    let blk = &others[idx];
                    !blk.moving
                        && blk.pos[0]
                            .sub(self.pos[0])
                            .mul(base_dx)
                            .add(blk.pos[2].sub(self.pos[2]).mul(base_dz))
                            > Fx::ZERO
                });
            let trial_count = if sharp_away_from_static_hull {
                0
            } else if walk_direction.is_some()
                && allow_partial_belly_exit
                && current.blocked > 0
                && nearly_cardinal
            {
                2
            } else if next.head != old.head {
                1
            } else {
                0
            };
            for &(dx, dz) in &axis_trials[..trial_count] {
                if dx == Fx::ZERO && dz == Fx::ZERO {
                    continue;
                }
                let ux = self.pos[0].add(dx).add(self.shove.x.div(Fx::from_int(TICKS)));
                let uz = self.pos[2].add(dz).add(self.shove.z.div(Fx::from_int(TICKS)));
                let unturned = if !self.rigs.is_empty() && self.partial_path {
                    ground.pose_crush_flag([ux, uz], old.head, shape)
                } else {
                    ground.pose([ux, uz], old.head, shape)
                };
                candidate.pos[0] = ux;
                candidate.pos[2] = uz;
                candidate.head = previous.head;
                let hull_clear = if self.shove == V3::ZERO {
                    self.contact_candidates.first(&previous, &candidate, others)
                } else {
                    self.contact_candidates.for_shove(&previous, &candidate, others)
                }.is_none();
                let (x, z) = (ux.to_int_trunc(), uz.to_int_trunc());
                let unturned_belly_clear = unturned.blocked == 0
                    || unturned.blocked < current.blocked
                    || (allow_partial_belly_exit
                        && unturned.blocked == current.blocked
                        && ground.keeps_belly_contacts(
                            ([self.pos[0], self.pos[2]], old.head, current),
                            ([ux, uz], old.head, unturned),
                            shape,
                        ));
                let unturned_policy = if self.shove != V3::ZERO {
                    TransitionPolicy::passive(
                        shape,
                        self.escape_left > 0 || current.steep,
                        unturned_belly_clear,
                    )
                } else {
                    TransitionPolicy::motor(
                        shape,
                        self.escape_left > 0 || current.steep,
                        unturned_belly_clear,
                    )
                };
                let unturned_policy = if self.escape_left > 0 {
                    unturned_policy.unbounded_grade_exit()
                } else {
                    unturned_policy
                };
                if (ux != self.pos[0] || uz != self.pos[2])
                    && hull_clear
                    && TransitionProof::geometry(
                        [self.pos[0], self.pos[2]],
                        [ux, uz],
                        current,
                        unturned,
                        shape,
                        unturned_policy,
                    )
                    .accepted()
                    && x >= EDGE
                    && z >= EDGE
                    && x < w.nx as i32 - EDGE
                    && z < w.nz as i32 - EDGE
                {
                    support_alternative = true;
                    requested_step = V3::new(dx, Fx::ZERO, dz);
                    requested_yaw = 0;
                    target = unturned;
                    nx = ux;
                    nz = uz;
                    delta.dx = dx;
                    delta.dz = dz;
                    self.contact_velocity = V3::new(
                        dx.mul(Fx::from_int(TICKS)),
                        Fx::ZERO,
                        dz.mul(Fx::from_int(TICKS)),
                    )
                    .add(self.shove);
                    self.drive.head = old.head;
                    self.drive.yaw_rate = 0;
                    terrain_allowed = true;
                    collision = None;
                    break;
                }
            }
        }
        let mut clearing_wreck = false;
        if let Some(i) = collision.filter(|_| {
            alive && engine && self.pilot.is_none() && self.rigs.is_empty()
                && self.destination.is_some() && !actively_yielding
                && self.needs_recovery && self.path.is_empty()
                && self.shove == V3::ZERO && self.escape_left == 0
        }) {
            let cap = Fx::from_int(self.speed)
                .mul(response.engine)
                .mul(response.traction)
                .mul(Fx::from_ratio(self.navigation.escape_speed_pct, 100));
            if let Some((drive, movement, alternate)) =
                depart_lodged_wreck(previous, &others[i], old, cap, &lim, drive_factor)
            {
                let at = [alternate.pos[0], alternate.pos[2]];
                let [x, z] = at.map(Fx::to_int_trunc);
                if x >= EDGE && z >= EDGE && x < w.nx as i32 - EDGE && z < w.nz as i32 - EDGE
                    && self.contact_candidates.first(&previous, &alternate, others).is_none()
                {
                    let pose = ground.pose(at, drive.head, shape);
                    if !pose.refused() && TransitionProof::geometry(
                        [self.pos[0], self.pos[2]], at, current, pose, shape,
                        TransitionPolicy::motor(shape, current.steep, true),
                    ).accepted() {
                        // A dry plan must not count motion away from a
                        // lodged chunk as another tick standing still.
                        clearing_wreck = true;
                        if !alternate.blocks_route(&others[i]) {
                            self.next_plan = self.next_plan.min(tick.saturating_add(1));
                        }
                        self.drive = drive;
                        delta = movement;
                        nx = at[0];
                        nz = at[1];
                        target = pose;
                        self.contact_velocity = V3::new(
                            delta.dx.mul(Fx::from_int(TICKS)), Fx::ZERO,
                            delta.dz.mul(Fx::from_int(TICKS)),
                        );
                        terrain_allowed = true;
                        collision = None;
                    }
                }
            }
        }
        if alive && engine && self.pilot.is_none() && self.escape_left == 0
            && self.shove == V3::ZERO && collision.is_some() {
            // At a hull edge, try two feasible tangents before giving up
            // the whole tick. Each trial uses the installed transmission,
            // fresh terrain and every live neighbour. Bipeds can also slide
            // along moving traffic without replacing their route or pushing it.
            let blocker = &others[collision.unwrap()];
            if !blocker.moving || !self.rigs.is_empty() {
                if let Some(goal) = self.active_search_destination() {
                    let preferred = if blocker.moving && want != drive::NO_WAY {
                        let reach = Fx::from_int(self.navigation.corner_lookahead_units.max(1));
                        [self.pos[0].add(angle::cos(want).mul(reach)),
                            self.pos[2].add(angle::sin(want).mul(reach))]
                    } else { goal.map(Fx::from_int) };
                    let aim = [preferred[0].sub(self.pos[0]), preferred[1].sub(self.pos[2])];
                    let distance = Fx::dist_sq_wide(aim[0], aim[1]);
                    let mut best = None;
                    let mut best_cost = u128::MAX;
                    for axis in [blocker.head, angle::norm(blocker.head + angle::FULL / 4)] {
                        let mut way = axis;
                        let mut direction = [angle::cos(way), angle::sin(way)];
                        let along = aim[0].mul(direction[0]).add(aim[1].mul(direction[1]));
                        if along == Fx::ZERO { continue; }
                        if along < Fx::ZERO {
                            way = angle::norm(way + angle::FULL / 2);
                            direction = direction.map(Fx::neg);
                        }
                        let alignment = angle::cos(angle::diff(way, old.head)).max(Fx::ZERO);
                        let cap = if walk_direction.is_some() { speed }
                            else { speed.mul(alignment) };
                        let (drive, mut movement) = drive::advance(old, way, cap, &lim,
                            drive_factor, Fx::from_ratio(1, TICKS));
                        if walk_direction.is_some() {
                            let travel = drive.vel.div(Fx::from_int(TICKS));
                            movement.dx = direction[0].mul(travel);
                            movement.dz = direction[1].mul(travel);
                        }
                        let at = [self.pos[0].add(movement.dx), self.pos[2].add(movement.dz)];
                        let remaining = [preferred[0].sub(at[0]), preferred[1].sub(at[1])];
                        let cost = Fx::dist_sq_wide(remaining[0], remaining[1]);
                        if cost > distance
                            || (cost == distance
                                && (!self.omnidirectional_walk()
                                    || !blocker.moving
                                    || angle::diff(way, drive.head).abs()
                                        >= angle::diff(way, old.head).abs()))
                        {
                            continue;
                        }
                        let (x, z) = (at[0].to_int_trunc(), at[1].to_int_trunc());
                        if x < EDGE || z < EDGE || x >= w.nx as i32 - EDGE || z >= w.nz as i32 - EDGE { continue; }
                        let mut alternative = previous;
                        alternative.pos[0] = at[0]; alternative.pos[2] = at[1];
                        if !self.stable_hull_head() { alternative.head = drive.head; }
                        if self.contact_candidates.first(&previous, &alternative, others).is_some() { continue; }
                        let pose = ground.pose(at, drive.head, shape);
                        if !TransitionProof::geometry([self.pos[0],self.pos[2]],at,current,pose,shape,
                            TransitionPolicy::motor(shape,current.steep,false)).accepted() { continue; }
                        if cost < best_cost {
                            best_cost = cost;
                            best = Some((cost, drive, movement, at, pose, direction));
                        }
                    }
                    if let Some((cost, drive, movement, at, pose, direction)) = best {
                        support_alternative=true;
                        requested_step=V3::new(movement.dx,Fx::ZERO,movement.dz);
                        requested_yaw=angle::diff(drive.head,old.head);
                        self.drive = drive;
                        delta = movement;
                        nx = at[0]; nz = at[1]; target = pose;
                        self.contact_velocity = V3::new(delta.dx.mul(Fx::from_int(TICKS)),
                            Fx::ZERO, delta.dz.mul(Fx::from_int(TICKS)));
                        terrain_allowed = true;
                        collision = None;
                        // Keep the chosen tangent for one existing steering
                        // lookahead instead of steering straight back into the
                        // same wall next tick. It is a provisional prefix:
                        // every step still checks fresh terrain and neighbours.
                        let along = aim[0].mul(direction[0]).add(aim[1].mul(direction[1]));
                        let reach = Fx::from_int(self.navigation.corner_lookahead_units).min(along);
                        let point = [self.pos[0].add(direction[0].mul(reach)).to_int_trunc(),
                            self.pos[2].add(direction[1].mul(reach)).to_int_trunc()];
                        if !blocker.moving && cost < distance && reach > Fx::from_int(self.arrival)
                            && point[0] >= EDGE && point[1] >= EDGE
                            && point[0] < w.nx as i32 - EDGE && point[1] < w.nz as i32 - EDGE {
                            self.path = vec![point]; self.cursor = 0; self.partial_path = true;
                            self.segment_proofs.clear();
                            self.dry = false;
                        }
                    }
                }
            }
        }
        if alive
            && engine
            && !self.rigs.is_empty()
            && self.pilot.is_none()
            && self.escape_left == 0
            && self.shove == V3::ZERO
            && !terrain_allowed
            && collision.is_none()
            && speed > Fx::ZERO
        {
            let goal_pt = self
                .path
                .get(self.cursor)
                .copied()
                .or(self.active_search_destination())
                .map(|p| p.map(Fx::from_int));
            if let Some(goal_pt) = goal_pt {
                let base_way = if want != drive::NO_WAY { want } else { old.head };
                let cur_rem = [goal_pt[0].sub(self.pos[0]), goal_pt[1].sub(self.pos[2])];
                let cur_dist_sq = Fx::dist_sq_wide(cur_rem[0], cur_rem[1]);
                let std_offsets: &[i32] = &[
                    angle::FULL / 16,
                    -(angle::FULL / 16),
                    angle::FULL / 8,
                    -(angle::FULL / 8),
                    3 * angle::FULL / 16,
                    -(3 * angle::FULL / 16),
                ];
                let biped_offsets: &[i32] = &[
                    angle::FULL / 16,
                    -(angle::FULL / 16),
                    angle::FULL / 10,
                    -(angle::FULL / 10),
                    angle::FULL / 6,
                    -(angle::FULL / 6),
                    3 * angle::FULL / 16,
                    -(3 * angle::FULL / 16),
                    5 * angle::FULL / 24,
                    -(5 * angle::FULL / 24),
                    7 * angle::FULL / 32,
                    -(7 * angle::FULL / 32),
                    angle::QUARTER,
                    -angle::QUARTER,
                ];
                let offsets = if self.omnidirectional_walk() {
                    biped_offsets
                } else {
                    std_offsets
                };
                let feeler_shares: &[(i32, i32)] = if self.omnidirectional_walk() {
                    &[(1, 1), (1, 2), (1, 4)]
                } else {
                    &[(1, 1), (3, 4)]
                };
                let cardinal_head = [0, angle::QUARTER, angle::HALF, -angle::QUARTER]
                    .into_iter()
                    .min_by_key(|&c| angle::diff(c, old.head).abs())
                    .unwrap_or(old.head);
                'lip: for &off in offsets {
                    let feeler_way = angle::norm(base_way + off);
                    let torso_way =
                        if self.omnidirectional_walk() && walk_direction.is_some() && shape.wide_high_belly() {
                            cardinal_head
                        } else {
                            feeler_way
                        };
                    for &(num, den) in feeler_shares {
                        let share = Fx::from_ratio(num, den);
                        let (feeler_dir, feeler_spd) = if walk_direction.is_some() {
                            (
                                Some([angle::cos(feeler_way), angle::sin(feeler_way)]),
                                speed.mul(share),
                            )
                        } else {
                            let align = angle::cos(angle::diff(feeler_way, old.head)).max(Fx::ZERO);
                            if align <= Fx::from_ratio(25, 100) {
                                continue;
                            }
                            (None, speed.mul(share).mul(align))
                        };
                        let mut feeler_old = old;
                        if self.omnidirectional_walk() && num < den && feeler_old.vel > feeler_spd {
                            feeler_old.vel = feeler_spd;
                        }
                        let (cand_drive, mut movement) = drive::advance(
                            feeler_old,
                            torso_way,
                            feeler_spd,
                            &lim,
                            drive_factor,
                            Fx::from_ratio(1, TICKS),
                        );
                        if let Some(direction) = feeler_dir {
                            let tr = cand_drive.vel.div(Fx::from_int(TICKS));
                            movement.dx = direction[0].mul(tr);
                            movement.dz = direction[1].mul(tr);
                        }
                        if movement.dx == Fx::ZERO && movement.dz == Fx::ZERO {
                            continue;
                        }
                        let at = [self.pos[0].add(movement.dx), self.pos[2].add(movement.dz)];
                        let rem = [goal_pt[0].sub(at[0]), goal_pt[1].sub(at[1])];
                        let rem_sq = Fx::dist_sq_wide(rem[0], rem[1]);
                        if rem_sq >= cur_dist_sq {
                            continue;
                        }
                        let (fx_x, fx_z) = (at[0].to_int_trunc(), at[1].to_int_trunc());
                        if fx_x < EDGE
                            || fx_z < EDGE
                            || fx_x >= w.nx as i32 - EDGE
                            || fx_z >= w.nz as i32 - EDGE
                        {
                            continue;
                        }
                        let mut alt_obs = previous;
                        alt_obs.pos[0] = at[0];
                        alt_obs.pos[2] = at[1];
                        if !self.stable_hull_head() {
                            alt_obs.head = cand_drive.head;
                        }
                        if self
                            .contact_candidates
                            .first(&previous, &alt_obs, others)
                            .is_some()
                        {
                            continue;
                        }
                        let pose = ground.pose_crush_flag(at, cand_drive.head, shape);
                        let clear_belly = pose.blocked == 0
                            || pose.blocked < current.blocked
                            || (self.partial_path
                                && pose.blocked == current.blocked
                                && ground.keeps_belly_contacts(
                                    ([self.pos[0], self.pos[2]], old.head, current),
                                    (at, cand_drive.head, pose),
                                    shape,
                                ));
                        if !TransitionProof::geometry(
                            [self.pos[0], self.pos[2]],
                            at,
                            current,
                            pose,
                            shape,
                            TransitionPolicy::motor(shape, current.steep, clear_belly),
                        )
                        .accepted()
                        {
                            continue;
                        }
                        let cand_step = V3::new(movement.dx, Fx::ZERO, movement.dz);
                        let cand_yaw = angle::diff(cand_drive.head, old.head);
                        let mut cand_cadence = support_advance;
                        if support_window {
                            let Some(cyc) = self.step_cycle.get(&self.chassis) else {
                                continue;
                            };
                            let tr_len = cand_step.len_sq().sqrt();
                            cand_cadence = self
                                .walking_advance(cyc, b, tr_len, cand_yaw)
                                .max(support_advance);
                            let ceiling = self.foot_ceiling(&self.frame(b));
                            let fits_ok = with_motor_scratch(|scratch| {
                                let probe = std::cell::RefCell::new(&mut ground);
                                let surface_memo = ScratchSurfaceRef {
                                    scratch,
                                    probe: &probe,
                                };
                                let alt_memo = self.make_alt_memo();
                                let floor = |x: Fx, z: Fx| {
                                    scratch.floor_at(x, z, || {
                                        probe.borrow_mut().foot_floor_cell(x, z, ceiling)
                                    })
                                };
                                self.walking_motion_fits(
                                    b,
                                    [at[0], self.pos[1], at[1]],
                                    cand_drive.head,
                                    cand_yaw,
                                    cand_step,
                                    cand_yaw,
                                    cand_cadence,
                                    SupportForecast {
                                        turning: cand_cadence > 0,
                                        allow_continuation: true,
                                        has_rubble: rubble.touches(
                                            [fx_x - 64, fx_z - 64],
                                            [fx_x + 64, fx_z + 64],
                                        ) || rubble.structures().touches(
                                            [fx_x - 64, fx_z - 64],
                                            [fx_x + 64, fx_z + 64],
                                        ),
                                        intent: Some((cand_step, cand_yaw, cand_cadence)),
                                        ride: self.ride_now(b, gravity, response),
                                        previous_velocity: old_velocity,
                                        balance: alive && engine,
                                        drive: cand_drive,
                                        limits: lim,
                                        factor: drive_factor,
                                        direction: feeler_dir,
                                    },
                                    &floor,
                                    &surface_memo,
                                    &|p_at, p_head| {
                                        scratch.support_at(p_at, p_head, || {
                                            probe.borrow_mut().support_floors(p_at, p_head, shape)
                                        })
                                    },
                                    Some(&alt_memo),
                                )
                                .is_ok()
                            });
                            if !fits_ok {
                                continue;
                            }
                        }
                        walk_direction = feeler_dir;
                        support_alternative = false;
                        support_advance = cand_cadence;
                        support_hold = false;
                        requested_step = cand_step;
                        requested_yaw = cand_yaw;
                        self.drive = cand_drive;
                        delta = movement;
                        nx = at[0];
                        nz = at[1];
                        target = pose;
                        self.contact_velocity = V3::new(
                            delta.dx.mul(Fx::from_int(TICKS)),
                            Fx::ZERO,
                            delta.dz.mul(Fx::from_int(TICKS)),
                        );
                        terrain_allowed = true;
                        collision = None;
                        transition = TransitionProof::geometry(
                            [self.pos[0], self.pos[2]],
                            at,
                            current,
                            pose,
                            shape,
                            TransitionPolicy::motor(shape, current.steep, clear_belly),
                        );
                        transition_cause = None;
                        break 'lip;
                    }
                }
            }
        }
        // Contact alternatives must satisfy the same support window. Waiting
        // in the current pose is safe and preserves the route while feet finish.
        if support_window && support_alternative && terrain_allowed && collision.is_none() {
            if let Some(c)=self.step_cycle.get(&self.chassis) {
                let travel=V3::new(nx.sub(self.pos[0]),Fx::ZERO,nz.sub(self.pos[2])).len_sq().sqrt();
                let cadence=self.walking_advance(c,b,travel,angle::diff(self.drive.head,old.head)).max(support_advance);
                let ceiling=self.foot_ceiling(&self.frame(b));
                with_motor_scratch(|scratch| {
                let probe=std::cell::RefCell::new(&mut ground);
                let surface_memo=ScratchSurfaceRef{scratch,probe:&probe};
                let alt_memo=self.make_alt_memo();
                let floor=|x:Fx,z:Fx|scratch.floor_at(x,z,||probe.borrow_mut().foot_floor_cell(x,z,ceiling));
                let local_rubble = rubble.touches([nx.to_int_trunc() - 64, nz.to_int_trunc() - 64], [nx.to_int_trunc() + 64, nz.to_int_trunc() + 64])
                    || rubble.structures().touches([nx.to_int_trunc() - 64, nz.to_int_trunc() - 64], [nx.to_int_trunc() + 64, nz.to_int_trunc() + 64]);
                if let Err(reason)=self.walking_motion_fits(b,[nx,self.pos[1],nz],self.drive.head,angle::diff(self.drive.head,old.head),requested_step,requested_yaw,cadence,SupportForecast{turning:cadence>0,allow_continuation:true,has_rubble:local_rubble,intent:Some((requested_step,requested_yaw,cadence)),ride:self.ride_now(b,gravity,response),previous_velocity:old_velocity,balance:alive&&engine,drive:self.drive,limits:lim,factor:drive_factor,direction:walk_direction},&floor,&surface_memo,&|at,head|scratch.support_at(at,head,||probe.borrow_mut().support_floors(at,head,shape)),Some(&alt_memo)) {
                    support_hold=true;
                    nx=self.pos[0];nz=self.pos[2];target=current;
                    delta.dx=Fx::ZERO;delta.dz=Fx::ZERO;
                    self.drive.vel=if alive && engine && want!=drive::NO_WAY && speed>Fx::ZERO && old.vel>Fx::ZERO {
                        drive::advance(old,drive::NO_WAY,Fx::ZERO,&lim,drive_factor,Fx::from_ratio(1,TICKS)).0.vel.max(Fx::ZERO)
                    } else {
                        Fx::ZERO
                    };
                    self.drive.head=old.head;self.drive.yaw_rate=0;
                    self.contact_velocity=V3::ZERO;
                    support_advance=cadence;
                    transition_cause.get_or_insert(reason);
                    if let Some(trace)=self.anchor_trace.as_deref_mut() {
                        trace.window(1,true,true);trace.window_reason=Some(reason.as_str());
                    }
                }
                });
            }
        }
        if collision.is_some() {transition.refuse(TransitionReason::Obstacle);}
        if self.anchor_trace.is_some() {
            if let Some(reason)=transition_cause {transition.refuse(reason);}
            self.transition_sources(&mut ground,&mut transition,[old.head,next.head],shape);
            self.anchor_trace.as_deref_mut().unwrap().transition=Some(transition);
        }
        let allowed = terrain_allowed && collision.is_none();
        let path = if allowed {
            self.blocked = false;
            self.pos[0] = nx;
            self.pos[2] = nz;
            if support_hold {
                Fx::ZERO
            } else {
                self.drive.vel.div(Fx::from_int(TICKS))
            }
        } else {
            self.drive.vel = Fx::ZERO;
            self.drive.head = old.head;
            self.drive.yaw_rate = 0;
            self.blocked = true;
            if terrain_allowed {
                if let Some(index) = collision {
                    // The route was valid when planned, but another hull
                    // now occupies it. Parked hulls request an immediate
                    // detour. Moving queues retain the existing cadence,
                    // giving the leader time to clear before rerouting.
                    if self.destination.is_some() {
                        if self.blocked_ticks == 0 && !others[index].moving {
                            let replan_delay = if !self.rigs.is_empty() {
                                self.navigation
                                    .contact_replan_ticks
                                    .max(self.active_walking_terrain().portal_replan_ticks / 2)
                            } else {
                                self.navigation.contact_replan_ticks
                            };
                            self.next_plan = self.next_plan.min(tick.saturating_add(replan_delay));
                        } else if !self.rigs.is_empty()
                            && others[index].moving
                            && self.blocked_ticks + 1 == (self.navigation.recovery_ticks / 2).max(1)
                        {
                            self.next_plan = self.next_plan.min(tick.saturating_add(1));
                        }
                    }
                    let drive = V3::new(
                        delta.dx.mul(Fx::from_int(TICKS)),
                        Fx::ZERO,
                        delta.dz.mul(Fx::from_int(TICKS)),
                    );
                    self.record_contact(index, &others[index], drive.add(self.shove));
                }
            } else {
                if !self.rigs.is_empty() && self.blocked_ticks == 0 && self.destination.is_some() {
                    self.next_plan = self.next_plan.min(tick.saturating_add(1));
                }
                self.shove = V3::ZERO;
                self.contact_velocity = V3::ZERO;
            }
            Fx::ZERO
        };
        self.brake_shove(&lim);
        completed("terrain_collision");
        if self.rigs.is_empty()
            && ((allowed && target.crush > 0) || (!allowed && current.crush > 0))
        {
            self.cut = ground.crushed_limit(
                [self.pos[0], self.pos[2]],
                self.drive.head,
                shape,
                self.cut_limit,
            );
        }
        completed("terrain_crush");
        // A dry search is a block even if its tiny reachable pocket contains
        // several cells. Only recovery can change the next search start.
        // A search still walking is not a block: the hull is waiting.
        // A tracked vehicle that already backed off can exhaust its search
        // from the new position. The shared scheduler grants no start slot
        // during the retry delay. Count that standstill against the remaining
        // manoeuvres without starting a search or spending the queue's turn.
        let waiting_after_escape = self.rigs.is_empty()
            && self.escape > 0
            && self.escape < ESCAPES
            && self.escape_left == 0
            && tick < self.next_plan;
        if self.needs_recovery
            && !clearing_wreck
            && (self.may_start || self.escape == 0 || waiting_after_escape)
            && !self.searching()
            && self.destination.is_some()
            && self.path.is_empty()
        {
            self.blocked = true;
        }
        let escape_speed = Fx::from_int(self.speed)
            .mul(response.engine)
            .mul(response.traction)
            .mul(Fx::from_ratio(self.navigation.escape_speed_pct, 100));
        let step_l1 = nx.sub(old_pos[0]).abs().add(nz.sub(old_pos[2]).abs());
        let free_forward_step = allowed
            && !support_hold
            && self.contact.is_none()
            && traffic_hint.is_none()
            && step_l1 > Fx::ZERO
            && (self.blocked_ticks == 0 || step_l1 >= Fx::from_ratio(1, 8))
            && (self.drive.vel.abs() > old.vel.abs() || self.drive.vel.abs() > Fx::ZERO);
        if self.escape_left > 0 {
            // A refused manoeuvre is over: the next one begins at once
            // instead of counting down against the same wall.
            let escape_progressed = allowed && !support_hold;
            self.escape_left = if escape_progressed { self.escape_left - 1 } else { 0 };
            if self.escape_left == 0 {
                self.path.clear();
                self.cursor = 0;
                self.next_plan = tick.saturating_add(1);
                if !escape_progressed {
                    self.blocked_ticks = self.navigation.recovery_ticks;
                }
            }
        } else if self.blocked
            || (support_hold && self.destination.is_some())
            || (self.leg_side_guard
                && self.blocked_ticks > 0
                && self.destination.is_some()
                && !free_forward_step
                && self.drive.vel.abs() <= escape_speed)
        {
            // A biped translates independently of its torso heading. A tiny
            // accepted step or torso turn between contacts is not clearance:
            // it must not reset recovery forever in converging walking rows.
            self.blocked_ticks = self.blocked_ticks.saturating_add(1);
        } else if !support_hold
            && (self.drive.vel.abs() > escape_speed
                || free_forward_step
                || (self.leg_side_guard && traffic_hint.is_none() && self.contact.is_none()))
        {
            self.blocked_ticks = 0;
        }
        // Review #3: evaluate multiped diagonal crater-rim unwedge AFTER the current
        // tick's support/transition probe sets `last_window_reason` / `transition_cause`
        // and updates `blocked_ticks` (saved in snapshots, so restoring at tick 5 fires
        // identically on tick 6 with zero extra snapshot fields).
        if alive
            && engine
            && self.rigs.len() == 4
            && !self.partial_path
            && !actively_yielding
            && !classical_intervened
            && self.contact.is_none()
            && self.escape_left == 0
            && self.blocked_ticks == 6
            && !self.searching()
            && pre_nav_want != drive::NO_WAY
            && (matches!(self.last_window_reason, Some(TransitionReason::Diagonal))
                || matches!(transition_cause, Some(TransitionReason::Diagonal)))
        {
            let old_rem = self.path.get(self.cursor..).unwrap_or(&[]).to_vec();
            self.try_unwedge_start_avoiding(
                w,
                b,
                others,
                rubble,
                None,
                Some(pre_nav_want),
                Some(&mut ground),
            );
            if !self.path.is_empty() && self.path.as_slice() != old_rem.as_slice() {
                self.blocked_ticks = 0;
                self.escape = 0;
            }
        }
        completed("terrain");
        let mut advanced = 0;
        if let Some(c) = self.step_cycle.get(&self.chassis) {
            let yaw = angle::diff(self.drive.head, old.head);
            advanced = self.walking_advance(c,b,path,yaw).max(if allowed {support_advance} else {0});
            self.phase = angle::norm(self.phase.wrapping_add(advanced));
        } else if b.wheel_radius > 0 {
            self.roll_axles(b, old_pos, old.head);
        } else if b.rear_trailer {
            self.phase = self.trailer_phase(b, old_pos, old.head);
        }
        if let Some(t)=self.anchor_trace.as_deref_mut() {
            let row=t.motor_step.get_or_insert([0;5]);
            row[1]=i64::from(support_advance);row[2]=i64::from(advanced);
            row[3]=i64::from(allowed);row[4]=i64::from(support_alternative);
        }
        let rigid_axle = self.rigs.is_empty() && (b.wheel_radius > 0 || b.rear_trailer);
        let nominal = if rigid_axle {
            Self::rigid_axle_supports(b, shape.half)
        } else {
            crate::ride::supports_of(&self.chassis)
        };
        let (hc, hs) = crate::ride::heading_of(self.drive.head);
        let accepted_vel = V3::new(
            self.pos[0].sub(old_pos[0]),
            Fx::ZERO,
            self.pos[2].sub(old_pos[2]),
        )
        .scale(Fx::from_int(TICKS));
        let support_position = [self.pos[0], self.pos[2]];
        if allowed && support_position == probed_position && self.drive.head == probed_head {
            // The accepted pose is already a full clearance result for next
            // tick's current pose. The usual terrain edit invalidation still
            // applies, and the suspension has its own footprint query below.
            Self::ground_slot(&mut self.ground_memo, support_position, probed_head, shape).pose =
                Some(probed_pose);
        }
        let f = Self::cached_floors(
            &mut self.ground_memo,
            &mut ground,
            support_position,
            self.drive.head,
            shape,
        );
        let lookahead_ok = !self.rigs.is_empty()
            && self.carried()
            && alive
            && engine
            && (accepted_vel.x.abs() > Fx::from_ratio(1, 4)
                || accepted_vel.z.abs() > Fx::from_ratio(1, 4));
        let ahead_raw = lookahead_ok.then(|| {
            let dt_la = Fx::from_ratio(3, 20);
            let lo_edge = Fx::from_int(EDGE);
            let hi_x = Fx::from_int((w.nx as i32 - EDGE).max(EDGE));
            let hi_z = Fx::from_int((w.nz as i32 - EDGE).max(EDGE));
            let ahead_at = [
                self.pos[0].add(accepted_vel.x.mul(dt_la)).clamp(lo_edge, hi_x),
                self.pos[2].add(accepted_vel.z.mul(dt_la)).clamp(lo_edge, hi_z),
            ];
            Self::cached_floors(
                &mut self.ground_memo,
                &mut ground,
                ahead_at,
                self.drive.head,
                shape,
            )
        });
        self.terrain_columns = ground.take_columns();
        let base_floors = [f[3], f[1], f[2], f[0]];
        self.floors = base_floors;
        let floors = if rigid_axle {
            Self::rigid_axle_floors(b, shape, base_floors)
        } else {
            self.blend_lookahead_floors(base_floors, ahead_raw)
        };
        // A walker stands on the legs it still has (ADR-280); a tracked
        // hull on all four nominal points over the probe's floors.
        let legs = self.leg_supports(&nominal, &floors);
        let (support, ground) = legs
            .as_ref()
            .map_or((nominal.as_slice(), floors.as_slice()), SupportSet::slices);
        let mut r = self.ride_now(b, gravity, response);
        self.apply_slope_crouch(&mut r, &base_floors);
        let active_limp_ride = limp_plan.active
            && ((advanced > 0 && want != drive::NO_WAY) || self.shove != V3::ZERO);
        if active_limp_ride && !support.is_empty() && support.len() < 4 {
            let full = r.preload.mul(Fx::from_int(4)).div(Fx::from_int(support.len() as i32));
            r.preload = r.preload.add(full.sub(r.preload).mul(limp_plan.preload_boost));
        } else if self.terrain_capability().real_foot_supports
            && !support.is_empty()
            && support.len() != 4
        {
            r.preload = r.preload.mul(Fx::from_int(4)).div(Fx::from_int(support.len() as i32));
        }
        // Legs cancel most drive torque, but leave a damped body response.
        // Read accepted displacement: a strafing biped must lean along its
        // travel, not along its turning torso. A collision/order discontinuity
        // is capped at gravity before active balancing, without a square root.
        // Existing hull angular velocity supplies the inertia and is saved.
        let mut sway = if !self.rigs.is_empty() && self.carried() && alive && engine {
            let velocity = V3::new(self.pos[0].sub(old_pos[0]), Fx::ZERO,
                self.pos[2].sub(old_pos[2])).scale(Fx::from_int(TICKS));
            let acceleration = velocity.sub(old_velocity).scale(Fx::from_int(TICKS));
            let peak = acceleration.x.abs().max(acceleration.z.abs()).max(r.gravity);
            let share = Fx::from_ratio(i32::from(self.chassis.gait.map_or(0, |g| g.body_sway_pct)),100);
            acceleration.scale(if peak > Fx::ZERO { share.mul(r.gravity.div(peak)) } else { Fx::ZERO })
        } else if rigid_axle {
            // Rigid Studio axles have no independent suspension travel. The
            // stock sprung-body lean would rotate the contact patches through
            // level ground. Terrain and external impulses still drive the ride.
            V3::ZERO
        } else {
            let dv_cap = lim.brake.max(lim.accel).mul(drive_factor);
            let dv = self.drive.vel.sub(old.vel).clamp(dv_cap.neg(), dv_cap);
            crate::ride::sway_of(
                dv.mul(Fx::from_int(TICKS)),
                self.drive.vel,
                angle::diff(self.drive.head, old.head),
                self.drive.head,
            )
        };
        if active_limp_ride {
            let clr = r.clearance.max(Fx::from_ratio(1, 10));
            let arm_x = nominal[0].x.abs().div(clr).min(Fx::from_ratio(9, 4));
            let arm_z = nominal[0].z.abs().div(clr).min(Fx::from_ratio(9, 4));
            let lx = limp_plan.sway_local_x.mul(arm_x);
            let lz = limp_plan.sway_local_z.mul(arm_z);
            let wx = lx.mul(hc).sub(lz.mul(hs));
            let wz = lx.mul(hs).add(lz.mul(hc));
            sway = sway.add(V3::new(wx, Fx::ZERO, wz));
        }
        let dead_walker = !self.rigs.is_empty()
            && !self.carried()
            && (!alive
                || (0..self.rigs.len()).all(|i| self.legs_lost[i] || self.legs_buckled[i]));
        let pre_step_y = self.hull.y;
        if dead_walker && self.hull.vy > Fx::ZERO {
            self.hull.vy = Fx::ZERO;
        }
        phys::step(
            &mut self.hull,
            support,
            ground,
            (hc, hs),
            sway,
            &r,
            Fx::from_ratio(1, TICKS),
        );
        if dead_walker {
            if self.hull.vy > Fx::ZERO {
                self.hull.vy = Fx::ZERO;
            }
            let floor_top = support
                .iter()
                .zip(ground.iter())
                .fold(Fx::MIN, |acc, (s, &g)| {
                    let rx = s.x.mul(hc).sub(s.z.mul(hs));
                    let rz = s.x.mul(hs).add(s.z.mul(hc));
                    let lift = self.hull.up.x.mul(rx).add(self.hull.up.z.mul(rz)).neg();
                    acc.max(g.add(r.clearance).sub(r.travel).sub(lift))
                });
            if self.hull.y > pre_step_y && pre_step_y >= floor_top {
                self.hull.y = pre_step_y;
            }
        }
        if rigid_axle {
            self.clamp_rigid_axle_floors(b, shape, base_floors);
        }
        self.pos[1] = self
            .hull
            .y
            .sub(crate::ride::ride_of(&self.chassis).clearance);
        completed("ride");
        if let Wheels::Hybrid(wheel) = self.wheels {
            let level = base_floors.iter().all(|&y| y == base_floors[0])
                && ahead_raw.is_none_or(|a| a.iter().all(|&y| y == base_floors[0]));
            if alive && engine && level && self.drive.head == old.head
                && self.try_rolling_stance(w, rubble, b)
            {
                self.phase = angle::norm(self.phase.wrapping_sub(advanced));
                self.wheels = Wheels::Hybrid(angle::norm(wheel.wrapping_add(self.wheel_advance(b, old_pos))));
                completed("feet");
                return;
            }
        }
        let feet_linear=if support_window && allowed {requested_step}else{
            V3::new(self.pos[0].sub(old_pos[0]),self.pos[1].sub(old_pos[1]),self.pos[2].sub(old_pos[2]))};
        let feet_yaw=if support_window && allowed {requested_yaw}else{angle::diff(self.drive.head,old.head)};
        let cycles=Fx::from_ratio(advanced,angle::FULL);
        if !self.rigs.is_empty() {let root=self.frame(b);self.fit_stance_height(w,rubble,b,previous_hull,&root,cycles,feet_linear,feet_yaw);}
        self.step_feet(w,rubble,b,feet_linear,feet_yaw,cycles);
        completed("feet");
    }
    pub fn save(&self, b: &mut Blob) {
        for v in self.pos {
            b.fx(v);
        }
        b.i32(self.drive.head);
        b.fx(self.drive.vel);
        b.i32(self.drive.yaw_rate);
        for v in [
            self.hull.y,
            self.hull.vy,
            self.hull.up.x,
            self.hull.up.y,
            self.hull.up.z,
            self.hull.w.x,
            self.hull.w.y,
            self.hull.w.z,
            self.hull.load,
        ] {
            b.fx(v);
        }
        // The high half of old rigid-wheel snapshots was always zero.
        // Loading them starts both lanes at the original common angle.
        b.i32(match self.wheels {
            Wheels::Axles(wheel) | Wheels::Hybrid(wheel) => angle::norm(self.phase) | (wheel << 16),
            Wheels::None => self.phase,
        });
        b.usize(self.cursor);
        b.bool(self.destination.is_some());
        if let Some(p) = self.destination {
            for v in p {
                b.i32(v);
            }
        }
        b.usize(self.waypoint);
        b.u32(self.laps);
        b.bool(self.enabled);
        b.bool(self.blocked);
        b.u32(self.blocked_ticks);
        b.u32(self.escape_left);
        b.u32(self.escape);
        b.bool(self.needs_recovery);
        b.i32(self.recovery_head);
        b.u32(self.next_plan);
        for list in [&self.path, &self.route] {
            b.u32(list.len() as u32);
            for p in list {
                b.i32(p[0]);
                b.i32(p[1]);
            }
        }
        b.u32(self.feet.len() as u32);
        for f in &self.feet {
            f.save(b);
        }
        for lost in &self.legs_lost {
            b.bool(*lost);
        }
        for buckled in &self.legs_buckled {
            b.bool(*buckled);
        }
        b.fx(self.shove.x);
        b.fx(self.shove.z);
        // A search still walking its frontier (ADR-306). Without it a
        // restored hull would answer the same order a tick later than the
        // hull it was restored from.
        b.bool(self.hunt.is_some());
        if let Some(hunt) = &self.hunt {
            hunt.save(b);
        }
        b.bool(self.partial_path);
        for v in self.recovery_origin {
            b.fx(v);
        }
    }
    pub fn load(&mut self, s: &mut Scan) -> bool {
        self.load_version(s, true, true, true, LEGACY_SNAPSHOT_HEIGHT)
    }
    pub(crate) fn load_version(
        &mut self,
        s: &mut Scan,
        continuation: bool,
        live_support: bool,
        foot_v2: bool,
        ceiling: i32,
    ) -> bool {
        self.support_fresh=false;
        self.prepared_feet=None;
        self.ground_memo = None;
        self.contact_candidates.clear();
        self.clear_contact();
        self.pilot = None;
        self.dry = false;
        self.prepared_hunt = false;
        self.unsmoothed_plan = false;
        self.prepared_terrain_change = false;
        self.anchor_trace = None;
        // A whole-map search in flight is the range's own snapshot section
        // (ADR-680), read after every hull.
        self.coarse = None;
        self.allow_coarse(None);
        self.fine_unwalked = false;
        self.walked_start = false;
        self.may_start = true;
        self.started = false;
        self.damage_detour = None;
        self.suppress_damage_opening = false;
        self.resume_budget = None;
        self.terrain_columns = nav::vehicle::Columns::default();
        self.segment_proofs.clear();
        self.seen_world_source = (0, 0, 0);
        self.cut_limit = usize::MAX;
        self.pos = std::array::from_fn(|_| s.fx());
        self.drive = Drive {
            head: s.i32(),
            vel: s.fx(),
            yaw_rate: s.i32(),
        };
        self.hull = Chassis {
            y: s.fx(),
            vy: s.fx(),
            up: V3::new(s.fx(), s.fx(), s.fx()),
            w: V3::new(s.fx(), s.fx(), s.fx()),
            load: s.fx(),
        };
        self.phase = s.i32();
        if let Wheels::Axles(wheel) | Wheels::Hybrid(wheel) = &mut self.wheels {
            *wheel = angle::norm(self.phase >> 16);
            self.phase = angle::norm(self.phase);
        }
        self.cursor = s.usize();
        self.destination = s.bool().then(|| [s.i32(), s.i32()]);
        self.waypoint = s.usize();
        self.laps = s.u32();
        self.enabled = s.bool();
        self.blocked = s.bool();
        self.blocked_ticks = s.u32();
        self.escape_left = s.u32();
        self.escape = s.u32();
        self.needs_recovery = s.bool();
        self.recovery_head = s.i32();
        self.next_plan = s.u32();
        for list in [&mut self.path, &mut self.route] {
            list.clear();
            let n = s.u32();
            if n > 6400 {
                return false;
            }
            for _ in 0..n {
                list.push([s.i32(), s.i32()]);
            }
        }
        if s.u32() as usize != self.rigs.len() {
            return false;
        }
        for f in &mut self.feet {
            match crate::gait::Foot::load_version(s, live_support, foot_v2) {
                Some(v) => *f = v,
                None => return false,
            }
        }
        for lost in &mut self.legs_lost {
            *lost = s.bool();
        }
        for buckled in &mut self.legs_buckled {
            *buckled = s.bool();
        }
        self.shove = V3::new(s.fx(), Fx::ZERO, s.fx());
        if self.shove.len_sq() > Fx::from_int(1_000_000) {
            return false;
        }
        self.sync_emergency_swing();
        self.hunt = if s.bool() {
            match nav::vehicle::Hunt::load_with_surface(s, &self.yielding, self.terrain_detail, self.rigs.is_empty()) {
                Some(mut hunt) => {
                    hunt.set_grade_slack(Fx::from_ratio(
                        self.navigation.grade_exit_slack_mm,
                        voxel::unit::WORLD_MM as i32,
                    ));
                    Some(std::sync::Arc::new(hunt))
                }
                None => return false,
            }
        } else {
            None
        };
        self.partial_path = continuation && s.bool();
        self.recovery_origin = if continuation {
            [s.fx(), s.fx()]
        } else {
            [self.pos[0], self.pos[2]]
        };
        s.ok()
            && (!self.partial_path || self.destination.is_some())
            && self
                .recovery_origin
                .iter()
                .all(|p| *p >= Fx::ZERO && *p < Fx::from_int(MAX_SIDE))
            && self.escape_left <= self.navigation.escape_ticks.saturating_mul(4)
            && (0..angle::FULL).contains(&self.recovery_head)
            && self.pos[0] >= Fx::ZERO
            && self.pos[0] < Fx::from_int(MAX_SIDE)
            && self.pos[2] >= Fx::ZERO
            && self.pos[2] < Fx::from_int(MAX_SIDE)
            && self.pos[1] > Fx::from_int(-LEGACY_SNAPSHOT_HEIGHT)
            && self.pos[1] < Fx::from_int(ceiling.max(LEGACY_SNAPSHOT_HEIGHT))
            && self.drive.vel.abs() <= Fx::from_int(200).max(
                Fx::from_int(self.speed).mul(Fx::from_ratio(self.chassis.descend.max(100),100)))
            && [self.hull.up.x, self.hull.up.y, self.hull.up.z]
                .iter()
                .all(|v| v.abs() <= Fx::ONE)
            && self.hull.load >= Fx::ZERO
            && self.hull.load <= Fx::ONE
            && self
                .path
                .iter()
                .chain(&self.route)
                .all(|p| p.iter().all(|v| *v >= 0 && *v < MAX_SIDE))
            && self
                .destination
                .is_none_or(|p| p.iter().all(|v| (EDGE..MAX_SIDE).contains(v)))
            && self.cursor <= self.path.len()
            && (self.route.is_empty() || self.waypoint < self.route.len())
    }
}
pub fn floor(w: &World, x: i32, z: i32) -> i32 {
    if x < 0 || z < 0 || x >= w.nx as i32 || z >= w.nz as i32 {
        return 192;
    }
    // The world updates this ceiling on every applied edit; probing the
    // height voxel by voxel here repeats that work for every foot contact.
    w.column_ceiling(x as u32, z as u32) as i32
}

#[cfg(test)]
#[path = "range_coarse_budget_tests.rs"]
mod coarse_budget_tests;
#[cfg(test)]
#[path = "range_fine_start_tests.rs"]
mod fine_start_tests;

#[cfg(test)]
#[path = "range_coarse_obstacle_tests.rs"]
mod coarse_obstacle_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use modding::range::RangeUnitKind;
    #[test]
    fn motor_height_memo_keeps_fractional_points_exact_and_restarts_with_selection() {
        let read=|x:Fx,z:Fx|Fx(x.raw().rotate_left(19).wrapping_add(z.raw().rotate_right(7)));
        for base in [Fx::ZERO,Fx::from_int(16)] {
            let memo=MotorFloorMemo::default();let reads=std::cell::Cell::new(0);
            let mut seed=17u64;
            for i in 0..2048 {
                seed=seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let x=if i<8 {Fx::from_int(64).add(Fx(i))}else{Fx(seed as i64)};
                let z=Fx(seed.rotate_left(29) as i64);let expected=read(x,z).add(base);
                let evaluate=||{reads.set(reads.get()+1);expected};
                assert_eq!(memo.at(x,z,evaluate),expected);let before=reads.get();
                assert_eq!(memo.at(x,z,evaluate),expected);assert_eq!(reads.get(),before);
            }
            assert!(reads.get()>128,"exercise collisions and replacement,not just a fixed point");
            let x=Fx::from_int(64);let z=Fx::from_int(65);
            assert_eq!(memo.at(x,z,||base),base);
        }
    }

    #[test]
    fn spider_small_scratch_preserves_full_capacity_feet_and_reason_trace() {
        let w=World::new(1536,96,1536,65536,Box::new(Ground {depth:0}));
        let body=voxel::unit::spider();
        let mut motion=Motion::new([320,16,512],RangeUnitKind::Spider,&body);
        assert_eq!(motion.rigs.len(),8);
        motion.enabled=true;motion.pilot=Some([1,1]);
        let rubble=nav::vehicle::Rubble::new();
        let mut saw_ready=false;let mut saw_swing=false;
        for tick in 0..96 {
            let old=(motion.pos,motion.drive.head,motion.phase);
            step(&mut motion,&w,&body,&[],tick);
            let root=motion.frame(&body);
            let gait=crate::gait::Gait::of(motion.chassis.gait.as_ref().unwrap());
            let ground=std::cell::RefCell::new(nav::vehicle::Probe::new(&w).with_rubble(&rubble));
            let floor=|x:Fx,z:Fx|ground.borrow_mut().foot_floor(x,z);
            let cycles=Fx::from_ratio(angle::diff(motion.phase,old.2),angle::FULL);
            let stance=crate::gait::Stance {grounded:motion.hull.grounded(),root:&root,
                head:motion.drive.head,phase:motion.phase,lift_scale:motion.walking_lift(&gait,cycles),
                linear:V3::new(motion.pos[0].sub(old.0[0]),motion.pos[1].sub(old.0[1]),motion.pos[2].sub(old.0[2])),
                angular:angle::diff(motion.drive.head,old.1),cycles,gait:&gait,floor:&floor};
            let mut small=motion.feet.clone();let mut full=small.clone();
            let mut cached=small.clone();let heights=MotorFloorMemo::default();
            let cached_floor=|x,z|heights.at(x,z,||floor(x,z));
            let cached_stance=crate::gait::Stance{floor:&cached_floor,..stance};
            let mut trace_small=crate::gait::AnchorTrace::default();
            let mut trace_full=crate::gait::AnchorTrace::default();
            let mut trace_cached=crate::gait::AnchorTrace::default();
            let profile=motion.terrain_capability();
            Motion::advance_walking_feet_sized::<8>(&motion.rigs,&mut small,&motion.legs_lost,&motion.legs_buckled,
                &stance,motion.leg_side_guard,profile.min_support_pct,motion.carried(),motion.has_support_window(),
                Motion::walking_spread(&root),motion.fold_milli,false,Some(&mut trace_small),&ground,profile);
            Motion::advance_walking_feet_sized::<256>(&motion.rigs,&mut full,&motion.legs_lost,&motion.legs_buckled,
                &stance,motion.leg_side_guard,profile.min_support_pct,motion.carried(),motion.has_support_window(),
                Motion::walking_spread(&root),motion.fold_milli,false,Some(&mut trace_full),&ground,profile);
            Motion::advance_walking_feet_sized::<8>(&motion.rigs,&mut cached,&motion.legs_lost,&motion.legs_buckled,
                &cached_stance,motion.leg_side_guard,profile.min_support_pct,motion.carried(),motion.has_support_window(),
                Motion::walking_spread(&root),motion.fold_milli,false,Some(&mut trace_cached),&ground,profile);
            assert_eq!(small,full,"real Spider scratch tick{tick}");
            assert_eq!(cached,full,"real Spider exact floor memo tick{tick}");
            assert_eq!(trace_cached.events(),trace_full.events(),"cached reason trace tick{tick}");
            assert_eq!(trace_cached.dropped,trace_full.dropped);
            assert_eq!(trace_small.events(),trace_full.events(),"reason trace tick{tick}");
            assert_eq!(trace_small.dropped,trace_full.dropped);
            saw_ready|=small.iter().any(|f|f.ready());
            saw_swing|=small.iter().any(|f|!f.planted());
        }
        assert!(saw_ready && saw_swing,"exercise actual stance and swing");
    }
    #[test]
    fn parked_ground_memo_matches_fresh_physics_after_edits_rubble_and_shoves() {
        struct Level;
        impl voxel::Generator for Level {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 {
                u16::from(y < 16)
            }
        }
        let mut w = World::new(256, 64, 256, 65536, Box::new(Level));
        // Include a walker on the already lowered floor, then repeat
        // with new terrain so it also experiences a real cut at tick 40.
        for (kind, reset) in [
            (RangeUnitKind::Tank, false),
            (RangeUnitKind::Strider, false),
            (RangeUnitKind::Strider, true),
        ] {
            if reset {
                w = World::new(256, 64, 256, 65536, Box::new(Level));
            }
            let body = if kind == RangeUnitKind::Tank {
                voxel::unit::tank()
            } else {
                voxel::unit::strider()
            };
            let mut cached = Motion::new([128, 16, 128], kind, &body);
            let mut fresh = cached.clone();
            let mut rubble = nav::vehicle::Rubble::new();
            for tick in 0..120 {
                let mut changed = nav::vehicle::Changed::default();
                if tick == 40 {
                    for x in 90..160 {
                        for z in 90..160 {
                            w.queue_edit(voxel::Edit::dig(x, 15, z));
                            changed.column(x as i32, z as i32);
                        }
                    }
                    w.flush();
                }
                if tick == 60 {
                    rubble.insert([128, 128], 20);
                    changed.column(128, 128);
                }
                if tick == 80 {
                    for m in [&mut cached, &mut fresh] {
                        m.receive_contact(V3::new(Fx::from_int(20), Fx::ZERO, Fx::ZERO));
                    }
                }
                cached.passive_changed(
                    &w,
                    &rubble,
                    &body,
                    98,
                    crate::mobility::Mobility::intact(true),
                    &[],
                    Some(&changed),
                );
                // 'None' means every column changed. That cancels the
                // walker's pending landing even on quiet ticks. Evict
                // derived reads but deliver the same real edits to both.
                fresh.invalidate_support_fresh_for_test();
                fresh.passive_changed(
                    &w,
                    &rubble,
                    &body,
                    98,
                    crate::mobility::Mobility::intact(true),
                    &[],
                    Some(&changed),
                );
                assert_eq!(
                    motion_bytes(&cached),
                    motion_bytes(&fresh),
                    "kind {kind:?}, tick {tick}"
                );
            }
        }
    }

    #[test]
    fn accepted_driving_pose_matches_fresh_clearance_through_terrain_changes() {
        let mut world = World::new(640, 64, 640, 65_536, Box::new(Ground { depth: 0 }));
        world.prepare_navigation([4, 5]);
        let body = voxel::unit::tank();
        let mut cached = Motion::new([128, 16, 128], RangeUnitKind::Tank, &body);
        cached.enabled = true;
        let mut fresh = cached.clone();
        let mut rubble = nav::vehicle::Rubble::new();
        let mut reused_moving_pose = false;
        for tick in 0..64 {
            let mut changed = nav::vehicle::Changed::default();
            let before = [cached.pos[0], cached.pos[2]];
            if tick == 16 || tick == 32 {
                let [x, z] = before.map(Fx::to_int_trunc);
                for x in x - 8..=x + 8 {
                    for z in z - 8..=z + 8 {
                        if tick == 16 {
                            world.queue_dig(x as u32, 15, z as u32);
                        } else {
                            rubble.insert([x, z], 22);
                        }
                        changed.column(x, z);
                    }
                }
                if tick == 16 {
                    world.flush();
                }
            }
            let pilot = if tick < 36 { [1, 0] } else { [1, 1] };
            fresh.ground_memo = None;
            for motion in [&mut cached, &mut fresh] {
                motion.pilot = Some(pilot);
                motion.step(
                    &world,
                    &body,
                    true,
                    true,
                    crate::mobility::Mobility::intact(true),
                    &[],
                    tick,
                    98,
                    &rubble,
                    &changed,
                );
            }
            assert_eq!(motion_bytes(&cached), motion_bytes(&fresh), "tick {tick}");
            reused_moving_pose |= [cached.pos[0], cached.pos[2]] != before
                && cached.ground_memo.is_some_and(|memo| memo.pose.is_some());
        }
        assert!(reused_moving_pose);
    }

    #[test]
    fn fixed_clock_preserves_full_speed_distance_over_five_seconds() {
        let w = World::new(640, 64, 640, 65536, Box::new(Ground { depth: 0 }));
        let body = voxel::unit::tank();
        let mut m = Motion::new([128, 16, 128], RangeUnitKind::Tank, &body);
        m.enabled = true;
        m.pilot = Some([1, 0]);
        m.drive.vel = Fx::from_int(m.speed);
        let start = m.pos[0];
        for tick in 0..modding::clock::HZ * 5 {
            step(&mut m, &w, &body, &[], tick);
        }
        let expected = Fx::from_int(m.speed * 5);
        assert!(m.pos[0].sub(start).sub(expected).abs() < Fx::from_ratio(1, 1000));
    }
    #[test]
    fn command_base_is_anchored_under_contact_and_blast_impulse() {
        let body = voxel::unit::command_base();
        let mut motion = Motion::new([100, 16, 100], RangeUnitKind::Base, &body);
        assert_eq!(motion.speed, 0);
        motion.receive_contact(V3::new(Fx::from_int(50), Fx::ZERO, Fx::from_int(40)));
        motion.impulse_through(&body, [90, 16, 100], [95, 16, 100], 1_000_000);
        assert_eq!(motion.shove, V3::ZERO);
        assert_eq!(motion.hull.vy, Fx::ZERO);
        assert_eq!(motion.pos.map(Fx::to_int_trunc), [100, 16, 100]);
    }
    struct Ground {
        depth: i32,
    }
    /// A search holds while its hull stays within `retarget_units` of
    /// where it began, turned in place or shoved by a contact, and starts
    /// over from the actual pose once the hull is carried farther (ADR-399,
    /// ADR-462). Either way the order is kept and reached, and a restored
    /// copy replays byte for byte.
    #[test]
    fn a_displaced_search_holds_within_reach_and_restarts_past_it() {
        let world = ground(0);
        let body = voxel::unit::tank();
        let goal = [430, 100];
        let rubble = nav::vehicle::Rubble::new();
        for displacement in 0..3 {
            let mut motion = Motion::new([60, 16, 100], RangeUnitKind::Tank, &body);
            motion.navigation.global_nodes = 0; // Exercise the resumable fine planner.
            motion.navigation.search_nodes_per_tick = 8;
            assert!(motion.move_to(&world, goal, &body, &[], &rubble));
            assert!(motion.searching(), "fixture needs an unfinished search");
            let reach = motion.navigation.retarget_units;
            match displacement {
                0 => motion.pos[2] = Fx::from_int(100 + reach + 1),
                1 => motion.drive.head = angle::FULL / 4,
                _ => {
                    // A real contact impulse displaces the hull during the
                    // drive phase, after this tick's search slice ran.
                    let old_pos = motion.pos;
                    motion.receive_contact(V3::new(Fx::ZERO, Fx::ZERO, Fx::from_int(20)));
                    step(&mut motion, &world, &body, &[], 0);
                    assert_ne!(motion.pos, old_pos);
                    assert!(motion.searching());
                }
            }
            let mut saved = Blob::new();
            motion.save(&mut saved);
            let mut restored = motion.clone();
            assert!(restored.load(&mut Scan::new(&saved.v)));
            for m in [&mut motion, &mut restored] {
                m.allow_start(false);
                step(m, &world, &body, &[], 1);
                if displacement == 0 {
                    assert!(!m.searching(), "search still uses the previous pose");
                } else {
                    assert!(m.searching(), "a search within reach started over");
                }
                assert!(m.path.is_empty());
                assert_eq!(m.destination, Some(goal));
            }
            for tick in 2..1200 {
                for m in [&mut motion, &mut restored] {
                    m.allow_start(true);
                    step(m, &world, &body, &[], tick);
                }
                let mut a = Blob::new();
                let mut b = Blob::new();
                motion.save(&mut a);
                restored.save(&mut b);
                assert_eq!(a.v, b.v, "replay at tick {tick}");
                if motion.destination.is_none() {
                    break;
                }
            }
            assert!(motion.destination.is_none(), "restart did not reach goal");
            for (axis, coordinate) in [0, 2].into_iter().zip(goal) {
                assert!(
                    motion.pos[axis].sub(Fx::from_int(coordinate)).abs()
                        <= Fx::from_int(motion.arrival)
                );
            }
        }
    }
    #[test]
    fn partial_routes_keep_the_order_and_patrol_waypoint_until_arrival() {
        struct Trees;
        impl voxel::Generator for Trees {
            fn material(&self, x: u32, y: u32, _z: u32) -> u16 {
                if y < 16 || ((240..248).contains(&x) && (60..140).contains(&_z) && y < 50) {
                    1
                } else if x % 64 < 8 && y < 40 {
                    4
                } else {
                    0
                }
            }
        }
        let world = World::new(640, 64, 256, 100, Box::new(Trees));
        let body = voxel::unit::tank();
        let goal = [430, 100];
        let mut motion = Motion::new([60, 16, 100], RangeUnitKind::Tank, &body);
        motion.route = vec![goal, [60, 100]];
        motion.destination = Some(goal);
        motion.enabled = true;
        motion.take_plan(nav::vehicle::Route {
            path: vec![[190, 100]],
            partial: true,
            stranded: false,
            nodes: 1,
            poses: 1,
            exhausted: false,
            scans: 0,
            samples: 0,
        });
        let mut saw_partial = false;
        let mut reached = false;
        for tick in 0..2400 {
            if motion.partial_path {
                saw_partial = true;
                assert_eq!(motion.destination, Some(goal));
                assert_eq!(motion.waypoint, 0);
                let mut bytes = Blob::new();
                motion.save(&mut bytes);
                let mut restored = Motion::new([60, 16, 100], RangeUnitKind::Tank, &body);

                assert!(restored.load(&mut Scan::new(&bytes.v)));
                let mut check = Blob::new();
                restored.save(&mut check);
                assert_eq!(bytes.v, check.v);
                motion = restored;
            }
            let following = motion.partial_path
                && motion.cursor < motion.path.len()
                && !motion.blocked
                && !motion.searching()
                && motion.escape_left == 0;
            motion.allow_start(true);
            step(&mut motion, &world, &body, &[], tick);
            assert!(
                !following || !motion.started_search(),
                "usable prefix started a speculative replacement at tick {tick}"
            );
            if motion.destination.is_none() && motion.waypoint == 1 {
                assert!((motion.pos[0].to_int_trunc() - goal[0]).abs() <= motion.arrival);
                reached = true;
                break;
            }
        }
        assert!(saw_partial, "fixture must exercise continuation");
        assert!(
            reached,
            "partial route never reached its real goal: {:?}",
            motion.pos
        );
        motion.stop();
        assert!(!motion.partial_path);
    }
    #[test]
    fn old_motion_without_continuation_flag_still_loads() {
        let body = voxel::unit::tank();
        let motion = Motion::new([60, 16, 100], RangeUnitKind::Tank, &body);
        let mut bytes = Blob::new();
        motion.save(&mut bytes);
        let extra = bytes.v.split_off(bytes.v.len() - 17);
        assert_eq!(extra[0], 0);
        let mut restored = Motion::new([60, 16, 100], RangeUnitKind::Tank, &body);
        assert!(restored.load_version(
            &mut Scan::new(&bytes.v), false, true, true, LEGACY_SNAPSHOT_HEIGHT,
        ));
        assert!(!restored.partial_path);
        let mut check = Blob::new();
        restored.save(&mut check);
        bytes.v.extend(extra);
        assert_eq!(bytes.v, check.v);
    }
    impl voxel::Generator for Ground {
        fn material(&self, x: u32, y: u32, _z: u32) -> u16 {
            let height = 16 - (self.depth - (x as i32 - 320).abs() / 3).max(0);
            if y < height as u32 {
                1
            } else {
                0
            }
        }
    }
    #[test]
    fn search_shares_are_bounded_fair_and_borrow_idle_capacity() {
        assert_eq!(resume_share(768, 192, 1, 0, 0), 192);
        assert_eq!(resume_share(768, 192, 16, 0, 0), 48);
        for count in 1..=17 {
            for total in [1, 7, 96, 768] {
                let mut granted = vec![0; count];
                for tick in 0..count as u32 {
                    let shares: Vec<_> = (0..count)
                        .map(|rank| resume_share(total, 192, count, rank, tick))
                        .collect();
                    assert!(shares.iter().sum::<usize>() <= total);
                    assert!(shares.iter().all(|&work| work <= 192));
                    for (sum, work) in granted.iter_mut().zip(shares) {
                        *sum += work;
                    }
                }
                assert!(granted.iter().all(|&work| work > 0), "starved: {granted:?}");
                assert!(granted.windows(2).all(|pair| pair[0] == pair[1]));
            }
        }
    }

    fn ground(depth: i32) -> World {
        World::new(640, 64, 640, 100, Box::new(Ground { depth }))
    }

    #[test]
    fn crossing_yield_has_stable_priority_and_ignores_nonconflicting_traffic() {
        let body = voxel::unit::tank();
        let mut a = Motion::new([240, 16, 300], RangeUnitKind::Tank, &body);
        let mut b = Motion::new([300, 16, 240], RangeUnitKind::Tank, &body);
        b.drive.head = angle::QUARTER;
        for (m, goal) in [(&mut a, [500, 300]), (&mut b, [300, 500])] {
            m.enabled = true;
            m.destination = Some(goal);
            m.path = vec![goal];
            m.drive.vel = Fx::from_int(40);
        }
        let response = crate::mobility::Mobility::intact(true);
        let hints = |a: &Motion, b: &Motion| {
            let traffic = [Traffic::of(a, &body, true), Traffic::of(b, &body, true)];
            (
                a.traffic_hint(&body, 0, &traffic, response).unwrap().speed,
                b.traffic_hint(&body, 1, &traffic, response).unwrap().speed,
            )
        };
        let (priority, yielding) = hints(&a, &b);
        assert_eq!(priority, Fx::from_int(a.speed));
        assert!(
            yielding < Fx::from_int(b.speed),
            "approaching intersection did not yield"
        );
        a.drive.vel = Fx::from_int(8);
        assert_eq!(
            hints(&a, &b).1,
            Fx::from_int(b.speed),
            "widely separated arrival times slowed traffic"
        );
        a.drive.vel = Fx::ZERO;
        assert_eq!(
            hints(&a, &b).1,
            Fx::from_int(b.speed),
            "stationary obstruction caused a predictive deadlock"
        );
        a.drive.vel = Fx(1);
        assert_eq!(
            hints(&a, &b).1,
            Fx::from_int(b.speed),
            "near-zero velocity caused overflow or false yield"
        );
    }

    #[test]
    fn predictive_crossing_replays_identically_after_restore() {
        let w = ground(0);
        w.prepare_navigation([4, 5]);
        let body = voxel::unit::tank();
        let mut a = Motion::new([220, 16, 300], RangeUnitKind::Tank, &body);
        let mut b = Motion::new([300, 16, 220], RangeUnitKind::Tank, &body);
        b.drive.head = angle::QUARTER;
        for (m, goal) in [(&mut a, [500, 300]), (&mut b, [300, 500])] {
            m.enabled = true;
            m.destination = Some(goal);
            m.path = vec![goal];
        }
        let advance = |a: &mut Motion, b: &mut Motion, tick| {
            let traffic = [Traffic::of(a, &body, true), Traffic::of(b, &body, true)];
            a.set_traffic_hint(a.traffic_hint(
                &body,
                0,
                &traffic,
                crate::mobility::Mobility::intact(true),
            ));
            b.set_traffic_hint(b.traffic_hint(
                &body,
                1,
                &traffic,
                crate::mobility::Mobility::intact(true),
            ));
            a.allow_start(false);
            step(a, &w, &body, &[Obstacle::of(b, &body)], tick);
            b.allow_start(false);
            step(b, &w, &body, &[Obstacle::of(a, &body)], tick);
        };
        for tick in 0..25 {
            advance(&mut a, &mut b, tick);
        }
        let restore = |m: &Motion| {
            let mut blob = Blob::new();
            m.save(&mut blob);
            let mut copy = Motion::new([1, 16, 1], RangeUnitKind::Tank, &body);
            assert!(copy.load(&mut Scan::new(&blob.v)));
            copy
        };
        let mut a_copy = restore(&a);
        let mut b_copy = restore(&b);
        for tick in 25..160 {
            advance(&mut a, &mut b, tick);
            advance(&mut a_copy, &mut b_copy, tick);
            for (original, copy) in [(&a, &a_copy), (&b, &b_copy)] {
                let (mut left, mut right) = (Blob::new(), Blob::new());
                original.save(&mut left);
                copy.save(&mut right);
                assert_eq!(
                    left.v, right.v,
                    "crossing diverged after restoring at tick {tick}"
                );
            }
        }
    }

    #[test]
    fn crossing_traffic_yields_before_collision_and_both_continue() {
        fn run(with_hint: bool) -> (u32, [Fx; 2]) {
            let w = ground(0);
            w.prepare_navigation([4, 5]);
            let body = voxel::unit::tank();
            let mut a = Motion::new([220, 16, 300], RangeUnitKind::Tank, &body);
            let mut b = Motion::new([300, 16, 220], RangeUnitKind::Tank, &body);
            b.drive.head = angle::QUARTER;
            for (m, goal) in [(&mut a, [500, 300]), (&mut b, [300, 500])] {
                m.enabled = true;
                m.destination = Some(goal);
                m.path = vec![goal];
            }
            let mut blocked = 0;
            for tick in 0..180 {
                let traffic = [Traffic::of(&a, &body, true), Traffic::of(&b, &body, true)];
                if with_hint {
                    a.set_traffic_hint(a.traffic_hint(
                        &body,
                        0,
                        &traffic,
                        crate::mobility::Mobility::intact(true),
                    ));
                    b.set_traffic_hint(b.traffic_hint(
                        &body,
                        1,
                        &traffic,
                        crate::mobility::Mobility::intact(true),
                    ));
                }
                a.allow_start(false);
                step(&mut a, &w, &body, &[Obstacle::of(&b, &body)], tick);
                b.allow_start(false);
                step(&mut b, &w, &body, &[Obstacle::of(&a, &body)], tick);
                blocked += u32::from(a.blocked) + u32::from(b.blocked);
                assert!(
                    Obstacle::of(&a, &body).penetration(&Obstacle::of(&b, &body))
                        <= HULL_CONTACT_SLOP
                );
                assert!(a.drive.vel.abs() <= Fx::from_int(a.speed));
                assert!(b.drive.vel.abs() <= Fx::from_int(b.speed));
            }
            (blocked, [a.pos[0], b.pos[2]])
        }
        let old = run(false);
        let improved = run(true);
        eprintln!("crossing: without={old:?}, with={improved:?}");
        assert!(improved.0 < old.0, "crossing did not improve");
        assert!(
            improved.1.iter().all(|p| *p > Fx::from_int(350)),
            "crossing did not clear: {improved:?}"
        );
    }

    #[test]
    fn traffic_following_remains_smooth_on_intermediate_route_legs() {
        fn run(with_hint: bool) -> (u32, Fx) {
            let w = ground(0);
            w.prepare_navigation([4, 5]);
            let body = voxel::unit::tank();
            let mut follower = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
            let mut leader = Motion::new([262, 16, 300], RangeUnitKind::Tank, &body);
            for m in [&mut follower, &mut leader] {
                m.enabled = true;
                m.destination = Some([590, 300]);
                m.path = vec![[560, 300], [590, 300]];
                m.partial_path = true;
            }
            leader.speed = 16;
            let mut blocked = 0;
            for tick in 0..160 {
                let traffic = [
                    Traffic::of(&follower, &body, true),
                    Traffic::of(&leader, &body, true),
                ];
                let hint = with_hint
                    .then(|| {
                        follower.traffic_hint(
                            &body,
                            0,
                            &traffic,
                            crate::mobility::Mobility::intact(true),
                        )
                    })
                    .flatten();
                follower.set_traffic_hint(hint);
                leader.allow_start(false);
                step(
                    &mut leader,
                    &w,
                    &body,
                    &[Obstacle::of(&follower, &body)],
                    tick,
                );
                follower.allow_start(false);
                step(
                    &mut follower,
                    &w,
                    &body,
                    &[Obstacle::of(&leader, &body)],
                    tick,
                );
                blocked += u32::from(follower.blocked);
                assert!(
                    Obstacle::of(&follower, &body).penetration(&Obstacle::of(&leader, &body))
                        <= HULL_CONTACT_SLOP
                );
                assert!(follower.drive.vel.abs() <= Fx::from_int(follower.speed));
            }
            (blocked, follower.pos[0])
        }
        let old = run(false);
        let improved = run(true);
        eprintln!("intermediate convoy: without={old:?}, with={improved:?}");
        assert!(
            improved.0 < old.0,
            "without traffic={old:?}, with traffic={improved:?}"
        );
        assert!(
            improved.1 > Fx::from_int(250),
            "follower made no progress: {improved:?}"
        );
    }

    #[test]
    fn traffic_following_avoids_waiting_on_static_or_turning_blockers() {
        let body = voxel::unit::tank();
        let mut follower = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        follower.enabled = true;
        follower.destination = Some([500, 300]);
        follower.path = vec![[500, 300]];
        let mut leader = Motion::new([262, 16, 300], RangeUnitKind::Tank, &body);
        leader.enabled = true;
        leader.destination = Some([570, 300]);
        leader.drive.vel = Fx::from_int(20);
        leader.path = vec![[570, 300]];
        let response = crate::mobility::Mobility::intact(true);
        let hint = |f: &Motion, l: &Motion| {
            f.traffic_hint(
                &body,
                0,
                &[Traffic::of(f, &body, true), Traffic::of(l, &body, true)],
                response,
            )
            .map(|h| h.speed)
        };
        assert!(hint(&follower, &leader).unwrap() < Fx::from_int(follower.speed));
        leader.drive.vel = Fx::ZERO;
        assert!(hint(&follower, &leader).unwrap() < Fx::from_int(follower.speed));
        leader.destination = None;
        assert_eq!(hint(&follower, &leader), Some(Fx::from_int(follower.speed)));
        leader.destination = Some([570, 300]);
        leader.blocked = true;
        leader.blocked_ticks = 1;
        assert!(hint(&follower, &leader).unwrap() < Fx::from_int(follower.speed),
            "a brief traffic stop must retain following advice");
        leader.blocked_ticks = leader.navigation.recovery_ticks;
        assert_eq!(hint(&follower, &leader), Some(Fx::from_int(follower.speed)));
        leader.blocked = false;
        leader.blocked_ticks = 0;
        let inactive = [
            Traffic::of(&follower, &body, true),
            Traffic::of(&leader, &body, false),
        ];
        assert_eq!(
            follower
                .traffic_hint(&body, 0, &inactive, response)
                .unwrap()
                .speed,
            Fx::from_int(follower.speed)
        );
        follower.partial_path = true;
        assert!(hint(&follower, &leader).unwrap() < Fx::from_int(follower.speed));
        follower.partial_path = false;
        follower.path = vec![[300, 300], [500, 300]];
        assert!(hint(&follower, &leader).unwrap() < Fx::from_int(follower.speed));
        follower.path = vec![[300, 320], [500, 300]];
        assert!(
            hint(&follower, &leader).unwrap() < Fx::from_int(follower.speed),
            "gentle turn lost traffic advice"
        );
        let mut side_leader = leader.clone();
        side_leader.pos[2] = side_leader.pos[2].add(Fx::from_int(100));
        assert_eq!(
            hint(&follower, &side_leader),
            Some(Fx::from_int(follower.speed)),
            "other lane slowed the follower"
        );
        follower.path = vec![[300, 350], [500, 300]];
        assert!(hint(&follower, &leader).is_none());
        follower.path = vec![[300, 300]];
        leader.drive.head = angle::HALF;
        leader.drive.vel = Fx::ONE;
        assert!(
            hint(&follower, &leader).unwrap() >= Fx::ZERO,
            "retargeted leader requested reverse"
        );
    }

    #[test]
    fn distant_route_ignores_units_until_a_live_contact() {
        let w = ground(0);
        w.prepare_navigation([4, 5]);
        let body = voxel::unit::tank();
        let goal = [500, 300];
        let blocker = Motion::new([280, 16, 300], RangeUnitKind::Tank, &body);
        let mut empty = Motion::new([90, 16, 300], RangeUnitKind::Tank, &body);
        let mut occupied = empty.clone();
        let rubble = nav::vehicle::Rubble::new();
        assert!(empty.move_to(&w, goal, &body, &[], &rubble));
        assert!(occupied.move_to(&w, goal, &body, &[Obstacle::of(&blocker, &body)], &rubble));
        assert!(!occupied.searching());
        assert_eq!(occupied.path, empty.path);
        assert_eq!(occupied.path.last(), Some(&goal));
    }

    #[test]
    fn walker_column_cuts_match_voxel_oracle_across_edits_and_limits() {
        // Independent per-voxel reference: no column buffer or ceiling proof.
        fn reference(m: &Motion, w: &World, b: &UnitBody) -> Vec<[u32; 3]> {
            let root = m.frame(b);
            let mut frames = crate::damage::segment_frames(&root, b, m.drive.head, m.drive.head);
            let mut cells = std::collections::BTreeSet::new();
            for (i, rig) in m.rigs.iter().enumerate() {
                if m.legs_lost[i] {
                    continue;
                }
                let (Some(part), Some(contact)) = (rig.foot, &m.feet[i].contact) else {
                    continue;
                };
                crate::gait::leg_frames(rig, &root, contact, &mut frames);
                let foot = &b.segments[part].body;
                let f = &frames[part];
                let dims = [foot.vol.nx, foot.vol.ny, foot.vol.nz].map(i32::from);
                let mut low = [i32::MAX; 3];
                let mut high = [i32::MIN; 3];
                for corner in 0..8 {
                    let p =
                        f.world([0, 1, 2].map(|a| {
                            Fx::from_int(if corner & (1 << a) == 0 { 0 } else { dims[a] })
                        }));
                    for (a, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                        low[a] = low[a].min((v.raw() >> 32) as i32);
                        high[a] = high[a].max((v.raw() >> 32) as i32);
                    }
                }
                for z in low[2].max(0)..=high[2].min(w.nz as i32 - 1) {
                    for x in low[0].max(0)..=high[0].min(w.nx as i32 - 1) {
                        for y in low[1].max(0)..=high[1].min(w.ny as i32 - 1) {
                            if !m
                                .yielding
                                .contains(&w.material(x as u32, y as u32, z as u32))
                            {
                                continue;
                            }
                            let q = f.local(V3::new(
                                Fx::from_ratio(2 * x + 1, 2),
                                Fx::from_ratio(2 * y + 1, 2),
                                Fx::from_ratio(2 * z + 1, 2),
                            ));
                            if (0..3).all(|a| q[a] >= Fx::ZERO && q[a] < Fx::from_int(dims[a])) {
                                let q = q.map(|v| v.to_int_trunc() as usize);
                                if foot.vol.get(q[0], q[1], q[2]) {
                                    cells.insert([x as u32, y as u32, z as u32]);
                                }
                            }
                        }
                    }
                }
            }
            let mut cells: Vec<_> = cells.into_iter().collect();
            cells.sort_unstable_by_key(|p| (p[2], p[0], p[1]));
            let mut claimed = 0;
            cells
                .into_iter()
                .take_while(|p| {
                    if w.on_frame(p[0], p[1], p[2]) {
                        return true;
                    }
                    claimed += 1;
                    claimed <= m.cut_limit
                })
                .collect()
        }
        struct Forest;
        impl voxel::Generator for Forest {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 31 {
                    1
                } else if y < 47 && (x + y + z) % 5 != 0 {
                    4 + (y % 2) as u16
                } else {
                    0
                }
            }
        }
        for kind in [RangeUnitKind::Strider, RangeUnitKind::Spider] {
            for head in [0, 733, angle::FULL / 8] {
                let mut w = World::new(256, 64, 256, 100, Box::new(Forest));
                let mut b = match kind {
                    RangeUnitKind::Strider => voxel::unit::strider(),
                    _ => voxel::unit::spider(),
                };
                let mut m = Motion::new([128, 31, 128], kind, &b);
                m.drive.head = head;
                m.enabled = false;
                m.passive(
                    &w,
                    &nav::vehicle::Rubble::new(),
                    &b,
                    98,
                    crate::mobility::Mobility::intact(true),
                    &[],
                );
                let all = reference(&m, &w, &b);
                assert!(!all.is_empty());
                assert!(
                    all.iter().any(|p| p[1] >= 32),
                    "fixture did not cross Y chunk boundary"
                );
                assert_eq!(m.cut, all);
                for (i, p) in all.iter().enumerate() {
                    if i % 3 == 0 {
                        w.queue_dig(p[0], p[1], p[2]);
                    } else if i % 3 == 1 {
                        w.queue_edit(voxel::Edit::put(p[0], p[1], p[2], 2));
                    }
                }
                w.flush();
                m.legs_lost[0] = true;
                if let Some(part) = m.rigs[1].foot {
                    let foot = &mut b.segments[part].body;
                    foot.remove(0, 0, 0);
                }
                for limit in [0, 1, 7, usize::MAX] {
                    m.cut_limit = limit;
                    m.cut_feet(&w, &b);
                    assert_eq!(
                        m.cut,
                        reference(&m, &w, &b),
                        "{kind:?} head={head} limit={limit}"
                    );
                }
            }
        }
    }
    #[test]
    fn walkers_cut_only_occupied_feet_and_keep_trees_between_legs() {
        struct Forest;
        impl voxel::Generator for Forest {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
                if y < 16 {
                    1
                } else if y < 42 {
                    4
                } else {
                    0
                }
            }
        }
        let w = World::new(320, 96, 320, 100, Box::new(Forest));
        for kind in [RangeUnitKind::Strider, RangeUnitKind::Spider] {
            for head in [0, 730] {
                let intact_body = match kind {
                    RangeUnitKind::Strider => voxel::unit::strider(),
                    _ => voxel::unit::spider(),
                };
                let mut body = intact_body.clone();
                let mut m = Motion::new([160, 16, 160], kind, &body);
                m.drive.head = head;
                m.enabled = false;
                m.passive(
                    &w,
                    &nav::vehicle::Rubble::new(),
                    &body,
                    98,
                    crate::mobility::Mobility::intact(true),
                    &[],
                );
                assert!(!m.cut.is_empty(), "feet did not touch any trees");
                // Strider feet return under the hull; Spider feet stand much
                // farther out. Check the central gap in hull coordinates,
                // not an axis-aligned world square after turning the hull.
                let empty = Fx::from_int(if kind == RangeUnitKind::Spider { 24 } else { 4 });
                let (c, s) = (angle::cos(head), angle::sin(head));
                assert!(
                    m.cut.iter().all(|p| {
                        let dx = Fx::from_int(p[0] as i32 - 160).add(Fx::from_ratio(1, 2));
                        let dz = Fx::from_int(p[2] as i32 - 160).add(Fx::from_ratio(1, 2));
                        dx.mul(c).add(dz.mul(s)).abs() > empty
                            || dz.mul(c).sub(dx.mul(s)).abs() > empty
                    }),
                    "{kind:?} head={head}: empty space below the hull cut trees"
                );
                assert!(m.cut.iter().all(|p| p[1] < 24), "feet stood on tree crowns");
                let all = m.cut.clone();
                m.cut_limit = 7;
                m.cut_feet(&w, &body);
                assert_eq!(
                    m.cut,
                    all[..7],
                    "{kind:?} head={head}: contact prefix order"
                );
                m.cut_limit = 0;
                m.cut_feet(&w, &body);
                assert!(m.cut.is_empty());
                m.cut_limit = usize::MAX;
                m.legs_lost[0] = true;
                m.cut_feet(&w, &body);
                assert!(
                    !m.cut.is_empty(),
                    "{kind:?}: remaining feet stopped cutting"
                );
                assert!(m.cut.len() < all.len(), "{kind:?}: lost foot still cuts");
                m.legs_lost[0] = false;
                let foot_parts: Vec<_> = m.rigs.iter().filter_map(|r| r.foot).collect();
                for i in foot_parts {
                    let foot = &mut body.segments[i].body;
                    for z in 0..foot.vol.nz as usize {
                        for y in 0..foot.vol.ny as usize {
                            for x in 0..foot.vol.nx as usize {
                                foot.remove(x, y, z);
                            }
                        }
                    }
                }
                m.cut_feet(&w, &body);
                assert!(m.cut.is_empty(), "destroyed feet still fell trees");
                m.legs_lost.fill(true);
                m.cut_feet(&w, &intact_body);
                assert!(m.cut.is_empty(), "missing legs still fell trees");
            }
        }
    }

    #[test]
    fn walker_plans_and_cuts_a_tree_belt() {
        struct TreeBelt;
        impl voxel::Generator for TreeBelt {
            fn material(&self, x: u32, y: u32, _z: u32) -> u16 {
                if y < 16 {
                    1
                } else if (120..128).contains(&x) && y < 42 {
                    4
                } else {
                    0
                }
            }
        }
        for kind in [RangeUnitKind::Strider, RangeUnitKind::Spider] {
            let mut w = World::new(256, 64, 256, 100, Box::new(TreeBelt));
            let body = match kind {
                RangeUnitKind::Strider => voxel::unit::strider(),
                _ => voxel::unit::spider(),
            };
            let mut m = Motion::new([60, 16, 128], kind, &body);
            let goal = [190, 128];
            assert!(m.move_to(&w, goal, &body, &[], &nav::vehicle::Rubble::new()));
            let mut cut_trunk = false;
            for tick in 0..600 {
                step(&mut m, &w, &body, &[], tick);
                for [x, y, z] in m.cut.iter().copied() {
                    cut_trunk |= w.material(x, y, z) == 4;
                    w.queue_dig(x, y, z);
                }
                w.flush();
                if m.destination.is_none() {
                    break;
                }
            }
            assert!(
                cut_trunk,
                "{kind:?} crossed the forest without felling a trunk"
            );
            assert!(m.destination.is_none(), "{kind:?} stopped at {:?}", m.pos);
        }
    }
    /// **A shoved hull fells what it slides into** (ADR-452), as a driven
    /// one does; slid into standing trunks, it stood in them until it
    /// next drove.
    #[test]
    fn a_shoved_tank_fells_the_trees_it_slides_into() {
        struct Grove;
        impl voxel::Generator for Grove {
            fn material(&self, x: u32, y: u32, _z: u32) -> u16 {
                if y < 16 {
                    1
                } else if (100..106).contains(&x) && y < 42 {
                    4
                } else {
                    0
                }
            }
        }
        let w = World::new(256, 64, 256, 100, Box::new(Grove));
        let body = voxel::unit::tank();
        let mut m = Motion::new([60, 16, 128], RangeUnitKind::Tank, &body);
        let mut felled = false;
        for _ in 0..60 {
            m.shove = V3::new(Fx::from_int(120), Fx::ZERO, Fx::ZERO);
            m.cut.clear();
            m.slide(
                &w,
                &nav::vehicle::Rubble::new(),
                &body,
                &[],
                crate::mobility::Mobility::intact(true),
            );
            felled |= m.cut.iter().any(|&[x, y, z]| w.material(x, y, z) == 4);
            if felled {
                break;
            }
        }
        assert!(
            felled,
            "slid into the grove without felling it: {:?}",
            m.pos
        );
    }
    #[test]
    fn walker_climbs_a_ridge_that_refuses_a_tank() {
        struct Ridge;
        impl voxel::Generator for Ridge {
            fn material(&self, x: u32, y: u32, _z: u32) -> u16 {
                let rise = (x as i32 - 220).clamp(0, 80) * 3 / 4;
                u16::from(y < (16 + rise) as u32)
            }
        }
        let w = World::new(640, 128, 640, 100, Box::new(Ridge));
        let walker_body = voxel::unit::strider();
        let tank_body = voxel::unit::tank();
        let walker = Motion::new([160, 16, 320], RangeUnitKind::Strider, &walker_body);
        let tank = Motion::new([160, 16, 320], RangeUnitKind::Tank, &tank_body);
        let mut probe = nav::vehicle::Probe::new(&w);
        let at = [Fx::from_int(260), Fx::from_int(320)];
        assert!(probe.pose(at, 0, tank.shape(&tank_body)).refused());
        assert!(!probe.pose(at, 0, walker.shape(&walker_body)).refused());
        let mut m = walker;
        assert!(m.move_to(
            &w,
            [365, 320],
            &walker_body,
            &[],
            &nav::vehicle::Rubble::new()
        ));
        for tick in 0..1000 {
            step(&mut m, &w, &walker_body, &[], tick);
            if m.destination.is_none() {
                break;
            }
        }
        assert!(
            m.destination.is_none(),
            "walker stuck on ridge at {:?}",
            m.pos
        );
        assert!(m.pos[1] > Fx::from_int(60));
    }
    fn step(m: &mut Motion, w: &World, b: &UnitBody, others: &[Obstacle], tick: u32) {
        m.step(
            w,
            b,
            true,
            true,
            crate::mobility::Mobility::intact(true),
            others,
            tick,
            98,
            &nav::vehicle::Rubble::new(),
            &nav::vehicle::Changed::default(),
        );
    }
    fn local_hunter(w: &World, b: &UnitBody, others: &[Obstacle]) -> Motion {
        let mut m = Motion::new([200, 16, 300], RangeUnitKind::Tank, b);
        m.navigation.global_nodes = 0;
        m.navigation.search_nodes_per_tick = 1;
        m.blocked_ticks = 1;
        assert!(m.move_to(w, [430, 300], b, others, &nav::vehicle::Rubble::new()));
        m.blocked_ticks = 1;
        assert!(m.searching());
        m
    }
    fn motion_bytes(m: &Motion) -> Vec<u8> {
        let mut blob = Blob::new();
        m.save(&mut blob);
        blob.v
    }
    #[test]
    fn walker_finishes_the_last_clear_metres_but_respects_an_occupied_goal() {
        let world = World::new(512, 64, 512, 160, Box::new(Ground { depth: 0 }));
        let body = voxel::unit::strider();
        let goal = [272, 256];
        for occupied in [false, true] {
            let mut m = Motion::new([256, 16, 256], RangeUnitKind::Strider, &body);
            m.enabled = true;
            m.destination = Some(goal);
            m.path = vec![[256, 256]];
            let mut obstacle = Obstacle::of(&m, &body);
            obstacle.pos[0] = Fx::from_int(goal[0] - 2)
                .add(obstacle.half[0])
                .add(obstacle.half[0]);
            obstacle.has_goal = false;
            obstacle.moving = false;
            let others = if occupied { vec![obstacle] } else { vec![] };
            m.allow_start(false);
            step(&mut m, &world, &body, &others, 1);
            assert!(!m.started_search());
            if occupied {
                assert_eq!(m.destination, None);
                assert_eq!(m.pos[0], Fx::from_int(256));
                continue;
            }
            assert_eq!(m.destination, Some(goal));
            assert_eq!(m.path.get(m.cursor), Some(&goal));
            let mut saved = Blob::new();
            m.save(&mut saved);
            let mut resumed = Motion::new([256, 16, 256], RangeUnitKind::Strider, &body);
            assert!(resumed.load(&mut Scan::new(&saved.v)));
            for tick in 2..=60 {
                for unit in [&mut m, &mut resumed] {
                    unit.allow_start(false);
                    step(unit, &world, &body, &[], tick);
                    assert!(!unit.started_search());
                }
                assert_eq!(motion_bytes(&m), motion_bytes(&resumed));
            }
            assert!(m.destination.is_none());
            assert!(m.pos[0].sub(Fx::from_int(goal[0])).abs() <= Fx::from_int(m.arrival));
        }
    }

    #[test]
    fn fresh_spider_search_matches_serial_across_workers_and_live_blockers() {
        let body = voxel::unit::spider();
        let serial_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        for workers in [2, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            for depth in [0, 9] {
                let w = ground(depth);
                let rubble = nav::vehicle::Rubble::from_sorted(vec![([215, 300], 24)]);
                for goal in [[500, 300], [200, 530], [80, 80]] {
                    for blocked in [false, true] {
                        let mut serial = Motion::new([180, 16, 300], RangeUnitKind::Spider, &body);
                        serial.navigation.global_nodes = 0;
                        serial.navigation.search_nodes_per_tick = 32;
                        serial.blocked_ticks = u32::from(blocked);
                        let mut prepared = serial.clone();
                        let others = [Obstacle { height: Fx::ZERO,
                            moving: false,
                            pos: [Fx::from_int(240), Fx::from_int(16), Fx::from_int(300)],
                            head: angle::FULL / 7,
                            half: [Fx::from_int(30); 2],
                            ..Obstacle::default()
                        }];
                        let a = serial_pool
                            .install(|| serial.move_to(&w, goal, &body, &others, &rubble));
                        let b =
                            pool.install(|| prepared.move_to(&w, goal, &body, &others, &rubble));
                        assert_eq!(a, b);
                        assert_eq!(
                            motion_bytes(&serial),
                            motion_bytes(&prepared),
                            "workers={workers} depth={depth} goal={goal:?} blocked={blocked}"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn fresh_search_reuses_only_matching_prepared_sources_across_workers() {
        let w = ground(9);
        let other_world = ground(0);
        let rubble = nav::vehicle::Rubble::new();
        let other_rubble = nav::vehicle::Rubble::from([([330, 300], 80)]);
        let changed = nav::vehicle::Changed::default();
        let body = voxel::unit::spider();
        let mut reused = false;
        for workers in [1, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            for source in 0..4 {
                for goal in [[323, 300], [450, 300], [320, 480], [90, 80]] {
                    let mut seeded = Motion::new([320, 16, 300], RangeUnitKind::Spider, &body);
                    seeded.enabled = true;
                    seeded.navigation.global_nodes = 0;
                    seeded.navigation.search_nodes_per_tick = 32;
                    let prepared = seeded
                        .prepare_ground(
                            if source == 1 { &other_world } else { &w },
                            &body,
                            if source == 2 { &other_rubble } else { &rubble },
                            &changed,
                        )
                        .unwrap();
                    if source == 3 {
                        seeded.yielding.clear();
                    }
                    let mut cold = seeded.clone();
                    let a = pool.install(|| cold.move_to(&w, goal, &body, &[], &rubble));
                    let b = pool.install(|| {
                        seeded.move_to_observed(
                            &w,
                            goal,
                            &body,
                            &[],
                            &rubble,
                            Some(&prepared),
                            |_| {},
                        )
                    });
                    assert_eq!(a, b);
                    assert_eq!(
                        motion_bytes(&cold),
                        motion_bytes(&seeded),
                        "workers={workers} source={source} goal={goal:?}"
                    );
                    if source == 0 {
                        reused |= seeded.last_probe[0] < cold.last_probe[0];
                    } else {
                        assert_eq!(
                            cold.last_probe, seeded.last_probe,
                            "wrong source seeded search"
                        );
                    }
                }
            }
        }
        assert!(reused, "matching source did not reduce terrain reads");
    }
    #[test]
    fn prepared_ground_and_deferred_feet_match_serial_motion_across_workers() {
        use rayon::prelude::*;
        let w = World::new(2048,512,2048,65536,Box::new(Ground {depth:0}));
        let bodies = [
            voxel::unit::tank(),
            voxel::unit::strider(),
            voxel::unit::spider(),
            voxel::unit::artillery(),
            voxel::unit::commander(),
            voxel::unit::walker04(),
        ];
        let kinds = [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Artillery,
            RangeUnitKind::Commander,
            RangeUnitKind::Walker04,
        ];
        let changed = nav::vehicle::Changed::default();
        for workers in [1, 2, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            let mut rubble = nav::vehicle::Rubble::new();
            let mut serial: Vec<_> = bodies
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let mut m = Motion::new([160, 16, 180 + i as i32 * 100], kinds[i], b);
                    m.enabled = true;
                    m.path = vec![[500, 180 + i as i32 * 100]];
                    m.destination = m.path.last().copied();
                    m.next_plan = u32::MAX;
                    m
                })
                .collect();
            let mut prepared = serial.clone();
            let mut contacts = 0;
            for tick in 0..60 {
                let mut changed = changed.clone();
                for group in [&mut serial, &mut prepared] {
                    if tick == 15 {
                        group[1].legs_buckled[1] = true;
                        group[2].legs_buckled[1] = true;
                    }
                    if tick == 25 {
                        group[1].legs_lost[0] = true;
                        group[2].legs_lost[0] = true;
                    }
                    if tick == 45 {
                        for m in group.iter_mut() {
                            m.enabled = false;
                            m.shove = V3::new(Fx::from_int(12), Fx::ZERO, Fx::ZERO);
                        }
                    }
                }
                if tick >= 30 {
                    rubble = nav::vehicle::Rubble::from_sorted(vec![([170, 280], 18)]);
                    changed.column(170, 280);
                }
                let mut answers: Vec<_> = pool.install(|| {
                    prepared
                        .par_iter_mut()
                        .enumerate()
                        .map(|(i, m)| m.prepare_ground(&w, &bodies[i], &rubble, &changed))
                        .collect()
                });
                // Live blockers are supplied after preparation, just as spatial
                // acceptance sees earlier actors' moves in the enclosing tick.
                let others = [Obstacle { height: Fx::ZERO,
                    moving: false,
                    pos: [
                        Fx::from_int(190 + (tick / 20) as i32),
                        Fx::from_int(16),
                        Fx::from_int(180),
                    ],
                    head: 0,
                    half: [Fx::from_int(12), Fx::from_int(18)],
                    ..Obstacle::default()
                }];
                for i in 0..bodies.len() {
                    serial[i].allow_start(false);
                    prepared[i].allow_start(false);
                    prepared[i].defer_feet();
                    serial[i].step(
                        &w,
                        &bodies[i],
                        true,
                        true,
                        crate::mobility::Mobility::intact(true),
                        &others,
                        tick,
                        98,
                        &rubble,
                        &changed,
                    );
                    let mut accepted = false;
                    prepared[i].step_observed_ground(
                        &w,
                        &bodies[i],
                        true,
                        true,
                        crate::mobility::Mobility::intact(true),
                        &others,
                        !others.is_empty(),
                        tick,
                        98,
                        &rubble,
                        &changed,
                        answers[i].take(),
                        |stage| accepted |= stage == "ground_accepted",
                    );
                    assert!(accepted || !prepared[i].enabled);
                    // Articulation does not change the blocker later hulls see.
                    let before = Obstacle::of(&prepared[i], &bodies[i]);
                    let expected = Obstacle::of(&serial[i], &bodies[i]);
                    assert_eq!(before.pos, expected.pos);
                    assert_eq!(before.head, expected.head);
                    assert_eq!(before.half, expected.half);
                }
                drop(answers);
                pool.install(|| {
                    prepared.par_iter_mut().enumerate().for_each(|(i, m)| {
                        m.finish_feet(&w, &rubble, &bodies[i]);
                    });
                });
                for i in 0..bodies.len() {
                    assert!(!prepared[i].defer_feet && prepared[i].pending_feet.is_none());
                    assert_eq!(
                        motion_bytes(&prepared[i]),
                        motion_bytes(&serial[i]),
                        "workers={workers} tick={tick} unit={i}"
                    );
                    assert_eq!(prepared[i].floors, serial[i].floors);
                    assert_eq!(prepared[i].cut, serial[i].cut);
                    assert_eq!(prepared[i].contact, serial[i].contact);
                    contacts += usize::from(prepared[i].contact.is_some());
                }
            }
            assert!(contacts > 0, "fixture must exercise live contacts");
        }
    }
    #[test]
    fn changed_ground_key_or_source_falls_back_to_exact_probe() {
        let w = ground(0);
        let other_world = ground(5);
        let b = voxel::unit::tank();
        let rubble = nav::vehicle::Rubble::new();
        let other_rubble = nav::vehicle::Rubble::from_sorted(vec![([200, 300], 18)]);
        let changed = nav::vehicle::Changed::default();
        for case in 0..6 {
            let mut m = Motion::new([200, 16, 300], RangeUnitKind::Tank, &b);
            m.enabled = true;
            let answer = m.prepare_ground(&w, &b, &rubble, &changed);
            match case {
                0 => m.pos[0] = m.pos[0].add(Fx::ONE),
                1 => m.drive.head = angle::FULL / 8,
                2 => m.step += 1,
                5 => m.yielding = vec![1, 2],
                _ => {}
            }
            let mut serial = m.clone();
            let world = if case == 3 { &other_world } else { &w };
            let rubble = if case == 4 { &other_rubble } else { &rubble };
            let mut rejected = false;
            m.step_observed_ground(
                world,
                &b,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &[],
                false,
                0,
                98,
                rubble,
                &changed,
                answer,
                |stage| rejected |= stage == "ground_rejected",
            );
            serial.step(
                world,
                &b,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &[],
                0,
                98,
                rubble,
                &changed,
            );
            assert!(rejected, "case={case}");
            assert_eq!(motion_bytes(&m), motion_bytes(&serial), "case={case}");
            assert_eq!(m.cut, serial.cut);
        }
    }
    #[test]
    fn prepared_local_hunt_matches_serial_continuation() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();
        let obstacle = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(240), Fx::from_int(16), Fx::from_int(300)],
            head: 0,
            half: [Fx::from_int(6), Fx::from_int(10)],
            ..Obstacle::default()
        };
        let mut serial = local_hunter(&w, &body, &[obstacle]);
        let mut prepared = serial.clone();
        let mut accepted = 0;
        for tick in 0..200 {
            let events = std::cell::RefCell::new(Vec::new());
            if let Some(result) = prepared.prepare_local_hunt_observed(
                &w,
                &body,
                &[obstacle],
                &rubble,
                &changed,
                |event| events.borrow_mut().push(event),
            ) {
                assert_eq!(
                    *events.borrow(),
                    [
                        "local_clone_begin",
                        "local_clone_end",
                        "local_advance_begin",
                        "route_forget_begin",
                        "route_forget_end",
                        "route_query_begin",
                        "route_query_end",
                        "local_advance_end"
                    ]
                );
                prepared.allow_start(false);
                prepared.cut_limit = 7;
                assert!(prepared.accept_local_hunt(result, &body, &[obstacle], tick));
                assert!(!prepared.may_start);
                assert_eq!(prepared.cut_limit, 7);
                accepted += 1;
            } else {
                assert!(events.borrow().is_empty());
            }
            serial.allow_start(false);
            prepared.allow_start(false);
            step(&mut serial, &w, &body, &[obstacle], tick);
            step(&mut prepared, &w, &body, &[obstacle], tick);
            assert_eq!(
                motion_bytes(&serial),
                motion_bytes(&prepared),
                "tick={tick}"
            );
        }
        assert!(accepted > 0);
    }
    #[test]
    fn changed_local_blockers_preserve_exact_serial_continuation() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();
        let obstacle = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(240), Fx::from_int(16), Fx::from_int(300)],
            head: 0,
            half: [Fx::from_int(6), Fx::from_int(10)],
            ..Obstacle::default()
        };
        let mut moved = obstacle;
        moved.pos[0] = moved.pos[0].add(Fx::ONE);
        let mut rotated = obstacle;
        rotated.head = angle::FULL / 8;
        let mut larger = obstacle;
        larger.half[0] = larger.half[0].add(Fx::ONE);
        let grounded = Obstacle { height: Fx::from_int(40), ..obstacle };
        let airborne = Obstacle { pos: [obstacle.pos[0], Fx::from_int(300), obstacle.pos[2]], ..grounded };
        for (before, after) in [
            (vec![obstacle], vec![moved]),
            (vec![obstacle], vec![rotated]),
            (vec![obstacle], vec![larger]),
            (vec![obstacle], vec![]),
            (vec![], vec![obstacle]),
            (vec![airborne], vec![grounded]),
            (vec![grounded], vec![airborne]),
        ] {
            let mut m = local_hunter(&w, &body, &before);
            let mut serial = m.clone();
            let original = motion_bytes(&m);
            let prepared = m
                .prepare_local_hunt(&w, &body, &before, &rubble, &changed)
                .unwrap();
            if !m.accept_local_hunt(prepared, &body, &after, 0) {
                assert_eq!(motion_bytes(&m), original);
            }
            step(&mut m, &w, &body, &after, 0);
            step(&mut serial, &w, &body, &after, 0);
            assert_eq!(motion_bytes(&m), motion_bytes(&serial));
        }
    }
    #[test]
    fn local_hunt_rejects_both_clearance_changes_without_mutating_search() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();
        let mut source = local_hunter(&w, &body, &[]);
        source.resume_budget = Some(64);
        let free = source
            .prepare_local_hunt(&w, &body, &[], &rubble, &changed)
            .unwrap();
        let query = free.checked.iter().find(|q| q.clear).unwrap();
        let obstacle = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [query.position[0], Fx::from_int(16), query.position[1]],
            head: query.head,
            half: source.shape(&body).half.map(Fx::from_int),
            ..Obstacle::default()
        };
        assert_eq!(
            source
                .local_blockers(free.origin, free.shape, &[obstacle])
                .len(),
            1
        );
        let blocked = source
            .prepare_local_hunt(&w, &body, &[obstacle], &rubble, &changed)
            .unwrap();
        assert!(blocked.checked.iter().any(|q| !q.clear));
        for (prepared, after) in [(free, vec![obstacle]), (blocked, vec![])] {
            let mut m = source.clone();
            let mut serial = source.clone();
            let original = motion_bytes(&m);
            assert!(!m.accept_local_hunt(prepared, &body, &after, 0));
            assert_eq!(motion_bytes(&m), original);
            m.allow_start(false);
            serial.allow_start(false);
            step(&mut m, &w, &body, &after, 0);
            step(&mut serial, &w, &body, &after, 0);
            assert_eq!(motion_bytes(&m), motion_bytes(&serial));
        }
    }
    #[test]
    fn local_hunt_accepts_changed_neighbors_that_do_not_change_queries() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();
        let obstacle = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(160), Fx::from_int(16), Fx::from_int(350)],
            head: 0,
            half: [Fx::from_int(6), Fx::from_int(10)],
            ..Obstacle::default()
        };
        let mut moved = obstacle;
        moved.pos[0] = moved.pos[0].sub(Fx::ONE);
        let mut rotated = obstacle;
        rotated.head = angle::FULL / 8;
        let mut larger = obstacle;
        larger.half[0] = larger.half[0].add(Fx::ONE);
        for (before, after) in [
            (vec![obstacle], vec![moved]),
            (vec![obstacle], vec![rotated]),
            (vec![obstacle], vec![larger]),
            (vec![obstacle], vec![]),
            (vec![], vec![obstacle]),
            (vec![obstacle, moved], vec![moved, obstacle]),
        ] {
            let mut m = local_hunter(&w, &body, &before);
            m.resume_budget = Some(64);
            let mut serial = m.clone();
            let prepared = m
                .prepare_local_hunt(&w, &body, &before, &rubble, &changed)
                .unwrap();
            assert!(!prepared.checked.is_empty());
            assert!(prepared.checked.iter().all(|q| q.clear));
            assert_eq!(
                m.local_blockers(prepared.origin, prepared.shape, &before)
                    .len(),
                before.len()
            );
            assert_eq!(
                m.local_blockers(prepared.origin, prepared.shape, &after)
                    .len(),
                after.len()
            );
            assert!(m.accept_local_hunt(prepared, &body, &after, 0));
            m.allow_start(false);
            serial.allow_start(false);
            step(&mut m, &w, &body, &after, 0);
            step(&mut serial, &w, &body, &after, 0);
            assert_eq!(motion_bytes(&m), motion_bytes(&serial));
            assert_eq!(m.cut, serial.cut);
            assert_eq!(m.contact, serial.contact);
        }
    }
    #[test]
    fn local_hunt_rejects_changed_own_shape() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut m = local_hunter(&w, &body, &[]);
        let prepared = m
            .prepare_local_hunt(
                &w,
                &body,
                &[],
                &nav::vehicle::Rubble::new(),
                &nav::vehicle::Changed::default(),
            )
            .unwrap();
        m.step += 1;
        let original = motion_bytes(&m);
        assert!(!m.accept_local_hunt(prepared, &body, &[], 0));
        assert_eq!(motion_bytes(&m), original);
    }
    #[test]
    fn pooled_local_hunts_validate_live_queries_across_worker_counts() {
        use rayon::prelude::*;
        let w = ground(0);
        let body = voxel::unit::tank();
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();
        let obstacle = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(160), Fx::from_int(16), Fx::from_int(350)],
            head: 0,
            half: [Fx::from_int(6), Fx::from_int(10)],
            ..Obstacle::default()
        };
        for workers in [1, 2, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            let mut prepared: Vec<_> = (0..12)
                .map(|_| {
                    let mut m = local_hunter(&w, &body, &[obstacle]);
                    m.resume_budget = Some(64);
                    m
                })
                .collect();
            let mut serial = prepared.clone();
            let answers: Vec<_> = pool.install(|| {
                prepared
                    .par_iter()
                    .map(|m| {
                        m.prepare_local_hunt(&w, &body, &[obstacle], &rubble, &changed)
                            .unwrap()
                    })
                    .collect()
            });
            let mut accepted = 0;
            let mut rejected = 0;
            for (i, answer) in answers.into_iter().enumerate() {
                let mut moved = obstacle;
                moved.pos[0] = moved.pos[0].sub(Fx::from_int(i as i32 + 1));
                moved.head = angle::FULL / 8;
                let others = match i % 3 {
                    0 => vec![moved],
                    1 => {
                        let q = answer.checked.iter().find(|q| q.clear).unwrap();
                        vec![
                            moved,
                            Obstacle { height: Fx::ZERO,
                                moving: false,
                                pos: [q.position[0], Fx::from_int(16), q.position[1]],
                                head: q.head,
                                half: answer.shape.half.map(Fx::from_int),
                                ..Obstacle::default()
                            },
                        ]
                    }
                    _ => vec![],
                };
                if prepared[i].accept_local_hunt(answer, &body, &others, 0) {
                    assert_ne!(i % 3, 1);
                    accepted += 1;
                } else {
                    assert_eq!(i % 3, 1);
                    assert_eq!(motion_bytes(&prepared[i]), motion_bytes(&serial[i]));
                    rejected += 1;
                }
                prepared[i].allow_start(false);
                serial[i].allow_start(false);
                step(&mut prepared[i], &w, &body, &others, 0);
                step(&mut serial[i], &w, &body, &others, 0);
                assert_eq!(
                    motion_bytes(&prepared[i]),
                    motion_bytes(&serial[i]),
                    "workers={workers} unit={i}"
                );
                assert_eq!(prepared[i].cut, serial[i].cut);
                assert_eq!(prepared[i].contact, serial[i].contact);
            }
            assert_eq!((accepted, rejected), (8, 4));
        }
    }
    #[test]
    fn blocker_height_and_distant_motion_do_not_invalidate_local_hunt() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let obstacle = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(240), Fx::from_int(16), Fx::from_int(300)],
            head: 0,
            half: [Fx::from_int(6), Fx::from_int(10)],
            ..Obstacle::default()
        };
        let mut distant = obstacle;
        distant.pos[0] = Fx::from_int(490);
        let mut m = local_hunter(&w, &body, &[obstacle, distant]);
        let prepared = m
            .prepare_local_hunt(
                &w,
                &body,
                &[obstacle, distant],
                &nav::vehicle::Rubble::new(),
                &nav::vehicle::Changed::default(),
            )
            .unwrap();
        let mut raised = obstacle;
        raised.pos[1] = raised.pos[1].add(Fx::ONE);
        distant.pos[0] = distant.pos[0].sub(Fx::ONE);
        assert!(m.accept_local_hunt(prepared, &body, &[raised, distant], 0));
    }
    #[test]
    fn a_whole_map_order_is_immediate_drives_to_the_end_and_replays() {
        let world = World::new(10000, 32, 256, 100, Box::new(Ground { depth: 0 }));
        world.prepare_navigation([4, 5]);
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let body = if kind == RangeUnitKind::Tank {
                voxel::unit::tank()
            } else {
                voxel::unit::strider()
            };
            let mut motion = Motion::new([64, 16, 128], kind, &body);
            let goal = [9800, 128];
            assert!(motion.move_to(&world, goal, &body, &[], &nav::vehicle::Rubble::new()));
            assert!(!motion.searching());
            assert!(!motion.partial_path);
            assert_eq!(motion.path.last(), Some(&goal));
            let mut saved = Blob::new();
            motion.save(&mut saved);
            let mut restored = Motion::new([64, 16, 128], kind, &body);
            assert!(restored.load(&mut Scan::new(&saved.v)));
            let mut arrived = false;
            for tick in 0..22000 {
                step(&mut motion, &world, &body, &[], tick);
                step(&mut restored, &world, &body, &[], tick);
                assert_eq!(motion.pos, restored.pos);
                if motion.destination.is_none() {
                    arrived = true;
                    break;
                }
            }
            assert!(arrived, "{kind:?} stopped at {:?}", motion.pos);
            let mut a = Blob::new();
            let mut b = Blob::new();
            motion.save(&mut a);
            restored.save(&mut b);
            assert_eq!(a.v, b.v);
        }
    }
    #[test]
    fn rigid_axle_blast_and_tilt_never_penetrate_support_floors() {
        for kind in [RangeUnitKind::Fumarole, RangeUnitKind::Meridian] {
            let w = ground(0);
            let body = crate::blast::RangeUnit::of_kind(kind, [0; 3]).body;
            let mut m = Motion::new([300, 16, 300], kind, &body);
            m.enabled = true;
            if body.rear_trailer {
                m.phase = angle::FULL / 18;
            }
            for tick in 0..4 {
                step(&mut m, &w, &body, &[], tick);
            }
            assert!(m.floors.iter().all(|h| *h == Fx::from_int(16)));

            m.impulse(&body, [300, 32, 300], 25_600);
            m.hull.vy = m.hull.vy.min(Fx::from_int(-40));
            m.hull.w = V3::new(Fx::from_ratio(1, 2), Fx::ZERO, Fx::from_int(2));

            let nx = Fx::from_int(i32::from(body.vol.nx));
            let nz = Fx::from_int(i32::from(body.vol.nz));
            let corners = [
                [nx, Fx::ZERO, nz],
                [nx, Fx::ZERO, Fx::ZERO],
                [Fx::ZERO, Fx::ZERO, nz],
                [Fx::ZERO, Fx::ZERO, Fx::ZERO],
            ];
            for tick in 4..100 {
                step(&mut m, &w, &body, &[], tick);
                let frame = m.frame(&body);
                for (local, floor) in corners.into_iter().zip(m.floors) {
                    let y = frame.world(local).y;
                    assert!(
                        y >= floor,
                        "{kind:?} tick {tick}: corner {local:?} penetrated floor {floor:?} at y={y:?}"
                    );
                }
                if body.rear_trailer && !body.segments.is_empty() {
                    let pivot = &body.segments[0].attach;
                    let unit = Fx::from_ratio(i32::from(body.mm), 2 * i32::from(voxel::unit::WORLD_MM));
                    let hx = frame.centre[0].div(frame.scale);
                    let hz = frame.centre[2].div(frame.scale);
                    let hitch_x = unit.mul(Fx::from_int(2 * i32::from(pivot.at.0) - i32::from(body.vol.nx)));
                    let hitch_z = unit.mul(Fx::from_int(2 * i32::from(pivot.at.2) - i32::from(body.vol.nz)));
                    let (cp, sp) = crate::ride::heading_of(m.phase);
                    for (dz_corner, floor) in [(hz, m.floors[2]), (hz.neg(), m.floors[3])] {
                        let dx = hx.neg().sub(hitch_x);
                        let dz = dz_corner.sub(hitch_z);
                        let tx = hitch_x.add(dx.mul(cp)).sub(dz.mul(sp));
                        let tz = hitch_z.add(dx.mul(sp)).add(dz.mul(cp));
                        let y = frame.base.y.add(frame.x.y.mul(tx)).add(frame.z.y.mul(tz));
                        assert!(
                            y >= floor,
                            "{kind:?} tick {tick}: trailer corner penetrated floor {floor:?} at y={y:?}"
                        );
                    }
                }
            }
            assert!(
                m.hull.up.y > Fx::from_ratio(99, 100),
                "{kind:?} failed to recover level after tilt: up={:?}",
                m.hull.up
            );
            assert!(
                m.pos[1] >= Fx::from_int(16) && m.pos[1] < Fx::from_int(17),
                "{kind:?} did not settle cleanly on flat floor: pos_y={:?}",
                m.pos[1]
            );
        }
    }
    #[test]
    fn rigid_axle_preserves_upward_velocity_and_falls_over_destroyed_support() {
        let mut w = ground(0);
        let body = crate::blast::RangeUnit::of_kind(RangeUnitKind::Fumarole, [0; 3]).body;
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Fumarole, &body);
        m.enabled = true;
        for tick in 0..4 {
            step(&mut m, &w, &body, &[], tick);
        }

        let (ct, st) = crate::ride::heading_of(angle::FULL / 64);
        m.hull.up = V3::new(st.neg(), ct, Fx::ZERO);
        m.hull.vy = Fx::from_int(30);
        step(&mut m, &w, &body, &[], 4);
        assert!(
            m.hull.vy > Fx::ZERO,
            "upward velocity was unexpectedly zeroed: vy={:?}",
            m.hull.vy
        );
        let nx = Fx::from_int(i32::from(body.vol.nx));
        let nz = Fx::from_int(i32::from(body.vol.nz));
        let corners = [
            [nx, Fx::ZERO, nz],
            [nx, Fx::ZERO, Fx::ZERO],
            [Fx::ZERO, Fx::ZERO, nz],
            [Fx::ZERO, Fx::ZERO, Fx::ZERO],
        ];
        let frame = m.frame(&body);
        for (local, floor) in corners.into_iter().zip(m.floors) {
            assert!(frame.world(local).y >= floor);
        }

        for tick in 5..80 {
            step(&mut m, &w, &body, &[], tick);
        }
        assert!(m.pos[1] >= Fx::from_int(16) && m.pos[1] < Fx::from_int(17));

        for x in 240..360 {
            for z in 240..360 {
                for y in 8..16 {
                    w.queue_dig(x, y, z);
                }
            }
        }
        while w.queued() > 0 {
            w.flush();
        }
        m.step(
            &w,
            &body,
            true,
            true,
            crate::mobility::Mobility::intact(true),
            &[],
            80,
            98,
            &nav::vehicle::Rubble::new(),
            &nav::vehicle::Changed::everywhere(),
        );
        assert!(m.floors.iter().all(|h| *h == Fx::from_int(8)));
        assert!(
            m.hull.vy < Fx::ZERO,
            "ungrounded rigid axle failed to fall when support disappeared"
        );
        for tick in 81..160 {
            step(&mut m, &w, &body, &[], tick);
            let frame = m.frame(&body);
            for (local, floor) in corners.into_iter().zip(m.floors) {
                assert!(frame.world(local).y >= floor);
            }
        }
        assert!(
            m.pos[1] >= Fx::from_int(8) && m.pos[1] < Fx::from_int(9),
            "rigid axle did not land cleanly on lowered floor: pos_y={:?}",
            m.pos[1]
        );
    }
    #[test]
    fn rigid_axle_respects_slope_and_leaves_stock_tank_unchanged() {
        let body = crate::blast::RangeUnit::of_kind(RangeUnitKind::Fumarole, [0; 3]).body;
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Fumarole, &body);
        m.phase = angle::FULL / 18;
        let shape = m.shape(&body);
        let sx = Fx::from_int(shape.support[0]);
        let sample_rise = sx.div(Fx::from_int(10));
        let base_floors = [
            Fx::from_int(16).add(sample_rise),
            Fx::from_int(16).add(sample_rise),
            Fx::from_int(16).sub(sample_rise),
            Fx::from_int(16).sub(sample_rise),
        ];
        let raw_up = V3::new(Fx::from_ratio(-1, 10), Fx::ONE, Fx::ZERO);
        m.hull.up = raw_up.scale(Fx::ONE.div(raw_up.len_sq().sqrt()));
        let pre_y = m.hull.y;
        m.clamp_rigid_axle_floors(&body, shape, base_floors);
        let lift = m.hull.y.sub(pre_y);
        assert!(
            lift < Fx::from_ratio(1, 2),
            "aligned rigid axle was over-lifted on true slope: lift={lift:?}"
        );
        let clearance = crate::ride::ride_of(&m.chassis).clearance;
        m.pos[1] = m.hull.y.sub(clearance);
        let frame = m.frame(&body);
        let nx = Fx::from_int(i32::from(body.vol.nx));
        let nz = Fx::from_int(i32::from(body.vol.nz));
        let slope_floor = |wx: Fx| {
            Fx::from_int(16).add(wx.sub(Fx::from_int(300)).div(Fx::from_int(10)))
        };
        for local in [
            [nx, Fx::ZERO, nz],
            [nx, Fx::ZERO, Fx::ZERO],
            [Fx::ZERO, Fx::ZERO, nz],
            [Fx::ZERO, Fx::ZERO, Fx::ZERO],
        ] {
            let world = frame.world(local);
            let floor = slope_floor(world.x);
            assert!(
                world.y >= floor.sub(Fx::from_ratio(1, 1000)),
                "corner {local:?} penetrated slope: world={world:?} floor={floor:?}"
            );
        }

        // Single-corner crater rim and sheer cliff must not falsely lift a level hull.
        for rim in [
            [Fx::from_int(16), Fx::from_int(16), Fx::from_int(16), Fx::ZERO],
            [Fx::from_int(48), Fx::from_int(48), Fx::ZERO, Fx::ZERO],
        ] {
            let top = rim[0].to_int_trunc();
            let mut cliff_m = Motion::new([300, top, 300], RangeUnitKind::Fumarole, &body);
            let before = cliff_m.hull.y;
            cliff_m.clamp_rigid_axle_floors(&body, shape, rim);
            assert_eq!(
                cliff_m.hull.y, before,
                "level rigid axle was falsely lifted on rim/cliff {rim:?}"
            );
        }

        let w = ground(0);
        let tank = voxel::unit::tank();
        assert_eq!(tank.wheel_radius, 0);
        assert!(!tank.rear_trailer);
        let mut tm = Motion::new([300, 16, 300], RangeUnitKind::Tank, &tank);
        tm.enabled = true;
        for tick in 0..4 {
            step(&mut tm, &w, &tank, &[], tick);
        }
        let (ct, st) = crate::ride::heading_of(angle::FULL / 64);
        tm.hull.up = V3::new(st.neg(), ct, Fx::ZERO);
        step(&mut tm, &w, &tank, &[], 4);
        let tank_frame = tm.frame(&tank);
        let rear_y = tank_frame.world([Fx::ZERO, Fx::ZERO, Fx::ZERO]).y;
        assert!(
            rear_y < Fx::from_int(16),
            "stock sprung tank should keep spring stroke under tilt: rear_y={rear_y:?}"
        );
    }
    #[test]
    fn rigid_axle_matches_real_slope_normal_and_keeps_corners_above_terrain() {
        // Uniform 20% grade (+1 unit per 5 units along +X): y(300) = 80.
        struct Slope;
        impl voxel::Generator for Slope {
            fn material(&self, x: u32, y: u32, _z: u32) -> u16 {
                let surface = 20 + (x / 5);
                if y < surface { 1 } else { 0 }
            }
        }
        let terrain_y = |wx: Fx| -> Fx {
            Fx::from_int(20 + wx.to_int_trunc() / 5)
        };
        let raw_normal = V3::new(Fx::from_ratio(-1, 5), Fx::ONE, Fx::ZERO);
        let expected_up = raw_normal.scale(Fx::ONE.div(raw_normal.len_sq().sqrt()));
        let w = World::new(640, 160, 640, 100, Box::new(Slope));

        for kind in [RangeUnitKind::Fumarole, RangeUnitKind::Meridian] {
            let body = crate::blast::RangeUnit::of_kind(kind, [0; 3]).body;
            for enabled in [true, false] {
                let mut m = Motion::new([300, 80, 300], kind, &body);
                m.enabled = enabled;
                if body.rear_trailer {
                    m.phase = angle::FULL / 18;
                }
                for tick in 0..80 {
                    step(&mut m, &w, &body, &[], tick);
                }
                let err_x = m.hull.up.x.sub(expected_up.x).abs();
                let err_y = m.hull.up.y.sub(expected_up.y).abs();
                let err_z = m.hull.up.z.abs();
                assert!(
                    err_x < Fx::from_ratio(3, 100)
                        && err_y < Fx::from_ratio(2, 100)
                        && err_z < Fx::from_ratio(2, 100),
                    "{kind:?} (enabled={enabled}) failed to match 20% terrain normal: up={:?} expected={:?}",
                    m.hull.up,
                    expected_up
                );
                let frame = m.frame(&body);
                let nx = Fx::from_int(i32::from(body.vol.nx));
                let nz = Fx::from_int(i32::from(body.vol.nz));
                for local in [
                    [nx, Fx::ZERO, nz],
                    [nx, Fx::ZERO, Fx::ZERO],
                    [Fx::ZERO, Fx::ZERO, nz],
                    [Fx::ZERO, Fx::ZERO, Fx::ZERO],
                ] {
                    let world = frame.world(local);
                    let ground_y = terrain_y(world.x);
                    assert!(
                        world.y >= ground_y.sub(Fx::from_ratio(1, 2)),
                        "{kind:?} (enabled={enabled}) corner {local:?} penetrated sloped terrain: world={world:?} ground_y={ground_y:?}"
                    );
                }
                assert!(
                    m.pos[1] < Fx::from_int(86),
                    "{kind:?} (enabled={enabled}) was over-lifted on 20% slope: pos_y={:?}",
                    m.pos[1]
                );
            }
        }
    }
    #[test]
    fn stationary_clearance_still_observes_destroyed_support_next_tick() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let mut w = ground(0);
            let body = match kind {
                RangeUnitKind::Tank => voxel::unit::tank(),
                RangeUnitKind::Crawler => voxel::unit::crawler(),
                RangeUnitKind::Strider => voxel::unit::strider(),
                RangeUnitKind::Spider => voxel::unit::spider(),
                RangeUnitKind::LightningTank => voxel::unit::lightning_tank(),
                RangeUnitKind::EidolonTank => voxel::unit::eidolon_tank(),
                RangeUnitKind::Artillery => voxel::unit::artillery(),
                RangeUnitKind::ArtilleryT2 => voxel::unit::artillery_t2(),
                RangeUnitKind::ArtilleryTurretT2 => voxel::unit::artillery_turret_t2(),
                RangeUnitKind::ArtilleryTurretT3 => voxel::unit::artillery_turret_t3(),
                RangeUnitKind::NuclearSilo => voxel::unit::nuclear_silo(),
                RangeUnitKind::Walker04 => voxel::unit::walker04(),
                RangeUnitKind::Commander => voxel::unit::commander(),
                RangeUnitKind::RazlomT3 => voxel::unit::razlom_t3(),
                RangeUnitKind::GrebenStorage => voxel::unit::greben_storage(),
                RangeUnitKind::KilFactoryT1 => voxel::unit::kil_factory(1),
                RangeUnitKind::KilFactoryT2 => voxel::unit::kil_factory(2),
                RangeUnitKind::KilFactoryT3 => voxel::unit::kil_factory(3),
                RangeUnitKind::KilFactoryT4 => voxel::unit::kil_factory(4),
                RangeUnitKind::SkobaDrone => voxel::unit::skoba(),
                RangeUnitKind::TurretT1 => voxel::unit::turret_t1(),
                RangeUnitKind::TurretT2 => voxel::unit::turret_t2(),
                RangeUnitKind::Base => voxel::unit::command_base(),
                RangeUnitKind::PowerPlantT1 => voxel::unit::power_plant_t1(),
                RangeUnitKind::PowerPlantT2 => voxel::unit::power_plant_t2(),
                RangeUnitKind::PryahaT4 => voxel::unit::pryaha(),
                RangeUnitKind::KupelT4 => voxel::unit::kupel(),
                RangeUnitKind::PowerPlantT3 => voxel::unit::power_plant_t3(),
                RangeUnitKind::Meridian | RangeUnitKind::Iris | RangeUnitKind::Fumarole
                | RangeUnitKind::EclipseT1 | RangeUnitKind::AegisVortexT1
                | RangeUnitKind::BehemothT3 | RangeUnitKind::NimbusT4
                | RangeUnitKind::RailLoco | RangeUnitKind::RailWagon
                | RangeUnitKind::RailDeck | RangeUnitKind::RailBorer
                | RangeUnitKind::RailLoader | RangeUnitKind::RailDepot
                | RangeUnitKind::RailFieldFactory => {
                    crate::blast::RangeUnit::of_kind(kind, [0; 3]).body
                }
            };
            let mut m = Motion::new([300, 16, 300], kind, &body);
            m.enabled = true;
            for tick in 0..20 {
                step(&mut m, &w, &body, &[], tick);
            }
            let before = m.pos;
            for x in 240..360 {
                for z in 240..360 {
                    for y in 8..16 {
                        w.queue_dig(x, y, z);
                    }
                }
            }
            while w.queued() > 0 {
                w.flush();
            }
            // The standalone helper has no world-change tracker; pass the
            // dug region explicitly, as BlastRange does on a live tick.
            m.step(
                &w,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &[],
                20,
                98,
                &nav::vehicle::Rubble::new(),
                &nav::vehicle::Changed::everywhere(),
            );
            assert!(m.floors.iter().all(|h| *h == Fx::from_int(8)));
            assert!(
                m.hull.vy < Fx::ZERO,
                "unsupported hull did not begin falling"
            );
            for tick in 21..140 {
                step(&mut m, &w, &body, &[], tick);
            }
            assert_eq!([m.pos[0], m.pos[2]], [before[0], before[2]]);
            assert!(m.pos[1] < before[1].sub(Fx::from_int(7)));
            assert!(m.pos[1].sub(Fx::from_int(8)).abs() < Fx::from_ratio(1, 10));
        }
    }
    #[test]
    fn a_moving_diagonal_tank_cannot_ride_on_crater_banks_outside_its_tracks() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
                if y < 64 {
                    1
                } else {
                    0
                }
            }
        }
        let mut w = World::new(256, 96, 256, 100, Box::new(Flat));
        let body = voxel::unit::tank();
        let mut m = Motion::new([128, 64, 128], RangeUnitKind::Tank, &body);
        m.enabled = true;
        m.drive.head = angle::FULL / 8;
        for tick in 0..10 {
            step(&mut m, &w, &body, &[], tick);
        }
        // An elongated crater clears the entire diagonal footprint. The
        // adjacent banks remain high; they are outside the actual tracks.
        for x in 80..192 {
            for z in 80..192 {
                if (x as i32 - z as i32).abs() <= 23 {
                    for y in 1..64 {
                        w.queue_dig(x, y, z);
                    }
                }
            }
        }
        while w.queued() > 0 {
            w.flush();
        }
        let mut changed = nav::vehicle::Changed::default();
        changed.columns((80..192).flat_map(|x| (80..192).map(move |z| [x, z])));
        let rubble = nav::vehicle::Rubble::new();
        // Process the edit, then deliberately accept a fixed route inside
        // the cleared area. This fixture tests track support and falling;
        // automatic avoidance is covered by crater_route_tests.
        m.terrain_changed(&body, 10, &changed);
        // Keep the destination inside the finite pit, including the forward
        // hull extent and the planner's clearance margin at its far bank.
        m.path = vec![[144, 144]];
        m.destination = Some([144, 144]);
        let start = m.pos;
        let unchanged = nav::vehicle::Changed::default();
        for tick in 10..190 {
            m.step(
                &w,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &[],
                tick,
                98,
                &rubble,
                if tick == 10 { &changed } else { &unchanged },
            );
            assert!(
                m.floors.iter().all(|f| *f == Fx::ONE),
                "false crater support at tick {tick}: {:?}",
                m.floors
            );
        }
        assert!(
            m.pos[0] > start[0] && m.pos[2] > start[2],
            "the drive order did not advance: pos={:?} hull={:?} drive={:?} blocked={} path={:?} dest={:?} search={}",
            m.pos, m.hull, m.drive, m.blocked, m.path, m.destination, m.searching()
        );
        assert!(
            m.pos[1].sub(Fx::ONE).abs() < Fx::from_ratio(1, 10),
            "tank did not land: {:?}",
            m.pos
        );
    }
    #[test]
    fn hull_contact_tolerates_four_cells_but_blocks_deepening_and_allows_escape() {
        let obstacle = |x| Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(x), Fx::ZERO, Fx::ZERO],
            head: 0,
            half: [Fx::from_int(10), Fx::from_int(10)],
            ..Obstacle::default()
        };
        let other = obstacle(20);
        assert!(!hull_contact_blocks(&obstacle(0), &obstacle(4), &other));
        assert!(hull_contact_blocks(&obstacle(4), &obstacle(5), &other));
        assert!(!hull_contact_blocks(&obstacle(6), &obstacle(5), &other));
        assert!(hull_contact_blocks(&obstacle(5), &obstacle(6), &other));
    }
    #[test]
    fn early_separation_matches_all_four_contact_axes() {
        // Keep the former all-axis calculation as the bitwise oracle. This
        // covers both separated pairs and the exact positive overlap used
        // when already intersecting hulls try to move apart.
        fn reference(a: Obstacle, b: Obstacle) -> Fx {
            let axes = |head| {
                let (c, s) = (angle::cos(head), angle::sin(head));
                [[c, s], [s.neg(), c]]
            };
            let aa = axes(a.head);
            let bb = axes(b.head);
            let dot = |u: [Fx; 2], v: [Fx; 2]| u[0].mul(v[0]).add(u[1].mul(v[1]));
            let delta = [b.pos[0].sub(a.pos[0]), b.pos[2].sub(a.pos[2])];
            aa.iter()
                .chain(&bb)
                .map(|axis| {
                    let radius = |basis: [[Fx; 2]; 2], half: [Fx; 2]| {
                        dot(*axis, basis[0])
                            .abs()
                            .mul(half[0])
                            .add(dot(*axis, basis[1]).abs().mul(half[1]))
                    };
                    radius(aa, a.half)
                        .add(radius(bb, b.half))
                        .sub(dot(delta, *axis).abs())
                        .max(Fx::ZERO)
                })
                .min()
                .unwrap()
        }
        let offsets = [
            -1801, -901, -851, -801, -600, -599, -300, -1, 0, 1, 300, 599, 600, 801, 851, 901, 1801,
        ];
        let mut touching = 0;
        let mut apart = 0;
        for heading in (0..angle::FULL).step_by(4096) {
            for other_heading in (0..angle::FULL).step_by(4096) {
                for x in offsets {
                    for z in offsets {
                        let a = Obstacle { height: Fx::ZERO,
                            moving: false,
                            pos: [Fx::from_ratio(1, 3), Fx::from_int(16), Fx::ZERO],
                            head: heading,
                            half: [Fx::from_int(30), Fx::from_ratio(151, 10)],
                            ..Obstacle::default()
                        };
                        let b = Obstacle { height: Fx::ZERO,
                            moving: false,
                            pos: [
                                a.pos[0].add(Fx::from_ratio(x, 10)),
                                Fx::ZERO,
                                Fx::from_ratio(z, 10),
                            ],
                            head: other_heading,
                            half: [Fx::from_int(30), Fx::from_ratio(99, 10)],
                            ..Obstacle::default()
                        };
                        let expected = reference(a, b);
                        touching += usize::from(expected > Fx::ZERO);
                        apart += usize::from(expected == Fx::ZERO);
                        assert_eq!(a.penetration(&b), expected);
                        assert_eq!(b.penetration(&a), reference(b, a));
                    }
                }
            }
        }
        assert!(touching > 1000 && apart > 1000);
    }
    #[test]
    fn tracked_recovery_slides_out_of_a_fallen_chunk_without_deepening_contact() {
        let w = ground(0);
        let body = voxel::unit::crawler();
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Crawler, &body);
        m.enabled = true;
        // Fractional centre and contact bounds from a crawler left astride
        // wreckage. Preserve the low bits when translating onto the small map.
        m.pos[0] = Fx::from_int(300).add(Fx(187117900));
        m.pos[2] = Fx::from_int(300).add(Fx(4193668222));
        m.drive.head = 18447;
        let piece = Obstacle {
            wreck: true,
            pos: [
                m.pos[0].sub(Fx(160813377927)),
                Fx::from_int(16),
                m.pos[2].sub(Fx(51541761093)),
            ],
            height: Fx::from_int(10),
            half: [Fx(13408040072), Fx(21784580129)],
            ..Obstacle::default()
        };
        let mut depth = Obstacle::of(&m, &body).penetration(&piece);
        assert!(depth > HULL_CONTACT_SLOP);
        let start = m.pos;
        let goal = [350, 328];
        assert!(m.queue_move(&w, goal));
        m.escape = ESCAPES;
        m.recovery_origin = [start[0], start[2]];
        m.blocked = true;
        m.needs_recovery = true;
        m.blocked_ticks = 15000;
        m.next_plan = 60;
        let mut departed = false;
        for tick in 0..180 {
            step(&mut m, &w, &body, &[piece], tick);
            if tick == 0 {
                assert!(!m.blocked, "clearing a lodged piece counted as another standstill");
                assert!(m.pos[2] > start[2]);
            }
            let next = Obstacle::of(&m, &body).penetration(&piece);
            assert!(next <= depth.max(HULL_CONTACT_SLOP), "deepened contact at {tick}");
            depth = next;
            if depth <= HULL_CONTACT_SLOP {
                departed = true;
                break;
            }
        }
        assert!(departed, "crawler stayed in contact at {:?}", m.pos);
        assert_ne!([m.pos[0], m.pos[2]], [start[0], start[2]]);
    }

    #[test]
    fn tracked_recovery_keeps_an_idle_crawler_at_the_bore_under_debris() {
        let w = ground(0);
        let body = voxel::unit::crawler();
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Crawler, &body);
        m.enabled = true;
        m.drive.head = angle::QUARTER + 242;
        let held = [m.pos[0], m.pos[2]];
        let half = Obstacle::of(&m, &body).half;
        // A freshly settled chunk intersects the conservative collision box
        // while the drill is down. The actual support under both tracks is flat.
        let piece = Obstacle {
            wreck: true,
            pos: [
                held[0].sub(half[1].div(Fx::from_int(2))),
                Fx::from_int(16),
                held[1].sub(half[0].mul(Fx::from_ratio(2, 3))),
            ],
            height: Fx::from_int(10),
            half: [Fx::from_int(3), Fx::from_int(5)],
            ..Obstacle::default()
        };
        assert!(Obstacle::of(&m, &body).blocks_route(&piece));
        let threshold = m.navigation.recovery_ticks;
        for tick in 0..threshold * 3 {
            step(&mut m, &w, &body, &[piece], tick);
            assert_eq!([m.pos[0], m.pos[2]], held);
            assert_eq!(m.drive.head, angle::QUARTER + 242);
            assert_eq!(m.recovery_state(), [0, 0]);
            assert_eq!(m.drive.vel, Fx::ZERO);
            assert!(!m.recovering(), "contact hid the next AI order");
        }
        // Once the obstruction has fallen clear, normal movement resumes.
        assert!(m.queue_move(&w, [300, 490]));
        for tick in threshold * 3..threshold * 3 + 60 {
            step(&mut m, &w, &body, &[], tick);
        }
        assert!(m.pos[2] > held[1].add(Fx::from_int(10)));
    }

    #[test]
    fn tracked_recovery_advances_between_exhausted_searches_without_a_start_slot() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut m = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        m.enabled = true;
        m.destination = Some([430, 300]);
        let delay = 4 * m.replan;
        let threshold = m.navigation.recovery_ticks;
        assert!(threshold + 1 < delay);
        m.seed_recovery_for_test(1, false, true, delay);
        m.recovery_origin = [Fx::from_int(140), m.pos[2]];
        let mut saved = Blob::new();
        m.save(&mut saved);
        let mut restored = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        assert!(restored.load(&mut Scan::new(&saved.v)));
        let from = m.pos;
        for tick in 0..=threshold + 1 {
            for vehicle in [&mut m, &mut restored] {
                assert!(!vehicle.wants_start(tick));
                vehicle.allow_start(false);
                step(vehicle, &w, &body, &[], tick);
                assert!(!vehicle.started_search());
                assert!(!vehicle.searching());
                assert_eq!(vehicle.destination, Some([430, 300]));
            }
            assert_eq!(m.pos, restored.pos);
            assert_eq!(m.search_pending(), restored.search_pending());
            assert_eq!(m.recovery_state(), restored.recovery_state());
        }
        assert_eq!(m.escape, 2);
        assert!(m.escape_left > 0);
        assert!(m.pos[0] > from[0]);
    }

    #[test]
    fn walker_retry_after_loading_uses_saved_block_and_preserves_a_new_cut() {
        let w = ground(0);
        let body = voxel::unit::strider();
        let rubble = nav::vehicle::Rubble::new();
        let make = || Motion::new([200, 16, 300], RangeUnitKind::Strider, &body);
        let mut live = make();
        live.enabled = true;
        live.destination = Some([430, 300]);
        live.take_plan(nav::vehicle::Route {
            path: vec![],
            partial: false,
            stranded: false,
            nodes: 2,
            poses: 2,
            exhausted: true,
            scans: 0,
            samples: 0,
        });
        live.next_plan = 304;
        live.blocked_ticks = 9;
        let mut loaded = make();
        assert!(loaded.load(&mut Scan::new(&motion_bytes(&live))));
        assert!(live.dry && !loaded.dry);
        let retry = |m: &mut Motion| {
            m.try_unwedge_start_inner(&w, &body, &[], &rubble, None, None, true, None);
        };
        // A new cut has a safety hold but has not failed a search yet.
        let mut cut = loaded.clone();
        cut.blocked = false;
        cut.dry = true; // stale scratch must not invent an escape
        retry(&mut cut);
        assert!(cut.path.is_empty() && cut.needs_recovery);

        retry(&mut live);
        retry(&mut loaded);
        assert!(live.partial_path && !live.path.is_empty());
        assert!(!live.needs_recovery);
        assert_eq!(motion_bytes(&live), motion_bytes(&loaded));
    }

    #[test]
    fn a_dry_reachable_pocket_resumes_recovery_after_loading() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut m = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        m.enabled = true;
        m.destination = Some([430, 300]);
        let plan = nav::vehicle::plan(
            nav::vehicle::Probe::new(&w),
            m.shape(&body),
            [m.pos[0], m.pos[2]],
            m.drive.head,
            m.destination.unwrap(),
            m.search(&w),
            |p, _| {
                (p[0].sub(Fx::from_int(200)).abs() <= Fx::from_int(8)
                    && p[1].sub(Fx::from_int(300)).abs() <= Fx::from_int(8))
                    || p[0] >= Fx::from_int(350)
            },
        );
        assert!(plan.exhausted && plan.nodes > 1 && plan.path.is_empty());
        assert!(!plan.stranded, "the search must leave its initial cell");
        m.take_plan(plan);
        m.next_plan = m.replan_after_search();
        let from = m.pos;
        let mut replicas = Vec::new();
        let mut escaped = false;
        for tick in 0..600 {
            if [
                0,
                1,
                m.navigation.recovery_ticks - 1,
                m.navigation.recovery_ticks + 4,
                90,
            ]
            .contains(&tick)
            {
                let mut bytes = Blob::new();
                m.save(&mut bytes);
                for stale_dry in [false, true] {
                    let mut restored = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
                    restored.dry = stale_dry;
                    assert!(restored.load(&mut Scan::new(&bytes.v)));
                    assert!(!restored.dry, "load retained an old scratch result");
                    replicas.push(restored);
                }
            }
            step(&mut m, &w, &body, &[], tick);
            escaped |= m.escape_left > 0;
            let mut expected = Blob::new();
            m.save(&mut expected);
            for restored in &mut replicas {
                step(restored, &w, &body, &[], tick);
                let mut actual = Blob::new();
                restored.save(&mut actual);
                assert!(
                    expected.v == actual.v,
                    "recovery diverged after loading at tick {tick}"
                );
            }
            if m.destination.is_none() {
                break;
            }
        }
        assert!(escaped, "dry pocket never started recovery");
        assert_ne!(m.pos, from, "dry pocket stayed idle forever");
        assert!(
            m.destination.is_none(),
            "recovered hull never reached its goal"
        );
    }

    #[test]
    fn driving_and_blast_shoves_cross_the_old_range_boundary() {
        let w = World::new(1024, 64, 1024, 100, Box::new(Ground { depth: 0 }));
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let body = match kind {
                RangeUnitKind::Tank => voxel::unit::tank(),
                RangeUnitKind::Crawler => voxel::unit::crawler(),
                RangeUnitKind::Strider => voxel::unit::strider(),
                RangeUnitKind::Spider => voxel::unit::spider(),
                RangeUnitKind::LightningTank => voxel::unit::lightning_tank(),
                RangeUnitKind::EidolonTank => voxel::unit::eidolon_tank(),
                RangeUnitKind::Artillery => voxel::unit::artillery(),
                RangeUnitKind::ArtilleryT2 => voxel::unit::artillery_t2(),
                RangeUnitKind::ArtilleryTurretT2 => voxel::unit::artillery_turret_t2(),
                RangeUnitKind::ArtilleryTurretT3 => voxel::unit::artillery_turret_t3(),
                RangeUnitKind::NuclearSilo => voxel::unit::nuclear_silo(),
                RangeUnitKind::Walker04 => voxel::unit::walker04(),
                RangeUnitKind::Commander => voxel::unit::commander(),
                RangeUnitKind::RazlomT3 => voxel::unit::razlom_t3(),
                RangeUnitKind::GrebenStorage => voxel::unit::greben_storage(),
                RangeUnitKind::KilFactoryT1 => voxel::unit::kil_factory(1),
                RangeUnitKind::KilFactoryT2 => voxel::unit::kil_factory(2),
                RangeUnitKind::KilFactoryT3 => voxel::unit::kil_factory(3),
                RangeUnitKind::KilFactoryT4 => voxel::unit::kil_factory(4),
                RangeUnitKind::SkobaDrone => voxel::unit::skoba(),
                RangeUnitKind::TurretT1 => voxel::unit::turret_t1(),
                RangeUnitKind::TurretT2 => voxel::unit::turret_t2(),
                RangeUnitKind::Base => voxel::unit::command_base(),
                RangeUnitKind::PowerPlantT1 => voxel::unit::power_plant_t1(),
                RangeUnitKind::PowerPlantT2 => voxel::unit::power_plant_t2(),
                RangeUnitKind::PryahaT4 => voxel::unit::pryaha(),
                RangeUnitKind::KupelT4 => voxel::unit::kupel(),
                RangeUnitKind::PowerPlantT3 => voxel::unit::power_plant_t3(),
                RangeUnitKind::Meridian | RangeUnitKind::Iris | RangeUnitKind::Fumarole
                | RangeUnitKind::EclipseT1 | RangeUnitKind::AegisVortexT1
                | RangeUnitKind::BehemothT3 | RangeUnitKind::NimbusT4
                | RangeUnitKind::RailLoco | RangeUnitKind::RailWagon
                | RangeUnitKind::RailDeck | RangeUnitKind::RailBorer
                | RangeUnitKind::RailLoader | RangeUnitKind::RailDepot
                | RangeUnitKind::RailFieldFactory => {
                    crate::blast::RangeUnit::of_kind(kind, [0; 3]).body
                }
            };
            for axis in [0, 1] {
                let mut m = Motion::new([590, 16, 590], kind, &body);
                let mut goal = [590, 590];
                goal[axis] = 720;
                assert!(m.move_to(&w, goal, &body, &[], &nav::vehicle::Rubble::new()));
                for tick in 0..900 {
                    step(&mut m, &w, &body, &[], tick);
                }
                assert!(
                    m.pos[axis * 2] > Fx::from_int(700),
                    "stopped at {:?}",
                    m.pos
                );
            }
            let mut m = Motion::new([700, 16, 700], kind, &body);
            m.shove = V3::new(Fx::from_int(30), Fx::ZERO, Fx::from_int(30));
            let moved = m.slide(
                &w,
                &nav::vehicle::Rubble::new(),
                &body,
                &[],
                crate::mobility::Mobility::intact(true),
            );
            assert!(moved.x > Fx::ZERO && moved.z > Fx::ZERO);
        }
    }
    /// A whole walker carries its hull on all four legs, feet in the air or
    /// not (ADR-280): the gait stabilises the hull, and the run stays level.
    #[test]
    fn a_whole_walker_carries_its_hull_on_all_four_legs() {
        let w = ground(0);
        let body = voxel::unit::strider();
        let mut m = Motion::new([200, 16, 300], RangeUnitKind::Strider, &body);
        let nominal = crate::ride::supports_of(&m.chassis);
        assert_eq!(m.feet.len(), 4);
        m.enabled = true;
        m.destination = Some([430, 300]);
        m.path = vec![[430, 300]];
        let mut lifted = 0;
        let mut moving = 0;
        for tick in 0..300 {
            step(&mut m, &w, &body, &[], tick);
            let (support, ground) = m
                .foot_supports(&nominal, &m.floors)
                .expect("a walker has legs");
            assert_eq!(support, nominal.to_vec());
            assert_eq!(ground, m.floors.to_vec());
            lifted += usize::from(m.feet.iter().any(|f| !f.planted()));
            moving += usize::from(m.drive.vel > Fx::ZERO);
            assert_eq!(m.hull.load, Fx::ONE);
            assert!(
                m.hull.up.y > Fx::from_ratio(99, 100),
                "tilted at tick {tick}: {:?}",
                m.hull.up
            );
        }
        // This route ends before tick 100. The old >200 check depended on
        // feet continuing an idle synthetic swing after arrival.
        assert!(moving > 50 && lifted * 4 >= moving * 3,
            "no active walk: {lifted} lifted ticks, {moving} moving ticks");
        assert!(m.destination.is_none());
        assert!(m.feet.iter().all(|f| f.planted()), "feet did not settle after arrival");
        assert!(
            m.pos[0] > Fx::from_int(300),
            "the walker did not walk: {:?}",
            m.pos
        );
    }
    /// A walker that lost a leg carries its hull on the other three
    /// (ADR-280): it sinks, leans over the missing corner, and still walks.
    #[test]
    fn a_walker_that_lost_a_leg_sinks_leans_and_walks_on_three() {
        let w = ground(0);
        let body = voxel::unit::strider();
        let mut m = Motion::new([200, 16, 300], RangeUnitKind::Strider, &body);
        let nominal = crate::ride::supports_of(&m.chassis);
        m.legs_lost[0] = true;
        m.enabled = true;
        m.destination = Some([430, 300]);
        m.path = vec![[430, 300]];
        let gone = nominal[usize::from(body.legs[0].support)];
        for tick in 0..300 {
            step(&mut m, &w, &body, &[], tick);
            let (support, _) = m.foot_supports(&nominal, &m.floors).unwrap();
            assert_eq!(support.len(), 3);
            assert!(!support.contains(&gone));
            // The lean is bounded by the chassis' tilt limit, nothing else:
            // the missing corner has no leg and no belly near the ground.
            assert!(
                m.hull.up.y >= Fx::from_ratio(84, 100),
                "fell over at tick {tick}: {:?}",
                m.hull.up
            );
        }
        // Leg 0 hangs at the `-x, -z` corner; heading `+x`, the hull sinks
        // and its normal leans towards the sunk corner.
        assert_eq!(m.drive.head, 0);
        assert!(
            m.pos[1] < Fx::from_int(16).sub(Fx::from_ratio(1, 10)),
            "did not sink: {:?}",
            m.pos
        );
        assert!(
            m.hull.up.x < Fx::ZERO && m.hull.up.z < Fx::ZERO,
            "did not lean over the lost leg: {:?}",
            m.hull.up
        );
        assert!(m.pos[0] > Fx::from_int(300), "did not walk: {:?}", m.pos);
    }
    /// A buckled leg carries nothing and folds on its foot (ADR-288): the
    /// foot stays on the ground drawn in under the hip, the walker sinks
    /// and leans over it and still walks.
    #[test]
    fn a_buckled_leg_carries_nothing_and_folds_on_its_foot() {
        let w = ground(0);
        let body = voxel::unit::strider();
        let mut m = Motion::new([200, 16, 300], RangeUnitKind::Strider, &body);
        let nominal = crate::ride::supports_of(&m.chassis);
        m.legs_buckled[1] = true;
        m.enabled = true;
        m.destination = Some([430, 300]);
        m.path = vec![[430, 300]];
        let gone = nominal[usize::from(body.legs[1].support)];
        let leg = body.legs[1];
        for tick in 0..300 {
            step(&mut m, &w, &body, &[], tick);
            let (support, _) = m.foot_supports(&nominal, &m.floors).unwrap();
            assert_eq!(support.len(), 3);
            assert!(!support.contains(&gone));
            let c = m.feet[1].contact.expect("the folded leg has a contact");
            // On the ground: the sole's rest height over the floor.
            assert!(
                (c.pos
                    .y
                    .sub(Fx::from_int(16))
                    .sub(Fx::from_int(i32::from(leg.ankle.1))))
                .abs()
                    < Fx::from_ratio(1, 2),
                "foot off the ground at tick {tick}: {c:?}"
            );
            // Drawn in under the hip: nearer than the rest ankle, measured
            // from the hip's projection at ankle height so the hull's lean
            // moves both alike.
            let frame = m.frame(&body);
            let hip = frame.world([
                Fx::from_int(i32::from(leg.hip.0)),
                Fx::from_int(i32::from(leg.ankle.1)),
                Fx::from_int(i32::from(leg.hip.2)),
            ]);
            let rest = frame.world([
                Fx::from_int(i32::from(leg.ankle.0)),
                Fx::from_int(i32::from(leg.ankle.1)),
                Fx::from_int(i32::from(leg.ankle.2)),
            ]);
            let flat = |p: V3| V3::new(p.x.sub(hip.x), Fx::ZERO, p.z.sub(hip.z)).len_sq();
            assert!(
                flat(c.pos) < flat(rest).div(Fx::from_int(4)),
                "not drawn in at tick {tick}"
            );
            assert!(m.feet[1].planted());
        }
        assert!(
            m.pos[1] < Fx::from_int(16).sub(Fx::from_ratio(1, 10)),
            "did not sink"
        );
        assert!(m.pos[0] > Fx::from_int(300), "did not walk: {:?}", m.pos);
    }
    #[test]
    fn tracked_motor_gain_does_not_spend_external_momentum() {
        let body = voxel::unit::tank();
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Crawler] {
            let mut m = Motion::new([300, 16, 300], kind, &body);
            let powered = Limits::of(&m.chassis, TICKS);
            let passive = Limits::of(&stock_packs().sim.tracked, TICKS);
            assert!(powered.brake > passive.brake);
            m.shove = V3::new(Fx::from_int(20), Fx::ZERO, Fx::ZERO);
            let mut expected = m.shove.x;
            let skid = passive.brake.mul(Fx::from_ratio(
                stock_packs().tracked_motion.skid_brake_pct, 100,
            ));
            for _ in 0..20 {
                m.brake_shove(&powered);
                expected = expected.sub(skid).max(Fx::ZERO);
                assert!(m.shove.x.sub(expected).abs() < Fx::from_ratio(1, 100_000));
                assert_eq!(m.shove.z, Fx::ZERO);
            }
            assert_eq!(m.shove, V3::ZERO);
        }
    }
    #[test]
    fn a_burst_beside_a_parked_tank_shoves_and_rocks_it() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Tank, &body);
        for tick in 0..5 {
            step(&mut m, &w, &body, &[], tick);
        }
        let before = m.pos;
        let level = m.hull;
        // A hundred and twenty thousand newton-seconds a hull's width
        // beyond the near face, at the ground: what eighteen megajoules of
        // a shell delivered to a tank at that distance before ADR-297. The
        // tank's box reaches thirty units from its centre.
        m.impulse(&body, [254, 16, 300], 120_000);
        assert!(m.shove.x > Fx::from_int(5), "shove {:?}", m.shove);
        assert!(m.hull.w.len_sq() > Fx::ZERO, "no spin");
        // A push on the flank at ground height is level (ADR-302): the
        // hop belongs to a push under the belly.
        assert_eq!(m.hull.vy, Fx::ZERO, "a flank push lifted the hull");
        for tick in 5..125 {
            step(&mut m, &w, &body, &[], tick);
        }
        assert!(
            m.pos[0].sub(before[0]) > Fx::ONE,
            "did not move: {:?}",
            m.pos
        );
        assert_eq!(m.shove, V3::ZERO, "the brakes did not spend the shove");
        assert!(
            m.hull.up.y > Fx::from_ratio(999, 1000),
            "did not settle: {:?}",
            m.hull.up
        );
        assert!((m.hull.y.sub(level.y)).abs() < Fx::from_ratio(1, 10));
        // The same newton-seconds from twice as far push no less: the
        // falling off with distance is the wave's, which delivers less
        // pressure there, not the push's (ADR-297).
        let mut far = Motion::new([300, 16, 300], RangeUnitKind::Tank, &body);
        far.impulse(&body, [238, 16, 300], 120_000);
        let mut near = Motion::new([300, 16, 300], RangeUnitKind::Tank, &body);
        near.impulse(&body, [254, 16, 300], 120_000);
        assert!(
            far.shove.x >= near.shove.x.sub(Fx::from_ratio(1, 100)),
            "far {:?} near {:?}",
            far.shove,
            near.shove
        );
        // Out of reach: nothing.
        let mut away = Motion::new([300, 16, 300], RangeUnitKind::Tank, &body);
        away.impulse(&body, [200, 16, 300], 120_000);
        assert_eq!(away.shove, V3::ZERO);
    }
    /// A push landing under the belly lifts the hull (ADR-302): the same
    /// newton-seconds from below hop it and it comes back down, where the
    /// flank push only shoves and rocks.
    #[test]
    fn a_push_under_the_belly_lifts_the_hull_and_it_comes_down() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Tank, &body);
        for tick in 0..5 {
            step(&mut m, &w, &body, &[], tick);
        }
        let level = m.hull.y;
        m.impulse_through(&body, [300, 12, 300], [300, 17, 300], 120_000);
        assert!(m.hull.vy > Fx::ONE, "no lift: {:?}", m.hull.vy);
        assert_eq!(m.shove, V3::ZERO, "a push from below shoved sideways");
        let mut hopped = Fx::ZERO;
        for tick in 5..125 {
            step(&mut m, &w, &body, &[], tick);
            hopped = hopped.max(m.hull.y.sub(level));
        }
        assert!(hopped > Fx::from_ratio(3, 10), "did not hop: {hopped:?}");
        assert!(
            m.hull.y.sub(level).abs() < Fx::from_ratio(1, 10),
            "did not come down: {:?}",
            m.hull.y.sub(level)
        );
    }
    #[test]
    fn an_off_centre_burst_under_a_tank_shoves_as_well_as_lifts() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Tank, &body);
        for tick in 0..5 {
            step(&mut m, &w, &body, &[], tick);
        }
        let start = m.pos;
        let level = m.hull.y;
        // Under the front of the box, but well away from the centre.
        // Previously the nearest point was directly above the burst and
        // all of this impulse went into an implausible vertical hop.
        let through = m.impulse(&body, [274, 15, 300], 120_000);
        assert!(through[0] > 274, "no pressure span: {through:?}");
        assert!(m.shove.x > Fx::ONE, "no lateral impulse: {:?}", m.shove);
        assert!(m.hull.vy > Fx::ZERO, "no lift: {:?}", m.hull.vy);
        let mut peak = Fx::ZERO;
        for tick in 5..125 {
            step(&mut m, &w, &body, &[], tick);
            peak = peak.max(m.hull.y.sub(level));
        }
        assert!(m.pos[0] > start[0], "tank did not shift: {:?}", m.pos);
        assert!(peak > Fx::ZERO, "tank did not hop");
        assert!(m.hull.y.sub(level).abs() < Fx::from_ratio(1, 10));
        assert_eq!(m.shove, V3::ZERO);
    }
    #[test]
    fn a_damaged_tank_shoved_into_a_crater_lands_without_entering_another_hull() {
        // A 50-cell belt bridges the two lips of a narrow cut. Keep both
        // track supports on the near face for the whole slide, so the
        // motion actually exercises lowering the damaged hull into a cut.
        struct WideCrater;
        impl voxel::Generator for WideCrater {
            fn material(&self, x: u32, y: u32, _z: u32) -> u16 {
                let height = (1 + x.abs_diff(332) / 5).min(16);
                u16::from(y < height)
            }
        }
        let w = World::new(640, 64, 640, 100, Box::new(WideCrater));
        let mut body = voxel::unit::tank();
        let original = crate::burst::chunk::Shape::from_body(&body);
        let mut m = Motion::new([290, 16, 300], RangeUnitKind::Tank, &body);
        for tick in 0..90 {
            step(&mut m, &w, &body, &[], tick);
        }
        for z in 0..body.vol.nz as usize {
            for y in 0..body.vol.ny as usize {
                for x in 0..body.vol.nx as usize / 4 {
                    if body.vol.get(x, y, z) && body.part_at(x, y, z) == voxel::Part::Armour {
                        body.remove(x, y, z);
                    }
                }
            }
        }
        let response = crate::mobility::Mobility::from_shapes(
            &original,
            &crate::burst::chunk::Shape::from_body(&body),
            [body.vol.nx, body.vol.ny, body.vol.nz],
            Fx::ONE,
        );
        assert!(response.inverse_mass > Fx::ONE);
        let half = Obstacle::of(&m, &body).half;
        let neighbour = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [
                Fx::from_int(290)
                    .add(half[0].mul(Fx::from_int(2)))
                    .add(Fx::from_int(11)),
                Fx::from_int(16),
                Fx::from_int(300),
            ],
            head: 0,
            half,
            ..Obstacle::default()
        };
        let origin = m.pos;
        m.impulse(&body, [264, 8, 300], 240_000);
        let mut peak = m.pos[1];
        let mut touched = false;
        for tick in 90..300 {
            let previous = Obstacle::of(&m, &body);
            m.passive(
                &w,
                &nav::vehicle::Rubble::new(),
                &body,
                98,
                response,
                &[neighbour],
            );
            peak = peak.max(m.pos[1]);
            if let Some((id, v)) = m.take_contact() {
                assert_eq!(id, 0);
                assert!(v.x > Fx::ZERO);
                touched = true;
            }
            let candidate = Obstacle::of(&m, &body);
            // An external shove must spend its normal speed on first touch.
            assert!(candidate.penetration(&neighbour) <= Fx::ZERO);
            if candidate.pos[0] != previous.pos[0] || candidate.pos[2] != previous.pos[2] {
                assert!(!hull_contact_blocks(&previous, &candidate, &neighbour));
            }
            assert!(m.pos[1].abs() < Fx::from_int(64), "unbounded hop at {tick}");
        }
        assert!(m.pos[0] > origin[0], "no shove: {:?}", m.pos);
        let gap = neighbour.pos[0]
            .sub(m.pos[0])
            .sub(half[0].mul(Fx::from_int(2)));
        let step = Fx::from_ratio(m.speed, crate::TICKS_PER_SECOND);
        assert!(
            touched && gap >= Fx::ZERO && gap < step,
            "missed contact by {gap:?}, touched {touched}, at {:?}", m.pos
        );
        assert!(peak > origin[1], "no hop: {peak:?}");
        assert!(m.pos[1] < origin[1].sub(Fx::ONE),
            "missed crater slope: {origin:?} -> {:?}, floors {:?}", m.pos, m.floors);
        assert!(m.hull.load > Fx::ZERO, "no landing: {:?}", m.hull);
        assert!(m.hull.vy.abs() < Fx::ONE, "still falling: {:?}", m.hull);
        assert!(m.hull.up.y > Fx::from_ratio(95, 100), "did not settle");
    }
    #[test]
    fn a_concrete_wall_spends_the_shove_without_a_hull_contact() {
        struct Wall;
        impl voxel::Generator for Wall {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 16 {
                    1
                } else if (335..340).contains(&x) && (250..350).contains(&z) && y < 50 {
                    2
                } else {
                    0
                }
            }
        }
        let w = World::new(640, 64, 640, 100, Box::new(Wall));
        let body = voxel::unit::tank();
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Tank, &body);
        for tick in 0..20 {
            step(&mut m, &w, &body, &[], tick);
        }
        m.impulse(&body, [254, 16, 300], 120_000);
        for tick in 20..100 {
            step(&mut m, &w, &body, &[], tick);
            assert!(m.take_contact().is_none(), "wall became a moving hull");
        }
        assert!(
            m.pos[0] < Fx::from_int(305),
            "crossed the wall: {:?}",
            m.pos
        );
        assert_eq!(m.shove, V3::ZERO, "wall did not spend the shove");
        assert_eq!(
            m.contact_velocity(),
            V3::ZERO,
            "spent motion leaked into the next contact"
        );
    }
    /// A wide two-legged body stands on both legs, each foot carrying
    /// heel and toe; a buckled leg leaves one side, and the body falls onto
    /// the broken leg: the hull leans to its limit and comes down, and the
    /// leg folds under it (ADR-288, the owner's two-legged check).
    #[test]
    fn a_wide_two_legged_body_falls_onto_a_buckled_leg() {
        let w = ground(0);
        let body = voxel::unit::biped();
        assert_eq!(body.legs.len(), 2);
        let mut m = Motion::new([300, 16, 300], RangeUnitKind::Strider, &body);
        let nominal = crate::ride::supports_of(&m.chassis);
        for tick in 0..60 {
            step(&mut m, &w, &body, &[], tick);
        }
        let (support, _) = m.foot_supports(&nominal, &m.floors).unwrap();
        assert_eq!(support.len(), 4, "each foot carries heel and toe");
        assert!(
            m.hull.up.y > Fx::from_ratio(99, 100),
            "did not stand: {:?}",
            m.hull.up
        );
        let level = m.hull.y;
        let leg = body.legs[0];
        let hip_of = |m: &Motion| {
            m.frame(&body).world([
                Fx::from_int(i32::from(leg.hip.0)),
                Fx::from_int(i32::from(leg.hip.1)),
                Fx::from_int(i32::from(leg.hip.2)),
            ])
        };
        let ankle_of = |m: &Motion| {
            m.frame(&body).world([
                Fx::from_int(i32::from(leg.ankle.0)),
                Fx::from_int(i32::from(leg.ankle.1)),
                Fx::from_int(i32::from(leg.ankle.2)),
            ])
        };
        let rest_length = hip_of(&m).sub(ankle_of(&m)).len_sq().sqrt();
        // The -z leg buckles: only the +z foot carries.
        m.legs_buckled[0] = true;
        for tick in 60..240 {
            step(&mut m, &w, &body, &[], tick);
        }
        let (support, _) = m.foot_supports(&nominal, &m.floors).unwrap();
        assert_eq!(support.len(), 2);
        assert!(support.iter().all(|s| s.z > Fx::ZERO));
        assert!(
            m.hull.up.z < Fx::from_ratio(-1, 10),
            "did not lean onto the broken leg: {:?}",
            m.hull.up
        );
        assert!(
            m.hull.y < level.sub(Fx::ONE),
            "did not come down: {:?} from {level:?}",
            m.hull.y
        );
        let c = m.feet[0].contact.expect("the folded leg keeps its foot");
        let length = hip_of(&m).sub(c.pos).len_sq().sqrt();
        assert!(
            length < rest_length.mul(Fx::from_ratio(9, 10)),
            "the leg did not fold under the body: {length:?} of {rest_length:?}"
        );
    }
    #[test]
    fn modest_hull_contact_is_consistent_for_units_and_buildings() {
        let w = ground(0);
        let tank = voxel::unit::tank();
        for (kind, obstacle_body) in [
            (RangeUnitKind::Tank, voxel::unit::tank()),
            (RangeUnitKind::TurretT1, voxel::unit::turret_t1()),
        ] {
            let mut mover = Motion::new([200, 16, 300], RangeUnitKind::Tank, &tank);
            let mut obstacle = Motion::new([300, 16, 300], kind, &obstacle_body);
            let h1 = Obstacle::of(&mover, &tank).half[1];
            let h2 = Obstacle::of(&obstacle, &obstacle_body).half[1];
            obstacle.pos[2] = Fx::from_int(300).add(h1).add(h2).sub(Fx::from_int(3));
            let other = Obstacle::of(&obstacle, &obstacle_body);
            let grazing = Obstacle { height: Fx::ZERO, moving: false, pos: [other.pos[0], Fx::from_int(16), Fx::from_int(300)],
                head: 0, half: Obstacle::of(&mover, &tank).half, ..Obstacle::default() };
            assert_eq!(grazing.penetration(&other), Fx::from_int(3));
            assert!(!other.blocks_route(&grazing), "{kind:?}: planner rejected permitted contact");
            assert!(!hull_contact_blocks(&Obstacle::of(&mover, &tank), &grazing, &other));
            mover.enabled = true;
            mover.destination = Some([430, 300]);
            mover.path = vec![[430, 300]];
            let mut max_depth = Fx::ZERO;
            for tick in 0..400 {
                mover.allow_start(false);
                step(&mut mover, &w, &tank, &[other], tick);
                let depth = Obstacle::of(&mover, &tank).penetration(&other);
                max_depth = max_depth.max(depth);
                assert!(depth <= HULL_CONTACT_SLOP, "{kind:?}: too much penetration at {tick}: {depth:?}");
                if mover.pos[0] > Fx::from_int(365) { break; }
            }
            assert!(max_depth > Fx::from_int(2), "{kind:?}: did not exercise the relaxed margin");
            assert!(mover.pos[0] > Fx::from_int(365), "{kind:?}: failed to pass a grazing contact: {:?}", mover.pos);
            let mut deeper = other;
            deeper.pos[2] = deeper.pos[2].sub(Fx::from_int(2));
            let candidate = Obstacle { height: Fx::ZERO, moving: false, pos: [other.pos[0], Fx::from_int(16), Fx::from_int(300)],
                head: 0, half: Obstacle::of(&mover, &tank).half, ..Obstacle::default() };
            assert!(deeper.blocks_route(&candidate), "{kind:?}: planner accepted a deeper overlap");
        }
    }

    #[test]
    fn opposing_tanks_recover_and_do_not_reenter_each_other() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut a = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        let mut b = Motion::new([250, 16, 300], RangeUnitKind::Tank, &body);
        a.enabled = true;
        a.destination = Some([430, 300]);
        a.path = vec![[430, 300]];
        b.enabled = true;
        b.drive.head = angle::FULL / 2;
        b.destination = Some([70, 300]);
        b.path = vec![[70, 300]];
        let mut old = Obstacle::of(&a, &body).penetration(&Obstacle::of(&b, &body));
        let mut reversed = false;
        for tick in 0..1600 {
            step(&mut a, &w, &body, &[Obstacle::of(&b, &body)], tick);
            step(&mut b, &w, &body, &[Obstacle::of(&a, &body)], tick);
            reversed |= a.drive.vel < Fx::ZERO || b.drive.vel < Fx::ZERO;
            let overlap = Obstacle::of(&a, &body).penetration(&Obstacle::of(&b, &body));
            assert!(
                overlap <= old.max(HULL_CONTACT_SLOP),
                "penetration increased beyond contact tolerance at {tick}"
            );
            old = overlap;
            if a.destination.is_none() && b.destination.is_none() {
                break;
            }
        }
        assert!(reversed, "recovery never reversed");
        assert_eq!(old, Fx::ZERO);
        assert!(
            a.destination.is_none() && b.destination.is_none(),
            "a {:?} path {:?} search {:?} needs_recovery {} escape {} blocked {} dry {} plan {:?}; b {:?} path {:?} search {:?} needs_recovery {} escape {} blocked {} dry {} plan {:?}",
            a.pos, a.path, a.hunt, a.needs_recovery,a.escape,a.blocked,a.dry,a.last_plan,
            b.pos, b.path, b.hunt,b.needs_recovery,b.escape,b.blocked,b.dry,b.last_plan
        );
    }
    #[test]
    fn a_new_hull_blocker_prompts_a_route_around_it_without_waiting_for_recovery() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut mover = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        let blocker = Motion::new([280, 16, 300], RangeUnitKind::Tank, &body);
        let other = Obstacle::of(&blocker, &body);
        mover.enabled = true;
        mover.destination = Some([430, 300]);
        mover.path = vec![[430, 300]];
        mover.next_plan = 1000;
        let mut contact_tick = None;
        for tick in 0..300 {
            step(&mut mover, &w, &body, &[other], tick);
            if mover.blocked {
                contact_tick = Some(tick);
                assert!(
                    mover.next_plan <= tick + 2,
                    "contact postponed replanning to {}",
                    mover.next_plan
                );
                break;
            }
        }
        let first = contact_tick.expect("fixture did not meet the new blocker");
        let mut snapshot = Blob::new();
        mover.save(&mut snapshot);
        let mut restored = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        assert!(restored.load(&mut Scan::new(&snapshot.v)));
        let mut arrived = false;
        for tick in first + 1..1200 {
            step(&mut mover, &w, &body, &[other], tick);
            step(&mut restored, &w, &body, &[other], tick);
            let mut a = Blob::new();
            let mut b = Blob::new();
            mover.save(&mut a);
            restored.save(&mut b);
            assert_eq!(a.v, b.v, "route diverged after loading at {tick}");
            assert!(Obstacle::of(&mover, &body).penetration(&other) <= HULL_CONTACT_SLOP);
            if mover.destination.is_none() {
                arrived = true;
                break;
            }
        }
        assert!(arrived, "mover never passed the blocker: {:?}", mover.pos);
    }
    #[test]
    fn a_cleared_crossing_resumes_the_route_while_its_replacement_is_pending() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let goal = [430, 300];
        let mut mover = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        let blocker = Motion::new([280, 16, 300], RangeUnitKind::Tank, &body);
        let other = Obstacle::of(&blocker, &body);
        mover.enabled = true;
        mover.destination = Some(goal);
        mover.path = vec![goal];
        mover.next_plan = 1000;
        mover.navigation.search_nodes_per_tick = 1;
        let mut tick = 0;
        while !mover.searching() && tick < 100 {
            step(&mut mover, &w, &body, &[other], tick);
            assert!(Obstacle::of(&mover, &body).penetration(&other) <= HULL_CONTACT_SLOP);
            tick += 1;
        }
        assert!(
            mover.searching(),
            "contact did not start a replacement search"
        );
        assert_eq!(
            mover.path,
            vec![goal],
            "pending search discarded the usable route"
        );
        // A refused full-speed step may still leave room for a slower one.
        // Let that settle so this fixture isolates waiting at the crossing.
        for _ in 0..100 {
            let before = mover.pos;
            step(&mut mover, &w, &body, &[other], tick);
            tick += 1;
            assert!(Obstacle::of(&mover, &body).penetration(&other) <= HULL_CONTACT_SLOP);
            if mover.searching() && mover.pos[0] == before[0] && mover.pos[2] == before[2] {
                break;
            }
        }
        assert!(mover.searching());
        mover.blocked_ticks = mover.navigation.recovery_ticks;
        let stopped = mover.pos;
        let mut saved = Blob::new();
        mover.save(&mut saved);
        let mut restored = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        restored.navigation = mover.navigation;
        assert!(restored.load(&mut Scan::new(&saved.v)));
        let release = tick + 1;
        for current in tick..release {
            for m in [&mut mover, &mut restored] {
                step(m, &w, &body, &[other], current);
                assert!(Obstacle::of(m, &body).penetration(&other) <= HULL_CONTACT_SLOP);
                assert!(m.searching());
                assert_eq!(m.escape_left, 0, "recovery interrupted the pending search");
            }
            let mut a = Blob::new();
            let mut b = Blob::new();
            mover.save(&mut a);
            restored.save(&mut b);
            assert_eq!(a.v, b.v, "blocked replacement diverged after load");
        }
        // The crossing hull leaves. Resume immediately, without waiting for
        // the distant replacement route or running an escape manoeuvre.
        for current in release..release + 2 {
            for m in [&mut mover, &mut restored] {
                step(m, &w, &body, &[], current);
                assert!(
                    m.pos[0] > stopped[0],
                    "free crossing still waits for planning"
                );
                assert_eq!(m.escape_left, 0);
                assert_eq!(m.destination, Some(goal));
            }
            let mut a = Blob::new();
            let mut b = Blob::new();
            mover.save(&mut a);
            restored.save(&mut b);
            assert_eq!(a.v, b.v, "pending route diverged after load");
        }
        // The hull is still within the reach of the search it waited on:
        // the search holds, and its route is taken up from where the hull
        // has got to (ADR-462).
        assert!(
            mover.searching(),
            "a hull within reach dropped its pending search"
        );
        for current in release + 2..1000 {
            step(&mut mover, &w, &body, &[], current);
            if mover.destination.is_none() {
                break;
            }
        }
        assert!(
            mover.destination.is_none(),
            "retained route never reached the goal"
        );
    }
    /// **A retargeted hull drives on and takes the new route up where it
    /// has got to** (ADR-462). A tank at full speed given a new goal keeps
    /// its route while the new one is searched over several ticks, never
    /// slows for the search, takes the new route up at speed and does not
    /// turn back for the turn points it has passed.
    #[test]
    fn a_retargeted_hull_drives_on_and_takes_up_the_new_route() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let rubble = nav::vehicle::Rubble::new();
        let mut m = Motion::new([60, 16, 200], RangeUnitKind::Tank, &body);
        assert!(m.move_to(&w, [580, 200], &body, &[], &rubble));
        let full = Fx::from_int(m.speed);
        let mut tick = 0;
        while m.drive.vel < full && tick < 300 {
            m.allow_start(true);
            step(&mut m, &w, &body, &[], tick);
            tick += 1;
        }
        assert_eq!(m.drive.vel, full, "the fixture needs a hull at full speed");
        let (route, goal) = (m.path.clone(), [580, 420]);
        m.navigation.global_nodes = 0; // Exercise the resumable fine planner.
        m.navigation.search_nodes_per_tick = 32;
        assert!(m.retarget(&w, goal, &body, &[], &rubble));
        assert!(
            m.searching(),
            "the fixture needs a search over several ticks"
        );
        assert_eq!(m.path, route, "the route driven was dropped for the search");
        let mut previous = m.pos;
        let mut ticks = 0;
        while m.searching() && ticks < 200 {
            m.allow_start(true);
            step(&mut m, &w, &body, &[], tick);
            // On the tick the answer comes the hull turns onto it.
            if m.searching() {
                assert_eq!(m.drive.vel, full, "the hull slowed for the search");
            }
            assert!(m.pos[0] > previous[0]);
            previous = m.pos;
            tick += 1;
            ticks += 1;
        }
        assert!(ticks > 1 && !m.searching(), "searched for {ticks} ticks");
        assert_eq!(m.path.last(), Some(&goal), "the new route was not taken up");
        assert_eq!(m.destination, Some(goal));
        // Taken up where the hull has got to: it drives on towards the
        // goal and never back past where it took the route up.
        let taken = m.pos;
        for _ in 0..600 {
            if m.destination.is_none() {
                break;
            }
            m.allow_start(true);
            step(&mut m, &w, &body, &[], tick);
            assert!(m.pos[0] >= taken[0], "turned back to {:?}", m.pos);
            tick += 1;
        }
        assert!(m.destination.is_none(), "the new goal was not reached");
        for (axis, coordinate) in [0, 2].into_iter().zip(goal) {
            assert!(m.pos[axis].sub(Fx::from_int(coordinate)).abs() <= Fx::from_int(m.arrival));
        }
    }
    /// A route taken up away from where its search began skips only the
    /// turn points near that start which the hull has passed; a turn
    /// still ahead, one beyond the reach of the search, and the route's
    /// end are kept (ADR-462).
    #[test]
    fn a_route_taken_up_skips_only_the_turns_passed_near_its_start() {
        let body = voxel::unit::tank();
        let from = [Fx::from_int(90), Fx::from_int(200)];
        let reach = Motion::new([90, 16, 200], RangeUnitKind::Tank, &body)
            .navigation
            .retarget_units;
        let cursor = |here: [i32; 2], path: Vec<[i32; 2]>| {
            let mut m = Motion::new([here[0], 16, here[1]], RangeUnitKind::Tank, &body);
            m.path = path;
            m.take_up(from);
            m.cursor
        };
        // Passed on the way: skipped, and so is the next one passed.
        assert_eq!(cursor([150, 200], vec![[110, 200], [300, 400]]), 1);
        assert_eq!(
            cursor([150, 200], vec![[110, 200], [130, 210], [300, 400]]),
            2
        );
        // Still ahead of the hull.
        assert_eq!(cursor([100, 200], vec![[110, 200], [300, 400]]), 0);
        // Beyond the reach of the search from its start.
        let far = 90 + reach + 1;
        assert_eq!(
            cursor([far + 40, 200], vec![[far, 200], [far + 200, 400]]),
            0
        );
        // The end of the route, however far the hull has driven past it.
        assert_eq!(cursor([150, 200], vec![[110, 200]]), 0);
        // A hull that has not moved takes the route whole.
        assert_eq!(cursor([90, 200], vec![[90, 200], [300, 400]]), 0);
    }
    #[test]
    fn arrival_and_explicit_orders_cancel_a_pending_route_replacement() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let rubble = nav::vehicle::Rubble::new();
        let goal = [202, 300];
        let mut mover = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        mover.enabled = true;
        mover.destination = Some(goal);
        mover.path = vec![goal];
        mover.navigation.global_nodes = 0; // Exercise the resumable fine planner.
        mover.navigation.search_nodes_per_tick = 1;
        assert!(mover.plan_to(&w, goal, &body, &[], &rubble));
        assert!(mover.searching());
        let mut retargeted = mover.clone();
        step(&mut mover, &w, &body, &[], 0);
        assert!(mover.destination.is_none());
        assert!(!mover.searching(), "arrival kept the superseded search");
        for tick in 1..10 {
            step(&mut mover, &w, &body, &[], tick);
            assert!(mover.destination.is_none());
            assert_eq!(mover.cursor, mover.path.len());
        }
        // Repeating a live goal preserves progress; an actual goal change
        // still cancels the old fallback and starts its own frontier.
        let mut repeated = retargeted.clone();
        assert!(repeated.move_to(&w, goal, &body, &[], &rubble));
        assert_eq!(motion_bytes(&repeated), motion_bytes(&retargeted));
        let next = [200, 430];
        let mut ordered = retargeted.clone();
        assert!(ordered.move_to(&w, next, &body, &[], &rubble));
        assert!(ordered.path.is_empty(), "changed order kept the previous route");
        assert_eq!(ordered.destination, Some(next));
        assert!(ordered.searching());
        retargeted.stop();
        assert!(retargeted.path.is_empty());
        assert!(!retargeted.searching());
        assert!(retargeted.destination.is_none());
    }
    #[test]
    fn a_new_move_order_interrupts_the_old_escape_manoeuvre() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut mover = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        mover.enabled = true;
        mover.destination = Some([70, 300]);
        mover.escape_left = mover.navigation.escape_ticks;
        mover.escape = 2;
        assert!(mover.move_to(&w, [430, 300], &body, &[], &nav::vehicle::Rubble::new()));
        assert_eq!(mover.escape_left, 0, "old escape delayed the new order");
        assert_eq!(mover.escape, 0, "old recovery cycle survived retargeting");
        for tick in 0..30 {
            step(&mut mover, &w, &body, &[], tick);
        }
        assert!(mover.pos[0] > Fx::from_int(201));
    }
    #[test]
    fn recovery_resumes_from_a_save_without_a_velocity_flip() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut a = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        a.enabled = true;
        a.destination = Some([430, 300]);
        a.path = vec![[430, 300]];
        let obstacle = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(250), Fx::from_int(16), Fx::from_int(300)],
            head: 0,
            half: [Fx::from_int(30), Fx::from_int(15)],
            ..Obstacle::default()
        };
        let mut tick = 0;
        while a.escape_left == 0 && tick < 100 {
            step(&mut a, &w, &body, &[obstacle], tick);
            tick += 1;
        }
        assert!(a.escape_left > 0);
        let mut blob = Blob::new();
        a.save(&mut blob);
        let mut b = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        assert!(b.load(&mut Scan::new(&blob.v)));
        for tick in tick..tick + 180 {
            step(&mut a, &w, &body, &[obstacle], tick);
            step(&mut b, &w, &body, &[obstacle], tick);
            let mut x = Blob::new();
            let mut y = Blob::new();
            a.save(&mut x);
            b.save(&mut y);
            assert_eq!(x.v, y.v);
        }
    }
    /// Flat ground with a post either side of the stern of a hull parked
    /// at (200, 300) facing +x: the posts stand at x = 160..176 beyond the
    /// hull's own width.
    struct Posts;
    impl voxel::Generator for Posts {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            let post = (160..=176).contains(&x) && !(284..=316).contains(&z) && y < 46;
            u16::from(y < 16 || post)
        }
    }
    #[test]
    fn a_hull_refused_astern_escapes_ahead() {
        let w = World::new(640, 64, 640, 100, Box::new(Posts));
        let body = voxel::unit::tank();
        let mut a = Motion::new([200, 16, 300], RangeUnitKind::Tank, &body);
        // Between the posts with another hull one unit astern and a
        // waypoint straight behind: any turn grounds a stern corner on a
        // post, backing off meets the neighbour within a few ticks. The
        // escape astern is abandoned the tick it is refused and the next
        // goes ahead, clear of both. No destination, so no search
        // intervenes: this is the manoeuvre cycle alone.
        let neighbour = Obstacle { height: Fx::ZERO,
            moving: false,
            pos: [Fx::from_int(139), Fx::from_int(16), Fx::from_int(300)],
            head: 0,
            half: [Fx::from_int(30), Fx::from_int(15)],
            ..Obstacle::default()
        };
        a.enabled = true;
        a.path = vec![[50, 300]];
        let mut ahead = false;
        let mut astern = false;
        let mut attempts = 0;
        for tick in 0..300 {
            step(&mut a, &w, &body, &[neighbour], tick);
            if a.escape_left > 0 {
                ahead |= a.drive.vel > Fx::ZERO;
                astern |= a.drive.vel < Fx::ZERO;
            }
            attempts = attempts.max(a.escape);
            assert!(
                Obstacle::of(&a, &body).penetration(&neighbour) <= HULL_CONTACT_SLOP,
                "exceeded the contact allowance at {tick}"
            );
            if attempts >= 2 && a.escape_left == 0 {
                break;
            }
        }
        assert!(
            astern && ahead,
            "escapes: {attempts}, astern {astern}, ahead {ahead}"
        );
        assert_eq!(attempts, 2);
        assert!(
            a.pos[0] > Fx::from_int(210),
            "never drove out ahead: {:?}",
            a.pos
        );
        assert!(a.path.is_empty(), "the refused plan survived the escape");
    }
    #[test]
    fn tanks_and_walkers_cross_several_craters_in_both_directions() {
        for depth in [4, 8, 12] {
            for reverse in [false, true] {
                for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
                    let w = ground(depth);
                    let body = match kind {
                        RangeUnitKind::Tank => voxel::unit::tank(),
                        RangeUnitKind::Crawler => voxel::unit::crawler(),
                        RangeUnitKind::Strider => voxel::unit::strider(),
                        RangeUnitKind::Spider => voxel::unit::spider(),
                        RangeUnitKind::LightningTank => voxel::unit::lightning_tank(),
                        RangeUnitKind::EidolonTank => voxel::unit::eidolon_tank(),
                        RangeUnitKind::Artillery => voxel::unit::artillery(),
                        RangeUnitKind::ArtilleryT2 => voxel::unit::artillery_t2(),
                        RangeUnitKind::ArtilleryTurretT2 => voxel::unit::artillery_turret_t2(),
                        RangeUnitKind::ArtilleryTurretT3 => voxel::unit::artillery_turret_t3(),
                        RangeUnitKind::NuclearSilo => voxel::unit::nuclear_silo(),
                        RangeUnitKind::Walker04 => voxel::unit::walker04(),
                        RangeUnitKind::Commander => voxel::unit::commander(),
                        RangeUnitKind::RazlomT3 => voxel::unit::razlom_t3(),
                        RangeUnitKind::GrebenStorage => voxel::unit::greben_storage(),
                        RangeUnitKind::KilFactoryT1 => voxel::unit::kil_factory(1),
                        RangeUnitKind::KilFactoryT2 => voxel::unit::kil_factory(2),
                        RangeUnitKind::KilFactoryT3 => voxel::unit::kil_factory(3),
                        RangeUnitKind::KilFactoryT4 => voxel::unit::kil_factory(4),
                        RangeUnitKind::SkobaDrone => voxel::unit::skoba(),
                        RangeUnitKind::TurretT1 => voxel::unit::turret_t1(),
                        RangeUnitKind::TurretT2 => voxel::unit::turret_t2(),
                        RangeUnitKind::Base => voxel::unit::command_base(),
                        RangeUnitKind::PowerPlantT1 => voxel::unit::power_plant_t1(),
                        RangeUnitKind::PowerPlantT2 => voxel::unit::power_plant_t2(),
                        RangeUnitKind::PryahaT4 => voxel::unit::pryaha(),
                        RangeUnitKind::KupelT4 => voxel::unit::kupel(),
                        RangeUnitKind::PowerPlantT3 => voxel::unit::power_plant_t3(),
                        RangeUnitKind::Meridian | RangeUnitKind::Iris | RangeUnitKind::Fumarole
                | RangeUnitKind::EclipseT1 | RangeUnitKind::AegisVortexT1
                | RangeUnitKind::BehemothT3 | RangeUnitKind::NimbusT4
                | RangeUnitKind::RailLoco | RangeUnitKind::RailWagon
                | RangeUnitKind::RailDeck | RangeUnitKind::RailBorer
                | RangeUnitKind::RailLoader | RangeUnitKind::RailDepot
                | RangeUnitKind::RailFieldFactory => {
                            crate::blast::RangeUnit::of_kind(kind, [0; 3]).body
                        }
                    };
                    let (start, end) = if reverse { (410, 230) } else { (230, 410) };
                    let mut m = Motion::new([start, 16, 300], kind, &body);
                    m.drive.head = if reverse { angle::FULL / 2 } else { 0 };
                    assert!(
                        m.move_to(&w, [end, 300], &body, &[], &nav::vehicle::Rubble::new()),
                        "no path {depth} {kind:?}"
                    );
                    let mut low = Fx::from_int(16);
                    let mut old = m.pos[1];
                    let mut max_rise = Fx::ZERO;
                    // The original 0.1 m/tick envelope was measured at
                    // Strider speed 28 / stock track baseline. Scale it with
                    // deliberately faster travel, preserving the vertical slope
                    // envelope rather than the old per-tick displacement.
                    // This still rejects snapping to the 1.2 m crater rim.
                    let height_step_limit = if kind == RangeUnitKind::Strider {
                        Fx::ONE.max(Fx::from_ratio(m.speed, 28))
                    } else {
                        Fx::ONE.max(Fx::from_ratio(m.speed,stock_packs().course.tank_speed))
                    };
                    for tick in 0..750 {
                        step(&mut m, &w, &body, &[], tick);
                        let rise = m.pos[1].sub(old).abs();
                        max_rise = max_rise.max(rise);
                        assert!(
                            rise < height_step_limit,
                            "height jump depth={depth} {kind:?} reverse={reverse} tick={tick} rise={rise:?} limit={height_step_limit:?}"
                        );
                        old = m.pos[1];
                        low = low.min(old);
                        if m.destination.is_none() {
                            break;
                        }
                    }
                    println!("crater depth={depth} {kind:?} reverse={reverse} max_height_step={max_rise:?} limit={height_step_limit:?}");
                    assert!(
                        m.destination.is_none(),
                        "stuck {kind:?} depth {depth} at {:?}",
                        m.pos
                    );
                    if depth == 12 {
                        assert!(low < Fx::from_int(15), "never entered crater");
                    }
                }
            }
        }
    }
    #[test]
    fn walker_walks_with_long_slow_steps_and_keeps_its_stance_contacts() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(2048, 192, 1024, 65536, Box::new(Flat));
        let body = voxel::unit::walker04();
        let mut m = Motion::new([512, 16, 512], RangeUnitKind::Walker04, &body);
        m.enabled = true; m.pilot = Some([1, 0]);
        let mut previous = [None; 2];
        let mut runs = [0u32; 2];
        let mut longest = 0;
        let mut steps = [0u32; 2];
        for tick in 0..220 {
            step(&mut m, &w, &body, &[], tick);
            let root = m.frame(&body);
            for (i, (rig, foot)) in m.rigs().iter().zip(&m.feet).enumerate() {
                let Some(c) = foot.contact else { continue };
                let d = c.pos.sub(root.base);
                let local = V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
                assert!(rig.solve(local).ankle.sub(local).len_sq().sqrt() < Fx::from_ratio(1, 2),
                    "foot cannot reach the ground at tick {tick}, leg {i}");
                if foot.planted() {
                    if let Some(at) = previous[i] {
                        assert!(c.pos.sub(at).len_sq() < Fx::from_ratio(1, 100), "stance foot slid at {tick}");
                    }
                    previous[i] = Some(c.pos);
                    longest = longest.max(runs[i]); runs[i] = 0;
                } else {
                    if runs[i] == 0 { steps[i] += 1; }
                    runs[i] += 1; previous[i] = None;
                }
            }
        }
        assert!(m.pos[0] > Fx::from_int(600));
        assert!(longest >= 10, "heavy feet still flick rapidly: {longest} ticks");
        assert!(steps.iter().all(|n| (1..=12).contains(n)), "unexpected cadence {steps:?}");
    }

    #[test]
    fn walker_pivots_half_turn_without_crossing_its_feet() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1024, 192, 1024, 65536, Box::new(Flat));
        for (throttle, turn) in [(0, -1), (0, 1), (1, -1), (1, 1), (-1, 1)] {
            let mut unit = super::super::RangeUnit::of_kind(RangeUnitKind::Walker04, [512, 16, 512]);
            let body = unit.body.clone();
            unit.motion.enabled = true;
            unit.motion.pilot = Some([throttle, turn]);
            let mut rotated = 0i32;
            let mut last = unit.motion.drive.head;
            let mut replay: Option<Motion> = None;
            for tick in 0..600 {
                unit.motion.clear_anchor_trace();
                step(&mut unit.motion, &w, &body, &[], tick);
                if let Some(saved) = &mut replay {
                    step(saved, &w, &body, &[], tick);
                    assert_eq!(motion_bytes(&unit.motion), motion_bytes(saved), "restored turn diverged at {tick}");
                }
                if tick == 20 && throttle == 0 && turn == 1 {
                    let bytes = motion_bytes(&unit.motion);
                    let mut saved = Motion::new([512, 16, 512], RangeUnitKind::Walker04, &body);
                    assert!(saved.load(&mut Scan::new(&bytes)));
                    saved.pilot = Some([throttle, turn]);
                    replay = Some(saved);
                }
                let head = unit.motion.drive.head;
                rotated += angle::diff(head, last).abs();
                last = head;
                unit.update_pose(head);
                let root = unit.motion.frame(&body);
                for (i, (rig, foot)) in unit.motion.rigs().iter().zip(&unit.motion.feet).enumerate() {
                    let Some(c) = foot.contact else { continue };
                    let side = c.pos.sub(root.base).dot(root.z);
                    let signed = side.mul(Fx::from_int(if rig.ankle.z < Fx::ZERO { -1 } else { 1 }));
                    assert!(signed >= rig.ankle.z.abs().mul(Fx::from_ratio(99, 100)), "foot crossed the centre at tick {tick}, leg {i}: {signed:?}");
                    assert!(angle::diff(c.head, head).abs() <= angle::FULL / 24 + 1, "foot twisted at {tick}");
                    let d = c.pos.sub(root.base);
                    let local = V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
                    let solved = rig.solve(local);
                    if foot.planted() {
                        let error = solved.ankle.sub(local).len_sq().sqrt();
                        assert!(error <= Fx::from_ratio(1, 2),
                            "planted commander foot {i} lost contact by {error:?}: throttle {throttle}, turn {turn}, tick {tick}");
                    }
                    assert!(solved.ankle.z.mul(Fx::from_int(if rig.ankle.z < Fx::ZERO { -1 } else { 1 })) > rig.hip.z.abs().mul(Fx::from_ratio(8, 10)), "IK pulled ankle into other leg at {tick}: {solved:?}");
                }
                // Compare actual occupied foot, shin and thigh voxels of
                // opposite legs along the turn (the attached joints within
                // one leg are intentionally connected).
                if tick % 8 == 0 {
                    for a in 0..5 {
                        for b in 5..10 {
                            let left = &body.segments[a].body;
                            let right = &body.segments[b].body;
                            for z in 0..usize::from(left.vol.nz) {
                                for y in 0..usize::from(left.vol.ny) {
                                    for x in 0..usize::from(left.vol.nx) {
                                        if !left.vol.get(x,y,z) { continue; }
                                        let p = unit.seg_frames[a].world([x,y,z].map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1,2))));
                                        let cell = [p.x,p.y,p.z].map(Fx::to_int_trunc);
                                        if let Some(q) = super::super::local_in(right, cell, &unit.seg_frames[b]) {
                                            assert!(!right.vol.get(q[0],q[1],q[2]),
                                                "opposite leg parts {a}/{b} overlap: throttle {throttle}, turn {turn}, tick {tick}, point {cell:?}");
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if rotated >= angle::HALF {
                    assert!(tick < 160, "half-turn too slow: {tick} ticks, throttle {throttle}, turn {turn}");
                    break;
                }
            }
            assert!(rotated >= angle::HALF, "walker did not complete a quick half-turn: {rotated}");
        }
    }

    #[test]
    fn commander_walk_has_slow_alternating_steps_without_changing_drive_speed() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1024, 192, 1024, 65536, Box::new(Flat));
        let body = voxel::unit::commander();
        let mut motion = Motion::new([400, 16, 512], RangeUnitKind::Commander, &body);
        let chassis = motion.chassis.gait.unwrap();
        let cr = super::super::commander::tuning();
        assert_eq!(chassis.stride_cm, cr.stride_cm);
        assert_eq!(chassis.lift_cm, cr.lift_cm);
        let expected_speed = (modding::range::RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap()
            .course.unwrap().walker_speed * 9 / 10 / 3).max(1);
        assert_eq!(motion.speed, expected_speed);
        motion.enabled = true; motion.pilot = Some([1, 0]);
        let mut previous = [true; 2];
        let mut steps = [0u32; 2];
        let mut simultaneous = 0;
        for tick in 0..200 {
            step(&mut motion, &w, &body, &[], tick);
            if motion.feet.len() != 2 { continue; }
            let root = motion.frame(&body);
            for (i, (rig, foot)) in motion.rigs().iter().zip(&motion.feet).enumerate() {
                if let Some(contact) = foot.contact {
                    let d = contact.pos.sub(root.base);
                    let local = V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
                    let error = rig.solve(local).ankle.sub(local).len_sq().sqrt();
                    assert!(error <= Fx::from_ratio(1, 2), "leg {i} lost contact by {error:?} at tick {tick}");
                }
            }
            let planted = [motion.feet[0].planted(), motion.feet[1].planted()];
            for i in 0..2 { if previous[i] && !planted[i] { steps[i] += 1; } }
            if !planted[0] && !planted[1] { simultaneous += 1; }
            previous = planted;
        }
        assert!(motion.pos[0] > Fx::from_int(450), "commander did not advance");
        assert!(steps.iter().all(|n| (2..=14).contains(n)), "too frequent or missing steps: {steps:?}");
        assert!(simultaneous <= 2, "both legs lost support on {simultaneous} ticks");
    }

    #[test]
    fn commander_executes_short_move_orders_on_open_ground() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1024, 192, 1024, 65536, Box::new(Flat));
        let body = voxel::unit::commander();
        let rubble = nav::vehicle::Rubble::new();
        for delta in [8, 16, 32, 80, 160] {
            let mut m = Motion::new([512, 16, 512], RangeUnitKind::Commander, &body);
            let goal = [512 + delta, 512];
            assert!(m.move_to(&w, goal, &body, &[], &rubble), "short order refused: {delta}");
            for tick in 0..600 {
                step(&mut m, &w, &body, &[], tick);
                if m.destination.is_none() { break; }
            }
            assert!((m.pos[0].to_int_trunc() - goal[0]).abs() <= m.arrival + 1,
                "short order {delta}: pos {:?}, dest {:?}, path {:?}, blocked {}", m.pos, m.destination, m.path, m.blocked);
        }
    }

    #[test]
    fn fresh_orders_move_while_the_route_budget_is_busy() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(2048, 768, 2048, 65536, Box::new(Flat));
        for kind in [RangeUnitKind::Commander, RangeUnitKind::Walker04,
            RangeUnitKind::Spider, RangeUnitKind::Crawler, RangeUnitKind::Tank] {
            let unit = super::super::RangeUnit::of_kind(kind, [800, 16, 800]);
            let mut m = unit.motion.clone();
            assert!(m.queue_move(&w, [1200, 800]));
            m.allow_start(false);
            for tick in 0..4 { step(&mut m, &w, &unit.body, &[], tick); }
            assert!(m.pos[0] > Fx::from_int(800), "{kind:?} waits for the planner: {:?}", m.pos);
            assert_eq!(m.destination, Some([1200, 800]));
            assert!(m.drive.vel <= Fx::from_int(m.speed));
        }
    }

    #[test]
    fn a_moving_neighbour_is_followed_instead_of_routed_around_as_a_building() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1536, 192, 1536, 65536, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        let body = voxel::unit::commander();
        let mut follower = Motion::new([300, 16, 700], RangeUnitKind::Commander, &body);
        let mut leader = Motion::new([520, 16, 700], RangeUnitKind::Commander, &body);
        leader.queue_move(&w, [1200, 700]);
        let other = Obstacle::of(&leader, &body);
        assert!(follower.move_to(&w, [1000, 700], &body, &[other], &nav::vehicle::Rubble::new()));
        assert!(follower.path.iter().all(|p| p[1] == 700),
            "a moving leader caused a static detour: {:?}", follower.path);
        assert!(follower.local_blockers([follower.pos[0], follower.pos[2]], follower.shape(&body), &[other]).is_empty());
        follower.blocked_ticks = 1;
        assert!(follower.local_blockers([follower.pos[0], follower.pos[2]], follower.shape(&body), &[other]).is_empty(),
            "brief contact must not freeze a moving queue into the route");
        follower.blocked_ticks = follower.navigation.recovery_ticks;
        assert!(!follower.local_blockers([follower.pos[0], follower.pos[2]], follower.shape(&body), &[other]).is_empty(),
            "persistent contact must admit a local avoidance query");
        leader.stop();
        follower.blocked_ticks = 0;
        let parked = Obstacle::of(&leader, &body);
        assert!(!parked.moving);
        assert!(follower.move_to(&w, [1000, 700], &body, &[parked], &nav::vehicle::Rubble::new()));
        // The identical order keeps its current route. Live contact must still
        // discover the stopped leader and replace that route with a detour.
        let mut detoured = false;
        for tick in 0..1400 {
            assert!(follower.queue_move(&w, [1000, 700]));
            step(&mut follower, &w, &body, &[parked], tick);
            detoured |= follower.path.iter().any(|p| p[1] != 700);
            assert!(Obstacle::of(&follower, &body).penetration(&parked) <= HULL_CONTACT_SLOP);
            if follower.destination.is_none() { break; }
        }
        assert!(detoured, "a stopped neighbour must be avoided");
        assert!(follower.destination.is_none(), "stopped leader stranded the follower at {:?}", follower.pos);
    }

    #[test]
    fn repeating_the_same_move_keeps_the_pending_detour_search() {
        let w = ground(0);
        let body = voxel::unit::tank();
        let mut m = local_hunter(&w, &body, &[]);
        let goal = m.destination.unwrap();
        assert!(m.searching());
        let before = motion_bytes(&m);
        assert!(m.queue_move(&w, goal));
        assert!(m.searching(), "identical order discarded the pending search");
        assert_eq!(m.destination, Some(goal));
        assert_eq!(before, motion_bytes(&m));
        assert!(m.move_to(&w, goal, &body, &[], &nav::vehicle::Rubble::new()));
        assert_eq!(before, motion_bytes(&m), "direct move reset the same search");
        assert!(m.retarget(&w, goal, &body, &[], &nav::vehicle::Rubble::new()));
        assert_eq!(before, motion_bytes(&m), "pursuit reset the same search");
        let different = [goal[0], goal[1] + 8];
        assert!(m.queue_move(&w, different));
        assert_eq!(m.destination, Some(different));
        assert!(!m.searching(), "a changed goal kept the old search");
    }

    #[test]
    fn repeated_move_clicks_still_finish_a_commander_building_detour() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1400, 192, 1400, 65536, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        let unit = super::super::RangeUnit::of_kind(RangeUnitKind::Commander, [300, 16, 700]);
        let mut m = unit.motion.clone();
        let building = Obstacle { height: Fx::ZERO, moving: false,
            pos: [Fx::from_int(600), Fx::from_int(16), Fx::from_int(700)],
            head: 0, half: [Fx::from_int(45), Fx::from_int(90)], ..Obstacle::default() };
        let goal = [1000, 700];
        for tick in 0..1400 {
            assert!(m.queue_move(&w, goal));
            step(&mut m, &w, &unit.body, &[building], tick);
            assert!(Obstacle::of(&m, &unit.body).penetration(&building) <= HULL_CONTACT_SLOP);
            if m.destination.is_none() { break; }
        }
        assert!(m.destination.is_none(), "repeated clicks stranded commander at {:?}, path {:?}", m.pos, m.path);
    }

    #[test]
    fn biped_keeps_rolling_through_a_reached_intermediate_waypoint() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1536, 768, 1536, 65536, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        for kind in [RangeUnitKind::Commander, RangeUnitKind::Walker04] {
            let unit = super::super::RangeUnit::of_kind(kind, [600, 16, 600]);
            let body = unit.body;
            let mut m = unit.motion;
            m.enabled = true; m.destination = Some([1100, 600]);
            m.path = vec![[600, 600], [1100, 600]];
            m.drive.vel = Fx::from_int(m.speed);
            let speed = m.drive.vel;
            let mut final_point = m.clone();
            final_point.destination = Some([600, 600]); final_point.path = vec![[600, 600]];
            m.allow_start(false);
            step(&mut m, &w, &body, &[], 0);
            assert_eq!(m.cursor, 1);
            assert_eq!(m.drive.vel, speed, "a passed waypoint requested a braking tick");
            assert!(m.pos[0] > Fx::from_int(600));
            final_point.allow_start(false);
            step(&mut final_point, &w, &body, &[], 0);
            assert!(final_point.destination.is_none());
            assert!(final_point.drive.vel < speed, "the final point must still brake");
        }
    }

    #[test]
    fn disabled_or_destroyed_neighbours_keep_their_static_navigation_obstacle() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1024, 192, 1024, 65536, Box::new(Flat));
        let mut unit = super::super::RangeUnit::of_kind(RangeUnitKind::Commander, [300, 16, 512]);
        unit.motion.queue_move(&w, [800, 512]);
        assert!(Obstacle::of_unit(&unit).moving);
        unit.status.engine = false;
        assert!(!Obstacle::of_unit(&unit).moving, "immobile unit still treated as moving traffic");
        unit.status.engine = true; unit.status.alive = false;
        assert!(!Obstacle::of_unit(&unit).moving, "wreck still treated as moving traffic");
    }

    #[test]
    fn biped_steps_sideways_immediately_without_waiting_for_a_pivot() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(2048, 768, 2048, 65536, Box::new(Flat));
        for kind in [RangeUnitKind::Commander, RangeUnitKind::Walker04] {
            for offset in [[0, 240], [0, -240], [-240, 0], [160, 160]] {
                let unit = super::super::RangeUnit::of_kind(kind, [800, 16, 800]);
                let mut m = unit.motion.clone();
                let goal = [800 + offset[0], 800 + offset[1]];
                m.queue_move(&w, goal); m.allow_start(false);
                for tick in 0..4 { step(&mut m, &w, &unit.body, &[], tick); }
                let progress = m.pos[0].sub(Fx::from_int(800)).mul(Fx::from_int(offset[0]))
                    .add(m.pos[2].sub(Fx::from_int(800)).mul(Fx::from_int(offset[1])));
                assert!(progress > Fx::ZERO, "{kind:?} cannot step toward {offset:?}: {:?}", m.pos);
                assert!(m.drive.vel <= Fx::from_int(m.speed));
            }
        }
    }

    #[test]
    fn commander_side_and_back_orders_keep_feet_reachable_and_on_their_own_sides() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1024, 192, 1024, 65536, Box::new(Flat));
        let body = voxel::unit::commander();
        for goal in [[512, 800], [512, 240], [240, 512]] {
            let mut m = Motion::new([512, 16, 512], RangeUnitKind::Commander, &body);
            m.queue_move(&w, goal); m.allow_start(false);
            for tick in 0..140 {
                step(&mut m, &w, &body, &[], tick);
                let root = m.frame(&body);
                for (i, (rig, foot)) in m.rigs().iter().zip(&m.feet).enumerate() {
                    if let Some(contact) = foot.contact {
                        let d = contact.pos.sub(root.base);
                        let local = V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
                        assert!(local.z.mul(rig.ankle.z) >= Fx::ZERO,
                            "leg {i} crossed at {tick}, goal {goal:?}");
                        let error = rig.solve(local).ankle.sub(local).len_sq().sqrt();
                        assert!(error <= Fx::ONE, "leg {i} unreachable by {error:?} at {tick}, goal {goal:?}");
                    }
                }
            }
            let velocity = m.velocity();
            let delta = [Fx::from_int(goal[0]).sub(m.pos[0]), Fx::from_int(goal[1]).sub(m.pos[2])];
            assert!(velocity.x.mul(delta[0]).add(velocity.z.mul(delta[1])) >= Fx::ZERO,
                "combat lead uses torso orientation instead of walking direction");
        }
    }

    #[test]
    fn an_overlapping_hull_can_slide_out_but_not_deeper_through_its_neighbour() {
        let previous = Obstacle { height: Fx::ZERO, moving: false, pos: [Fx::ZERO; 3], head: 0, half: [Fx::from_int(10); 2], ..Obstacle::default() };
        let neighbour = Obstacle { height: Fx::ZERO, moving: false, pos: [Fx::from_int(15), Fx::ZERO, Fx::from_int(5)], ..previous };
        let escaping = Obstacle { height: Fx::ZERO, moving: false, pos: [Fx::ZERO, Fx::ZERO, Fx::from_int(-1)], ..previous };
        assert!(!hull_contact_blocks(&previous, &escaping, &neighbour), "tangential escape refused");
        let entering = Obstacle { height: Fx::ZERO, moving: false, pos: [Fx::ZERO, Fx::ZERO, Fx::ONE], ..previous };
        assert!(hull_contact_blocks(&previous, &entering, &neighbour));
    }

    #[test]
    fn biped_leaves_a_building_side_without_waiting_for_room_to_rotate() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(2048, 768, 2048, 65536, Box::new(Flat));
        for kind in [RangeUnitKind::Commander, RangeUnitKind::Walker04] {
            let unit = super::super::RangeUnit::of_kind(kind, [800, 16, 800]);
            let mut m = unit.motion.clone();
            let own = Obstacle::of(&m, &unit.body);
            let building = Obstacle { height: Fx::ZERO, moving: false, pos: [Fx::from_int(800), Fx::from_int(16),
                Fx::from_int(800).sub(own.half[1]).sub(Fx::from_int(40)).add(Fx::from_int(3))],
                head: 0, half: [Fx::from_int(200), Fx::from_int(40)], ..Obstacle::default() };
            m.queue_move(&w, [800, 1100]); m.allow_start(false);
            for tick in 0..90 {
                step(&mut m, &w, &unit.body, &[building], tick);
                assert!(Obstacle::of(&m, &unit.body).penetration(&building) <= HULL_CONTACT_SLOP);
            }
            assert!(m.pos[2] > Fx::from_int(820), "{kind:?} blocked by its turn beside a building: {:?}", m.pos);
        }
    }

    #[test]
    fn height_separated_hulls_do_not_block_ground_motion() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1536, 1024, 1536, 65536, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Commander, RangeUnitKind::Crawler] {
            let unit = super::super::RangeUnit::of_kind(kind, [300, 16, 700]);
            let mut drone = super::super::RangeUnit::of_kind(RangeUnitKind::SkobaDrone, [380, 700, 700]);
            drone.motion.queue_move(&w, [900, 700]);
            drone.motion.path = vec![[900, 700]]; drone.motion.drive.vel = Fx::ONE;
            let upper = Obstacle::of_unit(&drone);
            let mut lower = upper; lower.pos[1] = Fx::from_int(16);
            let mut m = unit.motion;
            m.blocked_ticks = m.navigation.recovery_ticks;
            let from = [m.pos[0], m.pos[2]];
            assert!(m.local_blockers(from, m.shape(&unit.body), &[upper]).is_empty());
            assert!(!m.local_blockers(from, m.shape(&unit.body), &[lower]).is_empty());
            let mut beneath = Obstacle::of(&m, &unit.body); beneath.pos[0] = upper.pos[0];
            assert_eq!(beneath.penetration(&upper), Fx::ZERO);
            assert!(beneath.penetration(&lower) > HULL_CONTACT_SLOP);
            m.blocked_ticks = 0;
            assert!(m.move_to(&w, [1000, 700], &unit.body, &[upper], &nav::vehicle::Rubble::new()));
            let traffic = [Traffic::of(&m, &unit.body, true), Traffic::of(&drone.motion, &drone.body, true)];
            assert!(m.traffic_hint(&unit.body, 0, &traffic, crate::mobility::Mobility::intact(true))
                .is_none_or(|hint| hint.speed == Fx::from_int(m.speed)));
            for tick in 0..1000 {
                step(&mut m, &w, &unit.body, &[upper], tick);
                assert!(!m.blocked, "{kind:?} hit the shadow of an elevated drone");
                if m.destination.is_none() { break; }
            }
            assert!(m.destination.is_none(), "{kind:?} failed to pass underneath a drone");
        }
    }

    #[test]
    fn short_orders_beside_a_wall_start_without_waiting_for_a_pivot() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(2048, 768, 2048, 65536, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        for kind in [RangeUnitKind::Commander, RangeUnitKind::Walker04, RangeUnitKind::Crawler, RangeUnitKind::Tank] {
            for heading in [0, angle::FULL / 2] {
                let unit = super::super::RangeUnit::of_kind(kind, [900, 16, 900]);
                let mut m = unit.motion;
                m.drive.head = heading;
                let own = Obstacle::of(&m, &unit.body);
                let wall = Obstacle { height: Fx::ZERO, moving: false,
                    pos: [Fx::from_int(900), Fx::from_int(16),
                        Fx::from_int(900).add(own.half[1]).add(Fx::from_int(40)).sub(Fx::from_int(3))],
                    head: 0, half: [Fx::from_int(240), Fx::from_int(40)], ..Obstacle::default() };
                let goal = [860, 900];
                assert!(m.queue_move(&w, goal));
                m.allow_start(false);
                for tick in 0..4 { step(&mut m, &w, &unit.body, &[wall], tick); }
                assert!(m.pos[0] < Fx::from_int(900), "{kind:?}, heading {heading}: did not start beside wall: {:?}", m.pos);
                let mut restored = None;
                for tick in 4..1200 {
                    m.allow_start(true);
                    step(&mut m, &w, &unit.body, &[wall], tick);
                    assert!(Obstacle::of(&m, &unit.body).penetration(&wall) <= HULL_CONTACT_SLOP);
                    if let Some(copy) = restored.as_mut() {
                        let copy: &mut Motion = copy;
                        copy.allow_start(true);
                        step(copy, &w, &unit.body, &[wall], tick);
                        assert_eq!(motion_bytes(&m), motion_bytes(copy));
                    } else if tick == 8 {
                        let mut copy = m.clone();
                        assert!(copy.load(&mut Scan::new(&motion_bytes(&m))));
                        restored = Some(copy);
                    }
                    if m.destination.is_none() { break; }
                }
                assert!(m.destination.is_none(), "{kind:?}, heading {heading}: short order stalled at {:?}", m.pos);
            }
        }
    }

    #[test]
    fn short_reverse_lane_refuses_terrain_rubble_and_parked_hulls() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let mut w = World::new(2048, 192, 2048, 65536, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        let unit = super::super::RangeUnit::of_kind(RangeUnitKind::Crawler, [900, 16, 900]);
        let half = unit.motion.shape(&unit.body).half[0];
        let goal = [900 - half * 2, 900];
        let rubble = nav::vehicle::Rubble::new();
        let mut motion = unit.motion.clone();
        assert!(motion.flat_reverse_path(&w, goal, &unit.body, &[], &rubble));
        let mut parallel = unit.motion.clone();
        parallel.pos[2] = parallel.pos[2].add(Fx::from_ratio(1, i32::MAX));
        let side_wall = Obstacle { height: Fx::ZERO, moving: false, head: 0,
            pos: [Fx::from_int(900), Fx::from_int(16),
                Fx::from_int(900 + parallel.shape(&unit.body).half[1] + 40 - 3)],
            half: [Fx::from_int(240), Fx::from_int(40)], ..Obstacle::default() };
        assert!(parallel.flat_reverse_path(&w, goal, &unit.body, &[side_wall], &rubble),
            "nearly parallel rear lane lost fixed-point precision");
        for head in [0, angle::FULL / 8, angle::FULL / 4] {
            let parked = Obstacle { height: Fx::ZERO, moving: false, head,
                pos: [Fx::from_int(900 - half - 20), Fx::from_int(16), Fx::from_int(900)],
                half: [Fx::from_int(8); 2], ..Obstacle::default() };
            assert!(!unit.motion.clone().flat_reverse_path(&w, goal, &unit.body, &[parked], &rubble),
                "rear lane crossed a parked hull at heading {head}");
        }
        let mut rubble = rubble;
        rubble.insert([900 - half - 1, 900], 32);
        assert!(!unit.motion.clone().flat_reverse_path(&w, goal, &unit.body, &[], &rubble));
        w.queue_edit(voxel::Edit::put((900 - half - 1) as u32, 16, 900, 2)); w.flush();
        assert!(!unit.motion.clone().flat_reverse_path(&w, goal, &unit.body, &[], &nav::vehicle::Rubble::new()));
    }

    #[test]
    fn short_reverse_changes_gear_through_rest_and_checks_a_fresh_blocker() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(2048, 192, 2048, 65536, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        let unit = super::super::RangeUnit::of_kind(RangeUnitKind::Tank, [900, 16, 900]);
        let mut m = unit.motion.clone();
        let half = m.shape(&unit.body).half[0];
        m.drive.vel = Fx::from_int(m.speed / 2);
        m.queue_move(&w, [900 - half, 900]);
        let mut stopped = false;
        for tick in 0..200 {
            let old = m.drive.vel;
            step(&mut m, &w, &unit.body, &[], tick);
            stopped |= m.drive.vel == Fx::ZERO;
            if m.drive.vel < Fx::ZERO {
                assert!(stopped && old == Fx::ZERO, "reverse skipped braking to rest");
                break;
            }
        }
        assert!(m.drive.vel < Fx::ZERO && m.drive.head == 0);
        let parked = Obstacle { height: Fx::ZERO, moving: false, head: 0,
            pos: [m.pos[0].sub(Fx::from_int(half + 12)), Fx::from_int(16), m.pos[2]],
            half: [Fx::from_int(8); 2], ..Obstacle::default() };
        let mut refused = false;
        for tick in 200..300 {
            m.allow_start(false);
            step(&mut m, &w, &unit.body, &[parked], tick);
            refused |= m.blocked;
            assert!(Obstacle::of(&m, &unit.body).penetration(&parked) <= HULL_CONTACT_SLOP);
        }
        assert!(refused, "rear lane ignored a newly arrived hull: pos {:?}, goal {:?}", m.pos, m.destination);
    }

    #[test]
    fn ground_units_start_then_detour_a_blocking_building() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1400, 256, 1400, 65536, Box::new(Flat));
        w.prepare_navigation([4, 5]);
        for kind in [RangeUnitKind::Commander, RangeUnitKind::Crawler, RangeUnitKind::Tank,
            RangeUnitKind::Strider, RangeUnitKind::Spider, RangeUnitKind::Walker04,
            RangeUnitKind::Artillery, RangeUnitKind::ArtilleryT2, RangeUnitKind::LightningTank,
            RangeUnitKind::EidolonTank] {
            let unit = super::super::RangeUnit::of_kind(kind, [300, 16, 700]);
            let mut m = unit.motion.clone();
            let building = Obstacle { height: Fx::ZERO, moving: false, pos: [Fx::from_int(600), Fx::from_int(16), Fx::from_int(700)],
                head: 0, half: [Fx::from_int(45), Fx::from_int(90)], ..Obstacle::default() };
            m.queue_move(&w, [1000, 700]);
            // A valid replacement must supersede the old contact's recovery
            // timer instead of backing away again after finding this route.
            m.blocked = true; m.blocked_ticks = m.navigation.recovery_ticks;
            m.escape = 2;
            let mut restored = None;
            let mut first_motion = None;
            let mut bypassed = false;
            for tick in 0..1800 {
                step(&mut m, &w, &unit.body, &[building], tick);
                bypassed |= m.pos[2].sub(Fx::from_int(700)).abs() > Fx::from_int(90);
                if m.pos[0] > Fx::from_int(300) { first_motion.get_or_insert(tick); }
                assert!(Obstacle::of(&m, &unit.body).penetration(&building) <= HULL_CONTACT_SLOP,
                    "{kind:?} entered the building at {tick}");
                if let Some(copy) = restored.as_mut() {
                    step(copy, &w, &unit.body, &[building], tick);
                    assert_eq!(motion_bytes(&m), motion_bytes(copy), "{kind:?} diverged at {tick}");
                } else if tick == 20 {
                    let mut copy = unit.motion.clone();
                    assert!(copy.load(&mut Scan::new(&motion_bytes(&m))));
                    restored = Some(copy);
                }
                if m.destination.is_none() { break; }
            }
            assert!(first_motion.is_some_and(|tick| tick <= 1), "{kind:?} delayed startup: {first_motion:?}");
            assert!(m.destination.is_none(), "{kind:?} never passed building: {:?}, blocked {}, path {:?}", m.pos, m.blocked, m.path);
            assert!(restored.is_some() && bypassed, "{kind:?} did not exercise a saved detour: {:?}", m.pos);
        }
    }

    #[test]
    fn commander_can_stop_and_restart_without_foot_teleportation() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1024, 192, 1024, 65536, Box::new(Flat));
        let body = voxel::unit::commander();
        let mut m = Motion::new([400, 16, 512], RangeUnitKind::Commander, &body);
        m.enabled = true; m.pilot = Some([1, 0]);
        let mut tick = 0;
        while tick < 150 {
            step(&mut m, &w, &body, &[], tick); tick += 1;
            if m.feet.iter().any(|f| !f.planted()) { break; }
        }
        assert!(m.feet.iter().any(|f| !f.planted()), "fixture did not start a step");
        m.pilot = Some([0, 0]);
        for _ in 0..100 { step(&mut m, &w, &body, &[], tick); tick += 1; }
        assert!(m.feet.iter().all(|f| f.planted()), "feet did not settle: {:?}, velocity {:?}, phase {}", m.feet, m.drive.vel, m.phase);
        let mut previous: Vec<_> = m.feet.iter().map(|f| f.contact.unwrap().pos).collect();
        m.pilot = Some([1, 0]);
        for resumed_tick in 0..100 {
            step(&mut m, &w, &body, &[], tick); tick += 1;
            for (i, foot) in m.feet.iter().enumerate() {
                let p = foot.contact.unwrap().pos;
                let d = p.sub(previous[i]).len_sq().sqrt();
                // The powered swing can cover over 30 cm per tick at full speed;
                // its first tick after a stop must remain much gentler.
                if resumed_tick < 5 {
                    assert!(d <= Fx::from_int(3), "foot {i} jumped by {d:?} at tick {tick}");
                }
                previous[i] = p;
            }
        }
    }

    #[test]
    fn commander_pivot_keeps_planted_feet_from_sliding_abruptly() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1024, 192, 1024, 65536, Box::new(Flat));
        let body = voxel::unit::commander();
        let mut m = Motion::new([512, 16, 512], RangeUnitKind::Commander, &body);
        m.enabled = true; m.pilot = Some([0, 1]);
        let mut previous = [None; 2];
        let mut largest = Fx::ZERO;
        for tick in 0..160 {
            step(&mut m, &w, &body, &[], tick);
            for (i, foot) in m.feet.iter().enumerate() {
                let current = foot.planted().then(|| foot.contact.map(|c| c.pos)).flatten();
                if let (Some(old), Some(now)) = (previous[i], current) {
                    let d = now.sub(old);
                    let slide = d.x.mul(d.x).add(d.z.mul(d.z)).sqrt();
                    largest = largest.max(slide);
                }
                previous[i] = current;
            }
        }
        assert!(largest <= Fx::from_ratio(3, 20), "planted foot slid by {largest:?} world cells in one tick");
    }

    #[test]
    fn commander_turns_and_walks_without_crossing_its_legs() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        let w = World::new(1024, 192, 1024, 65536, Box::new(Flat));
        for (throttle, turn) in [(0, -1), (0, 1), (1, -1), (1, 1), (-1, 1), (1, 0)] {
            let mut unit = super::super::RangeUnit::of_kind(RangeUnitKind::Commander, [512, 16, 512]);
            let body = unit.body.clone();
            unit.motion.enabled = true;
            unit.motion.pilot = Some([throttle, turn]);
            let mut rotated = 0i32;
            let mut last = unit.motion.drive.head;
            let mut replay: Option<Motion> = None;
            for tick in 0..600 {
                step(&mut unit.motion, &w, &body, &[], tick);
                if let Some(saved) = &mut replay {
                    step(saved, &w, &body, &[], tick);
                    assert_eq!(motion_bytes(&unit.motion), motion_bytes(saved), "restored turn diverged at {tick}");
                }
                if tick == 20 && throttle == 0 && turn == 1 {
                    let bytes = motion_bytes(&unit.motion);
                    let mut saved = Motion::new([512, 16, 512], RangeUnitKind::Commander, &body);
                    assert!(saved.load(&mut Scan::new(&bytes)));
                    saved.pilot = Some([throttle, turn]);
                    replay = Some(saved);
                }
                let head = unit.motion.drive.head;
                rotated += angle::diff(head, last).abs();
                last = head;
                unit.update_pose(head);
                let root = unit.motion.frame(&body);
                for (i, (rig, foot)) in unit.motion.rigs().iter().zip(&unit.motion.feet).enumerate() {
                    let Some(c) = foot.contact else { continue };
                    let side = c.pos.sub(root.base).dot(root.z);
                    let signed = side.mul(Fx::from_int(if rig.ankle.z < Fx::ZERO { -1 } else { 1 }));
                    assert!(signed >= rig.ankle.z.abs().mul(Fx::from_ratio(119, 100)), "foot crossed the centre at tick {tick}, leg {i}: {signed:?}");
                    assert!(angle::diff(c.head, head).abs() <= angle::FULL / 24 + 1, "foot twisted at {tick}");
                    let d = c.pos.sub(root.base);
                    let local = V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
                    let solved = rig.solve(local);
                    assert!(solved.ankle.z.mul(Fx::from_int(if rig.ankle.z < Fx::ZERO { -1 } else { 1 })) > rig.hip.z.abs().mul(Fx::from_ratio(8, 10)), "IK pulled ankle into other leg at {tick}: {solved:?}");
                }
                // Compare actual occupied foot, shin and thigh voxels of
                // opposite legs along the turn (the attached joints within
                // one leg are intentionally connected).
                if tick % 12 == 0 {
                    for a in 0..5 {
                        for b in 5..10 {
                            let left = &body.segments[a].body;
                            let right = &body.segments[b].body;
                            for z in 0..usize::from(left.vol.nz) {
                                for y in 0..usize::from(left.vol.ny) {
                                    for x in 0..usize::from(left.vol.nx) {
                                        if !left.vol.get(x,y,z) { continue; }
                                        let p = unit.seg_frames[a].world([x,y,z].map(|v| Fx::from_int(v as i32).add(Fx::from_ratio(1,2))));
                                        let cell = [p.x,p.y,p.z].map(Fx::to_int_trunc);
                                        if let Some(q) = super::super::local_in(right, cell, &unit.seg_frames[b]) {
                                            assert!(!right.vol.get(q[0],q[1],q[2]),
                                                "opposite leg parts {a}/{b} overlap: throttle {throttle}, turn {turn}, tick {tick}, point {cell:?}");
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if turn == 0 && tick >= 120 { break; }
                if turn != 0 && rotated >= angle::HALF {
                    assert!(tick < 360, "half-turn too slow: {tick} ticks, throttle {throttle}, turn {turn}");
                    break;
                }
            }
            if turn != 0 { assert!(rotated >= angle::HALF, "commander did not complete a half-turn: {rotated}"); }
            else { assert!(unit.motion.pos[0] != Fx::from_int(512) || unit.motion.pos[2] != Fx::from_int(512), "commander did not walk"); }
        }
    }

    #[test]
    fn foot_column_reuse_matches_fresh_queries_through_edits_and_restore() {
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 { u16::from(y < 16) }
        }
        for kind in [RangeUnitKind::Commander, RangeUnitKind::Walker04,
            RangeUnitKind::Strider, RangeUnitKind::Spider] {
            let mut w = World::new(1536, 512, 1536, 65536, Box::new(Flat));
            w.prepare_navigation([4, 5]);
            let unit = super::super::RangeUnit::of_kind(kind, [768, 16, 768]);
            let b = &unit.body;
            let mut cached = unit.motion.clone();
            cached.enabled = true; cached.pilot = Some([1, 0]);
            let mut fresh = cached.clone();
            let mut restored = None;
            let mut rubble = nav::vehicle::Rubble::new();
            let mut patch = Vec::new();
            for tick in 0..150 {
                let mut changed = nav::vehicle::Changed::default();
                if tick == 25 {
                    let foot = cached.feet[0].contact.unwrap();
                    let at = [foot.pos.x.to_int_trunc(), foot.pos.z.to_int_trunc()];
                    for z in at[1]-4..=at[1]+4 { for x in at[0]-4..=at[0]+4 {
                        rubble.insert([x, z], 20); changed.column(x,z); patch.push([x,z]);
                    } }
                }
                if tick == 50 {
                    rubble = nav::vehicle::Rubble::new();
                    for &[x,z] in &patch {
                        w.queue_dig(x as u32, 15, z as u32); changed.column(x,z);
                    }
                    w.flush();
                }
                let pilot = if tick < 40 { [1,0] } else if tick < 80 { [0,1] }
                    else if tick < 110 { [-1,0] } else { [0,0] };
                cached.pilot = Some(pilot); fresh.pilot = Some(pilot);
                fresh.terrain_columns = Default::default();
                let response = crate::mobility::Mobility::intact(true);
                cached.step(&w,b,true,true,response,&[],tick,98,&rubble,&changed);
                fresh.step(&w,b,true,true,response,&[],tick,98,&rubble,&changed);
                assert_eq!(motion_bytes(&cached), motion_bytes(&fresh), "cached feet {kind:?}, tick {tick}");
                if let Some(copy) = restored.as_mut() {
                    let copy: &mut Motion = copy;
                    copy.pilot = Some(pilot);
                    copy.step(&w,b,true,true,response,&[],tick,98,&rubble,&changed);
                    assert_eq!(motion_bytes(&cached), motion_bytes(copy), "restored feet {kind:?}, tick {tick}");
                } else if tick == 75 {
                    let bytes = motion_bytes(&cached);
                    let mut copy = Motion::new([768,16,768],kind,b);
                    assert!(copy.load(&mut Scan::new(&bytes))); restored = Some(copy);
                }
            }
        }
    }


    #[test]
    fn cut_feet_preserves_column_ceiling_for_air_in_yielding_set() {
        struct Ground;
        impl voxel::Generator for Ground {
            fn material(&self,_:u32,y:u32,_:u32)->u16 {u16::from(y<31)}
        }
        let w=World::new(256,64,256,4096,Box::new(Ground));
        let body=voxel::unit::spider();let rubble=nav::vehicle::Rubble::new();
        let mut m=Motion::new([128,31,128],RangeUnitKind::Spider,&body);
        m.passive(&w,&rubble,&body,98,crate::mobility::Mobility::intact(true),&[]);
        m.yielding=vec![voxel::store::AIR];m.cut_limit=usize::MAX;
        m.legacy_cut_feet18(&w,&body);let expected=m.cut.clone();
        assert!(expected.is_empty(),"original ceiling excludes air above bare ground");
        m.cut_feet(&w,&body);
        assert_eq!(m.cut.len(),expected.len(),"AIR membership must preserve the original ceiling domain");
        assert_eq!(m.cut,expected);
    }

    #[test]
    fn cut_feet_preserves_column_ceiling_on_edge_only_canopy() {
        struct Ground;
        impl voxel::Generator for Ground {
            fn material(&self,_:u32,y:u32,_:u32)->u16 {u16::from(y<31)}
        }
        let mut w=World::new(256,64,256,4096,Box::new(Ground));
        let body=voxel::unit::spider();let rubble=nav::vehicle::Rubble::new();
        let mut m=Motion::new([128,31,128],RangeUnitKind::Spider,&body);m.drive.head=733;
        m.passive(&w,&rubble,&body,98,crate::mobility::Mobility::intact(true),&[]);
        let root=m.frame(&body);let mut frames=crate::damage::segment_frames(&root,&body,m.drive.head,m.drive.head);
        let mut edge_cells=[None,None];
        for (leg,rig) in m.rigs.iter().enumerate() {
            let part=rig.foot.unwrap();crate::gait::leg_frames(rig,&root,m.feet[leg].contact.as_ref().unwrap(),&mut frames);
            let foot=&body.segments[part].body;let frame=&frames[part];
            let dims=[foot.vol.nx,foot.vol.ny,foot.vol.nz].map(i32::from);
            let mut lo=[i32::MAX;3];let mut hi=[i32::MIN;3];
            for corner in 0..8 {
                let at=frame.world([0,1,2].map(|a|Fx::from_int(if corner&(1<<a)==0 {0}else{dims[a]})));
                for (a,v) in [at.x,at.y,at.z].into_iter().enumerate() {lo[a]=lo[a].min(v.to_int_trunc());hi[a]=hi[a].max(v.to_int_trunc());}
            }
            for z in lo[2].max(1)..=hi[2].min(254) {for x in lo[0].max(1)..=hi[0].min(254) {
                for y in lo[1].max(31)..=hi[1].min(62) {
                    let local=frame.local(V3::new(Fx::from_int(x).add(Fx::from_ratio(1,2)),Fx::from_int(y).add(Fx::from_ratio(1,2)),Fx::from_int(z).add(Fx::from_ratio(1,2))));
                    if !(0..3).all(|a|local[a]>=Fx::ZERO && local[a]<Fx::from_int(dims[a])) {continue;}
                    let q=local.map(|v|v.to_int_trunc()as usize);if !foot.vol.get(q[0],q[1],q[2]) {continue;}
                    for (slot,a) in [0usize,2].into_iter().enumerate() {
                        if [x,y,z][a]==hi[a] {edge_cells[slot].get_or_insert((leg,[x as u32,y as u32,z as u32]));}
                    }
                }
            }}
        }
        for (axis,pick) in edge_cells.into_iter().enumerate() {
            let (leg,cell)=pick.expect("rotated real Spider sole must occupy its inclusive edge column");
            m.legs_lost.fill(true);m.legs_lost[leg]=false;m.cut_limit=usize::MAX;m.yielding=vec![4];
            w.queue_edit(voxel::Edit::put(cell[0],cell[1],cell[2],4));w.flush();
            m.legacy_cut_feet18(&w,&body);let expected=m.cut.clone();assert_eq!(expected,vec![cell],"axis={axis}");
            m.cut_feet(&w,&body);assert_eq!(m.cut,expected,"canopy only in inclusive foot edge axis={axis}");
            w.queue_dig(cell[0],cell[1],cell[2]);w.flush();
            m.cut_feet(&w,&body);assert!(m.cut.is_empty());
        }
    }

    #[test]
    fn feet_scratch_preserves_inline_spill_and_owned_clones() {
        for n in [0,1,2,4,8,9,256,257] {
            let src:Vec<_>=(0..n).map(|i| {let mut f=crate::gait::Foot::default();f.contact=Some(crate::gait::Contact {pos:V3::new(Fx::from_int(i),Fx::ZERO,Fx::ONE),head:i,normal:V3::UP});f}).collect();
            let mut copy=FeetScratch::from_slice(&src);assert_eq!(copy.len(),src.len());
            for (a,z) in copy.iter().zip(&src) {let mut ab=Blob::new();let mut zb=Blob::new();a.save(&mut ab);z.save(&mut zb);assert_eq!(ab.v,zb.v);}
            if n>0 {copy[0].contact=None;assert!(src[0].contact.is_some());}
        }
    }

    #[test]
    fn sorted_motor_fallbacks_and_lazy_relief_match_traced_selection_bit_for_bit() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        struct Cliff;
        impl voxel::Generator for Cliff {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                let h = if x > 268 { 2 } else if (x + z) % 7 == 0 { 18 } else { 16 };
                u16::from(y < h)
            }
        }
        let w = World::new(512, 64, 512, 4096, Box::new(Cliff));
        let body = voxel::unit::spider();
        let rubble = nav::vehicle::Rubble::new();
        let quiet = nav::vehicle::Changed::default();
        let mut untraced = Motion::new([252, 16, 256], RangeUnitKind::Spider, &body);
        let mut traced = Motion::new([252, 16, 256], RangeUnitKind::Spider, &body);
        untraced.enabled = true;
        traced.enabled = true;
        traced.anchor_trace = Some(Box::default());
        let response = crate::mobility::Mobility::intact(true);
        for tick in 0..90 {
            let pilot = if tick < 55 { [1, 0] } else { [0, 1] };
            untraced.pilot = Some(pilot);
            traced.pilot = Some(pilot);
            if let Some(t) = traced.anchor_trace.as_deref_mut() {
                t.clear();
            }
            untraced.step(&w, &body, true, true, response, &[], tick, 98, &rubble, &quiet);
            untraced.finish_feet(&w, &rubble, &body);
            traced.step(&w, &body, true, true, response, &[], tick, 98, &rubble, &quiet);
            traced.finish_feet(&w, &rubble, &body);
            assert_eq!(
                motion_bytes(&untraced),
                motion_bytes(&traced),
                "sorted fallback diverged from traced selection at tick {tick}"
            );
        }

        // Verify lazy terrain_relief never queries sole floor probes when
        // healthy support count stays strictly above minimum (> 4).
        struct Flat16;
        impl voxel::Generator for Flat16 {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 {
                u16::from(y < 16)
            }
        }
        let flat_w = World::new(256, 48, 256, 4096, Box::new(Flat16));
        let mut calm = Motion::new([128, 16, 128], RangeUnitKind::Spider, &body);
        calm.enabled = false;
        calm.passive(&flat_w, &rubble, &body, 98, response, &[]);
        let ground = std::cell::RefCell::new(nav::vehicle::Probe::new(&flat_w).with_rubble(&rubble));
        let root = calm.frame(&body);
        let base_gait = crate::gait::Gait::of(calm.chassis.gait.as_ref().unwrap());
        let gait = crate::gait::Gait { duty: Fx::ONE, ..base_gait };
        let mut feet = calm.feet.clone();
        for f in &mut feet {
            f.support.readiness = crate::gait::Readiness::Ready;
        }
        // Force leg 0 into swing near touchdown with Rejected readiness while legs 1..8 rest neutrally Ready.
        let stance0 = crate::gait::Stance {
            grounded: true,
            root: &root,
            head: calm.drive.head,
            phase: 0,
            lift_scale: Fx::ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: Fx::from_ratio(9, 40),
            gait: &base_gait,
            floor: &|_, _| Fx::from_int(16),
        };
        let leg0_pos = feet[0].contact.unwrap().pos;
        let planted_floor_calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = planted_floor_calls.clone();
        let floor = move |x: Fx, z: Fx| {
            if x.sub(leg0_pos.x).abs() > Fx::from_int(16) || z.sub(leg0_pos.z).abs() > Fx::from_int(16) {
                calls_ref.fetch_add(1, Ordering::Relaxed);
            }
            Fx::from_int(16)
        };
        let _ = feet[0].step_supported(&calm.rigs[0], &stance0, true, true, true);
        let _ = feet[0].step_supported(&calm.rigs[0], &stance0, false, false, true);
        feet[0].support.readiness = crate::gait::Readiness::Rejected;
        planted_floor_calls.store(0, Ordering::Relaxed);
        let stance = crate::gait::Stance {
            grounded: true,
            root: &root,
            head: calm.drive.head,
            phase: 0,
            lift_scale: Fx::ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: Fx::from_ratio(1, 2),
            gait: &gait,
            floor: &floor,
        };
        Motion::advance_walking_feet_memo(
            &calm.rigs,
            &mut feet,
            &calm.legs_lost,
            &calm.legs_buckled,
            &stance,
            calm.leg_side_guard,
            50,
            true,
            true,
            Motion::walking_spread(&root),
            calm.fold_milli,
            false,
            None,
            &ground,
            calm.terrain_capability(),
            None,
        );
        assert_eq!(
            planted_floor_calls.load(Ordering::Relaxed),
            0,
            "planted legs 1..8 must receive zero terrain_relief floor probes when supports > 4"
        );
    }

    #[test]
    fn cut_feet_skips_bare_ground_material_reads_and_matches_naive_bush_oracle() {
        use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
        struct PostInitCount {
            armed: Arc<AtomicBool>,
            reads: Arc<AtomicUsize>,
        }
        impl voxel::Generator for PostInitCount {
            fn material(&self, _: u32, y: u32, _: u32) -> u16 {
                if self.armed.load(Ordering::Relaxed) {
                    self.reads.fetch_add(1, Ordering::Relaxed);
                }
                u16::from(y < 31)
            }
            fn column(&self, _: u32, _: u32, y0: u32, out: &mut [u16]) {
                if self.armed.load(Ordering::Relaxed) {
                    self.reads.fetch_add(1, Ordering::Relaxed);
                }
                for (dy, dst) in out.iter_mut().enumerate() {
                    *dst = u16::from((y0 + dy as u32) < 31);
                }
            }
            fn batches_columns(&self) -> bool {
                true
            }
        }
        let armed = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicUsize::new(0));
        let w = World::new(
            256,
            64,
            256,
            4096,
            Box::new(PostInitCount {
                armed: armed.clone(),
                reads: reads.clone(),
            }),
        );
        let body = voxel::unit::spider();
        let rubble = nav::vehicle::Rubble::new();
        let mut m = Motion::new([128, 31, 128], RangeUnitKind::Spider, &body);
        m.drive.head = 733;
        m.enabled = false;
        m.passive(&w, &rubble, &body, 98, crate::mobility::Mobility::intact(true), &[]);
        assert!(m.feet.iter().all(|f| f.contact.is_some()), "all 8 Spider feet must be planted");
        reads.store(0, Ordering::Relaxed);
        armed.store(true, Ordering::Relaxed);
        m.cut_feet(&w, &body);
        assert!(m.cut.is_empty());
        assert_eq!(
            reads.load(Ordering::Relaxed),
            0,
            "bare ground soles must not trigger procedural column/material reads"
        );

        // Verify bush world with single-hit and multi-hit columns + dig/put edits matches naive scan.
        struct BushWorld;
        impl voxel::Generator for BushWorld {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 31 {
                    1
                } else if y < 45 && (x + y + z) % 5 != 0 {
                    4 + (y % 2) as u16
                } else {
                    0
                }
            }
        }
        let mut wb = World::new(256, 64, 256, 4096, Box::new(BushWorld));
        let mut mb = Motion::new([128, 31, 128], RangeUnitKind::Spider, &body);
        mb.drive.head = 733;
        mb.enabled = false;
        mb.passive(&wb, &rubble, &body, 98, crate::mobility::Mobility::intact(true), &[]);
        assert!(!mb.cut.is_empty());
        let first_cut = mb.cut[0];
        wb.queue_edit(voxel::Edit::put(first_cut[0], first_cut[1], first_cut[2], 2));
        if mb.cut.len() > 1 {
            let second_cut = mb.cut[1];
            wb.queue_dig(second_cut[0], second_cut[1], second_cut[2]);
        }
        wb.flush();
        for limit in [0, 1, 5, usize::MAX] {
            mb.cut_limit = limit;
            mb.cut_feet(&wb, &body);
            let root = mb.frame(&body);
            let mut frames = crate::damage::segment_frames(&root, &body, mb.drive.head, mb.drive.head);
            let mut expected_set = std::collections::BTreeSet::new();
            for (leg, rig) in mb.rigs.iter().enumerate() {
                let (Some(part), Some(c)) = (rig.foot, mb.feet[leg].contact.as_ref()) else { continue };
                crate::gait::leg_frames(rig, &root, c, &mut frames);
                let foot = &body.segments[part].body;
                let frame = &frames[part];
                let dims = [foot.vol.nx, foot.vol.ny, foot.vol.nz].map(i32::from);
                for z in 0..wb.nz as i32 {
                    for x in 0..wb.nx as i32 {
                        for y in 0..wb.ny as i32 {
                            let mat = wb.material(x as u32, y as u32, z as u32);
                            if !mb.yielding.contains(&mat) {
                                continue;
                            }
                            let local = frame.local(V3::new(
                                Fx::from_int(x).add(Fx::from_ratio(1, 2)),
                                Fx::from_int(y).add(Fx::from_ratio(1, 2)),
                                Fx::from_int(z).add(Fx::from_ratio(1, 2)),
                            ));
                            if (0..3).all(|a| local[a] >= Fx::ZERO && local[a] < Fx::from_int(dims[a])) {
                                let q = local.map(|v| v.to_int_trunc() as usize);
                                if foot.vol.get(q[0], q[1], q[2]) {
                                    expected_set.insert([x as u32, y as u32, z as u32]);
                                }
                            }
                        }
                    }
                }
            }
            let mut expected_vec: Vec<_> = expected_set.into_iter().collect();
            expected_vec.sort_unstable_by_key(|p| (p[2], p[0], p[1]));
            let mut expected_cut = Vec::new();
            let mut claimed = 0;
            for p in expected_vec {
                if !wb.on_frame(p[0], p[1], p[2]) {
                    if claimed == mb.cut_limit {
                        break;
                    }
                    claimed += 1;
                }
                expected_cut.push(p);
            }
            if limit > 0 {
                assert!(!expected_cut.is_empty());
            }
            assert_eq!(mb.cut, expected_cut, "limit={limit}");
        }
    }

}

#[cfg(test)]
#[path = "range_local_sweep_tests.rs"]
mod local_sweep_tests;

#[cfg(test)]
#[path = "range_contact_motion_tests.rs"]
mod contact_motion_tests;

/// Navigation observers pair each independent leaf by unit and sweep batch.
pub(super) fn sweep_event(batch: usize, begin: bool) -> &'static str {
    const BEGIN: [&str; 4] = [
        "sweep_0_begin",
        "sweep_1_begin",
        "sweep_2_begin",
        "sweep_3_begin",
    ];
    const END: [&str; 4] = ["sweep_0_end", "sweep_1_end", "sweep_2_end", "sweep_3_end"];
    if begin {
        BEGIN[batch]
    } else {
        END[batch]
    }

}

#[cfg(test)]
#[path = "range_crater_route_tests.rs"]
mod crater_route_tests;

#[cfg(test)]
#[path = "range_local_navigation_tests.rs"]
mod local_navigation_tests;

#[cfg(test)]
#[path = "range_tracked_motion_tests.rs"]
mod tracked_motion_tests;

#[cfg(test)]
#[path = "range_terrain_drag_tests.rs"]
mod terrain_drag_tests;


#[cfg(test)]
mod motor_scratch_tests {
    use super::*;

    #[test]
    fn motor_scratch_matches_legacy_memos_and_survives_generation_wrap() {
        let scratch = MotorScratch::default();
        scratch.gen.set(u32::MAX - 1);
        for pass in 0..4u32 {
            scratch.next_pass();
            let legacy_floor = MotorFloorMemo::default();
            let legacy_support = MotorSupportMemo::default();
            for step in 0..320i32 {
                let clean = (step % 3) != 0;
                let x = Fx::from_int(100 + (step % 37)).add(Fx::from_ratio(step % 5, 8));
                let z = Fx::from_int(200 + (step * 7 % 41)).add(Fx::from_ratio(step % 7, 8));
                let expected_h = Fx::from_int(16 + ((step + pass as i32 * 13) % 9));
                let mut calls_new = 0usize;
                let got = scratch.floor_at(x, z, || {
                    calls_new += 1;
                    (expected_h, clean)
                });
                let old = legacy_floor.at_cell(x, z, || (expected_h, clean));
                assert_eq!(got, old);
                assert_eq!(got, expected_h);
                // Immediate repeat must hit cache without invoking reader.
                let got_repeat = scratch.floor_at(x, z, || panic!("unexpected cache miss"));
                assert_eq!(got_repeat, expected_h);
                assert!(calls_new <= 1);

                let pos = [x, z];
                let head = step * 1024;
                let floors = [
                    expected_h,
                    expected_h.add(Fx::ONE),
                    expected_h.sub(Fx::ONE),
                    expected_h.add(Fx::from_int(2)),
                ];
                let s_got = scratch.support_at(pos, head, || floors);
                let s_old = legacy_support.at(pos, head, || floors);
                assert_eq!(s_got, s_old);
                let s_rep = scratch.support_at(pos, head, || panic!("support cache miss"));
                assert_eq!(s_rep, floors);
            }
        }
        // Re-entrant fallback on thread-local borrow must also succeed without panicking.
        let nested = with_motor_scratch(|outer| {
            let a = outer.floor_at(Fx::from_int(12), Fx::from_int(34), || (Fx::from_int(5), true));
            let b = with_motor_scratch(|inner| {
                inner.floor_at(Fx::from_int(12), Fx::from_int(34), || (Fx::from_int(9), true))
            });
            let a_again = outer.floor_at(Fx::from_int(12), Fx::from_int(34), || panic!("outer evicted"));
            (a, b, a_again)
        });
        assert_eq!(nested, (Fx::from_int(5), Fx::from_int(9), Fx::from_int(5)));
    }
}

#[cfg(test)]
mod real_foot_supports_tests {
    use super::*;

    struct FlatFloor;
    impl voxel::Generator for FlatFloor {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            u16::from(y < 16)
        }
        fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<u16> {
            if max[1] <= 16 {
                Some(1)
            } else if min[1] >= 16 {
                Some(0)
            } else {
                None
            }
        }
    }

    #[test]
    fn real_foot_supports_uses_ready_planted_foot_heights_within_limit() {
        let world = World::new(512, 64, 512, 65536, Box::new(FlatFloor));
        let rubble = nav::vehicle::Rubble::new();
        let quiet = nav::vehicle::Changed::default();
        let body = voxel::unit::spider();
        let mut m = Motion::new([256, 16, 256], modding::range::RangeUnitKind::Spider, &body);
        m.step(
            &world,
            &body,
            true,
            true,
            crate::mobility::Mobility::intact(true),
            &[],
            0,
            98,
            &rubble,
            &quiet,
        );
        assert!(m.terrain_capability().real_foot_supports);
        let nominal = crate::ride::supports_of(&m.chassis);
        let floors = [Fx::from_int(16); 4];

        // Plant quadrant-0 feet onto a +0.5 higher ledge, mark others Pending.
        let mut q0_ready = 0;
        for (rig, foot) in m.rigs.iter().zip(&mut m.feet) {
            let bottom = rig
                .sole
                .probes()
                .iter()
                .map(|p| p.y)
                .min()
                .unwrap_or(Fx::ZERO);
            if let Some(c) = foot.contact.as_mut() {
                c.pos.y = if rig.support == 0 {
                    Fx::from_ratio(33, 2).sub(bottom)
                } else {
                    Fx::from_int(20).sub(bottom)
                };
            }
            if rig.support == 0 {
                assert!(foot.planted());
                foot.support.readiness = crate::gait::Readiness::Ready;
                q0_ready += 1;
            } else {
                foot.support.readiness = crate::gait::Readiness::Pending;
            }
        }
        assert!(q0_ready > 0);
        let set = m.leg_supports(&nominal, &floors).expect("spider has all 4 quadrants");
        let (sup, gnd) = set.slices();
        assert_eq!(sup, &nominal);
        assert_eq!(gnd[0], Fx::from_ratio(33, 2));
        assert_eq!(gnd[1], Fx::from_int(16));
        assert_eq!(gnd[2], Fx::from_int(16));
        assert_eq!(gnd[3], Fx::from_int(16));

        // Contact far above nominal floor is clamped to floors[i] + 1.
        for (rig, foot) in m.rigs.iter().zip(&mut m.feet) {
            if rig.support == 0 {
                let bottom = rig
                    .sole
                    .probes()
                    .iter()
                    .map(|p| p.y)
                    .min()
                    .unwrap_or(Fx::ZERO);
                foot.contact.as_mut().unwrap().pos.y = Fx::from_int(22).sub(bottom);
            }
        }
        let clamped = m.leg_supports(&nominal, &floors).unwrap();
        assert_eq!(clamped.slices().1[0], Fx::from_int(17));

        // Biped (2 legs, real_foot_supports: false) always keeps nominal corner floors.
        let c_body = voxel::unit::commander();
        let cm = Motion::new([256, 16, 256], modding::range::RangeUnitKind::Commander, &c_body);
        assert!(!cm.terrain_capability().real_foot_supports);
        let c_set = cm.leg_supports(&nominal, &floors).unwrap();
        assert_eq!(c_set.slices().1, &floors);
    }

    #[test]
    fn strider_keeps_speed_through_straight_intermediate_waypoint() {
        let world = World::new(512, 64, 512, 65536, Box::new(FlatFloor));
        let rubble = nav::vehicle::Rubble::new();
        let quiet = nav::vehicle::Changed::default();
        let body = voxel::unit::strider();
        let mut m = Motion::new([256, 16, 256], modding::range::RangeUnitKind::Strider, &body);
        m.enabled = true;
        m.destination = Some([420, 256]);
        m.path = vec![[300, 256], [420, 256]];
        let mut min_vel_near_wp = Fx::MAX;
        for tick in 0..160 {
            m.allow_start(false);
            m.step(
                &world,
                &body,
                true,
                true,
                crate::mobility::Mobility::intact(true),
                &[],
                tick,
                98,
                &rubble,
                &quiet,
            );
            if m.pos[0] >= Fx::from_int(288) && m.pos[0] <= Fx::from_int(308) {
                min_vel_near_wp = min_vel_near_wp.min(m.drive.vel);
            }
        }
        assert!(
            min_vel_near_wp >= Fx::from_int(m.speed / 2),
            "Strider braked excessively at straight intermediate waypoint: {min_vel_near_wp:?}"
        );
    }

    fn uncached_terrain_changed_reference(
        m: &mut Motion,
        w: &World,
        rubble: &nav::vehicle::Rubble,
        body: &UnitBody,
        tick: u32,
        changed: &nav::vehicle::Changed,
    ) {
        m.prepared_terrain_change = true;
        if changed.is_empty() || !m.enabled || m.destination.is_none() || m.cursor >= m.path.len() {
            return;
        }
        let from = [m.pos[0].to_int_trunc(), m.pos[2].to_int_trunc()];
        let shape = m.shape(body);
        let radius = if m.rigs.is_empty() {
            shape.half[0].max(shape.support[0])
                + shape.half[1].max(shape.support[1])
                + m.navigation.plan_margin
                + 1
        } else {
            shape.support[0].max(shape.support[1])
                + shape.detail_halo()
                + m.navigation.plan_margin
                + 1
        };
        let ground_half = if shape.wide_high_belly() {
            [0, 1].map(|a| shape.support[a] + shape.detail_halo() + 4)
        } else {
            [0, 1].map(|a| shape.half[a].max(shape.support[a]))
        };
        let minimum = if m.leg_side_guard && m.rigs.len() == 2 {
            1
        } else {
            m.rigs.len() * m.terrain_capability().min_support_pct as usize / 100
        };
        let near = if m.rigs.is_empty() {
            Some([0, 1].map(|a| {
                ground_half[a] + m.navigation.fell.radius + nav::vehicle::Changed::page_side()
            }))
        } else if m.has_support_window() && m.feet.iter().filter(|f| f.ready()).count() >= minimum {
            let mut near = [0, 1].map(|a| {
                ground_half[a] + m.navigation.fell.radius + nav::vehicle::Changed::page_side()
            });
            for (rig, foot) in m.rigs.iter().zip(&m.feet) {
                let sole = rig
                    .sole
                    .probes()
                    .iter()
                    .map(|p| p.x.abs().add(p.y.abs()).add(p.z.abs()))
                    .max()
                    .unwrap_or(Fx::ZERO)
                    .to_int_trunc()
                    .saturating_add(1);
                for c in [foot.contact, foot.placement()].into_iter().flatten() {
                    for (a, v) in [c.pos.x, c.pos.z].into_iter().enumerate() {
                        near[a] = near[a].max(
                            v.sub(m.pos[if a == 0 { 0 } else { 2 }])
                                .abs()
                                .to_int_trunc()
                                .saturating_add(sole),
                        );
                    }
                }
            }
            Some(near)
        } else {
            None
        };
        let mut first_touched = None;
        for seg_idx in m.cursor..m.path.len() {
            let seg_to = m.path[seg_idx];
            let seg_from = if seg_idx == m.cursor {
                from
            } else {
                m.path[seg_idx - 1]
            };
            let touched = if seg_idx == m.cursor {
                if let Some(near) = near {
                    changed.touches_segment_beyond(from, seg_to, radius, near)
                } else {
                    changed.touches_segment(from, seg_to, radius)
                }
            } else {
                changed.touches_segment(seg_from, seg_to, radius)
            };
            if touched {
                if !m.rigs.is_empty()
                    && m.uncached_segment_still_passable(
                        w,
                        rubble,
                        shape,
                        seg_from,
                        seg_to,
                        seg_idx == m.cursor,
                    )
                {
                    continue;
                }
                first_touched = Some(seg_idx);
                break;
            }
        }
        let Some(seg_idx) = first_touched else {
            return;
        };
        m.prepared_hunt = false;
        m.unsmoothed_plan = false;
        if seg_idx > m.cursor {
            m.path.truncate(seg_idx);
            m.partial_path = false;
            m.blocked = false;
            m.needs_recovery = false;
            m.dry = false;
            m.next_plan = tick;
            return;
        }
        if !m.rigs.is_empty() {
            let seg_to = m.path[m.cursor];
            if let Some(safe_pt) = m.uncached_safe_segment_prefix(w, rubble, shape, from, seg_to) {
                m.path.clear();
                m.path.push(safe_pt);
                m.cursor = 0;
                m.partial_path = false;
                m.blocked = false;
                m.needs_recovery = false;
                m.dry = false;
                m.next_plan = tick;
                return;
            }
        }
        m.path.clear();
        m.cursor = 0;
        m.partial_path = false;
        m.blocked = false;
        m.needs_recovery = true;
        m.dry = false;
        m.next_plan = tick;
    }

    #[test]
    fn segment_proof_cache_and_fused_prefix_match_uncached_oracle() {
        use modding::range::RangeUnitKind;
        let save_bytes = |m: &Motion| {
            let mut b = fx::blob::Blob::new();
            m.save(&mut b);
            b.v
        };
        for (kind, body) in [
            (RangeUnitKind::Strider, voxel::unit::strider()),
            (RangeUnitKind::Walker04, voxel::unit::walker04()),
            (RangeUnitKind::Spider, voxel::unit::spider()),
            (RangeUnitKind::Commander, voxel::unit::commander()),
        ] {
            let mut w = World::new(1024, 64, 1024, 65536, Box::new(FlatFloor));
            w.prepare_navigation([4, 5]);
            let mut rubble = nav::vehicle::Rubble::new();
            let mut cached = Motion::new([190, 16, 480], kind, &body);
            cached.enabled = true;
            cached.destination = Some([420, 740]);
            cached.path = vec![[380, 480], [500, 480], [640, 480], [640, 660], [420, 740]];
            cached.cursor = 0;
            cached.next_plan = 999;
            let mut oracle = cached.clone();

            // Tick 1: harmless 1-column surface touch strictly on future segments 1 and 2
            // populates `SegmentProofCache` while keeping the entire route intact.
            let mut ch1 = nav::vehicle::Changed::default();
            for x in [452, 576] {
                ch1.column(x, 480);
            }
            cached.terrain_changed_in_world(&w, &rubble, &body, 10, &ch1);
            uncached_terrain_changed_reference(&mut oracle, &w, &rubble, &body, 10, &ch1);
            assert!(!cached.segment_proofs.is_empty(), "{kind:?} should cache future segment proofs");
            assert_eq!(save_bytes(&cached), save_bytes(&oracle), "{kind:?} tick 1");

            // Tick 2: dig a deep crater inside `reach(shape)` of segment 2 (`[500, 480] -> [640, 480]`)
            // (and outside `radius` when `half[1] > radius + 3` so `touches_segment` is false on Tick 2!),
            // then Tick 3 marks the far end of segment 2 so cached poses MUST re-probe dirty steps!
            let shape = cached.shape(&body);
            let seg_radius = shape.support[0].max(shape.support[1])
                + shape.detail_halo()
                + cached.navigation.plan_margin
                + 1;
            let hazard_z = if shape.half[1] > seg_radius + 3 {
                480 + seg_radius + 2
            } else {
                480
            };
            let mut ch2 = nav::vehicle::Changed::default();
            for x in 560..=574 {
                for z in (hazard_z - 5)..=(hazard_z + 5) {
                    for y in 2..16u32 {
                        w.queue_dig(x as u32, y, z as u32);
                    }
                    rubble.insert([x, z], 48);
                    ch2.column(x, z);
                }
            }
            w.flush();
            w.prepare_navigation([4, 5]);
            cached.terrain_changed_in_world(&w, &rubble, &body, 11, &ch2);
            uncached_terrain_changed_reference(&mut oracle, &w, &rubble, &body, 11, &ch2);
            assert_eq!(save_bytes(&cached), save_bytes(&oracle), "{kind:?} tick 2");

            let mut ch3 = nav::vehicle::Changed::default();
            ch3.column(632, 480);
            cached.terrain_changed_in_world(&w, &rubble, &body, 12, &ch3);
            uncached_terrain_changed_reference(&mut oracle, &w, &rubble, &body, 12, &ch3);
            assert!(
                !cached.path.is_empty() && cached.path.len() <= 2,
                "{kind:?} must truncate at blocked future segment: {:?}",
                cached.path
            );
            assert_eq!(save_bytes(&cached), save_bytes(&oracle), "{kind:?} tick 3");

            // Tick 4 (`seg_idx == cursor`, `dist = 100 >= 40`): excavate + heap at `x = 356..370`
            // so `check_current_segment` exercises the fused single-pass `SafePrefix` backoff!
            let mut ch4 = nav::vehicle::Changed::default();
            for x in 356..=370 {
                for z in 468..=492 {
                    for y in 2..16u32 {
                        w.queue_dig(x as u32, y, z as u32);
                    }
                    rubble.insert([x, z], 48);
                    ch4.column(x, z);
                }
            }
            w.flush();
            w.prepare_navigation([4, 5]);
            cached.terrain_changed_in_world(&w, &rubble, &body, 13, &ch4);
            uncached_terrain_changed_reference(&mut oracle, &w, &rubble, &body, 13, &ch4);
            assert_eq!(cached.path.len(), 1, "{kind:?} should retain safe prefix before wall");
            assert!(
                cached.path[0][0] >= 198 && cached.path[0][0] < 356,
                "{kind:?} safe prefix={:?}",
                cached.path
            );
            assert!(!cached.needs_recovery);
            assert_eq!(save_bytes(&cached), save_bytes(&oracle), "{kind:?} tick 4 safe prefix");

            // Tick 5 (`seg_idx == cursor` blocked close to `from` -> `Blocked`, `needs_recovery = true`).
            let mut ch5 = nav::vehicle::Changed::default();
            for x in 190..=206 {
                for z in 468..=492 {
                    for y in 2..16u32 {
                        w.queue_dig(x as u32, y, z as u32);
                    }
                    rubble.insert([x, z], 48);
                    ch5.column(x, z);
                }
            }
            w.flush();
            w.prepare_navigation([4, 5]);
            cached.terrain_changed_in_world(&w, &rubble, &body, 14, &ch5);
            uncached_terrain_changed_reference(&mut oracle, &w, &rubble, &body, 14, &ch5);
            assert!(
                cached.path.is_empty() && cached.needs_recovery,
                "{kind:?} close pit/heap must trigger recovery"
            );
            assert_eq!(save_bytes(&cached), save_bytes(&oracle), "{kind:?} tick 5 blocked");
        }
    }

    #[test]
    fn support_polygon_ignores_lost_and_buckled_ready_feet() {
        let root = crate::damage::Frame {
            base: V3::ZERO,
            x: V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
            y: V3::UP,
            z: V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
            scale: Fx::ONE,
            centre: [Fx::ZERO; 3],
        };
        let contacts = [
            V3::new(Fx::from_int(-32), Fx::ZERO, Fx::from_int(-32)),
            V3::new(Fx::from_int(-32), Fx::ZERO, Fx::from_int(32)),
            V3::new(Fx::from_int(32), Fx::ZERO, Fx::from_int(32)),
            V3::new(Fx::from_int(32), Fx::ZERO, Fx::from_int(-32)),
        ];
        let feet: Vec<_> = contacts
            .into_iter()
            .map(|pos| {
                let mut foot = crate::gait::Foot::default();
                foot.set_ready_for_test(crate::gait::Contact {
                    pos,
                    head: 0,
                    normal: V3::UP,
                });
                foot
            })
            .collect();
        let lost = [false; 4];
        let buckled = [false; 4];
        assert!(Motion::support_triangle(&feet, &lost, &buckled, &root, None));
        for damaged in [lost, buckled] {
            let mut damaged = damaged;
            damaged[3] = true;
            assert!(!Motion::support_triangle(
                &feet, &damaged, &[false; 4], &root, None
            ));
        }
    }

    #[test]
    fn wide_4km_goal_distance_steps_without_overflow_or_false_arrival() {
        use modding::range::RangeUnitKind;
        let w = World::new(1024, 64, 1024, 65536, Box::new(FlatFloor));
        w.prepare_navigation([4, 5]);
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();
        let response = crate::mobility::Mobility::intact(true);
        let far_goal = [40_190, 40_480];

        for (kind, body) in [
            (RangeUnitKind::Tank, voxel::unit::tank()),
            (RangeUnitKind::Walker04, voxel::unit::walker04()),
            (RangeUnitKind::Strider, voxel::unit::strider()),
            (RangeUnitKind::Spider, voxel::unit::spider()),
        ] {
            // 1. Provisional 4 km diagonal step (exercises provisional_clear, arrival, and
            //    omnidirectional_walk aim normalization without narrow Q32.32 overflow).
            let mut m = Motion::new([190, 16, 480], kind, &body);
            m.enabled = true;
            m.may_start = false;
            m.started = true;
            m.next_plan = 999;
            m.destination = Some(far_goal);
            m.step_observed_ground(
                &w,
                &body,
                true,
                true,
                response,
                &[],
                false,
                1,
                98,
                &rubble,
                &changed,
                None,
                |_| {},
            );
            assert_eq!(
                m.destination,
                Some(far_goal),
                "{kind:?} provisional 4 km diagonal must not falsely arrive"
            );

            // 2. Explicit 2-segment 4 km path with active traffic hint (exercises
            //    orbit_passed r_orb check and traffic_advice goal_dist hypot).
            let mut m2 = Motion::new([190, 16, 480], kind, &body);
            m2.enabled = true;
            m2.may_start = false;
            m2.next_plan = 999;
            m2.destination = Some([40_220, 40_480]);
            m2.path = vec![far_goal, [40_220, 40_480]];
            m2.cursor = 0;
            m2.set_traffic_hint(Some(TrafficHint {
                speed: Fx::from_int(m2.speed),
                way: Some(0),
                alt_way: None,
                yield_priority: false,
                is_overtake: false,
                oncoming_gap: None,
                pair_width: Fx::from_int(16),
                neighbors: [TrafficNeighbor::default(); 3],
                active: true,
            }));
            m2.step_observed_ground(
                &w,
                &body,
                true,
                true,
                response,
                &[],
                true,
                1,
                98,
                &rubble,
                &changed,
                None,
                |_| {},
            );
            assert_eq!(
                m2.cursor, 0,
                "{kind:?} 4 km waypoint must not falsely trigger orbit_passed or arrival"
            );
            assert_eq!(m2.destination, Some([40_220, 40_480]));
        }
    }
}
