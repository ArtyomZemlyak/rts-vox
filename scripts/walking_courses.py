"""Deterministic course splits for walking training and verification."""

import itertools
import random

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
