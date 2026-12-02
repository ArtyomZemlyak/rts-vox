"""Read and scale observations from unfinished RTS forecast exchanges."""

import csv
import json

import numpy as np


FIELD_SCALES = (4, 4, 80, 80, 8, 8, 8, 8, 1024, 1024, 8, 8)


def short_exchange(row):
    observations = json.loads(row["exchange"])[:3]
    if len(observations) != 3 or any(
        len(point) != len(FIELD_SCALES) or any(type(value) is not int or value < 0 for value in point)
        for point in observations
    ):
        raise ValueError(f"Malformed short exchange observations for {row['arena']}/{row['side']}/{row['action']}")
    return observations


def exchange_features(points):
    if not points:
        return np.empty(0)
    return np.minimum(1, np.array(points) / FIELD_SCALES).flatten()


def load_exchange(indices):
    measurements = {}
    for path in indices:
        index = json.loads(path.read_bytes())
        if index.get("exchange_checkpoints", [])[:3] != [40, 80, 160]:
            raise ValueError(f"{path} needs exchange observations at 40, 80 and 160 ticks")
        for case in index["cases"]:
            key = tuple(case[name] for name in ("family", "seed", "deployment", "opponent"))
            with (path.parent / case["table"]).open(newline="", encoding="utf-8") as file:
                for row in csv.DictReader(file, delimiter="\t"):
                    state = measurements.setdefault((*key, row["side"]), {})
                    action = tuple(json.loads(row["action"]))
                    if action in state:
                        raise ValueError(f"Duplicate exchange trajectory in {path}")
                    state[action] = short_exchange(row)
    return measurements
