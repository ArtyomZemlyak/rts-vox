"""Small, published asset library for the world and tree bakers."""

from dataclasses import dataclass
from functools import lru_cache
import json
from pathlib import Path

LIBRARY = Path(__file__).resolve().parents[2] / "data/asset-studio/world/biomes.json"


@dataclass(frozen=True)
class Species:
    family: str
    seed: int
    crown_scale: float
    skirt: float
    bend: float
    opening: float
    forks: int
    hang: float
    reach: float
    needle: str
    normal_lift: float

    def __post_init__(self):
        if (
            type(self.seed) is not int
            or not 1 <= self.seed < 2**31
            or type(self.forks) is not int
            or not 2 <= self.forks <= 8
            or len(self.needle) != 6
            or not 0 <= int(self.needle, 16) <= 0xFFFFFF
            or not 0.72 <= self.crown_scale <= 1.15
            or not 0.02 <= self.skirt <= 0.36
            or not 0 <= self.bend <= 0.32
            or not 0 <= self.opening <= 0.4
            or not 0 <= self.hang <= 1
            or not 0.22 <= self.reach <= 0.68
            or not 0.1 <= self.normal_lift <= 0.55
        ):
            raise ValueError(f"Bad conifer definition {self.family!r}")


@dataclass(frozen=True)
class Biome:
    name: str
    zone: str
    cliffs: float
    relief_m: float
    steps_m: float
    exposure: float
    groves: float
    soil: float
    wash: float

    def __post_init__(self):
        if (
            not self.name.isascii()
            or not self.name.isalpha()
            or not 5 <= self.relief_m <= 42
            or not 2 <= self.steps_m <= 10
            or any(
                not 0 <= n <= 1
                for n in (self.cliffs, self.exposure, self.groves, self.soil, self.wash)
            )
        ):
            raise ValueError(f"Bad landscape definition {self.name!r}")


def parse(doc):
    if set(doc) != {"schema", "conifers", "landscapes"} or doc["schema"] != "range-biomes/1":
        raise ValueError("Expected range-biomes/1")
    trees = tuple(Species(**v) for v in doc["conifers"])
    presets = tuple(Biome(**v) for v in doc["landscapes"])
    # These three slots match the loader. Seeds and morphology are editable.
    if tuple(t.family for t in trees) != ("pine", "range_fir", "range_veteran"):
        raise ValueError("Expected the three WKM3 tree families in loader order")
    if len({p.name for p in presets}) != len(presets) or not presets:
        raise ValueError("Expected distinct landscape names")
    return trees, presets


@lru_cache(maxsize=1)
def library():
    return parse(json.loads(LIBRARY.read_bytes()))
