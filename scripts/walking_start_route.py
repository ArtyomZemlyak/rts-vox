"""Fit the opening route from matched simulations of each course."""

import math

from walking_courses import START_TERRAIN

KIND = "start-route"
DEBRIS_KIND = "start-route-debris"
METHODS = (KIND, DEBRIS_KIND)
LEGS = (2, 5, 7)
CANONICAL_LEG = {3: 2, 4: 5, 6: 7}
SUPPORTED_LEGS = (*LEGS, *CANONICAL_LEG)
FEATURES = 6 + 7 * len(START_TERRAIN) + 3 * len(LEGS)
RIDGE = 4.0


def valid_weights(weights):
    return (isinstance(weights, list) and len(weights) == FEATURES
            and all(type(value) in (int, float) and abs(value) <= 1e6 and math.isfinite(value)
                    for value in weights))


def valid_policy(policy, method):
    if not isinstance(policy, dict) or policy.get("kind") != method or not valid_weights(policy.get("weights")):
        return False
    if method == DEBRIS_KIND:
        sides = policy.get("back_short_sides")
        return (isinstance(sides, list) and all(type(side) is int and side in (-1, 1) for side in sides)
                and len(sides) == len(set(sides)))
    return method == KIND


def features(terrain, leg, prepared, forward, sideways):
    family = tuple(float(terrain == name) for name in START_TERRAIN)
    station = CANONICAL_LEG.get(leg, leg)
    legs = tuple(float(station == number) for number in LEGS)
    lateral = sideways / 240
    motion = (math.hypot(forward, sideways) / 640, lateral, abs(lateral), lateral * lateral, float(prepared))
    family_interactions = tuple(flag * value for flag in family
                                for value in (lateral, lateral * lateral, float(prepared), *legs))
    leg_interactions = tuple(flag * value for flag in legs for value in (lateral, float(prepared)))
    return (1.0, *family, *legs, *motion, *family_interactions, *leg_interactions)


def utility(branch):
    return 4 * branch["arrived"] - branch["remaining"] / 640 - branch["elapsed"] / 2000


class StartRoute:
    def __init__(self, saved=None, method=KIND):
        import numpy as np

        self.np = np
        self.normal = np.eye(FEATURES) * RIDGE
        self.normal[0, 0] = 0.1
        self.targets = np.zeros(FEATURES)
        self.weights = np.zeros(FEATURES)
        self.samples = []
        self.comparisons = 0
        self.pending = None
        self.kind = method
        self.opening = 0
        self.back_short_sides = set()
        self.retreat_gain = {-1: 0, 1: 0}
        self.last_reason = None
        if saved is not None:
            if not valid_policy(saved, method):
                raise ValueError("Invalid starting-route policy coefficients")
            self.weights = np.asarray(saved["weights"], dtype=float)
            self.back_short_sides = set(saved.get("back_short_sides", [])) if method == DEBRIS_KIND else set()

    def begin(self, worker, case, training, *, prepared_leg_loss=False):
        terrain, walker, leg, _ = case
        debris = self.kind == DEBRIS_KIND
        if terrain not in START_TERRAIN or walker != "spider" or leg not in SUPPORTED_LEGS:
            raise ValueError("The starting-route benchmark requires a supported damaged spider")
        route = worker.call("START_DEBRIS_CONTEXT" if debris else "START_ROUTE_CONTEXT")
        side = route["back_short_side"] if debris else 0
        if type(side) is not int or side not in (-1, 0, 1):
            raise ValueError("Invalid side in the opening-route context")
        vector = self.np.asarray(features(terrain, leg, prepared_leg_loss, route["forward"], route["lateral"]))
        self.opening = 2 if side in self.back_short_sides else int(vector @ self.weights > 0)
        self.pending = None
        if training:
            branches = worker.call("COMPARE_DEBRIS_ROUTES" if debris else "COMPARE_START_ROUTES")["branches"]
            actions = [0, 1, 2] if side else [0, 1]
            if ([branch["action"] for branch in branches] != actions
                    or not all(branch["done"] and math.isfinite(utility(branch)) for branch in branches)):
                raise ValueError("Invalid starting-route comparison")
            self.pending = (vector, branches, case, prepared_leg_loss, side)
        if self.opening == 1 and not worker.call("START_WIDE").get("wide_start"):
            raise ValueError("The worker did not apply the opening route")
        if self.opening == 2 and not worker.call("START_BACK_SHORT").get("back_short"):
            raise ValueError("The worker did not apply the short retreat")

    def select(self, reply, epsilon):
        self.last_reason = "learned" if self.opening else "route"
        return 0

    def update(self, before, action, after):
        if self.pending is None or not (after["terminated"] or after["truncated"]):
            return
        vector, branches, case, prepared, side = self.pending
        chosen = branches[self.opening]
        if ((after["arrived"], after["ticks"], after["observation"][2])
                != (chosen["arrived"], chosen["elapsed"], chosen["remaining"])
                or "end_hash" in after and after["end_hash"] != chosen["hash"]):
            raise ValueError("The chosen starting route diverged from its paired simulation")
        self.normal += self.np.outer(vector, vector)
        self.targets += vector * (utility(branches[1]) - utility(branches[0]))
        self.weights = self.np.linalg.solve(self.normal, self.targets)
        sample = dict(case=case, prepared_leg_loss=prepared, chosen=self.opening, branches=branches)
        if side:
            # Use matched arrivals to learn a one-split choice between short retreat and wide detour.
            self.retreat_gain[side] += int(branches[2]["arrived"]) - int(branches[1]["arrived"])
            self.back_short_sides = {sign for sign, gain in self.retreat_gain.items() if gain > 0}
            sample["back_short_side"] = side
        self.comparisons += len(branches)
        self.samples.append(sample)
        self.pending = None

    def policy(self, version):
        payload = dict(version=version, kind=self.kind, weights=self.weights.tolist())
        if self.kind == DEBRIS_KIND:
            payload["back_short_sides"] = sorted(self.back_short_sides)
        return payload
