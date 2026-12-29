"""Export a quiet broadside fixture from the current Studio library, using existing releases."""

import argparse
import json
from pathlib import Path
import struct

from studio_library import compile_plan, model


def placement(root, key, variant, scale, z, allied, split):
    folder = root / key / variant / str(scale)
    stats = json.loads((folder / "stats.json").read_text(encoding="utf-8"))
    expected = dict(id=key, variant=variant, scale=scale, split=split, mm=scale * 100)
    if any(stats.get(k) != value for k, value in expected.items()):
        raise ValueError(f"{folder}: wrong release, variant, pitch or split")
    with (folder / "model.vxm").open("rb") as f:
        header = f.read(10)
    if header != struct.pack("<4sBBHBB", b"VXM2", 3, 1, scale * 100, split, 1):
        raise ValueError(f"{folder}: expected a split VXM2 v3 with one frame")
    shape = model(key, variant, scale)
    if shape.get("rotating_at") != split:
        raise ValueError(f"{key}: current library does not export the turret")
    width, _, depth = shape["size"]
    return dict(id=key, variant=variant, scale=scale, yaw=0, allied=allied,
                at=[256 - width // 2, z - depth // 2])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("models", type=Path, help="Existing --studio-models root")
    parser.add_argument("out", type=Path, help="New output directory")
    parser.add_argument("--ranger", choices=["default", "energy", "kinetic"], default="default")
    parser.add_argument("--scout", choices=["default", "mast"], default="default")
    parser.add_argument("--ranger-scale", type=int, choices=[1, 2], default=1)
    parser.add_argument("--scout-scale", type=int, choices=[1, 2], default=1)
    a = parser.parse_args()
    plan = dict(schema="studio-plan/1", version=1, focus=[256, 256], placements=[
        placement(a.models, "ranger", a.ranger, a.ranger_scale, 112, True, 12),
        placement(a.models, "scout", a.scout, a.scout_scale, 400, False, 10),
    ])
    _, ron, report = compile_plan(plan)
    if [p["centre"] for p in report["placements"]] != [[256, 112], [256, 400]]:
        raise ValueError("world anchors changed in the plan compiler")
    a.out.mkdir(parents=True, exist_ok=False)
    for name, obj in (("pair.plan.json", plan), ("pair.report.json", report)):
        (a.out / name).write_text(json.dumps(obj, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    (a.out / "pair.ron").write_bytes(ron.encode("utf-8"))
    print(a.out / "pair.ron", report["scene_sha256"])


if __name__ == "__main__":
    main()
