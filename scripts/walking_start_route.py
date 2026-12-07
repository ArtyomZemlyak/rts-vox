"""Fit the opening route from two matched simulations of each course."""

import math

from walking_courses import START_TERRAIN

KIND = "start-route"
LEGS = (2, 5, 7)
FEATURES = 6 + 7 * len(START_TERRAIN) + 3 * len(LEGS)
RIDGE = 4.0


def valid_weights(weights):
    return (isinstance(weights, list) and len(weights) == FEATURES
            and all(type(value) in (int, float) and abs(value) <= 1e6 and math.isfinite(value)
                    for value in weights))


def features(terrain, leg, prepared, forward, sideways):
    family = tuple(float(terrain == name) for name in START_TERRAIN)
    legs = tuple(float(leg == number) for number in LEGS)
    lateral = sideways / 240
    motion = (math.hypot(forward, sideways) / 640, lateral, abs(lateral), lateral * lateral, float(prepared))
    family_interactions = tuple(flag * value for flag in family
                                for value in (lateral, lateral * lateral, float(prepared), *legs))
    leg_interactions = tuple(flag * value for flag in legs for value in (lateral, float(prepared)))
    return (1.0, *family, *legs, *motion, *family_interactions, *leg_interactions)


def utility(branch):
    return 4 * branch["arrived"] - branch["remaining"] / 640 - branch["elapsed"] / 2000


class StartRoute:
    def __init__(self, saved=None):
        import numpy as np

        self.np = np
        self.normal = np.eye(FEATURES) * RIDGE
        self.normal[0, 0] = 0.1
        self.targets = np.zeros(FEATURES)
        self.weights = np.zeros(FEATURES)
        self.samples = []
        self.pending = None
        self.wide = False
        self.last_reason = None
        if saved is not None:
            if saved.get("kind") != KIND or not valid_weights(saved.get("weights")):
                raise ValueError("Invalid starting-route policy coefficients")
            self.weights = np.asarray(saved["weights"], dtype=float)

    def begin(self, worker, case, training, *, prepared_leg_loss=False):
        terrain, walker, leg, _ = case
        if terrain not in START_TERRAIN or walker != "spider" or leg not in LEGS:
            raise ValueError("The starting-route benchmark requires a supported damaged spider")
        route = worker.call("START_ROUTE_CONTEXT")
        vector = self.np.asarray(features(terrain, leg, prepared_leg_loss, route["forward"], route["lateral"]))
        self.wide = bool(vector @ self.weights > 0)
        self.pending = None
        if training:
            branches = worker.call("COMPARE_START_ROUTES")["branches"]
            if ([branch["action"] for branch in branches] != [0, 1]
                    or not all(branch["done"] and math.isfinite(utility(branch)) for branch in branches)):
                raise ValueError("Invalid starting-route comparison")
            self.pending = (vector, branches, case, prepared_leg_loss)
        if self.wide and not worker.call("START_WIDE").get("wide_start"):
            raise ValueError("The worker did not apply the opening route")

    def select(self, reply, epsilon):
        self.last_reason = "learned" if self.wide else "route"
        return 0

    def update(self, before, action, after):
        if self.pending is None or not (after["terminated"] or after["truncated"]):
            return
        vector, branches, case, prepared = self.pending
        chosen = branches[int(self.wide)]
        if ((after["arrived"], after["ticks"], after["observation"][2])
                != (chosen["arrived"], chosen["elapsed"], chosen["remaining"])
                or "end_hash" in after and after["end_hash"] != chosen["hash"]):
            raise ValueError("The chosen starting route diverged from its paired simulation")
        self.normal += self.np.outer(vector, vector)
        self.targets += vector * (utility(branches[1]) - utility(branches[0]))
        self.weights = self.np.linalg.solve(self.normal, self.targets)
        self.samples.append(dict(case=case, prepared_leg_loss=prepared, chosen=int(self.wide), branches=branches))
        self.pending = None

    def policy(self, version):
        return dict(version=version, kind=KIND, weights=self.weights.tolist())
