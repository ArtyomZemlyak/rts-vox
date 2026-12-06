"""Reusable native probe samples for the tactical PPO trainer."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile


VERSION = 1
PROBE_WINDOWS = (0, 2)


def identity(settings, seed, cases):
    return dict(version=VERSION, settings=settings, seed=seed, cases=[list(case) for case in cases],
                windows=list(PROBE_WINDOWS))


def read_metadata(path):
    with ZipFile(path) as archive:
        metadata = json.loads(archive.read("metadata.json"))
    if not isinstance(metadata, dict) or metadata.get("version") != VERSION:
        raise ValueError("Unsupported paired warm-up dataset")
    return metadata


def save(path, metadata, observations, costs, rows):
    import numpy as np

    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists():
        raise FileExistsError(f"Warm-up dataset already exists: {path}")
    with TemporaryDirectory(prefix="tactics-warmup-", dir=path.parent) as directory:
        temporary = Path(directory) / path.name
        with ZipFile(temporary, "w") as archive:
            for name, value in (("metadata.json", metadata), ("comparisons.json", rows)):
                with archive.open(name, "w") as stream:
                    stream.write(json.dumps(value, separators=(",", ":"), allow_nan=False).encode("utf-8"))
            for name, array in (("observations.npy", observations), ("costs.npy", costs)):
                with archive.open(name, "w") as stream:
                    np.save(stream, array, allow_pickle=False)
        temporary.replace(path)


def load(path, expected):
    import numpy as np

    with ZipFile(path) as archive:
        if json.loads(archive.read("metadata.json")) != expected:
            raise ValueError("Warm-up data does not match the tactical worker, packs or training layouts")
        rows = json.loads(archive.read("comparisons.json"))
        with archive.open("observations.npy") as stream:
            observations = np.load(stream, allow_pickle=False)
        with archive.open("costs.npy") as stream:
            costs = np.load(stream, allow_pickle=False)

    settings = expected["settings"]
    cases = {tuple(case) for case in expected["cases"]}
    max_samples = 2 * len(PROBE_WINDOWS) * len(cases)
    if (observations.ndim != 2 or observations.shape[1] != settings["features"]
            or len(observations) > max_samples or costs.shape != (len(observations), settings["actions"])
            or observations.dtype != np.float32 or costs.dtype != np.float32
            or not np.isfinite(observations).all() or not np.isfinite(costs).all() or (costs < 0).any()):
        raise ValueError("Invalid observations or action costs in warm-up data")
    if (not isinstance(rows, list) or len(rows) > max_samples * (settings["actions"] - 1)
            or any(not isinstance(row, dict) or tuple(row.get("case", [])) not in cases for row in rows)):
        raise ValueError("Invalid comparison rows in warm-up data")
    return observations, costs, rows
