"""Deterministic course splits for walking training and verification."""

import itertools
import random

TRAIN_SURFACES = ("stairs", "boulders", "canyon", "side-slope", "forest-hills", "split-stair")
CHECK_SURFACES = ("craters", "water", "rubble", "forest", "hills", "sand")
UNREFLECTED_SURFACES = frozenset(("craters", "rubble", "sand", "molten"))

START_TERRAIN = ("forest-hills", "boulders", "split-stair", "canyon", "hills", "stairs", "side-slope", "forest")
START_FIT = ((5, -68, False), (5, -36, False), (5, 36, False), (5, 68, False),
             (2, -58, False), (2, 58, False), (7, -58, False), (7, 58, False),
             (5, -58, True), (5, 58, True))
START_CHECK = ((5, -58, False), (5, -28, False), (5, 28, False), (5, 58, False),
               (2, -45, False), (2, 45, False), (7, -45, False), (5, 48, True))
DEBRIS_FIT = ((6, -58, False), (7, 58, False), (6, 36, False), (7, -36, False),
              (6, -36, False), (7, 36, False), (6, 58, False), (7, -58, False),
              (6, -58, True), (7, 58, True))
DEBRIS_CHECK = ((6, -64, False), (7, 64, False), (6, 32, False), (7, -32, False),
                (6, -24, False), (7, 24, False), (5, -48, False), (6, 48, True))


def start_check_recipes(surface, debris=False):
    return DEBRIS_CHECK if debris and surface == "boulders" else START_CHECK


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


def start_route_plan(seed, episodes, surfaces, *, debris=False):
    """Train and preview on separate geometry, with both orientations of each case."""
    if not set(START_TERRAIN).issubset(surfaces):
        raise ValueError("The worker does not support the starting-route terrain set")
    if episodes % 2:
        raise ValueError("Starting-route training requires complete orientation pairs")

    def variants(cases, partition):
        return [((surface, "spider", leg, offset), reflected, (seed + 2 * index + partition) % (1 << 64), prepared)
                for index, (surface, (leg, offset, prepared)) in enumerate(cases)
                for reflected in (False, True)]

    terrains = START_TERRAIN
    if debris:
        terrains = ("boulders", *(terrain for terrain in terrains if terrain != "boulders"))
    fit = [(terrain, DEBRIS_FIT[index] if debris and terrain == "boulders" else recipe)
           for index, recipe in enumerate(START_FIT) for terrain in terrains]
    checks = ((terrain, recipe) for terrain in START_TERRAIN for recipe in start_check_recipes(terrain, debris))
    return (variants(itertools.islice(itertools.cycle(fit), episodes // 2), 0), variants(checks, 1))
