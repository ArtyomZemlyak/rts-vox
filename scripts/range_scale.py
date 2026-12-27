"""Show normal-sized units next to the forest, without changing the shipped roster."""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path
import subprocess
import sys

if __package__:
    from .proving_ground import GROUND, OUTPUT
    from .range_views import EXE, ROOT, SCENE, at_play_angle, fingerprint, png_size, write_page
    from .world_capture import capture_scene
    from .world_files import publish
else:
    from proving_ground import GROUND, OUTPUT
    from range_views import EXE, ROOT, SCENE, at_play_angle, fingerprint, png_size, write_page
    from world_capture import capture_scene
    from world_files import publish

VIEWS = {
    "fp": (4150,570,3350,3720,309,3800,0,41),
    "trees": (3810,310,3490,3720,332,3720,0,46),
    "road": (3940,342,3500,3710,304,3710,0,45),
}

# Same terrain and unit models as the original scale fixture. Only the
# staging scene substitutes an EclipseT1 for the second tank.
_COLUMN = (3708, 307, 3710)
GAME_VIEWS = {
    **VIEWS,
    "canopy": (3660,443,3415,3668,318,3725,0,54),
    "march": at_play_angle("playhome", _COLUMN),
    "lead": at_play_angle("playarmy", _COLUMN),
    "farcolumn": at_play_angle("scouthome", _COLUMN),
}

# The road is level at these four points. Only the allied deployment changes.
DEPLOYMENT = (
    ("Commander", (1200,1500), "Commander", (3720,3720)),
    ("Tank", (1500,1900), "Tank", (3610,3610)),
    ("Tank", (1600,1900), "EclipseT1", (3850,3850)),
    ("Strider", (1800,2100), "Strider", (3500,3500)),
)


def column_scene(battle):
    def unit(name, at):
        x, z = at
        return f"(kind: {name}, allied: true, at: ({x},{GROUND},{z}))".encode()

    prefix, marker, roster = battle.partition(b"    units: [")
    if not marker:
        raise ValueError("Missing range roster")
    for kind, at, other, target in DEPLOYMENT:
        before, after = unit(kind, at), unit(other, target)
        if roster.count(before) != 1 or after in roster:
            raise ValueError(f"Opening deployment changed for {kind} at {at}")
        roster = roster.replace(before, after)
    return prefix + marker + roster


def vertical_pixels(metres, camera, height=1080):
    """Length of a vertical ruler in orthographic view, independent of aim distance."""
    if camera[6] <= 0 or height < 1:
        raise ValueError("A positive viewport and orthographic view are required")
    horizontal = math.hypot(camera[0]-camera[3], camera[2]-camera[5])
    return height * (10*metres/camera[6]) * horizontal/math.dist(camera[:3], camera[3:6])


def measure_model(kind):
    """Measure attached VXM2 geometry and occupied cells in the neutral pose."""
    import numpy as np
    if __package__:
        from . import foundry_fleet as fleet, vxm2_compile as compiler, vxm2_to_foundry as models
    else:
        import foundry_fleet as fleet, vxm2_compile as compiler, vxm2_to_foundry as models

    folder = models.FOUNDRY / kind
    body = json.loads((folder/"body.json").read_bytes())
    fleet.validate_body_json(body, expected_kind=kind)
    raw = (folder/"model.vxm").read_bytes()
    frames = models.read_frames(raw, expected_frames=len(body["frames"]))
    stats = models.visual_stats(folder, raw, require_binding=True, frames=frames)
    if stats["version"] != 3 or stats["mm"] != body["mm"]:
        raise ValueError(f"{kind} needs consistent VXM2 v3 and Foundry scales")
    step = body["mm"] / 1000.
    # V3 stores all intact frames at the end of the stream. Ignore unused
    # vertices, and apply the full attachment chain before comparing heights.
    cursor = len(raw) - sum(compiler.INTACT_COUNTS.size + 48*f["intact_verts"]
                            + compiler.INTACT_TRI.itemsize*f["intact_tris"] for f in frames)
    shell, occupied = [], []
    for i, (frame, (rotation, offset)) in enumerate(zip(frames, fleet.compute_frame_transforms(body))):
        physical = body["frames"][i]
        dims = frame["dims"]
        if dims != physical["size"] or frame["grid"] != bytes.fromhex(physical["cells"]):
            raise ValueError(f"{kind} frame {i} has a different physical grid")
        vertices, triangles, cursor = compiler.read_intact(raw, cursor, dims, frame["split"])
        if not len(triangles):
            raise ValueError(f"{kind} frame {i} lacks intact geometry")
        up = np.asarray(rotation[1]) * step
        y = vertices[np.unique(triangles["v"]), :3] @ up + offset[1]
        shell.extend((float(y.min()), float(y.max())))
        # Cell order in the file is z, y, x. Include both projected faces
        # of each occupied cube even for a limb with a tilted rest pose.
        voxels = np.frombuffer(frame["grid"], np.uint8).reshape(dims[::-1])
        centres = (np.argwhere(voxels)[:, ::-1] + .5) @ up + offset[1]
        half = .5 * np.abs(up).sum()
        occupied.extend((float(centres.min()-half), float(centres.max()+half)))
    if cursor != len(raw):
        raise ValueError(f"{kind} incomplete intact stream")
    size = max(shell)-min(shell)
    return dict(pitch_mm=body["mm"], frames=len(frames), vxm_sha256=sha256(raw).hexdigest(),
                root_grid_m=body["frames"][0]["size"][1]*body["mm"]/1000.,
                occupied_m=round(max(occupied)-min(occupied), 5), intact_m=round(size, 5),
                vertical_px={k: round(vertical_pixels(size, cam), 2)
                             for k, cam in GAME_VIEWS.items() if cam[6] > 0})


def column_page(out, report):
    """Add the rulers only to a matching seven-pose game column."""
    evidence = out/"build.json"
    if not evidence.is_file():
        return
    record = json.loads(evidence.read_bytes())
    if record.get("size") != [1920, 1080] or record.get("cameras") != {
            key: list(pose) for key, pose in GAME_VIEWS.items()}:
        raise ValueError("Expected the --gameplay column in this directory")
    scene = out/"column.ron"
    if (scene.read_bytes() != column_scene(SCENE.read_bytes())
            or any(record["inputs"].get(p.name) != fingerprint(p) for p in (SCENE, scene))):
        raise ValueError("Scale scene changed since capture")
    names = {"fp": "С высоты деревьев", "trees": "Опушка и колонна", "road": "С дороги",
             "canopy": "По верхушкам", "march": "На марше", "lead": "У развилки",
             "farcolumn": "Разведка"}
    groups = []
    for mode, title, keys in (("column", "Игровой вид", ("march", "lead", "farcolumn")),
                              ("orbit", "У опушки", ("fp", "trees", "road", "canopy"))):
        images = []
        for key in keys:
            image, preview = out/f"{key}.png", out/f"{key}.preview.jpg"
            if (not preview.is_file() or png_size(image) != (1920, 1080)
                    or fingerprint(image) != record["images"][key]):
                raise ValueError(f"Bad scale frame {key}")
            pose = GAME_VIEWS[key]
            px = vertical_pixels(1., pose) if pose[6] else None
            images.append(dict(id=key, title=names[key], image=image.name, preview=preview.name,
                               camera=pose, size=record["size"], vertical_px_per_m=px))
        groups.append(dict(id=mode, title=title, images=images))
    groups[0].update(brand="Командир и роща", previewOnly=True,
                     note="Полигон v2 · Отдельная расстановка для проверки масштаба · Golden",
                     model_heights={k: v["intact_m"] for k, v in report["units"].items()})
    write_page(out/"index.html", groups)


def measure_column(out):
    units = {kind: measure_model(kind) for _, _, kind, _ in DEPLOYMENT}
    report = dict(heights="Foundry bind pose in metres", viewport_height=1080,
                  cameras={k: v for k, v in GAME_VIEWS.items() if v[6] > 0}, units=units)
    out.mkdir(exist_ok=True, parents=True)
    column_page(out, report)
    publish(out/"dimensions.json", (json.dumps(report, indent=2, allow_nan=False)+"\n").encode())
    for name, row in units.items():
        print(name, row["intact_m"], "m ·", row["vertical_px"])


def manifest(out, exe, gameplay=False):
    route = GAME_VIEWS if gameplay else VIEWS
    info = dict(inputs={p.name: fingerprint(p) for p in (exe, SCENE, out/"column.ron")},
                cameras={k: list(v) for k, v in route.items()},
                images={k: fingerprint(out/f"{k}.png") for k in route})
    if gameplay:
        info.update(size=[1920, 1080], deployment=[
            {"from": [kind, *old], "to": [alias, *new]} for kind, old, alias, new in DEPLOYMENT
        ])
    return info


def build(out, exe, gameplay=False):
    route = GAME_VIEWS if gameplay else VIEWS
    out.mkdir(exist_ok=True, parents=True)
    scene = out / "column.ron"
    publish(scene, column_scene(SCENE.read_bytes()))
    sources = {p: fingerprint(p) for p in (exe, SCENE, scene)}
    capture_scene(scene, exe, out, "golden", route, "1920,1080" if gameplay else "3840,2160", zone=7)
    if any(fingerprint(p) != old for p, old in sources.items()):
        raise ValueError("Scale inputs changed during capture")
    subprocess.run([sys.executable, "-B", str(ROOT/"scripts/image-preview.py"),
                    *(str(out/f"{key}.png") for key in route), "--max-dimension", "1088" if gameplay else "1440"],
                   check=True, stdout=subprocess.DEVNULL)
    publish(out/"build.json", (json.dumps(manifest(out, exe, gameplay), indent=2)+"\n").encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--gameplay", action="store_true",
                      help="Include the three gameplay distances and canopy view in one 1080p pass")
    mode.add_argument("--measure", action="store_true",
                      help="Measure four Foundry models offline. Also attach rulers if --out contains a gameplay column")
    parser.add_argument("--exe", type=Path, default=EXE)
    args = parser.parse_args()
    out = args.out or OUTPUT/("scale-play" if args.measure or args.gameplay else "scale")
    if args.measure:
        measure_column(out.resolve())
    else:
        build(out.resolve(), args.exe.resolve(strict=True), args.gameplay)
