"""Verify refit registered GLBs against baseline envelopes in rest space."""

import argparse
import hashlib
import json
import math
import struct
import sys
from pathlib import Path

import fleet_glb
import stock_fleet

MAX_REL_DIFF = 0.12
AXES = ("X", "Y", "Z")
REGISTERED_KINDS = list(stock_fleet.ART)
MOBILE_KINDS = [k for k in stock_fleet.ART if k in stock_fleet.MOBILE]


def _group_axis_bounds(group, axis):
    """Return exact rest-space (lo, hi) bounds of occupied cells along one axis."""
    origin = group.origin[axis]
    ux, uy, uz = (vec[axis] for vec in group.axes)
    if sum(c != 0 for c in (ux, uy, uz)) <= 1:
        terms = [
            (group.lo[k] * group.axes[k][axis], group.hi[k] * group.axes[k][axis])
            for k in range(3)
        ]
        return (
            origin + sum(min(t) for t in terms),
            origin + sum(max(t) for t in terms),
        )
    pad_lo = min(0.0, ux) + min(0.0, uy) + min(0.0, uz)
    pad_hi = max(0.0, ux) + max(0.0, uy) + max(0.0, uz)
    vals = [x * ux + y * uy + z * uz for x, y, z in group.cells]
    return origin + min(vals) + pad_lo, origin + max(vals) + pad_hi


def rig_envelope_mm(rig, models):
    """Return physical XYZ dimensions in mm for occupied cells plus GLB meshes."""
    if not rig:
        raise ValueError("empty rig")
    lo, hi = [math.inf] * 3, [-math.inf] * 3
    for group, model in zip(rig, models, strict=True):
        origin, axes = group.origin, group.axes
        ax, ay, az = axes
        for a in range(3):
            g_lo, g_hi = _group_axis_bounds(group, a)
            lo[a], hi[a] = min(lo[a], g_lo), max(hi[a], g_hi)
        for pieces in model.parts.values():
            for piece in pieces:
                for poly, _ in piece:
                    for x, y, z in poly:
                        for a in range(3):
                            v = origin[a] + x * ax[a] + y * ay[a] + z * az[a]
                            lo[a], hi[a] = min(lo[a], v), max(hi[a], v)
    return [(b - a) * rig[0].mm for a, b in zip(lo, hi)]


def check_kind(grid, baseline_dir, candidate_dir, kind):
    if kind not in stock_fleet.ART:
        return {"ok": False, "reasons": ["not a registered stock_fleet kind"]}
    base_path = baseline_dir / f"{kind}.glb"
    cand_path = candidate_dir / f"{kind}.glb"
    reasons = []
    if not base_path.is_file():
        reasons.append("missing baseline")
    if not cand_path.is_file():
        reasons.append("missing candidate")
    if reasons:
        return {"ok": False, "reasons": reasons}
    stage = "grid"
    try:
        rig = list(stock_fleet.load(grid, kind))
        if not rig:
            raise ValueError("empty rig")
        spec = fleet_glb.descriptor(grid, kind, rig)
        stage = "baseline"
        base_models = list(fleet_glb.read(base_path, spec))
        if len(base_models) != len(rig):
            raise ValueError(f"group count {len(base_models)} != {len(rig)}")
        stage = "candidate"
        cand_models = list(fleet_glb.read(cand_path, spec))
        if len(cand_models) != len(rig):
            raise ValueError(f"group count {len(cand_models)} != {len(rig)}")
    except (OSError, ValueError, LookupError, TypeError, struct.error) as exc:
        return {"ok": False, "reasons": [f"{stage} error: {exc}"]}
    base_sha = hashlib.sha256(base_path.read_bytes()).hexdigest()
    cand_sha = hashlib.sha256(cand_path.read_bytes()).hexdigest()
    if base_sha == cand_sha or all(
        b.parts == c.parts for b, c in zip(base_models, cand_models, strict=True)
    ):
        reasons.append("identical candidate")
    base_mm = rig_envelope_mm(rig, base_models)
    cand_mm = rig_envelope_mm(rig, cand_models)
    ratios = [c / b if b > 0 else 0.0 for b, c in zip(base_mm, cand_mm)]
    diffs = [abs(c - b) / b if b > 0 else 1.0 for b, c in zip(base_mm, cand_mm)]
    for axis, b_val, diff in zip(AXES, base_mm, diffs):
        if b_val <= 0:
            reasons.append(f"axis {axis} non-positive baseline")
        elif diff > MAX_REL_DIFF:
            reasons.append(f"axis {axis} diff {diff:.1%} > {MAX_REL_DIFF:.0%}")
    return {
        "ok": not reasons,
        "root_mm": rig[0].mm,
        "groups": len(rig),
        "baseline_mm": [round(v, 2) for v in base_mm],
        "candidate_mm": [round(v, 2) for v in cand_mm],
        "ratio": [round(v, 4) for v in ratios],
        "rel_diff": [round(v, 4) for v in diffs],
        "max_rel_diff": round(max(diffs), 4),
        "baseline_sha256": base_sha,
        "candidate_sha256": cand_sha,
        "reasons": reasons,
    }


def format_summary(report):
    passed = report["checked"] - report["failed"]
    kind_w = max(14, max((len(k) for k in report["models"]), default=14))
    lines = [
        (
            f"Assembly refit: {passed}/{report['checked']} passed "
            f"(limit {report['limit']:.0%})"
        ),
        (
            f"STATUS  {'KIND':<{kind_w}}  BASE_MM (X x Y x Z)     "
            "CAND_MM (X x Y x Z)     RATIO (X / Y / Z)      MAX_DIFF"
        ),
    ]
    for kind, row in report["models"].items():
        status = "PASS" if row["ok"] else "FAIL"
        if "baseline_mm" not in row:
            lines.append(f"{status:<6}  {kind:<{kind_w}}  {', '.join(row['reasons'])}")
            continue
        b = " x ".join(f"{v:5.0f}" for v in row["baseline_mm"])
        c = " x ".join(f"{v:5.0f}" for v in row["candidate_mm"])
        r = " / ".join(f"{v:.3f}" for v in row["ratio"])
        tail = f"  [{', '.join(row['reasons'])}]" if row["reasons"] else ""
        lines.append(
            f"{status:<6}  {kind:<{kind_w}}  {b:<22}  {c:<22}  "
            f"{r:<21}  {row['max_rel_diff']:5.1%}{tail}"
        )
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--grid", "--baseline", "--candidate", "--out"):
        parser.add_argument(flag, type=Path, required=True)
    parser.add_argument("kinds", nargs="*")
    args = parser.parse_args()
    kinds = list(dict.fromkeys(args.kinds)) if args.kinds else REGISTERED_KINDS
    models = {
        k: check_kind(args.grid, args.baseline, args.candidate, k) for k in kinds
    }
    failed = sum(not row["ok"] for row in models.values())
    report = {
        "limit": MAX_REL_DIFF,
        "passed": failed == 0,
        "checked": len(models),
        "failed": failed,
        "models": models,
    }
    text = format_summary(report)
    out = args.out
    if out.is_dir() or not out.suffix:
        json_path, text_path = out / "summary.json", out / "summary.txt"
    else:
        json_path = out if out.suffix.lower() == ".json" else out.with_suffix(".json")
        text_path = out.with_suffix(".txt") if json_path == out else out
    json_path.parent.mkdir(parents=True, exist_ok=True)
    payload = json.dumps(report, indent=2) + "\n"
    json_path.write_text(payload, encoding="utf-8", newline="\n")
    text_path.write_text(text, encoding="utf-8", newline="\n")
    sys.stdout.write(text)
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
