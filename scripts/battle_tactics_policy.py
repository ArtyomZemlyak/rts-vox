"""Portable, bounded tactical policies for an independent scorer."""

from itertools import product
import json
import time

import numpy as np

POLICY_VERSION = 1
HIDDEN = 64
MAX_POLICY_BYTES = 2 * 1024 * 1024
LAYER_NAMES = ("encoder.0", "encoder.2", "actor")
DEPLOYMENTS = ("close", "approach")
ARENA_TITLES = {
    "open": "Открытое поле", "ridge": "Гряда", "shield": "Щиты",
    "crossing": "Перекрёсток", "spider": "Пауки", "tanks10": "Танки",
}


def arena_title(family, deployment, units, mixed):
    blue, red = units
    start = "Ближний старт" if deployment == "close" else "Сближение"
    title = f"{ARENA_TITLES[family]} {blue}×{red} · {start}"
    return title + " · Смешанный состав" if mixed and family != "tanks10" else title


def arena_cases(families, seed, index, count):
    order = sorted(families, key=lambda family: family != "tanks10")
    layouts = tuple(product(order, DEPLOYMENTS))
    for offset in range(index, index + count):
        bank, slot = divmod(offset, len(layouts))
        family, deployment = layouts[slot]
        yield seed + bank, family, deployment, (slot + bank) % 8


def verification_seed(train_seed, train_seed_count, requested, cases, layouts_per_seed):
    seed = train_seed ^ (1 << 62) if requested is None else requested
    verify_seed_count = (cases + layouts_per_seed - 1) // layouts_per_seed
    if max(train_seed, seed) < min(train_seed + train_seed_count, seed + verify_seed_count):
        raise ValueError("Training and verification arena seeds overlap")
    return seed


def portable_settings(protocol, worker_hash, pack_hashes, decision_ticks):
    if protocol["version"] != 3 or protocol["actions"] != len(pack_hashes) + 1:
        raise ValueError("The scorer requires the roster-observation worker and matching tactic packs")
    return dict(version=POLICY_VERSION, features=protocol["features"], actions=protocol["actions"],
                layout=protocol["layout"], decision_ticks=decision_ticks,
                worker_sha256=worker_hash, packs_sha256=list(pack_hashes))


def export_policy(path, model, settings, train_seed, train_seed_count):
    weights = model.state_dict()
    layers = [{"weight": weights[f"{name}.weight"].detach().cpu().flatten().tolist(),
               "bias": weights[f"{name}.bias"].detach().cpu().tolist()} for name in LAYER_NAMES]
    contents = json.dumps(dict(settings=settings, layers=layers, train_seed=train_seed,
                               train_seed_count=train_seed_count), separators=(",", ":"), allow_nan=False)
    if len(contents) + 1 > MAX_POLICY_BYTES:
        raise ValueError("Portable policy exceeds the file size limit")
    temporary = path.with_suffix(".tmp")
    temporary.write_text(contents + "\n", encoding="utf-8")
    for retry in range(7):
        try:
            temporary.replace(path)
            break
        except PermissionError:
            if retry >= 6:
                raise
            time.sleep(0.04)


class PortablePolicy:
    def __init__(self, path, expected):
        with path.open("rb") as stream:
            data = stream.read(MAX_POLICY_BYTES + 1)
        if len(data) > MAX_POLICY_BYTES:
            raise ValueError("Portable policy exceeds the file size limit")
        raw = json.loads(data)
        if not isinstance(raw, dict) or raw.get("settings") != expected:
            raise ValueError("Portable policy does not match the fixed worker, packs or observation layout")
        self.train_seed = raw.get("train_seed")
        self.train_seed_count = raw.get("train_seed_count")
        if (type(self.train_seed) is not int or not 0 <= self.train_seed < 2**63
                or type(self.train_seed_count) is not int or not 1 <= self.train_seed_count <= 2**63 - self.train_seed):
            raise ValueError("Invalid training seed range in portable policy")

        sizes = (expected["features"], HIDDEN, HIDDEN, expected["actions"])
        layers = raw.get("layers")
        if not isinstance(layers, list) or len(layers) != len(LAYER_NAMES):
            raise ValueError("Portable policy must contain all three actor layers")
        self.layers = []
        for layer, inputs, outputs in zip(layers, sizes[:-1], sizes[1:], strict=True):
            if not isinstance(layer, dict):
                raise ValueError("Invalid portable policy layer")
            weight = self._vector(layer.get("weight"), inputs * outputs).reshape(outputs, inputs)
            bias = self._vector(layer.get("bias"), outputs)
            self.layers.append((weight, bias))

    @staticmethod
    def _vector(raw, count):
        if not isinstance(raw, list) or len(raw) != count or not all(type(value) in (float, int) for value in raw):
            raise ValueError("Invalid portable policy layer dimensions or values")
        with np.errstate(over="ignore", invalid="ignore"):
            result = np.asarray(raw, dtype=np.float32)
        if not np.isfinite(result).all():
            raise ValueError("Portable policy weights must be finite float32 values")
        return result

    def actions(self, observations):
        states = np.asarray(observations, dtype=np.float32)
        with np.errstate(over="raise", invalid="raise"):
            for weight, bias in self.layers[:-1]:
                states = np.tanh(states @ weight.T + bias)
            weight, bias = self.layers[-1]
            logits = states @ weight.T + bias
        if not np.isfinite(logits).all():
            raise ValueError("Portable policy produced non-finite scores")
        return logits.argmax(axis=1).tolist()
