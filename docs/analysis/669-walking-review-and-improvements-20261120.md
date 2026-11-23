# Round 669: Full Walking System Review & Improvements (2026-11-20)

Implemented the `P0-1`, `P1-1..5`, and `P2-2..5` improvements from the `claude-opus-5-5-high` (`opus-walking-reviewer`) full architecture, physics, behavior, and code review without altering the save format.

## Implemented Changes

1. **Support-window recovery & astern escape (`P0-1`, `P1-1`):**
   - `crates/sim-core/src/range_motion.rs` (`step_observed_ground`): tracks `support_hold` when `support_window` refuses all forward/turn trials or the contact alternative, zeroes `next.vel` / `drive.vel` during the hold so `sway` and `walking_ride_preview` do not pitch from velocity double-bookkeeping, prevents `blocked_ticks` from resetting on held ticks, escalates `support_hold` to `self.blocked = true` + `next_plan = tick` at `recovery_ticks`, and extends the astern retreat step to bipeds and Spider (`!self.rigs.is_empty()`).

2. **Mid-swing continuity, liftoff forecast, retry clearance & riser wait (`P1-2`, `P1-4`, `P1-5`, `P2-3`):**
   - `crates/sim-core/src/gait.rs` (`step_supported_inner`): builds the liftoff goal directly in `landing_forecast`; rebases `self.from` horizontally and vertically (accounting for `clearance` and `credit`) when `!self.departing()` and `e(q) < 0.95` so mid-swing goal/clearance refits do not teleport the foot, and freezes mid-swing refits once `e(q) >= 0.95`.
   - Slows `progress` advancement to 25% while `waiting` behind a riser and rebases `self.from.xz` on riser exit (`!self.departing()`) to eliminate horizontal jumps.
   - Recomputes `self.clearance` via `sole_clearance_checked` on `LandingRejected` retries instead of setting `ZERO`.
   - Records `AnchorReason::LaneFit` only when `delta` exceeds the ledge threshold rather than on heading-only mismatches every tick.

3. **CPU cap & lane tolerance (`P1-3`, `P2-5`):**
   - `crates/sim-core/src/range_motion.rs`: skips the 25-trial search when `nominal` refuses with `WindowUnready` or `LandingRejected` (jumping straight to hold/retreat), replaces `brackets: Vec` in `constrain_walking_pose` with a stack `[Fx; 18]` array, and aligns non-quad `lane_tolerance` to `sole.width() / 4`.

4. **Render swing arc & docs sync (`P2-2`, `P2-4`):**
   - `crates/render/src/gait.rs` and `crates/render/src/footing.rs`: replaced `sin(pi*q)` with `16*q^2*(1-q)^2` to match `sim-core` zero-velocity liftoff/touchdown.
   - `docs/05-units.md`: synced `multiped` `min_support_pct = 50` with `data/walking-terrain.ron`.

## Verification

- `cargo test --offline -p render --lib -- footing::tests:: gait::tests::`: `20/20` passed.
- `cargo test --offline -p sim-core --lib -- gait::tests::mid_swing_goal_refit_keeps_contact_continuous_without_teleport`: passed.
- `python scripts/test-fast.py --suite movement-quick --suite supports --suite walking-blasts --suite craters --suite architecture --suite docs --timeout 360`: `sim-core-lib` `100/100`, `nav-lib` `21/21`, `modding-lib` `2/2`, `harness-test-architecture` `12/12`, `harness-test-docs` `3/3` (`0` skipped).

## Round 670 — `P2-1` (`real_foot_supports`, ADR-891)

- `crates/modding/src/walking_terrain.rs`, `data/walking-terrain.ron`: added `#[serde(default)] pub real_foot_supports: bool` (`false` on `biped` and `multiped`, `true` on `spider`).
- `crates/sim-core/src/range_motion.rs`:
  - Empirical validation confirmed `ADR-272`: replacing `nominal[i].xz` with world-projected foot offsets collapses biped wheelbase and introduces stride-asymmetry roll/pitch torque on flat ground (`Spider` canopy test), and replacing both front/rear corners of a 2-legged walker with one foot's `contact.pos.y` stalls hills/stairs/rubble-wake.
  - Scoped `real_foot_supports` to `!long_feet` (`rigs.len() >= 4`), keeping `nominal[i]` `(x, z)` lever arms while clamping ready planted `foot.contact.pos.y` averages to `floors[i] ± 1.0`. Scaled existing `r.preload` only when `support.len() != 4`.
  - Added `real_foot_supports_tests::real_foot_supports_uses_ready_planted_foot_heights_within_limit`.

## Round 671 — Full `movement` Suite Verification & Regressions Fixed

- Running the full `--suite movement` (`85` `sim-core-lib` + `7` `nav-lib`) caught 4 regressions:
  - `leg_supports` now converts ankle `c.pos.y` to surface height via `c.pos.y + sole_bottom` (`min y` of sole probes), eliminating spurious rock on flat ground that caused `Spider` leg overlap (`range_walkers_do_not_step_through_other_legs`).
  - `step_observed_ground` keeps full `trials.len()` for all units (`strider_crosses_a_hill_without_a_second_height_snap_or_unreachable_supports`, `real_walking_rigs_keep_anchors_and_bounded_control_in_the_sharp_turn_window`).
  - `gait.rs` keeps `fits` active past `e0 >= 0.95` and runs `placement_checked` when `allow_mid_refit || !fits(self.goal)`, preserves `at.sub(travel)` liftoff clamping (`roster_walkers_do_not_step_through_other_legs`), guards mid-swing `self.from` rebase with `len_sq > 4` / `step_cap = g.stride`, and removes unused `#[cfg(test)]` wrappers `reproject_stance` and `keep_walker_side`.

## Round 672 — Multi-Legged Straight-Leg Exit Speed & 20 Hz Intermediate Arrival

- `crates/sim-core/src/range_motion.rs` (`step_observed_ground`):
  - Widened intermediate waypoint `arrival` from `5 cm` (`corner_arrival_mm`) by `drive.vel.abs() / TICKS` (capped by `self.arrival`) for non-bipeds so fast units at 20 Hz (`speed / TICKS > 0.5`) do not step past straight intermediate waypoints and U-turn.
  - Widened `exit_speed` at straight-through intermediate waypoints from `self.rigs.is_empty()` to `!self.leg_side_guard` so multi-legged walkers (`Strider`, `Spider`) carry `corner_speed` across straight intermediate legs instead of braking toward `0` when rounded corner preview is unavailable.
- Added `real_foot_supports_tests::strider_keeps_speed_through_straight_intermediate_waypoint`.
