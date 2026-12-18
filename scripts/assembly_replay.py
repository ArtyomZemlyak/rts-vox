#!/usr/bin/env python3
"""Export linked studio-assemblies traces into a portable Parts.html replay."""

from __future__ import annotations

import argparse
import base64
import json
import math
import re
import struct
import sys
from collections.abc import Iterator
from pathlib import Path

Key = tuple[int, int, int]
Pose = tuple[tuple[float, float, float], ...]
WORLD_ORIGIN = (25.6, 8.0, 25.6)
POSE_SCALE, EVENT_SCALE = 100000.0, 10.0
STAY_STEP = MAX_UINT16 = 65535
DEFAULT_MAX_MATRICES = 2048
BUNDLE_MARKER = "/*__BUNDLE__*/null"
CASE_ID_RE, HEX_RE = re.compile(r"^[a-z0-9][a-z0-9-]*$"), re.compile(r"^[0-9a-fA-F]+$")
STEPS_HEADER = "step,tick,alive,live,cells,parts,flying,big,grams,source_cells,hash".split(",")
PACK_CELL, PACK_MAT4 = struct.Struct("<8H").pack_into, struct.Struct("<16f").pack_into


def csv_rows(path: Path) -> Iterator[tuple[int, list[str]]]:
    if not path.is_file():
        raise ValueError(f"missing {path.name}: {path}")
    with path.open(encoding="utf-8") as fh:
        for lineno, raw in enumerate(fh, 1):
            if line := raw.strip():
                yield lineno, line.split(",")


def read_steps(path: Path) -> tuple[list[list[int]], list[int], int]:
    if (first := next(it := csv_rows(path), None)) is None or first[1] != STEPS_HEADER:
        raise ValueError(f"invalid or empty steps.csv: {path}")
    steps_out: list[list[int]] = []
    total = prev_tick = prev_cells = prev_parts = 0
    for idx, (lineno, cols) in enumerate(it):
        if len(cols) != 11 or not HEX_RE.fullmatch(cols[10]):
            raise ValueError(f"{path}:{lineno}: invalid steps.csv row")
        step, tick, alive, live, cells, parts, flying, big, grams, src = (int(v) for v in cols[:10])
        if step != idx or tick < 0 or (idx and tick != prev_tick + 1) or alive not in (0, 1) or min(live, cells, parts, flying, big, grams, src) < 0:
            raise ValueError(f"{path}:{lineno}: invalid step/tick/alive or negative count")
        if idx == 0 and (live <= 0 or cells or parts or flying or big or src):
            raise ValueError(f"{path}: invalid step 0 counts")
        total = live if idx == 0 else total
        if live + cells != total or cells < prev_cells or parts < prev_parts or src != cells:
            raise ValueError(f"{path}:{lineno}: inconsistent live/cells/parts/source_cells")
        if flying > parts or big > cells or parts > cells or (cells > 0 and (parts == 0 or big == 0)):
            raise ValueError(f"{path}:{lineno}: invalid parts/flying/big bounds")
        prev_tick, prev_cells, prev_parts = tick, cells, parts
        steps_out.append([live, cells, parts, flying, big])
    if not steps_out or len(steps_out) >= STAY_STEP:
        raise ValueError(f"{path}: invalid step count {len(steps_out)}")
    return steps_out, [s[1] for s in steps_out], total


def read_cells(
    path: Path, num_steps: int, steps_out: list[list[int]], source_counts: list[int], total: int,
) -> tuple[list[str], dict[str, int], dict[tuple[int, int, int, int], str], list[list[int]]]:
    cell_idx: dict[tuple[int, int, int, int], int] = {}
    cell_part: dict[tuple[int, int, int, int], str] = {}
    name_stats: dict[str, list[int]] = {}
    rows: list[list[int]] = []
    dep_at_step = [0] * num_steps
    for lineno, cols in csv_rows(path):
        if len(cols) == 10:
            step, grp, seg, layer, x, y, z = (int(v) for v in cols[:7])
            name, finish, part = cols[7].strip(), int(cols[8]), int(cols[9])
            if step or grp or seg < 0 or layer not in (0, 1) or not name or part < 0 or min(x, y, z, finish) < 0 or max(x, y, z, finish) > MAX_UINT16:
                raise ValueError(f"{path}:{lineno}: invalid initial cell row")
            if (key := (seg, x, y, z)) in cell_idx:
                raise ValueError(f"{path}:{lineno}: duplicate initial cell {key}")
            cell_idx[key], cell_part[key] = len(rows), name
            rows.append([seg, layer, x, y, z, finish, 0, layer, STAY_STEP])
            name_stats[name] = [min(st[0], seg), st[1] + 1] if (st := name_stats.get(name)) else [seg, 1]
        elif len(cols) == 7:
            step, grp, seg, layer, x, y, z = (int(v) for v in cols)
            if not (1 <= step < num_steps) or grp <= 0 or seg < 0 or layer not in (0, 1):
                raise ValueError(f"{path}:{lineno}: invalid departure row")
            if (idx := cell_idx.get((seg, x, y, z))) is None or rows[idx][8] != STAY_STEP:
                raise ValueError(f"{path}:{lineno}: unknown or duplicate departure")
            rows[idx][6], rows[idx][7], rows[idx][8] = grp, layer, step
            dep_at_step[step] += 1
        else:
            raise ValueError(f"{path}:{lineno}: expected 10 or 7 columns")
    cum = 0
    for s, d in enumerate(dep_at_step):
        cum += d
        if cum != source_counts[s] or cum != steps_out[s][1]:
            raise ValueError(f"{path}: step {s} departed {cum} != steps.csv ({steps_out[s][1]})")
    if len(rows) != total or len(name_stats) > MAX_UINT16 + 1 or total - cum != steps_out[-1][0]:
        raise ValueError(f"{path}: cell/part count mismatch with steps.csv")
    names = sorted(name_stats, key=lambda n: (name_stats[n][0], -name_stats[n][1], n))
    name_to_id = {n: i for i, n in enumerate(names)}
    for row in rows:
        row.append(name_to_id[cell_part[(row[0], row[2], row[3], row[4])]])
    return names, name_to_id, cell_part, rows


def read_frames(
    path: Path, num_steps: int, key_slot: dict[Key, int], active: dict[Key, list[int]],
) -> tuple[bytes, dict[Key, Pose], tuple[float, float, float]]:
    nt = len(key_slot)
    buf, seen = bytearray(num_steps * nt * 64), bytearray(num_steps * nt)
    step0_live: dict[Key, Pose] = {}
    root_bx: tuple[float, float, float] | None = None
    ox0, oy0, oz0, inv = *WORLD_ORIGIN, 1.0 / POSE_SCALE
    for lineno, cols in csv_rows(path):
        if len(cols) != 17:
            raise ValueError(f"{path}:{lineno}: expected 17 columns")
        step, grp, seg, layer, rest = (int(v) for v in cols[:5])
        if not (0 <= step < num_steps) or grp < 0 or seg < 0 or layer not in (0, 1) or rest not in (0, 1):
            raise ValueError(f"{path}:{lineno}: invalid frame header")
        v = [int(c) * inv for c in cols[5:17]]
        key, slot = (grp, seg, layer), key_slot.get((grp, seg, layer))
        if slot is None and grp > 0:
            raise ValueError(f"{path}:{lineno}: unexpected fragment frame {(step, key)}")
        tx, ty, tz = v[0] - ox0, v[1] - oy0, v[2] - oz0
        bx, by, bz = (v[3], v[4], v[5]), (v[6], v[7], v[8]), (v[9], v[10], v[11])
        if step == 0 and key == (0, 0, 0):
            if root_bx is not None:
                raise ValueError(f"{path}:{lineno}: duplicate root frame at step 0")
            root_bx = bx
        if slot is None:
            continue
        if seen[idx := step * nt + slot]:
            raise ValueError(f"{path}:{lineno}: duplicate frame {(step, key)}")
        seen[idx] = 1
        PACK_MAT4(buf, idx * 64, *bx, 0.0, *by, 0.0, *bz, 0.0, tx, ty, tz, 1.0)
        if step == 0 and grp == 0:
            step0_live[key] = (bx, by, bz, (tx, ty, tz))
    if root_bx is None or math.hypot(*root_bx) <= 0.0:
        raise ValueError(f"{path}: missing or degenerate root pose at step 0")
    for key, slot in key_slot.items():
        start, end = active[key]
        if 0 in (col := seen[start * nt + slot : end * nt + slot : nt]):
            raise ValueError(f"{path}: missing active pose for {key} at step {start + col.index(0)}")
    return bytes(buf), step0_live, root_bx


def read_events(path: Path, num_steps: int) -> list[list[int | float]]:
    ox0, oy0, oz0 = WORLD_ORIGIN
    events: list[list[int | float]] = []
    for lineno, cols in csv_rows(path):
        if len(cols) != 5:
            raise ValueError(f"{path}:{lineno}: expected 5 columns")
        step, ex, ey, ez, power = (int(v) for v in cols)
        if not (0 <= step < num_steps) or power < 0:
            raise ValueError(f"{path}:{lineno}: invalid event step or power")
        events.append([step, round(ex / EVENT_SCALE - ox0, 4), round(ey / EVENT_SCALE - oy0, 4), round(ez / EVENT_SCALE - oz0, 4), power])
    return events


def compute_bounds(
    rows: list[list[int]], step0_live: dict[Key, Pose], root_bx: tuple[float, float, float],
) -> tuple[list[float], float, float]:
    half = {k: tuple(0.5 * (abs(bx[j]) + abs(by[j]) + abs(bz[j])) for j in range(3)) for k, (bx, by, bz, _) in step0_live.items()}
    mn, mx = [math.inf] * 3, [-math.inf] * 3
    for seg, layer, x, y, z, *_ in rows:
        bx, by, bz, t = step0_live[k := (0, seg, layer)]
        h, cx, cy, cz = half[k], x + 0.5, y + 0.5, z + 0.5
        for j in range(3):
            p = t[j] + bx[j] * cx + by[j] * cy + bz[j] * cz
            mn[j], mx[j] = min(mn[j], p - h[j]), max(mx[j], p + h[j])
    return [round((mn[j] + mx[j]) * 0.5, 5) for j in range(3)], round(max(mx[j] - mn[j] for j in range(3)), 5), round(math.hypot(*root_bx), 6)


def resolve_bindings(bindings: object, case_id: str, kind: str) -> list[dict]:
    if bindings is None:
        return []
    if not isinstance(bindings, (dict, list)):
        raise TypeError("bindings JSON must be an object or array")
    data: object = bindings
    if isinstance(data, dict) and case_id not in data and kind not in data:
        data = next((data[w] for w in ("bindings", "units", "kinds", "cases") if isinstance(data.get(w), (dict, list))), data)
    if isinstance(data, dict):
        hit = data[case_id] if case_id in data else data.get(kind)
        if hit is None:
            low = {str(k).lower(): v for k, v in data.items()}
            hit = low[case_id.lower()] if case_id.lower() in low else low.get(kind.lower())
        return next((hit[k] for k in ("frames", "segments", "parts") if isinstance(hit.get(k), list)), []) if isinstance(hit, dict) else (hit if isinstance(hit, list) else [])
    if data and isinstance(data[0], dict) and ("kind" in data[0] or "id" in data[0]):
        hit = next((x for x in data if isinstance(x, dict) and (x.get("id") == case_id or x.get("kind") == kind)), None)
        return next((hit[k] for k in ("frames", "bindings", "segments") if isinstance(hit.get(k), list)), []) if hit else []
    return [x for x in data if isinstance(x, dict)]


def build_bonds(
    entries: list[dict], name_to_id: dict[str, int], cell_part: dict[tuple[int, int, int, int], str],
) -> list[list[str | int]]:
    totals: dict[tuple[str, str], int] = {}
    def add(a: str, b: str, count: int) -> None:
        if count > 0 and a != b and a in name_to_id and b in name_to_id:
            pair = (a, b) if name_to_id[a] < name_to_id[b] else (b, a)
            totals[pair] = totals.get(pair, 0) + count
    for entry in entries:
        if not isinstance(entry, dict):
            raise TypeError("binding entry must be a JSON object")
        links, sockets = ([] if entry.get(k) is None else entry[k] for k in ("links", "sockets"))
        if not isinstance(links, list) or not isinstance(sockets, list):
            raise TypeError("binding links and sockets must be lists")
        for link in links:
            if not isinstance(link, dict) or isinstance(pins := link.get("pins", 0), bool) or not isinstance(pins, (int, list)):
                raise TypeError("invalid binding link")
            add(str(link.get("a", "")), str(link.get("b", "")), pins if isinstance(pins, int) else len(pins))
        fid, pid = int(entry.get("frame", 0)), int(entry.get("parent", 0))
        for sock in sockets:
            if not isinstance(sock, (list, tuple)) or not all(isinstance(p, (list, tuple)) for p in sock):
                raise TypeError(f"invalid socket type: {sock!r}")
            if len(sock) != 2 or len(sock[0]) != 3 or len(sock[1]) != 3:
                raise ValueError(f"invalid socket shape: {sock!r}")
            if (a := cell_part.get((pid, *(int(v) for v in sock[0])))) and (b := cell_part.get((fid, *(int(v) for v in sock[1])))):
                add(a, b, 1)
    return [[a, b, c] for (a, b), c in sorted(totals.items(), key=lambda kv: (name_to_id[kv[0][0]], name_to_id[kv[0][1]]))]


def load_clip(out_path: Path, case_id: str, embed: bool, no_video: bool) -> str:
    if no_video:
        return ""
    if not (video := out_path.parent / "video" / f"{case_id}.mp4").is_file() or video.stat().st_size == 0:
        raise ValueError(f"missing or empty video for case {case_id}: {video}")
    return f"video/{case_id}.mp4" if not embed else "data:video/mp4;base64," + base64.b64encode(video.read_bytes()).decode("ascii")


def build_case(
    entry: dict, manifest_dir: Path, bindings: object, out_path: Path, embed: bool, no_video: bool, max_matrices: int,
) -> tuple[dict, str]:
    if not (1 <= max_matrices <= MAX_UINT16 + 1):
        raise ValueError(f"max_matrices must be in 1..{MAX_UINT16 + 1}")
    cid, kind, title, sub, linked_raw = (entry.get(k, "" if k == "sub" else None) for k in ("id", "kind", "title", "sub", "linked"))
    if not all(isinstance(v, str) for v in (cid, kind, title, sub, linked_raw)):
        raise TypeError("case fields id, kind, title, sub, linked must be strings")
    kind, title, linked_raw = kind.strip(), title.strip(), linked_raw.strip()
    if not CASE_ID_RE.match(cid) or not kind or not title or not linked_raw:
        raise ValueError(f"invalid case metadata for {cid!r}")
    if not (linked := Path(linked_raw) if Path(linked_raw).is_absolute() else (manifest_dir / linked_raw).resolve()).is_dir():
        raise ValueError(f"case {cid}: linked directory not found: {linked}")
    steps_out, source_counts, total = read_steps(linked / "steps.csv")
    num_steps = len(steps_out)
    names, name_to_id, cell_part, rows = read_cells(linked / "cells.csv", num_steps, steps_out, source_counts, total)
    active: dict[Key, list[int]] = {}
    for seg, layer, _x, _y, _z, _fin, grp, dlayer, dep, _pid in rows:
        lk, end = (0, seg, layer), num_steps if dep == STAY_STEP else dep
        active[lk] = [0, max(active[lk][1], end)] if lk in active else [0, end]
        if dep != STAY_STEP:
            dk = (grp, seg, dlayer)
            active[dk] = [min(active[dk][0], dep), num_steps] if dk in active else [dep, num_steps]
    if not (1 <= (nt := len(active)) <= max_matrices):
        raise ValueError(f"case {cid}: matrix count {nt} exceeds max_matrices {max_matrices}")
    key_slot = {k: i for i, k in enumerate(sorted(active))}
    frames_bytes, step0_live, root_bx = read_frames(linked / "frames.csv", num_steps, key_slot, active)
    events = read_events(linked / "events.csv", num_steps)
    center, extent, scale = compute_bounds(rows, step0_live, root_bx)
    cells_buf = bytearray(len(rows) * 16)
    for i, (seg, layer, x, y, z, finish, grp, dlayer, dep, pid) in enumerate(rows):
        init_m = key_slot[(0, seg, layer)]
        PACK_CELL(cells_buf, i * 16, x, y, z, pid, init_m, init_m if dep == STAY_STEP else key_slot[(grp, seg, dlayer)], dep, finish)
    bonds = build_bonds(resolve_bindings(bindings, cid, kind), name_to_id, cell_part)
    case_obj = {
        "id": cid, "title": title, "sub": sub, "kind": kind, "clip": load_clip(out_path, cid, embed, no_video),
        "steps": steps_out, "cells": base64.b64encode(cells_buf).decode("ascii"), "frames": base64.b64encode(frames_bytes).decode("ascii"),
        "names": names, "bonds": bonds, "events": events, "count": len(rows), "nt": nt, "center": center, "extent": extent, "scale": scale,
    }
    return case_obj, f"{cid}: cells={len(rows)} steps={num_steps} nt={nt} frames={len(frames_bytes) / 1048576:.2f}MB bonds={len(bonds)} events={len(events)}"


def render_html(template_path: Path, bundle: dict) -> str:
    if not template_path.is_file() or (tpl := template_path.read_text(encoding="utf-8")).count(BUNDLE_MARKER) != 1:
        raise ValueError(f"missing template or invalid {BUNDLE_MARKER!r} count: {template_path}")
    payload = json.dumps(bundle, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
    for a, b in (("<", "\\u003c"), (">", "\\u003e"), ("&", "\\u0026"), ("\u2028", "\\u2028"), ("\u2029", "\\u2029")):
        payload = payload.replace(a, b)
    return tpl.replace(BUNDLE_MARKER, payload, 1)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Build portable Parts.html from linked assembly traces.")
    ap.add_argument("--manifest", required=True, type=Path, help="UTF-8 manifest JSON path")
    ap.add_argument("--bindings", type=Path, default=None, help="UTF-8 bindings JSON path")
    ap.add_argument("--out", required=True, type=Path, help="Output HTML path (e.g. Parts.html)")
    ap.add_argument("--embed", action="store_true", help="Inline MP4 clips as base64 data URIs")
    ap.add_argument("--no-video", action="store_true", help="Skip video lookup for testing")
    ap.add_argument("--template", type=Path, default=Path(__file__).resolve().with_name("assembly-replay.html"), help="HTML template path")
    ap.add_argument("--max-matrices", type=int, default=DEFAULT_MAX_MATRICES, help="Maximum compacted matrix IDs per case")
    args = ap.parse_args(argv)
    if not (1 <= args.max_matrices <= MAX_UINT16 + 1):
        raise ValueError(f"--max-matrices must be in 1..{MAX_UINT16 + 1}")
    manifest = json.loads((manifest_path := args.manifest.resolve()).read_text(encoding="utf-8"))
    if not isinstance(manifest, dict) or not isinstance(manifest.get("cases"), list):
        raise TypeError("manifest must be a JSON object with a 'cases' array")
    if not manifest["cases"]:
        raise ValueError("manifest 'cases' must be non-empty")
    bindings = json.loads(args.bindings.read_text(encoding="utf-8")) if args.bindings is not None else None
    out_path, seen_ids, cases = args.out.resolve(), set(), []
    for entry in manifest["cases"]:
        if not isinstance(entry, dict) or not isinstance(entry.get("id"), str):
            raise TypeError("each manifest case must be a JSON object with string 'id'")
        if entry["id"] in seen_ids:
            raise ValueError(f"duplicate case id in manifest: {entry['id']}")
        seen_ids.add(entry["id"])
        case_obj, summary = build_case(entry, manifest_path.parent, bindings, out_path, args.embed, args.no_video, args.max_matrices)
        cases.append(case_obj)
        print(summary, file=sys.stderr)
    html = render_html(args.template, {"fps": 20, "cases": cases})
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(html, encoding="utf-8", newline="\n")
    print(f"wrote {out_path} ({len(html.encode('utf-8')) / 1048576:.2f}MB)", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
