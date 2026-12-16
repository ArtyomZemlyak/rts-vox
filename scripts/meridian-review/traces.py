"""Link every rigid piece to original rest-space keys and actual simulation samples."""

import json
import math

from native import digest, read

BODIES = ("iris", "fumarole", "meridian", "fine")


def scenarios():
    """The input paths are relative to the output of fixtures.py."""
    for rig in BODIES:
        for label, start, end in (
            ("break", "moving-wreck-start", "moving-remains"),
            ("stopped", "wreck-start", "remains"),
            ("hit", "tear-start", "tear"),
            ("edge", "edge-start", "edge"),
            ("motion", "motion-start", "motion"),
        ):
            yield f"{rig}-{label}", f"field/{rig}/{start}.bin", f"field/{rig}/{end}.bin"
    for folder in ("trial", "trial-fine"):
        for name in ("rim", "upper", "chip", "dent", "breach"):
            yield f"{folder}-{name}", f"{folder}/{name}-start.bin", f"{folder}/{name}.bin"
    yield "trial-wreck", "trial/wreck-start.bin", "trial/remains.bin"
    yield "trial-split", "trial/split-start.bin", "trial/split.bin"


def interactive(rig):
    if rig == "meridian":
        return {
            "break": "meridian-break",
            "stopped": "trial-wreck",
            "split": "trial-split",
            "hit": "trial-rim",
            "upper": "trial-upper",
            "edge": "meridian-edge",
        }
    return {scene: f"{rig}-{scene}" for scene in ("break", "stopped", "hit")}


def check(row, bindings):
    """Check mass, group membership counts, timing, maximum step and unique keys."""
    total = row["cells"]
    if total != bindings["cells"] or not 0 <= row["remaining"] <= total:
        raise ValueError("Body count differs from the packed model")
    ticks = row["ticks"]
    if not 0 < ticks <= 600:
        raise ValueError("Missing or excessive duration")
    seen = set()
    ids = set()
    counts = [0] * len(bindings["groups"])
    max_key = 1
    for side in bindings["size"]:
        max_key *= side

    def accept(group, key):
        if not (0 <= group < len(counts) and 0 <= key < max_key) or key in seen:
            raise ValueError("Invalid or repeated material key")
        seen.add(key)
        counts[group] += 1

    peak = 0
    for part in row["pieces"]:
        path = part["path"]
        if part["id"] in ids or not part["keys"] or not path:
            raise ValueError("Empty or duplicated fragment")
        ids.add(part["id"])
        for key in part["keys"]:
            accept(part["group"], key)
        prev = None
        for tick, x, y, z, rest in path:
            if not 0 <= tick <= ticks or rest not in (0, 1) or prev and prev[0] >= tick:
                raise ValueError("Invalid simulation sample")
            if prev:
                delta = sum((a - b) ** 2 for a, b in zip(prev[1:], (x, y, z)))
                if delta > 1502**2:
                    raise ValueError("Fragment teleport")
                peak = max(peak, delta)
            prev = (tick, x, y, z)
    for tick, group, key in row["melted"]:
        if not 0 < tick <= ticks:
            raise ValueError("Melt time outside the replay")
        accept(group, key)
    if any(n > g["cells"] for n, g in zip(counts, bindings["groups"], strict=True)):
        raise ValueError("More detached material than available")
    if len(seen) + row["remaining"] != total or math.isqrt(peak) != row["peak"]:
        raise ValueError("Wrong flight summary")


def sample_rig(case):
    if case.startswith("trial-fine-"):
        return "fine"
    if case.startswith("trial-"):
        return "meridian"
    return case.split("-")[0]


def stamp(base, source, assets):
    """Match both snapshots, the exact rest-space packing and the replay file."""
    manifest = {}
    for case, start, end in scenarios():
        rig = sample_rig(case)
        asset = base / "fine" if rig == "fine" else assets / rig
        file = source / (case + ".json")
        row = read(file)
        check(row, read(asset / "binding.json"))
        manifest[case] = {
            "start": digest(base / start),
            "end": digest(base / end),
            "pack": digest(asset / "model.vxp"),
            "trace": digest(file),
            "objects": len(row["pieces"]),
            "ticks": row["ticks"],
            "cells": row["cells"] - row["remaining"] - len(row["melted"]),
            "melted": len(row["melted"]),
            "peak": row["peak"],
        }
    (source / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(
        f"Checked {len(manifest)} trajectories with {sum(r['objects'] for r in manifest.values())} pieces",
        flush=True,
    )


def record(base, executable, run, assets):
    trace = base / "traces"
    trace.mkdir(exist_ok=True)
    inputs = []
    for case, start, end in scenarios():
        inputs.extend((base / start, base / end, trace / (case + ".json")))
    run(base / "traces.log", executable, "--trace", *inputs)
    stamp(base, trace, assets)


def publish(out, rigs, trace, files):
    """Only embed the replays that can be inspected with this kit's models."""
    import shutil

    def copy(path):
        dest = out / "source" / "tracks" / path.name
        dest.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(path, dest)
        files.add(dest)

    manifest = read(trace / "manifest.json")
    if set(manifest) != {case for case, _, _ in scenarios()}:
        raise ValueError("Missing replay")
    copy(trace / "manifest.json")
    for rig, info in rigs.items():
        parent = out / "data" / "asset-studio" / rig
        binding = read(parent / "binding.json")
        info["tracks"] = {}
        prefix = "" if rig == "meridian" else rig + "-"
        for label, case in interactive(rig).items():
            record = manifest[case]
            file = trace / (case + ".json")
            row = read(file)
            if record["trace"] != digest(file) or record["pack"] != binding["pack_hash"]:
                raise ValueError(f"Stale {case} trajectory or geometry")
            check(row, binding)
            # Every one of these demos has the matching pre-impact save in
            # the portable kit. The archive also includes the checked traces.
            start = {
                "break": rig + "-moving-wreck-start",
                "stopped": prefix + "wreck-start",
                "hit": prefix + "tear-start" if prefix else "rim-start",
                "upper": "upper-start",
                "edge": "meridian-edge-start",
                "split": "split-start",
            }[label]
            if record["start"] != digest(out / "examples" / (start + ".bin")):
                raise ValueError(f"Replay starts from a different save for {case}")
            end = {
                "break": rig + "-moving-remains",
                "stopped": prefix + "remains",
                "hit": prefix + "tear" if prefix else "rim",
                "upper": "upper",
                "edge": "meridian-edge",
                "split": "split",
            }[label]
            if record["end"] != digest(out / "examples" / (end + ".bin")):
                raise ValueError(f"Wrong final state for {case}")
            if label == "break" and (
                len(row["pieces"]) != info["pieces"] or row["remaining"] or row["melted"]
            ):
                raise ValueError(f"Missing material in {case}")
            copy(file)
            row["file"] = file.name
            info["tracks"][label] = row
