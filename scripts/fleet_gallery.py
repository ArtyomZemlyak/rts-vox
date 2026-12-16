"""One-file offline model browser. Bundle actual GLBs and engine-exported grids."""

import argparse
import base64
import hashlib
import json
import re
import struct
import zlib
from math import prod
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FLEET = ROOT / "data/asset-studio/fleet"
VIEWS = ROOT / "scripts/fleet-gallery"
LABELS = {
    "Новые шасси": {
        "Meridian": "Меридиан",
        "Iris": "Ирис",
        "Fumarole": "Фумарола",
    },
    "Техника": {
        "Commander": "Командир",
        "Tank": "Танк",
        "EidolonTank": "Скат",
        "LightningTank": "Электротанк",
        "Strider": "Шагоход",
        "Spider": "Паук",
        "Walker04": "Тяжёлый шагоход",
        "Artillery": "Артиллерия",
        "ArtilleryT2": "Картечная артиллерия",
        "RazlomT3": "Разлом",
        "Crawler": "Краулер",
        "SkobaDrone": "Скоба",
        "PryahaT4": "Пряха",
        "KupelT4": "Купель",
    },
    "Сооружения": {
        "Base": "Командная база",
        "TurretT1": "Турель Т1",
        "TurretT2": "Энерготурель Т2",
        "ArtilleryTurretT2": "Артиллерийская башня",
        "ArtilleryTurretT3": "Осадная башня",
        "NuclearSilo": "Ядерная шахта",
        "GrebenStorage": "Склад «Гребень»",
        **{f"KilFactoryT{i}": f"Киль Т{i}" for i in range(1, 5)},
        **{f"PowerPlantT{i}": f"Электростанция Т{i}" for i in range(1, 4)},
    },
}


def packed(data):
    return base64.b64encode(zlib.compress(data, 6)).decode("ascii")


def links(kind, digest, header):
    """Offer one joint at a time, strictly from this GLB's measured contact graph."""
    report = ROOT / "docs/voxel-studio/metrics/parts.json"
    stats = json.loads(report.read_bytes())[kind.lower()]
    nodes = len(header["nodes"])
    joints = stats["joints"]
    choices = joints["single_breaks"]
    if (
        stats["source_sha256"] != digest
        or stats["nodes"] != nodes
        or stats["crossing_bearing"]
        or joints["missing"]
        or joints["incidental"]
        or {item["link"][1] for item in choices} != set(range(1, nodes + 1))
        or len(choices) != nodes
    ):
        raise ValueError(f"{kind}: check geometry and rebuild fleet_part_contacts.py report")
    return sorted(choices, key=lambda row: row["link"][1])


def model(grid, series, kind, name, category):
    registered = kind in series
    directory = FLEET / kind.lower()
    registration = (grid / (kind + ".json")).read_bytes()
    parts = json.loads(registration)
    paint = (grid / (kind + ".bin")).read_bytes()
    roles = (grid / (kind + ".roles")).read_bytes()
    n = sum(prod(p["size"]) for p in parts)
    occupied = n - roles.count(0)
    mask = bytes(int(i != 0) for i in range(256))
    if (
        len(roles) != n
        or len(paint) != n
        or not occupied
        or roles.translate(mask) != paint.translate(mask)
        or max(roles) > 5
        or max(paint) > 15
    ):
        raise ValueError(f"{kind}: invalid exported layers")
    if registered:
        source = FLEET / "registered" / (kind + ".glb")
        expected = series[kind]["glb_sha256"]
    else:
        source = directory / "model.glb"
        binding = json.loads((directory / "binding.json").read_bytes())
        expected = binding["source_sha256"]
        if occupied != binding["cells"] or parts[0]["size"] != binding["grid"]:
            raise ValueError(f"{kind}: wrong physical registration")
        check_studio_grid(directory, parts, roles, paint)
    glb = source.read_bytes()
    if hashlib.sha256(glb).hexdigest() != expected:
        raise ValueError(f"{kind}: model differs from its binding")
    (length,) = struct.unpack_from("<I", glb, 12)
    header = json.loads(glb[20 : 20 + length])
    if registered:
        template = header["asset"]["extras"]["registration"]["template"]
        if template != hashlib.sha256(registration + paint).hexdigest():
            raise ValueError(f"{kind}: GLB and engine use different templates")
    return {
        "name": name,
        "kind": kind,
        "category": category,
        "registered": registered,
        "joints": [] if registered else links(kind, expected, header),
        "occupied": occupied,
        "frames": parts,
        "glb": packed(glb),
        "cells": packed(paint + roles),
    }


def check_studio_grid(directory, frames, roles, paint):
    """Match every rest cell of a standalone model to its physical owner."""
    source = (directory / "body.ron").read_text(encoding="utf-8")
    raw = bytes.fromhex(re.search(r'voxels:Some\("([a-f0-9]+)"', source)[1])
    root = frames[0]
    nx, ny, nz = root["size"]
    seen = bytearray(len(raw))
    pos = 0
    for part in frames:
        if part["mm"] != root["mm"] or part["axes"] != [[1, 0, 0], [0, 1, 0], [0, 0, 1]]:
            raise ValueError("non-aligned rest frame in Studio preview")
        delta = [v - b for v, b in zip(part["origin"], root["origin"])]
        if any(v != round(v) for v in delta):
            raise ValueError("non-integral origin in Studio preview")
        dx, dy, dz = map(int, delta)
        sx, sy, sz = part["size"]
        for i in range(sx * sy * sz):
            if roles[pos + i]:
                x, y, z = i % sx + dx, i // sx % sy + dy, i // (sx * sy) + dz
                j = (z * ny + y) * nx + x
                if not (0 <= x < nx and 0 <= y < ny and 0 <= z < nz) or seen[j]:
                    raise ValueError("overlapping or escaped cell in Studio preview")
                seen[j] = roles[pos + i] | (paint[pos + i] << 4)
        pos += sx * sy * sz
    if seen != raw:
        raise ValueError(f"{directory.name}: preview cells differ from the shipped volume")


def build(grid, out):
    series = json.loads((FLEET / "series/report.json").read_bytes())
    rows = [
        model(grid, series, kind, name, group)
        for group, items in LABELS.items()
        for kind, name in items.items()
    ]
    if {r["kind"] for r in rows} != set(series).union(LABELS["Новые шасси"]):
        raise ValueError("missing model in the offline browser")
    data = json.dumps(rows, separators=(",", ":"), ensure_ascii=False).replace("<", "\\u003c")
    html = (VIEWS / "index.html").read_text(encoding="utf-8")
    for marker, text in [
        ("/*STYLES*/", (VIEWS / "style.css").read_text(encoding="utf-8")),
        ("/*VIEWER*/", (VIEWS / "viewer.js").read_text(encoding="utf-8")),
        ("/*DATA*/", data),
    ]:
        if html.count(marker) != 1:
            raise ValueError(f"template missing {marker}")
        html = html.replace(marker, text)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(html, encoding="utf-8", newline="\n")
    print(f"{len(rows)} models, {out.stat().st_size} bytes, {out}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--grid", type=Path, required=True, help="studio-volume --fleet directory")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    build(args.grid, args.out)
