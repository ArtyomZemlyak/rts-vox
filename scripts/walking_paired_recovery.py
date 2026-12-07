"""Learn the value of one recovery from matched rollouts on the game worker."""

import itertools
import math
import random


ROLLOUT_TICKS = 720
FEATURES = 21
MARGIN = 0.6
TRAIN_SURFACES = ("stairs", "boulders", "canyon", "side-slope", "forest-hills", "split-stair")
CHECK_SURFACES = ("craters", "water", "rubble", "forest", "hills", "sand")
UNREFLECTED_SURFACES = frozenset(("craters", "rubble", "sand", "molten"))


def orientations(cases, mirrored):
    """Keep both versions adjacent and preserve the original dynamic checks."""
    for case in cases:
        yield case, False
        if mirrored and case[0] not in UNREFLECTED_SURFACES:
            yield case, True


def training_cases(seed, count):
    rng = random.Random(seed)
    subjects = (("spider", 0, -58), ("spider", 2, 58), ("spider", 3, -58),
                ("spider", 3, 58), ("spider", 5, -58), ("strider", 1, 58))
    first = ("stairs", "spider", 3, -58)
    cases = [(surface, *subject) for subject in subjects for surface in TRAIN_SURFACES]
    rng.shuffle(cases)
    cases.remove(first)
    cases.insert(0, first)
    for index in range(count):
        if index and index % len(cases) == 0:
            rng.shuffle(cases)
        yield cases[index % len(cases)]


def verification_cases(episodes):
    subjects = [("spider", 3), ("strider", 2)]
    if episodes > 24:
        subjects.append(("spider", 6))
    return [(surface, walker, leg, offset) for surface in CHECK_SURFACES
            for (walker, leg), offset in itertools.product(subjects, (-62, 62))]


def seeded_course_plan(seed, episodes, surfaces):
    """Reserve distinct geometry seeds before running either side of the split."""
    fit = list(training_cases(seed, episodes // 2))
    subjects = (("spider", 3), ("strider", 2))
    checks = [(surface, walker, leg, offset) for surface in surfaces
              for (walker, leg), offset in itertools.product(subjects, (-62, 62))]
    if not {case[0] for case in fit}.issubset(surfaces):
        raise RuntimeError("Воркер не поддерживает все типы трасс для обучения с вариантами карт")
    def paired_variants(cases, partition):
        return [(case, reflected, (seed + 2 * index + partition) % (1 << 64))
                for index, case in enumerate(cases) for reflected in (False, True)]

    return paired_variants(fit, 0), paired_variants(checks, 1)


class PairedRecovery:
    def __init__(self, rng, actions, saved=None):
        import numpy as np

        self.np = np
        self.rng = rng
        self.actions = actions
        self.normal = np.eye(FEATURES)
        self.normal[0, 0] = 0.2
        self.targets = np.zeros((FEATURES, actions))
        self.weights = np.zeros((FEATURES, actions))
        self.samples = []
        self.trained_samples = 0
        self.last_reason = None
        self.mirrored_courses = False
        if saved is not None:
            weights = np.asarray(saved["weights"], dtype=np.float64)
            samples = saved.get("samples", 0)
            mirrored = saved.get("mirrored_courses", False)
            if (weights.shape != self.weights.shape or not np.isfinite(weights).all()
                    or type(samples) is not int or samples < 0 or type(mirrored) is not bool):
                raise ValueError("Invalid paired walking policy")
            self.weights = weights
            self.trained_samples = samples
            self.mirrored_courses = mirrored

    def begin(self, worker, case, training, *, mirrored=False, course_seed=None):
        self.worker = worker
        self.case = case
        self.mirrored = mirrored
        self.course_seed = course_seed
        self.training = training
        self.history = []
        self.considered = False
        self.pending = None

    def features(self, reply):
        angle, progress, distance, left, ahead, right, _ = reply["observation"]
        _, walker, leg, _ = self.case
        ground = [max(-2, min(2, height / 32)) for height in (left, ahead, right)]
        recent = [max(-1, min(1, value / 12)) for value in self.history]
        return self.np.array([1., angle / 32768, abs(angle) / 32768, progress / 12,
                              distance / 640, reply["ticks"] / 420, *ground, *recent,
                              float(walker == "spider"), *[float(leg == i) for i in range(8)]])

    def select(self, reply, epsilon):
        progress = reply["observation"][1]
        self.last_reason = "starting" if reply["ticks"] < 36 else "progress" if progress >= 1.0 else "route"
        if reply["ticks"]:
            self.history = [*self.history[-2:], progress]
        if self.considered or len(self.history) != 3 or max(self.history) >= 1.0:
            return 0

        self.considered = True
        features = self.features(reply)
        scores = features @ self.weights
        best = int(self.np.argmax(scores))
        action = best if scores[best] > MARGIN else 0
        if self.training:
            if epsilon and self.rng.random() < epsilon:
                action = self.rng.randrange(1, self.actions)
                self.last_reason = "exploration"
            else:
                self.last_reason = "learned" if action else "paired"
            # Decide with existing weights. Only the next decision sees these outcomes.
            actions = " ".join(map(str, range(self.actions)))
            prediction = self.worker.call(f"LOOKAHEAD {ROLLOUT_TICKS} {actions}")
            branches = prediction["branches"]
            if ([branch["action"] for branch in branches] != list(range(self.actions))
                    or not all(branch["done"] for branch in branches)):
                raise RuntimeError("Invalid paired walking rollout")
            utility = [4 * branch["arrived"] - branch["remaining"] / 640 - branch["elapsed"] / 2000
                       for branch in branches]
            if not all(math.isfinite(value) for value in utility):
                raise RuntimeError("Non-finite paired walking result")
            self.pending = (features, self.np.array(utility) - utility[0], prediction, reply["ticks"])
        elif action:
            self.last_reason = "learned"
        return action

    def update(self, before, action, after):
        if self.pending is None:
            return
        features, rewards, prediction, tick = self.pending
        self.pending = None
        self.normal += self.np.outer(features, features)
        self.targets += self.np.outer(features, rewards)
        self.weights = self.np.linalg.solve(self.normal, self.targets)
        sample = dict(case=self.case, tick=tick, chosen=action, **prediction)
        if self.mirrored:
            sample["mirrored"] = True
        if self.course_seed is not None:
            sample["course_seed"] = self.course_seed
        self.samples.append(sample)

    def policy(self, version):
        policy = dict(version=version, kind="paired-recovery", weights=self.weights.tolist(),
                      samples=self.trained_samples + len(self.samples))
        if self.mirrored_courses:
            policy["mirrored_courses"] = True
        return policy
