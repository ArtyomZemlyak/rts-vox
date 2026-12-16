"""Bundle the offline model inspector, native fixtures and optionally the Windows player."""

import argparse
import base64
import gzip
import hashlib
import json
import shutil
import statistics
import struct
import sys
import zipfile
from pathlib import Path

from measure import CASES, summary
from native import COMMON, HERE, ROOT, digest, model_digest, native_files, read

ASSET = ROOT / "data/asset-studio/meridian"
BASE = "--range data/asset-studio/meridian/scene.ron --view exposed --zoom 1.02"
DETAIL = "--view exposed --zoom 1.08 --paused"
LAUNCH = {
    "01-Meridian": BASE,
    "02-Grid": BASE,
    "03-Rim": f"--load examples/rim-start.bin {DETAIL}",
    "04-Drive": f"--load examples/rim-drive.bin {DETAIL}",
    "05-Wreck": f"--load examples/wreck-start.bin {DETAIL}",
    "06-Fleet": "--load examples/battle.bin --view map --zoom 0.44",
    "07-Fine": BASE.replace("data/asset-studio/meridian", "examples/fine"),
    "08-FineRim": f"--load examples/fine/rim-start.bin {DETAIL}",
    "09-Breach": f"--load examples/breach-start.bin {DETAIL}",
    "10-Dent": f"--load examples/dent.bin {DETAIL}",
    "11-Contact": "--load examples/collision.bin --view map --zoom 0.44 --paused",
    "12-Split": f"--load examples/split-start.bin {DETAIL}",
    "13-Upper": f"--load examples/upper-start.bin {DETAIL}",
}


FIELD_LAUNCH = {
    # Fixture stem, field of view, pause before the first tick.
    "00-Showcase": ("showcase", 2.55, True),
    "14-Iris": ("iris-turn", 1.37, False),
    "15-IrisLeg": ("iris-tear-start", 1.32, True),
    "16-IrisWreck": ("iris-moving-wreck-start", 1.46, True),
    "17-Fumarole": ("fumarole-turn", 1.44, False),
    "18-FumaroleTrack": ("fumarole-tear-start", 1.42, True),
    "19-FumaroleWreck": ("fumarole-moving-wreck-start", 1.5, True),
    "20-Convoy": ("convoy", 0.44, False),
    "21-LowerCells": ("rim", 1.1, True),
    "22-UpperCells": ("upper", 1.1, True),
    "23-IrisCells": ("iris-pivot", 1.32, True),
    "24-FumaroleCells": ("fumarole-pivot", 1.42, True),
    "25-RollStart": ("meridian-drive", 1.14, True),
    "26-RollSixTicks": ("meridian-rolled", 1.14, True),
    "27-RollingWreck": ("meridian-moving-wreck-start", 1.45, True),
    "28-Cascade": ("cascade-start", 2.55, True),
    "29-CascadeRest": ("cascade-remains", 2.55, True),
    "30-Traffic": ("traffic", 0.44, False),
    "31-Column": ("column", 0.44, False),
}
FIELD_STATES = [
    "intact",
    "turn",
    "pivot",
    "edge-start",
    "edge",
    "drive",
    "moved",
    "tear-start",
    "tear",
    "motion-start",
    "motion",
    "wreck-start",
    "wreck",
    "remains",
    "moving-wreck-start",
    "moving-wreck",
    "moving-remains",
    "carried-start",
    "carried",
]


def field_assets(out, field, files):
    def copy(src, dest):
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dest)
        files.add(dest)

    examples = out / "examples"
    for trace in [
        "cascade.csv",
        "traffic-trajectory.csv",
        "convoy-trajectory.csv",
        "column-trajectory.csv",
    ]:
        copy(field / trace, out / "source" / "physics" / trace)
    for item in [
        "convoy.bin",
        "showcase.bin",
        "convoy.hash",
        "traffic.bin",
        "traffic.hash",
        "column.bin",
        "column.hash",
        "cascade-start.bin",
        "cascade-remains.bin",
        "cascade-start.hash",
    ]:
        copy(field / item, examples / item)
    for key in ["drive", "rolled", "edge-start", "edge", "moving-wreck-start", "moving-remains"]:
        copy(field / "meridian" / (key + ".bin"), examples / ("meridian-" + key + ".bin"))
    for name in ("iris", "fumarole"):
        asset = ASSET.parent / name
        info = read(asset / "binding.json")
        source = out / "source" / name
        if (
            digest(asset / "model.glb") != info["source_hash"]
            or digest(asset / "model.vxp") != info["pack_hash"]
        ):
            raise ValueError(f"{name} source does not match the sidecar")
        if digest(ASSET.parent / "foundry/access.jpg") != info["images"]["rear_panel"]["hash"]:
            raise ValueError(f"{name} rear panel differs from the original generation")
        for stem, hash_ in info["images"]["source"].items():
            if digest(asset / (stem + ".jpg")) != hash_:
                raise ValueError(f"{name}/{stem} registration is stale")
            for ext in [".jpg", ".txt"]:
                copy(asset / (stem + ext), source / (stem + ext))
        copy(asset / "model.glb", source / "model.glb")
        for f in ["model.vxp", "scene.ron", "binding.json"]:
            copy(asset / f, out / "data" / "asset-studio" / name / f)
        for key in FIELD_STATES:
            copy(field / name / (key + ".bin"), examples / (name + "-" + key + ".bin"))
    for name in ["iris", "fumarole", "meridian"]:
        folder = field / name
        logs = [*sorted(folder.glob("*.csv")), folder / "handover.txt"]
        for file in logs:
            copy(file, out / "source" / "physics" / name / file.name)
    for f in ("panels.jpg", "panels.txt", "normals.jpg", "normals.txt", "access.jpg", "access.txt"):
        copy(ASSET.parent / "foundry" / f, out / "source" / "materials" / f)


def verify_inputs(out, rows):
    """Keep clips, timing samples and saved worlds from the same build together."""
    cache = {}
    if not rows:
        raise ValueError("Missing validation records")
    for row in rows:
        fixture, pitch = row["settings"][:2]
        if pitch not in (100, 200) or not fixture.replace("-", "").isalnum():
            raise ValueError("Unexpected game inputs")
        folder, model = native_files(pitch, fixture)
        base = out / folder
        if row["model"] != model_digest(out, model, cache):
            raise ValueError(f"Stale model in validation data for {fixture}")
        for field, path in (
            ("build", out / "RTS-VOX.exe"),
            ("fixture", base / (fixture + ".bin")),
        ):
            if path not in cache:
                cache[path] = digest(path)
            if row[field] != cache[path]:
                raise ValueError(f"Stale {field} in validation data for {path.name}")


def measured_runs(out, reports):
    """Check summaries against recorded inputs, even when adding another resolution."""
    combined = []
    resolutions = set()
    states = {}
    stats = None
    for report in reports:
        rows = read(report.with_name("runs.json"))
        verify_inputs(out, rows)
        pairs = {}
        for row in rows:
            case = row["case"]
            if case not in CASES or row["settings"] != list(CASES[case]):
                raise ValueError(f"Different profile settings in {report}")
            pairs.setdefault((case, row["pair"]), []).append(row["view"])
        for (case, number), views in pairs.items():
            control = "plain" if case == "atlas" else "voxels"
            if sorted(views) != sorted([control, "mesh"]):
                raise ValueError(f"Incomplete or repeated pair for {case} #{number}")
        view = summary(rows)
        if read(report) != view:
            raise ValueError(f"{report} differs from its timing data")
        first = rows[0]
        if first["resolution"] in resolutions:
            raise ValueError("Supply one timing report per resolution")
        resolutions.add(first["resolution"])
        for row in rows:
            key = row["fixture"], *row["ticks"]
            if states.setdefault(key, row["hash"]) != row["hash"]:
                raise ValueError(f"Different simulation result at {key}")
        if stats is None:
            stats = view
        else:
            a = combined[0]
            if (first["device"], first["backend"]) != (a["device"], a["backend"]):
                raise ValueError("Supply timings from the same graphics adapter")
            size = first["resolution"].replace(",", " × ")
            for item in view["rows"]:
                item["cells"][0] += f" · {size}"
            stats["rows"].extend(view["rows"])
            stats["method"] += f" Отдельно указаны замеры при {size}."
        combined.extend(rows)
    frames = sum(r["frames"]["n"] for r in combined)
    slow = sum(r["over_60hz"] for r in combined)
    dropped = int(sum(r["dropped"] for r in combined))
    stats["note"] += (
        f" Интервалы длиннее 1/60 секунды встретились в {slow} случаях из {frames}."
        f" Пропущено тактов симуляции — {dropped}."
    )
    for key, name in (("wreck", "ровера"), ("leg", "«Ириса»"), ("hinge", "«Фумаролы»")):
        wrecks = [r for r in combined if r["case"] == key and r["resolution"] == "1920,1080"]
        if not wrecks or not all(r.get("impact") for r in wrecks):
            continue

        def median_impact(view, rows=wrecks):
            value = statistics.median(
                r["impact"][0]["next_interval_ms"] for r in rows if r["view"] == view
            )
            return f"{value:.2f}".replace(".", ",")

        stats["note"] += (
            f" Первый кадр разрушения {name} при 1080p в медиане занял {median_impact('mesh')} мс"
            f" в 3D и {median_impact('voxels')} мс в F3."
        )
    stats["runs"] = "source/runs.json"
    (out / stats["runs"]).write_text(
        json.dumps(combined, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    return stats


def package_files(out, game, files, field=None):
    for source in (ROOT / "data").glob("range-*.ron"):
        shutil.copyfile(source, out / "data" / source.name)
        files.add(out / "data" / source.name)
    if game:
        shutil.copyfile(game, out / "RTS-VOX.exe")
    files.add(out / "RTS-VOX.exe")
    launch = dict(LAUNCH)
    if field:
        field_assets(out, field, files)
        for title, (name, zoom, pause) in FIELD_LAUNCH.items():
            camera = "map" if name in ("convoy", "traffic", "column") else "exposed"
            launch[title] = f"--load examples/{name}.bin --view {camera} --zoom {zoom}" + (
                " --paused" if pause else ""
            )
    for title, option in launch.items():
        files.add(out / f"{title}.cmd")
        fixture = FIELD_LAUNCH[title][0] if title in FIELD_LAUNCH else ""
        _, pack = native_files(100 if "Fine" in title else 200, fixture)
        mode = "voxels" if title.endswith("Cells") else "mesh"
        (out / f"{title}.cmd").write_text(
            "\n".join(
                [
                    "@echo off",
                    "setlocal",
                    'cd /d "%~dp0"',
                    f'set "RTS_VOX_MODEL={mode}"',
                    'set "RTS_VOX_MODEL_ATLAS=on"',
                    f'set "RTS_VOX_MODEL_PACK={pack}"',
                    f'set "RTS_VOX_GRID={int("Grid" in title)}"',
                    f"RTS-VOX.exe {COMMON} {option} %*",
                    "exit /b %errorlevel%",
                    "",
                ]
            ),
            encoding="ascii",
            newline="\r\n",
        )


def silhouettes():
    """Keep 1 cm scans of the original closed solids, independent of voxelization."""
    sys.path.insert(0, str(HERE.parent))
    import mesh_accuracy as accuracy
    import mesh_to_studio as mesh

    original = mesh.load_glb(ASSET / "meridian.glb")
    views = {}
    for key, a, b, sheet in accuracy.projections(original):
        stride = max((bits.bit_length() + 7) // 8 for bits in sheet.values())
        height = max(sheet) + 1
        data = b"".join(sheet.get(y, 0).to_bytes(stride, "little") for y in range(height))
        views[key] = [a, b, stride, height, base64.b64encode(data).decode()]
    return views


def material_table(path):
    model = path.read_bytes()
    size = struct.unpack_from("<I", model, 12)[0]
    doc = json.loads(model[20 : 20 + size])
    palette = {}
    for mat in doc["materials"]:
        pbr = mat["pbrMetallicRoughness"]
        palette[mat["extras"]["finish"]] = [
            *pbr["baseColorFactor"][:3],
            pbr["metallicFactor"],
            pbr["roughnessFactor"],
        ]
    return palette


def visual_projections(source, binding):
    """Project the original GLB only. The client overlays decoded gameplay cells."""
    if str(HERE.parent) not in sys.path:
        sys.path.insert(0, str(HERE.parent))
    from mesh_to_studio import load_glb
    from studio_silhouette import PLANES, silhouette

    groups = load_glb(source)
    size = binding["size"]
    result = {}
    for view, axes in PLANES.items():
        rows = silhouette(groups, size, binding["pitch_mm"], 8, axes)
        mask = b"".join(row.to_bytes(size[axes[0]], "little") for row in rows)
        result[view] = [axes, base64.b64encode(mask).decode()]
    return result


def field_models(out):
    """Provide one rest pose per source. Reuse the game's VXP cells, faces and caps."""
    from field_media import RIGS, TITLES, inventory

    rigs = {}
    for key in RIGS:
        root = out / "data/asset-studio" / key
        binding = read(root / "binding.json")
        source = out / "source" / ("meridian.glb" if key == "meridian" else key + "/model.glb")
        if (
            digest(source) != binding["source_hash"]
            or digest(root / "model.vxp") != binding["pack_hash"]
        ):
            raise ValueError(f"{key} drawing or cell pack has changed")
        pieces, occupied, settled = inventory(out, key, "moving-remains")
        if not settled or occupied != binding["cells"]:
            raise ValueError(f"Incomplete moving-wreck inventory for {key}")
        detached, lost, _ = inventory(out, key, "tear")
        if sum(g["cells"] for g in binding["groups"]) != binding["cells"]:
            raise ValueError(f"Inconsistent groups for {key}")
        rigs[key] = {
            "name": TITLES[key],
            "palette": material_table(source),
            "source": source.relative_to(out).as_posix(),
            "binding": (root / "binding.json").relative_to(out).as_posix(),
            "pieces": pieces,
            "tear": {"pieces": detached, "cells": lost},
            "groups": len(binding["groups"]),
            "cells": binding["cells"],
            "triangles": sum(g["pristine_triangles"] for g in binding["groups"]),
            "comparison": binding.get("comparison"),
            "masks": visual_projections(source, binding),
            "pitch": binding["pitch_mm"],
            "pack": base64.b64encode(
                gzip.compress((root / "model.vxp").read_bytes(), compresslevel=6, mtime=0)
            ).decode(),
        }
    return rigs


def publish_switches(out, evidence, files):
    switches = read(evidence)
    required = {
        "showcase",
        "rim",
        "iris-moving-remains",
        "fumarole-moving-remains",
        "convoy",
        "cascade-remains",
        "column",
    }
    if not required.issubset(switches):
        raise ValueError("Missing an individual or mixed-scene switch check")
    for fixture in switches:
        batch = switches[fixture]
        rows = batch["records"]
        if [row["mode"] for row in rows] != ["live", "mesh", "voxels"]:
            raise ValueError(f"{fixture} needs live and reference recordings")
        if any(row["scene"] != fixture for row in rows):
            raise ValueError(f"Wrong scenario for {fixture}")
        verify_inputs(out, [{**row, "settings": [fixture, 200]} for row in rows])
        results = batch["frames"]
        if [r["frame"] for r in results] != list(range(7, 33)):
            raise ValueError(f"Incomplete switch evidence for {fixture}")
        modes = [r["mode"] for r in results]
        changes = [v for i, v in enumerate(modes) if i == 0 or v != modes[i - 1]]
        first = next((i for i, r in enumerate(results) if r["label"] > 550), None)
        if (
            changes != ["3D", "F3", "3D"]
            or first != modes.index("F3")
            or min(r["contrast"] for r in results) < 500
        ):
            raise ValueError(f"Delayed or invalid geometry in {fixture}")
    published = out / "source" / "switches.json"
    shutil.copyfile(evidence, published)
    files.add(published)


def publish_surfaces(out, folder, files):
    """Report ray errors only on the exact packs that ship with this viewer."""
    depth = read(folder / "depth.json")
    angles = read(folder / "angles.json")
    contacts = read(folder / "contacts.json")
    if len(angles["angles"]) != 12 or angles["rayStepMm"] != 25:
        raise ValueError("Missing off-axis views")
    results = {}
    for name in ("iris", "fumarole", "meridian", "fine"):
        root = out / "examples" / "fine" if name == "fine" else out / "data/asset-studio" / name
        expected = digest(root / "model.vxp")
        variants = (
            ("intact", "rim", "upper", "breach") if name in ("meridian", "fine") else ("intact",)
        )
        for state in variants:
            row = depth[name + "-" + state]
            if row["model"] != expected or row["step"] != 25 or row["rays"] <= 0:
                raise ValueError(f"Stale geometry evidence for {name} {state}")
        if name not in ("meridian", "fine"):
            report = angles[name]
            final = report["fitted"]
            if (
                final["principal"] != depth[name + "-intact"]
                or final["model"] != expected
                or report["glb"] != digest(out / "source" / name / "model.glb")
            ):
                raise ValueError(f"Off-axis tests used a different model for {name}")
            results[name] = [
                [r["principal"]["depthMm"]["p95"], r["angled"]["p95"]]
                for r in (report["volume"], final)
            ]
    by_view = {(r["pitch"], r["name"]): r for r in contacts}
    if len(contacts) != 10 or any(
        (pitch, state) not in by_view
        for pitch in (100, 200)
        for state in ("dent", "chip", "breach", "rim", "upper")
    ):
        raise ValueError("Wheel contact evidence incomplete")
    for filename in ("depth.json", "angles.json", "contacts.json"):
        target = out / "source" / filename
        shutil.copyfile(folder / filename, target)
        files.add(target)
    return results


def field_page(out, folder, files, trace, evidence=None):
    from field_media import FPS, STAGES, sources
    from traces import publish

    target = out / "media" / "field"
    target.mkdir(exist_ok=True)
    rigs = field_models(out)
    publish(out, rigs, trace, files)
    if evidence:
        for name, stats in publish_surfaces(out, evidence, files).items():
            rigs[name]["contact"] = stats
    info = read(folder / "field.json")
    if info.get("fps") != FPS or set(info["stages"]) != set(STAGES):
        raise ValueError("Invalid native programme")
    rows = info["inputs"]
    verify_inputs(out, rows)
    # Check order and recording settings as well as file hashes. An image
    # of the other camera from the same world is not interchangeable.
    expected = [(k, [s, mm, z, m, g, n]) for k, (s, n, m, g, mm, z) in sources()]
    if [(r["scene"], r["settings"]) for r in rows] != expected:
        raise ValueError("Invalid camera, frame count, mode or source order")

    def copy(asset, dest):
        shutil.copyfile(asset, dest)
        files.add(dest)

    for tag, (_, ticks, _) in STAGES.items():
        name = tag + (".mp4" if ticks else ".jpg")
        row = info["stages"][tag]
        if row["file"] != name or row["ticks"] != ticks or digest(folder / name) != row["sha256"]:
            raise ValueError(f"Stale paired media for {tag}")
        copy(folder / name, target / name)
    if (
        info["film"]["file"] != "foundry.mp4"
        or digest(folder / "foundry.mp4") != info["film"]["sha256"]
    ):
        raise ValueError("Stale field overview")
    copy(folder / "foundry.mp4", target / "foundry.mp4")
    copy(folder / "field.json", out / "source" / "field.json")
    for path in ["field.css", "field.js", "rays.js"]:
        copy(HERE / path, target / path)
    copy(HERE / "field.html", out / "field.html")
    document = {"rigs": rigs, "stages": info["stages"], "fps": FPS}
    (target / "rigs.js").write_text(
        "window.FIELD=" + json.dumps(document, ensure_ascii=False, separators=(",", ":")) + ";",
        encoding="utf-8",
    )
    files.add(target / "rigs.js")
    index = out / "index.html"
    index.write_text(
        index.read_text(encoding="utf-8").replace(
            '<nav aria-label="Разделы">',
            '<nav aria-label="Разделы"><a href="field.html">Полигон</a>',
        ),
        encoding="utf-8",
    )


def prepare(out, trial, fine, files):
    source = out / "source"
    source.mkdir(exist_ok=True)
    for name in [
        "meridian.glb",
        "concept.txt",
        "hero.txt",
        "meridian.png",
        "hero.png",
        "meridian.preview.jpg",
        "hero.preview.jpg",
        "binding.json",
    ]:
        shutil.copyfile(ASSET / name, source / name)
        files.add(source / name)
    palette = material_table(source / "meridian.glb")
    data = {"packs": {}, "states": {}, "palette": palette, "shots": [], "metrics": None}
    data["views"] = silhouettes()
    for pitch, src in ((200, ASSET), (100, fine)):
        runtime = out / "data/asset-studio/meridian" if pitch == 200 else out / "examples/fine"
        examples = out / "examples" if pitch == 200 else runtime
        capture = trial if pitch == 200 else trial.with_name(trial.name + "-fine")
        runtime.mkdir(parents=True, exist_ok=True)
        examples.mkdir(parents=True, exist_ok=True)
        pack = (src / "model.vxp").read_bytes()
        manifest = read(src / "binding.json")
        if (
            manifest["source_hash"] != digest(source / "meridian.glb")
            or manifest["pack_hash"] != hashlib.sha256(pack).hexdigest()
            or manifest["pitch_mm"] != pitch
        ):
            raise ValueError(f"{src} is stale or corrupted")
        for f in ("model.vxp", "scene.ron", "fleet.ron", "binding.json"):
            shutil.copyfile(src / f, runtime / f)
            files.add(runtime / f)
        required = [
            "battle",
            "fleet",
            "collision",
            "intact",
            "upper-start",
            "upper",
            "rim-start",
            "rim",
            "rim-drive",
            "rim-moved",
            "breach-start",
            "breach",
            "dent",
            "chip",
        ]
        if pitch == 200:
            required += [
                "wreck-start",
                "wreck",
                "remains",
                "split-start",
                "split",
                "chip-start",
                "dent-start",
                "breach-drive",
                "breach-moved",
            ]
        for title in ["battle", "collision"]:
            file = title + ".hash"
            shutil.copyfile(capture / file, examples / file)
            files.add(examples / file)
        for title in required:
            file = title + ".bin"
            shutil.copyfile(capture / file, examples / file)
            files.add(examples / file)
        data["packs"][pitch] = base64.b64encode(
            gzip.compress(pack, compresslevel=6, mtime=0)
        ).decode()
        states = {}
        for title in ["dent", "chip", "breach", "rim", "upper"]:
            file = title + ".json"
            state = read(capture / file)
            if state["mm"] != pitch or state["before"] != manifest["groups"][2]["cells"]:
                raise ValueError(f"{capture / file} is from another model")
            states[title] = state
            shutil.copyfile(capture / file, examples / file)
            files.add(examples / file)
        data["states"][pitch] = states
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument(
        "--trial", type=Path, required=True, help="directory made by studio-model-demo"
    )
    parser.add_argument("--fine", type=Path, default=ROOT / "out/poly/fine")
    parser.add_argument(
        "--field", type=Path, help="directory made by studio-field-demo and studio-convoy"
    )
    parser.add_argument("--game", type=Path, help="Windows blast-candidate executable")
    parser.add_argument("--media", type=Path, help="native clips and shots.json")
    parser.add_argument(
        "--metrics", type=Path, action="append", help="repeat for another resolution"
    )
    parser.add_argument(
        "--field-media", type=Path, help="paired native field recordings and field.json"
    )
    parser.add_argument(
        "--switches", type=Path, help="live F3 tests with two direct launches per fixture"
    )
    parser.add_argument("--surfaces", type=Path, help="verified depth, angles and wheel contacts")
    parser.add_argument("--archive", action="store_true")
    args = parser.parse_args()
    out, media = args.out, args.out / "media"
    media.mkdir(parents=True, exist_ok=True)
    # Only include published artifacts. Do not zip local settings or user saves
    # from a previous launch in the output directory.
    files = {media / "pack.js"}
    data = prepare(out, args.trial, args.fine, files)
    package_files(out, args.game, files, args.field)
    for name in ("index.html", "README.md"):
        shutil.copyfile(HERE / name, out / name)
        files.add(out / name)
    for name in ("meridian.css", "geometry.js", "orbit.js", "inspect.js"):
        shutil.copyfile(HERE / name, media / name)
        files.add(media / name)
    if args.switches:
        publish_switches(out, args.switches, files)
    if args.field_media:
        if not args.field:
            parser.error("--field-media requires --field")
        field_page(out, args.field_media, files, args.field.parent / "traces", args.surfaces)
    elif args.field and args.archive:
        parser.error("a complete field archive requires --field-media")
    if args.media:
        evidence = args.media / "captures.json"
        verify_inputs(out, read(evidence))
        shutil.copyfile(evidence, out / "source/captures.json")
        files.add(out / "source/captures.json")
        data["shots"] = read(args.media / "shots.json")
        for name in ["meridian.mp4", "hero.jpg", *(s["file"] for s in data["shots"])]:
            if Path(name).name != name:
                raise ValueError(name)
            shutil.copyfile(args.media / name, media / name)
            files.add(media / name)
    if args.metrics:
        data["metrics"] = measured_runs(out, args.metrics)
        files.add(out / data["metrics"]["runs"])
    (media / "pack.js").write_text(
        "window.DATA=" + json.dumps(data, ensure_ascii=False, separators=(",", ":")) + ";",
        encoding="utf-8",
    )
    print("Viewer", out / "index.html", "Data", (media / "pack.js").stat().st_size)
    if args.archive:
        if not (args.media and args.metrics and (out / "RTS-VOX.exe").is_file()):
            parser.error("an archive requires the game, media and measurements")
        hashes = []
        for path in sorted(files):
            with path.open("rb") as f:
                hashes.append(
                    hashlib.file_digest(f, "sha256").hexdigest()
                    + "  "
                    + path.relative_to(out).as_posix()
                )
        manifest = out / "SHA256SUMS.txt"
        manifest.write_text("\n".join(hashes) + "\n", encoding="utf-8")
        files.add(manifest)
        archive = out.with_suffix(".zip")
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as z:
            for path in sorted(files):
                z.write(path, path.relative_to(out.parent))
        with zipfile.ZipFile(archive) as z:
            if bad := z.testzip():
                raise ValueError(bad)
            print("Checked", archive, len(z.namelist()), "files", archive.stat().st_size, "bytes")


if __name__ == "__main__":
    main()
