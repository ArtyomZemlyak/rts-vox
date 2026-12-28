"""Build the four original Studio GLBs and the VXF1 packages embedded in blast.

The checked-in physical references live beside the released assets. A fresh
studio-volume export from the same gameplay templates is required even for
verification. Rebuilding the geometry never overwrites a physical reference.
"""

import argparse
import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory

import asset_studio_model
import stock_fleet
from fleet_art import rail

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "data/asset-studio/rail"
PILOT = ROOT / "skills/voxel-studio/references/rail-loco-mounts.json"


def inspect(grid, kind, vxf=None):
    """Use the independent Studio reader, including occupied owner checks."""
    _, layers = asset_studio_model.check(
        grid / f"{kind}.json",
        reference=PACKAGE / f"{kind}.rig.json",
        mounts=PILOT if kind == "RailLoco" else None,
        vxf=[vxf] if vxf else [],
    )
    if vxf:
        [pack] = layers
        [layer] = pack["layers"]
        return layer


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(grid, target, kinds, verify=False):
    """Verify by recompiling the registered GLBs with no procedural resculpt."""
    for kind in kinds:
        inspect(grid, kind)

    manifest = target / "report.json"
    reports = json.loads(manifest.read_bytes()) if manifest.exists() else {}
    scratch = ROOT / "out"
    scratch.mkdir(exist_ok=True)
    with TemporaryDirectory(prefix="rail-stage-", dir=scratch) as name:
        stage = Path(name)
        for kind in kinds:
            glb = {"glb_in": target} if verify else {"glb_out": stage}
            report = stock_fleet.build(grid, stage, kind, artist=rail.sculpt, **glb)
            layer = inspect(grid, kind, stage / f"{kind}.vxf")
            if (
                layer["segment"] != asset_studio_model.HULL
                or layer["owners"] != report["owners"]
                or layer["solids"] != report["designed"]
                or layer["triangles"] != report["triangles"]
            ):
                raise ValueError(f"{kind}: Studio readback differs from the exporter")
            report["owner_sha256"] = layer["owner_sha256"]
            report["solids_by_finish"] = {str(k): v for k, v in layer["solids_by_finish"].items()}
            if verify:
                if report != reports.get(kind) or digest(stage / f"{kind}.vxf") != digest(target / f"{kind}.vxf"):
                    raise ValueError(f"{kind}: GLB round trip changed the equipment")
            else:
                reports[kind] = report
            print(kind, "registration", layer["owner_sha256"][:16], "finishes",
                  sorted(layer["solids_by_finish"]), flush=True)
        if not verify:
            # Nothing is published until the whole batch has passed.
            target.mkdir(parents=True, exist_ok=True)
            for path in sorted(stage.iterdir()):
                (target / path.name).write_bytes(path.read_bytes())
            manifest.write_text(json.dumps(reports, indent=2, sort_keys=True) + "\n",
                                encoding="utf-8", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--grid", type=Path, required=True, help="studio-volume export")
    parser.add_argument("--out", type=Path, default=PACKAGE, help="GLB and VXF package directory")
    parser.add_argument("--verify", action="store_true", help="recompile existing GLBs in scratch")
    parser.add_argument("kinds", nargs="*", help="default: all four kinds")
    args = parser.parse_args()
    unknown = set(args.kinds) - rail.BUILD.keys()
    if unknown:
        parser.error(f"not rolling stock: {sorted(unknown)}")
    run(args.grid, args.out, args.kinds or list(rail.BUILD), args.verify)


if __name__ == "__main__":
    main()
